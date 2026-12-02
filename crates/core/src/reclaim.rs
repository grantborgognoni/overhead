//! Getting memory back, in two steps. [`plan`] lists exactly which processes
//! would be stopped and why, from a snapshot. [`apply`] stops those
//! processes and no others, and checks each one's start time before every
//! signal so a pid the system has since reused is never hit.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::attribution::{Attribution, Evidence, Session, SessionId, is_desktop_app};
use crate::category::{Category, is_infrastructure};
use crate::process::{Pid, ProcessInfo, descendants};
use crate::snapshot::{SessionReport, Snapshot};

/// What to put in a plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlanRequest {
    /// Only consider this session.
    pub session: Option<SessionId>,
    /// Also stop these processes and their descendants, even in a live
    /// session.
    pub pids: Vec<Pid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Left behind by a session whose agent has ended. Selected by default
    /// only when [`stoppable`].
    Leftover,
    /// Probably left behind by an ended session: it runs in that session's
    /// work tree and started while the session was alive. Never selected by
    /// default.
    LikelyLeftover,
    /// A copy of an MCP server that an idle session holds while a busy
    /// session runs the same one. Not selected by default: the idle session
    /// loses that server's tools until it reconnects.
    IdleMcp,
    /// Named by pid, or started by a process named by pid.
    Requested,
}

