//! Overhead core: run more AI coding agents at once without the machine
//! tipping over. It knows which agent session started every process, holds
//! heavy commands until there's room, and pauses commands that run away.

pub mod attribution;
pub mod category;
pub mod commands;
pub mod hold;
pub mod jobs;
pub mod ledger;
pub mod pause;
pub mod process;
pub mod reclaim;
pub mod room;
pub mod sampler;
pub mod snapshot;
pub mod system;
pub mod timeline;
pub mod titles;

pub use process::{ProcessInfo, ProcessSource};
pub use sampler::Sampler;
pub use snapshot::Snapshot;
