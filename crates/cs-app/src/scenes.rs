//! Which scenes there are to pick, and which one is on.
//!
//! The core's come first, but only when they would change something here: with no lamp and no lights of its own, a press
//! would do nothing. Today's service still has its own, and those can only be looked at.

use std::collections::BTreeSet;

use cs_ipc::core::{By, RuleNow, Skipped, Snapshot, Started};
use cs_rules::Do;

use crate::devices::{self, Which};
use crate::lighting::{self, PART_NAMES, PARTS};
use crate::state::State;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Scenes<'a> {
    pub names: Vec<&'a str>,
    /// None when none is on, or when several share what shows.
    pub on: Option<&'a str>,
    /// The core has them, so they can be picked.
    pub of_core: bool,
}

pub fn list(state: &State) -> Scenes<'_> {
    if let Some(core) = state.core.as_ref().filter(|core| !core.scenes.is_empty() && does_something(state, core)) {
        return Scenes { names: core.scenes.iter().map(|scene| scene.name.as_str()).collect(), on: on(core), of_core: true };
    }
    Scenes {
        names: state.scenes.iter().flatten().map(|scene| scene.name.as_str()).collect(),
        on: state.automations.as_ref().and_then(|automations| automations.scene.as_deref()),
        of_core: false,
    }
}

pub(crate) fn does_something(state: &State, core: &Snapshot) -> bool {
    let lights = core.lights.as_ref().is_some_and(|lights| lights.on && lights.waits.is_none() && !lights.parts.is_empty());
    lights || core.devices.iter().any(|device| devices::only_a_lamp(state, &Which::Core(device.id.clone())))
}

fn on(core: &Snapshot) -> Option<&str> {
    let by_rule = core.rules.iter().filter(|seen| seen.state == RuleNow::Running).find_map(|seen| match &seen.rule.action {
        Do::Scene(name) => Some(name.as_str()),
        Do::Set(_) => None,
    });
    let name = by_rule.or_else(|| {
        let lights = core.lights.iter().filter(|lights| lights.on && lights.waits.is_none());
        let lamps = core.devices.iter().filter_map(|device| match &device.by {
            Some(By::Scene(name)) => Some(name.as_str()),
            _ => None,
        });
        let names: BTreeSet<&str> = lights.flat_map(|lights| lights.from_scene.names()).chain(lamps).collect();
        names.first().copied().filter(|_| names.len() == 1)
    })?;
    // As the list writes it: a rule may have it in other capitals.
    core.scenes.iter().map(|scene| scene.name.as_str()).find(|known| known.to_lowercase() == name.to_lowercase())
}

