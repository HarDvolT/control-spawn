//! The Ryzen 7 9800X3D's temperatures. It is family 0x1A, model 0x44 (Granite Ridge), with one core die. The caller must
//! not use this on another model: the CCD address differs between models.
//!
//! Sources: LHM `Cpu/Amd17Cpu.cs`, Linux `k10temp.c`, and docs/rust/fans.md section 2.
//!
//! - **Tctl**, SMN 0x59800 (all three): bits 31:21 × 0.125, minus 49 if bit 19 is set. Linux also takes 49 off when bits
//!   17:16 are both set, LHM doesn't. With bits 17:16 set and bit 19 clear they disagree, so that is unknown.
//! - **CCD1**, SMN 0x59B08 (LHM's address for model 0x44, Linux's offset 0x308 for models 0x40 to 0x4F). Linux: bit 11
//!   says the value is valid, bits 10:0 × 0.125, minus 49. LHM: bits 11:0 × 0.125, minus 305, which is the same number
//!   whenever bit 11 is set. So bit 11 is required, and the value must be below 125, as in LHM.

use std::time::Duration;

use crate::{ReadFailed, Reading, Sensor, Smn, Unknown, Value};

const TCTL: u32 = 0x0005_9800;
const CCD1: u32 = 0x0005_9B08;
const STEP: f64 = 0.125;
const RANGE_OFFSET: f64 = 49.0;
const RANGE_BIT: u32 = 1 << 19;
const TJ_BITS: u32 = 0b11 << 16;
const CCD_VALID: u32 = 1 << 11;
const CCD_MASK: u32 = 0x7FF;
/// Our own limit for Tctl, LHM's for a CCD. Unknown is as safe as hot.
const HOTTEST: f64 = 125.0;

/// Tctl, then CCD1.
pub fn read(smn: &mut (impl Smn + ?Sized), at: Duration) -> [Reading; 2] {
    let tctl = whole(smn.read(TCTL)).and_then(tctl);
    let ccd = whole(smn.read(CCD1)).and_then(ccd);
    [Reading { sensor: Sensor::CpuTctl, value: tctl, at }, Reading { sensor: Sensor::CpuCcd1, value: ccd, at }]
}

/// A register that is all zeros or all ones isn't an answer.
fn whole(raw: Result<u32, ReadFailed>) -> Result<u32, Unknown> {
    match raw? {
        0 => Err(Unknown::AllZero),
        u32::MAX => Err(Unknown::AllBitsSet),
        raw => Ok(raw),
    }
}

fn tctl(raw: u32) -> Result<Value, Unknown> {
    let range = raw & RANGE_BIT != 0;
    if !range && raw & TJ_BITS == TJ_BITS {
        return Err(Unknown::SourcesDisagree);
    }
    let celsius = f64::from(raw >> 21) * STEP - if range { RANGE_OFFSET } else { 0.0 };
    // A CPU in a running PC is never at or below freezing.
    if celsius > 0.0 && celsius <= HOTTEST { Ok(Value::Celsius(celsius)) } else { Err(Unknown::OutOfRange) }
}

