//! The pipe between the window and the core. JSON-RPC lines, like the plugin pipes.
//!
//! The window says hello, and then gets a [`Snapshot`] at once and after every change. It is the whole picture each
//! time, so a window that missed one has lost nothing.

use cs_model::control::Source;
use cs_model::{
    Appliance, Battery, CapabilityKind, DeviceId, LightSet, LightState, Network, PluginId, Pointer, Rgb, Switch, Zones,
};
use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::rpc::{Message, RpcError, code};

pub const PIPE_NAME: &str = "controlspawn-core";
/// Rises when an older window could no longer talk to the core.
pub const PROTOCOL_VERSION: u32 = 1;
/// For a [`Snapshot`]. Every plugin may have 256 devices. What the window sends keeps the normal limit.
pub const LONGEST_SNAPSHOT: usize = 1024 * 1024;
/// The notification that carries a [`Snapshot`].
pub const SNAPSHOT: &str = "snapshot";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub devices: Vec<Device>,
    pub plugins: Vec<Plugin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lights: Option<Lights>,
}

/// The lights of the PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lights {
    /// The core sets their colours. When it doesn't, somebody else may.
    pub on: bool,
    /// What every part shows that has no look of its own.
    pub look: LightsLook,
    /// Also for parts that aren't there right now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub own: BTreeMap<LightPart, LightsLook>,
    /// The parts that have lights on this PC.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<LightPart>,
    /// These have lights too, but keep the colours they have, whatever is picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_alone: Vec<LightPart>,
    /// It is on, but nothing is sent, and this is why. For the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
    /// The connectors where the user can say how many lights hang on them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<Connector>,
}

/// A connector that has no lights yet, or one the user gave a number for. Its name and limit are in the device's zones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connector {
    pub device: DeviceId,
    /// Which of the device's zones, from 0.
    pub zone: u8,
    /// What the user typed in last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
}

/// Also how `lights.json` keeps it. Anything more is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    pub lights: u16,
    pub state: Tried,
}

/// How far the number has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tried {
    /// Not sent yet, because the core doesn't set the lights now or another connector comes first.
    Waiting,
    /// On its way.
    Trying,
    Taken,
    /// It isn't tried again until the user saves a number.
    Refused,
}

/// How many lights hang on a connector. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorLights {
    pub device: DeviceId,
    pub zone: u8,
    pub lights: u16,
}

/// A part of the PC that can have a look of its own. Which lights belong to it is the core's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightPart {
    CaseFans,
    Radiator,
    Pump,
    Memory,
    GraphicsCard,
    /// The board's own lights, not what hangs on its connectors.
    Board,
}

/// One part's look. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartLook {
    pub part: LightPart,
    /// `null` lets it follow the whole PC again. It has to be written: a look that is left out by mistake would
    /// otherwise throw the part's own away.
    #[serde(deserialize_with = "Option::deserialize")]
    pub look: Option<LightsLook>,
}

/// One look for every part. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EveryPart {
    pub look: LightsLook,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightsLook {
    /// By the name that `cs-lighting` gives it.
    pub effect: String,
    /// For the effects with one colour. The others bring their own.
    pub color: Rgb,
    /// 0 stands still, 1 is normal, 2 is twice as fast.
    pub speed: f64,
    /// 0 to 1.
    pub brightness: f64,
}

