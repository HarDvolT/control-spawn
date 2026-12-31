//! The methods and their parameters.

use std::fmt;

use cs_ipc::rpc::{self, RpcError};
use cs_model::{CapabilityKind, PluginId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::manifest::Hex4;

macro_rules! methods {
    ($(#[$doc:meta])* $list:ident { $($name:ident = $text:literal $kind:ident),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $list { $($name),+ }
        impl $list {
            pub const ALL: &[$list] = &[$($list::$name),+];
            pub fn as_str(self) -> &'static str {
                match self { $($list::$name => $text),+ }
            }
            /// True when the sender waits for a reply.
            pub fn is_request(self) -> bool {
                match self { $($list::$name => methods!(@$kind)),+ }
            }
            pub fn find(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|m| m.as_str() == text)
            }
        }
        impl fmt::Display for $list {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
        }
    };
    (@request) => { true };
    (@notification) => { false };
}

methods! {
    /// Host to plugin.
    ToPlugin {
        Initialize = "initialize" request,
        Shutdown = "shutdown" request,
        Ping = "ping" request,
        Discover = "discover" request,
        DeviceCommand = "device.command" request,
        Colors = "zones.colors" request,
        SwitchOff = "switch.off" request,
        SettingsChanged = "settings.changed" notification,
    }
}

methods! {
    /// Plugin to host.
    ToHost {
        DeviceAdd = "device.add" request,
        DeviceRemove = "device.remove" notification,
        DeviceHealth = "device.health" notification,
        StateUpdate = "state.update" notification,
        EventEmit = "event.emit" notification,
        SecretGet = "secret.get" request,
        SecretSet = "secret.set" request,
        Log = "log" notification,
        Notify = "notify" request,
        HidList = "hid.list" request,
        HidRequest = "hid.request" request,
        ServiceRequest = "service.request" request,
    }
}

/// Reads a method's parameters. The message goes back to the plugin, so it may name the wrong field.
pub fn params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::new(rpc::code::INVALID_PARAMS, e.to_string()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Initialize {
    pub protocol: u32,
    pub plugin_id: PluginId,
    pub data_dir: String,
    #[serde(default)]
    pub settings: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Initialized {
    pub sdk: String,
    pub capabilities: Vec<CapabilityKind>,
}

/// `id` is the plugin's own name for the device. The host puts the plugin's id in front.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAdd {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub capabilities: Vec<CapabilityKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRemove {
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCommand {
    pub device: String,
    pub capability: CapabilityKind,
    pub action: String,
    #[serde(default)]
    pub args: Map<String, Value>,
}

/// What every light of a `zones@1` device shows from now on. Answered when it is on its way to the device. The next one
/// comes after the answer, so a slow plugin gets fewer of them and never old ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Colors {
    pub device: String,
    /// Red, green and blue of each light, zone after zone.
    pub colors: HexBytes,
}

/// Turn a `switch@1` plug off. Its own method, and nothing else in it: no field could ever say "on".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchOff {
    pub device: String,
}

/// For a light only the fields that changed. For the others all that is known.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateUpdate {
    pub device: String,
    pub capability: CapabilityKind,
    pub state: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HealthState {
    Online,
    Slow,
    Offline,
    NeedsSetup,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHealth {
    pub device: String,
    pub state: HealthState,
    /// In plain words, for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// "Cooking finished". Rules can wait for it by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEmit {
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretGet {
    pub name: String,
}

/// Null when the user hasn't typed it in yet.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub value: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretSet {
    pub name: String,
    pub value: String,
}

// Written by hand, so a secret can't end up in a log through `{:?}`.
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.value.is_some() { "Secret(hidden)" } else { "Secret(none)" })
    }
}
impl fmt::Debug for SecretSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretSet({}, hidden)", self.name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Log {
    pub level: LogLevel,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notify {
    pub title: String,
    pub text: String,
}

/// What `hid.list` gets back: the USB devices of the manifest's `permissions.hid` that are plugged in now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HidDevices {
    pub devices: Vec<HidDevice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HidDevice {
    /// Good until it is unplugged. It says nothing about the device, so don't keep it.
    pub id: String,
    pub vendor: Hex4,
    pub product: Hex4,
}

/// One message and its one answer. The core checks both, and passes on nothing that nobody asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HidRequest {
    pub device: String,
    pub message: HexBytes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HidAnswer {
    pub message: HexBytes,
}

/// Whole messages for the program of the manifest's `local.service`, and what it says back. The core checks each message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRequest {
    /// Hang up first, and call again.
    #[serde(default)]
    pub fresh: bool,
    /// Empty to only listen.
    pub message: HexBytes,
    /// How long to wait for something to arrive, 2 seconds at most.
    #[serde(default)]
    pub wait_ms: u16,
}

/// What has arrived. It can be empty, or end in the middle of a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceAnswer {
    pub received: HexBytes,
}

/// Bytes as text, such as `11ff0011`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexBytes(pub Vec<u8>);

impl HexBytes {
    /// As text they still fit well into one line of the pipe.
    pub const MOST: usize = 16 * 1024;
}

