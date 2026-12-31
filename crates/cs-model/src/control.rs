//! Who's in control of a light or a switch.
//!
//! Everyone who wants something leaves a request. For each field (on, brightness, tone) the highest tier wins, and
//! within a tier the newest. When a request ends, the one below shows again, so "Give back" needs no memory of its own.
//! Fans can't be asked for here, and neither can heat.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capability::LightPart;
use crate::device::DeviceId;
use crate::light::{Brightness, Kelvin, Rgb};

/// Time since the core started. The core passes it in, so tests need no clock.
pub type Moment = Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Default,
    Scene,
    Automation,
    Alert,
    /// The user's own hand. Above alerts on purpose: an alert never flashes a lamp you set yourself.
    Hand,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    Default,
    Scene(String),
    Rule(String),
    Agent(String),
    Alert(String),
    /// The app, a widget or the tray.
    App,
    /// Another program or the switch on the wall, such as Mi Home.
    Outside,
}

impl Source {
    pub fn tier(&self) -> Tier {
        match self {
            Source::Default => Tier::Default,
            Source::Scene(_) => Tier::Scene,
            Source::Rule(_) | Source::Agent(_) => Tier::Automation,
            Source::Alert(_) => Tier::Alert,
            Source::App | Source::Outside => Tier::Hand,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Until the user presses Give back, picks a scene, or a rule changes the scene.
    GiveBack,
    /// Until the scene, rule or alert that asked is over.
    SourceEnds,
    At(Moment),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Color(Rgb),
    White(Kelvin),
    /// The colour of the PC's lights, whatever that is at the time.
    FollowPc(Follows),
}

/// What of the PC a lamp follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Follows {
    /// The average of all its lights.
    Pc,
    /// The average of one part.
    Part(LightPart),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Want {
    pub on: Option<bool>,
    pub brightness: Option<Brightness>,
    pub tone: Option<Tone>,
}

impl Want {
    fn is_empty(&self) -> bool {
        *self == Want::default()
    }
    /// Its own fields, and those of `other` where it has none.
    #[must_use]
    pub fn or(self, other: Want) -> Want {
        Want { on: self.on.or(other.on), brightness: self.brightness.or(other.brightness), tone: self.tone.or(other.tone) }
    }
    /// Only the fields that `other` sets too.
    #[must_use]
    pub fn only(self, other: &Want) -> Want {
        Want {
            on: self.on.filter(|_| other.on.is_some()),
            brightness: self.brightness.filter(|_| other.brightness.is_some()),
            tone: self.tone.filter(|_| other.tone.is_some()),
        }
    }
    /// Forgets the fields that `newer` sets as well.
    pub fn yield_to(&mut self, newer: &Want) {
        if newer.on.is_some() {
            self.on = None;
        }
        if newer.brightness.is_some() {
            self.brightness = None;
        }
        if newer.tone.is_some() {
            self.tone = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    device: DeviceId,
    want: Want,
    source: Source,
    until: Until,
    order: u64,
    /// A hand change from before the running scene rule. It waits, and comes back when the rule ends.
    waiting: bool,
}

/// One request as it stands, so that it can be kept over a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub device: DeviceId,
    pub want: Want,
    pub source: Source,
    pub until: Until,
    /// A hand change that a running scene rule has set aside.
    pub waiting: bool,
}

/// Everything that was asked of one device, to compare it later or to put it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    requests: Vec<Request>,
    /// What waits for this rule must not come back without it.
    scene_rule: Option<String>,
}

/// The value that shows, and who asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Won<'a, T> {
    pub value: T,
    pub by: &'a Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome<'a> {
    pub on: Option<Won<'a, bool>>,
    pub brightness: Option<Won<'a, Brightness>>,
    pub tone: Option<Won<'a, Tone>>,
}

impl<'a> Outcome<'a> {
    /// Whom the device card names: the strongest of the winners. "You" beats "Gaming scene".
    pub fn controlled_by(&self) -> Option<&'a Source> {
        [self.on.map(|w| w.by), self.brightness.map(|w| w.by), self.tone.map(|w| w.by)]
            .into_iter()
            .flatten()
            .max_by_key(|s| s.tier())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Control {
    requests: Vec<Request>,
    next: u64,
    /// The lock, game or night rule that set the scene. One at a time. Rules that change a single device aren't here.
    scene_rule: Option<String>,
}

impl Control {
    pub fn ask(&mut self, device: DeviceId, want: Want, source: Source, until: Until) {
        if want.is_empty() {
            return;
        }
        // Dragging a slider sends hundreds of these. Replacing the older ones keeps the list as long as it needs to be.
        // What a lamp was given back after a rule is done with once a person decides, or "Give back" would bring back
        // something old.
        let by_hand = source.tier() == Tier::Hand;
        for old in &mut self.requests {
            let replaced = old.source == source && old.until == until;
            if old.device == device && (replaced || (by_hand && old.source == Source::Default)) {
                old.want.yield_to(&want);
            }
        }
        self.requests.retain(|r| !r.want.is_empty());
        self.next += 1;
        self.requests.push(Request { device, want, source, until, order: self.next, waiting: false });
    }

    /// The user picks a scene. That ends hand changes, and a running rule too: the newest choice of a person wins.
    pub fn pick_scene(&mut self, name: &str, wants: impl IntoIterator<Item = (DeviceId, Want)>) {
        self.requests
            .retain(|r| !matches!(r.source, Source::Default | Source::Scene(_) | Source::Rule(_)) && !ends_with_scene(r));
        self.scene_rule = None;
        for (device, want) in wants {
            self.ask(device, want, Source::Scene(name.to_owned()), Until::SourceEnds);
        }
    }

    /// The scene has a new name, and what it asked for is still its own.
    pub fn rename_scene(&mut self, from: &str, to: &str) {
        for r in &mut self.requests {
            if matches!(&r.source, Source::Scene(name) if name == from) {
                r.source = Source::Scene(to.to_owned());
            }
        }
    }

    /// A rule switches the scene. Hand changes step aside until [`Control::end_rule`].
    pub fn start_rule(&mut self, rule: &str, wants: impl IntoIterator<Item = (DeviceId, Want)>) {
        // When "locked" takes over from "game", the game's requests are over.
        if let Some(old) = self.scene_rule.replace(rule.to_owned()) {
            self.end(&Source::Rule(old));
        }
        for r in &mut self.requests {
            r.waiting |= ends_with_scene(r);
        }
        for (device, want) in wants {
            self.ask(device, want, Source::Rule(rule.to_owned()), Until::SourceEnds);
        }
    }

    /// The rule is over. What was there comes back, and what the user changed meanwhile stays on top of it.
    pub fn end_rule(&mut self, rule: &str) {
        self.end(&Source::Rule(rule.to_owned()));
        if self.scene_rule.as_deref() == Some(rule) {
            self.scene_rule = None;
            for r in &mut self.requests {
                r.waiting = false;
            }
        }
    }

    /// An alert or a helper is done.
    pub fn end(&mut self, source: &Source) {
        self.requests.retain(|r| r.source != *source);
    }

    /// The "Give back" button. False when there was nothing to give back.
    pub fn give_back(&mut self, device: &DeviceId) -> bool {
        let before = self.requests.len();
        self.requests.retain(|r| r.device != *device || r.source.tier() != Tier::Hand);
        self.requests.len() != before
    }

    /// For each field that `fields` sets, takes it out of the request that shows now, so the one below shows again.
    pub fn drop_shown(&mut self, device: &DeviceId, fields: &Want) {
        if fields.on.is_some()
            && let Some(r) = self.showing(device, |w| w.on.is_some())
        {
            r.want.on = None;
        }
        if fields.brightness.is_some()
            && let Some(r) = self.showing(device, |w| w.brightness.is_some())
        {
            r.want.brightness = None;
        }
        if fields.tone.is_some()
            && let Some(r) = self.showing(device, |w| w.tone.is_some())
        {
            r.want.tone = None;
        }
        self.requests.retain(|r| !r.want.is_empty());
    }

    fn showing(&mut self, device: &DeviceId, has: impl Fn(&Want) -> bool) -> Option<&mut Request> {
        let shows = self.requests.iter_mut().filter(|r| r.device == *device && !r.waiting && has(&r.want));
        shows.max_by_key(|r| (r.source.tier(), r.order))
    }

    pub fn asked_of(&self, device: &DeviceId) -> Asked {
        let requests = self.requests.iter().filter(|r| r.device == *device).cloned().collect();
        Asked { requests, scene_rule: self.scene_rule.clone() }
    }

    /// As it was then. Only right when nobody but the user asked anything of the device since.
    pub fn put_back(&mut self, device: &DeviceId, asked: Asked) {
        self.forget(device);
        self.requests.extend(asked.requests);
    }

    /// This device isn't a lamp any more. Whatever was asked of the lamp, by hand too, isn't meant for what it is now.
    pub fn forget(&mut self, device: &DeviceId) {
        self.requests.retain(|r| r.device != *device);
    }

    /// Drops requests whose time has passed. True when one was dropped.
    pub fn expire(&mut self, now: Moment) -> bool {
        let before = self.requests.len();
        self.requests.retain(|r| !matches!(r.until, Until::At(end) if end <= now));
        self.requests.len() != before
    }

    /// Drops every request that `keep` says no to.
    pub fn retain(&mut self, mut keep: impl FnMut(&DeviceId, &Source) -> bool) {
        self.requests.retain(|r| keep(&r.device, &r.source));
    }

    /// Every request, oldest first.
    pub fn standing(&self) -> impl Iterator<Item = Standing> + '_ {
        self.requests.iter().map(|r| Standing {
            device: r.device.clone(),
            want: r.want,
            source: r.source.clone(),
            until: r.until,
            waiting: r.waiting,
        })
    }

    /// The lock, game or night rule that set the scene.
    pub fn scene_rule(&self) -> Option<&str> {
        self.scene_rule.as_deref()
    }

    /// As it was, from what [`Control::standing`] and [`Control::scene_rule`] said, oldest first.
    pub fn restore(standing: impl IntoIterator<Item = Standing>, scene_rule: Option<String>) -> Self {
        let mut control = Self { scene_rule, ..Self::default() };
        for Standing { device, want, source, until, waiting } in standing {
            if want.is_empty() {
                continue;
            }
            control.next += 1;
            let request = Request { device, want, source, until, order: control.next, waiting: false };
            // Without a scene rule nothing would ever bring a waiting one back.
            let waiting = waiting && control.scene_rule.is_some() && ends_with_scene(&request);
            control.requests.push(Request { waiting, ..request });
        }
        control
    }

    pub fn outcome(&self, device: &DeviceId) -> Outcome<'_> {
        Outcome {
            on: self.winner(device, |w| w.on),
            brightness: self.winner(device, |w| w.brightness),
            tone: self.winner(device, |w| w.tone),
        }
    }

    fn winner<T>(&self, device: &DeviceId, field: impl Fn(&Want) -> Option<T>) -> Option<Won<'_, T>> {
        self.requests
            .iter()
            .filter(|r| r.device == *device && !r.waiting)
            .filter_map(|r| field(&r.want).map(|value| ((r.source.tier(), r.order), Won { value, by: &r.source })))
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, won)| won)
    }
}

