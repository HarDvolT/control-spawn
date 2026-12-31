//! One fan's settings, and how it follows its curve: average, then hysteresis, then ramp.

use std::time::Duration;

use crate::curve::{Curve, Profile};
use crate::reading::Source;

/// No curve goes below this.
pub const CURVE_MINIMUM: f64 = 20.0;

/// Seconds of averaging, and percent per second up and down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ramp {
    pub averaging: f64,
    pub up: f64,
    pub down: f64,
}

/// How quickly a fan follows the temperature.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Response {
    Fast,
    #[default]
    Normal,
    Calm,
    Slow,
}

impl Response {
    pub fn ramp(self) -> Ramp {
        let (averaging, up, down) = match self {
            Self::Fast => (1.0, 60.0, 25.0),
            Self::Normal => (4.0, 30.0, 10.0),
            Self::Calm => (8.0, 15.0, 6.0),
            Self::Slow => (15.0, 8.0, 3.0),
        };
        Ramp { averaging, up, down }
    }
}

/// Degrees the temperature must move before the fan changes speed: 0 to 10.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hysteresis(f64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the hold must be 0 to 10 degrees")]
pub struct BadHysteresis;

impl Hysteresis {
    pub fn new(degrees: f64) -> Result<Self, BadHysteresis> {
        if (0.0..=10.0).contains(&degrees) { Ok(Self(degrees)) } else { Err(BadHysteresis) }
    }

    pub fn degrees(self) -> f64 {
        self.0
    }
}

impl Default for Hysteresis {
    fn default() -> Self {
        Self(2.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanSettings {
    pub curve: Curve,
    pub source: Source,
    pub response: Response,
    pub hysteresis: Hysteresis,
}

impl Default for FanSettings {
    fn default() -> Self {
        let curve = Profile::Standard.curve();
        Self { curve, source: Source::default(), response: Response::default(), hysteresis: Hysteresis::default() }
    }
}

/// What one fan remembers from tick to tick.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Engine {
    accepted: Option<f64>,
    previous: Option<f64>,
    averaged: Option<f64>,
    target: f64,
    /// It follows another sensor since the last tick.
    moved: bool,
}

impl Engine {
    pub fn evaluate(&mut self, celsius: f64, curve: &Curve, hold: Hysteresis, ramp: Ramp, floor: f64, elapsed: Duration) -> f64 {
        if !celsius.is_finite() {
            return self.force_full();
        }
        // An unknown floor means full speed. It also keeps clamp below from panicking on a NaN.
        let floor = if floor.is_finite() { floor.clamp(CURVE_MINIMUM, 100.0) } else { 100.0 };
        let seconds = elapsed.as_secs_f64();
        // A one-second spike moves the average a little, heat that stays moves it all the way.
        let averaged = match self.averaged {
            // Just moved to another sensor: the hotter of old and new, so the change itself never slows the fan.
            Some(before) if self.moved => before.max(celsius),
            Some(before) if ramp.averaging > 0.0 => before + (celsius - before) * (1.0 - (-seconds / ramp.averaging).exp()),
            _ => celsius,
        };
        self.moved = false;
        self.averaged = Some(averaged);
        let accepted = match self.accepted {
            Some(accepted) if (averaged - accepted).abs() < hold.degrees() => accepted,
            _ => averaged,
        };
        self.accepted = Some(accepted);
        self.target = curve.percent_at(accepted).clamp(floor, 100.0);
        // Start at full speed until the curve has settled.
        let start = self.previous.unwrap_or(100.0);
        let step = (if self.target > start { ramp.up } else { ramp.down }) * seconds;
        let next = (start + (self.target - start).clamp(-step, step)).clamp(floor, 100.0);
        self.previous = Some(next);
        next
    }

    /// Full speed now. The history goes too, so the fan comes down slowly from 100%.
    pub fn force_full(&mut self) -> f64 {
        *self = Self { previous: Some(100.0), target: 100.0, ..Self::default() };
        100.0
    }

    /// For a fan that now follows another sensor. It keeps the highest temperature it was acting on until the next tick.
    pub fn change_source(&mut self) {
        self.averaged = self.averaged.map(|averaged| self.accepted.map_or(averaged, |accepted| averaged.max(accepted)));
        self.accepted = None;
        self.moved = true;
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    /// The averaged temperature it read on the last tick.
    pub fn following(&self) -> Option<f64> {
        self.averaged
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Point;

    const PLAIN: Ramp = Ramp { averaging: 0.0, up: 30.0, down: 10.0 };

    fn run(engine: &mut Engine, curve: &Curve, ramp: Ramp, floor: f64, celsius: f64, seconds: u64) -> f64 {
        engine.evaluate(celsius, curve, Hysteresis::default(), ramp, floor, Duration::from_secs(seconds))
    }

    #[test]
    fn ramps_both_ways_and_holds_the_temperature() {
        let (mut engine, curve) = (Engine::default(), Profile::Standard.curve());
        // Below the first point the curve holds its idle speed.
        for (celsius, seconds, expected) in
            [(20.0, 1, 90.0), (20.0, 20, 26.0), (70.0, 1, 56.0), (70.0, 2, 100.0), (69.0, 1, 100.0), (60.0, 1, 90.0)]
        {
            assert_eq!(run(&mut engine, &curve, PLAIN, CURVE_MINIMUM, celsius, seconds), expected);
        }
    }

    #[test]
    fn stays_between_the_floor_and_full_speed() {
        let points: Vec<Point> =
            (0..8).map(|i| Point { celsius: 10.0 * f64::from(i), percent: if i < 4 { 0.0 } else { 100.0 } }).collect();
        let (mut engine, curve) = (Engine::default(), Curve::new(&points).unwrap());
        assert_eq!(run(&mut engine, &curve, PLAIN, 25.0, 1.0, 100), 25.0);
        assert_eq!(run(&mut engine, &curve, PLAIN, 25.0, 70.0, 100), 100.0);
        assert_eq!(run(&mut engine, &curve, PLAIN, 25.0, f64::NAN, 1), 100.0);
        assert_eq!(run(&mut engine, &curve, PLAIN, 0.0, 1.0, 100), CURVE_MINIMUM);
        assert_eq!(run(&mut engine, &curve, PLAIN, f64::NAN, 1.0, 100), 100.0);
    }

    #[test]
    fn a_short_spike_moves_an_averaged_fan_only_a_little() {
        let (mut engine, curve) = (Engine::default(), Profile::Standard.curve());
        let ramp = Response::Normal.ramp();
        for _ in 0..30 {
            run(&mut engine, &curve, ramp, CURVE_MINIMUM, 50.0, 1);
        }
        run(&mut engine, &curve, ramp, CURVE_MINIMUM, 70.0, 1);
        let following = engine.following().unwrap();
        assert!(following > 54.0 && following < 55.0, "{following}");
    }
}
