//! The rules that must hold for any settings, readings and order of times.

use std::time::Duration;

use proptest::prelude::*;

use crate::curve::{Curve, Point};
use crate::duty::{CurveHeader, Duty};
use crate::fan::{FanSettings, Hysteresis, Response};
use crate::measure::{self, FanTest, STEPS, Step};
use crate::reading::{MAX_AGE, Reading, SensorId, SensorKind, Source, TempReading};
use crate::stall::{ChipSpeeds, FanId, PUMP_STOPPED_BELOW, StallWatch, Tachometer, UNMEASURED_FLOOR};
use crate::tick::{LogicState, TestStatus, TickInput, tick};

const KINDS: [SensorKind; 6] = [
    SensorKind::Cpu,
    SensorKind::GpuCore,
    SensorKind::Board,
    SensorKind::GpuHotspot,
    SensorKind::GpuMemoryJunction,
    SensorKind::GpuOther,
];

fn number() -> impl Strategy<Value = f64> {
    prop_oneof![4 => 1.0..150.0, 1 => any::<f64>(), 1 => Just(f64::NAN), 1 => Just(f64::INFINITY), 1 => Just(0.0)]
}

fn reading() -> impl Strategy<Value = Reading<f64>> {
    prop_oneof![8 => number().prop_map(Reading::Fresh), 1 => Just(Reading::Stale), 1 => Just(Reading::Failed)]
}

/// Sensor `n` has the kind `KINDS[n]`, mostly. Some go missing, come twice or change their kind.
fn temps() -> impl Strategy<Value = Vec<TempReading>> {
    let one = (0..KINDS.len(), prop::option::weighted(0.05, 0..KINDS.len()), reading())
        .prop_map(|(n, other, value)| TempReading { id: SensorId(n as u16), kind: KINDS[other.unwrap_or(n)], value });
    prop::collection::vec(one, 0..9)
}

fn healthy(cpu: f64, gpu: f64, board: f64) -> Vec<TempReading> {
    [cpu, gpu, board]
        .into_iter()
        .enumerate()
        .map(|(n, c)| TempReading { id: SensorId(n as u16), kind: KINDS[n], value: Reading::Fresh(c) })
        .collect()
}

fn curve(rising: bool) -> impl Strategy<Value = Curve> {
    prop::collection::vec(0.0..=100.0_f64, 8).prop_map(move |mut percent| {
        if rising {
            percent.sort_by(f64::total_cmp);
        }
        let points: Vec<Point> =
            percent.iter().zip(0..8_u8).map(|(&percent, i)| Point { celsius: 30.0 + 10.0 * f64::from(i), percent }).collect();
        Curve::new(&points).unwrap()
    })
}

fn settings(rising: bool) -> impl Strategy<Value = FanSettings> {
    let source = prop::sample::select(vec![Source::Cpu, Source::Gpu, Source::Board, Source::Maximum]);
    let response = prop::sample::select(vec![Response::Fast, Response::Normal, Response::Calm, Response::Slow]);
    (curve(rising), source, response, 0.0..=10.0_f64).prop_map(|(curve, source, response, degrees)| FanSettings {
        curve,
        source,
        response,
        hysteresis: Hysteresis::new(degrees).unwrap(),
    })
}

fn fans(rising: bool) -> impl Strategy<Value = [Option<FanSettings>; 6]> {
    prop::array::uniform6(prop::option::of(settings(rising)))
}

fn armed(fans: [Option<FanSettings>; 6]) -> LogicState {
    LogicState::arm(fans, &healthy(45.0, 40.0, 35.0)).unwrap()
}

fn run(state: &mut LogicState, millis: u64, temps: &[TempReading]) -> [Option<Duty>; 6] {
    let input = TickInput { now: Duration::from_millis(millis), temps, rpm: [Reading::Fresh(900.0); 6] };
    tick(state, &input).0.fans
}

/// Ordinary seconds of healthy readings, to get the fans away from their start.
fn warm_up(state: &mut LogicState, history: &[(f64, f64, f64)]) -> u64 {
    let mut millis = 0;
    for &(cpu, gpu, board) in history {
        millis += 1000;
        run(state, millis, &healthy(cpu, gpu, board));
    }
    millis
}

