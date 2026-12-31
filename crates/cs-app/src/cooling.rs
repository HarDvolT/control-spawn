//! What the Cooling page says. It only reads: there is nothing in here that could ask for a speed.

use crate::health;
use crate::scale::Scale;
use crate::state::{Fan, State};
use crate::view::{NO_READING, degrees, rpm};

/// Put in the place of a fan's mode while safety holds it at full speed.
const SAFETY: &str = "Safety";

/// The view box of a curve, the same as in `cooling.slint`. The window stretches it to the card.
const WIDTH: f64 = 320.0;
const HEIGHT: f64 = 72.0;
/// Where every fan goes to 100%, as in `FanController.cs`.
const HOT: f64 = 90.0;
/// The same for the two that run hotter by design.
const HOTTEST: f64 = 105.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cooling {
    /// Empty when there is no fan with a mode.
    pub mode: String,
    pub temperatures: Vec<Temperature>,
    pub fans: Vec<FanCard>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Temperature {
    pub name: String,
    pub value: String,
    pub note: String,
    pub hot: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FanCard {
    pub name: String,
    pub value: String,
    /// What the fan does: turning, standing still, stuck or not readable.
    pub words: String,
    pub trouble: bool,
    pub unknown: bool,
    /// Who decides its speed.
    pub setting: String,
    pub power: String,
    pub chart: Option<Chart>,
    /// Said in the chart's place when a curve should be there.
    pub note: &'static str,
    /// The whole card for a screen reader.
    pub spoken: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chart {
    /// The line, as SVG commands.
    pub path: String,
    pub low: String,
    pub high: String,
    pub summary: String,
    /// Every point in words.
    pub points: String,
    pub now: String,
    /// Where "now" is: 0 at the left end of the axis, 1 at the right.
    pub now_x: Option<f64>,
}

pub fn cooling(state: &State) -> Cooling {
    let mut state_of_fans = State { fans: state.fans.clone(), fan_mode: state.fan_mode.clone(), ..State::default() };
    if health::fans_forced(state) {
        // The curve isn't what runs them now. Fans of the BIOS stay the BIOS's.
        for fan in state_of_fans.fans.iter_mut().filter(|f| !f.is_pump && !by_bios(f)) {
            fan.curve = Some(SAFETY.into());
        }
    }
    let mut temperatures = temperatures(state);
    let mut fans: Vec<FanCard> = state_of_fans.fans.iter().map(card).collect();
    let mut mode = mode(&state_of_fans);
    if let Some(at) = health::seen_at(state) {
        for temperature in temperatures.iter_mut().filter(|t| t.note != NO_READING) {
            temperature.note = format!("Last seen {at}");
        }
        fans.iter_mut().for_each(|card| age(card, at));
        mode = mode.replacen("Mode:", &format!("Mode at {at}:"), 1);
    }
    // Curves and limits are kept in Celsius. Only their words are turned over, so the lines stay as they are.
    let say = |text: &mut String| *text = state.scale.rewrite(text);
    for card in &mut fans {
        say(&mut card.spoken);
        if let Some(chart) = &mut card.chart {
            for text in [&mut chart.low, &mut chart.high, &mut chart.summary, &mut chart.points, &mut chart.now] {
                say(text);
            }
        }
    }
    Cooling { mode, temperatures, fans }
}

/// Nothing on a card may read as if it were now.
fn age(card: &mut FanCard, at: &str) {
    card.words = if card.trouble { format!("{} (at {at})", card.words) } else { format!("Last seen {at}") };
    card.power.clear();
    if let Some(chart) = &mut card.chart {
        (chart.now, chart.now_x) = (String::new(), None);
    }
    card.spoken = format!("Last seen {at}: {}", card.spoken);
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite())
}

fn temperature(scale: Scale, name: &str, reading: Option<f64>, limit: Option<f64>) -> Temperature {
    // A failed read can come as 0, and nothing in a running PC is that cold.
    let reading = finite(reading).filter(|t| *t > 0.0);
    let hot = matches!((reading, limit), (Some(t), Some(limit)) if t >= limit);
    let note = match reading {
        None => NO_READING,
        Some(_) if hot => "At its limit",
        Some(_) => "",
    };
    Temperature { name: name.into(), value: degrees(scale, reading), note: note.into(), hot }
}

fn temperatures(state: &State) -> Vec<Temperature> {
    let system = &state.system;
    let temperature = |name: &str, reading, limit| temperature(state.scale, name, reading, limit);
    let mut all = vec![temperature("Processor", system.cpu_temp, Some(HOT)), temperature("Graphics", system.gpu_temp, Some(HOT))];
    // Not every PC has the rest, so they only show when the service sends them.
    let extra = [
        ("Graphics hotspot", system.gpu_hotspot, Some(HOTTEST)),
        ("Graphics memory", system.gpu_memory_junction, Some(HOTTEST)),
        ("Board", system.board_temp, None),
    ];
    let sent = extra.into_iter().filter(|(_, reading, _)| reading.is_some());
    all.extend(sent.map(|(name, reading, limit)| temperature(name, reading, limit)));
    let sticks = system.dimm_temps.as_deref().unwrap_or_default();
    for (i, reading) in sticks.iter().enumerate() {
        let name = if sticks.len() == 1 { "Memory".into() } else { format!("Memory stick {}", i + 1) };
        all.push(temperature(&name, *reading, None));
    }
    for disk in system.disks.iter().flatten() {
        let name = if disk.name.trim().is_empty() { "Disk" } else { &disk.name };
        all.push(temperature(name, disk.temp_c, None));
    }
    all
}

/// The BIOS has this fan: the board isn't one we drive, or nobody set the header up.
fn by_bios(fan: &Fan) -> bool {
    !fan.is_pump && (fan.controllable == Some(false) || fan.curve.as_deref() == Some("BIOS"))
}

fn set_to(fan: &Fan) -> Option<&str> {
    if by_bios(fan) { Some("BIOS") } else { fan.curve.as_deref().filter(|c| !c.is_empty()) }
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "BIOS" => "Set by the BIOS",
        "Full" => "Full speed",
        "Custom" => "Own curves",
        SAFETY => "Full speed for safety",
        other => other,
    }
}

/// One word for all fans, when they agree. The pump has no mode.
fn mode(state: &State) -> String {
    let each: Vec<Option<&str>> = state.fans.iter().filter(|f| !f.is_pump).map(set_to).collect();
    let Some(&first) = each.first() else { return String::new() };
    let words = if each.iter().all(Option::is_none) {
        // An older service only says it once.
        state.fan_mode.as_deref().filter(|m| !m.is_empty()).map_or("Not known", mode_name)
    } else if each.iter().any(Option::is_none) {
        "Not known for every fan"
    } else if each.iter().all(|mode| *mode == first) {
        first.map_or("Not known", mode_name)
    } else {
        "Different from fan to fan"
    };
    format!("Mode: {words}")
}

fn setting(fan: &Fan) -> String {
    if fan.is_pump {
        return "The pump always runs at 100%".into();
    }
    let set = match set_to(fan) {
        None => return "Mode not known".into(),
        Some("BIOS") => return "The BIOS runs this fan".into(),
        Some(SAFETY) => return "At full speed for safety".into(),
        Some("Full") => "Set to full speed".into(),
        Some("Custom") => "Has its own curve".into(),
        Some(mode) => format!("Set to {mode}"),
    };
    let follows = match fan.configuration.as_ref().and_then(|c| c.source.as_deref()) {
        Some("Cpu") => ", follows the processor",
        Some("Gpu") => ", follows the graphics card",
        Some("Motherboard") => ", follows the board",
        Some("Maximum") => ", follows the hottest part",
        _ => "",
    };
    set + follows
}

fn card(fan: &Fan) -> FanCard {
    let name = match fan.name.trim() {
        "" if fan.header > 0 => format!("Fan header {}", fan.header),
        "" => "Fan".into(),
        name => name.into(),
    };
    let speed = finite(fan.rpm).filter(|r| *r >= 0.0);
    let words: String = match (speed, fan.measuring.as_deref()) {
        _ if fan.stalled && fan.is_pump => "Too slow. Check the pump".into(),
        _ if fan.stalled => "Not turning. Check its cable".into(),
        (_, Some(step)) => format!("Being measured at {step}"),
        (None, None) => NO_READING.into(),
        (Some(speed), None) if speed < 0.5 => "Standing still".into(),
        (Some(_), None) => "Turning".into(),
    };
    let value = speed.map_or("–".into(), rpm);
    let setting = setting(fan);
    let power = finite(fan.percent).filter(|p| (0.0..=100.0).contains(p)).map_or(String::new(), |p| format!("At {p:.0}% power"));
    let chart = chart(fan);
    let curve_missing = chart.is_none() && !fan.is_pump && !by_bios(fan) && fan.curve.as_deref() != Some(SAFETY);
    let note = if curve_missing { "The curve isn't known" } else { "" };
    let (now, curve) = chart.as_ref().map_or(("", note), |c| (c.now.as_str(), c.points.as_str()));
    let spoken_speed = if speed.is_some() { value.as_str() } else { "" };
    let parts = [name.as_str(), spoken_speed, &words, &setting, &power, now, curve];
    let spoken = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
    FanCard { name, value, words, trouble: fan.stalled, unknown: speed.is_none(), setting, power, chart, note, spoken }
}

fn chart(fan: &Fan) -> Option<Chart> {
    if fan.is_pump || by_bios(fan) || fan.curve.as_deref() == Some(SAFETY) {
        return None;
    }
    let setup = fan.configuration.as_ref()?;
    // A curve with a hole in it isn't drawn: the line would say something nobody sent.
    let points: Vec<(f64, f64)> =
        setup.points.iter().map(|p| Some((finite(p.temperature)?, finite(p.percent)?))).collect::<Option<_>>()?;
    if points.len() < 2 || points.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return None;
    }
    let (&(first, start), &(last, end)) = (points.first()?, points.last()?);
    let (low, high) = (first.min(20.0), last.max(100.0));
    // The service never goes below this, whatever the curve says.
    let floor = finite(setup.minimum).unwrap_or(0.0).clamp(0.0, 100.0);
    let speed = |percent: f64| percent.clamp(floor, 100.0);
    let along = |t: f64| (t - low) / (high - low);
    let x = |t: f64| along(t) * WIDTH;
    let y = |percent: f64| HEIGHT - speed(percent) / 100.0 * HEIGHT;
    let mut path = format!("M 0 {:.1}", y(start));
    for &(t, percent) in &points {
        path.push_str(&format!(" L {:.1} {:.1}", x(t), y(percent)));
    }
    path.push_str(&format!(" L {WIDTH} {:.1}", y(end)));
    let every: Vec<String> = points.iter().map(|&(t, percent)| format!("{:.0}% at {t:.0}°", speed(percent))).collect();
    let following = finite(fan.following);
    Some(Chart {
        path,
        low: format!("{low:.0}°"),
        high: format!("{high:.0}°"),
        summary: summary(&points, speed),
        points: every.join(", "),
        now: following.map_or(String::new(), |t| format!("Following {t:.0}° now")),
        now_x: following.filter(|t| (low..=high).contains(t)).map(along),
    })
}

