//! The hold: a PreToolUse hook that makes a heavy command wait until the
//! machine has room for it.
//!
//! Room means two things: fewer heavy commands running than the limits
//! allow, and the command's expected peak fitting under the memory ceiling
//! after what running commands may still grow into. Each hook reads the
//! ledger under its lock, drops entries whose commands have finished, and
//! either takes a reservation or joins the queue. Two rules keep it from
//! ever stalling an agent for good: when nothing heavy is running, the
//! oldest waiting command always goes, and no command waits past the time
//! limit.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::category::{Category, categorize};
use crate::commands::CommandHistory;
use crate::jobs::normalize;
use crate::ledger::{Held, Ledger, Running, State};
use crate::process::{Pid, ProcessInfo, ProcessSource, descendants};
use crate::room::{Pressure, Room};
use crate::system::SystemSource;

/// What the hook needs from the agent's PreToolUse event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInput {
    pub tool_name: String,
    pub command: String,
    pub cwd: Option<PathBuf>,
}

impl HookInput {
    /// Parses Claude Code's hook JSON.
    pub fn parse(json: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(json).ok()?;
        Some(HookInput {
            tool_name: value.get("tool_name")?.as_str()?.to_owned(),
            command: value
                .get("tool_input")?
                .get("command")?
                .as_str()?
                .to_owned(),
            cwd: value.get("cwd").and_then(Value::as_str).map(PathBuf::from),
        })
    }
}

/// The heaviest step of a shell command line, when it has a heavy one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heavy {
    pub category: Category,
    pub command: String,
}

impl Heavy {
    /// How the hook's message names the command.
    pub fn label(&self) -> &'static str {
        match self.category {
            Category::TestRunner => "test run",
            Category::TypeCheck => "type-check",
            Category::Build => "build",
            Category::PackageInstall => "install",
            _ => "command",
        }
    }
}

/// Finds the heavy step in a shell command line such as
/// `cd api && npx vitest run src/utils`, looking through `sudo` and shell
/// wrappers like `bash -lc "..."`. A command in watch mode isn't heavy: it
/// runs until stopped, like a dev server.
pub fn classify(command: &str) -> Option<Heavy> {
    classify_within(command, 0)
}

fn classify_within(command: &str, depth: usize) -> Option<Heavy> {
    steps(command)
        .iter()
        .filter_map(|step| classify_step(step, depth))
        .max_by_key(|heavy| heavy.category.default_peak())
}

/// The steps of a command line: split on `;`, `&`, `|` and newlines, but
/// not inside quotes, so `git commit -m "fix; npm test"` is one step.
fn steps(command: &str) -> Vec<String> {
    let mut steps = vec![String::new()];
    let mut quote = None;
    let mut escaped = false;
    let mut last = ' ';
    let chars: Vec<char> = command.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        // `&` in `2>&1` and `&>` is part of a redirection, not a separator.
        let redirect = c == '&' && (last == '>' || chars.get(i + 1) == Some(&'>'));
        match (quote, c) {
            _ if escaped => escaped = false,
            // Single quotes take a backslash literally.
            (q, '\\') if q != Some('\'') => escaped = true,
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '&') if redirect => {}
            (None, ';' | '&' | '|' | '\n' | '(' | ')') => {
                steps.push(String::new());
                last = c;
                continue;
            }
            _ => {}
        }
        if let Some(step) = steps.last_mut() {
            step.push(c);
        }
        last = c;
    }
    steps.retain(|s| !s.trim().is_empty());
    steps
}

/// Drops redirections, such as `> out.txt`, `2>&1` and `2>/dev/null`, so a
/// command names the same way however its output was sent.
fn without_redirections(words: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(words.len());
    let mut target = false;
    for w in words {
        if std::mem::take(&mut target) {
            continue;
        }
        let op = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&');
        if let Some(rest) = op
            .strip_prefix(">>")
            .or_else(|| op.strip_prefix('>'))
            .or_else(|| op.strip_prefix('<'))
        {
            // `>` alone takes the next word as its file; `>&1` and `>out` don't.
            target = rest.is_empty();
            continue;
        }
        out.push(w);
    }
    out
}

