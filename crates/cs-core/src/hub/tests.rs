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
        self.hub.set(&lamp(1), &set, self.now).unwrap();
    }
    fn scene(&mut self, name: &str, lamps: &SceneLamps) -> Vec<Skipped> {
        self.hub.start_scene(name, lamps, self.now)
    }
    fn give_back(&mut self) {
        self.hub.give_back(&lamp(1), self.now).unwrap();
    }
    /// Stops answering, and is found again this much later. It hasn't said yet what it shows.
    fn away_for(&mut self, seconds: u64) {
        self.health(HealthState::Offline);
        self.now += S(seconds);
        self.online();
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
    room.give_back();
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
    assert_eq!(room.scene("Work", &every_lamp(dim(80))), []);
    assert_eq!(room.next(), Some(json!({ "brightness": 80 })));
    room.arrived();
    assert_eq!((room.device().by, room.device().by_hand), (Some(By::Scene("Work".into())), false));
    room.wish(dim(30));
    assert_eq!((room.device().by, room.device().by_hand), (Some(By::App), true));
}

#[test]
fn a_lamp_that_was_away_is_not_changed_by_the_scene_later() {
    let mut room = Room::new();
    room.scene("Old", &every_lamp(dim(10)));
    room.next();
    room.arrived();
    room.health(HealthState::Offline);
    let skipped = room.scene("Work", &every_lamp(dim(80)));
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
    assert_eq!(room.scene("Away", &every_lamp(set(json!({ "on": false })))), []);
    assert_eq!(room.next(), Some(json!({ "on": false })));
    assert_eq!(room.next(), None);

    // By name: they are refused, and so is one nobody knows. An empty entry says nothing.
    let on = set(json!({ "on": true }));
    let own =
        [(lamp(2), on.clone()), (lamp(3), on.clone()), (lamp(4), on.clone()), (lamp(5), on), (lamp(6), LightSet::default())];
    let skipped = room.scene("On", &SceneLamps { all: None, own: own.into() });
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
    room.scene("Work", &lamps);
    assert_eq!(room.next(), Some(json!({ "brightness": 5 })));
    room.arrived();
    // And an empty one of its own leaves it as it is.
    let lamps = SceneLamps { own: [(lamp(1), LightSet::default())].into(), ..every_lamp(dim(80)) };
    assert_eq!(room.scene("Rest", &lamps), []);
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
    room.give_back();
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
fn a_lamp_that_lost_its_power_and_forgot_stays_as_it_comes_back() {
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
    assert_eq!(room.next(), None);
    let device = room.device();
    assert_eq!((device.by, device.wanted.brightness.map(|b| b.get())), (Some(By::Outside), Some(100)));
}

/// The lamp as it is in [`Room::new`].
fn as_before() -> serde_json::Value {
    json!({ "on": true, "brightness": 50, "color": "#FF0000" })
}

#[test]
fn the_wall_switch_gives_light_although_the_night_scene_says_off() {
    let mut room = Room::new();
    room.scene("Night", &every_lamp(set(json!({ "on": false }))));
    assert_eq!(room.next(), Some(json!({ "on": false })));
    room.arrived();
    room.shows(json!({ "on": false, "brightness": 50, "color": "#FF0000" }));
    room.now = S(100);
    room.away_for(5);
    assert_eq!(room.next(), None, "it hasn't said anything yet");
    room.shows(as_before());
    assert_eq!(room.next(), None);
    let device = room.device();
    assert_eq!((device.wanted.on, device.by, device.by_hand), (Some(true), Some(By::Outside), true));
}

#[test]
fn a_lamp_turned_off_elsewhere_while_away_stays_off() {
    let mut room = Room::new();
    room.scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    room.away_for(3600);
    room.shows(json!({ "on": false, "brightness": 80, "color": "#FF0000" }));
    assert_eq!(room.next(), None);
    assert_eq!((room.device().wanted.on, room.device().by), (Some(false), Some(By::Outside)));
}

#[test]
fn a_lamp_that_comes_back_unchanged_is_sent_nothing() {
    let mut room = Room::new();
    room.scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    let after = json!({ "on": true, "brightness": 80, "color": "#FF0000" });
    room.shows(after.clone());
    room.away_for(3600);
    assert_eq!(room.next(), None);
    assert_eq!(room.device().light, light(after.clone()), "what was known, not a blank");
    room.shows(after);
    assert_eq!((room.next(), room.device().by), (None, Some(By::Scene("Work".into()))));
}

#[test]
fn a_wish_that_waits_is_sent_if_it_is_young_when_the_lamp_speaks() {
    for (age, sent) in [(4, true), (6, true), (10, true), (60, true), (61, false), (3600, false)] {
        let mut room = Room::new();
        room.health(HealthState::Offline);
        room.wish(dim(20));
        room.now += S(1);
        room.online();
        room.now += S(age - 1);
        // However long it is silent, nothing goes out.
        assert_eq!(room.next(), None, "{age}");
        assert_eq!(room.device().light.brightness.map(|b| b.get()), Some(50), "{age}");
        room.shows(as_before());
        assert_eq!(room.next(), sent.then(|| json!({ "brightness": 20 })), "{age}");
        let device = room.device();
        assert_eq!(device.wanted.brightness.map(|b| b.get()), sent.then_some(20), "{age}");
        assert_eq!(device.by, sent.then_some(By::App), "{age}");
        // And it doesn't come up later either.
        room.arrived();
        room.now += S(120);
        room.shows(json!({ "on": true, "brightness": 50, "color": "#0000FF" }));
        assert_eq!(room.next(), None, "{age}");
    }
}

#[test]
fn a_click_after_the_lamp_is_back_is_sent_before_it_speaks() {
    let mut room = Room::new();
    room.scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    room.health(HealthState::Offline);
    room.wish(set(json!({ "color": "#0000FF" })));
    room.now += S(100);
    room.online();
    // The same value as it was told before it left.
    room.wish(dim(80));
    assert_eq!(room.next(), Some(json!({ "brightness": 80 })));
    room.arrived();
    assert_eq!(room.next(), None, "the old colour still waits");
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    assert_eq!((room.next(), room.device().wanted.color), (None, None), "and it is too old");
}

#[test]
fn a_click_that_hasn_t_gone_out_beats_the_lamp_s_first_words() {
    let mut room = Room::new();
    room.away_for(5);
    room.wish(dim(20));
    room.shows(json!({ "on": true, "brightness": 70, "color": "#FF0000" }));
    assert_eq!((room.next(), room.device().by), (Some(json!({ "brightness": 20 })), Some(By::App)));
}

#[test]
fn a_change_taken_back_while_the_lamp_is_away_reaches_it() {
    let mut room = Room::new();
    let (asked, shown) = (room.hub.asked_of(&lamp(1)), room.hub.values(&lamp(1)).1);
    room.wish(dim(20));
    room.next().unwrap();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 20, "color": "#FF0000" }));
    room.health(HealthState::Offline);
    room.hub.put_back(&lamp(1), asked, shown, room.now);
    room.online();
    room.shows(json!({ "on": true, "brightness": 20, "color": "#FF0000" }));
    assert_eq!(room.next(), Some(json!({ "brightness": 50 })));
}

