//! What the Rules page says. The form for one rule is in [`crate::rule_form`].
//!
//! The sentence of a rule comes from `cs-rules`. Why it ran or didn't is worded here.

use std::borrow::Cow;

use cs_ipc::core::{self as wire, RuleNow, Snapshot};
use cs_model::DeviceId;
use cs_rules::{Name, Rule, RuleId, When, Why};

use crate::devices::{self, Which};
use crate::health::{self, CoreLink};
use crate::rule_form::Draft;
use crate::state::{Clock, Last, RuleList, SeenRule, State};

const PRETEND: &str = "Pretend rules on a pretend PC. A rule only changes lights. It never changes a fan, a plug or an \
                       appliance.";
const REAL: &str = "A rule only changes lights. It never changes a fan, a plug or an appliance. Today's app keeps its own \
                    lock, game and night rules.";
const NONE_YET: &str = "No rules yet. A rule is one sentence: when something happens, do something.";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    /// Under the title. Empty without rules to talk about.
    pub words: &'static str,
    /// "9 rules, 8 on". Empty without rules.
    pub count: String,
    /// Said in the list's place when there is nothing in it.
    pub empty: &'static str,
    /// Rules can be made here.
    pub can_add: bool,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: RuleId,
    pub sentence: String,
    pub on: bool,
    pub last: String,
    /// What the rule can't do, where somebody could think it can. Often empty.
    pub note: &'static str,
    /// The form can show all of it.
    pub can_change: bool,
    /// The whole card for a screen reader.
    pub spoken: String,
}

/// The rules, wherever they come from. None when nobody can tell.
pub fn list(state: &State) -> Option<Cow<'_, RuleList>> {
    match (&state.rules, &state.core) {
        (Some(pretend), _) => Some(Cow::Borrowed(pretend)),
        (None, Some(core)) => Some(Cow::Owned(of_core(state, core))),
        (None, None) => None,
    }
}

fn of_core(state: &State, core: &Snapshot) -> RuleList {
    let is_lamp = |device: &&wire::Device| {
        let light = device.capabilities.contains(&cs_model::CapabilityKind::Light);
        light && devices::only_a_lamp(state, &Which::Core(device.id.clone()))
    };
    RuleList {
        rules: core.rules.iter().map(|seen| SeenRule { rule: seen.rule.clone(), last: now(seen, state.clock) }).collect(),
        names: core.devices.iter().map(|device| (device.id.to_string(), device.name.clone())).collect(),
        scenes: core.scenes.iter().map(|scene| scene.name.clone()).collect(),
        lamps: core.devices.iter().filter(is_lamp).map(|device| (device.id.clone(), device.name.clone())).collect(),
    }
}

fn now(seen: &wire::SeenRule, clock: Option<Clock>) -> Last {
    let at = seen.ran.map(|ran| clock.map_or_else(|| "earlier".to_owned(), |clock| clock.words(ran)));
    match (seen.state, at) {
        (RuleNow::Waits, _) => Last::Waits,
        (RuleNow::NoReading, _) => Last::NoReading,
        (RuleNow::NoScene, _) => Last::NoScene,
        (RuleNow::NoDevice, _) => Last::NoLamp,
        (RuleNow::Running, Some(at)) => Last::Running { since: at.strip_prefix("today at ").unwrap_or(&at).to_owned() },
        (RuleNow::Ended { why }, Some(at)) => Last::Ended { at, why },
        (RuleNow::Idle, Some(at)) => Last::Ran { at },
        // It never did anything, whatever it is waiting for now.
        (RuleNow::Running | RuleNow::Ended { .. } | RuleNow::Idle, None) => Last::NotYet,
    }
}

pub fn page(state: &State) -> Page {
    let Some(list) = list(state) else {
        // As on the Plugins page: the banner says what is wrong.
        let empty = match state.core_link {
            CoreLink::Fine => "Looking for the part that runs your rules.",
            CoreLink::Gone | CoreLink::Waits | CoreLink::Disabled => "Your rules show here once it runs again.",
            CoreLink::Differs => "Your rules show here once both are the same version.",
        };
        return Page { empty, ..Page::default() };
    };
    let pretend = state.rules.is_some();
    // The core brings its own news, and is gone at once when it stops.
    let old = if pretend { health::seen_at(state) } else { None };
    let rows: Vec<Row> = list.rules.iter().map(|seen| row(&list, seen, old)).collect();
    let count = match (rows.len(), rows.iter().filter(|r| r.on).count()) {
        (0, _) => String::new(),
        (1, on) => format!("1 rule, {}", if on == 1 { "on" } else { "off" }),
        (all, on) => format!("{all} rules, {on} on"),
    };
    let empty = if rows.is_empty() { NONE_YET } else { "" };
    Page { words: if pretend { PRETEND } else { REAL }, count, empty, can_add: true, rows }
}

