//! The watcher: samples every second, pauses runaways, learns what commands
//! cost and keeps the timeline.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use overhead_core::ProcessSource;
use overhead_core::Sampler;
use overhead_core::commands::CommandHistory;
use overhead_core::hold::{self, now_ms};
use overhead_core::ledger::Ledger;
use overhead_core::pause::{self, Pauser};
use overhead_core::process::Pid;
use overhead_core::room::Pressure;
use overhead_core::system::SystemSource;
use overhead_core::timeline::{Entry, Timeline};

use crate::hold::ledger;
use crate::outln;
use crate::print::bytes;

pub struct Options {
    pub pause: bool,
}

const INTERVAL: Duration = Duration::from_secs(1);

const TIMELINE_EVERY_MS: u64 = 10_000;
const SAVE_EVERY: u32 = 10;

/// Runs until interrupted. Everything it paused is resumed when it starts
/// and when it gets SIGINT, SIGTERM or SIGHUP, and an error in one tick is
/// logged without ending the watch.
pub fn watch(options: &Options) -> anyhow::Result<()> {
    let ledger = ledger()?;
    let mut control = SystemSource::new()?;
    let (resumed, failed) = pause::resume_all(&ledger, &mut control)?;
    if resumed > 0 {
        eprintln!("overhead: resumed {resumed} processes paused before this watch started");
    }
    for f in failed {
        eprintln!("overhead: couldn't resume {f}");
    }
    let stopping = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stopping);
    ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))?;

    let mut sampler = Sampler::system()?.with_commands(CommandHistory::load(ledger.dir()));
    let mut pauser = Pauser::default().with_timeline(Timeline::new(ledger.dir()));
    let timeline = Timeline::new(ledger.dir());
    let mut last_entry = 0;
    let mut tick = 0u32;
    while !stopping.load(Ordering::SeqCst) {
        let result = once(
            options,
            &ledger,
            &mut sampler,
            &mut pauser,
            &mut control,
            &timeline,
            &mut last_entry,
            tick,
        );
        if let Err(e) = result {
            eprintln!("overhead: {e}");
        }
        tick = tick.wrapping_add(1);
        std::thread::sleep(INTERVAL);
    }
    let (resumed, failed) = pause::resume_all(&ledger, &mut control)?;
    eprintln!("overhead: stopped watching; resumed {resumed} paused processes");
    for f in failed {
        eprintln!("overhead: couldn't resume {f}");
    }
    sampler.commands().save(ledger.dir())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn once(
    options: &Options,
    ledger: &Ledger,
    sampler: &mut Sampler<SystemSource>,
    pauser: &mut Pauser,
    control: &mut SystemSource,
    timeline: &Timeline,
    last_entry: &mut u64,
    tick: u32,
) -> anyhow::Result<()> {
    let snapshot = sampler.sample();
    let now = now_ms();
    if options.pause {
        for line in pauser.tick(&snapshot, ledger, control, now, |_| true)? {
            println!("{line}");
        }
        for paused in ledger.read()?.paused {
            sampler.commands_mut().exclude(&paused.processes);
        }
    }
    // Seeing let-through commands every second ends each reservation as
    // soon as its command exits, even one too short for a hook to see.
    let state = ledger.read()?;
    if !state.running.is_empty() || !state.held.is_empty() {
        let procs = control.processes();
        let (_, memory) = hold::measure(&procs, control)?;
        ledger.update(|s| hold::prune(s, &procs, &memory, now))?;
    }
    if now.saturating_sub(*last_entry) >= TIMELINE_EVERY_MS {
        timeline.append(&Entry::from_snapshot(&snapshot))?;
        *last_entry = now;
    }
    if tick.is_multiple_of(SAVE_EVERY) {
        sampler.commands().save(ledger.dir())?;
    }
    Ok(())
}

/// Resumes or stops a paused command, by the pid of its top process.
pub fn settle(id: Pid, stop: bool) -> anyhow::Result<()> {
    let ledger = ledger()?;
    let key = pause::newest(&ledger, id)?;
    let settled = match key {
        Some(key) => pause::settle(&ledger, &mut SystemSource::new()?, key, stop)?,
        None => None,
    };
    let Some(settled) = settled else {
        anyhow::bail!("nothing paused has the id {id}; `overhead queue` lists paused commands");
    };
    let verb = if stop { "Stopped" } else { "Resumed" };
    outln!(
        "{verb} {} {}. {} had already exited.",
        settled.done,
        crate::print::plural(settled.done, "process"),
        settled.gone
    );
    if settled.failed > 0 {
        anyhow::bail!(
            "{} {} couldn't be signaled; they stay paused",
            settled.failed,
            crate::print::plural(settled.failed, "process")
        );
    }
    Ok(())
}

pub fn print_timeline(minutes: u64, json: bool) -> anyhow::Result<()> {
    let now = now_ms();
    let entries =
        Timeline::new(ledger()?.dir()).read_since(now.saturating_sub(minutes * 60_000))?;
    if json {
        return crate::print::print_json(&entries);
    }
    if entries.is_empty() {
        outln!("No timeline yet. `overhead watch` records one.");
    }
    for e in &entries {
        let ago = now.saturating_sub(e.at) / 1000;
        let free = e.available.map_or_else(|| "?".to_owned(), bytes);
        let top: Vec<String> = e
            .top
            .iter()
            .take(3)
            .map(|p| format!("{} {}", p.name, bytes(p.memory)))
            .collect();
        let pressure = match e.pressure {
            Some(Pressure::Critical) => "critical",
            Some(Pressure::Warning) => "warning",
            _ => "normal",
        };
        let swap = e.swap_used.map_or_else(|| "?".to_owned(), bytes);
        outln!(
            "{:>3}m{:02}s ago  {free} free, pressure {pressure}, {swap} swap  {} sessions  {}",
            ago / 60,
            ago % 60,
            e.sessions.len(),
            top.join(", ")
        );
    }
    Ok(())
}
