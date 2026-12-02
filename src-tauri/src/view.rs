//! What the windows show, built from one snapshot, the plan for it and the
//! shared ledger. Every figure is computed here, so the frontend only
//! formats.

use std::collections::{BTreeMap, HashMap};

use overhead_core::attribution::SessionId;
use overhead_core::category::Category;
use overhead_core::ledger::State;
use overhead_core::process::{Agent, Pid};
use overhead_core::reclaim::{Plan, Reason};
use overhead_core::snapshot::{SessionReport, Snapshot};
use serde::{Deserialize, Serialize};

use crate::names::{Name, name, what};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct View {
    /// Unix milliseconds.
    pub taken_at: u64,
    pub memory: Memory,
    /// A new test run would be held.
    pub full: bool,
    /// The hook is installed, so heavy commands wait for room.
    pub holding: bool,
    /// Oldest first.
    pub held: Vec<HeldRow>,
    pub paused: Vec<PausedRow>,
    pub left_over: LeftOver,
    /// Live sessions, most memory first. Each one's color is its place here.
    pub sessions: Vec<SessionRow>,
}

/// The memory bar. The parts add up to `total`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct Memory {
    pub total: u64,
    pub free: u64,
    /// One slice per live session, in session order. A session's duplicate
    /// MCP servers count as left over instead.
    pub sessions: Vec<u64>,
    pub left_over: u64,
    pub other: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct HeldRow {
    /// The hook's pid, which Run now takes.
    pub id: Pid,
    pub command: String,
    pub session: Option<Name>,
    /// Unix milliseconds.
    pub since: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct PausedRow {
    /// The top process, which Resume and Stop take.
    pub id: Pid,
    pub category: Category,
    pub session: Option<Name>,
    pub reason: String,
    pub memory: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct LeftOver {
    pub memory: u64,
    /// Sessions whose agent ended and left processes running.
    pub ended_sessions: u32,
    pub ended_memory: u64,
    /// Duplicate MCP servers that idle sessions hold, one row per session.
    pub idle: Vec<IdleCopies>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct IdleCopies {
    /// The session's id, which keys the row: two sessions can share a name.
    pub id: String,
    pub session: Name,
    pub memory: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct SessionRow {
    pub id: String,
    pub name: Name,
    /// The title Claude Code gave the session, else its branch when that
    /// isn't main or master.
    pub title: Option<String>,
    pub agent: Agent,
    /// The heavy work it runs now, the largest by memory.
    pub busy: Option<Category>,
    /// Unix milliseconds, set while the session is idle.
    pub idle_since: Option<u64>,
    pub memory: u64,
    pub cpu_percent: f32,
    /// One row per kind of work, most memory first.
    pub groups: Vec<ProcessGroup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub struct ProcessGroup {
    pub category: Category,
    /// What runs, such as `vitest` or `github, postgres`, without repeats.
    pub names: Vec<String>,
    pub ports: Vec<u16>,
    pub memory: u64,
    pub cpu_percent: f32,
}

pub struct Inputs<'a> {
    pub snapshot: &'a Snapshot,
    pub plan: &'a Plan,
    /// Pruned of finished commands.
    pub ledger: &'a State,
    pub full: bool,
    pub holding: bool,
    /// Each session's own title or branch, where it has one.
    pub titles: &'a HashMap<SessionId, String>,
}

pub fn build(i: &Inputs) -> View {
    let snapshot = i.snapshot;
    let live: Vec<&SessionReport> = snapshot
        .sessions
        .iter()
        .filter(|s| s.session.alive)
        .collect();
    let left_over = left_over(snapshot, i.plan);

    let idle_mcp: HashMap<&SessionId, u64> = i
        .plan
        .offered
        .iter()
        .filter(|t| t.reason == Reason::IdleMcp)
        .fold(HashMap::new(), |mut m, t| {
            *m.entry(&t.session).or_default() += t.memory;
            m
        });
    let slices: Vec<u64> = live
        .iter()
        .map(|s| {
            s.usage
                .memory
                .saturating_sub(idle_mcp.get(&s.session.id).copied().unwrap_or(0))
        })
        .collect();
    let (total, free) = snapshot
        .machine
        .as_ref()
        .map_or((0, 0), |m| (m.total, m.available.min(m.total)));
    let used: u64 = slices.iter().sum::<u64>() + left_over.memory;
    let memory = Memory {
        total,
        free,
        other: total.saturating_sub(free).saturating_sub(used),
        sessions: slices,
        left_over: left_over.memory,
    };

    let session_of = |pid: Pid| {
        snapshot
            .sessions
            .iter()
            .find(|s| s.processes.iter().any(|p| p.pid == pid))
            .map(session_name)
    };
    let mut held: Vec<HeldRow> = i
        .ledger
        .held
        .iter()
        .map(|w| HeldRow {
            id: w.hook,
            command: w.command.clone(),
            session: session_of(w.agent),
            since: w.since,
        })
        .collect();
    held.sort_by_key(|h| (h.since, h.id));

    let paused = i
        .ledger
        .paused
        .iter()
        .map(|p| PausedRow {
            id: p.id,
            category: snapshot
                .process(p.id)
                .map_or(Category::Other, |(_, proc)| proc.category),
            session: snapshot
                .session(&SessionId(p.session.clone()))
                .map(session_name),
            reason: p.reason.clone(),
            memory: p
                .processes
                .iter()
                .filter_map(|(pid, _)| snapshot.process(*pid).map(|(_, proc)| proc.memory))
                .sum(),
        })
        .collect();

    View {
        taken_at: snapshot.taken_at,
        memory,
        full: i.full,
        holding: i.holding,
        held,
        paused,
        left_over,
        sessions: live
            .iter()
            .map(|s| session_row(s, i.titles.get(&s.session.id).cloned()))
            .collect(),
    }
}

pub fn session_name(report: &SessionReport) -> Name {
    let s = &report.session;
    s.workspace
        .as_deref()
        .or(s.cwd.as_deref())
        .and_then(name)
        .unwrap_or_else(|| Name {
            repo: s.id.0.clone(),
            worktree: None,
        })
}

fn left_over(snapshot: &Snapshot, plan: &Plan) -> LeftOver {
    let mut out = LeftOver::default();
    let mut ended: Vec<&SessionId> = Vec::new();
    let mut idle: BTreeMap<&SessionId, u64> = BTreeMap::new();
    for t in plan.selected.iter().chain(&plan.offered) {
        out.memory += t.memory;
        match t.reason {
            Reason::IdleMcp => *idle.entry(&t.session).or_default() += t.memory,
            Reason::Leftover | Reason::LikelyLeftover if !t.session_alive => {
                out.ended_memory += t.memory;
                if !ended.contains(&&t.session) {
                    ended.push(&t.session);
                }
            }
            // A plan without pids named holds nothing else.
            _ => {}
        }
    }
    out.ended_sessions = ended.len() as u32;
    out.idle = idle
        .into_iter()
        .filter_map(|(id, memory)| {
            Some(IdleCopies {
                id: id.0.clone(),
                session: session_name(snapshot.session(id)?),
                memory,
            })
        })
        .collect();
    out.idle.sort_by_key(|c| std::cmp::Reverse(c.memory));
    out
}

fn session_row(s: &SessionReport, title: Option<String>) -> SessionRow {
    let mut groups: Vec<ProcessGroup> = s
        .categories
        .iter()
        .map(|c| ProcessGroup {
            category: c.category,
            names: Vec::new(),
            ports: Vec::new(),
            memory: c.usage.memory,
            cpu_percent: c.usage.cpu_percent,
        })
        .collect();
    for p in &s.processes {
        let Some(g) = groups.iter_mut().find(|g| g.category == p.category) else {
            continue;
        };
        let label = match p.category {
            Category::Agent => match s.session.agent {
                Agent::ClaudeCode => "claude".to_owned(),
                Agent::Codex => "codex".to_owned(),
            },
            category => what(&p.name, &p.cmd, category),
        };
        if !g.names.contains(&label) {
            g.names.push(label);
        }
        for port in &p.ports {
            if !g.ports.contains(port) {
                g.ports.push(*port);
            }
        }
    }
    let busy = s
        .categories
        .iter()
        .find(|c| c.category.is_heavy())
        .map(|c| c.category);
    SessionRow {
        id: s.session.id.0.clone(),
        name: session_name(s),
        title,
        agent: s.session.agent,
        busy,
        idle_since: s.idle_since,
        memory: s.usage.memory,
        cpu_percent: s.usage.cpu_percent,
        groups,
    }
}
