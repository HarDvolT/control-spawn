//! Compares frames with the C# app. `csharp/README.md` says how `csharp-frames.json` was made.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::BTreeSet;

use cs_lighting::{
    BuiltIn, Effect, FlashKind, FlashSettings, Flashes, Inputs, Look, Palette, Part, Point, SensorLights, SensorLook,
    SensorStyle, Stop, Tuning, render,
};
use cs_model::{PartKind, Rgb};
use serde_json::Value;

const EMBER: Rgb = Rgb { r: 255, g: 77, b: 26 };

fn frames() -> Value {
    serde_json::from_str(include_str!("csharp-frames.json")).unwrap()
}
fn number(case: &Value, name: &str) -> f64 {
    case[name].as_f64().unwrap_or_else(|| panic!("{name} in {case}"))
}
fn text<'a>(case: &'a Value, name: &str) -> &'a str {
    case[name].as_str().unwrap_or_else(|| panic!("{name} in {case}"))
}
fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().unwrap()
}
fn places(all: &Value, part: &str) -> Vec<Point> {
    list(&all["places"], part).iter().map(|p| Point { x: p[0].as_f64().unwrap(), y: p[1].as_f64().unwrap() }).collect()
}

/// One step of 255 is allowed: sine and the like differ in the last digit between Windows and Linux, and a colour that
/// sits exactly between two steps can then round the other way.
fn assert_same(case: &Value, ours: &[Rgb]) {
    let theirs: Vec<Rgb> =
        text(case, "colors").as_bytes().chunks(6).map(|c| format!("#{}", str::from_utf8(c).unwrap()).parse().unwrap()).collect();
    assert_eq!(ours.len(), theirs.len(), "{case}");
    for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
        let apart = a.r.abs_diff(b.r).max(a.g.abs_diff(b.g)).max(a.b.abs_diff(b.b));
        assert!(apart <= 1, "light {i}: Rust {a}, C# {b} in {case}");
    }
}

fn palette(name: &str) -> Palette {
    if name == "own" {
        let stop = |at, color: &str| Stop { at, color: color.parse().unwrap() };
        return Palette::new(vec![stop(0.1, "#FF0000"), stop(0.35, "#00FF40"), stop(0.8, "#2010FF")]).unwrap();
    }
    BuiltIn::ALL.iter().copied().find(|p| p.as_str() == name).unwrap().into()
}

#[test]
fn effects_match() {
    let all = frames();
    let color = |r, g, b| Some(Rgb { r, g, b });
    let inputs = Inputs {
        cpu_load: 55.0,
        gpu_load: 80.0,
        ram_use: 62.0,
        cpu_temp: 61.0,
        gpu_temp: 74.5,
        audio: vec![0.2, 0.5, 0.95, 0.7],
        beat: 0.3,
        screen_left: color(10, 30, 60),
        screen_middle: color(60, 200, 40),
        screen_right: color(250, 20, 10),
    };
    let mut seen = BTreeSet::new();
    for case in list(&all, "frames") {
        let effect: Effect = text(case, "effect").parse().unwrap();
        let mut leds = places(&all, text(case, "part"));
        if effect == Effect::Fire {
            // The one look that differs on purpose: C# draws fire upside down.
            leds.iter_mut().for_each(|p| p.y = 1.0 - p.y);
        }
        let kind = match text(case, "part") {
            "ram" => PartKind::Memory,
            "gpu" => PartKind::GraphicsCard,
            _ => PartKind::Board,
        };
        let look = Look { speed: number(case, "speed"), brightness: number(case, "brightness"), ..Look::new(effect, EMBER) };
        let tuning = Tuning {
            angle: number(case, "angle"),
            scale: number(case, "scale"),
            intensity: number(case, "intensity"),
            comets: number(case, "comets") as u8,
            tail: number(case, "tail"),
            beat_with_cpu: case["beatWithCpu"] == true,
            ..Tuning::new(palette(text(case, "palette")))
        };
        let part = Part { device: None, kind, leds: &leds };
        assert_same(case, &render(&look, &tuning, number(case, "time"), &part, &inputs).unwrap());
        seen.insert(effect.as_str());
    }
    assert_eq!(seen.len(), Effect::ALL.len(), "every effect is compared");
}

#[test]
fn sensor_lights_match() {
    let all = frames();
    for case in list(&all, "sensors") {
        let style = match text(case, "style") {
            "ColourGradient" => SensorStyle::Gradient,
            "FillBar" => SensorStyle::FillBar,
            "BreathingSpeed" => SensorStyle::BreathingSpeed,
            "Brightness" => SensorStyle::Brightness,
            "Threshold" => SensorStyle::Threshold,
            other => panic!("{other}"),
        };
        let look = SensorLook { style, alert: Some(90.0), ..SensorLook::new("gpu.temperature", 35.0, 85.0) };
        let (value, time, brightness) = (Some(number(case, "value")), number(case, "time"), number(case, "brightness"));
        let normal = [Rgb { r: 10, g: 20, b: 30 }; 12];
        assert_same(case, &SensorLights::new().render("gpu", &look, value, time, &normal, brightness).unwrap());
    }
}

#[test]
fn flashes_match() {
    let all = frames();
    let leds = places(&all, "board");
    for case in list(&all, "flashes") {
        let kind = match text(case, "kind") {
            "PingSpike" => FlashKind::PingSpike,
            "PoorSignal" => FlashKind::PoorSignal,
            "FanFailsafe" => FlashKind::FanFailsafe,
            "SceneChange" => FlashKind::SceneChange,
            "Notification" => FlashKind::Notification,
            other => panic!("{other}"),
        };
        let mut flashes = Flashes::new();
        flashes.trigger(kind, 100.0);
        let source = vec![Rgb { r: 10, g: 30, b: 50 }; leds.len()];
        let time = 100.0 + number(case, "age");
        assert_same(case, &flashes.draw(&source, &leds, time, &FlashSettings::default(), &BTreeSet::new()));
    }
}
