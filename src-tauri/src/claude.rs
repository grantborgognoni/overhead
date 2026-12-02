//! Turning holding on and off: adding Overhead's PreToolUse hook to Claude
//! Code's settings file, and taking it out again.
//!
//! The file belongs to the person. Edits keep every other key and hook as
//! they were, in their order. The file is backed up before each change and
//! replaced in one rename, so a crash never leaves it half written. A file
//! that isn't valid JSON is never touched.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// Longer than the hook's five minute hold limit, or Claude Code ends the
/// hook and runs the command anyway.
const TIMEOUT_SECS: u64 = 600;

pub struct ClaudeSettings {
    path: PathBuf,
}

impl ClaudeSettings {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        ClaudeSettings { path: path.into() }
    }

    /// `OVERHEAD_CLAUDE_DIR`, else `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    /// Development builds use a folder under the temp directory instead, so
    /// working on the app never edits the developer's own settings.
    pub fn locate() -> Option<Self> {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let dir = if let Some(dir) = var("OVERHEAD_CLAUDE_DIR") {
            PathBuf::from(dir)
        } else if cfg!(debug_assertions) {
            std::env::temp_dir().join("overhead-dev-home/.claude")
        } else if let Some(dir) = var("CLAUDE_CONFIG_DIR") {
            PathBuf::from(dir)
        } else {
            PathBuf::from(var("HOME")?).join(".claude")
        };
        Some(ClaudeSettings::at(dir.join("settings.json")))
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether an Overhead hook is in the file, from the app or the CLI.
    pub fn installed(&self) -> io::Result<bool> {
        Ok(self.read()?.as_ref().is_some_and(has_ours))
    }

    /// Adds the hook, replacing any Overhead hook already there.
    pub fn install(&self, command: &str) -> io::Result<()> {
        self.edit(|settings| {
            remove_ours(settings);
            let hooks = object_at(settings, "hooks")?;
            let pre = hooks
                .entry("PreToolUse")
                .or_insert_with(|| Value::Array(Vec::new()));
            let Value::Array(pre) = pre else {
                return Err(invalid("hooks.PreToolUse isn't a list"));
            };
            pre.push(json!({
                "matcher": "Bash",
                "hooks": [{ "type": "command", "command": command, "timeout": TIMEOUT_SECS }],
            }));
            Ok(())
        })
    }

    /// Takes every Overhead hook out, and the containers it leaves empty.
    pub fn uninstall(&self) -> io::Result<()> {
        if self.read()?.is_none() {
            return Ok(());
        }
        self.edit(|settings| {
            remove_ours(settings);
            Ok(())
        })
    }

    fn read(&self) -> io::Result<Option<Map<String, Value>>> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if text.trim().is_empty() {
            return Ok(Some(Map::new()));
        }
        match serde_json::from_str(&text) {
            Ok(Value::Object(map)) => Ok(Some(map)),
            Ok(_) => Err(invalid("it isn't a JSON object")),
            Err(e) => Err(invalid(&format!("it isn't valid JSON ({e})"))),
        }
    }

    fn edit(
        &self,
        change: impl FnOnce(&mut Map<String, Value>) -> io::Result<()>,
    ) -> io::Result<()> {
        let before = self.read()?;
        let mut settings = before.clone().unwrap_or_default();
        change(&mut settings)?;
        if before.as_ref() == Some(&settings) {
            return Ok(());
        }
        // Write through a symlink, as from a dotfiles repository, not over
        // it, even when what it points at doesn't exist yet.
        let target = match fs::read_link(&self.path) {
            Ok(link) => self
                .path
                .parent()
                .map_or(link.clone(), |dir| dir.join(link)),
            Err(_) => self.path.clone(),
        };
        let dir = target.parent().ok_or_else(|| invalid("it has no folder"))?;
        fs::create_dir_all(dir)?;
        // Keep the copy from before Overhead's first change, so restoring
        // it never brings back an old hook.
        let backup = backup_path(&target);
        let ours = before.as_ref().is_some_and(has_ours);
        if before.is_some() && (!backup.exists() || !ours) {
            fs::copy(&target, &backup)?;
        }
        let mut text = serde_json::to_string_pretty(&settings).map_err(io::Error::other)?;
        text.push('\n');
        // Created with the original's permissions, so the settings are never
        // readable by others, even for a moment.
        let tmp = target.with_extension("json.overhead-tmp");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = fs::metadata(&target).map_or(0o600, |m| m.permissions().mode());
            options.mode(mode & 0o777);
        }
        std::io::Write::write_all(&mut options.open(&tmp)?, text.as_bytes())?;
        fs::rename(&tmp, &target)
    }
}

fn has_ours(settings: &Map<String, Value>) -> bool {
    pre_tool_use(settings)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("hooks")?.as_array())
        .flatten()
        .any(is_ours)
}

