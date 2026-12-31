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

fn every_lamp(set: LightSet) -> SceneLamps {
    SceneLamps { all: Some(set), ..SceneLamps::default() }
}

#[test]
fn a_scene_ends_hand_changes_and_says_who_set_the_lamp() {
    let mut room = Room::new();
    room.wish(dim(20));
    room.next();
    room.arrived();
    assert_eq!(room.hub.start_scene("Work", &every_lamp(dim(80))), []);
    assert_eq!(room.next(), Some(json!({ "brightness": 80 })));
    room.arrived();
    assert_eq!((room.device().by, room.device().by_hand), (Some(By::Scene("Work".into())), false));
    room.wish(dim(30));
    assert_eq!((room.device().by, room.device().by_hand), (Some(By::App), true));
}

#[test]
fn a_lamp_that_was_away_is_not_changed_by_the_scene_later() {
    let mut room = Room::new();
    room.hub.start_scene("Old", &every_lamp(dim(10)));
    room.next();
    room.arrived();
    room.health(HealthState::Offline);
    let skipped = room.hub.start_scene("Work", &every_lamp(dim(80)));
    let why = "It isn't answering.".to_owned();
    assert_eq!(skipped, [Skipped::Lamp { device: lamp(1), name: Some("Desk".into()), why }]);
    room.online();
    room.shows(json!({ "on": true, "brightness": 50 }));
    assert_eq!((room.next(), room.device().by), (None, None), "neither the old scene nor the new one");
}

#[test]
fn a_scene_names_what_isn_t_there_and_leaves_plugs_and_appliances_alone() {
    use CapabilityKind::{Appliance, Light, Switch};
    let mut room = Room::new();
    for (n, capabilities) in [(2, vec![Light, Switch]), (3, vec![Light, Appliance]), (4, vec![Switch])] {
        room.heard(Event::Added { device: lamp(n), name: format!("Thing {n}"), model: None, capabilities });
        room.heard(Event::Health { device: lamp(n), state: HealthState::Online, reason: None });
    }
    // For every lamp: the others aren't lamps, and nobody has to hear about them.
    assert_eq!(room.hub.start_scene("Away", &every_lamp(set(json!({ "on": false })))), []);
    assert_eq!(room.next(), Some(json!({ "on": false })));
    assert_eq!(room.next(), None);

    // By name: they are refused, and so is one nobody knows. An empty entry says nothing.
    let on = set(json!({ "on": true }));
    let own =
        [(lamp(2), on.clone()), (lamp(3), on.clone()), (lamp(4), on.clone()), (lamp(5), on), (lamp(6), LightSet::default())];
    let skipped = room.hub.start_scene("On", &SceneLamps { all: None, own: own.into() });
    let named: Vec<_> = skipped
        .iter()
        .map(|skipped| match skipped {
            Skipped::Lamp { device, name, why } => (device.clone(), name.is_some(), why.as_str()),
            other => panic!("{other:?}"),
        })
        .collect();
    let only = "A scene only sets lamps.";
    assert_eq!(named, [(lamp(2), true, only), (lamp(3), true, only), (lamp(4), true, only), (lamp(5), false, "It isn't there.")]);
    assert_eq!(room.next(), None);
}

