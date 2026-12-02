//! The app binary run as Claude Code's PreToolUse hook, when the bundled
//! command-line tool is missing, as in a development build. It never fails
//! the tool call: on any error the command runs as if Overhead weren't there.

use std::io::{self, Read, Write};

use overhead_core::hold::{Policy, respond};

pub fn run() {
    if let Err(e) = answer() {
        eprintln!("overhead: {e}");
    }
}

fn answer() -> io::Result<()> {
    let mut stdin = String::new();
    io::stdin().read_to_string(&mut stdin)?;
    let interrupted = std::sync::atomic::AtomicBool::new(false);
    if let Some(output) = respond(&stdin, Policy::from_env(), &interrupted)?.output {
        writeln!(io::stdout(), "{output}")?;
    }
    Ok(())
}