/// Whether a command runs in watch mode: it keeps running until stopped,
/// like a dev server, so it isn't heavy work to hold or count.
pub(crate) fn watching(words: &[String]) -> bool {
    words.iter().any(|w| {
        w == "--watch"
            || w.starts_with("--watch=")
            || w == "watch"
            || w.split(':').any(|part| part == "watch")
            || w == "-w" && words.iter().any(|x| x.ends_with("tsc"))
    })
}

fn classify_step(step: &str, depth: usize) -> Option<Heavy> {
    let words =
        shlex::split(step).unwrap_or_else(|| step.split_whitespace().map(str::to_owned).collect());
    let mut words = without_redirections(words);
    while words.first().is_some_and(|w| w == "sudo") {
        words.remove(0);
        while words.first().is_some_and(|w| w.starts_with('-')) {
            words.remove(0);
        }
    }
    let program = words.first()?.rsplit('/').next()?.to_owned();
    if matches!(program.as_str(), "bash" | "sh" | "zsh") && depth < 3 {
        let flag = words
            .iter()
            .position(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))?;
        return classify_within(words.get(flag + 1)?, depth + 1);
    }
    // `-v` is usually verbose; only a lone version or help flag is a question.
    let args = crate::category::program_index(&words).map_or(&words[..], |i| &words[i + 1..]);
    let asking =
        matches!(args, [only] if matches!(only.as_str(), "--version" | "-V" | "--help" | "-h"));
    if watching(&words) || asking {
        return None;
    }
    let category = categorize(&program, &words, false);
    category.is_heavy().then(|| Heavy {
        category,
        command: normalize(&words),
    })
}

/// The expected peak: this command's last run in this work tree, else the
/// median of this kind of command here, else the kind's default. Figures
/// from other work trees don't carry over: another repository's test suite
/// says little about this one.
pub fn predict(
    history: &CommandHistory,
    place: Option<&Path>,
    category: Category,
    command: &str,
) -> u64 {
    let here: Vec<_> = history
        .stats()
        .filter(|s| place == Some(s.place.as_path()) && s.category == category)
        .collect();
    if let Some(exact) = here.iter().find(|s| s.command == command) {
        return exact.last_peak_memory;
    }
    let mut peaks: Vec<u64> = here.iter().map(|s| s.last_peak_memory).collect();
    peaks.sort_unstable();
    peaks
        .get(peaks.len() / 2)
        .copied()
        .unwrap_or_else(|| category.default_peak())
}

/// What commands already let through are using or may still use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reserved {
    /// Each running command's expected peak less what it already uses.
    pub bytes: u64,
    /// The part of `bytes` for commands whose processes haven't shown up.
    pub unseen: u64,
    /// The category of each let-through command that is still running.
    pub running: Vec<Category>,
}

impl Reserved {
    pub fn count(&self, category: Category) -> usize {
        self.running.iter().filter(|c| **c == category).count()
    }
}

/// How long a command that was let through keeps its reservation before
/// its processes show up. One that starts later than this, say after a
/// slow permission prompt, shows up in free memory anyway.
const UNSEEN_MS: u64 = 20_000;
/// A reservation never outlives this, whatever the process table says.
const MAX_RESERVATION_MS: u64 = 2 * 60 * 60 * 1000;

