//! What the Home page says, worked out from the state. No window in here, so every sentence can be tested.

use crate::devices;
use crate::health::{self, Service};
use crate::scale::Scale;
use crate::scene::Rgb;
use crate::scenes;
use crate::state::{Fan, State};

pub const NO_READING: &str = "No reading";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Home {
    pub cpu: String,
    pub cpu_words: String,
    /// "No reading" when there is none, as is `load`.
    pub gpu: String,
    pub load: String,
    /// "Last seen 22:14" when the numbers are old, or empty. The page dims them then.
    pub seen: String,
    /// One line each, and empty when the PC has no such fan.
    pub radiator: String,
    pub case_fans: String,
    pub pump: String,
    pub room: Vec<Row>,
    pub scenes: Vec<String>,
    pub scene: Option<usize>,
    pub fan_mode: String,
    pub safety: Safety,
    pub pretend: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub icon: Icon,
    pub name: String,
    pub note: String,
    pub value: String,
    pub colour: Rgb,
    pub trouble: bool,
    /// What it shows is old, or nobody can reach it through its plugin.
    pub dim: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Pc,
    Lamp,
    Fryer,
    Router,
    Mouse,
    Plug,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Safety {
    pub title: &'static str,
    pub words: String,
    pub mood: Mood,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mood {
    Good,
    #[default]
    Unknown,
    Bad,
}

/// Home has room for about five.
const MOST_ROWS: usize = 5;
const MOST_SCENES: usize = 4;

pub fn home(state: &State) -> Home {
    let all = scenes::list(state);
    // The user puts the core's in order.
    let shown = if all.of_core { all.names.iter().copied().take(MOST_SCENES).collect() } else { first_scenes(&all.names) };
    let (radiator, case_fans, pump) = fans(&state.fans);
    Home {
        cpu: degrees(state.scale, state.system.cpu_temp),
        cpu_words: health::last_seen(state).unwrap_or_else(|| {
            match read(state.system.cpu_temp) {
                None => NO_READING,
                Some(t) if t < 65.0 => "Running cool",
                Some(t) if t < 85.0 => "Warm, and that's fine",
                Some(_) => "Hot",
            }
            .into()
        }),
        gpu: read(state.system.gpu_temp).map_or(NO_READING.into(), |t| state.scale.short(t)),
        load: state.system.cpu_load.map_or(NO_READING.into(), |load| format!("{load:.0}%")),
        seen: health::last_seen(state).unwrap_or_default(),
        radiator,
        case_fans,
        pump,
        room: room(state),
        scene: all.on.and_then(|name| shown.iter().position(|s| *s == name)),
        scenes: shown.into_iter().map(str::to_owned).collect(),
        fan_mode: state.fan_mode.clone().unwrap_or_else(|| NO_READING.into()),
        safety: safety(state),
        pretend: state.health.mock,
    }
}

/// The card is narrow: beside a name, "Last seen 22:14" would cut it, so here it goes under the name.
fn room(state: &State) -> Vec<Row> {
    let seen = health::last_seen(state);
    let rows = devices::in_the_room(state).into_iter().take(MOST_ROWS).map(|device| {
        let mut row = device.row;
        if seen.as_ref() == Some(&row.value) {
            row.note = std::mem::take(&mut row.value);
        }
        row
    });
    rows.collect()
}

/// A failed read can come as 0, and nothing in a running PC is that cold.
fn read(temperature: Option<f64>) -> Option<f64> {
    temperature.filter(|t| t.is_finite() && *t > 0.0)
}

pub fn degrees(scale: Scale, value: Option<f64>) -> String {
    read(value).map_or("–".into(), |t| scale.short(t))
}

/// `1268` becomes "1,268 rpm".
pub fn rpm(value: f64) -> String {
    let n = value.round().max(0.0) as u64;
    if n < 1000 { format!("{n} rpm") } else { format!("{},{:03} rpm", n / 1000, n % 1000) }
}

/// The picture has three places for a speed. Several fans in one place show the slowest, because that is the one that
/// may be in trouble.
pub fn fans(fans: &[Fan]) -> (String, String, String) {
    let slowest = |wanted: &dyn Fn(&Fan) -> bool| {
        let mut any = false;
        let mut speed: Option<f64> = None;
        for fan in fans.iter().filter(|f| wanted(f)) {
            any = true;
            if fan.stalled {
                return "Not turning".to_owned();
            }
            speed = match (speed, fan.rpm) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        match (any, speed) {
            (false, _) => String::new(),
            (true, Some(speed)) => rpm(speed),
            (true, None) => NO_READING.into(),
        }
    };
    let radiator = |f: &Fan| !f.is_pump && f.name.to_lowercase().contains("radiator");
    let case = |f: &Fan| !f.is_pump && f.name.to_lowercase().contains("case");
    (slowest(&radiator), slowest(&case), slowest(&|f| f.is_pump))
}

/// The four of the mockups come first. Somebody who renamed them sees their own first four.
fn first_scenes<'a>(all: &[&'a str]) -> Vec<&'a str> {
    let usual = ["Gaming", "Work", "Movie", "Night"].into_iter().filter(|name| all.contains(name));
    let others = all.iter().copied().filter(|name| !["Gaming", "Work", "Movie", "Night"].contains(name));
    usual.chain(others).take(MOST_SCENES).collect()
}

