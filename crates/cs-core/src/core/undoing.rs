//! Ten seconds to take back what the user last changed on a lamp or on the PC's lights.
//!
//! The core does it and not the window, because only the core can tell whether anything else happened since: a rule that
//! started or ended, a scene, a change in another app or on the wall. Then nothing is taken back. What comes back is
//! what was asked before, not the value that showed, so that a rule's value never becomes the user's own.
//!
//! It is not for a plug or an appliance, also when that has a light.

use std::time::Duration;

use cs_ipc::core::{CanUndo, Changed, EveryPart, LampChange, LightPart, LightsLook, LookChange, PartLook};
use cs_ipc::rpc::RpcError;
use cs_model::control::{Asked, Moment, Want};
use cs_model::{DeviceId, LightSet};
use cs_plugin_protocol::code;

use super::Core;
use crate::hub::want;
use crate::rules::{Held, Lit};
use crate::store::SavedLights;

const FOR: Duration = Duration::from_secs(10);

/// Only the last change can be taken back.
#[derive(Default)]
pub(super) struct Undoing {
    step: Option<Step>,
    number: u32,
}

struct Step {
    number: u32,
    until: Moment,
    changed: Changed,
    before: Before,
    /// As it was right after the change. If it isn't any more, somebody else was there.
    after: State,
}

struct Before {
    state: State,
    /// What the lamp showed in the fields that nobody had asked anything of.
    shown: Want,
    /// Whether the change set on or off, the brightness and the tone.
    fields: [bool; 3],
}

#[derive(Clone, PartialEq)]
enum State {
    Lamp {
        device: DeviceId,
        asked: Asked,
        held: Option<Held>,
    },
    /// Only the looks of the first count.
    Lights {
        chosen: Box<SavedLights>,
        held: Option<Box<Lit>>,
    },
}

impl Undoing {
    /// A look that comes back must not count as one of a scene that has another name by now, or none.
    pub(super) fn scene_is_now(&mut self, old: &str, new: Option<&str>) {
        let Some(step) = &mut self.step else { return };
        for state in [&mut step.before.state, &mut step.after] {
            if let State::Lights { chosen, held } = state {
                chosen.from_scene.rename(old, new);
                if let Some(held) = held {
                    held.before.from_scene.rename(old, new);
                }
            }
        }
    }
}

impl Core {
    pub(super) fn undo_wakes(&self) -> Option<Moment> {
        self.undoing.step.as_ref().map(|step| step.until)
    }

    /// Before the news goes out: what can't be taken back any more isn't offered.
    pub(super) fn offer_undo(&mut self, now: Moment) {
        self.undoing.step = self.undoing.step.take().filter(|step| self.is_untouched(step, now));
        let offer = self.undoing.step.as_ref().map(|step| CanUndo { number: step.number, changed: step.changed.clone() });
        self.hub.can_undo(offer);
    }

    /// Only the step with that number: the user may have pressed for one that is gone by now.
    pub(super) fn undo(&mut self, number: u32, now: Moment) -> Result<(), RpcError> {
        let step = self.undoing.step.take().filter(|step| step.number == number && self.is_untouched(step, now));
        let Some(Step { before, .. }) = step else {
            return Err(RpcError::new(code::NOT_ALLOWED, "That can't be taken back any more."));
        };
        match before.state {
            State::Lamp { device, asked, held } => {
                self.hub.put_back(&device, asked, before.shown, now);
                self.rules.hold_again(&device, held);
                self.rules.save(self.store.as_ref());
                Ok(())
            }
            State::Lights { chosen, held } => {
                self.chosen.looks_from(&chosen);
                self.rules.lit_again(held.map(|lit| *lit));
                self.lights.picked(|_| true);
                self.keep_lights()
            }
        }
    }

