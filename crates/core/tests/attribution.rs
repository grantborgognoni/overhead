mod common;

use std::path::{Path, PathBuf};

use common::*;
use overhead_core::ProcessSource;
use overhead_core::attribution::{Attribution, Evidence, Session, attribute};
use overhead_core::process::Agent;

const SESSION: &str = "5d1c3f9e-0000-4000-8000-00000000c0de";

fn run(source: &FakeSource, remembered: &[Session]) -> Attribution {
    attribute(&source.procs, remembered, 10_000, &|p: &Path| {
        source.path_exists(p)
    })
}

fn session_of(a: &Attribution, pid: u32) -> Option<(&Session, Evidence)> {
    let link = a.links.get(&pid)?;
    Some((&a.sessions[link.session], link.evidence))
}

#[test]
fn ancestry_attributes_a_live_sessions_tree() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(102, Some(101), 1010, "node node_modules/.bin/vitest run")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );
    source.push(
        proc(
            103,
            Some(102),
            1011,
            "node node_modules/vitest/dist/workers/forks.js",
        )
        .cwd(REPO)
        .claude_marked(100, SESSION),
    );

    let a = run(&source, &[]);
    assert_eq!(a.sessions.len(), 1);
    let s = &a.sessions[0];
    assert!(s.alive);
    assert_eq!(s.pid, Some(100));
    assert_eq!(s.workspace.as_deref(), Some(Path::new(REPO)));
    assert_eq!(s.resume_id.as_deref(), Some(SESSION));
    assert_eq!(session_of(&a, 100).map(|x| x.1), Some(Evidence::Agent));
    for pid in [101, 102, 103] {
        assert_eq!(
            session_of(&a, pid).map(|x| x.1),
            Some(Evidence::Ancestry),
            "{pid}"
        );
    }
    for pid in [1, 10, 11] {
        assert!(session_of(&a, pid).is_none(), "{pid}");
    }
}

#[test]
fn a_detached_child_of_a_live_agent_stays_with_it() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(200, Some(1), 1050, "node node_modules/.bin/vite")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );

    let a = run(&source, &[]);
    let (session, evidence) = session_of(&a, 200).expect("attributed");
    assert_eq!(evidence, Evidence::Marker);
    assert!(session.alive);
    assert!(session.alive);
}

#[test]
fn leftovers_of_a_dead_agent_form_an_ended_session() {
    let mut source = FakeSource::new();
    // The shell lost its agent, and Claude Code sets markers inside the
    // shell, so only its child carries them.
    source.push(proc(300, Some(1), 900, "/bin/zsh -c -l eval").cwd(WORKTREE));
    source.push(
        proc(301, Some(300), 901, "node node_modules/.bin/nodemon")
            .cwd(WORKTREE)
            .claude_marked(999, SESSION),
    );
    source.push(
        proc(302, Some(301), 902, "node dist/server.js")
            .cwd(WORKTREE)
            .claude_marked(999, SESSION),
    );

    let a = run(&source, &[]);
    let (session, evidence) = session_of(&a, 301).expect("attributed");
    assert_eq!(evidence, Evidence::Marker);
    assert!(!session.alive);
    assert!(!session.alive);
    assert_eq!(session.pid, Some(999));
    assert_eq!(session.resume_id.as_deref(), Some(SESSION));
    assert_eq!(session.workspace.as_deref(), Some(Path::new(WORKTREE)));
    assert_eq!(session_of(&a, 302).map(|x| x.1), Some(Evidence::Marker));
    assert_eq!(
        session_of(&a, 300).map(|x| x.0.id.clone()),
        Some(session.id.clone())
    );
}

#[test]
fn a_recycled_agent_pid_is_a_different_session() {
    let mut source = FakeSource::new();
    // A new claude now runs as pid 100, but this orphan started before it.
    source.claude(100, 5000, REPO);
    source.push(
        proc(400, Some(1), 1000, "node node_modules/.bin/vite")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );
    // Its pid also names an old parent: a child older than its "parent" was
    // re-parented and the parent's pid reused.
    source.push(
        proc(401, Some(101), 1001, "node dist/server.js")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );

    let a = run(&source, &[]);
    for pid in [400, 401] {
        let (session, _) = session_of(&a, pid).expect("attributed");
        assert!(!session.alive, "{pid}");
        assert_ne!(session.started_at, Some(5000), "{pid}");
    }
}

