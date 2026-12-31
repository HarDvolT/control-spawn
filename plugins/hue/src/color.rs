//! From the screen's colours (sRGB) to the ones a lamp understands (CIE 1931 xy), and back.
//!
//! The numbers are the public ones: the sRGB curve and matrices of IEC 61966-2-1, with D65 white.

use std::fmt;

/// A colour from the screen. Only its tint reaches the lamp, because brightness is set apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// Reads "#RRGGBB", as in the app's `light@1` contract.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self { r, g, b })
    }
}

/// Writes "#RRGGBB".
impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xy {
    pub x: f64,
    pub y: f64,
}

impl Xy {
    /// `None` when no light has this colour.
    pub fn sensible(x: f64, y: f64) -> Option<Self> {
        let unit = 0.0..=1.0;
        // A little room for rounding on the line x + y = 1, where the deepest reds are.
        (unit.contains(&x) && unit.contains(&y) && x + y <= 1.001).then_some(Self { x, y })
    }

    /// `None` for black, which has no tint.
    pub fn from_rgb(rgb: Rgb) -> Option<Self> {
        let [r, g, b] = [rgb.r, rgb.g, rgb.b].map(|c| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        });
        let x = 0.4124 * r + 0.3576 * g + 0.1805 * b;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
        let sum = x + y + z;
        if sum > 0.0 { Some(Self { x: x / sum, y: y / sum }) } else { None }
    }

    /// The nearest colour a screen can show, at full strength.
    pub fn to_rgb(self) -> Option<Rgb> {
        // With almost no y, the division gives nonsense. No real colour is down there.
        if self.y < 0.001 {
            return None;
        }
        let (x, z) = (self.x / self.y, (1.0 - self.x - self.y).max(0.0) / self.y);
        let linear =
            [3.2406 * x - 1.5372 - 0.4986 * z, -0.9689 * x + 1.8758 + 0.0415 * z, 0.0557 * x - 0.2040 + 1.0570 * z];
        let most = linear.into_iter().fold(0.0, f64::max);
        if most <= 0.0 {
            return None;
        }
        let [r, g, b] = linear.map(|c| {
            let c = c.max(0.0) / most;
            let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (c * 255.0).round() as u8
        });
        Some(Rgb { r, g, b })
    }

    /// Four digits are finer than the eye.
    pub fn rounded(self) -> Self {
        let round = |v: f64| (v * 10_000.0).round() / 10_000.0;
        Self { x: round(self.x), y: round(self.y) }
    }
}

/// The triangle of colours one lamp can make.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gamut([Xy; 3]);

impl Gamut {
    /// `None` when the corners are (almost) on one line. Then we send the colour as it is. The sRGB colours are all
    /// real ones, so the worst that happens is that the lamp picks the nearest one itself.
    pub fn new(corners: [Xy; 3]) -> Option<Self> {
        let [a, b, c] = corners;
        (side(a, b, c).abs() > 0.001).then_some(Self(corners))
    }

    /// The colour itself, or the nearest one on the edge.
    pub fn nearest(&self, p: Xy) -> Xy {
        let [a, b, c] = self.0;
        let sides = [side(a, b, p), side(b, c, p), side(c, a, p)];
        // On the same side of all three edges, whichever way round the corners were given.
        if sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0) {
            return p;
        }
        let far = |q: &Xy| (q.x - p.x).powi(2) + (q.y - p.y).powi(2);
        let [first, second, third] = [on_edge(a, b, p), on_edge(b, c, p), on_edge(c, a, p)];
        let nearer = |one: Xy, two: Xy| if far(&two) < far(&one) { two } else { one };
        nearer(nearer(first, second), third)
    }
}

