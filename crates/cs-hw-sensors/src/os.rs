//! What Windows says about disks, memory and network adapters (docs/rust/fans.md section 2). The caller makes the calls
//! and hands the numbers in. The limits here are our own.

use std::time::Duration;

use crate::{ReadFailed, Reading, Sensor, Unknown, Value};

/// Hotter than this is taken for a bad answer.
const HOTTEST_DISK: i16 = 125;
/// Counts further apart than this may span a sleep, so they give no rate.
const LONGEST_GAP: Duration = Duration::from_secs(10);
/// 200 Gbit/s. No adapter in this PC comes near it.
const FASTEST_BYTES_PER_SECOND: f64 = 25e9;

/// `STORAGE_TEMPERATURE_INFO.Temperature`, signed degrees Celsius, asked with `StorageDeviceTemperatureProperty`
/// (<https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_temperature_info>).
/// When the whole query fails, pass the error for sensor 0.
pub fn disk_temperature(disk: u8, index: u16, raw: Result<i16, ReadFailed>, at: Duration) -> Reading {
    let value = match raw {
        Err(ReadFailed) => Err(Unknown::ReadFailed),
        // Every bit of a signed number set.
        Ok(-1) => Err(Unknown::AllBitsSet),
        Ok(0) => Err(Unknown::AllZero),
        Ok(celsius) if (1..=HOTTEST_DISK).contains(&celsius) => Ok(Value::Celsius(f64::from(celsius))),
        Ok(_) => Err(Unknown::OutOfRange),
    };
    Reading { sensor: Sensor::DiskTemperature { disk, index }, value, at }
}

/// `ullTotalPhys` and `ullAvailPhys` of `MEMORYSTATUSEX`, in bytes
/// (<https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/ns-sysinfoapi-memorystatusex>).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    pub total: u64,
    pub available: u64,
}

/// Total, available, used and load. They come from one call, so one bad number spoils all four.
pub fn memory(raw: Result<MemoryStatus, ReadFailed>, at: Duration) -> [Reading; 4] {
    let good = raw.map_err(|_| Unknown::ReadFailed).and_then(|m| match m {
        MemoryStatus { total: u64::MAX, .. } | MemoryStatus { available: u64::MAX, .. } => Err(Unknown::AllBitsSet),
        // A running Windows always has some memory, and some of it free.
        MemoryStatus { total: 0, .. } | MemoryStatus { available: 0, .. } => Err(Unknown::AllZero),
        MemoryStatus { total, available } if available > total => Err(Unknown::OutOfRange),
        good => Ok(good),
    });
    let reading = |sensor, value| Reading { sensor, value, at };
    [
        reading(Sensor::MemoryTotal, good.map(|m| Value::Bytes(m.total))),
        reading(Sensor::MemoryAvailable, good.map(|m| Value::Bytes(m.available))),
        reading(Sensor::MemoryUsed, good.map(|m| Value::Bytes(m.total - m.available))),
        reading(Sensor::MemoryLoad, good.map(|m| Value::Percent((m.total - m.available) as f64 / m.total as f64 * 100.0))),
    ]
}

/// `InOctets` and `OutOctets` of `MIB_IF_ROW2`: bytes counted so far
/// (<https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-mib_if_row2>).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Octets {
    pub received: u64,
    pub sent: u64,
}

/// One network adapter. It keeps the last counts, only to take the difference. A failed read forgets them.
#[derive(Debug)]
pub struct Adapter {
    luid: u64,
    last: Option<(Duration, Octets)>,
}

impl Adapter {
    pub fn new(luid: u64) -> Self {
        Self { luid, last: None }
    }

    /// Bytes per second received and sent since the call before.
    pub fn sample(&mut self, raw: Result<Octets, ReadFailed>, at: Duration) -> [Reading; 2] {
        let before = self.last.take();
        self.last = raw.ok().map(|now| (at, now));
        let gap = before.and_then(|(then, _)| at.checked_sub(then)).filter(|gap| !gap.is_zero() && *gap <= LONGEST_GAP);
        let value = |count: fn(Octets) -> u64| match raw {
            Err(ReadFailed) => Err(Unknown::ReadFailed),
            Ok(now) => rate(before.map(|(_, then)| count(then)), count(now), gap),
        };
        [
            Reading { sensor: Sensor::NetworkReceived(self.luid), value: value(|o| o.received), at },
            Reading { sensor: Sensor::NetworkSent(self.luid), value: value(|o| o.sent), at },
        ]
    }
}

