//! Jobs: the top process of a piece of work, such as a test run or a dev
//! server, with everything it started. Duplicates and command history are
//! both counted in jobs, so a test runner's workers aren't copies of it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::attribution::SessionId;
use crate::category::{Category, words};
use crate::process::{Pid, descendants};
use crate::snapshot::{Duplicate, ExtraReason, Instance, SessionReport};

#[derive(Debug, Clone)]
pub(crate) struct Job {
    pub pid: Pid,
    pub start_time: u64,
    pub session: SessionId,
    pub session_alive: bool,
    pub category: Category,
    pub command: String,
    pub workspace: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub pids: Vec<Pid>,
    pub memory: u64,
    pub ports: Vec<u16>,
}

/// Every job in every session. A job is a working process with no working
/// ancestor in its session, so a database started by a test run belongs to
/// the test run.
pub(crate) fn jobs(sessions: &[SessionReport], workspaces: &HashMap<Pid, PathBuf>) -> Vec<Job> {
    let mut found = Vec::new();
    for report in sessions {
        let procs: HashMap<Pid, _> = report.processes.iter().map(|p| (p.pid, p)).collect();
        for p in &report.processes {
            if !p.category.is_work() {
                continue;
            }
            let mut ancestor = p.parent;
            let mut nested = false;
            while let Some(a) = ancestor.and_then(|a| procs.get(&a)) {
                if a.category.is_work() {
                    nested = true;
                    break;
                }
                ancestor = a.parent.filter(|next| *next != a.pid);
            }
            if nested {
                continue;
            }
            let pids: Vec<Pid> = descendants(&report.processes, p.pid, |q| q.pid, |q| q.parent)
                .iter()
                .map(|q| q.pid)
                .collect();
            let mut ports: Vec<u16> = pids
                .iter()
                .flat_map(|pid| procs[pid].ports.clone())
                .collect();
            ports.sort_unstable();
            ports.dedup();
            found.push(Job {
                pid: p.pid,
                start_time: p.start_time,
                session: report.session.id.clone(),
                session_alive: report.session.alive,
                category: p.category,
                command: normalize(&p.cmd),
                workspace: workspaces.get(&p.pid).cloned(),
                cwd: p.cwd.clone(),
                memory: pids.iter().map(|pid| procs[pid].memory).sum(),
                pids,
                ports,
            });
        }
    }
    found
}

/// A command line with the parts that differ between identical runs removed:
/// directories, ports, debugger flags and temporary paths.
pub fn normalize(cmd: &[String]) -> String {
    // From the program on, so `npx vitest` and `node .../vitest` agree.
    let start = crate::category::program_index(cmd).unwrap_or(0);
    let mut out = Vec::new();
    let mut skip_value = false;
    for (i, arg) in cmd.iter().enumerate().skip(start) {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        // The program keeps its name wherever it lives, even in a
        // temporary folder; only temporary arguments are dropped.
        if i == start {
            out.push(words("", std::slice::from_ref(arg)).remove(0));
            continue;
        }
        let flag = arg.split('=').next().unwrap_or(arg);
        if matches!(
            flag,
            "--port" | "--inspect" | "--inspect-brk" | "--dbpath" | "--tmpdir"
        ) {
            skip_value = !arg.contains('=') && flag != "--inspect" && flag != "--inspect-brk";
            continue;
        }
        if is_temp(arg) || arg.parse::<u64>().is_ok() {
            continue;
        }
        out.push(words("", std::slice::from_ref(arg)).remove(0));
    }
    out.join(" ")
}

fn is_temp(arg: &str) -> bool {
    let path = std::path::Path::new(arg);
    let tmp = std::env::temp_dir();
    [
        "/tmp",
        "/var/folders",
        "/private/var/folders",
        "/private/tmp",
    ]
    .iter()
    .any(|dir| path.starts_with(dir))
        || !tmp.as_os_str().is_empty() && path.starts_with(&tmp)
}

/// Copies of the same work. Repeated commands are grouped by work tree;
/// dev servers by directory whatever their command, since two of them in
/// one place compete for the same app.
pub(crate) fn duplicates(jobs: &[Job]) -> Vec<Duplicate> {
    let mut groups: HashMap<(Category, PathBuf, String), Vec<&Job>> = HashMap::new();
    for job in jobs {
        let key = if job.category == Category::DevServer {
            job.cwd
                .clone()
                .map(|cwd| (job.category, cwd, String::new()))
        } else {
            job.workspace
                .clone()
                .map(|w| (job.category, w, job.command.clone()))
        };
        if let Some(key) = key {
            groups.entry(key).or_default().push(job);
        }
    }
    let mut found: Vec<Duplicate> = groups
        .into_iter()
        .filter(|(_, copies)| copies.len() > 1)
        .map(|((category, place, _), mut copies)| {
            // Keep the newest copy in a live session.
            copies.sort_by_key(|j| std::cmp::Reverse((j.session_alive, j.start_time, j.pid)));
            let keep = copies[0];
            let extras = copies[1..]
                .iter()
                .map(|j| {
                    let why = if keep.session_alive && !j.session_alive {
                        ExtraReason::SessionEnded
                    } else {
                        ExtraReason::Older
                    };
                    instance(j, Some(why))
                })
                .collect();
            Duplicate {
                category,
                place: Some(place),
                command: keep.command.clone(),
                keep: instance(keep, None),
                extras,
            }
        })
        .collect();
    found.sort_by_key(|d| std::cmp::Reverse(d.extras.iter().map(|e| e.memory).sum::<u64>()));
    found
}

