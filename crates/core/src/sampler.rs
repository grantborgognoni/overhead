//! The sampler the CLI and the app poll. It holds what a trend needs across
//! samples: when each session last worked, sessions that have ended and the
//! cost of finished commands.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::attribution::{self, Attribution, Session, SessionId, agent_kind};
use crate::category::{Category, categorize};
use crate::commands::CommandHistory;
use crate::jobs;
use crate::process::{Pid, ProcessSource};
use crate::reclaim;
use crate::snapshot::{CategoryUsage, ProcessReport, SessionReport, Snapshot, Usage};
use crate::system::SystemSource;

pub struct Sampler<S> {
    source: S,
    commands: CommandHistory,
    /// Sessions from the previous sample, so one that ends keeps its
    /// identity while its leftovers run.
    sessions: Vec<Session>,
    /// The time of the sample in progress, in Unix milliseconds.
    now: u64,
    activity: HashMap<SessionId, Activity>,
}

/// When a session's processes last worked, so idle stays put through a blip.
#[derive(Debug, Clone, Copy)]
struct Activity {
    quiet_since: u64,
    busy_since: Option<u64>,
    idle: bool,
}

/// A session is idle after five minutes with its whole tree under 5% CPU,
/// and stays idle until it has worked for 10 seconds in a row.
const IDLE_MS: u64 = 5 * 60 * 1000;
const WAKE_MS: u64 = 10 * 1000;
const IDLE_CPU: f32 = 5.0;

impl Sampler<SystemSource> {
    /// A sampler for this machine.
    pub fn system() -> std::io::Result<Self> {
        Ok(Sampler::new(SystemSource::new()?))
    }
}

impl<S: ProcessSource> Sampler<S> {
    pub fn new(source: S) -> Self {
        Sampler {
            source,
            commands: CommandHistory::default(),
            sessions: Vec::new(),
            now: 0,
            activity: HashMap::new(),
        }
    }

    pub fn with_commands(mut self, commands: CommandHistory) -> Self {
        self.commands = commands;
        self
    }

    pub fn source_mut(&mut self) -> &mut S {
        &mut self.source
    }

    pub fn commands(&self) -> &CommandHistory {
        &self.commands
    }

    pub fn commands_mut(&mut self) -> &mut CommandHistory {
        &mut self.commands
    }

    /// Samples the machine. CPU figures cover the time since the previous
    /// sample, so the first sample reads zero.
    pub fn sample(&mut self) -> Snapshot {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.sample_at(now)
    }

