//! All answers, ids and addresses here are made up.
#![allow(clippy::unwrap_used)]

use std::net::IpAddr;

use controlspawn_govee::*;
use proptest::prelude::*;
use serde_json::{Value, json};

const ID: &str = "AA:BB:CC:DD:EE:FF:00:11";

fn sender() -> IpAddr {
    "192.168.1.23".parse().unwrap()
}

fn packet(cmd: &str, data: Value) -> Vec<u8> {
    json!({ "msg": { "cmd": cmd, "data": data } }).to_string().into_bytes()
}

fn answer(ip: &str, sku: &str) -> Vec<u8> {
    packet("scan", json!({ "ip": ip, "device": ID, "sku": sku, "wifiVersionSoft": "1.00.00" }))
}

fn light(sku: &str) -> Found {
    read_scan(&answer("192.168.1.23", sku), sender()).unwrap()
}

fn status(data: Value) -> Result<Status, ReplyError> {
    light("H6072").read_status(&packet("devStatus", data), sender())
}

fn text(message: &Message) -> &str {
    std::str::from_utf8(message.body()).unwrap()
}

#[test]
fn scan_is_as_in_the_guide() {
    let message = scan();
    assert_eq!(message.to().to_string(), "239.255.255.250:4001");
    assert_eq!(text(&message), r#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#);
}

#[test]
fn commands_are_as_in_the_guide() {
    let light = light("H6072");
    let sent = |change| {
        let message = light.set(change).unwrap();
        assert_eq!(message.to().to_string(), "192.168.1.23:4003");
        text(&message).to_owned()
    };
    assert_eq!(sent(Change::On(true)), r#"{"msg":{"cmd":"turn","data":{"value":1}}}"#);
    assert_eq!(sent(Change::On(false)), r#"{"msg":{"cmd":"turn","data":{"value":0}}}"#);
    let brightness = Brightness::new(100).unwrap();
    assert_eq!(sent(Change::Brightness(brightness)), r#"{"msg":{"cmd":"brightness","data":{"value":100}}}"#);
    assert_eq!(
        sent(Change::Colour(Colour::rgb(1, 2, 3))),
        r#"{"msg":{"cmd":"colorwc","data":{"color":{"b":3,"g":2,"r":1},"colorTemInKelvin":0}}}"#
    );
    assert_eq!(
        sent(Change::Temperature(Kelvin::new(2700).unwrap())),
        r#"{"msg":{"cmd":"colorwc","data":{"color":{"b":255,"g":255,"r":255},"colorTemInKelvin":2700}}}"#
    );
    assert_eq!(text(&light.ask_status()), r#"{"msg":{"cmd":"devStatus","data":{}}}"#);
    assert_eq!(light.ask_status().to().to_string(), "192.168.1.23:4003");
}

#[test]
fn values_outside_the_ranges_do_not_exist() {
    assert!(Brightness::new(0).is_none() && Brightness::new(101).is_none());
    assert!(Brightness::new(1).is_some() && Brightness::new(100).is_some());
    assert!(Kelvin::new(1999).is_none() && Kelvin::new(9001).is_none());
    assert!(Kelvin::new(2000).is_some() && Kelvin::new(9000).is_some());
    assert_eq!(Colour::from_hex("#FF4D1A").map(Colour::hex).as_deref(), Some("#FF4D1A"));
    assert!(Colour::from_hex("#+F4D1A").is_none() && Colour::from_hex("FF4D1A").is_none());
}

#[test]
fn ceiling_fans_and_unknown_models_can_only_be_read() {
    let fans = ["H1310", "R1310", "H1311", "R1311", "H1312", "R1312", "R1372", "H1370", "h1310", "H1370A"];
    // A model we can't read could be a fan too.
    let unknown = ["", "H13 10", "H1310\u{200B}", "H60720000000000000"];
    for sku in fans.into_iter().chain(unknown) {
        let light = light(sku);
        assert!(light.is_read_only(), "{sku:?}");
        for change in [
            Change::On(true),
            Change::On(false),
            Change::Brightness(Brightness::new(50).unwrap()),
            Change::Colour(Colour::rgb(1, 2, 3)),
            Change::Temperature(Kelvin::new(4000).unwrap()),
        ] {
            assert_eq!(light.set(change), Err(ChangeError::ReadOnly), "{sku:?}");
        }
        // Reading still works.
        assert_eq!(light.ask_status().to().port(), COMMAND_PORT);
    }
    let nameless = read_scan(&packet("scan", json!({ "ip": "192.168.1.23" })), sender()).unwrap();
    assert!(nameless.is_read_only() && nameless.id().is_none() && nameless.model().is_none());
    assert!(!light("H6072").is_read_only());
}

#[test]
fn a_scan_answer_must_name_its_private_sender() {
    for ip in ["8.8.8.8", "127.0.0.1", "169.254.1.1", "239.255.255.250", "0.0.0.0", "fd00::1", "192.168.1.23:80", "x"] {
        let from = ip.parse().unwrap_or_else(|_| sender());
        assert_eq!(read_scan(&answer(ip, "H6072"), from), Err(ReplyError::NotLocal), "{ip}");
    }
    assert_eq!(read_scan(&answer("192.168.1.99", "H6072"), sender()), Err(ReplyError::WrongSender));
    let mapped = "::ffff:192.168.1.23".parse().unwrap();
    assert!(read_scan(&answer("192.168.1.23", "H6072"), mapped).is_ok());
    for ip in ["10.0.0.5", "172.16.0.5", "192.168.0.5"] {
        assert!(read_scan(&answer(ip, "H6072"), ip.parse().unwrap()).is_ok(), "{ip}");
    }
}

#[test]
fn a_status_answer_must_come_from_the_light() {
    let other = "192.168.1.99".parse().unwrap();
    let reply = packet("devStatus", json!({ "onOff": 1 }));
    assert_eq!(light("H6072").read_status(&reply, other), Err(ReplyError::WrongSender));
}

#[test]
fn the_id_is_hidden_from_debug() {
    let light = light("H6072");
    assert_eq!(light.id().map(DeviceId::as_str), Some(ID));
    let shown = format!("{light:?} {:?}", light.id()).to_ascii_uppercase();
    assert!(!shown.contains("AA:BB"));
}

#[test]
fn a_bad_id_is_unknown() {
    for id in ["AA:BB", "AA:BB:CC:DD:EE:FF:00:1G", "AA-BB-CC-DD-EE-FF-00-11", "AA:BB:CC:DD:EE:FF:00:11:22"] {
        let reply = packet("scan", json!({ "ip": "192.168.1.23", "device": id }));
        assert!(read_scan(&reply, sender()).unwrap().id().is_none(), "{id}");
    }
}

#[test]
fn status_is_read() {
    let colour = json!({ "r": 1, "g": 2, "b": 3 });
    let read = status(json!({ "onOff": 1, "brightness": 40, "color": colour, "colorTemInKelvin": 0 })).unwrap();
    assert_eq!(read.on(), Some(true));
    assert_eq!(read.brightness(), Brightness::new(40));
    assert_eq!(read.tone(), Some(Tone::Colour(Colour::rgb(1, 2, 3))));
    let read = status(json!({ "onOff": 0, "color": colour, "colorTemInKelvin": 7200 })).unwrap();
    assert_eq!(read.on(), Some(false));
    assert_eq!(read.brightness(), None);
    assert_eq!(read.tone(), Kelvin::new(7200).map(Tone::Temperature));
}

#[test]
fn senseless_status_values_are_unknown() {
    let colour = json!({ "r": 256, "g": 2, "b": 3 });
    let read = status(json!({ "onOff": 2, "brightness": 0, "color": colour, "colorTemInKelvin": 0 })).unwrap();
    assert_eq!((read.on(), read.brightness(), read.tone()), (None, None, None));
    let colour = json!({ "r": 1, "g": 2, "b": 3 });
    for kelvin in [json!(1), json!(9001), json!(70000), json!(-1), json!("0"), Value::Null] {
        let read = status(json!({ "color": colour, "colorTemInKelvin": kelvin })).unwrap();
        assert_eq!(read.tone(), None);
    }
    // Without the temperature there is no telling which of the two is shown.
    assert_eq!(status(json!({ "color": colour })).unwrap().tone(), None);
}

#[test]
fn other_packets_are_refused() {
    let light = light("H6072");
    let read = |reply: &[u8]| light.read_status(reply, sender());
    assert_eq!(read(b"hello"), Err(ReplyError::NotJson));
    assert_eq!(read(&[0xFF, 0xFE]), Err(ReplyError::NotJson));
    assert_eq!(read(b"{}"), Err(ReplyError::NotGovee));
    assert_eq!(read(&packet("scan", json!({ "onOff": 1 }))), Err(ReplyError::NotGovee));
    assert_eq!(read(&packet("devStatus", json!([1]))), Err(ReplyError::NotGovee));
    assert_eq!(read(&packet("devStatus", json!({}))), Err(ReplyError::NotGovee));
    assert_eq!(read(&vec![b' '; MAX_REPLY + 1]), Err(ReplyError::TooLong));
    assert_eq!(read(&vec![b'['; MAX_REPLY]), Err(ReplyError::NotJson));
    assert_eq!(read_scan(scan().body(), sender()), Err(ReplyError::NotGovee));
}

fn changes() -> impl Strategy<Value = Change> {
    prop_oneof![
        any::<bool>().prop_map(Change::On),
        (1..=100u8).prop_map(|n| Change::Brightness(Brightness::new(n).unwrap())),
        any::<(u8, u8, u8)>().prop_map(|(r, g, b)| Change::Colour(Colour::rgb(r, g, b))),
        (2000..=9000u16).prop_map(|n| Change::Temperature(Kelvin::new(n).unwrap())),
    ]
}

proptest! {
    #[test]
    fn only_listed_commands_are_built(change in changes()) {
        let message = light("H6072").set(change).unwrap();
        let body: Value = serde_json::from_slice(message.body()).unwrap();
        let cmd = body["msg"]["cmd"].as_str().unwrap();
        prop_assert!(["turn", "brightness", "colorwc"].contains(&cmd));
        for key in body["msg"]["data"].as_object().unwrap().keys() {
            prop_assert!(["value", "color", "colorTemInKelvin"].contains(&key.as_str()));
        }
    }

    #[test]
    fn no_bytes_cause_a_panic(bytes in proptest::collection::vec(any::<u8>(), 0..600)) {
        let _ = read_scan(&bytes, sender());
        let _ = light("H6072").read_status(&bytes, sender());
    }

    #[test]
    fn no_text_in_a_scan_answer_reaches_a_message(sku in ".{0,40}", id in ".{0,40}") {
        let reply = packet("scan", json!({ "ip": "192.168.1.23", "device": id, "sku": sku }));
        let light = read_scan(&reply, sender()).unwrap();
        prop_assert!(light.model().is_none_or(|m| m.len() <= 16 && m.bytes().all(|b| b.is_ascii_alphanumeric())));
        let question = light.ask_status();
        prop_assert_eq!(question.body(), br#"{"msg":{"cmd":"devStatus","data":{}}}"#.as_slice());
    }
}