fn ends_with_scene(r: &Request) -> bool {
    r.source.tier() == Tier::Hand && r.until == Until::GiveBack
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn lamp(n: u8) -> DeviceId {
        format!("com.example.lamp:{n}").parse().unwrap()
    }
    fn dim(percent: u8) -> Want {
        Want { brightness: Some(percent.try_into().unwrap()), ..Default::default() }
    }
    fn on(on: bool) -> Want {
        Want { on: Some(on), ..Default::default() }
    }
    fn both(on: bool, percent: u8) -> Want {
        Want { on: Some(on), ..dim(percent) }
    }
    fn brightness(c: &Control) -> Option<u8> {
        c.outcome(&lamp(1)).brightness.map(|w| w.value.get())
    }

    #[test]
    fn each_field_has_its_own_winner() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), both(true, 80))]);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        let out = c.outcome(&lamp(1));
        assert_eq!(out.on.unwrap().by, &Source::Scene("Work".into()));
        assert_eq!(out.brightness.unwrap().value.get(), 20);
        assert_eq!(out.controlled_by(), Some(&Source::App));
        assert_eq!(c.outcome(&lamp(2)).controlled_by(), None);
    }

    #[test]
    fn a_renamed_scene_keeps_what_it_asked_for() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), dim(80))]);
        c.rename_scene("Play", "Fun");
        assert_eq!(c.outcome(&lamp(1)).controlled_by(), Some(&Source::Scene("Work".into())));
        c.rename_scene("Work", "Day");
        assert_eq!(c.outcome(&lamp(1)).controlled_by(), Some(&Source::Scene("Day".into())));
        c.end(&Source::Scene("Day".into()));
        assert_eq!(brightness(&c), None);
    }

    #[test]
    fn give_back_shows_the_scene_again() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), dim(80)), (lamp(2), dim(80))]);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.ask(lamp(2), dim(10), Source::Outside, Until::GiveBack);
        assert!(c.give_back(&lamp(1)));
        assert_eq!(brightness(&c), Some(80));
        assert_eq!(c.outcome(&lamp(2)).brightness.unwrap().value.get(), 10, "only this lamp was given back");
        assert!(!c.give_back(&lamp(1)));
    }

    #[test]
    fn a_dropped_field_shows_what_is_below() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), both(true, 80))]);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.drop_shown(&lamp(1), &dim(1));
        assert_eq!(brightness(&c), Some(80));
        assert!(c.outcome(&lamp(1)).on.is_some(), "only the field that was named");
        c.drop_shown(&lamp(1), &dim(1));
        assert_eq!(brightness(&c), None);
    }

    #[test]
    fn picking_a_scene_ends_hand_changes_and_the_running_rule() {
        let mut c = Control::default();
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.start_rule("game", [(lamp(1), dim(100))]);
        c.pick_scene("Movie", [(lamp(1), dim(5))]);
        assert_eq!(brightness(&c), Some(5));
        c.end_rule("game");
        assert_eq!(brightness(&c), Some(5), "the change from before the game must not come back");
    }

    #[test]
    fn a_rule_brings_back_what_was_there() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), both(true, 80))]);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.start_rule("game", [(lamp(1), dim(100))]);
        assert_eq!(brightness(&c), Some(100));
        c.end_rule("game");
        assert_eq!(brightness(&c), Some(20));
    }

    #[test]
    fn a_change_made_while_the_rule_runs_stays() {
        let mut c = Control::default();
        c.ask(lamp(1), both(true, 20), Source::App, Until::GiveBack);
        c.start_rule("game", [(lamp(1), dim(100))]);
        c.ask(lamp(1), dim(60), Source::App, Until::GiveBack);
        assert_eq!(brightness(&c), Some(60));
        c.end_rule("game");
        assert_eq!(brightness(&c), Some(60));
        assert!(c.outcome(&lamp(1)).on.unwrap().value, "the field they didn't touch comes back too");
    }

    #[test]
    fn one_rule_can_take_over_from_another() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), dim(80))]);
        c.start_rule("game", [(lamp(1), dim(100))]);
        c.ask(lamp(1), dim(60), Source::App, Until::GiveBack);
        c.start_rule("lock", [(lamp(1), on(false))]);
        assert_eq!(brightness(&c), Some(80), "locking the PC sets hand changes aside");
        c.end_rule("game");
        assert_eq!(brightness(&c), Some(80), "the game rule ended, but the lock rule still runs");
        c.end_rule("lock");
        assert_eq!(brightness(&c), Some(60));
    }

    #[test]
    fn a_rule_for_one_lamp_survives_a_scene_rule() {
        let mut c = Control::default();
        let fryer = Source::Rule("fryer done".into());
        c.ask(lamp(2), dim(70), fryer.clone(), Until::SourceEnds);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.start_rule("game", [(lamp(1), dim(100))]);
        assert_eq!(c.outcome(&lamp(2)).brightness.unwrap().by, &fryer);
        c.end_rule("fryer done");
        assert_eq!(brightness(&c), Some(100), "the end of another rule must not bring hand changes back early");
        c.end_rule("game");
        assert_eq!(brightness(&c), Some(20));
    }

    #[test]
    fn an_alert_beats_a_rule_but_never_a_hand() {
        let mut c = Control::default();
        c.start_rule("night", [(lamp(1), dim(5)), (lamp(2), dim(5))]);
        c.ask(lamp(1), dim(40), Source::App, Until::GiveBack);
        for n in [1, 2] {
            c.ask(lamp(n), dim(100), Source::Alert("fryer".into()), Until::At(Duration::from_secs(3)));
        }
        assert_eq!(brightness(&c), Some(40));
        assert_eq!(c.outcome(&lamp(2)).brightness.unwrap().value.get(), 100);
        assert!(!c.expire(Duration::from_millis(2999)));
        assert!(c.expire(Duration::from_secs(3)));
        assert_eq!(c.outcome(&lamp(2)).brightness.unwrap().value.get(), 5);
    }

    #[test]
    fn a_change_for_a_short_time_does_not_erase_the_lasting_one() {
        let mut c = Control::default();
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.ask(lamp(1), dim(90), Source::App, Until::At(Duration::from_secs(60)));
        assert_eq!(brightness(&c), Some(90));
        c.expire(Duration::from_secs(60));
        assert_eq!(brightness(&c), Some(20));
    }

    #[test]
    fn what_was_given_back_after_a_rule_is_done_with_once_a_person_decides() {
        let mut c = Control::default();
        c.ask(lamp(1), both(true, 50), Source::Default, Until::SourceEnds);
        c.ask(lamp(2), dim(50), Source::Default, Until::SourceEnds);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.give_back(&lamp(1));
        assert_eq!(brightness(&c), None, "not the old state");
        assert!(c.outcome(&lamp(1)).on.is_some(), "what the hand didn't touch stays");
        c.pick_scene("Work", []);
        assert_eq!(c.outcome(&lamp(2)).brightness, None);
    }

    #[test]
    fn what_stands_can_be_kept_and_restored() {
        let mut c = Control::default();
        c.pick_scene("Work", [(lamp(1), both(true, 80))]);
        c.ask(lamp(1), dim(20), Source::App, Until::GiveBack);
        c.start_rule("game", [(lamp(1), dim(100))]);
        let mut again = Control::restore(c.standing(), c.scene_rule().map(str::to_owned));
        assert_eq!(again.outcome(&lamp(1)), c.outcome(&lamp(1)));
        again.end_rule("game");
        assert_eq!(brightness(&again), Some(20), "the hand change waited");

        let lost = Control::restore(c.standing(), None);
        assert!(lost.standing().all(|s| !s.waiting), "nothing would ever end the wait");
    }

    #[test]
    fn dragging_a_slider_does_not_grow_the_list() {
        let mut c = Control::default();
        c.ask(lamp(1), on(true), Source::App, Until::GiveBack);
        for step in 0..1000u16 {
            c.ask(lamp(1), dim((step % 100) as u8 + 1), Source::App, Until::GiveBack);
        }
        assert_eq!(c.requests.len(), 2);
        assert!(c.outcome(&lamp(1)).on.is_some());
    }

    #[derive(Debug, Clone)]
    enum Step {
        Ask(u8, u8, u8),
        Pick(u8),
        Give(u8),
        EndAlert,
    }
    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0..3u8, 1..=100u8, 0..4u8).prop_map(|(d, p, s)| Step::Ask(d, p, s)),
            (1..=100u8).prop_map(Step::Pick),
            (0..3u8).prop_map(Step::Give),
            Just(Step::EndAlert),
        ]
    }
    fn run(c: &mut Control, steps: &[Step]) {
        for s in steps {
            match *s {
                Step::Ask(d, p, source) => {
                    let source = [Source::App, Source::Outside, Source::Alert("a".into()), Source::Agent("b".into())]
                        [source as usize]
                        .clone();
                    c.ask(lamp(d), if p % 2 == 0 { dim(p) } else { both(true, p) }, source, Until::GiveBack)
                }
                Step::Pick(p) => c.pick_scene("S", (0..3).map(|d| (lamp(d), dim(p)))),
                Step::Give(d) => drop(c.give_back(&lamp(d))),
                Step::EndAlert => c.end(&Source::Alert("a".into())),
            }
        }
    }
    /// Values and who won them, for every lamp.
    fn picture(c: &Control) -> Vec<String> {
        (0..3).map(|d| format!("{:?}", c.outcome(&lamp(d)))).collect()
    }

    proptest! {
        #[test]
        fn a_rule_that_comes_and_goes_changes_nothing(steps in prop::collection::vec(step(), 0..40), p in 1..=100u8) {
            let mut c = Control::default();
            run(&mut c, &steps);
            let before = picture(&c);
            c.start_rule("game", (0..3).map(|d| (lamp(d), both(false, p))));
            c.end_rule("game");
            prop_assert_eq!(before, picture(&c));
        }

        #[test]
        fn after_give_back_no_hand_is_left(steps in prop::collection::vec(step(), 0..40), d in 0..3u8) {
            let mut c = Control::default();
            run(&mut c, &steps);
            c.give_back(&lamp(d));
            prop_assert!(c.outcome(&lamp(d)).controlled_by().is_none_or(|s| s.tier() < Tier::Hand));
        }

        #[test]
        fn the_last_hand_change_always_shows(steps in prop::collection::vec(step(), 0..40), p in 1..=100u8) {
            let mut c = Control::default();
            run(&mut c, &steps);
            c.ask(lamp(1), dim(p), Source::App, Until::GiveBack);
            prop_assert_eq!(brightness(&c), Some(p));
        }
    }
}
