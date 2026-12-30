//! Small sums every effect uses. They round and clamp exactly as the C# app does.

use cs_model::Rgb;

pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
pub(crate) const WHITE: Rgb = Rgb { r: 255, g: 255, b: 255 };

/// From `a` (0) to `b` (1). A `t` that isn't a number counts as 0.
pub(crate) fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = unit(t);
    // .NET rounds a half to the even number, so 0.5 becomes 0 and 1.5 becomes 2. Always 0 to 255 here.
    let channel = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round_ties_even() as u8;
    Rgb { r: channel(a.r, b.r), g: channel(a.g, b.g), b: channel(a.b, b.b) }
}

pub(crate) fn dim(color: Rgb, amount: f64) -> Rgb {
    mix(BLACK, color, amount)
}

/// 0 to 1. Infinity and "not a number" become 0, so a broken reading can't light everything up.
pub(crate) fn unit(x: f64) -> f64 {
    if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 }
}

/// The part after the whole number, also below zero: -0.25 gives 0.75. Rust's `fract` would give -0.25.
pub(crate) fn frac(x: f64) -> f64 {
    x - x.floor()
}

/// A soft bump: 1 at zero, falling off on both sides.
pub(crate) fn bump(x: f64) -> f64 {
    (-x * x).exp()
}

pub(crate) fn within(x: f64, min: f64, max: f64) -> bool {
    (min..=max).contains(&x)
}

/// Numbers that look random but always come out the same for the same place and seed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Noise {
    shift: f64,
}

impl Noise {
    /// Seed 0 gives the C# app's pattern.
    pub(crate) fn new(seed: u32) -> Self {
        // Multiplying by an odd number spreads neighbouring seeds over the whole circle, and keeps 0 at 0.
        let spread = seed.wrapping_mul(0x9E37_79B1);
        Self { shift: f64::from(spread) / 2f64.powi(32) * std::f64::consts::TAU }
    }

    /// 0 to 1, with no link between neighbours.
    pub(crate) fn dot(self, x: f64, y: f64) -> f64 {
        frac((x * 127.1 + y * 311.7 + self.shift).sin() * 43758.5453)
    }

    /// 0 to 1, flowing smoothly from one whole number to the next.
    pub(crate) fn smooth(self, x: f64, y: f64) -> f64 {
        let (ix, iy) = (x.floor(), y.floor());
        let ease = |f: f64| f * f * (3.0 - 2.0 * f);
        let (fx, fy) = (ease(frac(x)), ease(frac(y)));
        let row = |y: f64| self.dot(ix, y) * (1.0 - fx) + self.dot(ix + 1.0, y) * fx;
        row(iy) * (1.0 - fy) + row(iy + 1.0) * fy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_rounds_like_dotnet_and_survives_nonsense() {
        let grey = |v| Rgb { r: v, g: v, b: v };
        assert_eq!(mix(BLACK, grey(1), 0.5), grey(0), "a half goes to the even number");
        assert_eq!(mix(BLACK, grey(3), 0.5), grey(2));
        assert_eq!(mix(grey(200), grey(100), 0.25), grey(175));
        assert_eq!((mix(BLACK, WHITE, 7.0), mix(BLACK, WHITE, -7.0)), (WHITE, BLACK));
        assert_eq!((mix(BLACK, WHITE, f64::NAN), mix(BLACK, WHITE, f64::INFINITY)), (BLACK, BLACK));
    }

    #[test]
    fn noise_stays_in_range_and_follows_the_seed() {
        for seed in [0, 1, 2, u32::MAX] {
            let noise = Noise::new(seed);
            for i in -50..50 {
                let (x, y) = (f64::from(i) * 0.37, f64::from(i) * -0.71);
                assert!((0.0..=1.0).contains(&noise.smooth(x, y)));
                assert_eq!(noise.smooth(x, y), Noise::new(seed).smooth(x, y));
            }
        }
        assert_ne!(Noise::new(1).dot(3.0, 4.0), Noise::new(2).dot(3.0, 4.0));
    }
}
