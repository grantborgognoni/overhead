//! Spawns a real process tree, orphans it, and checks that it is attributed
//! to its ended session and that `apply` stops exactly those processes.
//! It signals only processes it started itself.

#![cfg(unix)]

use std::collections::BTreeSet;
use std::process::Command;
use std::time::{Duration, Instant};

use overhead_core::ProcessSource;
use overhead_core::Sampler;
use overhead_core::attribution::Evidence;
use overhead_core::process::Pid;
use overhead_core::reclaim::{
    self, ApplyOptions, Outcome, PlanRequest, ProcessControl, Reason, Signal,
};
use overhead_core::system::SystemSource;

/// Kills the test's own processes if an assertion fails first.
struct Cleanup(Vec<(Pid, u64)>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let Ok(mut control) = SystemSource::new() else {
            return;
        };
        for &(pid, start) in &self.0 {
            let _ = control.signal(pid, start, Signal::Kill);
        }
    }
}

/// The child processes. They run this test binary rather than `sleep`
/// because macOS hides the environment of its own signed binaries from other
/// processes, so markers on `/bin/sleep` would be invisible. They run it
/// under the name `vitest`, since only work like a test run is stopped by
/// default.
#[test]
#[ignore = "a child process of orphaned_children_are_attributed_and_stopped"]
fn sleeper() {
    if std::env::var_os("OVERHEAD_TEST_SLEEPER").is_some() {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// A pid with no process behind it, for an agent that has exited.
#[allow(clippy::expect_used)]
fn exited_pid() -> Pid {
    let mut child = Command::new("true").spawn().expect("spawn true");
    child.wait().expect("wait for true");
    child.id()
}

#[test]
fn orphaned_children_are_attributed_and_stopped() {
    let agent_pid = exited_pid();
    let session_id = format!("overhead-test-{}-{}", std::process::id(), agent_pid);
    let dir = std::env::temp_dir().join(format!("overhead-reparenting-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let sleeper = dir.join("vitest");
    let _ = std::fs::remove_file(&sleeper);
    std::fs::hard_link(std::env::current_exe().expect("test binary"), &sleeper)
        .or_else(|_| std::fs::copy(std::env::current_exe()?, &sleeper).map(|_| ()))
        .expect("link the sleeper");
    let mut shell = Command::new("sh")
        .args(["-c", r#""$0" "$@" & "$0" "$@" & wait"#])
        .arg(&sleeper)
        .args(["--exact", "sleeper", "--ignored", "--quiet"])
        .env("OVERHEAD_TEST_SLEEPER", "1")
        .env("CLAUDECODE", "1")
        .env("CLAUDE_PID", agent_pid.to_string())
        .env("CLAUDE_CODE_SESSION_ID", &session_id)
        .spawn()
        .expect("spawn sh");
    let shell_pid = shell.id();

    let mut source = SystemSource::new().expect("process table");
    let deadline = Instant::now() + Duration::from_secs(10);
    let sleeps = loop {
        let found: Vec<(Pid, u64)> = source
            .processes()
            .into_iter()
            .filter(|p| p.parent == Some(shell_pid))
            .map(|p| (p.pid, p.start_time))
            .collect();
        if found.len() == 2 {
            break found;
        }
        assert!(Instant::now() < deadline, "the sleepers didn't start");
        std::thread::sleep(Duration::from_millis(50));
    };
    let _cleanup = Cleanup(sleeps.clone());
    let expected: BTreeSet<Pid> = sleeps.iter().map(|s| s.0).collect();

    // Orphan the sleepers: their parent dies and they are re-parented.
    shell.kill().expect("kill sh");
    shell.wait().expect("reap sh");

    let snapshot = Sampler::system().expect("sampler").sample();
    let session = snapshot
        .sessions
        .iter()
        .find(|s| s.session.resume_id.as_deref() == Some(&*session_id))
        .expect("the ended session is reported");
    assert!(!session.session.alive);
    assert_eq!(session.session.pid, Some(agent_pid));
    let attributed: BTreeSet<Pid> = session.processes.iter().map(|p| p.pid).collect();
    assert_eq!(attributed, expected);
    assert!(
        session
            .processes
            .iter()
            .all(|p| p.session_ended && p.evidence == Evidence::Marker)
    );

    let request = PlanRequest {
        session: Some(session.session.id.clone()),
        ..PlanRequest::default()
    };
    let plan = reclaim::plan(&snapshot, &request);
    let selected: BTreeSet<Pid> = plan.selected.iter().map(|t| t.pid).collect();
    // Never apply a plan that holds anything but this test's own processes.
    assert_eq!(selected, expected);
    assert!(plan.selected.iter().all(|t| t.reason == Reason::Leftover));

    let options = ApplyOptions {
        grace_ms: 5000,
        force: true,
    };
    let report = reclaim::apply(
        &plan.selected,
        &mut SystemSource::new().expect("control"),
        options,
    );
    for applied in &report.results {
        assert_eq!(applied.outcome, Outcome::Stopped, "{}", applied.target.pid);
    }
    let mut control = SystemSource::new().expect("control");
    for (pid, start) in sleeps {
        assert_ne!(control.start_time(pid), Some(start), "{pid} still runs");
    }
    let _ = std::fs::remove_dir_all(dir);
}
