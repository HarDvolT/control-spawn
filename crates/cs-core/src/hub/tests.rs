use proptest::prelude::*;
use serde_json::json;

use super::*;

const S: fn(u64) -> Duration = Duration::from_secs;

fn plugin() -> PluginId {
    "com.example.lamp".parse().unwrap()
}
fn lamp(n: u8) -> DeviceId {
    plugin().device(&n.to_string()).unwrap()
}
fn light(json: serde_json::Value) -> LightState {
    serde_json::from_value(json).unwrap()
}
fn set(json: serde_json::Value) -> LightSet {
    serde_json::from_value(json).unwrap()
}
fn dim(percent: u8) -> LightSet {
    set(json!({ "brightness": percent }))
}

/// A hub with one lamp that is on, at half brightness and red.
struct Room {
    hub: Hub,
    now: Moment,
}

impl Room {
    fn new() -> Self {
        let mut room = Self { hub: Hub::default(), now: S(1) };
        room.hub.add_plugin(plugin(), "Lamps".into());
        room.hub.plugin_state(&plugin(), State::Running { since: S(1) });
        room.add();
        room.online();
        room.shows(json!({ "on": true, "brightness": 50, "color": "#FF0000" }));
        room
    }
    fn heard(&mut self, event: Event) {
        self.hub.heard(event, self.now);
    }
    fn add(&mut self) {
        let capabilities = vec![CapabilityKind::Light];
        self.heard(Event::Added { device: lamp(1), name: "Desk".into(), model: None, capabilities });
    }
    fn health(&mut self, state: HealthState) {
        self.heard(Event::Health { device: lamp(1), state, reason: None });
    }
    fn online(&mut self) {
        self.health(HealthState::Online);
    }
    fn shows(&mut self, state: serde_json::Value) {
        self.heard(Event::Light { device: lamp(1), state: light(state) });
    }
    fn wish(&mut self, set: LightSet) {
        self.hub.set(&lamp(1), &set).unwrap();
    }
    /// What goes out now. It is still on its way.
    fn next(&mut self) -> Option<serde_json::Value> {
        self.hub.next_change(self.now).map(|change| json!(change.set))
    }
    fn arrived(&mut self) {
        let change = Change { device: lamp(1), set: dim(1) };
        self.hub.done(&change, &Went::Well, self.now);
    }
    fn device(&self) -> wire::Device {
        self.hub.snapshot().devices[0].clone()
    }
}

#[test]
fn nothing_is_sent_that_nobody_asked_for() {
    let mut room = Room::new();
    assert_eq!(room.next(), None);
    let device = room.device();
    assert_eq!((device.health, device.by, device.by_hand), (Health::Online, None, false));
    assert_eq!(device.light.brightness.unwrap().get(), 50);
}

#[test]
fn a_slider_sends_one_step_at_a_time_and_always_the_last() {
    let mut room = Room::new();
    room.wish(dim(1));
    assert_eq!(room.next(), Some(json!({ "brightness": 1 })));
    for percent in 2..=90 {
        room.wish(dim(percent));
        assert_eq!(room.next(), None, "one is on its way");
    }
    room.arrived();
    assert_eq!(room.next(), Some(json!({ "brightness": 90 })));
    room.arrived();
    assert_eq!(room.next(), None);
    assert_eq!((room.device().by, room.device().by_hand), (Some(By::App), true));
}

#[test]
fn giving_back_shows_the_scene_and_sends_only_the_difference() {
    let mut room = Room::new();
    let scene = Want { on: Some(true), brightness: Some(80.try_into().unwrap()), tone: None };
    room.hub.control().pick_scene("Work", [(lamp(1), scene)]);
    assert_eq!(room.next(), Some(json!({ "on": true, "brightness": 80 })));
    room.arrived();
    room.wish(dim(20));
    assert_eq!(room.next(), Some(json!({ "brightness": 20 })));
    room.arrived();
    room.hub.give_back(&lamp(1)).unwrap();
    assert_eq!(room.next(), Some(json!({ "brightness": 80 })));
    assert_eq!(room.device().by, Some(By::Scene("Work".into())));
}

