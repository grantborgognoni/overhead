//! Catching a runaway command in a live session and pausing it.
//!
//! Pausing is SIGSTOP on every process in the command's tree, top down, so
//! a parent can't start new children while its existing ones are stopped.
//! It is reversible and short-lived, which is why it can happen without
//! asking:
//!
//! - A pause resumes by itself after [`AUTO_RESUME_MS`] unless the person
//!   chose Stop, and whatever runs the [`Pauser`] resumes everything it
//!   paused when it starts and when it exits.
//! - The record goes into the ledger before any signal, so a crash between
//!   the two leaves a record to resume rather than a stopped process nobody
//!   knows about.
//! - Only processes the agent started are paused, never a shell, tmux, a
//!   desktop app or an agent.
//! - A paused process keeps its memory. Pausing stops CPU use and further
//!   growth; only Stop gives memory back.
//! - The agent's Bash tool keeps waiting for the paused command, and kills
//!   it when its own timeout passes.
//! - Timers keep running while a process is stopped, so a resumed test may
//!   fail its own timeouts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;

use crate::attribution::{Evidence, agent_kind, is_desktop_app};
use crate::category::{Category, is_infrastructure};
use crate::ledger::{Ledger, Paused};
use crate::process::{Pid, ProcessSource, descendants};
use crate::reclaim::{ProcessControl, Signal, SignalError};
use crate::room::{Pressure, Room};
use crate::snapshot::{ProcessReport, SessionReport, Snapshot};
use crate::timeline::Timeline;

/// How long a pause lasts before it resumes by itself: long enough for the
/// person to see it and choose Stop, short enough that a mistake heals.
pub const AUTO_RESUME_MS: u64 = 2 * 60 * 1000;

/// When a command counts as running away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PauseRules {
    /// More new processes in one command within `spawn_secs` than this:
    /// twice the cores, and at least 32. A test run starts a worker pool
    /// about the size of the core count, which stays below it.
    pub spawn: usize,
    pub spawn_secs: u64,
    /// 1 GiB more memory within `growth_secs`, counted only while the
    /// machine is under pressure. A test run can grow that fast at start-up
    /// on an idle machine, and that's fine.
    pub growth: u64,
    pub growth_secs: u64,
}

impl Default for PauseRules {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        PauseRules {
            spawn: (2 * cores).max(32),
            spawn_secs: 10,
            growth: 1024 * 1024 * 1024,
            growth_secs: 30,
        }
    }
}

/// A command tree in a live session: its top process and everything below.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    pub session: String,
    pub root: Pid,
    pub root_start: u64,
    pub command: Vec<String>,
    /// Top down.
    pub processes: Vec<(Pid, u64)>,
    pub memory: u64,
}

/// Every top-level command in the live sessions of `snapshot`.
pub fn trees(snapshot: &Snapshot) -> Vec<Tree> {
    snapshot
        .sessions
        .iter()
        .filter(|s| s.session.alive)
        .flat_map(session_trees)
        .collect()
}

/// Whether a process may be paused: one the agent started, and not a
/// shell, multiplexer, desktop app or agent.
fn pausable(p: &ProcessReport) -> bool {
    p.evidence == Evidence::Ancestry
        && p.category != Category::Agent
        && !p.hosts_agent
        && !is_infrastructure(&p.name, &p.cmd)
        && !is_desktop_app(None, &p.cmd)
}

fn session_trees(report: &SessionReport) -> Vec<Tree> {
    let by_pid: HashMap<Pid, &ProcessReport> =
        report.processes.iter().map(|p| (p.pid, p)).collect();
    // A root is a pausable process with no pausable ancestor, so a command
    // under the agent's shell is a root and the shell is not.
    let is_root = |p: &ProcessReport| {
        let mut parent = p.parent.and_then(|pid| by_pid.get(&pid));
        for _ in 0..crate::attribution::MAX_DEPTH {
            match parent {
                Some(q) if pausable(q) => return false,
                Some(q) => parent = q.parent.and_then(|pid| by_pid.get(&pid)),
                None => break,
            }
        }
        true
    };
    report
        .processes
        .iter()
        .filter(|p| pausable(p) && is_root(p))
        .map(|root| {
            let tree: Vec<&ProcessReport> =
                descendants(&report.processes, root.pid, |p| p.pid, |p| p.parent)
                    .into_iter()
                    .filter(|p| pausable(p))
                    .collect();
            Tree {
                session: report.session.id.0.clone(),
                root: root.pid,
                root_start: root.start_time,
                command: root.cmd.clone(),
                processes: tree.iter().map(|p| (p.pid, p.start_time)).collect(),
                memory: tree.iter().map(|p| p.memory).sum(),
            }
        })
        .collect()
}

