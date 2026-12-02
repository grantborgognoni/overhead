//! `overhead`: run more AI agents at once without freezing your machine.

use std::time::Duration;

use anyhow::bail;
use clap::{Args, Parser, Subcommand};
use overhead_core::Sampler;
use overhead_core::attribution::SessionId;
use overhead_core::process::Pid;
use overhead_core::reclaim::{self, ApplyOptions, ApplyReport, Outcome, PlanRequest};
use overhead_core::snapshot::Snapshot;
use overhead_core::system::SystemSource;

mod hold;
mod print;
mod watch;

/// `println!` that returns an error instead of panicking when standard
/// output is closed, as in `overhead | head`.
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        writeln!(std::io::stdout(), $($arg)*)?
    }};
}
pub(crate) use outln;

#[derive(Parser)]
#[command(
    name = "overhead",
    version,
    about = "Run more AI agents at once without freezing your machine"
)]
struct Cli {
    /// Print JSON instead of a table.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List the leftover processes `apply` would stop, and the memory each uses.
    Plan(Selection),
    /// Stop the processes in the plan.
    Apply {
        #[command(flatten)]
        selection: Selection,
        /// Don't ask first.
        #[arg(long)]
        yes: bool,
        /// Leave processes that ignore SIGTERM running instead of killing them.
        #[arg(long)]
        no_force: bool,
        /// How long to wait for processes to exit after SIGTERM.
        #[arg(long, default_value_t = ApplyOptions::default().grace_ms, value_name = "MS")]
        grace_ms: u64,
    },
    /// The Claude Code PreToolUse hook for Bash: holds heavy commands until there's room.
    ///
    /// Add it to ~/.claude/settings.json with a timeout above the 5 minute
    /// hold limit, or Claude Code ends the hook and runs the command anyway:
    ///
    /// {"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "overhead hook", "timeout": 600}]}]}}
    #[command(verbatim_doc_comment)]
    Hook,
    /// List held, running and paused heavy commands.
    Queue,
    /// Let a held command run now.
    RunNow { id: Pid },
    /// Sample every second: pause runaways, learn what commands cost, keep the timeline.
    ///
    /// Pausing runaways needs --pause. A pause resumes by itself after 2
    /// minutes, and everything paused resumes when the watch exits.
    Watch {
        /// Pause a command that starts processes or grows memory too fast.
        #[arg(long)]
        pause: bool,
    },
    /// Let a paused command carry on.
    Resume { id: Pid },
    /// End a paused command.
    Stop { id: Pid },
    /// Show what was running in the last few minutes, even across a restart.
    Timeline {
        #[arg(long, default_value_t = 10)]
        minutes: u64,
    },
}

#[derive(Args)]
struct Selection {
    /// Only this session.
    #[arg(long, value_name = "ID")]
    session: Option<String>,
    /// Also stop this process and what it started, even in a live session.
    #[arg(long = "pid", value_name = "PID")]
    pids: Vec<u32>,
}

impl Selection {
    fn request(&self) -> PlanRequest {
        PlanRequest {
            session: self.session.clone().map(SessionId),
            pids: self.pids.clone(),
        }
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => {
            let snapshot = sample()?;
            if cli.json {
                return print::print_json(&snapshot);
            }
            let status = snapshot
                .machine
                .as_ref()
                .and_then(|room| hold::status_line(room).ok());
            print::print_snapshot(&snapshot, status)
        }
        Some(Command::Plan(selection)) => {
            let plan = reclaim::plan(&sample()?, &selection.request());
            if cli.json {
                print::print_json(&plan)
            } else {
                print::print_plan(&plan)
            }
        }
        Some(Command::Apply {
            selection,
            yes,
            no_force,
            grace_ms,
        }) => apply(&selection, yes, no_force, grace_ms, cli.json),
        Some(Command::Hook) => hold::run_hook(),
        Some(Command::Queue) => hold::print_queue(cli.json),
        Some(Command::RunNow { id }) => hold::run_now(id),
        Some(Command::Watch { pause }) => watch::watch(&watch::Options { pause }),
        Some(Command::Resume { id }) => watch::settle(id, false),
        Some(Command::Stop { id }) => watch::settle(id, true),
        Some(Command::Timeline { minutes }) => watch::print_timeline(minutes, cli.json),
    }
}

fn apply(
    selection: &Selection,
    yes: bool,
    no_force: bool,
    grace_ms: u64,
    json: bool,
) -> anyhow::Result<()> {
    if json && !yes {
        bail!("`apply --json` can't ask before stopping anything; add --yes");
    }
    let plan = reclaim::plan(&sample()?, &selection.request());
    if plan.selected.is_empty() {
        return if json {
            print::print_json(&plan)
        } else {
            print::print_plan(&plan)
        };
    }
    if !yes {
        print::print_plan(&plan)?;
        if !print::confirm(plan.selected.len())? {
            bail!("nothing was stopped");
        }
    }
    let options = ApplyOptions {
        grace_ms,
        force: !no_force,
    };
    let report = reclaim::apply(&plan.selected, &mut SystemSource::new()?, options);
    let failed = report
        .results
        .iter()
        .filter(|r| {
            !matches!(
                r.outcome,
                Outcome::Stopped | Outcome::Killed | Outcome::AlreadyGone
            )
        })
        .count();
    if json {
        print::print_json(&report)?;
    } else {
        print_report(&report)?;
    }
    if failed > 0 {
        bail!("{failed} processes weren't stopped");
    }
    Ok(())
}

fn print_report(report: &ApplyReport) -> anyhow::Result<()> {
    for applied in &report.results {
        outln!(
            "{:>7}  {:<13} {}",
            applied.target.pid,
            print::outcome(applied.outcome),
            print::command_line(&applied.target.cmd, &applied.target.name, 70)
        );
    }
    let freed = report
        .available_after
        .saturating_sub(report.available_before);
    outln!("\nAvailable memory went up by {}.", print::bytes(freed));
    Ok(())
}

/// Two samples a second apart, so CPU figures cover that second.
fn sample() -> anyhow::Result<Snapshot> {
    let mut sampler = Sampler::system()?;
    sampler.sample();
    std::thread::sleep(Duration::from_secs(1));
    Ok(sampler.sample())
}
