//! What the default plan may stop. Each case is a process a careless rule
//! would stop: one that hosts a live agent, belongs to a live session, or
//! was never the agent's to begin with.

mod common;

use common::*;
use overhead_core::Sampler;
use overhead_core::process::Pid;
use overhead_core::reclaim::{Plan, PlanRequest, plan};

const SESSION: &str = "5d1c3f9e-0000-4000-8000-00000000c0de";

fn plan_for(source: FakeSource) -> Plan {
    plan(
        &Sampler::new(source).sample_at(3_000_000),
        &PlanRequest::default(),
    )
}

fn selected(plan: &Plan) -> Vec<Pid> {
    plan.selected.iter().map(|t| t.pid).collect()
}

#[test]
fn a_tmux_server_hosting_a_live_agent_is_left_alone() {
    let mut source = FakeSource::new();
    // Started from an ended session's Bash tool, then a person opened a pane
    // in it and started a new agent there.
    source.push(
        proc(500, Some(1), 900, "tmux new -d")
            .cwd(REPO)
            .claude_marked(999, SESSION),
    );
    source.push(
        proc(501, Some(500), 950, "-zsh")
            .cwd(REPO)
            .claude_marked(999, SESSION),
    );
    source.push(proc(600, Some(501), 2000, "claude").cwd(REPO));
    source.push(proc(601, Some(600), 2005, "/bin/zsh -c -l eval").cwd(REPO));
    assert!(selected(&plan_for(source)).is_empty());
}

#[test]
fn a_database_a_live_codex_session_started_is_left_alone() {
    let mut source = FakeSource::new();
    source.dirs.insert("/opt/pgdata".into());
    source.push(proc(700, Some(11), 1000, "codex").cwd(REPO));
    source.push(
        proc(701, Some(700), 1001, "/bin/zsh -lc pg_ctl")
            .cwd(REPO)
            .codex_marked(),
    );
    source.push(
        proc(702, Some(1), 1002, "postgres -D /opt/pgdata")
            .cwd("/opt/pgdata")
            .codex_marked(),
    );
    assert!(selected(&plan_for(source)).is_empty());
}

#[test]
fn a_linux_desktop_app_an_ended_session_opened_is_left_alone() {
    let mut source = FakeSource::new();
    source.push(
        proc(800, Some(1), 900, "/usr/share/code/code --unity-launch")
            .cwd(REPO)
            .claude_marked(999, SESSION),
    );
    source.push(
        proc(801, Some(800), 901, "/usr/share/code/code --type=renderer")
            .cwd(REPO)
            .claude_marked(999, SESSION),
    );
    let plan = plan_for(source);
    assert!(selected(&plan).is_empty());
}

#[test]
fn a_running_agent_pid_is_never_an_ended_session() {
    let mut source = FakeSource::new();
    // The agent runs in a form Overhead doesn't count as a session.
    source.push(proc(100, Some(11), 1000, "claude mcp").cwd(REPO));
    source.push(
        proc(101, Some(1), 1005, "node node_modules/.bin/vite")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );
    let plan = plan_for(source);
    assert!(selected(&plan).is_empty());
    assert!(plan.offered.is_empty());
}

#[test]
fn a_process_manager_is_not_adopted_by_an_ended_session() {
    let mut source = FakeSource::new();
    source.push(
        proc(
            900,
            Some(1),
            500,
            "node /opt/homebrew/lib/node_modules/pm2/lib/Daemon.js",
        )
        .cwd("/Users/dev"),
    );
    source.push(proc(901, Some(900), 510, "node /Users/dev/side/app.js").cwd("/Users/dev"));
    source.push(
        proc(902, Some(900), 950, "node dist/server.js")
            .cwd(REPO)
            .claude_marked(999, SESSION),
    );
    let plan = plan_for(source);
    assert!(!selected(&plan).contains(&900));
    assert!(!selected(&plan).contains(&901));
}

