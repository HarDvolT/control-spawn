//! Has a fan or the pump stopped turning? For warnings only: nothing here changes a speed.

use std::time::Duration;

use crate::duty::CurveHeader;

/// The pump idles near 2,800 rpm at full speed. A dead pump is the one failure the fans can't cover.
pub const PUMP_STOPPED_BELOW: f64 = 500.0;
pub const STALLED_AFTER: Duration = Duration::from_secs(5);
/// For a fan that was never tested: below this speed it may stand still.
pub const UNMEASURED_FLOOR: f64 = 25.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanId {
    Curve(CurveHeader),
    Pump,
}

impl FanId {
    fn index(self) -> usize {
        match self {
            Self::Curve(header) => header.index(),
            Self::Pump => 6,
        }
    }
}

/// What the chip reports for one header.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tachometer {
    pub rpm: Option<f64>,
    pub duty: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ChipSpeeds {
    pub fans: [Tachometer; 6],
    /// Only its rpm: the pump is always driven.
    pub pump_rpm: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct StallWatch {
    since: [Option<Duration>; 7],
    seen: [bool; 7],
    stalled: [bool; 7],
}

impl StallWatch {
    /// For a fan that turned in an earlier run. Without this, a pump dead from power-on looks like an empty header.
    pub fn spun_before(&mut self, fan: FanId) {
        self.seen[fan.index()] = true;
    }

    pub fn pump_seen(&self) -> bool {
        self.seen[FanId::Pump.index()]
    }

    pub fn is_stalled(&self, fan: FanId) -> bool {
        self.stalled[fan.index()]
    }

    /// Once a tick. `speeds` is None when the chip read failed, which says nothing about the fans.
    /// Returns the fans that stalled on this call, to log them once.
    pub fn observe(
        &mut self,
        now: Duration,
        speeds: Option<&ChipSpeeds>,
        testing: Option<CurveHeader>,
        floors: [f64; 6],
    ) -> Vec<FanId> {
        let Some(speeds) = speeds else { return Vec::new() };
        let mut started = Vec::new();
        for ((header, tachometer), floor) in CurveHeader::ALL.into_iter().zip(speeds.fans).zip(floors) {
            let fan = FanId::Curve(header);
            let turning = tachometer.rpm.is_some_and(|rpm| rpm > 0.0);
            // A fan being tested is meant to stop.
            if testing == Some(header) {
                self.seen[fan.index()] |= turning;
                self.since[fan.index()] = None;
                self.stalled[fan.index()] = false;
                continue;
            }
            let driven = tachometer.duty.is_some_and(|duty| duty >= floor);
            if self.one(fan, now, turning, driven) {
                started.push(fan);
            }
        }
        // Any rpm means something is on the header: a pump that only ever crawls must not pass for an empty one.
        self.seen[FanId::Pump.index()] |= speeds.pump_rpm.is_some_and(|rpm| rpm > 0.0);
        let turning = speeds.pump_rpm.is_some_and(|rpm| rpm >= PUMP_STOPPED_BELOW);
        if self.one(FanId::Pump, now, turning, true) {
            started.push(FanId::Pump);
        }
        started
    }

    /// A reading that vanished counts as standing still.
    fn one(&mut self, fan: FanId, now: Duration, turning: bool, driven: bool) -> bool {
        let i = fan.index();
        self.seen[i] |= turning;
        if turning || !self.seen[i] {
            self.since[i] = None;
            self.stalled[i] = false;
            return false;
        }
        // Below its floor a fan may stand, so no new warning. One already given stays: the fan hasn't turned since.
        if !driven {
            self.since[i] = None;
            return false;
        }
        let since = self.since[i].map_or(now, |since| since.min(now));
        self.since[i] = Some(since);
        let started = !self.stalled[i] && now - since >= STALLED_AFTER;
        self.stalled[i] |= started;
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RADIATOR: FanId = FanId::Curve(CurveHeader::H2);

    fn speeds(fan: Option<(f64, f64)>, pump: Option<f64>) -> ChipSpeeds {
        let mut speeds = ChipSpeeds { pump_rpm: pump, ..ChipSpeeds::default() };
        if let Some((rpm, duty)) = fan {
            speeds.fans[1] = Tachometer { rpm: Some(rpm), duty: Some(duty) };
        }
        speeds
    }

    fn tick(watch: &mut StallWatch, second: u64, speeds: ChipSpeeds) -> Vec<FanId> {
        watch.observe(Duration::from_secs(second), Some(&speeds), None, [UNMEASURED_FLOOR; 6])
    }

    #[test]
    fn a_slow_pump_is_stalled_once_after_five_seconds() {
        let mut watch = StallWatch::default();
        tick(&mut watch, 0, speeds(None, Some(2800.0)));
        assert!(tick(&mut watch, 1, speeds(None, Some(300.0))).is_empty());
        assert!(tick(&mut watch, 5, speeds(None, Some(0.0))).is_empty());
        assert!(!watch.is_stalled(FanId::Pump));
        assert_eq!(tick(&mut watch, 6, speeds(None, Some(0.0))), [FanId::Pump]);
        assert!(watch.is_stalled(FanId::Pump));
        assert!(tick(&mut watch, 7, speeds(None, Some(0.0))).is_empty());
        tick(&mut watch, 8, speeds(None, Some(2750.0)));
        assert!(!watch.is_stalled(FanId::Pump));
    }

    #[test]
    fn a_pump_that_only_ever_crawls_is_a_stall() {
        let mut watch = StallWatch::default();
        for second in 0..5 {
            assert!(tick(&mut watch, second, speeds(None, Some(300.0))).is_empty());
        }
        assert_eq!(tick(&mut watch, 5, speeds(None, Some(300.0))), [FanId::Pump]);
        assert!(watch.pump_seen());
    }

    #[test]
    fn a_stall_stays_when_the_curve_drops_below_the_floor() {
        let mut watch = StallWatch::default();
        tick(&mut watch, 0, speeds(Some((1200.0, 40.0)), Some(2800.0)));
        for second in 1..=6 {
            tick(&mut watch, second, speeds(Some((0.0, 40.0)), Some(2800.0)));
        }
        assert!(watch.is_stalled(RADIATOR));
        assert!(tick(&mut watch, 7, speeds(Some((0.0, 20.0)), Some(2800.0))).is_empty());
        assert!(watch.is_stalled(RADIATOR), "it still hasn't turned");
        for second in 8..=20 {
            assert!(tick(&mut watch, second, speeds(Some((0.0, 40.0)), Some(2800.0))).is_empty(), "told once");
        }
        tick(&mut watch, 21, speeds(Some((600.0, 20.0)), Some(2800.0)));
        assert!(!watch.is_stalled(RADIATOR));
    }

    #[test]
    fn a_pump_seen_before_that_never_starts_is_a_stall() {
        let mut watch = StallWatch::default();
        watch.spun_before(FanId::Pump);
        for second in 0..5 {
            assert!(tick(&mut watch, second, speeds(None, Some(0.0))).is_empty());
        }
        assert_eq!(tick(&mut watch, 5, speeds(None, Some(0.0))), [FanId::Pump]);
    }

    #[test]
    fn an_empty_header_is_no_stall_and_a_vanished_reading_is() {
        let mut never = StallWatch::default();
        for second in 0..10 {
            tick(&mut never, second, speeds(None, Some(0.0)));
        }
        assert!(!never.is_stalled(FanId::Pump));
        let mut vanished = StallWatch::default();
        tick(&mut vanished, 0, speeds(None, Some(2800.0)));
        for second in 1..=6 {
            tick(&mut vanished, second, speeds(None, None));
        }
        assert!(vanished.is_stalled(FanId::Pump));
        assert!(vanished.pump_seen());
    }

    #[test]
    fn failed_reads_and_fans_below_their_floor_are_no_stalls() {
        let mut watch = StallWatch::default();
        tick(&mut watch, 0, speeds(Some((1200.0, 40.0)), Some(2800.0)));
        for second in 1..=10 {
            assert!(watch.observe(Duration::from_secs(second), None, None, [UNMEASURED_FLOOR; 6]).is_empty());
        }
        for second in 11..=20 {
            tick(&mut watch, second, speeds(Some((0.0, 15.0)), Some(2800.0)));
        }
        assert!(!watch.is_stalled(RADIATOR));
        for second in 21..=27 {
            tick(&mut watch, second, speeds(Some((0.0, 40.0)), Some(2800.0)));
        }
        assert!(watch.is_stalled(RADIATOR));
        watch.observe(Duration::from_secs(28), Some(&speeds(Some((0.0, 40.0)), Some(2800.0))), Some(CurveHeader::H2), [25.0; 6]);
        assert!(!watch.is_stalled(RADIATOR), "a fan being tested is meant to stop");
    }
}
