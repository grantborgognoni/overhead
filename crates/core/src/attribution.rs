//! Maps every process to the agent session that started it.
//!
//! Ancestry comes first: a process below a live agent belongs to it. A process
//! whose ancestry was cut, because its shell exited or its agent died, falls
//! back to the markers the agent left in its environment, and a re-parented
//! process with no markers falls back to its working directory.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::process::{Agent, Pid, ProcessInfo};

/// Stable for the life of a session. Live sessions are keyed by their agent's
/// pid and start time, so a recycled pid is a new session.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(transparent)]
pub struct SessionId(pub String);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Session {
    pub id: SessionId,
    pub agent: Agent,
    /// The agent process. Unknown for a session seen only through the
    /// markers of its leftovers, when the agent doesn't record its pid.
    pub pid: Option<Pid>,
    /// Unix time in seconds.
    pub started_at: Option<u64>,
    /// The last time the agent process was seen running, in Unix seconds.
    pub last_seen_alive: Option<u64>,
    /// The id `claude --resume` takes, when a child process carries it.
    pub resume_id: Option<String>,
    pub cwd: Option<PathBuf>,
    /// The git work tree around `cwd`, or `cwd` itself outside a repository.
    pub workspace: Option<PathBuf>,
    pub workspace_deleted: bool,
    pub alive: bool,
}

/// Why a process was attributed to its session, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// The process is the agent.
    Agent,
    /// The agent is an ancestor.
    Ancestry,
    /// The process carries the agent's environment markers.
    Marker,
    /// The process was re-parented, runs in the session's workspace and
    /// started while the session was alive. A guess.
    Workspace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Index into [`Attribution::sessions`].
    pub session: usize,
    pub evidence: Evidence,
}

#[derive(Debug, Default)]
pub struct Attribution {
    pub sessions: Vec<Session>,
    pub links: HashMap<Pid, Link>,
    /// The workspace of each attributed process.
    pub workspaces: HashMap<Pid, PathBuf>,
    /// Ancestors of live agents, such as the terminal or tmux server an
    /// agent runs in. Stopping one would take the agent with it.
    pub agent_hosts: HashSet<Pid>,
}

/// Recognizes an agent process from its name or command line.
pub fn agent_kind(p: &ProcessInfo) -> Option<Agent> {
    let program = |s: &str| s.rsplit('/').next().unwrap_or(s).to_owned();
    let mut names = std::iter::once(program(&p.name))
        .chain(p.exe.iter().map(|e| program(&e.to_string_lossy())))
        .chain(p.cmd.first().map(|c| program(c)));
    let args = |needle: &str| p.cmd.iter().take(3).any(|a| a.contains(needle));
    let agent = if names.clone().any(|n| n == "claude") || args("@anthropic-ai/claude-code") {
        Agent::ClaudeCode
    } else if names.any(|n| n == "codex") || args("@openai/codex") {
        Agent::Codex
    } else {
        return None;
    };
    // Helpers that ship in the same binary but aren't a coding session.
    let helper = p
        .cmd
        .iter()
        .skip(1)
        .any(|a| a.starts_with("--chrome-native-host") || a == "mcp" || a == "app-server");
    (!helper).then_some(agent)
}

/// A desktop app, such as one an agent opened with `open -a`. Apps inherit
/// the agent's markers but are meant to outlive it. A browser under test
/// automation is an app too, and stays attributable.
pub(crate) fn is_desktop_app(exe: Option<&Path>, cmd: &[String]) -> bool {
    const APP_DIRS: &[&str] = &[
        "/usr/share/",
        "/opt/",
        "/snap/",
        "/var/lib/flatpak/",
        "/app/",
    ];
    let installed = |path: &str| {
        path.contains(".app/Contents/") || APP_DIRS.iter().any(|dir| path.starts_with(dir))
    };
    let program = exe
        .map(|e| e.to_string_lossy().into_owned())
        .or_else(|| cmd.first().cloned())
        .unwrap_or_default();
    let electron_helper = cmd.iter().any(|a| a.starts_with("--type="));
    let automated = cmd.iter().any(|a| {
        a.starts_with("--headless")
            || a.starts_with("--remote-debugging")
            || a == "--enable-automation"
    });
    (installed(&program) || electron_helper) && !automated
}

