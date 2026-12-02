//! What each kind of command has cost before, per work tree, so a command's
//! cost can be predicted before it starts.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::jobs::{Job, place};
use crate::process::Pid;

/// The cost of one command in one work tree, over its finished runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CommandStats {
    pub place: PathBuf,
    /// The normalized command, as [`crate::jobs::normalize`] writes it.
    pub command: String,
    pub category: Category,
    /// The peak of the most recent run, counting its descendants.
    pub last_peak_memory: u64,
    /// When the most recent run ended, in Unix seconds.
    #[serde(default)]
    pub last_run: u64,
}

const FILE: &str = "commands.json";
/// Enough for every command an agent runs across many repositories. The
/// least recently run goes first.
const MAX_COMMANDS: usize = 512;

#[derive(Debug)]
struct Running {
    key: (PathBuf, String),
    category: Category,
    last_seen: u64,
    peak: u64,
}

/// Follows running jobs and folds each into its command's stats when it ends.
/// The app persists [`CommandHistory::stats`] and seeds a new history with
/// [`CommandHistory::with_stats`].
#[derive(Debug, Default)]
pub struct CommandHistory {
    running: HashMap<(Pid, u64), Running>,
    stats: HashMap<(PathBuf, String), CommandStats>,
    /// Commands whose tree was paused. A runaway's peak says nothing about
    /// what its command normally costs, so it's never learned.
    excluded: HashSet<(Pid, u64)>,
}

impl CommandHistory {
    pub fn with_stats(stats: impl IntoIterator<Item = CommandStats>) -> Self {
        CommandHistory {
            running: HashMap::new(),
            excluded: HashSet::new(),
            stats: stats
                .into_iter()
                .map(|s| ((s.place.clone(), s.command.clone()), s))
                .collect(),
        }
    }

    /// Loads the history saved in `dir`, or an empty one.
    pub fn load(dir: &std::path::Path) -> Self {
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<CommandStats>>(&bytes).ok())
            .map(Self::with_stats)
            .unwrap_or_default()
    }

    /// Saves the finished runs to `dir`, replacing the file in one step.
    pub fn save(&self, dir: &std::path::Path) -> std::io::Result<()> {
        let stats: Vec<&CommandStats> = self.stats.values().collect();
        let tmp = dir.join(format!("{FILE}.tmp"));
        std::fs::write(
            &tmp,
            serde_json::to_vec(&stats).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, dir.join(FILE))
    }

    pub fn stats(&self) -> impl Iterator<Item = &CommandStats> {
        self.stats.values()
    }

    /// Updates running jobs from one sample at `now` (Unix seconds).
    pub(crate) fn observe(&mut self, jobs: &[Job], now: u64) {
        let mut seen = HashSet::with_capacity(jobs.len());
        for job in jobs {
            let Some(place) = place(job) else { continue };
            let id = (job.pid, job.start_time);
            seen.insert(id);
            let running = self.running.entry(id).or_insert_with(|| Running {
                key: (place.to_path_buf(), job.command.clone()),
                category: job.category,
                last_seen: now,
                peak: 0,
            });
            running.last_seen = now;
            running.peak = running.peak.max(job.memory);
        }
        let ended: Vec<(Pid, u64)> = self
            .running
            .keys()
            .filter(|id| !seen.contains(*id))
            .copied()
            .collect();
        for id in ended {
            if let Some(run) = self.running.remove(&id)
                && !self.excluded.contains(&id)
            {
                self.finish(run);
            }
        }
        self.excluded.retain(|id| seen.contains(id));
    }

    /// Leaves out of the history any running command whose top process is
    /// among `processes`, as a paused tree's are.
    pub fn exclude(&mut self, processes: &[(Pid, u64)]) {
        self.excluded.extend(processes.iter().copied());
    }

    fn finish(&mut self, run: Running) {
        let stats = self
            .stats
            .entry(run.key.clone())
            .or_insert_with(|| CommandStats {
                place: run.key.0.clone(),
                command: run.key.1.clone(),
                category: run.category,
                last_peak_memory: 0,
                last_run: 0,
            });
        stats.last_peak_memory = run.peak;
        stats.last_run = run.last_seen;
        if self.stats.len() > MAX_COMMANDS {
            let oldest = self
                .stats
                .iter()
                .min_by_key(|(_, s)| s.last_run)
                .map(|(key, _)| key.clone());
            if let Some(key) = oldest {
                self.stats.remove(&key);
            }
        }
    }
}
