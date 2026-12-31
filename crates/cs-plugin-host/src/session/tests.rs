use proptest::prelude::*;

use super::*;

fn s(seconds: u64) -> Moment {
    Moment::from_secs(seconds)
}

fn allowed() -> Allowed {
    Allowed {
        id: "com.example.lamp".parse().unwrap(),
        capabilities: vec![CapabilityKind::Light],
        secrets: ["token".to_owned()].into(),
        notifications: false,
        hid: false,
        service: false,
    }
}

/// A session, and what a plugin sees of it.
struct Talk(Session);

impl Talk {
    fn new() -> Self {
        Self(Session::new(allowed(), "C:\\data".into(), Map::new(), s(0)))
    }

    fn running() -> Self {
        let mut talk = Self::new();
        assert_eq!(talk.sent()[0]["method"], "initialize");
        talk.says(json!({"id":1,"result":{"sdk":"0.1.0","capabilities":["light@1"]}}), s(0));
        assert_eq!(talk.events(), [Event::Ready { sdk: "0.1.0".into() }]);
        talk
    }

    fn with_lamp() -> Self {
        let mut talk = Self::running();
        talk.says(json!({"id":1,"method":"device.add","params":{"id":"0x1","name":"Desk","capabilities":["light@1"]}}), s(0));
        assert_eq!(talk.sent()[0]["result"]["device"], "com.example.lamp:0x1");
        assert!(matches!(talk.events()[..], [Event::Added { .. }]));
        talk
    }

    fn says(&mut self, mut message: Value, now: Moment) {
        message["jsonrpc"] = "2.0".into();
        self.0.received(format!("{message}\n").as_bytes(), now);
    }

    fn sent(&mut self) -> Vec<Value> {
        std::iter::from_fn(|| self.0.next_output()).map(|line| serde_json::from_slice(&line).unwrap()).collect()
    }

    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.0.next_event()).collect()
    }

    /// The error code of the only reply.
    fn refused(&mut self) -> i64 {
        let sent = self.sent();
        assert_eq!(sent.len(), 1, "{sent:?}");
        sent[0]["error"]["code"].as_i64().unwrap()
    }
}

fn lamp() -> DeviceId {
    "com.example.lamp:0x1".parse().unwrap()
}

fn on() -> LightSet {
    LightSet::new(LightState { on: Some(true), ..Default::default() }).unwrap()
}

/// Fan rule 1, and the test the design asks for: "gets -32601 and no side effect".
#[test]
fn asking_for_a_fan_does_nothing() {
    let mut talk = Talk::with_lamp();
    for method in ["setFanMode", "fan.set", "fans.setMode", "scene.apply", "sensor.bind", "initialize", "device.command"] {
        talk.says(json!({"id":5,"method":method,"params":{"mode":"Silent"}}), s(1));
        assert_eq!(talk.refused(), rpc::code::METHOD_NOT_FOUND, "{method}");
        assert_eq!(talk.events(), []);
    }
}

#[test]
fn a_lamp_is_changed_and_the_answer_comes_back() {
    let mut talk = Talk::with_lamp();
    let call = talk.0.light(&lamp(), &on(), s(1)).unwrap();
    let sent = &talk.sent()[0];
    assert_eq!((&sent["method"], &sent["params"]["device"]), (&json!("device.command"), &json!("0x1")));
    assert_eq!(sent["params"]["args"], json!({"on":true}));
    talk.says(json!({"id":call,"result":{}}), s(2));
    assert_eq!(talk.events(), [Event::Answered { call, result: Ok(()) }]);
}

#[test]
fn no_answer_in_five_seconds_is_an_answer_too_and_a_late_one_is_skipped() {
    let mut talk = Talk::with_lamp();
    let call = talk.0.light(&lamp(), &on(), s(1)).unwrap();
    talk.0.tick(s(5));
    assert_eq!(talk.events(), []);
    talk.0.tick(s(6));
    assert!(matches!(&talk.events()[..], [Event::Answered { result: Err(e), .. }] if e.code == code::OFFLINE));
    for i in 0..10 {
        talk.says(json!({"id":call,"result":{}}), s(7 + i));
    }
    assert_eq!(talk.events(), [], "late answers are no offence");
}

