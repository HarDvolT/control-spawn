//! What the rules need: the trait that tells what the PC does, the list as `rules.json` holds it, and what has to
//! outlive a restart. No I/O. [`crate::core`] runs them.
//!
//! An entry that can't be used here, damaged or from a newer version, stays in `rules.json` as it was. It isn't shown
//! and nothing of it is ever sent.

use std::collections::{BTreeMap, BTreeSet};

use cs_model::{DeviceId, LightState};
use cs_rules::{LocalClock, MAX_RULES, MAX_TEXT, NotLoaded, Rule, RuleId, VERSION, Why, load};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::store::SavedLights;

/// Lamps a rule holds at one time. Far more than a home has.
const MOST_HELD: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    /// Seconds since 1970, for what is kept and shown.
    pub unix: u64,
    /// The user's own date and time, for daily rules.
    pub clock: LocalClock,
}

/// What the rules need to know about the PC. It only tells: nothing here can change anything.
pub trait Surroundings: Send {
    fn now(&mut self) -> Now;
    /// None when it can't be told. Then nothing starts or ends because of it.
    fn locked(&mut self) -> Option<bool>;
    /// The running programs, as paths or at least file names. None when they can't be listed.
    fn programs(&mut self) -> Option<Vec<String>>;
    /// By the name a rule uses. A reading that isn't there is left out, never 0.
    fn readings(&mut self) -> BTreeMap<String, f64>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedRules {
    /// In the user's order, which decides between two that start at once.
    list: Vec<Rule>,
    /// Entries that can't be used here, written back as they were.
    unusable: Vec<Value>,
    /// Everything else in the file.
    other: Map<String, Value>,
}

impl SavedRules {
    pub fn read(text: &str) -> Result<Self, NotLoaded> {
        let loaded = load(text)?;
        let Ok(Value::Object(mut other)) = serde_json::from_str(text.trim_start_matches('\u{feff}')) else {
            return Err(NotLoaded::Broken);
        };
        other.remove("version");
        other.remove("rules");
        let unusable = loaded.refused.into_iter().map(|refused| refused.saved).collect();
        Ok(Self { list: loaded.rules, unusable, other })
    }

    /// The text for the file. An error when it couldn't be read back.
    pub fn write(&self) -> Result<String, String> {
        let mut file = self.other.clone();
        let usable = self.list.iter().map(|rule| json!(rule));
        file.insert("version".into(), VERSION.into());
        file.insert("rules".into(), usable.chain(self.unusable.iter().cloned()).collect());
        let text = serde_json::to_string_pretty(&file).map_err(|why| why.to_string())?;
        if text.len() > MAX_TEXT { Err("There is too much in rules.json.".into()) } else { Ok(text) }
    }

    pub fn list(&self) -> &[Rule] {
        &self.list
    }

    /// A rule that is saved or gone takes what couldn't be used under its id with it, or that would be back later.
    fn forget(&mut self, id: &RuleId) {
        self.unusable.retain(|entry| entry["id"].as_str() != Some(id.as_str()));
    }

    /// Adds it, or takes the place of the one with its id.
    pub fn put(&mut self, rule: Rule) -> Result<(), String> {
        rule.check().map_err(|why| why.to_string())?;
        let at = self.list.iter().position(|other| other.id == rule.id);
        if at.is_none() && self.list.len() >= MAX_RULES {
            return Err(format!("There is room for {MAX_RULES} rules. Delete one first."));
        }
        self.forget(&rule.id);
        match at {
            Some(at) => self.list[at] = rule,
            None => self.list.push(rule),
        }
        Ok(())
    }

    /// False when no rule shows that scene.
    pub fn rename_scene(&mut self, from: &str, to: &str) -> bool {
        self.list.iter_mut().fold(false, |any, rule| rule.rename_scene(from, to) | any)
    }

