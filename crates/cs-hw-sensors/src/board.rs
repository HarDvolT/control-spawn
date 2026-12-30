//! The board's temperatures, from the NCT6701D's first 6 temperature slots. Each slot shows whichever sensor its source
//! register names, so both are read every time.
//!
//! - LHM `Motherboard/Lpc/Nct677X.cs`, the NCT6701D's source list and the default branch of `Update`: slot registers
//!   0x073 to 0x07D, the half degree in bit 7 of the next register, the whole degrees signed, source registers 0x100 to 0xA00.
//! - Linux `nct6775-core.c` v6.17: the same slots (`NCT6798_REG_TEMP_MON`) and source registers
//!   (`NCT6775_REG_TEMP_SEL`), read as two bytes, with 5 bits of source. Linux takes chip id 0xD806 for an NCT6799.
//!
//! A seventh slot at 0x4A0 is left out: LHM takes a half degree from 0x49E, Linux reads whole degrees only.
//!
//! An input with nothing wired to it can show a believable number. Which sources mean something on this board isn't known.

use std::time::Duration;

use crate::{FanChip, ReadFailed, Reading, Sensor, Unknown, Value};

/// Slot and source register.
const SLOTS: [(u16, u16); 6] = [(0x073, 0x100), (0x075, 0x200), (0x077, 0x300), (0x079, 0x800), (0x07B, 0x900), (0x07D, 0xA00)];
/// The source numbers Linux accepts for this chip (`NCT6799_TEMP_MASK`), without 10, 11 and 31: it calls those virtual
/// (`NCT6799_VIRT_TEMP_MASK`), so they are no sensor on the board.
const KNOWN_SOURCES: u32 = 0x3FFF_23FE;
/// Our own limit, as LHM's upper one.
const HOTTEST: f64 = 125.0;

/// What a slot measures, as the chip numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Source(u8);

impl Source {
    pub fn number(self) -> u8 {
        self.0
    }

    /// The chip's name for it (LHM `SourceNct67Xxd`, Linux `nct6799_temp_label`).
    pub fn name(self) -> &'static str {
        match self.0 {
            1 => "SYSTIN",
            2 => "CPUTIN",
            3 => "AUXTIN0",
            4 => "AUXTIN1",
            5 => "AUXTIN2",
            6 => "AUXTIN3",
            7 => "AUXTIN4",
            8 => "SMBUSMASTER 0",
            9 => "SMBUSMASTER 1",
            // Linux's name. LHM numbers its AUXTIN5 34, which 5 bits can't hold.
            13 => "AUXTIN5",
            16 => "PECI Agent 0",
            17 => "PECI Agent 1",
            18 => "PCH_CHIP_CPU_MAX_TEMP",
            19 => "PCH_CHIP_TEMP",
            20 => "PCH_CPU_TEMP",
            21 => "PCH_MCH_TEMP",
            22 => "Agent0 Dimm0",
            23 => "Agent0 Dimm1",
            24 => "Agent1 Dimm0",
            25 => "Agent1 Dimm1",
            26 => "BYTE_TEMP0",
            27 => "BYTE_TEMP1",
            28 => "PECI Agent 0 calibration",
            29 => "PECI Agent 1 calibration",
            _ => "unnamed",
        }
    }
}

/// `silent` says why the whole chip can't be believed, as [`crate::fan::read`] found it.
pub(crate) fn read(chip: &mut (impl FanChip + ?Sized), silent: Option<Unknown>, at: Duration) -> [Reading; 6] {
    let mut slot = 0;
    SLOTS.map(|(register, select)| {
        slot += 1;
        let source = silent.map_or_else(|| source(chip.read(select)), Err);
        let value = source.and_then(|_| celsius(chip.read(register), chip.read(register + 1)));
        Reading { sensor: Sensor::BoardTemperature { slot, source: source.ok() }, value, at }
    })
}

fn source(raw: Result<u8, ReadFailed>) -> Result<Source, Unknown> {
    match raw? {
        0 => Err(Unknown::Missing),
        0xFF => Err(Unknown::AllBitsSet),
        // LHM reads all 8 bits, Linux 5.
        n if n > 0x1F => Err(Unknown::SourcesDisagree),
        n if KNOWN_SOURCES & (1 << n) == 0 => Err(Unknown::OutOfRange),
        n => Ok(Source(n)),
    }
}

