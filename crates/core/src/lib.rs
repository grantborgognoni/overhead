//! Overhead core: run more AI coding agents at once without the machine
//! tipping over. It knows which agent session started every process, holds
//! heavy commands until there's room, and pauses commands that run away.

pub mod category;
