//! `battery@1`, `pointer@1` and `network@1`: what a mouse or a router says about itself. Only readings so far.

use serde::{Deserialize, Serialize};
use thiserror::Error;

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
}
