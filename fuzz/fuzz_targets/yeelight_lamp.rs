//! What a bulb sends over its connection, through the same calls the plugin makes. No sockets, and no real clock.
//!
//! Input: one line for each thing that happens:
//! - `r…` an answer with this result, `e…` with this error
//! - `l…` this line, as the bulb sends it
//! - `c…` first a change (as the parameters of `light.set`), then the next line answers
//! - `x` the connection is lost
//! - anything else: silence

#![no_main]

use std::time::Duration;

use control_spawn_fuzz::assert_shown;
use cs_device_protocols::yeelight::{Do, Event, Lamp, Message, read_line};
use cs_model::{LightSet, LightState};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

const MINUTE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Told {
    online: Option<bool>,
    shows: LightState,
}

impl Told {
    fn check(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Online => assert_ne!(self.online.replace(true), Some(true), "told twice"),
                Event::Offline => assert_ne!(self.online.replace(false), Some(false), "told twice"),
                Event::Shows(state) => {
                    assert_ne!(state, self.shows, "only changes are told");
                    assert!(state.color.is_none() || state.kelvin.is_none());
                    self.shows = state;
                }
                Event::Refused { method, why } => {
                    assert!(["set_power", "set_rgb", "set_ct_abx", "set_bright"].contains(&method), "{method}");
                    assert_shown(&why, 120);
                }
            }
        }
    }
}

fn check_line(line: &[u8]) {
    let reading = match read_line(line) {
        Some(Message::Refused { why, .. }) => return assert_shown(&why, 120),
        Some(Message::Done { reading, .. }) => reading,
        Some(Message::Changed(reading)) => Some(reading),
        None => None,
    };
    let Some(reading) = reading else { return };
    assert!(reading.mode.is_none_or(|mode| (1..=3).contains(&mode)));
    let mut twice = reading.clone();
    twice.merge(&reading);
    assert_eq!(twice, reading);
    assert!(LightSet::new(reading.state()).is_ok());
}

fuzz_target!(|data: &[u8]| {
    data.split(|b| *b == b'\n').for_each(check_line);

    let mut script = data.split(|b| *b == b'\n').peekable();
    let (mut lamp, mut now, mut sent, mut told) = (Lamp::default(), Duration::ZERO, Vec::<Duration>::new(), Told::default());
    for _ in 0..600 {
        let (todo, events) = lamp.next(now);
        told.check(events);
        match todo {
            Do::Connect => {
                if script.next_if(|line| *line == b"x").is_some() {
                    told.check(lamp.lost(now));
                } else {
                    lamp.connected(now);
                }
            }
            Do::Close => {}
            Do::WaitForConnection => panic!("every connection was answered at once"),
            Do::WaitUntil(at) => {
                assert!(at > now, "waiting for a moment that has passed would spin");
                now = at;
            }
            Do::Send(command) => {
                if let Some(last) = sent.last() {
                    assert!(now >= *last + Duration::from_secs(1), "two commands within a second");
                }
                if let Some(a_minute_ago) = sent.len().checked_sub(60).map(|i| sent[i]) {
                    assert!(now >= a_minute_ago + MINUTE, "more than 60 commands in a minute");
                }
                sent.push(now);
                let asked: Value = serde_json::from_slice(&command).expect("our own command");
                let id = asked["id"].as_u64().expect("a number");
                let line = loop {
                    let Some(line) = script.next() else { return };
                    match line.strip_prefix(b"c") {
                        Some(change) => {
                            if let Ok(set) = serde_json::from_slice::<LightSet>(change) {
                                lamp.set(&set);
                            }
                        }
                        None => break line,
                    }
                };
                now += Duration::from_millis(10);
                let Some((kind, rest)) = line.split_first() else { continue };
                let text = String::from_utf8_lossy(rest);
                let answer = match kind {
                    b'r' => format!("{{\"id\":{id},\"result\":{text}}}\r\n").into_bytes(),
                    b'e' => format!("{{\"id\":{id},\"error\":{text}}}\r\n").into_bytes(),
                    b'l' => [rest, b"\r\n"].concat(),
                    b'x' => {
                        told.check(lamp.lost(now));
                        continue;
                    }
                    _ => continue,
                };
                told.check(lamp.received(&answer, now));
            }
        }
    }
});