/// One tree's size at one moment.
#[derive(Debug, Clone, Copy)]
struct Reading {
    at: u64,
    processes: usize,
    memory: u64,
}

/// Remembers each tree's size over the last minute to spot a runaway.
#[derive(Debug, Default)]
pub struct Watcher {
    rules: PauseRules,
    seen: HashMap<(Pid, u64), VecDeque<Reading>>,
}

impl Watcher {
    pub fn new(rules: PauseRules) -> Self {
        Watcher {
            rules,
            seen: HashMap::new(),
        }
    }

    /// Drops a tree's readings.
    pub fn forget(&mut self, root: Pid, start: u64) {
        self.seen.remove(&(root, start));
    }

    /// Records `trees` at `now` (Unix milliseconds) and returns each that is
    /// running away, with the reason.
    pub fn check(&mut self, trees: &[Tree], room: Option<&Room>, now: u64) -> Vec<(Tree, String)> {
        let keep = now.saturating_sub(60_000);
        let mut found = Vec::new();
        let mut live = Vec::with_capacity(trees.len());
        for tree in trees {
            let key = (tree.root, tree.root_start);
            live.push(key);
            let history = self.seen.entry(key).or_default();
            history.push_back(Reading {
                at: now,
                processes: tree.processes.len(),
                memory: tree.memory,
            });
            while history.front().is_some_and(|r| r.at < keep) {
                history.pop_front();
            }
            let since = |secs: u64| {
                let from = now.saturating_sub(secs * 1000);
                history.iter().filter(move |r| r.at >= from)
            };
            let fewest = since(self.rules.spawn_secs)
                .map(|r| r.processes)
                .min()
                .unwrap_or(0);
            let least = since(self.rules.growth_secs)
                .map(|r| r.memory)
                .min()
                .unwrap_or(0);
            let pressured = room.is_some_and(|r| r.pressure >= Pressure::Warning);
            let spawned = tree.processes.len().saturating_sub(fewest);
            let grew = tree.memory.saturating_sub(least);
            if spawned >= self.rules.spawn {
                found.push((
                    tree.clone(),
                    format!("{spawned} processes in {} s", self.rules.spawn_secs),
                ));
            } else if pressured && grew >= self.rules.growth {
                found.push((
                    tree.clone(),
                    format!(
                        "grew {} in {} s while memory was short",
                        size(grew),
                        self.rules.growth_secs
                    ),
                ));
            }
        }
        self.seen.retain(|key, _| live.contains(key));
        found
    }
}

/// A size in GB with one decimal, or in MB below 0.05 GB.
fn size(bytes: u64) -> String {
    let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb < 0.05 {
        format!("{} MB", bytes / (1024 * 1024))
    } else {
        format!("{gb:.1} GB")
    }
}

/// Pauses runaways and keeps every pause short-lived. Whatever samples the
/// machine calls [`Pauser::tick`] after each sample.
#[derive(Default)]
pub struct Pauser {
    watcher: Watcher,
    timeline: Option<Timeline>,
}

impl Pauser {
    /// Notes each pause in `timeline`, so it outlives Resume and Stop.
    pub fn with_timeline(mut self, timeline: Timeline) -> Self {
        self.timeline = Some(timeline);
        self
    }

