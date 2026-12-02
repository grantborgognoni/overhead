//! How the app names sessions and processes.

use std::path::{Component, Path};

use overhead_core::category::Category;
use overhead_core::jobs::normalize;
use serde::{Deserialize, Serialize};

/// A session's repository, and its work tree when that's a linked one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct Name {
    pub repo: String,
    pub worktree: Option<String>,
}

/// Reads `~/code/acme-api/.worktrees/fix-login` as `acme-api` with the work
/// tree `fix-login`, and `~/code/acme-api` as plain `acme-api`.
pub fn name(path: &Path) -> Option<Name> {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    let marker = parts
        .iter()
        .rposition(|p| *p == ".worktrees" || *p == "worktrees");
    if let Some(i) = marker
        && i + 2 == parts.len()
    {
        // `.claude/worktrees/<name>` sits inside the repository's own folder.
        let repo = parts[..i]
            .iter()
            .rev()
            .find(|p| !p.starts_with('.'))
            .copied();
        if let Some(repo) = repo {
            return Some(Name {
                repo: repo.to_owned(),
                worktree: Some(parts[i + 1].to_owned()),
            });
        }
    }
    parts.last().map(|repo| Name {
        repo: (*repo).to_owned(),
        worktree: None,
    })
}

/// Programs that only start the one worth naming.
const LAUNCHERS: &[&str] = &[
    "node", "nodejs", "npx", "pnpx", "bunx", "bun", "deno", "tsx", "ts-node", "python", "python3",
    "uv", "uvx", "pipx", "npm", "pnpm", "yarn", "env", "exec", "sh", "bash", "zsh", "run",
];

/// A short name for what a process runs: `vitest` for a vitest worker that
/// the system calls `node`, `github` for the GitHub MCP server.
pub fn what(name: &str, cmd: &[String], category: Category) -> String {
    let line = normalize(cmd);
    let word = line
        .split(' ')
        .find(|w| !w.is_empty() && !w.starts_with('-') && !LAUNCHERS.contains(w));
    let Some(word) = word else {
        return name.to_owned();
    };
    let word = word.rsplit('/').next().unwrap_or(word);
    if category == Category::McpServer {
        let trimmed = word
            .trim_start_matches("mcp-server-")
            .trim_start_matches("server-")
            .trim_end_matches("-mcp-server")
            .trim_end_matches("-mcp");
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    word.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn names_repositories_and_work_trees() {
        let n = |p: &str| name(Path::new(p)).unwrap();
        assert_eq!(n("/Users/dev/code/acme-api").repo, "acme-api");
        assert_eq!(n("/Users/dev/code/acme-api").worktree, None);
        let wt = n("/Users/dev/code/web-console/.worktrees/fix-nav-dropdown");
        assert_eq!(wt.repo, "web-console");
        assert_eq!(wt.worktree.as_deref(), Some("fix-nav-dropdown"));
        let claude = n("/Users/dev/code/web-console/.claude/worktrees/checkout");
        assert_eq!(claude.repo, "web-console");
        assert_eq!(claude.worktree.as_deref(), Some("checkout"));
    }

    #[test]
    fn names_what_a_process_runs() {
        let what = |line: &str, c| what("node", &cmd(line), c);
        assert_eq!(
            what(
                "node /Users/dev/code/a/node_modules/vitest/dist/workers/forks.js",
                Category::TestRunner
            ),
            "vitest"
        );
        assert_eq!(
            what(
                "npx -y @modelcontextprotocol/server-github",
                Category::McpServer
            ),
            "github"
        );
        assert_eq!(
            what(
                "node node_modules/.bin/vite --port 5173",
                Category::DevServer
            ),
            "vite"
        );
        assert_eq!(what("", Category::Other), "node");
    }
}
