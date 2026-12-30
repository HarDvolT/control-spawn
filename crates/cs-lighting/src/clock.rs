//! Keeps effects moving smoothly when their speed changes.

use std::collections::HashMap;

/// How far something has moved, counted at its own speed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Phase {
    since: f64,
    then: f64,
    speed: f64,
}

impl Phase {
    pub(crate) fn start(seconds: f64, speed: f64) -> Self {
        Self { since: seconds, then: seconds * speed, speed }
    }

    /// Up to `seconds` it moved at the old speed. From there on it moves at `speed`.
    pub(crate) fn advance(&mut self, seconds: f64, speed: f64) -> f64 {
        if self.speed != speed {
            *self = Self { since: seconds, then: self.then + (seconds - self.since) * self.speed, speed };
        }
        self.then + (seconds - self.since) * speed
    }
}

/// Effects move by time × speed. Two hours in, a small change of speed would throw every light to another point of the
/// effect. This carries on from where the effect was, and only the pace changes.
///
/// Each look has its own `key`, such as the name of the part that shows it.
#[derive(Debug, Clone, Default)]
pub struct PhaseClock(HashMap<String, Phase>);

impl PhaseClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// The time to give to [`render_at`](crate::render_at). `speed` comes from [`pace`](crate::pace).
    pub fn time(&mut self, key: &str, seconds: f64, speed: f64) -> f64 {
        match self.0.get_mut(key) {
            Some(phase) => phase.advance(seconds, speed),
            None => {
                self.0.insert(key.to_owned(), Phase::start(seconds, speed));
                seconds * speed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_speed_carries_on_from_the_same_point() {
        let mut clock = PhaseClock::new();
        for (key, seconds, speed, expected) in [
            ("case", 10.0, 1.0, 10.0),
            ("case", 12.0, 1.0, 12.0),
            ("case", 12.0, 2.0, 12.0), // twice as fast: no jump at the change
            ("case", 13.0, 2.0, 14.0),
            ("case", 15.0, 0.0, 18.0), // stopped, after two more seconds at double speed
            ("case", 20.0, 0.0, 18.0), // and it holds there
            ("fans", 3.0, 1.0, 3.0),   // each look keeps its own clock
        ] {
            assert!((clock.time(key, seconds, speed) - expected).abs() < 1e-9, "{key} at {seconds}");
        }
    }
}
