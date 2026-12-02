mod common;

use std::path::Path;

use common::*;
use overhead_core::Sampler;
use overhead_core::category::Category;
use overhead_core::snapshot::ExtraReason;

const SESSION: &str = "5d1c3f9e-0000-4000-8000-00000000c0de";

#[test]
fn totals_by_session_and_category() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(102, Some(101), 1010, "node node_modules/.bin/vitest run")
            .cwd(REPO)
            .mem(300 * MIB),
    );
    source.push(
        proc(
            103,
            Some(102),
            1011,
            "node node_modules/vitest/dist/workers/forks.js",
        )
        .cwd(REPO)
        .mem(700 * MIB),
    );
    source.push(proc(104, Some(100), 1001, "node /Users/dev/.npm/_npx/9f/node_modules/@modelcontextprotocol/server-memory/dist/index.js").mem(50 * MIB));

    let snapshot = Sampler::new(source).sample_at(2_000_000);
    assert_eq!(snapshot.sessions.len(), 1);
    let s = &snapshot.sessions[0];
    assert_eq!(s.usage.processes, 5);
    assert_eq!(s.usage.memory, (400 + 10 + 300 + 700 + 50) * MIB);
    let by = |c: Category| {
        s.categories
            .iter()
            .find(|u| u.category == c)
            .map(|u| u.usage.memory)
    };
    assert_eq!(by(Category::TestRunner), Some(1000 * MIB));
    assert_eq!(by(Category::Agent), Some(400 * MIB));
    assert_eq!(by(Category::McpServer), Some(50 * MIB));
    // Parents come before their children.
    let order: Vec<u32> = s.processes.iter().map(|p| p.pid).collect();
    assert_eq!(order, vec![100, 104, 101, 102, 103]);
}

#[test]
fn duplicate_dev_servers_keep_the_one_in_a_live_session() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(
            102,
            Some(101),
            1010,
            "node node_modules/.bin/vite --port 5173",
        )
        .cwd(REPO)
        .mem(200 * MIB),
    );
    source.ports.insert(102, vec![5173]);
    // An older copy left by an ended session.
    source.push(
        proc(200, Some(1), 900, "node node_modules/.bin/vite --port 5174")
            .cwd(REPO)
            .mem(250 * MIB)
            .claude_marked(999, SESSION),
    );
    source.ports.insert(200, vec![5174]);
    // A test run's workers aren't copies of each other.
    source.push(proc(103, Some(101), 1020, "node node_modules/.bin/vitest run").cwd(REPO));
    source.push(
        proc(
            104,
            Some(103),
            1021,
            "node node_modules/vitest/dist/workers/forks.js",
        )
        .cwd(REPO),
    );
    source.push(
        proc(
            105,
            Some(103),
            1021,
            "node node_modules/vitest/dist/workers/forks.js",
        )
        .cwd(REPO),
    );

    let snapshot = Sampler::new(source).sample_at(2_000_000);
    assert_eq!(snapshot.duplicates.len(), 1, "{:#?}", snapshot.duplicates);
    let d = &snapshot.duplicates[0];
    assert_eq!(d.category, Category::DevServer);
    assert_eq!(d.place.as_deref(), Some(Path::new(REPO)));
    assert_eq!(d.keep.pid, 102);
    assert_eq!(d.extras.len(), 1);
    assert_eq!(d.extras[0].pid, 200);
    assert_eq!(d.extras[0].ports, vec![5174]);
    assert_eq!(d.extras[0].extra_because, Some(ExtraReason::SessionEnded));
}

#[test]
fn the_same_test_command_in_two_live_sessions_is_a_duplicate() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.claude(200, 1100, REPO);
    source.push(
        proc(
            102,
            Some(101),
            1010,
            "node node_modules/.bin/vitest run src/utils",
        )
        .cwd(REPO),
    );
    source.push(
        proc(
            202,
            Some(201),
            1110,
            "node node_modules/.bin/vitest run src/utils",
        )
        .cwd(REPO),
    );
    source.push(
        proc(
            203,
            Some(201),
            1120,
            "node node_modules/.bin/vitest run src/api",
        )
        .cwd(REPO),
    );

    let snapshot = Sampler::new(source).sample_at(2_000_000);
    assert_eq!(snapshot.duplicates.len(), 1);
    let d = &snapshot.duplicates[0];
    assert_eq!(d.keep.pid, 202);
    assert_eq!(d.extras[0].pid, 102);
    assert_eq!(d.extras[0].extra_because, Some(ExtraReason::Older));
}

#[test]
fn command_history_records_peak_and_duration() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(
            102,
            Some(101),
            2000,
            "node node_modules/.bin/vitest run src/utils",
        )
        .cwd(REPO)
        .mem(GIB),
    );
    let mut sampler = Sampler::new(source);
    sampler.sample_at(2_000_000);
    sampler.source_mut().get_mut(102).memory = 3 * GIB;
    sampler.sample_at(2_030_000);
    sampler.source_mut().remove(102);
    sampler.sample_at(2_060_000);

    let stats: Vec<_> = sampler.commands().stats().collect();
    assert_eq!(stats.len(), 1);
    // Launchers are dropped, so the hook's `npx vitest run src/utils`
    // matches the same entry.
    assert_eq!(stats[0].command, "vitest run utils");
    assert_eq!(
        stats[0].command,
        overhead_core::hold::classify("npx vitest run src/utils")
            .expect("heavy")
            .command
    );
    assert_eq!(stats[0].place, Path::new(REPO));
    assert_eq!(stats[0].last_peak_memory, 3 * GIB);
}

