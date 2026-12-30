//! Lights the user painted by hand.

use std::str::FromStr;

use cs_model::Rgb;
use cs_model::light::BadLight;

use crate::math::{BLACK, mix};

/// A colour with a strength: 0 is see-through, 255 covers the effect. Written as `#RRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paint {
    pub color: Rgb,
    pub alpha: u8,
}

impl FromStr for Paint {
    type Err = BadLight;
    fn from_str(text: &str) -> Result<Self, BadLight> {
        let (color, alpha) = text.split_at_checked(7).ok_or(BadLight::Color)?;
        if alpha.len() != 2 || !alpha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BadLight::Color);
        }
        Ok(Self { color: color.parse()?, alpha: u8::from_str_radix(alpha, 16).map_err(|_| BadLight::Color)? })
    }
}

/// Puts painted lights over an effect. `exact` replaces the whole effect with the first list instead, where a missing
/// colour is black. Lights that `paint` doesn't reach stay as they are.
pub fn layer(effect: &[Rgb], exact: Option<&[Rgb]>, paint: &[Paint]) -> Vec<Rgb> {
    let base = |i: usize| match exact {
        Some(colors) => colors.get(i).copied().unwrap_or(BLACK),
        None => effect[i],
    };
    let painted = |i: usize| match paint.get(i) {
        Some(p) => mix(base(i), p.color, f64::from(p.alpha) / 255.0),
        None => base(i),
    };
    (0..effect.len()).map(painted).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    #[test]
    fn strength_blends_every_channel() {
        for (alpha, expected) in [("00", rgb(100, 150, 200)), ("FF", rgb(200, 50, 0)), ("80", rgb(150, 100, 100))] {
            let paint: Paint = format!("#C83200{alpha}").parse().unwrap();
            assert_eq!(layer(&[rgb(100, 150, 200)], None, &[paint]), [expected]);
        }
    }

    #[test]
    fn exact_colours_ignore_the_effect_and_still_take_paint() {
        let mine = [rgb(10, 20, 30)];
        assert_eq!(layer(&[rgb(200, 100, 50); 2], Some(&mine), &[]), [mine[0], BLACK], "a short list ends in black");
        assert_eq!(layer(&[BLACK], Some(&mine), &["#FF0000FF".parse().unwrap()]), [rgb(255, 0, 0)]);
        assert_eq!(layer(&[rgb(1, 2, 3)], Some(&[]), &[]), [BLACK]);
    }

    #[test]
    fn refuses_text_that_is_not_a_paint() {
        for bad in ["", "#FF0000", "#FF0000F", "#FF0000 F", "#FF0000+F", "#FF0000FFF", "FF0000FF0", "#FF000ÿFF"] {
            assert_eq!(bad.parse::<Paint>(), Err(BadLight::Color), "{bad}");
        }
    }
}
