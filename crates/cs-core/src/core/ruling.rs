//! Runs the user's rules. `cs-rules` decides which start and end, and `Control` who wins. What is left to the core: to
//! tell the engine about the PC, to set the PC's lights with a rule's scene, to give lamps and lights back what they had,
//! and to keep enough on disk to do that after a restart.
//!
//! A rule only ever reaches [`crate::hub::Hub::rule_lamps`] and the looks of the PC's lights. It has no way to a fan,
//! an appliance or a plug.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use cs_ipc::core::{RuleNow, RuleSave, SeenRule};
use cs_ipc::rpc::{self, RpcError};
use cs_model::control::{Moment, Source};
use cs_model::{DeviceId, LightSet, LightState};
use cs_rules::{DeviceEvent, Do, Engine, Facts, Happened, Kept, KeptRun, Rule, RuleId, Scene, When, WhenOver};
use serde_json::Value;

use super::{Core, not_kept};
use crate::rules::{Held, Journal, Lit, Noted, NotedRun, Now, SavedRules, Surroundings, overlay};
use crate::scenes::same;
use crate::store::{SavedLights, Store};

/// `cs-rules` counts on this.
const EVERY: Duration = Duration::from_secs(1);
/// Listing programs is slow.
const PROGRAMS_EVERY: Duration = Duration::from_secs(5);
/// A scene only reaches the lamps and lights that are there, so the plugins get this long to find them after a start.
const SETTLE: Duration = Duration::from_secs(10);
/// What devices reported and no tick has seen. A plugin that keeps talking must not fill the memory.
const MOST_EVENTS: usize = 64;

pub(super) struct Ruling {
    /// None when `rules.json` couldn't be read. Then nothing runs and nothing may write it.
    saved: Option<SavedRules>,
    engine: Engine,
    journal: Journal,
    /// What is on disk of it.
    written: Value,
    /// Each end as it was noted, so that rounding doesn't write the file every second.
    untils: BTreeMap<RuleId, (Moment, u64)>,
    around: Option<Box<dyn Surroundings>>,
    events: Vec<DeviceEvent>,
    programs: Option<(Moment, Option<Vec<String>>)>,
    readings: BTreeMap<String, f64>,
    next: Moment,
}

impl Default for Ruling {
    fn default() -> Self {
        Self {
            saved: Some(SavedRules::default()),
            engine: Engine::default(),
            journal: Journal::default(),
            written: Journal::default().write(),
            untils: BTreeMap::new(),
            around: None,
            events: Vec::new(),
            programs: None,
            readings: BTreeMap::new(),
            next: SETTLE,
        }
    }
}

impl Ruling {
    fn list(&self) -> &[Rule] {
        self.saved.as_ref().map(SavedRules::list).unwrap_or_default()
    }

    fn noted(&mut self, id: &RuleId) -> &mut Noted {
        self.journal.rules.entry(id.clone()).or_default()
    }

    /// Only the looks that were there before a rule's scene, so that a change by the user can go there too.
    pub(super) fn looks_before(&mut self) -> Option<&mut SavedLights> {
        self.journal.lights.as_mut().map(|lit| &mut lit.before)
    }

    /// A scene that the user picks now ends no rule, so taking it back leaves no rule out.
    pub(super) fn are_quiet(&self) -> bool {
        let Journal { rules, lamps, lights } = &self.journal;
        self.engine.is_quiet() && lamps.is_empty() && lights.is_none() && rules.values().all(|noted| noted.run.is_none())
    }

    pub(super) fn held(&self, lamp: &DeviceId) -> Option<&Held> {
        self.journal.lamps.get(lamp)
    }

    pub(super) fn hold_again(&mut self, lamp: &DeviceId, held: Option<Held>) {
        match held {
            Some(held) => drop(self.journal.lamps.insert(lamp.clone(), held)),
            None => drop(self.journal.lamps.remove(lamp)),
        }
    }

    pub(super) fn lit(&self) -> Option<&Lit> {
        self.journal.lights.as_ref()
    }

    pub(super) fn lit_again(&mut self, lit: Option<Lit>) {
        self.journal.lights = lit;
    }

    fn programs(&mut self, now: Moment) -> Option<Vec<String>> {
        let needed = self.list().iter().any(|r| r.enabled && matches!(r.when, When::GameRuns | When::ProgramRuns(_)));
        if !needed {
            self.programs = None;
            return None;
        }
        let old = self.programs.as_ref().is_none_or(|(at, _)| now.saturating_sub(*at) >= PROGRAMS_EVERY);
        if old {
            self.programs = self.around.as_mut().map(|around| (now, around.programs()));
        }
        self.programs.as_ref().and_then(|(_, programs)| programs.clone())
    }

    /// Notes what the engine needs after a restart.
    fn note_runs(&mut self, now: Moment, time: Now) {
        let mut kept: BTreeMap<RuleId, Kept> = self.engine.keeps().into_iter().map(|k| (k.rule.clone(), k)).collect();
        let ids: Vec<RuleId> = self.list().iter().map(|rule| rule.id.clone()).collect();
        self.journal.rules.retain(|id, _| ids.contains(id));
        for id in ids {
            let kept = kept.remove(&id);
            let run = kept.as_ref().and_then(|kept| kept.run).map(|run| {
                let until = run.until.map(|until| {
                    let noted = self.untils.get(&id).filter(|(moment, _)| *moment == until).map(|(_, unix)| *unix);
                    let unix = noted.unwrap_or_else(|| time.unix.saturating_add(until.saturating_sub(now).as_secs()));
                    self.untils.insert(id.clone(), (until, unix));
                    unix
                });
                NotedRun { order: u32::try_from(run.order).unwrap_or(u32::MAX), until }
            });
            let noted = self.noted(&id);
            noted.run = run;
            noted.was_true = kept.as_ref().is_some_and(|kept| kept.was_true);
            noted.done_on = kept.and_then(|kept| kept.done_on);
        }
        self.journal.rules.retain(|_, noted| *noted != Noted::default());
    }

    /// If it can't be saved now, the next change saves it too.
    pub(super) fn save(&mut self, store: Option<&Store>) {
        let state = self.journal.write();
        if state != self.written && store.is_none_or(|store| store.save_rule_state(&state).is_ok()) {
            self.written = state;
        }
    }
}

impl Core {
    /// After [`Core::use_store`]. Without it the rules are kept and shown, and none of them runs.
    pub fn use_surroundings(&mut self, mut around: Box<dyn Surroundings>) {
        let (now, time) = (self.now(), around.now());
        let rules = &mut self.rules;
        rules.around = Some(around);
        let kept: Vec<Kept> = rules
            .journal
            .rules
            .iter()
            .map(|(id, noted)| {
                let run = noted.run.map(|run| {
                    let until = run.until.map(|unix| {
                        let moment = now.saturating_add(Duration::from_secs(unix.saturating_sub(time.unix)));
                        rules.untils.insert(id.clone(), (moment, unix));
                        moment
                    });
                    KeptRun { order: run.order.into(), until }
                });
                Kept { rule: id.clone(), run, was_true: noted.was_true, done_on: noted.done_on }
            })
            .collect();
        rules.engine.restore(&kept, now);
        self.drop_stray_wishes();
        self.tell_rules();
    }