/// The git work tree around `cwd` on this machine, or `cwd` itself. The
/// path is resolved first, as the process table reports it.
pub fn work_tree(cwd: &Path) -> PathBuf {
    let cwd = &cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

fn is_shell(p: &ProcessInfo) -> bool {
    let name = p.name.trim_start_matches('-');
    matches!(name, "sh" | "bash" | "zsh" | "fish" | "dash")
}

/// Whether a process adopts orphans: init, launchd, or a systemd user manager.
fn is_reaper(p: &ProcessInfo) -> bool {
    p.pid <= 1 || matches!(p.name.as_str(), "launchd" | "systemd" | "init")
}

/// How far up or down a process tree any walk goes.
pub(crate) const MAX_DEPTH: usize = 256;

struct Resolver<'a> {
    procs: HashMap<Pid, &'a ProcessInfo>,
    exists: &'a dyn Fn(&Path) -> bool,
    now: u64,
    sessions: Vec<Session>,
    by_agent_pid: HashMap<Pid, usize>,
    workspace_cache: HashMap<PathBuf, (PathBuf, bool)>,
    memo: HashMap<Pid, Option<Link>>,
}

/// Attributes every process in `procs`. `remembered` holds sessions from
/// earlier samples, so a session that has since died keeps its identity and
/// workspace. `exists` answers whether a path exists. `now` is Unix seconds.
pub fn attribute(
    procs: &[ProcessInfo],
    remembered: &[Session],
    now: u64,
    exists: &dyn Fn(&Path) -> bool,
) -> Attribution {
    let mut r = Resolver {
        procs: procs.iter().map(|p| (p.pid, p)).collect(),
        exists,
        now,
        sessions: Vec::new(),
        by_agent_pid: HashMap::new(),
        workspace_cache: HashMap::new(),
        memo: HashMap::new(),
    };
    r.live_sessions(procs);
    r.remembered_sessions(remembered);
    let mut pids: Vec<Pid> = procs.iter().map(|p| p.pid).collect();
    pids.sort_unstable();
    for pid in pids {
        r.resolve(pid, 0);
    }
    r.adopt_marked_children(procs);
    r.fill_resume_ids(procs);

    let links: HashMap<Pid, Link> = r
        .memo
        .iter()
        .filter_map(|(pid, link)| Some((*pid, link.clone()?)))
        .collect();
    let mut workspaces = HashMap::new();
    for pid in links.keys() {
        if let Some(cwd) = r.procs.get(pid).and_then(|p| p.cwd.clone()) {
            workspaces.insert(*pid, r.workspace(&cwd).0);
        }
    }
    let mut agent_hosts = HashSet::new();
    for &agent in r.by_agent_pid.keys() {
        let mut current = r.procs.get(&agent).and_then(|p| r.live_parent(p));
        for _ in 0..MAX_DEPTH {
            let Some(p) = current else { break };
            agent_hosts.insert(p.pid);
            current = r.live_parent(p);
        }
    }
    Attribution {
        sessions: r.sessions,
        links,
        workspaces,
        agent_hosts,
    }
}

