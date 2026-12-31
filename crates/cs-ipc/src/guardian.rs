//! What the core may ask the guardian, the small service that will own the fans from stage 6.
//!
//! These are message shapes only. Nothing here reads or drives a fan, and the guardian will check every request
//! again with its own rules. There is no message for a limit, a raw speed or the pump.

use serde::{Deserialize, Serialize};

pub const PIPE_NAME: &str = "controlspawn-guardian";
pub const PROTOCOL_VERSION: u32 = 1;

pub mod method {
    pub const HELLO: &str = "hello";
    pub const FANS_GET: &str = "fans.get";
    pub const FANS_SET_MODE: &str = "fans.setMode";
}

/// The board isn't verified, so the BIOS keeps the fans.
pub const NOT_VERIFIED: i64 = -32010;
/// This cause may not change fans.
pub const CAUSE_REFUSED: i64 = -32011;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanMode {
    Silent,
    Standard,
    Turbo,
    Full,
    Custom,
}

/// The pump isn't a group. It runs at 100% and can't be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FanGroup {
    Radiator,
    #[serde(rename = "Case fans")]
    CaseFans,
}

/// Why the core asks. The guardian can't prove it is true, so its limits hold whatever this says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "lowercase", deny_unknown_fields)]
pub enum Cause {
    // With braces, or serde takes any extra field here in spite of `deny_unknown_fields`.
    User {},
    Scene { name: String },
    Rule { rule: String },
    Plugin { id: String },
}

impl Cause {
    /// Fan rule 9: the user, a scene they picked, and the lock, game and night rules. Never a plugin.
    pub fn may_change_fans(&self) -> bool {
        match self {
            Cause::User {} | Cause::Scene { .. } => true,
            Cause::Rule { rule } => matches!(rule.as_str(), "lock" | "game" | "night"),
            Cause::Plugin { .. } => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMode {
    pub group: FanGroup,
    pub mode: FanMode,
    pub cause: Cause,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_example_in_the_plan() {
        let line = r#"{"group":"Radiator","mode":"Silent","cause":{"by":"scene","name":"Night"}}"#;
        let asked: SetMode = serde_json::from_str(line).unwrap();
        assert_eq!(
            asked,
            SetMode { group: FanGroup::Radiator, mode: FanMode::Silent, cause: Cause::Scene { name: "Night".into() } }
        );
        assert_eq!(serde_json::to_string(&asked).unwrap(), line);
    }

    #[test]
    fn the_pump_and_raw_speeds_cannot_be_asked_for() {
        for bad in [
            r#"{"group":"Pump","mode":"Silent","cause":{"by":"user"}}"#,
            r#"{"group":"Radiator","mode":"Silent","percent":10,"cause":{"by":"user"}}"#,
            r#"{"group":"Radiator","mode":"Off","cause":{"by":"user"}}"#,
            r#"{"group":"Radiator","mode":"Silent"}"#,
            r#"{"group":"Radiator","mode":"Silent","cause":{"by":"user","percent":10}}"#,
            r#"{"group":"Radiator","mode":"Silent","cause":{"by":"scene","name":"Night","percent":10}}"#,
        ] {
            assert!(serde_json::from_str::<SetMode>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_user_scenes_and_the_built_in_rules_may_change_fans() {
        let cause = |json| serde_json::from_str::<Cause>(json).unwrap().may_change_fans();
        for yes in [r#"{"by":"user"}"#, r#"{"by":"scene","name":"Night"}"#, r#"{"by":"rule","rule":"game"}"#] {
            assert!(cause(yes), "{yes}");
        }
        for no in [r#"{"by":"rule","rule":"fryer done"}"#, r#"{"by":"plugin","id":"com.example.lamp"}"#] {
            assert!(!cause(no), "{no}");
        }
        assert!(serde_json::from_str::<Cause>(r#"{"by":"nobody"}"#).is_err());
    }
}
