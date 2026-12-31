//! What Ctrl+K finds: pages, devices, scenes and the commands the window already has.
//!
//! What heats, or turns something off for good, is never a command here: its row only opens the page it is on.

use crate::alerts::ALERTS;
use crate::devices::{self, Device};
use crate::health::{self, COOLING, DEVICES, LIGHTING, OVERVIEW, PLUGINS, RULES, SCENES, Service, YOUR_PC};
use crate::lighting::{self, EFFECTS, PART_NAMES, PARTS};
use crate::scene::Light;
<<<<<<< HEAD
use crate::settings::SETTINGS;
=======
use crate::scenes;
>>>>>>> origin/claude/alerts
use crate::state::State;
use crate::view::Icon;

/// As many rows as a window 640 high holds.
pub const MOST: usize = 8;

/// What happens when a row is picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    Page(i32),
    About,
    /// One half of the Devices page.
    Half {
        desk: bool,
    },
    /// A thing on the Devices page. By place and name, because the list can change while the search is open.
    Device {
        desk: bool,
        at: usize,
        name: String,
    },
    /// A part of the PC on the Lighting page.
    Part(Light),
    Scene(String),
    Lamp {
        at: usize,
        name: String,
        on: bool,
    },
    /// An effect for the whole PC.
    Effect(&'static str),
    FindDevices,
    StartService,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    /// What it can't do, or why it only opens a page. Often empty.
    pub note: &'static str,
    pub kind: &'static str,
    /// Also found by these.
    words: &'static str,
    pub go: Go,
}

impl Entry {
    /// The whole row for a screen reader.
    pub fn spoken(&self) -> String {
        let parts = [self.title.as_str(), self.kind, self.note];
        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(". ")
    }
}

fn entry(title: impl Into<String>, kind: &'static str, words: &'static str, go: Go) -> Entry {
    Entry { title: title.into(), note: "", kind, words, go }
}

impl Entry {
    fn noted(self, note: &'static str) -> Entry {
        Entry { note, ..self }
    }
}

const ONLY_LOOKS_SCENES: &str = "This preview only looks. Change scenes in today's app.";
const ONLY_LOOKS_LIGHTS: &str = "This preview only looks. Change the lights in today's app.";
const OFF_HERE: &str = "Controls are off here.";

