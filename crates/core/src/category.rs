//! What kind of work a process is doing, read from its command line.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Agent,
    McpServer,
    TestRunner,
    TypeCheck,
    Build,
    DevServer,
    PackageInstall,
    Database,
    Browser,
    Other,
}

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Agent,
        Category::McpServer,
        Category::TestRunner,
        Category::TypeCheck,
        Category::Build,
        Category::DevServer,
        Category::PackageInstall,
        Category::Database,
        Category::Browser,
        Category::Other,
    ];

    /// The short name the app and the command line show.
    pub fn label(self) -> &'static str {
        match self {
            Category::Agent => "Agent",
            Category::McpServer => "MCP servers",
            Category::TestRunner => "Test run",
            Category::TypeCheck => "Type-check",
            Category::Build => "Build",
            Category::DevServer => "Dev server",
            Category::PackageInstall => "Install",
            Category::Database => "Database",
            Category::Browser => "Browser",
            Category::Other => "Other",
        }
    }

    /// Commands worth holding: they start, peak and finish within minutes.
    /// Dev servers and databases stay up for hours, so their memory is
    /// simply part of what's no longer available.
    pub fn is_heavy(self) -> bool {
        matches!(
            self,
            Category::TestRunner | Category::TypeCheck | Category::Build | Category::PackageInstall
        )
    }

    /// Kinds of work whose copies can be duplicates and whose cost is worth
    /// learning. Agents and MCP servers run once per session by design, and
    /// "other" is too vague.
    pub(crate) fn is_work(self) -> bool {
        self.is_heavy()
            || matches!(
                self,
                Category::DevServer | Category::Database | Category::Browser
            )
    }

    /// What a heavy command is assumed to need before Overhead has seen one
    /// finish. Deliberately modest: the count limits and the memory floor
    /// do the real work until history knows better, and a guess as large as
    /// the worst case would make every machine run one command at a time.
    pub fn default_peak(self) -> u64 {
        const MIB: u64 = 1024 * 1024;
        match self {
            Category::TypeCheck => 1024 * MIB,
            _ => 512 * MIB,
        }
    }
}

/// Programs that run another program named in their arguments.
const LAUNCHERS: &[&str] = &[
    "node",
    "deno",
    "npx",
    "pnpx",
    "bunx",
    "tsx",
    "ts-node",
    "python",
    "python3",
    "uvx",
    "pipx",
    "env",
    "exec",
    "nice",
    "time",
    "timeout",
    "caffeinate",
];

const TEST_RUNNERS: &[&str] = &[
    "vitest",
    "jest",
    "pytest",
    "py.test",
    "mocha",
    "ava",
    "karma",
    "rspec",
    "phpunit",
    "cargo-nextest",
];

const TYPE_CHECKERS: &[&str] = &[
    "tsc",
    "tsgo",
    "typescript",
    "vue-tsc",
    "svelte-check",
    "mypy",
    "pyright",
];

const BUILD_TOOLS: &[&str] = &[
    "webpack", "rollup", "esbuild", "tsup", "swc", "turbo", "rustc", "gradle", "gradlew", "make",
    "ninja", "cmake", "eslint", "oxlint", "biome",
];

const DEV_SERVERS: &[&str] = &[
    "nodemon",
    "uvicorn",
    "gunicorn",
    "hypercorn",
    "webpack-dev-server",
    "wrangler",
    "http-server",
    "live-server",
    "serve",
];

/// Tools that start a dev server by default and build only when told to.
const DEV_UNLESS_BUILD: &[&str] = &["vite", "next", "astro", "nuxt", "remix", "svelte-kit"];

const SERVICES: &[&str] = &[
    "mongod",
    "mongos",
    "postgres",
    "postmaster",
    "mysqld",
    "mariadbd",
    "redis-server",
    "valkey-server",
    "memcached",
    "temporal",
    "temporalite",
    "elasticsearch",
    "opensearch",
    "clickhouse",
    "minio",
    "rabbitmq-server",
    "nats-server",
    "localstack",
    "dynamodb-local",
];

const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];

/// Programs that host other work or hold the person's state: shells,
/// multiplexers, ssh, credential agents, VM and container hosts, and process
/// managers. Overhead never stops one unless named by pid.
pub fn is_infrastructure(name: &str, cmd: &[String]) -> bool {
    const HOSTS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "fish",
        "dash",
        "tmux",
        "screen",
        "zellij",
        "ssh",
        "sshd",
        "ssh-agent",
        "gpg-agent",
        "colima",
        "lima",
        "limactl",
        "docker",
        "dockerd",
        "containerd",
        "podman",
        "pm2",
        "supervisord",
        "launchd",
        "systemd",
    ];
    let words = words(name, cmd);
    let program = program(&words).map_or(name.to_lowercase(), |(p, _)| p.clone());
    let program = program.trim_start_matches('-');
    HOSTS.contains(&program)
        || program.starts_with("qemu-system")
        || program.starts_with("com.docker.")
}

