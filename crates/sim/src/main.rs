//! `overhead-sim`: nine pretend agent sessions firing heavy commands at a
//! pretend 3 GB machine, once without Overhead and once with it.
//!
//! Nothing here pressures the real machine. Workers hold a twentieth of
//! their pretend memory, the budget scales it back up, and a safety valve
//! ends the run if the real total ever passes 1 GB. The binary is also each
//! pretend program: it acts as `claude`, `vitest`, `tsc` and so on when run
//! under that name.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::Parser;
use overhead_core::ProcessSource;
use overhead_core::Sampler;
use overhead_core::commands::CommandHistory;
use overhead_core::hold;
use overhead_core::ledger::Ledger;
use overhead_core::pause::{self, Pauser};
use overhead_core::reclaim::{ProcessControl, Signal};
use overhead_core::room::Budget;
use overhead_core::system::SystemSource;

mod session;
mod worker;

const MIB: u64 = 1024 * 1024;

#[derive(Parser)]
#[command(name = "overhead-sim", about = "Stress Overhead on a pretend machine")]
struct Args {
    #[arg(long, default_value_t = 9)]
    sessions: u64,
    /// Heavy commands each session runs.
    #[arg(long, default_value_t = 8)]
    commands: usize,
    /// The pretend machine's memory.
    #[arg(long, default_value_t = 3072)]
    budget_mb: u64,
    /// Each real byte a worker holds stands for this many.
    #[arg(long, default_value_t = 20)]
    scale: u64,
    /// How much faster than real time the day runs.
    #[arg(long, default_value_t = 4.0)]
    speed: f64,
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// `busy`: an overloaded hour with a fork storm. `typical`: calmer, so
    /// four or more heavy commands overlap only a few percent of the time.
    #[arg(long, default_value = "busy")]
    scenario: String,
    /// The safety valve: the run ends if workers really hold more than this.
    /// Raise it only inside a container with a memory cap.
    #[arg(long, default_value_t = 1024)]
    real_limit_mb: u64,
    /// Ends a run that's taken this many pretend seconds, as not finished.
    #[arg(long)]
    max_secs: Option<f64>,
}