#[test]
fn a_lamp_s_own_setting_goes_before_the_one_for_all() {
    let mut room = Room::new();
    let lamps = SceneLamps { own: [(lamp(1), dim(5))].into(), ..every_lamp(dim(80)) };
    room.hub.start_scene("Work", &lamps);
    assert_eq!(room.next(), Some(json!({ "brightness": 5 })));
    room.arrived();
    // And an empty one of its own leaves it as it is.
    let lamps = SceneLamps { own: [(lamp(1), LightSet::default())].into(), ..every_lamp(dim(80)) };
    assert_eq!(room.hub.start_scene("Rest", &lamps), []);
    assert_eq!((room.next(), room.device().by), (None, None));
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
fn a_lamp_that_was_changed_while_away_stays_so_and_gets_what_it_is_still_owed() {
    let mut room = Room::new();
    room.wish(set(json!({ "brightness": 20, "kelvin": 2700 })));
    room.next();
    room.arrived();
    room.health(HealthState::Offline);
    room.wish(set(json!({ "color": "#00FF00" })));
    assert_eq!(room.next(), None);
    room.now = S(100);
    room.online();
    assert_eq!(room.next(), None, "it reads before it writes");
    // Somebody dimmed it in its own app. The colour it never got is still to come.
    room.shows(json!({ "on": true, "brightness": 100, "kelvin": 2700 }));
    assert_eq!(room.next(), Some(json!({ "color": "#00FF00" })));
    room.arrived();
    assert_eq!(room.device().wanted.brightness.map(|b| b.get()), Some(100));
    room.hub.give_back(&lamp(1)).unwrap();
    assert_eq!((room.device().by, room.next()), (None, None), "nobody else asks, so it stays as it is");
}

#[test]
fn a_change_in_another_app_while_away_gives_way_to_the_scene_when_given_back() {
    let mut room = Room::new();
    room.hub.start_scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    room.health(HealthState::Offline);
    room.online();
    room.shows(json!({ "on": false, "brightness": 80, "color": "#FF0000" }));
    assert_eq!((room.device().by, room.next()), (Some(By::Outside), None));
    room.hub.give_back(&lamp(1)).unwrap();
    // The scene says nothing about on or off, so only nobody is left for that.
    assert_eq!((room.device().by, room.next()), (Some(By::Scene("Work".into())), None));
}

#[test]
fn rounding_is_no_change_by_hand() {
    let mut room = Room::new();
    room.shows(json!({ "on": true, "brightness": 50, "kelvin": 3000 }));
    // From red to white was a change. Out of the way with it.
    room.hub.give_back(&lamp(1)).unwrap();
    room.health(HealthState::Offline);
    room.online();
    room.shows(json!({ "on": true, "brightness": 51, "kelvin": 3040 }));
    assert_eq!((room.device().by, room.next()), (None, None));
}

#[test]
fn a_lamp_that_flaps_is_not_flooded() {
    let mut room = Room::new();
    room.wish(dim(20));
    let mut sent = 0;
    for second in 2..102 {
        room.now = S(second);
        if let Some(change) = room.hub.next_change(room.now) {
            sent += 1;
            room.hub.done(&change, &Went::Wrong(gone()), room.now);
        }
        room.health(HealthState::Offline);
        room.online();
        // It never takes it.
        room.shows(json!({ "on": true, "brightness": 50, "color": "#FF0000" }));
    }
    assert!((2..=8).contains(&sent), "{sent} in 100 seconds");
    // A person doesn't wait for that.
    room.wish(dim(30));
    assert_eq!(room.next(), Some(json!({ "brightness": 30 })));
}

#[test]
fn a_lamp_that_says_nothing_after_coming_back_is_told_a_little_later() {
    let mut room = Room::new();
    room.wish(dim(20));
    room.next();
    room.arrived();
    room.health(HealthState::Offline);
    room.now = S(100);
    room.online();
    assert_eq!(room.next(), None);
    room.now = room.hub.wake_at(room.now).unwrap();
    assert_eq!(room.next(), Some(json!({ "brightness": 20 })));
}

#[test]
fn late_first_words_don_t_override_what_was_asked_meanwhile() {
    let mut room = Room::new();
    room.health(HealthState::Offline);
    room.online();
    room.now = room.hub.wake_at(room.now).unwrap();
    assert_eq!(room.next(), None, "nothing was asked of it");
    room.wish(dim(20));
    // Not what it showed before it went, and no newer than the wish as far as anybody can tell.
    room.shows(json!({ "on": true, "brightness": 70, "color": "#FF0000" }));
    assert_eq!((room.device().by, room.next()), (Some(By::App), Some(json!({ "brightness": 20 }))));
    room.arrived();
    // From then on a change in its own app counts again.
    room.now += S(60);
    room.shows(json!({ "on": true, "brightness": 90, "color": "#FF0000" }));
    assert_eq!(room.device().by, Some(By::Outside));
}

#[test]
fn a_restart_keeps_who_is_in_control_and_what_was_changed_meanwhile_stays() {
    let mut room = Room::new();
    room.hub.start_scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    let file = room.hub.kept();

    // At 15 it was changed in its own app while the core was away.
    for (shows, by) in [(80, By::Scene("Work".into())), (15, By::Outside)] {
        let mut again = Room { hub: Hub::default(), now: S(1) };
        again.hub.restore(Saved::read(file.clone()).unwrap());
        again.hub.add_plugin(plugin(), "Lamps".into());
        again.hub.plugin_state(&plugin(), State::Running { since: S(1) });
        again.add();
        assert_eq!(again.device().light, LightState::default(), "it hasn't said anything yet");
        again.online();
        assert_eq!(again.next(), None);
        again.shows(json!({ "on": true, "brightness": shows, "color": "#FF0000" }));
        assert_eq!((again.device().by, again.next()), (Some(by), None));
        again.hub.give_back(&lamp(1)).unwrap();
        assert_eq!(again.device().by, Some(By::Scene("Work".into())));
        assert_eq!(again.next(), (shows != 80).then(|| json!({ "brightness": 80 })));
    }
}

#[test]
fn what_a_rule_gave_back_does_not_hide_beneath_a_scene() {
    let mut room = Room::new();
    let before = room.device().light;
    room.hub.control().pick_scene("Work", [(lamp(1), Want { brightness: Some(80.try_into().unwrap()), ..Want::default() })]);
    assert!(room.hub.rest_on(&lamp(1), &before));
    room.next();
    room.arrived();
    room.hub.control().end(&Source::Scene("Work".into()));
    assert_eq!(room.device().wanted.brightness, None, "the scene was deleted, and nothing old comes out");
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
    room.shows(json!({ "on": true, "brightness": 50, "color": "#FF0000" }));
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