/// Drops finished commands, waiters whose hook has exited and Run now
/// requests for them, and totals what the rest have reserved.
///
/// Each command tree under an agent belongs to one let-through command: the
/// latest from that agent let through before the tree started, preferring
/// one of the tree's own kind. A command counts as running while its tree
/// has a heavy process, and is over once its tree has come and gone.
pub fn prune(
    state: &mut State,
    procs: &[ProcessInfo],
    memory: &HashMap<Pid, u64>,
    now: u64,
) -> Reserved {
    let by_pid: HashMap<Pid, &ProcessInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let alive = |pid: Pid, start: u64| by_pid.get(&pid).is_some_and(|p| p.start_time == start);
    state.held.retain(|w| alive(w.hook, w.hook_start));
    let hooks: HashSet<Pid> = state.held.iter().map(|w| w.hook).collect();
    state.run_now.retain(|pid| hooks.contains(pid));
    state.running.retain(|a| {
        alive(a.agent, a.agent_start) && now.saturating_sub(a.admitted_at) <= MAX_RESERVATION_MS
    });

    let mut trees: Vec<Vec<&ProcessInfo>> = vec![Vec::new(); state.running.len()];
    let agents: HashSet<Pid> = state.running.iter().map(|a| a.agent).collect();
    for agent in agents {
        let earliest = state
            .running
            .iter()
            .filter(|a| a.agent == agent)
            .map(|a| a.admitted_at)
            .min()
            .unwrap_or(now);
        let started = |p: &ProcessInfo| p.start_time * 1000 + 1000;
        let under: Vec<&ProcessInfo> = descendants(procs, agent, |p| p.pid, |p| p.parent)
            .into_iter()
            .skip(1)
            .filter(|p| started(p) >= earliest && !hooks.contains(&p.pid))
            .collect();
        let inside: HashSet<Pid> = under.iter().map(|p| p.pid).collect();
        let mut groups: HashMap<Pid, Vec<&ProcessInfo>> = HashMap::new();
        for p in &under {
            let mut root = *p;
            while let Some(parent) = root
                .parent
                .filter(|q| inside.contains(q))
                .and_then(|q| by_pid.get(&q))
            {
                root = parent;
            }
            groups.entry(root.pid).or_default().push(p);
        }
        // Oldest tree first, each to its own command where it can: the
        // latest one let through before it started, of its own kind if any.
        // Subagents let several through before any of them starts.
        let mut groups: Vec<(u64, Vec<&ProcessInfo>)> = groups
            .into_iter()
            .map(|(root, group)| (by_pid.get(&root).map_or(0, |p| started(p)), group))
            .collect();
        groups.sort_by_key(|(start, _)| *start);
        let mut taken = HashSet::new();
        for (start, group) in groups {
            let kinds: HashSet<Category> = group
                .iter()
                .filter(|p| !watching(&p.cmd))
                .map(|p| categorize(&p.name, &p.cmd, false))
                .filter(|c| c.is_heavy())
                .collect();
            // A shell left idle isn't a command anyone let through.
            if kinds.is_empty() {
                continue;
            }
            let owner = state
                .running
                .iter()
                .enumerate()
                .filter(|(_, a)| a.agent == agent && a.admitted_at <= start)
                .max_by_key(|(i, a)| {
                    (
                        !taken.contains(i),
                        kinds.contains(&a.category),
                        a.admitted_at,
                    )
                });
            if let Some((i, _)) = owner {
                taken.insert(i);
                trees[i].extend(group);
            }
        }
    }

    let mut reserved = Reserved::default();
    let mut keep = Vec::with_capacity(state.running.len());
    for (mut a, tree) in std::mem::take(&mut state.running).into_iter().zip(trees) {
        let running = tree
            .iter()
            .any(|p| !watching(&p.cmd) && categorize(&p.name, &p.cmd, false).is_heavy());
        if !running && (a.seen || now.saturating_sub(a.admitted_at) > UNSEEN_MS) {
            continue;
        }
        a.seen |= running;
        let used: u64 = tree.iter().filter_map(|p| memory.get(&p.pid)).sum();
        reserved.bytes += a.peak.saturating_sub(used);
        if !a.seen {
            reserved.unseen += a.peak;
        }
        reserved.running.push(a.category);
        keep.push(a);
    }
    state.running = keep;
    reserved
}

