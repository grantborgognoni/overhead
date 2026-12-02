//! A synthetic process table, so attribution tests don't depend on the
//! machine running them.

#![allow(dead_code, clippy::expect_used)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use overhead_core::ProcessSource;
use overhead_core::process::{Agent, Detail, Markers, MemoryMetric, Pid, ProcessInfo};
use overhead_core::reclaim::{ProcessControl, Signal, SignalError};

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;

/// The repository every scenario works in.
pub const REPO: &str = "/Users/dev/code/acme-api";
pub const WORKTREE: &str = "/Users/dev/code/acme-api/.worktrees/fix-login";
/// A worktree that was removed while its processes kept running.
pub const GONE_WORKTREE: &str = "/Users/dev/code/acme-api/.worktrees/old-branch";

#[derive(Default)]
pub struct FakeSource {
    pub procs: Vec<ProcessInfo>,
    pub dirs: HashSet<PathBuf>,
    pub ports: HashMap<Pid, Vec<u16>>,
    /// Processes paused with SIGSTOP and not yet resumed.
    pub stopped: HashSet<Pid>,
    /// Processes another user owns, which refuse every signal.
    pub foreign: HashSet<Pid>,
}

impl FakeSource {
    /// A machine with launchd, a terminal and a shell, and the repository and
    /// its live worktree on disk.
    pub fn new() -> Self {
        let mut source = FakeSource::default();
        for dir in [REPO, WORKTREE, "/Users/dev"] {
            source.dirs.insert(PathBuf::from(dir));
        }
        source.dirs.insert(PathBuf::from(REPO).join(".git"));
        source.dirs.insert(PathBuf::from(WORKTREE).join(".git"));
        source.push(proc(1, None, 0, "launchd"));
        source.push(proc(
            10,
            Some(1),
            100,
            "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
        ));
        source.push(proc(11, Some(10), 100, "-zsh").cwd("/Users/dev"));
        source
    }

    pub fn push(&mut self, p: ProcessInfo) -> &mut Self {
        self.procs.retain(|old| old.pid != p.pid);
        self.procs.push(p);
        self
    }

    pub fn remove(&mut self, pid: Pid) {
        self.procs.retain(|p| p.pid != pid);
        self.stopped.remove(&pid);
    }

    pub fn get_mut(&mut self, pid: Pid) -> &mut ProcessInfo {
        self.procs
            .iter_mut()
            .find(|p| p.pid == pid)
            .expect("process in table")
    }

    /// A live Claude Code session: the agent under the terminal shell, with
    /// a Bash tool shell below it.
    pub fn claude(&mut self, pid: Pid, start: u64, cwd: &str) -> &mut Self {
        self.push(proc(pid, Some(11), start, "claude").cwd(cwd).mem(400 * MIB));
        self.push(proc(pid + 1, Some(pid), start + 5, "/bin/zsh -c -l eval").cwd(cwd));
        self
    }
}

impl ProcessControl for FakeSource {
    fn start_time(&mut self, pid: Pid) -> Option<u64> {
        self.procs
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.start_time)
    }

    fn signal(&mut self, pid: Pid, start: u64, signal: Signal) -> Result<(), SignalError> {
        if self.start_time(pid) != Some(start) {
            return Err(SignalError::Gone);
        }
        if self.foreign.contains(&pid) {
            return Err(SignalError::NotPermitted);
        }
        match signal {
            Signal::Pause => {
                self.stopped.insert(pid);
            }
            Signal::Resume => {
                self.stopped.remove(&pid);
            }
            Signal::Terminate | Signal::Kill => {
                self.stopped.remove(&pid);
                self.remove(pid);
            }
        }
        Ok(())
    }

    fn available_memory(&mut self) -> u64 {
        0
    }

    fn sleep(&mut self, _: std::time::Duration) {}
}

impl ProcessSource for FakeSource {
    fn processes(&mut self) -> Vec<ProcessInfo> {
        self.procs.clone()
    }

    fn detail(&mut self, pids: &[Pid]) -> HashMap<Pid, Detail> {
        pids.iter()
            .map(|pid| {
                let detail = Detail {
                    memory: None,
                    ports: self.ports.get(pid).cloned().unwrap_or_default(),
                };
                (*pid, detail)
            })
            .collect()
    }

    fn path_exists(&self, path: &Path) -> bool {
        self.dirs.contains(path)
    }

    fn memory_metric(&self) -> MemoryMetric {
        MemoryMetric::PhysFootprint
    }
}

pub fn proc(pid: Pid, parent: Option<Pid>, start: u64, line: &str) -> ProcessInfo {
    let cmd: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    let name = cmd
        .first()
        .map(|c| c.rsplit('/').next().unwrap_or(c).to_owned())
        .unwrap_or_default();
    ProcessInfo {
        pid,
        parent,
        start_time: start,
        name,
        cmd,
        memory: 10 * MIB,
        ..ProcessInfo::default()
    }
}

pub trait ProcessExt {
    fn cwd(self, cwd: &str) -> Self;
    fn mem(self, bytes: u64) -> Self;
    fn cpu(self, percent: f32) -> Self;
    /// The markers Claude Code sets in the commands its shells run.
    fn claude_marked(self, agent_pid: Pid, session_id: &str) -> Self;
    fn codex_marked(self) -> Self;
}

impl ProcessExt for ProcessInfo {
    fn cwd(mut self, cwd: &str) -> Self {
        self.cwd = Some(PathBuf::from(cwd));
        self
    }

    fn mem(mut self, bytes: u64) -> Self {
        self.memory = bytes;
        self
    }

    fn cpu(mut self, percent: f32) -> Self {
        self.cpu_percent = percent;
        self
    }

    fn claude_marked(mut self, agent_pid: Pid, session_id: &str) -> Self {
        self.markers = Markers {
            agent: Some(Agent::ClaudeCode),
            agent_pid: Some(agent_pid),
            session_id: Some(session_id.to_owned()),
        };
        self
    }

    fn codex_marked(mut self) -> Self {
        self.markers = Markers {
            agent: Some(Agent::Codex),
            ..Markers::default()
        };
        self
    }
}
