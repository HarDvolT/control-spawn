//! Everything read from the NCT6701D: mode, duty and speed of its 7 fan headers, and the board's temperatures
//! ([`crate::board`]).
//!
//! Mode and duty: docs/rust/fans.md section 2, docs/HARDWARE.md, and LHM `Motherboard/Lpc/Nct677X.cs`
//! (`FAN_CONTROL_MODE_REG`, `FAN_PWM_COMMAND_REG`). Index 0 is header 1, as in the C# `FanBaseline`. Header 7 is the pump.
//!
//! The command register holds the duty only in manual mode, which is bits 6:4 of the mode clear (Linux `show_pwm`). In
//! the other modes the chip decides, and the duty is in an output register (LHM `FAN_PWM_OUT_REG`, Linux
//! `NCT6775_REG_PWM_READ`). The two name different output registers for headers 6 and 7, so those are then unknown.
//!
//! Speed: LHM `Nct677X.cs`, its count registers for this chip and `Update13BitFan`. Each header has a 13-bit count in
//! two registers: the count is `high << 5 | low & 0x1F` and the speed is 1,350,000 / count. Counts below 0x15 are no
//! speed. A count of 0x1FFF is no turn. Linux `nct6775-core.c` (`fan_from_reg13`) has the same format and formula. Linux
//! reads this chip family's speed from other registers (0x4C0 and up), and doesn't use these.
//!
//! | high, low                               | means                                      |
//! |-----------------------------------------|--------------------------------------------|
//! | 0xFF, 0xFF                              | not readable (every bit set)               |
//! | 0xFF, low five bits all set, not 0xFF   | no turn counted: still, or too slow        |
//! | 0xFF, anything else                     | not readable (one stuck byte looks so)     |
//! | count 0                                 | not readable                               |
//! | count 1 to 0x14                         | not readable                               |
//! | a count that gives more than 10,000 rpm | not readable                               |
//! | any other count                         | turning at 1,350,000 / count rpm           |
//!
//! No raw value means "stands still" and nothing else. Both sources read 0xFF, 0xFF as 0 rpm. Here it is unreadable,
//! because a dead bus gives the same. What a stopped fan really puts in the low byte's top three bits isn't known.

use std::time::Duration;

use crate::{FanChip, ReadFailed, Reading, Sensor, Unknown, Value, board};

const MODE: [u16; 7] = [0x102, 0x202, 0x302, 0x802, 0x902, 0xA02, 0xB02];
const DUTY: [u16; 7] = [0x109, 0x209, 0x309, 0x809, 0x909, 0xA09, 0xB09];
/// What headers 1 to 5 get in an automatic mode.
const OUTPUT: [u16; 5] = [0x001, 0x003, 0x011, 0x013, 0x015];
const AUTOMATIC: u8 = 0x70;
/// The high byte. The low byte is in the next register.
const COUNT: [u16; 7] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA, 0x4CC];
const NO_TURN: u16 = 0x1FFF;
const SMALLEST_COUNT: u16 = 0x15;
const COUNTS_PER_MINUTE: f64 = 1_350_000.0;
/// Our own limit, not the chip's. The fastest fan seen on this PC does 2,987 rpm (docs/HARDWARE.md).
const FASTEST_RPM: f64 = 10_000.0;

type Byte = Result<u8, ReadFailed>;

/// A fan header on the board, 1 to 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Header(u8);

impl Header {
    pub const ALL: [Header; 7] = [Header(1), Header(2), Header(3), Header(4), Header(5), Header(6), Header(7)];

    pub fn new(number: u8) -> Option<Self> {
        (1..=7).contains(&number).then_some(Self(number))
    }

    pub fn number(self) -> u8 {
        self.0
    }

    fn index(self) -> usize {
        usize::from(self.0 - 1)
    }
}

/// A duty byte as percent. 255 is full speed (C# `FanBaseline.FullSpeed`), and LHM divides the byte by 2.55.
pub fn duty_percent(duty: u8) -> f64 {
    f64::from(duty) * 100.0 / 255.0
}

/// One round of the fan chip: mode, duty and speed of every header, then the 6 board temperatures.
pub fn read(chip: &mut (impl FanChip + ?Sized), at: Duration) -> Vec<Reading> {
    let raw = Header::ALL.map(|h| (chip.read(MODE[h.index()]), chip.read(DUTY[h.index()])));
    let silent = silence(&raw);
    let mut readings = Vec::new();
    for (header, (mode, command)) in Header::ALL.into_iter().zip(raw) {
        let mode = match (silent, mode) {
            (Some(why), _) => Err(why),
            (None, Err(ReadFailed)) => Err(Unknown::ReadFailed),
            // No mode is all ones, so this bank isn't answering.
            (None, Ok(0xFF)) => Err(Unknown::AllBitsSet),
            (None, Ok(mode)) => Ok(mode),
        };
        // A duty of 0 or 255 is real, so it is only believed beside a good mode.
        let duty = mode.and_then(|mode| match OUTPUT.get(header.index()) {
            _ if mode & AUTOMATIC == 0 => command.map_err(Unknown::from),
            Some(&output) => chip.read(output).map_err(Unknown::from),
            None => Err(Unknown::SourcesDisagree),
        });
        let register = COUNT[header.index()];
        let turns = silent.map_or_else(|| speed(chip.read(register), chip.read(register + 1)), Err);
        readings.push(Reading { sensor: Sensor::FanMode(header), value: mode.map(Value::Mode), at });
        readings.push(Reading { sensor: Sensor::FanDuty(header), value: duty.map(Value::Duty), at });
        readings.push(Reading { sensor: Sensor::FanSpeed(header), value: turns, at });
    }
    readings.extend(board::read(chip, silent, at));
    readings
}