impl TryFrom<String> for HexBytes {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, &'static str> {
        if text.len() > 2 * Self::MOST {
            return Err("that is more than 16384 bytes");
        }
        if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("bytes are written as pairs of hex digits");
        }
        let digit = |b: u8| (b as char).to_digit(16).unwrap_or_default() as u8;
        Ok(Self(text.as_bytes().as_chunks().0.iter().map(|[high, low]| digit(*high) << 4 | digit(*low)).collect()))
    }
}

impl From<HexBytes> for String {
    fn from(bytes: HexBytes) -> Self {
        bytes.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// What `device.add` gets back: the full name, with the plugin's id in front.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    pub device: String,
}

/// What `settings.changed` carries: all settings, not only the new ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChanged {
    pub settings: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs_ipc::rpc::Message;

    fn names() -> impl Iterator<Item = &'static str> {
        ToPlugin::ALL.iter().map(|m| m.as_str()).chain(ToHost::ALL.iter().map(|m| m.as_str()))
    }

    // Git on Windows may check the file out with Windows line ends.
    fn design() -> String {
        include_str!("../../../docs/DESIGN-plugins.md").replace('\r', "")
    }

    /// Fan rule 1: "A test asserts that the method list contains no fan or safety call."
    #[test]
    fn no_method_touches_fans_scenes_or_safety() {
        for name in names() {
            for word in ["fan", "curve", "duty", "pump", "scene", "sensor", "safety", "limit", "rule", "usb"] {
                assert!(!name.to_lowercase().contains(word), "{name} is about {word}");
            }
        }
        assert_eq!(ToHost::find("fan.set"), None);
    }

    #[test]
    fn the_method_list_is_the_one_in_the_design() {
        let design = design();
        let (_, protocol) = design.split_once("### 5.1 Host to plugin").unwrap();
        let (protocol, _) = protocol.split_once("### 5.3").unwrap();
        let mut documented = Vec::new();
        for row in protocol.lines().filter_map(|l| l.strip_prefix("| `")) {
            let (name, rest) = row.split_once("` | ").unwrap();
            documented.push((name, rest.starts_with("request")));
        }
        let ours: Vec<_> = ToPlugin::ALL
            .iter()
            .map(|m| (m.as_str(), m.is_request()))
            .chain(ToHost::ALL.iter().map(|m| (m.as_str(), m.is_request())))
            .collect();
        assert_eq!(documented, ours);
    }

    #[test]
    fn reads_every_example_in_the_design() {
        let design = design();
        let (_, example) = design.split_once("### 5.3 Example").unwrap();
        let (_, example) = example.split_once("```json\n").unwrap();
        let (example, _) = example.split_once("```").unwrap();
        let mut seen = 0;
        for line in example.lines() {
            let value = match Message::parse(line).unwrap() {
                Message::Request { method, params: p, .. } | Message::Notification { method, params: p } => match method.as_str()
                {
                    "initialize" => serde_json::to_value(params::<Initialize>(p.clone()).unwrap()).map(|v| (v, p)),
                    "device.add" => serde_json::to_value(params::<DeviceAdd>(p.clone()).unwrap()).map(|v| (v, p)),
                    "device.command" => serde_json::to_value(params::<DeviceCommand>(p.clone()).unwrap()).map(|v| (v, p)),
                    "state.update" => serde_json::to_value(params::<StateUpdate>(p.clone()).unwrap()).map(|v| (v, p)),
                    other => panic!("no type for {other}"),
                },
                Message::Reply { .. } => continue,
            };
            let (ours, theirs) = value.unwrap();
            assert_eq!(ours, theirs, "nothing may get lost on the way");
            seen += 1;
        }
        assert_eq!(seen, 4);
    }

    #[test]
    fn a_secret_never_shows_in_a_log_line() {
        let text =
            format!("{:?} {:?}", Secret { value: Some("abc".into()) }, SecretSet { name: "token".into(), value: "abc".into() });
        assert!(!text.contains("abc"), "{text}");
    }

    #[test]
    fn bytes_read_back_as_they_were_written() {
        let answer: HidAnswer = serde_json::from_str(r#"{"message":"11fF0a00"}"#).unwrap();
        assert_eq!(answer.message.0, [0x11, 0xFF, 0x0A, 0]);
        assert_eq!(serde_json::to_string(&answer).unwrap(), r#"{"message":"11ff0a00"}"#);
        for bad in ["1", "0x", "+1", "é"] {
            assert!(HexBytes::try_from(bad.to_owned()).is_err(), "{bad}");
        }
        assert!(HexBytes::try_from("00".repeat(HexBytes::MOST + 1)).is_err());
    }

    #[test]
    fn unknown_capabilities_are_refused_by_name() {
        let add = serde_json::json!({ "id": "1", "name": "Hub", "capabilities": ["fan.channel"] });
        let error = params::<DeviceAdd>(add).unwrap_err();
        assert_eq!(error.code, rpc::code::INVALID_PARAMS);
        assert!(error.message.contains("fan.channel"), "{error}");
    }
}