/// Whether no older waiter goes before the command that arrived at
/// `(since, hook)`. Ties on arrival time go to the lower pid, so exactly one
/// waiter is first. An older waiter held only by its own kind's limit, such
/// as a second type-check, doesn't hold up other kinds; within a kind the
/// order holds.
pub fn first_in_line(
    held: &[Held],
    me: (u64, Pid),
    category: Category,
    reserved: &Reserved,
    limits: Limits,
) -> bool {
    let kind_full = |c: Category| match c {
        Category::TestRunner => reserved.count(c) >= limits.test_runs,
        Category::TypeCheck => reserved.count(c) >= limits.type_checks,
        _ => false,
    };
    held.iter()
        .filter(|w| w.hook != me.1 && (w.since, w.hook) < me)
        .all(|w| w.category != category && kind_full(w.category))
}

/// How many heavy commands may run at once, whatever the memory says.
/// Defaults from two months of one engineer's agent sessions: with three
/// test runs going a scoped test still takes about as long as alone, and
/// with four it takes three times as long. Type-checks are the costliest
/// and rarely overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub heavy: usize,
    pub test_runs: usize,
    pub type_checks: usize,
    /// Memory to leave free. `None` leaves a quarter of the machine, as
    /// [`Room::ceiling`] does.
    pub keep_free: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            heavy: 4,
            test_runs: 3,
            type_checks: 1,
            keep_free: None,
        }
    }
}

/// Why a command is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wait {
    /// Another command is ahead of it in line.
    Order,
    /// Its kind is at its limit, such as three test runs.
    KindLimit,
    /// As many heavy commands run as the limit allows.
    CountLimit,
    /// The system is short of memory right now.
    Pressure,
    /// Its expected peak doesn't fit above the memory floor.
    Memory,
    /// It would fit but for commands let through that haven't started.
    Unseen,
}

/// Why a command can't start now, or `None` when it may. `first_in_line`
/// is set for the longest-waiting command, or a new one when nothing waits.
pub fn decide(
    room: &Room,
    reserved: &Reserved,
    limits: Limits,
    first_in_line: bool,
    category: Category,
    peak: u64,
) -> Option<Wait> {
    // First in, first out, so a large command isn't passed over forever by
    // small ones.
    if !first_in_line {
        return Some(Wait::Order);
    }
    // Never deadlock: with nothing heavy running, holding can't make room.
    if reserved.running.is_empty() {
        return None;
    }
    let kind_full = category == Category::TestRunner
        && reserved.count(category) >= limits.test_runs
        || category == Category::TypeCheck && reserved.count(category) >= limits.type_checks;
    if kind_full {
        return Some(Wait::KindLimit);
    }
    if reserved.running.len() >= limits.heavy {
        return Some(Wait::CountLimit);
    }
    if room.pressure >= Pressure::Critical {
        return Some(Wait::Pressure);
    }
    let ceiling = limits.keep_free.map_or_else(
        || room.ceiling(),
        |keep| room.available.saturating_sub(keep),
    );
    if reserved.bytes + peak <= ceiling {
        None
    } else if reserved.bytes.saturating_sub(reserved.unseen) + peak <= ceiling {
        Some(Wait::Unseen)
    } else {
        Some(Wait::Memory)
    }
}

/// Whether a new test run would be held right now, with nobody ahead of it
/// in line: the "Full" a person sees.
pub fn is_full(room: &Room, reserved: &Reserved, limits: Limits) -> bool {
    let test = Category::TestRunner;
    decide(room, reserved, limits, true, test, test.default_peak()).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub limits: Limits,
    /// The longest any command waits. Keep it under the hook timeout in the
    /// agent's settings, or the agent kills the hook and runs the command.
    pub max_wait: Duration,
}

/// A held command checks for room this often, backing off to `MAX_POLL`.
const FIRST_POLL: Duration = Duration::from_millis(250);
const MAX_POLL: Duration = Duration::from_secs(1);

impl Default for Policy {
    fn default() -> Self {
        Policy {
            limits: Limits::default(),
            max_wait: Duration::from_secs(300),
        }
    }
}