    /// Resumes pauses that ran out, pauses newcomers under the rest, drops
    /// entries whose processes are gone, and pauses new runaways in scope.
    /// Returns a line for each thing it did.
    pub fn tick<C: ProcessSource + ProcessControl>(
        &mut self,
        snapshot: &Snapshot,
        ledger: &Ledger,
        control: &mut C,
        now: u64,
        in_scope: impl Fn(&Tree) -> bool,
    ) -> io::Result<Vec<String>> {
        let mut log = expire(ledger, control, now)?;
        let trees = trees(snapshot);
        for paused in ledger.read()?.paused {
            let tree = trees
                .iter()
                .find(|t| (t.root, t.root_start) == (paused.id, paused.root_start));
            let known: HashSet<(Pid, u64)> = paused.processes.iter().copied().collect();
            let newcomers: Vec<(Pid, u64)> = tree
                .map(|t| {
                    t.processes
                        .iter()
                        .filter(|p| !known.contains(p))
                        .copied()
                        .collect()
                })
                .unwrap_or_default();
            // Signaled only once on record: the entry may have been resumed
            // by another process since it was read.
            if !newcomers.is_empty() && record(ledger, paused.id, paused.root_start, &newcomers)? {
                signal_all(&newcomers, control, Signal::Pause);
            }
            let gone = paused
                .processes
                .iter()
                .all(|&(pid, start)| control.start_time(pid) != Some(start));
            if gone && newcomers.is_empty() {
                ledger.update(|s| {
                    s.paused
                        .retain(|p| (p.id, p.root_start) != (paused.id, paused.root_start))
                })?;
            }
        }

        let paused: HashSet<(Pid, u64)> = ledger
            .read()?
            .paused
            .iter()
            .map(|p| (p.id, p.root_start))
            .collect();
        let candidates: Vec<Tree> = trees
            .into_iter()
            .filter(|t| !paused.contains(&(t.root, t.root_start)) && in_scope(t))
            .collect();
        for (tree, reason) in self
            .watcher
            .check(&candidates, snapshot.machine.as_ref(), now)
        {
            // After a resume the rules count only what happens from then on.
            self.watcher.forget(tree.root, tree.root_start);
            let note = Paused {
                id: tree.root,
                root_start: tree.root_start,
                session: tree.session.clone(),
                command: tree.command.clone(),
                processes: tree.processes.clone(),
                reason: reason.clone(),
                at: now,
            };
            ledger.update(|s| s.paused.push(note.clone()))?;
            signal_all(&tree.processes, control, Signal::Pause);
            // Processes started between the sample and the signals.
            for _ in 0..10 {
                let procs = control.processes();
                let known: HashSet<(Pid, u64)> = ledger
                    .read()?
                    .paused
                    .iter()
                    .flat_map(|p| p.processes.iter().copied())
                    .collect();
                let new = late_arrivals(&procs, &tree, &known);
                if new.is_empty() || !record(ledger, tree.root, tree.root_start, &new)? {
                    break;
                }
                signal_all(&new, control, Signal::Pause);
            }
            if let Some(timeline) = &self.timeline
                && let Err(e) = timeline.append_pause(&note)
            {
                log.push(format!("Couldn't note the pause in the timeline: {e}."));
            }
            log.push(format!("Paused {}: {reason}.", tree.root));
        }
        Ok(log)
    }
}

/// Adds `new` to the paused entry for the root `(id, start)`. Returns
/// whether the entry was still there; nothing is paused without one.
fn record(ledger: &Ledger, id: Pid, start: u64, new: &[(Pid, u64)]) -> io::Result<bool> {
    ledger.update(|s| {
        let entry = s
            .paused
            .iter_mut()
            .find(|p| (p.id, p.root_start) == (id, start));
        entry.map(|p| p.processes.extend_from_slice(new)).is_some()
    })
}

/// Processes under a just-paused tree that the sample missed. The same
/// rules apply as in the sample: never an agent or anything under one, a
/// shell or multiplexer, or a desktop app.
fn late_arrivals(
    procs: &[crate::process::ProcessInfo],
    tree: &Tree,
    known: &HashSet<(Pid, u64)>,
) -> Vec<(Pid, u64)> {
    let root_matches = procs
        .iter()
        .any(|p| (p.pid, p.start_time) == (tree.root, tree.root_start));
    if !root_matches {
        return Vec::new();
    }
    let under = descendants(procs, tree.root, |p| p.pid, |p| p.parent);
    let agents: HashSet<Pid> = under
        .iter()
        .filter(|p| agent_kind(p).is_some())
        .flat_map(|agent| descendants(procs, agent.pid, |p| p.pid, |p| p.parent))
        .map(|p| p.pid)
        .collect();
    under
        .into_iter()
        .filter(|p| !known.contains(&(p.pid, p.start_time)) && !agents.contains(&p.pid))
        .filter(|p| {
            !is_infrastructure(&p.name, &p.cmd) && !is_desktop_app(p.exe.as_deref(), &p.cmd)
        })
        .map(|p| (p.pid, p.start_time))
        .collect()
}

/// Resumes every pause that has run for [`AUTO_RESUME_MS`]. Runs on every
/// tick, whether or not pausing is on, so no pause outlives its time.
pub fn expire(
    ledger: &Ledger,
    control: &mut impl ProcessControl,
    now: u64,
) -> io::Result<Vec<String>> {
    let mut log = Vec::new();
    for paused in ledger.read()?.paused {
        if now.saturating_sub(paused.at) >= AUTO_RESUME_MS {
            let key = (paused.id, paused.root_start);
            if let Some(s) = settle(ledger, control, key, false)? {
                log.push(format!("Resumed {} after 2 minutes: {s}.", paused.id));
            }
        }
    }
    Ok(log)
}

fn signal_all(processes: &[(Pid, u64)], control: &mut impl ProcessControl, signal: Signal) {
    for &(pid, start) in processes {
        let _ = control.signal(pid, start, signal);
    }
}

/// What resuming or stopping a paused command did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settled {
    pub done: usize,
    pub gone: usize,
    pub failed: usize,
}

