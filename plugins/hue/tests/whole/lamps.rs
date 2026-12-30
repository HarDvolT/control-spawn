use controlspawn_hue::{Answer, CantChange, Lamp, Light, Rgb};
use serde_json::{Value, json};

use super::*;

fn one(lamp: Value) -> Lamp {
    read(json!([lamp])).lamps.remove(0)
}

fn with(path: &str, value: Value) -> Lamp {
    let mut lamp = color_lamp(1);
    *lamp.pointer_mut(path).unwrap() = value;
    one(lamp)
}

/// The JSON that goes to the lamp.
fn sent(lamp: &Lamp, to: Light) -> Value {
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    bridge.set(lamp.change(to).unwrap()).unwrap();
    serde_json::from_slice(send(&mut bridge, &mut now).body()).unwrap()
}

const NONE: Light = Light { on: None, brightness: None, color: None, kelvin: None };

fn color(hex: &str) -> Light {
    Light { color: Rgb::from_hex(hex), ..NONE }
}

fn kelvin(k: u16) -> Light {
    Light { kelvin: Some(k), ..NONE }
}

#[test]
fn reads_a_lamp_that_shows_white() {
    let list = read(json!([color_lamp(1)]));
    assert!(list.complete);
    let lamp = &list.lamps[0];
    assert_eq!((lamp.id().to_string(), lamp.name()), (id(1), Some("Fake lamp 1")));
    assert_eq!(lamp.light(), Light { on: Some(true), brightness: Some(50), color: None, kelvin: Some(4000) });
    assert!(lamp.can_dim() && lamp.can_color());
    assert_eq!((lamp.whites(), lamp.reachable()), (Some((2000, 6535)), None));
}

#[test]
fn reads_a_lamp_that_shows_a_colour() {
    let mut lamp = color_lamp(1);
    lamp["color_temperature"]["mirek"] = Value::Null;
    lamp["color_temperature"]["mirek_valid"] = json!(false);
    lamp["color"]["xy"] = json!({ "x": 0.64, "y": 0.33 });
    let light = one(lamp.clone()).light();
    assert_eq!((light.color.unwrap().to_string().as_str(), light.kelvin), ("#FF0000", None));
    // Without the flag we don't know which of the two it shows.
    lamp["color_temperature"].as_object_mut().unwrap().remove("mirek_valid");
    assert_eq!((one(lamp.clone()).light().color, one(lamp.clone()).light().kelvin), (None, None));
    // A lamp without whites can only show a colour.
    lamp.as_object_mut().unwrap().remove("color_temperature");
    assert!(one(lamp).light().color.is_some());
}

#[test]
fn what_makes_no_sense_is_unknown() {
    for (path, bad) in [
        ("/on/on", json!("yes")),
        ("/on/on", json!(1)),
        ("/dimming/brightness", json!(-1)),
        ("/dimming/brightness", json!(100.01)),
        ("/dimming/brightness", json!(1e300)),
        ("/dimming/brightness", json!("50")),
        ("/color_temperature/mirek", json!(0)),
        ("/color_temperature/mirek", json!(-250)),
        ("/color_temperature/mirek", json!(250.5)),
        ("/color_temperature/mirek", json!(65786)), // 250 in 16 bits
        ("/color_temperature/mirek", json!([250])),
        ("/metadata/name", json!(["Fake"])),
        ("/metadata/name", json!("\u{202e}\u{0}")),
    ] {
        let (lamp, light) = (with(path, bad.clone()), with(path, bad.clone()).light());
        let known = [light.on.is_some(), light.brightness.is_some(), light.kelvin.is_some(), lamp.name().is_some()];
        let gone = ["/on", "/dimming", "/color_temperature", "/metadata"].map(|p| path.starts_with(p));
        assert_eq!(known, gone.map(|g| !g), "{path} {bad}");
    }
    // Off is "on: false". The dimmest a lamp goes is 1.
    assert_eq!(with("/dimming/brightness", json!(0.0)).light().brightness, Some(1));
    // A list where an object belongs isn't read as one.
    assert_eq!(with("/on", json!([true])).light().on, None);
}