#[test]
fn after_the_rules_a_lamp_gets_back_only_what_still_shows_theirs() {
    // The rule set 20, over 50. Another value came from somebody else.
    for (brightness, sent) in [(20, true), (70, false)] {
        let mut room = Room::new();
        room.hub.control().start_rule("r", [(lamp(1), want(dim(20).get()))]);
        room.next().unwrap();
        room.arrived();
        room.shows(json!({ "on": true, "brightness": 20, "color": "#FF0000" }));
        room.health(HealthState::Offline);
        room.hub.control().end_rule("r");
        let (before, set) = (light(json!({ "brightness": 50 })), light(json!({ "brightness": 20 })));
        let rest = |room: &mut Room| room.hub.rest_on(&lamp(1), &before, &set, room.now);
        assert!(!rest(&mut room), "it is away");
        room.online();
        assert!(!rest(&mut room), "it hasn't said anything yet");
        room.shows(json!({ "on": true, "brightness": brightness, "color": "#FF0000" }));
        assert!(rest(&mut room));
        assert_eq!(room.next(), sent.then(|| json!({ "brightness": 50 })), "{brightness}");
    }
}

#[test]
fn what_a_lamp_says_before_it_counts_as_back_is_believed_too() {
    let mut room = Room::new();
    room.scene("Night", &every_lamp(set(json!({ "on": false }))));
    room.next();
    room.arrived();
    room.shows(json!({ "on": false, "brightness": 50, "color": "#FF0000" }));
    room.health(HealthState::Offline);
    room.shows(as_before());
    assert_eq!(room.device().light.on, Some(true));
    room.online();
    assert_eq!((room.next(), room.device().by), (None, Some(By::Outside)));
}