#[test]
fn a_lamp_that_is_off_gets_the_rest_when_it_goes_on() {
    let mut room = Room::new();
    room.wish(set(json!({ "on": false })));
    assert_eq!(room.next(), Some(json!({ "on": false })));
    room.arrived();
    room.wish(set(json!({ "color": "#0000FF" })));
    assert_eq!(room.next(), None);
    room.wish(set(json!({ "on": true })));
    assert_eq!(room.next(), Some(json!({ "on": true, "color": "#0000FF" })));
}

#[test]
fn a_change_in_another_app_counts_as_by_hand_and_is_not_undone() {
    let mut room = Room::new();
    room.hub.control().pick_scene("Work", [(lamp(1), Want { brightness: Some(80.try_into().unwrap()), ..Want::default() })]);
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    assert_eq!(room.device().by, Some(By::Scene("Work".into())), "our own change isn't somebody else's");
    room.now = S(60);
    room.shows(json!({ "on": true, "brightness": 10, "color": "#FF0000" }));
    assert_eq!((room.device().by, room.next()), (Some(By::Outside), None));
    room.hub.give_back(&lamp(1)).unwrap();
    assert_eq!(room.next(), Some(json!({ "brightness": 80 })));
}

#[test]
fn a_late_word_about_our_own_change_is_not_by_hand() {
    let mut room = Room::new();
    room.wish(dim(20));
    room.next();
    room.shows(json!({ "on": true, "brightness": 35, "color": "#FF0000" }));
    room.arrived();
    room.now += S(2);
    room.shows(json!({ "on": true, "brightness": 21, "color": "#FF0000" }));
    assert_eq!((room.device().by, room.next()), (Some(By::App), None));
}

#[test]
fn a_lamp_that_comes_back_is_told_everything_again() {
    let mut room = Room::new();
    room.wish(set(json!({ "brightness": 20, "kelvin": 2700 })));
    room.next();
    room.arrived();
    room.health(HealthState::Offline);
    room.wish(set(json!({ "color": "#00FF00" })));
    assert_eq!(room.next(), None);
    room.now = S(100);
    room.online();
    // It lost power, and shows what it shows then.
    room.shows(json!({ "on": true, "brightness": 100, "kelvin": 4000 }));
    assert_eq!(room.next(), Some(json!({ "brightness": 20, "color": "#00FF00" })));
    assert_eq!(room.device().by, Some(By::App));
}

#[test]
fn no_room_means_a_little_later_and_no_means_no() {
    let mut room = Room::new();
    room.wish(dim(20));
    let change = room.hub.next_change(room.now).unwrap();
    room.hub.done(&change, &Went::NoRoom, room.now);
    assert_eq!(room.next(), None);
    room.now = room.hub.wake_at(room.now).unwrap();
    let change = room.hub.next_change(room.now).unwrap();
    room.hub.done(&change, &Went::Wrong(gone()), room.now);
    assert_eq!((room.next(), room.hub.wake_at(room.now)), (None, None));
}

#[test]
fn when_a_plugin_stops_its_lamps_say_why_and_come_back() {
    let mut room = Room::new();
    room.wish(dim(20));
    room.next();
    room.hub.plugin_trouble(&plugin(), "It stopped answering.".into());
    room.hub.plugin_state(&plugin(), State::Failed { retry_at: S(9) });
    let device = room.device();
    assert_eq!((device.health, device.reason.as_deref()), (Health::Offline, Some("Lamps is starting again.")));
    assert_eq!(room.hub.snapshot().plugins[0].state, PluginState::Restarting);
    room.wish(dim(30));
    assert_eq!(room.next(), None);
    room.hub.plugin_state(&plugin(), State::Running { since: S(10) });
    assert_eq!(room.hub.snapshot().plugins[0].why, None);
    room.add();
    assert_eq!(room.next(), None, "found, but it hasn't said that it is there");
    room.online();
    assert_eq!(room.next(), Some(json!({ "brightness": 30 })));
}

