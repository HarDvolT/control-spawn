//! A bridge, or something that pretends to be one, that sends whatever it likes.

use controlspawn_hue::{Light, Pairing, Rgb};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

/// Whatever was read has to be within what the app expects, and has to be usable.
fn check(list: &LampList) {
    assert!(list.lamps.len() <= 1024);
    for lamp in &list.lamps {
        let light = lamp.light();
        assert!(light.brightness.is_none_or(|b| (1..=100).contains(&b)));
        assert!(light.kelvin.is_none_or(|k| (1000..=12000).contains(&k)));
        assert!(!(light.color.is_some() && light.kelvin.is_some()));
        assert!(lamp.whites().is_none_or(|(warm, cold)| 1000 <= warm && warm <= cold && cold <= 12000));
        assert!(lamp.name().is_none_or(|n| !n.is_empty() && n.chars().count() <= 64 && !n.contains(char::is_control)));
        for to in [
            Light { on: Some(true), brightness: Some(1), kelvin: Some(1000), color: None },
            Light { color: Some(Rgb { r: 0, g: 0, b: 255 }), ..Light::default() },
        ] {
            let Ok(change) = lamp.change(to) else { continue };
            let (mut bridge, mut now) = (bridge(), Duration::ZERO);
            bridge.set(change).unwrap();
            let sent: Value = serde_json::from_slice(send(&mut bridge, &mut now).body()).unwrap();
            if let Some(xy) = sent.pointer("/color/xy") {
                assert!([&xy["x"], &xy["y"]].iter().all(|v| (0.0..=1.0).contains(&v.as_f64().unwrap())));
            }
        }
    }
}

#[test]
fn too_big_is_not_even_read() {
    let mut big = body(json!([color_lamp(1)]));
    big.resize(2 * 1024 * 1024, b' ');
    assert_eq!(read_list(&big).unwrap().lamps.len(), 1);
    big.push(b' ');
    assert_eq!(read_list(&big), Err(Error::TooBig));
}

#[test]
fn a_huge_list_is_cut_off_and_says_so() {
    let list = read((1..=1100).map(color_lamp).collect());
    assert!(list.lamps.len() == 1024 && !list.complete);
    for item in ["0", "{}", "[]", r#"{"a":0}"#] {
        let many = vec![item; 200_000].join(",");
        let list = read_list(format!(r#"{{"errors":[],"data":[{many}]}}"#).as_bytes()).unwrap();
        assert!(list.lamps.is_empty() && !list.complete);
    }
}

#[test]
fn deep_nesting_is_harmless() {
    for (open, close) in [("[", "]"), (r#"{"a":"#, "}")] {
        let deep = format!("{}0{}", open.repeat(150_000), close.repeat(150_000));
        let mut lamp = color_lamp(1).to_string();
        lamp = lamp.replacen(r#"{"on":true}"#, &deep, 1);
        let list = read_list(format!(r#"{{"errors":[],"data":[{lamp}],"more":{deep}}}"#).as_bytes()).unwrap();
        assert_eq!((list.lamps.len(), list.lamps[0].light().on), (1, None));
        assert_eq!(read_list(deep.as_bytes()), Err(Error::Unreadable));
        assert!(Pairing::new().answer(ms(0), 200, format!("[{deep}]").into_bytes()).is_err());
        // Never closed.
        assert_eq!(read_list(open.repeat(300_000).as_bytes()), Err(Error::Unreadable));
    }
}

#[test]
fn numbers_no_computer_can_hold_are_unknown() {
    for number in ["1e999", "-1e999", "99999999999999999999999999999", "NaN", "Infinity", "1e-999", "-0.0"] {
        let lamp = color_lamp(1).to_string();
        for old in ["49.8", "250", "153", "0.38", "0.6915"] {
            assert!(lamp.contains(old));
            if let Ok(list) = read_list(format!(r#"{{"data":[{}]}}"#, lamp.replace(old, number)).as_bytes()) {
                check(&list);
            }
        }
    }
}

#[test]
fn not_an_answer_at_all() {
    for bad in ["", "null", "[]", "7", "<html>", "{}", r#"{"data":{}}"#, r#"{"data":[}"#, r#"{"data":[],"data":[]}"#] {
        assert_eq!(read_list(bad.as_bytes()), Err(Error::Unreadable), "{bad}");
    }
    assert_eq!(read_list(b"\xff\xfe{}"), Err(Error::Unreadable));
}

fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (0.0..1.0f64).prop_map(Value::from),
        any::<String>().prop_map(Value::from),
        (0..5u32).prop_map(|n| Value::from(id(n))),
    ];
    leaf.prop_recursive(3, 20, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            prop::collection::hash_map("on|xy|x|y|brightness|mirek|rid|name", inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

const PLACES: [&str; 25] = [
    "/id",
    "/type",
    "/owner",
    "/owner/rid",
    "/owner/rtype",
    "/metadata",
    "/metadata/name",
    "/on",
    "/on/on",
    "/dimming",
    "/dimming/brightness",
    "/color_temperature",
    "/color_temperature/mirek",
    "/color_temperature/mirek_valid",
    "/color_temperature/mirek_schema",
    "/color_temperature/mirek_schema/mirek_minimum",
    "/color_temperature/mirek_schema/mirek_maximum",
    "/color",
    "/color/xy",
    "/color/xy/x",
    "/color/xy/y",
    "/color/gamut",
    "/color/gamut/red",
    "/color/gamut/green/y",
    "/color/gamut/blue/x",
];

proptest! {
    #[test]
    fn any_value_in_any_place(changes in prop::collection::vec((0..PLACES.len(), any_json()), 1..5)) {
        let mut lamp = color_lamp(1);
        for (place, value) in changes {
            if let Some(old) = lamp.pointer_mut(PLACES[place]) {
                *old = value;
            }
        }
        // The healthy lamp beside it is always read.
        let list = read(json!([lamp, color_lamp(9)]));
        prop_assert!(list.lamps.iter().any(|l| l.name() == Some("Fake lamp 9")));
        check(&list);
    }

    #[test]
    fn a_damaged_answer(cut in 0..3000usize, places in prop::collection::vec((0..3000usize, any::<u8>()), 0..8)) {
        let mut reply = body(json!([color_lamp(1), color_lamp(2)]));
        for (i, byte) in places {
            let i = i % reply.len();
            reply[i] = byte;
        }
        reply.truncate(cut);
        if let Ok(list) = read_list(&reply) {
            check(&list);
        }
    }

    #[test]
    fn any_bytes_and_any_status(reply in prop::collection::vec(any::<u8>(), 0..300), status: u16) {
        let _ = Pairing::new().answer(ms(0), status, reply.clone());
        for ask in [Bridge::ask_lamps, Bridge::ask_devices, Bridge::ask_connections] {
            let (mut bridge, mut now) = (bridge(), Duration::ZERO);
            ask(&mut bridge);
            let ticket = send(&mut bridge, &mut now).ticket();
            let _ = bridge.answer(now, ticket, status, &reply);
        }
    }
}