/// The rule in the user's own words for things.
pub fn sentence(list: &RuleList, rule: &Rule) -> String {
    rule.sentence(|wanted| match wanted {
        Name::Device(id) => list.names.get(&id.to_string()).cloned(),
        Name::Reading(reading) => list.names.get(reading).cloned(),
    })
}

fn row(list: &RuleList, seen: &SeenRule, old: Option<&str>) -> Row {
    let rule = &seen.rule;
    let sentence = sentence(list, rule);
    // With old news nobody knows that a rule still runs.
    let last = match (old, &seen.last) {
        (Some(at), Last::Running { since }) if rule.enabled => {
            format!("At {at} it was running since {since}, because {}.", because(list, &rule.when))
        }
        _ => last(list, rule, &seen.last),
    };
    // A rule about heat that only changes lights could be taken for one that cools.
    let note = match rule.when {
        When::ReadingOver { .. } | When::Device(_) => "It can't change the fans.",
        _ => "",
    };
    // With a full stop, so a screen reader pauses after it.
    let on = if rule.enabled { "On." } else { "Off." };
    let parts = [sentence.as_str(), on, &last, note];
    let spoken = parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    Row { id: rule.id.clone(), sentence, on: rule.enabled, last, note, can_change: Draft::of(rule).is_some(), spoken }
}

fn last(list: &RuleList, rule: &Rule, last: &Last) -> String {
    if !rule.enabled {
        return "Switched off, so it doesn't run.".into();
    }
    match last {
        Last::NotYet => format!("Hasn't run: {}.", not_yet(list, &rule.when)),
        Last::Running { since } => format!("Running since {since}, because {}.", because(list, &rule.when)),
        Last::Ran { at } => format!("Last ran {at}, because {}. It stays that way.", because(list, &rule.when)),
        Last::Ended { at, why } => {
            format!("Last ran {at}, because {}. It ended because {}.", because(list, &rule.when), ended(*why))
        }
        Last::Waits => "Its scene waits: another rule sets the scene now.".into(),
        Last::NoReading => "Didn't run: there is no reading to go by.".into(),
        Last::NoScene => "Didn't run: its scene is gone.".into(),
        Last::NoLamp => "Can't run: its lamp isn't there.".into(),
    }
}

/// What started it, to follow "because".
fn because(list: &RuleList, when: &When) -> String {
    match when {
        When::Time(at) => format!("it was {at}"),
        When::PcLocked => "the PC was locked".into(),
        When::GameRuns => "a game was running".into(),
        When::ProgramRuns(file) => format!("{} was running", program(file)),
        When::Device(e) => format!("{} reported \"{}\"", device(list, &e.device), e.event),
        When::ReadingOver { reading, limit, minutes, unit } => {
            format!("{} stayed over {}", named(list, reading), amount(*limit, unit, *minutes))
        }
    }
}

/// Why it never ran, to follow "Hasn't run:".
fn not_yet(list: &RuleList, when: &When) -> String {
    match when {
        When::Time(at) => format!("it hasn't been {at} since the rule was made"),
        When::PcLocked => "the PC hasn't been locked".into(),
        When::GameRuns => "no game has run".into(),
        When::ProgramRuns(file) => format!("{} hasn't run", program(file)),
        When::Device(e) => format!("{} hasn't reported \"{}\"", device(list, &e.device), e.event),
        When::ReadingOver { reading, limit, minutes, unit } => {
            format!("{} hasn't stayed over {}", named(list, reading), amount(*limit, unit, *minutes))
        }
    }
}

fn ended(why: Why) -> &'static str {
    match why {
        Why::Over => "what started it was over",
        Why::TimeUp => "its minutes were up",
        Why::ReadingLost => "the reading was missing for five minutes",
        Why::ScenePicked => "you picked a scene",
        Why::Replaced => "another rule switched to a scene that stays",
        Why::Changed => "the rule was changed or switched off",
    }
}

fn named(list: &RuleList, id: &str) -> String {
    list.names.get(id).map_or_else(|| id.to_owned(), Clone::clone)
}

fn device(list: &RuleList, id: &DeviceId) -> String {
    named(list, &id.to_string())
}

/// As the sentence says it: without `.exe`.
fn program(file: &str) -> &str {
    let file = file.trim();
    match file.len().checked_sub(4).and_then(|at| file.split_at_checked(at)) {
        Some((stem, end)) if end.eq_ignore_ascii_case(".exe") => stem,
        _ => file,
    }
}