/// Everything that can be found now. `pretend` is the made-up PC, which can be changed where the real one only looks.
pub fn entries(state: &State, pretend: bool) -> Vec<Entry> {
    let page = |title, words, page| entry(title, "Page", words, Go::Page(page));
    let mut all = vec![
        page("Overview", "home start temperature", OVERVIEW),
        page("Devices", "room lamps plugs router", DEVICES),
        page("Cooling", "fans pump temperatures curves", COOLING),
        page("Lighting", "lights colours effects rgb", LIGHTING),
        page("Rules", "automations", RULES),
        page("Your scenes", "new change edit delete rename save scene", SCENES),
        page("Plugins", "add setup", PLUGINS),
        page("Readings and history", "your pc chart temperature load network", YOUR_PC),
        // After the readings: with nothing typed only eight show, and the bell has a button on every page.
        page("Alerts", "bell warnings problems trouble wrong notices notifications", ALERTS),
        entry("Desk", "Page", "mouse keyboard headset devices", Go::Half { desk: true }),
        page("Settings", "celsius fahrenheit degrees motion animation tray notices startup folder", SETTINGS),
        entry("About Control Spawn", "Page", "version licence", Go::About),
    ];
    // Until the PC has answered, nobody knows what else there is.
    if state.service == Service::Loading {
        return all;
    }
    let room = devices::all(state);
    let desk = devices::on_the_desk(state);
    for (is_desk, list) in [(false, &room), (true, &desk)] {
        all.extend(list.iter().enumerate().map(|(at, device)| {
            let name = device.row.name.clone();
            entry(name.clone(), "Device", words_for(device), Go::Device { desk: is_desk, at, name })
        }));
    }
    all.extend(state.fans.iter().map(|fan| entry(fan.name.clone(), "Cooling", "fan speed rpm", Go::Page(COOLING))));
    let parts = PARTS.iter().zip(PART_NAMES).filter(|(part, _)| !lighting::missing(state, **part));
    all.extend(parts.map(|(part, name)| entry(format!("{name} lights"), "Lighting", "colour effect", Go::Part(*part))));
    let mut found: Vec<String> = lighting::found(state).into_iter().map(|part| part.name).collect();
    found.dedup();
    all.extend(found.into_iter().map(|name| entry(name, "Lighting", "lights", Go::Page(LIGHTING))));

    let scenes = scenes::list(state);
    for scene in scenes.names {
        let title = format!("{scene} scene");
        let opens = |note| entry(title.clone(), "Opens Overview", "mode", Go::Page(OVERVIEW)).noted(note);
        all.push(if health::scenes_locked(state) {
            opens(OFF_HERE)
        } else if !pretend && !scenes.of_core {
            opens(ONLY_LOOKS_SCENES)
        } else {
            entry(title.clone(), "Scene", "mode", Go::Scene(scene.to_owned()))
        });
    }

    // Only a lamp whose page has a switch now, and only one that somebody here can reach.
    for (at, device) in room.iter().enumerate() {
        let Some(lamp) = &device.panel.lamp else { continue };
        if !pretend && matches!(lamp.which, devices::Which::Service(_)) {
            continue;
        }
        let name = device.row.name.clone();
        let title = format!("Turn {} {name}", if lamp.on { "off" } else { "on" });
        if !devices::only_a_lamp(state, &lamp.which) {
            let go = Go::Device { desk: false, at, name };
            let note = "It is more than a lamp, so this only opens it.";
            all.push(entry(title, "Opens its page", "lamp light switch", go).noted(note));
            continue;
        }
        all.push(entry(title, "Command", "lamp light switch", Go::Lamp { at, name, on: !lamp.on }));
    }
    let locked = !health::lights_locked(state).is_empty();
    let looks_only = !pretend && lighting::of_core(state).is_none();
    let opens = |title: &str, words, note| entry(title, "Opens Lighting", words, Go::Page(LIGHTING)).noted(note);
    if locked || looks_only {
        let note = if locked { OFF_HERE } else { ONLY_LOOKS_LIGHTS };
        all.push(opens("Lights off", "dark turn pc", note));
    } else {
        all.push(entry("Lights off", "Command", "dark turn pc", Go::Effect("Off")));
        all.extend(
            EFFECTS
                .iter()
                .filter(|effect| effect.id != "Off")
                .map(|effect| entry(format!("Lights: {}", effect.name), "Command", "effect pc colour", Go::Effect(effect.id))),
        );
    }

    // What heats or can't be taken back opens its page and does nothing else.
    for (at, device) in room.iter().enumerate() {
        let name = device.row.name.clone();
        let go = Go::Device { desk: false, at, name: name.clone() };
        if device.panel.plug.is_some() {
            let note = "A plug can't be turned on again from here, so this only opens it.";
            all.push(entry(format!("Turn off {name}"), "Opens its page", "plug switch power", go).noted(note));
        } else if device.row.icon == Icon::Fryer {
            let note = "Nothing here starts anything that heats. This only opens it.";
            all.push(entry(format!("Start {name}"), "Opens its page", "cook heat preheat fryer", go).noted(note));
        }
    }
    if !state.fans.is_empty() {
        let quiet = entry("Make it quiet", "Opens Cooling", "silent noise loud fan mode", Go::Page(COOLING));
        all.push(quiet.noted("This window can't change the fans yet."));
    }
    if state.core.is_some() && state.read_only.is_none() {
        all.push(entry("Find devices", "Command", "search scan new add", Go::FindDevices));
    }
    if matches!(state.service, Service::Absent | Service::Old) {
        all.push(entry("Start service", "Command", "fans fix connect", Go::StartService));
    }
    all
}

fn words_for(device: &Device) -> &'static str {
    match device.row.icon {
        Icon::Pc => "computer",
        Icon::Lamp => "lamp light bulb",
        Icon::Fryer => "fryer kitchen appliance",
        Icon::Router => "internet network 5g wifi",
        Icon::Mouse => "mouse battery",
        Icon::Plug => "plug socket power",
    }
}

/// Where a thing is now: at its old place when it is still there, else wherever its name went.
pub fn position(all: &[Device], at: usize, name: &str) -> Option<usize> {
    let same = |device: &Device| device.row.name == name;
    if all.get(at).is_some_and(same) { Some(at) } else { all.iter().position(same) }
}

/// Words that say nothing about what is wanted.
const FILLER: [&str; 7] = ["a", "an", "it", "make", "my", "the", "to"];

