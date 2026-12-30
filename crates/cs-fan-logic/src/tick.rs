//! One tick: a round of readings in, a speed for each header out.

use std::time::Duration;

use crate::duty::{CurveHeader, Duty};
use crate::fan::{Engine, FanSettings};
use crate::measure::{self, FanMap, FanTest, Step};
use crate::reading::{Reading, SensorId, SensorKind, TempReading};
use crate::stall::UNMEASURED_FLOOR;

/// So many failed reads in a row declare the failsafe.
const FAILURES: u8 = 3;
/// Ticks come once a second. After a longer gap, such as sleep, nothing remembered can be trusted.
const LONGEST_GAP: Duration = Duration::from_secs(5);

/// The speeds to write. There is no pump field: the writer adds it, at 100%.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FanFrame {
    /// None: the BIOS keeps this header. One that was driven before must be handed back.
    pub fans: [Option<Duty>; 6],
}

#[derive(Debug, Clone, Copy)]
pub struct TickInput<'a> {
    pub now: Duration,
    pub temps: &'a [TempReading],
    /// Only the fan test reads these.
    pub rpm: [Reading<f64>; 6],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hot {
    pub sensor: SensorId,
    pub kind: SensorKind,
    pub celsius: f64,
}

/// Why this tick is at full speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FullSpeed {
    Hot(Hot),
    MissingReading,
    /// Time stood still, went back or jumped.
    Clock,
}

/// The failsafe as the app shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Failsafe {
    Hot(Hot),
    SensorsLost,
}

