//! Names of plugins and devices.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Windows allows 64 characters for an AppContainer name, and a plugin's container carries its id.
pub const MAX_PLUGIN_ID: usize = 64;
/// Long enough for any serial number or MAC address, short enough for a log line.
pub const MAX_LOCAL_ID: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadId {
    #[error("a plugin id needs at least two parts, such as com.example.lamp")]
    TooFewParts,
    #[error("the id is too long")]
    TooLong,
    #[error("the id has a character that isn't allowed")]
    BadCharacter,
    #[error("Windows reserves this name")]
    Reserved,
    #[error("the id is empty")]
    Empty,
}

/// Reverse-DNS, lower case: `com.controlspawn.yeelight`. It is also the plugin's folder name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginId(String);

impl PluginId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The host adds the prefix, so one plugin can never name another plugin's device.
    pub fn device(&self, local: &str) -> Result<DeviceId, BadId> {
        if local.is_empty() {
            return Err(BadId::Empty);
        }
        if local.len() > MAX_LOCAL_ID {
            return Err(BadId::TooLong);
        }
        if !local.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(BadId::BadCharacter);
        }
        Ok(DeviceId { plugin: self.clone(), local: local.to_owned() })
    }
}

impl FromStr for PluginId {
    type Err = BadId;

    fn from_str(text: &str) -> Result<Self, BadId> {
        if text.is_empty() {
            return Err(BadId::Empty);
        }
        if text.len() > MAX_PLUGIN_ID {
            return Err(BadId::TooLong);
        }
        for part in text.split('.') {
            let letters = part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if part.is_empty() || !letters || part.starts_with('-') || part.ends_with('-') {
                return Err(BadId::BadCharacter);
            }
        }
        let (first, _) = text.split_once('.').ok_or(BadId::TooFewParts)?;
        // Windows looks at the part before the first dot, so a folder named "con.example.lamp" can't be made.
        if is_reserved_on_windows(first) {
            return Err(BadId::Reserved);
        }
        Ok(Self(text.to_owned()))
    }
}

/// True for `CON`, `NUL`, `COM1` and the other names Windows keeps for itself.
pub fn is_reserved_on_windows(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let numbered =
        |prefix: &str| name.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()));
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

impl TryFrom<String> for PluginId {
    type Error = BadId;
    fn try_from(text: String) -> Result<Self, BadId> {
        text.parse()
    }
}

impl From<PluginId> for String {
    fn from(id: PluginId) -> Self {
        id.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `com.controlspawn.yeelight:0x1a2b3c`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceId {
    plugin: PluginId,
    local: String,
}

impl DeviceId {
    pub fn plugin(&self) -> &PluginId {
        &self.plugin
    }
    /// The name the plugin itself uses.
    pub fn local(&self) -> &str {
        &self.local
    }
}

impl FromStr for DeviceId {
    type Err = BadId;
    fn from_str(text: &str) -> Result<Self, BadId> {
        // A plugin id has no colon, so the first one ends it. The rest may hold more, as MAC addresses do.
        let (plugin, local) = text.split_once(':').ok_or(BadId::BadCharacter)?;
        plugin.parse::<PluginId>()?.device(local)
    }
}

impl TryFrom<String> for DeviceId {
    type Error = BadId;
    fn try_from(text: String) -> Result<Self, BadId> {
        text.parse()
    }
}

impl From<DeviceId> for String {
    fn from(id: DeviceId) -> Self {
        id.to_string()
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.plugin, self.local)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_ids_we_plan_to_ship() {
        for id in ["com.controlspawn.yeelight", "com.controlspawn.mihome", "io.github.some-one.wled"] {
            assert_eq!(id.parse::<PluginId>().unwrap().as_str(), id);
        }
    }

    #[test]
    fn refuses_ids_that_would_break_a_folder_or_a_container() {
        let long = format!("com.{}", "a".repeat(61));
        for (id, why) in [
            ("", BadId::Empty),
            ("yeelight", BadId::TooFewParts),
            ("com..lamp", BadId::BadCharacter),
            ("com.Example.lamp", BadId::BadCharacter),
            ("com.example.lamp:1", BadId::BadCharacter),
            ("com/../lamp", BadId::BadCharacter),
            ("com.-lamp", BadId::BadCharacter),
            ("con.example.lamp", BadId::Reserved),
            ("com1.example.lamp", BadId::Reserved),
            (&long, BadId::TooLong),
        ] {
            assert_eq!(id.parse::<PluginId>(), Err(why), "{id}");
        }
        assert!("com.example.lamp".parse::<PluginId>().is_ok(), "com without a number is a normal name");
    }

    #[test]
    fn a_device_id_survives_a_round_trip_even_with_colons_inside() {
        let plugin: PluginId = "com.example.lamp".parse().unwrap();
        let device = plugin.device("aa:bb:cc").unwrap();
        assert_eq!(device.to_string(), "com.example.lamp:aa:bb:cc");
        let back: DeviceId = serde_json::from_str(&serde_json::to_string(&device).unwrap()).unwrap();
        assert_eq!((back.plugin(), back.local()), (&plugin, "aa:bb:cc"));
        assert_eq!(plugin.device("two words"), Err(BadId::BadCharacter));
        assert_eq!(plugin.device(&"x".repeat(129)), Err(BadId::TooLong));
    }
}
