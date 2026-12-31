//! What FanGuard touches. The real ones aren't written. The tests have pretend ones.

use std::time::Duration;

use cs_hw_nct67xx::{ChipId, Files, Folder, Found, HEADERS, HeaderRegs, Owner, UnixMillis};
use cs_hw_sensors::Header;

use crate::Handback;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipError {
    /// The bus lock wasn't free within 500 ms. Nothing was done.
    Busy,
    Failed,
}

/// The fan chip. An implementation takes the ISA bus lock for each call, and never writes without it.
///
/// The only write takes a [`Handback`]:
///
/// ```
/// use cs_fanguard::{Chip, Handback};
/// use cs_hw_sensors::Header;
///
/// fn back(chip: &mut dyn Chip, to: &Handback) {
///     let _ = chip.restore(Header::ALL[0], to);
/// }
/// ```
///
/// Nobody else can make one, so nobody can choose what is written:
///
/// ```compile_fail
/// use cs_fanguard::Handback;
/// use cs_hw_nct67xx::VerifiedBoard;
///
/// fn make(board: VerifiedBoard) -> Handback {
///     Handback::full(board)
/// }
/// ```
pub trait Chip {
    /// The chip's ID and the address it sits at.
    fn identify(&mut self) -> Result<(ChipId, u16), ChipError>;

    /// The mode and the duty command register of all 7 headers, read under one lock.
    fn registers(&mut self) -> Result<[HeaderRegs; HEADERS], ChipError>;

    /// Writes `to.regs(header)`: the mode and the duty. `Ok` proves nothing, so every write is read back.
    fn restore(&mut self, header: Header, to: &Handback) -> Result<(), ChipError>;
}

/// One of the two files as it was found. See [`Found`]: only a file that surely isn't there is `Missing`. A store that
/// can't open or read one says `Unreadable`, and a baseline like that is asked for again for a moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    Missing,
    Unreadable,
    Bytes(Vec<u8>),
}

impl Stored {
    fn found(&self) -> Found<'_> {
        match self {
            Self::Missing => Found::Missing,
            Self::Unreadable => Found::Unreadable,
            Self::Bytes(bytes) => Found::Bytes(bytes),
        }
    }
}

/// The `fans` folder as it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Looked {
    pub folder: Folder,
    pub baseline: Stored,
    pub baseline_owner: Owner,
    pub mark: Stored,
}

impl Looked {
    pub(crate) fn files(&self) -> Files<'_> {
        Files {
            folder: self.folder,
            baseline: self.baseline.found(),
            baseline_owner: self.baseline_owner,
            mark: self.mark.found(),
        }
    }
}

/// The two files shared with the C# app. FanGuard only reads them.
pub trait Store {
    fn look(&mut self) -> Looked;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    Ours,
    /// Its holder ended without letting go. It is ours now.
    Abandoned,
    /// Someone else holds it.
    Held,
    /// It can't be opened, as when someone else made it first.
    Refused,
}

/// The fan owner mutex, `Global\ControlSpawn.FanOwner`.
pub trait FanOwner {
    /// Tries without waiting. Once ours it is kept until the process ends.
    fn take(&mut self) -> Claim;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Nothing,
    /// One line, without its end. A real pipe must limit how long a line may grow.
    Line(String),
    /// The guardian's end is closed, and every line before it was given out. Also for a read that failed.
    Closed,
}

/// The pipe from and to the guardian. Neither call may block.
pub trait Pipe {
    fn read(&mut self) -> Incoming;
    fn say(&mut self, line: &str);
}

/// Today's C# service, which drives fans without the fan owner mutex.
pub trait OldService {
    /// True while it may be driving, also when that can't be told. It must not block.
    ///
    /// The Rust guardian takes over its service key, `ControlSpawn`, so the key alone says nothing.
    fn running(&mut self) -> bool;
}

/// The process that started us.
pub trait GuardianProcess {
    /// Kills it, without waiting.
    fn end(&mut self);
    fn ended(&mut self) -> bool;
}

pub trait Clock {
    /// Since any fixed start, on a clock that stops during sleep (`QueryUnbiasedInterruptTime`).
    fn awake(&mut self) -> Duration;
    /// Since any fixed start, on a clock that runs on through sleep.
    fn total(&mut self) -> Duration;
    /// The time of day, to judge the shared files.
    fn wall(&mut self) -> UnixMillis;
}

/// Everything FanGuard can touch.
pub struct Ports<'a> {
    pub chip: &'a mut dyn Chip,
    pub store: &'a mut dyn Store,
    pub owner: &'a mut dyn FanOwner,
    pub old_service: &'a mut dyn OldService,
    pub pipe: &'a mut dyn Pipe,
    pub guardian: &'a mut dyn GuardianProcess,
    pub clock: &'a mut dyn Clock,
}