#[test]
fn a_type_check_is_measured_too() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(
            102,
            Some(101),
            2000,
            "node node_modules/typescript/lib/tsc.js --noEmit",
        )
        .cwd(REPO)
        .mem(2 * GIB),
    );
    let mut sampler = Sampler::new(source);
    sampler.sample_at(2_000_000);
    sampler.source_mut().remove(102);
    sampler.sample_at(2_010_000);
    let stats: Vec<_> = sampler.commands().stats().collect();
    assert_eq!(stats.len(), 1);
    assert_eq!(
        stats[0].category,
        overhead_core::category::Category::TypeCheck
    );
    assert_eq!(stats[0].last_peak_memory, 2 * GIB);
}

#[test]
fn a_snapshot_serializes() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    let snapshot = Sampler::new(source).sample_at(2_000_000);
    let json = serde_json::to_value(&snapshot).expect("serializes");
    assert_eq!(json["sessions"][0]["session"]["agent"], "claude_code");
    assert_eq!(json["memory_metric"], "phys_footprint");
}

#[test]
fn mcp_copies_in_idle_sessions_are_extras() {
    let mut source = FakeSource::new();
    let server = "node /Users/dev/.npm/_npx/9f/node_modules/@modelcontextprotocol/server-memory/dist/index.js";
    // A busy session running tests, and two idle ones, each with a copy.
    source.claude(100, 1000, REPO);
    source.get_mut(100).cpu_percent = 30.0;
    source.push(proc(102, Some(101), 1010, "node node_modules/.bin/vitest run").cwd(REPO));
    source.push(proc(103, Some(100), 1001, server).mem(80 * MIB));
    for (agent, start) in [(200, 1100), (300, 1200)] {
        source.push(proc(agent, Some(11), start, "claude").cwd(WORKTREE));
        source.push(proc(agent + 3, Some(agent), start + 1, server).mem(80 * MIB));
    }
    // A different server in one idle session has no copies elsewhere.
    source.push(proc(304, Some(300), 1202, "uvx mcp-server-fetch"));

    let snapshot = Sampler::new(source).sample_at(2_000_000);
    let mcp: Vec<_> = snapshot
        .duplicates
        .iter()
        .filter(|d| d.category == Category::McpServer)
        .collect();
    assert_eq!(mcp.len(), 1, "{mcp:#?}");
    assert_eq!(mcp[0].keep.pid, 103);
    let mut extras: Vec<u32> = mcp[0].extras.iter().map(|e| e.pid).collect();
    extras.sort_unstable();
    assert_eq!(extras, vec![203, 303]);
    assert!(
        mcp[0]
            .extras
            .iter()
            .all(|e| e.extra_because == Some(ExtraReason::IdleSession))
    );

    let plan = overhead_core::reclaim::plan(&snapshot, &Default::default());
    let mut offered: Vec<u32> = plan.offered.iter().map(|t| t.pid).collect();
    offered.sort_unstable();
    assert_eq!(offered, vec![203, 303]);
    assert!(plan.selected.is_empty());
}

#[test]
fn a_paused_command_never_feeds_learned_costs() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(102, Some(101), 2000, "make -j").cwd(REPO).mem(8 * GIB));
    let mut sampler = Sampler::new(source);
    sampler.sample_at(2_000_000);
    // The watcher paused its tree, then the person stopped it.
    sampler.commands_mut().exclude(&[(102, 2000)]);
    sampler.source_mut().remove(102);
    sampler.sample_at(2_010_000);
    assert_eq!(sampler.commands().stats().count(), 0);
}

#[test]
fn idle_counts_the_whole_tree_and_a_blip_doesnt_wake_it() {
    let mut source = FakeSource::new();
    // Started long ago, with a quiet dev server: idle from the first look.
    source.claude(100, 1000, REPO);
    source.push(proc(101, Some(100), 1001, "node node_modules/.bin/vite").cwd(REPO));
    let mut sampler = Sampler::new(source);
    let idle_since = |s: &overhead_core::Snapshot| s.sessions[0].idle_since;
    let first = sampler.sample_at(2_000_000);
    assert_eq!(idle_since(&first), Some(2_000_000 - 300_000));

    // A few seconds of work don't wake it.
    sampler.source_mut().get_mut(101).cpu_percent = 40.0;
    let blip = sampler.sample_at(2_001_000);
    let blip_end = sampler.sample_at(2_005_000);
    assert!(blip.sessions[0].idle && blip_end.sessions[0].idle);
    sampler.source_mut().get_mut(101).cpu_percent = 0.0;
    assert!(sampler.sample_at(2_006_000).sessions[0].idle);

    // Ten seconds of work in a row do.
    sampler.source_mut().get_mut(101).cpu_percent = 40.0;
    sampler.sample_at(2_010_000);
    assert!(!sampler.sample_at(2_020_000).sessions[0].idle);

    // Quiet again, it waits the full five minutes.
    sampler.source_mut().get_mut(101).cpu_percent = 0.0;
    assert!(!sampler.sample_at(2_021_000).sessions[0].idle);
    assert!(!sampler.sample_at(2_250_000).sessions[0].idle);
    let back = sampler.sample_at(2_330_000);
    assert_eq!(idle_since(&back), Some(2_020_000));
}

#[test]
fn a_new_session_isnt_idle_at_once() {
    let mut source = FakeSource::new();
    source.claude(100, 1990, REPO);
    let snapshot = Sampler::new(source).sample_at(2_000_000);
    assert!(!snapshot.sessions[0].idle);
}