#[test]
fn only_online_and_slow_count_as_there() {
    for away in [HealthState::Offline, HealthState::NeedsSetup, HealthState::Unsupported] {
        let mut room = Room::new();
        room.health(away);
        room.wish(dim(20));
        room.health(HealthState::Slow);
        assert_eq!(room.next(), None, "{away:?}");
    }
    let mut room = Room::new();
    room.health(HealthState::Slow);
    room.wish(dim(20));
    assert_eq!(room.next(), Some(json!({ "brightness": 20 })));
}

#[test]
fn leaving_again_before_it_spoke_keeps_the_old_picture() {
    let mut room = Room::new();
    room.away_for(5);
    room.away_for(5);
    room.shows(json!({ "on": false, "brightness": 50, "color": "#FF0000" }));
    assert_eq!((room.next(), room.device().by), (None, Some(By::Outside)));
}

#[test]
fn a_crash_in_the_middle_of_a_change() {
    // Whether it arrived is only known from what the lamp says, and how long it took.
    for (arrived, seconds, sent) in [(false, 8, true), (true, 8, false), (false, 100, false)] {
        let mut room = Room::new();
        room.wish(dim(20));
        let change = room.hub.next_change(room.now).unwrap();
        room.hub.plugin_state(&plugin(), State::Failed { retry_at: S(9) });
        room.hub.done(&change, &Went::Wrong(gone()), room.now);
        room.now += S(seconds);
        room.hub.plugin_state(&plugin(), State::Running { since: room.now });
        room.add();
        room.online();
        assert_eq!(room.next(), None);
        let brightness = if arrived { 20 } else { 50 };
        room.shows(json!({ "on": true, "brightness": brightness, "color": "#FF0000" }));
        assert_eq!(room.next(), sent.then(|| json!({ "brightness": 20 })), "{arrived} {seconds}");
        let wanted = room.device().wanted.brightness.map(|b| b.get());
        assert_eq!(wanted, (arrived || sent).then_some(20), "{arrived} {seconds}");
    }
}

/// The core starts again with what `control.json` held, and finds the lamp. It hasn't said yet what it shows.
fn restarted(file: serde_json::Value) -> Room {
    let mut room = Room { hub: Hub::default(), now: S(1) };
    room.hub.restore(Saved::read(file).unwrap());
    room.hub.add_plugin(plugin(), "Lamps".into());
    room.hub.plugin_state(&plugin(), State::Running { since: S(1) });
    room.add();
    room.online();
    room
}

#[test]
fn a_restart_keeps_who_is_in_control_and_what_was_changed_meanwhile_stays() {
    let mut room = Room::new();
    room.scene("Work", &every_lamp(dim(80)));
    room.next();
    room.arrived();
    room.shows(json!({ "on": true, "brightness": 80, "color": "#FF0000" }));
    let file = room.hub.kept();

    // At 15 it was changed in its own app while the core was away.
    for (shows, by) in [(80, By::Scene("Work".into())), (15, By::Outside)] {
        let mut again = restarted(file.clone());
        assert_eq!(again.device().light, LightState::default(), "it hasn't said anything yet");
        assert_eq!(again.next(), None);
        again.shows(json!({ "on": true, "brightness": shows, "color": "#FF0000" }));
        assert_eq!((again.device().by, again.next()), (Some(by), None));
        again.give_back();
        assert_eq!(again.device().by, Some(By::Scene("Work".into())));
        assert_eq!(again.next(), (shows != 80).then(|| json!({ "brightness": 80 })));
    }
}