    /// After a restart: only a rule that runs, or one that stays, still asks for something. The rest would never end.
    fn drop_stray_wishes(&mut self) {
        let running: BTreeSet<String> = self.rules.engine.running().map(RuleId::in_control).collect();
        let stays = self.rules.list().iter().filter(|rule| rule.enabled && rule.then == WhenOver::Stay);
        let stays: BTreeSet<String> = stays.map(|rule| rule.id.in_control()).collect();
        let control = self.hub.control();
        control.retain(|_, source| match source {
            Source::Rule(name) => running.contains(name) || stays.contains(name),
            _ => true,
        });
        if let Some(gone) = control.scene_rule().filter(|name| !running.contains(*name)).map(str::to_owned) {
            control.end_rule(&gone);
        }
    }

    pub(super) fn load_rules(&mut self, store: &Store) {
        self.rules.saved = store.rules().ok();
        self.rules.journal = store.rule_state();
        self.rules.written = self.rules.journal.write();
        let list = self.rules.list().to_vec();
        // The user may have picked something newer, in a run that couldn't read or write this file. That stays.
        let shown = self.chosen.from_scene.names();
        let shows = |rule: &Rule| matches!(&rule.action, Do::Scene(name) if shown.iter().any(|shown| same(shown, name)));
        self.rules.journal.lights.take_if(|lit| !list.iter().any(|rule| rule.id == lit.rule && shows(rule)));
        // Nothing runs yet, so nothing can end here.
        let _ = self.rules.engine.set_rules(self.hub.control(), list);
        self.tell_rules();
    }

    /// When the rules want to be looked at next.
    pub(super) fn rules_wake(&self) -> Option<Moment> {
        let rules = &self.rules;
        let held = !rules.journal.lamps.is_empty() || rules.journal.lights.is_some();
        let work = rules.around.is_some() && rules.saved.is_some() && (held || !rules.list().is_empty());
        work.then_some(rules.next)
    }

    pub(super) fn run_rules(&mut self, now: Moment) {
        if self.rules_wake().is_none_or(|at| at > now) {
            return;
        }
        self.rules.next = now + EVERY;
        let programs = self.rules.programs(now);
        let Some(around) = &mut self.rules.around else { return };
        let (time, locked) = (around.now(), around.locked());
        self.rules.readings = around.readings();
        let events = std::mem::take(&mut self.rules.events);
        let allowed: BTreeSet<DeviceId> = self.hub.rule_lamps().cloned().collect();
        let scenes: Vec<Scene> = self
            .scenes
            .iter()
            .flat_map(|scenes| scenes.list())
            .map(|scene| Scene { name: scene.name.clone(), wants: self.hub.scene_wants(&scene.lamps) })
            .collect();
        let before: BTreeMap<DeviceId, LightState> = allowed.iter().map(|lamp| (lamp.clone(), self.hub.stands(lamp))).collect();
        let facts = Facts {
            now,
            clock: time.clock,
            locked,
            programs: programs.as_deref(),
            extra_games: &[],
            events: &events,
            readings: &self.rules.readings,
            // The lock, game and night rules are still today's app's. The core runs none of them.
            built_in: false,
            scenes: &scenes,
            allowed: &allowed,
        };
        let wanted = self.hub.wanted_of_lamps();
        let happened = self.rules.engine.tick(self.hub.control(), &facts);
        for happened in happened {
            match happened {
                Happened::Started(id) => {
                    let rule = self.rules.list().iter().find(|rule| rule.id == id);
                    let did = rule.is_some_and(|rule| match &rule.action {
                        Do::Scene(name) => self.scenes.as_ref().is_some_and(|scenes| scenes.find(name).is_some()),
                        Do::Set(set) => allowed.contains(&set.device),
                    });
                    let noted = self.rules.noted(&id);
                    noted.why = None;
                    if did {
                        noted.ran = Some(time.unix);
                    }
                }
                Happened::Ended(id, why) => self.rules.noted(&id).why = Some(why),
                Happened::Shows { rule, scene, stays } => self.rule_lights(rule, &scene, stays),
                // Seen below, together with a scene that is gone after a restart.
                Happened::WentBack(_) => {}
            }
        }
        if self.rules.engine.showing().is_none()
            && let Some(lit) = self.rules.journal.lights.take()
        {
            self.restore_looks(&lit.before);
        }
        self.hold_lamps(&before, now);
        self.hub.rules_asked(&wanted, now);
        self.rules.note_runs(now, time);
        self.rules.save(self.store.as_ref());
        self.keep_control();
        self.tell_rules();
    }

    /// Notes what a lamp had before the first rule took it, and gives it that back after the last.
    fn hold_lamps(&mut self, before: &BTreeMap<DeviceId, LightState>, now: Moment) {
        let running: BTreeSet<RuleId> = self.rules.engine.running().cloned().collect();
        for (lamp, before) in before {
            let on: Vec<RuleId> = self
                .hub
                .rules_on(lamp)
                .filter_map(|name| name.strip_prefix("user:")?.parse().ok())
                // One that stays has nothing to give back.
                .filter(|id| running.contains(id))
                .collect();
            let journal = &mut self.rules.journal;
            if on.is_empty() || !(journal.lamps.contains_key(lamp) || journal.may_hold_more()) {
                continue;
            }
            let (hand, set) = (LightState::default(), LightState::default());
            let new = || Held { before: before.clone(), hand, set, rules: BTreeSet::new() };
            let held = journal.lamps.entry(lamp.clone()).or_insert_with(new);
            held.rules.extend(on);
            overlay(&mut held.set, &self.hub.set_by_rules(lamp));
        }
        let hub = &mut self.hub;
        self.rules.journal.lamps.retain(|lamp, held| {
            held.rules.retain(|id| running.contains(id));
            !held.rules.is_empty() || !hub.rest_on(lamp, &held.after(), &held.set, now)
        });
    }

    /// The PC's lights with a rule's scene. One that doesn't stay gives them back later.
    fn rule_lights(&mut self, rule: RuleId, scene: &str, stays: bool) {
        let Some(scene) = self.scenes.as_ref().and_then(|scenes| scenes.find(scene)).cloned() else { return };
        let before = self.rules.journal.lights.take().map(|lit| lit.before);
        if !stays && !scene.lights.is_empty() {
            let base = before.clone().unwrap_or_else(|| self.chosen.clone());
            self.rules.journal.lights = Some(Lit { rule, before: base });
        }
        // On disk before the lights change, or a crash in between would forget what to give back.
        self.rules.save(self.store.as_ref());
        if let Some(before) = before {
            self.restore_looks(&before);
        }
        // What can't be saved shows all the same, and the next change saves it.
        let _ = self.scene_lights(&scene.name, &scene.lights, &mut Vec::new());
    }

    fn restore_looks(&mut self, before: &SavedLights) {
        self.chosen.looks_from(before);
        self.lights.picked(|_| true);
        let _ = self.keep_lights();
    }

