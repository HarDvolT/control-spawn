//! The rules that must hold for any settings, readings and order of times.

use std::time::Duration;

use proptest::prelude::*;

use crate::curve::{Curve, Point};
use crate::duty::{CurveHeader, Duty};
use crate::fan::{FanSettings, Hysteresis, Response};
use crate::measure;
use crate::reading::{Reading, SensorId, SensorKind, Source, TempReading};
use crate::tick::{LogicState, TickInput, tick};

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