    pub fn delete(&mut self, id: &RuleId) -> Result<(), String> {
        let at = self.list.iter().position(|rule| rule.id == *id).ok_or("There is no rule with that id.")?;
        self.list.remove(at);
        self.forget(id);
        Ok(())
    }
}

/// What is noted about one rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Noted {
    pub run: Option<NotedRun>,
    pub was_true: bool,
    pub done_on: Option<u32>,
    /// When it last started, in seconds since 1970.
    pub ran: Option<u64>,
    /// Why it stopped the last time.
    pub why: Option<Why>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotedRun {
    pub order: u32,
    /// Seconds since 1970.
    pub until: Option<u64>,
}

/// A lamp that running rules set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    /// What it showed before the first of them. It gets this back after the last.
    pub before: LightState,
    /// What the user changed meanwhile. That stays.
    #[serde(default)]
    pub hand: LightState,
    /// What the rules set last. Only a field that still shows it is given back. An older file doesn't have it, and then
    /// nothing is sent on a guess.
    #[serde(default)]
    pub set: LightState,
    pub rules: BTreeSet<RuleId>,
}

impl Held {
    /// What the lamp has afterwards.
    pub fn after(&self) -> LightState {
        let mut after = self.before.clone();
        overlay(&mut after, &self.hand);
        after
    }
}

/// Puts `newer` on top. A colour and a white take each other's place.
pub fn overlay(state: &mut LightState, newer: &LightState) {
    state.on = newer.on.or(state.on);
    state.brightness = newer.brightness.or(state.brightness);
    if newer.color.is_some() || newer.kelvin.is_some() {
        (state.color, state.kelvin) = (newer.color, newer.kelvin);
    }
}

/// The lights of the PC showed something else before this rule's scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Lit {
    pub rule: RuleId,
    /// Only its looks count. What the user picks meanwhile is put in here too, so that it stays.
    pub before: SavedLights,
}

/// `rules-state.json`: what has to outlive a restart, so that nothing runs twice and a running rule still ends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Journal {
    pub rules: BTreeMap<RuleId, Noted>,
    pub lamps: BTreeMap<DeviceId, Held>,
    pub lights: Option<Lit>,
}