    /// A plugin reported something.
    pub(super) fn happened(&mut self, event: DeviceEvent) {
        let wanted = self.rules.list().iter().any(|r| r.enabled && matches!(&r.when, When::Device(e) if *e == event));
        if wanted && self.rules.events.len() < MOST_EVENTS {
            self.rules.events.push(event);
            self.rules_look_soon();
        }
    }

    /// Something happened that a rule should hear of now, or a device came, or is something else now: a rule lets go of
    /// one that is no lamp before anything goes to it. The wait after a start still holds.
    pub(super) fn rules_look_soon(&mut self) {
        self.rules.next = self.rules.next.min(SETTLE.max(self.now()));
    }

    /// The user picked a scene. That is the end of every rule, and nothing of theirs comes back.
    pub(super) fn rules_scene_picked(&mut self) {
        for happened in self.rules.engine.scene_picked() {
            if let Happened::Ended(id, why) = happened {
                self.rules.noted(&id).why = Some(why);
            }
        }
        // Also what isn't restored yet must not come back.
        self.rules.journal.rules.values_mut().for_each(|noted| noted.run = None);
        self.rules.journal.lamps.clear();
        self.rules.journal.lights = None;
        self.rules.save(self.store.as_ref());
        self.tell_rules();
    }

    /// What the user changes on a lamp that a rule holds stays after the rule.
    pub(super) fn lamp_by_hand(&mut self, device: &DeviceId, set: &LightSet) {
        if let Some(held) = self.rules.journal.lamps.get_mut(device) {
            overlay(&mut held.hand, set.get());
            self.rules.save(self.store.as_ref());
        }
    }

    pub(super) fn lamp_given_back(&mut self, device: &DeviceId) {
        if let Some(held) = self.rules.journal.lamps.get_mut(device) {
            held.hand = LightState::default();
            self.rules.save(self.store.as_ref());
        }
    }

    /// Only over the rule that the window knew: another window, or an answer that got lost, may have changed it.
    pub(super) fn save_rule(&mut self, RuleSave { rule, was }: RuleSave) -> Result<(), RpcError> {
        self.change_rules(|rules| match rules.list().iter().find(|now| now.id == rule.id) {
            Some(now) if Some(now) != was.as_ref() && *now != rule => {
                Err("This rule was changed meanwhile, so your change wasn't kept. Look at it again.".into())
            }
            None if was.is_some() => Err("This rule was deleted meanwhile, so your change wasn't kept.".into()),
            _ => rules.put(rule),
        })
    }

    pub(super) fn delete_rule(&mut self, id: &RuleId) -> Result<(), RpcError> {
        self.change_rules(|rules| rules.delete(id))
    }

    /// Changes the list, and keeps it only if it could be saved.
    fn change_rules(&mut self, change: impl FnOnce(&mut SavedRules) -> Result<(), String>) -> Result<(), RpcError> {
        let unread = || RpcError::new(rpc::code::INTERNAL, "rules.json couldn't be read, so rules can't be used or changed.");
        let mut saved = self.rules.saved.clone().ok_or_else(unread)?;
        change(&mut saved).map_err(|why| RpcError::new(rpc::code::INVALID_PARAMS, why))?;
        if let Some(store) = &self.store {
            store.save_rules(&saved).map_err(|why| not_kept("saved", &why))?;
        }
        let list = saved.list().to_vec();
        self.rules.saved = Some(saved);
        self.rules.journal.rules.retain(|id, _| list.iter().any(|rule| rule.id == *id));
        let (now, wanted) = (self.now(), self.hub.wanted_of_lamps());
        // The list was checked, so none is refused.
        let (happened, _) = self.rules.engine.set_rules(self.hub.control(), list);
        self.hub.rules_asked(&wanted, now);
        for happened in happened {
            if let Happened::Ended(id, why) = happened
                && self.rules.list().iter().any(|rule| rule.id == id)
            {
                self.rules.untils.remove(&id);
                let noted = self.rules.noted(&id);
                (noted.why, noted.run) = (Some(why), None);
            }
        }
        // What has to start, end or be given back happens now.
        self.rules_look_soon();
        self.rules.save(self.store.as_ref());
        self.tell_rules();
        Ok(())
    }

    /// Saves the rules with the scene's new name, and gives them back for [`Core::renamed_in_rules`]. None when no rule
    /// shows that scene, or when the rules couldn't be read: then none runs, and their file is left alone.
    pub(super) fn rename_in_rules(&mut self, from: &str, to: &str) -> Result<Option<SavedRules>, RpcError> {
        let Some(mut saved) = self.rules.saved.clone() else { return Ok(None) };
        if !saved.rename_scene(from, to) {
            return Ok(None);
        }
        if let Some(store) = &self.store {
            store.save_rules(&saved).map_err(|why| not_kept("renamed, because its rules can't be saved", &why))?;
        }
        Ok(Some(saved))
    }

    /// The scene kept its old name after all, so the file gets the old rules again.
    pub(super) fn keep_old_rules(&self, renamed: Option<SavedRules>) {
        if let (Some(_), Some(store), Some(old)) = (renamed, &self.store, &self.rules.saved) {
            // If this fails too, the next change of a rule writes them.
            let _ = store.save_rules(old);
        }
    }

    /// A rule that shows the scene runs on.
    pub(super) fn renamed_in_rules(&mut self, renamed: Option<SavedRules>, from: &str, to: &str) {
        self.rules.engine.rename_scene(from, to);
        if let Some(saved) = renamed {
            self.rules.saved = Some(saved);
        }
        self.tell_rules();
    }