#[test]
fn a_wish_that_never_arrived_is_old_after_a_restart() {
    let mut room = Room::new();
    room.wish(dim(20));
    let file = room.hub.kept();
    // However quick the restart was. Whether it did arrive is only known from what the lamp says.
    for (shows, wanted) in [(50, None), (20, Some(20)), (70, Some(70))] {
        let mut again = restarted(file.clone());
        again.shows(json!({ "on": true, "brightness": shows, "color": "#FF0000" }));
        assert_eq!(again.next(), None, "{shows}");
        assert_eq!(again.device().wanted.brightness.map(|b| b.get()), wanted, "{shows}");
    }
}

#[test]
fn a_click_before_the_lamp_has_spoken_after_a_restart_is_sent() {
    let mut room = Room::new();
    room.wish(set(json!({ "color": "#FF0000" })));
    room.next().unwrap();
    room.arrived();
    let mut again = restarted(room.hub.kept());
    // What it was told last time is no reason to keep this back: nobody knows what it shows now.
    again.wish(set(json!({ "color": "#FF0000" })));
    assert_eq!(again.next(), Some(json!({ "color": "#FF0000" })));
}

#[test]
fn a_wish_without_a_picture_of_its_lamp_sends_it_nothing() {
    let mut room = Room::new();
    room.scene("Work", &every_lamp(dim(80)));
    let mut file = room.hub.kept();
    file.as_object_mut().unwrap().remove("lamps");
    let mut again = restarted(file);
    assert_eq!(again.next(), None);
    again.shows(as_before());
    assert_eq!(again.next(), None);
}

#[test]
fn a_restart_before_the_lamp_is_found_forgets_nothing() {
    let mut room = Room::new();
    room.wish(dim(20));
    let file = room.hub.kept();
    let mut idle = Hub::default();
    idle.restore(Saved::read(file.clone()).unwrap());
    assert_eq!(idle.kept(), file);
}

#[test]
fn a_lamp_that_was_removed_and_found_again_gets_a_young_wish() {
    let mut room = Room::new();
    room.wish(dim(20));
    room.heard(Event::Removed(lamp(1)));
    room.add();
    room.online();
    assert_eq!(room.next(), None);
    room.shows(as_before());
    assert_eq!(room.next(), Some(json!({ "brightness": 20 })));
}

#[test]
fn what_a_rule_gave_back_does_not_hide_beneath_a_scene() {
    let mut room = Room::new();
    let before = room.device().light;
    room.hub.control().pick_scene("Work", [(lamp(1), want(dim(80).get()))]);
    assert!(room.hub.rest_on(&lamp(1), &before, &LightState::default(), room.now));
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
    assert_eq!(room.next(), None, "there, but it hasn't said what it shows");
    room.shows(as_before());
    assert_eq!(room.next(), Some(json!({ "brightness": 30 })));
}

