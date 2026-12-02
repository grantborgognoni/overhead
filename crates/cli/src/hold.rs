//! The hold: the PreToolUse hook, the queue and Run now.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use overhead_core::ProcessSource;
use overhead_core::hold::{self, Policy, Reserved};
use overhead_core::ledger::{Ledger, State};
use overhead_core::process::Pid;
use overhead_core::room::Room;
use overhead_core::system::SystemSource;

use crate::outln;
use crate::print::{bytes, command_line, duration};

pub fn ledger() -> anyhow::Result<Ledger> {
    let dir =
        Ledger::default_dir().ok_or_else(|| anyhow::anyhow!("no home folder to keep state in"))?;
    Ok(Ledger::open(dir)?)
}

/// Runs as a Claude Code PreToolUse hook for Bash. It never fails the
/// tool call: on any error the command runs as if Overhead weren't there.
pub fn run_hook() -> anyhow::Result<()> {
    if let Err(e) = hook_inner() {
        eprintln!("overhead: {e:#}");
    }
    Ok(())
}

fn hook_inner() -> anyhow::Result<()> {
    let mut stdin = String::new();
    std::io::stdin().read_to_string(&mut stdin)?;
    // Claude Code ends a hook that outlasts its timeout with SIGTERM. The
    // hold then records its command as running before it exits.
    let interrupted = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupted);
    ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))?;
    let answer = hold::respond(&stdin, Policy::from_env(), &interrupted)?;
    if let Some(output) = answer.output {
        writeln!(std::io::stdout(), "{output}")?;
    }
    // Why it waited, on standard error, which the agent doesn't see.
    if let Some(held) = answer.held.filter(|h| h.waited.as_secs() > 0) {
        let mut reasons: Vec<_> = held.reasons.into_iter().collect();
        reasons.sort_by_key(|(_, d)| std::cmp::Reverse(*d));
        let parts: Vec<String> = reasons
            .iter()
            .map(|(why, d)| format!("{} {:.1} s", wait_label(*why), d.as_secs_f64()))
            .collect();
        eprintln!(
            "overhead: waited {:.1} s: {}",
            held.waited.as_secs_f64(),
            parts.join(", ")
        );
    }
    Ok(())
}

fn wait_label(why: hold::Wait) -> &'static str {
    match why {
        hold::Wait::Order => "order",
        hold::Wait::KindLimit => "kind limit",
        hold::Wait::CountLimit => "count limit",
        hold::Wait::Pressure => "pressure",
        hold::Wait::Memory => "memory floor",
        hold::Wait::Unseen => "unseen reservations",
    }
}

/// Lets a held command run whatever the room.
pub fn run_now(hook: Pid) -> anyhow::Result<()> {
    let found = ledger()?.update(|state| {
        let waiting = state.held.iter().any(|w| w.hook == hook);
        if waiting && !state.run_now.contains(&hook) {
            state.run_now.push(hook);
        }
        waiting
    })?;
    if found {
        outln!("Command {hook} will run within 2 seconds.");
        Ok(())
    } else {
        anyhow::bail!("no waiting command has the id {hook}; `overhead queue` lists them")
    }
}

pub fn print_queue(json: bool) -> anyhow::Result<()> {
    let (state, _) = pruned_state()?;
    if json {
        return crate::print::print_json(&state);
    }
    let now = hold::now_ms();
    if state.held.is_empty() && state.running.is_empty() && state.paused.is_empty() {
        outln!("Nothing is waiting, running or paused.");
        return Ok(());
    }
    for w in &state.held {
        outln!(
            "waiting  {:>7}  {}  for {}",
            w.hook,
            w.command,
            duration(now.saturating_sub(w.since) / 1000)
        );
    }
    for a in &state.running {
        outln!(
            "running  {:>7}  {}  for {}",
            a.hook,
            a.command,
            duration(now.saturating_sub(a.admitted_at) / 1000)
        );
    }
    for p in &state.paused {
        outln!(
            "paused   {:>7}  {}  ({})",
            p.id,
            command_line(&p.command, "?", 50),
            p.reason
        );
    }
    if !state.held.is_empty() {
        outln!("\nRun one now with `overhead run-now <id>`.");
    }
    Ok(())
}

/// The ledger with finished commands dropped, without saving, and what
/// the commands still running have reserved.
fn pruned_state() -> anyhow::Result<(State, Reserved)> {
    // Reading never creates the folder; nothing has been held without it.
    let exists = Ledger::default_dir().is_some_and(|dir| dir.exists());
    let mut state = if exists {
        ledger()?.read()?
    } else {
        State::default()
    };
    let mut source = SystemSource::new()?;
    let procs = source.processes();
    let (_, memory) = hold::measure(&procs, &mut source)?;
    let reserved = hold::prune(&mut state, &procs, &memory, hold::now_ms());
    Ok((state, reserved))
}

/// Free memory, and "Full" when a new test run would be held.
pub fn status_line(room: &Room) -> anyhow::Result<String> {
    let (_, reserved) = pruned_state()?;
    let full = hold::is_full(room, &reserved, Policy::from_env().limits);
    Ok(format!(
        "{} free of {}.{}",
        bytes(room.available),
        bytes(room.total),
        if full {
            " Full: new heavy commands wait."
        } else {
            ""
        }
    ))
}