    fn tell_rules(&mut self) {
        let lamps: BTreeSet<DeviceId> = self.hub.rule_lamps().cloned().collect();
        let running: BTreeSet<&RuleId> = self.rules.engine.running().collect();
        let seen = self.rules.list().iter().map(|rule| {
            let noted = self.rules.journal.rules.get(&rule.id);
            let scene_gone = matches!(&rule.action, Do::Scene(name)
                if self.scenes.as_ref().is_none_or(|scenes| scenes.find(name).is_none()));
            let no_reading = self.rules.around.is_some()
                && matches!(&rule.when, When::ReadingOver { reading, .. } if !self.rules.readings.contains_key(reading));
            let state = if scene_gone {
                RuleNow::NoScene
            } else if running.contains(&rule.id) {
                let behind = matches!(rule.action, Do::Scene(_)) && self.rules.engine.showing() != Some(&rule.id);
                if behind { RuleNow::Waits } else { RuleNow::Running }
            } else if matches!(&rule.action, Do::Set(set) if !lamps.contains(&set.device)) {
                RuleNow::NoDevice
            } else if no_reading {
                RuleNow::NoReading
            } else {
                noted.and_then(|noted| noted.why).map_or(RuleNow::Idle, |why| RuleNow::Ended { why })
            };
            SeenRule { rule: rule.clone(), ran: noted.and_then(|noted| noted.ran), state }
        });
        let seen = seen.collect();
        self.hub.rules(seen);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use cs_ipc::core::{Ask, LightPart, LightsLook, PartLook, RuleName, SceneLamps, SceneLights, SceneName};
    use cs_model::{CapabilityKind, PartKind, PluginId};
    use cs_plugin_host::{Event, State};
    use cs_plugin_protocol::messages::HealthState;
    use cs_rules::{LocalClock, Why};
    use serde_json::json;
    use tokio::sync::oneshot;

    use super::*;
    use crate::hub::Went;
    use crate::lights::tests::device;
    use crate::store::Vault;

    const DAY: u64 = 24 * 3600;
    pub(crate) const NOON: u64 = 10 * DAY + 12 * 3600;

    struct World {
        unix: u64,
        locked: Option<bool>,
        programs: Option<Vec<String>>,
        readings: BTreeMap<String, f64>,
    }

    #[derive(Clone)]
    pub(crate) struct Pretend(Arc<Mutex<World>>);

    impl Pretend {
        pub(crate) fn at(unix: u64) -> Self {
            let world = World { unix, locked: Some(false), programs: Some(Vec::new()), readings: BTreeMap::new() };
            Self(Arc::new(Mutex::new(world)))
        }
        pub(crate) fn lock(&self, locked: bool) {
            self.0.lock().unwrap().locked = Some(locked);
        }
        fn run(&self, names: &[&str]) {
            let paths = names.iter().map(|name| format!(r"C:\Tools\{name}.exe")).collect();
            self.0.lock().unwrap().programs = Some(paths);
        }
    }

    impl Surroundings for Pretend {
        fn now(&mut self) -> Now {
            let unix = self.0.lock().unwrap().unix;
            let (hour, minute) = ((unix % DAY / 3600) as u8, (unix % 3600 / 60) as u8);
            Now { unix, clock: LocalClock::new((unix / DAY) as u32, hour, minute).unwrap() }
        }
        fn locked(&mut self) -> Option<bool> {
            self.0.lock().unwrap().locked
        }
        fn programs(&mut self) -> Option<Vec<String>> {
            self.0.lock().unwrap().programs.clone()
        }
        fn readings(&mut self) -> BTreeMap<String, f64> {
            self.0.lock().unwrap().readings.clone()
        }
    }

    struct NoVault;
    impl Vault for NoVault {
        fn seal(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn open(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("controlspawn-ruling-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    fn plugin() -> PluginId {
        "com.example.lamp".parse().unwrap()
    }
    pub(crate) fn lamp() -> DeviceId {
        plugin().device("1").unwrap()
    }
    pub(crate) fn dimmed(brightness: f64) -> LightsLook {
        LightsLook { brightness, ..LightsLook::default() }
    }
    fn scene(name: &str, brightness: u8, pc: f64) -> cs_ipc::core::Scene {
        let lamps = serde_json::from_value(json!({ "on": true, "brightness": brightness })).unwrap();
        cs_ipc::core::Scene {
            name: name.into(),
            lights: SceneLights { all: Some(dimmed(pc)), parts: BTreeMap::new() },
            lamps: SceneLamps { all: Some(lamps), own: BTreeMap::new() },
        }
    }
    pub(crate) fn rule(id: &str, when: Value, action: Value, then: Value) -> Rule {
        serde_json::from_value(json!({ "id": id, "enabled": true, "when": when, "do": action, "then": then })).unwrap()
    }
    pub(crate) fn locked_dims() -> Rule {
        rule("r", json!("pcLocked"), json!({ "scene": "Dim" }), json!("goBackWhenItEnds"))
    }
    pub(crate) fn set_lamp(percent: u8) -> Value {
        json!({ "set": { "device": "com.example.lamp:1", "brightness": percent } })
    }
    fn done() -> DeviceEvent {
        DeviceEvent { device: "com.example.oven:1".parse().unwrap(), event: "done".into() }
    }

    /// A core with one lamp that is on, and the PC's memory lights. No plugin runs: the hub hears what one would say.
    pub(crate) struct Pc {
        pub(crate) core: Core,
        world: Pretend,
        seconds: u64,
    }

    impl Pc {
        pub(crate) fn new(world: &Pretend, folder: Option<&PathBuf>, brightness: u8) -> Self {
            let (mut core, _) = Core::new();
            core.colour_memory_too();
            if let Some(folder) = folder {
                core.use_store(Store::new(folder.clone(), NoVault));
            }
            core.hub.add_plugin(plugin(), "Lamps".into());
            core.hub.plugin_state(&plugin(), State::Running { since: Duration::ZERO });
            let mut pc = Self { core, world: world.clone(), seconds: SETTLE.as_secs() };
            pc.add("1", vec![CapabilityKind::Light], brightness);
            pc.core.lights.are(&[device("memory", PartKind::Memory, 10)]);
            if !pc.core.chosen.on {
                pc.core.set_lights(true, LightsLook::default()).unwrap();
            }
            if pc.core.scenes.as_ref().unwrap().find("Dim").is_none() {
                pc.core.put_scene(scene("Dim", 10, 0.2)).unwrap();
                pc.core.put_scene(scene("Bright", 90, 0.9)).unwrap();
            }
            pc.core.use_surroundings(Box::new(world.clone()));
            pc
        }

        pub(crate) fn add(&mut self, local: &str, capabilities: Vec<CapabilityKind>, brightness: u8) {
            let device = plugin().device(local).unwrap();
            let state = serde_json::from_value(json!({ "on": true, "brightness": brightness })).unwrap();
            for event in [
                Event::Added { device: device.clone(), name: local.into(), model: None, capabilities },
                Event::Health { device: device.clone(), state: HealthState::Online, reason: None },
                Event::Light { device, state },
            ] {
                self.core.hub.heard(event, Duration::ZERO);
            }
        }

        fn health(&mut self, state: HealthState) {
            let event = Event::Health { device: lamp(), state, reason: None };
            self.core.hub.heard(event, Duration::from_secs(self.seconds));
        }
        fn shows(&mut self, brightness: u8) {
            let state = serde_json::from_value(json!({ "on": true, "brightness": brightness })).unwrap();
            self.core.hub.heard(Event::Light { device: lamp(), state }, Duration::from_secs(self.seconds));
        }

        pub(crate) fn save(&mut self, rule: Rule) {
            let was = self.core.rules.list().iter().find(|now| now.id == rule.id).cloned();
            self.ask(Ask::SaveRule(RuleSave { rule, was })).unwrap();
        }
        pub(crate) fn ask(&mut self, ask: Ask) -> Result<Value, RpcError> {
            let (answer, mut answered) = oneshot::channel();
            self.core.asked(ask, answer);
            answered.try_recv().unwrap()
        }
        pub(crate) fn tick(&mut self, seconds: u64) {
            self.seconds += seconds;
            self.world.0.lock().unwrap().unix += seconds;
            self.core.run_rules(Duration::from_secs(self.seconds));
        }

        /// What the lamp should show.
        pub(crate) fn wanted(&self) -> Option<u8> {
            let devices = self.core.hub.snapshot().devices;
            let found = devices.iter().find(|d| d.id == lamp()).unwrap();
            found.wanted.brightness.map(|b| b.get())
        }
        /// Everything that would go out now.
        pub(crate) fn sent(&mut self) -> Vec<(DeviceId, LightState)> {
            let now = Duration::from_secs(self.seconds);
            let mut sent = Vec::new();
            while let Some(change) = self.core.hub.next_change(now) {
                // It arrived. A lamp that is still busy gets nothing, which would prove nothing.
                self.core.hub.done(&change, &Went::Well, now);
                sent.push((change.device.clone(), change.set.get().clone()));
            }
            sent
        }
        fn seen(&self, id: &str) -> SeenRule {
            let rules = self.core.hub.snapshot().rules;
            rules.into_iter().find(|seen| seen.rule.id.as_str() == id).unwrap()
        }
        fn state(&self, id: &str) -> RuleNow {
            self.seen(id).state
        }
        pub(crate) fn pc_lights(&self) -> f64 {
            self.core.chosen.look.brightness
        }
    }

    const OVER: RuleNow = RuleNow::Ended { why: Why::Over };

    #[test]
    fn a_locked_pc_sets_the_scene_and_goes_back() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(locked_dims());
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.seen("r").ran, pc.wanted()), (RuleNow::Idle, None, None));
        world.lock(true);
        pc.tick(1);
        assert_eq!((pc.wanted(), pc.pc_lights()), (Some(10), 0.2));
        assert_eq!((pc.state("r"), pc.seen("r").ran), (RuleNow::Running, Some(NOON + 2)));
        // A state that nobody can tell ends nothing.
        world.0.lock().unwrap().locked = None;
        pc.tick(1);
        assert_eq!(pc.state("r"), RuleNow::Running);
        world.lock(false);
        pc.tick(1);
        assert_eq!((pc.wanted(), pc.pc_lights(), pc.state("r")), (Some(50), 1.0, OVER));
        assert_eq!(pc.seen("r").ran, Some(NOON + 2));
    }

    #[test]
    fn a_short_gap_loses_nothing_that_a_rule_did() {
        // Whether the rule starts or ends then, how long the lamp is away, and what goes to it when it is back as it was.
        for (starts, seconds, gets) in [(true, 5, Some(10)), (true, 90, None), (false, 5, Some(50)), (false, 90, None)] {
            let world = Pretend::at(NOON);
            let mut pc = Pc::new(&world, None, 50);
            pc.save(locked_dims());
            pc.tick(1);
            if !starts {
                world.lock(true);
                pc.tick(1);
                pc.sent();
                pc.shows(10);
            }
            world.lock(starts);
            pc.tick(1);
            assert_eq!(pc.sent().len(), 1, "it was lost before it took that");
            pc.health(HealthState::Offline);
            pc.tick(seconds);
            pc.health(HealthState::Online);
            pc.tick(1);
            assert_eq!(pc.sent(), [], "it hasn't said yet what it shows");
            pc.shows(if starts { 50 } else { 10 });
            pc.tick(1);
            let sent: Vec<_> = pc.sent().iter().filter_map(|(_, set)| set.brightness.map(|b| b.get())).collect();
            assert_eq!(sent, gets.into_iter().collect::<Vec<_>>(), "starts: {starts}, {seconds} s");
        }
    }

    #[test]
    fn a_rule_that_came_and_went_while_the_lamp_was_away_overrules_nobody() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(rule("r", json!("pcLocked"), set_lamp(5), json!("goBackWhenItEnds")));
        pc.tick(1);
        pc.core.start_scene("Bright").unwrap();
        assert_eq!(pc.sent().len(), 1);
        pc.shows(90);
        pc.health(HealthState::Offline);
        for locked in [true, false] {
            world.lock(locked);
            pc.tick(1);
        }
        pc.health(HealthState::Online);
        // Somebody dimmed it at the lamp itself.
        pc.shows(40);
        assert_eq!((pc.sent(), pc.wanted()), (vec![], Some(40)));
    }