impl Resolver<'_> {
    fn live_sessions(&mut self, procs: &[ProcessInfo]) {
        let mut nested = Vec::new();
        for p in procs {
            let Some(agent) = agent_kind(p) else { continue };
            if self.nested_in_agent(p, agent) {
                nested.push(p);
                continue;
            }
            let (workspace, deleted) = self.workspace_of(p.cwd.as_deref());
            self.by_agent_pid.insert(p.pid, self.sessions.len());
            self.sessions.push(Session {
                id: SessionId(format!("{}-{}-{}", agent_slug(agent), p.pid, p.start_time)),
                agent,
                pid: Some(p.pid),
                started_at: Some(p.start_time),
                last_seen_alive: Some(self.now),
                resume_id: resume_flag(&p.cmd),
                cwd: p.cwd.clone(),
                workspace,
                workspace_deleted: deleted,
                alive: true,
            });
        }
        // A marker may name the nested process, so it maps to the session too.
        for p in nested {
            if let Some(&session) = p.parent.and_then(|parent| self.by_agent_pid.get(&parent)) {
                self.by_agent_pid.insert(p.pid, session);
            }
        }
    }

    /// An agent whose parent is an agent of the same kind, such as the
    /// native binary behind an npm launcher, belongs to that session. One
    /// started further down, say by a Bash command, is a session of its own.
    fn nested_in_agent(&self, p: &ProcessInfo, agent: Agent) -> bool {
        self.live_parent(p)
            .is_some_and(|parent| agent_kind(parent) == Some(agent))
    }

    fn remembered_sessions(&mut self, remembered: &[Session]) {
        for old in remembered {
            if self.sessions.iter().any(|s| s.id == old.id) {
                continue;
            }
            let mut session = old.clone();
            session.alive = false;
            if let Some(workspace) = &session.workspace {
                session.workspace_deleted = !(self.exists)(workspace);
            }
            self.sessions.push(session);
        }
    }

    /// The parent, when it is running, isn't an orphan reaper, and is older
    /// than the child. A younger "parent" means the real parent exited and its
    /// pid was reused.
    fn live_parent(&self, p: &ProcessInfo) -> Option<&ProcessInfo> {
        let parent = *self.procs.get(&p.parent?)?;
        (parent.pid != p.pid && !is_reaper(parent) && parent.start_time <= p.start_time)
            .then_some(parent)
    }

    fn resolve(&mut self, pid: Pid, depth: usize) -> Option<Link> {
        if let Some(link) = self.memo.get(&pid) {
            return link.clone();
        }
        // Guards against a cycle in a malformed process table.
        if depth > MAX_DEPTH {
            return None;
        }
        let p = *self.procs.get(&pid)?;
        let link = if let Some(&session) = self.by_agent_pid.get(&pid) {
            Some(Link {
                session,
                evidence: Evidence::Agent,
            })
        } else {
            let parent = self.live_parent(p).map(|parent| parent.pid);
            let inherited = parent.and_then(|parent| self.resolve(parent, depth + 1));
            match inherited {
                Some(link) => Some(Link {
                    session: link.session,
                    evidence: link.evidence.max(Evidence::Ancestry),
                }),
                None if self.in_desktop_app(p) => None,
                None => self.by_marker(p).or_else(|| {
                    // Only a re-parented process gets the workspace guess. One
                    // with a living parent was started by someone else.
                    parent.is_none().then(|| self.by_workspace(p)).flatten()
                }),
            }
        };
        self.memo.insert(pid, link.clone());
        link
    }

    fn in_desktop_app(&self, p: &ProcessInfo) -> bool {
        let mut current = p;
        for _ in 0..MAX_DEPTH {
            if is_desktop_app(current.exe.as_deref(), &current.cmd) {
                return true;
            }
            match self.live_parent(current) {
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }

    fn by_marker(&mut self, p: &ProcessInfo) -> Option<Link> {
        let agent = p.markers.agent?;
        let started_before = |s: &Session| s.started_at.is_none_or(|t| t <= p.start_time);
        let found = match p.markers.agent_pid {
            Some(agent_pid) => self
                .sessions
                .iter()
                .position(|s| s.agent == agent && s.pid == Some(agent_pid) && started_before(s)),
            None => {
                let workspace = p.cwd.as_deref().map(|cwd| self.workspace(cwd).0);
                self.sessions
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.agent == agent && started_before(s))
                    .filter(|(_, s)| within(workspace.as_deref(), s.workspace.as_deref()))
                    .max_by_key(|(_, s)| (s.alive, s.started_at))
                    .map(|(i, _)| i)
            }
        };
        // A running process with the marker's pid, older than this one, may
        // be the agent in a form not recognized as a session. Its session
        // hasn't provably ended, so the process is left unattributed.
        let agent_running = p
            .markers
            .agent_pid
            .and_then(|pid| self.procs.get(&pid))
            .is_some_and(|agent| agent.start_time <= p.start_time);
        let session = match found {
            Some(i) => i,
            None if agent_running => return None,
            None => self.gone_session(p, agent),
        };
        Some(Link {
            session,
            evidence: Evidence::Marker,
        })
    }

    /// A session known only from the markers its leftovers carry.
    fn gone_session(&mut self, p: &ProcessInfo, agent: Agent) -> usize {
        let (workspace, deleted) = self.workspace_of(p.cwd.as_deref());
        let key = match p.markers.agent_pid {
            Some(pid) => pid.to_string(),
            None => workspace.as_deref().map_or_else(
                || "unknown".to_owned(),
                |w| w.to_string_lossy().into_owned(),
            ),
        };
        let id = SessionId(format!("{}-{key}-gone", agent_slug(agent)));
        if let Some(i) = self.sessions.iter().position(|s| s.id == id) {
            return i;
        }
        self.sessions.push(Session {
            id,
            agent,
            pid: p.markers.agent_pid,
            started_at: None,
            last_seen_alive: None,
            resume_id: p.markers.session_id.clone(),
            cwd: p.cwd.clone(),
            workspace,
            workspace_deleted: deleted,
            alive: false,
        });
        self.sessions.len() - 1
    }

    fn by_workspace(&mut self, p: &ProcessInfo) -> Option<Link> {
        let workspace = self.workspace(p.cwd.as_deref()?).0;
        let started = p.start_time;
        self.sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| within(Some(&workspace), s.workspace.as_deref()))
            .filter(|(_, s)| s.started_at.is_some_and(|t| t <= started))
            .filter(|(_, s)| s.alive || s.last_seen_alive.is_some_and(|t| started <= t))
            .max_by_key(|(_, s)| s.started_at)
            .map(|(session, _)| Link {
                session,
                evidence: Evidence::Workspace,
            })
    }

    fn workspace_of(&mut self, cwd: Option<&Path>) -> (Option<PathBuf>, bool) {
        match cwd {
            Some(cwd) => {
                let (root, deleted) = self.workspace(cwd);
                (Some(root), deleted)
            }
            None => (None, false),
        }
    }

    /// The git work tree around `cwd`, and whether `cwd` was deleted. A
    /// linked worktree has a `.git` file instead of a directory, so this finds
    /// the worktree root rather than the main checkout.
    fn workspace(&mut self, cwd: &Path) -> (PathBuf, bool) {
        if let Some(hit) = self.workspace_cache.get(cwd) {
            return hit.clone();
        }
        let found = if (self.exists)(cwd) {
            let root = cwd
                .ancestors()
                .find(|dir| (self.exists)(&dir.join(".git")))
                .unwrap_or(cwd);
            (root.to_path_buf(), false)
        } else {
            (cwd.to_path_buf(), true)
        };
        self.workspace_cache
            .insert(cwd.to_path_buf(), found.clone());
        found
    }

    /// Claude Code starts its shells without the markers and sets them inside
    /// the shell, so only the shell's children carry them. An session_ended shell
    /// joins a session when every one of its children links to that session.
    fn adopt_marked_children(&mut self, procs: &[ProcessInfo]) {
        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for p in procs {
            if let Some(parent) = p.parent {
                children.entry(parent).or_default().push(p.pid);
            }
        }
        for p in procs {
            let session_ended = self.live_parent(p).is_none() && !is_reaper(p);
            let unlinked = matches!(self.memo.get(&p.pid), Some(None));
            if !session_ended || !unlinked || !is_shell(p) {
                continue;
            }
            let sessions: Vec<Option<usize>> = children
                .get(&p.pid)
                .into_iter()
                .flatten()
                .map(|kid| self.memo.get(kid).cloned().flatten().map(|l| l.session))
                .collect();
            if let Some(Some(session)) = sessions.first().copied()
                && sessions.iter().all(|s| *s == Some(session))
            {
                self.memo.insert(
                    p.pid,
                    Some(Link {
                        session,
                        evidence: Evidence::Marker,
                    }),
                );
            }
        }
    }

    /// Takes the resume id from the newest process that names its session.
    fn fill_resume_ids(&mut self, procs: &[ProcessInfo]) {
        let mut newest: HashMap<usize, (u64, &str)> = HashMap::new();
        for p in procs {
            let (Some(id), Some(Some(link))) = (&p.markers.session_id, self.memo.get(&p.pid))
            else {
                continue;
            };
            if p.markers.agent_pid != self.sessions[link.session].pid {
                continue;
            }
            let entry = newest.entry(link.session).or_insert((p.start_time, id));
            if p.start_time >= entry.0 {
                *entry = (p.start_time, id);
            }
        }
        for (session, (_, id)) in newest {
            self.sessions[session].resume_id = Some(id.to_owned());
        }
    }
}

/// Whether `path` lies inside a session's `workspace`. A deleted directory
/// counts as its own workspace, so a prefix match finds its session.
fn within(path: Option<&Path>, workspace: Option<&Path>) -> bool {
    matches!((path, workspace), (Some(p), Some(w)) if p.starts_with(w))
}

fn agent_slug(agent: Agent) -> &'static str {
    match agent {
        Agent::ClaudeCode => "claude",
        Agent::Codex => "codex",
    }
}

/// The session id on a `claude --resume <id>` or `codex resume <id>`
/// command line.
fn resume_flag(cmd: &[String]) -> Option<String> {
    cmd.windows(2)
        .find(|w| matches!(w[0].as_str(), "--resume" | "-r" | "--session-id" | "resume"))
        .map(|w| w[1].clone())
        .filter(|id| !id.starts_with('-'))
}
