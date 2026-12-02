//! Room: whether the machine can take another heavy command, and how many.

#[cfg(feature = "sim")]
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum Pressure {
    Normal,
    /// The system is compressing or reclaiming memory to keep up.
    Warning,
    /// The system is swapping hard or about to kill processes.
    Critical,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Room {
    pub total: u64,
    /// Memory the system can hand out without swapping. On macOS this is the
    /// kernel's own estimate; on Linux, `MemAvailable`.
    pub available: u64,
    pub swap_used: u64,
    /// From the macOS pressure level, or Linux pressure stall information.
    pub pressure: Pressure,
}

impl Room {
    /// What heavy commands may use: available memory above
    /// [`default_keep_free`], left for the editor, browser, dev servers and
    /// everything else that isn't queued.
    pub fn ceiling(&self) -> u64 {
        self.available.saturating_sub(default_keep_free(self.total))
    }
}

/// The memory the hold keeps free unless told otherwise: a quarter of the
/// machine, and no more than 8 GB, which leaves a large machine its room.
pub fn default_keep_free(total: u64) -> u64 {
    (total / 4).min(8 * 1024 * MIB)
}

/// A pretend machine for the stress harness, built only with the `sim`
/// feature: Overhead counts only
/// the processes run from one directory, scaled up, against a small
/// capacity, so it can be exercised without pressuring the real machine.
#[cfg(feature = "sim")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    pub capacity: u64,
    /// Only processes whose executable is in this directory count.
    pub exe_dir: PathBuf,
    /// Each counted byte stands for this many. [`crate::system::SystemSource`]
    /// applies it, so every figure Overhead reads is already scaled.
    pub scale: u64,
}

#[cfg(feature = "sim")]
impl Budget {
    /// Reads `OVERHEAD_BUDGET_MB`, `OVERHEAD_BUDGET_EXE_DIR` and
    /// `OVERHEAD_BUDGET_SCALE`. `None` unless the first two are set.
    pub fn from_env() -> Option<Self> {
        let mb: u64 = std::env::var("OVERHEAD_BUDGET_MB").ok()?.parse().ok()?;
        let exe_dir = PathBuf::from(std::env::var_os("OVERHEAD_BUDGET_EXE_DIR")?);
        let scale = std::env::var("OVERHEAD_BUDGET_SCALE")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        Some(Budget {
            capacity: mb * MIB,
            exe_dir,
            scale,
        })
    }

    /// Room on the pretend machine, with pressure where the real kernel
    /// would start to compress (85%) and to swap hard (95%).
    pub fn room(&self, used: u64) -> Room {
        let ratio = used as f64 / self.capacity.max(1) as f64;
        let pressure = if ratio >= 0.95 {
            Pressure::Critical
        } else if ratio >= 0.85 {
            Pressure::Warning
        } else {
            Pressure::Normal
        };
        Room {
            total: self.capacity,
            available: self.capacity.saturating_sub(used),
            swap_used: 0,
            pressure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    #[test]
    fn keeps_a_quarter_free_up_to_8_gb() {
        assert_eq!(default_keep_free(8 * GIB), 2 * GIB);
        assert_eq!(default_keep_free(16 * GIB), 4 * GIB);
        assert_eq!(default_keep_free(64 * GIB), 8 * GIB);
        let room = Room {
            total: 4 * GIB,
            available: 3 * GIB,
            swap_used: 0,
            pressure: Pressure::Normal,
        };
        assert_eq!(room.ceiling(), 2 * GIB);
    }

    #[cfg(feature = "sim")]
    #[test]
    fn budget_pressure_follows_usage() {
        let budget = Budget {
            capacity: 4 * GIB,
            exe_dir: PathBuf::new(),
            scale: 1,
        };
        assert_eq!(budget.room(GIB).pressure, Pressure::Normal);
        assert_eq!(budget.room(3584 * MIB).pressure, Pressure::Warning);
        assert_eq!(budget.room(4000 * MIB).pressure, Pressure::Critical);
        assert_eq!(budget.room(5 * GIB).ceiling(), 0);
    }
}