impl Default for LightsLook {
    fn default() -> Self {
        Self { effect: "Static".into(), color: Rgb { r: 255, g: 90, b: 31 }, speed: 1.0, brightness: 1.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub capabilities: Vec<CapabilityKind>,
    pub health: Health,
    /// Why it isn't online, for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What the lamp itself says it shows.
    #[serde(default)]
    pub light: LightState,
    /// What it should show. A lamp takes a second or more to say that it does, and a slider shouldn't jump back.
    #[serde(default)]
    pub wanted: LightState,
    /// Who's in control. None when nobody asked for anything yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<By>,
    /// A change by hand is on it, so "Give back" would do something.
    #[serde(default)]
    pub by_hand: bool,
    /// The last it said, also while it is away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<Pointer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appliance: Option<Appliance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<Switch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zones: Option<Zones>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Health {
    /// Found, but it hasn't said anything yet.
    Unknown,
    Online,
    Slow,
    Offline,
    NeedsSetup,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "who", content = "name")]
pub enum By {
    Default,
    Scene(String),
    Rule(String),
    Agent(String),
    Alert(String),
    App,
    Outside,
}

impl From<&Source> for By {
    fn from(source: &Source) -> Self {
        match source.clone() {
            Source::Default => By::Default,
            Source::Scene(name) => By::Scene(name),
            Source::Rule(name) => By::Rule(name),
            Source::Agent(name) => By::Agent(name),
            Source::Alert(name) => By::Alert(name),
            Source::App => By::App,
            Source::Outside => By::Outside,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    pub id: PluginId,
    pub name: String,
    pub state: PluginState,
    /// What went wrong last, for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What the user can type in for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<Field>,
}

/// One line of a plugin's form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// What was typed in. For a secret only whether there is one: it never leaves the core.
    pub filled: Filled,
    /// The plugin works without it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Filled {
    /// Empty when there is nothing yet.
    Text(String),
    Secret(bool),
}

impl Field {
    /// The plugin can't work before this is typed in.
    pub fn is_missing(&self) -> bool {
        !self.optional && self.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        matches!(&self.filled, Filled::Secret(false)) || matches!(&self.filled, Filled::Text(text) if text.is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginState {
    Starting,
    Running,
    /// It failed, and the core starts it again by itself.
    Restarting,
    /// Somebody turned it off.
    Off,
    /// It failed too often. Only a person starts it again.
    GaveUp,
}

/// Everything the window may ask. There is nothing about fans here: the core doesn't have them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum Ask {
    /// Always the first one.
    #[serde(rename = "hello")]
    Hello { protocol: u32 },
    #[serde(rename = "light.set")]
    SetLight { device: DeviceId, set: LightSet },
    /// All of it each time. Off leaves the lights as they are, for another program. Parts with a look of their own
    /// keep it.
    #[serde(rename = "lights.set")]
    SetLights { on: bool, look: LightsLook },
    /// Every part shows this, and none has a look of its own any more. It doesn't switch anything on or off.
    #[serde(rename = "lights.all")]
    SetEveryPart(EveryPart),
    #[serde(rename = "lights.part")]
    SetPart(PartLook),
    /// Kept by the core, which has OpenRGB told once.
    #[serde(rename = "lights.connector")]
    SetConnector(ConnectorLights),
    #[serde(rename = "device.giveBack")]
    GiveBack { device: DeviceId },
    /// Turn a plug off, once. Nothing turns one on. Unlike the others it is answered when the plugin has answered.
    #[serde(rename = "switch.off")]
    SwitchOff(Plug),
    #[serde(rename = "devices.find")]
    FindDevices {},
    /// On is also "Try again" for a plugin that failed too often.
    #[serde(rename = "plugin.turn")]
    TurnPlugin { plugin: PluginId, on: bool },
    #[serde(rename = "plugin.setUp")]
    SetUpPlugin { plugin: PluginId, answers: Answers },
}

/// Which plug, and nothing else. Anything more is refused, so no "on" can slip in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plug {
    pub device: DeviceId,
}

/// By the name of the field. A field that is missing stays as it is, and an empty one is forgotten.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answers(pub BTreeMap<String, String>);

// Written by hand, so a password can't end up in a log through `{:?}`.
impl fmt::Debug for Answers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Answers({:?}, hidden)", self.0.keys())
    }
}

impl Ask {
    pub fn into_request(self, id: u64) -> Message {
        // Plain names and numbers: turning them into JSON can't fail.
        let mut asked = serde_json::to_value(self).unwrap_or_default();
        let method = asked["method"].as_str().unwrap_or_default().to_owned();
        Message::Request { id, method, params: asked["params"].take() }
    }

