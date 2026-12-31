//! Rules as text: `{"version": 1, "rules": [...]}`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::rule::{BadRule, MAX_RULES, Rule};

pub const VERSION: u64 = 1;
/// A hundred long rules need about 100 KB.
pub const MAX_TEXT: usize = 1 << 20;

/// Why nothing was read. The caller keeps the file as it is, and must not save over it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotLoaded {
    #[error("the saved rules are too big to be ours")]
    TooBig,
    #[error("the saved rules can't be read")]
    Broken,
    #[error("the saved rules don't say which version they are")]
    NoVersion,
    #[error("the saved rules are version {0}, and this app knows version {VERSION}. Update the app to use them")]
    OtherVersion(u64),
}

/// One rule that was left out. The others are fine.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    /// Its place in the list, from 0.
    pub index: usize,
    pub why: String,
    /// What was saved, so that the app can show it or keep a copy.
    pub saved: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    pub rules: Vec<Rule>,
    pub refused: Vec<Refused>,
}

#[derive(Debug, Error)]
pub enum NotSaved {
    #[error("rule {id}: {why}")]
    Bad { id: String, why: BadRule },
    #[error("the rules can't be written: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn load(text: &str) -> Result<Loaded, NotLoaded> {
    if text.len() > MAX_TEXT {
        return Err(NotLoaded::TooBig);
    }
    // Windows editors like to put this mark in front.
    let mut file: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| NotLoaded::Broken)?;
    // The version comes first: what a newer app means by "rules" is not for us to guess.
    match file.get("version").and_then(Value::as_u64) {
        None => return Err(NotLoaded::NoVersion),
        Some(VERSION) => {}
        Some(other) => return Err(NotLoaded::OtherVersion(other)),
    }
    let Some(Value::Array(items)) = file.get_mut("rules").map(Value::take) else { return Err(NotLoaded::Broken) };
    let mut loaded = Loaded::default();
    for (index, saved) in items.into_iter().enumerate() {
        match read_one(&saved, &loaded.rules) {
            Ok(rule) => loaded.rules.push(rule),
            Err(why) => loaded.refused.push(Refused { index, why, saved }),
        }
    }
    Ok(loaded)
}

fn read_one(saved: &Value, before: &[Rule]) -> Result<Rule, String> {
    let rule = Rule::deserialize(saved).map_err(|e| e.to_string())?;
    fits(&rule, before).map_err(|e| e.to_string())?;
    Ok(rule)
}

/// The rule is good by itself and beside the ones before it.
pub(crate) fn fits(rule: &Rule, before: &[Rule]) -> Result<(), BadRule> {
    rule.check()?;
    if before.iter().any(|r| r.id == rule.id) {
        return Err(BadRule::SameId);
    }
    if before.len() >= MAX_RULES { Err(BadRule::TooMany) } else { Ok(()) }
}

