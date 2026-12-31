//! A rule while the user makes or changes it. It becomes a [`Rule`] only when it says something whole.
//!
//! It can only name a scene or a lamp of [`RuleList`], so no fan, plug or appliance can get in here. A rule that says
//! more than this form can show isn't opened in it, because saving would throw that away. And it never saves over what
//! changed while it was open.

use cs_model::{Brightness, DeviceId};
use cs_rules::{Do, Rule, RuleId, SetDevice, When, WhenOver};

use crate::state::RuleList;

const CHANGED: &str = "This rule was changed meanwhile, so it wasn't saved. Cancel and open it again to see it.";
const DELETED: &str = "This rule was deleted meanwhile, so it wasn't saved.";
const NO_SCENE: &str = "That scene isn't there any more. Pick another one.";
const NO_LAMP: &str = "That lamp isn't there any more. Pick another one.";
const NO_CORE: &str = "The part that runs your rules isn't there, so this wasn't saved.";
const LOST: &str = "The part that runs your rules went away, so nobody knows if this was saved.";
const ONLY_BEFORE: &str = "Saved, but not what you changed after pressing Save. Press Save again for that.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Time,
    Locked,
    Game,
    Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Scene,
    Lamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Off,
    On,
    Bright,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Stay,
    After,
    /// Not for a time of day: that is over at once.
    Back,
}

pub const TRIGGERS: [Trigger; 4] = [Trigger::Time, Trigger::Locked, Trigger::Game, Trigger::Program];
pub const ACTS: [Act; 2] = [Act::Scene, Act::Lamp];
pub const DOES: [Does; 3] = [Does::Off, Does::On, Does::Bright];
pub const ENDS: [End; 3] = [End::Stay, End::After, End::Back];

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// None for a new one.
    pub id: Option<RuleId>,
    enabled: bool,
    pub when: Trigger,
    pub time: String,
    pub program: String,
    pub act: Act,
    pub scene: Option<String>,
    pub lamp: Option<DeviceId>,
    pub does: Does,
    /// 1 to 100.
    pub brightness: u8,
    pub then: End,
    pub minutes: String,
    /// "Delete this rule?" is on the page.
    pub asks: bool,
    /// Save was pressed, so what is missing is said louder.
    pub pressed: bool,
    /// The rule as the core had it when the form was opened. None for a new one.
    opened: Option<Rule>,
    /// What was last sent, as long as the core may have it.
    sent: Option<Rule>,
    /// Sent, and no answer yet.
    pub waiting: bool,
    /// Why it wasn't saved. Said in the rule's place until something is changed.
    pub said: Option<String>,
    /// The last list there was, so the form can stay when the core goes away.
    pub seen: RuleList,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            id: None,
            enabled: true,
            when: Trigger::Time,
            time: String::new(),
            program: String::new(),
            act: Act::Scene,
            scene: None,
            lamp: None,
            does: Does::Off,
            brightness: 50,
            then: End::Stay,
            minutes: "30".into(),
            asks: false,
            pressed: false,
            opened: None,
            sent: None,
            waiting: false,
            said: None,
            seen: RuleList::default(),
        }
    }
}

impl Draft {
    /// None when the form can't show all that the rule says.
    pub fn of(rule: &Rule) -> Option<Self> {
        let opened = Some(rule.clone());
        let mut draft = Self { id: Some(rule.id.clone()), enabled: rule.enabled, opened, ..Self::default() };
        draft.when = match &rule.when {
            When::Time(at) => {
                draft.time = at.to_string();
                Trigger::Time
            }
            When::PcLocked => Trigger::Locked,
            When::GameRuns => Trigger::Game,
            When::ProgramRuns(file) => {
                draft.program.clone_from(file);
                Trigger::Program
            }
            When::Device(_) | When::ReadingOver { .. } => return None,
        };
        draft.act = match &rule.action {
            Do::Scene(name) => {
                draft.scene = Some(name.clone());
                Act::Scene
            }
            Do::Set(set) => {
                draft.lamp = Some(set.device.clone());
                draft.does = if set.on == Some(false) { Does::Off } else { Does::On };
                if let Some(brightness) = set.brightness {
                    (draft.does, draft.brightness) = (Does::Bright, brightness.get());
                }
                Act::Lamp
            }
        };
        draft.then = match rule.then {
            WhenOver::Stay => End::Stay,
            WhenOver::GoBackWhenItEnds => End::Back,
            WhenOver::GoBackAfterMinutes(minutes) => {
                draft.minutes = minutes.to_string();
                End::After
            }
        };
        (draft.rule().as_ref() == Ok(rule)).then_some(draft)
    }