/// An idle adapter is a real 0 B/s, and so is one that has never counted a byte.
fn rate(before: Option<u64>, now: u64, gap: Option<Duration>) -> Result<Value, Unknown> {
    if now == u64::MAX {
        return Err(Unknown::AllBitsSet);
    }
    let (Some(before), Some(gap)) = (before.filter(|&b| b != u64::MAX), gap) else {
        return Err(Unknown::NoInterval);
    };
    let bytes = now.checked_sub(before).ok_or(Unknown::CounterReset)?;
    let per_second = bytes as f64 / gap.as_secs_f64();
    if per_second <= FASTEST_BYTES_PER_SECOND { Ok(Value::BytesPerSecond(per_second)) } else { Err(Unknown::OutOfRange) }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const GIB: u64 = 1 << 30;

    fn disk(raw: Result<i16, ReadFailed>) -> Result<Value, Unknown> {
        disk_temperature(0, 0, raw, Duration::ZERO).value
    }

    fn sample(adapter: &mut Adapter, counts: Option<(u64, u64)>, seconds: u64) -> [Result<Value, Unknown>; 2] {
        let raw = counts.map(|(received, sent)| Octets { received, sent }).ok_or(ReadFailed);
        adapter.sample(raw, Duration::from_secs(seconds)).map(|r| r.value)
    }

    fn speeds(received: f64, sent: f64) -> [Result<Value, Unknown>; 2] {
        [Ok(Value::BytesPerSecond(received)), Ok(Value::BytesPerSecond(sent))]
    }

    #[test]
    fn disk_temperatures() {
        assert_eq!(disk(Ok(41)), Ok(Value::Celsius(41.0)));
        assert_eq!(disk(Err(ReadFailed)), Err(Unknown::ReadFailed));
        assert_eq!(disk(Ok(-1)), Err(Unknown::AllBitsSet));
        assert_eq!(disk(Ok(0)), Err(Unknown::AllZero));
        assert_eq!(disk(Ok(-40)), Err(Unknown::OutOfRange));
        assert_eq!(disk(Ok(126)), Err(Unknown::OutOfRange));
    }

    #[test]
    fn memory_used_and_load() {
        let readings = memory(Ok(MemoryStatus { total: 32 * GIB, available: 24 * GIB }), Duration::ZERO);
        let values = readings.map(|r| r.value);
        assert_eq!(values, [Value::Bytes(32 * GIB), Value::Bytes(24 * GIB), Value::Bytes(8 * GIB), Value::Percent(25.0)].map(Ok));
    }

    #[test]
    fn impossible_memory_is_unknown() {
        let cases = [
            (Err(ReadFailed), Unknown::ReadFailed),
            (Ok(MemoryStatus { total: 0, available: 0 }), Unknown::AllZero),
            (Ok(MemoryStatus { total: GIB, available: 0 }), Unknown::AllZero),
            (Ok(MemoryStatus { total: u64::MAX, available: GIB }), Unknown::AllBitsSet),
            (Ok(MemoryStatus { total: GIB, available: u64::MAX }), Unknown::AllBitsSet),
            (Ok(MemoryStatus { total: GIB, available: 2 * GIB }), Unknown::OutOfRange),
        ];
        for (raw, why) in cases {
            assert!(memory(raw, Duration::ZERO).iter().all(|r| r.value == Err(why)), "{raw:?}");
        }
    }

    #[test]
    fn network_rates_need_two_counts() {
        let mut adapter = Adapter::new(5);
        assert_eq!(sample(&mut adapter, Some((1_000, 0)), 1), [Err(Unknown::NoInterval); 2]);
        // 4,000 bytes in 2 seconds, and nothing sent.
        assert_eq!(sample(&mut adapter, Some((5_000, 0)), 3), speeds(2_000.0, 0.0));
    }

    #[test]
    fn a_failed_read_leaves_no_old_count() {
        let mut adapter = Adapter::new(5);
        let _ = sample(&mut adapter, Some((1_000, 1_000)), 1);
        assert_eq!(sample(&mut adapter, None, 2), [Err(Unknown::ReadFailed); 2]);
        assert_eq!(sample(&mut adapter, Some((3_000, 3_000)), 3), [Err(Unknown::NoInterval); 2]);
        assert_eq!(sample(&mut adapter, Some((4_000, 3_000)), 4), speeds(1_000.0, 0.0));
    }

    #[test]
    fn counters_that_make_no_sense() {
        let mut adapter = Adapter::new(5);
        let _ = sample(&mut adapter, Some((1_000, 1_000)), 1);
        let reset = sample(&mut adapter, Some((10, u64::MAX)), 2);
        assert_eq!(reset, [Err(Unknown::CounterReset), Err(Unknown::AllBitsSet)]);
        assert_eq!(sample(&mut adapter, Some((10, 20)), 3)[1], Err(Unknown::NoInterval), "nothing to compare with");
        assert_eq!(sample(&mut adapter, Some((10, 20)), 3), [Err(Unknown::NoInterval); 2], "no time passed");
        assert_eq!(sample(&mut adapter, Some((10, 20)), 2), [Err(Unknown::NoInterval); 2], "time went back");
        assert_eq!(sample(&mut adapter, Some((10, 20)), 13), [Err(Unknown::NoInterval); 2], "too long ago");
        assert_eq!(sample(&mut adapter, Some((10 + 26_000_000_000, 20)), 14)[0], Err(Unknown::OutOfRange));
    }

    proptest! {
        #[test]
        fn any_disk_answer_is_sensible_or_unknown(raw in any::<i16>()) {
            if let Ok(value) = disk(Ok(raw)) {
                prop_assert!(matches!(value, Value::Celsius(c) if c > 0.0 && c <= 125.0));
            }
        }

        #[test]
        fn any_memory_answer_is_sensible_or_unknown(total in any::<u64>(), available in any::<u64>()) {
            for reading in memory(Ok(MemoryStatus { total, available }), Duration::ZERO) {
                match reading.value {
                    Ok(Value::Percent(p)) => prop_assert!((0.0..=100.0).contains(&p)),
                    Ok(Value::Bytes(b)) => prop_assert!(b <= total),
                    Ok(other) => prop_assert!(false, "{other:?}"),
                    Err(_) => {}
                }
            }
        }

        #[test]
        fn any_counts_and_times_are_sensible_or_unknown(
            rounds in prop::collection::vec((prop::option::of(any::<(u64, u64)>()), any::<u64>()), 1..8),
        ) {
            let mut adapter = Adapter::new(5);
            for (counts, millis) in rounds {
                let raw = counts.map(|(received, sent)| Octets { received, sent }).ok_or(ReadFailed);
                for reading in adapter.sample(raw, Duration::from_millis(millis)) {
                    if let Ok(value) = reading.value {
                        let sensible = |v: f64| (0.0..=FASTEST_BYTES_PER_SECOND).contains(&v);
                        prop_assert!(matches!(value, Value::BytesPerSecond(v) if sensible(v)));
                    }
                }
            }
        }
    }
}
