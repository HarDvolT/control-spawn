//! The JSON Schemas in `contracts/` and the Rust types must say the same thing.

use cs_model::{Appliance, Battery, CapabilityKind, LightSet, LightState, Network, Pointer, Switch, Zones};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_protocol::messages::SwitchOff;
use jsonschema::Validator;
use serde_json::{Value, json};

fn schema(text: &str) -> Value {
    serde_json::from_str(text).expect("the schema is JSON")
}

/// Runs each value through the schema and the Rust type. They have to agree, and `good` says what on.
fn agree(validator: &Validator, reads: impl Fn(&Value) -> bool, cases: &[(Value, bool)]) {
    for (value, good) in cases {
        assert_eq!((validator.is_valid(value), reads(value)), (*good, *good), "(schema, Rust) for {value}");
    }
}

#[test]
fn light() {
    let light = schema(include_str!("../../../contracts/light@1.schema.json"));
    let state = jsonschema::validator_for(&light).unwrap();
    let mut only_set = light.clone();
    only_set["$ref"] = json!("#/$defs/set");
    let set = jsonschema::validator_for(&only_set).unwrap();
    let cases = |both: bool| {
        vec![
            (json!({}), true),
            (json!({ "on": true, "brightness": 40 }), true),
            (json!({ "color": "#ff4D1A" }), true),
            (json!({ "kelvin": 4000 }), true),
            (json!({ "color": "#FF4D1A", "kelvin": 4000 }), both),
            (json!({ "brightness": 0 }), false),
            (json!({ "brightness": 101 }), false),
            (json!({ "brightness": 40.5 }), false),
            (json!({ "color": "#FF4D1AFF" }), false),
            (json!({ "kelvin": 999 }), false),
            (json!({ "on": 1 }), false),
            (json!({ "fan": 1 }), false),
            (json!([]), false),
        ]
    };
    agree(&state, |v| v.is_object() && serde_json::from_value::<LightState>(v.clone()).is_ok(), &cases(true));
    agree(&set, |v| v.is_object() && serde_json::from_value::<LightSet>(v.clone()).is_ok(), &cases(false));
}

#[test]
fn readings() {
    let battery = jsonschema::validator_for(&schema(include_str!("../../../contracts/battery@1.schema.json"))).unwrap();
    let cases = [
        (json!({}), true),
        (json!({ "percent": 0, "charging": true }), true),
        (json!({ "percent": 100 }), true),
        (json!({ "percent": 101 }), false),
        (json!({ "percent": -1 }), false),
        (json!({ "charging": "yes" }), false),
        (json!({ "volts": 4 }), false),
    ];
    agree(&battery, |v| serde_json::from_value::<Battery>(v.clone()).is_ok(), &cases);
    let pointer = jsonschema::validator_for(&schema(include_str!("../../../contracts/pointer@1.schema.json"))).unwrap();
    let cases = [
        (json!({}), true),
        (json!({ "dpi": 1600, "rateHz": 8000 }), true),
        (json!({ "dpi": 0 }), false),
        (json!({ "dpi": 100_001 }), false),
        (json!({ "rateHz": 0 }), false),
        (json!({ "rate": 1000 }), false),
    ];
    agree(&pointer, |v| serde_json::from_value::<Pointer>(v.clone()).is_ok(), &cases);
    let network = jsonschema::validator_for(&schema(include_str!("../../../contracts/network@1.schema.json"))).unwrap();
    let cases = [
        (json!({}), true),
        (json!({ "connected": true, "name": "5G NSA, n78", "score": 0, "bars": 5, "devices": 12 }), true),
        (json!({ "name": "" }), false),
        (json!({ "name": "a\nb" }), false),
        (json!({ "name": "é".repeat(40) }), true),
        (json!({ "name": "é".repeat(41) }), false),
        (json!({ "score": 101 }), false),
        (json!({ "bars": 6 }), false),
        (json!({ "password": "x" }), false),
    ];
    agree(&network, |v| serde_json::from_value::<Network>(v.clone()).is_ok(), &cases);
    let appliance = jsonschema::validator_for(&schema(include_str!("../../../contracts/appliance@1.schema.json"))).unwrap();
    let cases = [
        (json!({ "phase": "cooking", "setToCelsius": 200, "minutesLeft": 12, "turnFood": true }), true),
        (json!({ "phase": "unknown" }), true),
        (json!({}), false),
        (json!({ "phase": "start" }), false),
        (json!({ "phase": "idle", "setToCelsius": 401 }), false),
        (json!({ "phase": "idle", "minutesLeft": 2881 }), false),
    ];
    agree(&appliance, |v| serde_json::from_value::<Appliance>(v.clone()).is_ok(), &cases);
    let zones = jsonschema::validator_for(&schema(include_str!("../../../contracts/zones@1.schema.json"))).unwrap();
    let zone = |name: &str, lights: i32| json!({ "part": "board", "zones": [{ "name": name, "lights": lights }] });
    let cases = [
        (zone("Connector 1", 48), true),
        (zone("Connector 3", 0), true),
        (zone("Too many", 1025), false),
        (zone("Fewer than none", -1), false),
        (zone("", 1), false),
        (json!({ "part": "graphicsCard", "zones": [] }), false),
        (json!({ "part": "fan", "zones": [{ "name": "a", "lights": 1 }] }), false),
        (json!({ "zones": [{ "name": "a", "lights": 1 }] }), false),
        (json!({ "part": "memory", "zones": vec![json!({ "name": "a", "lights": 1 }); 65] }), false),
        (json!({ "part": "board", "zones": [{ "name": "a", "lights": 30, "most": 120, "tried": 1 }] }), true),
        (json!({ "part": "board", "zones": [{ "name": "a", "lights": 30, "tried": -1 }] }), false),
        (json!({ "part": "board", "zones": [{ "name": "a", "lights": 30, "tried": 4294967296_u64 }] }), false),
        (json!({ "part": "board", "zones": [{ "name": "a", "lights": 30, "tired": 1 }] }), false),
    ];
    agree(&zones, |v| serde_json::from_value::<Zones>(v.clone()).is_ok(), &cases);
}