/// What a scene left as it was, and why. Empty when that is nothing.
pub fn left(started: &Started) -> String {
    let Some(first) = started.skipped.first() else { return String::new() };
    let (name, why) = match first {
        Skipped::Lights { why } => ("The PC's lights".to_owned(), why),
        Skipped::Part { part, why } => {
            let at = PARTS.iter().position(|known| lighting::named(*known) == *part);
            (format!("{} lights", at.map_or("Some", |at| PART_NAMES[at])), why)
        }
        Skipped::Lamp { name, why, .. } => (name.clone().unwrap_or_else(|| "One lamp".into()), why),
    };
    let more = match started.skipped.len() - 1 {
        0 => String::new(),
        1 => " One more stayed too.".into(),
        more => format!(" {more} more stayed too."),
    };
    format!("{name}: not changed. {why}{more}")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::state::Scene;

    fn state(core: Value) -> State {
        let scenes = Some(vec![Scene { name: "Of today".into() }]);
        State { core: Some(serde_json::from_value(core).unwrap()), scenes, ..State::default() }
    }

    fn lamp(local: &str, by: Value) -> Value {
        json!({ "id": format!("com.example.lamp:{local}"), "name": "Lamp", "capabilities": ["light@1"], "health": "online",
            "light": {}, "by": by })
    }

    fn lights(on: bool, waits: Value, from: Value) -> Value {
        json!({ "on": on, "look": { "effect": "Static", "color": "#FF0000", "speed": 1.0, "brightness": 1.0 },
            "parts": ["pump"], "waits": waits, "fromScene": from })
    }

    fn with(devices: Value, lights: Value, rules: Value) -> State {
        state(json!({ "devices": devices, "plugins": [], "lights": lights, "rules": rules,
            "scenes": [{ "name": "Gaming" }, { "name": "Night" }] }))
    }

    #[test]
    fn the_cores_scenes_show_only_where_they_change_something() {
        let is = |state: &State, of_core| {
            let list = list(state);
            assert_eq!(list.of_core, of_core);
            assert_eq!(list.names, if of_core { vec!["Gaming", "Night"] } else { vec!["Of today"] });
        };
        is(&with(json!([]), Value::Null, json!([])), false);
        is(&with(json!([]), lights(false, Value::Null, json!({})), json!([])), false);
        is(&with(json!([]), lights(true, json!("Not yet."), json!({})), json!([])), false);
        is(&with(json!([]), lights(true, Value::Null, json!({})), json!([])), true);
        is(&with(json!([lamp("1", Value::Null)]), Value::Null, json!([])), true);
        // A plug with a light is no lamp, and no scene reaches it.
        let mut plug = lamp("1", Value::Null);
        plug["capabilities"] = json!(["light@1", "switch@1"]);
        is(&with(json!([plug]), Value::Null, json!([])), false);
        assert_eq!(list(&State::default()), Scenes::default());
    }

    #[test]
    fn says_which_scene_is_on_and_none_when_two_share_it() {
        let night = json!({ "who": "scene", "name": "Night" });
        let gaming = json!({ "all": "Gaming" });
        let on = |state: &State| list(state).on.map(str::to_owned);
        assert_eq!(on(&with(json!([lamp("1", Value::Null)]), Value::Null, json!([]))), None);
        assert_eq!(on(&with(json!([lamp("1", night.clone())]), Value::Null, json!([]))).as_deref(), Some("Night"));
        let ours = |from: &Value| lights(true, Value::Null, from.clone());
        assert_eq!(on(&with(json!([]), ours(&gaming), json!([]))).as_deref(), Some("Gaming"));
        assert_eq!(on(&with(json!([lamp("1", night.clone())]), ours(&gaming), json!([]))), None);
        // Looks from before today's service took the lights don't show.
        let waits = lights(true, json!("Not yet."), gaming);
        assert_eq!(on(&with(json!([lamp("1", night.clone())]), waits, json!([]))).as_deref(), Some("Night"));

        let rule = |now: &str| {
            json!([{ "rule": { "id": "r1", "enabled": true, "when": "pcLocked", "do": { "scene": "GAMING" },
                "then": "goBackWhenItEnds" }, "state": now }])
        };
        let by_rule = |now: &str| on(&with(json!([lamp("1", night.clone())]), Value::Null, rule(now)));
        assert_eq!((by_rule("running").as_deref(), by_rule("waits").as_deref()), (Some("Gaming"), Some("Night")));
    }

    #[test]
    fn says_what_a_scene_left_alone() {
        let left = |skipped: Value| left(&serde_json::from_value(json!({ "skipped": skipped })).unwrap());
        let lamp = json!({ "what": "lamp", "device": "com.example.lamp:1", "name": "Desk lamp", "why": "It isn't answering." });
        assert_eq!(left(json!([])), "");
        assert_eq!(left(json!([lamp])), "Desk lamp: not changed. It isn't answering.");
        let lights = json!({ "what": "lights", "why": "None of them can be set right now." });
        let pump = json!({ "what": "part", "part": "pump", "why": "It isn't there right now." });
        assert_eq!(
            left(json!([lights, pump, lamp])),
            "The PC's lights: not changed. None of them can be set right now. 2 more stayed too."
        );
        assert_eq!(left(json!([pump, lamp])), "Pump lights: not changed. It isn't there right now. One more stayed too.");
    }
}