    /// Samples as if the time were `now`, in Unix milliseconds.
    pub fn sample_at(&mut self, now: u64) -> Snapshot {
        self.now = now;
        let procs = self.source.processes();
        let source = &self.source;
        let attribution = attribution::attribute(&procs, &self.sessions, now / 1000, &|p| {
            source.path_exists(p)
        });
        let attributed: Vec<Pid> = attribution.links.keys().copied().collect();
        let details = self.source.detail(&attributed);

        // A parent younger than its child is a reused pid, not the parent.
        // Reports keep only real parent edges, so every tree walk agrees.
        let starts: HashMap<Pid, u64> = procs.iter().map(|p| (p.pid, p.start_time)).collect();
        let mut by_session: BTreeMap<usize, Vec<ProcessReport>> = BTreeMap::new();
        let mut memory_fallbacks = 0;
        for p in &procs {
            let Some(link) = attribution.links.get(&p.pid) else {
                continue;
            };
            let session = &attribution.sessions[link.session];
            let detail = details.get(&p.pid).cloned().unwrap_or_default();
            let category = if agent_kind(p).is_some() {
                Category::Agent
            } else {
                categorize(&p.name, &p.cmd, !detail.ports.is_empty())
            };
            if detail.memory.is_none() {
                memory_fallbacks += 1;
            }
            let memory = detail.memory.unwrap_or(p.memory);
            by_session
                .entry(link.session)
                .or_default()
                .push(ProcessReport {
                    pid: p.pid,
                    parent: p.parent.filter(|parent| {
                        starts
                            .get(parent)
                            .is_some_and(|start| *start <= p.start_time)
                    }),
                    start_time: p.start_time,
                    name: p.name.clone(),
                    cmd: p.cmd.clone(),
                    cwd: p.cwd.clone(),
                    category,
                    evidence: link.evidence,
                    memory,
                    cpu_percent: p.cpu_percent,
                    ports: detail.ports,
                    session_ended: !session.alive,
                    stoppable: reclaim::stoppable(
                        p,
                        category,
                        link.evidence,
                        session,
                        &attribution,
                    ),
                    hosts_agent: attribution.agent_hosts.contains(&p.pid),
                });
        }
        self.activity
            .retain(|id, _| attribution.sessions.iter().any(|s| &s.id == id));

        let mut sessions: Vec<SessionReport> = by_session
            .into_iter()
            .map(|(index, processes)| self.report(&attribution, index, processes))
            .collect();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.usage.memory));

        let jobs = jobs::jobs(&sessions, &attribution.workspaces);
        self.commands.observe(&jobs, now / 1000);
        let mut duplicates = jobs::duplicates(&jobs);
        duplicates.extend(jobs::mcp_duplicates(&sessions));

        self.sessions = sessions.iter().map(|s| s.session.clone()).collect();
        let total = sessions.iter().fold(Usage::default(), |mut t, s| {
            t.memory += s.usage.memory;
            t.cpu_percent += s.usage.cpu_percent;
            t.processes += s.usage.processes;
            t
        });
        Snapshot {
            taken_at: now,
            memory_metric: self.source.memory_metric(),
            machine: self.source.room(),
            categories: categories(sessions.iter().flat_map(|s| &s.processes)),
            sessions,
            duplicates,
            total,
            unreadable: procs.iter().filter(|p| p.unreadable).count(),
            memory_fallbacks,
        }
    }

    fn report(
        &mut self,
        attribution: &Attribution,
        index: usize,
        mut processes: Vec<ProcessReport>,
    ) -> SessionReport {
        let session = attribution.sessions[index].clone();
        order_by_tree(&mut processes);
        let cpu: f32 = processes.iter().map(|p| p.cpu_percent).sum();
        let idle_since = self.activity(&session, cpu >= IDLE_CPU);
        let mut usage = Usage::default();
        for p in &processes {
            usage.add(p);
        }
        SessionReport {
            categories: categories(processes.iter()),
            session,
            usage,
            processes,
            idle: idle_since.is_some(),
            idle_since,
        }
    }

    /// Since when a session has been idle, if it is. A session first seen
    /// quiet counts as quiet since it started, but for no more than the
    /// idle wait: nothing says what it did before.
    fn activity(&mut self, session: &Session, working: bool) -> Option<u64> {
        let now = self.now;
        if !session.alive {
            self.activity.remove(&session.id);
            return None;
        }
        let a = self.activity.entry(session.id.clone()).or_insert_with(|| {
            let started = session.started_at.map_or(now, |s| s * 1000);
            Activity {
                quiet_since: if working {
                    now
                } else {
                    started.max(now.saturating_sub(IDLE_MS))
                },
                busy_since: None,
                idle: false,
            }
        });
        if working {
            let since = *a.busy_since.get_or_insert(now);
            if !a.idle || now.saturating_sub(since) >= WAKE_MS {
                a.idle = false;
                a.quiet_since = now;
            }
        } else {
            a.busy_since = None;
            a.idle |= now.saturating_sub(a.quiet_since) >= IDLE_MS;
        }
        a.idle.then_some(a.quiet_since)
    }
}

fn categories<'a>(processes: impl Iterator<Item = &'a ProcessReport>) -> Vec<CategoryUsage> {
    let mut totals: HashMap<Category, Usage> = HashMap::new();
    for p in processes {
        totals.entry(p.category).or_default().add(p);
    }
    let mut out: Vec<CategoryUsage> = totals
        .into_iter()
        .map(|(category, usage)| CategoryUsage { category, usage })
        .collect();
    out.sort_by_key(|c| (std::cmp::Reverse(c.usage.memory), c.category));
    out
}

/// Sorts processes depth first from the session's roots, so each parent
/// comes right before its children.
fn order_by_tree(processes: &mut Vec<ProcessReport>) {
    let pids: HashSet<Pid> = processes.iter().map(|p| p.pid).collect();
    let mut children: HashMap<Option<Pid>, Vec<ProcessReport>> = HashMap::new();
    for p in processes.drain(..) {
        let parent = p
            .parent
            .filter(|parent| pids.contains(parent) && *parent != p.pid);
        children.entry(parent).or_default().push(p);
    }
    for siblings in children.values_mut() {
        siblings.sort_by_key(|p| (p.category != Category::Agent, p.start_time, p.pid));
    }
    let mut stack: Vec<ProcessReport> = children.remove(&None).unwrap_or_default();
    stack.reverse();
    while let Some(p) = stack.pop() {
        if let Some(mut kids) = children.remove(&Some(p.pid)) {
            kids.reverse();
            stack.extend(kids);
        }
        processes.push(p);
    }
    // Members of a parent cycle are never reached from a root; keep them.
    processes.extend(children.into_values().flatten());
}
