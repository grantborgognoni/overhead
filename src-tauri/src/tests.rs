//! The view and the Clear sheet against a made-up machine, and the
//! TypeScript bindings.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use overhead_core::category::Category;
use overhead_core::ledger::{Held, State};
use overhead_core::process::{
    Agent, Detail, Markers, MemoryMetric, Pid, ProcessInfo, ProcessSource,
};
use overhead_core::reclaim::{Plan, PlanRequest, plan};
use overhead_core::room::{Pressure, Room};
use overhead_core::{Sampler, Snapshot};

use crate::clear::{TargetKey, picked, sheet};
use crate::view::{Inputs, build};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const API: &str = "/Users/dev/code/acme-api";
const OLD: &str = "/Users/dev/code/web-console/.worktrees/checkout";

struct Fake {
    procs: Vec<ProcessInfo>,
    ports: HashMap<Pid, Vec<u16>>,
}

impl ProcessSource for Fake {
    fn processes(&mut self) -> Vec<ProcessInfo> {
        self.procs.clone()
    }
    fn detail(&mut self, pids: &[Pid]) -> HashMap<Pid, Detail> {
        pids.iter()
            .map(|p| {
                let ports = self.ports.get(p).cloned().unwrap_or_default();
                (
                    *p,
                    Detail {
                        memory: None,
                        ports,
                    },
                )
            })
            .collect()
    }
    fn path_exists(&self, path: &Path) -> bool {
        [API, OLD].iter().any(|d| path.starts_with(d))
    }
    fn memory_metric(&self) -> MemoryMetric {
        MemoryMetric::PhysFootprint
    }
    fn room(&mut self) -> Option<Room> {
        Some(Room {
            total: 32 * GIB,
            available: 6 * GIB,
            swap_used: 0,
            pressure: Pressure::Normal,
        })
    }
}

fn proc(pid: Pid, parent: Pid, line: &str, cwd: &str, memory: u64) -> ProcessInfo {
    let cmd: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    ProcessInfo {
        pid,
        parent: Some(parent),
        start_time: 1000 + u64::from(pid),
        name: cmd[0].rsplit('/').next().unwrap_or_default().to_owned(),
        cmd,
        cwd: Some(PathBuf::from(cwd)),
        memory,
        ..ProcessInfo::default()
    }
}

/// A live session running tests, and an ended one that left a dev server
/// and a headless browser behind.
fn machine() -> (Snapshot, Plan) {
    let ended = |p: ProcessInfo| ProcessInfo {
        markers: Markers {
            agent: Some(Agent::ClaudeCode),
            agent_pid: Some(999),
            session_id: Some("gone".into()),
        },
        ..p
    };
    let mut ports = HashMap::new();
    ports.insert(302, vec![4200]);
    let mut source = Fake {
        procs: vec![
            proc(1, 0, "launchd", "/", 0),
            proc(100, 1, "claude", API, 3 * GIB),
            proc(101, 100, "/bin/zsh -c -l eval", API, MIB),
            proc(102, 101, "node node_modules/.bin/vitest run", API, 2 * GIB),
            ended(proc(301, 1, "/bin/zsh -c -l eval", OLD, MIB)),
            ended(proc(
                302,
                301,
                "node node_modules/.bin/vite",
                OLD,
                800 * MIB,
            )),
            ended(proc(303, 301, "chrome-headless-shell --headless", OLD, GIB)),
            ended(proc(
                304,
                303,
                "chrome-headless-shell --type=renderer",
                OLD,
                GIB,
            )),
        ],
        ports,
    };
    source.procs[0].parent = None;
    let snapshot = Sampler::new(source).sample_at(2_000_000);
    let plan = plan(&snapshot, &PlanRequest::default());
    (snapshot, plan)
}

#[test]
fn the_view_adds_up_and_names_the_sessions() {
    let (snapshot, plan) = machine();
    let ledger = State {
        held: vec![Held {
            hook: 77,
            hook_start: 0,
            agent: 100,
            command: "npm install".into(),
            category: Category::PackageInstall,
            since: 1_990_000,
        }],
        ..State::default()
    };
    let view = build(&Inputs {
        snapshot: &snapshot,
        plan: &plan,
        ledger: &ledger,
        full: true,
        holding: true,
        titles: &HashMap::new(),
    });
    let m = &view.memory;
    assert_eq!(
        m.sessions.iter().sum::<u64>() + m.left_over + m.other + m.free,
        m.total
    );
    assert_eq!(view.sessions.len(), 1, "ended sessions are left over");
    let s = &view.sessions[0];
    assert_eq!(s.name.repo, "acme-api");
    assert_eq!(s.busy, Some(Category::TestRunner));
    let test = s
        .groups
        .iter()
        .find(|g| g.category == Category::TestRunner)
        .expect("test group");
    assert_eq!(test.names, ["vitest"]);
    assert_eq!(view.left_over.ended_sessions, 1);
    let offered: u64 = plan.offered.iter().map(|t| t.memory).sum();
    assert_eq!(view.left_over.memory, plan.memory() + offered);
    assert_eq!(view.held[0].command, "npm install");
    assert_eq!(
        view.held[0].session.as_ref().map(|n| n.repo.as_str()),
        Some("acme-api")
    );
}

