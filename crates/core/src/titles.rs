//! A session's own title, so sessions in one repository can be told apart:
//! the title Claude Code shows in its session picker, else the git branch
//! when it isn't `main` or `master`.
//!
//! Claude Code keeps each session's transcript at
//! `<config>/projects/<project>/<session id>.jsonl`, and appends a title
//! record to it: `{"type":"custom-title","customTitle":...}` for a name the
//! person set, `{"type":"ai-title","aiTitle":...}` for the generated one.
//! Only those records are parsed. Every other line is skipped unread past
//! its type, so no message content is ever kept.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::attribution::{Session, SessionId};
use crate::process::Agent;

/// Longer titles are cut here, with an ellipsis.
const MAX_CHARS: usize = 60;

#[derive(Debug, Default)]
pub struct Titles {
    /// Claude Code's `projects` folder.
    projects: Option<PathBuf>,
    /// The Claude Code session id last seen for each session. A child that
    /// carried it may have ended since.
    ids: HashMap<SessionId, String>,
    transcripts: HashMap<String, Transcript>,
}

#[derive(Debug, Default)]
struct Transcript {
    path: Option<PathBuf>,
    /// How far the file has been read, always at a line's end.
    read: u64,
    custom: Option<String>,
    generated: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    custom_title: Option<String>,
    ai_title: Option<String>,
}

impl Titles {
    /// Reads titles from `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub fn new() -> Self {
        let config = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".claude")));
        Titles::with_projects(config.map(|c| c.join("projects")))
    }

    pub fn with_projects(projects: Option<PathBuf>) -> Self {
        Titles {
            projects,
            ..Titles::default()
        }
    }

    /// The session's title, or its branch, or nothing.
    pub fn title(&mut self, session: &Session) -> Option<String> {
        if let Some(id) = &session.resume_id {
            self.ids.insert(session.id.clone(), id.clone());
        }
        let own = match (session.agent, self.ids.get(&session.id).cloned()) {
            (Agent::ClaudeCode, Some(id)) => self.claude_title(&id),
            _ => None,
        };
        own.or_else(|| branch(session.workspace.as_deref().or(session.cwd.as_deref())?))
            .map(|t| shorten(&t))
    }

    /// Forgets sessions that are gone.
    pub fn retain(&mut self, live: &[&SessionId]) {
        self.ids.retain(|id, _| live.contains(&id));
        let ids: Vec<&String> = self.ids.values().collect();
        self.transcripts.retain(|id, _| ids.contains(&id));
    }

    fn claude_title(&mut self, id: &str) -> Option<String> {
        // A session id is a UUID. Anything else never becomes a path.
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        let projects = self.projects.clone()?;
        let t = self.transcripts.entry(id.to_owned()).or_default();
        if t.path.is_none() {
            t.path = find(&projects, id);
        }
        let path = t.path.clone()?;
        if t.read(&path).is_err() {
            *t = Transcript::default();
        }
        t.custom.clone().or_else(|| t.generated.clone())
    }
}

