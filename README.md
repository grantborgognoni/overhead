# Overhead

Run more AI coding agents at once without freezing your Mac.

![Overhead's window with memory full: two commands waiting, leftovers from ended sessions, and four sessions with their memory and CPU](docs/screenshot.png)

Overhead knows which Claude Code or Codex session started every process on your machine. It uses that to keep heavy work from piling up:

- **Waits.** A test run, type-check, build or install waits until there's memory for it, then starts on its own. You can let any of them run now.
- **Pauses runaways.** A command that suddenly spawns dozens of processes, or keeps growing while memory is short, is paused, not killed. Resume or stop it from the window.
- **Clear.** Dev servers, browsers and MCP servers that ended sessions left behind are listed with their memory. Clear shows exactly what it will stop before it stops anything.
- **Timeline.** After a freeze, see which session grew and what started in the minutes before.

## What it changes under load

A stress harness runs pretend agent sessions that fire heavy commands, once without Overhead and once with it.

| Run | Without Overhead | With Overhead |
|---|---|---|
| Overloaded, 9 sessions: peak memory | 318% of the machine | 90% |
| Overloaded, 9 sessions: time over 100% | 60 s | 0 s |
| Real memory capped: commands that failed for lack of memory | 13 | 0 |
| A normal day: total time | | About 1% longer |

Overhead doesn't make an overloaded machine faster. Commands wait their turn, so an overloaded run takes longer. In exchange, the machine doesn't run out of memory and no command fails for lack of it.

## Install

### The app

Download the `.dmg` from [Releases](https://github.com/grantborgognoni/overhead/releases), open it and drag Overhead to Applications. The build isn't signed. The first time you open it, macOS blocks it: open **System Settings > Privacy & Security** and choose **Open Anyway**.

To build it yourself, you need Rust 1.100 and Node 24:

```sh
npm ci
npm run bundle
```

This builds `Overhead.app` under `target/release/bundle/macos/`.

Overhead lives in the menu bar. Turn on **Make heavy commands wait for memory** in Settings to add its hook to Claude Code.

### The command-line tool

```sh
cargo install --path crates/cli
```

To make heavy commands wait, add the hook to `~/.claude/settings.json`. The timeout must be longer than the 5 minute wait limit:

```json
{"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "overhead hook", "timeout": 600}]}]}}
```

Pausing runaways, learning what commands cost and keeping the timeline need `overhead watch --pause` running. The app does this for you.

| Command | What it does |
|---|---|
| `overhead` | Lists sessions with their memory and CPU, by kind of work. |
| `overhead queue` | Lists waiting, running and paused heavy commands. |
| `overhead run-now <id>` | Lets a waiting command run now. |
| `overhead watch --pause` | Pauses runaway commands, learns what commands cost and keeps a timeline. |
| `overhead resume <id>`, `overhead stop <id>` | Resumes or ends a paused command. |
| `overhead timeline` | Shows what was running in the last 10 minutes. |
| `overhead plan`, `overhead apply` | Lists, then stops, what ended sessions left behind. |

## What it reads and writes

- From `~/.claude`, Overhead reads only the title lines of each session's file, so it can tell sessions in one repository apart. It never reads the conversation.
- The app's switch writes one hook into `~/.claude/settings.json`, and saves a copy of the file before its first change. Turning it off takes out only that hook.
- Its own state stays in `~/Library/Application Support/Overhead` on macOS and `~/.local/state/overhead` on Linux.

## Platforms

The app runs on macOS. The command-line tool runs on macOS and Linux. Codex sessions are shown and cleared, but Codex has no hook yet, so its commands don't wait.

By default, 4 heavy commands run at once, with at most 3 test runs and 1 type-check. A quarter of memory stays free, up to 8 GB. Change that with **Keep free** in Settings or `OVERHEAD_KEEP_FREE_MB`.

## License

[MIT](LICENSE)
