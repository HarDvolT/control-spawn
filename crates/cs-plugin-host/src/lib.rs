//! Runs plugins.
//!
//! The decisions have no process and no clock in them, so every path can be tested: [`lifecycle`] says when a plugin
//! starts, restarts and gets switched off, and [`session`] holds the conversation with one running plugin.
//! [`runner`] connects them to real pipes and real time. How a boxed process is started is a [`runner::Launcher`],
//! because only Windows can do it. The core and the plugin test tool share all of this, so a plugin is held to the
//! same rules in both.

pub mod lifecycle;
pub mod limits;
pub mod runner;
pub mod session;
#[cfg(feature = "unboxed")]
pub mod unboxed;

pub use lifecycle::{CrashLog, Lifecycle, Next, State};
pub use limits::{InFlight, Liveness, Patience, RateLimit};
pub use session::{Allowed, Ask, Ending, Event, Session};
