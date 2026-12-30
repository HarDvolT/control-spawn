//! Says a rule back in plain words, so that the user can check it.

use cs_model::DeviceId;

use crate::rule::{Do, Rule, SetDevice, When, WhenOver, program_name};

/// Something the app has a friendlier name for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name<'a> {
    Device(&'a DeviceId),
    Reading(&'a str),
}

impl Rule {
    /// "When the PC is locked, switch to the Night scene, and go back when it ends."
    /// `name` gives the user's own name for a device or a reading. Without one, the sentence shows the id.
    pub fn sentence(&self, name: impl Fn(Name) -> Option<String>) -> String {
        let device = |id: &DeviceId| name(Name::Device(id)).unwrap_or_else(|| id.to_string());
        let when = match &self.when {
            When::Time(at) => format!("Every day at {at}"),
            When::PcLocked => "When the PC is locked".into(),
            When::GameRuns => "When a game is running".into(),
            When::ProgramRuns(p) => format!("When {} is running", program_name(p)),
            When::Device(e) => format!("When {} reports \"{}\"", device(&e.device), e.event),
            When::ReadingOver { reading, limit, minutes, unit } => {
                let reading = name(Name::Reading(reading)).unwrap_or_else(|| reading.clone());
                let space = if unit.is_empty() { "" } else { " " };
                format!("When {reading} stays over {limit}{space}{unit} for {}", in_minutes(*minutes))
            }
        };
        let action = match &self.action {
            Do::Scene(scene) => format!("switch to the {scene} scene"),
            Do::Set(set) => changes(set, &device(&set.device)),
        };
        let then = match self.then {
            WhenOver::GoBackWhenItEnds => "go back when it ends".into(),
            WhenOver::GoBackAfterMinutes(m) => format!("go back after {}", in_minutes(m)),
            WhenOver::Stay => "leave it that way".into(),
        };
        format!("{when}, {action}, and {then}.")
    }
}

fn changes(set: &SetDevice, device: &str) -> String {
    let mut looks = Vec::new();
    if let Some(b) = set.brightness {
        looks.push(format!("{}% brightness", b.get()));
    }
    if let Some(c) = set.color {
        looks.push(format!("the colour {c}"));
    }
    if let Some(k) = set.kelvin {
        looks.push(format!("white at {} K", k.get()));
    }
    if set.follow_pc {
        looks.push("the PC's colours".into());
    }
    let looks = looks.join(" and ");
    match (set.on, looks.is_empty()) {
        (None, _) => format!("set {device} to {looks}"),
        (Some(on), true) => format!("turn {device} {}", if on { "on" } else { "off" }),
        (Some(true), false) => format!("turn {device} on with {looks}"),
        (Some(false), false) => format!("turn {device} off and set it to {looks}"),
    }
}

fn in_minutes(minutes: u16) -> String {
    if minutes == 1 { "1 minute".into() } else { format!("{minutes} minutes") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::DeviceEvent;

    #[test]
    fn reads_like_a_sentence() {
        let id: DeviceId = "com.example.lamp:1".parse().unwrap();
        let say = |when, action, then| {
            Rule { id: "r".parse().unwrap(), enabled: true, when, action, then }.sentence(|n| match n {
                Name::Device(_) => Some("the desk lamp".into()),
                Name::Reading("cpu") => Some("the processor's temperature".into()),
                Name::Reading(_) => None,
            })
        };
        assert_eq!(
            say(When::PcLocked, Do::Scene("Night".into()), WhenOver::GoBackWhenItEnds),
            "When the PC is locked, switch to the Night scene, and go back when it ends."
        );
        let blue = SetDevice {
            on: Some(true),
            brightness: Some(40.try_into().unwrap()),
            color: Some("#0000FF".parse().unwrap()),
            ..SetDevice::new(id.clone())
        };
        let hot = When::ReadingOver { reading: "cpu".into(), limit: 85.5, minutes: 5, unit: "°C".into() };
        assert_eq!(
            say(hot, Do::Set(blue), WhenOver::GoBackAfterMinutes(1)),
            "When the processor's temperature stays over 85.5 °C for 5 minutes, turn the desk lamp on with 40% brightness and \
             the colour #0000FF, and go back after 1 minute."
        );
        let off = SetDevice { on: Some(false), ..SetDevice::new(id.clone()) };
        assert_eq!(
            say(When::Time("7:00".parse().unwrap()), Do::Set(off), WhenOver::Stay),
            "Every day at 07:00, turn the desk lamp off, and leave it that way."
        );
        let done = When::Device(DeviceEvent { device: id, event: "done".into() });
        assert!(
            say(done, Do::Scene("Work".into()), WhenOver::Stay).starts_with("When the desk lamp reports \"done\", switch to the")
        );
    }
}
