//! Rows of colours that effects blend through.

use cs_model::Rgb;

use crate::BadSetting;
use crate::effect::Effect;
use crate::math::{mix, unit, within};

/// One colour of a palette and its place, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub at: f64,
    pub color: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltIn {
    Aurora,
    Fire,
    Ocean,
    Spectrum,
    Candle,
}

impl BuiltIn {
    pub const ALL: &[BuiltIn] = &[BuiltIn::Aurora, BuiltIn::Fire, BuiltIn::Ocean, BuiltIn::Spectrum, BuiltIn::Candle];

    pub fn as_str(self) -> &'static str {
        match self {
            BuiltIn::Aurora => "Aurora",
            BuiltIn::Fire => "Fire",
            BuiltIn::Ocean => "Ocean",
            BuiltIn::Spectrum => "Spectrum",
            BuiltIn::Candle => "Candle",
        }
    }

    /// The one an effect uses until the user picks another.
    pub fn for_effect(effect: Effect) -> Self {
        match effect {
            Effect::Fire => BuiltIn::Fire,
            Effect::Candle => BuiltIn::Candle,
            Effect::OceanRipple => BuiltIn::Ocean,
            Effect::RainbowWave | Effect::ColorCycle | Effect::Plasma => BuiltIn::Spectrum,
            _ => BuiltIn::Aurora,
        }
    }

    fn colors(self) -> &'static [u32] {
        match self {
            BuiltIn::Aurora => &[0x063C38, 0x29FCA8, 0x28AACC, 0xA665F6],
            BuiltIn::Fire => &[0x210600, 0xCA2907, 0xFF9A13, 0xFFF0A0],
            BuiltIn::Ocean => &[0x031C4B, 0x096DAD, 0x30DDD0, 0xC7FFFF],
            BuiltIn::Spectrum => &[0xFF315A, 0xFFBA32, 0x53E08E, 0x588AFF, 0xBD64F5],
            BuiltIn::Candle => &[0x9E3106, 0xFFB94D, 0xFFE2A3],
        }
    }
}

/// 2 to 6 colours in order. It can't be made with anything else, so drawing never has to check.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette(Vec<Stop>);

impl Palette {
    pub fn new(stops: Vec<Stop>) -> Result<Self, BadSetting> {
        let in_order = stops.windows(2).all(|pair| pair[0].at < pair[1].at);
        if (2..=6).contains(&stops.len()) && stops.iter().all(|s| within(s.at, 0.0, 1.0)) && in_order {
            Ok(Self(stops))
        } else {
            Err(BadSetting::Palette)
        }
    }

    pub fn stops(&self) -> &[Stop] {
        &self.0
    }

    fn ends(&self) -> (Stop, Stop) {
        (self.0[0], self.0[self.0.len() - 1])
    }

    pub(crate) fn covers_everything(&self) -> bool {
        let (first, last) = self.ends();
        first.at == 0.0 && last.at == 1.0
    }

    /// The colour at `t`. Before the first and after the last colour it stays the same.
    pub fn sample(&self, t: f64) -> Rgb {
        let t = unit(t);
        let (first, last) = self.ends();
        if t <= first.at {
            return first.color;
        }
        for pair in self.0.windows(2) {
            if t <= pair[1].at {
                // Twelve decimals, as in C#: 0.3 between 0.2 and 0.4 has to be exactly half way.
                let along = (t - pair[0].at) / (pair[1].at - pair[0].at);
                return mix(pair[0].color, pair[1].color, (along * 1e12).round_ties_even() / 1e12);
            }
        }
        last.color
    }

    /// The palette as a circle: 1 is 0 again. After the last colour it blends back to the first over the width of one
    /// colour, so an effect that goes round never jumps from purple straight to red.
    pub fn sample_loop(&self, t: f64) -> Rgb {
        let t = if t.is_finite() { t - t.floor() } else { 0.0 };
        let (first, last) = self.ends();
        if first.color == last.color {
            return self.sample(t);
        }
        let gap = 1.0 / (self.0.len() - 1) as f64;
        let u = t * (1.0 + gap);
        if u <= 1.0 { self.sample(u) } else { mix(last.color, first.color, (u - 1.0) / gap) }
    }
}

impl From<BuiltIn> for Palette {
    fn from(name: BuiltIn) -> Self {
        let colors = name.colors();
        let last = (colors.len() - 1) as f64;
        let stop = |(i, packed): (usize, &u32)| {
            let [_, r, g, b] = packed.to_be_bytes();
            Stop { at: i as f64 / last, color: Rgb { r, g, b } }
        };
        Self(colors.iter().enumerate().map(stop).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops(list: &[(f64, &str)]) -> Vec<Stop> {
        list.iter().map(|(at, color)| Stop { at: *at, color: color.parse().unwrap() }).collect()
    }

    #[test]
    fn uneven_colours_blend_and_the_ends_hold() {
        let palette = Palette::new(stops(&[(0.2, "#FF0000"), (0.4, "#0000FF"), (1.0, "#FFFFFF")])).unwrap();
        assert_eq!(palette.sample(0.3).to_string(), "#800080");
        assert_eq!(palette.sample(-10.0).to_string(), "#FF0000");
        assert_eq!(palette.sample(10.0).to_string(), "#FFFFFF");
    }

    #[test]
    fn going_round_never_jumps() {
        for name in BuiltIn::ALL {
            let palette = Palette::from(*name);
            assert_eq!(palette.sample_loop(0.0), palette.sample_loop(1.0));
        }
        let spectrum = Palette::from(BuiltIn::Spectrum);
        for i in 0..200 {
            let (a, b) = (spectrum.sample_loop(f64::from(i) * 0.005), spectrum.sample_loop(f64::from(i + 1) * 0.005));
            let step = a.r.abs_diff(b.r).max(a.g.abs_diff(b.g)).max(a.b.abs_diff(b.b));
            assert!(step < 16, "jump of {step} at {i}");
        }
    }

    #[test]
    fn refuses_palettes_that_cannot_be_drawn() {
        for bad in [
            &[(0.0, "#FF0000")][..],
            &[(0.5, "#FF0000"), (0.5, "#00FF00")],
            &[(0.6, "#FF0000"), (0.5, "#00FF00")],
            &[(0.0, "#FF0000"), (1.1, "#00FF00")],
            &[(0.0, "#FF0000"), (f64::NAN, "#00FF00")],
        ] {
            assert_eq!(Palette::new(stops(bad)), Err(BadSetting::Palette));
        }
        let seven: Vec<_> = (0..7).map(|i| Stop { at: f64::from(i) / 6.0, color: crate::BLACK }).collect();
        assert_eq!(Palette::new(seven), Err(BadSetting::Palette));
    }
}