fn main() -> anyhow::Result<()> {
    let mut argv = std::env::args();
    let name = argv
        .next()
        .and_then(|a| {
            Path::new(&a)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let rest: Vec<String> = argv.collect();
    if name == "claude" {
        session::run(&session_settings(&rest)?);
        return Ok(());
    }
    if let Some(kind) = worker::Kind::from_program(&name) {
        if rest.first().is_some_and(|a| a == "child") {
            let ms = rest.get(1).and_then(|a| a.parse().ok()).unwrap_or(1000);
            std::thread::sleep(Duration::from_millis(ms));
        } else {
            worker::run(kind, env("SIM_MS")?, env("SIM_SCALE")?, env("SIM_SPEED")?);
        }
        return Ok(());
    }

    let args = Args::parse();
    let without = run(&args, false)?;
    let with = run(&args, true)?;
    print_table(&args, &without, &with);
    Ok(())
}

fn env<T: std::str::FromStr>(name: &str) -> anyhow::Result<T> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .with_context(|| format!("{name} is not set"))
}

fn session_settings(rest: &[String]) -> anyhow::Result<session::Settings> {
    Ok(session::Settings {
        index: rest.first().and_then(|a| a.parse().ok()).unwrap_or(0),
        seed: env("SIM_SEED")?,
        commands: env("SIM_COMMANDS")?,
        speed: env("SIM_SPEED")?,
        hook: std::env::var_os("SIM_HOOK").map(PathBuf::from),
        bin: env::<String>("SIM_BIN")?.into(),
        repo: std::env::current_dir()?,
        gap_scale: env("SIM_GAP_SCALE")?,
        burst_chance: env("SIM_BURST_CHANCE")?,
        storm: env::<u8>("SIM_STORM")? == 1,
    })
}

#[derive(Debug, Default)]
struct Outcome {
    commands: usize,
    waits: Vec<f64>,
    test_runs: Vec<f64>,
    wall: f64,
    peak: u64,
    over_secs: f64,
    critical_secs: f64,
    peak_processes: usize,
    paused: usize,
    /// Seconds held, by the reason the hook gave.
    reasons: std::collections::BTreeMap<String, f64>,
    /// What used the memory the first few times it passed 100%.
    over: Vec<String>,
    /// The longest session script with no waiting, in seconds.
    path: f64,
    /// Heavy work's memory over time, in MB seconds.
    work: f64,
    /// Seconds with at least one heavy command running, and with four or more.
    busy_secs: f64,
    crowded_secs: f64,
    /// Commands that finished on their first run, kills by the kernel,
    /// second runs, and commands that never finished.
    first_try: usize,
    kills: usize,
    reruns: usize,
    failed: usize,
    /// Seconds with swap in use, inside a container's memory cgroup.
    swap_secs: f64,
    finished: bool,
}

/// One pretend day. Times are reported in pretend seconds.
fn run(args: &Args, with_overhead: bool) -> anyhow::Result<Outcome> {
    let root = std::env::temp_dir().join(format!("overhead-sim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (bin, repo, state) = (root.join("bin"), root.join("repo"), root.join("state"));
    for dir in [&bin, &repo.join(".git"), &state, &root.join("agent")] {
        std::fs::create_dir_all(dir)?;
    }
    let me = std::env::current_exe()?;
    for program in ["vitest", "eslint", "tsc", "npm", "make"] {
        link(&me, &bin.join(program))?;
    }
    let agent = root.join("agent/claude");
    link(&me, &agent)?;
    let overhead = me.with_file_name("overhead");
    if with_overhead && !overhead.exists() {
        bail!(
            "build the overhead binary first: cargo build --release --workspace --features overhead-cli/sim"
        );
    }

    let typical = args.scenario == "typical";
    let budget = Budget {
        capacity: args.budget_mb * MIB,
        exe_dir: bin.clone(),
        scale: args.scale,
    };
    let configure = |command: &mut Command| {
        command
            .env("OVERHEAD_DIR", &state)
            .env("OVERHEAD_BUDGET_MB", args.budget_mb.to_string())
            .env("OVERHEAD_BUDGET_EXE_DIR", &bin)
            .env("OVERHEAD_BUDGET_SCALE", args.scale.to_string())
            .env(
                "OVERHEAD_MAX_WAIT_SECS",
                ((300.0 / args.speed) as u64).to_string(),
            )
            .env("SIM_SEED", args.seed.to_string())
            .env("SIM_COMMANDS", args.commands.to_string())
            .env("SIM_SPEED", args.speed.to_string())
            .env("SIM_SCALE", args.scale.to_string())
            .env("SIM_BIN", &bin)
            .env("SIM_GAP_SCALE", if typical { "4" } else { "1" })
            .env("SIM_BURST_CHANCE", if typical { "0.1" } else { "0.33" })
            .env("SIM_STORM", if typical { "0" } else { "1" })
            .env_remove("SIM_HOOK");
        if with_overhead {
            command.env("SIM_HOOK", &overhead);
        }
    };

    let mut guard = Guard {
        root: root.clone(),
        watcher: None,
        stop: Arc::new(AtomicBool::new(false)),
        sessions: Vec::new(),
    };
    if with_overhead {
        let (budget, dir, stop) = (budget.clone(), state.clone(), Arc::clone(&guard.stop));
        guard.watcher = Some(std::thread::spawn(move || watch(budget, &dir, &stop)));
    }

    let started = Instant::now();
    let lines = Arc::new(Mutex::new(Vec::new()));
    for index in 0..args.sessions {
        let mut command = Command::new(&agent);
        configure(&mut command);
        let mut child = command
            .arg(index.to_string())
            .current_dir(&repo)
            .stdout(Stdio::piped())
            .spawn()?;
        if let Some(stdout) = child.stdout.take() {
            let lines = Arc::clone(&lines);
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(mut lines) = lines.lock() {
                        lines.push(line);
                    }
                }
            });
        }
        guard.sessions.push(child);
    }

    let mut outcome = Outcome::default();
    let mut source = SystemSource::new()?;
    let ledger = Ledger::open(&state)?;
    let tick = Duration::from_millis(250);
    let pretend = |d: Duration| d.as_secs_f64() * args.speed;
    loop {
        // The workers' real footprints. This process isn't in budget mode, so
        // they come back unscaled.
        let procs: Vec<_> = source
            .processes()
            .into_iter()
            .filter(|p| p.exe.as_ref().is_some_and(|e| e.starts_with(&bin)))
            .collect();
        let workers: Vec<u32> = procs.iter().map(|p| p.pid).collect();
        let heavy = procs
            .iter()
            .filter(|p| p.cmd.get(1).is_none_or(|a| a != "child"))
            .count();
        if heavy > 0 {
            outcome.busy_secs += pretend(tick);
        }
        if heavy >= 4 {
            outcome.crowded_secs += pretend(tick);
        }
        let swap = std::fs::read_to_string("/sys/fs/cgroup/memory.swap.current")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        if swap.is_some_and(|bytes| bytes > 0) {
            outcome.swap_secs += pretend(tick);
        }
        if args
            .max_secs
            .is_some_and(|max| pretend(started.elapsed()) > max)
        {
            break;
        }
        let detail = source.detail(&workers);
        let real: u64 = detail.values().filter_map(|d| d.memory).sum();
        if real > args.real_limit_mb * MIB {
            bail!("workers passed the real-memory safety valve; nothing else was touched");
        }
        let used = real * args.scale;
        outcome.peak = outcome.peak.max(used);
        outcome.peak_processes = outcome.peak_processes.max(workers.len());
        if used > budget.capacity {
            outcome.over_secs += pretend(tick);
            if outcome.over.len() < 5 {
                let mut by: std::collections::BTreeMap<String, (u64, usize)> = Default::default();
                for p in &procs {
                    let memory = detail.get(&p.pid).and_then(|d| d.memory).unwrap_or(0);
                    let entry = by.entry(p.name.clone()).or_default();
                    entry.0 += memory * args.scale / MIB;
                    entry.1 += 1;
                }
                let parts: Vec<String> = by
                    .iter()
                    .map(|(name, (mb, n))| format!("{name} x{n} {mb} MB"))
                    .collect();
                outcome.over.push(format!(
                    "{:.0} s: {}",
                    pretend(started.elapsed()),
                    parts.join(", ")
                ));
            }
        }
        if used * 100 >= budget.capacity * 95 {
            outcome.critical_secs += pretend(tick);
        }
        // The person sees the pause and picks Stop after a moment.
        for paused in ledger.read()?.paused {
            if overhead_core::hold::now_ms().saturating_sub(paused.at) > 2000 {
                let mut command = Command::new(&overhead);
                configure(&mut command);
                command
                    .args(["stop", &paused.id.to_string()])
                    .stdout(Stdio::null())
                    .status()?;
                outcome.paused += 1;
            }
        }
        if guard
            .sessions
            .iter_mut()
            .all(|s| matches!(s.try_wait(), Ok(Some(_))))
        {
            outcome.finished = true;
            break;
        }
        std::thread::sleep(tick);
    }
    outcome.wall = pretend(started.elapsed());
    drop(guard);

    let lines = lines.lock().map(|l| l.clone()).unwrap_or_default();
    for line in lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        // "overhead: held 12.0 s: memory floor 8.0 s, order 4.0 s"
        if let Some(rest) = line.strip_prefix("overhead: held ") {
            for part in rest.split_once(": ").map_or("", |(_, r)| r).split(", ") {
                if let Some((label, secs)) = part
                    .rsplit_once(' ')
                    .and_then(|(l, unit)| (unit == "s").then_some(l)?.rsplit_once(' '))
                {
                    let secs = secs.parse::<f64>().unwrap_or(0.0) * args.speed;
                    *outcome.reasons.entry(label.to_owned()).or_default() += secs;
                }
            }
        }
        if let ["plan", path, work] = parts[..] {
            outcome.path = outcome.path.max(path.parse().unwrap_or(0.0));
            outcome.work += work.parse::<f64>().unwrap_or(0.0);
        }
        if parts.first() == Some(&"killed") {
            outcome.kills += 1;
        }
        if let ["done", kind, waited, ran, runs, ok] = parts[..] {
            let ms = |s: &str| s.parse::<f64>().unwrap_or(0.0) / 1000.0 * args.speed;
            let runs: usize = runs.parse().unwrap_or(1);
            outcome.reruns += runs - 1;
            if ok == "1" && runs == 1 {
                outcome.first_try += 1;
            }
            if ok != "1" {
                outcome.failed += 1;
            }
            outcome.commands += 1;
            outcome.waits.push(ms(waited));
            if kind == "vitest" {
                outcome.test_runs.push(ms(ran));
            }
        }
    }
    Ok(outcome)
}

