//! Decides when a plugin starts, restarts and gets switched off.
//!
//! Only the decisions live here, with no process and no clock, so every path can be tested. Starting the sandboxed
//! process needs Windows and comes in stage 1. The core and the plugin test tool will share this crate, so a plugin
//! is held to the same rules in both.

pub mod lifecycle;
pub mod limits;

pub use lifecycle::{CrashLog, Lifecycle, Next, State};
pub use limits::{InFlight, Liveness, RateLimit};
