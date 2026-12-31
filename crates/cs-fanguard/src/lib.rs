//! The part of FanGuard that decides: when the fans are taken from the guardian and handed to the BIOS.
//! See `docs/rust/fans.md`, section 3.
//!
//! [`Watchdog::step`] is called about ten times a second. It reaches the world only through [`Ports`]: the fan chip, the
//! two shared files, the fan owner mutex, the pipe to the guardian, the guardian's process and a clock. It has no driver
//! call, thread, clock or file access of its own, and it needs no settings, curve or temperature.
//!
//! - **It can't set a speed.** [`Chip`] takes only a [`Handback`]: the BIOS values or 100%, made only here.
//! - **The pump is never a fixed duty below 100%,** whatever a file says.
//! - **No write without the fan owner mutex, or on a board that isn't verified.**
//! - **`ready` means the chip is handed back.** So an earlier run's speeds are gone before the guardian may drive, also
//!   when the mutex was abandoned.
//! - **What was written is read back.** A header that won't take its BIOS value goes to 100%, and is tried again without
//!   end.
//! - **Once it takes over, nothing the guardian says counts.**
//!
//! The lines on the pipe, without their ends. From the guardian: `armed`, `beat N` (each N higher than the last),
//! `released` and `stop`. To the guardian: `ready`, and `beat N` in answer. Anything else from the guardian, or one of
//! these out of turn, is nonsense.

#![forbid(unsafe_code)]

mod handback;
mod ports;
mod watchdog;

#[cfg(test)]
mod tests;

pub use handback::Handback;
pub use ports::{Chip, ChipError, Claim, Clock, FanOwner, GuardianProcess, Incoming, Looked, Pipe, Ports, Store, Stored};
pub use watchdog::{Cause, Report, State, Trouble, Watchdog};