impl Transcript {
    /// Reads the lines appended since the last read.
    fn read(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if len < self.read {
            // Rewritten from the start.
            *self = Transcript {
                path: self.path.take(),
                ..Transcript::default()
            };
        }
        file.seek(SeekFrom::Start(self.read))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line)?;
            // A line still being written is read next time.
            if n == 0 || line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.read += n as u64;
            self.take(&line);
        }
    }

    fn take(&mut self, line: &[u8]) {
        // Inside a JSON string a quote is escaped, so these bytes only match
        // a record's own type.
        let custom = contains(line, br#""type":"custom-title""#);
        if !custom && !contains(line, br#""type":"ai-title""#) {
            return;
        }
        let Ok(record) = serde_json::from_slice::<Record>(line) else {
            return;
        };
        let clean = |t: Option<String>| t.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        if custom {
            if let Some(t) = clean(record.custom_title) {
                self.custom = Some(t);
            }
        } else if let Some(t) = clean(record.ai_title) {
            self.generated = Some(t);
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The transcript for `id` in any project folder. Only names are listed.
fn find(projects: &Path, id: &str) -> Option<PathBuf> {
    let file = format!("{id}.jsonl");
    std::fs::read_dir(projects)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// The checked-out branch of the repository at `dir`, unless it's `main`
/// or `master` or nothing is checked out.
pub fn branch(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    let head = if git.is_dir() {
        git.join("HEAD")
    } else {
        // A linked work tree: `.git` is a file naming its git folder.
        let text = std::fs::read_to_string(&git).ok()?;
        let target = PathBuf::from(text.strip_prefix("gitdir:")?.trim());
        dir.join(target).join("HEAD")
    };
    let head = std::fs::read_to_string(head).ok()?;
    let name = head.trim().strip_prefix("ref: refs/heads/")?;
    (!matches!(name, "main" | "master")).then(|| name.to_owned())
}

fn shorten(title: &str) -> String {
    let one_line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= MAX_CHARS {
        return one_line;
    }
    let cut: String = one_line.chars().take(MAX_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ID: &str = "5d1c3f9e-0000-4000-8000-00000000c0de";

    fn session(cwd: &Path, resume: Option<&str>) -> Session {
        Session {
            id: SessionId("claude-1-1".into()),
            agent: Agent::ClaudeCode,
            pid: Some(1),
            started_at: None,
            last_seen_alive: None,
            resume_id: resume.map(str::to_owned),
            cwd: Some(cwd.to_owned()),
            workspace: Some(cwd.to_owned()),
            workspace_deleted: false,
            alive: true,
        }
    }

    fn append(path: &Path, lines: &[&str]) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("transcript");
        for line in lines {
            writeln!(f, "{line}").expect("write");
        }
    }

    #[test]
    fn reads_only_title_records_and_prefers_the_persons_name() {
        let home = tempfile::tempdir().expect("dir");
        let project = home
            .path()
            .join("projects")
            .join("-Users-dev-code-acme-api");
        std::fs::create_dir_all(&project).expect("project");
        let transcript = project.join(format!("{ID}.jsonl"));
        let repo = tempfile::tempdir().expect("repo");
        let mut titles = Titles::with_projects(Some(home.path().join("projects")));
        let s = session(repo.path(), Some(ID));

        append(
            &transcript,
            &[
                r#"{"type":"user","message":{"content":"say \"type\":\"ai-title\" please"}}"#,
                r#"{"type":"ai-title","aiTitle":"Fix the login redirect","sessionId":"x"}"#,
            ],
        );
        assert_eq!(titles.title(&s).as_deref(), Some("Fix the login redirect"));

        // Read again from where it stopped, and a name set later wins.
        append(
            &transcript,
            &[
                r#"{"type":"custom-title","customTitle":"Login fixes","sessionId":"x"}"#,
                r#"{"type":"ai-title","aiTitle":"Something newer","sessionId":"x"}"#,
            ],
        );
        assert_eq!(titles.title(&s).as_deref(), Some("Login fixes"));

        // The child that carried the id ended: the title stays.
        assert_eq!(
            titles.title(&session(repo.path(), None)).as_deref(),
            Some("Login fixes")
        );
    }

    #[test]
    fn falls_back_to_a_branch_that_isnt_main() {
        let repo = tempfile::tempdir().expect("repo");
        std::fs::create_dir(repo.path().join(".git")).expect("git");
        let head = repo.path().join(".git/HEAD");
        let mut titles = Titles::with_projects(None);
        let s = session(repo.path(), Some("../../etc"));

        std::fs::write(&head, "ref: refs/heads/fix-login\n").expect("head");
        assert_eq!(titles.title(&s).as_deref(), Some("fix-login"));
        std::fs::write(&head, "ref: refs/heads/main\n").expect("head");
        assert_eq!(titles.title(&s), None);
        std::fs::write(&head, "0123abcd\n").expect("head");
        assert_eq!(titles.title(&s), None);
    }

    #[test]
    fn a_long_title_is_cut() {
        let long = "word ".repeat(30);
        let short = shorten(&long);
        assert!(short.ends_with('…') && short.chars().count() <= MAX_CHARS);
    }
}
