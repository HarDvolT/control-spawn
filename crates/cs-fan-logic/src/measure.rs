//! The fan test: one fan steps down through fixed speeds, to find where it stops turning.

use std::time::Duration;

use crate::duty::{CurveHeader, Duty};
use crate::fan::CURVE_MINIMUM;
use crate::reading::Reading;

/// High to low, so the fan ends near its quietest before it goes back to its curve.
pub const STEPS: [f64; 9] = [100.0, 80.0, 60.0, 50.0, 40.0, 30.0, 25.0, 20.0, 15.0];
/// How long each speed is held before its rpm counts.
pub const SETTLE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RpmPoint {
    pub duty: Duty,
    pub rpm: f64,
}

/// What a finished test found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanMap {
    /// In the order of [`STEPS`].
    pub points: [RpmPoint; 9],
    /// The lowest speed that still turned, above every speed that didn't. None for a fan that never stopped.
    pub stops_below: Option<f64>,
}

/// The lowest speed a curve may give a fan that stops below `stops_below`.
pub fn floor(stops_below: Option<f64>) -> f64 {
    stops_below.map_or(CURVE_MINIMUM, |stops| (stops + 5.0).clamp(CURVE_MINIMUM, 100.0))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FanTest {
    header: CurveHeader,
    rpm: [f64; 9],
    step: usize,
    since: Option<Duration>,
}

pub(crate) enum Step {
    Hold(Duty),
    Done(FanMap),
    LostRpm,
}

impl FanTest {
    pub fn new(header: CurveHeader) -> Self {
        Self { header, rpm: [0.0; 9], step: 0, since: None }
    }

    pub fn header(&self) -> CurveHeader {
        self.header
    }

    /// A missing rpm ends the test at once: it must never pass for a stopped fan.
    pub fn advance(&mut self, now: Duration, rpm: Reading<f64>) -> Step {
        let Some(rpm) = rpm.fresh().filter(|rpm| rpm.is_finite() && *rpm >= 0.0) else { return Step::LostRpm };
        let since = *self.since.get_or_insert(now);
        if now.saturating_sub(since) >= SETTLE {
            if let Some(slot) = self.rpm.get_mut(self.step) {
                *slot = rpm;
            }
            self.step += 1;
            self.since = Some(now);
        }
        match STEPS.get(self.step) {
            Some(&percent) => Step::Hold(Duty::of(percent)),
            None => Step::Done(self.map()),
        }
    }

    fn map(&self) -> FanMap {
        let points: [RpmPoint; 9] = std::array::from_fn(|i| RpmPoint { duty: Duty::of(STEPS[i]), rpm: self.rpm[i] });
        let highest_stopped = points.iter().filter(|p| p.rpm <= 0.0).map(|p| p.duty.percent()).reduce(f64::max);
        let stops_below = highest_stopped.map(|stopped| {
            let turning = points.iter().filter(|p| p.rpm > 0.0 && p.duty.percent() > stopped).map(|p| p.duty.percent());
            turning.reduce(f64::min).unwrap_or(100.0)
        });
        FanMap { points, stops_below }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(rpm: impl Fn(f64) -> f64) -> FanMap {
        let mut test = FanTest::new(CurveHeader::H2);
        let mut held = 100.0;
        for second in 0..100 {
            match test.advance(Duration::from_secs(second), Reading::Fresh(rpm(held))) {
                Step::Hold(duty) => held = duty.percent(),
                Step::Done(map) => return map,
                Step::LostRpm => panic!("lost the rpm"),
            }
        }
        panic!("never finished")
    }

    #[test]
    fn finds_the_lowest_speed_that_still_turns() {
        let map = finish(|duty| if duty < 30.0 { 0.0 } else { duty * 16.0 });
        assert_eq!(map.stops_below, Some(30.0));
        assert_eq!(map.points[0], RpmPoint { duty: Duty::FULL, rpm: 1600.0 });
        assert_eq!(floor(map.stops_below), 35.0);
    }

    #[test]
    fn a_fan_that_never_stops_keeps_the_usual_floor() {
        let map = finish(|duty| duty * 16.0);
        assert_eq!(map.stops_below, None);
        assert_eq!(floor(map.stops_below), CURVE_MINIMUM);
    }

    #[test]
    fn a_fan_that_never_turns_stays_at_full_speed() {
        assert_eq!(floor(finish(|_| 0.0).stops_below), 100.0);
    }

    #[test]
    fn turning_below_a_stopped_speed_does_not_count() {
        let map = finish(|duty| if duty == 20.0 { 0.0 } else { duty * 16.0 });
        assert_eq!(map.stops_below, Some(25.0));
    }
}
