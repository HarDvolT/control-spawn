//! Readings over time: temperatures, loads and speeds, at most 90 days or 50 MB, whichever comes first.
//!
//! **For showing only.** Fan control and the failsafe never read this. It may be thinned, damaged or empty.
//!
//! Nothing here touches a file, a database or a clock. [`History`] turns readings into small blocks of bytes and says
//! which ones to write and which to delete. The caller stores them, for example as rows in SQLite, and hands them back
//! through a `fetch` function. Only the newest block stays in memory.
//!
//! - **A missing reading is never 0.** It is stored as "missed", and it stays visible after thinning.
//! - **Older readings get coarser** ([`Level`]). Lowest, highest, average and count are kept, so a short spike survives.
//! - **Every block stands alone**, with its own version, length and checksum. A damaged one never takes others with it.
//! - **A wrong clock doesn't wipe anything.** See [`clock`] for how a jump to another year is handled.

pub mod block;
pub mod bucket;
pub mod clock;
pub mod history;
pub mod query;

pub use block::{BlockId, Damage, Level, Scan, scan};
pub use bucket::Values;
pub use history::{AddError, Changes, Dropped, History, Limits, Why};
pub use query::{Point, Query};

/// Whole seconds since 1970, in UTC, so summer time changes nothing. The caller passes it in.
pub type Seconds = u64;

/// The end of the year 9999. A later time is a mistake, and is refused.
pub const LATEST: Seconds = 253_402_300_799;