/// Where the copy from before Overhead's first change is kept.
pub fn backup_path(settings: &Path) -> PathBuf {
    settings.with_extension("json.overhead-backup")
}

/// The hook command for this binary, with the floor the hold keeps free.
pub fn hook_command(exe: &Path, keep_free: u64) -> String {
    let exe = exe.to_string_lossy().replace('\'', r"'\''");
    format!(
        "OVERHEAD_KEEP_FREE_MB={} '{exe}' hook",
        keep_free / (1024 * 1024)
    )
}

/// A hook entry that runs `overhead hook` or this app's binary as the hook.
fn is_ours(hook: &Value) -> bool {
    let Some(command) = hook.get("command").and_then(Value::as_str) else {
        return false;
    };
    // Skip `NAME=value` prefixes, then read the program and its argument.
    let mut rest = command.trim();
    while let Some((word, tail)) = rest.split_once(' ')
        && word.contains('=')
        && !word.starts_with('\'')
    {
        rest = tail.trim_start();
    }
    let (program, args) = match rest.strip_prefix('\'') {
        Some(quoted) => match unquote(quoted) {
            Some(split) => split,
            None => return false,
        },
        None => {
            let (program, args) = rest.split_once(' ').unwrap_or((rest, ""));
            (program.to_owned(), args)
        }
    };
    let file = Path::new(&program)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or_default()
        .to_lowercase();
    file.starts_with("overhead") && args.trim() == "hook"
}

/// Reads a single-quoted shell word, whose opening quote is already gone,
/// where `'\''` stands for a quote. Returns the word and what follows it.
fn unquote(mut rest: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    loop {
        let end = rest.find('\'')?;
        word.push_str(&rest[..end]);
        rest = &rest[end + 1..];
        match rest.strip_prefix("\\''") {
            Some(after) => {
                word.push('\'');
                rest = after;
            }
            None => return Some((word, rest)),
        }
    }
}

fn pre_tool_use(settings: &Map<String, Value>) -> Option<&Vec<Value>> {
    settings.get("hooks")?.get("PreToolUse")?.as_array()
}

/// Removes Overhead's hooks, then any group, list or object that held only
/// them. Containers that were already empty stay.
fn remove_ours(settings: &mut Map<String, Value>) {
    let Some(Value::Object(hooks)) = settings.get_mut("hooks") else {
        return;
    };
    let Some(Value::Array(pre)) = hooks.get_mut("PreToolUse") else {
        return;
    };
    let mut removed = false;
    pre.retain_mut(|group| {
        let Some(Value::Array(list)) = group.get_mut("hooks") else {
            return true;
        };
        let before = list.len();
        list.retain(|hook| !is_ours(hook));
        let changed = list.len() != before;
        removed |= changed;
        !(changed && list.is_empty())
    });
    if removed && pre.is_empty() {
        hooks.remove("PreToolUse");
        if hooks.is_empty() {
            settings.remove("hooks");
        }
    }
}

