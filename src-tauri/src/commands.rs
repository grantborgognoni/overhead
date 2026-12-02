//! The commands the windows call. Each is a thin call into the engine:
//! the plan, apply, the ledger, pause and resume.

use std::sync::Arc;

use overhead_core::hold::now_ms;
use overhead_core::pause;
use overhead_core::process::Pid;
use overhead_core::reclaim::{self, ApplyOptions, Outcome, PlanRequest};
use overhead_core::system::SystemSource;
use overhead_core::timeline::Timeline;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;

use crate::claude::hook_command;
use crate::clear::{self, ClearSheet, TargetKey};
use crate::error::{CmdResult, fail};
use crate::owners;
use crate::settings::keep_free_options;
use crate::state::AppState;
use crate::timeline::{self, TimelineView};
use crate::view::View;

type AppStateRef<'a> = State<'a, Arc<AppState>>;

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AppInfo {
    pub version: String,
    pub demo: bool,
}

#[tauri::command]
#[specta::specta]
pub fn app_info(state: AppStateRef) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        demo: state.demo,
    }
}

/// The latest view, or nothing before the first sample.
#[tauri::command]
#[specta::specta]
pub fn view(state: AppStateRef) -> Option<View> {
    state.latest().view.clone()
}

/// The machine's memory right now, cheap enough to show before the first
/// sample.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct RoomNow {
    pub total: u64,
    pub available: u64,
}

#[tauri::command]
#[specta::specta]
pub fn room() -> Option<RoomNow> {
    overhead_core::system::room().ok().map(|r| RoomNow {
        total: r.total,
        available: r.available,
    })
}

/// Lets a held command run now. The hook sees it within two seconds.
#[tauri::command]
#[specta::specta]
pub fn run_now(state: AppStateRef, id: Pid) -> CmdResult<()> {
    let found = state.ledger.update(|s| {
        let waiting = s.held.iter().any(|w| w.hook == id);
        if waiting && !s.run_now.contains(&id) {
            s.run_now.push(id);
        }
        waiting
    })?;
    if found {
        Ok(())
    } else {
        fail("That command isn't waiting anymore.")
    }
}

/// Resumes a paused command, or with `stop` ends it.
#[tauri::command]
#[specta::specta]
pub fn settle_paused(state: AppStateRef, id: Pid, stop: bool) -> CmdResult<()> {
    let settled = match pause::newest(&state.ledger, id)? {
        Some(key) => pause::settle(&state.ledger, &mut SystemSource::new()?, key, stop)?,
        None => None,
    };
    let Some(settled) = settled else {
        return fail("That command isn't paused anymore.");
    };
    if settled.failed > 0 {
        return fail(if stop {
            "Some processes couldn't be stopped. They stay paused."
        } else {
            "Some processes couldn't be resumed. They stay paused."
        });
    }
    Ok(())
}

