//! The checks that come before any fan write, from docs/rust/fans.md section 3, "Baseline".
//!
//! - [`verify`]: is this the board and chip we know?
//! - [`judge`]: what the two files shared with the C# app say, and what may be handed back to the BIOS.
//!
//! Everything is decided from values the caller passes in. Nothing here reads a file, calls a driver or touches the chip.
//! When in doubt the answer is "don't trust it", with a reason. A baseline is never guessed.

mod boot;
mod file;
mod judge;

pub use boot::{BootIdentity, UnixMillis};
pub use file::{Baseline, Distrust, HEADERS, HeaderRegs, MAX_BYTES, mark_bytes};
pub use judge::{Files, Folder, Found, Owner, State, Verdict, judge, unconfirmed};

/// The one board whose headers were checked, written exactly as its firmware names it.
const BOARD: &str = "ROG STRIX B850-F GAMING WIFI";
/// NCT6701D and where it sits on that board (docs/HARDWARE.md).
const CHIP: ChipId = ChipId(0xD806);
const BASE: u16 = 0x290;

/// The chip's ID and revision registers, as one number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipId(pub u16);

/// Proof that [`verify`] passed. It can't be made any other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedBoard(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotVerified {
    #[error("this motherboard is not one whose fan headers were checked")]
    Board,
    #[error("the fan chip is not the NCT6701D")]
    Chip,
    #[error("the fan chip is not at the address it has on the checked board")]
    Base,
}

/// No trimming and no case folding: a name that differs at all is another board until someone has checked it.
pub fn verify(product: &str, id: ChipId, base: u16) -> Result<VerifiedBoard, NotVerified> {
    if product != BOARD {
        Err(NotVerified::Board)
    } else if id != CHIP {
        Err(NotVerified::Chip)
    } else if base != BASE {
        Err(NotVerified::Base)
    } else {
        Ok(VerifiedBoard(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn only_the_checked_board_and_chip_pass() {
        assert!(verify(BOARD, ChipId(0xD806), 0x290).is_ok());
        for product in [
            "",
            "ROG STRIX B850-F GAMING WIFI ",
            " ROG STRIX B850-F GAMING WIFI",
            "rog strix b850-f gaming wifi",
            "ROG STRIX B850-F GAMING WIFI\0",
            "ROG STRIX B850-G GAMING WIFI",
            "ROG STRIX B850-F",
        ] {
            assert_eq!(verify(product, CHIP, BASE), Err(NotVerified::Board), "{product:?}");
        }
        for id in [0, 0xD802, 0xD800, 0x06D8, 0xFFFF] {
            assert_eq!(verify(BOARD, ChipId(id), BASE), Err(NotVerified::Chip), "{id:04X}");
        }
        for base in [0, 0x295, 0x2A0, 0xFFFF] {
            assert_eq!(verify(BOARD, CHIP, base), Err(NotVerified::Base), "{base:04X}");
        }
    }

    proptest! {
        #[test]
        fn nothing_else_passes(product in ".{0,40}", id: u16, base: u16) {
            let known = product == BOARD && id == 0xD806 && base == 0x290;
            prop_assert_eq!(verify(&product, ChipId(id), base).is_ok(), known);
        }
    }
}
