//! Pausing never leaves a process stopped with no record, never stops an
//! agent, and never mixes up two pauses that share a pid.

#![allow(clippy::expect_used)]

mod common;
use common::*;
use overhead_core::Sampler;
use overhead_core::ledger::Ledger;
use overhead_core::pause::Pauser;

#[test]
fn an_agent_started_between_sample_and_signal_is_never_paused() {
    let dir = std::env::temp_dir().join(format!("overhead-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ledger = Ledger::open(&dir).expect("ledger");
    let mut src = FakeSource::new();
    src.claude(100, 1000, REPO);
    src.push(proc(200, Some(101), 1010, "node run-evals.js").cwd(REPO));
    let mut sampler = Sampler::new(src);
    let mut pauser = Pauser::default();
    let s = sampler.sample_at(1_000_000);
    pauser
        .tick(&s, &ledger, sampler.source_mut(), 1_000_000, |_| true)
        .expect("tick");
    for i in 0..80 {
        sampler
            .source_mut()
            .push(proc(300 + i, Some(200), 1012, "node worker").cwd(REPO));
    }
    let s = sampler.sample_at(1_002_000);
    // The command starts a nested agent after the sample, before the signals.
    sampler
        .source_mut()
        .push(proc(250, Some(200), 1013, "claude -p fix").cwd(REPO));
    pauser
        .tick(&s, &ledger, sampler.source_mut(), 1_002_000, |_| true)
        .expect("tick");
    let stopped = sampler.source_mut().stopped.clone();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(stopped.contains(&200), "storm paused");
    assert!(
        !stopped.contains(&250),
        "the nested agent 250 was SIGSTOPped"
    );
}

use overhead_core::ProcessSource;
use overhead_core::ledger::Paused;
use overhead_core::process::{Detail, MemoryMetric, Pid, ProcessInfo};
use overhead_core::reclaim::{ProcessControl, Signal, SignalError};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Delegates to a FakeSource; on the first start_time call it plays a
/// concurrent `overhead resume 210` from another process.
struct Racy {
    src: FakeSource,
    dir: PathBuf,
    armed: bool,
}
impl ProcessSource for Racy {
    fn processes(&mut self) -> Vec<ProcessInfo> {
        self.src.processes()
    }
    fn detail(&mut self, p: &[Pid]) -> HashMap<Pid, Detail> {
        self.src.detail(p)
    }
    fn path_exists(&self, p: &Path) -> bool {
        self.src.path_exists(p)
    }
    fn memory_metric(&self) -> MemoryMetric {
        self.src.memory_metric()
    }
}
impl ProcessControl for Racy {
    fn start_time(&mut self, pid: Pid) -> Option<u64> {
        if self.armed {
            self.armed = false;
            let l = Ledger::open(&self.dir).expect("ledger");
            overhead_core::pause::settle(&l, &mut self.src, (210, 1010), false).expect("settle");
        }
        self.src.start_time(pid)
    }
    fn signal(&mut self, pid: Pid, s: u64, sig: Signal) -> Result<(), SignalError> {
        self.src.signal(pid, s, sig)
    }
    fn available_memory(&mut self) -> u64 {
        0
    }
    fn sleep(&mut self, _: std::time::Duration) {}
}

fn table() -> FakeSource {
    let mut src = FakeSource::new();
    src.claude(100, 1000, REPO);
    src.push(proc(200, Some(101), 1010, "make a").cwd(REPO));
    src.push(proc(210, Some(101), 1010, "make b").cwd(REPO));
    src.push(proc(211, Some(210), 1020, "cc x").cwd(REPO));
    src
}

#[test]
fn a_newcomer_is_never_stopped_without_a_record() {
    let dir = std::env::temp_dir().join(format!("overhead-probe2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ledger = Ledger::open(&dir).expect("ledger");
    let entry = |id: Pid| Paused {
        id,
        root_start: 1010,
        session: "s".into(),
        command: vec!["make".into()],
        processes: vec![(id, 1010)],
        reason: "r".into(),
        at: 1_000_000,
    };
    ledger
        .update(|s| {
            s.paused.push(entry(200));
            s.paused.push(entry(210));
        })
        .expect("seed");
    let mut sampler = Sampler::new(table());
    let snap = sampler.sample_at(1_001_000);
    let mut racy = Racy {
        src: table(),
        dir: dir.clone(),
        armed: true,
    };
    racy.src.stopped.extend([200, 210]);
    Pauser::default()
        .tick(&snap, &ledger, &mut racy, 1_001_000, |_| true)
        .expect("tick");
    let recorded: Vec<Pid> = ledger
        .read()
        .expect("read")
        .paused
        .iter()
        .flat_map(|p| p.processes.iter().map(|x| x.0))
        .collect();
    let stopped = racy.src.stopped.contains(&211);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !(stopped && !recorded.contains(&211)),
        "211 is SIGSTOPped but in no ledger entry; nothing will ever resume it"
    );
}

#[test]
fn a_reused_root_pid_never_mixes_up_two_pauses() {
    let dir = std::env::temp_dir().join(format!("overhead-probe3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ledger = Ledger::open(&dir).expect("ledger");
    let mut src = FakeSource::new();
    src.claude(100, 1000, REPO);
    // Old entry A: root 200 is gone, its `sudo` child (another user) lives on.
    src.push(proc(205, Some(1), 1010, "sudo dtrace").cwd(REPO));
    src.foreign.insert(205);
    // New command B reuses pid 200 and is paused.
    src.push(proc(200, Some(101), 1500, "make").cwd(REPO));
    src.stopped.insert(200);
    let entry = |start: u64, procs: Vec<(Pid, u64)>, at: u64| Paused {
        id: 200,
        root_start: start,
        session: "s".into(),
        command: vec![],
        processes: procs,
        reason: "r".into(),
        at,
    };
    ledger
        .update(|s| {
            s.paused
                .push(entry(1010, vec![(200, 1010), (205, 1010)], 0));
            s.paused.push(entry(1500, vec![(200, 1500)], 0));
        })
        .expect("seed");
    let mut sampler = Sampler::new(src);
    for t in [1_000_000u64, 1_001_000, 1_002_000] {
        let snap = sampler.sample_at(t);
        Pauser::default()
            .tick(&snap, &ledger, sampler.source_mut(), t, |_| true)
            .expect("tick");
    }
    overhead_core::pause::resume_all(&ledger, sampler.source_mut()).expect("resume all");
    let still = sampler.source_mut().stopped.contains(&200);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !still,
        "B's root 200 stays SIGSTOPped after expiry and resume_all"
    );
}

/// Delegates to a FakeSource. When the sweep after a pause reads the table,
/// it plays another process resuming that pause, and a child starting.
struct ResumedMidSweep {
    src: FakeSource,
    dir: PathBuf,
    armed: bool,
}

impl ProcessSource for ResumedMidSweep {
    fn processes(&mut self) -> Vec<ProcessInfo> {
        if std::mem::take(&mut self.armed) {
            let ledger = Ledger::open(&self.dir).expect("ledger");
            overhead_core::pause::settle(&ledger, &mut self.src, (200, 1010), false)
                .expect("settle");
            self.src
                .push(proc(999, Some(200), 1013, "make child").cwd(REPO));
        }
        self.src.processes()
    }
    fn detail(&mut self, p: &[Pid]) -> HashMap<Pid, Detail> {
        self.src.detail(p)
    }
    fn path_exists(&self, p: &Path) -> bool {
        self.src.path_exists(p)
    }
    fn memory_metric(&self) -> MemoryMetric {
        self.src.memory_metric()
    }
}

impl ProcessControl for ResumedMidSweep {
    fn start_time(&mut self, pid: Pid) -> Option<u64> {
        self.src.start_time(pid)
    }
    fn signal(&mut self, pid: Pid, s: u64, sig: Signal) -> Result<(), SignalError> {
        self.src.signal(pid, s, sig)
    }
    fn available_memory(&mut self) -> u64 {
        0
    }
    fn sleep(&mut self, _: std::time::Duration) {}
}

#[test]
fn the_sweep_after_a_pause_never_stops_a_child_of_a_resumed_entry() {
    let dir = std::env::temp_dir().join(format!("overhead-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ledger = Ledger::open(&dir).expect("ledger");
    let storm = |count: u32| {
        let mut src = FakeSource::new();
        src.claude(100, 1000, REPO);
        src.push(proc(200, Some(101), 1010, "make -j").cwd(REPO));
        for i in 0..count {
            src.push(proc(300 + i, Some(200), 1012, "make child").cwd(REPO));
        }
        src
    };
    let mut pauser = Pauser::default();
    let mut control = ResumedMidSweep {
        src: storm(1),
        dir: dir.clone(),
        armed: false,
    };
    let mut sampler = Sampler::new(storm(1));
    let snap = sampler.sample_at(1_000_000);
    pauser
        .tick(&snap, &ledger, &mut control, 1_000_000, |_| true)
        .expect("tick");
    control.src = storm(80);
    control.armed = true;
    let mut sampler = Sampler::new(storm(80));
    let snap = sampler.sample_at(1_002_000);
    pauser
        .tick(&snap, &ledger, &mut control, 1_002_000, |_| true)
        .expect("tick");
    let stopped = control.src.stopped.contains(&999);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!control.armed, "the storm was paused and the sweep ran");
    assert!(!stopped, "999 is stopped though its pause was resumed");
}