#[test]
fn it_only_reaches_its_own_devices() {
    let mut talk = Talk::with_lamp();
    let other: DeviceId = "com.example.other:0x1".parse().unwrap();
    assert_eq!(talk.0.light(&other, &on(), s(1)).unwrap_err().code, code::OFFLINE);
    for id in ["com.example.other:0x1", "0x2"] {
        talk.says(json!({"method":"state.update","params":{"device":id,"capability":"light@1","state":{"on":true}}}), s(1));
        assert!(matches!(&talk.events()[..], [Event::Log { level: LogLevel::Warning, .. }]), "{id}");
    }
    // It may use any name for its own device. Our prefix still says whose it is.
    let theirs =
        json!({"id":2,"method":"device.add","params":{"id":"com.example.other:0x1","name":"x","capabilities":["light@1"]}});
    talk.says(theirs, s(1));
    assert_eq!(talk.sent()[0]["result"]["device"], "com.example.lamp:com.example.other:0x1");
}

#[test]
fn nothing_beyond_the_manifest() {
    let mut talk = Talk::with_lamp();
    for (method, params) in [
        ("device.add", json!({"id":"f","name":"Fryer","capabilities":["appliance@1"]})),
        ("secret.get", json!({"name":"router"})),
        ("secret.set", json!({"name":"router","value":"x"})),
        ("notify", json!({"title":"Hi","text":"there"})),
    ] {
        talk.says(json!({"id":9,"method":method,"params":params}), s(1));
        assert_eq!((talk.refused(), talk.events()), (code::NOT_ALLOWED, vec![]), "{method}");
    }
    let mut talk = Talk::new();
    talk.says(json!({"id":1,"result":{"sdk":"0.1.0","capabilities":["light@1","appliance@1"]}}), s(1));
    assert_eq!(talk.events(), [Event::Over(Ending::Overreach)]);
}

#[test]
fn a_secret_comes_back_and_never_reaches_the_log() {
    let mut talk = Talk::running();
    talk.says(json!({"id":3,"method":"secret.get","params":{"name":"token"}}), s(1));
    assert_eq!(talk.events(), [Event::Asks { id: 3, ask: Ask::SecretGet("token".into()) }]);
    talk.0.answer(3, Ok(json!({"value":"s3cret-key"})));
    assert_eq!(talk.sent()[0]["result"]["value"], "s3cret-key");
    talk.says(json!({"method":"log","params":{"level":"info","text":"key s3cret-key\u{202e}\nfailed"}}), s(1));
    assert_eq!(talk.events(), [Event::Log { level: LogLevel::Info, text: "key [hidden] failed".into() }]);
    talk.says(json!({"id":4,"method":"secret.set","params":{"name":"token","value":"n3w-s3cret-key"}}), s(1));
    assert!(!format!("{:?}", talk.events()).contains("n3w"));
    talk.says(json!({"method":"log","params":{"level":"info","text":"n3w-s3cret-key"}}), s(1));
    assert_eq!(talk.events(), [Event::Log { level: LogLevel::Info, text: "[hidden]".into() }], "the longer one first");
}

#[test]
fn only_so_many_secrets_are_remembered() {
    let mut talk = Talk::running();
    let set = |id: u64, value: &str| json!({"id":id,"method":"secret.set","params":{"name":"token","value":value}});
    talk.says(set(3, &"x".repeat(limits::LONGEST_SECRET + 1)), s(1));
    assert_eq!(talk.refused(), rpc::code::INVALID_PARAMS);
    for i in 0..500 {
        talk.says(set(4, &format!("secret-{i:03}")), s(2 + i));
        talk.0.answer(4, Ok(json!({})));
        assert_eq!(talk.sent().len(), 1);
    }
    assert_eq!(talk.0.secrets.len(), SECRETS_HIDDEN);
    talk.events();
    talk.says(json!({"method":"log","params":{"level":"info","text":"secret-499"}}), s(502));
    assert_eq!(talk.events(), [Event::Log { level: LogLevel::Info, text: "[hidden]".into() }]);
}

#[test]
fn state_is_put_together_from_the_changes() {
    let mut talk = Talk::with_lamp();
    let mut shown = |state: Value| {
        talk.says(json!({"method":"state.update","params":{"device":"0x1","capability":"light@1","state":state}}), s(1));
        talk.events()
    };
    let light = |state: Value| Event::Light { device: lamp(), state: serde_json::from_value(state).unwrap() };
    assert_eq!(shown(json!({"on":true,"kelvin":4000})), [light(json!({"on":true,"kelvin":4000}))]);
    assert_eq!(shown(json!({"on":true})), [], "nothing new");
    assert_eq!(shown(json!({"color":"#FF0000"})), [light(json!({"on":true,"color":"#FF0000"}))]);
    // One bad value, and none of it counts.
    assert!(matches!(&shown(json!({"on":false,"brightness":0}))[..], [Event::Log { .. }]));
    assert_eq!(shown(json!({"kelvin":2700})), [light(json!({"on":true,"kelvin":2700}))]);
}

