//! What the Home page says, worked out from the state. No window in here, so every sentence can be tested.

use crate::scene::{Colours, LIGHTS, Light, Rgb};
use crate::state::{Fan, LightDevice, Lighting, Look, State};

pub const NO_READING: &str = "No reading";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Home {
    pub cpu: String,
    pub cpu_words: &'static str,
    pub gpu: String,
    pub load: String,
    /// One line each, and empty when the PC has no such fan.
    pub radiator: String,
    pub case_fans: String,
    pub pump: String,
    pub room: Vec<Row>,
    pub scenes: Vec<String>,
    pub scene: Option<usize>,
    pub fan_mode: String,
    pub safety: Safety,
    pub colours: Colours,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Lamp,
    Fryer,
    Router,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Safety {
    pub title: &'static str,
    pub words: &'static str,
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
    let shown: Vec<&str> = scenes(state);
    let running = state.automations.as_ref().and_then(|a| a.scene.as_deref());
    let (radiator, case_fans, pump) = fans(&state.fans);
    Home {
        cpu: degrees(state.system.cpu_temp),
        cpu_words: match state.system.cpu_temp {
            None => NO_READING,
            Some(t) if t < 65.0 => "Running cool",
            Some(t) if t < 85.0 => "Warm, and that's fine",
            Some(_) => "Hot",
        },
        gpu: degrees(state.system.gpu_temp),
        load: state.system.cpu_load.map_or("–".into(), |load| format!("{load:.0}%")),
        radiator,
        case_fans,
        pump,
        room: room(state),
        scene: running.and_then(|name| shown.iter().position(|s| *s == name)),
        scenes: shown.into_iter().map(str::to_owned).collect(),
        fan_mode: state.fan_mode.clone().unwrap_or_else(|| NO_READING.into()),
        safety: safety(state),
        colours: colours(&state.lighting),
        pretend: state.health.mock,
    }
}

fn degrees(value: Option<f64>) -> String {
    value.map_or("–".into(), |t| format!("{t:.0}°"))
}

/// `1268` becomes "1,268 rpm".
fn rpm(value: f64) -> String {
    let n = value.round().max(0.0) as u64;
    if n < 1000 { format!("{n} rpm") } else { format!("{},{:03} rpm", n / 1000, n % 1000) }
}

/// The picture has three places for a speed. Several fans in one place show the slowest, because that is the one that
/// may be in trouble.
fn fans(fans: &[Fan]) -> (String, String, String) {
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

fn room(state: &State) -> Vec<Row> {
    let mut rows = Vec::new();
    for lamp in state.lamps.iter().flatten() {
        let named = lamp.name.clone().filter(|n| !n.is_empty());
        rows.push(Row {
            icon: Icon::Lamp,
            name: named.unwrap_or_else(|| lamp.model.clone()),
            note: match lamp.follow.as_str() {
                "pc" | "average" | "map" => "Matches the PC".into(),
                _ => "Own colour".into(),
            },
            value: match (lamp.connected, lamp.on) {
                (false, _) => "Not responding".into(),
                (true, false) => "Off".into(),
                (true, true) => format!("{}%", lamp.brightness),
            },
            colour: if lamp.connected && lamp.on { Rgb::parse(&lamp.color).unwrap_or(Rgb::WARM) } else { Rgb::DARK },
            trouble: !lamp.connected,
        });
    }
    for appliance in state.appliances.iter().flatten() {
        rows.push(Row {
            icon: Icon::Fryer,
            name: appliance.name.clone(),
            note: String::new(),
            value: match appliance.remaining_minutes {
                _ if !appliance.connected => "Not responding".into(),
                Some(left) if left > 0.0 => format!("{left:.0} min left"),
                _ if appliance.status.eq_ignore_ascii_case("idle") => "Ready".into(),
                _ => appliance.status.clone(),
            },
            colour: Rgb::DARK,
            trouble: !appliance.connected,
        });
    }
    if let Some(router) = &state.router {
        rows.push(Row {
            icon: Icon::Router,
            name: "5G router".into(),
            note: String::new(),
            value: match state.system.net_down_mbps {
                _ if !router.connected => "Not responding".into(),
                Some(down) => format!("{down:.0} Mb/s"),
                None => "Connected".into(),
            },
            colour: Rgb::DARK,
            trouble: !router.connected,
        });
    }
    rows.truncate(MOST_ROWS);
    rows
}

/// The four of the mockups come first. Somebody who renamed them sees their own first four.
fn scenes(state: &State) -> Vec<&str> {
    let all: Vec<&str> = state.scenes.iter().flatten().map(|s| s.name.as_str()).collect();
    let usual = ["Gaming", "Work", "Movie", "Night"].into_iter().filter(|name| all.contains(name));
    let others = all.iter().copied().filter(|name| !["Gaming", "Work", "Movie", "Night"].contains(name));
    usual.chain(others).take(MOST_SCENES).collect()
}

/// Green only when the service itself says the hand-back stands ready.
fn safety(state: &State) -> Safety {
    let say = |title, words, mood| Safety { title, words, mood };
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

/// A part shows its own look when it has one, else the look of the whole PC. The picture stands still for now.
fn colours(lighting: &Lighting) -> Colours {
    let whole = Look { effect: lighting.effect.clone(), color: lighting.color.clone(), brightness: lighting.brightness };
    let mut looks = [const { None::<&Look> }; LIGHTS];
    if let Some(own) = &lighting.part_looks {
        for device in &lighting.devices {
            for (light, keys) in keys(device) {
                // The narrowest part wins, as in the service.
                looks[light as usize] = keys.iter().rev().find_map(|key| own.get(key)).or(looks[light as usize]);
            }
        }
    }
    std::array::from_fn(|light| {
        let look = looks[light].unwrap_or(&whole);
        look_colours(look)[light % 3].dimmed(look.brightness)
    })
}

/// The names under which a device's lights may have a look of their own, from wide to narrow. The first used header of
/// the board carries the pump's ring of 12 LEDs and then the radiator fans, the second the case fans: the same reading
/// as `SpatialEffects.PartName` and `Pieces` in the service.
fn keys(device: &LightDevice) -> Vec<(Light, Vec<String>)> {
    let id = &device.id;
    let kind = device.kind.to_lowercase();
    if kind.contains("ram") || kind.contains("memory") {
        return vec![(Light::Memory, vec![id.clone()])];
    }
    if kind.contains("gpu") || kind.contains("graphics") {
        return vec![(Light::Card, vec![id.clone()])];
    }
    if !kind.contains("motherboard") {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut headers = 0;
    for (index, zone) in device.zones.iter().flatten().enumerate() {
        let (whole, header) = (vec![id.clone(), format!("{id}/zone/{index}")], zone.max_leds > zone.min_leds);
        if !header {
            found.push((Light::Board, whole));
            continue;
        }
        if zone.led_count == 0 {
            continue;
        }
        let piece =
            |first: u32, count: u32| whole.iter().cloned().chain([format!("{id}/leds/{first}+{count}")]).collect::<Vec<_>>();
        match headers {
            0 => {
                found.push((Light::Pump, piece(zone.first_led, 12)));
                if zone.led_count > 12 {
                    found.push((Light::Radiator, piece(zone.first_led + 12, zone.led_count - 12)));
                }
            }
            1 => found.push((Light::CaseFans, whole)),
            _ => {}
        }
        headers += 1;
    }
    found
}

/// An effect with several colours gets three that suit it.
fn look_colours(look: &Look) -> [Rgb; 3] {
    match look.effect.as_str() {
        "Off" => [Rgb::DARK; 3],
        "RainbowWave" | "ColorCycle" => [Rgb(255, 60, 60), Rgb(60, 220, 120), Rgb(70, 110, 255)],
        "Aurora" => [Rgb(40, 220, 150), Rgb(60, 130, 255), Rgb(150, 80, 255)],
        "Fire" | "Candle" => [Rgb(255, 90, 20), Rgb(255, 140, 40), Rgb(255, 60, 16)],
        "OceanRipple" => [Rgb(20, 130, 255), Rgb(30, 210, 230), Rgb(40, 90, 230)],
        "Plasma" => [Rgb(255, 60, 170), Rgb(120, 70, 255), Rgb(60, 130, 255)],
        _ => [Rgb::parse(&look.color).unwrap_or(Rgb::WARM); 3],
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
        assert_eq!((home.cpu.as_str(), home.cpu_words, home.load.as_str()), ("–", NO_READING, "–"));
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
        assert_eq!(values, ["70%", "60%", "Ready", "60 Mb/s"]);
        assert_eq!((home.scenes.len(), home.scene, home.safety.mood), (4, Some(0), Mood::Good));
        assert!(home.pretend);
    }

    #[test]
    fn trouble_is_said_in_words() {
        let mut state = demo::state("Night");
        state.health = Health { fan_failsafe_active: true, handback: Some("Armed".into()), mock: false };
        state.fans[1].stalled = true;
        state.system.cpu_temp = Some(91.0);
        if let Some(lamps) = &mut state.lamps {
            lamps[0].connected = false;
        }
        let home = home(&state);
        assert_eq!((home.safety.title, home.safety.mood), ("Fans at full speed", Mood::Bad));
        assert_eq!((home.case_fans.as_str(), home.cpu_words), ("Not turning", "Hot"));
        assert_eq!((home.room[0].value.as_str(), home.room[0].trouble), ("Not responding", true));
    }

    #[test]
    fn the_slowest_fan_counts() {
        let fan = |rpm| Fan { name: "Case fans".into(), rpm, ..Fan::default() };
        assert_eq!(fans(&[fan(Some(700.0)), fan(None), fan(Some(1000.4))]).1, "700 rpm");
        assert_eq!(rpm(12_005.0), "12,005 rpm");
    }

    /// The owner's board: its logo, the header with the pump and three radiator fans, and the one with the case fans.
    #[test]
    fn every_part_can_have_its_own_colour() {
        let zone = |first_led, led_count, max_leds| Zone {
            first_led,
            led_count,
            min_leds: if max_leds > led_count { 0 } else { max_leds },
            max_leds,
        };
        let device = |id: &str, kind: &str, zones| LightDevice { id: id.into(), kind: kind.into(), zones: Some(zones) };
        let look = |color: &str| Look { effect: "Static".into(), color: color.into(), brightness: 1.0 };
        let own = [
            ("board/zone/0", "#000001"),
            ("board/zone/1", "#000002"),
            ("board/leds/2+12", "#000003"),
            ("board/zone/2", "#000004"),
            ("gpu", "#000005"),
        ];
        let lighting = Lighting {
            effect: "Static".into(),
            color: "#0000FF".into(),
            brightness: 1.0,
            devices: vec![
                device("board", "Motherboard", vec![zone(0, 2, 2), zone(2, 48, 120), zone(50, 36, 120), zone(86, 0, 120)]),
                device("ram", "RAM", vec![zone(0, 10, 10)]),
                device("gpu", "GPU", vec![zone(0, 4, 4)]),
            ],
            part_looks: Some(own.iter().map(|(key, color)| ((*key).to_owned(), look(color))).collect()),
        };
        assert_eq!(colours(&lighting).map(|c| c.2), [4, 2, 3, 255, 5, 1], "case fans, radiator, pump, RAM, card, board");
        assert_eq!(colours(&Lighting { part_looks: None, ..lighting }), [Rgb(0, 0, 255); LIGHTS]);
    }

    #[test]
    fn renamed_scenes_still_show() {
        let scenes_of = |names: &[&str]| State {
            scenes: Some(names.iter().map(|n| Scene { name: (*n).into() }).collect()),
            ..State::default()
        };
        assert_eq!(home(&scenes_of(&["Away", "Night", "Gaming", "Reading"])).scenes, ["Gaming", "Night", "Away", "Reading"]);
    }
}
