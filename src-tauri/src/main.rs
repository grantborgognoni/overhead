// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Claude Code runs the app binary as its PreToolUse hook, so the app
    // needs no separate command-line install.
    if std::env::args().nth(1).as_deref() == Some("hook") {
        overhead_app::hook::run();
        return;
    }
    overhead_app::run();
}