    #[test]
    fn a_lamp_that_was_away_when_its_rule_ended_gets_back_what_nobody_changed() {
        for (scene_below, shows, gets) in [(false, 10, Some(50)), (true, 10, Some(90)), (false, 70, None), (true, 70, None)] {
            let world = Pretend::at(NOON);
            let mut pc = Pc::new(&world, None, 50);
            if scene_below {
                pc.core.start_scene("Bright").unwrap();
                pc.sent();
                pc.shows(90);
            }
            pc.save(locked_dims());
            world.lock(true);
            pc.tick(1);
            pc.sent();
            pc.shows(10);
            pc.health(HealthState::Offline);
            world.lock(false);
            // Its age doesn't matter: what counts is that it still shows what the rule set.
            pc.tick(3600);
            pc.health(HealthState::Online);
            pc.shows(shows);
            pc.tick(1);
            let sent: Vec<_> = pc.sent().iter().filter_map(|(_, set)| set.brightness.map(|b| b.get())).collect();
            assert_eq!(sent, gets.into_iter().collect::<Vec<_>>(), "scene: {scene_below}, back at {shows}");

            // A week later the wall switch says how it is, not an old rule.
            pc.shows(gets.unwrap_or(shows));
            pc.health(HealthState::Offline);
            pc.tick(7 * 24 * 3600);
            pc.health(HealthState::Online);
            pc.shows(33);
            pc.tick(1);
            assert_eq!(pc.sent(), [], "scene: {scene_below}, back at {shows}");
        }
    }

