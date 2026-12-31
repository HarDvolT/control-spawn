//! The one way FanGuard writes the chip: the BIOS values or 100%, read back.

use cs_hw_nct67xx::{HEADERS, HeaderRegs, VerifiedBoard, is_manual, unconfirmed, verify};
use cs_hw_sensors::Header;

use crate::{Chip, ChipError, Trouble};

const PUMP: usize = 6;
const FULL: HeaderRegs = HeaderRegs { mode: 0, duty: 255 };

/// What is written: the BIOS values, or 100%. Only this crate makes one, and only for a verified board.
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
        // A fixed duty on the pump is never taken from a file.
        if is_manual(regs[PUMP].mode) {
            regs[PUMP] = FULL;
        }
        Self { board, regs }
    }

    pub fn regs(&self, header: Header) -> HeaderRegs {
        self.regs[usize::from(header.number() - 1)]
    }

    /// Every header reads as the BIOS value or as 100%.
    pub(crate) fn is_safe(&self, got: &[HeaderRegs; HEADERS]) -> bool {
        unconfirmed(&self.regs, got).into_iter().all(|number| got[number - 1] == FULL)
    }
}

pub(crate) fn trouble(error: ChipError) -> Trouble {
    match error {
        ChipError::Busy => Trouble::BusBusy,
        ChipError::Failed => Trouble::ChipUnreachable,
    }
}

/// Is this the chip and board we know? Asked again before every try, as sleep or another tool can change the answer.
pub(crate) fn check_board(chip: &mut dyn Chip, product: &str) -> Result<VerifiedBoard, Trouble> {
    let (id, base) = chip.identify().map_err(trouble)?;
    verify(product, id, base).map_err(Trouble::NotVerified)
}

/// The pump first.
fn headers() -> impl Iterator<Item = Header> {
    Header::ALL.into_iter().rev()
}

fn write(chip: &mut dyn Chip, header: Header, to: &Handback) -> Result<(), Trouble> {
    match chip.restore(header, to) {
        Err(ChipError::Busy) => Err(Trouble::BusBusy),
        // The read-back decides.
        Ok(()) | Err(ChipError::Failed) => Ok(()),
    }
}

/// The headers (1 to 7) that don't read as `to`. All of them when the chip can't be read.
fn left(chip: &mut dyn Chip, to: &Handback) -> Result<Vec<usize>, Trouble> {
    match chip.registers() {
        Ok(got) => Ok(unconfirmed(&to.regs, &got)),
        Err(ChipError::Failed) => Ok((1..=HEADERS).collect()),
        Err(ChipError::Busy) => Err(Trouble::BusBusy),
    }
}

/// One try at handing back. `Ok`: the chip reads as `to`. Otherwise call again, without end.
///
/// A chip that reads right isn't written. After two writes that don't stick, the headers that are left go to 100%.
/// A taken bus lock ends the try at once, as each call may wait 500 ms for it.
pub(crate) fn give_back(chip: &mut dyn Chip, product: &str, to: &Handback) -> Result<(), Trouble> {
    check_board(chip, product)?;
    let mut wrong = left(chip, to)?;
    for _ in 0..2 {
        if wrong.is_empty() {
            return Ok(());
        }
        for header in headers() {
            write(chip, header, to)?;
        }
        wrong = left(chip, to)?;
    }
    if wrong.is_empty() {
        return Ok(());
    }
    let full = Handback::full(to.board);
    for header in headers().filter(|h| wrong.contains(&usize::from(h.number()))) {
        write(chip, header, &full)?;
    }
    Err(Trouble::NotHandedBack)
}

#[cfg(test)]
mod tests {
    use cs_hw_nct67xx::ChipId;

    use super::*;

    fn board() -> VerifiedBoard {
        verify("ROG STRIX B850-F GAMING WIFI", ChipId(0xD806), 0x290).unwrap()
    }

    #[test]
    fn a_handback_never_holds_the_pump_at_a_fixed_slow_duty() {
        let pump = Header::ALL[PUMP];
        // The low bits of a mode don't make it automatic.
        for mode in [0, 0x04, 0x0F, 0x80] {
            let regs = [HeaderRegs { mode, duty: 30 }; HEADERS];
            let to = Handback::from_bios(board(), regs);
            assert_eq!(to.regs(pump), FULL, "{mode}");
            assert_eq!(to.regs(Header::ALL[0]), regs[0], "a fan keeps its BIOS value");
        }
        let curve = HeaderRegs { mode: 0x40, duty: 30 };
        assert_eq!(Handback::from_bios(board(), [curve; HEADERS]).regs(pump), curve);
    }

    #[test]
    fn safe_is_each_header_as_the_bios_had_it_or_full() {
        let bios = [HeaderRegs { mode: 0, duty: 120 }; HEADERS];
        let to = Handback::from_bios(board(), bios);
        let mut got = [FULL; HEADERS];
        assert!(to.is_safe(&got));
        got[2] = bios[2];
        assert!(to.is_safe(&got));
        got[3] = HeaderRegs { mode: 0, duty: 254 };
        assert!(!to.is_safe(&got));
        // A chip that gives no data isn't safe.
        assert!(!to.is_safe(&[HeaderRegs { mode: 255, duty: 255 }; HEADERS]));
    }
}