/// "80 °C for 5 minutes", as the sentence says it.
fn amount(limit: f64, unit: &str, minutes: u16) -> String {
    let space = if unit.is_empty() { "" } else { " " };
    let s = if minutes == 1 { "" } else { "s" };
    format!("{limit}{space}{unit} for {minutes} minute{s}")
}

#[cfg(test)]
mod tests {
    use cs_rules::{DeviceEvent, Do, WhenOver};
    use serde_json::{Value, json};

    use super::*;
    use crate::demo;

    fn rule(when: When, enabled: bool) -> Rule {
        let action = Do::Scene("Night".into());
        Rule { id: "r".parse().unwrap(), enabled, when, action, then: WhenOver::Stay }
    }

    fn one(when: When, enabled: bool, last: Last) -> Row {
        let rules = vec![SeenRule { rule: rule(when, enabled), last }];
        let state = State { rules: Some(RuleList { rules, ..RuleList::default() }), ..State::default() };
        page(&state).rows.remove(0)
    }

    fn pretend(count: usize) -> Page {
        page(&State { rules: Some(demo::rules(count)), ..State::default() })
    }

    #[test]
    fn without_the_core_it_says_only_what_is_not_known() {
        for (core_link, words) in [
            (CoreLink::Fine, "Looking for the part that runs your rules."),
            (CoreLink::Gone, "Your rules show here once it runs again."),
            (CoreLink::Disabled, "Your rules show here once it runs again."),
            (CoreLink::Differs, "Your rules show here once both are the same version."),
        ] {
            let page = page(&State { core_link, ..State::default() });
            assert_eq!((page.words, page.empty, page.can_add, page.rows.len()), ("", words, false, 0));
        }
    }

    fn real(state: RuleNow, ran: Option<u64>) -> State {
        let rule: Value = json!({ "id": "r1", "enabled": true, "when": "pcLocked",
            "do": { "set": { "device": "com.example.lamp:1", "on": false } }, "then": "stay" });
        let device = |local: &str, capabilities: Value| {
            json!({ "id": format!("com.example.lamp:{local}"), "name": format!("Number {local}"),
                "capabilities": capabilities, "health": "online", "light": {} })
        };
        let devices = [
            device("1", json!(["light@1"])),
            device("2", json!(["light@1", "switch@1"])),
            device("3", json!(["light@1", "appliance@1"])),
            device("4", json!(["switch@1"])),
        ];
        let core = json!({ "devices": devices, "plugins": [], "scenes": [{ "name": "Night" }],
            "rules": [{ "rule": rule, "ran": ran, "state": state }] });
        let clock = Some(Clock { unix: 1_000_000, local: 1_000_000 / 60 });
        State { core: Some(serde_json::from_value(core).unwrap()), clock, ..State::default() }
    }

    #[test]
    fn the_cores_rules_are_shown_and_can_be_changed() {
        let ran = Some(1_000_000 - 3600);
        for (state, ran, last) in [
            (RuleNow::Idle, None, "Hasn't run: the PC hasn't been locked."),
            (RuleNow::Idle, ran, "Last ran today at 12:46, because the PC was locked. It stays that way."),
            (RuleNow::Running, ran, "Running since 12:46, because the PC was locked."),
            (RuleNow::Waits, ran, "Its scene waits: another rule sets the scene now."),
            (
                RuleNow::Ended { why: Why::Over },
                ran,
                "Last ran today at 12:46, because the PC was locked. It ended because what started it was over.",
            ),
            (RuleNow::NoDevice, ran, "Can't run: its lamp isn't there."),
        ] {
            let page = page(&real(state, ran));
            assert_eq!((page.words, page.count.as_str(), page.can_add), (REAL, "1 rule, on", true));
            let row = &page.rows[0];
            assert_eq!((row.last.as_str(), row.can_change), (last, true));
            assert_eq!(row.sentence, "When the PC is locked, turn Number 1 off, and leave it that way.");
        }
    }

    #[test]
    fn a_rule_can_only_be_made_for_what_is_nothing_but_a_lamp() {
        let state = real(RuleNow::Idle, None);
        let list = list(&state).unwrap().into_owned();
        assert_eq!(list.lamps.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>(), ["Number 1"]);
        assert_eq!(list.scenes, ["Night"]);
    }

    #[test]
    fn an_empty_list_is_not_the_same_as_none() {
        let page = pretend(0);
        assert_eq!((page.words, page.count.as_str(), page.empty, page.rows.len()), (PRETEND, "", NONE_YET, 0));
    }