    pub(super) fn set_lamp(&mut self, device: &DeviceId, set: &LightSet, now: Moment) -> Result<(), RpcError> {
        let fields = want(set.get());
        let before = self.hub.is_lamp(device).then(|| self.hub.values(device)).and_then(|(asked, shows)| {
            let stood = asked.or(shows).only(&fields);
            let mut shown = shows.only(&fields);
            shown.yield_to(&asked);
            // Of a lamp that never said what it shows, nobody knows what to give back.
            let known = fields.only(&stood) == fields;
            let set = [fields.on.is_some(), fields.brightness.is_some(), fields.tone.is_some()];
            known.then(|| (Before { state: self.lamp_state(device), shown, fields: set }, stood == fields))
        });
        let change = match fields {
            Want { on: Some(true), .. } => LampChange::On,
            Want { on: Some(false), .. } => LampChange::Off,
            Want { brightness: Some(_), .. } => LampChange::Brightness,
            _ => LampChange::Tone,
        };
        let changed = Changed::Lamp { device: device.clone(), change };
        self.undoable(before, changed, now, |core| {
            core.hub.set(device, set, now)?;
            core.lamp_by_hand(device, set);
            Ok(())
        })
    }

    pub(super) fn set_part_look(&mut self, set: PartLook, now: Moment) -> Result<(), RpcError> {
        let own = self.chosen.own.get(&set.part);
        let same = own == set.look.as_ref();
        let change = set.look.as_ref().map_or(LookChange::Follows, |look| differs(own.unwrap_or(&self.chosen.look), look));
        self.change_looks(Some(set.part), change, same, now, |core| core.set_part(set))
    }

    pub(super) fn set_every_look(&mut self, EveryPart { look }: EveryPart, now: Moment) -> Result<(), RpcError> {
        let same = self.chosen.own.is_empty() && self.chosen.look == look;
        let change = differs(&self.chosen.look, &look);
        self.change_looks(None, change, same, now, |core| core.set_every_part(look))
    }

    fn change_looks(
        &mut self,
        part: Option<LightPart>,
        change: LookChange,
        same: bool,
        now: Moment,
        make: impl FnOnce(&mut Self) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        let parts_lost_theirs = part.is_none() && !self.chosen.own.is_empty();
        let changed = Changed::Lights { part, change, parts_lost_theirs };
        let before = Before { state: self.lights_state(), shown: Want::default(), fields: [false; 3] };
        self.undoable(Some((before, same)), changed, now, make)
    }

    /// Makes the change and offers to take it back. `before` says how it was, and whether the change says the same.
    fn undoable(
        &mut self,
        before: Option<(Before, bool)>,
        mut changed: Changed,
        now: Moment,
        make: impl FnOnce(&mut Self) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        // Looked at before the change, which itself touches what the last one left.
        let last = self.undoing.step.take().filter(|step| self.is_untouched(step, now));
        let made = make(self);
        let Some((mut before, same)) = before.filter(|_| made.is_ok()) else {
            // Looked at again before it is offered or used.
            self.undoing.step = last;
            return made;
        };
        match last {
            // A slider sends many changes. Undo goes back to before the first of them.
            Some(step) if step.before.fields == before.fields && is_same_control(&step.changed, &changed) => {
                before = step.before;
                if let (Changed::Lights { parts_lost_theirs: old, .. }, Changed::Lights { parts_lost_theirs: new, .. }) =
                    (&step.changed, &mut changed)
                {
                    *new |= old;
                }
            }
            last if same => {
                self.undoing.step = last;
                return made;
            }
            _ => {}
        }
        let after = self.state_like(&before.state);
        self.undoing.number = self.undoing.number.wrapping_add(1);
        let (number, until) = (self.undoing.number, now + FOR);
        self.undoing.step = Some(Step { number, until, changed, before, after });
        made
    }

    fn is_untouched(&self, step: &Step, now: Moment) -> bool {
        let lamp = match &step.after {
            State::Lamp { device, .. } => self.hub.is_lamp(device),
            State::Lights { .. } => true,
        };
        now < step.until && lamp && self.state_like(&step.after).is_like(&step.after)
    }