fn ccd(raw: u32) -> Result<Value, Unknown> {
    if raw & CCD_VALID == 0 {
        return Err(Unknown::NotValid);
    }
    let celsius = f64::from(raw & CCD_MASK) * STEP - RANGE_OFFSET;
    if celsius > 0.0 && celsius < HOTTEST { Ok(Value::Celsius(celsius)) } else { Err(Unknown::OutOfRange) }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    struct Fake {
        tctl: Result<u32, ReadFailed>,
        ccd: Result<u32, ReadFailed>,
    }

    impl Smn for Fake {
        fn read(&mut self, address: u32) -> Result<u32, ReadFailed> {
            match address {
                0x59800 => self.tctl,
                0x59B08 => self.ccd,
                other => panic!("{other:#X}"),
            }
        }
    }

    fn values(tctl: Result<u32, ReadFailed>, ccd: Result<u32, ReadFailed>) -> [Result<Value, Unknown>; 2] {
        read(&mut Fake { tctl, ccd }, Duration::ZERO).map(|r| r.value)
    }

    fn control(raw: u32) -> Result<Value, Unknown> {
        values(Ok(raw), Err(ReadFailed))[0]
    }

    fn die(raw: u32) -> Result<Value, Unknown> {
        values(Err(ReadFailed), Ok(raw))[1]
    }

    #[test]
    fn tctl_formula() {
        // 400 steps of 0.125.
        assert_eq!(control(400 << 21), Ok(Value::Celsius(50.0)));
        // 792 steps are 99, and bit 19 takes 49 off.
        assert_eq!(control(0x6308_0000), Ok(Value::Celsius(50.0)));
        assert_eq!(control(401 << 21), Ok(Value::Celsius(50.125)));
        // Bit 19 set: both sources take 49 off once, whatever bits 17:16 say.
        assert_eq!(control(0x630B_0000), Ok(Value::Celsius(50.0)));
        // One of bits 17:16 alone changes nothing.
        assert_eq!(control((400 << 21) | (1 << 16)), Ok(Value::Celsius(50.0)));
        assert_eq!(control((400 << 21) | (1 << 17)), Ok(Value::Celsius(50.0)));
    }

    #[test]
    fn where_the_sources_differ_tctl_is_unknown() {
        assert_eq!(control((792 << 21) | TJ_BITS), Err(Unknown::SourcesDisagree));
    }

    #[test]
    fn ccd_formula() {
        // 792 steps are 99, minus 49. LHM: (2048 + 792) * 0.125 - 305 is 50 too.
        assert_eq!(die(CCD_VALID | 792), Ok(Value::Celsius(50.0)));
        assert_eq!(die(0xABCD_0000 | CCD_VALID | 792), Ok(Value::Celsius(50.0)));
        assert_eq!(die(792), Err(Unknown::NotValid));
        assert_eq!(die(CCD_VALID | 392), Err(Unknown::OutOfRange), "0 degrees");
        assert_eq!(die(CCD_VALID | 1392), Err(Unknown::OutOfRange), "125 degrees");
    }

    #[test]
    fn bad_reads_are_unknown_and_never_zero() {
        assert_eq!(values(Err(ReadFailed), Err(ReadFailed)), [Err(Unknown::ReadFailed); 2]);
        assert_eq!(values(Ok(0), Ok(0)), [Err(Unknown::AllZero); 2]);
        assert_eq!(values(Ok(u32::MAX), Ok(u32::MAX)), [Err(Unknown::AllBitsSet); 2]);
        assert_eq!(control(1), Err(Unknown::OutOfRange), "0 degrees");
        assert_eq!(control((8 << 21) | RANGE_BIT), Err(Unknown::OutOfRange), "below zero");
        assert_eq!(control(1001 << 21), Err(Unknown::OutOfRange), "hotter than 125");
        assert_eq!(control(1000 << 21), Ok(Value::Celsius(125.0)));
    }

    #[test]
    fn a_reading_keeps_its_sensor_and_time() {
        let [tctl, ccd] = read(&mut Fake { tctl: Err(ReadFailed), ccd: Err(ReadFailed) }, Duration::from_secs(7));
        assert_eq!((tctl.sensor, tctl.at, tctl.is_valid()), (Sensor::CpuTctl, Duration::from_secs(7), false));
        assert_eq!(ccd.sensor, Sensor::CpuCcd1);
    }

    proptest! {
        #[test]
        fn any_raw_value_is_sensible_or_unknown(first in any::<u32>(), second in any::<u32>()) {
            for value in values(Ok(first), Ok(second)) {
                match value {
                    Ok(Value::Celsius(c)) => prop_assert!(c > 0.0 && c <= HOTTEST),
                    Ok(other) => prop_assert!(false, "{other:?}"),
                    Err(_) => {}
                }
            }
        }
    }
}
