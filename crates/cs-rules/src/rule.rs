//! What a rule is made of, and what makes one valid.

use std::fmt;
use std::str::FromStr;

use cs_model::control::{Follows, Tone, Want};
use cs_model::rules::TimeOfDay;
use cs_model::{Brightness, DeviceId, Kelvin, Rgb};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// More than anyone builds by hand. It keeps a broken file from slowing every check down.
pub const MAX_RULES: usize = 100;
/// A day. Longer than that, people mean "stay".
pub const MAX_MINUTES: u16 = 24 * 60;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 100;
const MAX_UNIT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BadRule {
    #[error("a rule id has 1 to 64 letters, digits, - or _")]
    Id,
    #[error("two rules have the same id")]
    SameId,
    #[error("there are more than {MAX_RULES} rules")]
    TooMany,
    #[error("{0} is empty, too long or has a character that can't be shown")]
    Text(&'static str),
    #[error("a time looks like 23:00")]
    Time,
    #[error("a program is a file name such as game.exe, without a folder")]
    Program,
    #[error("the limit isn't a number")]
    Limit,
    #[error("minutes go from 1 to {MAX_MINUTES}")]
    Minutes,
    #[error("a time or a device's event is over at once, so there is no end to go back at. Choose some minutes, or stay")]
    NoEnd,
    #[error("the rule doesn't say what to change on the device")]
    NothingToSet,
    #[error("a lamp shows a colour, a white tone or the PC's colours, only one of them")]
    TwoTones,
}

/// Picked by the app, once for each rule. It stays the same when the user edits the rule.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RuleId(String);

impl RuleId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The name in `Control`. The prefix keeps a rule with the id "lock" apart from the built-in lock rule.
    pub fn in_control(&self) -> String {
        format!("user:{}", self.0)
    }
}

impl FromStr for RuleId {
    type Err = BadRule;
    fn from_str(text: &str) -> Result<Self, BadRule> {
        let good =
            (1..=MAX_ID).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if good { Ok(Self(text.to_owned())) } else { Err(BadRule::Id) }
    }
}

impl TryFrom<String> for RuleId {
    type Error = BadRule;
    fn try_from(text: String) -> Result<Self, BadRule> {
        text.parse()
    }
}

impl From<RuleId> for String {
    fn from(id: RuleId) -> Self {
        id.0
    }
}

/// A time of day that can be saved and shown: `23:00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TimeText(u16);

impl TimeText {
    pub fn minutes(self) -> u16 {
        self.0
    }
}

impl FromStr for TimeText {
    type Err = BadRule;
    fn from_str(text: &str) -> Result<Self, BadRule> {
        // TimeOfDay knows what a good time looks like, but doesn't give its hour and minute back.
        TimeOfDay::parse(text).ok_or(BadRule::Time)?;
        let (hour, minute) = text.trim().split_once(':').ok_or(BadRule::Time)?;
        let number = |t: &str| t.parse::<u16>().map_err(|_| BadRule::Time);
        Ok(Self(number(hour)? * 60 + number(minute)?))
    }
}

impl fmt::Display for TimeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl TryFrom<String> for TimeText {
    type Error = BadRule;
    fn try_from(text: String) -> Result<Self, BadRule> {
        text.parse()
    }
}

impl From<TimeText> for String {
    fn from(time: TimeText) -> Self {
        time.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    pub id: RuleId,
    pub enabled: bool,
    pub when: When,
    #[serde(rename = "do")]
    pub action: Do,
    pub then: WhenOver,
}

/// What starts the rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum When {
    /// Every day at this time.
    Time(TimeText),
    PcLocked,
    /// Any game, found the way the built-in game rule finds one.
    GameRuns,
    /// One program, by its file name.
    ProgramRuns(String),
    /// A plugin reported this, such as a fryer that is done. It can start a rule. No rule can start the fryer.
    Device(DeviceEvent),
    ReadingOver {
        reading: String,
        limit: f64,
        minutes: u16,
        /// Only for the sentence: "°C".
        #[serde(default)]
        unit: String,
    },
}

impl When {
    /// True when the trigger lasts, so that it can end.
    pub fn lasts(&self) -> bool {
        !matches!(self, When::Time(_) | When::Device(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceEvent {
    pub device: DeviceId,
    pub event: String,
}

/// What the rule does. There is no fan here and no appliance, on purpose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Do {
    Scene(String),
    Set(SetDevice),
}

/// A light or a switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetDevice {
    pub device: DeviceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<Brightness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kelvin: Option<Kelvin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_pc: bool,
}

impl SetDevice {
    pub fn new(device: DeviceId) -> Self {
        Self { device, on: None, brightness: None, color: None, kelvin: None, follow_pc: false }
    }

    pub fn want(&self) -> Result<Want, BadRule> {
        let tone = match (self.color, self.kelvin, self.follow_pc) {
            (None, None, false) => None,
            (Some(c), None, false) => Some(Tone::Color(c)),
            (None, Some(k), false) => Some(Tone::White(k)),
            (None, None, true) => Some(Tone::FollowPc(Follows::Pc)),
            _ => return Err(BadRule::TwoTones),
        };
        let want = Want { on: self.on, brightness: self.brightness, tone };
        if want == Want::default() { Err(BadRule::NothingToSet) } else { Ok(want) }
    }
}

/// What happens after the rule did its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhenOver {
    GoBackWhenItEnds,
    GoBackAfterMinutes(u16),
    /// Until a scene is picked. A device it set also goes back when the rule is changed or deleted.
    Stay,
}

impl Rule {
    /// True when the rule shows that scene, and now has its new name.
    pub fn rename_scene(&mut self, from: &str, to: &str) -> bool {
        match &mut self.action {
            Do::Scene(name) if same_name(name, from) => {
                *name = to.to_owned();
                true
            }
            _ => false,
        }
    }