    #[test]
    fn what_somebody_set_while_the_core_was_stopped_stays() {
        // What the lamp shows when the core starts again, and whether the file knows what the rule had set.
        for (shows, knows, gets) in [(10, true, Some(50)), (70, true, None), (10, false, None)] {
            let folder = folder(&format!("stopped-{shows}-{knows}"));
            let world = Pretend::at(NOON);
            let mut pc = Pc::new(&world, Some(&folder), 50);
            pc.save(locked_dims());
            world.lock(true);
            pc.tick(1);
            pc.sent();
            drop(pc);
            if !knows {
                let path = folder.join("rules-state.json");
                let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                file["lamps"]["com.example.lamp:1"].as_object_mut().unwrap().remove("set").unwrap();
                std::fs::write(&path, file.to_string()).unwrap();
            }
            world.lock(false);
            let mut pc = Pc::new(&world, Some(&folder), shows);
            pc.tick(1);
            pc.tick(1);
            assert_eq!(pc.state("r"), OVER);
            let sent: Vec<_> = pc.sent().iter().filter_map(|(_, set)| set.brightness.map(|b| b.get())).collect();
            assert_eq!(sent, gets.into_iter().collect::<Vec<_>>(), "{shows} {knows}");
            drop(pc);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn a_program_and_a_game_start_their_rules() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        for (id, when, path) in [
            ("program", json!({ "programRuns": "demo.exe" }), r"C:\Tools\Demo.exe"),
            ("game", json!("gameRuns"), r"D:\steamapps\common\Some Game\some.exe"),
        ] {
            pc.save(rule(id, when, set_lamp(20), json!("goBackWhenItEnds")));
            pc.tick(5);
            assert_eq!(pc.state(id), RuleNow::Idle);
            world.0.lock().unwrap().programs = Some(vec![path.into()]);
            pc.tick(5);
            assert_eq!((pc.state(id), pc.wanted()), (RuleNow::Running, Some(20)), "{path}");
            // A list that doesn't arrive ends nothing.
            world.0.lock().unwrap().programs = None;
            pc.tick(5);
            assert_eq!(pc.state(id), RuleNow::Running);
            world.run(&[]);
            pc.tick(5);
            assert_eq!((pc.state(id), pc.wanted()), (OVER, Some(50)), "{path}");
            pc.ask(Ask::DeleteRule(RuleName { id: id.parse().unwrap() })).unwrap();
        }
    }

    #[test]
    fn a_time_over_midnight_and_a_devices_event_start_their_rules() {
        let world = Pretend::at(10 * DAY + 23 * 3600 + 59 * 60);
        let mut pc = Pc::new(&world, None, 50);
        let after = json!({ "goBackAfterMinutes": 1 });
        pc.save(rule("t", json!({ "time": "00:00" }), set_lamp(20), after.clone()));
        pc.tick(1);
        assert_eq!(pc.wanted(), None);
        pc.tick(60);
        assert_eq!((pc.state("t"), pc.wanted()), (RuleNow::Running, Some(20)));
        pc.tick(60);
        assert_eq!((pc.state("t"), pc.wanted()), (RuleNow::Ended { why: Why::TimeUp }, Some(50)));

        let event = json!({ "device": { "device": "com.example.oven:1", "event": "done" } });
        pc.save(rule("d", event, set_lamp(30), after));
        pc.core.happened(DeviceEvent { event: "other".into(), ..done() });
        pc.tick(1);
        assert_eq!(pc.state("d"), RuleNow::Idle);
        pc.core.happened(done());
        pc.tick(1);
        assert_eq!((pc.state("d"), pc.wanted()), (RuleNow::Running, Some(30)));
    }

    #[test]
    fn a_reading_has_to_stay_over_its_limit() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        let hot = json!({ "readingOver": { "reading": "cpu", "limit": 80.0, "minutes": 2 } });
        pc.save(rule("h", hot, set_lamp(20), json!("goBackWhenItEnds")));
        pc.tick(1);
        assert_eq!(pc.state("h"), RuleNow::NoReading);
        world.0.lock().unwrap().readings.insert("cpu".into(), 90.0);
        (0..4).for_each(|_| pc.tick(30));
        assert_eq!(pc.state("h"), RuleNow::Idle, "90 seconds are proven");
        pc.tick(30);
        assert_eq!((pc.state("h"), pc.wanted()), (RuleNow::Running, Some(20)));
    }

