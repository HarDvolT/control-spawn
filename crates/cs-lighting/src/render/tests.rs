use proptest::prelude::*;

use super::*;
use crate::PhaseClock;

const POINTS: [Point; 3] = [Point { x: 0.2, y: 0.15 }, Point { x: 0.5, y: 0.4 }, Point { x: 0.8, y: 0.9 }];
const EMBER: Rgb = Rgb { r: 255, g: 77, b: 26 };

fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}
fn part(kind: PartKind, leds: &[Point]) -> Part<'_> {
    Part { device: None, kind, leds }
}
fn draw(effect: Effect, time: f64, part: &Part, inputs: &Inputs) -> Vec<Rgb> {
    render(&Look::new(effect, EMBER), &Tuning::for_effect(effect), time, part, inputs).unwrap()
}
fn busy() -> Inputs {
    Inputs {
        cpu_load: 55.0,
        gpu_load: 80.0,
        ram_use: 60.0,
        cpu_temp: 60.0,
        gpu_temp: 75.0,
        audio: vec![0.2, 0.6, 0.9],
        beat: 0.3,
        screen_left: Some(rgb(10, 30, 60)),
        screen_middle: Some(rgb(60, 20, 40)),
        screen_right: Some(rgb(100, 20, 10)),
    }
}
fn light(c: &Rgb) -> u32 {
    u32::from(c.r) + u32::from(c.g) + u32::from(c.b)
}

#[test]
fn every_effect_repeats_exactly_and_can_be_switched_off() {
    let device: DeviceId = "com.controlspawn.openrgb:ram-1".parse().unwrap();
    for &effect in Effect::ALL {
        let part = Part { device: Some(&device), kind: PartKind::Memory, leds: &POINTS };
        let first = draw(effect, 1.234, &part, &busy());
        draw(effect, 100.0, &part, &busy());
        assert_eq!(first, draw(effect, 1.234, &part, &busy()), "{effect}");

        let mut tuning = Tuning::for_effect(effect);
        let dark = Look { brightness: 0.0, ..Look::new(effect, EMBER) };
        assert_eq!(render(&dark, &tuning, 1.234, &part, &busy()).unwrap(), [BLACK; 3], "{effect}");
        tuning.off.insert(device.clone());
        assert_eq!(render(&Look::new(effect, EMBER), &tuning, 1.0, &part, &busy()).unwrap(), [BLACK; 3], "{effect}");
        assert_eq!(draw(effect, 1.0, &Part { leds: &[], ..part }, &busy()), [], "{effect} without lights");
    }
}

#[test]
fn a_seed_changes_only_the_effects_that_look_random() {
    use Effect::*;
    for &effect in Effect::ALL {
        let seeded = |seed| {
            let tuning = Tuning { seed, ..Tuning::for_effect(effect) };
            let one =
                |i| render(&Look::new(effect, EMBER), &tuning, f64::from(i) * 0.7, &part(PartKind::Strip, &POINTS), &busy());
            (0..20).flat_map(|i| one(i).unwrap()).collect::<Vec<_>>()
        };
        let random = matches!(effect, Aurora | Fire | Rain | Candle | StarryNight);
        assert_eq!(seeded(1), seeded(1), "{effect}");
        assert_eq!(seeded(1) != seeded(2), random, "{effect}");
    }
}

#[test]
fn moving_effects_keep_a_faint_glow() {
    let line: Vec<_> = (0..40).map(|i| Point { x: 0.5, y: f64::from(i) / 39.0 }).collect();
    for effect in [Effect::Comet, Effect::Scanner, Effect::Rain, Effect::Breathing] {
        for step in 0..17 {
            let look = Look::new(effect, rgb(255, 80, 20));
            let colors = render(
                &look,
                &Tuning::new(BuiltIn::Spectrum),
                f64::from(step) * 0.37,
                &part(PartKind::Other, &line),
                &Inputs::default(),
            );
            assert!(colors.unwrap().iter().all(|c| light(c) > 0), "{effect}");
        }
    }
}

#[test]
fn waves_run_across_devices_turn_with_the_angle_and_stand_still_at_speed_zero() {
    let look = Look::new(Effect::RainbowWave, EMBER);
    let level = Tuning { angle: 0.0, ..Tuning::new(BuiltIn::Spectrum) };
    let down = Tuning { angle: 90.0, ..level.clone() };
    let draw = |look: &Look, tuning, time, kind| render(look, tuning, time, &part(kind, &POINTS), &Inputs::default()).unwrap();
    assert_eq!(draw(&look, &level, 2.0, PartKind::Memory), draw(&look, &level, 2.0, PartKind::GraphicsCard));
    assert_ne!(draw(&look, &level, 2.0, PartKind::Memory), draw(&look, &down, 2.0, PartKind::Memory));
    let still = Look { speed: 0.0, ..look };
    assert_eq!(draw(&still, &level, 0.0, PartKind::Memory), draw(&still, &level, 10.0, PartKind::Memory));
}

