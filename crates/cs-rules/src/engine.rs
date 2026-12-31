//! Decides which rules start and end, and hands what they want to `Control`.
//!
//! **Order in the core, once a second:** first the built-in rules (`cs_model::rules::decide`, then `start_rule` or
//! `end_rule`), then [`Engine::tick`]. The built-in ones come first in rank too: while one of them sets the scene, a
//! scene from here waits. Among the user's rules the one that started last shows, and the one before it comes back.
//!
//! `Control` keeps one scene rule at a time and one "set aside" mark for hand changes. So when a scene rule gets its
//! place back after another one, hand changes made in between wait until the last of them ends. They aren't lost.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use cs_model::DeviceId;
use cs_model::control::{Control, Moment, Source, Until, Want};
use serde::{Deserialize, Serialize};

use crate::rule::{BadRule, DeviceEvent, Do, Rule, RuleId, WhenOver, same_name};
use crate::saved::fits;
use crate::watch::{LocalClock, Signal, Watch};

/// How long a request waits for its device to be allowed. After that nobody expects the device to switch any more.
const WAIT_FOR_DEVICE: Duration = Duration::from_secs(5 * 60);

/// What a scene asks of the lights and switches. Its fan mode is left out: rules don't touch fans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scene {
    pub name: String,
    pub wants: Vec<(DeviceId, Want)>,
}

/// Everything the engine needs to know, gathered by the core.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub now: Moment,
    pub clock: LocalClock,
    /// `None` when nobody could tell: then "the PC is locked" neither starts nor ends.
    pub locked: Option<bool>,
    /// Paths of the running programs. `None` when nobody could list them: then no game starts and none ends.
    pub programs: Option<&'a [String]>,
    /// Programs the user counts as games.
    pub extra_games: &'a [String],
    /// What devices reported since the last tick. Pass each event once.
    pub events: &'a [DeviceEvent],
    /// Leave a missing reading out. Never put 0 in its place.
    pub readings: &'a BTreeMap<String, f64>,
    /// A built-in rule (lock, game or night) sets the scene right now.
    pub built_in: bool,
    pub scenes: &'a [Scene],
    /// Lights and switches a rule may touch. Leave out anything that can heat, also a plug with a heater on it.
    /// A device that leaves this list loses what rules asked of it, for good. So one that is only offline stays in it.
    pub allowed: &'a BTreeSet<DeviceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// The trigger is over.
    Over,
    /// Its minutes are up.
    TimeUp,
    /// The reading has been missing for five minutes.
    ReadingLost,
    /// The user picked a scene. The rule waits until its trigger starts anew.
    ScenePicked,
    /// Another rule switched to a scene that stays.
    Replaced,
    /// The user edited, deleted or switched off the rule.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// A rule that stays has no matching `Ended`.
    Started(RuleId),
    Ended(RuleId, Why),
    /// This scene shows now. The core also switches the case lights to it, and never the fans. With `stays`, it is the
    /// scene everything goes back to from now on, as if the user had picked it.
    Shows {
        rule: RuleId,
        scene: String,
        stays: bool,
    },
    /// The rule's scene is gone, and the one below shows again.
    WentBack(RuleId),
}

/// What has to outlive a restart of one rule, so that nothing runs twice and a running rule still ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub rule: RuleId,
    pub run: Option<KeptRun>,
    /// Its trigger was true. It has to end before it can start anew.
    pub was_true: bool,
    /// The day a daily time last came.
    pub done_on: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptRun {
    /// Which rule started last.
    pub order: u64,
    pub until: Option<Moment>,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    /// Which rule started last.
    order: u64,
    until: Option<Moment>,
}

#[derive(Debug, Clone)]
struct Entry {
    rule: Rule,
    watch: Watch,
    run: Option<Run>,
}

/// A scene that stays, held back while a built-in rule sets the scene.
#[derive(Debug, Clone)]
struct Held {
    rule: RuleId,
    scene: String,
    order: u64,
}

/// One request of ours.
#[derive(Debug, Clone)]
struct Asked {
    device: DeviceId,
    want: Want,
    source: Source,
    at: Moment,
}

impl Asked {
    fn hand_to(&self, control: &mut Control) {
        control.ask(self.device.clone(), self.want, self.source.clone(), Until::SourceEnds);
    }
}

#[derive(Debug, Clone, Default)]
pub struct Engine {
    entries: Vec<Entry>,
    order: u64,
    /// The rule whose scene shows, and which start of it.
    showing: Option<(RuleId, u64)>,
    held: Option<Held>,
    /// What `Control` holds from us, oldest first. Without it, nothing could be withdrawn for one device.
    asked: Vec<Asked>,
    /// Asked for a device that isn't in `allowed` yet. A lamp may turn up a little later than its rule.
    later: Vec<Asked>,
    last_clock: Option<LocalClock>,
}

impl Engine {
    /// Rules that are the same as before keep running. The others end here, and start again at the next tick if they
    /// should. Gives back the rules it refused.
    pub fn set_rules(&mut self, control: &mut Control, rules: Vec<Rule>) -> (Vec<Happened>, Vec<(RuleId, BadRule)>) {
        let (mut happened, mut refused, mut good) = (vec![], vec![], Vec::<Rule>::new());
        for rule in rules {
            match fits(&rule, &good) {
                Ok(()) => good.push(rule),
                Err(why) => refused.push((rule.id, why)),
            }
        }
        let mut old = std::mem::take(&mut self.entries);
        let mut kept: Vec<Entry> = Vec::with_capacity(good.len());
        for rule in good {
            let same = old.iter().position(|e| e.rule == rule).map(|at| old.swap_remove(at));
            kept.push(same.unwrap_or_else(|| Entry { rule, watch: Watch::default(), run: None }));
        }
        for gone in old {
            let id = gone.rule.id;
            // Also what a "stay" rule left on a device: nobody could tell any more who asked for it.
            self.withdraw(control, &id, &mut happened);
            if self.held.as_ref().is_some_and(|h| h.rule == id) {
                self.held = None;
            }
            if gone.run.is_some() {
                happened.push(Happened::Ended(id, Why::Changed));
            }
        }
        self.entries = kept;
        (happened, refused)
    }

