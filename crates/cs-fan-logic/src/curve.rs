//! Eight points from temperature to speed, and the built-in ones.

/// Where the built-in curves have their points. The Fans page draws 30 to 100 °C.
const PRESET_AT: [f64; 8] = [30.0, 40.0, 50.0, 55.0, 60.0, 67.0, 70.0, 100.0];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub celsius: f64,
    pub percent: f64,
}

/// Temperatures rise from point to point. Flat outside the ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve([Point; 8]);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadCurve {
    #[error("a curve has exactly eight points")]
    Count,
    #[error("a point must be 0 to 120 °C and 0 to 100%")]
    Value,
    #[error("the temperatures must rise from point to point")]
    Order,
}

impl Curve {
    pub fn new(points: &[Point]) -> Result<Self, BadCurve> {
        let points: [Point; 8] = points.try_into().map_err(|_| BadCurve::Count)?;
        if !points.iter().all(|p| (0.0..=120.0).contains(&p.celsius) && (0.0..=100.0).contains(&p.percent)) {
            return Err(BadCurve::Value);
        }
        if points.windows(2).any(|pair| pair[0].celsius >= pair[1].celsius) {
            return Err(BadCurve::Order);
        }
        Ok(Self(points))
    }

    pub fn points(&self) -> &[Point; 8] {
        &self.0
    }

    /// The speed on the line at this temperature. No number gives 100%.
    pub fn percent_at(&self, celsius: f64) -> f64 {
        if !celsius.is_finite() {
            return 100.0;
        }
        let [first, .., last] = self.0;
        if celsius <= first.celsius {
            return first.percent;
        }
        for pair in self.0.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if celsius <= b.celsius {
                let on_the_line = a.percent + (b.percent - a.percent) * (celsius - a.celsius) / (b.celsius - a.celsius);
                // Rounding must not carry it past a point, or a hotter part could get a hair less.
                return on_the_line.clamp(a.percent.min(b.percent), a.percent.max(b.percent));
            }
        }
        last.percent
    }
}

/// The built-in curves. Silent, Standard and Turbo can be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Silent,
    Standard,
    Turbo,
    Full,
}

impl Profile {
    pub fn curve(self) -> Curve {
        let percent = match self {
            Self::Silent => [20.0, 22.0, 25.0, 27.5, 30.0, 42.0, 55.0, 100.0],
            Self::Standard => [26.0, 34.0, 45.0, 52.5, 60.0, 80.0, 100.0, 100.0],
            Self::Turbo => [45.0, 55.0, 65.0, 72.5, 80.0, 95.0, 100.0, 100.0],
            Self::Full => [100.0; 8],
        };
        Curve(std::array::from_fn(|i| Point { celsius: PRESET_AT[i], percent: percent[i] }))
    }
}

/// Profiles somebody reshaped. Full speed is flat by definition, so it has no place here.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Edited {
    pub silent: Option<Curve>,
    pub standard: Option<Curve>,
    pub turbo: Option<Curve>,
}

impl Edited {
    fn get(&self, profile: Profile) -> Option<Curve> {
        match profile {
            Profile::Silent => self.silent,
            Profile::Standard => self.standard,
            Profile::Turbo => self.turbo,
            Profile::Full => None,
        }
    }
}

/// What a fan is set to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Custom(Curve),
    Profile(Profile),
}

impl Choice {
    /// A custom curve, else this fan's own edit of the profile, else the edit for every fan, else the built-in one.
    pub fn curve(self, own: &Edited, shared: &Edited) -> Curve {
        match self {
            Self::Custom(curve) => curve,
            Self::Profile(profile) => own.get(profile).or_else(|| shared.get(profile)).unwrap_or_else(|| profile.curve()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(celsius: impl Fn(u8) -> f64, percent: impl Fn(u8) -> f64) -> Vec<Point> {
        (0..8).map(|i| Point { celsius: celsius(i), percent: percent(i) }).collect()
    }

    #[test]
    fn standard_uses_the_bios_points_and_straight_lines() {
        let curve = Profile::Standard.curve();
        for (celsius, expected) in
            [(-10.0, 26.0), (20.0, 26.0), (35.0, 30.0), (50.0, 45.0), (55.0, 52.5), (68.5, 90.0), (100.0, 100.0), (130.0, 100.0)]
        {
            assert!((curve.percent_at(celsius) - expected).abs() < 1e-8, "{celsius}");
        }
        assert_eq!(curve.percent_at(f64::NAN), 100.0);
    }

    #[test]
    fn silent_is_below_the_bios_idle_speed_at_idle() {
        // The BIOS idles the radiator fans at about 36% on the verified board.
        for celsius in [45.0, 52.0, 55.0] {
            let silent = Profile::Silent.curve().percent_at(celsius);
            assert!(silent <= 28.0);
            assert!(silent < Profile::Standard.curve().percent_at(celsius));
        }
    }

    #[test]
    fn wrong_curves_are_refused() {
        let rising = |i: u8| 30.0 + 10.0 * f64::from(i);
        assert_eq!(Curve::new(&[Point { celsius: 20.0, percent: 20.0 }]), Err(BadCurve::Count));
        assert_eq!(Curve::new(&points(|_| 20.0, |_| 20.0)), Err(BadCurve::Order));
        assert_eq!(Curve::new(&points(rising, |_| 101.0)), Err(BadCurve::Value));
        assert_eq!(Curve::new(&points(rising, |_| -1.0)), Err(BadCurve::Value));
        assert_eq!(Curve::new(&points(rising, |_| f64::NAN)), Err(BadCurve::Value));
        assert_eq!(Curve::new(&points(|i| 100.0 + 10.0 * f64::from(i), |_| 50.0)), Err(BadCurve::Value));
        assert!(Curve::new(&points(rising, |_| 50.0)).is_ok());
    }

    #[test]
    fn own_edit_beats_shared_edit_beats_built_in() {
        let (own, shared) = (Profile::Turbo.curve(), Profile::Full.curve());
        let mine = Edited { silent: Some(own), ..Edited::default() };
        let all = Edited { silent: Some(shared), ..Edited::default() };
        let silent = Choice::Profile(Profile::Silent);
        assert_eq!(silent.curve(&mine, &all), own);
        assert_eq!(silent.curve(&Edited::default(), &all), shared);
        assert_eq!(silent.curve(&Edited::default(), &Edited::default()), Profile::Silent.curve());
        assert_eq!(Choice::Custom(own).curve(&Edited::default(), &all), own);
    }
}