/// Why the chip as a whole can't be believed. As `FanBaseline.Create` in the C# code: all 0x00 or all 0xFF is no data,
/// which is what every register reads while AsusFanControlService runs (docs/HARDWARE.md). A mix of both is real.
fn silence(raw: &[(Byte, Byte)]) -> Option<Unknown> {
    let bytes: Vec<u8> = raw.iter().flat_map(|&(mode, duty)| [mode, duty]).filter_map(Result::ok).collect();
    if bytes.is_empty() {
        Some(Unknown::ReadFailed)
    } else if bytes.iter().all(|&b| b == 0x00) {
        Some(Unknown::AllZero)
    } else if bytes.iter().all(|&b| b == 0xFF) {
        Some(Unknown::AllBitsSet)
    } else {
        None
    }
}

/// The table at the top of this file.
fn speed(high: Byte, low: Byte) -> Result<Value, Unknown> {
    let (high, low) = (high?, low?);
    if (high, low) == (0xFF, 0xFF) {
        return Err(Unknown::AllBitsSet);
    }
    match (u16::from(high) << 5) | u16::from(low & 0x1F) {
        NO_TURN => Ok(Value::StillOrTooSlow),
        _ if high == 0xFF => Err(Unknown::AllBitsSet),
        0 => Err(Unknown::AllZero),
        count => {
            let rpm = COUNTS_PER_MINUTE / f64::from(count);
            if count >= SMALLEST_COUNT && rpm <= FASTEST_RPM { Ok(Value::Rpm(rpm)) } else { Err(Unknown::OutOfRange) }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::value_of;

    /// Registers that aren't in the list fail.
    struct Fake(Vec<(u16, u8)>);

    impl FanChip for Fake {
        fn read(&mut self, register: u16) -> Result<u8, ReadFailed> {
            self.0.iter().find(|(r, _)| *r == register).map(|&(_, byte)| byte).ok_or(ReadFailed)
        }
    }

    /// Every header with the same count bytes.
    fn chip(modes: [u8; 7], duties: [u8; 7], count: (u8, u8)) -> Fake {
        let counts = COUNT.into_iter().flat_map(|r| [(r, count.0), (r + 1, count.1)]);
        Fake(MODE.into_iter().zip(modes).chain(DUTY.into_iter().zip(duties)).chain(counts).collect())
    }

    fn values(chip: &mut Fake, number: u8) -> [Result<Value, Unknown>; 3] {
        let readings = read(chip, Duration::ZERO);
        let h = Header::new(number).unwrap();
        [Sensor::FanMode(h), Sensor::FanDuty(h), Sensor::FanSpeed(h)].map(|s| value_of(&readings, s))
    }

    fn turns(high: u8, low: u8) -> Result<Value, Unknown> {
        speed(Ok(high), Ok(low))
    }

    #[test]
    fn mode_duty_and_speed_of_each_header() {
        // The example baseline in fans.md section 3. 14 * 32 + 2 = 450 counts.
        let mut fake = chip([0, 4, 0, 0, 0, 4, 0], [0, 120, 0, 0, 0, 110, 255], (14, 2));
        assert_eq!(values(&mut fake, 2), [Ok(Value::Mode(4)), Ok(Value::Duty(120)), Ok(Value::Rpm(3000.0))]);
        assert_eq!(values(&mut fake, 7)[..2], [Ok(Value::Mode(0)), Ok(Value::Duty(255))]);
        assert_eq!(values(&mut fake, 1)[..2], [Ok(Value::Mode(0)), Ok(Value::Duty(0))]);
        assert_eq!(read(&mut fake, Duration::ZERO).len(), 27);
    }

    #[test]
    fn in_automatic_modes_duty_is_what_the_fan_gets() {
        // The command registers still hold 255, which no fan is getting.
        let mut fake = chip([0x40; 7], [255; 7], (14, 2));
        fake.0.extend(OUTPUT.into_iter().zip([60, 61, 62, 63, 64]));
        for (number, duty) in (1..=5).zip(60..) {
            assert_eq!(values(&mut fake, number)[1], Ok(Value::Duty(duty)));
        }
        for number in [6, 7] {
            assert_eq!(values(&mut fake, number)[..2], [Ok(Value::Mode(0x40)), Err(Unknown::SourcesDisagree)]);
        }
        fake.0.retain(|&(register, _)| register != 0x001);
        assert_eq!(values(&mut fake, 1)[1], Err(Unknown::ReadFailed), "never the command instead");
    }

    #[test]
    fn duty_in_percent() {
        assert_eq!([0, 51, 255].map(duty_percent), [0.0, 20.0, 100.0]);
    }

    #[test]
    fn the_count_formula() {
        assert_eq!(turns(14, 2), Ok(Value::Rpm(3000.0)));
        // The top three bits of the low byte don't count.
        assert_eq!(turns(14, 0xE2), Ok(Value::Rpm(3000.0)));
        // 135 counts are the fastest we believe.
        assert_eq!(turns(4, 7), Ok(Value::Rpm(10_000.0)));
        assert_eq!(turns(0xFE, 0x1F), Ok(Value::Rpm(1_350_000.0 / 8159.0)));
    }

    #[test]
    fn still_or_too_slow_is_not_unreadable() {
        assert_eq!(turns(0xFF, 0x1F), Ok(Value::StillOrTooSlow));
        assert_eq!(turns(0xFF, 0x3F), Ok(Value::StillOrTooSlow));
        assert_eq!(turns(0xFF, 0xFF), Err(Unknown::AllBitsSet));
        assert_eq!(turns(0xFF, 0x00), Err(Unknown::AllBitsSet), "a stuck high byte is no fan at 165 rpm");
        assert_eq!(turns(0, 0), Err(Unknown::AllZero));
        assert_eq!(turns(0, 0x14), Err(Unknown::OutOfRange), "below the chip's smallest count");
        assert_eq!(turns(4, 6), Err(Unknown::OutOfRange), "faster than 10,000 rpm");
        assert_eq!(speed(Err(ReadFailed), Ok(2)), Err(Unknown::ReadFailed));
        assert_eq!(speed(Ok(14), Err(ReadFailed)), Err(Unknown::ReadFailed));
    }

    #[test]
    fn a_chip_that_gives_nothing_is_unknown_everywhere() {
        for (byte, why) in [(0x00, Unknown::AllZero), (0xFF, Unknown::AllBitsSet)] {
            // Count bytes that would read as a turning fan are not believed either.
            let readings = read(&mut chip([byte; 7], [byte; 7], (14, 2)), Duration::ZERO);
            assert!(readings.iter().all(|r| r.value == Err(why)));
        }
        let readings = read(&mut Fake(Vec::new()), Duration::ZERO);
        assert!(readings.iter().all(|r| r.value == Err(Unknown::ReadFailed)));
    }

    #[test]
    fn manual_full_speed_everywhere_is_real_data() {
        let mut fake = chip([0; 7], [255; 7], (14, 2));
        assert_eq!(values(&mut fake, 3)[..2], [Ok(Value::Mode(0)), Ok(Value::Duty(255))]);
    }

    #[test]
    fn one_bad_header_does_not_spoil_the_rest() {
        let mut fake = chip([0xFF, 4, 4, 4, 4, 4, 0], [255, 90, 90, 90, 90, 90, 255], (14, 2));
        assert_eq!(values(&mut fake, 1)[..2], [Err(Unknown::AllBitsSet); 2]);
        assert_eq!(values(&mut fake, 2)[..2], [Ok(Value::Mode(4)), Ok(Value::Duty(90))]);

        fake.0.retain(|&(register, _)| register != 0x202 && register != 0x309);
        assert_eq!(values(&mut fake, 2)[..2], [Err(Unknown::ReadFailed); 2], "a duty without its mode");
        assert_eq!(values(&mut fake, 3)[..2], [Ok(Value::Mode(4)), Err(Unknown::ReadFailed)]);
    }

    #[test]
    fn headers_are_one_to_seven() {
        assert_eq!((Header::new(0), Header::new(8)), (None, None));
        assert!(Header::ALL.iter().all(|h| Header::new(h.number()) == Some(*h)));
    }

    proptest! {
        #[test]
        fn any_count_is_sensible_or_unknown(high in any::<u8>(), low in any::<u8>()) {
            match turns(high, low) {
                Ok(Value::Rpm(rpm)) => prop_assert!(high != 0xFF && rpm > 160.0 && rpm <= FASTEST_RPM),
                Ok(Value::StillOrTooSlow) => prop_assert!(high == 0xFF && low != 0xFF),
                Ok(other) => prop_assert!(false, "{other:?}"),
                Err(_) => {}
            }
        }

        #[test]
        fn any_chip_bytes_never_panic(raw in prop::collection::vec(prop::option::of(any::<u8>()), 0x1000)) {
            struct Random(Vec<Option<u8>>);
            impl FanChip for Random {
                fn read(&mut self, register: u16) -> Result<u8, ReadFailed> {
                    self.0[usize::from(register)].ok_or(ReadFailed)
                }
            }
            let readings = read(&mut Random(raw), Duration::ZERO);
            prop_assert_eq!(readings.len(), 27);
            for h in Header::ALL {
                let mode = value_of(&readings, Sensor::FanMode(h));
                prop_assert_ne!(mode, Ok(Value::Mode(0xFF)));
                if mode.is_err() {
                    prop_assert!(value_of(&readings, Sensor::FanDuty(h)).is_err());
                }
            }
        }
    }
}