impl Policy {
    /// The defaults, with `OVERHEAD_KEEP_FREE_MB` applied, as the app's
    /// Keep free setting writes it into the hook.
    pub fn from_env() -> Self {
        let mut policy = Policy::default();
        policy.limits.keep_free = std::env::var("OVERHEAD_KEEP_FREE_MB")
            .ok()
            .and_then(|mb| mb.parse::<u64>().ok())
            .map(|mb| mb * 1024 * 1024);
        // The stress harness shortens the wait to match its pretend clock.
        #[cfg(feature = "sim")]
        if let Some(secs) = std::env::var("OVERHEAD_MAX_WAIT_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
        {
            policy.max_wait = Duration::from_secs(secs);
        }
        policy
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    /// There was room, or nothing else heavy was running.
    Room,
    RunNow,
    /// The time limit passed while the machine was still short.
    TimeLimit,
    /// The hook was asked to exit, as when the agent's hook timeout passed.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldResult {
    pub release: Release,
    pub waited: Duration,
    /// How long it waited for each reason.
    pub reasons: HashMap<Wait, Duration>,
}

impl HoldResult {
    /// What the agent and the person see. Nothing when the command went
    /// straight through.
    pub fn message(&self, heavy: &Heavy) -> Option<String> {
        let secs = self.waited.as_secs();
        if secs == 0 && self.release == Release::Room {
            return None;
        }
        let waited = duration(secs.max(1));
        let label = heavy.label();
        Some(match self.release {
            Release::Room => {
                format!("Overhead held this {label} {waited} until there was room.")
            }
            Release::RunNow => {
                format!("Overhead held this {label} {waited}, then you chose Run now.")
            }
            Release::Interrupted => return None,
            Release::TimeLimit => format!(
                "Overhead held this {label} {waited}, then let it run because the machine is still short of memory."
            ),
        })
    }
}

/// Holds the calling command until it may run, coordinating with every
/// other hook through `ledger`.
pub fn hold(
    input: &HookInput,
    heavy: &Heavy,
    ledger: &Ledger,
    policy: Policy,
    interrupted: &AtomicBool,
) -> std::io::Result<HoldResult> {
    let started = Instant::now();
    let mut source = SystemSource::new().map_err(std::io::Error::other)?;
    let history = CommandHistory::load(ledger.dir());
    let me = std::process::id();
    let place = input.cwd.as_deref().map(crate::attribution::work_tree);
    let peak = predict(&history, place.as_deref(), heavy.category, &heavy.command);
    let mut poll = FIRST_POLL;
    let mut reasons: HashMap<Wait, Duration> = HashMap::new();

    loop {
        let procs = source.processes();
        let (room, memory) = measure(&procs, &mut source)?;
        let hook_start = procs
            .iter()
            .find(|p| p.pid == me)
            .map_or(0, |p| p.start_time);
        let (agent, agent_start) = agent_of(me, &procs);
        let now = now_ms();
        let waited = started.elapsed();

        let mut wait = None;
        let release = ledger.update(|state| {
            let reserved = prune(state, &procs, &memory, now);
            let release = if let Some(i) = state.run_now.iter().position(|pid| *pid == me) {
                state.run_now.remove(i);
                Some(Release::RunNow)
            } else if interrupted.load(Ordering::SeqCst) {
                // The agent gave up on the hook and runs the command anyway,
                // so it counts as running.
                Some(Release::Interrupted)
            } else if waited >= policy.max_wait {
                Some(Release::TimeLimit)
            } else {
                let since = state
                    .held
                    .iter()
                    .find(|w| w.hook == me)
                    .map_or(now, |w| w.since);
                let first = first_in_line(
                    &state.held,
                    (since, me),
                    heavy.category,
                    &reserved,
                    policy.limits,
                );
                match decide(&room, &reserved, policy.limits, first, heavy.category, peak) {
                    None => Some(Release::Room),
                    Some(why) => {
                        wait = Some(why);
                        None
                    }
                }
            };
            match release {
                Some(_) => {
                    state.held.retain(|w| w.hook != me);
                    state.running.push(Running {
                        hook: me,
                        agent,
                        agent_start,
                        command: heavy.command.clone(),
                        category: heavy.category,
                        peak,
                        admitted_at: now,
                        seen: false,
                    });
                }
                None if !state.held.iter().any(|w| w.hook == me) => {
                    state.held.push(Held {
                        hook: me,
                        hook_start,
                        agent,
                        command: heavy.command.clone(),
                        category: heavy.category,
                        since: now,
                    });
                }
                None => {}
            }
            release
        })?;
        if let Some(release) = release {
            return Ok(HoldResult {
                release,
                waited,
                reasons,
            });
        }
        if let Some(why) = wait {
            *reasons.entry(why).or_default() += poll;
        }
        std::thread::sleep(poll);
        poll = (poll * 3 / 2).min(MAX_POLL);
    }
}

/// Answers one PreToolUse event: holds a heavy Bash command until it may
/// run, then returns the JSON to print, if any. Light commands and other
/// tools return at once with nothing to print.
pub fn respond(stdin: &str, policy: Policy, interrupted: &AtomicBool) -> std::io::Result<Answer> {
    let none = Answer {
        output: None,
        held: None,
    };
    let Some(input) = HookInput::parse(stdin) else {
        return Ok(none);
    };
    if input.tool_name != "Bash" {
        return Ok(none);
    }
    let Some(heavy) = classify(&input.command) else {
        return Ok(none);
    };
    // Opened only now, so a light command never touches the disk.
    let dir = Ledger::default_dir().ok_or_else(|| std::io::Error::other("no home folder"))?;
    let held = hold(&input, &heavy, &Ledger::open(dir)?, policy, interrupted)?;
    let output = held.message(&heavy).map(|message| {
        serde_json::json!({
            "systemMessage": message,
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "additionalContext": message,
            },
        })
    });
    Ok(Answer {
        output,
        held: Some(held),
    })
}

/// What the hook prints, and how a heavy command was held.
pub struct Answer {
    /// The JSON for the agent, when there's something to say.
    pub output: Option<Value>,
    pub held: Option<HoldResult>,
}

/// The agent that ran the hook: the nearest ancestor that is one, since
/// the agent may start hooks through a shell that exits with them. Without
/// one, the hook's parent stands in.
fn agent_of(hook: Pid, procs: &[ProcessInfo]) -> (Pid, u64) {
    let by_pid: HashMap<Pid, &ProcessInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let parent = by_pid.get(&hook).and_then(|p| p.parent);
    let mut current = parent;
    for _ in 0..crate::attribution::MAX_DEPTH {
        let Some(p) = current.and_then(|pid| by_pid.get(&pid)) else {
            break;
        };
        if crate::attribution::agent_kind(p).is_some() {
            return (p.pid, p.start_time);
        }
        current = p.parent.filter(|next| *next != p.pid);
    }
    let parent = parent.and_then(|pid| by_pid.get(&pid));
    parent.map_or((0, 0), |p| (p.pid, p.start_time))
}

/// Room now, and each process's memory, from the table `source` just read.
/// Resident size overstates shared pages, which errs toward holding;
/// reading footprints for the whole table would be too slow for a hook.
pub fn measure(
    procs: &[ProcessInfo],
    source: &mut impl ProcessSource,
) -> std::io::Result<(Room, HashMap<Pid, u64>)> {
    let room = source
        .room()
        .ok_or_else(|| std::io::Error::other("can't read the machine's memory"))?;
    Ok((room, procs.iter().map(|p| (p.pid, p.memory)).collect()))
}

/// "3 min" from two minutes on, "40 s" below.
pub fn duration(secs: u64) -> String {
    if secs >= 120 {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Pressure;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn room(available: u64) -> Room {
        Room {
            total: 10 * GIB,
            available,
            swap_used: 0,
            pressure: Pressure::Normal,
        }
    }

    #[test]
    fn classifies_the_heavy_step() {
        let cases = [
            (
                "cd api && npx vitest run src/utils",
                Some(Category::TestRunner),
            ),
            (
                "timeout 600 npx tsc --noEmit 2>&1 | tail -20",
                Some(Category::TypeCheck),
            ),
            ("npx eslint . --fix", Some(Category::Build)),
            ("npm ci", Some(Category::PackageInstall)),
            (
                "cargo test --workspace --locked",
                Some(Category::TestRunner),
            ),
            ("git status && ls -la", None),
            ("npm run dev", None),
            ("echo 'vitest'", None),
        ];
        for (command, want) in cases {
            assert_eq!(classify(command).map(|h| h.category), want, "{command}");
        }
    }

    #[test]
    fn parses_claude_codes_hook_input() {
        let claude = r#"{"session_id":"s1","cwd":"/Users/dev/code/acme-api","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"npx vitest run"}}"#;
        let input = HookInput::parse(claude).expect("parses");
        assert_eq!(input.tool_name, "Bash");
        assert_eq!(input.command, "npx vitest run");
    }

    fn running(categories: &[Category], bytes: u64) -> Reserved {
        Reserved {
            bytes,
            unseen: 0,
            running: categories.to_vec(),
        }
    }

    #[test]
    fn never_holds_when_nothing_heavy_runs() {
        let full = room(0);
        let idle = Reserved::default();
        let test = Category::TestRunner;
        let limits = Limits::default();
        assert_eq!(decide(&full, &idle, limits, true, test, 4 * GIB), None);
        // A later arrival waits behind the first in line.
        assert_eq!(
            decide(&full, &idle, limits, false, test, 4 * GIB),
            Some(Wait::Order)
        );
    }

    #[test]
    fn holds_at_the_count_limits() {
        let plenty = room(10 * GIB);
        let limits = Limits::default();
        let (test, check) = (Category::TestRunner, Category::TypeCheck);
        let two_tests = running(&[test, test], 0);
        assert_eq!(decide(&plenty, &two_tests, limits, true, test, GIB), None);
        let three_tests = running(&[test, test, test], 0);
        assert_eq!(
            decide(&plenty, &three_tests, limits, true, test, GIB),
            Some(Wait::KindLimit)
        );
        assert_eq!(
            decide(&plenty, &three_tests, limits, true, check, GIB),
            None
        );
        let one_check = running(&[check], 0);
        assert_eq!(
            decide(&plenty, &one_check, limits, true, check, GIB),
            Some(Wait::KindLimit)
        );
        let four = running(&[test, test, test, check], 0);
        assert_eq!(
            decide(&plenty, &four, limits, true, Category::Build, GIB),
            Some(Wait::CountLimit)
        );
    }

    #[test]
    fn holds_until_the_peak_fits_under_the_ceiling() {
        let limits = Limits::default();
        let test = Category::TestRunner;
        let busy = running(&[test], GIB);
        // 10 GiB machine with 6 GiB available: the ceiling is 3.5 GiB.
        let room6 = room(6 * GIB);
        assert_eq!(decide(&room6, &busy, limits, true, test, 2 * GIB), None);
        assert_eq!(
            decide(&room6, &busy, limits, true, test, 3 * GIB),
            Some(Wait::Memory)
        );
        // Keeping 2 GiB free instead of a quarter raises the ceiling to 4 GiB.
        let keep_two = Limits {
            keep_free: Some(2 * GIB),
            ..limits
        };
        assert_eq!(decide(&room6, &busy, keep_two, true, test, 3 * GIB), None);
        let mut critical = room(9 * GIB);
        critical.pressure = Pressure::Critical;
        assert_eq!(
            decide(&critical, &busy, limits, true, test, GIB),
            Some(Wait::Pressure)
        );
    }

    #[test]
    fn a_wait_caused_by_commands_not_started_yet_says_so() {
        let limits = Limits::default();
        let test = Category::TestRunner;
        // 1 GiB of the reservation is for a command whose processes haven't
        // shown up; without it the new one would fit.
        let mut busy = running(&[test], 2 * GIB);
        busy.unseen = GIB;
        assert_eq!(
            decide(&room(6 * GIB), &busy, limits, true, test, 2 * GIB),
            Some(Wait::Unseen)
        );
    }

    fn waiter(hook: Pid, since: u64, category: Category) -> Held {
        Held {
            hook,
            hook_start: 0,
            agent: 1,
            command: String::new(),
            category,
            since,
        }
    }

    #[test]
    fn a_waiter_held_by_its_own_kind_lets_other_kinds_pass() {
        let limits = Limits::default();
        let (test, check) = (Category::TestRunner, Category::TypeCheck);
        let waiting = [waiter(10, 1, check), waiter(11, 2, test)];
        // A type-check runs, so the waiting one is held by its own limit.
        let one_check = running(&[check], 0);
        assert!(first_in_line(&waiting, (2, 11), test, &one_check, limits));
        assert!(!first_in_line(&waiting, (3, 12), check, &one_check, limits));
        // Nothing runs: the type-check waits only for its turn, and goes first.
        assert!(!first_in_line(
            &waiting,
            (2, 11),
            test,
            &Reserved::default(),
            limits
        ));
        // Ties go to the lower pid.
        let tie = [waiter(20, 5, test), waiter(21, 5, test)];
        assert!(first_in_line(
            &tie,
            (5, 20),
            test,
            &Reserved::default(),
            limits
        ));
        assert!(!first_in_line(
            &tie,
            (5, 21),
            test,
            &Reserved::default(),
            limits
        ));
    }

    #[test]
    fn predicts_from_this_command_then_its_kind_here_then_the_default() {
        use crate::commands::{CommandHistory, CommandStats};
        let stat = |place: &str, command: &str, category, peak| CommandStats {
            place: PathBuf::from(place),
            command: command.into(),
            category,
            last_peak_memory: peak,
            last_run: 0,
        };
        let test = Category::TestRunner;
        let history = CommandHistory::with_stats([
            stat("/w/a", "vitest run utils", test, 3 * GIB),
            stat("/w/a", "vitest run api", test, GIB),
            stat("/w/a", "vitest run db", test, 2 * GIB),
            stat("/w/b", "vitest run big", test, 9 * GIB),
        ]);
        let here = Some(Path::new("/w/a"));
        assert_eq!(predict(&history, here, test, "vitest run utils"), 3 * GIB);
        // The median of this work tree's test runs.
        assert_eq!(predict(&history, here, test, "vitest run new"), 2 * GIB);
        // Another work tree's figures don't carry over.
        assert_eq!(
            predict(&history, Some(Path::new("/w/c")), test, "vitest run big"),
            test.default_peak()
        );
    }

    #[test]
    fn full_means_a_new_test_run_would_wait() {
        let limits = Limits::default();
        let test = Category::TestRunner;
        assert!(!is_full(&room(9 * GIB), &Reserved::default(), limits));
        assert!(!is_full(&room(9 * GIB), &running(&[test], 0), limits));
        assert!(is_full(
            &room(9 * GIB),
            &running(&[test, test, test], 0),
            limits
        ));
        assert!(is_full(&room(3 * GIB), &running(&[test], GIB), limits));
    }

    #[test]
    fn messages_name_the_wait() {
        let heavy = classify("npx vitest run").expect("heavy");
        let held = |secs, release| HoldResult {
            reasons: HashMap::new(),
            release,
            waited: Duration::from_secs(secs),
        };
        assert_eq!(held(0, Release::Room).message(&heavy), None);
        assert_eq!(
            held(40, Release::Room).message(&heavy).as_deref(),
            Some("Overhead held this test run 40 s until there was room.")
        );
        assert_eq!(
            held(300, Release::TimeLimit).message(&heavy).as_deref(),
            Some(
                "Overhead held this test run 5 min, then let it run because the machine is still short of memory."
            )
        );
    }
}