/// Above zero on one side of the line a-b, below zero on the other.
fn side(a: Xy, b: Xy, p: Xy) -> f64 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// The point between a and b that is nearest to p.
fn on_edge(a: Xy, b: Xy, p: Xy) -> Xy {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let along = if length > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    Xy { x: a.x + along * dx, y: a.y + along * dy }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn rgb(hex: &str) -> Rgb {
        Rgb::from_hex(hex).unwrap()
    }

    fn close(a: Xy, x: f64, y: f64) -> bool {
        (a.x - x).abs() < 0.0002 && (a.y - y).abs() < 0.0002
    }

    #[test]
    fn the_corners_of_srgb_are_the_published_ones() {
        for (hex, x, y) in [
            ("#FF0000", 0.64, 0.33),
            ("#00FF00", 0.30, 0.60),
            ("#0000FF", 0.15, 0.06),
            ("#FFFFFF", 0.3127, 0.3290),
            ("#010101", 0.3127, 0.3290),
        ] {
            let xy = Xy::from_rgb(rgb(hex)).unwrap();
            assert!(close(xy, x, y), "{hex} {xy:?}");
        }
        assert_eq!(Xy::from_rgb(rgb("#000000")), None);
    }

    #[test]
    fn a_hex_colour_is_read_strictly() {
        assert_eq!(rgb("#0aB1ff").to_string(), "#0AB1FF");
        for bad in ["", "#", "0AB1FF", "#0AB1F", "#0AB1FF0", "#+AB1FF", "#ééé", "#0AB1F\u{0}"] {
            assert_eq!(Rgb::from_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_colour_outside_the_triangle_goes_to_its_edge() {
        let at = |x, y| Xy { x, y };
        let right = Gamut::new([at(0.0, 0.0), at(0.5, 0.0), at(0.0, 0.5)]).unwrap();
        let turned = Gamut::new([at(0.0, 0.5), at(0.5, 0.0), at(0.0, 0.0)]).unwrap();
        for (p, want) in [
            (at(0.1, 0.1), at(0.1, 0.1)),
            (at(0.5, 0.5), at(0.25, 0.25)),
            (at(1.0, 0.0), at(0.5, 0.0)),
            (at(0.0, 1.0), at(0.0, 0.5)),
            (at(0.25, 0.0), at(0.25, 0.0)),
        ] {
            for gamut in [right, turned] {
                let got = gamut.nearest(p);
                assert!(close(got, want.x, want.y), "{p:?} {got:?}");
            }
        }
    }

    #[test]
    fn a_flat_triangle_is_no_triangle() {
        let at = |x, y| Xy { x, y };
        assert_eq!(Gamut::new([at(0.0, 0.0); 3]), None);
        assert_eq!(Gamut::new([at(0.1, 0.1), at(0.2, 0.2), at(0.3, 0.3)]), None);
        assert_eq!(Gamut::new([at(0.3, 0.3), at(0.3, 0.3), at(0.6, 0.1)]), None);
    }

    proptest! {
        #[test]
        fn a_full_strength_colour_survives_the_way_there_and_back(r: u8, g: u8, b: u8, full in 0..3) {
            let mut c = [r, g, b];
            c[full as usize] = 255;
            let back = Xy::from_rgb(Rgb { r: c[0], g: c[1], b: c[2] }).unwrap().rounded().to_rgb().unwrap();
            for (was, is) in c.into_iter().zip([back.r, back.g, back.b]) {
                // Near zero the curve is steep, so one step in the fourth digit shows.
                prop_assert!(was.abs_diff(is) <= 2 || was.max(is) <= 14, "{c:?} {back:?}");
            }
        }

        #[test]
        fn any_colour_and_any_triangle_give_a_sensible_colour(r: u8, g: u8, b: u8, c in prop::array::uniform6(0.0..=1.0f64)) {
            let corners = [Xy { x: c[0], y: c[1] }, Xy { x: c[2], y: c[3] }, Xy { x: c[4], y: c[5] }];
            if let (Some(xy), Some(gamut)) = (Xy::from_rgb(Rgb { r, g, b }), Gamut::new(corners)) {
                let near = gamut.nearest(xy);
                prop_assert!((-1e-9..=1.0 + 1e-9).contains(&near.x) && (-1e-9..=1.0 + 1e-9).contains(&near.y));
                let again = gamut.nearest(near);
                prop_assert!((again.x - near.x).abs() < 1e-6 && (again.y - near.y).abs() < 1e-6);
            }
        }

        #[test]
        fn reading_any_point_is_safe(x in 0.0..=1.0f64, y in 0.0..=1.0f64) {
            if let Some(rgb) = Xy::sensible(x, y).and_then(Xy::to_rgb) {
                prop_assert_eq!(rgb.r.max(rgb.g).max(rgb.b), 255);
            }
        }
    }
}
