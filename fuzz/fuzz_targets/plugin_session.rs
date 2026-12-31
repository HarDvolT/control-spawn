//! The host's side of a plugin pipe, where a plugin's bytes really enter. Nothing from a plugin is trusted.
//!
//! Input: one byte (even: the plugin has already said hello), then what the plugin sends. A line such as `!answer` is
//! not sent: it makes the host do something.

#![no_main]

use std::collections::BTreeSet;
use std::time::Duration;

use control_spawn_fuzz::assert_shown;
use cs_ipc::line::MAX_LINE;
use cs_ipc::rpc::{Message, RpcError};
use cs_model::zones::{MOST_LIGHTS, MOST_ZONES};
use cs_model::{CapabilityKind, DeviceId, LightSet, PluginId};
use cs_plugin_host::{Allowed, Ask, Event, Session};
use cs_plugin_protocol::{code, limits};
use libfuzzer_sys::fuzz_target;
use serde_json::{Map, Value, json};

const HELLO: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"sdk\":\"0.1.0\",\"capabilities\":[]}}\n";

/// What the host has told the rest of the app so far.
struct Seen {
    id: PluginId,
    devices: BTreeSet<DeviceId>,
    asks: Vec<(u64, Ask)>,
    over: bool,
}

impl Seen {
    fn take(&mut self, session: &mut Session) {
        while let Some(line) = session.next_output() {
            assert!(line.len() <= MAX_LINE + 1);
            let Some((&b'\n', text)) = line.split_last() else { panic!("a line has to end") };
            let text = std::str::from_utf8(text).expect("we send text");
            assert!(Message::parse(text).is_ok(), "we sent something we can't read: {text}");
        }
        while let Some(event) = session.next_event() {
            assert!(!self.over, "nothing may follow the end: {event:?}");
            self.check(event);
        }
    }

    fn check(&mut self, event: Event) {
        match event {
            Event::Ready { sdk } => assert_shown(&sdk, 40),
            Event::Added { device, name, model, capabilities } => {
                assert_eq!(device.plugin(), &self.id, "a plugin names only its own devices");
                assert_shown(&name, 80);
                assert!(!name.is_empty() && !capabilities.is_empty());
                if let Some(model) = model {
                    assert_shown(&model, 80);
                }
                self.devices.insert(device);
                assert!(self.devices.len() <= limits::DEVICES);
            }
            Event::Removed(device) => assert!(self.devices.remove(&device)),
            Event::Health { device, reason, .. } => {
                assert!(self.devices.contains(&device));
                if let Some(reason) = reason {
                    assert_shown(&reason, 200);
                }
            }
            Event::Light { device, state } => {
                assert!(self.devices.contains(&device));
                assert!(state.color.is_none() || state.kelvin.is_none());
            }
            Event::Battery { device, state } => {
                assert!(self.devices.contains(&device));
                assert!(state.percent().is_none_or(|p| p <= 100));
            }
            Event::Pointer { device, .. } => assert!(self.devices.contains(&device)),
            Event::Network { device, state } => {
                assert!(self.devices.contains(&device));
                if let Some(name) = state.name() {
                    assert_shown(name, 40);
                }
                assert!(state.score().is_none_or(|s| s <= 100) && state.bars().is_none_or(|b| b <= 5));
            }
            Event::Appliance { device, state } => {
                assert!(self.devices.contains(&device));
                assert!(state.set_to_celsius().is_none_or(|heat| heat <= 400));
                assert!(state.minutes_left().is_none_or(|left| left <= 2 * 24 * 60));
            }
            Event::Zones { device, state } => {
                assert!(self.devices.contains(&device));
                assert!(state.zones().len() <= MOST_ZONES && state.lights() <= MOST_LIGHTS);
            }
            Event::Switch { device, state } => {
                assert!(self.devices.contains(&device));
                assert!(state.watts().is_none_or(|w| w <= 100_000));
            }
            Event::Happened { event, device } => {
                assert_shown(&event, 80);
                assert!(device.is_none_or(|d| self.devices.contains(&d)));
            }
            Event::Log { text, .. } => assert_shown(&text, 1000),
            Event::Asks { id, ask } => {
                if let Ask::Notify(notify) = &ask {
                    assert_shown(&notify.title, 80);
                    assert_shown(&notify.text, 300);
                }
                match &ask {
                    Ask::SecretGet(name) => assert_eq!(name, "token"),
                    Ask::SecretSet(set) => assert_eq!(set.name, "token"),
                    _ => {}
                }
                self.asks.push((id, ask));
                assert!(self.asks.len() <= limits::REQUESTS_IN_FLIGHT);
            }
            Event::Answered { result, .. } => {
                if let Err(error) = result {
                    assert_shown(&error.message, 200);
                }
            }
            Event::Over(_) => self.over = true,
        }
    }
}

fn answer(ask: &Ask) -> Value {
    match ask {
        Ask::SecretGet(_) => json!({ "value": "made-up-secret" }),
        Ask::HidList => json!({ "devices": [] }),
        Ask::HidRequest(_) => json!({ "message": "00" }),
        Ask::Service(_) => json!({ "received": "00" }),
        Ask::SecretSet(_) | Ask::Notify(_) => json!({}),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((first, script)) = data.split_first() else { return };
    let id: PluginId = "com.example.lamp".parse().expect("a plugin id");
    let allowed = Allowed {
        id: id.clone(),
        capabilities: vec![
            CapabilityKind::Light,
            CapabilityKind::Battery,
            CapabilityKind::Pointer,
            CapabilityKind::Network,
            CapabilityKind::Appliance,
            CapabilityKind::Zones,
        ],
        secrets: BTreeSet::from(["token".to_owned()]),
        notifications: true,
        hid: true,
        service: true,
    };
    let set: LightSet = serde_json::from_value(json!({ "on": true })).expect("a change");
    let mut now = Duration::ZERO;
    let mut session = Session::new(allowed, "data".to_owned(), Map::new(), now);
    let mut seen = Seen { id, devices: BTreeSet::new(), asks: Vec::new(), over: false };
    if first % 2 == 0 {
        session.received(HELLO, now);
    }
    seen.take(&mut session);
    for piece in script.split_inclusive(|b| *b == b'\n') {
        now += Duration::from_millis(10);
        match piece.strip_suffix(b"\n").unwrap_or(piece) {
            b"!answer" => {
                for (id, ask) in seen.asks.drain(..) {
                    session.answer(id, Ok(answer(&ask)));
                }
            }
            b"!refuse" => {
                for (id, _) in seen.asks.drain(..) {
                    session.answer(id, Err(RpcError::new(code::NOT_ALLOWED, "No.")));
                }
            }
            b"!light" => {
                if let Some(device) = seen.devices.first() {
                    // A device without a light refuses, which is fine.
                    let _ = session.light(device, &set, now);
                }
            }
            b"!discover" => {
                let _ = session.discover(now);
            }
            b"!settings" => session.settings_changed(Map::new()),
            b"!stop" => session.stop(now),
            b"!tick" => {
                now += Duration::from_secs(6);
                session.tick(now);
            }
            _ => session.received(piece, now),
        }
        seen.take(&mut session);
    }
    session.closed();
    seen.take(&mut session);
    assert!(session.is_over() && seen.over);
});