impl Journal {
    /// Each entry is read by itself. A damaged or unknown one is dropped, and the others stay.
    pub fn read(mut file: Value) -> Self {
        fn entries<K: std::str::FromStr + Ord, V: DeserializeOwned>(value: Value) -> impl Iterator<Item = (K, V)> {
            let map = match value {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            map.into_iter().filter_map(|(key, value)| Some((key.parse().ok()?, serde_json::from_value(value).ok()?)))
        }
        // Not `value["name"]`, which panics on what isn't an object.
        fn take(value: &mut Value, name: &str) -> Value {
            value.get_mut(name).map(Value::take).unwrap_or_default()
        }
        let lit = |mut value: Value| {
            let rule = serde_json::from_value(take(&mut value, "rule")).ok()?;
            let before = take(&mut value, "before");
            before.is_object().then(|| Lit { rule, before: SavedLights::read(before) })
        };
        Self {
            rules: entries(take(&mut file, "rules")).take(MAX_RULES).collect(),
            lamps: entries(take(&mut file, "lamps")).take(MOST_HELD).collect(),
            lights: lit(take(&mut file, "lights")),
        }
    }

    pub fn write(&self) -> Value {
        let named = |id: &RuleId, noted: &Noted| (id.as_str().to_owned(), json!(noted));
        let rules: Map<String, Value> = self.rules.iter().map(|(id, noted)| named(id, noted)).collect();
        let lamps: Map<String, Value> = self.lamps.iter().map(|(id, held)| (id.to_string(), json!(held))).collect();
        let lights = self.lights.as_ref().map(|lit| json!({ "rule": lit.rule, "before": lit.before.write() }));
        json!({ "rules": rules, "lamps": lamps, "lights": lights })
    }

    pub fn may_hold_more(&self) -> bool {
        self.lamps.len() < MOST_HELD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str) -> Value {
        json!({ "id": id, "enabled": true, "when": "pcLocked", "do": { "scene": "Night" }, "then": "goBackWhenItEnds" })
    }
    fn ids(saved: &SavedRules) -> Vec<&str> {
        saved.list().iter().map(|rule| rule.id.as_str()).collect()
    }
    fn parsed(saved: &SavedRules) -> Value {
        serde_json::from_str(&saved.write().unwrap()).unwrap()
    }

    #[test]
    fn a_bad_rule_loses_no_other_and_is_not_used() {
        let mut fans = rule("fans");
        fans["do"] = json!({ "fans": "Silent" });
        let mut start = rule("oven");
        start["do"] = json!({ "start": { "device": "com.example.oven:1" } });
        let mut newer = rule("new");
        newer["when"] = json!("moonRises");
        let bad = [fans, start, newer, json!(7), rule("a")];
        let entries: Vec<Value> = [rule("a")].into_iter().chain(bad.clone()).chain([rule("b")]).collect();
        let text = json!({ "version": 1, "rules": entries, "later": true }).to_string();
        let mut saved = SavedRules::read(&text).unwrap();
        assert_eq!(ids(&saved), ["a", "b"]);
        let kept: Vec<Value> = [rule("a"), rule("b")].into_iter().chain(bad).collect();
        assert_eq!(parsed(&saved), json!({ "version": 1, "rules": kept, "later": true }));

        // Saving under the id of an unusable one takes its place, and so does deleting.
        saved.put(serde_json::from_value(rule("fans")).unwrap()).unwrap();
        saved.delete(&"a".parse().unwrap()).unwrap();
        let written = parsed(&saved);
        let left = written["rules"].as_array().unwrap();
        assert_eq!(left.iter().filter(|entry| entry["id"] == "fans").count(), 1);
        assert!(left.iter().all(|entry| entry["id"] != "a"));
        assert!(saved.delete(&"oven".parse().unwrap()).is_err(), "it isn't a rule here");
    }

    #[test]
    fn a_file_from_elsewhere_is_not_taken() {
        for text in ["", "{", "[]", r#"{"version":2,"rules":[]}"#, r#"{"rules":[]}"#] {
            assert!(SavedRules::read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn there_are_limits_and_bad_rules_are_refused() {
        let mut saved = SavedRules::default();
        let one = |n: usize| serde_json::from_value::<Rule>(rule(&format!("r{n}"))).unwrap();
        (0..MAX_RULES).for_each(|n| saved.put(one(n)).unwrap());
        assert!(saved.put(one(MAX_RULES)).unwrap_err().contains("100"));
        assert_eq!(saved.put(one(0)), Ok(()), "changing one is fine");
        let mut endless = one(0);
        endless.when = cs_rules::When::Time("7:00".parse().unwrap());
        assert!(saved.put(endless).is_err());
    }

    #[test]
    fn a_damaged_note_loses_no_other() {
        let good = json!({ "before": { "on": true }, "rules": ["a"] });
        let journal = Journal::read(json!({
            "rules": { "a": { "ran": 5, "why": "over" }, "b": { "ran": -1 }, "c": { "fans": 1 }, "no spaces": {} },
            "lamps": {
                "com.example.lamp:1": good,
                "com.example.lamp:2": { "before": { "on": true, "start": true }, "rules": ["a"] },
                "com.example.lamp:3": 7,
                "no colon": good,
            },
            "lights": { "rule": "a", "before": 7 },
        }));
        assert_eq!(journal.rules.keys().map(RuleId::as_str).collect::<Vec<_>>(), ["a"]);
        assert_eq!(journal.lamps.len(), 1);
        assert_eq!(journal.lights, None);
        assert_eq!(Journal::read(journal.write()), journal);
        for damaged in [json!(null), json!([]), json!("x"), json!({ "rules": 7 })] {
            assert_eq!(Journal::read(damaged), Journal::default());
        }
    }
}
