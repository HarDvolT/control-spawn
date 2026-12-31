//! What the guardian gives orders to. The real ones aren't written. The tests have pretend ones.

use std::time::Duration;

use cs_fan_logic::CurveHeader;
use cs_hw_nct67xx::{ChipId, Files, Folder, Found, HEADERS, HeaderRegs, Owner, VerifiedBoard};
use cs_hw_sensors::Header;

use crate::Handback;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipError {
    /// The bus lock wasn't free within 100 ms. Nothing was done.
    Busy,
    Failed,
}

/// The fan chip. An implementation takes the ISA bus lock for each call, and never writes without it.
///
/// A write that returns `Ok` proves nothing: the guardian reads every write back.
///
/// Every write needs a [`VerifiedBoard`], itself or inside a [`Handback`]:
///
/// ```
/// use cs_fan_logic::CurveHeader;
/// use cs_guardian::Chip;
/// use cs_hw_nct67xx::VerifiedBoard;
///
/// fn slow(chip: &mut dyn Chip, board: VerifiedBoard) {
///     let _ = chip.drive(board, CurveHeader::H1, 40);
/// }
/// ```
///
/// So without one a write doesn't compile:
///
/// ```compile_fail
/// use cs_fan_logic::CurveHeader;
/// use cs_guardian::Chip;
///
/// fn slow(chip: &mut dyn Chip) {
///     let _ = chip.drive(CurveHeader::H1, 40);
/// }
/// ```
pub trait Chip {
    /// The chip's ID and the address it sits at.
    fn identify(&mut self) -> Result<(ChipId, u16), ChipError>;

    /// The mode and the duty command register of all 7 headers, read under one lock.
    fn registers(&mut self) -> Result<[HeaderRegs; HEADERS], ChipError>;

    /// Manual mode at this duty byte.
    fn drive(&mut self, board: VerifiedBoard, header: CurveHeader, duty: u8) -> Result<(), ChipError>;

    /// Header 7 in manual mode at 255.
    fn pump_full(&mut self, board: VerifiedBoard) -> Result<(), ChipError>;

    /// Writes `to.regs(header)`: the mode and the duty.
    fn restore(&mut self, header: Header, to: &Handback) -> Result<(), ChipError>;
}

/// So many taken bus locks and the chip is left alone until the next call of the guardian.
const BUSY_ENOUGH: u8 = 2;

/// The chip for one call of the guardian. A stuck lock costs 100 ms a try, and a handback has many tries.
struct Patience<'a> {
    chip: &'a mut dyn Chip,
    busy: u8,
}

impl Patience<'_> {
    fn ask<T>(&mut self, call: impl FnOnce(&mut dyn Chip) -> Result<T, ChipError>) -> Result<T, ChipError> {
        if self.busy >= BUSY_ENOUGH {
            return Err(ChipError::Busy);
        }
        let done = call(&mut *self.chip);
        if matches!(done, Err(ChipError::Busy)) {
            self.busy += 1;
        }
        done
    }
}

impl Chip for Patience<'_> {
    fn identify(&mut self) -> Result<(ChipId, u16), ChipError> {
        self.ask(|chip| chip.identify())
    }

    fn registers(&mut self) -> Result<[HeaderRegs; HEADERS], ChipError> {
        self.ask(|chip| chip.registers())
    }

    fn drive(&mut self, board: VerifiedBoard, header: CurveHeader, duty: u8) -> Result<(), ChipError> {
        self.ask(|chip| chip.drive(board, header, duty))
    }

    fn pump_full(&mut self, board: VerifiedBoard) -> Result<(), ChipError> {
        self.ask(|chip| chip.pump_full(board))
    }

    fn restore(&mut self, header: Header, to: &Handback) -> Result<(), ChipError> {
        self.ask(|chip| chip.restore(header, to))
    }
}

/// One of the two files as it was found. See [`Found`].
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveFailed;

/// The two files shared with the C# app. A save returns `Ok` only once the whole file is safely on disk.
pub trait Store {
    fn look(&mut self) -> Looked;
    fn save_baseline(&mut self, bytes: &[u8]) -> Result<(), SaveFailed>;
    fn save_mark(&mut self, bytes: &[u8]) -> Result<(), SaveFailed>;
}

/// What is known of the FanGuard started last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GuardNews {
    /// The number it was started with, so news of an older one is never taken for it.
    pub generation: u32,
    /// Its process hasn't ended.
    pub alive: bool,
    /// How many `waiting` lines it has said: it lives, and isn't ready.
    pub waiting: u32,
    /// It said `ready`: it holds the baseline and the fan owner mutex.
    pub ready: bool,
    /// How many `armed` lines it has answered.
    pub armed: u32,
    /// The number of the last beat it answered.
    pub answered: Option<u64>,
}

/// The orders to FanGuard. None of them may block.
pub trait GuardLink {
    /// Starts a new one, ending any old one first. False: it couldn't be started.
    fn start(&mut self, generation: u32) -> bool;
    /// Sends `armed T`, and no fan is written before the answer. `at` is [`Clock::awake`] as the line was made, never
    /// when the pipe gets to it: it goes out in milliseconds. False: it couldn't be sent.
    fn armed(&mut self, at: Duration) -> bool;
    /// Sends `beat N T`. `at` is [`Clock::awake`] as the tick was finished.
    fn beat(&mut self, number: u64, at: Duration);
    /// The fans were handed back and read back.
    fn released(&mut self);
    /// We are done. It checks the chip and exits.
    fn stop(&mut self);
    /// Ends a guard that doesn't answer.
    fn end(&mut self);
}

/// The clock the lines to FanGuard are stamped with.
pub trait Clock {
    /// `QueryUnbiasedInterruptTime`: the same for every process, and it stops during sleep.
    fn awake(&mut self) -> Duration;
}

/// Everything the guardian can touch.
pub struct Ports<'a> {
    pub chip: &'a mut dyn Chip,
    pub store: &'a mut dyn Store,
    pub guard: &'a mut dyn GuardLink,
    pub clock: &'a mut dyn Clock,
}

/// Runs one call of the guardian, with a limit on how long it keeps at a taken bus lock.
pub(crate) fn one_call<T>(ports: &mut Ports, run: impl FnOnce(&mut Ports) -> T) -> T {
    let mut chip = Patience { chip: &mut *ports.chip, busy: 0 };
    run(&mut Ports { chip: &mut chip, store: &mut *ports.store, guard: &mut *ports.guard, clock: &mut *ports.clock })
}