    /// How that lamp, or the PC's lights, are now.
    fn state_like(&self, state: &State) -> State {
        match state {
            State::Lamp { device, .. } => self.lamp_state(device),
            State::Lights { .. } => self.lights_state(),
        }
    }

    fn lamp_state(&self, device: &DeviceId) -> State {
        State::Lamp { device: device.clone(), asked: self.hub.asked_of(device), held: self.rules.held(device).cloned() }
    }

    fn lights_state(&self) -> State {
        State::Lights { chosen: Box::new(self.chosen.clone()), held: self.rules.lit().cloned().map(Box::new) }
    }
}

impl State {
    fn is_like(&self, other: &State) -> bool {
        match (self, other) {
            (State::Lights { chosen, held }, State::Lights { chosen: other, held: theirs }) => {
                chosen.has_looks_of(other) && held == theirs
            }
            _ => self == other,
        }
    }
}

fn is_same_control(old: &Changed, new: &Changed) -> bool {
    use LampChange::{Off, On};
    match (old, new) {
        (Changed::Lamp { device: a, change: x }, Changed::Lamp { device: b, change: y }) => {
            a == b && (x == y || matches!((x, y), (On, Off) | (Off, On)))
        }
        (Changed::Lights { part: a, change: x, .. }, Changed::Lights { part: b, change: y, .. }) => a == b && x == y,
        _ => false,
    }
}

