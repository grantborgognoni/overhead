# Contributing

You need Rust 1.100 and Node 24. These are the commands CI runs:

```sh
npm ci
npm run check
npm test
npm run build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

`cargo test` rewrites `src/lib/bindings.ts` and fails when the commands or their types changed. Commit the new file.

## Working on the app

`npm run dev` serves the app's windows in a browser on made-up data, so nothing reads or signals your processes. Pick a state with `?state=`: `calm`, `full`, `paused`, `session`, `clear`, `permissions`, `cleared`, `loading` or `empty`. Add `&theme=dark` for dark mode. The other windows are at `/settings`, `/timeline` and `/tray`.

`OVERHEAD_DEMO=1` runs a development build of the app on the same data. Release builds leave the preview out. Development builds edit a Claude Code settings file under the temp directory, never your own; set `OVERHEAD_CLAUDE_DIR` to point them elsewhere.

Turning on the hold changes only Overhead's own hook in Claude Code's `settings.json`. Before its first change it saves a copy as `settings.json.overhead-backup`.

The stress harness runs nine pretend agent sessions against a pretend 3 GB machine, once without Overhead and once with it, and prints a table. It holds about a twentieth of the memory it reports, and it stops itself if its real use passes 1 GB:

```sh
cargo build --release --workspace --features overhead-cli/sim
target/release/overhead-sim
```

The tests start and stop only processes they spawn themselves. Never point `overhead apply` at a machine where you're doing other work unless you've read its plan first.

Pull request titles follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/): `<type>(<scope>): <description>`.

Release Please opens a release pull request for each new version. v0.1.0 ships from a `v0.1.0` tag pushed by hand.