    #[test]
    fn old_news_does_not_say_that_a_rule_runs_now() {
        let old = demo::in_state("old", "Gaming").unwrap();
        let running: Vec<String> = page(&old).rows.into_iter().map(|row| row.last).collect();
        assert!(running.iter().any(|last| last.starts_with("At 22:14 it was running since 14:05")));
        assert!(!running.iter().any(|last| last.starts_with("Running")));
    }

    #[test]
    fn counts_one_and_thirty() {
        for (n, words) in [(1, "1 rule, on"), (9, "9 rules, 8 on"), (30, "30 rules, 27 on")] {
            let page = pretend(n);
            assert_eq!((page.count.as_str(), page.rows.len(), page.empty), (words, n, ""));
        }
    }

    #[test]
    fn says_why_a_rule_ran_or_did_not() {
        let at = || "today at 12:00".to_owned();
        for (last, words) in [
            (Last::NotYet, "Hasn't run: the PC hasn't been locked."),
            (Last::Running { since: "14:05".into() }, "Running since 14:05, because the PC was locked."),
            (Last::Ran { at: at() }, "Last ran today at 12:00, because the PC was locked. It stays that way."),
            (
                Last::Ended { at: at(), why: Why::ScenePicked },
                "Last ran today at 12:00, because the PC was locked. It ended because you picked a scene.",
            ),
            (Last::Waits, "Its scene waits: another rule sets the scene now."),
            (Last::NoReading, "Didn't run: there is no reading to go by."),
            (Last::NoScene, "Didn't run: its scene is gone."),
            (Last::NoLamp, "Can't run: its lamp isn't there."),
        ] {
            assert_eq!(one(When::PcLocked, true, last).last, words);
        }
        let off = one(When::PcLocked, false, Last::Running { since: "14:05".into() });
        assert_eq!((off.on, off.last.as_str()), (false, "Switched off, so it doesn't run."));
    }

    #[test]
    fn every_trigger_has_words_for_why() {
        let device: DeviceId = "com.example.oven:1".parse().unwrap();
        let list = RuleList { names: [("com.example.oven:1".into(), "the oven".into())].into(), ..RuleList::default() };
        let hot = When::ReadingOver { reading: "cpu".into(), limit: 80.5, minutes: 1, unit: String::new() };
        for (when, ran, not) in [
            (When::Time("7:00".parse().unwrap()), "it was 07:00", "it hasn't been 07:00 since the rule was made"),
            (When::PcLocked, "the PC was locked", "the PC hasn't been locked"),
            (When::GameRuns, "a game was running", "no game has run"),
            (When::ProgramRuns(" demo.EXE ".into()), "demo was running", "demo hasn't run"),
            (
                When::Device(DeviceEvent { device, event: "done".into() }),
                "the oven reported \"done\"",
                "the oven hasn't reported \"done\"",
            ),
            (hot, "cpu stayed over 80.5 for 1 minute", "cpu hasn't stayed over 80.5 for 1 minute"),
        ] {
            assert_eq!((because(&list, &when).as_str(), not_yet(&list, &when).as_str()), (ran, not));
        }
    }

    #[test]
    fn a_screen_reader_hears_the_whole_card() {
        let row = one(When::PcLocked, true, Last::NoScene);
        assert_eq!(
            row.spoken,
            "When the PC is locked, switch to the Night scene, and leave it that way. On. Didn't run: its scene is gone."
        );
    }

    #[test]
    fn a_rule_about_heat_or_a_device_says_it_cannot_change_the_fans() {
        let rows = pretend(9).rows;
        for row in &rows {
            let about = row.sentence.contains("stays over") || row.sentence.contains("reports");
            assert_eq!(!row.note.is_empty(), about, "{}", row.sentence);
            assert_eq!(row.spoken.ends_with("It can't change the fans."), about, "{}", row.spoken);
        }
        assert_eq!(rows.iter().filter(|row| !row.note.is_empty()).count(), 3);
    }

    #[test]
    fn the_pretend_rules_could_be_saved_and_show_no_ids() {
        let rules: Vec<Rule> = demo::rules(30).rules.into_iter().map(|seen| seen.rule).collect();
        cs_rules::save(&rules).unwrap();
        let rows = page(&demo::state("Gaming")).rows;
        assert_eq!(rows[0].sentence, "When the PC is locked, turn the desk lamp off, and go back when it ends.");
        for row in &rows {
            assert!(!row.spoken.contains("com.controlspawn"), "{}", row.spoken);
        }
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let page = page(&state);
            assert!(page.rows.is_empty());
            crate::nothing::nameless(&crate::nothing::said(&page));
        }
    }
}
