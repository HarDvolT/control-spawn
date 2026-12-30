//! Uses the crate from outside, as the app will, against a pretend bridge.
//!
//! Every id, name and key in here is made up. Nothing comes from a real bridge.

mod allowed;
mod hostile;
mod lamps;
mod pace;
mod pairing;
mod secret;

use std::time::Duration;

use controlspawn_hue::{Answer, AppKey, Bridge, Error, LampList, Next, Request};
use serde_json::{Value, json};

/// Made up, and easy to find back in any text it shouldn't be in.
const KEY: &str = "FAKE-KEY-FAKE-KEY-FAKE-KEY-FAKE-KEY-0000";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A made-up id: zeros with a number at the end.
fn id(n: u32) -> String {
    format!("00000000-0000-0000-0000-{n:012x}")
}

fn bridge() -> Bridge {
    Bridge::new(AppKey::from_secret_store(KEY).unwrap())
}

/// A lamp that can do everything, showing white.
fn color_lamp(n: u32) -> Value {
    json!({
        "id": id(n), "type": "light",
        "owner": { "rid": id(n + 0x1000), "rtype": "device" },
        "metadata": { "name": format!("Fake lamp {n}"), "archetype": "sultan_bulb" },
        "on": { "on": true },
        "dimming": { "brightness": 49.8, "min_dim_level": 0.2 },
        "color_temperature": {
            "mirek": 250, "mirek_valid": true,
            "mirek_schema": { "mirek_minimum": 153, "mirek_maximum": 500 }
        },
        "color": {
            "xy": { "x": 0.38, "y": 0.38 },
            // About what a modern colour lamp can make.
            "gamut": {
                "red": { "x": 0.6915, "y": 0.3083 },
                "green": { "x": 0.17, "y": 0.7 },
                "blue": { "x": 0.1532, "y": 0.0475 }
            },
            "gamut_type": "C"
        }
    })
}

fn body(data: Value) -> Vec<u8> {
    json!({ "errors": [], "data": data }).to_string().into_bytes()
}

/// Waits as long as the bridge says and gives back the next message.
fn send(bridge: &mut Bridge, now: &mut Duration) -> Request {
    loop {
        match bridge.next(*now) {
            Next::Send(request) => return request,
            Next::Wait(time) => *now += time,
            Next::Nothing => panic!("nothing to send"),
        }
    }
}

fn read_list(bytes: &[u8]) -> Result<LampList, Error> {
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    bridge.ask_lamps();
    let request = send(&mut bridge, &mut now);
    match bridge.answer(now, request.ticket(), 200, bytes)? {
        Answer::Lamps(list) => Ok(list),
        other => panic!("{other:?}"),
    }
}

fn read(lamps: Value) -> LampList {
    read_list(&body(lamps)).unwrap()
}