    /// The rule, or what is still missing. A new one has a stand-in for its id until [`Draft::with_id`].
    pub fn rule(&self) -> Result<Rule, String> {
        let id = match &self.id {
            Some(id) => id.clone(),
            None => "new".parse().map_err(|_| String::new())?,
        };
        let when = match self.when {
            Trigger::Time => When::Time(self.time.trim().parse().map_err(|_| "Type a time, such as 23:00.")?),
            Trigger::Locked => When::PcLocked,
            Trigger::Game => When::GameRuns,
            Trigger::Program if self.program.trim().is_empty() => {
                return Err("Type the name of a program's file, such as photoedit.exe.".into());
            }
            Trigger::Program => When::ProgramRuns(self.program.trim().to_owned()),
        };
        let action = match self.act {
            Act::Scene => Do::Scene(self.scene.clone().ok_or("Pick a scene.")?),
            Act::Lamp => {
                let set = SetDevice::new(self.lamp.clone().ok_or("Pick a lamp.")?);
                Do::Set(match self.does {
                    Does::Off => SetDevice { on: Some(false), ..set },
                    Does::On => SetDevice { on: Some(true), ..set },
                    Does::Bright => {
                        let brightness = Brightness::try_from(self.brightness).map_err(|why| why.to_string())?;
                        SetDevice { on: Some(true), brightness: Some(brightness), ..set }
                    }
                })
            }
        };
        let then = match self.then {
            End::Stay => WhenOver::Stay,
            End::Back => WhenOver::GoBackWhenItEnds,
            End::After => {
                WhenOver::GoBackAfterMinutes(self.minutes.trim().parse().map_err(|_| "Type how many minutes, from 1 to 1440.")?)
            }
        };
        let rule = Rule { id, enabled: self.enabled, when, action, then };
        rule.check().map_err(|why| format!("This can't be saved: {why}."))?;
        Ok(rule)
    }

    /// Ready to save. A new rule gets an id from the clock: two rules made in the same millisecond would need two hands.
    pub fn with_id(&self, milliseconds: u128) -> Result<Rule, String> {
        let mut rule = self.rule()?;
        if self.id.is_none() {
            // Trying again after the core went away keeps the id, or the rule could end up there twice.
            rule.id = match &self.sent {
                Some(sent) => sent.id.clone(),
                None => format!("r{milliseconds}").parse().map_err(|why| format!("{why}"))?,
            };
        }
        Ok(rule)
    }

    /// Save was pressed. The rule to send, or None with the form left as it is. `list` is None without the core.
    pub fn save(&mut self, list: Option<&RuleList>, milliseconds: u128) -> Option<Rule> {
        if self.waiting {
            return None;
        }
        (self.pressed, self.said) = (true, None);
        let Some(list) = list else {
            self.said = Some(NO_CORE.into());
            return None;
        };
        // What is missing is said by itself.
        let rule = self.with_id(milliseconds).ok()?;
        if let Err(why) = self.may_replace(list, &rule.id) {
            self.said = Some(why.into());
            return None;
        }
        (self.sent, self.waiting) = (Some(rule.clone()), true);
        Some(rule)
    }