#[test]
fn codex_leftovers_without_a_pid_are_only_offered() {
    let mut source = FakeSource::new();
    source.push(proc(700, Some(11), 1000, "codex").cwd(REPO));
    source.push(
        proc(702, Some(1), 1002, "node node_modules/.bin/vite")
            .cwd(WORKTREE)
            .codex_marked(),
    );
    let plan = plan_for(source);
    assert!(selected(&plan).is_empty());
}

#[test]
fn a_nested_agents_detached_child_belongs_to_a_live_session() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.push(
        proc(120, Some(101), 1100, "claude -p do-stuff")
            .cwd(REPO)
            .claude_marked(100, SESSION),
    );
    source.push(
        proc(130, Some(1), 1200, "node node_modules/.bin/vite")
            .cwd(REPO)
            .claude_marked(120, SESSION),
    );
    assert!(selected(&plan_for(source)).is_empty());
}

#[test]
fn a_workspace_guess_is_never_selected() {
    let sub = "/Users/dev/code/acme-api/packages/web";
    let mut source = FakeSource::new();
    source.dirs.insert(sub.into());
    source.push(proc(100, Some(11), 1000, "claude").cwd(sub));
    source.push(proc(700, Some(1), 1100, "node dist/worker.js").cwd(REPO));
    let mut sampler = Sampler::new(source);
    sampler.sample_at(1_200_000);
    sampler.source_mut().remove(100);
    sampler.source_mut().dirs.remove(std::path::Path::new(sub));
    let plan = plan(&sampler.sample_at(1_300_000), &PlanRequest::default());
    assert!(selected(&plan).is_empty());
}

#[test]
fn only_work_from_a_provably_ended_session_is_selected() {
    let mut source = FakeSource::new();
    source.push(proc(300, Some(1), 900, "/bin/zsh -c -l eval").cwd(WORKTREE));
    source.push(
        proc(301, Some(300), 901, "node node_modules/.bin/nodemon")
            .cwd(WORKTREE)
            .claude_marked(999, SESSION),
    );
    source.push(
        proc(302, Some(1), 902, "caffeinate -i")
            .cwd(WORKTREE)
            .claude_marked(999, SESSION),
    );
    let plan = plan_for(source);
    assert_eq!(selected(&plan), vec![301]);
    let mut offered: Vec<Pid> = plan.offered.iter().map(|t| t.pid).collect();
    offered.sort_unstable();
    assert_eq!(offered, vec![300, 302]);
}

#[test]
fn a_pid_outside_the_named_session_is_refused() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    source.claude(200, 1100, REPO);
    source.push(proc(202, Some(201), 1110, "node node_modules/.bin/vite").cwd(REPO));
    let snapshot = Sampler::new(source).sample_at(3_000_000);
    let request = PlanRequest {
        session: Some(overhead_core::attribution::SessionId(
            "claude-100-1000".into(),
        )),
        pids: vec![202],
    };
    let plan = plan(&snapshot, &request);
    assert!(plan.selected.is_empty());
    assert_eq!(plan.refused.len(), 1);
}

#[test]
fn a_pause_never_takes_a_nested_agent_or_its_shell() {
    let mut source = FakeSource::new();
    source.claude(100, 1000, REPO);
    // The outer session's shell runs a nested agent, which runs a test.
    source.push(proc(120, Some(101), 1100, "claude -p fix-tests").cwd(REPO));
    source.push(proc(121, Some(120), 1101, "node node_modules/.bin/vitest run").cwd(REPO));
    source.push(proc(102, Some(100), 1200, "make -j").cwd(REPO));
    let snapshot = Sampler::new(source).sample_at(3_000_000);
    let roots: Vec<Pid> = overhead_core::pause::trees(&snapshot)
        .iter()
        .flat_map(|t| t.processes.iter().map(|(pid, _)| *pid))
        .collect();
    assert!(roots.contains(&102));
    assert!(roots.contains(&121));
    assert!(!roots.contains(&101), "the shell hosting the nested agent");
    assert!(!roots.contains(&120), "the nested agent");
}
