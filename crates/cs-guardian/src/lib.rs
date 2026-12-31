//! The part of the guardian that decides: when the fans are driven, and when they go back to the BIOS.
//! See `docs/rust/fans.md`, section 3.
//!
//! [`Guardian::step`] is called once a second with the time and the latest readings. It gives its orders through [`Ports`]:
//! the fan chip, the two shared files, FanGuard and the clock its lines are stamped with. It has no driver call, thread,
//! clock or file access of its own.
//!
//! [`listen`] talks to the core on a thread of its own. [`FanSide`] is how what it asks reaches the guardian, once a
//! step, without the fan thread ever waiting.
//!
//! - **The pump can't be slowed.** [`Chip`] takes no speed for header 7. It gets [`Chip::pump_full`], or a [`Handback`],
//!   which only this crate can make.
//! - **No write on an unverified board.** Every write takes a `VerifiedBoard`, itself or inside a [`Handback`].
//! - **No write before FanGuard is ready and has answered `armed`.** Ready, it holds the fan owner mutex. Answered, it
//!   counts our silence. A handback that has begun goes on even if that FanGuard dies.
//! - **Baseline, then mark, then the first write.** A failed save means no driving.
//! - **What was written is read back.** What doesn't stick is written once more, and then the fans are handed back. A header
//!   that won't take its BIOS value goes to 100%, and is tried again every step.

#![forbid(unsafe_code)]

mod guardian;
mod handback;
mod input;
mod pipe;
mod ports;
mod remote;
mod settings;

#[cfg(test)]
mod tests;

pub use guardian::{Fault, Guardian, Reason, Report, State};
pub use handback::Handback;
pub use input::{GpuKind, GpuTemp, Input};
pub use pipe::{CoreService, Pipe, listen};
pub use ports::{Chip, ChipError, Clock, GuardLink, GuardNews, Looked, Ports, SaveFailed, Store, Stored};
pub use remote::{FanSide, Groups, HeaderPicture, Picture, PipeSide, Shows, link};
pub use settings::{FanSetting, Settings, StopSpeed};
