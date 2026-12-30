use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use serde_json::{Map, Value};

use crate::ReplyError;

/// Outputs of one kind we keep from one device. Our own limit: the docs name none.
pub const MAX_OUTPUTS: usize = 16;
/// Error words we look at for one output.
const MAX_FAULTS: usize = 16;

/// The number of a switch the device listed. Only a [`Status`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SwitchId(u8);

impl SwitchId {
    pub fn number(self) -> u8 {
        self.0
    }
}

/// The number of a light the device listed. Only a [`Status`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LightId(u8);

impl LightId {
    pub fn number(self) -> u8 {
        self.0
    }
}

/// A switch or a light, for what works on both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Output {
    Switch(SwitchId),
    Light(LightId),
}

impl From<SwitchId> for Output {
    fn from(id: SwitchId) -> Self {
        Self::Switch(id)
    }
}

impl From<LightId> for Output {
    fn from(id: LightId) -> Self {
        Self::Light(id)
    }
}

/// Why an output may be off or refuse to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Fault {
    TooHot,
    TooMuchPower,
    VoltageTooHigh,
    VoltageTooLow,
    TooMuchCurrent,
    UnsupportedLoad,
    /// A word we don't know. The word itself isn't kept.
    Other,
}

/// What one output reported. `None` means unknown: missing, or a value that makes no sense. Never read it as off or 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    on: Option<bool>,
    watts: Option<f64>,
    volts: Option<f64>,
    amps: Option<f64>,
    total_wh: Option<f64>,
    celsius: Option<f64>,
    faults: Vec<Fault>,
}

impl Reading {
    fn from_json(status: &Value) -> Self {
        let number = |value: Option<&Value>, sensible: RangeInclusive<f64>| {
            value.and_then(Value::as_f64).filter(|n| sensible.contains(n))
        };
        let words = status.get("errors").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let faults: BTreeSet<Fault> = words.iter().take(MAX_FAULTS).map(fault).collect();
        Self {
            on: status.get("output").and_then(Value::as_bool),
            // Wide ranges that only drop nonsense. Power may be negative when it flows back.
            watts: number(status.get("apower"), -100_000.0..=100_000.0),
            volts: number(status.get("voltage"), 0.0..=1_000.0),
            amps: number(status.get("current"), -1_000.0..=1_000.0),
            total_wh: number(status.get("aenergy").and_then(|e| e.get("total")), 0.0..=1e12),
            celsius: number(status.get("temperature").and_then(|t| t.get("tC")), -100.0..=250.0),
            faults: faults.into_iter().collect(),
        }
    }

    pub fn on(&self) -> Option<bool> {
        self.on
    }

    /// Power right now.
    pub fn watts(&self) -> Option<f64> {
        self.watts
    }

    pub fn volts(&self) -> Option<f64> {
        self.volts
    }

    pub fn amps(&self) -> Option<f64> {
        self.amps
    }

    /// Energy counted since the device's counter was last reset.
    pub fn total_wh(&self) -> Option<f64> {
        self.total_wh
    }

    /// The device's own temperature.
    pub fn celsius(&self) -> Option<f64> {
        self.celsius
    }

    pub fn faults(&self) -> &[Fault] {
        &self.faults
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Switch {
    id: SwitchId,
    reading: Reading,
}

impl Switch {
    pub fn id(&self) -> SwitchId {
        self.id
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    id: LightId,
    reading: Reading,
    brightness: Option<u8>,
}

impl Light {
    pub fn id(&self) -> LightId {
        self.id
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// In percent, 0 to 100, as the device says it.
    pub fn brightness(&self) -> Option<u8> {
        self.brightness
    }
}

/// The switches and lights of a device, lowest number first. Other parts, and the network details in the same answer,
/// are never kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    switches: Vec<Switch>,
    lights: Vec<Light>,
}

impl Status {
    pub(crate) fn from_json(result: &Value) -> Result<Self, ReplyError> {
        let parts = result.as_object().ok_or(ReplyError::NotShelly)?;
        let switches = outputs(parts, "switch:")
            .into_iter()
            .map(|(id, status)| Switch { id: SwitchId(id), reading: Reading::from_json(status) })
            .collect();
        let lights = outputs(parts, "light:")
            .into_iter()
            .map(|(id, status)| Light {
                id: LightId(id),
                reading: Reading::from_json(status),
                brightness: status.get("brightness").and_then(percent),
            })
            .collect();
        Ok(Self { switches, lights })
    }

    pub fn switches(&self) -> &[Switch] {
        &self.switches
    }

    pub fn lights(&self) -> &[Light] {
        &self.lights
    }
}

/// The parts named `kind` and a number, such as `switch:0`.
fn outputs<'a>(parts: &'a Map<String, Value>, kind: &str) -> Vec<(u8, &'a Value)> {
    let mut found: Vec<(u8, &Value)> = parts
        .iter()
        .filter_map(|(key, status)| {
            let digits = key.strip_prefix(kind)?;
            let id: u8 = digits.parse().ok()?;
            // Only the plain spelling, so that two keys can't mean the same output.
            (id.to_string() == digits && status.is_object()).then_some((id, status))
        })
        .collect();
    found.sort_by_key(|(id, _)| *id);
    found.truncate(MAX_OUTPUTS);
    found
}

fn percent(value: &Value) -> Option<u8> {
    let number = value.as_f64().filter(|n| (0.0..=100.0).contains(n))?;
    Some(number.round() as u8)
}

fn fault(word: &Value) -> Fault {
    match word.as_str() {
        Some("overtemp") => Fault::TooHot,
        Some("overpower") => Fault::TooMuchPower,
        Some("overvoltage") => Fault::VoltageTooHigh,
        Some("undervoltage") => Fault::VoltageTooLow,
        Some("overcurrent") => Fault::TooMuchCurrent,
        Some("unsupported_load") => Fault::UnsupportedLoad,
        _ => Fault::Other,
    }
}
