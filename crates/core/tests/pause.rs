//! Pauses, resumes and stops a process this test spawned itself.

#![cfg(unix)]
#![allow(clippy::expect_used)]

use std::process::Command;
use std::time::{Duration, Instant};

use overhead_core::ProcessSource;
use overhead_core::ledger::{Ledger, Paused};
use overhead_core::pause;
use overhead_core::reclaim::{ProcessControl, Signal};
use overhead_core::system::SystemSource;

/// The state letter `ps` shows: `T` for stopped.
fn state(pid: u32) -> String {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn pause_resume_and_stop_a_spawned_process() {
    let dir = std::env::temp_dir().join(format!("overhead-pause-{}", std::process::id()));
    let ledger = Ledger::open(&dir).expect("ledger");
    let mut child = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let pid = child.id();
    let mut control = SystemSource::new().expect("table");
    let start = control
        .processes()
        .into_iter()
        .find(|p| p.pid == pid)
        .expect("sleep is listed")
        .start_time;
    let pause_it = |ledger: &Ledger, control: &mut SystemSource| {
        ledger
            .update(|s| {
                s.paused.push(Paused {
                    id: pid,
                    root_start: start,
                    session: "test".into(),
                    command: vec!["sleep".into(), "30".into()],
                    processes: vec![(pid, start)],
                    reason: "test".into(),
                    at: 0,
                })
            })
            .expect("record");
        control.signal(pid, start, Signal::Pause).expect("pause");
        eventually("sleep stops", || state(pid).starts_with('T'));
    };

    // A start time that doesn't match is refused, so a reused pid is safe.
    assert!(control.signal(pid, start + 999, Signal::Pause).is_err());

    pause_it(&ledger, &mut control);
    assert_eq!(
        pause::resume_all(&ledger, &mut control)
            .expect("resume all")
            .0,
        1
    );
    eventually("sleep runs again", || !state(pid).starts_with('T'));
    assert!(ledger.read().expect("read").paused.is_empty());

    pause_it(&ledger, &mut control);
    let settled = pause::settle(&ledger, &mut control, (pid, start), true)
        .expect("settle")
        .expect("paused");
    assert_eq!(settled.done, 1);
    child.wait().expect("reap sleep");
    assert_eq!(control.start_time(pid), None);
    let _ = std::fs::remove_dir_all(dir);
}
