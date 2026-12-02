//! Pretend heavy commands. Each allocates a small amount of real memory
//! that the budget scales up, so the harness never pressures the machine it
//! runs on, and each exits on its own within minutes.

use std::time::{Duration, Instant};

const MIB: usize = 1024 * 1024;

/// What kind of command, by the name it runs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Test,
    Lint,
    TypeCheck,
    Install,
    Storm,
}

impl Kind {
    pub fn from_program(name: &str) -> Option<Self> {
        Some(match name {
            "vitest" => Kind::Test,
            "eslint" => Kind::Lint,
            "tsc" => Kind::TypeCheck,
            "npm" => Kind::Install,
            "make" => Kind::Storm,
            _ => return None,
        })
    }

    pub fn program(self) -> &'static str {
        match self {
            Kind::Test => "vitest",
            Kind::Lint => "eslint",
            Kind::TypeCheck => "tsc",
            Kind::Install => "npm",
            Kind::Storm => "make",
        }
    }

    /// The shell command an agent would type, which the hook classifies.
    pub fn command_line(self) -> &'static str {
        match self {
            Kind::Test => "npx vitest run src/services",
            Kind::Lint => "npx eslint src",
            Kind::TypeCheck => "npx tsc --noEmit",
            Kind::Install => "npm ci",
            Kind::Storm => "make -j",
        }
    }

    /// Peak memory on the pretend machine, in MB. A type-check is the
    /// costliest per run.
    pub fn peak_mb(self) -> usize {
        match self {
            Kind::Test => 600,
            Kind::Lint => 200,
            Kind::TypeCheck => 1000,
            Kind::Install => 400,
            Kind::Storm => 50,
        }
    }
}

impl Kind {
    /// Memory over a run of `secs`, in MB seconds, from the shape `run`
    /// gives it. A storm is left out: it's paused, not scheduled.
    pub fn memory_seconds(self, secs: f64) -> f64 {
        let peak = self.peak_mb() as f64;
        match self {
            Kind::Storm => 0.0,
            Kind::Test => peak * (secs - secs.min(20.0) / 2.0),
            _ => peak * secs * 0.95,
        }
    }
}

/// Runs a pretend command for `ms`, holding `peak_mb / scale` MB of real
/// memory at its peak. A test run ramps up over 20 s of pretend time; the
/// rest reach their peak in the first tenth of their run.
pub fn run(kind: Kind, ms: u64, scale: usize, speed: f64) {
    let started = Instant::now();
    let total = Duration::from_millis(ms);
    if kind == Kind::Storm {
        return storm(speed);
    }
    let ramp = match kind {
        Kind::Test => total.min(Duration::from_secs_f64(20.0 / speed)),
        _ => total / 10,
    };
    let target = kind.peak_mb() * MIB / scale;
    let mut held: Vec<Vec<u8>> = Vec::new();
    let steps = 10;
    for step in 1..=steps {
        let want = target * step / steps;
        let have: usize = held.iter().map(Vec::len).sum();
        if want > have {
            // Filled with ones so every page is really in use.
            held.push(vec![1; want - have]);
        }
        std::thread::sleep(ramp / steps as u32);
    }
    std::thread::sleep(total.saturating_sub(started.elapsed()));
    drop(held);
}

/// A runaway: starts 200 short-lived children as fast as it can.
fn storm(speed: f64) {
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let life = Duration::from_secs_f64(30.0 / speed)
        .as_millis()
        .to_string();
    let mut children = Vec::new();
    for _ in 0..200 {
        if let Ok(child) = std::process::Command::new(&me)
            .args(["child", &life])
            .spawn()
        {
            children.push(child);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    for mut child in children {
        let _ = child.wait();
    }
}