/// The default plan for the latest sample, grouped for the Clear sheet.
#[tauri::command]
#[specta::specta]
pub fn clear_sheet(state: AppStateRef) -> CmdResult<ClearSheet> {
    let latest = state.latest();
    let Some(snapshot) = latest.snapshot.as_ref() else {
        return Ok(ClearSheet { groups: Vec::new() });
    };
    let plan = reclaim::plan(snapshot, &PlanRequest::default());
    let pids: Vec<Pid> = plan
        .selected
        .iter()
        .chain(&plan.offered)
        .map(|t| t.pid)
        .collect();
    Ok(clear::sheet(snapshot, &plan, &owners::foreign(&pids)))
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct Cleared {
    /// How much available memory went up, measured.
    pub freed: u64,
    pub stopped: u32,
    /// Picked but still running, or not permitted.
    pub failed: u32,
}

/// Stops the picked processes. Only what the engine's plan still holds for
/// the latest sample is stopped, each checked against its start time.
#[tauri::command]
#[specta::specta]
pub async fn clear(state: AppStateRef<'_>, targets: Vec<TargetKey>) -> CmdResult<Cleared> {
    let asked = targets.len() as u32;
    let picked = {
        let latest = state.latest();
        let Some(snapshot) = latest.snapshot.as_ref() else {
            return fail("Overhead hasn't sampled the machine yet.");
        };
        let plan = reclaim::plan(snapshot, &PlanRequest::default());
        let pids: Vec<Pid> = targets.iter().map(|t| t.pid).collect();
        clear::picked(&plan, &targets, &owners::foreign(&pids))
    };
    let report = tauri::async_runtime::spawn_blocking(move || -> std::io::Result<_> {
        Ok(reclaim::apply(
            &picked,
            &mut SystemSource::new()?,
            ApplyOptions::default(),
        ))
    })
    .await
    .map_err(|e| crate::error::CommandError {
        message: e.to_string(),
    })??;
    let gone = |o: &Outcome| matches!(o, Outcome::Stopped | Outcome::Killed | Outcome::AlreadyGone);
    let stopped = report.results.iter().filter(|r| gone(&r.outcome)).count() as u32;
    Ok(Cleared {
        freed: report
            .available_after
            .saturating_sub(report.available_before),
        stopped,
        // Picked processes the fresh plan no longer holds weren't stopped either.
        failed: asked.saturating_sub(stopped),
    })
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct SettingsView {
    pub holding: bool,
    pub keep_free: u64,
    pub keep_free_options: Vec<u64>,
    pub pause_runaways: bool,
    pub open_at_login: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "setting", content = "value", rename_all = "snake_case")]
pub enum Change {
    Holding(bool),
    KeepFree(u64),
    PauseRunaways(bool),
    OpenAtLogin(bool),
}

#[tauri::command]
#[specta::specta]
pub fn settings(app: AppHandle, state: AppStateRef) -> SettingsView {
    let s = state.settings();
    SettingsView {
        holding: state.holding(),
        keep_free: s.keep_free(state.total_memory()),
        keep_free_options: keep_free_options(state.total_memory()),
        pause_runaways: s.pause_runaways,
        open_at_login: app.autolaunch().is_enabled().unwrap_or(false),
    }
}

#[tauri::command]
#[specta::specta]
pub fn change_setting(
    app: AppHandle,
    state: AppStateRef,
    change: Change,
) -> CmdResult<SettingsView> {
    let mut s = state.settings();
    let Some(claude) = state.claude.as_ref() else {
        return fail("There's no home folder to find Claude Code's settings in.");
    };
    let install = |keep_free: u64| claude.install(&hook_command(&state.exe, keep_free));
    match change {
        Change::Holding(true) => {
            install(s.keep_free(state.total_memory()))?;
            state.refresh_holding();
        }
        Change::Holding(false) => {
            claude.uninstall()?;
            state.refresh_holding();
        }
        Change::KeepFree(bytes) => {
            s.keep_free = Some(bytes);
            if state.holding() {
                install(bytes)?;
            }
            state.save_settings(s)?;
        }
        Change::PauseRunaways(on) => {
            s.pause_runaways = on;
            state.save_settings(s)?;
            if !on {
                crate::engine::resume_everything(&state);
            }
        }
        Change::OpenAtLogin(on) => {
            let launch = app.autolaunch();
            let done = if on {
                launch.enable()
            } else {
                launch.disable()
            };
            if let Err(e) = done {
                return fail(e.to_string());
            }
        }
    }
    Ok(settings(app.clone(), state))
}

/// The last ten minutes of the timeline.
#[tauri::command]
#[specta::specta]
pub fn timeline(state: AppStateRef) -> CmdResult<TimelineView> {
    let since = now_ms().saturating_sub(10 * 60 * 1000);
    let entries = Timeline::new(state.ledger.dir()).read_since(since)?;
    // Pauses still in place, and ones already resumed or stopped.
    let mut paused = Timeline::new(state.ledger.dir()).pauses_since(since)?;
    for p in state.ledger.read()?.paused {
        if !paused
            .iter()
            .any(|q| (q.id, q.root_start, q.at) == (p.id, p.root_start, p.at))
        {
            paused.push(p);
        }
    }
    Ok(timeline::build(&entries, state.total_memory(), &paused))
}

#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Win {
    Main,
    Settings,
    Timeline,
}

#[tauri::command]
#[specta::specta]
pub fn open_window(app: AppHandle, window: Win) -> CmdResult<()> {
    if let Some(popover) = app.get_webview_window("tray") {
        popover.hide()?;
    }
    let (label, title, size) = match window {
        Win::Main => ("main", "Overhead", (1000.0, 640.0)),
        Win::Settings => ("settings", "Settings", (440.0, 250.0)),
        Win::Timeline => ("timeline", "Timeline", (820.0, 560.0)),
    };
    let existing = app.get_webview_window(label);
    let window = match existing {
        Some(window) => window,
        None => {
            let builder = WebviewWindowBuilder::new(&app, label, WebviewUrl::App(label.into()))
                .title(title)
                .inner_size(size.0, size.1)
                .resizable(label != "settings");
            #[cfg(target_os = "macos")]
            let builder = builder
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                .traffic_light_position(tauri::LogicalPosition::new(20.0, 22.0));
            builder.build()?
        }
    };
    window.show()?;
    window.unminimize()?;
    window.set_focus()?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