#[test]
fn a_deleted_worktree_orphans_its_processes() {
    let mut source = FakeSource::new();
    source.push(
        proc(500, Some(1), 900, "node node_modules/.bin/vite")
            .cwd(GONE_WORKTREE)
            .claude_marked(998, SESSION),
    );
    // A live session whose own worktree was removed under it.
    source.claude(600, 1000, GONE_WORKTREE);

    let a = run(&source, &[]);
    let (dead, _) = session_of(&a, 500).expect("attributed");
    assert!(dead.workspace_deleted);
    assert_eq!(dead.workspace.as_deref(), Some(Path::new(GONE_WORKTREE)));
    let (live, _) = session_of(&a, 600).expect("attributed");
    assert!(live.alive);
    assert!(live.workspace_deleted);
    assert!(live.workspace_deleted);
}

#[test]
fn the_workspace_guess_needs_a_reparented_process_started_after_the_session() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(proc(700, Some(1), 1100, "node dist/worker.js").cwd(REPO));
    source.push(proc(701, Some(1), 900, "node dist/worker.js").cwd(REPO));
    // Started from the user's own terminal.
    source.push(proc(702, Some(11), 1100, "node dist/worker.js").cwd(REPO));

    let a = run(&source, &[]);
    assert_eq!(session_of(&a, 700).map(|x| x.1), Some(Evidence::Workspace));
    assert!(session_of(&a, 701).is_none());
    assert!(session_of(&a, 702).is_none());
}

#[test]
fn a_remembered_session_keeps_its_leftovers_after_it_ends() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    let first = run(&source, &[]);

    source.remove(100);
    source.remove(101);
    source.push(proc(800, Some(1), 1200, "node dist/worker.js").cwd(REPO));
    let second = attribute(&source.procs, &first.sessions, 20_000, &|p: &Path| {
        source.path_exists(p)
    });
    let (session, evidence) = session_of(&second, 800).expect("attributed");
    assert_eq!(evidence, Evidence::Workspace);
    assert!(!session.alive);
    assert_eq!(session.id, first.sessions[0].id);
}

#[test]
fn desktop_apps_an_agent_opened_are_left_alone() {
    let mut source = FakeSource::new();
    source.push(
        proc(
            900,
            Some(1),
            900,
            "/Applications/Docker.app/Contents/MacOS/Docker",
        )
        .claude_marked(999, SESSION),
    );
    source.push(
        proc(
            901,
            Some(900),
            901,
            "/Applications/Docker.app/Contents/MacOS/com.docker.backend",
        )
        .claude_marked(999, SESSION),
    );
    // A browser under test automation is an app bundle too, and counts.
    source.push(proc(
        902,
        Some(1),
        902,
        "/Users/dev/Library/Caches/ms-playwright/chromium-1200/chrome-mac/Chromium.app/Contents/MacOS/Chromium --headless=new",
    ).claude_marked(999, SESSION));

    let a = run(&source, &[]);
    assert!(session_of(&a, 900).is_none());
    assert!(session_of(&a, 901).is_none());
    assert!(session_of(&a, 902).is_some());
}

#[test]
fn codex_sessions_and_their_leftovers() {
    let mut source = FakeSource::new();
    // The npm launcher and the native binary it starts are one session.
    source.push(
        proc(
            1000,
            Some(11),
            1000,
            "node /opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
        )
        .cwd(REPO),
    );
    source.push(
        proc(
            1001,
            Some(1000),
            1001,
            "/opt/homebrew/lib/node_modules/@openai/codex/vendor/codex",
        )
        .cwd(REPO),
    );
    source.push(
        proc(1002, Some(1001), 1010, "cargo test")
            .cwd(REPO)
            .codex_marked(),
    );
    // Codex doesn't record its pid, so a detached child is matched by work tree.
    source.push(
        proc(1003, Some(1), 1020, "node node_modules/.bin/vite")
            .cwd(REPO)
            .codex_marked(),
    );
    // And a leftover in a work tree with no live Codex session.
    source.push(
        proc(1004, Some(1), 900, "node node_modules/.bin/vite")
            .cwd(WORKTREE)
            .codex_marked(),
    );

    let a = run(&source, &[]);
    let live: Vec<&Session> = a.sessions.iter().filter(|s| s.alive).collect();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].agent, Agent::Codex);
    assert_eq!(live[0].pid, Some(1000));
    for pid in [1001, 1002, 1003] {
        assert_eq!(
            session_of(&a, pid).map(|x| x.0.pid),
            Some(Some(1000)),
            "{pid}"
        );
    }
    let (gone, evidence) = session_of(&a, 1004).expect("attributed");
    assert_eq!(evidence, Evidence::Marker);
    assert!(!gone.alive);
    assert_eq!(gone.agent, Agent::Codex);
    assert_eq!(gone.workspace, Some(PathBuf::from(WORKTREE)));
}

#[test]
fn a_cycle_in_the_table_does_not_hang() {
    let mut source = FakeSource::new();
    source.push(proc(1100, Some(1101), 10, "a"));
    source.push(proc(1101, Some(1100), 10, "b"));
    let a = run(&source, &[]);
    assert!(a.links.is_empty());
}