#[test]
fn load_bars_follow_cpu_gpu_and_memory() {
    let column = [0.9, 0.5, 0.1].map(|y| Point { x: 0.5, y });
    let row = [0.1, 0.5, 0.9].map(|x| Point { x, y: 0.5 });
    let inputs = Inputs { cpu_load: 100.0, gpu_load: 0.0, ram_use: 50.0, ..Default::default() };
    let draw = |kind, leds| draw(Effect::LoadMeters, 1.0, &part(kind, leds), &inputs);
    assert_ne!(draw(PartKind::Memory, &column)[2], BLACK);
    assert_eq!(draw(PartKind::GraphicsCard, &row)[2], BLACK);
    let strip = draw(PartKind::Strip, &row);
    assert_eq!((strip[1], strip[2]), (rgb(255, 255, 220), BLACK));
}

#[test]
fn temperature_goes_by_device_and_a_missing_one_looks_hot() {
    let inputs = Inputs { cpu_temp: 40.0, gpu_temp: 85.0, ..Default::default() };
    assert!(draw(Effect::Smart, 0.0, &part(PartKind::GraphicsCard, &POINTS), &inputs)[0].r > 200);
    assert!(draw(Effect::Smart, 0.0, &part(PartKind::Memory, &POINTS), &inputs)[0].b > 200);
    let missing = Inputs { cpu_temp: f64::NAN, ..inputs };
    assert!(draw(Effect::Smart, 0.0, &part(PartKind::Memory, &POINTS), &missing)[0].r > 200);
}

#[test]
fn the_screen_spreads_over_the_width_of_the_case() {
    let (red, green, blue) = (rgb(255, 0, 0), rgb(0, 255, 0), rgb(0, 0, 255));
    let inputs = Inputs { screen_left: Some(red), screen_middle: Some(green), screen_right: Some(blue), ..Default::default() };
    let row = [0.0, 0.5, 1.0].map(|x| Point { x, y: 0.0 });
    assert_eq!(draw(Effect::Adaptive, 0.0, &part(PartKind::Strip, &row), &inputs), [red, green, blue]);
}

#[test]
fn effects_that_follow_the_pc_light_every_kind_of_part() {
    let inputs = Inputs {
        cpu_load: 70.0,
        audio: vec![1.0; 8],
        beat: 1.0,
        screen_left: Some(rgb(255, 0, 0)),
        screen_middle: Some(rgb(0, 255, 0)),
        screen_right: Some(rgb(0, 0, 255)),
        ..busy()
    };
    let diagonal: Vec<_> = (0..12).map(|i| f64::from(i) / 11.0).map(|v| Point { x: v, y: 1.0 - v }).collect();
    for effect in [Effect::Smart, Effect::LoadMeters, Effect::Music, Effect::Adaptive] {
        for kind in [PartKind::Board, PartKind::Memory, PartKind::GraphicsCard, PartKind::Strip] {
            assert!(draw(effect, 3.0, &part(kind, &diagonal), &inputs).iter().any(|c| light(c) > 60), "{effect} {kind:?}");
        }
    }
}

#[test]
fn smoothing_glides_and_does_not_depend_on_the_frame_rate() {
    let (mut a, mut b) = (Smoother::new(), Smoother::new());
    let target = Inputs { cpu_load: 100.0, gpu_temp: 77.0, ..Default::default() };
    a.sample(&target, 0.0);
    b.sample(&target, 0.0);
    let (early, late) = (a.sample(&target, 0.1), a.sample(&target, 0.2));
    assert!(0.0 < early.cpu_load && early.cpu_load < late.cpu_load && late.cpu_load < 100.0);
    assert!((late.cpu_load - b.sample(&target, 0.2).cpu_load).abs() < 0.00001);
    assert_eq!(late.gpu_temp, 77.0);
}

// The three faults of the C# effects that aren't copied.

#[test]
fn fire_is_brightest_at_the_bottom_and_rises() {
    let mean = |y: f64| {
        let at = [Point { x: 0.3, y }];
        (0..2000).map(|i| light(&draw(Effect::Fire, f64::from(i) * 0.37, &part(PartKind::Case, &at), &busy())[0])).sum::<u32>()
            / 2000
    };
    assert!(mean(1.0) > mean(0.5) && mean(0.5) > mean(0.0));

    // The pattern a moment later is the old one, moved up (and a little sideways).
    let (look, tuning, inputs) = (Look::new(Effect::Fire, EMBER), Tuning::for_effect(Effect::Fire), busy());
    let clouds = |t: f64, x: f64, height: f64| {
        Frame::new(&look, &tuning, t, &part(PartKind::Case, &[]), &inputs).clouds(Point { x, y: height })
    };
    assert!((clouds(10.0, 0.4, 0.2) - clouds(11.0, 0.4 - 0.25 / 3.0, 0.2 + 0.4 / 3.0)).abs() < 1e-9);
}

