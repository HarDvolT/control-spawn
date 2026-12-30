//! `light@1`: on, brightness, colour and white tone.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadLight {
    #[error("a colour looks like #RRGGBB")]
    Color,
    #[error("brightness goes from 1 to 100. Use on: false for off")]
    Brightness,
    #[error("white tone goes from 1000 to 12000 kelvin")]
    Kelvin,
    #[error("a lamp shows a colour or a white tone, not both")]
    ColorAndKelvin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl FromStr for Rgb {
    type Err = BadLight;
    fn from_str(text: &str) -> Result<Self, BadLight> {
        let hex =
            text.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit())).ok_or(BadLight::Color)?;
        let packed = u32::from_str_radix(hex, 16).map_err(|_| BadLight::Color)?;
        let [_, r, g, b] = packed.to_be_bytes();
        Ok(Self { r, g, b })
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl TryFrom<String> for Rgb {
    type Error = BadLight;
    fn try_from(text: String) -> Result<Self, BadLight> {
        text.parse()
    }
}

impl From<Rgb> for String {
    fn from(color: Rgb) -> Self {
        color.to_string()
    }
}

/// Percent, 1 to 100. Zero isn't a brightness: a lamp at zero is a lamp that is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Brightness(u8);

impl Brightness {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Brightness {
    type Error = BadLight;
    fn try_from(percent: u8) -> Result<Self, BadLight> {
        if (1..=100).contains(&percent) { Ok(Self(percent)) } else { Err(BadLight::Brightness) }
    }
}

impl From<Brightness> for u8 {
    fn from(b: Brightness) -> Self {
        b.0
    }
}

/// The widest range any lamp we know of claims. Each lamp clamps to its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Kelvin(u16);

impl Kelvin {
    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for Kelvin {
    type Error = BadLight;
    fn try_from(kelvin: u16) -> Result<Self, BadLight> {
        if (1000..=12000).contains(&kelvin) { Ok(Self(kelvin)) } else { Err(BadLight::Kelvin) }
    }
}

impl From<Kelvin> for u16 {
    fn from(k: Kelvin) -> Self {
        k.0
    }
}

/// What a lamp says about itself. Unknown is absent, never a made-up value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<Brightness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kelvin: Option<Kelvin>,
}

/// The arguments of `set`. Absent means "leave it as it is".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "LightState", into = "LightState")]
pub struct LightSet(LightState);

impl LightSet {
    pub fn new(state: LightState) -> Result<Self, BadLight> {
        if state.color.is_some() && state.kelvin.is_some() { Err(BadLight::ColorAndKelvin) } else { Ok(Self(state)) }
    }
    pub fn get(&self) -> &LightState {
        &self.0
    }
}

impl TryFrom<LightState> for LightSet {
    type Error = BadLight;
    fn try_from(state: LightState) -> Result<Self, BadLight> {
        Self::new(state)
    }
}

impl From<LightSet> for LightState {
    fn from(set: LightSet) -> Self {
        set.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_and_write_like_the_csharp_app() {
        let ember: Rgb = "#FF4D1A".parse().unwrap();
        assert_eq!(ember, Rgb { r: 0xFF, g: 0x4D, b: 0x1A });
        assert_eq!("#ff4d1a".parse::<Rgb>().unwrap().to_string(), "#FF4D1A");
        for bad in ["", "FF4D1A", "#FF4D1", "#FF4D1AFF", "#GG0000", "#+F4D1A", "#ÿÿÿ"] {
            assert_eq!(bad.parse::<Rgb>(), Err(BadLight::Color), "{bad}");
        }
    }

    #[test]
    fn a_state_keeps_unknown_apart_from_off() {
        let state: LightState = serde_json::from_str(r#"{"brightness":40}"#).unwrap();
        assert_eq!((state.on, state.brightness.map(Brightness::get)), (None, Some(40)));
        assert_eq!(serde_json::to_string(&state).unwrap(), r#"{"brightness":40}"#);
    }

    #[test]
    fn refuses_values_no_lamp_can_show() {
        for bad in [
            r#"{"brightness":0}"#,
            r#"{"brightness":101}"#,
            r#"{"brightness":-1}"#,
            r#"{"kelvin":200}"#,
            r##"{"color":"red"}"##,
            r#"{"bright":40}"#,
        ] {
            assert!(serde_json::from_str::<LightState>(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<LightSet>(r##"{"color":"#FFFFFF","kelvin":4000}"##).is_err());
        assert!(serde_json::from_str::<LightSet>(r#"{"kelvin":4000}"#).is_ok());
    }
}