/// Categorizes a process from its name and arguments. A process listening on a
/// TCP port that matches nothing else is a dev server.
pub fn categorize(name: &str, cmd: &[String], listens: bool) -> Category {
    let words = words(name, cmd);
    let Some((program, rest)) = program(&words) else {
        return if listens {
            Category::DevServer
        } else {
            Category::Other
        };
    };
    let program = program.as_str();
    let positional = positional(rest);
    let sub = positional.first().copied();
    if is_mcp_server(name, cmd) {
        return Category::McpServer;
    }
    if is_browser(program) {
        return Category::Browser;
    }
    if SERVICES.contains(&program) || program.starts_with("mongod-") {
        return Category::Database;
    }
    if TEST_RUNNERS.contains(&program)
        || (program == "playwright" && sub == Some("test"))
        || (program == "cargo" && matches!(sub, Some("test" | "nextest")))
        || (program == "go" && sub == Some("test"))
    {
        return Category::TestRunner;
    }
    if PACKAGE_MANAGERS.contains(&program) {
        return package_manager(&positional, listens);
    }
    if matches!(program, "pip" | "pip3") && sub == Some("install")
        || program == "uv" && matches!(sub, Some("sync" | "pip"))
        || program == "cargo" && matches!(sub, Some("fetch" | "install"))
        || program == "poetry" && sub == Some("install")
        || program == "go" && matches!(sub, Some("mod" | "get"))
        || program == "brew" && matches!(sub, Some("install" | "upgrade"))
    {
        return Category::PackageInstall;
    }
    if DEV_UNLESS_BUILD.contains(&program) {
        return if matches!(sub, Some("build" | "export" | "check")) {
            Category::Build
        } else {
            Category::DevServer
        };
    }
    if program == "webpack" && sub == Some("serve") {
        return Category::DevServer;
    }
    if TYPE_CHECKERS.contains(&program)
        || program == "cargo" && matches!(sub, Some("check" | "clippy"))
    {
        return Category::TypeCheck;
    }
    if BUILD_TOOLS.contains(&program)
        || program == "cargo" && matches!(sub, Some("build" | "doc"))
        || program == "go" && matches!(sub, Some("build" | "vet"))
    {
        return Category::Build;
    }
    if DEV_SERVERS.contains(&program)
        || matches!(program, "flask" | "rails" | "manage")
            && matches!(sub, Some("run" | "s" | "server" | "runserver"))
        || listens
    {
        return Category::DevServer;
    }
    Category::Other
}

fn package_manager(positional: &[&str], listens: bool) -> Category {
    // `npm run x`, `pnpm exec x` and `yarn dlx x` all name x next.
    let script = match positional.first() {
        Some(&("run" | "run-script" | "exec" | "dlx" | "x")) => positional.get(1).copied(),
        other => other.copied(),
    };
    match script {
        None | Some("install" | "i" | "ci" | "add" | "update" | "upgrade") => {
            Category::PackageInstall
        }
        // A script named after a tool runs that tool: `pnpm vitest run`.
        Some(s) if TEST_RUNNERS.contains(&s) || s.starts_with("test") => Category::TestRunner,
        Some(s) if TYPE_CHECKERS.contains(&s) || is_type_check_script(s) => Category::TypeCheck,
        Some(s) if s.starts_with("dev") || s == "start" || s == "serve" => Category::DevServer,
        Some(s) if BUILD_TOOLS.contains(&s) || s.starts_with("build") || s.starts_with("lint") => {
            Category::Build
        }
        _ if listens => Category::DevServer,
        _ => Category::Other,
    }
}

fn is_type_check_script(name: &str) -> bool {
    name.starts_with("typecheck") || name.starts_with("type-check") || name == "check:types"
}

/// Lowercased words of a command line. A path becomes the package it lives in
/// when it sits under `node_modules`, else its file stem, so a vitest worker
/// at `node_modules/vitest/dist/workers/forks.js` reads as `vitest`.
pub(crate) fn words(name: &str, cmd: &[String]) -> Vec<String> {
    if cmd.is_empty() {
        return vec![name.to_lowercase()];
    }
    cmd.iter().map(|arg| word(arg)).collect()
}