/// MCP servers that several sessions each started, grouped by command
/// across the machine. Copies held by idle sessions are the extras: each
/// session starts its own, so they can't be shared, but an idle session's
/// copy only matters again when someone returns to it.
pub(crate) fn mcp_duplicates(sessions: &[SessionReport]) -> Vec<Duplicate> {
    let mut groups: HashMap<String, Vec<(Job, bool)>> = HashMap::new();
    for report in sessions.iter().filter(|s| s.session.alive) {
        let procs: HashMap<Pid, _> = report.processes.iter().map(|p| (p.pid, p)).collect();
        for p in &report.processes {
            let nested = p
                .parent
                .and_then(|parent| procs.get(&parent))
                .is_some_and(|parent| parent.category == Category::McpServer);
            if p.category != Category::McpServer || nested {
                continue;
            }
            let tree = descendants(&report.processes, p.pid, |q| q.pid, |q| q.parent);
            let job = Job {
                pid: p.pid,
                start_time: p.start_time,
                session: report.session.id.clone(),
                session_alive: true,
                category: Category::McpServer,
                command: normalize(&p.cmd),
                workspace: None,
                cwd: p.cwd.clone(),
                pids: tree.iter().map(|q| q.pid).collect(),
                memory: tree.iter().map(|q| q.memory).sum(),
                ports: Vec::new(),
            };
            groups
                .entry(job.command.clone())
                .or_default()
                .push((job, report.idle));
        }
    }
    let mut found: Vec<Duplicate> = groups
        .into_values()
        .filter(|copies| copies.len() > 1)
        .filter_map(|mut copies| {
            // Keep the newest copy in a busy session, if there is one.
            copies.sort_by_key(|(j, idle)| std::cmp::Reverse((!idle, j.start_time, j.pid)));
            let (keep, _) = &copies[0];
            let extras: Vec<Instance> = copies[1..]
                .iter()
                .filter(|(_, idle)| *idle)
                .map(|(j, _)| instance(j, Some(ExtraReason::IdleSession)))
                .collect();
            (!extras.is_empty()).then(|| Duplicate {
                category: Category::McpServer,
                place: None,
                command: keep.command.clone(),
                keep: instance(keep, None),
                extras,
            })
        })
        .collect();
    found.sort_by_key(|d| std::cmp::Reverse(d.extras.iter().map(|e| e.memory).sum::<u64>()));
    found
}

fn instance(job: &Job, extra_because: Option<ExtraReason>) -> Instance {
    Instance {
        pid: job.pid,
        session: job.session.clone(),
        started_at: job.start_time,
        pids: job.pids.clone(),
        memory: job.memory,
        ports: job.ports.clone(),
        extra_because,
    }
}

/// The work tree a command ran in, for keying command history.
pub(crate) fn place(job: &Job) -> Option<&Path> {
    job.workspace.as_deref().or(job.cwd.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn normalizes_away_what_differs_between_runs() {
        let cases = [
            (
                "node /Users/dev/code/acme-api/node_modules/.bin/vite --port 5174",
                "vite",
            ),
            (
                "node /Users/dev/code/acme-api/node_modules/.bin/vite --port=5175",
                "vite",
            ),
            (
                "/Users/dev/.cache/mongodb-binaries/mongod-7.0.14 --port 50123 --dbpath /var/folders/xy/T/mongo-mem-1",
                "mongod-7.0.14",
            ),
            ("node --inspect=9229 dist/server.js", "server"),
            ("npx vitest run src/services/foo", "vitest run foo"),
            ("cargo test -p acme-core", "cargo test -p acme-core"),
        ];
        for (line, want) in cases {
            assert_eq!(normalize(&cmd(line)), want, "{line}");
        }
    }

    #[test]
    fn a_program_in_a_temporary_folder_keeps_its_name() {
        assert_eq!(normalize(&cmd("/tmp/tools/bin/eslint src")), "eslint src");
        assert_eq!(
            normalize(&cmd("/tmp/tools/bin/vitest run /tmp/out")),
            "vitest run"
        );
    }

    #[test]
    fn different_commands_stay_different() {
        assert_ne!(
            normalize(&cmd("npx vitest run src/a")),
            normalize(&cmd("npx vitest run src/b"))
        );
        assert_ne!(
            normalize(&cmd("tsc --noEmit")),
            normalize(&cmd("tsc --build"))
        );
    }
}