/// What the app's sampler does, on the pretend machine: pauses runaways in
/// this run's sessions, drops finished commands from the ledger, and learns
/// what commands cost. Resumes everything it paused when told to stop.
fn watch(budget: Budget, dir: &Path, stop: &AtomicBool) {
    let me = std::process::id();
    let run = || -> std::io::Result<()> {
        let ledger = Ledger::open(dir)?;
        let mut control = SystemSource::with_budget(budget.clone())?;
        let mut sampler = Sampler::new(SystemSource::with_budget(budget.clone())?)
            .with_commands(CommandHistory::load(dir));
        let mut pauser = Pauser::default();
        let mut tick = 0u32;
        while !stop.load(Ordering::SeqCst) {
            let snapshot = sampler.sample();
            let now = hold::now_ms();
            // Only sessions this run started, never anything else here.
            let agent_parent = |session: &str| {
                let s = snapshot
                    .sessions
                    .iter()
                    .find(|s| s.session.id.0 == session)?;
                s.processes
                    .iter()
                    .find(|p| Some(p.pid) == s.session.pid)?
                    .parent
            };
            for line in pauser.tick(&snapshot, &ledger, &mut control, now, |t| {
                agent_parent(&t.session) == Some(me)
            })? {
                println!("{line}");
            }
            for paused in ledger.read()?.paused {
                sampler.commands_mut().exclude(&paused.processes);
            }
            let procs = control.processes();
            let (_, memory) = hold::measure(&procs, &mut control)?;
            ledger.update(|s| hold::prune(s, &procs, &memory, now))?;
            tick += 1;
            if tick.is_multiple_of(10) {
                sampler.commands().save(dir)?;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        pause::resume_all(&ledger, &mut control)?;
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("overhead-sim: the watcher stopped: {e}");
    }
}

/// Cleans up after a run however it ends. The watcher stops first and
/// resumes anything it paused; then every process still running one of this
/// run's own binaries is killed, and the temporary folder goes.
struct Guard {
    root: PathBuf,
    watcher: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    sessions: Vec<Child>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // The watcher resumes what it paused before the rest is stopped.
        self.stop.store(true, Ordering::SeqCst);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        // Signals go through the engine, not `kill` and `pkill`, which a
        // slim container may not have.
        let Ok(mut source) = SystemSource::new() else {
            return;
        };
        for session in &mut self.sessions {
            let _ = session.kill();
            let _ = session.wait();
        }
        let ours: Vec<u32> = source
            .processes()
            .into_iter()
            .filter(|p| p.exe.as_ref().is_some_and(|e| e.starts_with(&self.root)))
            .map(|p| p.pid)
            .collect();
        for pid in ours {
            if let Some(start) = source.start_time(pid) {
                let _ = source.signal(pid, start, Signal::Kill);
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn link(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(|_| ()))
}

fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn print_table(args: &Args, without: &Outcome, with: &Outcome) {
    let row = |label: &str, f: &dyn Fn(&Outcome) -> String| {
        println!("| {label} | {} | {} |", f(without), f(with));
    };
    println!(
        "{} scenario: {} sessions, {} heavy commands each, {} MB pretend machine, seed {}\n",
        args.scenario, args.sessions, args.commands, args.budget_mb, args.seed
    );
    println!("| | Without Overhead | With Overhead |\n|---|---|---|");
    row("Peak memory, share of the machine", &|o| {
        format!(
            "{:.0}%",
            o.peak as f64 * 100.0 / (args.budget_mb * MIB) as f64
        )
    });
    row("Time over 100% (would swap or freeze)", &|o| {
        format!("{:.0} s", o.over_secs)
    });
    row("Time at 95% or more", &|o| {
        format!("{:.0} s", o.critical_secs)
    });
    row("Would have tipped over", &|o| {
        if o.over_secs > 0.0 { "yes" } else { "no" }.to_owned()
    });
    row("Finished", &|o| {
        if o.finished { "yes" } else { "no, cut off" }.to_owned()
    });
    row("Commands run", &|o| o.commands.to_string());
    row("Finished on the first run", &|o| o.first_try.to_string());
    row("Killed for memory", &|o| o.kills.to_string());
    row("Second runs", &|o| o.reruns.to_string());
    row("Failed", &|o| o.failed.to_string());
    row("Time with swap in use", &|o| {
        format!("{:.0} s", o.swap_secs)
    });
    row("Wait before running, p50 / p90 / max", &|o| {
        format!(
            "{:.0} s / {:.0} s / {:.0} s",
            percentile(&o.waits, 0.5),
            percentile(&o.waits, 0.9),
            percentile(&o.waits, 1.0)
        )
    });
    row("Commands that waited", &|o| {
        o.waits.iter().filter(|w| **w >= 1.0).count().to_string()
    });
    row("Wall time", &|o| format!("{:.0} s", o.wall));
    row("Most pretend processes at once", &|o| {
        o.peak_processes.to_string()
    });
    row("Runaways paused", &|o| o.paused.to_string());
    row("Busy time with 4 or more heavy commands", &|o| {
        format!("{:.0}%", o.crowded_secs * 100.0 / o.busy_secs.max(1.0))
    });
    // No schedule beats the longest session's own script, or the heavy
    // work packed into the memory above the 25% floor.
    let usable = args.budget_mb as f64 * 0.75;
    let bound = with.path.max(with.work / usable);
    println!(
        "\nLower bound for the run: {bound:.0} s (longest script {:.0} s, memory {:.0} s). With Overhead took {:.2}x the bound.",
        with.path,
        with.work / usable,
        with.wall / bound
    );
    println!("\nSeconds held, by reason (with Overhead)\n");
    for (why, secs) in &with.reasons {
        println!("- {why}: {secs:.0} s");
    }
    if !with.over.is_empty() {
        println!("\nOver 100% with Overhead, by program\n");
        for line in &with.over {
            println!("- {line}");
        }
    }
}