    /// The scene has a new name. A rule that shows it runs on. Call it before [`Engine::set_rules`] with the renamed
    /// rules, which would end that rule as a changed one, and beside `Control::rename_scene`.
    pub fn rename_scene(&mut self, from: &str, to: &str) {
        for e in &mut self.entries {
            e.rule.rename_scene(from, to);
        }
        if let Some(held) = self.held.as_mut().filter(|held| same_name(&held.scene, from)) {
            held.scene = to.to_owned();
        }
        for asked in self.asked.iter_mut().chain(&mut self.later) {
            if let Source::Scene(name) = &mut asked.source
                && same_name(name, from)
            {
                *name = to.to_owned();
            }
        }
    }

    /// What to keep for [`Engine::restore`].
    pub fn keeps(&self) -> Vec<Kept> {
        let kept = self.entries.iter().map(|e| Kept {
            rule: e.rule.id.clone(),
            run: e.run.map(|run| KeptRun { order: run.order, until: run.until }),
            was_true: e.watch.was == Some(true),
            done_on: e.watch.done_on,
        });
        kept.filter(|k| k.run.is_some() || k.was_true || k.done_on.is_some()).collect()
    }

    /// After a restart, between [`Engine::set_rules`] and the first tick. A rule that was running runs on, and asks for
    /// nothing again: the lamps still show what it did. Giving them back what they had before is the core's business,
    /// because `Control` starts empty.
    pub fn restore(&mut self, kept: &[Kept], now: Moment) {
        for kept in kept {
            let Some(e) = self.entries.iter_mut().find(|e| e.rule.id == kept.rule) else { continue };
            e.watch.done_on = kept.done_on;
            if kept.was_true && e.rule.when.lasts() {
                e.watch.was = Some(true);
            }
            let Some(run) = kept.run.filter(|_| e.rule.enabled) else { continue };
            let until = match e.rule.then {
                WhenOver::Stay => continue,
                WhenOver::GoBackWhenItEnds => None,
                // A clock that was set back must not make it longer.
                WhenOver::GoBackAfterMinutes(m) => {
                    let longest = now.saturating_add(Duration::from_secs(u64::from(m) * 60));
                    Some(run.until.map_or(longest, |until| until.min(longest)))
                }
            };
            e.run = Some(Run { order: run.order, until });
            self.order = self.order.max(run.order);
        }
        let scenes = self.entries.iter().filter(|e| matches!(e.rule.action, Do::Scene(_)));
        let newest = scenes.filter_map(|e| Some((e.run?.order, e.rule.id.clone()))).max_by_key(|(order, _)| *order);
        self.showing = newest.map(|(order, id)| (id, order));
    }

    /// Call this right after `Control::pick_scene`, which drops what every rule asked for. A rule whose trigger is
    /// still true doesn't take over again: the newest choice of a person wins.
    pub fn scene_picked(&mut self) -> Vec<Happened> {
        (self.showing, self.held) = (None, None);
        self.asked.clear();
        self.later.clear();
        let running = self.entries.iter_mut().filter_map(|e| e.run.take().map(|_| e.rule.id.clone()));
        running.map(|id| Happened::Ended(id, Why::ScenePicked)).collect()
    }

    /// The rules that run now. A rule may run while its scene waits behind another one.
    pub fn running(&self) -> impl Iterator<Item = &RuleId> {
        self.entries.iter().filter(|e| e.run.is_some()).map(|e| &e.rule.id)
    }

    /// No rule runs, and none has left anything behind that [`Engine::scene_picked`] would end.
    pub fn is_quiet(&self) -> bool {
        let shows = self.showing.is_some() || self.held.is_some();
        !shows && self.asked.is_empty() && self.later.is_empty() && self.running().next().is_none()
    }

    /// The rule whose scene shows.
    pub fn showing(&self) -> Option<&RuleId> {
        self.showing.as_ref().map(|(id, _)| id)
    }

    pub fn tick(&mut self, control: &mut Control, facts: &Facts) -> Vec<Happened> {
        let mut happened = vec![];
        if facts.built_in
            && let Some((id, _)) = self.showing.take()
        {
            // Its `start_rule` already dropped our scene from Control. Ours comes back when it's over.
            self.forget(&by(&id));
        }
        self.withdraw_devices(control, facts);
        self.ask_late_devices(control, facts);
        let mut entries = std::mem::take(&mut self.entries);
        for e in entries.iter_mut().filter(|e| e.rule.enabled) {
            self.step(e, control, facts, &mut happened);
        }
        self.last_clock = Some(facts.clock);
        if !facts.built_in {
            self.show_held(&mut entries, control, facts, &mut happened);
            self.show_newest(&entries, control, facts, &mut happened);
        }
        self.entries = entries;
        happened
    }

    /// Starts or ends one rule.
    fn step(&mut self, e: &mut Entry, control: &mut Control, facts: &Facts, happened: &mut Vec<Happened>) {
        let signal = e.watch.look(&e.rule.when, facts, self.last_clock);
        let goes_with_trigger = e.rule.then == WhenOver::GoBackWhenItEnds;
        let over = match (e.run, signal) {
            (Some(Run { until: Some(until), .. }), _) if until <= facts.now => Some(Why::TimeUp),
            (Some(_), Signal::Ended) if goes_with_trigger => Some(Why::Over),
            (Some(_), Signal::Lost) if goes_with_trigger => Some(Why::ReadingLost),
            _ => None,
        };
        if let Some(why) = over {
            e.run = None;
            // A scene is taken down in `show_newest`, so that the next rule can take over without a flicker.
            if let Do::Set(_) = e.rule.action {
                self.end(control, &by(&e.rule.id));
            }
            happened.push(Happened::Ended(e.rule.id.clone(), why));
        }
        let start = match signal {
            Signal::Began => true,
            // After a restart, "while the PC is locked" goes on. What happened before it isn't done a second time.
            Signal::WasTrue => goes_with_trigger,
            _ => false,
        };
        if !start {
            return;
        }
        let until = match e.rule.then {
            WhenOver::GoBackAfterMinutes(m) => Some(facts.now.saturating_add(Duration::from_secs(u64::from(m) * 60))),
            _ => None,
        };
        // The fryer was done twice: the minutes count from the second time.
        if let Some(run) = &mut e.run {
            run.until = until;
            // What it asked for may have been withdrawn since. The trigger came again, so it asks again.
            let source = by(&e.rule.id);
            if let Do::Set(set) = &e.rule.action
                && !self.asked.iter().chain(&self.later).any(|a| a.source == source)
                && let Ok(want) = set.want()
            {
                self.ask(control, facts, set.device.clone(), want, source);
            }
            return;
        }
        self.order += 1;
        let stays = e.rule.then == WhenOver::Stay;
        match &e.rule.action {
            Do::Scene(name) if stays => {
                self.held = Some(Held { rule: e.rule.id.clone(), scene: name.clone(), order: self.order });
            }
            Do::Scene(_) => {}
            Do::Set(set) => {
                // `check` ran before the rule got in here, so this always works.
                let Ok(want) = set.want() else { return };
                self.ask(control, facts, set.device.clone(), want, by(&e.rule.id));
            }
        }
        e.run = (!stays).then_some(Run { order: self.order, until });
        happened.push(Happened::Started(e.rule.id.clone()));
    }

