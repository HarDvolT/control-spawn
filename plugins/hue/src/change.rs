//! A change to one lamp. On/off, brightness, colour and white tone: there is no field for anything else.

use serde_json::{Map, Value, json};

use crate::color::Xy;
use crate::facts;
use crate::lamp::{Lamp, LampId, Light};

/// A checked change. Give it to [`Bridge::set`](crate::Bridge::set), which sends it when the bridge has time for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    pub(crate) lamp: LampId,
    on: Option<bool>,
    brightness: Option<u8>,
    tone: Option<Tone>,
}

/// One field, so a newer white takes the place of an older colour. A message can never hold both.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tone {
    Color(Xy),
    White(u16),
}

/// Why there is no message for this change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CantChange {
    #[error("there is nothing to change")]
    Nothing,
    #[error("this lamp can't be switched")]
    NoSwitch,
    #[error("this lamp can't be dimmed")]
    NoDimming,
    #[error("this lamp has no colours")]
    NoColor,
    #[error("this lamp has no white tones")]
    NoWhites,
    #[error("a lamp shows a colour or a white tone, not both at once")]
    ColorAndWhite,
    #[error("brightness goes from 1 to 100 percent")]
    Brightness,
    #[error("white tones go from 1000 to 12000 kelvin")]
    Kelvin,
    #[error("a lamp can't shine black: switch it off instead")]
    Black,
}

impl Lamp {
    /// Checks a change against what this lamp can do. A colour or white that the lamp can't quite make becomes the
    /// nearest one it can.
    pub fn change(&self, to: Light) -> Result<Change, CantChange> {
        let can = self.can();
        if to == Light::default() {
            return Err(CantChange::Nothing);
        }
        if to.on.is_some() && !can.on {
            return Err(CantChange::NoSwitch);
        }
        if let Some(percent) = to.brightness {
            if !can.dim {
                return Err(CantChange::NoDimming);
            }
            if !(1..=100).contains(&percent) {
                return Err(CantChange::Brightness);
            }
        }
        let tone = match (to.color, to.kelvin) {
            (Some(_), Some(_)) => return Err(CantChange::ColorAndWhite),
            (Some(_), None) if !can.color => return Err(CantChange::NoColor),
            (Some(rgb), None) => {
                let xy = Xy::from_rgb(rgb).ok_or(CantChange::Black)?;
                Some(Tone::Color(can.gamut.map_or(xy, |gamut| gamut.nearest(xy)).rounded()))
            }
            (None, Some(kelvin)) => {
                let (small, large) = can.white.ok_or(CantChange::NoWhites)?;
                if !(1000..=12000).contains(&kelvin) {
                    return Err(CantChange::Kelvin);
                }
                let mirek = (1_000_000.0 / f64::from(kelvin)).round() as u16;
                Some(Tone::White(mirek.clamp(small, large)))
            }
            (None, None) => None,
        };
        Ok(Change { lamp: self.id(), on: to.on, brightness: to.brightness, tone })
    }
}

impl Change {
    /// This change with a newer one on top.
    pub(crate) fn then(self, newer: Self) -> Self {
        Self {
            lamp: newer.lamp,
            on: newer.on.or(self.on),
            brightness: newer.brightness.or(self.brightness),
            tone: newer.tone.or(self.tone),
        }
    }

    pub(crate) fn path(&self) -> String {
        format!("{}/{}", facts::LIGHTS_PATH, self.lamp)
    }

    /// [14] on the README's check list: not checked against the documentation yet.
    pub(crate) fn body(&self) -> Vec<u8> {
        let mut body = Map::new();
        if let Some(on) = self.on {
            body.insert("on".into(), json!({ "on": on }));
        }
        if let Some(percent) = self.brightness {
            body.insert("dimming".into(), json!({ "brightness": percent }));
        }
        match self.tone {
            Some(Tone::Color(xy)) => body.insert("color".into(), json!({ "xy": { "x": xy.x, "y": xy.y } })),
            Some(Tone::White(mirek)) => body.insert("color_temperature".into(), json!({ "mirek": mirek })),
            None => None,
        };
        Value::Object(body).to_string().into_bytes()
    }
}