fn word(arg: &str) -> String {
    if arg.starts_with('-') || !arg.contains('/') && !arg.contains('\\') {
        return strip_extension(&arg.to_lowercase()).to_owned();
    }
    let arg = arg.replace('\\', "/");
    if let Some((_, after)) = arg.rsplit_once("node_modules/") {
        let mut parts = after.split('/');
        let first = parts.next().unwrap_or_default();
        let package = if first.starts_with('@') && first != "@" {
            format!("{first}/{}", parts.next().unwrap_or_default())
        } else {
            first.to_owned()
        };
        if package != ".bin" {
            return package.to_lowercase();
        }
    }
    let base = arg.rsplit('/').next().unwrap_or_default().to_lowercase();
    strip_extension(&base).to_owned()
}

fn strip_extension(word: &str) -> &str {
    const EXTENSIONS: &[&str] = &[".js", ".mjs", ".cjs", ".ts", ".py", ".sh"];
    EXTENSIONS
        .iter()
        .find_map(|ext| word.strip_suffix(ext))
        .unwrap_or(word)
}

/// Where the program sits in a command line, past launchers.
pub(crate) fn program_index(cmd: &[String]) -> Option<usize> {
    program_at(&words("", cmd))
}

fn program(words: &[String]) -> Option<(&String, &[String])> {
    program_at(words).map(|i| (&words[i], &words[i + 1..]))
}

fn program_at(words: &[String]) -> Option<usize> {
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let number = w.parse::<f64>().is_ok();
        if w.starts_with('-') || w.contains('=') || number || LAUNCHERS.contains(&w) {
            i += 1;
            continue;
        }
        // `uv run pytest` and `poetry run pytest` name the program after `run`.
        if matches!(w, "uv" | "poetry" | "pipenv") && words.get(i + 1).is_some_and(|n| n == "run") {
            i += 2;
            continue;
        }
        return Some(i);
    }
    None
}

/// Arguments that aren't flags, skipping the values of flags that take
/// one, so `pnpm --filter web test` reads as `test`.
fn positional(rest: &[String]) -> Vec<&str> {
    const TAKES_VALUE: &[&str] = &[
        "--filter",
        "-f",
        "-c",
        "--prefix",
        "--mode",
        "--dir",
        "--cwd",
        "-w",
        "--workspace",
    ];
    let mut out = Vec::new();
    let mut skip = false;
    for word in rest {
        if std::mem::take(&mut skip) {
            continue;
        }
        if word.starts_with('-') || word.starts_with('+') {
            skip = TAKES_VALUE.contains(&word.as_str());
            continue;
        }
        out.push(word.as_str());
    }
    out
}

/// Whether a process is an MCP server, from its program, its package or the
/// folder its script sits in. Only the last two parts of a path count, so a repository
/// that happens to have "mcp" in its path doesn't make everything in it one.
fn is_mcp_server(name: &str, cmd: &[String]) -> bool {
    let named = |part: &str| {
        let part = part.to_lowercase();
        part.contains("modelcontextprotocol")
            || part.split(['-', '_', '.', '@']).any(|p| p == "mcp")
    };
    named(name)
        || words(name, cmd).iter().any(|w| named(w))
        || cmd
            .iter()
            .any(|arg| arg.replace('\\', "/").rsplit('/').take(2).any(named))
}