/// One process to stop, with what's needed to restart it by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Target {
    pub pid: Pid,
    pub start_time: u64,
    pub session: SessionId,
    pub session_alive: bool,
    pub name: String,
    pub cmd: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub category: Category,
    pub memory: u64,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Refusal {
    pub pid: Pid,
    pub why: RefusalReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// No agent session started it, or it isn't running.
    NotInASession,
    /// It's the agent itself. Quit it from its own terminal instead.
    Agent,
    /// It belongs to a different session than the one the plan is for.
    OutsideSession,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Plan {
    /// What [`apply`] stops.
    pub selected: Vec<Target>,
    /// Shown but left alone unless named by pid: likely leftovers and idle
    /// MCP copies.
    pub offered: Vec<Target>,
    pub refused: Vec<Refusal>,
}

impl Plan {
    /// The memory the selected processes use now. An estimate of what
    /// stopping them frees.
    pub fn memory(&self) -> u64 {
        self.selected.iter().map(|t| t.memory).sum()
    }
}

/// Builds a plan. The agent processes themselves are never selected, and a
/// live session's processes only when named by pid.
pub fn plan(snapshot: &Snapshot, request: &PlanRequest) -> Plan {
    let mut plan = Plan::default();
    let mut taken = HashSet::new();
    let in_scope = |s: &&SessionReport| {
        request
            .session
            .as_ref()
            .is_none_or(|id| &s.session.id == id)
    };

    for &pid in &request.pids {
        match snapshot.process(pid) {
            None => plan.refused.push(Refusal {
                pid,
                why: RefusalReason::NotInASession,
            }),
            Some((_, p)) if p.category == Category::Agent => plan.refused.push(Refusal {
                pid,
                why: RefusalReason::Agent,
            }),
            Some((session, _)) if !in_scope(&session) => plan.refused.push(Refusal {
                pid,
                why: RefusalReason::OutsideSession,
            }),
            Some((session, _)) => {
                for target in subtree(session, pid, Reason::Requested) {
                    if taken.insert(target.pid) {
                        plan.selected.push(target);
                    }
                }
            }
        }
    }

    let ended = snapshot
        .sessions
        .iter()
        .filter(in_scope)
        .filter(|s| !s.session.alive);
    for session in ended {
        for p in session
            .processes
            .iter()
            .filter(|p| p.category != Category::Agent)
        {
            if !taken.insert(p.pid) {
                continue;
            }
            let reason = if p.evidence == Evidence::Workspace {
                Reason::LikelyLeftover
            } else {
                Reason::Leftover
            };
            let target = target(session, p, reason);
            if p.stoppable {
                plan.selected.push(target);
            } else {
                plan.offered.push(target);
            }
        }
    }

    for duplicate in snapshot
        .duplicates
        .iter()
        .filter(|d| d.category == Category::McpServer)
    {
        for extra in &duplicate.extras {
            let Some(session) = snapshot.session(&extra.session).filter(in_scope) else {
                continue;
            };
            for target in subtree(session, extra.pid, Reason::IdleMcp) {
                if taken.insert(target.pid) {
                    plan.offered.push(target);
                }
            }
        }
    }
    plan
}

/// Whether the default plan stops a process: work that a provably ended
/// session left behind, and nothing that hosts or serves anything else.
/// Everything else from an ended session is only offered.
pub(crate) fn stoppable(
    p: &ProcessInfo,
    category: Category,
    evidence: Evidence,
    session: &Session,
    attribution: &Attribution,
) -> bool {
    let work = matches!(
        category,
        Category::TestRunner
            | Category::TypeCheck
            | Category::Build
            | Category::DevServer
            | Category::PackageInstall
            | Category::Browser
            | Category::McpServer
    );
    // Ended for certain: the marker named an agent pid that isn't running.
    let ended = !session.alive && session.pid.is_some() && evidence == Evidence::Marker;
    work && ended
        && !attribution.agent_hosts.contains(&p.pid)
        && !is_infrastructure(&p.name, &p.cmd)
        && !is_desktop_app(p.exe.as_deref(), &p.cmd)
}

fn target(session: &SessionReport, p: &crate::snapshot::ProcessReport, reason: Reason) -> Target {
    Target {
        pid: p.pid,
        start_time: p.start_time,
        session: session.session.id.clone(),
        session_alive: session.session.alive,
        name: p.name.clone(),
        cmd: p.cmd.clone(),
        cwd: p.cwd.clone(),
        category: p.category,
        memory: p.memory,
        reason,
    }
}

/// A process and its descendants in the session, never the agent.
fn subtree(session: &SessionReport, root: Pid, reason: Reason) -> Vec<Target> {
    descendants(&session.processes, root, |p| p.pid, |p| p.parent)
        .into_iter()
        .filter(|p| p.category != Category::Agent)
        .map(|p| target(session, p, reason))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Terminate,
    Kill,
    /// SIGSTOP: the process keeps its memory but gets no CPU.
    Pause,
    /// SIGCONT.
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalError {
    /// No process started at the given time runs as that pid.
    Gone,
    /// Another user owns it, or Overhead couldn't tell who does.
    NotPermitted,
    Failed,
}

/// The operations [`apply`] needs, so tests can stand in for the machine.
pub trait ProcessControl {
    /// The start time of the process now running as `pid`, or `None` when
    /// none is, including a zombie waiting to be reaped.
    fn start_time(&mut self, pid: Pid) -> Option<u64>;
    /// Sends `signal` to `pid` only if the process running as `pid` started
    /// at `start`.
    fn signal(&mut self, pid: Pid, start: u64, signal: Signal) -> Result<(), SignalError>;
    fn available_memory(&mut self) -> u64;
    fn sleep(&mut self, duration: Duration);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ApplyOptions {
    /// How long to wait after SIGTERM, in milliseconds.
    pub grace_ms: u64,
    /// Send SIGKILL to what's still running after the grace period.
    pub force: bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        ApplyOptions {
            grace_ms: 3000,
            force: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Exited after SIGTERM.
    Stopped,
    /// Ignored SIGTERM and was killed.
    Killed,
    /// Ignored SIGTERM, and `force` was off. Apply again with force to kill it.
    StillRunning,
    /// Had exited before it was signaled.
    AlreadyGone,
    /// Its pid now belongs to a different process, which was left alone.
    PidReused,
    /// Another user owns it.
    NotPermitted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Applied {
    pub target: Target,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ApplyReport {
    pub results: Vec<Applied>,
    /// Available memory just before the first signal and after the last
    /// process exited. The difference is what stopping them actually freed,
    /// give or take whatever else the machine did meanwhile.
    pub available_before: u64,
    pub available_after: u64,
}

const POLL: Duration = Duration::from_millis(100);

/// Stops exactly `targets`: SIGTERM, a grace period, then SIGKILL when
/// `force` is set. Every signal goes only to the process that started at the
/// target's start time.
pub fn apply(
    targets: &[Target],
    control: &mut impl ProcessControl,
    options: ApplyOptions,
) -> ApplyReport {
    let available_before = control.available_memory();
    let mut outcomes: Vec<Option<Outcome>> = vec![None; targets.len()];

    for (target, outcome) in targets.iter().zip(&mut outcomes) {
        *outcome = match control.start_time(target.pid) {
            None => Some(Outcome::AlreadyGone),
            Some(t) if t != target.start_time => Some(Outcome::PidReused),
            Some(_) => match control.signal(target.pid, target.start_time, Signal::Terminate) {
                Ok(()) => None,
                Err(e) => Some(signal_failure(e)),
            },
        };
    }

    let mut waited = Duration::ZERO;
    let grace = Duration::from_millis(options.grace_ms);
    loop {
        for (target, outcome) in targets.iter().zip(&mut outcomes) {
            if outcome.is_none() && control.start_time(target.pid) != Some(target.start_time) {
                *outcome = Some(Outcome::Stopped);
            }
        }
        if outcomes.iter().all(Option::is_some) || waited >= grace {
            break;
        }
        control.sleep(POLL);
        waited += POLL;
    }

    for (target, outcome) in targets.iter().zip(&mut outcomes) {
        if outcome.is_some() {
            continue;
        }
        if !options.force {
            *outcome = Some(Outcome::StillRunning);
            continue;
        }
        *outcome = Some(match control.start_time(target.pid) {
            Some(t) if t == target.start_time => {
                match control.signal(target.pid, target.start_time, Signal::Kill) {
                    Ok(()) => Outcome::Killed,
                    Err(e) => signal_failure(e),
                }
            }
            _ => Outcome::Stopped,
        });
    }

    // A killed process takes a moment to release its memory.
    for _ in 0..10 {
        let killed = targets
            .iter()
            .zip(&outcomes)
            .filter(|(_, o)| **o == Some(Outcome::Killed));
        if killed
            .clone()
            .all(|(t, _)| control.start_time(t.pid) != Some(t.start_time))
        {
            break;
        }
        control.sleep(POLL);
    }

    ApplyReport {
        available_after: control.available_memory(),
        available_before,
        results: targets
            .iter()
            .zip(outcomes)
            .map(|(target, outcome)| Applied {
                target: target.clone(),
                outcome: outcome.unwrap_or(Outcome::Failed),
            })
            .collect(),
    }
}

fn signal_failure(error: SignalError) -> Outcome {
    match error {
        SignalError::Gone => Outcome::AlreadyGone,
        SignalError::NotPermitted => Outcome::NotPermitted,
        SignalError::Failed => Outcome::Failed,
    }
}