impl std::fmt::Display for Settled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} done, {} already gone, {} failed",
            self.done, self.gone, self.failed
        )
    }
}

/// Resumes or, with `stop`, ends the paused command whose top process is
/// `key`, its pid and start time. Stop is SIGKILL: a stopped process can't
/// act on SIGTERM, and resuming a runaway so it can clean up would restart
/// it. The entry stays while any process failed to take the signal. `None`
/// when nothing paused has that key.
pub fn settle(
    ledger: &Ledger,
    control: &mut impl ProcessControl,
    key: (Pid, u64),
    stop: bool,
) -> io::Result<Option<Settled>> {
    let found = ledger
        .read()?
        .paused
        .into_iter()
        .find(|p| (p.id, p.root_start) == key);
    let Some(paused) = found else {
        return Ok(None);
    };
    let signal = if stop { Signal::Kill } else { Signal::Resume };
    let mut settled = Settled::default();
    for &(pid, start) in &paused.processes {
        match control.signal(pid, start, signal) {
            Ok(()) => settled.done += 1,
            Err(SignalError::Gone) => settled.gone += 1,
            Err(_) => settled.failed += 1,
        }
    }
    if settled.failed == 0 {
        let key = (paused.id, paused.root_start);
        ledger.update(|s| s.paused.retain(|p| (p.id, p.root_start) != key))?;
    }
    Ok(Some(settled))
}

/// The newest paused entry whose top process has the pid `id`, as the
/// person names it, by pid alone.
pub fn newest(ledger: &Ledger, id: Pid) -> io::Result<Option<(Pid, u64)>> {
    Ok(ledger
        .read()?
        .paused
        .iter()
        .filter(|p| p.id == id)
        .max_by_key(|p| p.at)
        .map(|p| (p.id, p.root_start)))
}

/// Resumes everything in the ledger's paused list, and in a damaged
/// ledger kept aside, so a pause never outlives the process that made it.
/// Run it on start and on exit. A failure doesn't stop the rest: each entry
/// gets a second try, and what still failed is returned with the count
/// resumed.
pub fn resume_all(
    ledger: &Ledger,
    control: &mut impl ProcessControl,
) -> io::Result<(usize, Vec<String>)> {
    let mut resumed = 0;
    let mut failed = Vec::new();
    for paused in ledger.read()?.paused {
        let key = (paused.id, paused.root_start);
        let mut outcome = settle(ledger, control, key, false);
        if outcome.is_err() {
            outcome = settle(ledger, control, key, false);
        }
        match outcome {
            Ok(Some(s)) => resumed += s.done,
            Ok(None) => {}
            Err(e) => failed.push(format!("{}: {e}", paused.id)),
        }
    }
    // Pauses a damaged ledger lost track of. Each signal still checks the
    // process's start time, so a reused pid is never touched.
    for paused in ledger.set_aside_paused() {
        for &(pid, start) in &paused.processes {
            if control.signal(pid, start, Signal::Resume).is_ok() {
                resumed += 1;
            }
        }
    }
    Ok((resumed, failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(processes: usize, memory: u64) -> Tree {
        Tree {
            session: "claude-100-1".into(),
            root: 200,
            root_start: 5,
            command: vec!["make".into()],
            processes: (0..processes as u32).map(|i| (200 + i, 5)).collect(),
            memory,
        }
    }

    #[test]
    fn a_spawn_storm_is_caught_and_a_worker_pool_is_not() {
        let mut watcher = Watcher::new(PauseRules::default());
        assert!(watcher.check(&[tree(1, 0)], None, 0).is_empty());
        assert!(watcher.check(&[tree(17, 0)], None, 1000).is_empty());
        let found = watcher.check(&[tree(90, 0)], None, 4000);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, "89 processes in 10 s");
    }

    #[test]
    fn fast_growth_counts_only_under_pressure() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let room = |used: u64| Room {
            total: 4 * GIB,
            available: (4 * GIB).saturating_sub(used),
            swap_used: 0,
            pressure: if used * 100 >= 4 * GIB * 85 {
                Pressure::Warning
            } else {
                Pressure::Normal
            },
        };
        let mut watcher = Watcher::new(PauseRules::default());
        watcher.check(&[tree(3, GIB / 4)], None, 0);
        assert!(
            watcher
                .check(&[tree(3, 2 * GIB)], Some(&room(GIB)), 5000)
                .is_empty()
        );
        let found = watcher.check(&[tree(3, 3 * GIB)], Some(&room(4 * GIB)), 9000);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, "grew 2.8 GB in 30 s while memory was short");
        assert_eq!(size(40 * 1024 * 1024), "40 MB");
    }
}
