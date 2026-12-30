//! What a Mi Home lamp or air fryer answers, through the same calls the network part makes. A pretend device: no
//! sockets, and no real clock.
//!
//! Input: one byte (even: lamp, odd: fryer), then one line for each packet we send:
//! - `h` hello from our device, `o` hello from another one
//! - `r…` an answer with this result, `e…` with this error, `m…` this whole message (all encrypted properly)
//! - `p…` these bytes as the packet
//! - `c…` first change something, then the next line answers
//! - anything else: silence

#![no_main]

use std::time::Duration;

use control_spawn_fuzz::assert_shown;
use libfuzzer_sys::fuzz_target;
use mihome::fryer::Fryer;
use mihome::lamp::{Brightness, Change, Kelvin, Lamp, Rgb, Tone};
use mihome::packet::{self, DeviceId, Token};
use mihome::{Device, Do, Event, models};
use serde_json::Value;

const OURS: u32 = 1001;
const STAMP: u32 = 100;
const MINUTE: Duration = Duration::from_secs(60);

fn hello_from(device: u32) -> Vec<u8> {
    let mut answer = packet::hello();
    answer[8..12].copy_from_slice(&device.to_be_bytes());
    answer[12..16].copy_from_slice(&STAMP.to_be_bytes());
    answer.to_vec()
}

/// True when the device said it is a lamp.
fn check<S>(events: Vec<Event<S>>) -> bool {
    let mut lamp = false;
    for event in events {
        match event {
            Event::Info(info) => {
                assert!(!info.model.is_empty());
                assert_shown(&info.model, 120);
                for text in [&info.firmware, &info.mac].into_iter().flatten() {
                    assert_shown(text, 120);
                }
                lamp |= info.model.starts_with("yeelink.light.");
                let _ = (models::kind(&info.model), models::describe(&info.model));
            }
            Event::Refused { why, .. } => assert_shown(&why, 120),
            Event::Status(_) | Event::Shows(_) | Event::NotSupported { .. } => {}
        }
    }
    lamp
}

fn drive<D: Device>(device: &mut D, script: &[u8], fryer: bool, change: impl Fn(&mut D, &[u8])) {
    let token = Token::new([7; 16]);
    let ours = DeviceId::new(OURS).expect("a device number");
    let mut lines = script.split(|b| *b == b'\n');
    let (mut now, mut sent, mut number, mut is_lamp) = (Duration::ZERO, Vec::<Duration>::new(), 0, false);
    for _ in 0..600 {
        let (todo, events) = device.next(now);
        is_lamp |= check(events);
        match todo {
            Do::Finished => return,
            Do::WaitUntil(at) => {
                assert!(at > now, "waiting for a moment that has passed would spin");
                now = at;
            }
            Do::Send(bytes) => {
                if let Some(a_minute_ago) = sent.len().checked_sub(60).map(|i| sent[i]) {
                    assert!(now >= a_minute_ago + MINUTE, "more than 60 packets in a minute");
                }
                sent.push(now);
                if bytes[..] != packet::hello()[..] {
                    let message = packet::decode(&bytes, &token).expect("our own packet");
                    let message = message.strip_suffix(&[0]).unwrap_or(&message);
                    let asked: Value = serde_json::from_slice(message).expect("our own message");
                    number = asked["id"].as_u64().expect("a number");
                    let method = asked["method"].as_str().expect("a method");
                    let allowed = match method {
                        "miIO.info" => true,
                        // Nothing that could change a fryer may ever be sent.
                        "get_properties" => fryer,
                        "get_prop" | "set_power" | "set_rgb" | "set_ct_abx" | "set_bright" => !fryer && is_lamp,
                        _ => false,
                    };
                    assert!(allowed, "sent {method}");
                }
                let mut line = loop {
                    let Some(line) = lines.next() else { return };
                    match line.strip_prefix(b"c") {
                        Some(what) => change(device, what),
                        None => break line.to_vec(),
                    }
                };
                now += Duration::from_millis(10);
                let kind = if line.is_empty() { b's' } else { line.remove(0) };
                let rest = String::from_utf8_lossy(&line);
                let encrypted = |message: String| packet::encode(ours, STAMP, &token, message.as_bytes()).ok();
                let answer = match kind {
                    b'h' => Some(hello_from(OURS)),
                    b'o' => Some(hello_from(2002)),
                    b'r' => encrypted(format!("{{\"id\":{number},\"result\":{rest}}}")),
                    b'e' => encrypted(format!("{{\"id\":{number},\"error\":{rest}}}")),
                    b'm' => encrypted(rest.into_owned()),
                    b'p' => Some(line.clone()),
                    _ => None,
                };
                if let Some(answer) = answer {
                    is_lamp |= check(device.received(&answer, now));
                }
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((kind, script)) = data.split_first() else { return };
    let ours = DeviceId::new(OURS).expect("a device number");
    if kind % 2 == 0 {
        let mut lamp = Lamp::new(ours, Token::new([7; 16]));
        drive(&mut lamp, script, false, |lamp, what| {
            let byte = |i: usize| what.get(i).copied().unwrap_or_default();
            let on = match byte(0) {
                b'1' => Some(true),
                b'0' => Some(false),
                _ => None,
            };
            let tone = match byte(2) {
                b'w' => Kelvin::new(3000).ok().map(Tone::White),
                b'k' => Some(Tone::Color(Rgb { r: 255, g: 77, b: 26 })),
                _ => None,
            };
            lamp.set(Change { on, brightness: Brightness::new(byte(1)).ok(), tone });
            lamp.look_now();
        });
    } else {
        let mut fryer = Fryer::new(ours, Token::new([7; 16]));
        drive(&mut fryer, script, true, |fryer, _| {
            fryer.read_now();
            fryer.look_now();
        });
    }
});
