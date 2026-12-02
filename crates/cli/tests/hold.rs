//! The hook binary against a pretend machine (budget mode), so the tests
//! neither depend on nor pressure the real one.

#![cfg(unix)]
#![allow(clippy::expect_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const INPUT: &str = r#"{"session_id":"s1","cwd":"/","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"npx vitest run src/utils"}}"#;

struct Env {
    dir: PathBuf,
}

impl Env {
    /// A ledger of its own and a budget of `budget_mb` that no process
    /// counts against.
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("overhead-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).expect("dir");
        Env { dir }
    }

    fn command(&self, budget_mb: u64, max_wait: u64) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_overhead"));
        command
            .env("OVERHEAD_DIR", self.dir.join("state"))
            .env("OVERHEAD_BUDGET_MB", budget_mb.to_string())
            .env("OVERHEAD_BUDGET_EXE_DIR", self.dir.join("bin"))
            .env("OVERHEAD_MAX_WAIT_SECS", max_wait.to_string());
        command
    }

    fn hook(&self, budget_mb: u64, max_wait: u64) -> Child {
        let mut child = self
            .command(budget_mb, max_wait)
            .arg("hook")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn hook");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(INPUT.as_bytes())
            .expect("write input");
        child
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn finish(child: Child) -> (String, Duration) {
    let started = Instant::now();
    let output = child.wait_with_output().expect("hook exits");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    (stdout, started.elapsed())
}

fn wait_for(path: &Path, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(path).is_ok_and(|s| s.contains(needle)) {
        assert!(Instant::now() < deadline, "{needle} never appeared");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn two_hooks_at_once_take_turns() {
    // 1 GB with a quarter held back leaves room for one 512 MB test run.
    let env = Env::new("race");
    let a = env.hook(1024, 3);
    let b = env.hook(1024, 3);
    let (out_a, _) = finish(a);
    let (out_b, _) = finish(b);
    let (fast, slow) = if out_a.is_empty() {
        (out_a, out_b)
    } else {
        (out_b, out_a)
    };
    assert!(fast.is_empty(), "one hook goes at once: {fast}");
    assert!(slow.contains("Overhead held this test run"), "{slow}");
    assert!(slow.contains("still short of memory"), "{slow}");
    assert!(slow.contains("\"additionalContext\""), "{slow}");
    // It waited out the 3 s limit, give or take one poll.
    assert!(
        slow.contains("run 3 s") || slow.contains("run 4 s"),
        "{slow}"
    );
}

#[test]
fn the_first_command_always_runs_even_without_room() {
    let env = Env::new("first");
    let started = Instant::now();
    let (out, _) = finish(env.hook(100, 60));
    assert!(out.is_empty());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn run_now_releases_a_held_command() {
    let env = Env::new("run-now");
    finish(env.hook(1024, 60));
    let held = env.hook(1024, 60);
    let id = held.id();
    wait_for(
        &env.dir.join("state/ledger.json"),
        &format!("\"hook\":{id},\"hook_start\""),
    );
    let status = env
        .command(1024, 60)
        .args(["run-now", &id.to_string()])
        .stdout(Stdio::null())
        .status()
        .expect("run-now");
    assert!(status.success());
    let (out, waited) = finish(held);
    assert!(out.contains("then you chose Run now"), "{out}");
    assert!(waited < Duration::from_secs(10));
}

#[test]
fn light_commands_pass_straight_through() {
    let env = Env::new("light");
    let mut child = env
        .command(100, 60)
        .arg("hook")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(br#"{"tool_name":"Bash","tool_input":{"command":"git status"}}"#)
        .expect("write");
    let (out, _) = finish(child);
    assert!(out.is_empty());
    assert!(!env.dir.join("state/ledger.json").exists());
}

#[test]
fn a_hook_ended_while_holding_counts_its_command_as_running() {
    let env = Env::new("sigterm");
    finish(env.hook(1024, 60));
    let held = env.hook(1024, 60);
    let id = held.id();
    let ledger = env.dir.join("state/ledger.json");
    wait_for(&ledger, &format!("\"hook\":{id},\"hook_start\""));
    let status = Command::new("kill")
        .args(["-TERM", &id.to_string()])
        .status()
        .expect("kill");
    assert!(status.success());
    let (out, waited) = finish(held);
    assert!(out.is_empty(), "{out}");
    assert!(waited < Duration::from_secs(5));
    let text = std::fs::read_to_string(ledger).expect("ledger");
    let admitted = text.split("\"waiting\"").next().unwrap_or_default();
    assert!(admitted.contains(&format!("\"hook\":{id},")), "{text}");
}