    /// Switches to a scene that stays. It is the new ground, so older scene rules are over.
    fn show_held(&mut self, entries: &mut [Entry], control: &mut Control, facts: &Facts, happened: &mut Vec<Happened>) {
        let Some(held) = self.held.take() else { return };
        let Some(scene) = find(facts.scenes, &held.scene) else { return };
        self.showing = None;
        for e in entries.iter_mut() {
            if matches!(e.rule.action, Do::Scene(_)) && e.run.is_some_and(|r| r.order < held.order) {
                e.run = None;
                happened.push(Happened::Ended(e.rule.id.clone(), Why::Replaced));
            }
        }
        // `pick_scene` also drops the rules for one lamp, and those that run are not over. Only what is still asked for
        // comes back, so a request that was withdrawn or waited too long doesn't get a second life here.
        let set_rules = entries.iter().filter(|e| e.run.is_some() && matches!(e.rule.action, Do::Set(_)));
        let go_on: Vec<Source> = set_rules.map(|e| by(&e.rule.id)).collect();
        self.asked.retain(|a| go_on.contains(&a.source));
        self.later.retain(|a| go_on.contains(&a.source));
        control.pick_scene(&scene.name, []);
        self.asked.iter().for_each(|a| a.hand_to(control));
        self.ask_scene(control, facts, scene, &Source::Scene(scene.name.clone()));
        happened.push(Happened::Shows { rule: held.rule, scene: scene.name.clone(), stays: true });
    }

    fn show_newest(&mut self, entries: &[Entry], control: &mut Control, facts: &Facts, happened: &mut Vec<Happened>) {
        let newest = entries
            .iter()
            .filter_map(|e| match &e.rule.action {
                // A rule whose scene was deleted is skipped, as the built-in rules do.
                Do::Scene(name) => Some((e.run?.order, &e.rule.id, find(facts.scenes, name)?)),
                Do::Set(_) => None,
            })
            .max_by_key(|(order, ..)| *order);
        if self.showing.as_ref().map(|(_, order)| *order) == newest.map(|(order, ..)| order) {
            return;
        }
        let Some((order, id, scene)) = newest else {
            if let Some((id, _)) = self.showing.clone() {
                self.withdraw(control, &id, happened);
            }
            return;
        };
        if let Some((old, _)) = self.showing.replace((id.clone(), order)) {
            self.forget(&by(&old));
        }
        control.start_rule(&id.in_control(), []);
        self.ask_scene(control, facts, scene, &by(id));
        happened.push(Happened::Shows { rule: id.clone(), scene: scene.name.clone(), stays: false });
    }

    /// Takes back everything a rule asked for.
    fn withdraw(&mut self, control: &mut Control, id: &RuleId, happened: &mut Vec<Happened>) {
        if self.showing.as_ref().is_some_and(|(showing, _)| showing == id) {
            self.showing = None;
            control.end_rule(&id.in_control());
            happened.push(Happened::WentBack(id.clone()));
        }
        self.end(control, &by(id));
    }

    fn end(&mut self, control: &mut Control, source: &Source) {
        control.end(source);
        self.forget(source);
    }

    fn forget(&mut self, source: &Source) {
        self.asked.retain(|a| a.source != *source);
        self.later.retain(|a| a.source != *source);
    }

    /// For a rule that sets one device: the new request takes the place of its older one.
    fn ask(&mut self, control: &mut Control, facts: &Facts, device: DeviceId, want: Want, source: Source) {
        self.forget(&source);
        self.add(control, facts, Asked { device, want, source, at: facts.now });
    }

    fn ask_scene(&mut self, control: &mut Control, facts: &Facts, scene: &Scene, source: &Source) {
        for (device, want) in &scene.wants {
            self.add(control, facts, Asked { device: device.clone(), want: *want, source: source.clone(), at: facts.now });
        }
    }

    fn add(&mut self, control: &mut Control, facts: &Facts, asked: Asked) {
        if facts.allowed.contains(&asked.device) {
            asked.hand_to(control);
            self.asked.push(asked);
        } else {
            self.later.push(asked);
        }
    }

    fn ask_late_devices(&mut self, control: &mut Control, facts: &Facts) {
        // Too old goes first: a plug that is allowed days later must not switch on out of nowhere.
        self.later.retain(|a| facts.now.saturating_sub(a.at) < WAIT_FOR_DEVICE);
        for asked in self.later.extract_if(.., |a| facts.allowed.contains(&a.device)) {
            asked.hand_to(control);
            self.asked.push(asked);
        }
    }

