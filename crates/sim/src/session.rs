//! A pretend agent session: runs a script of heavy commands, sometimes
//! several at once the way subagents do, each through the real hook when
//! Overhead is on.

use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::worker::Kind;

/// A small deterministic generator, so a seed replays the same day.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A lognormal draw with the given median and 90th percentile.
    pub fn lognormal(&mut self, median: f64, p90: f64) -> f64 {
        let sigma = (p90 / median).ln() / 1.2816;
        let (u1, u2) = (self.unit().max(1e-12), self.unit());
        let normal = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
        median * (sigma * normal).exp()
    }
}

/// The mix and durations of heavy commands in two months of real agent
/// sessions: mostly short scoped test runs, with rare, long type-checks.
fn draw(rng: &mut Rng) -> (Kind, f64) {
    let pick = rng.unit();
    let (kind, median, p90) = if pick < 0.82 {
        (Kind::Test, 8.0, 47.0)
    } else if pick < 0.93 {
        (Kind::Lint, 3.0, 32.0)
    } else if pick < 0.98 {
        (Kind::TypeCheck, 35.0, 84.0)
    } else {
        (Kind::Install, 66.0, 90.0)
    };
    (kind, rng.lognormal(median, p90).clamp(1.0, 180.0))
}

pub struct Settings {
    pub index: u64,
    pub seed: u64,
    pub commands: usize,
    pub speed: f64,
    /// The `overhead` binary, when the hook is on.
    pub hook: Option<PathBuf>,
    pub bin: PathBuf,
    pub repo: PathBuf,
    /// Scales the pause between commands; a calmer day has longer ones.
    pub gap_scale: f64,
    /// How often subagents run several commands at once.
    pub burst_chance: f64,
    /// Whether one session starts a fork storm.
    pub storm: bool,
}

/// Runs the session's script and prints one line per command,
/// `done <kind> <waited ms> <ran ms>`, then `plan <path s> <work MB s>`:
/// how long the script takes with no waiting, and its memory over time.
pub fn run(s: &Settings) {
    let mut rng = Rng::new(s.seed * 1000 + s.index);
    let mut left = s.commands;
    // Sessions start a few seconds apart, as people open them.
    let start = rng.unit() * 10.0;
    std::thread::sleep(Duration::from_secs_f64(start / s.speed));
    let (mut path, mut work) = (start, 0.0);
    let mut burst = 0;
    while left > 0 {
        // Some of the time, subagents run two or three commands at once.
        let width = if rng.unit() < s.burst_chance {
            2 + (rng.unit() * 2.0) as usize
        } else {
            1
        };
        let mut jobs: Vec<(Kind, f64)> = (0..width.min(left)).map(|_| draw(&mut rng)).collect();
        if s.storm && s.index == 4 && burst == 1 {
            jobs = vec![(Kind::Storm, 10.0)];
        }
        path += jobs.iter().map(|(_, secs)| *secs).fold(0.0, f64::max);
        work += jobs
            .iter()
            .map(|(kind, secs)| kind.memory_seconds(*secs))
            .sum::<f64>();
        left -= jobs.len().min(left);
        burst += 1;
        let threads: Vec<_> = jobs
            .into_iter()
            .map(|(kind, secs)| {
                let hook = s.hook.clone();
                let program = s.bin.join(kind.program());
                let repo = s.repo.clone();
                let session = format!("sim-{}", s.index);
                let ms = (secs * 1000.0 / s.speed) as u64;
                std::thread::spawn(move || one(kind, ms, hook, &program, &repo, &session))
            })
            .collect();
        for t in threads {
            let _ = t.join();
        }
        let gap = rng.lognormal(13.0, 60.0).min(120.0) * s.gap_scale;
        path += gap;
        std::thread::sleep(Duration::from_secs_f64(gap / s.speed));
    }
    println!("plan {path} {work}");
}

/// Runs one command through the hook, as an agent would. A command the
/// kernel kills for memory (SIGKILL) is run once more, as an agent would
/// retry it. Prints `done <kind> <waited ms> <ran ms> <runs> <ok>` and a
/// `killed` line for each kill.
fn one(
    kind: Kind,
    ms: u64,
    hook: Option<PathBuf>,
    program: &PathBuf,
    repo: &PathBuf,
    session: &str,
) {
    let (mut waited, mut ran) = (Duration::ZERO, Duration::ZERO);
    let mut ok = false;
    let mut runs = 0;
    while runs < 2 && !ok {
        runs += 1;
        let asked = Instant::now();
        if let Some(hook) = &hook {
            ask(hook, kind, repo, session);
        }
        waited += asked.elapsed();
        let started = Instant::now();
        // The worker runs with the arguments the agent typed, as `npm ci`
        // or `vitest run src/services`, so Overhead sees what it would see
        // for real. Its length comes through the environment.
        let args = kind
            .command_line()
            .split_whitespace()
            .skip_while(|w| *w == "npx")
            .skip(1);
        let status = Command::new(program)
            .args(args)
            .env("SIM_MS", ms.to_string())
            .current_dir(repo)
            .status();
        ran += started.elapsed();
        ok = status.as_ref().is_ok_and(|s| s.success());
        let killed = status.is_ok_and(|s| s.signal() == Some(9));
        if killed {
            println!("killed {}", kind.program());
        } else {
            break;
        }
    }
    println!(
        "done {} {} {} {runs} {}",
        kind.program(),
        waited.as_millis(),
        ran.as_millis(),
        u8::from(ok)
    );
}

/// Runs the hook for a command and passes on why it held.
fn ask(hook: &PathBuf, kind: Kind, repo: &PathBuf, session: &str) {
    let input = serde_json::json!({
        "session_id": session,
        "cwd": repo,
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": { "command": kind.command_line() },
    });
    if let Ok(mut child) = Command::new(hook)
        .arg("hook")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.to_string().as_bytes());
        }
        if let Ok(out) = child.wait_with_output() {
            for line in String::from_utf8_lossy(&out.stderr).lines() {
                println!("{line}");
            }
        }
    }
}