#[test]
fn after_an_absence_the_next_state_is_news_even_when_it_is_the_same() {
    let mut talk = Talk::with_lamp();
    let full = json!({"on":true,"kelvin":4000});
    let news = [Event::Light { device: lamp(), state: serde_json::from_value(full.clone()).unwrap() }];
    let shows = |talk: &mut Talk, state: &Value| {
        talk.says(json!({"method":"state.update","params":{"device":"0x1","capability":"light@1","state":state}}), s(1));
        talk.events()
    };
    let health = |talk: &mut Talk, state: &str| {
        talk.says(json!({"method":"device.health","params":{"device":"0x1","state":state}}), s(1));
        assert!(matches!(talk.events()[..], [Event::Health { .. }]), "{state}");
    };
    assert_eq!(shows(&mut talk, &full), news);
    // Slow is still there.
    health(&mut talk, "slow");
    assert_eq!(shows(&mut talk, &full), []);
    for away in ["offline", "needsSetup", "unsupported"] {
        health(&mut talk, away);
        health(&mut talk, "online");
        assert_eq!(shows(&mut talk, &full), news, "{away}");
        assert_eq!(shows(&mut talk, &full), [], "only the first one");
    }
    // What the lamp leaves out is what we knew.
    health(&mut talk, "offline");
    health(&mut talk, "online");
    assert_eq!(shows(&mut talk, &json!({"on":true})), news);
    // Said before it is back, and said again after: both get through. Found again in between changes nothing.
    health(&mut talk, "offline");
    assert_eq!(shows(&mut talk, &full), news);
    talk.says(json!({"id":2,"method":"device.add","params":{"id":"0x1","name":"Desk","capabilities":["light@1"]}}), s(1));
    talk.events();
    health(&mut talk, "online");
    assert_eq!(shows(&mut talk, &full), news);
    assert_eq!(shows(&mut talk, &full), []);
}

#[test]
fn a_mouse_says_how_it_is_and_the_core_talks_to_it() {
    let capabilities = vec![CapabilityKind::Pointer, CapabilityKind::Battery];
    let mut talk = Talk(Session::new(Allowed { capabilities, hid: true, ..allowed() }, String::new(), Map::new(), s(0)));
    talk.sent();
    talk.says(json!({"id":1,"result":{"sdk":"0.1.0","capabilities":["pointer@1"]}}), s(0));
    talk.says(json!({"id":1,"method":"hid.list"}), s(0));
    talk.says(json!({"id":2,"method":"hid.request","params":{"device":"a","message":"11ff"}}), s(0));
    let message = msg::HexBytes(vec![0x11, 0xFF]);
    let asks = [Ask::HidList, Ask::HidRequest(msg::HidRequest { device: "a".into(), message })];
    assert_eq!(talk.events()[1..], asks.into_iter().zip(1..).map(|(ask, id)| Event::Asks { id, ask }).collect::<Vec<_>>());
    let add = json!({"id":3,"method":"device.add","params":{"id":"m","name":"Mouse","capabilities":["pointer@1","battery@1"]}});
    talk.says(add, s(0));
    talk.events();
    let device = || "com.example.lamp:m".parse().unwrap();
    let mut shown = |capability: &str, state: Value| {
        talk.says(json!({"method":"state.update","params":{"device":"m","capability":capability,"state":state}}), s(1));
        talk.events()
    };
    let state = Battery::new(Some(0), None).unwrap();
    assert_eq!(shown("battery@1", json!({"percent":0})), [Event::Battery { device: device(), state }]);
    let state = Pointer::new(Some(1600), None).unwrap();
    assert_eq!(shown("pointer@1", json!({"dpi":1600})), [Event::Pointer { device: device(), state }]);
    assert!(matches!(shown("battery@1", json!({"percent":101}))[..], [Event::Log { .. }]));
    assert!(matches!(shown("light@1", json!({"on":true}))[..], [Event::Log { .. }]), "it has no light");
}

fn with_plug() -> Talk {
    let capabilities = vec![CapabilityKind::Switch, CapabilityKind::Light];
    let mut talk = Talk(Session::new(Allowed { capabilities, ..allowed() }, String::new(), Map::new(), s(0)));
    talk.sent();
    talk.says(json!({"id":1,"result":{"sdk":"0.1.0","capabilities":["switch@1"]}}), s(0));
    for (id, capability) in [("p", "switch@1"), ("l", "light@1")] {
        talk.says(json!({"id":1,"method":"device.add","params":{"id":id,"name":"x","capabilities":[capability]}}), s(0));
    }
    talk.sent();
    talk.events();
    talk
}

