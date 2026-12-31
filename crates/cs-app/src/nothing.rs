//! For the tests of the pages: what a start with nothing may say. Each page's test is in the page's own file.

use std::fmt::Debug;

use serde_json::json;

use crate::health::Service;
use crate::lighting;
use crate::state::State;

/// Makers and product names from docs/rust and the plugins' own names, as in `cs-core/tests/nothing.rs`.
const BRANDS: &[&str] = &[
    "AMD",
    "Armoury",
    "ASRock",
    "ASUS",
    "Careli",
    "Corsair",
    "Fintek",
    "G HUB",
    "GeForce",
    "Govee",
    "Home Assistant",
    "Hue",
    "HyperX",
    "iCUE",
    "Intel",
    "ITE",
    "LIFX",
    "Logitech",
    "Mi Home",
    "Nanoleaf",
    "Nuvoton",
    "NVIDIA",
    "OpenRGB",
    "Philips",
    "Radeon",
    "Razer",
    "Redragon",
    "ROG",
    "Ryzen",
    "Shelly",
    "SteelSeries",
    "Superlight",
    "Taichi",
    "TP-Link",
    "Tuya",
    "Vengeance",
    "Winbond",
    "WLED",
    "Xiaomi",
    "Yeelight",
    "ZLT",
];
/// Things of a room that nobody found.
const UNFOUND: &[&str] = &["lamp", "lamps", "bulb", "router", "fryer"];

/// The window before anything has answered, and with only the core there, which has found nothing.
pub(crate) fn states() -> [State; 2] {
    let core = json!({ "devices": [], "plugins": [], "lights": {
        "on": false, "look": { "effect": "Static", "color": "#FF5A1F", "speed": 1.0, "brightness": 1.0 } } });
    let mut alone = State { core: serde_json::from_value(core).ok(), service: Service::Absent, ..State::default() };
    assert!(alone.core.is_some(), "the made-up news of the core can't be read");
    lighting::use_core(&mut alone);
    [State::default(), alone]
}

/// The texts in a value: what `{:?}` shows between quotes. The rest are names in our code, such as a field `lamp`.
pub(crate) fn said(value: &impl Debug) -> String {
    let (mut all, mut inside) = (String::new(), false);
    let shown = format!("{value:?}");
    let mut letters = shown.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => {
                inside = !inside;
                all.push('\n');
            }
            // A quote inside a text doesn't end it.
            '\\' if inside => all.extend(letters.next()),
            _ if inside => all.push(letter),
            _ => {}
        }
    }
    all
}

/// Which of these stand in the text, as whole words: "rog" isn't in "program".
fn found<'a>(text: &str, list: &[&'a str]) -> Vec<&'a str> {
    let words = |text: &str| {
        let parts = text.split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty());
        format!(" {} ", parts.map(str::to_lowercase).collect::<Vec<_>>().join(" "))
    };
    let text = words(text);
    list.iter().copied().filter(|name| text.contains(&words(name))).collect()
}

pub(crate) fn nameless(text: &str) {
    let named = [found(text, BRANDS), found(text, UNFOUND)].concat();
    assert!(named.is_empty(), "{named:?} in {text}");
}

#[test]
fn the_check_itself_notices() {
    let text = said(&("A \"Yeelight\" lamp", Some(5), "program"));
    assert_eq!([found(&text, BRANDS), found(&text, UNFOUND)].concat(), ["Yeelight", "lamp"]);
}
