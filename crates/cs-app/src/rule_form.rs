//! A rule while the user makes or changes it. It becomes a [`Rule`] only when it says something whole.
//!
//! It can only name a scene or a lamp of [`RuleList`], so no fan, plug or appliance can get in here. A rule that says
//! more than this form can show isn't opened in it, because saving would throw that away.

use cs_model::{Brightness, DeviceId};
use cs_rules::{Do, Rule, RuleId, SetDevice, When, WhenOver};

use crate::state::RuleList;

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
        }
    }
}

impl Draft {
    /// None when the form can't show all that the rule says.
    pub fn of(rule: &Rule) -> Option<Self> {
        let mut draft = Self { id: Some(rule.id.clone()), enabled: rule.enabled, ..Self::default() };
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
            rule.id = format!("r{milliseconds}").parse().map_err(|why| format!("{why}"))?;
        }
        Ok(rule)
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