fn history() -> impl Strategy<Value = Vec<(f64, f64, f64)>> {
    prop::collection::vec((1.0..89.0_f64, 1.0..89.0_f64, 1.0..89.0_f64), 0..30)
}

/// Milliseconds since the tick before: mostly a second, sometimes none or far too many.
fn gap() -> impl Strategy<Value = u64> {
    prop_oneof![8 => 500..1500_u64, 1 => Just(0_u64), 1 => 1500..=5000_u64, 1 => 5001..100_000_u64]
}

/// Which of the three healthy sensors is broken, and how. None as the reading: it is gone.
fn broken() -> impl Strategy<Value = Option<(usize, Option<Reading<f64>>)>> {
    let how = prop::sample::select(vec![
        None,
        Some(Reading::Failed),
        Some(Reading::Stale),
        Some(Reading::Fresh(f64::NAN)),
        Some(Reading::Fresh(0.0)),
    ]);
    prop::option::weighted(0.15, (0..3_usize, how))
}

proptest! {
    #[test]
    fn any_input_keeps_the_limits(
        fans in fans(false),
        ticks in prop::collection::vec((any::<u64>(), 0..20_000_u64, any::<bool>(), temps(), reading(), 0..6_usize), 1..60),
    ) {
        let mut state = armed(fans);
        let mut now = 0_u64;
        for (wild, step, jump, temps, rpm, test) in ticks {
            // Mostly forward by a little, sometimes to anywhere.
            now = if jump && step < 2000 { wild } else { now.saturating_add(step % 1500) };
            let _ = state.start_test(CurveHeader::ALL[test]);
            let input = TickInput { now: Duration::from_millis(now), temps: &temps, rpm: [rpm; 6] };
            let (frame, status) = tick(&mut state, &input);
            for (duty, settings) in frame.fans.iter().zip(fans) {
                prop_assert_eq!(duty.is_some(), settings.is_some());
                prop_assert!(duty.is_none_or(|d| (15.0..=100.0).contains(&d.percent())));
            }
            prop_assert!(status.failures <= 3);
        }
    }

    #[test]
    fn a_reached_limit_wins_on_the_same_tick(
        fans in fans(false), history in history(), mut temps in temps(), n in 0..5_usize, over in 0.0..1000.0_f64,
    ) {
        let kind = [SensorKind::Cpu, SensorKind::GpuCore, SensorKind::GpuHotspot, SensorKind::GpuMemoryJunction, SensorKind::GpuOther][n];
        let value = Reading::Fresh(kind.limit().unwrap_or(0.0) + over);
        temps.push(TempReading { id: SensorId(99), kind, value });
        let mut state = armed(fans);
        let _ = state.start_test(CurveHeader::H1);
        let millis = warm_up(&mut state, &history);
        for duty in run(&mut state, millis + 1000, &temps).into_iter().flatten() {
            prop_assert_eq!(duty, Duty::FULL);
        }
    }

    #[test]
    fn a_failed_reading_never_lowers_a_fan(
        fans in fans(false), history in history(), lost in 0..3_usize,
        bad in prop_oneof![Just(Reading::<f64>::Failed),Just(Reading::Stale), Just(Reading::Fresh(f64::NAN)), Just(Reading::Fresh(0.0))],
        gone in any::<bool>(),
    ) {
        let mut state = armed(fans);
        let millis = warm_up(&mut state, &history);
        let mut temps = healthy(45.0, 40.0, 35.0);
        if gone {
            temps.remove(lost);
        } else {
            temps[lost].value = bad;
        }
        for duty in run(&mut state, millis + 1000, &temps).into_iter().flatten() {
            prop_assert_eq!(duty, Duty::FULL);
        }
    }

    #[test]
    fn hotter_never_gives_a_slower_fan_on_a_rising_curve(
        fans in fans(true), history in history(), cool in (1.0..150.0_f64, 1.0..150.0_f64, 1.0..150.0_f64),
        more in (0.0..50.0_f64, 0.0..50.0_f64, 0.0..50.0_f64),
    ) {
        let mut state = armed(fans);
        let millis = warm_up(&mut state, &history) + 1000;
        let mut hotter = state.clone();
        let low = run(&mut state, millis, &healthy(cool.0, cool.1, cool.2));
        let warmer = healthy((cool.0 + more.0).min(150.0), (cool.1 + more.1).min(150.0), (cool.2 + more.2).min(150.0));
        let high = run(&mut hotter, millis, &warmer);
        for (low, high) in low.into_iter().zip(high) {
            prop_assert!(low <= high || low.zip(high).is_some_and(|(l, h)| l.percent() - h.percent() < 1e-9));
        }
    }

    #[test]
    fn any_run_is_full_speed_when_it_must_be_and_slows_no_faster_than_its_ramp(
        fans in fans(false),
        moments in prop::collection::vec((gap(), (1.0..120.0_f64, 1.0..120.0_f64, 1.0..120.0_f64), broken()), 1..80),
    ) {
        let mut state = armed(fans);
        let (mut millis, mut failures) = (0_u64, 0_u8);
        let mut before = fans.map(|fan| fan.map(|_| Duty::FULL));
        for (n, (gap, (cpu, gpu, board), broken)) in moments.into_iter().enumerate() {
            millis += gap;
            let mut temps = healthy(cpu, gpu, board);
            match broken {
                Some((i, Some(value))) => temps[i].value = value,
                Some((i, None)) => {
                    temps.remove(i);
                }
                None => {}
            }
            let input = TickInput { now: Duration::from_millis(millis), temps: &temps, rpm: [Reading::Failed; 6] };
            let (frame, status) = tick(&mut state, &input);

            let hot = temps.iter().any(|t| t.kind.limit().is_some_and(|limit| t.value.fresh().is_some_and(|c| c >= limit)));
            let bad_clock = n > 0 && (gap == 0 || gap > 5000);
            failures = if broken.is_some() { (failures + 1).min(3) } else { 0 };
            let full = hot || bad_clock || broken.is_some();
            prop_assert_eq!(status.failures, failures);
            prop_assert_eq!(status.full_speed.is_some(), full);
            prop_assert_eq!(status.failsafe.is_some(), hot || failures == 3);
            // Sensor 0 is the CPU: gone or stale, there is no beat.
            prop_assert_eq!(status.may_beat, !matches!(broken, Some((0, None | Some(Reading::Stale)))));

            let seconds = if n == 0 { 0.0 } else { gap as f64 / 1000.0 };
            for ((duty, before), settings) in frame.fans.into_iter().zip(before).zip(fans) {
                let Some((duty, before, settings)) = duty.zip(before).zip(settings).map(|((d, b), s)| (d, b, s)) else { continue };
                if full {
                    prop_assert_eq!(duty, Duty::FULL);
                } else {
                    let lowest = before.percent() - settings.response.ramp().down * seconds;
                    prop_assert!(duty.percent() >= lowest - 1e-9, "{duty:?} after {before:?} in {seconds} s");
                }
            }
            before = frame.fans;
        }
    }

    #[test]
    fn hysteresis_never_leaves_a_fan_more_than_its_hold_behind(fans in fans(true), history in history()) {
        let mut state = armed(fans);
        for (n, (cpu, gpu, board)) in history.into_iter().enumerate() {
            let temps = healthy(cpu, gpu, board);
            let input = TickInput { now: Duration::from_secs(n as u64), temps: &temps, rpm: [Reading::Failed; 6] };
            let status = tick(&mut state, &input).1;
            for (shown, settings) in status.fans.into_iter().zip(fans) {
                let Some((shown, settings)) = shown.zip(settings) else { continue };
                if let Some(following) = shown.following {
                    let least = settings.curve.percent_at(following - settings.hysteresis.degrees());
                    prop_assert!(shown.target >= least - 1e-9);
                }
            }
        }
    }

    #[test]
    fn moving_between_sensors_never_lowers_the_target_on_that_tick(
        first in settings(true),
        moments in prop::collection::vec(
            (prop::sample::select(vec![Source::Cpu, Source::Gpu, Source::Board, Source::Maximum]),
             (1.0..89.0_f64, 1.0..89.0_f64, 1.0..89.0_f64)),
            1..60,
        ),
    ) {
        let mut state = armed([Some(first), None, None, None, None, None]);
        let (mut source, mut target) = (first.source, 0.0);
        for (n, (next, (cpu, gpu, board))) in moments.into_iter().enumerate() {
            state.set_fan(CurveHeader::H1, Some(FanSettings { source: next, ..first })).unwrap();
            let temps = healthy(cpu, gpu, board);
            let input = TickInput { now: Duration::from_secs(n as u64), temps: &temps, rpm: [Reading::Failed; 6] };
            let shown = tick(&mut state, &input).1.fans[0].unwrap();
            if next != source {
                prop_assert!(shown.target >= target - 1e-9, "{} after {target}", shown.target);
            }
            (source, target) = (next, shown.target);
        }
    }

    #[test]
    fn a_gpu_sensor_that_was_ever_read_cannot_vanish_unnoticed(
        present in prop::collection::vec(prop::array::uniform3(any::<bool>()), 1..40),
    ) {
        let mut state = armed([None; 6]);
        let mut seen = [false; 3];
        for (n, present) in present.into_iter().enumerate() {
            let mut temps = healthy(45.0, 40.0, 35.0);
            for (i, &here) in present.iter().enumerate() {
                if here {
                    temps.push(TempReading { id: SensorId(3 + i as u16), kind: KINDS[3 + i], value: Reading::Fresh(50.0) });
                }
            }
            let input = TickInput { now: Duration::from_secs(n as u64), temps: &temps, rpm: [Reading::Failed; 6] };
            let status = tick(&mut state, &input).1;
            let lost = seen.iter().zip(present).any(|(&seen, here)| seen && !here);
            prop_assert_eq!(status.full_speed.is_some(), lost);
            seen = std::array::from_fn(|i| seen[i] || present[i]);
        }
    }

    #[test]
    fn repeated_and_broken_off_tests_never_leave_a_fan_below_its_floor(
        fan in settings(false),
        stops_at in 0.0..=100.0_f64,
        glitches in prop::collection::vec(prop::bool::weighted(0.02), 1..200),
    ) {
        let mut state = armed([None, Some(fan), None, None, None, None]);
        let (mut held, mut found) = (100.0, None);
        for (n, glitch) in glitches.into_iter().enumerate() {
            let _ = state.start_test(CurveHeader::H2);
            let rpm = if glitch { Reading::Stale } else { Reading::Fresh(if held < stops_at { 0.0 } else { 900.0 }) };
            let temps = healthy(45.0, 40.0, 35.0);
            let input = TickInput { now: Duration::from_secs(n as u64), temps: &temps, rpm: [rpm; 6] };
            let (frame, status) = tick(&mut state, &input);
            held = frame.fans[1].unwrap().percent();
            if let TestStatus::Done { map, .. } = status.test {
                found = map.stops_below;
            }
            if matches!(status.test, TestStatus::Running { .. }) {
                prop_assert!(STEPS.contains(&held));
            } else {
                prop_assert!(held >= measure::floor(found), "{held} {found:?} {:?}", status.test);
            }
            prop_assert_eq!(state.stall_floors()[1], found.unwrap_or(UNMEASURED_FLOOR));
        }
    }

    #[test]
    fn a_finished_test_puts_the_floor_above_every_speed_that_stood_still(
        turns in prop::array::uniform9(any::<bool>()),
    ) {
        let mut test = FanTest::new(CurveHeader::H1);
        let mut map = None;
        test.advance(Duration::ZERO, Reading::Fresh(900.0));
        for (step, turns) in (1..).zip(turns) {
            let rpm = if turns { 900.0 } else { 0.0 };
            if let Step::Done(done) = test.advance(measure::SETTLE * step, Reading::Fresh(rpm)) {
                map = Some(done);
            }
        }
        let map = map.unwrap();
        let floor = measure::floor(map.stops_below);
        for point in map.points {
            prop_assert!(point.rpm > 0.0 || floor == 100.0 || floor > point.duty.percent());
        }
        prop_assert_eq!(map.stops_below.is_none(), turns.into_iter().all(|t| t));
    }

    #[test]
    fn a_pump_that_stays_slow_is_reported_and_one_that_turns_is_not(
        readings in prop::collection::vec(prop::sample::select(vec![None, Some(0.0), Some(300.0), Some(2800.0)]), 1..80),
    ) {
        let mut watch = StallWatch::default();
        let (mut seen, mut slow) = (false, 0_u32);
        for (second, pump_rpm) in (0..).zip(readings) {
            let speeds = ChipSpeeds { pump_rpm, ..ChipSpeeds::default() };
            watch.observe(Duration::from_secs(second), Some(&speeds), None, [UNMEASURED_FLOOR; 6]);
            seen |= pump_rpm.is_some_and(|rpm| rpm > 0.0);
            slow = if seen && pump_rpm.is_none_or(|rpm| rpm < PUMP_STOPPED_BELOW) { slow + 1 } else { 0 };
            // Six readings a second apart span five seconds.
            prop_assert_eq!(watch.is_stalled(FanId::Pump), slow >= 6);
        }
    }

    #[test]
    fn a_stall_warning_stands_until_the_fan_turns_or_is_tested(
        ticks in prop::collection::vec(
            (prop::bool::weighted(0.1), prop::sample::select(vec![15.0, 40.0]), prop::bool::weighted(0.05)),
            1..80,
        ),
    ) {
        let mut watch = StallWatch::default();
        for (second, (turning, duty, tested)) in (0..).zip(ticks) {
            let fan = FanId::Curve(CurveHeader::H1);
            let was = watch.is_stalled(fan);
            let mut speeds = ChipSpeeds::default();
            speeds.fans[0] = Tachometer { rpm: Some(if turning { 900.0 } else { 0.0 }), duty: Some(duty) };
            let testing = tested.then_some(CurveHeader::H1);
            watch.observe(Duration::from_secs(second), Some(&speeds), testing, [UNMEASURED_FLOOR; 6]);
            if turning || tested {
                prop_assert!(!watch.is_stalled(fan));
            } else if was {
                prop_assert!(watch.is_stalled(fan));
            } else if duty < UNMEASURED_FLOOR {
                prop_assert!(!watch.is_stalled(fan));
            }
        }
    }

    #[test]
    fn hotter_never_reads_a_lower_speed_off_a_rising_curve(curve in curve(true), a in -50.0..200.0_f64, b in -50.0..200.0_f64) {
        prop_assert!(curve.percent_at(a.min(b)) <= curve.percent_at(a.max(b)));
    }

    #[test]
    fn only_a_recent_read_is_fresh_or_failed(
        value in prop::option::of(any::<u8>()), started in 0..10_000_u64, now in 0..10_000_u64,
    ) {
        let reading = Reading::aged(value, Duration::from_millis(started), Duration::from_millis(now));
        let recent = now >= started && u128::from(now - started) < MAX_AGE.as_millis();
        let expected = match value {
            _ if !recent => Reading::Stale,
            Some(value) => Reading::Fresh(value),
            None => Reading::Failed,
        };
        prop_assert_eq!(reading, expected);
    }

    #[test]
    fn no_curve_goes_below_the_fans_lowest_speed(
        fans in fans(false), history in history(), stops in prop::array::uniform6(prop::option::of(0.0..=100.0_f64)),
    ) {
        let mut state = armed(fans);
        for (header, stops) in CurveHeader::ALL.into_iter().zip(stops) {
            state.set_stops_below(header, stops).unwrap();
        }
        let mut millis = 0;
        for (cpu, gpu, board) in history {
            millis += 1000;
            for (duty, stops) in run(&mut state, millis, &healthy(cpu, gpu, board)).into_iter().zip(stops) {
                prop_assert!(duty.is_none_or(|d| d.percent() >= measure::floor(stops)));
            }
        }
    }
}