/// What one fan's curve asked for, and the averaged temperature it read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub target: f64,
    pub following: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aborted {
    FullSpeed,
    LostRpm,
    NotDriven,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TestStatus {
    Idle,
    Running {
        header: CurveHeader,
        duty: Duty,
    },
    /// Told once. The new lowest speed is already in use. Save the map.
    Done {
        header: CurveHeader,
        map: FanMap,
    },
    /// Told once. Nothing changed.
    Aborted {
        header: CurveHeader,
        why: Aborted,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SafetyStatus {
    pub full_speed: Option<FullSpeed>,
    pub failsafe: Option<Failsafe>,
    /// Failed reads in a row, counted to 3.
    pub failures: u8,
    /// False without a CPU reading, or with a stale one: FanGuard then gets no beat.
    pub may_beat: bool,
    pub test: TestStatus,
    pub fans: [Option<Shown>; 6],
}

/// A temperature that is needed has never been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no {0:?} temperature has been read")]
pub struct NotArmed(pub SensorKind);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TestRefused {
    #[error("that fan isn't driven, so it can't be tested")]
    NotDriven,
    #[error("a fan is being tested already")]
    Busy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a stop speed must be 0 to 100%")]
pub struct BadFloor;

#[derive(Debug, Clone, Copy)]
struct Fan {
    settings: FanSettings,
    engine: Engine,
}

#[derive(Debug, Clone)]
pub struct LogicState {
    /// Every sensor that has read well, at arming or since. One that goes missing is a failed read.
    listed: Vec<(SensorId, SensorKind)>,
    fans: [Option<Fan>; 6],
    stops_below: [Option<f64>; 6],
    test: Option<FanTest>,
    failures: u8,
    last: Option<Duration>,
}

impl LogicState {
    /// `fans` holds the headers the user confirmed. The CPU, the GPU core and everything a curve follows must have been read.
    pub fn arm(fans: [Option<FanSettings>; 6], temps: &[TempReading]) -> Result<Self, NotArmed> {
        let listed = temps.iter().filter(|t| t.celsius().is_some()).map(|t| (t.id, t.kind)).collect();
        let mut state = Self { listed, fans: [None; 6], stops_below: [None; 6], test: None, failures: 0, last: None };
        state.need(&[SensorKind::Cpu, SensorKind::GpuCore])?;
        for (header, settings) in CurveHeader::ALL.into_iter().zip(fans) {
            state.set_fan(header, settings)?;
        }
        Ok(state)
    }

    fn need(&self, kinds: &[SensorKind]) -> Result<(), NotArmed> {
        match kinds.iter().find(|&&kind| !self.listed.iter().any(|&(_, listed)| listed == kind)) {
            Some(&missing) => Err(NotArmed(missing)),
            None => Ok(()),
        }
    }

    /// Sets up a header, or gives it back to the BIOS with None. A curve that follows a sensor never read is taken all
    /// the same: every fan then runs at full speed until that sensor has been read, and the error names it.
    pub fn set_fan(&mut self, header: CurveHeader, settings: Option<FanSettings>) -> Result<(), NotArmed> {
        let slot = &mut self.fans[header.index()];
        *slot = settings.map(|settings| {
            let mut engine = slot.map_or_else(Engine::default, |fan| fan.engine);
            if slot.is_some_and(|fan| fan.settings.source != settings.source) {
                engine.change_source();
            }
            Fan { settings, engine }
        });
        settings.map_or(Ok(()), |settings| self.need(settings.source.needs()))
    }

    /// Takes over what an earlier fan test found. A value outside 0 to 100 is damaged: the fan runs at full speed until
    /// a good one is set, and the error says so. Pass NaN for a saved value that can't be read.
    pub fn set_stops_below(&mut self, header: CurveHeader, percent: Option<f64>) -> Result<(), BadFloor> {
        let good = percent.is_none_or(|p| (0.0..=100.0).contains(&p));
        self.stops_below[header.index()] = if good { percent } else { Some(100.0) };
        if good { Ok(()) } else { Err(BadFloor) }
    }

    /// The speed below which a standing fan is no stall, for [`crate::StallWatch`].
    pub fn stall_floors(&self) -> [f64; 6] {
        self.stops_below.map(|stops| stops.unwrap_or(UNMEASURED_FLOOR))
    }

    /// One fan at a time: two held near their slowest could leave too little airflow.
    pub fn start_test(&mut self, header: CurveHeader) -> Result<(), TestRefused> {
        if self.test.is_some() {
            return Err(TestRefused::Busy);
        }
        if self.fans[header.index()].is_none() {
            return Err(TestRefused::NotDriven);
        }
        self.test = Some(FanTest::new(header));
        Ok(())
    }

    pub fn stop_test(&mut self) {
        self.test = None;
    }

    pub fn testing(&self) -> Option<CurveHeader> {
        self.test.map(|test| test.header())
    }
}

fn hot(reading: &TempReading) -> Option<Hot> {
    // Not only sensible values: anything at or over the limit is a reason to cool.
    let celsius = reading.value.fresh()?;
    let limit = reading.kind.limit()?;
    (celsius >= limit).then_some(Hot { sensor: reading.id, kind: reading.kind, celsius })
}

fn read_well(temps: &[TempReading], id: SensorId, kind: SensorKind) -> bool {
    let mut same = temps.iter().filter(|t| t.id == id).peekable();
    same.peek().is_some() && same.all(|t| t.kind == kind && t.celsius().is_some())
}

/// Speeds for this second. Headers nobody set up get none.
pub fn tick(state: &mut LogicState, input: &TickInput) -> (FanFrame, SafetyStatus) {
    let elapsed = match state.last {
        None => Some(Duration::ZERO),
        Some(last) => input.now.checked_sub(last).filter(|gap| !gap.is_zero() && *gap <= LONGEST_GAP),
    };
    state.last = Some(input.now);

    let hot = input.temps.iter().find_map(hot);
    // One that turns up late, such as a hotspot, must not be able to vanish unnoticed either.
    for reading in input.temps {
        if reading.celsius().is_some() && !state.listed.iter().any(|&(id, _)| id == reading.id) {
            state.listed.push((reading.id, reading.kind));
        }
    }
    // A curve that follows a sensor never read counts as a failed read, as in C#.
    let unread = state.fans.iter().flatten().any(|fan| state.need(fan.settings.source.needs()).is_err());
    let missing = unread || state.listed.iter().any(|&(id, kind)| !read_well(input.temps, id, kind));
    state.failures = if missing { (state.failures + 1).min(FAILURES) } else { 0 };
    let full_speed = hot
        .map(FullSpeed::Hot)
        .or(missing.then_some(FullSpeed::MissingReading))
        .or(elapsed.is_none().then_some(FullSpeed::Clock));
    let failsafe = hot.map(Failsafe::Hot).or((state.failures >= FAILURES).then_some(Failsafe::SensorsLost));

    let mut frame = FanFrame::default();
    let mut shown: [Option<Shown>; 6] = [None; 6];
    let outputs = frame.fans.iter_mut().zip(shown.iter_mut());
    for ((slot, stops), (duty, show)) in state.fans.iter_mut().zip(state.stops_below).zip(outputs) {
        let Some(Fan { settings, engine }) = slot else { continue };
        let temperature = if full_speed.is_none() { settings.source.temperature(input.temps) } else { None };
        let percent = match (temperature, elapsed) {
            (Some(celsius), Some(elapsed)) => {
                let ramp = settings.response.ramp();
                engine.evaluate(celsius, &settings.curve, settings.hysteresis, ramp, measure::floor(stops), elapsed)
            }
            _ => engine.force_full(),
        };
        *duty = Some(Duty::of(percent));
        *show = Some(Shown { target: engine.target(), following: engine.following() });
    }

    let test = match state.test.as_mut() {
        None => TestStatus::Idle,
        Some(test) => {
            let header = test.header();
            let index = header.index();
            if full_speed.is_some() {
                TestStatus::Aborted { header, why: Aborted::FullSpeed }
            } else if frame.fans[index].is_none() {
                TestStatus::Aborted { header, why: Aborted::NotDriven }
            } else {
                match test.advance(input.now, input.rpm[index]) {
                    Step::Hold(duty) => {
                        frame.fans[index] = Some(duty);
                        TestStatus::Running { header, duty }
                    }
                    Step::Done(map) => {
                        state.stops_below[index] = map.stops_below;
                        // This tick's speed was worked out with the old floor.
                        let floor = measure::floor(map.stops_below);
                        frame.fans[index] = frame.fans[index].map(|duty| Duty::of(duty.percent().max(floor)));
                        TestStatus::Done { header, map }
                    }
                    Step::LostRpm => TestStatus::Aborted { header, why: Aborted::LostRpm },
                }
            }
        }
    };
    if matches!(test, TestStatus::Done { .. } | TestStatus::Aborted { .. }) {
        state.test = None;
    }

    // A read that just failed still beats: the fans are at 100%, and without a beat the BIOS would take them.
    let mut cpu = input.temps.iter().filter(|t| t.kind == SensorKind::Cpu).peekable();
    let may_beat = cpu.peek().is_some() && cpu.all(|t| t.value != Reading::Stale);
    (frame, SafetyStatus { full_speed, failsafe, failures: state.failures, may_beat, test, fans: shown })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::Profile;
    use crate::reading::Source;

    const CPU: usize = 0;
    const GPU: usize = 1;
    const BOARD: usize = 2;
    const HOTSPOT: usize = 3;

    fn temps(cpu: f64, gpu: f64) -> [TempReading; 4] {
        let read = |id, kind, celsius| TempReading { id: SensorId(id), kind, value: Reading::Fresh(celsius) };
        [
            read(0, SensorKind::Cpu, cpu),
            read(1, SensorKind::GpuCore, gpu),
            read(2, SensorKind::Board, 35.0),
            read(3, SensorKind::GpuHotspot, gpu),
        ]
    }

    fn follows(source: Source) -> Option<FanSettings> {
        Some(FanSettings { source, ..FanSettings::default() })
    }

    /// Header 2 only, as the radiator on the verified board.
    fn armed(source: Source) -> LogicState {
        LogicState::arm([None, follows(source), None, None, None, None], &temps(45.0, 40.0)).unwrap()
    }

    fn at(state: &mut LogicState, second: u64, temps: &[TempReading]) -> (FanFrame, SafetyStatus) {
        tick(state, &TickInput { now: Duration::from_secs(second), temps, rpm: [Reading::Fresh(900.0); 6] })
    }

    fn percent(frame: FanFrame) -> f64 {
        frame.fans[1].unwrap().percent()
    }

    /// Ticks for 30 seconds, long enough to come down from the full-speed start.
    fn settle_from(state: &mut LogicState, start: u64) -> f64 {
        let mut last = 100.0;
        for second in start..start + 30 {
            last = percent(at(state, second, &temps(45.0, 40.0)).0);
        }
        last
    }

    fn settle(state: &mut LogicState) -> f64 {
        settle_from(state, 0)
    }

    #[test]
    fn only_set_up_headers_get_a_speed_and_release_gives_one_back() {
        let mut state = armed(Source::Cpu);
        for (second, cpu) in [(0, 45.0), (1, 95.0)] {
            let frame = at(&mut state, second, &temps(cpu, 40.0)).0;
            let driven: Vec<bool> = frame.fans.iter().map(Option::is_some).collect();
            assert_eq!(driven, [false, true, false, false, false, false]);
        }
        state.set_fan(CurveHeader::H2, None).unwrap();
        assert_eq!(at(&mut state, 2, &temps(95.0, 40.0)).0, FanFrame::default());
    }

    #[test]
    fn a_fan_starts_at_full_speed_and_comes_down_to_its_curve() {
        let mut state = armed(Source::Cpu);
        assert_eq!(percent(at(&mut state, 0, &temps(45.0, 40.0)).0), 100.0);
        assert_eq!(percent(at(&mut state, 1, &temps(45.0, 40.0)).0), 90.0);
        assert_eq!(settle_from(&mut state, 2), 39.5);
    }

    #[test]
    fn each_source_follows_its_own_sensors() {
        let readings = temps(45.0, 80.0);
        for (source, expected) in [(Source::Cpu, 45.0), (Source::Gpu, 80.0), (Source::Board, 35.0), (Source::Maximum, 80.0)] {
            assert_eq!(source.temperature(&readings), Some(expected));
        }
        let mut with_hotspot = temps(45.0, 60.0);
        with_hotspot[HOTSPOT].value = Reading::Fresh(88.0);
        assert_eq!(Source::Gpu.temperature(&with_hotspot), Some(88.0));
    }

    #[test]
    fn a_hot_cpu_or_gpu_beats_every_curve_at_once() {
        for (cpu, gpu) in [(90.0, 40.0), (45.0, 90.0), (110.0, 100.0), (200.0, 40.0)] {
            let mut state = armed(Source::Cpu);
            settle(&mut state);
            let (frame, status) = at(&mut state, 30, &temps(cpu, gpu));
            assert_eq!(percent(frame), 100.0);
            assert!(matches!(status.failsafe, Some(Failsafe::Hot(_))), "{cpu} {gpu}");
        }
    }

    #[test]
    fn hotspot_and_memory_junction_have_their_own_limit() {
        for kind in [SensorKind::GpuHotspot, SensorKind::GpuMemoryJunction] {
            for (celsius, expected) in [(95.0, false), (104.0, false), (105.0, true)] {
                let mut readings = temps(45.0, 70.0).to_vec();
                readings.push(TempReading { id: SensorId(9), kind, value: Reading::Fresh(celsius) });
                let status = at(&mut armed(Source::Cpu), 0, &readings).1;
                assert_eq!(status.failsafe.is_some(), expected, "{kind:?} {celsius}");
            }
        }
    }

    #[test]
    fn one_failed_read_is_full_speed_and_three_declare_the_failsafe() {
        for bad in [Reading::Failed, Reading::Stale, Reading::Fresh(f64::NAN), Reading::Fresh(0.0), Reading::Fresh(-49.0)] {
            let mut state = armed(Source::Cpu);
            settle(&mut state);
            let mut readings = temps(45.0, 40.0);
            readings[CPU].value = bad;
            for (second, failures) in [(30, 1), (31, 2), (32, 3), (33, 3)] {
                let (frame, status) = at(&mut state, second, &readings);
                assert_eq!(percent(frame), 100.0);
                assert_eq!(status.failures, failures);
                assert_eq!(status.failsafe, (failures == 3).then_some(Failsafe::SensorsLost));
                assert_eq!(status.may_beat, bad != Reading::Stale);
            }
            let (frame, status) = at(&mut state, 34, &temps(45.0, 40.0));
            assert_eq!((status.failures, status.failsafe), (0, None));
            assert_eq!(percent(frame), 90.0, "comes down slowly");
        }
    }

    #[test]
    fn a_sensor_that_disappears_is_a_failed_read() {
        // No curve follows the GPU or the board here. They were read when arming, so losing one still counts.
        for lost in [GPU, BOARD, HOTSPOT] {
            let mut state = armed(Source::Cpu);
            settle(&mut state);
            let mut readings = temps(45.0, 40.0).to_vec();
            readings.remove(lost);
            let (frame, status) = at(&mut state, 30, &readings);
            assert_eq!(percent(frame), 100.0);
            assert_eq!(status.full_speed, Some(FullSpeed::MissingReading));
        }
        let mut state = armed(Source::Cpu);
        settle(&mut state);
        assert_eq!(percent(at(&mut state, 30, &[]).0), 100.0);
    }

    #[test]
    fn does_not_arm_without_the_temperatures_it_needs() {
        let fans = [None, follows(Source::Board), None, None, None, None];
        for (lost, kind) in [(CPU, SensorKind::Cpu), (GPU, SensorKind::GpuCore), (BOARD, SensorKind::Board)] {
            let mut readings = temps(45.0, 40.0);
            readings[lost].value = Reading::Failed;
            assert_eq!(LogicState::arm(fans, &readings).map(|_| ()), Err(NotArmed(kind)));
        }
        let two = &temps(45.0, 40.0)[..2];
        let mut state = LogicState::arm([None; 6], two).unwrap();
        assert_eq!(state.set_fan(CurveHeader::H1, follows(Source::Maximum)), Err(NotArmed(SensorKind::Board)));
        assert_eq!(at(&mut state, 0, two).0.fans[0], Some(Duty::FULL));
    }

    #[test]
    fn a_fan_moved_to_a_sensor_never_read_means_full_speed_until_it_is_read() {
        let all = temps(45.0, 40.0);
        let no_board = &all[..BOARD];
        let both = [follows(Source::Cpu), follows(Source::Cpu), None, None, None, None];
        let mut state = LogicState::arm(both, no_board).unwrap();
        for second in 0..30 {
            at(&mut state, second, no_board);
        }
        assert_eq!(state.set_fan(CurveHeader::H2, follows(Source::Board)), Err(NotArmed(SensorKind::Board)));
        for second in 30..33 {
            let (frame, status) = at(&mut state, second, no_board);
            assert_eq!(frame.fans[..2], [Some(Duty::FULL); 2]);
            assert_eq!(status.full_speed, Some(FullSpeed::MissingReading));
            assert_eq!(status.failsafe.is_some(), second == 32);
        }
        let (frame, status) = at(&mut state, 33, &all);
        assert_eq!((status.full_speed, status.failsafe), (None, None));
        assert_eq!(percent(frame), 90.0, "follows the new curve from full speed");
    }

    #[test]
    fn no_beat_without_a_cpu_reading() {
        let all = temps(45.0, 40.0);
        let mut state = armed(Source::Cpu);
        assert!(at(&mut state, 0, &all).1.may_beat);
        assert!(!at(&mut state, 1, &[]).1.may_beat);
        assert!(!at(&mut state, 2, &all[GPU..]).1.may_beat);
    }

    #[test]
    fn a_damaged_stop_speed_keeps_the_fan_at_full_speed_until_a_good_one() {
        for damaged in [100.5, 1000.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut state = armed(Source::Cpu);
            settle(&mut state);
            assert_eq!(state.set_stops_below(CurveHeader::H2, Some(damaged)), Err(BadFloor));
            assert_eq!(percent(at(&mut state, 30, &temps(45.0, 40.0)).0), 100.0, "{damaged}");
            assert_eq!(settle_from(&mut state, 31), 100.0, "{damaged}");
            assert_eq!(state.stall_floors()[1], 100.0);
            assert_eq!(state.set_stops_below(CurveHeader::H2, Some(30.0)), Ok(()));
            assert_eq!(settle_from(&mut state, 61), 39.5);
        }
    }

    #[test]
    fn a_clock_that_stands_goes_back_or_jumps_means_full_speed() {
        for second in [29, 5, 29 + 6, 29 + 8 * 3600] {
            let mut state = armed(Source::Cpu);
            settle(&mut state);
            let (frame, status) = at(&mut state, second, &temps(45.0, 40.0));
            assert_eq!(status.full_speed, Some(FullSpeed::Clock), "{second}");
            assert_eq!(percent(frame), 100.0);
        }
    }

    #[test]
    fn the_test_holds_one_fan_and_then_raises_its_floor() {
        let both = [follows(Source::Cpu), follows(Source::Cpu), None, None, None, None];
        let mut state = LogicState::arm(both, &temps(45.0, 40.0)).unwrap();
        assert_eq!(state.start_test(CurveHeader::H3), Err(TestRefused::NotDriven));
        state.start_test(CurveHeader::H2).unwrap();
        assert_eq!(state.start_test(CurveHeader::H1), Err(TestRefused::Busy));
        let (mut held, mut lowest) = (100.0, 100.0_f64);
        let mut found = None;
        for second in 0..60 {
            let mut rpm = [Reading::Fresh(900.0); 6];
            rpm[1] = Reading::Fresh(if held < 40.0 { 0.0 } else { 900.0 });
            let (frame, status) =
                tick(&mut state, &TickInput { now: Duration::from_secs(second), temps: &temps(45.0, 40.0), rpm });
            if let TestStatus::Running { duty, .. } = status.test {
                assert_eq!(frame.fans[1], Some(duty));
                held = duty.percent();
                lowest = lowest.min(held);
            }
            if let TestStatus::Done { map, .. } = status.test {
                found = Some(map.stops_below);
            }
        }
        assert_eq!((lowest, found), (15.0, Some(Some(40.0))));
        assert_eq!(state.stall_floors()[1], 40.0);
        assert_eq!(settle_from(&mut state, 60), 45.0);
    }

    #[test]
    fn heat_or_a_lost_reading_ends_the_test_on_that_tick() {
        let mut lost = temps(45.0, 40.0);
        lost[GPU].value = Reading::Failed;
        for bad in [lost, temps(95.0, 40.0)] {
            let mut state = armed(Source::Cpu);
            state.start_test(CurveHeader::H2).unwrap();
            settle(&mut state);
            let (frame, status) = at(&mut state, 30, &bad);
            assert_eq!(percent(frame), 100.0);
            assert_eq!(status.test, TestStatus::Aborted { header: CurveHeader::H2, why: Aborted::FullSpeed });
            assert_eq!((state.testing(), state.stall_floors()), (None, [UNMEASURED_FLOOR; 6]));
            assert_eq!(at(&mut state, 31, &temps(45.0, 40.0)).1.test, TestStatus::Idle);
        }
    }

    #[test]
    fn a_missing_rpm_ends_the_test_and_changes_nothing() {
        let mut state = armed(Source::Cpu);
        state.set_stops_below(CurveHeader::H2, Some(50.0)).unwrap();
        state.start_test(CurveHeader::H2).unwrap();
        let input = TickInput { now: Duration::ZERO, temps: &temps(45.0, 40.0), rpm: [Reading::Failed; 6] };
        let status = tick(&mut state, &input).1;
        assert_eq!(status.test, TestStatus::Aborted { header: CurveHeader::H2, why: Aborted::LostRpm });
        assert_eq!(state.stall_floors()[1], 50.0);
    }

    #[test]
    fn a_fan_that_moves_to_a_hotter_sensor_follows_it_at_once() {
        let mut state = armed(Source::Cpu);
        settle(&mut state);
        let silent = FanSettings { curve: Profile::Silent.curve(), source: Source::Gpu, ..FanSettings::default() };
        state.set_fan(CurveHeader::H2, Some(silent)).unwrap();
        let status = at(&mut state, 30, &temps(45.0, 80.0)).1;
        assert_eq!(status.fans[1].and_then(|shown| shown.following), Some(80.0));
    }

    #[test]
    fn moving_to_a_cooler_sensor_does_not_slow_the_fan_on_that_tick() {
        let mut state = armed(Source::Gpu);
        let hot = temps(45.0, 80.0);
        for second in 0..30 {
            at(&mut state, second, &hot);
        }
        state.set_fan(CurveHeader::H2, follows(Source::Cpu)).unwrap();
        let (frame, status) = at(&mut state, 30, &hot);
        assert_eq!((percent(frame), status.fans[1].and_then(|shown| shown.following)), (100.0, Some(80.0)));
        // Then the average comes down to the new sensor as usual.
        for second in 31..90 {
            at(&mut state, second, &hot);
        }
        assert!(percent(at(&mut state, 90, &hot).0) < 50.0);
    }

    #[test]
    fn a_sensor_that_turns_up_late_cannot_vanish_unnoticed() {
        let all = temps(45.0, 40.0);
        let without_hotspot = &all[..HOTSPOT];
        let mut state = LogicState::arm([None, follows(Source::Gpu), None, None, None, None], without_hotspot).unwrap();
        let mut hotspot = all;
        hotspot[HOTSPOT].value = Reading::Fresh(88.0);
        at(&mut state, 0, without_hotspot);
        at(&mut state, 1, &hotspot);
        let (frame, status) = at(&mut state, 2, without_hotspot);
        assert_eq!(status.full_speed, Some(FullSpeed::MissingReading));
        assert_eq!(percent(frame), 100.0);
    }

    #[test]
    fn the_tick_that_ends_a_test_already_keeps_the_new_floor() {
        let mut state = armed(Source::Cpu);
        state.start_test(CurveHeader::H2).unwrap();
        let mut held = 100.0;
        for second in 0..60 {
            let rpm = [Reading::Fresh(if held < 40.0 { 0.0 } else { 900.0 }); 6];
            let input = TickInput { now: Duration::from_secs(second), temps: &temps(45.0, 40.0), rpm };
            let (frame, status) = tick(&mut state, &input);
            held = percent(frame);
            if matches!(status.test, TestStatus::Done { .. }) {
                // The curve alone asks for 39.5 here, where this fan stands still.
                assert_eq!(held, 45.0);
                return;
            }
        }
        panic!("the test never finished");
    }
}