fn object_at<'a>(
    settings: &'a mut Map<String, Value>,
    key: &str,
) -> io::Result<&'a mut Map<String, Value>> {
    match settings
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()))
    {
        Value::Object(map) => Ok(map),
        _ => Err(invalid(&format!("{key} isn't an object"))),
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Claude Code's settings file wasn't changed: {why}."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/Applications/Overhead.app/Contents/MacOS/Overhead";

    fn settings(text: Option<&str>) -> (tempfile::TempDir, ClaudeSettings) {
        let home = tempfile::tempdir().expect("temp home");
        let path = home.path().join(".claude/settings.json");
        if let Some(text) = text {
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(&path, text).expect("write");
        }
        (home, ClaudeSettings::at(path))
    }

    fn read(s: &ClaudeSettings) -> String {
        fs::read_to_string(s.path()).expect("read")
    }

    const THEIRS: &str = r#"{
  "model": "opus",
  "permissions": {"allow": ["Bash(git status)"]},
  "hooks": {
    "PreToolUse": [
      {"matcher": "Bash", "hooks": [{"type": "command", "command": "~/bin/guard.sh"}]}
    ],
    "Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]
  },
  "zeta": 1
}
"#;

    #[test]
    fn the_backup_keeps_the_file_from_before_overhead() {
        let (_home, s) = settings(Some(THEIRS));
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        // A later change keeps the backup from before any Overhead hook.
        s.install(&hook_command(Path::new(EXE), 4 << 30))
            .expect("change the floor");
        assert_eq!(
            fs::read_to_string(backup_path(s.path())).expect("backup"),
            THEIRS
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_stays_a_symlink() {
        let (home, s) = settings(None);
        let real = home.path().join("dotfiles/claude-settings.json");
        fs::create_dir_all(s.path().parent().expect("parent")).expect("dir");
        std::os::unix::fs::symlink(&real, s.path()).expect("symlink");
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        assert!(
            fs::symlink_metadata(s.path())
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert!(
            fs::read_to_string(&real)
                .expect("written through")
                .contains("hook")
        );
    }

    #[test]
    fn installs_into_a_missing_file() {
        let (_home, s) = settings(None);
        assert!(!s.installed().expect("read"));
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        assert!(s.installed().expect("read"));
        let v: Value = serde_json::from_str(&read(&s)).expect("json");
        assert_eq!(
            v["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            format!("OVERHEAD_KEEP_FREE_MB=2048 '{EXE}' hook")
        );
        assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][0]["timeout"], 600);
        assert!(!backup_path(s.path()).exists());
    }

    #[test]
    fn keeps_everything_else_and_backs_up() {
        let (_home, s) = settings(Some(THEIRS));
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        let text = read(&s);
        let keys: Vec<&str> = ["\"model\"", "\"permissions\"", "\"hooks\"", "\"zeta\""]
            .into_iter()
            .collect();
        let at: Vec<usize> = keys
            .iter()
            .map(|k| text.find(k).expect("key kept"))
            .collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "key order kept");
        assert!(text.contains("~/bin/guard.sh"));
        assert!(text.contains("say done"));
        assert_eq!(
            fs::read_to_string(backup_path(s.path())).expect("backup"),
            THEIRS
        );
    }

    #[test]
    fn installing_twice_changes_nothing_and_updates_the_floor() {
        let (_home, s) = settings(Some(THEIRS));
        let command = hook_command(Path::new(EXE), 4 << 30);
        s.install(&command).expect("install");
        let once = read(&s);
        s.install(&command).expect("again");
        assert_eq!(read(&s), once);
        s.install(&hook_command(Path::new(EXE), 8 << 30))
            .expect("new floor");
        let text = read(&s);
        assert_eq!(text.matches("' hook").count(), 1);
        assert!(text.contains("OVERHEAD_KEEP_FREE_MB=8192"));
    }

    #[test]
    fn uninstall_restores_the_original_shape() {
        let (_home, s) = settings(Some(THEIRS));
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        s.uninstall().expect("uninstall");
        assert!(!s.installed().expect("read"));
        let after: Value = serde_json::from_str(&read(&s)).expect("json");
        let before: Value = serde_json::from_str(THEIRS).expect("json");
        assert_eq!(after, before);

        let (_home, empty) = settings(None);
        empty
            .install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        empty.uninstall().expect("uninstall");
        assert_eq!(read(&empty), "{}\n");
    }

    #[test]
    fn removes_a_cli_hook_too_but_not_lookalikes() {
        let (_home, s) = settings(Some(
            r#"{"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [
                {"type": "command", "command": "overhead hook", "timeout": 600},
                {"type": "command", "command": "overhead-lint hooks"},
                {"type": "command", "command": "echo overhead hook"}
            ]}]}}"#,
        ));
        assert!(s.installed().expect("read"));
        s.uninstall().expect("uninstall");
        let text = read(&s);
        assert!(!s.installed().expect("read"));
        assert!(text.contains("overhead-lint hooks"));
        assert!(text.contains("echo overhead hook"));
    }

    #[test]
    fn never_touches_a_file_it_cannot_read() {
        let (_home, s) = settings(Some("{ \"model\": \"opus\", }"));
        let err = s
            .install(&hook_command(Path::new(EXE), 2 << 30))
            .expect_err("refused");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(read(&s), "{ \"model\": \"opus\", }");
        assert!(!backup_path(s.path()).exists());

        let (_home, list) = settings(Some(r#"{"hooks": {"PreToolUse": {}}}"#));
        assert!(
            list.install(&hook_command(Path::new(EXE), 2 << 30))
                .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn writes_through_a_symlink() {
        let (home, s) = settings(None);
        let real = home.path().join("dotfiles-settings.json");
        fs::write(&real, "{\"model\": \"opus\"}\n").expect("write");
        fs::create_dir_all(s.path().parent().expect("parent")).expect("dir");
        std::os::unix::fs::symlink(&real, s.path()).expect("link");
        s.install(&hook_command(Path::new(EXE), 2 << 30))
            .expect("install");
        assert!(
            fs::symlink_metadata(s.path())
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert!(fs::read_to_string(&real).expect("read").contains("hook"));
    }

    #[test]
    fn quotes_paths_with_spaces_and_quotes() {
        let command = hook_command(Path::new("/Apps/Dev's Tools/Overhead"), 2 << 30);
        assert_eq!(
            command,
            r"OVERHEAD_KEEP_FREE_MB=2048 '/Apps/Dev'\''s Tools/Overhead' hook"
        );
        assert!(is_ours(&json!({ "command": command })));
    }
}
