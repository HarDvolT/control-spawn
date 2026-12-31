//! Raw values from the owner's PC become readings. The plan is docs/rust/fans.md, section 2.
//!
//! Nothing here calls a driver, does I/O or reads a clock, and nothing can write to hardware. The caller reads through
//! [`FanChip`], [`Smn`] and [`Spd`], or hands in what Windows said, and passes the time in.
//!
//! - **Every raw value is untrusted.** A failed read, a stuck bus, an impossible value and a missing sensor are all
//!   [`Unknown`]. They are never 0 and never an earlier value.
//! - **A still fan and an unreadable fan differ:** `Ok(Value::StillOrTooSlow)` against `Err`. The chip can't tell a still
//!   fan from a very slow one, so neither can this crate.
//!
//! Sources, named again beside each number:
//! - LHM: LibreHardwareMonitor v0.9.6 (MPL-2.0), `LibreHardwareMonitorLib/Hardware/`, what the C# app uses.
//! - Linux (GPL, facts only): `drivers/hwmon/nct6775-core.c` and `nct6775-platform.c` at v6.17, `k10temp.c` and
//!   `spd5118.c` from the master branch as read on 2026-12-30.
//!
//! Not decoded:
//! - The fan chip's seventh temperature slot (0x4A0): LHM and Linux disagree about its half degree.
//! - CPU load, clocks and power, and board voltages.
//! - Graphics card sensors, which come from AMD's library in another process.

pub mod board;
pub mod cpu;
pub mod dimm;
pub mod fan;
pub mod os;

use std::time::Duration;

pub use board::Source;
pub use fan::Header;

/// A read that didn't work: the driver refused, the bus lock was busy, or the call failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadFailed;

/// Reads the fan chip, a Nuvoton NCT6701D (docs/HARDWARE.md). It can only read.
///
/// **A read needs a write first, and that write is the implementer's job.** The high byte of `register` is the bank and
/// the low byte is the register in it. The implementer must take the ISA bus lock `Global\Access_ISABUS.HTP.Method`
/// (fans.md section 3), select the bank, read, and let go of the lock, so that no other program changes the bank in
/// between. If the lock or the bank select fails, the answer is [`ReadFailed`], never a byte from whatever bank was
/// selected before: this crate can't tell that apart from a good one.
pub trait FanChip {
    fn read(&mut self, register: u16) -> Result<u8, ReadFailed>;
}

/// Reads the processor's SMN space, through PawnIO's `AMDFamily17` module (fans.md section 2). It can only read.
///
/// The implementer takes the bus lock `Global\Access_PCI` (fans.md section 3) around the read. Whatever the module has to
/// set up to reach an address stays inside the module.
pub trait Smn {
    fn read(&mut self, address: u32) -> Result<u32, ReadFailed>;
}

/// Reads a memory module's SPD5118 hub over SMBus. It can only read.
///
/// The implementer takes the bus lock `Global\Access_SMBUS.HTP.Method` (fans.md section 3) and runs one SMBus read, which
/// includes sending the register number. `device` is the 7-bit SMBus address.
///
/// The hub has a page setting, and this crate only believes page 0. Changing the page is a write that this crate never
/// asks for: a module on another page is unknown.
pub trait Spd {
    fn byte(&mut self, device: u8, register: u8) -> Result<u8, ReadFailed>;
    /// One SMBus word read: `register` in the low byte, the next one in the high byte. It must be one transaction, or a
    /// changing temperature could be put together from two different values.
    fn word(&mut self, device: u8, register: u8) -> Result<u16, ReadFailed>;
}

/// Which sensor a reading is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sensor {
    /// The processor's control temperature, Tctl.
    CpuTctl,
    CpuCcd1,
    FanMode(Header),
    FanDuty(Header),
    FanSpeed(Header),
    /// One of the fan chip's temperature slots, 1 to 6. `source` is what the chip says the slot measures, if it says.
    BoardTemperature {
        slot: u8,
        source: Option<Source>,
    },
    /// `address` is the module's SMBus address.
    MemoryTemperature {
        address: u8,
    },
    /// `disk` is the caller's number for the drive, `index` the drive's own number for the sensor.
    DiskTemperature {
        disk: u8,
        index: u16,
    },
    MemoryTotal,
    MemoryAvailable,
    MemoryUsed,
    MemoryLoad,
    /// The number is the adapter's `InterfaceLuid`.
    NetworkReceived(u64),
    NetworkSent(u64),
}

/// A value with its unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Celsius(f64),
    Rpm(f64),
    /// The fan chip counted no turn: the fan stands still, or turns too slowly to count (below about 165 rpm).
    StillOrTooSlow,
    /// The chip's mode byte as it is. 0 is manual (fans.md section 3, rule 5).
    Mode(u8),
    /// The duty byte the header gets, as [`fan`] finds it. [`fan::duty_percent`] turns it into percent.
    Duty(u8),
    Bytes(u64),
    Percent(f64),
    BytesPerSecond(f64),
}

/// Why there is no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    ReadFailed,
    /// Every bit set: a stuck or absent device.
    AllBitsSet,
    /// Every bit clear, where that can't be a real value.
    AllZero,
    OutOfRange,
    /// Nobody asked, or the sensor isn't there.
    Missing,
    /// The sensor is there and says, or shows, that its value doesn't count now.
    NotValid,
    /// The two sources would read these bits differently.
    SourcesDisagree,
    /// A rate needs two counts a sensible time apart.
    NoInterval,
    /// A counter went backwards.
    CounterReset,
}

impl From<ReadFailed> for Unknown {
    fn from(_: ReadFailed) -> Self {
        Unknown::ReadFailed
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub sensor: Sensor,
    pub value: Result<Value, Unknown>,
    /// When the read **started**, on the caller's clock, so a slow round can't pass for a fresh one.
    pub at: Duration,
}

impl Reading {
    pub fn is_valid(&self) -> bool {
        self.value.is_ok()
    }
}

/// The value of one sensor. A sensor that isn't in the list is unknown, not a shorter list.
pub fn value_of(readings: &[Reading], sensor: Sensor) -> Result<Value, Unknown> {
    readings.iter().find(|r| r.sensor == sensor).map_or(Err(Unknown::Missing), |r| r.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sensor_that_is_not_there_is_unknown() {
        let total = Reading { sensor: Sensor::MemoryTotal, value: Ok(Value::Bytes(1)), at: Duration::ZERO };
        assert_eq!(value_of(&[total], Sensor::MemoryTotal), Ok(Value::Bytes(1)));
        assert_eq!(value_of(&[total], Sensor::CpuTctl), Err(Unknown::Missing));
        assert_eq!(value_of(&[], Sensor::MemoryTotal), Err(Unknown::Missing));
    }
}
