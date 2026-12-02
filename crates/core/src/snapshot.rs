//! What one sample of the machine reports. Every type serializes, so the app
//! can take a snapshot as is.

use std::path::PathBuf;

use serde::Serialize;

use crate::attribution::{Evidence, Session, SessionId};
use crate::category::Category;
use crate::process::{MemoryMetric, Pid};
use crate::room::Room;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Snapshot {
    /// Unix time in milliseconds.
    pub taken_at: u64,
    pub memory_metric: MemoryMetric,
    pub machine: Option<Room>,
    /// Sessions with the most memory first.
    pub sessions: Vec<SessionReport>,
    /// Totals across every session, largest first.
    pub categories: Vec<CategoryUsage>,
    pub duplicates: Vec<Duplicate>,
    pub total: Usage,
    /// Processes whose command line and directory couldn't be read, usually
    /// because another user owns them. Any of them could belong to a session,
    /// so the totals may be low when this is above zero.
    pub unreadable: usize,
    /// Processes whose honest memory figure couldn't be read, so their
    /// resident size stands in. It counts shared pages more than once.
    pub memory_fallbacks: usize,
}

impl Snapshot {
    pub fn session(&self, id: &SessionId) -> Option<&SessionReport> {
        self.sessions.iter().find(|s| &s.session.id == id)
    }

    pub fn process(&self, pid: Pid) -> Option<(&SessionReport, &ProcessReport)> {
        self.sessions
            .iter()
            .find_map(|s| Some((s, s.processes.iter().find(|p| p.pid == pid)?)))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Usage {
    pub memory: u64,
    /// Percent of one core, so a busy machine can pass 100.
    pub cpu_percent: f32,
    pub processes: usize,
}

impl Usage {
    pub(crate) fn add(&mut self, p: &ProcessReport) {
        self.memory += p.memory;
        self.cpu_percent += p.cpu_percent;
        self.processes += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct CategoryUsage {
    pub category: Category,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct SessionReport {
    pub session: Session,
    pub usage: Usage,
    pub categories: Vec<CategoryUsage>,
    /// Parents before their children.
    pub processes: Vec<ProcessReport>,
    /// Alive, with next to no CPU across its processes for five minutes.
    pub idle: bool,
    /// Unix milliseconds: when it went quiet, while it is idle.
    pub idle_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ProcessReport {
    pub pid: Pid,
    pub parent: Option<Pid>,
    /// Unix time in seconds.
    pub start_time: u64,
    pub name: String,
    pub cmd: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub category: Category,
    pub evidence: Evidence,
    pub memory: u64,
    pub cpu_percent: f32,
    pub ports: Vec<u16>,
    /// Its session's agent has ended.
    pub session_ended: bool,
    /// The default plan stops it: see [`crate::reclaim::plan`].
    pub stoppable: bool,
    /// A live agent runs somewhere below it, so nothing automatic touches it.
    pub hosts_agent: bool,
}

/// Several copies of the same work in one place.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Duplicate {
    pub category: Category,
    /// The work tree for repeated commands, the directory for dev servers.
    /// MCP servers are grouped across the machine, so theirs is empty.
    pub place: Option<PathBuf>,
    /// The normalized command the copies share. Dev servers are grouped by
    /// directory, so theirs is the kept copy's.
    pub command: String,
    pub keep: Instance,
    pub extras: Vec<Instance>,
}

/// One copy: a process and everything it started.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Instance {
    pub pid: Pid,
    pub session: SessionId,
    pub started_at: u64,
    /// The process and its descendants.
    pub pids: Vec<Pid>,
    pub memory: u64,
    pub ports: Vec<u16>,
    /// Why this copy is an extra. `None` on the one to keep.
    pub extra_because: Option<ExtraReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum ExtraReason {
    /// Its session has ended while the kept copy's is alive.
    SessionEnded,
    /// A newer copy is running.
    Older,
    /// An MCP server held by a session that isn't doing anything.
    IdleSession,
}
