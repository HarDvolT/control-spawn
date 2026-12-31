//! The pipe between the window and the core. JSON-RPC lines, like the plugin pipes.
//!
//! The window says hello, and then gets a [`Snapshot`] at once and after every change. It is the whole picture each
//! time, so a window that missed one has lost nothing.

use cs_model::control::Source;
use cs_model::{
    Appliance, Battery, CapabilityKind, DeviceId, LightSet, LightState, Network, PluginId, Pointer, Rgb, Switch, Zones,
};
use cs_rules::{Rule, RuleId, Why};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::rpc::{Message, RpcError, code};

pub const PIPE_NAME: &str = "controlspawn-core";
/// Rises when an older window could no longer talk to the core.
pub const PROTOCOL_VERSION: u32 = 1;
/// For a [`Snapshot`]. Every plugin may have 256 devices, and the scenes come on top. What the window sends keeps the
/// normal limit.
pub const LONGEST_SNAPSHOT: usize = 2 * 1024 * 1024;
/// The notification that carries a [`Snapshot`].
pub const SNAPSHOT: &str = "snapshot";

pub const MOST_SCENES: usize = 32;
/// How many lamps one scene can say something of their own about.
pub const MOST_SCENE_LAMPS: usize = 32;
/// In characters, as today.
pub const LONGEST_SCENE_NAME: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub devices: Vec<Device>,
    pub plugins: Vec<Plugin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lights: Option<Lights>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<Scene>,
    /// The user's rules, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<SeenRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<CanUndo>,
    /// What the user should know once, in whole sentences. Each stays until [`Ask::CloseNote`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The PC's own line. Nothing from a core that can't measure it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub internet: Option<Internet>,
}

/// The live ping and the speed test.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Internet {
    pub ping: LivePing,
    pub speed: Speed,
    /// Windows said so when it was last asked: then a speed test needs a second yes.
    #[serde(default)]
    pub metered: bool,
}

/// Where the pings go. Only these two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PingTarget {
    /// 1.1.1.1
    #[default]
    Cloudflare,
    /// 8.8.8.8
    Google,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LivePing {
    pub target: PingTarget,
    /// The user switched it on, so it also runs while no window shows it.
    pub keeps: bool,
    pub running: bool,
    /// Of the last minute. None before the first ping, and while it doesn't run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pings: Option<Pings>,
}

/// What the pings add up to, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pings {
    /// The newest one. None: it got no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub average_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jitter_ms: Option<f64>,
    pub sent: u32,
    pub lost: u32,
    pub spikes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeedPhase {
    Ping,
    Download,
    Upload,
}

/// The speed test: the one that runs, or how the last one ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Speed {
    /// None since the core started.
    #[default]
    Never,
    Running {
        phase: SpeedPhase,
        /// Milliseconds for the ping, Mbit/s for the rest.
        value: f64,
        /// Of this phase, 0 to 1.
        fraction: f64,
    },
    Done {
        ping_ms: f64,
        jitter_ms: f64,
        down_mbps: f64,
        up_mbps: f64,
        used_bytes: u64,
        /// The time of day it ended, such as "14:05".
        at: String,
    },
    /// There is no result, also when the user stopped it.
    Failed { words: String, used_bytes: u64 },
}

/// The user's last change of a lamp or of the PC's lights, or the scene they picked, as long as it can be taken back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanUndo {
    /// For [`Ask::Undo`]. Each change has another one.
    pub number: u32,
    pub changed: Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase")]