#[test]
fn a_plug_is_only_ever_told_to_go_off() {
    let mut talk = with_plug();
    let plug: DeviceId = "com.example.lamp:p".parse().unwrap();
    let call = talk.0.switch_off(&plug, s(1)).unwrap();
    let sent = talk.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!((&sent[0]["method"], &sent[0]["params"]), (&json!("switch.off"), &json!({"device":"p"})));
    talk.says(json!({"id":call,"result":{}}), s(2));
    assert_eq!(talk.events(), [Event::Answered { call, result: Ok(()) }]);
    // Only for a device that declared it.
    for other in ["com.example.lamp:l", "com.example.lamp:q", "com.example.other:p"] {
        assert_eq!(talk.0.switch_off(&other.parse().unwrap(), s(2)).unwrap_err().code, code::OFFLINE, "{other}");
    }
    assert!(talk.sent().is_empty());
    for _ in 0..limits::REQUESTS_IN_FLIGHT {
        talk.0.switch_off(&plug, s(2)).unwrap();
    }
    assert!(talk.0.switch_off(&plug, s(2)).is_err(), "the usual limit");
}

#[test]
fn a_plug_says_how_it_is_and_nothing_more() {
    let mut talk = with_plug();
    for method in ["switch.on", "switch.off", "switch.set"] {
        talk.says(json!({"id":5,"method":method,"params":{"device":"p","on":true}}), s(1));
        assert_eq!((talk.refused(), talk.events()), (rpc::code::METHOD_NOT_FOUND, vec![]), "{method}");
    }
    let mut shown = |device: &str, state: Value| {
        talk.says(json!({"method":"state.update","params":{"device":device,"capability":"switch@1","state":state}}), s(1));
        talk.events()
    };
    let device: DeviceId = "com.example.lamp:p".parse().unwrap();
    let state = Switch::new(Some(true), Some(40), None).unwrap();
    assert_eq!(shown("p", json!({"on":true,"watts":40})), [Event::Switch { device, state }]);
    for wrong in [json!({"on":true,"set":false}), json!({"watts":100_001}), json!({"celsius":201})] {
        assert!(matches!(shown("p", wrong.clone())[..], [Event::Log { .. }]), "{wrong}");
    }
    assert!(matches!(shown("l", json!({"on":true}))[..], [Event::Log { .. }]), "a lamp is no plug");
}

#[test]
fn a_flood_gets_errors_first_and_then_the_door() {
    let mut talk = Talk::running();
    let flood = |talk: &mut Talk, second| {
        for i in 0..50 {
            talk.says(json!({"id":100 + i,"method":"device.add","params":{}}), s(second));
        }
        talk.sent().iter().filter(|m| m["error"]["code"] == code::NOT_ALLOWED).count()
    };
    for second in 1..=4 {
        assert_eq!(flood(&mut talk, second), 30);
        assert!(!talk.0.is_over());
    }
    flood(&mut talk, 5);
    assert_eq!(talk.events(), [Event::Over(Ending::BrokeRules)]);
}

#[test]
fn a_plugin_that_does_not_read_is_ended_before_it_fills_our_memory() {
    let mut talk = Talk::running();
    for i in 0..400 {
        talk.says(json!({"id":i,"method":"nothing","params":{}}), s(i / 20));
        assert!(talk.0.out.len() <= MOST_UNSENT);
    }
    assert_eq!(talk.events(), [Event::Over(Ending::Frozen)]);
}

#[test]
fn silence_ends_it() {
    let mut talk = Talk::new();
    talk.0.tick(s(9));
    assert_eq!(talk.events(), []);
    talk.0.tick(s(10));
    assert_eq!(talk.events(), [Event::Over(Ending::NeverReady)]);

    let mut talk = Talk::with_lamp();
    for second in 0..15 {
        talk.0.tick(s(second));
    }
    let call = talk.0.light(&lamp(), &on(), s(14)).unwrap();
    talk.0.tick(s(15));
    let events = talk.events();
    assert!(matches!(&events[..], [Event::Answered { call: c, result: Err(_) }, Event::Over(Ending::Frozen)] if *c == call));
}

#[test]
fn it_may_finish_its_work_before_it_stops() {
    let mut talk = Talk::with_lamp();
    talk.0.stop(s(1));
    let id = talk.sent()[0]["id"].clone();
    talk.says(json!({"id":id,"result":{}}), s(1));
    assert_eq!(talk.events(), []);
    assert!(talk.0.light(&lamp(), &on(), s(1)).is_err());
    talk.0.closed();
    assert_eq!(talk.events(), [Event::Over(Ending::Stopped)]);

    let mut talk = Talk::running();
    talk.0.stop(s(1));
    talk.0.tick(s(6));
    assert_eq!(talk.events(), [Event::Over(Ending::Stopped)], "five seconds, and then it has to go");
}

