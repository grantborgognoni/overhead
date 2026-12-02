//! State shared by every Overhead process on the machine: commands let
//! through, commands waiting, Run now requests and paused commands. One JSON
//! file guarded by a file lock, so two hooks can't both take the same room.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::process::Pid;

/// How long to wait for another Overhead process to let go of the ledger.
const LOCK_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct State {
    pub running: Vec<Running>,
    pub held: Vec<Held>,
    /// Hooks the person asked to stop holding, by hook pid.
    pub run_now: Vec<Pid>,
    pub paused: Vec<Paused>,
}

/// A heavy command a hook let through. It holds a reservation until its
/// processes exit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Running {
    pub hook: Pid,
    /// The process that ran the hook: the agent, or its shell.
    pub agent: Pid,
    pub agent_start: u64,
    pub command: String,
    pub category: Category,
    /// Expected peak memory.
    pub peak: u64,
    /// Unix milliseconds.
    pub admitted_at: u64,
    /// Whether its processes have been seen. Once they have, the command is
    /// over as soon as they're gone.
    #[serde(default)]
    pub seen: bool,
}

/// A heavy command a hook is holding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Held {
    /// Also the id `overhead run-now` takes.
    pub hook: Pid,
    pub hook_start: u64,
    pub agent: Pid,
    pub command: String,
    pub category: Category,
    /// Unix milliseconds.
    pub since: u64,
}

/// A command tree stopped with SIGSTOP, waiting for Resume or Stop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Paused {
    /// The pid of the top process, which `overhead resume` and `overhead
    /// stop` take.
    pub id: Pid,
    /// With `id`, identifies the top process even after its pid is reused.
    #[serde(default)]
    pub root_start: u64,
    pub session: String,
    pub command: Vec<String>,
    /// Every stopped process, with its start time.
    pub processes: Vec<(Pid, u64)>,
    pub reason: String,
    /// Unix milliseconds.
    pub at: u64,
}

pub struct Ledger {
    dir: PathBuf,
    lock_wait: Duration,
}

impl Ledger {
    /// Opens the ledger in `dir`, creating the folder readable only by its
    /// owner.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Ledger {
            dir,
            lock_wait: LOCK_WAIT,
        })
    }

    /// `OVERHEAD_DIR`, else the platform's per-user application data folder.
    pub fn default_dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os("OVERHEAD_DIR") {
            return Some(PathBuf::from(dir));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if cfg!(target_os = "macos") {
            return Some(home?.join("Library/Application Support/Overhead"));
        }
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(home?.join(".local/state")))?;
        Some(state.join("overhead"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Runs `f` on the state while holding the lock, then saves it. Fails
    /// with `TimedOut` when another process holds the lock too long, so a
    /// hook can let its command through rather than wait.
    pub fn update<R>(&self, f: impl FnOnce(&mut State) -> R) -> io::Result<R> {
        let lock = self.lock(false)?;
        let (mut state, damaged) = self.load()?;
        let before = state.clone();
        let result = f(&mut state);
        if state != before || damaged {
            self.save(&state)?;
        }
        lock.unlock()?;
        Ok(result)
    }

    pub fn read(&self) -> io::Result<State> {
        let lock = self.lock(true)?;
        let state = self.load().map(|(state, _)| state);
        lock.unlock()?;
        state
    }

    /// The paused list from a ledger file that couldn't be read and was set
    /// aside as `ledger.json.bad`, as far as it can be parsed.
    pub fn set_aside_paused(&self) -> Vec<Paused> {
        let Ok(text) = fs::read_to_string(self.dir.join("ledger.json.bad")) else {
            return Vec::new();
        };
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => match value.get("paused") {
                Some(serde_json::Value::Array(list)) => items(list.clone(), &mut false),
                _ => Vec::new(),
            },
            Err(_) => Vec::new(),
        }
    }

    fn lock(&self, shared: bool) -> io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("ledger.lock"))?;
        let deadline = Instant::now() + self.lock_wait;
        loop {
            let tried = if shared {
                file.try_lock_shared()
            } else {
                file.try_lock()
            };
            match tried {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the ledger is locked",
                    ));
                }
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
    }

    /// Reads the state, item by item, so one bad entry costs only itself.
    /// Returns whether anything was dropped; the file it came from is then
    /// kept as `ledger.json.bad`.
    fn load(&self) -> io::Result<(State, bool)> {
        let path = self.dir.join("ledger.json");
        let mut text = String::new();
        match File::open(&path) {
            Ok(mut file) => file.read_to_string(&mut text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((State::default(), false)),
            Err(e) => return Err(e),
        };
        let (state, damaged) = parse(&text);
        if damaged {
            fs::copy(&path, self.dir.join("ledger.json.bad"))?;
        }
        Ok((state, damaged))
    }

    fn save(&self, state: &State) -> io::Result<()> {
        let value = serde_json::to_value(state).map_err(io::Error::other)?;
        let tmp = self.dir.join("ledger.json.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(&value).map_err(io::Error::other)?)?;
        file.sync_all()?;
        fs::rename(tmp, self.dir.join("ledger.json"))
    }
}

fn parse(text: &str) -> (State, bool) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return (State::default(), true);
    };
    let mut damaged = false;
    let mut list = |key: &str| -> Vec<serde_json::Value> {
        match value.get(key) {
            None => Vec::new(),
            Some(serde_json::Value::Array(items)) => items.clone(),
            Some(_) => {
                damaged = true;
                Vec::new()
            }
        }
    };
    let (running, held, run_now, paused) = (
        list("running"),
        list("held"),
        list("run_now"),
        list("paused"),
    );
    let state = State {
        running: items(running, &mut damaged),
        held: items(held, &mut damaged),
        run_now: items(run_now, &mut damaged),
        paused: items(paused, &mut damaged),
    };
    (state, damaged)
}

