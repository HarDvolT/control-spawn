//! Every answer here is made up, after the docs. No real device was asked.

use controlspawn_shelly::*;
use proptest::prelude::*;
use serde_json::{Value, json};

const ID: &str = "shellyplug-000000000000";

fn frame(result: Value) -> Vec<u8> {
    json!({ "id": 1, "src": ID, "result": result }).to_string().into_bytes()
}

fn error(code: i64) -> Vec<u8> {
    json!({ "id": 1, "src": ID, "error": { "code": code, "message": "made up" } }).to_string().into_bytes()
}

fn device() -> Device {
    let info = json!({ "id": ID, "gen": 2, "model": "MADE-UP", "ver": "0.0.0", "auth_en": false });
    read_device_info().read(200, &frame(info)).unwrap()
}

fn status(parts: Value) -> Status {
    let device = device();
    device.read_status().read(200, &frame(parts)).unwrap()
}

fn both() -> (SwitchId, LightId) {
    let status = status(json!({ "switch:0": {}, "light:0": {} }));
    (status.switches()[0].id(), status.lights()[0].id())
}

fn sent(once: Once) -> Value {
    serde_json::from_slice(&once.send().0.into_body()).unwrap()
}

#[test]
fn reading_asks_and_never_sets() {
    let device = device();
    let info: Value = serde_json::from_slice(read_device_info().body()).unwrap();
    assert_eq!(info, json!({ "id": 1, "src": "controlspawn", "method": "Shelly.GetDeviceInfo" }));
    let status: Value = serde_json::from_slice(device.read_status().body()).unwrap();
    assert_eq!(status, json!({ "id": 1, "src": "controlspawn", "method": "Shelly.GetStatus" }));
}

#[test]
fn off_says_off_and_nothing_else() {
    let (switch, light) = both();
    for (output, method) in [(Output::from(switch), "Switch.Set"), (Output::from(light), "Light.Set")] {
        let off = device().turn_off(output);
        let body: Value = serde_json::from_slice(off.body()).unwrap();
        // The whole params object: no `toggle_after`, which would switch it on again.
        assert_eq!(body["method"], method);
        assert_eq!(body["params"], json!({ "id": 0, "on": false }));
        // It may be sent again.
        assert_eq!(off.clone().body(), off.body());
    }
}

#[test]
fn what_can_switch_on_is_sent_once() {
    let (device, (switch, light)) = (device(), both());
    let level = Brightness::new(40).unwrap();
    for (once, method, params) in [
        (device.turn_on(switch), "Switch.Set", json!({ "id": 0, "on": true })),
        (device.turn_on(light), "Light.Set", json!({ "id": 0, "on": true })),
        (device.set_brightness(light, level), "Light.Set", json!({ "id": 0, "brightness": 40 })),
        (device.turn_on_at(light, level), "Light.Set", json!({ "id": 0, "on": true, "brightness": 40 })),
    ] {
        let body = sent(once);
        assert_eq!(body["method"], method);
        assert_eq!(body["params"], params);
    }
}

#[test]
fn a_failed_on_leaves_only_an_error() {
    let (device, (switch, _)) = (device(), both());
    for (status, reply, expected) in [
        (401, vec![], ReplyError::PasswordNeeded),
        (429, vec![], ReplyError::TooManyRequests),
        (500, vec![], ReplyError::Status(500)),
        (500, error(-109), ReplyError::FailedPrecondition),
        (200, error(-105), ReplyError::NotFound),
        (200, b"{".to_vec(), ReplyError::NotJson),
        (200, frame(json!({})), ReplyError::NotShelly),
    ] {
        let (_, answer) = device.turn_on(switch).send();
        assert_eq!(answer.read(status, &reply), Err(expected));
    }
}

#[test]
fn a_command_the_device_took() {
    let (device, (switch, light)) = (device(), both());
    let (_, answer) = device.turn_on(switch).send();
    assert_eq!(answer.read(200, &frame(json!({ "was_on": false }))), Ok(Done));
    let (_, answer) = device.turn_on(light).send();
    assert_eq!(answer.read(200, &frame(Value::Null)), Ok(Done));
    assert_eq!(device.turn_off(switch).read(200, &frame(json!({ "was_on": true }))), Ok(Done));
}

#[test]
fn another_device_at_the_address_is_noticed() {
    let reply = json!({ "id": 1, "src": "shellyplug-111111111111", "result": {} }).to_string();
    assert_eq!(device().read_status().read(200, reply.as_bytes()), Err(ReplyError::WrongDevice));
}