pub enum Changed {
    Lamp {
        device: DeviceId,
        change: LampChange,
    },
    Lights {
        /// None for the whole PC.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<LightPart>,
        change: LookChange,
        /// The parts had looks of their own, and the change of the whole PC threw them away.
        #[serde(rename = "partsLostTheirs", default)]
        parts_lost_theirs: bool,
    },
    /// The scene that was started, as the list writes it.
    Scene {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LampChange {
    On,
    Off,
    Brightness,
    /// A colour or a white.
    Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LookChange {
    /// The part follows the whole PC again.
    Follows,
    Effect,
    Color,
    Brightness,
    Speed,
    /// More than one of them.
    Look,
}

/// One rule, and what became of it. Whether it is on is in the rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenRule {
    pub rule: Rule,
    /// When it last started, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran: Option<u64>,
    pub state: RuleNow,
}

/// What a rule does now, or why it doesn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum RuleNow {
    /// Nothing to say: it waits for its trigger.
    Idle,
    Running,
    /// It runs, but another rule's scene shows.
    Waits,
    /// Why it stopped the last time.
    Ended {
        why: Why,
    },
    /// Its reading isn't there, so it can't start.
    NoReading,
    NoScene,
    /// Its device isn't there, or is no lamp. A rule never switches a plug or an appliance.
    NoDevice,
}

/// A rule to add, or to put in the place of the one with its id. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSave {
    pub rule: Rule,
    /// The rule as the window knows it, or nothing for a new one. If the core has another one by now, it keeps that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Rule>,
}

/// Which rule. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleName {
    pub id: RuleId,
}

/// What the lights of the PC and the lamps show at one press. It has no place for a fan mode, an appliance or a plug,
/// and anything more is refused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Also how it is asked for. Capitals don't matter, as in the rules.
    pub name: String,
    #[serde(default, skip_serializing_if = "SceneLights::is_empty")]
    pub lights: SceneLights,
    #[serde(default, skip_serializing_if = "SceneLamps::is_empty")]
    pub lamps: SceneLamps,
}

/// The lights of the PC. Empty leaves them as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneLights {
    /// For every part that has none in `parts`. Without it, the parts that aren't named keep what they show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<LightsLook>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<LightPart, LightsLook>,
}

impl SceneLights {
    pub fn is_empty(&self) -> bool {
        self.all.is_none() && self.parts.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneLamps {
    /// For every lamp that has none in `own`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<LightSet>,
    /// An empty one leaves that lamp as it is.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub own: BTreeMap<DeviceId, LightSet>,
}

impl SceneLamps {
    pub fn is_empty(&self) -> bool {
        self.all.is_none() && self.own.is_empty()
    }
}

/// Which looks of the PC's lights a scene set. Every other one a person chose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FromScene {
    /// The scene that set the look of the whole PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<LightPart, String>,
}

impl FromScene {
    pub fn is_empty(&self) -> bool {
        self.all.is_none() && self.parts.is_empty()
    }

    /// Every name in it.
    pub fn names(&self) -> BTreeSet<&str> {
        self.all.iter().chain(self.parts.values()).map(String::as_str).collect()
    }

    /// Changes the name everywhere. With None those looks count as a person's from now on.
    pub fn rename(&mut self, from: &str, to: Option<&str>) {
        if self.all.as_deref() == Some(from) {
            self.all = to.map(str::to_owned);
        }
        self.parts.retain(|_, name| {
            if name == from {
                let Some(to) = to else { return false };
                to.clone_into(name);
            }
            true
        });
    }
}

/// The answer to `scene.start`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Started {
    /// What the scene names, or would have changed, and was left alone.
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase", deny_unknown_fields)]
pub enum Skipped {
    Lamp {
        device: DeviceId,
        /// None for one the core doesn't know now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        why: String,
    },
    Part {
        part: LightPart,
        why: String,
    },
    /// All the lights of the PC.
    Lights {
        why: String,
    },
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
    #[serde(rename = "fromScene", default, skip_serializing_if = "FromScene::is_empty")]
    pub from_scene: FromScene,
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

/// Anything more is refused, so nothing can ride along in a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    /// Takes back what [`Snapshot::undo`] offers. Refused when anything else changed it since.
    #[serde(rename = "undo")]
    Undo(UndoStep),
    #[serde(rename = "note.close")]
    CloseNote(ClosedNote),
    /// Answered with [`Started`].
    #[serde(rename = "scene.start")]
    StartScene(SceneName),
    /// Also how a scene gets a new name.
    #[serde(rename = "scene.save")]
    SaveScene(SceneSave),
    #[serde(rename = "scene.delete")]
    DeleteScene(SceneName),
    /// Puts it before all others. The window shows the first ones on Overview.
    #[serde(rename = "scene.first")]
    PutSceneFirst(SceneName),
    /// Also how a rule is switched on or off.
    #[serde(rename = "rule.save")]
    SaveRule(RuleSave),
    #[serde(rename = "rule.delete")]
    DeleteRule(RuleName),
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
    /// Whether this window shows the ping now. It counts for this connection only, and ends with it.
    #[serde(rename = "internet.show")]
    ShowInternet { shows: bool },
    /// Ping also while no window shows it.
    #[serde(rename = "ping.keep")]
    KeepPinging { on: bool },
    #[serde(rename = "ping.target")]
    SetPingTarget { target: PingTarget },
    /// Only when the user pressed for it. `metered` says that they also agreed to use a metered connection.
    #[serde(rename = "speed.start")]
    StartSpeedTest { metered: bool },
    #[serde(rename = "speed.stop")]
    StopSpeedTest {},
}

/// Which change. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoStep {
    pub number: u32,
}

