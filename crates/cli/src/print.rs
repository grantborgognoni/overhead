//! Tables for people.

use std::io::{BufRead, Write};
use std::path::Path;

use overhead_core::process::Agent;
use overhead_core::reclaim::{self, Outcome, Plan, PlanRequest, Reason, RefusalReason, Target};
use overhead_core::snapshot::{CategoryUsage, ExtraReason, SessionReport, Snapshot};

use crate::outln;

pub fn print_json<T: serde::Serialize>(value: &T) -> anyhow::Result<()> {
    serde_json::to_writer_pretty(std::io::stdout(), value)?;
    outln!();
    Ok(())
}

pub fn print_snapshot(snapshot: &Snapshot, status: Option<String>) -> anyhow::Result<()> {
    if snapshot.sessions.is_empty() {
        outln!("No Claude Code or Codex sessions are running.");
        return Ok(());
    }
    for report in &snapshot.sessions {
        print_session(report)?;
    }

    outln!(
        "All sessions: {} across {}, {:.0}% CPU",
        bytes(snapshot.total.memory),
        count(snapshot.total.processes, "process"),
        snapshot.total.cpu_percent
    );
    for c in &snapshot.categories {
        print_category(c)?;
    }
    if let Some(status) = status {
        outln!("Memory: {status}");
    }
    if snapshot.unreadable > 0 {
        outln!(
            "{} couldn't be read, so totals may be low.",
            count(snapshot.unreadable, "process")
        );
    }
    if snapshot.memory_fallbacks > 0 {
        outln!(
            "{} counted by resident size, which overstates shared memory.",
            count(snapshot.memory_fallbacks, "process")
        );
    }

    if !snapshot.duplicates.is_empty() {
        outln!("\nDuplicates");
        for d in &snapshot.duplicates {
            let place = d
                .place
                .as_deref()
                .map_or_else(|| "every session".to_owned(), home);
            outln!(
                "  {} in {}: keep {} ({})",
                d.category.label(),
                place,
                d.keep.pid,
                d.command
            );
            for extra in &d.extras {
                let why = match extra.extra_because {
                    Some(ExtraReason::SessionEnded) => "its session ended",
                    Some(ExtraReason::IdleSession) => "held by an idle session",
                    _ => "older",
                };
                outln!(
                    "    extra {} ({}, {}{})",
                    extra.pid,
                    bytes(extra.memory),
                    why,
                    ports(&extra.ports)
                );
            }
        }
    }

    let plan = reclaim::plan(snapshot, &PlanRequest::default());
    if !plan.selected.is_empty() {
        outln!(
            "\nLeftovers use {} across {}. Run `overhead plan` to see them.",
            bytes(plan.memory()),
            count(plan.selected.len(), "process")
        );
    }
    Ok(())
}

fn print_session(report: &SessionReport) -> anyhow::Result<()> {
    let s = &report.session;
    let state = match (s.alive, report.idle) {
        (false, _) => "ended",
        (true, true) => "idle",
        (true, false) => "running",
    };
    let place = s.workspace.as_deref().map_or_else(|| "?".to_owned(), home);
    outln!(
        "{} {}  {}  {}  {}, {:.0}% CPU, {}",
        agent(s.agent),
        s.pid.map_or_else(|| "?".to_owned(), |p| p.to_string()),
        place,
        state,
        bytes(report.usage.memory),
        report.usage.cpu_percent,
        count(report.usage.processes, "process")
    );
    outln!("  id {}", s.id);
    for c in &report.categories {
        print_category(c)?;
    }
    outln!();
    Ok(())
}

fn print_category(c: &CategoryUsage) -> anyhow::Result<()> {
    outln!(
        "  {:<14}{:>8}{:>6.0}% CPU  {}",
        c.category.label(),
        bytes(c.usage.memory),
        c.usage.cpu_percent,
        count(c.usage.processes, "process")
    );
    Ok(())
}

pub fn print_plan(plan: &Plan) -> anyhow::Result<()> {
    if plan.selected.is_empty() {
        outln!("Nothing to stop.");
    } else {
        outln!(
            "Would stop {}, using {}:",
            count(plan.selected.len(), "process"),
            bytes(plan.memory())
        );
        for t in &plan.selected {
            print_target(t)?;
        }
    }
    if !plan.offered.is_empty() {
        outln!(
            "\nNot selected, because Overhead can't be sure nothing needs them. Name one with --pid to stop it:"
        );
        for t in &plan.offered {
            print_target(t)?;
        }
    }
    for r in &plan.refused {
        let why = match r.why {
            RefusalReason::NotInASession => "no agent session started it, or it isn't running",
            RefusalReason::Agent => "it's an agent; quit it from its own terminal",
            RefusalReason::OutsideSession => "it belongs to a different session",
        };
        outln!("Won't stop {}: {why}.", r.pid);
    }
    Ok(())
}

fn print_target(t: &Target) -> anyhow::Result<()> {
    let reason = match t.reason {
        Reason::Leftover => "leftover",
        Reason::LikelyLeftover => "likely leftover",
        Reason::IdleMcp => "idle MCP copy",
        Reason::Requested => "requested",
    };
    outln!(
        "{:>7}  {:>9}  {:<13} {:<20} {}",
        t.pid,
        bytes(t.memory),
        reason,
        t.category.label(),
        command_line(&t.cmd, &t.name, 60)
    );
    Ok(())
}

pub fn confirm(n: usize) -> anyhow::Result<bool> {
    write!(std::io::stdout(), "\nStop {}? [y/N] ", count(n, "process"))?;
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

pub fn outcome(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Stopped => "stopped",
        Outcome::Killed => "killed",
        Outcome::StillRunning => "still running",
        Outcome::AlreadyGone => "already gone",
        Outcome::PidReused => "pid reused",
        Outcome::NotPermitted => "not permitted",
        Outcome::Failed => "failed",
    }
}

/// A command line cut to `width` characters, with the program as a bare name.
pub fn command_line(cmd: &[String], name: &str, width: usize) -> String {
    let mut parts = cmd.iter();
    let program = parts
        .next()
        .map_or(name, |p| p.rsplit('/').next().unwrap_or(p));
    let line = std::iter::once(program)
        .chain(parts.map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= width {
        line
    } else {
        let cut: String = line.chars().take(width.saturating_sub(3)).collect();
        format!("{cut}...")
    }
}

fn ports(ports: &[u16]) -> String {
    if ports.is_empty() {
        return String::new();
    }
    let list: Vec<String> = ports.iter().map(u16::to_string).collect();
    format!(", port {}", list.join(", "))
}

pub fn home(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// "6.4 GB", or "34 MB" when the gigabytes would round to 0.0, as the app
/// shows them. 1 GB is 2^30 bytes, as macOS counts.
pub fn bytes(n: u64) -> String {
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    if n > 0 && n < GB / 20 {
        format!("{} MB", (n as f64 / MB as f64).round().max(1.0))
    } else {
        format!("{:.1} GB", n as f64 / GB as f64)
    }
}

fn agent(agent: Agent) -> &'static str {
    match agent {
        Agent::ClaudeCode => "Claude Code",
        Agent::Codex => "Codex",
    }
}

/// "1 process" or "3 processes", with the number.
pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {}", plural(n, noun))
}

pub use overhead_core::hold::duration;

/// "process" or "processes" for `n` of them.
pub fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        noun.to_owned()
    } else if noun.ends_with('s') {
        format!("{noun}es")
    } else {
        format!("{noun}s")
    }
}