/// The two flat ends of a curve in words: up to where it stays at its first speed, and from where at its last.
fn summary(points: &[(f64, f64)], speed: impl Fn(f64) -> f64) -> String {
    let (Some(&(first, start)), Some(&(last, end))) = (points.first(), points.last()) else { return String::new() };
    let (start, end) = (speed(start), speed(end));
    if points.iter().all(|&(_, percent)| speed(percent) == start) {
        return format!("{start:.0}% at every temperature");
    }
    let up_to = points.iter().take_while(|&&(_, percent)| speed(percent) == start).last().map_or(first, |p| p.0);
    let from = points.iter().rev().take_while(|&&(_, percent)| speed(percent) == end).last().map_or(last, |p| p.0);
    format!("{start:.0}% up to {up_to:.0}°, {end:.0}% from {from:.0}°")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::{FanSetup, Point};

    fn fan(rpm: Option<f64>) -> Fan {
        Fan { header: 2, name: "Radiator".into(), rpm, ..Fan::default() }
    }

    fn with_curve(points: &[(f64, f64)]) -> Fan {
        let points = points.iter().map(|&(t, p)| Point { temperature: Some(t), percent: Some(p) }).collect();
        let setup = FanSetup { points, source: Some("Gpu".into()), minimum: Some(20.0) };
        Fan { curve: Some("Silent".into()), configuration: Some(setup), ..fan(Some(900.0)) }
    }

    #[test]
    fn standing_still_is_not_the_same_as_unreadable() {
        let still = card(&fan(Some(0.0)));
        assert_eq!((still.value.as_str(), still.words.as_str(), still.unknown), ("0 rpm", "Standing still", false));
        let lost = card(&fan(None));
        assert_eq!((lost.value.as_str(), lost.words.as_str(), lost.unknown), ("–", NO_READING, true));
        assert_eq!(card(&fan(Some(f64::NAN))).words, NO_READING);
        let stuck = card(&Fan { stalled: true, ..fan(Some(0.0)) });
        assert_eq!((stuck.words.as_str(), stuck.trouble), ("Not turning. Check its cable", true));
    }

    #[test]
    fn nothing_is_made_up() {
        let cooling = cooling(&State::default());
        assert_eq!((cooling.mode.as_str(), cooling.fans.len()), ("", 0));
        let shown: Vec<_> = cooling.temperatures.iter().map(|t| (t.name.as_str(), t.value.as_str(), t.note.as_str())).collect();
        assert_eq!(shown, [("Processor", "–", NO_READING), ("Graphics", "–", NO_READING)]);
        let card = card(&fan(Some(900.0)));
        assert_eq!((card.setting.as_str(), card.power.as_str(), card.note), ("Mode not known", "", "The curve isn't known"));
        assert_eq!(card.chart, None);
    }

    #[test]
    fn reads_what_the_service_sends() {
        let state: State = serde_json::from_value(json!({
            "system": { "gpuHotspot": 106, "gpuMemoryJunction": 80, "boardTemp": 0, "dimmTemps": [41, null],
                "disks": [{ "name": "Fast disk" }] },
            "fans": [{ "header": 2, "name": "Radiator", "rpm": 900, "percent": 45, "controllable": true, "isPump": false,
                "curve": "Standard", "following": 60, "configuration": { "source": "Cpu", "minimum": 20,
                "points": [{ "temperature": 20, "percent": 10 }, { "temperature": 100, "percent": 100 }] } }]
        }))
        .unwrap();
        let cooling = cooling(&state);
        let shown: Vec<_> = cooling.temperatures.iter().map(|t| (t.name.as_str(), t.value.as_str(), t.hot)).collect();
        assert_eq!(
            shown[2..],
            [
                ("Graphics hotspot", "106°", true),
                ("Graphics memory", "80°", false),
                ("Board", "–", false),
                ("Memory stick 1", "41°", false),
                ("Memory stick 2", "–", false),
                ("Fast disk", "–", false),
            ]
        );
        let card = &cooling.fans[0];
        assert_eq!((card.setting.as_str(), card.power.as_str()), ("Set to Standard, follows the processor", "At 45% power"));
        let chart = card.chart.as_ref().unwrap();
        assert_eq!(chart.path, "M 0 57.6 L 0.0 57.6 L 320.0 0.0 L 320 0.0");
        assert_eq!(chart.summary, "20% up to 20°, 100% from 100°", "never below the minimum");
        assert_eq!((chart.now.as_str(), chart.now_x), ("Following 60° now", Some(0.5)));
        assert_eq!(cooling.mode, "Mode: Standard");
    }

    #[test]
    fn the_pump_and_fans_of_the_bios_have_no_curve() {
        let pump = card(&Fan { is_pump: true, curve: Some("Fixed 100%".into()), ..with_curve(&[(30.0, 30.0), (80.0, 100.0)]) });
        assert_eq!((pump.setting.as_str(), pump.chart, pump.note), ("The pump always runs at 100%", None, ""));
        for theirs in [
            Fan { curve: Some("BIOS".into()), ..fan(Some(900.0)) },
            Fan { controllable: Some(false), ..with_curve(&[(30.0, 30.0), (80.0, 100.0)]) },
        ] {
            let card = card(&theirs);
            assert_eq!((card.setting.as_str(), card.chart, card.note), ("The BIOS runs this fan", None, ""));
        }
    }

    #[test]
    fn a_broken_curve_is_not_drawn() {
        for points in [&[][..], &[(30.0, 30.0)], &[(50.0, 30.0), (40.0, 60.0)], &[(30.0, f64::NAN), (80.0, 100.0)]] {
            assert_eq!(card(&with_curve(points)).chart, None, "{points:?}");
        }
    }

    #[test]
    fn the_summary_names_where_the_speed_stops_changing() {
        let summary = |points: &[(f64, f64)]| card(&with_curve(points)).chart.unwrap().summary;
        let temperatures = [30.0, 40.0, 50.0, 55.0, 60.0, 67.0, 70.0, 100.0];
        // The built-in Standard curve, from `FanCurveEngine.cs`.
        let standard: Vec<_> = temperatures.into_iter().zip([26.0, 34.0, 45.0, 52.5, 60.0, 80.0, 100.0, 100.0]).collect();
        assert_eq!(summary(&standard), "26% up to 30°, 100% from 70°");
        let low: Vec<_> = temperatures.into_iter().zip([30.0, 30.0, 30.0, 50.0, 60.0, 80.0, 90.0, 100.0]).collect();
        assert_eq!(summary(&low), "30% up to 50°, 100% from 100°");
        let full: Vec<_> = temperatures.into_iter().map(|t| (t, 100.0)).collect();
        assert_eq!(summary(&full), "100% at every temperature");
    }

    #[test]
    fn one_mode_only_when_the_fans_agree() {
        let state = |fans| State { fans, fan_mode: Some("Turbo".into()), ..State::default() };
        let on = |curve: &str| Fan { curve: Some(curve.into()), ..fan(None) };
        let pump = Fan { is_pump: true, ..fan(None) };
        assert_eq!(mode(&state(vec![on("Silent"), on("Silent"), pump.clone()])), "Mode: Silent");
        assert_eq!(mode(&state(vec![on("Silent"), on("Full")])), "Mode: Different from fan to fan");
        assert_eq!(mode(&state(vec![on("Silent"), fan(None)])), "Mode: Not known for every fan");
        assert_eq!(mode(&state(vec![fan(None)])), "Mode: Turbo");
        assert_eq!(mode(&state(vec![pump])), "");
    }

    #[test]
    fn safety_and_old_news_are_said_on_the_cards() {
        let pretend = |name| cooling(&crate::demo::in_state(name, "Gaming").unwrap());
        let hot = pretend("limit");
        assert_eq!(hot.mode, "Mode: Full speed for safety");
        let radiator = &hot.fans[0];
        assert_eq!((radiator.setting.as_str(), radiator.note), ("At full speed for safety", ""));
        assert_eq!(radiator.chart, None);
        let old = pretend("old");
        assert_eq!(old.temperatures[0].note, "Last seen 22:14");
        assert_eq!(old.mode, "Mode at 22:14: Standard");
        assert_eq!((old.fans[0].words.as_str(), old.fans[0].power.as_str()), ("Last seen 22:14", ""));
        assert!(old.fans[0].chart.as_ref().is_some_and(|c| c.now.is_empty() && c.now_x.is_none()));
    }

    #[test]
    fn fahrenheit_changes_the_words_and_not_the_line() {
        let mut state = crate::demo::state("Gaming");
        let celsius = cooling(&state);
        state.scale = Scale::Fahrenheit;
        let shown = cooling(&state);
        assert_eq!((shown.temperatures[0].value.as_str(), shown.temperatures[0].hot), ("118°", false));
        let (chart, before) = (shown.fans[0].chart.as_ref().unwrap(), celsius.fans[0].chart.as_ref().unwrap());
        assert_eq!((&chart.path, chart.now_x), (&before.path, before.now_x));
        assert_eq!((before.low.as_str(), chart.low.as_str()), ("20°", "68°"));
        assert_eq!(chart.high, "212°");
        assert!(shown.fans[0].spoken.contains(&chart.points), "{}", shown.fans[0].spoken);
    }

    #[test]
    fn a_fan_without_a_name_has_its_header() {
        let card = card(&Fan { name: "  ".into(), ..fan(None) });
        assert_eq!(card.name, "Fan header 2");
        assert!(card.spoken.starts_with("Fan header 2, No reading"), "{}", card.spoken);
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let cooling = cooling(&state);
            assert!(cooling.fans.is_empty() && cooling.mode.is_empty(), "no fan that nobody found");
            crate::nothing::nameless(&crate::nothing::said(&cooling));
        }
    }
}