#[test]
fn before_hello_nothing_works_and_a_wrong_hello_ends_it() {
    let mut talk = Talk::new();
    talk.sent();
    talk.says(json!({"id":1,"method":"secret.get","params":{"name":"token"}}), s(1));
    assert_eq!((talk.refused(), talk.events()), (rpc::code::INVALID_REQUEST, vec![]));
    talk.says(json!({"id":1,"error":{"code":1,"message":"No network."}}), s(1));
    assert_eq!(talk.events(), [Event::Over(Ending::Refused("No network.".into()))]);
}

/// Somebody presses Save while the plugin is still starting with the old address.
#[test]
fn settings_that_change_before_hello_come_right_after_it() {
    let mut talk = Talk::new();
    talk.sent();
    let settings = json!({ "address": "192.0.2.1" });
    talk.0.settings_changed(settings.as_object().unwrap().clone());
    assert!(talk.sent().is_empty());
    talk.says(json!({"id":1,"result":{"sdk":"0.1.0","capabilities":["light@1"]}}), s(0));
    let sent = talk.sent();
    assert_eq!((sent.len(), &sent[0]["method"], &sent[0]["params"]["settings"]), (1, &json!("settings.changed"), &settings));
}

#[test]
fn an_endless_line_ends_it() {
    let mut talk = Talk::running();
    talk.0.received(&vec![b'x'; line::MAX_LINE + 1], s(1));
    assert_eq!(talk.events(), [Event::Over(Ending::Unreadable(line::LineError::TooLong))]);
}

fn anything() -> impl Strategy<Value = Value> {
    let id = prop_oneof![0..12u64, Just(u64::MAX)];
    let method = prop::sample::select(
        ToHost::ALL.iter().map(|m| m.as_str()).chain(["fan.set", "ping", "device.command"]).collect::<Vec<_>>(),
    );
    let device = prop::sample::select(vec!["0x1", "0x2", "", "two words"]);
    let params = (device, any::<bool>()).prop_map(|(d, on)| {
        json!({"id":d,"device":d,"name":"token","value":"abcdef","capabilities":["light@1"],"capability":"light@1",
            "state":{"on":on},"level":"info","text":"abcdef","event":"e","title":"t"})
    });
    (id, method, params, 0..4u8).prop_map(|(id, method, params, shape)| match shape {
        0 => json!({"id":id,"method":method,"params":params}),
        1 => json!({"method":method,"params":params}),
        2 => json!({"id":id,"result":{"sdk":"1","capabilities":["light@1"]}}),
        _ => json!({"id":id,"error":{"code":1,"message":"abcdef"}}),
    })
}

proptest! {
    /// Whatever a plugin says, the host keeps its side: one ending and it is the last word, every call is answered
    /// once, and every device carries the plugin's name.
    #[test]
    fn the_host_keeps_its_word(steps in prop::collection::vec((anything(), 0..3000u64, 0..6u8), 1..80)) {
        let (mut talk, mut now, mut open, mut over) = (Talk::new(), s(0), BTreeSet::new(), false);
        for (message, wait, act) in steps {
            now += Moment::from_millis(wait);
            talk.0.tick(now);
            match act {
                0 => if let Ok(call) = talk.0.light(&lamp(), &on(), now) { open.insert(call); },
                1 => if let Ok(call) = talk.0.discover(now) { open.insert(call); },
                2 if wait < 60 => talk.0.stop(now),
                _ => talk.says(message, now),
            }
            for event in talk.events() {
                prop_assert!(!over, "{event:?} after the end");
                match event {
                    Event::Over(_) => over = true,
                    Event::Answered { call, .. } => prop_assert!(open.remove(&call), "answered twice"),
                    Event::Added { device, .. } | Event::Light { device, .. } => prop_assert_eq!(device.plugin().as_str(), "com.example.lamp"),
                    Event::Asks { id, .. } => talk.0.answer(id, Ok(json!({}))),
                    _ => {}
                }
            }
            prop_assert_eq!(talk.0.is_over(), over);
            prop_assert!(over || talk.0.wake_at().is_some());
        }
        talk.0.closed();
        for event in talk.events() {
            if let Event::Answered { call, .. } = event { open.remove(&call); }
        }
        prop_assert!(open.is_empty(), "left waiting: {open:?}");
    }
}
