//! The one long-lived sampler. Every second it samples the machine, pauses
//! runaways when that's on, keeps the timeline, and sends the windows a new
//! view.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use overhead_core::Sampler;
use overhead_core::attribution::SessionId;
use overhead_core::commands::CommandHistory;
use overhead_core::hold::{self, Limits, Reserved};
use overhead_core::pause::{self, Pauser};
use overhead_core::process::ProcessSource;
use overhead_core::reclaim::{self, PlanRequest};
use overhead_core::system::SystemSource;
use overhead_core::timeline::{Entry, Timeline};
use overhead_core::titles::Titles;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event;

use crate::state::AppState;
use crate::view::{self, Inputs, View};

const TICK: Duration = Duration::from_secs(1);
const TIMELINE_EVERY_MS: u64 = 10_000;
const SAVE_EVERY: u32 = 10;
const HOLDING_EVERY: u32 = 5;

/// A new view for the windows.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
pub struct Updated(pub View);

pub fn spawn(app: AppHandle, state: Arc<AppState>) {
    let handle = std::thread::Builder::new()
        .name("sampler".into())
        .spawn({
            let state = Arc::clone(&state);
            move || {
                if let Err(e) = run(&app, &state) {
                    eprintln!("overhead: the sampler stopped: {e}");
                }
            }
        })
        .ok();
    state.set_sampler(handle);
}

/// Logs what a resume-all couldn't resume.
pub fn resume_everything(state: &AppState) {
    let resumed =
        SystemSource::new().and_then(|mut control| pause::resume_all(&state.ledger, &mut control));
    match resumed {
        Ok((_, failed)) => failed
            .iter()
            .for_each(|f| eprintln!("overhead: couldn't resume {f}")),
        Err(e) => eprintln!("overhead: resuming paused commands: {e}"),
    }
}

fn run(app: &AppHandle, state: &AppState) -> std::io::Result<()> {
    let dir = state.ledger.dir().to_path_buf();
    let mut sampler = Sampler::system()?.with_commands(CommandHistory::load(&dir));
    let mut probe = SystemSource::new()?;
    let mut control = SystemSource::new()?;
    // Anything a previous run paused and never resumed, say after a crash.
    resume_everything(state);
    let mut pauser = Pauser::default().with_timeline(Timeline::new(&dir));
    let timeline = Timeline::new(&dir);
    let mut titles = Titles::new();
    let mut last_entry = 0;
    let mut tick = 0u32;

    while !state.stopping() {
        let snapshot = sampler.sample();
        let now = hold::now_ms();
        let settings = state.settings();

        // Pauses run out on time whether or not pausing is still on.
        let ticked = if settings.pause_runaways {
            pauser.tick(&snapshot, &state.ledger, &mut control, now, |_| true)
        } else {
            pause::expire(&state.ledger, &mut control, now)
        };
        match ticked {
            Ok(lines) => lines.iter().for_each(|line| eprintln!("overhead: {line}")),
            Err(e) => eprintln!("overhead: pausing: {e}"),
        }
        // A runaway's peak never feeds the costs the hold predicts from.
        if let Ok(ledger) = state.ledger.read() {
            for paused in ledger.paused {
                sampler.commands_mut().exclude(&paused.processes);
            }
        }
        // A failed write is logged; it never ends the sampler, which owns
        // the pauses.
        if now.saturating_sub(last_entry) >= TIMELINE_EVERY_MS {
            if let Err(e) = timeline.append(&Entry::from_snapshot(&snapshot)) {
                eprintln!("overhead: timeline: {e}");
            }
            last_entry = now;
        }
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(SAVE_EVERY)
            && let Err(e) = sampler.commands().save(&dir)
        {
            eprintln!("overhead: command history: {e}");
        }
        // Someone may edit Claude Code's settings by hand.
        if tick.is_multiple_of(HOLDING_EVERY) {
            state.refresh_holding();
        }
        let holding = state.holding();

        // Finished commands are dropped from the ledger every second, so a
        // reservation ends as soon as its command exits.
        let mut ledger = state.ledger.read().unwrap_or_else(|e| {
            eprintln!("overhead: ledger: {e}");
            Default::default()
        });
        let mut room = snapshot.machine.clone();
        let mut reserved = Reserved::default();
        if !ledger.running.is_empty() || !ledger.held.is_empty() {
            let procs = probe.processes();
            match hold::measure(&procs, &mut probe) {
                Ok((measured, memory)) => {
                    let pruned = state.ledger.update(|s| {
                        let reserved = hold::prune(s, &procs, &memory, now);
                        (s.clone(), reserved)
                    });
                    match pruned {
                        Ok((state_now, r)) => {
                            ledger = state_now;
                            reserved = r;
                        }
                        Err(e) => eprintln!("overhead: ledger: {e}"),
                    }
                    room = Some(measured);
                }
                Err(e) => eprintln!("overhead: room: {e}"),
            }
        }
        let mut limits = Limits::default();
        let total = room.as_ref().map_or(0, |r| r.total);
        limits.keep_free = Some(settings.keep_free(total));
        let full = room
            .as_ref()
            .is_some_and(|r| hold::is_full(r, &reserved, limits));

        let named: HashMap<SessionId, String> = snapshot
            .sessions
            .iter()
            .filter_map(|s| Some((s.session.id.clone(), titles.title(&s.session)?)))
            .collect();
        titles.retain(
            &snapshot
                .sessions
                .iter()
                .map(|s| &s.session.id)
                .collect::<Vec<_>>(),
        );

        let plan = reclaim::plan(&snapshot, &PlanRequest::default());
        let view = view::build(&Inputs {
            snapshot: &snapshot,
            plan: &plan,
            ledger: &ledger,
            full,
            holding,
            titles: &named,
        });
        crate::tray::set_title(app, &view);
        Updated(view.clone()).emit(app).ok();
        state.publish(snapshot, view);
        std::thread::sleep(TICK);
    }
    Ok(())
}