fn celsius(whole: Result<u8, ReadFailed>, half: Result<u8, ReadFailed>) -> Result<Value, Unknown> {
    let (whole, half) = (whole?, half?);
    let halves = i16::from(whole as i8) * 2 + i16::from(half >> 7);
    let celsius = f64::from(halves) * 0.5;
    if halves == 0 {
        Err(Unknown::AllZero)
    } else if celsius > 0.0 && celsius <= HOTTEST {
        Ok(Value::Celsius(celsius))
    } else {
        Err(Unknown::OutOfRange)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The same three bytes in every slot.
    struct Fake {
        source: u8,
        whole: u8,
        half: u8,
    }

    impl FanChip for Fake {
        fn read(&mut self, register: u16) -> Result<u8, ReadFailed> {
            if SLOTS.iter().any(|&(_, select)| select == register) {
                Ok(self.source)
            } else if SLOTS.iter().any(|&(slot, _)| slot == register) {
                Ok(self.whole)
            } else {
                assert!(SLOTS.iter().any(|&(slot, _)| slot + 1 == register), "{register:#X}");
                Ok(self.half)
            }
        }
    }

    fn first(source: u8, whole: u8, half: u8) -> Reading {
        read(&mut Fake { source, whole, half }, None, Duration::ZERO)[0]
    }

    #[test]
    fn whole_and_half_degrees() {
        let reading = first(1, 34, 0x80);
        assert_eq!(reading.sensor, Sensor::BoardTemperature { slot: 1, source: Some(Source(1)) });
        assert_eq!(reading.value, Ok(Value::Celsius(34.5)));
        assert_eq!(first(1, 34, 0x7F).value, Ok(Value::Celsius(34.0)), "only bit 7 is the half");
        assert_eq!(Source(1).name(), "SYSTIN");
    }

    #[test]
    fn slots_are_numbered_from_one() {
        let slots = read(&mut Fake { source: 2, whole: 30, half: 0 }, None, Duration::ZERO);
        for (slot, reading) in (1..).zip(slots) {
            assert_eq!(reading.sensor, Sensor::BoardTemperature { slot, source: Some(Source(2)) });
        }
    }

    #[test]
    fn virtual_sources_are_not_sensors() {
        for source in [10, 11, 31] {
            assert_eq!(first(source, 34, 0).value, Err(Unknown::OutOfRange), "source {source}");
        }
        assert_eq!(first(13, 34, 0).value, Ok(Value::Celsius(34.0)));
        assert_eq!(Source(13).name(), "AUXTIN5");
    }

    #[test]
    fn bad_bytes_are_unknown() {
        assert_eq!(first(0, 34, 0).value, Err(Unknown::Missing));
        assert_eq!(first(0xFF, 34, 0).value, Err(Unknown::AllBitsSet));
        assert_eq!(first(0x21, 34, 0).value, Err(Unknown::SourcesDisagree));
        assert_eq!(first(12, 34, 0).value, Err(Unknown::OutOfRange));
        assert_eq!(first(1, 0, 0).value, Err(Unknown::AllZero));
        assert_eq!(first(1, 0xFF, 0xFF).value, Err(Unknown::OutOfRange), "-0.5 degrees");
        assert_eq!(first(1, 126, 0).value, Err(Unknown::OutOfRange));
        let silent = read(&mut Fake { source: 1, whole: 34, half: 0 }, Some(Unknown::AllZero), Duration::ZERO);
        assert!(silent.iter().all(|r| r.value == Err(Unknown::AllZero)));
    }

    proptest! {
        #[test]
        fn any_bytes_are_sensible_or_unknown(source in any::<u8>(), whole in any::<u8>(), half in any::<u8>()) {
            match first(source, whole, half).value {
                Ok(Value::Celsius(c)) => prop_assert!(c > 0.0 && c <= HOTTEST),
                Ok(other) => prop_assert!(false, "{other:?}"),
                Err(_) => {}
            }
        }
    }
}