#[test]
fn unknown_devices_and_other_kinds_are_refused() {
    let mut room = Room::new();
    assert_eq!(room.hub.set(&lamp(2), &dim(5)).unwrap_err().code, code::OFFLINE);
    assert_eq!(room.hub.give_back(&lamp(2)).unwrap_err().code, code::OFFLINE);
    let capabilities = vec![CapabilityKind::Network];
    room.heard(Event::Added { device: lamp(2), name: "Router".into(), model: None, capabilities });
    assert_eq!(room.hub.set(&lamp(2), &dim(5)).unwrap_err().code, code::NOT_ALLOWED);
    room.heard(Event::Removed(lamp(2)));
    assert_eq!(room.hub.snapshot().devices.len(), 1);
}

#[test]
fn a_snapshot_comes_only_after_a_change() {
    let mut room = Room::new();
    assert!(room.hub.news().is_some());
    assert!(room.hub.news().is_none());
    room.heard(Event::Ready { sdk: "0.1.0".into() });
    assert!(room.hub.news().is_none());
}

#[derive(Debug, Clone)]
enum Step {
    Wish(LightState),
    GiveBack,
    Arrive(bool),
    Outage,
    Wait(u64),
}

fn step() -> impl Strategy<Value = Step> {
    let brightness = prop::option::of((1..=100u8).prop_map(|b| b.try_into().unwrap()));
    let white = prop::option::of((1700..=6500u16).prop_map(|k| k.try_into().unwrap()));
    prop_oneof![
        4 => (prop::option::of(any::<bool>()), brightness, white)
            .prop_map(|(on, brightness, kelvin)| Step::Wish(LightState { on, brightness, color: None, kelvin })),
        1 => Just(Step::GiveBack),
        4 => any::<bool>().prop_map(Step::Arrive),
        1 => Just(Step::Outage),
        1 => (0..20u64).prop_map(Step::Wait),
    ]
}

proptest! {
    /// Whatever happens in between, a lamp that does what it is told ends up with the last wish.
    #[test]
    fn a_lamp_always_ends_up_with_the_last_wish(steps in prop::collection::vec(step(), 0..60), last in 1..=100u8) {
        let mut room = Room::new();
        let mut real = room.device().light;
        let mut going = None;
        let mut act = |room: &mut Room, step: Step, going: &mut Option<Change>| {
            match step {
                Step::Wish(state) => room.wish(LightSet::new(state).unwrap()),
                Step::GiveBack => room.hub.give_back(&lamp(1)).unwrap(),
                Step::Arrive(room_for_it) => if let Some(change) = going.take() {
                    if room_for_it {
                        let set = change.set.get().clone();
                        real.on = set.on.or(real.on);
                        real.brightness = set.brightness.or(real.brightness);
                        if set.kelvin.is_some() {
                            (real.color, real.kelvin) = (None, set.kelvin);
                        }
                        room.hub.done(&change, &Went::Well, room.now);
                        room.heard(Event::Light { device: lamp(1), state: real.clone() });
                    } else {
                        room.hub.done(&change, &Went::NoRoom, room.now);
                    }
                },
                Step::Outage => {
                    if let Some(change) = going.take() {
                        room.hub.done(&change, &Went::Wrong(gone()), room.now);
                    }
                    room.health(HealthState::Offline);
                    room.online();
                    room.heard(Event::Light { device: lamp(1), state: real.clone() });
                }
                Step::Wait(seconds) => room.now += S(seconds),
            }
            if going.is_none() {
                *going = room.hub.next_change(room.now);
                prop_assert!(going.is_none() || room.hub.next_change(room.now).is_none());
            }
            Ok(())
        };
        for step in steps {
            act(&mut room, step, &mut going)?;
        }
        act(&mut room, Step::Wish(light(json!({ "on": true, "brightness": last }))), &mut going)?;
        for _ in 0..4 {
            act(&mut room, Step::Arrive(true), &mut going)?;
            act(&mut room, Step::Wait(1), &mut going)?;
        }
        prop_assert_eq!(going, None);
        let shown = room.device().light;
        prop_assert_eq!((shown.on, shown.brightness.map(|b| b.get())), (Some(true), Some(last)));
    }
}
