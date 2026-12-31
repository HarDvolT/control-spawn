//! The two ways the chip is written, each read back: handing back, and one tick of driving.

use cs_fan_logic::{CurveHeader, Duty, FanFrame};
use cs_hw_nct67xx::{HEADERS, HeaderRegs, VerifiedBoard, is_manual, unconfirmed};
use cs_hw_sensors::Header;

use crate::{Chip, ChipError};

const PUMP: usize = 6;
const FULL: HeaderRegs = HeaderRegs { mode: 0, duty: 255 };

/// What a handback writes: the BIOS values, or 100%. The pump is never a fixed duty below 100%, whatever the file says.
/// Only this crate makes one, and only for a verified board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handback {
    board: VerifiedBoard,
    regs: [HeaderRegs; HEADERS],
}

impl Handback {
    pub(crate) fn full(board: VerifiedBoard) -> Self {
        Self { board, regs: [FULL; HEADERS] }
    }

    pub(crate) fn from_bios(board: VerifiedBoard, mut regs: [HeaderRegs; HEADERS]) -> Self {
        if is_manual(regs[PUMP].mode) {
            regs[PUMP] = FULL;
        }
        Self { board, regs }
    }

    pub fn regs(&self, header: Header) -> HeaderRegs {
        self.regs[usize::from(header.number() - 1)]
    }
}

/// Rounded up, so a fan is never a step slower than asked.
pub(crate) fn duty_byte(duty: Duty) -> u8 {
    // A Duty is 15 to 100, so this is 39 to 255.
    (duty.percent() * 255.0 / 100.0).ceil() as u8
}

/// Is it handed back already? Then nothing may be written: a write goes through manual mode, and one that gets lost halfway
/// makes a right chip wrong.
pub(crate) fn reads_right(chip: &mut dyn Chip, to: &Handback) -> bool {
    chip.registers().is_ok_and(|got| unconfirmed(&to.regs, &got).is_empty())
}

/// Hands all 7 headers back, trying twice. True: the chip reads as `to`.
///
/// If not, every header that isn't confirmed is put at 100%, and the answer is false: call again until it is true.
/// At most 24 chip calls: the next step is the next try.
pub(crate) fn give_back(chip: &mut dyn Chip, to: &Handback) -> bool {
    if reads_right(chip, to) {
        return true;
    }
    let mut left: Vec<usize> = Vec::new();
    for _ in 0..2 {
        for header in Header::ALL {
            // The read-back decides, not what the write says.
            let _ = chip.restore(header, to);
        }
        left = chip.registers().map_or_else(|_| (1..=HEADERS).collect(), |got| unconfirmed(&to.regs, &got));
        if left.is_empty() {
            return true;
        }
    }
    let full = Handback::full(to.board);
    for header in Header::ALL.into_iter().filter(|h| left.contains(&usize::from(h.number()))) {
        let _ = chip.restore(header, &full);
    }
    false
}

/// What the headers that are ours should read. None: not ours.
pub(crate) type Held = [Option<HeaderRegs>; HEADERS];

pub(crate) fn holds(held: &Held, got: &[HeaderRegs; HEADERS]) -> bool {
    let want = std::array::from_fn(|i| held[i].unwrap_or(got[i]));
    unconfirmed(&want, got).is_empty()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotWritten {
    /// The bus lock was taken. Try again next tick, with no beat for this one.
    Busy,
    /// Written twice, and the chip still reads otherwise.
    NotHeld,
}

/// Writes one tick, the pump first, and reads it back. `driven` are the headers we have written a speed to and not yet
/// given back: one of those without a speed in `frame` gets its BIOS value.
pub(crate) fn write(chip: &mut dyn Chip, frame: &FanFrame, driven: &mut [bool; 6], to: &Handback) -> Result<Held, NotWritten> {
    let mut held: Held = [None; HEADERS];
    held[PUMP] = Some(FULL);
    for (i, duty) in frame.fans.iter().enumerate() {
        held[i] = match duty {
            Some(duty) => Some(HeaderRegs { mode: 0, duty: duty_byte(*duty) }),
            None => driven[i].then(|| to.regs[i]),
        };
        // Before the write: one that fails halfway may still have changed the header.
        driven[i] |= duty.is_some();
    }
    let mut busy = false;
    for _ in 0..2 {
        busy = chip.pump_full(to.board) == Err(ChipError::Busy);
        for ((header, chip_header), duty) in CurveHeader::ALL.into_iter().zip(Header::ALL).zip(frame.fans) {
            let done = match duty {
                Some(duty) => chip.drive(to.board, header, duty_byte(duty)),
                None if driven[header.index()] => chip.restore(chip_header, to),
                None => Ok(()),
            };
            busy |= done == Err(ChipError::Busy);
        }
        match chip.registers() {
            Ok(got) if holds(&held, &got) => {
                for (i, duty) in frame.fans.iter().enumerate() {
                    if duty.is_none() {
                        driven[i] = false;
                        held[i] = None;
                    }
                }
                return Ok(held);
            }
            Err(ChipError::Busy) => return Err(NotWritten::Busy),
            Ok(_) | Err(ChipError::Failed) => {}
        }
    }
    Err(if busy { NotWritten::Busy } else { NotWritten::NotHeld })
}

#[cfg(test)]
mod tests {
    use cs_hw_nct67xx::{ChipId, verify};

    use super::*;

    #[test]
    fn a_duty_byte_is_never_below_what_was_asked() {
        for (percent, byte) in [(15.0, 39), (20.0, 51), (39.5, 101), (99.9, 255), (100.0, 255)] {
            assert_eq!(Duty::hold(percent).map(duty_byte), Ok(byte), "{percent}");
        }
    }

    #[test]
    fn a_handback_never_holds_the_pump_at_a_fixed_slow_duty() {
        let pump = Header::ALL[PUMP];
        let board = verify("ROG STRIX B850-F GAMING WIFI", ChipId(0xD806), 0x290).unwrap();
        // The low bits of a mode don't make it automatic.
        for mode in [0, 0x04, 0x0F] {
            let regs = [HeaderRegs { mode, duty: 30 }; HEADERS];
            assert_eq!(Handback::from_bios(board, regs).regs(pump), FULL, "{mode}");
            assert_eq!(Handback::from_bios(board, regs).regs(Header::ALL[0]), regs[0], "a fan keeps its BIOS value");
        }
        let curve = HeaderRegs { mode: 0x40, duty: 30 };
        assert_eq!(Handback::from_bios(board, [curve; HEADERS]).regs(pump), curve);
    }
}
