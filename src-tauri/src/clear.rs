//! The Clear sheet: the engine's plan, grouped by session for people to
//! pick from, and the picked processes back as targets for `apply`.

use std::collections::{HashMap, HashSet};

use overhead_core::attribution::SessionId;
use overhead_core::category::Category;
use overhead_core::process::Pid;
use overhead_core::reclaim::{Plan, Reason, Target};
use overhead_core::snapshot::Snapshot;
use serde::{Deserialize, Serialize};

use crate::names::{Name, what};
use crate::view::session_name;

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct ClearSheet {
    pub groups: Vec<ClearGroup>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct ClearGroup {
    pub name: Name,
    pub alive: bool,
    /// When an ended session's agent was last seen, in Unix seconds.
    pub ended_at: Option<u64>,
    /// When a live session went idle, in Unix milliseconds.
    pub idle_since: Option<u64>,
    pub items: Vec<ClearItem>,
}

/// Processes of one kind in one session, picked or left together.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct ClearItem {
    pub category: Category,
    /// What runs, such as `vitest`.
    pub name: String,
    /// Copies of MCP servers that an idle session holds.
    pub idle_copy: bool,
    pub port: Option<u16>,
    pub count: u32,
    pub memory: u64,
    /// The plan stops these by default. Offered items start unpicked.
    pub selected: bool,
    /// Another user owns at least one of them, so they can't be stopped.
    pub foreign: bool,
    pub targets: Vec<TargetKey>,
}

/// A process as the plan saw it. The start time keeps a reused pid safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
pub struct TargetKey {
    pub pid: Pid,
    pub start_time: u64,
}

impl From<&Target> for TargetKey {
    fn from(t: &Target) -> Self {
        TargetKey {
            pid: t.pid,
            start_time: t.start_time,
        }
    }
}

/// Groups the plan by session: sessions with something picked first, then
/// most memory first.
pub fn sheet(snapshot: &Snapshot, plan: &Plan, foreign: &HashSet<Pid>) -> ClearSheet {
    let mut order: Vec<&SessionId> = Vec::new();
    let mut items: HashMap<&SessionId, Vec<ClearItem>> = HashMap::new();
    let all = plan
        .selected
        .iter()
        .map(|t| (t, true))
        .chain(plan.offered.iter().map(|t| (t, false)));
    for (t, selected) in all {
        if !order.contains(&&t.session) {
            order.push(&t.session);
        }
        let idle_copy = t.reason == Reason::IdleMcp;
        let port = (t.category == Category::DevServer)
            .then(|| snapshot.process(t.pid))
            .flatten()
            .and_then(|(_, p)| p.ports.first().copied());
        // Helpers of one browser or one server read as a single kind.
        let name = match t.category {
            Category::McpServer | Category::DevServer => String::new(),
            Category::Browser if t.name.to_lowercase().contains("chrom") => {
                "Headless Chrome".to_owned()
            }
            Category::Browser => Category::Browser.label().to_owned(),
            category => what(&t.name, &t.cmd, category),
        };
        let is_foreign = foreign.contains(&t.pid);
        let list = items.entry(&t.session).or_default();
        let found = list.iter().position(|i| {
            i.category == t.category
                && i.name == name
                && i.idle_copy == idle_copy
                && i.port == port
                && i.selected == selected
                && i.foreign == is_foreign
        });
        let index = match found {
            Some(index) => index,
            None => {
                list.push(ClearItem {
                    category: t.category,
                    name,
                    idle_copy,
                    port,
                    count: 0,
                    memory: 0,
                    selected,
                    foreign: is_foreign,
                    targets: Vec::new(),
                });
                list.len() - 1
            }
        };
        let item = &mut list[index];
        item.count += 1;
        item.memory += t.memory;
        item.targets.push(t.into());
    }

    let mut groups: Vec<ClearGroup> = order
        .into_iter()
        .filter_map(|id| {
            let report = snapshot.session(id)?;
            let mut items = items.remove(id)?;
            items.sort_by_key(|i| (!i.selected, std::cmp::Reverse(i.memory)));
            Some(ClearGroup {
                name: session_name(report),
                alive: report.session.alive,
                ended_at: report
                    .session
                    .last_seen_alive
                    .filter(|_| !report.session.alive),
                idle_since: report.idle_since,
                items,
            })
        })
        .collect();
    let picked = |g: &ClearGroup| -> u64 {
        g.items
            .iter()
            .filter(|i| i.selected && !i.foreign)
            .map(|i| i.memory)
            .sum()
    };
    groups.sort_by_key(|g| {
        let all: u64 = g.items.iter().map(|i| i.memory).sum();
        (picked(g) == 0, std::cmp::Reverse(all))
    });
    ClearSheet { groups }
}

/// The plan's targets that were picked, never one another user owns. A
/// key the plan no longer holds is dropped: its process ended or changed.
pub fn picked(plan: &Plan, keys: &[TargetKey], foreign: &HashSet<Pid>) -> Vec<Target> {
    let keys: HashSet<&TargetKey> = keys.iter().collect();
    plan.selected
        .iter()
        .chain(&plan.offered)
        .filter(|t| keys.contains(&TargetKey::from(*t)) && !foreign.contains(&t.pid))
        .cloned()
        .collect()
}
