//! What the ledger keeps reserved for commands already let through.

#![allow(clippy::expect_used)]

mod common;

use std::collections::HashMap;

use common::*;
use overhead_core::category::Category;
use overhead_core::hold::{classify, prune};
use overhead_core::ledger::{Held, Running, State};
use overhead_core::process::Pid;

fn admission(hook: Pid, category: Category, peak: u64, at_secs: u64) -> Running {
    Running {
        hook,
        agent: 100,
        agent_start: 1000,
        command: String::new(),
        category,
        peak,
        admitted_at: at_secs * 1000,
        seen: false,
    }
}

fn memory(source: &FakeSource) -> HashMap<Pid, u64> {
    source.procs.iter().map(|p| (p.pid, p.memory)).collect()
}

#[test]
fn each_tree_belongs_to_one_command() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(110, Some(100), 2001, "/bin/zsh -c eval").cwd(REPO));
    source.push(
        proc(111, Some(110), 2001, "node node_modules/.bin/vitest run")
            .cwd(REPO)
            .mem(GIB),
    );
    source.push(proc(120, Some(100), 2006, "/bin/zsh -c eval").cwd(REPO));
    source.push(
        proc(
            121,
            Some(120),
            2006,
            "node node_modules/typescript/lib/tsc.js",
        )
        .cwd(REPO)
        .mem(GIB / 2),
    );
    let mut state = State {
        running: vec![
            admission(1, Category::TestRunner, 2 * GIB, 2000),
            admission(2, Category::TypeCheck, 2 * GIB, 2005),
        ],
        ..State::default()
    };
    let reserved = prune(&mut state, &source.procs, &memory(&source), 2_010_000);
    assert_eq!(reserved.running.len(), 2);
    // 2 GiB less the test run's tree, plus 2 GiB less the type-check's tree.
    let shells = 2 * 10 * MIB;
    assert_eq!(reserved.bytes, 4 * GIB - GIB - GIB / 2 - shells);
}

#[test]
fn an_unseen_command_is_reserved_for_twenty_seconds() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    let mut state = State {
        running: vec![admission(1, Category::TestRunner, GIB, 2000)],
        ..State::default()
    };
    let reserved = prune(
        &mut state,
        &source.procs,
        &memory(&source),
        2_000_000 + 19_000,
    );
    assert_eq!(reserved.running.len(), 1);
    let reserved = prune(
        &mut state,
        &source.procs,
        &memory(&source),
        2_000_000 + 21_000,
    );
    assert!(reserved.running.is_empty());
    assert!(state.running.is_empty());
}

#[test]
fn a_finished_command_is_dropped_at_once() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(111, Some(100), 2001, "node node_modules/.bin/vitest run").cwd(REPO));
    let mut state = State {
        running: vec![admission(1, Category::TestRunner, GIB, 2000)],
        ..State::default()
    };
    prune(&mut state, &source.procs, &memory(&source), 2_002_000);
    assert!(state.running[0].seen);
    source.remove(111);
    let reserved = prune(&mut state, &source.procs, &memory(&source), 2_003_000);
    assert!(reserved.running.is_empty());
}

#[test]
fn run_now_requests_go_with_their_waiter() {
    let mut source = FakeSource::new();
    source.push(proc(500, Some(11), 2000, "overhead hook"));
    let waiter = |hook: Pid| Held {
        hook,
        hook_start: 2000,
        agent: 100,
        command: String::new(),
        category: Category::TestRunner,
        since: 2_000_000,
    };
    let mut state = State {
        held: vec![waiter(500), waiter(501)],
        run_now: vec![500, 501, 777],
        ..State::default()
    };
    prune(&mut state, &source.procs, &HashMap::new(), 2_001_000);
    assert_eq!(state.held.len(), 1);
    assert_eq!(state.run_now, vec![500]);
}

#[test]
fn concurrent_commands_from_one_agent_each_get_a_tree() {
    // Subagents: three test runs let through before any of them started.
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    for (i, pid) in [111u32, 112, 113].into_iter().enumerate() {
        source.push(
            proc(
                pid,
                Some(100),
                2005 + i as u64,
                "node node_modules/.bin/vitest run",
            )
            .cwd(REPO)
            .mem(GIB),
        );
    }
    let mut state = State {
        running: vec![
            admission(1, Category::TestRunner, GIB, 2000),
            admission(2, Category::TestRunner, GIB, 2001),
            admission(3, Category::TestRunner, GIB, 2002),
        ],
        ..State::default()
    };
    let reserved = prune(&mut state, &source.procs, &memory(&source), 2_010_000);
    assert_eq!(reserved.running.len(), 3);
    assert!(state.running.iter().all(|a| a.seen));
    // Each run already uses its whole peak, so nothing more is reserved.
    assert_eq!(reserved.bytes, 0);
}

#[test]
fn a_watcher_never_keeps_a_finished_commands_slot() {
    // The hook never holds the watcher.
    assert!(classify("npx tsc --watch").is_none());
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(110, Some(100), 2001, "/bin/zsh -c eval").cwd(REPO));
    source.push(
        proc(111, Some(110), 2001, "node node_modules/.bin/vitest run")
            .cwd(REPO)
            .mem(GIB),
    );
    // A background watcher started while the test runs.
    source.push(proc(120, Some(100), 2010, "/bin/zsh -c eval").cwd(REPO));
    source.push(proc(121, Some(120), 2010, "node node_modules/.bin/tsc --watch").cwd(REPO));
    let mut state = State {
        running: vec![admission(1, Category::TestRunner, 2 * GIB, 2000)],
        ..State::default()
    };
    let r = prune(&mut state, &source.procs, &memory(&source), 2_020_000);
    assert_eq!(r.running.len(), 1);
    // The test run ends.
    source.remove(111);
    source.remove(110);
    let r = prune(&mut state, &source.procs, &memory(&source), 3_000_000);
    assert_eq!(
        r.running.len(),
        0,
        "finished test run still holds a test slot"
    );
}