#[test]
fn switch() {
    let switch = schema(include_str!("../../../contracts/switch@1.schema.json"));
    let state = jsonschema::validator_for(&switch).unwrap();
    let mut only_off = switch.clone();
    only_off["$ref"] = json!("#/$defs/off");
    let off = jsonschema::validator_for(&only_off).unwrap();
    let cases = [
        (json!({}), true),
        (json!({ "on": false, "watts": 0, "celsius": -50 }), true),
        (json!({ "on": true, "watts": 100_000, "celsius": 200 }), true),
        (json!({ "watts": 100_001 }), false),
        (json!({ "watts": -1 }), false),
        (json!({ "watts": 4.5 }), false),
        (json!({ "celsius": -51 }), false),
        (json!({ "celsius": 201 }), false),
        (json!({ "on": "off" }), false),
        (json!({ "set": true }), false),
    ];
    agree(&state, |v| serde_json::from_value::<Switch>(v.clone()).is_ok(), &cases);
    let cases = [
        (json!({ "device": "plug" }), true),
        (json!({}), false),
        (json!({ "on": true }), false),
        (json!({ "device": "plug", "on": true }), false),
        (json!({ "device": "plug", "on": false }), false),
    ];
    agree(&off, |v| serde_json::from_value::<SwitchOff>(v.clone()).is_ok(), &cases);
}

#[test]
fn manifest() {
    let schema = schema(include_str!("../../../contracts/plugin.schema.json"));
    let listed: Vec<_> =
        schema["properties"]["provides"]["properties"]["capabilities"]["items"]["enum"].as_array().unwrap().clone();
    assert_eq!(listed, CapabilityKind::ALL.iter().map(|c| json!(c.as_str())).collect::<Vec<_>>());

    let validator = jsonschema::validator_for(&schema).unwrap();
    let good = json!({
        "id": "com.example.mouse", "name": "Mouse", "version": "0.1.0", "publisher": "Example", "sdk": "^0.1", "platforms": ["windows-x64"],
        "provides": { "capabilities": ["pointer@1", "battery@1"] },
        "permissions": { "notifications": true, "secrets": ["bridge-key"],
            "hid": [{ "vendor": "046D", "product": "C54D", "page": "FF00", "protocol": "hidpp20" }] },
        "setup": [{ "name": "address", "label": "Address", "hint": "192.0.2.1", "kind": "text" },
            { "name": "bridge-key", "label": "Key", "kind": "secret", "optional": true }],
        "backend": { "run": "backend/mouse.exe" }
    });
    let change = |pointer: &str, value: Value| {
        let mut m = good.clone();
        *m.pointer_mut(pointer).unwrap() = value;
        (m, false)
    };
    let mut cases = vec![
        (good.clone(), true),
        change("/id", json!("mouse")),
        change("/id", json!("com.Example.mouse")),
        change("/name", json!("")),
        change("/platforms", json!([])),
        change("/provides/capabilities", json!([])),
        change("/provides/capabilities", json!(["fan.channel"])),
        change("/permissions", json!({ "fan.channel": true })),
        change("/permissions/secrets", json!(["Bridge Key"])),
        change("/permissions/hid/0/page", json!("0007")),
        change("/permissions/hid/0/vendor", json!("46D")),
        change("/permissions/hid/0/protocol", json!("raw")),
        change("/setup/0/name", json!("Address")),
        change("/setup/0/label", json!("")),
        change("/setup/0/hint", json!("x".repeat(201))),
        change("/setup/0/kind", json!("number")),
        change("/backend/run", json!("backend/mouse.cmd")),
    ];
    for field in schema["required"].as_array().unwrap() {
        let mut m = good.clone();
        m.as_object_mut().unwrap().remove(field.as_str().unwrap());
        cases.push((m, false));
    }
    let sdk = semver::Version::new(0, 1, 0);
    let reads = |v: &Value| Manifest::read(&v.to_string(), v["id"].as_str().unwrap_or_default(), &sdk, Trust::Community).is_ok();
    agree(&validator, reads, &cases);
}