/// Which plug, and nothing else. Anything more is refused, so no "on" can slip in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plug {
    pub device: DeviceId,
}

/// Which scene. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneName {
    pub name: String,
}

/// One of [`Snapshot::notes`], word for word. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedNote {
    pub text: String,
}

/// A scene to add, or to put in the place of `was`. Anything more is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSave {
    pub scene: Scene,
    /// The scene as the window knows it, or nothing for a new one. If the core has another one by now, it keeps that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Scene>,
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
        const METHODS: [&str; 24] = [
            "hello",
            "rule.save",
            "rule.delete",
            "scene.start",
            "scene.save",
            "scene.delete",
            "scene.first",
            "note.close",
            "light.set",
            "lights.set",
            "lights.all",
            "lights.part",
            "lights.connector",
            "device.giveBack",
            "undo",
            "switch.off",
            "devices.find",
            "plugin.turn",
            "plugin.setUp",
            "internet.show",
            "ping.keep",
            "ping.target",
            "speed.start",
            "speed.stop",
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
            (Ask::Undo(UndoStep { number: 7 }), r#"{"jsonrpc":"2.0","id":3,"method":"undo","params":{"number":7}}"#),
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
            (Ask::ShowInternet { shows: true }, r#"{"jsonrpc":"2.0","id":3,"method":"internet.show","params":{"shows":true}}"#),
            (Ask::KeepPinging { on: false }, r#"{"jsonrpc":"2.0","id":3,"method":"ping.keep","params":{"on":false}}"#),
            (
                Ask::SetPingTarget { target: PingTarget::Google },
                r#"{"jsonrpc":"2.0","id":3,"method":"ping.target","params":{"target":"google"}}"#,
            ),
            (
                Ask::StartSpeedTest { metered: false },
                r#"{"jsonrpc":"2.0","id":3,"method":"speed.start","params":{"metered":false}}"#,
            ),
            (Ask::StopSpeedTest {}, r#"{"jsonrpc":"2.0","id":3,"method":"speed.stop","params":{}}"#),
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

    fn scene() -> Value {
        json!({
            "name": "Night",
            "lights": {
                "all": { "effect": "Static", "color": "#112233", "speed": 1.0, "brightness": 0.5 },
                "parts": { "pump": { "effect": "Off", "color": "#112233", "speed": 1.0, "brightness": 1.0 } },
            },
            "lamps": { "all": { "on": false }, "own": { "com.example.lamp:1": { "on": true, "kelvin": 3000 } } },
        })
    }

    #[test]
    fn scene_requests_read_back_as_they_were_written() {
        for (method, params) in [
            ("scene.start", json!({ "name": "Night" })),
            ("scene.save", json!({ "scene": scene() })),
            ("scene.save", json!({ "scene": { "name": "Nothing" } })),
            ("scene.save", json!({ "scene": { "name": "Sleep" }, "was": scene() })),
            ("scene.delete", json!({ "name": "Night" })),
            ("scene.first", json!({ "name": "Night" })),
            ("note.close", json!({ "text": "Your scenes couldn't be read." })),
        ] {
            let ask = Ask::from_request(method, params.clone()).unwrap();
            assert_eq!(ask.into_request(1), Message::Request { id: 1, method: method.into(), params });
        }
    }

    #[test]
    fn a_wrong_scene_request_is_refused() {
        let refused = |method: &str, params: Value| {
            let code = Ask::from_request(method, params.clone()).map_err(|error| error.code);
            assert_eq!(code, Err(code::INVALID_PARAMS), "{method} {params}");
        };
        for method in ["scene.start", "scene.delete", "scene.first"] {
            refused(method, json!({}));
            refused(method, json!({ "name": 1 }));
            refused(method, json!({ "name": "Night", "fans": "Silent" }));
        }
        refused("scene.save", json!({}));
        refused("scene.save", json!({ "scene": scene(), "fans": "Silent" }));
        refused("scene.save", json!({ "scene": scene(), "was": "Night" }));
        refused("scene.save", json!({ "scene": { "lights": {} } }));

        // There is no place for a fan mode, an appliance or a plug, at any depth.
        let whole = scene();
        for at in ["", "/lights", "/lights/all", "/lights/parts/pump", "/lamps", "/lamps/all", "/lamps/own/com.example.lamp:1"] {
            for name in ["fans", "fanMode", "appliance", "heat", "plug", "switch"] {
                let mut scene = whole.clone();
                scene.pointer_mut(at).unwrap()[name] = json!("Silent");
                refused("scene.save", json!({ "scene": scene }));
            }
        }
        for (at, wrong) in [
            ("/lights/parts", json!({ "fans": whole["lights"]["all"] })),
            ("/lights/all/color", json!("red")),
            ("/lamps/own", json!({ "no colon": {} })),
            ("/lamps/all", json!({ "brightness": 0 })),
            ("/lamps/all", json!({ "color": "#112233", "kelvin": 3000 })),
        ] {
            let mut scene = whole.clone();
            *scene.pointer_mut(at).unwrap() = wrong;
            refused("scene.save", json!({ "scene": scene }));
        }
        assert_eq!(Ask::from_request("scene.fans", json!({})).unwrap_err().code, code::METHOD_NOT_FOUND);
    }

    #[test]
    fn a_wrong_answer_to_a_start_is_refused() {
        let line = r#"{"skipped":[{"what":"lamp","device":"com.example.lamp:1","name":"Desk","why":"Away."},{"what":"part","part":"pump","why":"Away."},{"what":"lights","why":"Off."}]}"#;
        let started: Started = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&started).unwrap(), line);
        for (right, wrong) in [
            (r#""lights","#, r#""fan","#),
            (r#""pump""#, r#""fan""#),
            (r#""why":"Off.""#, r#""why":"Off.","fans":1"#),
            (r#"{"skipped""#, r#"{"fans":1,"skipped""#),
            (r#""device":"com.example.lamp:1","#, ""),
        ] {
            assert!(serde_json::from_str::<Started>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_wrong_scene_in_a_snapshot_is_refused() {
        let line = r##"{"devices":[],"plugins":[],"lights":{"on":true,"look":{"effect":"Static","color":"#112233","speed":1.0,"brightness":1.0},"fromScene":{"all":"Night","parts":{"pump":"Work"}}},"scenes":[{"name":"Night","lamps":{"all":{"on":false}}}]}"##;
        let snapshot: Snapshot = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&snapshot).unwrap(), line);
        for (right, wrong) in [
            (r#""name":"Night","#, r#""name":"Night","fans":"Silent","#),
            (r#""on":false"#, r#""on":false,"heat":true"#),
            (r#"{"pump":"Work"}"#, r#"{"fan":"Work"}"#),
            (r#""all":"Night","#, r#""all":1,"#),
            (r#""all":"Night","#, r#""more":1,"#),
        ] {
            assert!(serde_json::from_str::<Snapshot>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
    }

    fn rule() -> Value {
        json!({ "id": "r1", "enabled": true, "when": "pcLocked", "do": { "scene": "Night" }, "then": "goBackWhenItEnds" })
    }

    #[test]
    fn rule_requests_read_back_as_they_were_written() {
        for (method, params) in [
            ("rule.save", json!({ "rule": rule() })),
            ("rule.save", json!({ "rule": rule(), "was": rule() })),
            ("rule.delete", json!({ "id": "r1" })),
        ] {
            let ask = Ask::from_request(method, params.clone()).unwrap();
            assert_eq!(ask.into_request(1), Message::Request { id: 1, method: method.into(), params });
        }
    }

    #[test]
    fn a_wrong_rule_request_is_refused() {
        let refused = |method: &str, params: Value| {
            let code = Ask::from_request(method, params.clone()).map_err(|error| error.code);
            assert_eq!(code, Err(code::INVALID_PARAMS), "{method} {params}");
        };
        refused("rule.save", json!({}));
        refused("rule.save", json!({ "rule": rule(), "fans": "Silent" }));
        refused("rule.save", json!({ "rule": rule(), "was": { "id": "r1" } }));
        refused("rule.delete", json!({}));
        refused("rule.delete", json!({ "id": "no spaces" }));
        refused("rule.delete", json!({ "id": "r1", "also": true }));

        // There is no way to say a fan, a start or a plug.
        for action in [
            json!({ "fans": "Silent" }),
            json!({ "scene": "Night", "fans": "Silent" }),
            json!({ "start": { "device": "com.example.oven:1" } }),
            json!({ "switch": { "device": "com.example.plug:1", "on": true } }),
            json!({ "set": { "device": "com.example.plug:1", "on": true, "fans": "Silent" } }),
            json!({ "set": { "device": "com.example.oven:1", "start": true } }),
        ] {
            let mut rule = rule();
            rule["do"] = action;
            refused("rule.save", json!({ "rule": rule }));
        }
        for (at, wrong) in [("/id", json!("")), ("/when", json!("always")), ("/then", json!("never"))] {
            let mut rule = rule();
            *rule.pointer_mut(at).unwrap() = wrong;
            refused("rule.save", json!({ "rule": rule }));
        }
        assert_eq!(Ask::from_request("rule.run", json!({})).unwrap_err().code, code::METHOD_NOT_FOUND);
    }

    #[test]
    fn a_wrong_rule_in_a_snapshot_is_refused() {
        let line = r#"{"devices":[],"plugins":[],"rules":[{"rule":{"id":"r1","enabled":true,"when":"pcLocked","do":{"scene":"Night"},"then":"stay"},"ran":1700000000,"state":{"ended":{"why":"scenePicked"}}}]}"#;
        let snapshot: Snapshot = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&snapshot).unwrap(), line);
        for (right, wrong) in [
            (r#""scenePicked""#, r#""bored""#),
            (r#""why":"scenePicked""#, r#""why":"over","fans":1"#),
            (r#""ran":1700000000"#, r#""ran":-1"#),
            (r#""ran":1700000000"#, r#""fans":1"#),
            (r#"{"ended":{"why":"scenePicked"}}"#, r#""broken""#),
        ] {
            assert!(serde_json::from_str::<Snapshot>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_renamed_scene_keeps_its_looks() {
        let mut from = FromScene { all: Some("A".into()), parts: [(LightPart::Pump, "B".into())].into() };
        from.rename("A", Some("C"));
        assert_eq!((from.all.as_deref(), from.parts[&LightPart::Pump].as_str()), (Some("C"), "B"));
        from.rename("B", None);
        assert!(from.parts.is_empty() && from.all.is_some());
        from.rename("C", None);
        assert!(from.is_empty());
    }

    #[test]
    fn the_line_of_the_pc_reads_back() {
        for speed in [
            r#"{"state":"never"}"#,
            r#"{"state":"running","phase":"download","value":81.5,"fraction":0.5}"#,
            r#"{"state":"done","pingMs":21.0,"jitterMs":2.0,"downMbps":212.0,"upMbps":34.0,"usedBytes":5,"at":"14:05"}"#,
            r#"{"state":"failed","words":"Stopped.","usedBytes":5}"#,
        ] {
            let ping =
                r#"{"target":"cloudflare","keeps":false,"running":true,"pings":{"lastMs":21.0,"sent":3,"lost":1,"spikes":0}}"#;
            let line = format!(r#"{{"devices":[],"plugins":[],"internet":{{"ping":{ping},"speed":{speed},"metered":false}}}}"#);
            let snapshot: Snapshot = serde_json::from_str(&line).unwrap();
            assert_eq!(serde_json::to_string(&snapshot).unwrap(), line);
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