    pub fn from_request(method: &str, params: Value) -> Result<Self, RpcError> {
        const METHODS: [&str; 11] = [
            "hello",
            "light.set",
            "lights.set",
            "lights.all",
            "lights.part",
            "lights.connector",
            "device.giveBack",
            "switch.off",
            "devices.find",
            "plugin.turn",
            "plugin.setUp",
        ];
        if !METHODS.contains(&method) {
            return Err(RpcError::new(code::METHOD_NOT_FOUND, "The core doesn't know that request."));
        }
        serde_json::from_value(json!({ "method": method, "params": params }))
            .map_err(|error| RpcError::new(code::INVALID_PARAMS, error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_read_back_as_they_were_written() {
        let lamp: DeviceId = "com.example.lamp:aa:bb".parse().unwrap();
        let set: LightSet = serde_json::from_value(json!({ "on": true, "color": "#FF4D1A" })).unwrap();
        for (ask, line) in [
            (Ask::Hello { protocol: 1 }, r#"{"jsonrpc":"2.0","id":3,"method":"hello","params":{"protocol":1}}"#),
            (
                Ask::SetLight { device: lamp.clone(), set },
                r##"{"jsonrpc":"2.0","id":3,"method":"light.set","params":{"device":"com.example.lamp:aa:bb","set":{"color":"#FF4D1A","on":true}}}"##,
            ),
            (
                Ask::SetLights { on: true, look: LightsLook::default() },
                r##"{"jsonrpc":"2.0","id":3,"method":"lights.set","params":{"look":{"brightness":1.0,"color":"#FF5A1F","effect":"Static","speed":1.0},"on":true}}"##,
            ),
            (
                Ask::SetEveryPart(EveryPart { look: LightsLook::default() }),
                r##"{"jsonrpc":"2.0","id":3,"method":"lights.all","params":{"look":{"brightness":1.0,"color":"#FF5A1F","effect":"Static","speed":1.0}}}"##,
            ),
            (
                Ask::SetPart(PartLook { part: LightPart::GraphicsCard, look: Some(LightsLook::default()) }),
                r##"{"jsonrpc":"2.0","id":3,"method":"lights.part","params":{"look":{"brightness":1.0,"color":"#FF5A1F","effect":"Static","speed":1.0},"part":"graphicsCard"}}"##,
            ),
            (
                Ask::SetPart(PartLook { part: LightPart::CaseFans, look: None }),
                r#"{"jsonrpc":"2.0","id":3,"method":"lights.part","params":{"look":null,"part":"caseFans"}}"#,
            ),
            (
                Ask::SetConnector(ConnectorLights { device: lamp.clone(), zone: 2, lights: 36 }),
                r#"{"jsonrpc":"2.0","id":3,"method":"lights.connector","params":{"device":"com.example.lamp:aa:bb","lights":36,"zone":2}}"#,
            ),
            (
                Ask::GiveBack { device: lamp.clone() },
                r#"{"jsonrpc":"2.0","id":3,"method":"device.giveBack","params":{"device":"com.example.lamp:aa:bb"}}"#,
            ),
            (
                Ask::SwitchOff(Plug { device: lamp.clone() }),
                r#"{"jsonrpc":"2.0","id":3,"method":"switch.off","params":{"device":"com.example.lamp:aa:bb"}}"#,
            ),
            (Ask::FindDevices {}, r#"{"jsonrpc":"2.0","id":3,"method":"devices.find","params":{}}"#),
            (
                Ask::TurnPlugin { plugin: lamp.plugin().clone(), on: false },
                r#"{"jsonrpc":"2.0","id":3,"method":"plugin.turn","params":{"on":false,"plugin":"com.example.lamp"}}"#,
            ),
            (
                Ask::SetUpPlugin {
                    plugin: lamp.plugin().clone(),
                    answers: Answers([("key".to_owned(), "geheim".to_owned())].into()),
                },
                r#"{"jsonrpc":"2.0","id":3,"method":"plugin.setUp","params":{"answers":{"key":"geheim"},"plugin":"com.example.lamp"}}"#,
            ),
        ] {
            assert!(!format!("{ask:?}").contains("geheim"));
            assert_eq!(serde_json::to_string(&ask.clone().into_request(3)).unwrap(), line);
            let Ok(Message::Request { method, params, .. }) = Message::parse(line) else { panic!("{line}") };
            assert_eq!(Ask::from_request(&method, params), Ok(ask));
        }
    }

    #[test]
    fn a_wrong_request_says_what_is_wrong() {
        let code_of = |method, params| Ask::from_request(method, params).unwrap_err().code;
        assert_eq!(code_of("fans.setMode", json!({})), code::METHOD_NOT_FOUND);
        assert_eq!(code_of("light.set", json!({ "device": "com.example.lamp:1" })), code::INVALID_PARAMS);
        let too_bright = json!({ "device": "com.example.lamp:1", "set": { "brightness": 101 } });
        assert!(Ask::from_request("light.set", too_bright).unwrap_err().message.contains("1 to 100"));
        let on = json!({ "device": "com.example.plug:1", "on": true });
        assert_eq!(code_of("switch.off", on), code::INVALID_PARAMS);
        assert_eq!(code_of("switch.off", json!({ "on": true })), code::INVALID_PARAMS);
        assert_eq!(code_of("switch.on", json!({ "device": "com.example.plug:1" })), code::METHOD_NOT_FOUND);
    }

    #[test]
    fn a_wrong_look_for_a_part_is_refused() {
        let look = json!({ "effect": "Static", "color": "#FF5A1F", "speed": 1.0, "brightness": 1.0 });
        let bad_colour = json!({ "effect": "Static", "color": "red", "speed": 1.0, "brightness": 1.0 });
        for (method, params) in [
            ("lights.part", json!({ "part": "fans", "look": look })),
            ("lights.part", json!({ "look": look })),
            ("lights.part", json!({ "part": "pump" })),
            ("lights.part", json!({ "part": "pump", "lok": look })),
            ("lights.part", json!({ "part": "pump", "look": look, "on": true })),
            ("lights.part", json!({ "part": "pump", "look": bad_colour })),
            ("lights.part", json!({ "part": "pump", "look": { "effect": "Static" } })),
            ("lights.all", json!({})),
            ("lights.all", json!({ "look": null })),
            ("lights.all", json!({ "look": bad_colour })),
            ("lights.all", json!({ "look": look, "on": true })),
        ] {
            let refused = Ask::from_request(method, params.clone()).map_err(|error| error.code);
            assert_eq!(refused, Err(code::INVALID_PARAMS), "{method} {params}");
        }
        assert_eq!(Ask::from_request("lights.parts", json!({})).unwrap_err().code, code::METHOD_NOT_FOUND);
    }

    #[test]
    fn a_wrong_number_for_a_connector_is_refused() {
        let device = "com.example.lights:1";
        for params in [
            json!({ "device": device, "zone": 1 }),
            json!({ "device": device, "lights": 30 }),
            json!({ "zone": 1, "lights": 30 }),
            json!({ "device": "no colon", "zone": 1, "lights": 30 }),
            json!({ "device": device, "zone": -1, "lights": 30 }),
            json!({ "device": device, "zone": 256, "lights": 30 }),
            json!({ "device": device, "zone": 1, "lights": -1 }),
            json!({ "device": device, "zone": 1, "lights": 65536 }),
            json!({ "device": device, "zone": 1, "lights": 1.5 }),
            json!({ "device": device, "zone": 1, "lights": "30" }),
            json!({ "device": device, "zone": 1, "lights": 30, "again": true }),
        ] {
            let refused = Ask::from_request("lights.connector", params.clone()).map_err(|error| error.code);
            assert_eq!(refused, Err(code::INVALID_PARAMS), "{params}");
        }
    }

    #[test]
    fn a_wrong_connector_in_a_snapshot_is_refused() {
        let line = r#"{"device":"com.example.lights:1","zone":1,"asked":{"lights":30,"state":"refused"}}"#;
        let connector: Connector = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&connector).unwrap(), line);
        for (right, wrong) in [("refused", "again"), ("30", "-1"), (r#""state""#, r#""more":1,"state""#)] {
            assert!(serde_json::from_str::<Connector>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_snapshot_reads_back() {
        let line = r##"{"devices":[{"id":"com.example.lamp:1","name":"Desk lamp","capabilities":["light@1"],"health":"online","light":{"on":true,"color":"#112233"},"wanted":{"on":true},"by":{"who":"scene","name":"Night"},"byHand":false}],"plugins":[{"id":"com.example.lamp","name":"Lamps","state":"gaveUp","why":"It failed.","setup":[{"name":"address","label":"Address","filled":{"text":"192.0.2.1"}},{"name":"key","label":"Key","hint":"On its box","filled":{"secret":false}}]}],"lights":{"on":true,"look":{"effect":"Fire","color":"#FF5A1F","speed":1.0,"brightness":0.5},"own":{"pump":{"effect":"Static","color":"#112233","speed":1.0,"brightness":1.0}},"parts":["radiator","pump"],"waits":"Not yet."}}"##;
        let snapshot: Snapshot = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&snapshot).unwrap(), line);
        assert_eq!(snapshot.devices[0].by, Some(By::Scene("Night".into())));
        for (right, wrong) in [(r#""own":{"pump""#, r#""own":{"fan""#), (r#"["radiator","#, r#"["fan","#)] {
            assert!(serde_json::from_str::<Snapshot>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
    }
}
