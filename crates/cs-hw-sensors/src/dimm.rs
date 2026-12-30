//! A DDR5 module's temperature, from the sensor in its SPD5118 hub.
//!
//! Source for every number: Linux `spd5118.c`. The hubs answer at SMBus addresses 0x50 to 0x57. Registers 0 and 1 read
//! 0x51 and 0x18. Register 5: bit 1 says there is a temperature sensor, bits 7:2 are 0. Register 11: bits 2:0 are the
//! page and bit 3 the address mode. Register 26: bit 0 switches the sensor off. Registers 49 and 50, low byte first: bits
//! 12:2 are a signed count of 0.25 °C.
//!
//! Not tried on this PC's modules. fans.md only guesses that they follow the standard, so the type is checked each time.

use std::time::Duration;

use crate::{Reading, Sensor, Spd, Unknown, Value};

/// Where a hub can answer. The caller finds out once which of these are modules, and then asks for those.
pub const ADDRESSES: [u8; 8] = [0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57];

const TYPE: u8 = 0x00;
const CAPABILITY: u8 = 0x05;
const PAGE: u8 = 0x0B;
const CONFIG: u8 = 0x1A;
const TEMPERATURE: u8 = 0x31;
/// Registers 0 and 1 as one word, low byte first.
const SPD5118: u16 = 0x1851;
const HAS_SENSOR: u8 = 1 << 1;
/// Our own limit.
const HOTTEST: f64 = 125.0;

pub fn read(spd: &mut (impl Spd + ?Sized), address: u8, at: Duration) -> Reading {
    Reading { sensor: Sensor::MemoryTemperature { address }, value: temperature(spd, address), at }
}

fn temperature(spd: &mut (impl Spd + ?Sized), address: u8) -> Result<Value, Unknown> {
    // Never talk to another kind of device.
    if !ADDRESSES.contains(&address) {
        return Err(Unknown::Missing);
    }
    match spd.word(address, TYPE)? {
        SPD5118 => {}
        0 => return Err(Unknown::AllZero),
        u16::MAX => return Err(Unknown::AllBitsSet),
        _ => return Err(Unknown::Missing),
    }
    let capability = spd.byte(address, CAPABILITY)?;
    if capability == 0xFF {
        return Err(Unknown::AllBitsSet);
    }
    if capability & 0xFC != 0 {
        return Err(Unknown::OutOfRange);
    }
    if capability & HAS_SENSOR == 0 {
        return Err(Unknown::Missing);
    }
    if spd.byte(address, PAGE)? & 0x0F != 0 {
        return Err(Unknown::NotValid);
    }
    let config = spd.byte(address, CONFIG)?;
    if config == 0xFF {
        return Err(Unknown::AllBitsSet);
    }
    if config & 1 != 0 {
        return Err(Unknown::NotValid);
    }
    match spd.word(address, TEMPERATURE)? {
        0 => Err(Unknown::AllZero),
        u16::MAX => Err(Unknown::AllBitsSet),
        raw => {
            // Drop bits 15:13, then shift back with the sign of bit 12.
            let celsius = f64::from(((raw << 3) as i16) >> 5) * 0.25;
            if celsius > 0.0 && celsius <= HOTTEST { Ok(Value::Celsius(celsius)) } else { Err(Unknown::OutOfRange) }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::ReadFailed;

    /// Registers that aren't in the list fail.
    struct Fake(Vec<(u8, u8)>);

    impl Spd for Fake {
        fn byte(&mut self, device: u8, register: u8) -> Result<u8, ReadFailed> {
            assert!(ADDRESSES.contains(&device));
            self.0.iter().find(|(r, _)| *r == register).map(|&(_, byte)| byte).ok_or(ReadFailed)
        }

        fn word(&mut self, device: u8, register: u8) -> Result<u16, ReadFailed> {
            Ok(u16::from_le_bytes([self.byte(device, register)?, self.byte(device, register + 1)?]))
        }
    }

    fn hub(raw: u16) -> Fake {
        let [low, high] = raw.to_le_bytes();
        Fake(vec![(0, 0x51), (1, 0x18), (5, 0x03), (11, 0), (26, 0), (49, low), (50, high)])
    }

    fn with(register: u8, byte: u8) -> Result<Value, Unknown> {
        let mut fake = hub(0x0280);
        fake.0.retain(|&(r, _)| r != register);
        fake.0.push((register, byte));
        read(&mut fake, 0x51, Duration::ZERO).value
    }

    fn value(raw: u16) -> Result<Value, Unknown> {
        read(&mut hub(raw), 0x51, Duration::ZERO).value
    }

    #[test]
    fn quarter_degrees() {
        // 160 quarters, shifted up by 2.
        assert_eq!(value(0x0280), Ok(Value::Celsius(40.0)));
        assert_eq!(value(0x01FC), Ok(Value::Celsius(31.75)));
        // Bits 15:13 and 1:0 don't count.
        assert_eq!(value(0xE283), Ok(Value::Celsius(40.0)));
        assert_eq!(value(0x07D0), Ok(Value::Celsius(125.0)));
    }

    #[test]
    fn bad_temperatures_are_unknown() {
        assert_eq!(value(0), Err(Unknown::AllZero));
        assert_eq!(value(u16::MAX), Err(Unknown::AllBitsSet));
        assert_eq!(value(0x1FF0), Err(Unknown::OutOfRange), "-1 degree");
        assert_eq!(value(0x07D4), Err(Unknown::OutOfRange), "125.25 degrees");
    }

    #[test]
    fn the_hub_must_be_what_we_think_and_ready() {
        assert_eq!(with(0, 0x52), Err(Unknown::Missing));
        assert_eq!(with(5, 0x01), Err(Unknown::Missing), "no sensor");
        assert_eq!(with(5, 0x07), Err(Unknown::OutOfRange));
        assert_eq!(with(5, 0xFF), Err(Unknown::AllBitsSet));
        assert_eq!(with(11, 1), Err(Unknown::NotValid), "another page");
        assert_eq!(with(11, 8), Err(Unknown::NotValid), "another address mode");
        assert_eq!(with(26, 1), Err(Unknown::NotValid), "switched off");
        assert_eq!(read(&mut Fake(Vec::new()), 0x51, Duration::ZERO).value, Err(Unknown::ReadFailed));
    }

    #[test]
    fn other_addresses_are_never_read() {
        // The fake panics on a read outside the hub addresses.
        for address in [0x00, 0x4F, 0x58] {
            assert_eq!(read(&mut hub(0x0280), address, Duration::ZERO).value, Err(Unknown::Missing));
        }
    }

    proptest! {
        #[test]
        fn any_bytes_are_sensible_or_unknown(
            raw in prop::collection::vec(prop::option::of(any::<u8>()), 7),
            real in any::<bool>(),
        ) {
            let mut fake = hub(0x0280);
            for (i, byte) in raw.into_iter().enumerate() {
                // With `real`, keep the type right, so that the later checks are reached.
                if real && i < 2 {
                    continue;
                }
                let register = fake.0[i].0;
                fake.0[i] = (if byte.is_some() { register } else { 0xFF }, byte.unwrap_or(0));
            }
            match read(&mut fake, 0x50, Duration::ZERO).value {
                Ok(Value::Celsius(c)) => prop_assert!(c > 0.0 && c <= HOTTEST),
                Ok(other) => prop_assert!(false, "{other:?}"),
                Err(_) => {}
            }
        }
    }
}