    fn may_replace(&self, list: &RuleList, id: &RuleId) -> Result<(), &'static str> {
        match list.rules.iter().map(|seen| &seen.rule).find(|now| now.id == *id) {
            // What an earlier try of this form sent may have arrived.
            Some(now) if Some(now) != self.opened.as_ref() && Some(now) != self.sent.as_ref() => return Err(CHANGED),
            None if self.opened.is_some() => return Err(DELETED),
            _ => {}
        }
        match self.act {
            Act::Scene if self.scene_in(list).is_none() => Err(NO_SCENE),
            Act::Lamp if self.lamp_in(list).is_none() => Err(NO_LAMP),
            _ => Ok(()),
        }
    }

    /// The core's word on a save. None when it isn't about what this form waits for, else whether the form is done.
    pub fn answered(&mut self, rule: &Rule, refused: Option<&str>) -> Option<bool> {
        if !self.waiting || self.sent.as_ref() != Some(rule) {
            return None;
        }
        self.waiting = false;
        if let Some(why) = refused {
            (self.sent, self.said) = (None, Some(why.into()));
            return Some(false);
        }
        if self.with_id(0).as_ref() == Ok(rule) {
            return Some(true);
        }
        // Something was changed while it waited: that isn't thrown away.
        (self.id, self.opened, self.said) = (Some(rule.id.clone()), Some(rule.clone()), Some(ONLY_BEFORE.into()));
        Some(false)
    }

    /// The core went away.
    pub fn lost(&mut self) {
        if std::mem::take(&mut self.waiting) {
            self.said = Some(LOST.into());
        }
    }

    pub fn pick_when(&mut self, when: Trigger) {
        self.when = when;
        if when == Trigger::Time && self.then == End::Back {
            self.then = End::Stay;
        }
    }

    /// How many of [`ENDS`] can be picked.
    pub fn ends(&self) -> usize {
        if self.when == Trigger::Time { ENDS.len() - 1 } else { ENDS.len() }
    }

    /// Which of the list's scenes is picked. Capitals don't matter, as in the core.
    pub fn scene_in(&self, list: &RuleList) -> Option<usize> {
        let picked = self.scene.as_ref()?.to_lowercase();
        list.scenes.iter().position(|scene| scene.to_lowercase() == picked)
    }

    pub fn lamp_in(&self, list: &RuleList) -> Option<usize> {
        let picked = self.lamp.as_ref()?;
        list.lamps.iter().position(|(id, _)| id == picked)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::state::{Last, SeenRule};

    /// A list with these rules, the scene "Night" and one lamp.
    fn list(rules: &[&Rule]) -> RuleList {
        let rules = rules.iter().map(|rule| SeenRule { rule: (*rule).clone(), last: Last::NotYet }).collect();
        let lamps = vec![("com.example.lamp:1".parse().unwrap(), "One".to_owned())];
        RuleList { rules, scenes: vec!["Night".into()], lamps, ..RuleList::default() }
    }

    fn night() -> Rule {
        rule(json!("pcLocked"), json!({ "scene": "Night" }), json!("stay"))
    }

    fn lamp_off() -> Rule {
        rule(json!("pcLocked"), json!({ "set": { "device": "com.example.lamp:1", "on": false } }), json!("stay"))
    }

    #[test]
    fn a_rule_that_nothing_happened_to_is_saved() {
        for opened in [night(), lamp_off()] {
            let mut draft = Draft::of(&opened).unwrap();
            // Whether it runs, or when it last did, is not what the user set.
            let mut now = list(&[&opened]);
            now.rules[0].last = Last::Running { since: "14:05".into() };
            draft.pick_when(Trigger::Game);
            let saved = draft.save(Some(&now), 5).unwrap();
            assert_eq!((saved.id.as_str(), &saved.when, &draft.said), ("r7", &When::GameRuns, &None));
        }
    }

    #[test]
    fn a_rule_is_not_saved_over_what_changed_meanwhile() {
        let opened = night();
        let switched = Rule { enabled: true, ..opened.clone() };
        let renamed = Rule { action: Do::Scene("Evening".into()), ..opened.clone() };
        let other = Rule { when: When::GameRuns, ..opened.clone() };
        let mut with_evening = list(&[&renamed]);
        with_evening.scenes = vec!["Evening".into()];
        for (now, why) in
            [(list(&[]), DELETED), (list(&[&switched]), CHANGED), (with_evening, CHANGED), (list(&[&other]), CHANGED)]
        {
            let mut draft = Draft::of(&opened).unwrap();
            draft.pick_when(Trigger::Program);
            draft.program = "demo.exe".into();
            let typed = draft.clone();
            assert_eq!(draft.save(Some(&now), 5), None, "{why}");
            assert_eq!((draft.said.as_deref(), draft.waiting), (Some(why), false));
            assert_eq!((draft.when, draft.program, draft.scene), (typed.when, typed.program, typed.scene));
        }
    }

    #[test]
    fn a_scene_or_a_lamp_that_is_gone_is_not_saved() {
        // The list has a lamp only while it is nothing but a lamp: one that became a plug has left it.
        for (opened, why) in [(night(), NO_SCENE), (lamp_off(), NO_LAMP)] {
            let mut now = list(&[&opened]);
            (now.scenes, now.lamps) = (Vec::new(), Vec::new());
            let mut old = Draft::of(&opened).unwrap();
            let mut new = Draft { id: None, opened: None, ..old.clone() };
            for draft in [&mut old, &mut new] {
                assert_eq!((draft.save(Some(&now), 5), draft.said.as_deref()), (None, Some(why)));
            }
        }
    }

    fn sent() -> (Draft, Rule) {
        let mut draft = Draft { scene: Some("Night".into()), when: Trigger::Locked, ..Draft::default() };
        let rule = draft.save(Some(&list(&[])), 5).unwrap();
        (draft, rule)
    }

    #[test]
    fn the_form_closes_only_when_the_core_says_yes() {
        let (mut draft, rule) = sent();
        assert_eq!((rule.id.as_str(), draft.waiting), ("r5", true));
        assert_eq!(draft.save(Some(&list(&[])), 6), None, "not twice");
        // Word about a switch in the list, say.
        assert_eq!(draft.answered(&night(), None), None);
        assert_eq!(draft.answered(&rule, None), Some(true));
    }

    #[test]
    fn a_refusal_keeps_the_form_and_says_why() {
        let (mut draft, rule) = sent();
        assert_eq!(draft.answered(&rule, Some("There are too many rules.")), Some(false));
        assert_eq!((draft.said.as_deref(), draft.waiting), (Some("There are too many rules."), false));
        assert_eq!((draft.scene.as_deref(), draft.when), (Some("Night"), Trigger::Locked));
        assert_eq!(draft.save(Some(&list(&[])), 6).unwrap().id.as_str(), "r6");
    }

    #[test]
    fn without_the_core_the_form_stays() {
        let (mut draft, rule) = sent();
        draft.lost();
        assert_eq!((draft.said.as_deref(), draft.waiting), (Some(LOST), false));
        assert_eq!((draft.save(None, 6), draft.said.as_deref()), (None, Some(NO_CORE)));
        // It did arrive: the next try replaces that one and makes no second rule.
        assert_eq!(draft.clone().save(Some(&list(&[&rule])), 6), Some(rule.clone()));
        // It didn't arrive.
        assert_eq!(draft.clone().save(Some(&list(&[])), 6), Some(rule.clone()));
        // It arrived, and was then switched off.
        let off = Rule { enabled: false, ..rule };
        assert_eq!((draft.save(Some(&list(&[&off])), 6), draft.said.as_deref()), (None, Some(CHANGED)));
    }

    #[test]
    fn what_is_changed_while_it_waits_is_not_thrown_away() {
        let (mut draft, rule) = sent();
        draft.pick_when(Trigger::Game);
        assert_eq!((draft.answered(&rule, None), draft.said.as_deref()), (Some(false), Some(ONLY_BEFORE)));
        let next = draft.save(Some(&list(&[&rule])), 6).unwrap();
        assert_eq!((next.id, next.when), (rule.id, When::GameRuns));
    }

    fn rule(when: Value, action: Value, then: Value) -> Rule {
        serde_json::from_value(json!({ "id": "r7", "enabled": false, "when": when, "do": action, "then": then })).unwrap()
    }

    #[test]
    fn a_rule_comes_out_of_the_form_as_it_went_in() {
        let night = json!({ "scene": "Night" });
        let lamp = |more: Value| {
            let mut set = json!({ "device": "com.example.lamp:1" });
            set.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            json!({ "set": set })
        };
        for rule in [
            rule(json!({ "time": "07:05" }), night.clone(), json!("stay")),
            rule(json!("pcLocked"), lamp(json!({ "on": false })), json!("goBackWhenItEnds")),
            rule(json!("gameRuns"), lamp(json!({ "on": true })), json!({ "goBackAfterMinutes": 90 })),
            rule(json!({ "programRuns": "Demo.exe" }), lamp(json!({ "on": true, "brightness": 35 })), json!("stay")),
        ] {
            let draft = Draft::of(&rule).unwrap();
            assert_eq!((draft.rule().as_ref(), draft.with_id(5).as_ref()), (Ok(&rule), Ok(&rule)));
        }
        // What the form can't show, it doesn't open: saving would throw it away.
        for rule in [
            rule(json!({ "readingOver": { "reading": "cpu", "limit": 80.0, "minutes": 5 } }), night.clone(), json!("stay")),
            rule(json!({ "device": { "device": "com.example.oven:1", "event": "done" } }), night, json!("stay")),
            rule(json!("pcLocked"), lamp(json!({ "on": true, "color": "#FF0000" })), json!("stay")),
            rule(json!("pcLocked"), lamp(json!({ "brightness": 20 })), json!("stay")),
            rule(json!("pcLocked"), lamp(json!({ "on": false, "brightness": 20 })), json!("stay")),
        ] {
            assert_eq!(Draft::of(&rule), None, "{rule:?}");
        }
    }

    #[test]
    fn it_says_what_is_missing() {
        let mut draft = Draft::default();
        let says = |draft: &Draft| draft.rule().unwrap_err();
        assert_eq!(says(&draft), "Type a time, such as 23:00.");
        for wrong in ["24:00", "eleven", "23"] {
            draft.time = wrong.into();
            assert_eq!(says(&draft), "Type a time, such as 23:00.", "{wrong}");
        }
        draft.time = " 23:00 ".into();
        assert_eq!(says(&draft), "Pick a scene.");
        draft.act = Act::Lamp;
        assert_eq!(says(&draft), "Pick a lamp.");
        draft.lamp = Some("com.example.lamp:1".parse().unwrap());
        assert!(draft.rule().is_ok());
        draft.then = End::After;
        for wrong in ["", "soon", "-5", "70000"] {
            draft.minutes = wrong.into();
            assert_eq!(says(&draft), "Type how many minutes, from 1 to 1440.", "{wrong}");
        }
        draft.minutes = "0".into();
        assert!(says(&draft).contains("minutes go from 1"));
        draft.then = End::Stay;
        draft.pick_when(Trigger::Program);
        assert!(says(&draft).contains("photoedit.exe"));
        draft.program = r"C:\Tools\demo.exe".into();
        assert!(says(&draft).contains("without a folder"));
    }

    #[test]
    fn a_new_rule_gets_an_id_and_a_time_has_no_end() {
        let mut draft = Draft { scene: Some("Night".into()), when: Trigger::Locked, then: End::Back, ..Draft::default() };
        assert_eq!(draft.with_id(1798718400123).unwrap().id.as_str(), "r1798718400123");
        assert_eq!(draft.ends(), 3);
        draft.time = "23:00".into();
        draft.pick_when(Trigger::Time);
        assert_eq!((draft.then, draft.ends()), (End::Stay, 2));
        assert!(draft.rule().is_ok());
    }

    #[test]
    fn finds_what_is_picked_in_the_lists() {
        let lamp: DeviceId = "com.example.lamp:1".parse().unwrap();
        let lamps = vec![("com.example.lamp:0".parse().unwrap(), "Zero".to_owned()), (lamp.clone(), "One".to_owned())];
        let list = RuleList { scenes: vec!["Work".into(), "Night".into()], lamps, ..RuleList::default() };
        let mut draft = Draft { scene: Some("NIGHT".into()), lamp: Some(lamp), ..Draft::default() };
        assert_eq!((draft.scene_in(&list), draft.lamp_in(&list)), (Some(1), Some(1)));
        draft.scene = Some("Gone".into());
        assert_eq!((draft.scene_in(&list), Draft::default().lamp_in(&list)), (None, None));
    }
}