/// Refuses to write a rule that [`load`] wouldn't take back.
pub fn save(rules: &[Rule]) -> Result<String, NotSaved> {
    #[derive(Serialize)]
    struct File<'a> {
        version: u64,
        rules: &'a [Rule],
    }
    for (i, rule) in rules.iter().enumerate() {
        fits(rule, &rules[..i]).map_err(|why| NotSaved::Bad { id: rule.id.as_str().to_owned(), why })?;
    }
    Ok(serde_json::to_string_pretty(&File { version: VERSION, rules })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const GOOD: &str = r#"{"id":"a","enabled":true,"when":"pcLocked","do":{"scene":"Night"},"then":"goBackWhenItEnds"}"#;

    fn one(rule: &str) -> Loaded {
        load(&format!(r#"{{"version":1,"rules":[{rule}]}}"#)).unwrap()
    }

    #[test]
    fn every_kind_of_rule_survives_saving() {
        let text = format!(
            r##"{{"version":1,"rules":[{GOOD},
            {{"id":"b","enabled":false,"when":{{"time":"23:00"}},"do":{{"set":{{"device":"com.example.lamp:1","on":true,"color":"#FF0000"}}}},"then":"stay"}},
            {{"id":"c","enabled":true,"when":{{"programRuns":"demo.exe"}},"do":{{"set":{{"device":"com.example.lamp:1","kelvin":2700}}}},"then":"goBackWhenItEnds"}},
            {{"id":"d","enabled":true,"when":{{"device":{{"device":"com.example.oven:1","event":"done"}}}},"do":{{"scene":"Work"}},"then":{{"goBackAfterMinutes":10}}}},
            {{"id":"e","enabled":true,"when":{{"readingOver":{{"reading":"cpu","limit":85.5,"minutes":5}}}},"do":{{"set":{{"device":"com.example.lamp:1","followPc":true}}}},"then":"goBackWhenItEnds"}},
            {{"id":"f","enabled":true,"when":"gameRuns","do":{{"scene":"Gaming"}},"then":"stay"}}]}}"##
        );
        let loaded = load(&text).unwrap();
        assert_eq!((loaded.rules.len(), &loaded.refused), (6, &vec![]));
        assert_eq!(load(&save(&loaded.rules).unwrap()).unwrap(), loaded);
    }

    #[test]
    fn an_unknown_version_is_refused_as_a_whole() {
        for version in [0, 2, 99] {
            let text = format!(r#"{{"version":{version},"rules":[{GOOD}]}}"#);
            assert_eq!(load(&text), Err(NotLoaded::OtherVersion(version)));
        }
        for bad in [r#"{"rules":[]}"#, r#"{"version":"1","rules":[]}"#, r#"{"version":-1,"rules":[]}"#, "[]", "3"] {
            assert_eq!(load(bad), Err(NotLoaded::NoVersion), "{bad}");
        }
        for bad in ["", "{", r#"{"version":1}"#, r#"{"version":1,"rules":{}}"#] {
            assert_eq!(load(bad), Err(NotLoaded::Broken), "{bad}");
        }
    }

    #[test]
    fn a_broken_rule_does_not_lose_the_others() {
        let other = GOOD.replace(r#""a""#, r#""b""#);
        let loaded = one(&format!(r#"{GOOD}, 7, {{"id":"x"}}, {GOOD}, {other}"#));
        assert_eq!(loaded.rules.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(loaded.refused.iter().map(|r| r.index).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(loaded.refused[0].saved, 7);
        assert_eq!(loaded.refused[2].why, "two rules have the same id");
    }

    #[test]
    fn a_rule_that_wants_fans_or_heat_is_refused() {
        let actions = [
            r#"{"fans":"Silent"}"#,
            r#"{"fanMode":{"group":"Radiator","mode":"Silent"}}"#,
            r#"{"start":{"device":"com.example.oven:1"}}"#,
            r#"{"appliance":{"device":"com.example.oven:1","action":"start"}}"#,
            r#"{"scene":"Night","fans":"Silent"}"#,
            r#"{"set":{"device":"com.example.lamp:1","on":true,"fans":"Silent"}}"#,
            r#"{"set":{"device":"com.example.oven:1","on":true,"temperature":200}}"#,
            r#"{"set":{"device":"com.example.oven:1","start":true}}"#,
        ];
        for action in actions {
            let loaded = one(&GOOD.replace(r#"{"scene":"Night"}"#, action));
            assert_eq!((loaded.rules.len(), loaded.refused.len()), (0, 1), "{action}");
        }
        let beside = one(&GOOD.replace(r#""enabled":true"#, r#""enabled":true,"fans":"Silent""#));
        assert!(beside.rules.is_empty());
        assert!(!crate::TRIGGER.may_change_fans());
    }

    #[test]
    fn a_bad_rule_is_not_saved() {
        let mut rules = one(GOOD).rules;
        rules.push(rules[0].clone());
        assert!(matches!(save(&rules), Err(NotSaved::Bad { why: BadRule::SameId, .. })));
    }

    proptest! {
        #[test]
        fn any_text_is_safe_to_load(text in ".{0,200}") {
            let _ = load(&text);
            let _ = one(&serde_json::to_string(&text).unwrap());
        }
    }
}
