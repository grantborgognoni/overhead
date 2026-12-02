//! Pausing runaways: what gets paused, and that nothing stays paused.

#![allow(clippy::expect_used)]

mod common;

use std::path::PathBuf;

use common::*;
use overhead_core::Sampler;
use overhead_core::ledger::Ledger;
use overhead_core::pause::{self, AUTO_RESUME_MS, Pauser};
use overhead_core::process::Pid;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("overhead-pausing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A live session whose Bash shell runs `make`, which forks `count` children.
fn storm(count: u32) -> FakeSource {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(200, Some(101), 1010, "make -j").cwd(REPO));
    for i in 0..count {
        source.push(proc(300 + i, Some(200), 1011, "make child").cwd(REPO));
    }
    source
}

/// Samples, then runs one pause tick on the sampler's source.
fn tick(sampler: &mut Sampler<FakeSource>, pauser: &mut Pauser, ledger: &Ledger, now: u64) {
    let snapshot = sampler.sample_at(now);
    pauser
        .tick(&snapshot, ledger, sampler.source_mut(), now, |_| true)
        .expect("tick");
}

fn storming(dir: &Dir) -> (Sampler<FakeSource>, Pauser, Ledger) {
    let ledger = Ledger::open(&dir.0).expect("ledger");
    let mut sampler = Sampler::new(storm(1));
    let mut pauser = Pauser::default();
    tick(&mut sampler, &mut pauser, &ledger, 1_000_000);
    for i in 1..80 {
        sampler
            .source_mut()
            .push(proc(300 + i, Some(200), 1012, "make child").cwd(REPO));
    }
    tick(&mut sampler, &mut pauser, &ledger, 1_002_000);
    (sampler, pauser, ledger)
}

#[test]
fn a_storm_is_paused_but_never_its_shell_or_agent() {
    let dir = Dir::new("scope");
    let (mut sampler, _, ledger) = storming(&dir);
    let paused = ledger.read().expect("read").paused;
    assert_eq!(paused.len(), 1);
    assert_eq!(paused[0].id, 200);
    let stopped = &sampler.source_mut().stopped;
    assert!(stopped.contains(&200) && stopped.contains(&379));
    assert!(!stopped.contains(&100), "the agent");
    assert!(!stopped.contains(&101), "the agent's shell");
}

#[test]
fn a_pause_resumes_itself_after_two_minutes() {
    let dir = Dir::new("timed");
    let (mut sampler, mut pauser, ledger) = storming(&dir);
    tick(
        &mut sampler,
        &mut pauser,
        &ledger,
        1_002_000 + AUTO_RESUME_MS - 1000,
    );
    assert!(!sampler.source_mut().stopped.is_empty());
    tick(
        &mut sampler,
        &mut pauser,
        &ledger,
        1_002_000 + AUTO_RESUME_MS,
    );
    assert!(sampler.source_mut().stopped.is_empty());
    assert!(ledger.read().expect("read").paused.is_empty());
}

#[test]
fn newcomers_under_a_paused_tree_are_paused_too() {
    let dir = Dir::new("newcomers");
    let (mut sampler, mut pauser, ledger) = storming(&dir);
    sampler
        .source_mut()
        .push(proc(999, Some(200), 1013, "make child").cwd(REPO));
    tick(&mut sampler, &mut pauser, &ledger, 1_003_000);
    assert!(sampler.source_mut().stopped.contains(&999));
    let paused = ledger.read().expect("read").paused;
    assert!(paused[0].processes.contains(&(999, 1013)));
}

#[test]
fn everything_paused_is_resumed_on_start_or_exit() {
    let dir = Dir::new("all");
    let (mut sampler, _, ledger) = storming(&dir);
    let (resumed, _) = pause::resume_all(&ledger, sampler.source_mut()).expect("resume all");
    assert_eq!(resumed, 81);
    assert!(sampler.source_mut().stopped.is_empty());
    assert!(ledger.read().expect("read").paused.is_empty());
}

#[test]
fn settling_reports_real_counts_and_keeps_what_failed() {
    let dir = Dir::new("settle");
    let (mut sampler, _, ledger) = storming(&dir);
    let source = sampler.source_mut();
    source.foreign.insert(301);
    source.remove(302);
    let settled = pause::settle(&ledger, source, (200, 1010), false)
        .expect("settle")
        .expect("paused");
    assert_eq!((settled.done, settled.gone, settled.failed), (79, 1, 1));
    // The entry stays while a process is still stopped.
    assert_eq!(ledger.read().expect("read").paused.len(), 1);
}

#[test]
fn an_entry_whose_processes_are_gone_is_dropped_by_identity() {
    let dir = Dir::new("identity");
    let (mut sampler, mut pauser, ledger) = storming(&dir);
    let source = sampler.source_mut();
    let pids: Vec<Pid> = source
        .procs
        .iter()
        .map(|p| p.pid)
        .filter(|p| *p >= 200)
        .collect();
    for pid in pids {
        source.remove(pid);
    }
    // The root's pid now belongs to a newer process.
    source.push(proc(200, Some(101), 1500, "vitest run").cwd(REPO));
    tick(&mut sampler, &mut pauser, &ledger, 1_004_000);
    assert!(ledger.read().expect("read").paused.is_empty());
    assert!(!sampler.source_mut().stopped.contains(&200));
}

#[test]
fn the_spawn_threshold_grows_with_the_machine() {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    assert_eq!(pause::PauseRules::default().spawn, (2 * cores).max(32));
}

#[test]
fn a_resumed_command_is_not_paused_again_by_old_readings() {
    let dir = Dir::new("again");
    let (mut sampler, mut pauser, ledger) = storming(&dir);
    pause::settle(&ledger, sampler.source_mut(), (200, 1010), false)
        .expect("settle")
        .expect("paused");
    for t in [1_003_000, 1_004_000, 1_005_000] {
        tick(&mut sampler, &mut pauser, &ledger, t);
    }
    assert!(ledger.read().expect("read").paused.is_empty());
    assert!(sampler.source_mut().stopped.is_empty());
}

#[test]
fn a_pause_stays_in_the_timeline_after_resume() {
    let dir = Dir::new("timeline");
    let ledger = Ledger::open(&dir.0).expect("ledger");
    let timeline = overhead_core::timeline::Timeline::new(&dir.0);
    let mut sampler = Sampler::new(storm(1));
    let mut pauser =
        Pauser::default().with_timeline(overhead_core::timeline::Timeline::new(&dir.0));
    tick(&mut sampler, &mut pauser, &ledger, 1_000_000);
    for i in 1..80 {
        sampler
            .source_mut()
            .push(proc(300 + i, Some(200), 1012, "make child").cwd(REPO));
    }
    tick(&mut sampler, &mut pauser, &ledger, 1_002_000);
    pause::resume_all(&ledger, sampler.source_mut()).expect("resume");
    let noted = timeline.pauses_since(0).expect("pauses");
    assert_eq!(noted.len(), 1);
    assert_eq!(noted[0].id, 200);
}