#[test]
fn a_heartbeat_that_follows_the_processor_never_skips() {
    let look = Look::new(Effect::Heartbeat, rgb(255, 255, 255));
    let tuning = Tuning { beat_with_cpu: true, ..Tuning::for_effect(Effect::Heartbeat) };
    let (mut clock, mut before) = (PhaseClock::new(), None);
    for frame in 0..1200 {
        let inputs = Inputs { cpu_load: if frame % 14 < 7 { 20.0 } else { 23.0 }, ..Default::default() };
        let time = clock.time("case", 7200.0 + f64::from(frame) / 60.0, pace(&look, &tuning, &inputs));
        let now = render_at(&look, &tuning, time, &part(PartKind::Case, &POINTS[..1]), &inputs).unwrap()[0].r;
        // A real beat changes by up to about 95 between two frames.
        assert!(before.is_none_or(|b: u8| b.abs_diff(now) < 110), "jump at frame {frame}: {before:?} to {now}");
        before = Some(now);
    }
    let rate = |cpu_load| pace(&look, &tuning, &Inputs { cpu_load, ..Default::default() });
    assert!((rate(0.0) - 0.8).abs() < 1e-9 && (rate(100.0) - 2.4).abs() < 1e-9);
}

#[test]
fn the_scanner_treats_a_light_on_the_edge_like_its_neighbour() {
    for (angle, start, end) in [(90.0, (0.5, 0.0), (0.5, 1.0)), (180.0, (1.0, 0.5), (0.0, 0.5)), (360.0, (0.0, 0.5), (1.0, 0.5))]
    {
        let tuning = Tuning { angle, ..Tuning::for_effect(Effect::Scanner) };
        let ends = [start, end].map(|(x, y)| Point { x, y });
        let at = |time| {
            let look = Look::new(Effect::Scanner, EMBER);
            render(&look, &tuning, time, &part(PartKind::Case, &ends), &Inputs::default()).unwrap()
        };
        let (left, right) = (at(0.0), at(1.5));
        assert!(light(&left[0]) > 5 * light(&left[1]), "the beam starts at the start ({angle}°)");
        assert!(light(&right[1]) > 5 * light(&right[0]), "and gets to the end ({angle}°)");
    }
}

#[test]
fn refuses_settings_out_of_range() {
    let good = || Tuning::for_effect(Effect::Aurora);
    let look = Look::new(Effect::Aurora, EMBER);
    let draw = |look: &Look, tuning: &Tuning, time| {
        render(look, tuning, time, &part(PartKind::Case, &POINTS), &Inputs::default()).map(|_| ())
    };
    for (bad, why) in [
        (Tuning { angle: -1.0, ..good() }, BadSetting::Angle),
        (Tuning { angle: 361.0, ..good() }, BadSetting::Angle),
        (Tuning { angle: f64::NAN, ..good() }, BadSetting::Angle),
        (Tuning { scale: 0.0, ..good() }, BadSetting::Scale),
        (Tuning { scale: 9.0, ..good() }, BadSetting::Scale),
        (Tuning { intensity: -0.1, ..good() }, BadSetting::Intensity),
        (Tuning { intensity: 1.1, ..good() }, BadSetting::Intensity),
        (Tuning { comets: 0, ..good() }, BadSetting::Comets),
        (Tuning { comets: 9, ..good() }, BadSetting::Comets),
        (Tuning { tail: 0.0, ..good() }, BadSetting::Tail),
    ] {
        assert_eq!(draw(&look, &bad, 0.0), Err(why));
    }
    assert_eq!(draw(&Look { speed: 2.1, ..look }, &good(), 0.0), Err(BadSetting::Speed));
    assert_eq!(draw(&Look { brightness: f64::NAN, ..look }, &good(), 0.0), Err(BadSetting::Brightness));
    assert_eq!(draw(&look, &good(), f64::INFINITY), Err(BadSetting::Time));
}

proptest! {
    /// Whatever comes in, every light gets a colour and nothing stops the program.
    #[test]
    fn no_input_breaks_an_effect(
        time in -1e9..1e9f64, angle in 0.0..=360.0f64, scale in 0.1..=8.0f64, comets in 1..=8u8, tail in 0.02..=1.0f64,
        seed: u32, x: f64, y: f64, reading: f64, bands in prop::collection::vec(any::<f64>(), 0..20),
    ) {
        let leds = [Point { x, y }, Point { x: 0.5, y: 1.0 }];
        let inputs = Inputs {
            cpu_load: reading, gpu_load: reading, ram_use: reading, cpu_temp: reading, gpu_temp: reading,
            beat: reading, audio: bands, ..Default::default()
        };
        for &effect in Effect::ALL {
            let tuning = Tuning { angle, scale, comets, tail, seed, beat_with_cpu: true, ..Tuning::for_effect(effect) };
            for kind in [PartKind::Memory, PartKind::GraphicsCard, PartKind::Case] {
                let colors = render(&Look::new(effect, EMBER), &tuning, time, &part(kind, &leds), &inputs).unwrap();
                prop_assert_eq!(colors.len(), 2);
            }
        }
    }
}