#[test]
fn who_is_there() {
    let device = device();
    assert_eq!((device.id(), device.generation()), (ID, 2));
    assert_eq!((device.model(), device.version()), (Some("MADE-UP"), Some("0.0.0")));
    assert_eq!(device.password_on(), Some(false));

    let read = |info: Value| read_device_info().read(200, &frame(info));
    assert_eq!(read(json!({ "id": ID, "gen": 1 })), Err(ReplyError::TooOld));
    assert_eq!(read(json!({ "id": ID })), Err(ReplyError::NotShelly));
    assert_eq!(read(json!({ "id": "a b", "gen": 2 })), Err(ReplyError::NotShelly));
    assert_eq!(read(json!({ "id": "a".repeat(65), "gen": 2 })), Err(ReplyError::NotShelly));
    let odd = read(json!({ "id": ID, "gen": 3, "model": "A\u{202E}\nB", "ver": 7 })).unwrap();
    assert_eq!((odd.model(), odd.version(), odd.password_on()), (Some("AB"), None, None));
}

#[test]
fn what_an_output_reports() {
    let status = status(json!({
        "switch:1": { "output": true, "apower": 12.5, "voltage": 230.1, "current": 0.06,
                      "aenergy": { "total": 100.25 }, "temperature": { "tC": 40.0 },
                      "errors": ["overtemp", "made_up", "overtemp"] },
        "switch:0": { "output": "yes", "apower": "12", "voltage": -1, "temperature": { "tC": null } },
        "light:0": { "output": false, "brightness": 55 },
        "wifi": { "sta_ip": "192.0.2.1" }
    }));
    let [unknown, known] = status.switches() else { panic!("two switches") };
    assert_eq!((unknown.id().number(), known.id().number()), (0, 1));

    let reading = unknown.reading();
    assert_eq!((reading.on(), reading.watts(), reading.volts(), reading.celsius()), (None, None, None, None));
    assert_eq!((reading.amps(), reading.total_wh(), reading.faults()), (None, None, &[][..]));

    let reading = known.reading();
    assert_eq!((reading.on(), reading.watts(), reading.volts()), (Some(true), Some(12.5), Some(230.1)));
    assert_eq!((reading.amps(), reading.total_wh(), reading.celsius()), (Some(0.06), Some(100.25), Some(40.0)));
    assert_eq!(reading.faults(), [Fault::TooHot, Fault::Other]);

    assert_eq!(status.lights()[0].brightness(), Some(55));
    assert_eq!(status.lights()[0].reading().on(), Some(false));
}

#[test]
fn odd_and_too_many_outputs() {
    let mut parts = serde_json::Map::new();
    for id in 0..40 {
        parts.insert(format!("switch:{id}"), json!({}));
    }
    for key in ["light:01", "light:+1", "light:256", "light:-1", "light:"] {
        parts.insert(key.into(), json!({}));
    }
    parts.insert("light:2".into(), json!(null));
    let status = status(parts.into());
    assert_eq!(status.switches().len(), MAX_OUTPUTS);
    assert!(status.lights().is_empty());
}

#[test]
fn a_brightness_outside_its_range_is_unknown() {
    for wrong in [json!(-1), json!(101), json!("50"), json!(null)] {
        assert_eq!(status(json!({ "light:0": { "brightness": wrong } })).lights()[0].brightness(), None);
    }
    assert_eq!((Brightness::new(0), Brightness::new(101)), (None, None));
}

#[test]
fn too_long_an_answer_is_not_read() {
    let reply = vec![b' '; MAX_REPLY + 1];
    assert_eq!(read_device_info().read(200, &reply), Err(ReplyError::TooLong));
}

proptest! {
    #[test]
    fn no_answer_panics(status in any::<u16>(), reply in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = read_device_info().read(status, &reply);
        let _ = device().read_status().read(status, &reply);
    }

    #[test]
    fn no_value_panics(text in "\\PC{0,40}", number in any::<f64>()) {
        let part = json!({ "output": text, "apower": number, "brightness": number, "errors": [text, number] });
        let _ = device().read_status().read(200, &frame(json!({ "switch:0": part, "light:0": part })));
        let _ = read_device_info().read(200, &frame(json!({ "id": text, "gen": number, "model": text })));
    }
}