fn split(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The rows for what was typed, best first. With nothing typed, the pages.
pub fn find(all: Vec<Entry>, typed: &str) -> Vec<Entry> {
    let whole = split(typed);
    let mut wanted: Vec<&String> = whole.iter().filter(|w| !FILLER.contains(&w.as_str())).collect();
    if wanted.is_empty() {
        wanted = whole.iter().collect();
    }
    if wanted.is_empty() {
        // Signs alone are not "nothing typed".
        return if typed.trim().is_empty() { all.into_iter().take(MOST).collect() } else { Vec::new() };
    }
    let start = whole.join(" ");
    let mut scored: Vec<(u32, Entry)> = all
        .into_iter()
        .filter_map(|entry| {
            let (title, words) = (split(&entry.title), split(entry.words));
            let mut score = 0;
            for typed in &wanted {
                let best = |words: &[String]| words.iter().map(|word| word_score(typed, word)).max().unwrap_or(0);
                // A hit in the name counts twice.
                let one = (2 * best(&title)).max(best(&words));
                if one == 0 {
                    return None;
                }
                score += one;
            }
            if title.join(" ").starts_with(&start) {
                score += 100;
            }
            Some((score, entry))
        })
        .collect();
    // Keeps the order of the list among equals: pages, then devices, then the rest.
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().take(MOST).map(|(_, entry)| entry).collect()
}

/// 0 is no match.
fn word_score(typed: &str, word: &str) -> u32 {
    let (typed_chars, word_chars): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.chars().collect());
    let long = typed_chars.len();
    if typed == word {
        return 100;
    }
    if word.starts_with(typed) {
        return 80;
    }
    if long >= 3 && word.contains(typed) {
        return 60;
    }
    // Short words would match nearly anything with a mistake in them. Three letters need the right first one.
    let mistakes = match long {
        0..=2 => return 0,
        3 => {
            let close = typed_chars.first() == word_chars.first() && distance(&typed_chars, &word_chars) == 1;
            return if close { 40 } else { 0 };
        }
        4..=6 => 1,
        _ => 2,
    };
    // Also against the start of the word: a mistake can come before the word is typed out.
    let apart = [long, long + 1, word_chars.len()]
        .into_iter()
        .map(|upto| distance(&typed_chars, &word_chars[..upto.min(word_chars.len())]))
        .min()
        .unwrap_or(usize::MAX);
    match apart {
        n if n <= mistakes => 50 - 10 * n as u32,
        _ => 0,
    }
}

/// How many letters are wrong, missing, extra or swapped with their neighbour.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut two_back: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            row[j] = (last[j] + 1).min(row[j - 1] + 1).min(last[j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(two_back[j - 2] + 1);
            }
        }
        two_back = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

/// The row after an arrow key. The ends meet.
pub fn step(at: usize, by: i32, rows: usize) -> usize {
    let rows = i64::try_from(rows).unwrap_or(0).max(1);
    let next = (i64::try_from(at).unwrap_or(0) + i64::from(by)).rem_euclid(rows);
    usize::try_from(next).unwrap_or(0)
}

