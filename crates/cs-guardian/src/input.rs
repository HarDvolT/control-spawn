//! What comes in each second, and how it becomes what `cs-fan-logic` reads.

use std::time::Duration;

use cs_fan_logic::{ChipSpeeds, Reading, SensorId, SensorKind, Tachometer, TempReading};
use cs_hw_nct67xx::{BootIdentity, UnixMillis};
use cs_hw_sensors::{Header, Sensor, Value, fan::duty_percent};

use crate::GuardNews;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuKind {
    Core,
    Hotspot,
    MemoryJunction,
    Other,
}

/// One temperature from the GPU child.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuTemp {
    /// The same number for the same sensor, every time.
    pub id: u8,
    pub kind: GpuKind,
    pub celsius: Option<f64>,
    /// When its read started.
    pub at: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    /// Since any fixed start, on a clock that runs on through sleep.
    pub now: Duration,
    /// The time of day, to judge the shared files.
    pub wall: UnixMillis,
    pub boot: BootIdentity,
    /// The motherboard's name as the firmware gives it.
    pub board: &'a str,
    /// The processor, fan chip and board readings, on the clock of `now`.
    pub readings: &'a [cs_hw_sensors::Reading],
    pub gpu: &'a [GpuTemp],
    pub guard: GuardNews,
}

/// Processor sensors are 0 and 1, board slots from 10, the GPU child's from 100.
pub(crate) fn temps(input: &Input) -> Vec<TempReading> {
    let now = input.now;
    let celsius = |r: &cs_hw_sensors::Reading| {
        let value = match r.value {
            Ok(Value::Celsius(c)) => Some(c),
            _ => None,
        };
        Reading::aged(value, r.at, now)
    };
    let mut temps: Vec<TempReading> = [Sensor::CpuTctl, Sensor::CpuCcd1]
        .into_iter()
        .zip(0..)
        .map(|(sensor, id)| {
            // Never left out: with no CPU in the list the beat stops and the BIOS takes the fans. A sensor the reader
            // didn't give is a failed read, which is full speed.
            let value = input.readings.iter().find(|r| r.sensor == sensor).map_or(Reading::Failed, celsius);
            TempReading { id: SensorId(id), kind: SensorKind::Cpu, value }
        })
        .collect();
    temps.extend(input.readings.iter().filter_map(|r| match r.sensor {
        Sensor::BoardTemperature { slot, .. } => {
            Some(TempReading { id: SensorId(10 + u16::from(slot)), kind: SensorKind::Board, value: celsius(r) })
        }
        _ => None,
    }));
    temps.extend(input.gpu.iter().map(|g| {
        let kind = match g.kind {
            GpuKind::Core => SensorKind::GpuCore,
            GpuKind::Hotspot => SensorKind::GpuHotspot,
            GpuKind::MemoryJunction => SensorKind::GpuMemoryJunction,
            GpuKind::Other => SensorKind::GpuOther,
        };
        TempReading { id: SensorId(100 + u16::from(g.id)), kind, value: Reading::aged(g.celsius, g.at, now) }
    }));
    temps
}

fn find(input: &Input, sensor: Sensor) -> Option<(Value, Duration)> {
    input.readings.iter().find(|r| r.sensor == sensor).and_then(|r| r.value.ok().map(|v| (v, r.at)))
}

fn rpm_of(input: &Input, header: Header) -> Reading<f64> {
    match find(input, Sensor::FanSpeed(header)) {
        Some((Value::Rpm(rpm), at)) => Reading::aged(Some(rpm), at, input.now),
        Some((Value::StillOrTooSlow, at)) => Reading::aged(Some(0.0), at, input.now),
        _ => Reading::Failed,
    }
}

/// Headers 1 to 6, for the fan test.
pub(crate) fn rpm(input: &Input) -> [Reading<f64>; 6] {
    std::array::from_fn(|i| rpm_of(input, Header::ALL[i]))
}

/// For the stall warnings. None: no speed could be read, which says nothing about the fans.
pub(crate) fn speeds(input: &Input) -> Option<ChipSpeeds> {
    let rpm = Header::ALL.map(|header| rpm_of(input, header).fresh());
    let tachometer = |i: usize| {
        let duty = match find(input, Sensor::FanDuty(Header::ALL[i])) {
            Some((Value::Duty(duty), at)) => Reading::aged(Some(duty_percent(duty)), at, input.now).fresh(),
            _ => None,
        };
        Tachometer { rpm: rpm[i], duty }
    };
    rpm.iter().any(Option::is_some).then(|| ChipSpeeds { fans: std::array::from_fn(tachometer), pump_rpm: rpm[6] })
}
