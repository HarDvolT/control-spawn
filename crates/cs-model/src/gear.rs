//! `battery@1`, `pointer@1`, `network@1`, `appliance@1` and `switch@1`: what a mouse, a router, a fryer or a plug says
//! about itself. Only readings: the one command, `switch.off`, has nothing to carry but the device.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::text::without_marks;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadGear {
    #[error("a battery goes from 0 to 100")]
    Percent,
    #[error("a mouse speed goes from 1 to 100000 DPI")]
    Dpi,
    #[error("a mouse reports 1 to 32000 times a second")]
    Rate,
    #[error("the kind of network is 1 to 40 characters on one line")]
    Name,
    #[error("a signal goes from 0 to 100, and its bars from 0 to 5")]
    Signal,
    #[error("a kitchen thing goes up to 400 degrees and runs for two days at most")]
    Cooking,
    #[error("a plug draws up to 100000 watts and is -50 to 200 degrees warm")]
    Plug,
}

/// Unknown is absent, never 0: a made-up empty battery would send people looking for a cable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBattery")]
pub struct Battery {
    #[serde(skip_serializing_if = "Option::is_none")]
    percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charging: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBattery {
    #[serde(default)]
    percent: Option<u8>,
    #[serde(default)]
    charging: Option<bool>,
}

impl Battery {
    pub fn new(percent: Option<u8>, charging: Option<bool>) -> Result<Self, BadGear> {
        if percent.is_some_and(|p| p > 100) { Err(BadGear::Percent) } else { Ok(Self { percent, charging }) }
    }
    pub fn percent(&self) -> Option<u8> {
        self.percent
    }
}

impl TryFrom<RawBattery> for Battery {
    type Error = BadGear;
    fn try_from(raw: RawBattery) -> Result<Self, BadGear> {
        Self::new(raw.percent, raw.charging)
    }
}

/// How a mouse is set. `dpi` is how far the arrow goes, `rate_hz` how often the mouse says where it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawPointer", rename_all = "camelCase")]
pub struct Pointer {
    #[serde(skip_serializing_if = "Option::is_none")]
    dpi: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rate_hz: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawPointer {
    #[serde(default)]
    dpi: Option<u32>,
    #[serde(default)]
    rate_hz: Option<u32>,
}

impl Pointer {
    pub fn new(dpi: Option<u32>, rate_hz: Option<u32>) -> Result<Self, BadGear> {
        if dpi.is_some_and(|d| !(1..=100_000).contains(&d)) {
            return Err(BadGear::Dpi);
        }
        if rate_hz.is_some_and(|r| !(1..=32_000).contains(&r)) {
            return Err(BadGear::Rate);
        }
        Ok(Self { dpi, rate_hz })
    }
    pub fn dpi(&self) -> Option<u32> {
        self.dpi
    }
    pub fn rate_hz(&self) -> Option<u32> {
        self.rate_hz
    }
}

impl TryFrom<RawPointer> for Pointer {
    type Error = BadGear;
    fn try_from(raw: RawPointer) -> Result<Self, BadGear> {
        Self::new(raw.dpi, raw.rate_hz)
    }
}

/// How a router is connected to the internet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawNetwork")]
pub struct Network {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bars: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub devices: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNetwork {
    #[serde(default)]
    connected: Option<bool>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    score: Option<u8>,
    #[serde(default)]
    bars: Option<u8>,
    #[serde(default)]
    devices: Option<u16>,
}

impl Network {
    pub fn new(connected: Option<bool>, name: Option<String>, score: Option<u8>, bars: Option<u8>) -> Result<Self, BadGear> {
        let name = name.map(without_marks);
        let fits = |n: &String| (1..=40).contains(&n.chars().count()) && !n.chars().any(char::is_control);
        if !name.as_ref().is_none_or(fits) {
            return Err(BadGear::Name);
        }
        if score.is_some_and(|s| s > 100) || bars.is_some_and(|b| b > 5) {
            return Err(BadGear::Signal);
        }
        Ok(Self { connected, name, score, bars, devices: None })
    }
    /// Such as "5G NSA, n78".
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn score(&self) -> Option<u8> {
        self.score
    }
    pub fn bars(&self) -> Option<u8> {
        self.bars
    }
}

impl TryFrom<RawNetwork> for Network {
    type Error = BadGear;
    fn try_from(raw: RawNetwork) -> Result<Self, BadGear> {
        Ok(Self { devices: raw.devices, ..Self::new(raw.connected, raw.name, raw.score, raw.bars)? })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Idle,
    /// Starts by itself later.
    Scheduled,
    Preheating,
    Cooking,
    Paused,
    Done,
    /// It says that something is wrong with it.
    Fault,
    #[default]
    Unknown,
}

/// What a fryer or an oven does. Nothing here starts one: a thing that heats needs a person's own yes, and that comes
/// with its own message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawAppliance", rename_all = "camelCase")]
pub struct Appliance {
    pub phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    set_to_celsius: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    minutes_left: Option<u16>,
    /// It waits for somebody to turn the food.
    pub turn_food: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawAppliance {
    phase: Phase,
    #[serde(default)]
    set_to_celsius: Option<u16>,
    #[serde(default)]
    minutes_left: Option<u16>,
    #[serde(default)]
    turn_food: bool,
}

impl Appliance {
    pub fn new(phase: Phase, set_to_celsius: Option<u16>, minutes_left: Option<u16>) -> Result<Self, BadGear> {
        if set_to_celsius.is_some_and(|heat| heat > 400) || minutes_left.is_some_and(|left| left > 2 * 24 * 60) {
            return Err(BadGear::Cooking);
        }
        Ok(Self { phase, set_to_celsius, minutes_left, turn_food: false })
    }
    /// What it was set to. That isn't how hot it is now.
    pub fn set_to_celsius(self) -> Option<u16> {
        self.set_to_celsius
    }
    pub fn minutes_left(self) -> Option<u16> {
        self.minutes_left
    }
}

impl TryFrom<RawAppliance> for Appliance {
    type Error = BadGear;
    fn try_from(raw: RawAppliance) -> Result<Self, BadGear> {
        Ok(Self { turn_food: raw.turn_food, ..Self::new(raw.phase, raw.set_to_celsius, raw.minutes_left)? })
    }
}

/// What a plug says. There is no type for what it should be: nothing turns one on, and off is a single press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawSwitch")]
pub struct Switch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    watts: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    celsius: Option<i16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSwitch {
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    watts: Option<u32>,
    #[serde(default)]
    celsius: Option<i16>,
}

impl Switch {
    pub fn new(on: Option<bool>, watts: Option<u32>, celsius: Option<i16>) -> Result<Self, BadGear> {
        if watts.is_some_and(|w| w > 100_000) || celsius.is_some_and(|c| !(-50..=200).contains(&c)) {
            return Err(BadGear::Plug);
        }
        Ok(Self { on, watts, celsius })
    }
    /// What it draws now.
    pub fn watts(self) -> Option<u32> {
        self.watts
    }
    /// How hot the plug itself is.
    pub fn celsius(self) -> Option<i16> {
        self.celsius
    }
}

impl TryFrom<RawSwitch> for Switch {
    type Error = BadGear;
    fn try_from(raw: RawSwitch) -> Result<Self, BadGear> {
        Self::new(raw.on, raw.watts, raw.celsius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_stays_unknown() {
        let battery: Battery = serde_json::from_str("{}").unwrap();
        assert_eq!((battery.percent(), battery.charging), (None, None));
        assert_eq!(serde_json::to_string(&battery).unwrap(), "{}");
        let pointer: Pointer = serde_json::from_str(r#"{"rateHz":2000}"#).unwrap();
        assert_eq!((pointer.dpi(), serde_json::to_string(&pointer).unwrap().as_str()), (None, r#"{"rateHz":2000}"#));
    }

    #[test]
    fn a_network_name_cannot_turn_the_text_around() {
        let named = |name: &str| serde_json::from_value::<Network>(serde_json::json!({ "name": name }));
        assert_eq!(named("5G \u{202e}NSA\u{2066}").unwrap().name(), Some("5G NSA"));
        assert!(named("\u{202e}").is_err(), "nothing is left of it");
        assert!(named("5G\nNSA").is_err());
    }
}
