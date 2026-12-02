//! The timeline: memory by session over the last few minutes, and what
//! happened, from the timeline the app keeps on disk.

use std::collections::{HashMap, HashSet};

use overhead_core::category::Category;
use overhead_core::ledger::Paused;
use overhead_core::room::Pressure;
use overhead_core::timeline::Entry;
use serde::Serialize;

use crate::names::{Name, name};

/// Sessions drawn as their own layer. The rest join Other apps.
const LAYERS: usize = 4;
/// Growth that marks a session as the one that filled memory.
const HOT_GROWTH: u64 = 1024 * 1024 * 1024;
/// Process names that say nothing about the work.
const GENERIC: &[&str] = &["node", "python", "python3", "bun", "deno", "java", "ruby"];

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct TimelineView {
    pub total: u64,
    /// Unix milliseconds, one per sample.
    pub times: Vec<u64>,
    /// Bottom first: Other apps, then sessions, the hot one last.
    pub layers: Vec<Layer>,
    pub events: Vec<TimelineEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct Layer {
    /// `None` for Other apps.
    pub session: Option<Name>,
    pub values: Vec<u64>,
    /// The session that grew the most, by a lot.
    pub hot: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimelineEvent {
    Started {
        at: u64,
        session: Option<Name>,
        category: Category,
        /// The program, when its name says more than the category.
        command: Option<String>,
    },
    Paused {
        at: u64,
        session: Option<Name>,
        command: Option<String>,
        reason: String,
    },
    Full {
        at: u64,
        session: Option<Name>,
        category: Category,
        command: Option<String>,
        memory: u64,
    },
}

impl TimelineEvent {
    fn at(&self) -> u64 {
        match self {
            TimelineEvent::Started { at, .. }
            | TimelineEvent::Paused { at, .. }
            | TimelineEvent::Full { at, .. } => *at,
        }
    }
}

pub fn build(entries: &[Entry], total: u64, paused: &[Paused]) -> TimelineView {
    let names: HashMap<&str, Option<Name>> = entries
        .iter()
        .flat_map(|e| &e.sessions)
        .map(|s| (s.id.as_str(), s.workspace.as_deref().and_then(name)))
        .collect();
    let session_name = |id: &str| names.get(id).cloned().flatten();
    let memory_of = |e: &Entry, id: &str| {
        e.sessions
            .iter()
            .find(|s| s.id == id)
            .map_or(0, |s| s.memory)
    };

    // The sessions with the highest peaks get layers.
    let mut peaks: HashMap<&str, u64> = HashMap::new();
    for s in entries.iter().flat_map(|e| &e.sessions) {
        let peak = peaks.entry(&s.id).or_default();
        *peak = (*peak).max(s.memory);
    }
    let mut ids: Vec<&str> = peaks.keys().copied().collect();
    ids.sort_by_key(|id| (std::cmp::Reverse(peaks[id]), *id));
    ids.truncate(LAYERS);
    let growth = |id: &str| {
        let first = entries.first().map_or(0, |e| memory_of(e, id));
        let last = entries.last().map_or(0, |e| memory_of(e, id));
        last.saturating_sub(first)
    };
    let hot = ids
        .iter()
        .copied()
        .max_by_key(|id| growth(id))
        .filter(|id| growth(id) >= HOT_GROWTH);
    // Smallest at the bottom, the hot one on top.
    ids.sort_by_key(|id| (Some(*id) == hot, peaks[id]));

    let other = entries
        .iter()
        .map(|e| {
            let sessions: u64 = ids.iter().map(|id| memory_of(e, id)).sum();
            let used = total.saturating_sub(e.available.unwrap_or(total));
            used.saturating_sub(sessions)
        })
        .collect();
    let mut layers = vec![Layer {
        session: None,
        values: other,
        hot: false,
    }];
    layers.extend(ids.iter().map(|id| Layer {
        session: session_name(id),
        values: entries.iter().map(|e| memory_of(e, id)).collect(),
        hot: Some(*id) == hot,
    }));

    let mut events = Vec::new();
    let mut running: HashSet<(&str, Category)> = HashSet::new();
    for (i, e) in entries.iter().enumerate() {
        let now: HashSet<(&str, Category)> = e
            .top
            .iter()
            .filter(|p| p.category.is_heavy())
            .map(|p| (p.session.as_str(), p.category))
            .collect();
        // Work already running at the first sample didn't start here.
        if i > 0 {
            for p in &e.top {
                let key = (p.session.as_str(), p.category);
                if p.category.is_heavy() && !running.contains(&key) {
                    running.insert(key);
                    events.push(TimelineEvent::Started {
                        at: e.at,
                        session: session_name(&p.session),
                        category: p.category,
                        command: command(&p.name),
                    });
                }
            }
        }
        running = now;
        let critical = e.pressure == Some(Pressure::Critical);
        let was = i > 0 && entries[i - 1].pressure == Some(Pressure::Critical);
        if critical
            && !was
            && let Some(p) = e.top.first()
        {
            events.push(TimelineEvent::Full {
                at: e.at,
                session: session_name(&p.session),
                category: p.category,
                command: command(&p.name),
                memory: p.memory,
            });
        }
    }
    let from = entries.first().map_or(u64::MAX, |e| e.at);
    events.extend(paused.iter().filter(|p| p.at >= from).map(|p| {
        TimelineEvent::Paused {
            at: p.at,
            session: session_name(&p.session),
            command: p
                .command
                .first()
                .and_then(|c| command(c.rsplit('/').next()?)),
            reason: p.reason.clone(),
        }
    }));
    events.sort_by_key(TimelineEvent::at);

    TimelineView {
        total,
        times: entries.iter().map(|e| e.at).collect(),
        layers,
        events,
    }
}

fn command(name: &str) -> Option<String> {
    (!GENERIC.contains(&name.to_lowercase().as_str())).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use overhead_core::process::Agent;
    use overhead_core::timeline::{ProcessEntry, SessionEntry};

    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn session(id: &str, repo: &str, memory: u64) -> SessionEntry {
        SessionEntry {
            id: id.into(),
            agent: Agent::ClaudeCode,
            workspace: Some(PathBuf::from(format!("/Users/dev/code/{repo}"))),
            alive: true,
            memory,
            cpu_percent: 0.0,
            processes: 1,
        }
    }

    fn entry(at: u64, a: u64, b: u64, pressure: Pressure, test: bool) -> Entry {
        Entry {
            at,
            available: Some(32 * GIB - a - b - 6 * GIB),
            pressure: Some(pressure),
            swap_used: None,
            sessions: vec![session("a", "acme-api", a), session("b", "docs-site", b)],
            top: if test {
                vec![ProcessEntry {
                    pid: 7,
                    name: "tsc".into(),
                    category: Category::TypeCheck,
                    memory: a,
                    cpu_percent: 0.0,
                    session: "a".into(),
                }]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn stacks_sessions_and_tells_what_happened() {
        let n = Pressure::Normal;
        let entries = [
            entry(0, 6 * GIB, GIB, n, false),
            entry(10_000, 8 * GIB, GIB, n, true),
            entry(20_000, 14 * GIB, GIB, Pressure::Critical, true),
            entry(30_000, 15 * GIB, GIB, Pressure::Critical, true),
        ];
        let view = build(&entries, 32 * GIB, &[]);
        assert_eq!(view.times.len(), 4);
        assert_eq!(view.layers.len(), 3);
        assert_eq!(view.layers[0].session, None);
        assert_eq!(view.layers[0].values[0], 6 * GIB);
        let top = view.layers.last().expect("layer");
        assert!(top.hot);
        assert_eq!(
            top.session.as_ref().map(|s| s.repo.as_str()),
            Some("acme-api")
        );
        let kinds: Vec<&str> = view
            .events
            .iter()
            .map(|e| match e {
                TimelineEvent::Started { .. } => "started",
                TimelineEvent::Paused { .. } => "paused",
                TimelineEvent::Full { .. } => "full",
            })
            .collect();
        assert_eq!(kinds, ["started", "full"]);
    }
}
