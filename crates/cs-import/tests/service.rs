//! A whole settings file as today's service writes it, with made-up values, and what happens when parts of it break.

use cs_import::*;
use cs_model::rules::RuleSettings;
use proptest::prelude::*;
use serde_json::{Value, json};

const TODAY: &str = include_str!("today/service-settings.json");
/// Shaped like a Mi Home token, but made up.
const TOKEN: &str = "0badc0de0badc0de0badc0de0badc0de";

/// serde_json sorts the names, so compare what comes from here only with `read(&today())`.
fn today() -> Value {
    serde_json::from_str(TODAY).expect("the test file is good")
}
fn read(value: &Value) -> Import<ServiceSettings> {
    service_settings(&value.to_string())
}
/// Each part of the settings as text, so that they can be compared one by one.
fn parts(s: &ServiceSettings) -> [(&'static str, String); 21] {
    macro_rules! show {
        ($($json:literal => $value:expr),+ $(,)?) => { [$(($json, format!("{:?}", $value))),+] };
    }
    show! {
        "devices" => s.devices, "discovery" => s.discovery, "fans" => s.fans.groups, "headerFans" => s.fans.headers,
        "fanProfiles" => s.fans.profiles, "lighting" => s.lighting, "bindings" => s.sensor_lights, "map" => s.case_map,
        "events" => s.event_flashes, "syncedDevices" => s.synced_devices, "ledLayers" => s.led_layers,
        "partLooks" => s.part_looks, "zoneSizes" => s.zone_sizes, "lamp" => s.lamp, "lamps" => s.lamps,
        "openRgbPath" => s.open_rgb_path, "launchOpenRgb" => s.launch_open_rgb, "routerEnabled" => s.router_enabled,
        "routerHost" => s.router_host, "automations" => s.rules, "scenes" => s.scenes,
    }
}
/// The place of every value in the file, as a JSON pointer.
fn places(value: &Value, at: &str, out: &mut Vec<String>) {
    out.push(at.to_owned());
    match value {
        Value::Object(map) => {
            for (name, inner) in map {
                places(inner, &format!("{at}/{}", name.replace('~', "~0").replace('/', "~1")), out);
            }
        }
        Value::Array(items) => {
            for (i, inner) in items.iter().enumerate() {
                places(inner, &format!("{at}/{i}"), out);
            }
        }
        _ => {}
    }
}
fn all_places() -> Vec<String> {
    let mut out = Vec::new();
    places(&today(), "", &mut out);
    out
}

#[test]
fn a_healthy_file_comes_over_without_a_note() {
    let got = service_settings(TODAY);
    assert_eq!((got.notes, got.more_notes), (vec![], 0));
    let s = got.value.unwrap();
    for (name, value) in parts(&s) {
        assert_ne!(value, "None", "{name}");
    }
    assert!(!s.fans.damaged);
    assert_eq!(s.fans.headers.as_ref().unwrap()[1].1.hold, Some(3.5));
    assert_eq!(s.lighting.as_ref().unwrap().effect, Some(Effect::RainbowWave), "Gradient flow is the rainbow now");
    let scenes: Vec<_> = s.scenes.as_ref().unwrap().iter().map(|s| (s.name.as_str(), s.fan_mode)).collect();
    let want = [("Gaming", Some(FanMode::Turbo)), ("Night", Some(FanMode::Silent)), ("My evening", Some(FanMode::Standard))];
    assert_eq!(scenes, want, "in the user's order");
    assert_eq!(s.lamps_in_use().len(), 2);
    let rules = s.rules.unwrap().or(RuleSettings::default());
    assert_eq!((rules.game_enabled, rules.night_start.as_str()), (false, "22:30"));
}

#[test]
fn a_file_without_a_version_is_the_same_layout() {
    let mut old = today();
    old.as_object_mut().unwrap().remove("schemaVersion");
    assert_eq!(read(&old), read(&today()));
}

#[test]
fn what_the_file_does_not_say_stays_unknown() {
    let got = service_settings(r#"{"schemaVersion":1,"lamp":{"on":false}}"#);
    assert!(got.notes.is_empty());
    let s = got.value.unwrap();
    for (name, value) in parts(&s).into_iter().filter(|(name, _)| *name != "lamp") {
        assert_eq!(value, "None", "{name}");
    }
    assert_eq!((s.lamps_in_use()[0].look.on, s.lamps_in_use()[0].look.brightness), (Some(false), None));
}

#[test]
fn a_newer_file_is_left_alone() {
    for version in ["2", "\"2\"", "1.5", "1e999"] {
        let got = service_settings(&format!(r#"{{"scenes":{{}},"schemaVersion":{version},"new":1}}"#));
        assert_eq!(got.value, None, "{version}");
        assert_eq!(got.notes, [Note { at: "schemaVersion".into(), why: Why::NewerVersion }], "{version}");
    }
    let got = service_settings(r#"{"schemaVersion":"one","routerEnabled":true}"#);
    assert_eq!(got.value.unwrap().router_enabled, Some(true), "a broken number isn't a newer version");
}

#[test]
fn a_file_that_is_no_use_gives_nothing_so_the_copy_can_be_tried() {
    for text in ["", "\0\0\0", &TODAY[..TODAY.len() / 2], "[]", "null", "5"] {
        let got = service_settings(text);
        assert_eq!((got.value, got.notes.len()), (None, 1));
    }
}

#[test]
fn each_part_can_break_alone() {
    for name in parts(&service_settings(TODAY).value.unwrap()).map(|(name, _)| name) {
        let (mut broken, mut gone) = (today(), today());
        broken[name] = if broken[name].is_object() { json!(5) } else { json!({ "a": 1 }) };
        gone.as_object_mut().unwrap().remove(name);
        let (broken, gone) = (read(&broken), read(&gone));
        assert_eq!(broken.notes, [Note { at: name.into(), why: Why::WrongType }]);
        let (broken, gone) = (broken.value.unwrap(), gone.value.unwrap());
        assert_eq!(parts(&broken), parts(&gone), "{name}");
        assert_eq!(broken.fans.damaged, ["fans", "headerFans", "fanProfiles"].contains(&name), "{name}");
    }
}

#[test]
fn secrets_are_left_out_wherever_they_turn_up() {
    let mut value = today();
    value["routerPassword"] = json!("hunter2");
    value["lamps"][0]["token"] = json!(TOKEN);
    value["lamps"][1]["name"] = json!(TOKEN);
    value["routerHost"] = json!("admin:hunter2@192.0.2.1");
    value["hunter2"] = json!(1);
    let got = read(&value);
    let shown = format!("{got:?}{}", got.notes.iter().map(Note::to_string).collect::<String>());
    assert!(!shown.contains(TOKEN) && !shown.contains("hunter2"), "{shown}");
    let mut notes: Vec<_> = got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect();
    notes.sort_by_key(|(at, _)| *at);
    let want = [
        ("", Why::Secret),
        ("", Why::UnknownSetting),
        ("lamps[0]", Why::Secret),
        ("lamps[1].name", Why::Secret),
        ("routerHost", Why::BadText),
    ];
    assert_eq!(notes, want);
    assert_eq!(got.value.unwrap().lamps.unwrap()[0].host.as_deref(), Some("192.0.2.11"), "the rest of the lamp is fine");
}

fn junk() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
        Just(json!([])),
        Just(json!({})),
        Just(json!([null, 7, "x", {"a": []}])),
    ]
}

proptest! {
    #[test]
    fn damage_anywhere_stays_in_its_own_part(place in prop::sample::select(all_places()), junk in junk()) {
        let part = place.split('/').nth(1).unwrap_or_default().to_owned();
        prop_assume!(!part.is_empty() && part != "schemaVersion");
        let mut value = today();
        *value.pointer_mut(&place).unwrap() = junk;
        let (good, got) = (read(&today()).value.unwrap(), read(&value));
        for ((name, want), (_, got)) in parts(&good).into_iter().zip(parts(got.value.as_ref().unwrap())) {
            if name != part {
                prop_assert_eq!(want, got, "{} was damaged, and {} changed", place, name);
            }
        }
    }

    #[test]
    fn a_curve_is_never_changed(place in prop::sample::select(all_places()), junk in junk()) {
        let curves = |s: &ServiceSettings| -> Vec<[FanPoint; 8]> {
            let fans = s.fans.groups.iter().flatten().map(|(_, f)| f).chain(s.fans.headers.iter().flatten().map(|(_, f)| f));
            let own = fans.flat_map(|f| f.curve.into_iter().chain(f.profiles.iter().map(|(_, c)| *c)));
            own.chain(s.fans.profiles.iter().flatten().map(|(_, c)| *c)).collect()
        };
        prop_assume!(!place.contains("/points/") && !place.contains("rofiles/"));
        let good = curves(&service_settings(TODAY).value.unwrap());
        let mut value = today();
        *value.pointer_mut(&place).unwrap() = junk;
        if let Some(got) = read(&value).value {
            prop_assert!(curves(&got).iter().all(|c| good.contains(c)));
        }
    }

    #[test]
    fn a_damaged_curve_is_left_out_and_marked(point in 0..8usize, field in prop::sample::select(vec!["temperature", "percent"]), junk in junk()) {
        // A number that still fits is a curve too, so this looks at values that can't be one.
        prop_assume!(!junk.as_f64().is_some_and(|n| (0.0..=120.0).contains(&n)) && !junk.as_str().is_some_and(|t| t.parse::<f64>().is_ok()));
        let mut value = today();
        value["headerFans"]["2"]["points"][point][field] = junk;
        let fans = read(&value).value.unwrap().fans;
        let fan = &fans.headers.unwrap()[1].1;
        prop_assert!(fan.curve.is_none() && fan.damaged && fans.damaged);
        prop_assert_eq!(fan.mode, Some(FanMode::Custom));
    }

    #[test]
    fn a_planted_secret_never_shows(places in prop::collection::vec((prop::sample::select(all_places()), any::<bool>()), 1..12)) {
        let mut value = today();
        for (place, inside) in places {
            // An id can look like anything, so a token there can't be told apart.
            if ["/id", "/device", "/"].iter().any(|end| place.ends_with(end)) || place.is_empty() {
                continue;
            }
            match value.pointer_mut(&place) {
                Some(Value::Object(map)) if inside => drop(map.insert("accessToken".into(), json!(TOKEN))),
                Some(node) => *node = json!(TOKEN),
                None => {}
            }
        }
        let shown = format!("{:?}", read(&value));
        prop_assert!(!shown.contains(TOKEN));
    }

    #[test]
    fn no_text_makes_it_panic(text in ".{0,200}", cut in 0..TODAY.len(), name in "[a-z\\[\\]{}\",:0-9]{0,40}") {
        let mixed = format!("{}{name}{}", &TODAY[..cut], &TODAY[cut..]);
        for text in [text.as_str(), &mixed, &TODAY[..cut]] {
            let _ = (service_settings(text), app_settings(text), widgets(text), led_presets(text));
            let _ = (cooks(text), lamps_left(text), fan_rpm(text));
        }
    }
}
