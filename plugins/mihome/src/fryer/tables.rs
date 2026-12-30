//! What each fryer can report. Made from the tables in `src/ControlSpawn.Lighting/Specs`, which came from Xiaomi's public
//! model pages (<https://home.miot-spec.com/spec/careli.fryer.maf10a> and `.maf02`).
//!
//! Only for reading, so the actions, the ranges and the properties that can only be written were left out on purpose.

use super::Property;

const fn p(siid: u32, piid: u32, name: &'static str, unit: Option<&'static str>, labels: &'static [&'static str]) -> Property {
    Property { siid, piid, name, unit, labels }
}

pub(super) const MAF10A: &[Property] = &[
    p(
        2,
        1,
        "status",
        None,
        &[
            "off",
            "idle",
            "paused",
            "scheduled",
            "cooking",
            "preheating",
            "done",
            "preheat-done",
            "preheat-paused",
            "basket-paused",
            "keeping-warm",
            "warm-paused",
            "warm-done",
            "crispy-roast",
            "degrease",
        ],
    ),
    p(2, 2, "fault", None, &["none", "NTC disconnected", "NTC shorted", "NTC failed"]),
    p(2, 3, "target-time", Some("minutes"), &[]),
    p(2, 4, "target-temperature", Some("celsius"), &[]),
    p(2, 5, "left-time", Some("minutes"), &[]),
    p(2, 6, "auto-keep-warm", None, &[]),
    p(2, 7, "current-keep-warm", None, &[]),
    p(
        2,
        8,
        "mode",
        None,
        &[
            "manual",
            "fries",
            "wings",
            "steak",
            "lamb",
            "fish",
            "shrimp",
            "vegetables",
            "cake",
            "pizza",
            "defrost",
            "dried-fruit",
            "yogurt",
        ],
    ),
    p(2, 9, "preheat", None, &[]),
    p(2, 10, "recipe-id", None, &[]),
    p(2, 11, "recipe-name", None, &[]),
    p(2, 12, "recipe-sync", None, &[]),
    p(2, 13, "target-cooking-measure", None, &["none", "single", "double", "half", "full"]),
    p(2, 14, "turn-pot", None, &["unknown", "not-needed", "turn-basket"]),
    p(2, 15, "turn-pot-config", None, &[]),
    p(2, 16, "texture", None, &["none", "crispy", "tender", "degrease"]),
    p(2, 17, "reservation-left-time", None, &[]),
    p(2, 18, "cooking-weight", None, &[]),
];

pub(super) const MAF02: &[Property] = &[
    p(
        2,
        1,
        "status",
        None,
        &[
            "off",
            "idle",
            "paused",
            "scheduled",
            "cooking",
            "preheating",
            "done",
            "preheat-done",
            "preheat-paused",
            "basket-paused",
        ],
    ),
    p(2, 2, "fault", None, &["none", "NTC disconnected", "NTC shorted"]),
    p(2, 3, "target-time", Some("minutes"), &[]),
    p(2, 4, "target-temperature", Some("celsius"), &[]),
    p(2, 5, "left-time", Some("minutes"), &[]),
    p(3, 1, "recipe-id", None, &[]),
    p(3, 5, "appoint-time", None, &[]),
    p(3, 6, "food-quantity", None, &["none", "single", "double", "half", "full"]),
    p(3, 7, "preheat-switch", None, &["unavailable", "off", "on"]),
    p(3, 8, "appoint-time-left", None, &[]),
    p(3, 10, "turn-pot", None, &["not-needed", "off", "turn-basket"]),
];