/// The one thing that is different, or the whole look.
fn differs(old: &LightsLook, new: &LightsLook) -> LookChange {
    let changes = [
        (old.effect != new.effect, LookChange::Effect),
        (old.color != new.color, LookChange::Color),
        (old.brightness != new.brightness, LookChange::Brightness),
        (old.speed != new.speed, LookChange::Speed),
    ];
    let mut changes = changes.into_iter().filter(|(differs, _)| *differs).map(|(_, change)| change);
    match (changes.next(), changes.next()) {
        (Some(change), None) => change,
        _ => LookChange::Look,
    }
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::{Ask, SceneName, SceneRename, UndoStep};
    use cs_model::{CapabilityKind, LightState, PartKind};
    use cs_plugin_host::Event;
    use cs_plugin_protocol::messages::HealthState;
    use serde_json::{Value, json};

    use super::*;
    use crate::core::ruling::tests::{NOON, Pc, Pretend, dimmed, lamp, locked_dims, rule, set_lamp};
    use crate::lights::tests::device;

    impl Pc {
        fn set(&mut self, set: Value) {
            let set = serde_json::from_value(set).unwrap();
            self.ask(Ask::SetLight { device: lamp(), set }).unwrap();
        }
        fn every(&mut self, brightness: f64) {
            self.ask(Ask::SetEveryPart(EveryPart { look: dimmed(brightness) })).unwrap();
        }
        fn part(&mut self, part: LightPart, look: Option<LightsLook>) {
            self.ask(Ask::SetPart(PartLook { part, look })).unwrap();
        }
        fn offer(&mut self) -> Option<CanUndo> {
            self.core.offer_undo(self.core.now());
            self.core.hub.snapshot().undo
        }
        fn take_back(&mut self) -> bool {
            let number = self.offer().map_or(0, |offer| offer.number);
            self.ask(Ask::Undo(UndoStep { number })).is_ok()
        }
        /// On, and how bright.
        fn should(&self) -> (Option<bool>, Option<u8>) {
            let (asked, _) = self.core.hub.values(&lamp());
            (asked.on, asked.brightness.map(|b| b.get()))
        }
        /// Somebody at the wall, or in another app.
        fn outside(&mut self, state: Value) {
            let state = serde_json::from_value(state).unwrap();
            self.core.hub.heard(Event::Light { device: lamp(), state }, Duration::from_secs(1000));
        }
    }

    fn pc() -> (Pretend, Pc) {
        let world = Pretend::at(NOON);
        let pc = Pc::new(&world, None, 50);
        (world, pc)
    }

    #[test]
    fn a_lamp_gets_back_what_it_showed_and_only_once() {
        let (_, mut pc) = pc();
        assert_eq!(pc.offer(), None);
        for percent in [40, 30, 20] {
            pc.set(json!({ "brightness": percent }));
        }
        assert_eq!(pc.sent().len(), 1);
        let changed = Changed::Lamp { device: lamp(), change: LampChange::Brightness };
        assert_eq!(pc.offer().unwrap().changed, changed);
        assert!(pc.take_back());
        // Before the first step of the slider.
        assert_eq!((pc.should(), pc.sent().len(), pc.offer()), ((None, Some(50)), 1, None));
        assert!(!pc.take_back());
        // Another control is another change.
        pc.set(json!({ "brightness": 20 }));
        pc.set(json!({ "on": false }));
        assert!(pc.take_back());
        assert_eq!(pc.should(), (Some(true), Some(20)));
    }

    #[test]
    fn a_rule_can_still_set_a_lamp_after_undo() {
        let (world, mut pc) = pc();
        pc.set(json!({ "brightness": 20 }));
        assert!(pc.take_back());
        assert!(!pc.core.hub.snapshot().devices[0].by_hand);
        pc.save(rule("r", json!("pcLocked"), set_lamp(5), json!("goBackWhenItEnds")));
        world.lock(true);
        pc.tick(1);
        assert_eq!(pc.should().1, Some(5));
        world.lock(false);
        pc.tick(1);
        assert_eq!(pc.should().1, Some(50));
    }

    #[test]
    fn a_change_of_more_than_the_last_one_is_another_change() {
        let (_, mut pc) = pc();
        pc.set(json!({ "on": false }));
        pc.set(json!({ "on": true, "brightness": 20 }));
        assert!(pc.take_back());
        assert_eq!(pc.should(), (Some(false), Some(50)));
    }

    #[test]
    fn a_look_does_not_come_back_as_one_of_a_scene_that_is_gone() {
        for new in [Some("Darker"), None] {
            let (_, mut pc) = pc();
            pc.core.lights.are(&[device("memory", PartKind::Memory, 10)]);
            pc.ask(Ask::StartScene(SceneName { name: "Dim".into() })).unwrap();
            assert_eq!(pc.core.chosen.from_scene.all.as_deref(), Some("Dim"));
            pc.every(0.7);
            let name = "Dim".to_owned();
            pc.ask(match new {
                Some(to) => Ask::RenameScene(SceneRename { name, to: to.into() }),
                None => Ask::DeleteScene(SceneName { name }),
            })
            .unwrap();
            assert!(pc.take_back());
            assert_eq!((pc.pc_lights(), pc.core.chosen.from_scene.all.as_deref()), (0.2, new));
        }
    }

    #[test]
    fn what_a_scene_asked_is_the_scenes_again() {
        let (_, mut pc) = pc();
        pc.ask(Ask::StartScene(SceneName { name: "Dim".into() })).unwrap();
        pc.set(json!({ "brightness": 80 }));
        assert!(pc.take_back());
        assert_eq!(pc.should(), (Some(true), Some(10)));
        let device = pc.core.hub.snapshot().devices.remove(0);
        assert!(!device.by_hand);
    }

    #[test]
    fn nothing_is_offered_that_changes_nothing_or_that_nobody_could_give_back() {
        let (_, mut pc) = pc();
        pc.set(json!({ "brightness": 50 }));
        assert_eq!(pc.offer(), None);
        // Nobody knows its colour.
        pc.set(json!({ "color": "#00FF00" }));
        assert_eq!(pc.offer(), None);
        pc.every(1.0);
        assert_eq!(pc.offer(), None);
        // Another change that changes nothing leaves the offer of the one before.
        pc.every(0.5);
        pc.part(LightPart::Pump, None);
        assert!(pc.take_back());
        assert_eq!(pc.pc_lights(), 1.0);
    }

    #[test]
    fn it_ends_after_ten_seconds_and_an_old_number_does_nothing() {
        let (_, mut pc) = pc();
        pc.set(json!({ "brightness": 20 }));
        let old = pc.offer().unwrap().number;
        let wakes = pc.core.undo_wakes().unwrap();
        assert!(pc.core.undo(old, wakes).is_err(), "too late, also before anybody looked at the clock");
        pc.set(json!({ "brightness": 30 }));
        pc.every(0.3);
        assert!(pc.ask(Ask::Undo(UndoStep { number: old })).is_err());
        assert_eq!((pc.should().1, pc.pc_lights()), (Some(30), 0.3));
        pc.every(0.4);
        let wakes = pc.core.undo_wakes().unwrap();
        pc.core.offer_undo(wakes);
        assert_eq!((pc.core.hub.snapshot().undo, pc.core.undo_wakes()), (None, None));
    }

    #[test]
    fn a_lamp_that_became_a_plug_or_an_appliance_gets_nothing_back() {
        for other in [CapabilityKind::Switch, CapabilityKind::Appliance] {
            let (_, mut pc) = pc();
            pc.set(json!({ "on": false }));
            pc.sent();
            let number = pc.offer().unwrap().number;
            pc.add("1", vec![CapabilityKind::Light, other], 50);
            // Also when the window hasn't heard of it yet.
            assert!(pc.ask(Ask::Undo(UndoStep { number })).is_err(), "{other:?}");
            assert_eq!((pc.offer(), pc.sent(), pc.should()), (None, vec![], (None, None)), "{other:?}");
            pc.set(json!({ "on": false }));
            assert_eq!(pc.offer(), None, "{other:?}");
        }
    }

    #[test]
    fn a_lamp_that_is_gone_gets_nothing_back() {
        let (_, mut pc) = pc();
        pc.set(json!({ "on": false }));
        pc.core.hub.heard(Event::Removed(lamp()), Duration::ZERO);
        assert!(!pc.take_back());
    }

    #[test]
    fn a_rules_look_never_becomes_the_users() {
        for part in [None, Some(LightPart::Pump)] {
            let (world, mut pc) = pc();
            pc.save(locked_dims());
            world.lock(true);
            pc.tick(1);
            assert_eq!(pc.pc_lights(), 0.2);
            let base = pc.core.chosen.clone();
            match part {
                None => pc.every(0.6),
                Some(part) => pc.part(part, Some(dimmed(0.6))),
            }
            assert!(pc.take_back());
            assert!(pc.core.chosen.has_looks_of(&base));
            world.lock(false);
            pc.tick(1);
            assert_eq!((pc.pc_lights(), pc.core.chosen.own.len()), (1.0, 0), "{part:?}");
        }
    }

    #[test]
    fn a_lamp_goes_off_again_after_the_rule_although_undo_was_pressed() {
        let (world, mut pc) = pc();
        pc.set(json!({ "on": false }));
        pc.sent();
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        assert_eq!(pc.should(), (Some(true), Some(10)));
        pc.set(json!({ "brightness": 30 }));
        pc.set(json!({ "on": false }));
        assert!(pc.take_back());
        assert_eq!(pc.should(), (Some(true), Some(30)), "as the rule wants it, and the user's brightness");
        world.lock(false);
        pc.tick(1);
        assert_eq!(pc.should(), (Some(false), Some(30)), "what the user set meanwhile stays");
    }

    #[test]
    fn a_change_from_somebody_else_stays() {
        let (_, mut pc) = pc();
        pc.set(json!({ "brightness": 20 }));
        pc.sent();
        pc.outside(json!({ "on": true, "brightness": 20 }));
        assert!(pc.offer().is_some(), "the lamp only says that it did it");
        pc.outside(json!({ "on": true, "brightness": 70 }));
        assert!(!pc.take_back());
        assert_eq!(pc.should().1, Some(70));
        // Also when it is about something else.
        pc.set(json!({ "brightness": 20 }));
        pc.sent();
        pc.outside(json!({ "on": false, "brightness": 20 }));
        assert!(!pc.take_back());
        assert_eq!(pc.should(), (Some(false), Some(20)));
    }

    #[test]
    fn a_rule_or_a_scene_in_between_ends_it() {
        let only_lamp = || rule("r", json!("pcLocked"), set_lamp(5), json!("goBackWhenItEnds"));
        for rule in [locked_dims(), only_lamp()] {
            let (world, mut pc) = pc();
            pc.save(rule);
            pc.set(json!({ "brightness": 20 }));
            world.lock(true);
            pc.tick(1);
            assert!(!pc.take_back());
            // And the other way round.
            pc.set(json!({ "brightness": 40 }));
            world.lock(false);
            pc.tick(1);
            assert!(!pc.take_back());
            assert_eq!(pc.should().1, Some(40));
        }
        let (world, mut pc) = pc();
        pc.save(locked_dims());
        pc.every(0.5);
        world.lock(true);
        pc.tick(1);
        assert!(!pc.take_back());
        pc.every(0.6);
        world.lock(false);
        pc.tick(1);
        assert!(!pc.take_back());
        assert_eq!(pc.pc_lights(), 0.6);
        pc.set(json!({ "brightness": 20 }));
        pc.ask(Ask::StartScene(SceneName { name: "Bright".into() })).unwrap();
        assert!(!pc.take_back());
        assert_eq!(pc.should().1, Some(90));
    }

    #[test]
    fn looks_come_back_with_the_parts_own() {
        let (_, mut pc) = pc();
        pc.part(LightPart::Pump, Some(dimmed(0.3)));
        let changed = |part, change, parts_lost_theirs| Changed::Lights { part, change, parts_lost_theirs };
        assert_eq!(pc.offer().unwrap().changed, changed(Some(LightPart::Pump), LookChange::Brightness, false));
        // A dragged slider: only its first step finds looks to throw away.
        for brightness in [0.8, 0.7] {
            pc.every(brightness);
        }
        assert_eq!(pc.offer().unwrap().changed, changed(None, LookChange::Brightness, true));
        assert!(pc.take_back());
        assert_eq!((pc.pc_lights(), pc.core.chosen.own.get(&LightPart::Pump)), (1.0, Some(&dimmed(0.3))));
        pc.part(LightPart::Pump, None);
        assert_eq!(pc.offer().unwrap().changed, changed(Some(LightPart::Pump), LookChange::Follows, false));
        assert!(pc.take_back());
        assert_eq!(pc.core.chosen.own.len(), 1);
    }

    #[test]
    fn a_lamp_that_was_away_is_told_once_it_is_back() {
        let (_, mut pc) = pc();
        pc.set(json!({ "brightness": 20 }));
        pc.sent();
        let health = |state| Event::Health { device: lamp(), state, reason: None };
        pc.core.hub.heard(health(HealthState::Offline), Duration::ZERO);
        assert!(pc.take_back());
        assert_eq!(pc.sent(), []);
        pc.core.hub.heard(health(HealthState::Online), Duration::ZERO);
        assert_eq!(pc.sent(), [], "it hasn't said yet what it shows");
        let state = serde_json::from_value(json!({ "on": true, "brightness": 20 })).unwrap();
        pc.core.hub.heard(Event::Light { device: lamp(), state }, Duration::ZERO);
        let back = LightState { brightness: Some(50.try_into().unwrap()), ..LightState::default() };
        assert_eq!(pc.sent(), [(lamp(), back)]);
    }
}