    /// Takes back what we asked of devices that aren't allowed any more.
    fn withdraw_devices(&mut self, control: &mut Control, facts: &Facts) {
        let gone = |a: &Asked| !facts.allowed.contains(&a.device);
        let hit: Vec<Source> = self.asked.iter().filter(|a| gone(a)).map(|a| a.source.clone()).collect();
        if hit.is_empty() {
            return;
        }
        self.asked.retain(|a| !gone(a));
        // `Control` can only end all that a source asked for, so the rest of a scene is asked for again. The newest wins
        // there, so newer requests of the same tier are repeated behind it, or the scene would jump over them.
        hit.iter().for_each(|source| control.end(source));
        let mut again = BTreeSet::new();
        for a in &self.asked {
            if hit.contains(&a.source) {
                again.insert(a.source.tier());
            }
            if again.contains(&a.source.tier()) {
                a.hand_to(control);
            }
        }
    }
}

fn by(id: &RuleId) -> Source {
    Source::Rule(id.in_control())
}

fn find<'a>(scenes: &'a [Scene], name: &str) -> Option<&'a Scene> {
    scenes.iter().find(|s| same_name(&s.name, name))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::rule::{SetDevice, When};

    fn lamp(n: u8) -> DeviceId {
        format!("com.example.lamp:{n}").parse().unwrap()
    }
    fn dim(percent: u8) -> Want {
        Want { brightness: Some(percent.try_into().unwrap()), ..Default::default() }
    }
    fn scene(name: &str, percent: u8) -> Scene {
        Scene { name: name.into(), wants: vec![(lamp(1), dim(percent)), (lamp(2), dim(percent))] }
    }
    fn rule(id: &str, when: When, action: Do, then: WhenOver) -> Rule {
        Rule { id: id.parse().unwrap(), enabled: true, when, action, then }
    }
    fn to(scene: &str) -> Do {
        Do::Scene(scene.into())
    }
    fn set(n: u8, percent: u8) -> Do {
        Do::Set(SetDevice { brightness: Some(percent.try_into().unwrap()), ..SetDevice::new(lamp(n)) })
    }
    fn done() -> DeviceEvent {
        DeviceEvent { device: "com.example.oven:1".parse().unwrap(), event: "done".into() }
    }
    fn program(name: &str) -> When {
        When::ProgramRuns(name.into())
    }
    use WhenOver::{GoBackAfterMinutes, GoBackWhenItEnds, Stay};

    /// A small PC. It starts at 12:00 with the Work scene (80%), and nothing runs.
    struct Pc {
        control: Control,
        engine: Engine,
        seconds: u64,
        locked: bool,
        programs: Option<Vec<String>>,
        events: Vec<DeviceEvent>,
        readings: BTreeMap<String, f64>,
        built_in: Option<&'static str>,
        scenes: Vec<Scene>,
        allowed: BTreeSet<DeviceId>,
    }

    impl Pc {
        fn new(rules: Vec<Rule>) -> Self {
            let mut pc = Self {
                control: Control::default(),
                engine: Engine::default(),
                seconds: 0,
                locked: false,
                programs: Some(vec![]),
                events: vec![],
                readings: BTreeMap::new(),
                built_in: None,
                scenes: vec![scene("Work", 80), scene("Night", 10), scene("Movie", 30), scene("Away", 1)],
                allowed: [lamp(1), lamp(2)].into(),
            };
            pc.pick("Work");
            pc.rules(rules);
            pc.tick();
            pc
        }
        fn rules(&mut self, rules: Vec<Rule>) -> Vec<Happened> {
            let (happened, refused) = self.engine.set_rules(&mut self.control, rules);
            assert_eq!(refused, []);
            happened
        }
        fn pick(&mut self, name: &str) -> Vec<Happened> {
            let wants = find(&self.scenes, name).unwrap().wants.clone();
            self.control.pick_scene(name, wants);
            self.engine.scene_picked()
        }
        fn hand(&mut self, n: u8, percent: u8) {
            self.control.ask(lamp(n), dim(percent), Source::App, Until::GiveBack);
        }
        fn run(&mut self, names: &[&str]) {
            self.programs = Some(names.iter().map(|n| format!(r"C:\Tools\{n}.exe")).collect());
        }
        /// The core's own part: a built-in rule starts, hands over or ends.
        fn built_in(&mut self, name: Option<&'static str>) {
            let wants = find(&self.scenes, "Away").unwrap().wants.clone();
            match (self.built_in, name) {
                (old, Some(new)) if old != name => self.control.start_rule(new, wants),
                (Some(old), None) => self.control.end_rule(old),
                _ => {}
            }
            self.built_in = name;
        }
        fn tick(&mut self) -> Vec<Happened> {
            self.after(1)
        }
        fn after(&mut self, seconds: u64) -> Vec<Happened> {
            self.seconds += seconds;
            let minutes = 12 * 60 + self.seconds / 60;
            let (hour, minute) = ((minutes / 60 % 24) as u8, (minutes % 60) as u8);
            let facts = Facts {
                now: Duration::from_secs(self.seconds),
                clock: LocalClock::new((minutes / 1440) as u32, hour, minute).unwrap(),
                locked: Some(self.locked),
                programs: self.programs.as_deref(),
                extra_games: &[],
                events: &std::mem::take(&mut self.events),
                readings: &self.readings,
                built_in: self.built_in.is_some(),
                scenes: &self.scenes,
                allowed: &self.allowed,
            };
            self.engine.tick(&mut self.control, &facts)
        }
        fn shows(&self, n: u8) -> u8 {
            self.control.outcome(&lamp(n)).brightness.map_or(0, |w| w.value.get())
        }
        fn picture(&self) -> Vec<String> {
            (0..4).map(|n| format!("{:?}", self.control.outcome(&lamp(n)))).collect()
        }
    }

    #[test]
    fn a_locked_pc_switches_to_night_and_back() {
        let mut pc = Pc::new(vec![rule("r", When::PcLocked, to("night"), GoBackWhenItEnds)]);
        pc.hand(1, 55);
        pc.locked = true;
        let id: RuleId = "r".parse().unwrap();
        let shows = Happened::Shows { rule: id.clone(), scene: "Night".into(), stays: false };
        assert_eq!(pc.tick(), [Happened::Started(id.clone()), shows]);
        assert_eq!(pc.shows(1), 10);
        assert_eq!(pc.tick(), [], "it starts once");
        pc.hand(2, 40);
        pc.locked = false;
        assert_eq!(pc.tick(), [Happened::Ended(id.clone(), Why::Over), Happened::WentBack(id)]);
        assert_eq!((pc.shows(1), pc.shows(2)), (55, 40), "changes by hand from before and during the rule");
        pc.control.give_back(&lamp(1));
        assert_eq!(pc.shows(1), 80);
    }

    #[test]
    fn a_picked_scene_is_not_taken_over_by_a_rule_that_is_still_true() {
        let lamp_rule = rule("l", When::PcLocked, set(2, 70), GoBackWhenItEnds);
        let mut pc = Pc::new(vec![rule("r", When::PcLocked, to("Night"), GoBackWhenItEnds), lamp_rule]);
        pc.locked = true;
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (10, 10), "the scene came after the lamp rule");
        assert_eq!(pc.pick("Movie").len(), 2);
        for _ in 0..5 {
            assert_eq!(pc.tick(), []);
        }
        pc.locked = false;
        assert_eq!(pc.tick(), []);
        assert_eq!((pc.shows(1), pc.shows(2)), (30, 30));
        pc.locked = true;
        pc.tick();
        assert_eq!(pc.shows(1), 10, "locked again is a new start");
    }

    #[test]
    fn built_in_rules_come_first() {
        let mut pc = Pc::new(vec![rule("lock", program("demo"), to("Night"), GoBackWhenItEnds)]);
        pc.run(&["demo"]);
        pc.tick();
        assert_eq!(pc.shows(1), 10);
        pc.built_in(Some("lock"));
        assert_eq!(pc.tick(), []);
        assert_eq!((pc.shows(1), pc.engine.showing()), (1, None));
        assert_eq!(pc.engine.running().count(), 1, "it waits");
        pc.built_in(None);
        assert_eq!(pc.tick().len(), 1);
        assert_eq!(pc.shows(1), 10, "the user's rule is back");
        // This time the program ends while the built-in rule runs. The rule here has the same id on purpose.
        pc.built_in(Some("lock"));
        pc.run(&[]);
        pc.tick();
        assert_eq!(pc.shows(1), 1, "the end of the user's rule must not end the built-in one");
        pc.built_in(None);
        pc.tick();
        assert_eq!(pc.shows(1), 80);
    }

    #[test]
    fn hand_changes_survive_a_built_in_rule_on_top() {
        let mut pc = Pc::new(vec![rule("r", program("demo"), to("Night"), GoBackWhenItEnds)]);
        pc.run(&["demo"]);
        pc.tick();
        pc.hand(1, 60);
        pc.built_in(Some("lock"));
        pc.tick();
        pc.built_in(None);
        pc.tick();
        assert_eq!(pc.shows(1), 10, "Control has one mark for hand changes, so this one waits longer than we'd like");
        pc.run(&[]);
        pc.tick();
        assert_eq!(pc.shows(1), 60);
    }

    #[test]
    fn the_newest_rule_shows_and_the_one_before_comes_back() {
        let rules = [("a", "Night"), ("b", "Movie")].map(|(p, s)| rule(p, program(p), to(s), GoBackWhenItEnds));
        let mut pc = Pc::new(rules.to_vec());
        for (programs, shows) in [(&["b"][..], 30), (&["a", "b"], 10), (&["b"], 30), (&["a", "b"], 10), (&["a"], 10), (&[], 80)] {
            pc.run(programs);
            pc.tick();
            assert_eq!(pc.shows(1), shows, "{programs:?}");
        }
        pc.run(&["a", "b"]);
        pc.tick();
        assert_eq!(pc.shows(1), 30, "in the same second, the lower one in the list");
    }

    #[test]
    fn a_time_can_stay_or_go_back_after_minutes() {
        let at = |t: &str| When::Time(t.parse().unwrap());
        let evening = rule("e", at("12:01"), to("Movie"), Stay);
        let mut pc = Pc::new(vec![evening, rule("n", at("12:03"), to("Night"), GoBackAfterMinutes(2))]);
        pc.hand(1, 55);
        let happened = pc.after(59);
        assert!(matches!(&happened[..], [Happened::Started(_), Happened::Shows { stays: true, .. }]), "{happened:?}");
        assert_eq!(pc.shows(1), 30, "a new scene ends changes by hand");
        assert_eq!(pc.engine.running().count(), 0);
        pc.after(120);
        assert_eq!(pc.shows(1), 10);
        pc.after(119);
        assert_eq!(pc.shows(1), 10);
        pc.after(1);
        assert_eq!(pc.shows(1), 30);
    }

    #[test]
    fn a_scene_that_stays_waits_for_the_built_in_rule() {
        let mut pc = Pc::new(vec![rule("e", When::Time("12:01".parse().unwrap()), to("Movie"), Stay)]);
        pc.built_in(Some("game"));
        pc.after(60);
        assert_eq!(pc.shows(1), 1);
        pc.built_in(None);
        pc.after(60);
        assert_eq!(pc.shows(1), 30);
    }

    #[test]
    fn a_scene_that_stays_keeps_the_lamp_rules() {
        let stay = rule("s", program("a"), to("Movie"), Stay);
        let older = rule("o", When::PcLocked, to("Night"), GoBackWhenItEnds);
        let mut pc = Pc::new(vec![rule("l", When::PcLocked, set(2, 70), GoBackWhenItEnds), older, stay]);
        pc.locked = true;
        pc.tick();
        pc.run(&["a"]);
        assert!(pc.tick().contains(&Happened::Ended("o".parse().unwrap(), Why::Replaced)));
        assert_eq!((pc.shows(1), pc.shows(2)), (30, 70));
        pc.locked = false;
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (30, 30));
    }

    #[test]
    fn a_device_event_sets_a_lamp_for_some_minutes() {
        let mut pc = Pc::new(vec![rule("d", When::Device(done()), set(1, 100), GoBackAfterMinutes(5))]);
        pc.events = vec![done(), done()];
        assert_eq!(pc.tick().len(), 1);
        assert_eq!((pc.shows(1), pc.shows(2)), (100, 80));
        pc.after(200);
        pc.events = vec![done()];
        assert_eq!(pc.tick(), []);
        pc.after(299);
        assert_eq!(pc.shows(1), 100, "the second event starts the minutes again");
        assert_eq!(pc.tick(), [Happened::Ended("d".parse().unwrap(), Why::TimeUp)]);
        assert_eq!(pc.shows(1), 80);
        // The event comes back in the very second the minutes are up.
        pc.events = vec![done()];
        pc.tick();
        pc.events = vec![done()];
        assert_eq!(pc.after(300).len(), 2);
        assert_eq!(pc.shows(1), 100);
    }

    #[test]
    fn a_hot_processor_needs_its_minutes_and_a_lost_reading_ends_the_rule() {
        let hot = When::ReadingOver { reading: "cpu".into(), limit: 85.0, minutes: 2, unit: "°C".into() };
        let mut pc = Pc::new(vec![rule("h", hot, set(1, 100), GoBackWhenItEnds)]);
        pc.readings.insert("cpu".into(), 90.0);
        (0..120).for_each(|_| drop(pc.tick()));
        assert_eq!(pc.shows(1), 80);
        pc.tick();
        assert_eq!(pc.shows(1), 100);
        for missing in [None, Some(f64::NAN)] {
            pc.readings.clear();
            pc.readings.extend(missing.map(|m| ("cpu".to_owned(), m)));
            (0..150).for_each(|_| assert_eq!(pc.tick(), [], "missing isn't cooled down"));
        }
        assert_eq!(pc.tick(), [Happened::Ended("h".parse().unwrap(), Why::ReadingLost)]);
        assert_eq!(pc.shows(1), 80);
    }

    #[test]
    fn after_a_restart_only_lasting_rules_go_on() {
        let mut pc = Pc::new(vec![]);
        pc.locked = true;
        let lasting = rule("g", When::PcLocked, set(1, 20), GoBackWhenItEnds);
        pc.rules(vec![
            rule("s", When::PcLocked, to("Movie"), Stay),
            rule("m", When::PcLocked, set(2, 50), GoBackAfterMinutes(5)),
            lasting,
        ]);
        assert_eq!(pc.tick(), [Happened::Started("g".parse().unwrap())]);
    }

    #[test]
    fn a_restored_rule_runs_on_without_asking_again_and_still_ends() {
        let rules = [
            rule("s", When::PcLocked, to("Night"), GoBackWhenItEnds),
            rule("m", When::Device(done()), set(2, 70), GoBackAfterMinutes(5)),
        ];
        let mut pc = Pc::new(rules.to_vec());
        pc.locked = true;
        pc.events = vec![done()];
        pc.tick();
        let kept = pc.engine.keeps();

        let mut again = Pc::new(rules.to_vec());
        again.engine.restore(&kept, Duration::from_secs(1));
        again.locked = true;
        assert_eq!(again.tick(), [], "nothing runs twice");
        assert_eq!((again.shows(1), again.shows(2)), (80, 80), "and nothing is asked for again");
        again.locked = false;
        assert!(again.tick().contains(&Happened::Ended("s".parse().unwrap(), Why::Over)));
        assert_eq!(again.after(300), [Happened::Ended("m".parse().unwrap(), Why::TimeUp)]);
    }

    #[test]
    fn unknown_programs_neither_start_nor_end_a_rule() {
        let mut pc = Pc::new(vec![rule("r", program("demo"), to("Night"), GoBackWhenItEnds)]);
        pc.run(&["demo"]);
        pc.tick();
        pc.programs = None;
        assert_eq!(pc.tick(), []);
        assert_eq!(pc.shows(1), 10);
    }

    #[test]
    fn an_edited_or_deleted_rule_takes_its_wishes_along() {
        let r = rule("r", When::PcLocked, to("Night"), GoBackWhenItEnds);
        let stay = rule("s", program("a"), set(2, 70), Stay);
        let mut pc = Pc::new(vec![r.clone(), stay.clone()]);
        pc.locked = true;
        pc.tick();
        pc.run(&["a"]);
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (10, 70));
        assert_eq!(pc.rules(vec![stay.clone(), r.clone()]), [], "a new order changes nothing");
        assert_eq!(pc.tick(), []);
        // The same id now sets a lamp. Its old scene must not take that along.
        pc.rules(vec![stay, rule("r", When::PcLocked, set(1, 33), GoBackWhenItEnds)]);
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (33, 70));
        pc.rules(vec![Rule { enabled: false, ..r }]);
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (80, 80));
    }

    #[test]
    fn a_missing_scene_is_skipped_and_ends_the_rule_that_shows_it() {
        let mut pc = Pc::new(vec![rule("r", When::PcLocked, to("Night"), GoBackWhenItEnds)]);
        pc.locked = true;
        pc.tick();
        pc.scenes.retain(|s| s.name != "Night");
        assert_eq!(pc.tick(), [Happened::WentBack("r".parse().unwrap())]);
        assert_eq!(pc.shows(1), 80);
    }

    #[test]
    fn a_heater_is_never_touched_and_a_late_lamp_is() {
        let heater = lamp(3);
        let on = Want { on: Some(true), ..Default::default() };
        let direct = Do::Set(SetDevice { on: Some(true), ..SetDevice::new(heater.clone()) });
        let rules = vec![
            rule("scene", When::PcLocked, to("Night"), GoBackWhenItEnds),
            rule("stay", program("a"), to("Movie"), Stay),
            rule("set", When::PcLocked, direct, GoBackWhenItEnds),
        ];
        let mut pc = Pc::new(rules);
        pc.scenes.iter_mut().for_each(|s| s.wants.push((heater.clone(), on)));
        pc.allowed.remove(&lamp(2));
        pc.locked = true;
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (10, 80), "lamp 2 isn't known yet");
        pc.allowed.insert(lamp(2));
        pc.tick();
        assert_eq!(pc.shows(2), 10);
        pc.run(&["a"]);
        pc.tick();
        pc.tick();
        assert_eq!(pc.shows(1), 30);
        assert_eq!(pc.control.outcome(&heater).on, None);
    }

    fn ends_by(then: WhenOver, action: Do) -> Pc {
        let mut pc = Pc::new(vec![rule("r", When::PcLocked, action, then)]);
        pc.locked = true;
        pc
    }

    #[test]
    fn a_device_that_is_no_longer_allowed_is_let_go() {
        for then in [GoBackWhenItEnds, Stay] {
            let mut pc = ends_by(then, set(2, 70));
            pc.tick();
            assert_eq!(pc.shows(2), 70);
            pc.allowed.remove(&lamp(2));
            pc.tick();
            assert_eq!((pc.shows(1), pc.shows(2)), (80, 80), "{then:?}: the scene the user picked shows again");
            pc.allowed.insert(lamp(2));
            pc.tick();
            assert_eq!(pc.shows(2), 80, "{then:?}: it doesn't come back by itself");
        }
    }

    #[test]
    fn a_scene_lets_go_of_a_device_that_is_no_longer_allowed() {
        // A scene that stays took the place of Work, so nobody asks anything of lamp 2 then.
        for (then, below) in [(GoBackWhenItEnds, 80), (Stay, 0)] {
            let mut pc = ends_by(then, to("Night"));
            pc.tick();
            assert_eq!((pc.shows(1), pc.shows(2)), (10, 10));
            pc.hand(1, 55);
            pc.allowed.remove(&lamp(2));
            pc.tick();
            assert_eq!((pc.shows(1), pc.shows(2)), (55, below), "{then:?}: a change by hand stays");
            pc.control.give_back(&lamp(1));
            assert_eq!(pc.shows(1), 10, "{then:?}: the rest of the scene stays");
            pc.allowed.insert(lamp(2));
            pc.tick();
            assert_eq!(pc.shows(2), below, "{then:?}: it doesn't come back by itself");
            pc.locked = false;
            pc.tick();
            assert_eq!(pc.shows(1), if then == Stay { 10 } else { 80 });
        }
    }

    #[test]
    fn a_renamed_scene_goes_on_and_still_lets_go_of_a_device() {
        for then in [GoBackWhenItEnds, Stay] {
            let mut pc = ends_by(then, to("Night"));
            pc.tick();
            pc.engine.rename_scene("night", "Dark");
            pc.control.rename_scene("Night", "Dark");
            pc.scenes.iter_mut().filter(|s| s.name == "Night").for_each(|s| s.name = "Dark".into());
            let mut renamed: Vec<Rule> = pc.engine.entries.iter().map(|e| e.rule.clone()).collect();
            assert!(renamed.iter().any(|rule| rule.action == to("Dark")));
            renamed.iter_mut().for_each(|rule| assert!(!rule.rename_scene("Night", "Dark"), "nothing has the old name"));
            assert_eq!(pc.engine.set_rules(&mut pc.control, renamed), (vec![], vec![]));
            assert_eq!(pc.tick(), [], "{then:?}: nothing starts or ends");
            assert_eq!((pc.shows(1), pc.shows(2)), (10, 10));
            pc.allowed.remove(&lamp(2));
            pc.tick();
            assert_eq!(pc.shows(1), 10);
            assert_ne!(pc.shows(2), 10, "{then:?}");
        }
    }

    #[test]
    fn a_stay_scene_lets_go_of_a_device_under_a_built_in_rule_too() {
        let mut pc = ends_by(Stay, to("Night"));
        pc.tick();
        pc.built_in(Some("game"));
        pc.allowed.remove(&lamp(2));
        pc.tick();
        assert_eq!(pc.shows(1), 1, "the built-in scene still shows");
        pc.built_in(None);
        pc.tick();
        assert_eq!((pc.shows(1), pc.shows(2)), (10, 0));
    }

    #[test]
    fn letting_one_device_go_keeps_the_order_of_the_others() {
        let night = rule("r", When::PcLocked, to("Night"), GoBackWhenItEnds);
        let mut pc = Pc::new(vec![night, rule("s", program("a"), set(1, 70), Stay)]);
        pc.locked = true;
        pc.tick();
        pc.run(&["a"]);
        pc.tick();
        assert_eq!(pc.shows(1), 70);
        pc.allowed.remove(&lamp(2));
        pc.tick();
        assert_eq!(pc.shows(1), 70, "the lamp rule is newer than the scene");
    }

    #[test]
    fn a_request_waits_five_minutes_for_its_device() {
        const NINE_DAYS: u64 = 9 * 24 * 3600;
        for action in [set(2, 70), to("Night")] {
            for then in [GoBackWhenItEnds, Stay] {
                for (wait, comes) in [(299, true), (300, false), (NINE_DAYS, false)] {
                    let mut pc = ends_by(then, action.clone());
                    pc.allowed.remove(&lamp(2));
                    pc.tick();
                    let before = pc.shows(2);
                    pc.allowed.insert(lamp(2));
                    pc.after(wait);
                    assert_eq!(pc.shows(2) != before, comes, "{action:?}, {then:?}, {wait} s");
                }
            }
        }
    }

    #[test]
    fn another_rule_does_not_make_an_old_request_wait_again() {
        let movie = rule("m", program("a"), to("Movie"), Stay);
        let mut pc = Pc::new(vec![rule("r", When::PcLocked, set(3, 70), GoBackWhenItEnds), movie]);
        pc.locked = true;
        pc.tick();
        pc.after(200);
        pc.run(&["a"]);
        pc.tick();
        pc.allowed.insert(lamp(3));
        pc.after(200);
        assert_eq!((pc.shows(1), pc.shows(3)), (30, 0));
    }

    #[test]
    fn a_new_event_asks_again() {
        let mut pc = Pc::new(vec![rule("d", When::Device(done()), set(2, 70), GoBackAfterMinutes(10))]);
        pc.events = vec![done()];
        pc.tick();
        pc.allowed.remove(&lamp(2));
        pc.tick();
        pc.allowed.insert(lamp(2));
        pc.events = vec![done()];
        pc.tick();
        assert_eq!(pc.shows(2), 70);
    }

    #[test]
    fn bad_rules_do_not_get_in() {
        let mut engine = Engine::default();
        let good = rule("a", When::PcLocked, to("Night"), Stay);
        let bad = rule("b", When::Time("1:00".parse().unwrap()), to("Night"), GoBackWhenItEnds);
        let mut many: Vec<_> = (0..200).map(|n| Rule { id: format!("n{n}").parse().unwrap(), ..good.clone() }).collect();
        many.splice(0..0, [good.clone(), bad, good]);
        let (_, refused) = engine.set_rules(&mut Control::default(), many);
        assert_eq!(engine.entries.len(), crate::rule::MAX_RULES);
        assert_eq!(refused[..2].iter().map(|r| r.1.clone()).collect::<Vec<_>>(), [BadRule::NoEnd, BadRule::SameId]);
    }

    #[derive(Debug, Clone)]
    enum Step {
        Lock(bool),
        Programs(u8),
        Done,
        Reading(Option<f64>),
        BuiltIn(bool),
        Wait(u16),
        Hand(u8, u8),
        Pick(bool),
        Allow(bool),
    }
    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            any::<bool>().prop_map(Step::Lock),
            (0..8u8).prop_map(Step::Programs),
            Just(Step::Done),
            prop::option::of(prop_oneof![Just(50.0), Just(99.0), Just(f64::NAN)]).prop_map(Step::Reading),
            any::<bool>().prop_map(Step::BuiltIn),
            (1..400u16).prop_map(Step::Wait),
            (1..3u8, 1..=100u8).prop_map(|(n, p)| Step::Hand(n, p)),
            any::<bool>().prop_map(Step::Pick),
            any::<bool>().prop_map(Step::Allow),
        ]
    }
    /// One of every kind. Without `stay`, every one of them goes back.
    fn many_rules(stay: bool) -> Vec<Rule> {
        let hot = When::ReadingOver { reading: "cpu".into(), limit: 85.0, minutes: 1, unit: String::new() };
        let mut rules = vec![
            rule("a", program("a"), to("Night"), GoBackWhenItEnds),
            rule("b", program("b"), to("Movie"), GoBackAfterMinutes(3)),
            rule("c", program("c"), set(1, 66), GoBackWhenItEnds),
            rule("d", When::Device(done()), set(2, 77), GoBackAfterMinutes(1)),
            rule("h", hot, to("Away"), GoBackWhenItEnds),
            rule("k", When::PcLocked, set(3, 88), GoBackWhenItEnds),
        ];
        if stay {
            rules.push(rule("s", program("a"), to("Movie"), Stay));
            rules.push(rule("t", When::Time("12:10".parse().unwrap()), set(2, 44), Stay));
        }
        rules
    }
    fn play(pc: &mut Pc, steps: &[Step], hands: bool) {
        for s in steps {
            match *s {
                Step::Lock(locked) => pc.locked = locked,
                Step::Programs(bits) => {
                    let names: Vec<_> = ["a", "b", "c"].into_iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).collect();
                    pc.run(&names.into_iter().map(|(_, n)| n).collect::<Vec<_>>());
                }
                Step::Done => pc.events.push(done()),
                Step::Reading(value) => {
                    pc.readings.clear();
                    pc.readings.extend(value.map(|v| ("cpu".to_owned(), v)));
                }
                Step::BuiltIn(on) => pc.built_in(on.then_some("lock")),
                Step::Wait(seconds) => drop(pc.after(seconds.into())),
                Step::Hand(n, p) if hands => pc.hand(n, p),
                Step::Pick(movie) if hands => {
                    pc.pick(if movie { "Movie" } else { "Work" });
                    pc.built_in = None;
                }
                Step::Allow(both) if hands => {
                    if both {
                        pc.allowed.insert(lamp(2))
                    } else {
                        pc.allowed.remove(&lamp(2))
                    };
                }
                _ => {}
            }
            pc.tick();
        }
    }
    /// Everything stops, and enough time passes for every rule to end.
    fn calm_down(pc: &mut Pc) {
        (pc.locked, pc.programs) = (false, Some(vec![]));
        pc.built_in(None);
        pc.readings = [("cpu".to_owned(), 20.0)].into();
        (0..40).for_each(|_| drop(pc.after(10)));
    }

    proptest! {
        #[test]
        fn rules_that_come_and_go_change_nothing(
            before in prop::collection::vec((1..3u8, 1..=100u8), 0..4),
            steps in prop::collection::vec(step(), 0..40),
        ) {
            let mut pc = Pc::new(many_rules(false));
            before.into_iter().for_each(|(n, p)| pc.hand(n, p));
            let picture = pc.picture();
            play(&mut pc, &steps, false);
            calm_down(&mut pc);
            prop_assert_eq!(pc.engine.running().count(), 0);
            prop_assert_eq!(picture, pc.picture());
        }

        #[test]
        fn nothing_is_left_of_deleted_rules(steps in prop::collection::vec(step(), 0..40)) {
            let mut pc = Pc::new(many_rules(true));
            play(&mut pc, &steps, true);
            pc.rules(vec![]);
            pc.tick();
            prop_assert!(!pc.picture().concat().contains("user:"));
            prop_assert!(pc.engine.showing().is_none());
        }

        #[test]
        fn a_device_that_is_not_allowed_is_never_touched(steps in prop::collection::vec(step(), 0..40)) {
            let mut pc = Pc::new(many_rules(true));
            play(&mut pc, &steps, true);
            prop_assert!(pc.control.outcome(&lamp(3)).brightness.is_none());
            // Whatever happened before, one tick is enough to let go of everything.
            pc.control.pick_scene("Work", []);
            pc.engine.scene_picked();
            play(&mut pc, &steps, true);
            pc.allowed.clear();
            pc.tick();
            prop_assert!(!pc.picture().concat().contains("user:"));
            prop_assert!(pc.engine.asked.is_empty());
        }

        #[test]
        fn a_built_in_scene_always_shows_over_ours(steps in prop::collection::vec(step(), 0..40)) {
            let mut pc = Pc::new(vec![
                rule("a", program("a"), to("Night"), GoBackWhenItEnds),
                rule("s", program("b"), to("Movie"), Stay),
            ]);
            play(&mut pc, &steps, false);
            prop_assert_eq!(pc.built_in.is_some(), pc.shows(1) == 1);
        }
    }
}
