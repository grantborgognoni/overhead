//! The app's own settings, kept next to the ledger. Whether holding is on
//! lives in Claude Code's settings file instead, and Open at login in the
//! system.

use overhead_core::room::default_keep_free;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "app-settings.json";
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub pause_runaways: bool,
    /// Memory the hold keeps free. `None` follows the machine's size.
    pub keep_free: Option<u64>,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            pause_runaways: true,
            keep_free: None,
        }
    }
}

impl AppSettings {
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let tmp = dir.join(format!("{FILE}.tmp"));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
        )?;
        fs::rename(tmp, dir.join(FILE))
    }

    pub fn keep_free(&self, total: u64) -> u64 {
        self.keep_free.unwrap_or_else(|| default_keep_free(total))
    }
}

const CHOICES: [u64; 4] = [GIB, 2 * GIB, 4 * GIB, 8 * GIB];

/// The Keep free choices, with the engine's default among them.
pub fn keep_free_options(total: u64) -> Vec<u64> {
    let mut options = CHOICES.to_vec();
    options.push(default_keep_free(total));
    options.sort_unstable();
    options.dedup();
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_always_a_choice() {
        assert_eq!(keep_free_options(16 * GIB), CHOICES);
        assert!(keep_free_options(12 * GIB).contains(&(3 * GIB)));
    }

    #[test]
    fn round_trips_and_survives_a_bad_file() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(AppSettings::load(dir.path()), AppSettings::default());
        let s = AppSettings {
            pause_runaways: false,
            keep_free: Some(4 * GIB),
        };
        s.save(dir.path()).expect("save");
        assert_eq!(AppSettings::load(dir.path()), s);
        fs::write(dir.path().join(FILE), "{").expect("write");
        assert_eq!(AppSettings::load(dir.path()), AppSettings::default());
    }
}