#[test]
fn a_bad_entry_costs_only_itself() {
    let (mut upper, mut other) = (color_lamp(0xa), color_lamp(3));
    upper["id"] = json!(id(0xa).to_uppercase());
    other["type"] = json!("scene");
    let list = read(json!([null, 7, {}, [], upper, other, color_lamp(1), color_lamp(1), color_lamp(2)]));
    assert_eq!(list.lamps.iter().map(|l| l.id().to_string()).collect::<Vec<_>>(), [id(1), id(2)]);
    assert!(!list.complete);

    let remark = json!({ "errors": [{ "description": "made up" }], "data": [color_lamp(1)] }).to_string();
    let list = read_list(remark.as_bytes()).unwrap();
    assert!(list.lamps.len() == 1 && !list.complete);
}

#[test]
fn the_name_comes_from_the_device() {
    let device = |n: u32, name: Value| json!({ "id": id(n + 0x1000), "type": "device", "metadata": { "name": name } });
    let devices = |entries: Value| {
        let (mut bridge, mut now) = (bridge(), Duration::ZERO);
        bridge.ask_devices();
        let request = send(&mut bridge, &mut now);
        assert_eq!(request.path(), "/clip/v2/resource/device");
        match bridge.answer(now, request.ticket(), 200, &body(entries)) {
            Ok(Answer::Devices(found)) => found,
            other => panic!("{other:?}"),
        }
    };
    let mut other = device(4, json!("Fake room"));
    other["type"] = json!("room");
    let found = devices(json!([
        device(1, json!("Fake \u{202e}device 1")),
        device(1, json!("Fake twin")),
        device(2, json!("")),
        device(3, json!(7)),
        other,
        "nonsense",
    ]));
    let mut lamps: Vec<_> = (1..=6).map(color_lamp).collect();
    lamps[5]["owner"]["rid"] = json!("no id");
    let mut list = read(lamps.into());
    list.add_devices(&found);
    let names = |list: &LampList| list.lamps.iter().map(|l| l.name().unwrap().to_owned()).collect::<Vec<_>>();
    // A device without a usable name, or no device at all: the light's own name.
    let own: Vec<_> = (2..=6).map(|n| format!("Fake lamp {n}")).collect();
    assert_eq!(names(&list), [&["Fake device 1".to_owned()][..], &own].concat());
    // A later list without that device: its old name doesn't stay.
    list.add_devices(&devices(json!([])));
    assert_eq!(names(&list)[0], "Fake lamp 1");
}

#[test]
fn says_which_lamps_can_be_reached() {
    let connection = |n: u32, status: &str| {
        json!({ "id": id(n + 0x2000), "type": "zigbee_connectivity", "status": status,
            "owner": { "rid": id(n + 0x1000), "rtype": "device" } })
    };
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    bridge.ask_connections();
    let request = send(&mut bridge, &mut now);
    assert_eq!(request.path(), "/clip/v2/resource/zigbee_connectivity");
    let reply = body(json!([
        connection(1, "connected"),
        connection(2, "disconnected"),
        connection(3, "connectivity_issue"),
        connection(4, "a new word"),
        connection(5, "connected"),
        connection(5, "disconnected"),
        connection(6, "pending_discovery"),
        "nonsense",
    ]));
    let Ok(Answer::Connections(found)) = bridge.answer(now, request.ticket(), 200, &reply) else { panic!() };
    let mut list = read((1..=6).map(color_lamp).collect());
    list.add_connections(&found);
    let reachable: Vec<_> = list.lamps.iter().map(|l| l.reachable()).collect();
    assert_eq!(reachable, [Some(true), Some(false), Some(false), None, None, None]);
}

