//! The raw process table and the trait every process source implements.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub type Pid = u32;

/// One process as a [`ProcessSource`] reports it, before attribution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProcessInfo {
    pub pid: Pid,
    pub parent: Option<Pid>,
    /// Unix time in seconds. Together with `pid` it identifies the process,
    /// because the operating system reuses pids.
    pub start_time: u64,
    pub name: String,
    pub cmd: Vec<String>,
    pub exe: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub markers: Markers,
    /// Resident memory. [`ProcessSource::detail`] replaces it with an honest
    /// figure for the processes that end up attributed.
    pub memory: u64,
    /// Percent of one core since the previous sample.
    pub cpu_percent: f32,
    /// Owned by this user, yet its command line and directory couldn't be
    /// read. It could belong to a session without Overhead knowing.
    pub unreadable: bool,
}

/// The agents Overhead recognizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    ClaudeCode,
    Codex,
}

/// Environment variables an agent sets in the shells it starts. They survive
/// re-parenting, so they still name the agent after it exits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Markers {
    pub agent: Option<Agent>,
    /// The agent process that started this one, when the agent says so.
    pub agent_pid: Option<Pid>,
    /// The id `claude --resume` takes.
    pub session_id: Option<String>,
}

/// Variables that only Codex sets. `CODEX_HOME` is left out on purpose: people
/// export it in their shell profile, so it would mark every process.
const CODEX_VARS: &[&str] = &[
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "CODEX_MANAGED_BY_NPM",
    "CODEX_MANAGED_BY_BUN",
    "CODEX_THREAD_ID",
];

impl Markers {
    /// Reads markers from `NAME=value` entries. Every other variable is ignored
    /// and never stored.
    pub fn from_environ<'a>(vars: impl IntoIterator<Item = &'a OsStr>) -> Self {
        let mut markers = Markers::default();
        let mut claude = false;
        for var in vars {
            let Some((name, value)) = var.to_str().and_then(|v| v.split_once('=')) else {
                continue;
            };
            match name {
                "CLAUDECODE" => claude = value == "1",
                "CLAUDE_PID" => markers.agent_pid = value.parse().ok(),
                "CLAUDE_CODE_SESSION_ID" if !value.is_empty() => {
                    markers.session_id = Some(value.to_owned());
                }
                _ if CODEX_VARS.contains(&name) => markers.agent = Some(Agent::Codex),
                _ => {}
            }
        }
        if claude || markers.agent_pid.is_some() {
            markers.agent = Some(Agent::ClaudeCode);
        } else {
            markers.agent_pid = None;
            markers.session_id = None;
        }
        markers
    }
}

/// `root` and everything below it, top down. `pid` and `parent` read each
/// item's pid and parent pid. A cycle in the parent links is walked once.
pub fn descendants<T>(
    items: &[T],
    root: Pid,
    pid: impl Fn(&T) -> Pid,
    parent: impl Fn(&T) -> Option<Pid>,
) -> Vec<&T> {
    let mut children: HashMap<Pid, Vec<&T>> = HashMap::new();
    let mut top = None;
    for item in items {
        if pid(item) == root {
            top = Some(item);
        } else if let Some(p) = parent(item) {
            children.entry(p).or_default().push(item);
        }
    }
    let Some(top) = top else { return Vec::new() };
    let mut seen = std::collections::HashSet::from([root]);
    let mut out = vec![top];
    let mut i = 0;
    while i < out.len() {
        for &child in children.get(&pid(out[i])).into_iter().flatten() {
            if seen.insert(pid(child)) {
                out.push(child);
            }
        }
        i += 1;
    }
    out
}

/// How memory is counted on this platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum MemoryMetric {
    /// macOS physical footprint: what Activity Monitor shows as Memory.
    PhysFootprint,
    /// Linux proportional set size: shared pages split between their users.
    Pss,
}

/// The costlier facts a source reads only for attributed processes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    /// Memory in the source's [`MemoryMetric`], when it could be read.
    pub memory: Option<u64>,
    /// TCP ports the process listens on.
    pub ports: Vec<u16>,
}

/// Where processes come from: the real machine, or a synthetic table in tests.
pub trait ProcessSource {
    /// Reads every process. CPU is measured since the previous call.
    fn processes(&mut self) -> Vec<ProcessInfo>;

    /// Reads memory and listening ports for the given processes.
    fn detail(&mut self, pids: &[Pid]) -> HashMap<Pid, Detail>;

    fn path_exists(&self, path: &Path) -> bool;

    fn memory_metric(&self) -> MemoryMetric;

    /// The machine's room, when the source knows it.
    fn room(&mut self) -> Option<crate::room::Room> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn markers(vars: &[&str]) -> Markers {
        let vars: Vec<OsString> = vars.iter().map(OsString::from).collect();
        Markers::from_environ(vars.iter().map(OsString::as_os_str))
    }

    #[test]
    fn reads_claude_markers() {
        let m = markers(&[
            "PATH=/usr/bin",
            "CLAUDECODE=1",
            "CLAUDE_PID=4242",
            "CLAUDE_CODE_SESSION_ID=0b6f1c2e-0000-4000-8000-000000000001",
        ]);
        assert_eq!(m.agent, Some(Agent::ClaudeCode));
        assert_eq!(m.agent_pid, Some(4242));
        assert_eq!(
            m.session_id.as_deref(),
            Some("0b6f1c2e-0000-4000-8000-000000000001")
        );
    }

    #[test]
    fn codex_home_alone_is_not_a_marker() {
        assert_eq!(markers(&["CODEX_HOME=/Users/dev/.codex"]).agent, None);
        assert_eq!(
            markers(&["CODEX_SANDBOX=seatbelt"]).agent,
            Some(Agent::Codex)
        );
    }

    #[test]
    fn a_session_id_without_claude_is_ignored() {
        let m = markers(&["CLAUDE_CODE_SESSION_ID=abc"]);
        assert_eq!(m, Markers::default());
    }
}
