mod common;

use std::collections::HashMap;
use std::time::Duration;

use common::*;
use overhead_core::attribution::SessionId;
use overhead_core::process::Pid;
use overhead_core::reclaim::{
    ApplyOptions, Outcome, PlanRequest, ProcessControl, Reason, RefusalReason, Signal, SignalError,
    Target, apply, plan,
};
use overhead_core::{Sampler, Snapshot};

const SESSION: &str = "5d1c3f9e-0000-4000-8000-00000000c0de";

/// One live session with a dev server and a test run, and the leftovers of
/// an ended session.
fn snapshot() -> Snapshot {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(102, Some(101), 1010, "node node_modules/.bin/vite")
            .cwd(REPO)
            .mem(300 * MIB),
    );
    source.push(
        proc(103, Some(101), 1020, "node node_modules/.bin/vitest run")
            .cwd(REPO)
            .mem(5 * GIB),
    );
    source.push(
        proc(
            104,
            Some(103),
            1021,
            "node node_modules/vitest/dist/workers/forks.js",
        )
        .cwd(REPO)
        .mem(GIB),
    );
    source.push(proc(300, Some(1), 900, "/bin/zsh -c -l eval").cwd(WORKTREE));
    source.push(
        proc(301, Some(300), 901, "node node_modules/.bin/nodemon")
            .cwd(WORKTREE)
            .mem(200 * MIB)
            .claude_marked(999, SESSION),
    );
    source.push(
        proc(302, Some(301), 902, "node dist/server.js")
            .cwd(WORKTREE)
            .mem(500 * MIB)
            .claude_marked(999, SESSION),
    );
    Sampler::new(source).sample_at(2_000_000)
}

fn pids(targets: &[Target]) -> Vec<Pid> {
    let mut pids: Vec<Pid> = targets.iter().map(|t| t.pid).collect();
    pids.sort_unstable();
    pids
}

#[test]
fn selects_only_work_from_an_ended_session() {
    let plan = plan(&snapshot(), &PlanRequest::default());
    // The dev server is selected; its shell and a server Overhead can't
    // place in a work category are offered.
    assert_eq!(pids(&plan.selected), vec![301]);
    assert_eq!(pids(&plan.offered), vec![300, 302]);
    assert!(plan.selected.iter().all(|t| t.reason == Reason::Leftover));
    assert_eq!(plan.memory(), 200 * MIB);
}

#[test]
fn a_named_pid_in_a_live_session_is_selected_with_its_children() {
    let request = PlanRequest {
        session: Some(SessionId("claude-100-1000".into())),
        pids: vec![102, 100, 4242],
    };
    let plan = plan(&snapshot(), &request);
    assert_eq!(pids(&plan.selected), vec![102]);
    assert_eq!(plan.selected[0].reason, Reason::Requested);
    let refused: Vec<_> = plan.refused.iter().map(|r| (r.pid, r.why)).collect();
    assert_eq!(
        refused,
        vec![
            (100, RefusalReason::Agent),
            (4242, RefusalReason::NotInASession)
        ]
    );
    // The session filter leaves the ended session out.
    assert!(plan.selected.iter().all(|t| t.session_alive));
}

/// A machine where each pid has a start time and some ignore SIGTERM.
#[derive(Default)]
struct FakeControl {
    running: HashMap<Pid, u64>,
    stubborn: Vec<Pid>,
    foreign: Vec<Pid>,
    signals: Vec<(Pid, Signal)>,
    available: u64,
}

impl ProcessControl for FakeControl {
    fn start_time(&mut self, pid: Pid) -> Option<u64> {
        self.running.get(&pid).copied()
    }

    fn signal(&mut self, pid: Pid, start: u64, signal: Signal) -> Result<(), SignalError> {
        if self.running.get(&pid) != Some(&start) {
            return Err(SignalError::Gone);
        }
        if self.foreign.contains(&pid) {
            return Err(SignalError::NotPermitted);
        }
        self.signals.push((pid, signal));
        if signal == Signal::Kill || !self.stubborn.contains(&pid) {
            self.running.remove(&pid);
            self.available += GIB;
        }
        Ok(())
    }

    fn available_memory(&mut self) -> u64 {
        self.available
    }

    fn sleep(&mut self, _: Duration) {}
}

fn target(pid: Pid, start_time: u64) -> Target {
    Target {
        pid,
        start_time,
        session: SessionId("claude-999-gone".into()),
        session_alive: false,
        name: "node".into(),
        cmd: vec!["node".into()],
        cwd: None,
        category: overhead_core::category::Category::Other,
        memory: GIB,
        reason: Reason::Leftover,
    }
}

#[test]
fn apply_never_signals_a_reused_pid() {
    let mut control = FakeControl::default();
    control.running.insert(1, 100);
    control.running.insert(2, 999); // pid 2 now belongs to a newer process
    control.running.insert(4, 100);
    control.stubborn.push(4);
    control.running.insert(5, 100);
    control.foreign.push(5);
    let targets = [
        target(1, 100),
        target(2, 100),
        target(3, 100),
        target(4, 100),
        target(5, 100),
    ];

    let report = apply(&targets, &mut control, ApplyOptions::default());
    let outcomes: Vec<_> = report
        .results
        .iter()
        .map(|r| (r.target.pid, r.outcome))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (1, Outcome::Stopped),
            (2, Outcome::PidReused),
            (3, Outcome::AlreadyGone),
            (4, Outcome::Killed),
            (5, Outcome::NotPermitted),
        ]
    );
    assert!(control.signals.iter().all(|(pid, _)| *pid != 2));
    assert!(control.running.contains_key(&2));
    assert_eq!(report.available_after - report.available_before, 2 * GIB);
}

#[test]
fn without_force_a_stubborn_process_is_left_running() {
    let mut control = FakeControl::default();
    control.running.insert(4, 100);
    control.stubborn.push(4);
    let options = ApplyOptions {
        force: false,
        ..ApplyOptions::default()
    };
    let report = apply(&[target(4, 100)], &mut control, options);
    assert_eq!(report.results[0].outcome, Outcome::StillRunning);
    assert_eq!(control.signals, vec![(4, Signal::Terminate)]);
}

#[test]
fn a_pid_reused_during_the_grace_period_is_not_killed() {
    struct Recycling(FakeControl);
    impl ProcessControl for Recycling {
        fn start_time(&mut self, pid: Pid) -> Option<u64> {
            self.0.start_time(pid)
        }
        fn signal(&mut self, pid: Pid, start: u64, signal: Signal) -> Result<(), SignalError> {
            self.0.signal(pid, start, signal)?;
            // The target exits and a new process takes its pid at once.
            self.0.running.insert(pid, 555);
            Ok(())
        }
        fn available_memory(&mut self) -> u64 {
            0
        }
        fn sleep(&mut self, _: Duration) {}
    }
    let mut control = Recycling(FakeControl::default());
    control.0.running.insert(7, 100);
    control.0.stubborn.push(7);
    let report = apply(&[target(7, 100)], &mut control, ApplyOptions::default());
    assert_eq!(report.results[0].outcome, Outcome::Stopped);
    assert_eq!(control.0.signals, vec![(7, Signal::Terminate)]);
}