    #[test]
    fn no_rule_touches_a_plug_or_an_appliance() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        // Both also have a light, which would be the way in.
        pc.add("plug", vec![CapabilityKind::Light, CapabilityKind::Switch], 50);
        pc.add("oven", vec![CapabilityKind::Light, CapabilityKind::Appliance], 50);
        let mut scene = scene("Dim", 10, 0.2);
        for local in ["plug", "oven"] {
            let on = serde_json::from_value(json!({ "on": true, "brightness": 70 })).unwrap();
            scene.lamps.own.insert(plugin().device(local).unwrap(), on);
            let set = json!({ "set": { "device": format!("com.example.lamp:{local}"), "on": false } });
            pc.save(rule(local, json!("pcLocked"), set, json!("stay")));
        }
        pc.core.put_scene(scene).unwrap();
        pc.save(locked_dims());
        pc.tick(1);
        world.lock(true);
        pc.tick(1);
        let to: Vec<DeviceId> = pc.sent().into_iter().map(|(device, _)| device).collect();
        assert_eq!(to, [lamp()]);
        assert_eq!((pc.state("plug"), pc.seen("plug").ran), (RuleNow::NoDevice, None));
        assert_eq!(pc.state("oven"), RuleNow::NoDevice);
        for _ in 0..10 {
            pc.tick(60);
            assert_eq!(pc.sent(), []);
        }
    }

    #[test]
    fn of_two_rules_the_one_that_started_last_shows() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        for (program, scene) in [("a", "Dim"), ("b", "Bright")] {
            let when = json!({ "programRuns": program });
            pc.save(rule(program, when, json!({ "scene": scene }), json!("goBackWhenItEnds")));
        }
        pc.tick(5);
        for (programs, lamp, look) in [
            (&["b"][..], 90, 0.9),
            (&["a", "b"], 10, 0.2),
            (&["b"], 90, 0.9),
            (&["a", "b"], 10, 0.2),
            (&["a"], 10, 0.2),
            (&[], 50, 1.0),
            // In the same second the lower one in the list is the newer one.
            (&["a", "b"], 90, 0.9),
        ] {
            world.run(programs);
            pc.tick(5);
            assert_eq!((pc.wanted(), pc.pc_lights()), (Some(lamp), look), "{programs:?}");
        }
        assert_eq!((pc.state("a"), pc.state("b")), (RuleNow::Waits, RuleNow::Running));
        world.run(&[]);
        pc.tick(5);
        assert_eq!((pc.wanted(), pc.pc_lights()), (Some(50), 1.0));
    }

    #[test]
    fn what_the_user_changes_while_a_rule_runs_stays() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        let set = serde_json::from_value(json!({ "brightness": 30 })).unwrap();
        pc.ask(Ask::SetLight { device: lamp(), set }).unwrap();
        let part = PartLook { part: LightPart::Memory, look: Some(dimmed(0.4)) };
        pc.ask(Ask::SetPart(part)).unwrap();
        world.lock(false);
        pc.tick(1);
        assert_eq!((pc.wanted(), pc.pc_lights()), (Some(30), 1.0));
        assert_eq!(pc.core.chosen.own.get(&LightPart::Memory), Some(&dimmed(0.4)));
    }

    #[test]
    fn a_lamp_that_is_away_gets_its_old_state_when_it_is_back() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        pc.health(HealthState::Offline);
        world.lock(false);
        pc.tick(1);
        assert_eq!((pc.wanted(), pc.sent()), (None, Vec::new()));
        pc.health(HealthState::Online);
        pc.tick(1);
        assert_eq!(pc.wanted(), None, "it hasn't said yet what it shows");
        pc.shows(50);
        pc.tick(1);
        assert_eq!(pc.wanted(), Some(50));
    }

    #[test]
    fn a_changed_or_deleted_rule_gives_back_at_once() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        pc.save(Rule { enabled: false, ..locked_dims() });
        pc.tick(0);
        assert_eq!((pc.wanted(), pc.pc_lights()), (Some(50), 1.0));
        assert_eq!(pc.state("r"), RuleNow::Ended { why: Why::Changed });
        pc.save(locked_dims());
        pc.tick(0);
        assert_eq!(pc.wanted(), Some(10));
        pc.ask(Ask::DeleteRule(RuleName { id: "r".parse().unwrap() })).unwrap();
        pc.tick(0);
        assert_eq!((pc.wanted(), pc.pc_lights()), (Some(50), 1.0));
        assert!(pc.core.hub.snapshot().rules.is_empty());
        let gone = Ask::DeleteRule(RuleName { id: "r".parse().unwrap() });
        assert_eq!(pc.ask(gone).unwrap_err().code, rpc::code::INVALID_PARAMS);
    }

    #[test]
    fn a_rule_that_can_t_run_says_why() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.save(rule("s", json!("pcLocked"), json!({ "scene": "Gone" }), json!("goBackWhenItEnds")));
        pc.tick(1);
        world.lock(true);
        pc.tick(1);
        assert_eq!((pc.state("s"), pc.seen("s").ran, pc.wanted()), (RuleNow::NoScene, None, None));
        let mut endless = locked_dims();
        endless.when = When::Time("7:00".parse().unwrap());
        let refused = pc.ask(Ask::SaveRule(RuleSave { rule: endless, was: None })).unwrap_err();
        assert_eq!(refused.code, rpc::code::INVALID_PARAMS);
    }

    #[test]
    fn a_rule_that_was_changed_meanwhile_is_kept() {
        let mut pc = Pc::new(&Pretend::at(NOON), None, 50);
        let shown = locked_dims();
        let off = Rule { enabled: false, ..shown.clone() };
        let changed = Rule { when: When::GameRuns, ..shown.clone() };
        let send = |pc: &mut Pc, rule: &Rule, was: Option<&Rule>| {
            pc.ask(Ask::SaveRule(RuleSave { rule: rule.clone(), was: was.cloned() })).map_err(|no| no.message)
        };
        let list = |pc: &Pc| pc.core.rules.list().to_vec();
        send(&mut pc, &shown, None).unwrap();
        // Somebody else changes it, and then this window switches off what it still shows.
        send(&mut pc, &changed, Some(&shown)).unwrap();
        for was in [Some(&shown), None] {
            assert!(send(&mut pc, &off, was).unwrap_err().contains("changed meanwhile"));
            assert_eq!(list(&pc), std::slice::from_ref(&changed));
        }
        // Sent again because the answer got lost: it is so already.
        send(&mut pc, &changed, Some(&shown)).unwrap();
        pc.ask(Ask::DeleteRule(RuleName { id: shown.id.clone() })).unwrap();
        assert!(send(&mut pc, &off, Some(&changed)).unwrap_err().contains("deleted meanwhile"));
        assert_eq!(list(&pc), []);
    }

    #[test]
    fn after_a_restart_nothing_runs_twice_and_a_running_rule_ends() {
        let (world, folder) = (Pretend::at(NOON), folder("restart"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        let ran = pc.seen("r").ran;
        drop(pc);

        // The lamp still shows what the rule did.
        let mut pc = Pc::new(&world, Some(&folder), 10);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.seen("r").ran, pc.pc_lights()), (RuleNow::Running, ran, 0.2));
        assert_eq!(pc.sent(), []);
        world.lock(false);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.wanted(), pc.pc_lights()), (OVER, Some(50), 1.0));
        assert_eq!(pc.sent().len(), 1);
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_scene_picked_while_the_file_could_not_be_read_stays() {
        let (world, folder) = (Pretend::at(NOON), folder("unread"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        drop(pc);

        // A folder in its place can't be read.
        let (file, away) = (folder.join("rules-state.json"), folder.join("away.json"));
        std::fs::rename(&file, &away).unwrap();
        std::fs::create_dir(&file).unwrap();
        world.lock(false);
        let mut pc = Pc::new(&world, Some(&folder), 10);
        pc.tick(1);
        pc.ask(Ask::StartScene(SceneName { name: "Bright".into() })).unwrap();
        pc.tick(1);
        drop(pc);

        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&away, &file).unwrap();
        let mut pc = Pc::new(&world, Some(&folder), 90);
        pc.tick(1);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.pc_lights()), (OVER, 0.9));
        assert!(pc.sent().iter().all(|(_, set)| set.brightness.is_none()), "the lamp stays as bright as it is");
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_rule_that_ended_while_the_core_was_away_gives_back() {
        let (world, folder) = (Pretend::at(NOON), folder("away"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        drop(pc);

        world.lock(false);
        let mut pc = Pc::new(&world, Some(&folder), 10);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.wanted(), pc.pc_lights()), (OVER, Some(50), 1.0));
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn minutes_go_on_over_a_restart() {
        for (away, ends_at_once) in [(120, false), (1000, true)] {
            let (world, folder) = (Pretend::at(NOON), folder(&format!("minutes-{away}")));
            let mut pc = Pc::new(&world, Some(&folder), 50);
            let event = json!({ "device": { "device": "com.example.oven:1", "event": "done" } });
            pc.save(rule("d", event, set_lamp(10), json!({ "goBackAfterMinutes": 5 })));
            pc.core.happened(done());
            pc.tick(1);
            drop(pc);

            world.0.lock().unwrap().unix += away;
            let mut pc = Pc::new(&world, Some(&folder), 10);
            pc.tick(1);
            if !ends_at_once {
                assert_eq!((pc.state("d"), pc.sent()), (RuleNow::Running, Vec::new()));
                pc.tick(200);
            }
            let ended = RuleNow::Ended { why: Why::TimeUp };
            assert_eq!((pc.state("d"), pc.wanted()), (ended, Some(50)), "{away}");
            drop(pc);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn a_daily_time_does_not_come_twice_when_the_clock_goes_back() {
        let (world, folder) = (Pretend::at(NOON), folder("daily"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(rule("t", json!({ "time": "12:01" }), set_lamp(20), json!("stay")));
        pc.tick(1);
        pc.tick(60);
        let ran = pc.seen("t").ran;
        assert!(ran.is_some());
        assert_eq!(pc.sent().len(), 1);
        drop(pc);

        world.0.lock().unwrap().unix = NOON;
        let mut pc = Pc::new(&world, Some(&folder), 20);
        pc.tick(1);
        pc.tick(60);
        assert_eq!((pc.seen("t").ran, pc.sent()), (ran, Vec::new()));
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_picked_scene_is_not_taken_over_again_after_a_restart() {
        let (world, folder) = (Pretend::at(NOON), folder("picked"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        pc.core.start_scene("Bright").unwrap();
        let picked = RuleNow::Ended { why: Why::ScenePicked };
        assert_eq!((pc.state("r"), pc.wanted(), pc.pc_lights()), (picked, Some(90), 0.9));
        drop(pc);

        let mut pc = Pc::new(&world, Some(&folder), 90);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.pc_lights(), pc.sent()), (picked, 0.9, Vec::new()));
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_restart_keeps_who_is_in_control_and_give_back_shows_what_is_now() {
        let (world, folder) = (Pretend::at(NOON), folder("control"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.ask(Ask::StartScene(serde_json::from_value(json!({ "name": "Bright" })).unwrap())).unwrap();
        let set = serde_json::from_value(json!({ "brightness": 30 })).unwrap();
        pc.ask(Ask::SetLight { device: lamp(), set }).unwrap();
        assert!(!pc.sent().is_empty());
        drop(pc);

        let mut pc = Pc::new(&world, Some(&folder), 30);
        let by = |pc: &Pc| pc.core.hub.snapshot().devices[0].by.clone();
        assert_eq!((by(&pc), pc.sent()), (Some(cs_ipc::core::By::App), Vec::new()));
        pc.ask(Ask::GiveBack { device: lamp() }).unwrap();
        assert_eq!((by(&pc), pc.wanted()), (Some(cs_ipc::core::By::Scene("Bright".into())), Some(90)));
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_wish_of_a_rule_that_is_gone_is_dropped_after_a_restart() {
        let (world, folder) = (Pretend::at(NOON), folder("stray"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(rule("s", json!("pcLocked"), set_lamp(20), json!("stay")));
        // A rule that stays waits to see the PC become locked.
        pc.tick(1);
        world.lock(true);
        pc.tick(1);
        assert_eq!(pc.wanted(), Some(20));
        drop(pc);

        // The rule that stays still asks.
        world.lock(false);
        assert_eq!(Pc::new(&world, Some(&folder), 20).wanted(), Some(20));
        std::fs::remove_file(folder.join("rules.json")).unwrap();
        assert_eq!(Pc::new(&world, Some(&folder), 20).wanted(), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_lamp_that_turns_out_to_be_a_plug_or_an_appliance_gets_nothing_that_was_left_for_it() {
        for other in [CapabilityKind::Switch, CapabilityKind::Appliance] {
            for left_by in ["rule", "scene", "hand", "outside"] {
                let world = Pretend::at(NOON);
                let mut pc = Pc::new(&world, None, 50);
                let dim = json!({ "on": true, "brightness": 30 });
                match left_by {
                    "rule" => {
                        pc.save(locked_dims());
                        world.lock(true);
                        pc.tick(1);
                        assert_eq!(pc.sent().len(), 1);
                        world.lock(false);
                        pc.tick(1);
                    }
                    "scene" => drop(pc.core.start_scene("Bright").unwrap()),
                    "hand" => {
                        let now = Duration::from_secs(pc.seconds);
                        pc.core.hub.set(&lamp(), &serde_json::from_value(dim).unwrap(), now).unwrap();
                    }
                    _ => {
                        let state = serde_json::from_value(dim).unwrap();
                        pc.core.hub.heard(Event::Light { device: lamp(), state }, Duration::from_secs(1));
                    }
                }
                assert_eq!(pc.sent().len(), usize::from(left_by != "outside"), "{other:?} {left_by}");
                assert!(pc.wanted().is_some(), "{other:?} {left_by}");
                let health = |pc: &mut Pc, state| {
                    pc.core.hub.heard(Event::Health { device: lamp(), state, reason: None }, Duration::ZERO);
                };
                health(&mut pc, HealthState::Offline);
                let capabilities = vec![CapabilityKind::Light, other];
                let added = Event::Added { device: lamp(), name: "1".into(), model: None, capabilities };
                pc.core.hub.heard(added, Duration::ZERO);
                health(&mut pc, HealthState::Online);
                for _ in 0..3 {
                    assert_eq!(pc.sent(), [], "{other:?} {left_by}");
                    pc.tick(60);
                }
                assert_eq!(pc.wanted(), None);
                // On its own page the user can still set its light, and an update of its plugin keeps that.
                let set = serde_json::from_value(json!({ "brightness": 20 })).unwrap();
                let now = Duration::from_secs(pc.seconds);
                pc.core.hub.set(&lamp(), &set, now).unwrap();
                pc.add("1", vec![CapabilityKind::Light, other], 50);
                assert_eq!((pc.sent().len(), pc.wanted()), (1, Some(20)), "{other:?} {left_by}");
            }
        }
    }

    #[test]
    fn a_rule_saved_right_after_a_start_waits_for_the_lamps() {
        let world = Pretend::at(NOON);
        let mut pc = Pc::new(&world, None, 50);
        pc.seconds = 2;
        world.lock(true);
        pc.save(locked_dims());
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.wanted()), (RuleNow::Idle, None));
        pc.tick(SETTLE.as_secs() - 3);
        assert_eq!((pc.state("r"), pc.wanted()), (RuleNow::Running, Some(10)));
    }

    #[test]
    fn a_renamed_scene_keeps_its_rules_also_while_they_run() {
        let (world, folder) = (Pretend::at(NOON), folder("renamed"));
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.save(locked_dims());
        world.lock(true);
        pc.tick(1);
        let ran = pc.seen("r").ran;
        pc.core.rename_scene("dim", "Dark").unwrap();
        let shows = |pc: &Pc| match pc.seen("r").rule.action {
            Do::Scene(name) => name,
            Do::Set(_) => unreachable!(),
        };
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.seen("r").ran, shows(&pc)), (RuleNow::Running, ran, "Dark".into()));
        // Also when only the capitals change, and after another rule was saved.
        pc.core.put_scene(scene("DARK", 10, 0.2)).unwrap();
        pc.save(Rule { id: "other".parse().unwrap(), enabled: false, ..locked_dims() });
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.seen("r").ran, shows(&pc)), (RuleNow::Running, ran, "DARK".into()));
        world.lock(false);
        pc.tick(1);
        assert_eq!((pc.state("r"), pc.wanted(), pc.pc_lights()), (OVER, Some(50), 1.0));
        drop(pc);

        world.lock(true);
        let mut pc = Pc::new(&world, Some(&folder), 50);
        pc.tick(1);
        assert_eq!((pc.state("r"), shows(&pc)), (RuleNow::Running, "DARK".into()));
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_scene_keeps_its_name_when_its_rules_can_t_be_saved_and_the_other_way_round() {
        for blocked in ["rules.json", "scenes.json"] {
            let (world, folder) = (Pretend::at(NOON), folder(blocked));
            let mut pc = Pc::new(&world, Some(&folder), 50);
            pc.save(locked_dims());
            // A folder in its place can't be written over.
            let file = folder.join(blocked);
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("full"), "").unwrap();
            assert_eq!(pc.core.rename_scene("Dim", "Dark").unwrap_err().code, rpc::code::INTERNAL);
            let scenes = pc.core.scenes.as_ref().unwrap();
            assert!(scenes.find("Dim").is_some() && scenes.find("Dark").is_none(), "{blocked}");
            world.lock(true);
            pc.tick(1);
            assert_eq!((pc.state("r"), pc.wanted()), (RuleNow::Running, Some(10)), "{blocked}");
            if blocked == "scenes.json" {
                let kept = std::fs::read_to_string(folder.join("rules.json")).unwrap();
                assert!(kept.contains("Dim") && !kept.contains("Dark"), "{kept}");
            }
            drop(pc);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn a_rules_file_from_a_newer_version_is_left_alone() {
        let (world, folder) = (Pretend::at(NOON), folder("newer"));
        std::fs::create_dir_all(&folder).unwrap();
        let newer = r#"{"version":2,"rules":[]}"#;
        std::fs::write(folder.join("rules.json"), newer).unwrap();
        let mut pc = Pc::new(&world, Some(&folder), 50);
        let refused = pc.ask(Ask::SaveRule(RuleSave { rule: locked_dims(), was: None })).unwrap_err();
        assert!(refused.message.contains("couldn't be read"));
        assert_eq!(std::fs::read_to_string(folder.join("rules.json")).unwrap(), newer);
        drop(pc);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