/// What is said when there is no row.
pub fn nothing(state: &State) -> &'static str {
    if state.service == Service::Loading {
        "Still looking for your PC, so only pages are found so far."
    } else {
        "Nothing matches. Search finds pages, devices, scenes and what this window can do."
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::demo;

    fn pretend() -> Vec<Entry> {
        entries(&demo::state("Gaming"), true)
    }

    fn first(typed: &str) -> String {
        find(pretend(), typed).first().map(|e| e.title.clone()).unwrap_or_default()
    }

    #[test]
    fn close_matches_are_found_best_first() {
        for (typed, wanted) in [
            ("cooling", "Cooling"),
            ("cool", "Cooling"),
            ("coolnig", "Cooling"),
            ("ligting", "Lighting"),
            ("pulgins", "Plugins"),
            ("Room lamp", "Room lamp"),
            ("rom lamp", "Room lamp"),
            ("dsk", "Desk"),
            ("nigth", "Night scene"),
            ("lights off", "Lights off"),
            ("lihgts off", "Lights off"),
            ("make it quiet", "Make it quiet"),
            ("auror", "Lights: Aurora"),
            ("cofee", "Coffee machine"),
            ("superlight", "PRO X Superlight 2"),
        ] {
            assert_eq!(first(typed), wanted, "{typed}");
        }
        for typed in ["xylophone", "qq", "!!"] {
            assert_eq!(find(pretend(), typed), [], "{typed}");
        }
    }

    #[test]
    fn nothing_typed_shows_the_pages() {
        let rows = find(pretend(), "  ");
        assert_eq!(rows.len(), MOST);
        assert!(rows.iter().all(|row| row.kind == "Page"));
        assert!(find(pretend(), "l").len() <= MOST);
    }

    #[test]
    fn what_heats_or_cannot_be_taken_back_only_opens_its_page() {
        let all = pretend();
        for entry in &all {
            let name = match &entry.go {
                Go::Lamp { name, .. } => name,
                _ => continue,
            };
            assert!(name.ends_with("lamp"), "only lamps are switched: {name}");
        }
        for typed in ["turn off coffee machine", "start air fryer", "cook"] {
            let row = find(all.clone(), typed).remove(0);
            assert_eq!(row.kind, "Opens its page", "{typed}");
            assert!(matches!(row.go, Go::Device { desk: false, .. }), "{typed}");
            assert!(!row.note.is_empty());
        }
    }

    #[test]
    fn a_lamp_that_also_switches_power_or_heats_only_opens_its_page() {
        for (more, command) in [(json!([]), true), (json!(["switch@1"]), false), (json!(["appliance@1"]), false)] {
            let mut state = demo::state("Gaming");
            let mut lamp = json!({ "id": "com.example.lamp:1", "name": "Heat lamp", "capabilities": ["light@1"],
                "health": "online", "light": { "on": false, "brightness": 40 } });
            lamp["capabilities"].as_array_mut().unwrap().extend(more.as_array().unwrap().clone());
            state.core.as_mut().unwrap().devices.push(serde_json::from_value(lamp).unwrap());
            let row = find(entries(&state, false), "turn on heat lamp").remove(0);
            assert_eq!(row.title, "Turn on Heat lamp");
            assert_eq!(matches!(row.go, Go::Lamp { .. }), command, "{more}");
            assert_eq!(matches!(row.go, Go::Device { desk: false, .. }), !command, "{more}");
        }
    }

    #[test]
    fn the_real_pc_is_only_looked_at_where_the_window_only_looks() {
        let mut state = demo::state("Gaming");
        // Today's service has the lights then.
        state.core = None;
        let all = entries(&state, false);
        assert!(!all.iter().any(|e| matches!(e.go, Go::Scene(_) | Go::Effect(_) | Go::Lamp { .. })));
        let night = find(all.clone(), "night").remove(0);
        assert_eq!((night.go, night.note), (Go::Page(OVERVIEW), ONLY_LOOKS_SCENES));
        let off = find(all, "lights off").remove(0);
        assert_eq!((off.go, off.note), (Go::Page(LIGHTING), ONLY_LOOKS_LIGHTS));
    }

    #[test]
    fn the_cores_scenes_are_started_also_on_the_real_pc() {
        let mut state = demo::in_state("no-guardian", "Gaming").unwrap();
        let night = |state: &State| find(entries(state, false), "night scene").remove(0).go;
        assert_eq!(night(&state), Go::Scene("Night".into()));
        state.read_only = Some("Only looking.".into());
        assert_eq!(night(&state), Go::Page(OVERVIEW));
    }

    #[test]
    fn a_window_that_may_only_look_offers_no_command_that_changes() {
        let state = demo::in_state("read-only", "Gaming").unwrap();
        let changes = |e: &Entry| matches!(e.go, Go::Scene(_) | Go::Effect(_) | Go::Lamp { .. } | Go::FindDevices);
        assert!(!entries(&state, true).iter().any(changes));
    }

    #[test]
    fn before_the_pc_answers_only_pages_are_found() {
        let state = demo::in_state("loading", "Gaming").unwrap();
        let all = entries(&state, true);
        assert!(all.iter().all(|e| e.kind == "Page"));
        assert!(nothing(&state).starts_with("Still looking"));
        let gone = demo::in_state("no-service", "Gaming").unwrap();
        assert!(entries(&gone, true).iter().any(|e| e.go == Go::StartService));
    }

    #[test]
    fn arrows_go_round_and_a_moved_thing_is_found_again() {
        assert_eq!((step(0, -1, 3), step(2, 1, 3), step(1, 1, 3), step(0, 1, 0)), (2, 0, 2, 0));
        let room = devices::all(&demo::state("Gaming"));
        let name = room[2].row.name.clone();
        assert_eq!(position(&room, 2, &name), Some(2));
        assert_eq!(position(&room, 0, &name), Some(2));
        assert_eq!(position(&room, 0, "Gone"), None);
    }

    #[test]
    fn a_mistake_is_one_letter_or_one_swap() {
        let apart = |a: &str, b: &str| distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        assert_eq!((apart("lamp", "lamp"), apart("lmap", "lamp"), apart("lap", "lamp")), (0, 1, 1));
        assert_eq!((apart("lamps", "lamp"), apart("", "ab"), apart("abcd", "wxyz")), (1, 2, 4));
    }
}
