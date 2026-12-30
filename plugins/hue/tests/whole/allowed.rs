//! Walks through everything the crate can send and holds it against a list written by hand from the task, not from the
//! crate's own constants.

use controlspawn_hue::{Light, Method, PairStep, Pairing, Rgb};
use serde_json::{Map, Value, json};

use super::*;

const LIGHT: &str = "/clip/v2/resource/light";

fn only(value: &Value, keys: &[&str]) -> Map<String, Value> {
    let map = value.as_object().unwrap_or_else(|| panic!("not an object: {value}"));
    assert!(!map.is_empty() && map.keys().all(|k| keys.contains(&k.as_str())), "{value}");
    map.clone()
}

fn check(request: &Request) {
    let headers: Vec<_> = request.headers().map(|h| (h.name, h.value)).collect();
    let (key, json) = (("hue-application-key", KEY), ("content-type", "application/json"));
    match request.method() {
        Method::Get => {
            assert!(
                [LIGHT, "/clip/v2/resource/device", "/clip/v2/resource/zigbee_connectivity"].contains(&request.path()),
                "{}",
                request.path()
            );
            assert_eq!((request.body(), headers), (&b""[..], vec![key]));
        }
        Method::Post => {
            assert_eq!((request.path(), headers), ("/api", vec![json]));
            let body: Value = serde_json::from_slice(request.body()).unwrap();
            assert!(only(&body, &["devicetype"])["devicetype"].is_string());
        }
        Method::Put => {
            assert_eq!(headers, [key, json]);
            let id = request.path().strip_prefix(LIGHT).and_then(|p| p.strip_prefix('/')).unwrap();
            let shape: String = id.chars().map(|c| if matches!(c, '0'..='9' | 'a'..='f') { 'x' } else { c }).collect();
            assert_eq!(shape, "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx");
            let body: Value = serde_json::from_slice(request.body()).unwrap();
            let map = only(&body, &["on", "dimming", "color", "color_temperature"]);
            assert!(!(map.contains_key("color") && map.contains_key("color_temperature")), "{body}");
            for (name, part) in &map {
                match name.as_str() {
                    "on" => assert!(only(part, &["on"])["on"].is_boolean()),
                    "dimming" => {
                        assert!((1.0..=100.0).contains(&only(part, &["brightness"])["brightness"].as_f64().unwrap()))
                    }
                    "color_temperature" => {
                        assert!((50..=1000).contains(&only(part, &["mirek"])["mirek"].as_u64().unwrap()))
                    }
                    _ => {
                        let xy = only(&only(part, &["xy"])["xy"], &["x", "y"]);
                        assert_eq!(xy.len(), 2);
                        assert!(xy.values().all(|v| (0.0..=1.0).contains(&v.as_f64().unwrap())));
                    }
                }
            }
        }
    }
}

#[test]
fn only_the_allowed_messages_exist() {
    let PairStep::Send(request) = Pairing::new().next(Duration::ZERO) else { panic!() };
    check(&request);

    let mut small = color_lamp(0xfedc);
    small["color"]["gamut"]["red"] = json!({ "x": 1, "y": 0 });
    let plug = json!({ "id": id(3), "type": "light", "on": { "on": false } });
    let lamps = read(json!([color_lamp(1), small, plug])).lamps;
    let (mut bridge, mut now, mut puts) = (bridge(), Duration::ZERO, 0);

    let mut colors = vec![None];
    for r in [0, 1, 128, 255] {
        for g in [0, 1, 128, 255] {
            for b in [0, 1, 128, 255] {
                colors.push(Some(Rgb { r, g, b }));
            }
        }
    }
    for lamp in &lamps {
        for on in [None, Some(true), Some(false)] {
            for brightness in [None, Some(0), Some(1), Some(50), Some(100), Some(101), Some(255)] {
                for kelvin in [None, Some(0), Some(1000), Some(2700), Some(12000), Some(u16::MAX)] {
                    for color in &colors {
                        let to = Light { on, brightness, color: *color, kelvin };
                        let Ok(change) = lamp.change(to) else { continue };
                        bridge.set(change).unwrap();
                        let request = send(&mut bridge, &mut now);
                        assert_eq!(request.method(), Method::Put);
                        check(&request);
                        bridge.no_answer(request.ticket());
                        puts += 1;
                    }
                }
            }
        }
    }
    // Two colour lamps: 3 on/off × 4 brightness × (63 colours + 3 whites + nothing), less the empty one. The plug: 2.
    assert_eq!(puts, 2 * (3 * 4 * 67 - 1) + 2);

    for _ in 0..3 {
        bridge.ask_lamps();
        bridge.ask_devices();
        bridge.ask_connections();
        for _ in 0..3 {
            let request = send(&mut bridge, &mut now);
            assert_eq!(request.method(), Method::Get);
            check(&request);
            bridge.no_answer(request.ticket());
        }
    }
}