fn items<T: serde::de::DeserializeOwned>(
    values: Vec<serde_json::Value>,
    damaged: &mut bool,
) -> Vec<T> {
    values
        .into_iter()
        .filter_map(|v| {
            let item = serde_json::from_value(v).ok();
            *damaged |= item.is_none();
            item
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("overhead-ledger-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_bad_item_costs_only_itself() {
        let dir = dir("items");
        let ledger = Ledger::open(&dir).expect("open");
        let good = r#"{"id":7,"root_start":1,"session":"s","command":["make"],"processes":[[7,1]],"reason":"r","at":5}"#;
        let text = format!(r#"{{"paused":[{good},{{"id":"oops"}}],"run_now":[3]}}"#);
        fs::write(dir.join("ledger.json"), text).expect("write");
        let state = ledger.update(|s| s.clone()).expect("update");
        assert_eq!(state.paused.len(), 1);
        assert_eq!(state.run_now, vec![3]);
        assert!(dir.join("ledger.json.bad").exists());
        // The paused entry stays findable for the start-up resume.
        assert_eq!(ledger.set_aside_paused().len(), 1);
        fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn an_unreadable_file_is_kept_aside() {
        let dir = dir("garbage");
        let ledger = Ledger::open(&dir).expect("open");
        fs::write(dir.join("ledger.json"), "{not json").expect("write");
        assert_eq!(ledger.read().expect("read"), State::default());
        assert_eq!(
            fs::read_to_string(dir.join("ledger.json.bad")).expect("bad"),
            "{not json"
        );
        fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn a_held_lock_times_out() {
        let dir = dir("lock");
        let mut ledger = Ledger::open(&dir).expect("open");
        ledger.lock_wait = Duration::from_millis(100);
        let other = ledger.lock(false).expect("first lock");
        let err = ledger
            .update(|_| ())
            .expect_err("second lock waits, then gives up");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        other.unlock().expect("unlock");
        ledger.update(|_| ()).expect("free again");
        fs::remove_dir_all(dir).expect("clean up");
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir("mode");
        Ledger::open(&dir).expect("open");
        let mode = fs::metadata(&dir).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::remove_dir_all(dir).expect("clean up");
    }
}