fn is_browser(program: &str) -> bool {
    const BROWSERS: &[&str] = &[
        "chrome",
        "chromium",
        "chromium-browser",
        "google chrome",
        "google chrome for testing",
        "chrome-headless-shell",
        "headless_shell",
        "firefox",
        "msedge",
        "pw_run",
    ];
    BROWSERS.contains(&program)
        || program.starts_with("google chrome helper")
        || program.starts_with("chromium helper")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn categorizes_common_tools() {
        let cases: &[(&str, &str, bool, Category)] = &[
            (
                "node",
                "node /Users/dev/code/acme-api/node_modules/.bin/vitest run src/utils",
                false,
                Category::TestRunner,
            ),
            (
                "node",
                "node /Users/dev/code/acme-api/node_modules/vitest/dist/workers/forks.js",
                false,
                Category::TestRunner,
            ),
            ("npx", "npx vitest run", false, Category::TestRunner),
            (
                "jest",
                "node node_modules/jest/bin/jest.js --watch",
                false,
                Category::TestRunner,
            ),
            (
                "python3",
                "python3 -m pytest tests/",
                false,
                Category::TestRunner,
            ),
            (
                "cargo",
                "cargo test --workspace",
                false,
                Category::TestRunner,
            ),
            ("go", "go test ./...", false, Category::TestRunner),
            ("npm", "npm test", false, Category::TestRunner),
            ("npm", "npm run test:unit", false, Category::TestRunner),
            (
                "node",
                "node /opt/homebrew/lib/node_modules/typescript/lib/tsc.js --noEmit",
                false,
                Category::TypeCheck,
            ),
            (
                "tsgo",
                "/Users/dev/code/acme-api/node_modules/.bin/tsgo --noEmit",
                false,
                Category::TypeCheck,
            ),
            (
                "cargo",
                "cargo clippy --all-targets",
                false,
                Category::TypeCheck,
            ),
            (
                "node",
                "node node_modules/vite/bin/vite.js build",
                false,
                Category::Build,
            ),
            ("npm", "npm run build", false, Category::Build),
            ("npm", "npm run typecheck", false, Category::TypeCheck),
            ("npx", "npx eslint .", false, Category::Build),
            ("bun", "bun install", false, Category::PackageInstall),
            ("bun", "bun test", false, Category::TestRunner),
            ("bun", "bun run dev", false, Category::DevServer),
            (
                "pnpm",
                "pnpm --filter web test",
                false,
                Category::TestRunner,
            ),
            ("npm", "npm --prefix api run build", false, Category::Build),
            ("cargo", "cargo +nightly test", false, Category::TestRunner),
            (
                "node",
                "node node_modules/.bin/webpack serve",
                false,
                Category::DevServer,
            ),
            (
                "node",
                "node node_modules/chrome-devtools-mcp/build/index.js",
                false,
                Category::McpServer,
            ),
            (
                "node",
                "node /Users/dev/code/acme-api/temporal-worker.js",
                false,
                Category::Other,
            ),
            (
                "node",
                "node /Users/dev/code/mcp-tools/node_modules/.bin/vitest run",
                false,
                Category::TestRunner,
            ),
            (
                "node",
                "node node_modules/vite/bin/vite.js --port 5174",
                true,
                Category::DevServer,
            ),
            (
                "node",
                "node node_modules/.bin/next dev",
                false,
                Category::DevServer,
            ),
            (
                "node",
                "node /Users/dev/code/acme-api/node_modules/.bin/nodemon",
                false,
                Category::DevServer,
            ),
            (
                "python3",
                "python3 -m uvicorn app.main:app --reload",
                false,
                Category::DevServer,
            ),
            ("npm", "npm run dev", false, Category::DevServer),
            ("node", "node dist/server.js", true, Category::DevServer),
            ("npm", "npm ci", false, Category::PackageInstall),
            (
                "pnpm",
                "pnpm install --frozen-lockfile",
                false,
                Category::PackageInstall,
            ),
            (
                "pip",
                "pip install -r requirements.txt",
                false,
                Category::PackageInstall,
            ),
            (
                "mongod",
                "/Users/dev/.cache/mongodb-binaries/mongod-arm64-darwin-7.0.14 --port 50123",
                true,
                Category::Database,
            ),
            (
                "postgres",
                "/opt/homebrew/opt/postgresql@17/bin/postgres -D /opt/homebrew/var/postgresql@17",
                true,
                Category::Database,
            ),
            (
                "temporal",
                "temporal server start-dev --port 7233",
                true,
                Category::Database,
            ),
            (
                "chrome-headless-shell",
                "/Users/dev/Library/Caches/ms-playwright/chromium_headless_shell-1200/chrome-headless-shell --headless",
                false,
                Category::Browser,
            ),
            (
                "chromium",
                "chromium --headless=new --remote-debugging-port=0",
                false,
                Category::Browser,
            ),
            (
                "node",
                "node /Users/dev/.npm/_npx/1a2b/node_modules/@modelcontextprotocol/server-filesystem/dist/index.js /Users/dev",
                false,
                Category::McpServer,
            ),
            (
                "node",
                "node /Users/dev/code/acme-api/tools/linear-mcp/index.js",
                false,
                Category::McpServer,
            ),
            ("uvx", "uvx mcp-server-fetch", false, Category::McpServer),
            ("zsh", "/bin/zsh -c sleep 30", false, Category::Other),
            ("sleep", "sleep 60", false, Category::Other),
            ("caffeinate", "caffeinate -i", false, Category::Other),
        ];
        for (name, line, listens, want) in cases {
            assert_eq!(categorize(name, &cmd(line), *listens), *want, "{line}");
        }
    }

    #[test]
    fn falls_back_to_the_name_without_a_command_line() {
        assert_eq!(categorize("mongod", &[], false), Category::Database);
        assert_eq!(categorize("mystery", &[], true), Category::DevServer);
        assert_eq!(categorize("mystery", &[], false), Category::Other);
    }

    #[test]
    fn reduces_paths_to_their_package() {
        assert_eq!(
            word("/a/node_modules/@scope/tool/dist/cli.js"),
            "@scope/tool"
        );
        assert_eq!(word("/a/node_modules/.bin/vitest"), "vitest");
        assert_eq!(word("--port=3000"), "--port=3000");
    }
}