#[test]
fn the_sheet_matches_the_plan_and_never_picks_foreign_processes() {
    let (snapshot, plan) = machine();
    assert!(!plan.selected.is_empty());
    let none = HashSet::new();
    let s = sheet(&snapshot, &plan, &none);
    assert_eq!(s.groups.len(), 1);
    let g = &s.groups[0];
    assert_eq!(g.name.repo, "web-console");
    assert_eq!(g.name.worktree.as_deref(), Some("checkout"));
    let picked_by_default: u64 = g
        .items
        .iter()
        .filter(|i| i.selected)
        .map(|i| i.memory)
        .sum();
    assert_eq!(picked_by_default, plan.memory());
    // The plan offers the renderer without selecting it, so it is its own
    // item, unpicked.
    let browsers: Vec<_> = g
        .items
        .iter()
        .filter(|i| i.category == Category::Browser)
        .collect();
    assert_eq!(browsers.len(), 2);
    assert!(browsers[0].selected && !browsers[1].selected);
    let dev = g
        .items
        .iter()
        .find(|i| i.category == Category::DevServer)
        .expect("dev server");
    assert_eq!(dev.port, Some(4200));

    let foreign: HashSet<Pid> = [302].into();
    let s = sheet(&snapshot, &plan, &foreign);
    assert!(
        s.groups[0]
            .items
            .iter()
            .any(|i| i.foreign && i.category == Category::DevServer)
    );
    let keys: Vec<TargetKey> = plan.selected.iter().map(TargetKey::from).collect();
    let targets = picked(&plan, &keys, &foreign);
    assert!(targets.iter().all(|t| t.pid != 302));
    assert_eq!(targets.len(), plan.selected.len() - 1);
    let stale = [TargetKey {
        pid: 302,
        start_time: 1,
    }];
    assert!(picked(&plan, &stale, &none).is_empty());
}

/// Checks `src/lib/bindings.ts` against the commands and types. When the
/// file is stale this test rewrites it and fails; commit the result.
#[test]
fn export_bindings() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/lib/bindings.ts");
    let dir = tempfile::tempdir().expect("temp dir");
    let fresh = dir.path().join("bindings.ts");
    crate::specta_builder()
        .export(specta_typescript::Typescript::default(), &fresh)
        .expect("bindings export");
    let fresh = std::fs::read_to_string(&fresh).expect("exported bindings");
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    if committed != fresh {
        std::fs::write(&path, &fresh).expect("write bindings");
        panic!(
            "{} was stale and has been rewritten. Commit it.",
            path.display()
        );
    }
}

#[test]
fn idle_mcp_copies_from_two_sessions_in_one_repo_are_two_rows() {
    let server = "node /Users/dev/.npm/_npx/9f/node_modules/@modelcontextprotocol/server-memory/dist/index.js";
    let mut source = Fake {
        procs: vec![
            proc(1, 0, "launchd", "/", 0),
            proc(100, 1, "claude", API, GIB),
            proc(101, 100, "/bin/zsh -c -l eval", API, MIB),
            proc(102, 101, "node node_modules/.bin/vitest run", API, GIB),
            proc(103, 100, server, API, 80 * MIB),
            proc(200, 1, "claude", API, GIB),
            proc(203, 200, server, API, 80 * MIB),
            proc(300, 1, "claude", API, GIB),
            proc(303, 300, server, API, 80 * MIB),
        ],
        ports: HashMap::new(),
    };
    source.procs[0].parent = None;
    let snapshot = Sampler::new(source).sample_at(2_000_000);
    let plan = plan(&snapshot, &PlanRequest::default());
    let view = build(&Inputs {
        snapshot: &snapshot,
        plan: &plan,
        ledger: &State::default(),
        full: false,
        holding: true,
        titles: &HashMap::new(),
    });
    let ids: HashSet<&str> = view.left_over.idle.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(view.left_over.idle.len(), 2);
    assert_eq!(ids.len(), 2, "rows in one repo need their own keys");
}