#[test]
fn one_message_holds_the_whole_change() {
    let lamp = one(color_lamp(1));
    let all = Light { on: Some(true), brightness: Some(40), kelvin: Some(2700), color: None };
    let want = json!({ "on": { "on": true }, "dimming": { "brightness": 40 }, "color_temperature": { "mirek": 370 } });
    assert_eq!(sent(&lamp, all), want);
    assert_eq!(sent(&lamp, Light { on: Some(false), ..NONE }), json!({ "on": { "on": false } }));
    assert_eq!(sent(&lamp, color("#FFFFFF")), json!({ "color": { "xy": { "x": 0.3127, "y": 0.329 } } }));
}

#[test]
fn a_colour_stays_in_what_the_lamp_can_make() {
    // Smaller than what a screen shows, so red and blue don't fit.
    let small =
        json!({ "red": {"x": 0.5, "y": 0.33}, "green": {"x": 0.33, "y": 0.45}, "blue": {"x": 0.25, "y": 0.25} });
    let xy = |lamp: &Lamp, hex| {
        let body = sent(lamp, color(hex));
        (body["color"]["xy"]["x"].as_f64().unwrap(), body["color"]["xy"]["y"].as_f64().unwrap())
    };
    let lamp = with("/color/gamut", small);
    assert_eq!(xy(&lamp, "#FF0000"), (0.5, 0.33));
    assert_eq!(xy(&lamp, "#0000FF"), (0.25, 0.25));
    assert_eq!(xy(&lamp, "#FFFFFF"), (0.3127, 0.329));
    // No triangle, or a senseless one: the colour goes out as it is.
    let flat = json!({ "red": {"x": 0.3, "y": 0.3}, "green": {"x": 0.3, "y": 0.3}, "blue": {"x": 0.3, "y": 0.3} });
    let wild = json!({ "red": {"x": 1e300, "y": 0.3}, "green": {"x": -5, "y": 0.3}, "blue": {"x": 0.3, "y": "NaN"} });
    for gamut in [Value::Null, json!([]), flat, wild] {
        assert_eq!(xy(&with("/color/gamut", gamut), "#FF0000"), (0.6401, 0.33));
    }
}

#[test]
fn a_white_stays_in_what_the_lamp_can_make() {
    let mirek = |lamp: &Lamp, k| sent(lamp, kelvin(k))["color_temperature"]["mirek"].as_u64().unwrap();
    let lamp = with("/color_temperature/mirek_schema", json!({ "mirek_minimum": 200, "mirek_maximum": 400 }));
    assert_eq!(lamp.whites(), Some((2500, 5000)));
    assert_eq!([1000, 2700, 4000, 12000].map(|k| mirek(&lamp, k)), [400, 370, 250, 200]);
    // A senseless range: the usual one.
    for (min, max) in [(500, 153), (0, 0), (1, 65535), (49, 500)] {
        let lamp = with("/color_temperature/mirek_schema", json!({ "mirek_minimum": min, "mirek_maximum": max }));
        assert_eq!([1000, 12000].map(|k| mirek(&lamp, k)), [500, 153], "{min} {max}");
    }
}

#[test]
fn no_message_for_what_a_lamp_cant_do() {
    let lamp = one(color_lamp(1));
    let both = Light { kelvin: Some(4000), ..color("#FF0000") };
    let bright = |b| Light { brightness: Some(b), ..NONE };
    for (to, why) in [
        (NONE, CantChange::Nothing),
        (both, CantChange::ColorAndWhite),
        (bright(0), CantChange::Brightness),
        (bright(101), CantChange::Brightness),
        (kelvin(999), CantChange::Kelvin),
        (kelvin(12001), CantChange::Kelvin),
        (color("#000000"), CantChange::Black),
    ] {
        assert_eq!(lamp.change(to), Err(why));
    }
    let bare = one(json!({ "id": id(1), "type": "light" }));
    for (to, why) in [
        (Light { on: Some(true), ..NONE }, CantChange::NoSwitch),
        (bright(50), CantChange::NoDimming),
        (color("#FF0000"), CantChange::NoColor),
        (kelvin(4000), CantChange::NoWhites),
        (both, CantChange::ColorAndWhite),
    ] {
        assert_eq!(bare.change(to), Err(why));
    }
    assert_eq!((bare.light(), bare.name(), bare.whites()), (NONE, None, None));
}
