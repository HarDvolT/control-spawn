//! What a light reports about itself, and what can be changed.

use std::time::Duration;

use crate::text::clean;
use crate::{Done, ReplyError, Request, Serial, Source, request};

/// The size of the label field, so also the most characters a label can have.
const LABEL: usize = 32;

/// What a light can do besides on, off and brightness. There is no table of product numbers here, so only the user
/// can say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ability {
    /// Nothing more. The safe choice.
    #[default]
    Unknown,
    /// The user said that this light has a white range.
    White,
    /// The user said that this light shows colours. It gets white too.
    Colour,
}

/// A colour without its brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colour {
    hue: u16,
    saturation: u16,
}

impl Colour {
    /// Hue in degrees, 0 to 359 (red is 0, green is 120), and saturation in percent.
    pub fn new(degrees: u16, saturation_percent: u8) -> Option<Self> {
        (degrees < 360 && saturation_percent <= 100).then(|| {
            // The docs: 65536 steps for the full circle.
            let hue = ((u32::from(degrees) * 65536 + 180) / 360) as u16;
            Self { hue, saturation: from_percent(saturation_percent) }
        })
    }
}

/// A white, warm (low) to cool (high).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kelvin(u16);

impl Kelvin {
    // Each product has its own range, and there is no table of them here. These limits are our own, narrow choice.
    pub const MIN: u16 = 2700;
    pub const MAX: u16 = 6500;

    pub fn new(kelvin: u16) -> Option<Self> {
        (Self::MIN..=Self::MAX).contains(&kelvin).then_some(Self(kelvin))
    }
}

/// 1 to 100 percent. There is no 0: off is [`set_power`](crate::set_power).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brightness(u8);

impl Brightness {
    pub fn from_percent(percent: u8) -> Option<Self> {
        (1..=100).contains(&percent).then_some(Self(percent))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tint {
    Colour(Colour),
    White(Kelvin),
}

/// What to change. What isn't named stays as the light reported it. Colour and white replace each other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    tint: Option<Tint>,
    brightness: Option<Brightness>,
}

impl Change {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn colour(mut self, colour: Colour) -> Self {
        self.tint = Some(Tint::Colour(colour));
        self
    }

    pub fn white(mut self, kelvin: Kelvin) -> Self {
        self.tint = Some(Tint::White(kelvin));
        self
    }

    pub fn brightness(mut self, brightness: Brightness) -> Self {
        self.brightness = Some(brightness);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChangeError {
    #[error("nothing to change")]
    Nothing,
    #[error("this light is not known to show colours")]
    NoColour,
    #[error("this light is not known to have a white range")]
    NoWhite,
}

/// A light's answer about itself. Only a light's answer makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightState {
    serial: Serial,
    hue: u16,
    saturation: u16,
    brightness: u16,
    kelvin: u16,
    power: u16,
    label: Option<String>,
}

impl LightState {
    pub(crate) fn read(serial: Serial, payload: &[u8]) -> Result<Self, ReplyError> {
        let payload: &[u8; 52] = payload.try_into().map_err(|_| ReplyError::Length)?;
        let number = |at: usize| u16::from_le_bytes([payload[at], payload[at + 1]]);
        // Text that ends at the first zero byte.
        let label = payload[12..12 + LABEL].split(|byte| *byte == 0).next().unwrap_or_default();
        Ok(Self {
            serial,
            hue: number(0),
            saturation: number(2),
            brightness: number(4),
            kelvin: number(6),
            power: number(10),
            label: clean(&String::from_utf8_lossy(label), LABEL),
        })
    }

    pub fn serial(&self) -> Serial {
        self.serial
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// `None` for a level other than the two the docs name.
    pub fn is_on(&self) -> Option<bool> {
        match self.power {
            0 => Some(false),
            u16::MAX => Some(true),
            _ => None,
        }
    }

    /// 0 to 359.
    pub fn hue_degrees(&self) -> u16 {
        (((u32::from(self.hue) * 360 + 32768) / 65536) % 360) as u16
    }

    /// 0 means white.
    pub fn saturation_percent(&self) -> u8 {
        percent(self.saturation)
    }

    pub fn brightness_percent(&self) -> u8 {
        percent(self.brightness)
    }

    /// As reported, which can be outside [`Kelvin`]'s limits.
    pub fn kelvin(&self) -> u16 {
        self.kelvin
    }

    /// The message for a change. The protocol always sends all four values, so the ones not named are those of this
    /// state. The state then holds what was asked for, so that a next change doesn't undo this one. Read the light
    /// again to see what it really shows.
    pub fn set(
        &mut self,
        source: Source,
        sequence: u8,
        change: &Change,
        ability: Ability,
        fade: Duration,
    ) -> Result<Request<Done>, ChangeError> {
        if *change == Change::default() {
            return Err(ChangeError::Nothing);
        }
        match change.tint {
            Some(Tint::Colour(_)) if ability != Ability::Colour => return Err(ChangeError::NoColour),
            Some(Tint::Colour(colour)) => (self.hue, self.saturation) = (colour.hue, colour.saturation),
            Some(Tint::White(_)) if ability == Ability::Unknown => return Err(ChangeError::NoWhite),
            Some(Tint::White(Kelvin(kelvin))) => (self.saturation, self.kelvin) = (0, kelvin),
            None => {}
        }
        if let Some(Brightness(percent)) = change.brightness {
            self.brightness = from_percent(percent);
        }
        let hsbk = [self.hue, self.saturation, self.brightness, self.kelvin];
        Ok(request::set_colour(self.serial, source, sequence, hsbk, fade))
    }
}

/// 100 percent is 65535. Takes at most 100.
fn from_percent(percent: u8) -> u16 {
    ((u32::from(percent) * 65535 + 50) / 100) as u16
}

fn percent(value: u16) -> u8 {
    ((u32::from(value) * 100 + 32767) / 65535) as u8
}