/// Green only when the service itself says the hand-back stands ready.
fn safety(state: &State) -> Safety {
    let say = |title, words: &str, mood| Safety { title, words: words.into(), mood };
    if let Some(seen) = health::last_seen(state) {
        return say("Fan safety unknown", &seen, Mood::Unknown);
    }
    if matches!(state.service, Service::Absent | Service::Differs) {
        return say("Can't check fans", "Not from here", Mood::Bad);
    }
    if state.health.bios_lost {
        return say("Fans at full speed", "Until you restart", Mood::Bad);
    }
    if state.health.fan_failsafe_active {
        return say("Fans at full speed", "To keep the PC cool", Mood::Bad);
    }
    match state.health.handback.as_deref() {
        Some("Armed") => say("Fan safety on", "BIOS is the backup", Mood::Good),
        Some("NotNeeded" | "Asleep") => say("BIOS runs the fans", "Nothing to hand back", Mood::Good),
        Some("NotRunning") => say("Fan guard starting", "BIOS has the fans", Mood::Bad),
        _ => say("Fan safety", "This version doesn't say", Mood::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::state::*;

    #[test]
    fn nothing_known_is_never_shown_as_zero() {
        let home = home(&State { fans: vec![Fan { name: "Radiator".into(), ..Fan::default() }], ..State::default() });
        assert_eq!((home.cpu.as_str(), home.cpu_words.as_str()), ("–", NO_READING));
        assert_eq!((home.gpu.as_str(), home.load.as_str()), (NO_READING, NO_READING));
        assert_eq!((home.radiator.as_str(), home.pump.as_str()), (NO_READING, ""));
        assert_eq!(home.safety.mood, Mood::Unknown, "no green shield without a word from the service");
        assert!(home.room.is_empty() && home.scenes.is_empty() && !home.pretend);
    }

    #[test]
    fn the_pretend_pc_reads_like_the_mockup() {
        let home = home(&demo::state("Gaming"));
        assert_eq!((home.cpu.as_str(), home.gpu.as_str(), home.load.as_str()), ("48°", "52°", "22%"));
        assert_eq!([&home.radiator, &home.case_fans, &home.pump], ["1,268 rpm", "634 rpm", "2,801 rpm"]);
        let values: Vec<_> = home.room.iter().map(|r| r.value.as_str()).collect();
        assert_eq!(values, ["70%", "60%", "Ready", "60 Mb/s", "1200 W"]);
        assert_eq!((home.scenes.len(), home.scene, home.safety.mood), (4, Some(0), Mood::Good));
        assert!(home.pretend);
    }

    #[test]
    fn trouble_is_said_in_words() {
        let mut state = demo::state("Night");
        state.health = Health { fan_failsafe_active: true, handback: Some("Armed".into()), ..Health::default() };
        state.fans[1].stalled = true;
        state.system.cpu_temp = Some(91.0);
        if let Some(lamps) = &mut state.lamps {
            lamps[0].connected = false;
        }
        let home = home(&state);
        assert_eq!((home.safety.title, home.safety.mood), ("Fans at full speed", Mood::Bad));
        assert_eq!((home.case_fans.as_str(), home.cpu_words.as_str()), ("Not turning", "Hot"));
        assert_eq!((home.room[0].value.as_str(), home.room[0].trouble), ("Not responding", true));
    }

    #[test]
    fn old_numbers_say_so_and_the_shield_is_not_green() {
        let old = home(&demo::in_state("old", "Gaming").unwrap());
        assert_eq!((old.seen.as_str(), old.cpu_words.as_str()), ("Last seen 22:14", "Last seen 22:14"));
        assert_eq!((old.safety.mood, old.safety.words.as_str()), (Mood::Unknown, "Last seen 22:14"));
        let lost = home(&demo::in_state("sensor-lost", "Gaming").unwrap());
        assert_eq!((lost.cpu.as_str(), lost.cpu_words.as_str()), ("–", NO_READING));
        assert_eq!(degrees(Scale::Fahrenheit, Some(0.0)), "–", "a failed read is no reading");
    }

    #[test]
    fn temperatures_follow_the_scale() {
        let mut state = demo::state("Gaming");
        state.scale = Scale::Fahrenheit;
        state.system.cpu_temp = Some(91.0);
        let home = home(&state);
        assert_eq!((home.cpu.as_str(), home.gpu.as_str()), ("196°", "126°"));
        // What counts as hot is still judged in Celsius.
        assert_eq!(home.cpu_words, "Hot");
    }

    #[test]
    fn an_old_row_says_so_under_its_name() {
        let room = home(&demo::in_state("old", "Gaming").unwrap()).room;
        assert_eq!((room[0].value.as_str(), room[0].note.as_str()), ("", "Last seen 22:14"));
        assert!(room.iter().all(|row| !row.value.starts_with("Last seen")));
    }

    #[test]
    fn an_unsupported_thing_gives_its_reason_on_overview() {
        let device = serde_json::json!({ "id": "com.example.lights:1", "name": "Ceiling light",
            "capabilities": ["light@1"], "health": "unsupported", "reason": "Only read, never changed." });
        let core = serde_json::json!({ "devices": [device], "plugins": [] });
        let state = State { core: serde_json::from_value(core).ok(), ..State::default() };
        let room = home(&state).room;
        assert_eq!((room[0].note.as_str(), room[0].trouble), ("Only read, never changed.", false));
        assert_eq!(room[0].value, NO_READING);
    }

    #[test]
    fn the_slowest_fan_counts() {
        let fan = |rpm| Fan { name: "Case fans".into(), rpm, ..Fan::default() };
        assert_eq!(fans(&[fan(Some(700.0)), fan(None), fan(Some(1000.4))]).1, "700 rpm");
        assert_eq!(rpm(12_005.0), "12,005 rpm");
    }

    #[test]
    fn renamed_scenes_still_show() {
        let scenes_of = |names: &[&str]| State {
            scenes: Some(names.iter().map(|n| Scene { name: (*n).into() }).collect()),
            ..State::default()
        };
        assert_eq!(home(&scenes_of(&["Away", "Night", "Gaming", "Reading"])).scenes, ["Gaming", "Night", "Away", "Reading"]);
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let home = home(&state);
            assert!(home.room.is_empty() && home.scenes.is_empty());
            assert_eq!([&home.radiator, &home.case_fans, &home.pump], ["", "", ""]);
            crate::nothing::nameless(&crate::nothing::said(&home));
        }
    }
}