    pub fn check(&self) -> Result<(), BadRule> {
        match &self.when {
            When::Time(_) | When::PcLocked | When::GameRuns => {}
            When::ProgramRuns(name) => {
                shown(name, MAX_NAME, "the program")?;
                if name.contains(['\\', '/', ':']) || program_name(name).is_empty() {
                    return Err(BadRule::Program);
                }
            }
            When::Device(e) => shown(&e.event, MAX_NAME, "the event")?,
            When::ReadingOver { reading, limit, minutes, unit } => {
                shown(reading, MAX_NAME, "the reading")?;
                if !unit.is_empty() {
                    shown(unit, MAX_UNIT, "the unit")?;
                }
                if !limit.is_finite() {
                    return Err(BadRule::Limit);
                }
                minutes_ok(*minutes)?;
            }
        }
        match &self.action {
            Do::Scene(name) => shown(name, MAX_NAME, "the scene")?,
            Do::Set(set) => drop(set.want()?),
        }
        match self.then {
            WhenOver::GoBackWhenItEnds if !self.when.lasts() => Err(BadRule::NoEnd),
            WhenOver::GoBackAfterMinutes(minutes) => minutes_ok(minutes),
            _ => Ok(()),
        }
    }
}

/// Scenes have the same name in any capitals.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Without `.exe` and spaces around it.
pub(crate) fn program_name(name: &str) -> &str {
    let name = name.trim();
    match name.len().checked_sub(4).and_then(|at| name.split_at_checked(at)) {
        Some((stem, end)) if end.eq_ignore_ascii_case(".exe") => stem,
        _ => name,
    }
}

fn minutes_ok(minutes: u16) -> Result<(), BadRule> {
    if (1..=MAX_MINUTES).contains(&minutes) { Ok(()) } else { Err(BadRule::Minutes) }
}

fn shown(text: &str, max: usize, what: &'static str) -> Result<(), BadRule> {
    let good = !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control);
    if good { Ok(()) } else { Err(BadRule::Text(what)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(when: When, action: Do, then: WhenOver) -> Rule {
        Rule { id: "r1".parse().unwrap(), enabled: true, when, action, then }
    }
    fn night() -> Do {
        Do::Scene("Night".into())
    }
    fn lamp() -> SetDevice {
        SetDevice::new("com.example.lamp:1".parse().unwrap())
    }
    fn over(limit: f64, minutes: u16) -> When {
        When::ReadingOver { reading: "cpu".into(), limit, minutes, unit: "°C".into() }
    }

    #[test]
    fn a_moment_has_no_end_to_go_back_at() {
        let done = When::Device(DeviceEvent { device: lamp().device, event: "done".into() });
        for when in [When::Time("23:00".parse().unwrap()), done] {
            assert_eq!(rule(when.clone(), night(), WhenOver::GoBackWhenItEnds).check(), Err(BadRule::NoEnd));
            assert_eq!(rule(when.clone(), night(), WhenOver::GoBackAfterMinutes(5)).check(), Ok(()));
            assert_eq!(rule(when, night(), WhenOver::Stay).check(), Ok(()));
        }
        assert_eq!(rule(When::PcLocked, night(), WhenOver::GoBackWhenItEnds).check(), Ok(()));
    }

    #[test]
    fn bad_values_are_refused() {
        let check = |when, action, then| rule(when, action, then).check();
        assert_eq!(check(over(f64::NAN, 5), night(), WhenOver::Stay), Err(BadRule::Limit));
        assert_eq!(check(over(80.0, 0), night(), WhenOver::Stay), Err(BadRule::Minutes));
        assert_eq!(check(When::PcLocked, night(), WhenOver::GoBackAfterMinutes(1441)), Err(BadRule::Minutes));
        assert_eq!(check(When::PcLocked, Do::Scene(" ".into()), WhenOver::Stay), Err(BadRule::Text("the scene")));
        for bad in [r"C:\games\a.exe", ".exe", "a/b"] {
            assert_eq!(check(When::ProgramRuns(bad.into()), night(), WhenOver::Stay), Err(BadRule::Program), "{bad}");
        }
        assert_eq!(check(When::PcLocked, Do::Set(lamp()), WhenOver::Stay), Err(BadRule::NothingToSet));
        let two = SetDevice { follow_pc: true, color: Some("#FF0000".parse().unwrap()), ..lamp() };
        assert_eq!(check(When::PcLocked, Do::Set(two), WhenOver::Stay), Err(BadRule::TwoTones));
        for bad in ["", "a b", "user:lock", &"x".repeat(65)] {
            assert_eq!(bad.parse::<RuleId>(), Err(BadRule::Id), "{bad}");
        }
        assert!("24:00".parse::<TimeText>().is_err());
        assert_eq!("7:05".parse::<TimeText>().unwrap().to_string(), "07:05");
    }

    #[test]
    fn program_names_lose_only_the_exe() {
        assert_eq!(program_name(" Demo.Tool.EXE "), "Demo.Tool");
        assert_eq!(program_name("demo.tool"), "demo.tool");
        assert_eq!(program_name("aé.e"), "aé.e", "cutting inside a letter must not panic");
    }
}
