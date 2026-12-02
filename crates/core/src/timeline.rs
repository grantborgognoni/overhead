//! A short, bounded record of what was running, kept on disk so it survives
//! the freeze or reboot it's meant to explain.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::ledger::Paused;
use crate::process::{Agent, Pid};
use crate::room::Pressure;
use crate::snapshot::Snapshot;

/// About two hours of entries at one every 10 seconds.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const TOP: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Entry {
    /// Unix milliseconds.
    pub at: u64,
    pub available: Option<u64>,
    pub pressure: Option<Pressure>,
    pub swap_used: Option<u64>,
    pub sessions: Vec<SessionEntry>,
    /// The processes using the most memory.
    pub top: Vec<ProcessEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionEntry {
    pub id: String,
    pub agent: Agent,
    pub workspace: Option<PathBuf>,
    pub alive: bool,
    pub memory: u64,
    pub cpu_percent: f32,
    pub processes: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProcessEntry {
    pub pid: Pid,
    pub name: String,
    pub category: Category,
    pub memory: u64,
    pub cpu_percent: f32,
    pub session: String,
}

impl Entry {
    pub fn from_snapshot(snapshot: &Snapshot) -> Self {
        let mut top: Vec<ProcessEntry> = snapshot
            .sessions
            .iter()
            .flat_map(|s| {
                s.processes.iter().map(|p| ProcessEntry {
                    pid: p.pid,
                    name: p.name.clone(),
                    category: p.category,
                    memory: p.memory,
                    cpu_percent: p.cpu_percent,
                    session: s.session.id.0.clone(),
                })
            })
            .collect();
        top.sort_by_key(|p| std::cmp::Reverse(p.memory));
        top.truncate(TOP);
        Entry {
            at: snapshot.taken_at,
            available: snapshot.machine.as_ref().map(|m| m.available),
            pressure: snapshot.machine.as_ref().map(|m| m.pressure),
            swap_used: snapshot.machine.as_ref().map(|m| m.swap_used),
            sessions: snapshot
                .sessions
                .iter()
                .map(|s| SessionEntry {
                    id: s.session.id.0.clone(),
                    agent: s.session.agent,
                    workspace: s.session.workspace.clone(),
                    alive: s.session.alive,
                    memory: s.usage.memory,
                    cpu_percent: s.usage.cpu_percent,
                    processes: s.usage.processes,
                })
                .collect(),
            top,
        }
    }
}

pub struct Timeline {
    path: PathBuf,
    pauses: PathBuf,
}

impl Timeline {
    pub fn new(dir: &Path) -> Self {
        Timeline {
            path: dir.join("timeline.jsonl"),
            pauses: dir.join("pauses.jsonl"),
        }
    }

    /// Notes a pause, so the timeline still shows it after Resume or Stop.
    pub fn append_pause(&self, paused: &Paused) -> io::Result<()> {
        append_line(&self.pauses, paused)
    }

    /// Pauses noted at or after `since` (Unix milliseconds).
    pub fn pauses_since(&self, since: u64) -> io::Result<Vec<Paused>> {
        Ok(read_lines::<Paused>(&self.pauses)?
            .into_iter()
            .filter(|p| p.at >= since)
            .collect())
    }

    /// Adds an entry. Once the file passes its limit, the older half goes.
    pub fn append(&self, entry: &Entry) -> io::Result<()> {
        append_line(&self.path, entry)
    }

    /// Entries at or after `since` (Unix milliseconds), oldest first. A line
    /// cut short by a crash is skipped.
    pub fn read_since(&self, since: u64) -> io::Result<Vec<Entry>> {
        Ok(read_lines::<Entry>(&self.path)?
            .into_iter()
            .filter(|e| e.at >= since)
            .collect())
    }
}

fn append_line(path: &Path, item: &impl Serialize) -> io::Result<()> {
    // Its own lock, so the app and a watcher never rotate at once.
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let mut line = Vec::new();
    // A crash can leave a line without its newline; start a fresh one.
    let len = file.metadata()?.len();
    if len > 0 {
        let mut last = [0u8];
        file.seek(SeekFrom::Start(len - 1))?;
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            line.push(b'\n');
        }
    }
    line.extend(serde_json::to_vec(item).map_err(io::Error::other)?);
    line.push(b'\n');
    file.write_all(&line)?;
    file.sync_data()?;
    if file.metadata()?.len() > MAX_BYTES {
        let text = fs::read(path)?;
        let half = text.len() / 2;
        let cut = text[half..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(text.len(), |i| half + i + 1);
        let tmp = path.with_extension("jsonl.tmp");
        fs::write(&tmp, &text[cut..])?;
        fs::rename(tmp, path)?;
    }
    lock.unlock()
}

fn read_lines<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: u64) -> Entry {
        Entry {
            at,
            available: Some(1),
            pressure: Some(Pressure::Normal),
            swap_used: None,
            sessions: Vec::new(),
            top: Vec::new(),
        }
    }

    #[test]
    fn keeps_recent_entries_and_skips_torn_lines() {
        let dir = std::env::temp_dir().join(format!("overhead-timeline-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let timeline = Timeline::new(&dir);
        for at in 0..5 {
            timeline.append(&entry(at)).expect("append");
        }
        OpenOptions::new()
            .append(true)
            .open(dir.join("timeline.jsonl"))
            .and_then(|mut f| f.write_all(b"{\"at\":9"))
            .expect("torn line");
        let read = timeline.read_since(3).expect("read");
        assert_eq!(read.iter().map(|e| e.at).collect::<Vec<_>>(), vec![3, 4]);
        // The next entry starts on a line of its own, so it survives.
        timeline
            .append(&entry(10))
            .expect("append after a torn line");
        let read = timeline.read_since(3).expect("read");
        assert_eq!(
            read.iter().map(|e| e.at).collect::<Vec<_>>(),
            vec![3, 4, 10]
        );
        fs::remove_dir_all(dir).expect("clean up");
    }
}
