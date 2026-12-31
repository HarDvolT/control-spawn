//! Every answer here is made up from the field lists in WLED's public documentation. None was recorded from a device.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::BTreeSet;
use std::time::Duration;

use proptest::prelude::*;
use serde_json::{Value, json};
use wled::*;

fn bytes(value: &Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

/// Three segments: 0 has colour and white, 1 only colour, 4 only white. 2 and 3 were deleted.
fn sample() -> Value {
    json!({
        "state": {
            "on": true, "bri": 128, "transition": 7, "ps": -1, "pl": -1, "mainseg": 0,
            "nl": { "on": false, "dur": 60, "mode": 1, "tbri": 0, "rem": -1 },
            "udpn": { "send": false, "recv": true },
            "seg": [
                { "id": 0, "start": 0, "stop": 10, "on": true, "bri": 255, "fx": 0, "sel": false,
                  "col": [[255, 160, 0, 40], [0, 0, 0, 0], [0, 0, 0, 0]] },
                { "id": 1, "start": 10, "stop": 20, "on": false, "bri": 100, "fx": 3, "sel": true,
                  "col": [[1, 2, 3], [0, 0, 0], [0, 0, 0]] },
                { "id": 2, "start": 0, "stop": 0 },
                { "id": 4, "start": 20, "stop": 30, "on": true, "bri": 0, "fx": 1, "sel": true, "col": [[0, 0, 0, 9]] }
            ]
        },
        "info": {
            "ver": "0.0.0-test", "name": "Made-up shelf", "live": false, "fxcount": 5,
            "leds": { "count": 30, "rgbw": false, "maxseg": 32, "seglc": [3, 1, 0, 0, 2] },
            "brand": "WLED", "product": "FOSS",
            "mac": "SECRET-mac", "ip": "SECRET-ip", "wifi": { "bssid": "SECRET-bssid", "channel": 1 }
        }
    })
}

fn effects() -> Effects {
    // 5 is past fxcount.
    read_effects().read(br#"["Solid","Blink","RSVD","Wipe","-","Beyond"]"#).unwrap()
}

fn light_from(value: &Value) -> Light {
    read_light().read(&bytes(value)).unwrap().with_effects(effects())
}

fn light() -> Light {
    light_from(&sample())
}

fn sent(light: &Light, target: Target, change: Change) -> Value {
    serde_json::from_slice(light.set(target, &change).unwrap().body()).unwrap()
}

#[test]
fn reads_only_from_the_documented_places() {
    for (method, path, body) in [
        (read_light().method(), read_light().path(), read_light().body().len()),
        (read_state().method(), read_state().path(), read_state().body().len()),
        (read_effects().method(), read_effects().path(), read_effects().body().len()),
    ] {
        assert_eq!((method, body), (Method::Get, 0));
        assert!(["/json/si", "/json/state", "/json/eff"].contains(&path));
    }
}

#[test]
fn reads_a_light() {
    let light = light();
    let (info, state) = (light.info(), light.state());
    assert_eq!((info.name(), info.version()), (Some("Made-up shelf"), Some("0.0.0-test")));
    assert_eq!((info.led_count(), info.is_live()), (Some(30), Some(false)));
    assert_eq!((info.has_colour(0), info.has_white(0)), (Some(true), Some(true)));
    assert_eq!((info.has_colour(1), info.has_white(1)), (Some(true), Some(false)));
    assert_eq!((info.has_colour(4), info.has_white(4)), (Some(false), Some(true)));
    assert_eq!((state.on(), state.brightness().unwrap().percent()), (Some(true), 50));
    assert_eq!(state.segments().iter().map(Segment::id).collect::<Vec<_>>(), [0, 1, 4]);
    assert!(state.all_segments_known());

    let second = state.segment(1).unwrap();
    assert_eq!((second.on(), second.brightness(), second.effect()), (Some(false), Brightness::new(100), Some(3)));
    assert_eq!(second.colour().unwrap().hex(), "#010203");
    assert_eq!(state.segment(0).unwrap().colour(), Some(Colour::rgbw(255, 160, 0, 40)));
    assert_eq!(state.segment(4).unwrap().brightness(), None);
    // The first selected one, though 0 is the main one.
    assert_eq!(state.shown().unwrap().id(), 1);
}

#[test]
fn the_main_segment_stands_in_when_none_is_selected() {
    let mut value = sample();
    for i in [1, 3] {
        value["state"]["seg"][i]["sel"] = json!(false);
    }
    assert_eq!(light_from(&value).state().shown().unwrap().id(), 0);
    value["state"].as_object_mut().unwrap().remove("mainseg");
    assert_eq!(light_from(&value).state().shown(), None);
}

#[test]
fn reserved_effects_are_not_offered_and_numbers_stay() {
    let offered = |effects: &Effects| effects.iter().map(|e| (e.id(), e.name().to_owned())).collect::<Vec<_>>();
    let light = light();
    let list = offered(light.effects().unwrap());
    assert_eq!(list, [(0, "Solid".into()), (1, "Blink".into()), (3, "Wipe".into())]);
    // Something unreadable in the middle must not shift the rest.
    let odd = read_effects().read(br#"["Solid", 7, null, "\u0000", "Wipe"]"#).unwrap();
    assert_eq!(offered(&odd), [(0, "Solid".into()), (4, "Wipe".into())]);
}

#[test]
fn addresses_and_wifi_details_are_not_kept() {
    let light = light();
    assert!(!format!("{light:?}").contains("SECRET"));
    let mut value = sample();
    value["info"].as_object_mut().unwrap().remove("ver");
    let error = read_light().read(&bytes(&value)).unwrap_err();
    assert_eq!(error, ReplyError::NotWled);
    assert!(!format!("{error:?} {error}").contains("SECRET"));
}

#[test]
fn senseless_values_are_unknown() {
    let mut value = sample();
    value["state"]["on"] = json!("yes");
    value["state"]["bri"] = json!(0);
    value["state"]["seg"][0] = json!({ "id": 0, "on": 1, "bri": 1e30, "fx": -1, "col": [[1, 2, 256]] });
    value["state"]["seg"][1] = json!({ "id": 1, "col": "red", "fx": 1.5 });
    value["info"]["leds"] = json!({ "count": u64::MAX, "seglc": "x" });
    value["info"]["name"] = json!(["x"]);
    let light = light_from(&value);
    let (info, state) = (light.info(), light.state());
    assert_eq!((state.on(), state.brightness(), state.shown()), (None, None, None));
    for id in [0, 1] {
        let segment = state.segment(id).unwrap();
        assert_eq!((segment.on(), segment.brightness(), segment.colour(), segment.effect()), (None, None, None, None));
    }
    assert_eq!((info.name(), info.led_count(), info.has_colour(0), info.has_white(0)), (None, None, None, None));
    value["info"]["leds"]["count"] = json!(0);
    assert_eq!(light_from(&value).info().led_count(), None);
}

#[test]
fn names_are_cleaned_and_kept_short() {
    let name = |text: String| {
        let mut value = sample();
        value["info"]["name"] = json!(text);
        light_from(&value).info().name().map(str::to_owned)
    };
    assert_eq!(name("Sh\u{202E}el\nf\u{0}\u{200B}\u{2066} ä".into()).unwrap(), "Shelf ä");
    assert_eq!(name("\u{202E}\u{1b}  ".into()), None);
    assert_eq!(name("ä".repeat(5000)).unwrap().chars().count(), 64);
    // A name cut off in the middle of a letter, as raw bytes.
    let mut broken = bytes(&sample());
    let place = broken.windows(7).position(|w| w == b"Made-up").unwrap() + 6;
    broken[place] = 0xC3;
    assert_eq!(read_light().read(&broken).unwrap().info().name(), Some("Made-u\u{FFFD} shelf"));
}

#[test]
fn answers_that_are_not_wled_are_errors() {
    use ReplyError::*;
    let deep = "[".repeat(50_000);
    for (reply, why) in [
        ("", NotJson),
        ("<html></html>", NotJson),
        (r#"{"state":{"on":tr"#, NotJson),
        (r#"{"state":{"on":true,"bri":1e999}}"#, NotJson),
        (deep.as_str(), NotJson),
        ("null", NotWled),
        ("[]", NotWled),
        ("{}", NotWled),
        (r#"{"state":{"on":true},"info":{"ver":"1","leds":{}}}"#, NotWled),
        (r#"{"state":{"on":true,"bri":1},"info":{}}"#, NotWled),
        (r#"{"error":3}"#, Busy),
        (r#"{"error":9}"#, MessageTooLong),
        (r#"{"error":4}"#, Other(4)),
        (r#"{"error":"x"}"#, NotWled),
    ] {
        assert_eq!(read_light().read(reply.as_bytes()).unwrap_err(), why, "{:.40}", reply);
    }
    for reply in ["{}", "[]", "[1,2]", r#"["RSVD","-"]"#] {
        assert_eq!(read_effects().read(reply.as_bytes()).unwrap_err(), NotWled);
    }
    assert_eq!(read_state().read(br#"{"on":true}"#).unwrap_err(), NotWled);
    let mut long = b"[]".to_vec();
    long.resize(MAX_REPLY, b' ');
    assert_eq!(read_effects().read(&long).unwrap_err(), NotWled);
    long.push(b' ');
    assert_eq!(read_effects().read(&long).unwrap_err(), TooLong);
}

#[test]
fn reads_the_answer_to_a_change() {
    let request = light().set(Target::WholeLight, &Change::new().on(true)).unwrap();
    assert_eq!(request.read(br#"{"success":true}"#), Ok(Done));
    assert_eq!(request.read(br#"{"success":false}"#), Err(ReplyError::NotAccepted));
    assert_eq!(request.read(br#"{"error":3}"#), Err(ReplyError::Busy));
    assert_eq!(request.read(b"{}"), Err(ReplyError::NotWled));
}

#[test]
fn sends_only_what_changes() {
    let (light, whole, red) = (light(), Target::WholeLight, Colour::rgb(255, 0, 0));
    assert_eq!(sent(&light, whole, Change::new().on(false)), json!({ "on": false }));
    assert_eq!(sent(&light, whole, Change::new().brightness(Brightness::new(1).unwrap())), json!({ "bri": 1 }));
    assert_eq!(
        sent(&light, whole, Change::new().effect(3)),
        json!({ "seg": [{ "id": 0, "fx": 3 }, { "id": 1, "fx": 3 }, { "id": 4, "fx": 3 }] })
    );
    // White off by name where there is one. Nothing for segment 4, which has no colours.
    assert_eq!(
        sent(&light, whole, Change::new().colour(red)),
        json!({ "seg": [{ "id": 0, "col": [[255, 0, 0, 0]] }, { "id": 1, "col": [[255, 0, 0]] }] })
    );
    assert_eq!(
        sent(&light, Target::Segment(1), Change::new().on(true).effect(0).colour(red)),
        json!({ "seg": [{ "id": 1, "on": true, "fx": 0, "col": [[255, 0, 0]] }] })
    );
    assert_eq!(
        sent(&light, Target::Segment(4), Change::new().colour(Colour::rgbw(0, 0, 0, 200))),
        json!({ "seg": [{ "id": 4, "col": [[0, 0, 0, 200]] }] })
    );
}

#[test]
fn refuses_what_this_light_does_not_have() {
    use ChangeError::*;
    let (light, whole) = (light(), Target::WholeLight);
    let why = |target, change: Change| light.set(target, &change).unwrap_err();
    assert_eq!(why(whole, Change::new()), Nothing);
    for id in [2, 4, 5, 255] {
        assert_eq!(why(whole, Change::new().effect(id)), NoEffect(id));
    }
    for id in [2, 3, 5, 255] {
        assert_eq!(why(Target::Segment(id), Change::new().on(true)), NoSegment(id));
    }
    assert_eq!(why(Target::Segment(4), Change::new().on(true).colour(Colour::rgb(1, 2, 3))), ColourNotPossible);
    assert_eq!(why(Target::Segment(1), Change::new().colour(Colour::rgbw(1, 2, 3, 4))), ColourNotPossible);

    let unread = read_light().read(&bytes(&sample())).unwrap();
    assert_eq!(unread.set(whole, &Change::new().effect(0)).unwrap_err(), EffectsUnknown);
}

#[test]
fn an_unclear_segment_list_is_not_the_whole_light() {
    let colour = Change::new().colour(Colour::rgb(1, 2, 3));
    let too_many: Vec<_> = (0..65).map(|id| json!({ "id": id })).collect();
    for (segments, ids) in [
        (json!([{ "id": 0 }, { "id": 0 }, { "id": 1 }]), vec![1]),
        (json!([{ "id": 0 }, { "id": 64 }]), vec![0]),
        (json!([{ "id": 0 }, {}]), vec![0]),
        (json!([{ "id": 0 }, 5]), vec![0]),
        (json!([]), vec![]),
        (json!("x"), vec![]),
        (json!(too_many), (0..64).collect()),
    ] {
        let mut value = sample();
        value["state"]["seg"] = segments;
        let light = light_from(&value);
        assert_eq!(light.state().segments().iter().map(Segment::id).collect::<Vec<_>>(), ids);
        assert!(!light.state().all_segments_known());
        assert_eq!(light.set(Target::WholeLight, &colour).unwrap_err(), ChangeError::SegmentsUnknown);
        // The main switch needs no segments.
        assert!(light.set(Target::WholeLight, &Change::new().on(false)).is_ok());
    }
}

#[test]
fn segments_without_numbers_are_counted() {
    let mut value = sample();
    value["state"]["seg"] = json!([{ "fx": 0 }, { "start": 5, "stop": 5 }, { "fx": 1 }]);
    let light = light_from(&value);
    assert_eq!(light.state().segments().iter().map(Segment::id).collect::<Vec<_>>(), [0, 2]);
    assert!(light.state().all_segments_known());
}

#[test]
fn older_firmware_tells_about_white_only_once() {
    let mut value = sample();
    value["info"]["leds"] = json!({ "count": 30, "rgbw": true });
    let colour = Change::new().colour(Colour::rgbw(1, 2, 3, 4));
    assert_eq!(sent(&light_from(&value), Target::Segment(1), colour)["seg"][0]["col"], json!([[1, 2, 3, 4]]));
    // Unknown: a plain colour goes with three numbers, white is refused.
    value["info"]["leds"] = json!({ "count": 30 });
    let plain = Change::new().colour(Colour::rgb(1, 2, 3));
    assert_eq!(sent(&light_from(&value), Target::Segment(1), plain)["seg"][0]["col"], json!([[1, 2, 3]]));
    assert!(light_from(&value).set(Target::Segment(1), &colour).is_err());
}

#[test]
fn a_newer_state_replaces_the_old_one() {
    let mut light = light();
    light.update(read_state().read(br#"{"on":false,"bri":9,"seg":[{"id":7}]}"#).unwrap());
    assert_eq!(light.state().on(), Some(false));
    assert!(light.set(Target::Segment(7), &Change::new().on(true)).is_ok());
    assert!(light.set(Target::Segment(0), &Change::new().on(true)).is_err());
}

#[test]
fn every_percent_survives_the_trip() {
    for percent in 1..=100 {
        assert_eq!(Brightness::from_percent(percent).unwrap().percent(), percent);
    }
    for value in 1..=255 {
        assert!((1..=100).contains(&Brightness::new(value).unwrap().percent()));
    }
    assert_eq!(Brightness::from_percent(100).unwrap().get(), 255);
    assert_eq!((Brightness::new(0), Brightness::from_percent(0), Brightness::from_percent(101)), (None, None, None));
}

#[test]
fn colours_from_the_app() {
    assert_eq!(Colour::from_hex("#0aFF10"), Some(Colour::rgb(10, 255, 16)));
    for bad in ["", "#", "0aFF10", "#0aFF1", "#0aFF100", "#+aFF10", "#ä0000"] {
        assert_eq!(Colour::from_hex(bad), None);
    }
}

/// Written from the docs' field list, not from the code: the only names a message may hold, and their values.
fn check(body: &[u8]) {
    let colour = |c: &Value| {
        let parts = c.as_array().unwrap();
        assert!(matches!(parts.len(), 3 | 4) && parts.iter().all(|p| p.as_u64().unwrap() <= 255));
    };
    let body: Value = serde_json::from_slice(body).unwrap();
    assert!(!body.as_object().unwrap().is_empty());
    for (key, value) in body.as_object().unwrap() {
        match key.as_str() {
            "on" => assert!(value.is_boolean()),
            "bri" => assert!((1..=255).contains(&value.as_u64().unwrap())),
            "seg" => {
                let (list, mut ids) = (value.as_array().unwrap(), BTreeSet::new());
                assert!(!list.is_empty() && list.len() <= 64);
                for segment in list {
                    let segment = segment.as_object().unwrap();
                    assert!(ids.insert(segment["id"].as_u64().unwrap()) && segment.len() > 1);
                    for (key, value) in segment {
                        match key.as_str() {
                            "id" => assert!(value.as_u64().unwrap() < 64),
                            "on" => assert!(value.is_boolean()),
                            "bri" => assert!((1..=255).contains(&value.as_u64().unwrap())),
                            "fx" => assert!(value.as_u64().unwrap() <= 255),
                            "col" => {
                                assert_eq!(value.as_array().unwrap().len(), 1);
                                colour(&value[0]);
                            }
                            other => panic!("a segment may not have {other}"),
                        }
                    }
                }
            }
            other => panic!("a message may not have {other}"),
        }
    }
}

#[test]
fn no_message_holds_anything_but_the_four_settings() {
    let mut big = sample();
    big["state"]["seg"] = (0..64).map(|id| json!({ "id": id })).collect();
    big["info"]["leds"]["seglc"] = json!(vec![3; 64]);
    let mut built = 0;
    for light in [light(), light_from(&big)] {
        let targets = [Target::WholeLight].into_iter().chain((0..=255).map(Target::Segment));
        for target in targets {
            for on in [None, Some(false), Some(true)] {
                for bri in [None, Some(1), Some(255)] {
                    for effect in [None, Some(0), Some(2), Some(3), Some(255)] {
                        for white in [None, Some(0), Some(255)] {
                            let mut change = Change::new();
                            change = on.map_or(change, |on| change.on(on));
                            change = bri.map_or(change, |b| change.brightness(Brightness::new(b).unwrap()));
                            change = effect.map_or(change, |e| change.effect(e));
                            change = white.map_or(change, |w| change.colour(Colour::rgbw(255, 0, 255, w)));
                            let Ok(request) = light.set(target, &change) else { continue };
                            assert_eq!((request.method(), request.path()), (Method::Post, "/json/state"));
                            assert!(request.body().len() < 4096);
                            check(request.body());
                            built += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(built > 5000, "only {built}");
}

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[test]
fn one_request_at_a_time_with_a_pause() {
    let mut pace = Pace::new();
    assert_eq!(pace.due(ms(5)), Some(ms(5)));
    pace.sent();
    assert_eq!(pace.due(ms(60_000)), None);
    pace.finished(ms(1000));
    assert_eq!(pace.due(ms(1000)), Some(ms(1000) + PAUSE));
    assert_eq!(pace.due(ms(9000)), Some(ms(9000)));
    pace.sent();
    pace.busy(ms(9000));
    assert_eq!(pace.due(ms(9000)), Some(ms(9000) + BUSY_PAUSE));
    pace.finished(Duration::MAX);
    assert_eq!(pace.due(ms(0)), Some(Duration::MAX));
}

#[test]
fn the_latest_change_wins() {
    let (light, mut changes) = (light(), Changes::new());
    let next =
        |changes: &mut Changes| -> Value { serde_json::from_slice(changes.take(&light).unwrap().unwrap().body()).unwrap() };
    let bri = |b| Change::new().brightness(Brightness::new(b).unwrap());
    for b in 1..=200 {
        changes.push(Target::WholeLight, bri(b));
    }
    changes.push(Target::WholeLight, Change::new().on(true));
    assert_eq!(next(&mut changes), json!({ "on": true, "bri": 200 }));
    assert!(changes.is_empty() && changes.take(&light).is_none());

    // Busy: tried again, but the newer brightness stays.
    changes.push(Target::WholeLight, bri(10));
    assert!(changes.put_back());
    assert_eq!(next(&mut changes), json!({ "on": true, "bri": 10 }));
    changes.done();
    assert!(!changes.put_back());

    // A colour for the whole light beats an older one for a segment, also one that is on its way. Its brightness stays.
    let segment = Target::Segment(1);
    changes.push(segment, bri(7).effect(1));
    assert_eq!(next(&mut changes), json!({ "seg": [{ "id": 1, "bri": 7, "fx": 1 }] }));
    changes.push(Target::WholeLight, Change::new().effect(0));
    assert!(changes.put_back());
    assert_eq!(next(&mut changes)["seg"].as_array().unwrap().len(), 3);
    changes.done();
    assert_eq!(next(&mut changes), json!({ "seg": [{ "id": 1, "bri": 7 }] }));
    changes.done();

    // A newer one for the segment goes after the whole light's.
    changes.push(Target::WholeLight, Change::new().effect(0));
    changes.push(segment, Change::new().effect(3));
    assert_eq!(next(&mut changes)["seg"].as_array().unwrap().len(), 3);
    assert_eq!(next(&mut changes), json!({ "seg": [{ "id": 1, "fx": 3 }] }));
}

#[test]
fn a_change_is_not_repeated_for_ever() {
    let (light, mut changes) = (light(), Changes::new());
    changes.push(Target::WholeLight, Change::new().on(true));
    for _ in 0..MAX_REPEATS {
        assert!(changes.take(&light).unwrap().is_ok());
        assert!(changes.put_back());
    }
    assert!(changes.take(&light).unwrap().is_ok());
    assert!(!changes.put_back());
    assert!(changes.is_empty());
    // An impossible one is gone at once.
    changes.push(Target::Segment(9), Change::new().on(true));
    assert_eq!(changes.take(&light).unwrap().unwrap_err(), ChangeError::NoSegment(9));
    assert!(changes.is_empty() && !changes.put_back());
}

/// JSON that is often almost right: real names with anything behind them.
fn anything() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (0..300u64).prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        any::<String>().prop_map(Value::from),
    ];
    let names = "state|info|on|bri|seg|id|start|stop|col|fx|sel|mainseg|ver|name|leds|count|seglc|rgbw|fxcount|error|success";
    leaf.prop_recursive(6, 200, 12, move |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..12).prop_map(Value::from),
            prop::collection::btree_map(names, inner, 0..12).prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn read_everything(reply: &[u8]) {
    let _ = read_state().read(reply);
    if let Ok(effects) = read_effects().read(reply) {
        assert!(effects.iter().count() <= 256 && effects.iter().all(|e| e.name().chars().count() <= 64));
    }
    let Ok(light) = read_light().read(reply) else { return };
    let light = light.with_effects(effects());
    assert!(light.state().segments().len() <= 64);
    assert!(light.info().name().is_none_or(|n| n.chars().count() <= 64 && !n.chars().any(char::is_control)));
    light.state().shown();
    let change = Change::new().on(true).effect(0).colour(Colour::rgb(1, 2, 3));
    for target in [Target::WholeLight, Target::Segment(0)] {
        if let Ok(request) = light.set(target, &change) {
            check(request.body());
        }
    }
}

proptest! {
    #[test]
    fn any_bytes_are_survived(reply in prop::collection::vec(any::<u8>(), 0..2000)) {
        read_everything(&reply);
    }

    #[test]
    fn any_json_is_survived(value in anything(), state in anything(), info in anything()) {
        read_everything(&bytes(&value));
        read_everything(&bytes(&json!({ "state": { "on": true, "bri": value, "seg": state }, "info": { "ver": info, "leds": value } })));
    }

    #[test]
    fn any_damage_is_survived(places in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6)) {
        let mut reply = bytes(&sample());
        for (place, byte) in places {
            let i = place.index(reply.len());
            reply[i] = byte;
        }
        read_everything(&reply);
    }
}
