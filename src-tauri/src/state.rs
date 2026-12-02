use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use overhead_core::Snapshot;
use overhead_core::ledger::Ledger;

use crate::claude::ClaudeSettings;
use crate::settings::AppSettings;
use crate::view::View;

pub struct AppState {
    pub ledger: Ledger,
    pub claude: Option<ClaudeSettings>,
    /// The binary Claude Code runs as the hook.
    pub exe: PathBuf,
    /// Set by `OVERHEAD_DEMO` in a development build: the windows show
    /// made-up data, and nothing samples or signals the machine.
    pub demo: bool,
    latest: Mutex<Latest>,
    settings: Mutex<AppSettings>,
    holding: AtomicBool,
    stopping: AtomicBool,
    sampler: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// The last sample and what the windows were shown for it.
#[derive(Default)]
pub struct Latest {
    pub snapshot: Option<Snapshot>,
    pub view: Option<View>,
}

impl AppState {
    pub fn new(ledger: Ledger, claude: Option<ClaudeSettings>, exe: PathBuf, demo: bool) -> Self {
        let settings = AppSettings::load(ledger.dir());
        let state = AppState {
            ledger,
            claude,
            exe,
            demo,
            latest: Mutex::default(),
            settings: Mutex::new(settings),
            holding: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            sampler: Mutex::new(None),
        };
        state.refresh_holding();
        state
    }

    pub fn latest(&self) -> MutexGuard<'_, Latest> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn publish(&self, snapshot: Snapshot, view: View) {
        *self.latest() = Latest {
            snapshot: Some(snapshot),
            view: Some(view),
        };
    }

    pub fn settings(&self) -> AppSettings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn save_settings(&self, settings: AppSettings) -> std::io::Result<()> {
        settings.save(self.ledger.dir())?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        Ok(())
    }

    pub fn set_sampler(&self, handle: Option<std::thread::JoinHandle<()>>) {
        *self.sampler.lock().unwrap_or_else(|e| e.into_inner()) = handle;
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    /// Ends the sampler thread and waits for it, so no pause lands after.
    pub fn stop_sampler(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let handle = self
            .sampler
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Whether the hook is in Claude Code's settings, as last read.
    pub fn holding(&self) -> bool {
        self.holding.load(Ordering::Relaxed)
    }

    /// Reads Claude Code's settings again, which someone may have edited.
    /// An unreadable file counts as off.
    pub fn refresh_holding(&self) -> bool {
        let on = self
            .claude
            .as_ref()
            .is_some_and(|c| c.installed().unwrap_or(false));
        self.holding.store(on, Ordering::Relaxed);
        on
    }

    /// The machine's memory, from the last sample.
    pub fn total_memory(&self) -> u64 {
        self.latest()
            .snapshot
            .as_ref()
            .and_then(|s| s.machine.as_ref())
            .map_or(0, |m| m.total)
    }
}