#[test]
fn unknown_devices_and_other_kinds_are_refused() {
    let mut room = Room::new();
    assert_eq!(room.hub.set(&lamp(2), &dim(5), room.now).unwrap_err().code, code::OFFLINE);
    assert_eq!(room.hub.give_back(&lamp(2), room.now).unwrap_err().code, code::OFFLINE);
    let capabilities = vec![CapabilityKind::Network];
    room.heard(Event::Added { device: lamp(2), name: "Router".into(), model: None, capabilities });
    assert_eq!(room.hub.set(&lamp(2), &dim(5), room.now).unwrap_err().code, code::NOT_ALLOWED);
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

/// What a lamp does with a change.
fn obey(real: &mut LightState, set: &LightState) {
    real.on = set.on.or(real.on);
    real.brightness = set.brightness.or(real.brightness);
    if set.kelvin.is_some() {
        (real.color, real.kelvin) = (None, set.kelvin);
    }
}

proptest! {
    /// After a return, no field that somebody else changed is ever sent, unless it was wished for in the last minute.
    #[test]
    fn after_a_return_what_somebody_else_changed_is_left_alone(
        before in prop::collection::vec(step(), 0..30),
        away in prop::collection::vec(step(), 0..8),
        gap in 0..200u64,
        other_on in any::<bool>(),
        other_brightness in 1..=100u8,
        other_white in prop::option::of(1700..=6500u16),
    ) {
        let mut room = Room::new();
        let mut real = room.device().light;
        let mut going: Option<Change> = None;
        // When on, brightness and tone were last asked for. Give back counts for all three.
        let mut wished = [None::<Moment>; 3];
        let mut note = |room: &mut Room, step: &Step| match step {
            Step::Wish(state) => {
                for (at, named) in wished.iter_mut().zip([state.on.is_some(), state.brightness.is_some(), state.kelvin.is_some()]) {
                    if named {
                        *at = Some(room.now);
                    }
                }
                if let Ok(set) = LightSet::new(state.clone()) {
                    room.wish(set);
                }
            }
            Step::GiveBack => {
                wished = [Some(room.now); 3];
                room.give_back();
            }
            Step::Wait(seconds) => room.now += S(*seconds),
            Step::Arrive(_) | Step::Outage => {}
        };
        for step in &before {
            note(&mut room, step);
            if let Step::Arrive(room_for_it) = step
                && let Some(change) = going.take()
            {
                if *room_for_it {
                    obey(&mut real, change.set.get());
                    room.hub.done(&change, &Went::Well, room.now);
                    room.heard(Event::Light { device: lamp(1), state: real.clone() });
                } else {
                    room.hub.done(&change, &Went::NoRoom, room.now);
                }
            }
            if going.is_none() {
                going = room.hub.next_change(room.now);
            }
        }
        room.health(HealthState::Offline);
        if let Some(change) = going.take() {
            room.hub.done(&change, &Went::Wrong(gone()), room.now);
        }
        for step in &away {
            note(&mut room, step);
        }
        room.now += S(gap);

        let mut now_real = real.clone();
        now_real.on = Some(other_on);
        now_real.brightness = Some(other_brightness.try_into().unwrap());
        if let Some(white) = other_white {
            (now_real.color, now_real.kelvin) = (None, Some(white.try_into().unwrap()));
        }
        let changed = [
            now_real.on != real.on,
            now_real.brightness != real.brightness,
            (now_real.color, now_real.kelvin) != (real.color, real.kelvin),
        ];
        room.online();
        let back = room.now;
        prop_assert_eq!(room.hub.next_change(room.now), None);
        room.heard(Event::Light { device: lamp(1), state: now_real.clone() });
        for _ in 0..10 {
            let Some(change) = room.hub.next_change(room.now) else { break };
            let set = change.set.get().clone();
            let sent = [set.on.is_some(), set.brightness.is_some(), set.color.is_some() || set.kelvin.is_some()];
            for ((changed, sent), wished) in changed.into_iter().zip(sent).zip(wished) {
                let young = wished.is_some_and(|at| back - at <= S(60));
                prop_assert!(!(changed && sent) || young, "{:?}", set);
            }
            obey(&mut now_real, &set);
            room.hub.done(&change, &Went::Well, room.now);
            room.heard(Event::Light { device: lamp(1), state: now_real.clone() });
            room.now += S(1);
        }
    }

    /// Whatever happens in between, a lamp that does what it is told ends up with the last wish.
    #[test]
    fn a_lamp_always_ends_up_with_the_last_wish(steps in prop::collection::vec(step(), 0..60), last in 1..=100u8) {
        let mut room = Room::new();
        let mut real = room.device().light;
        let mut going = None;
        let mut act = |room: &mut Room, step: Step, going: &mut Option<Change>| {
            match step {
                Step::Wish(state) => room.wish(LightSet::new(state).unwrap()),
                Step::GiveBack => room.give_back(),
                Step::Arrive(room_for_it) => if let Some(change) = going.take() {
                    if room_for_it {
                        obey(&mut real, change.set.get());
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

const PC: Follows = Follows::Pc;

impl Room {
    fn matches(&mut self, follows: Option<Follows>) {
        let want = self.hub.matching(&lamp(1), follows).unwrap();
        self.hub.ask_by_hand(&lamp(1), want, self.now).unwrap();
    }
    fn pc(&mut self, color: &str) {
        self.hub.pc_shows([(PC, color.parse().unwrap())].into());
    }
    /// What went out, after the lamp has taken it and said so.
    fn step(&mut self) -> Option<serde_json::Value> {
        let sent = self.next()?;
        self.arrived();
        let mut shows = self.device().light;
        crate::rules::overlay(&mut shows, &light(sent.clone()));
        self.shows(json!(shows));
        Some(sent)
    }
    /// Matches the PC, which is blue, and shows it.
    fn matching() -> Self {
        let mut room = Self::new();
        room.pc("#0000FF");
        room.matches(Some(PC));
        assert_eq!(room.step(), Some(json!({ "color": "#0000FF" })));
        room
    }
}

#[test]
fn a_lamp_that_matches_the_pc_gets_one_colour_a_second_and_always_the_last() {
    let mut room = Room::matching();
    assert_eq!((room.device().follows, room.device().wanted.color, room.device().by), (Some(PC), None, Some(By::App)));
    assert_eq!(room.hub.followed(), [PC].into());
    let start = room.now;
    let mut sent = Vec::new();
    for tenth in 1..=100_u8 {
        room.now = start + Duration::from_millis(100) * tenth.into();
        room.pc(&format!("#{tenth:02X}{tenth:02X}FF"));
        sent.extend(room.step());
    }
    assert_eq!(sent.len(), 10);
    // The PC stands still from here, and nothing else wakes the core for the last step.
    room.pc("#00FF00");
    assert_eq!(room.next(), None);
    room.now = room.hub.wake_at(room.now).unwrap();
    assert_eq!(room.step(), Some(json!({ "color": "#00FF00" })));
    room.now += S(100);
    room.pc("#04FF04");
    assert_eq!((room.next(), room.hub.wake_at(room.now)), (None, None), "nobody would see it");
}

#[test]
fn a_dark_pc_leaves_a_lamp_its_colour() {
    let mut room = Room::matching();
    room.now += S(5);
    room.hub.pc_shows(BTreeMap::new());
    assert_eq!((room.next(), room.device().follows), (None, Some(PC)));
    let mut new = Room::new();
    new.matches(Some(PC));
    assert_eq!(new.next(), None, "the PC has no colour yet");
}

#[test]
fn the_brightness_of_a_lamp_that_matches_the_pc_is_the_user_s() {
    let mut room = Room::matching();
    room.wish(dim(20));
    assert_eq!(room.step(), Some(json!({ "brightness": 20 })));
    room.now += S(2);
    room.pc("#FF0000");
    assert_eq!(room.step(), Some(json!({ "color": "#FF0000" })));
    assert_eq!(room.device().wanted.brightness.unwrap().get(), 20);
}

#[test]
fn an_own_colour_a_scene_and_giving_back_end_the_matching() {
    let mut room = Room::matching();
    room.matches(None);
    assert_eq!((room.device().follows, room.next()), (None, None), "it keeps the colour it has");
    assert_eq!(room.device().wanted.color, Some("#0000FF".parse().unwrap()));

    let mut room = Room::matching();
    room.wish(set(json!({ "color": "#123456" })));
    assert_eq!((room.device().follows, room.step()), (None, Some(json!({ "color": "#123456" }))));
    room.now += S(10);
    room.pc("#FF0000");
    assert_eq!(room.next(), None);

    let mut room = Room::matching();
    room.scene("Work", &every_lamp(set(json!({ "kelvin": 3500 }))));
    assert_eq!((room.device().follows, room.step()), (None, Some(json!({ "kelvin": 3500 }))));

    let mut room = Room::matching();
    room.give_back();
    room.now += S(10);
    room.pc("#FF0000");
    assert_eq!((room.device().follows, room.next()), (None, None));
}

#[test]
fn a_colour_from_another_app_ends_it_when_the_pc_stands_still() {
    let mut room = Room::matching();
    room.now += S(6);
    room.shows(json!({ "on": true, "brightness": 50, "color": "#00FF00" }));
    let device = room.device();
    assert_eq!((device.follows, device.by), (None, Some(By::Outside)));
    assert_eq!(room.next(), None);
}

#[test]
fn a_lamp_switched_off_elsewhere_gets_no_colours_until_it_is_on() {
    let mut room = Room::matching();
    room.now += S(6);
    room.shows(json!({ "on": false, "brightness": 50, "color": "#0000FF" }));
    room.pc("#FF0000");
    assert_eq!(room.next(), None);
    room.now += S(6);
    room.shows(json!({ "on": true, "brightness": 50, "color": "#0000FF" }));
    assert_eq!(room.next(), Some(json!({ "color": "#FF0000" })));

    // Off since before anybody asked, so nobody's wish says that it is off.
    let mut room = Room::new();
    room.shows(json!({ "on": false }));
    room.now += S(10);
    room.pc("#0000FF");
    room.hub.control().give_back(&lamp(1));
    room.matches(Some(PC));
    assert_eq!(room.next(), None);
}

#[test]
fn a_lamp_that_takes_no_colour_isn_t_asked_every_second() {
    let mut room = Room::new();
    room.pc("#0000FF");
    room.matches(Some(PC));
    let mut tries = 0;
    for second in 0..60_u8 {
        room.now += S(1);
        room.pc(&format!("#{:02X}00FF", second * 4));
        if let Some(change) = room.hub.next_change(room.now) {
            tries += 1;
            let no = Went::Wrong(RpcError::new(code::NOT_ALLOWED, "It only knows white."));
            room.hub.done(&change, &no, room.now);
        }
    }
    assert_eq!(tries, 6);
}

#[test]
fn a_lamp_that_was_away_goes_on_matching() {
    let mut room = Room::matching();
    room.pc("#FF0000");
    room.away_for(600);
    assert_eq!(room.next(), None, "it hasn't said what it shows");
    room.shows(json!({ "on": true, "brightness": 50, "color": "#0000FF" }));
    assert_eq!((room.device().follows, room.step()), (Some(PC), Some(json!({ "color": "#FF0000" }))));

    // Somebody gave it another colour meanwhile.
    room.away_for(600);
    room.shows(json!({ "on": true, "brightness": 50, "color": "#00FF00" }));
    assert_eq!((room.device().follows, room.next()), (None, None));
}

#[test]
fn a_step_that_the_lamp_never_confirmed_is_not_somebody_else_s_colour() {
    let mut room = Room::matching();
    for color in ["#4000FF", "#8000FF"] {
        room.now += S(2);
        room.pc(color);
        assert_eq!(room.next(), Some(json!({ "color": color })));
        room.arrived();
    }
    // The last one was lost, and what it says of the one before comes only now.
    room.away_for(30);
    room.shows(json!({ "on": true, "brightness": 50, "color": "#4000FF" }));
    assert_eq!((room.device().follows, room.step()), (Some(PC), Some(json!({ "color": "#8000FF" }))));
}

#[test]
fn matching_outlives_a_restart_and_isn_t_written_every_second() {
    let mut room = Room::matching();
    let kept = room.hub.kept();
    room.now += S(5);
    room.pc("#FF0000");
    room.step();
    assert_eq!(room.hub.kept(), kept);

    let mut again = Room { hub: Hub::default(), now: S(1) };
    again.hub.restore(Saved::read(kept).unwrap());
    again.hub.add_plugin(plugin(), "Lamps".into());
    again.add();
    again.online();
    again.pc("#00FF00");
    assert_eq!(again.next(), None);
    again.shows(json!({ "on": true, "brightness": 50, "color": "#FF0000" }));
    assert_eq!((again.device().follows, again.next()), (Some(PC), Some(json!({ "color": "#00FF00" }))));
}

#[test]
fn a_rule_can_have_a_lamp_match_the_pc_and_gives_it_its_colour_back() {
    let mut room = Room::new();
    room.pc("#0000FF");
    let before = room.hub.stands(&lamp(1));
    let follow = Want { tone: Some(Tone::FollowPc(PC)), ..Want::default() };
    room.hub.control().ask(lamp(1), follow, Source::Rule("user:r".into()), Until::SourceEnds);
    assert_eq!(room.step(), Some(json!({ "color": "#0000FF" })));
    room.now += S(2);
    room.pc("#00FF00");
    room.step();
    let set = room.hub.set_by_rules(&lamp(1));
    room.hub.control().end(&Source::Rule("user:r".into()));
    assert!(room.hub.rest_on(&lamp(1), &before, &set, room.now));
    let back = json!({ "on": true, "brightness": 50, "color": "#FF0000" });
    assert_eq!((room.next(), room.device().follows), (Some(back), None));
}

#[test]
fn only_a_lamp_can_match_the_pc() {
    let mut room = Room::new();
    let capabilities = vec![CapabilityKind::Light, CapabilityKind::Switch];
    room.heard(Event::Added { device: lamp(2), name: "Plug".into(), model: None, capabilities });
    assert!(room.hub.matching(&lamp(2), Some(PC)).is_err());
    assert!(room.hub.matching(&lamp(3), Some(PC)).is_err());
}
