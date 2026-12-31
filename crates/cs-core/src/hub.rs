//! Every device we know, what it shows, what it should show, and who asked for that. No I/O and no clock.
//!
//! A lamp has at most one change on its way. While that one runs, newer wishes only change what the lamp should show
//! in the end. So dragging a slider sends a lamp as many steps as it can take, and always the last one.
//!
//! A lamp that comes back after it wasn't reachable is believed: nothing that was waiting goes out before it has said
//! what it shows. Its first words decide it, in `returns`. After a restart of the core, every lamp that `control.json`
//! knows of counts as one that was away.
//!
//! A lamp that matches the PC gets its colour in steps, see [`Known::steps`]. Between two steps it is a lamp with an
//! ordinary colour.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use cs_ipc::core::{self as wire, By, CanUndo, Health, PluginState, Scene, SceneLamps, SeenRule, Skipped, Snapshot};
use cs_ipc::rpc::RpcError;
use cs_model::control::{Asked, Control, Follows, Moment, Source, Tier, Tone, Until, Want};
use cs_model::{
    Appliance, Battery, CapabilityKind, DeviceId, LightSet, LightState, Network, PluginId, Pointer, Rgb, Switch, Zones,
};
use cs_plugin_host::{Event, State};
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::HealthState;

use crate::connectors::Seen;
use crate::rules::overlay;
use crate::standing::{self, Remembered, Saved, Unused, Waiting};

/// A lamp that shows something else this soon after our own change is still busy with ours: it fades, or it answers late.
const SETTLES_WITHIN: Duration = Duration::from_secs(5);
/// How long a change waits that the plugin had no room for.
const TRY_AGAIN_AFTER: Duration = Duration::from_millis(250);
/// A wish this young that the lamp hasn't confirmed still goes to it when it comes back: that was a short gap in the
/// Wi-Fi. After longer, somebody may have switched the lamp at the wall, and what they see is right.
const STILL_SENT: Duration = Duration::from_secs(60);
/// How often a lamp that matches the PC gets a new colour at most. A Yeelight bulb takes 60 commands a minute, the least of
/// all lamps we have, and its plugin holds back what is too much for it.
const MATCHES_EVERY: Duration = Duration::from_secs(1);
/// How long a lamp that didn't take such a colour is left alone with the next: a lamp that only knows white takes none.
const MATCHES_AGAIN_AFTER: Duration = Duration::from_secs(10);
/// Nobody sees a smaller step on a lamp.
const SAME_COLOR: u8 = 8;

#[derive(Debug, Default)]
pub struct Hub {
    control: Control,
    plugins: BTreeMap<PluginId, Plugin>,
    devices: BTreeMap<DeviceId, Known>,
    /// Lamps that aren't known right now, from before a restart or a removal. Each counts as away when it is found.
    remembered: BTreeMap<DeviceId, Memory>,
    unused: Unused,
    /// What the PC's lights show now, for the lamps that match them.
    pc: BTreeMap<Follows, Rgb>,
    lights: Option<wire::Lights>,
    /// Part of `lights`, but it follows the devices, so it comes on its own.
    offered: Vec<wire::Connector>,
    scenes: Vec<Scene>,
    notes: Vec<String>,
    rules: Vec<SeenRule>,
    undo: Option<CanUndo>,
    changed: bool,
    told: Snapshot,
}

#[derive(Debug)]
struct Plugin {
    name: String,
    state: PluginState,
    why: Option<String>,
    setup: Vec<wire::Field>,
}

#[derive(Debug)]
struct Known {
    name: String,
    model: Option<String>,
    capabilities: Vec<CapabilityKind>,
    health: Health,
    reason: Option<String>,
    battery: Option<Battery>,
    pointer: Option<Pointer>,
    network: Option<Network>,
    appliance: Option<Appliance>,
    switch: Option<Switch>,
    zones: Option<Zones>,
    /// It has said at least once what it shows.
    heard: bool,
    /// What the lamp says it shows.
    shows: LightState,
    /// What it was told, or changed to by itself. Only the difference to what it should show is ever sent.
    told: LightState,
    /// When we last had to do with each field.
    sent: Times<Option<Moment>>,
    /// When a person, a scene or a rule asked for a field that the lamp hasn't confirmed since.
    asked: Times<Option<Wished>>,
    /// From when it stops being reachable until it has said again what it shows.
    left: Option<Left>,
    /// A change is on its way.
    busy: bool,
    not_before: Moment,
    /// The colour it has from the PC's lights, as long as it matches them.
    step: Option<Rgb>,
    /// When it may have the next one, if there is one.
    next_step: Option<Moment>,
    /// It didn't take the last one.
    no_step_before: Moment,
}

#[derive(Debug, Default, Clone, Copy)]
struct Times<T> {
    on: T,
    brightness: T,
    tone: T,
}

#[derive(Debug, Clone, Copy)]
enum Wished {
    /// Before the core started, so it is never young.
    BeforeStart,
    At(Moment),
}

impl Wished {
    fn is_young(self, now: Moment) -> bool {
        matches!(self, Wished::At(at) if now.saturating_sub(at) <= STILL_SENT)
    }
}

/// What is kept of a lamp that isn't known right now.
#[derive(Debug, Default)]
struct Memory {
    shows: LightState,
    told: LightState,
    asked: Times<Option<Wished>>,
}

impl From<Remembered> for Memory {
    fn from(Remembered { shows, told, waiting }: Remembered) -> Self {
        let old = |waits: bool| waits.then_some(Wished::BeforeStart);
        let asked = Times { on: old(waiting.on), brightness: old(waiting.brightness), tone: old(waiting.tone) };
        Self { shows, told, asked }
    }
}

impl Memory {
    fn kept(&self) -> Remembered {
        let asked = &self.asked;
        let waiting = Waiting { on: asked.on.is_some(), brightness: asked.brightness.is_some(), tone: asked.tone.is_some() };
        Remembered { shows: self.shows.clone(), told: self.told.clone(), waiting }
    }
}

#[derive(Debug)]
struct Left {
    /// What it showed then.
    showed: LightState,
    /// It said something while it still counted as away.
    spoke: bool,
    /// Set once it is back: what was asked for since then, which goes out although it hasn't spoken.
    back: Option<Fields>,
}

#[derive(Debug, Default, Clone, Copy)]
struct Fields {
    on: bool,
    brightness: bool,
    tone: bool,
}

/// What a lamp's first words mean for one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Asked for since it came back, so it goes its usual way.
    Ours,
    /// A young wish that it doesn't show. It gets it.
    Send,
    /// Somebody else changed it.
    Changed,
    /// An old wish that never arrived.
    Dropped,
    /// Nothing is sent, and whoever had it keeps it.
    Stays,
}

/// One change for the plugin of this device. Tell [`Hub::done`] how it went.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub device: DeviceId,
    pub set: LightSet,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Went {
    Well,
    Wrong(RpcError),
    /// The plugin never got it, because it had no room.
    NoRoom,
}

impl Hub {
    pub fn add_plugin(&mut self, id: PluginId, name: String) {
        self.plugins.insert(id, Plugin { name, state: PluginState::Starting, why: None, setup: Vec::new() });
        self.changed = true;
    }

    /// The form of a plugin, and what is filled in.
    pub fn plugin_setup(&mut self, id: &PluginId, setup: Vec<wire::Field>) {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.setup = setup;
            self.changed = true;
        }
    }

    /// What the lights of the PC show. The hub only passes it on.
    pub fn lights(&mut self, lights: wire::Lights) {
        self.lights = Some(lights);
        self.changed = true;
    }

    /// The connectors the window can ask about. The hub only passes them on.
    pub fn offer(&mut self, connectors: Vec<wire::Connector>) {
        if self.offered != connectors {
            self.offered = connectors;
            self.changed = true;
        }
    }

    /// Every connector of a device that answers: the device, the zone, and how many lights it has now.
    pub fn connectors(&self) -> impl Iterator<Item = (&DeviceId, u8, u16)> {
        let here = self.devices.iter().filter(|(_, known)| matches!(known.health, Health::Online | Health::Slow));
        here.flat_map(|(id, known)| {
            let zones = known.zones.iter().flat_map(Zones::zones).zip(0_u8..);
            zones.filter(|(zone, _)| zone.most.is_some()).map(move |(zone, number)| (id, number, zone.lights))
        })
    }

    /// One connector, if its device answers.
    pub fn connector(&self, device: &DeviceId, zone: u8) -> Option<Seen> {
        let known = self.devices.get(device).filter(|known| matches!(known.health, Health::Online | Health::Slow))?;
        let zones = known.zones.as_ref()?;
        let found = zones.zones().get(usize::from(zone))?;
        let others = zones.lights() - usize::from(found.lights);
        Some(Seen { lights: found.lights, most: found.most?, tried: found.tried, others })
    }

    /// The user changes a light.
    pub fn set(&mut self, device: &DeviceId, set: &LightSet, now: Moment) -> Result<(), RpcError> {
        self.ask_by_hand(device, want(set.get()), now)
    }

    /// What the user's choice for matching the PC asks for. With None the lamp keeps the colour it has.
    pub fn matching(&self, device: &DeviceId, follows: Option<Follows>) -> Result<Want, RpcError> {
        let Some(known) = self.devices.get(device) else { return Err(gone()) };
        if !known.is_lamp() {
            return Err(RpcError::new(code::NOT_ALLOWED, "Only a lamp can match the PC."));
        }
        let tone = match follows {
            Some(follows) => Some(Tone::FollowPc(follows)),
            None => known.step.map(Tone::Color).or(want(&known.shows).tone),
        };
        if tone.is_none() {
            return Err(RpcError::new(code::NOT_ALLOWED, "This lamp hasn't said which colour it has. Pick one."));
        }
        Ok(Want { tone, ..Want::default() })
    }

    /// Whose colours the lamps need, for [`Hub::pc_shows`].
    pub fn followed(&self) -> BTreeSet<Follows> {
        let lamps = self.devices.iter().filter(|(_, known)| known.capabilities.contains(&CapabilityKind::Light));
        lamps.filter_map(|(id, _)| follows(&wanted(&self.control, id))).collect()
    }

    /// What the PC's lights show now. A lamp that follows something that isn't in it keeps its colour.
    pub fn pc_shows(&mut self, colors: BTreeMap<Follows, Rgb>) {
        self.pc = colors;
    }

    /// The user changes a light, or has it match the PC.
    pub fn ask_by_hand(&mut self, device: &DeviceId, new: Want, now: Moment) -> Result<(), RpcError> {
        let Some(known) = self.devices.get_mut(device) else { return Err(gone()) };
        if !known.capabilities.contains(&CapabilityKind::Light) {
            return Err(RpcError::new(code::NOT_ALLOWED, "This device has no light."));
        }
        known.asks(&new, now);
        self.control.ask(device.clone(), new, Source::App, Until::GiveBack);
        self.changed = true;
        Ok(())
    }

    /// Before any device: who was in control, and what the lamps showed.
    pub fn restore(&mut self, saved: Saved) {
        self.remembered = saved.lamps.into_iter().map(|(id, lamp)| (id, lamp.into())).collect();
        // Also a lamp that something was asked of and that the file has no picture of: it reads before anything goes.
        for wish in &saved.wishes {
            self.remembered.entry(wish.device.clone()).or_default();
        }
        self.control = Control::restore(saved.wishes, saved.scene_rule);
        self.unused = saved.unused;
        self.changed = true;
    }

    /// What `control.json` holds now.
    pub fn kept(&self) -> serde_json::Value {
        let known = self.devices.iter().filter(|(_, known)| known.capabilities.contains(&CapabilityKind::Light));
        let known = known.map(|(id, known)| (id, known.memory().kept()));
        let others = self.remembered.iter().map(|(id, memory)| (id, memory.kept()));
        let lamps = known.chain(others).map(|(id, lamp)| match follows(&wanted(&self.control, id)) {
            // Its colour changes every second. An old one in the file would look like a change by somebody else later.
            Some(_) => (id, lamp.without_tone()),
            None => (id, lamp),
        });
        let lamps = lamps.filter(|(_, lamp)| *lamp != Remembered::default());
        standing::write(self.control.standing(), self.control.scene_rule(), lamps, &self.unused)
    }

    /// What the user should know. The hub only passes them on.
    pub fn notes(&mut self, notes: Vec<String>) {
        self.changed |= self.notes != notes;
        self.notes = notes;
    }

    /// As the user knows the plugin.
    pub fn name_of(&self, plugin: &PluginId) -> &str {
        self.plugins.get(plugin).map_or("a plugin", |known| known.name.as_str())
    }

    /// The scenes the window can show. The hub only passes them on.
    pub fn scenes(&mut self, scenes: Vec<Scene>) {
        self.scenes = scenes;
        self.changed = true;
    }

    /// The user's rules and what they do. The hub only passes them on.
    pub fn rules(&mut self, rules: Vec<SeenRule>) {
        if self.rules != rules {
            self.rules = rules;
            self.changed = true;
        }
    }

    /// What the user can take back. The hub only passes it on.
    pub fn can_undo(&mut self, undo: Option<CanUndo>) {
        if self.undo != undo {
            self.undo = undo;
            self.changed = true;
        }
    }

    /// It is there, and nothing but a lamp.
    pub fn is_lamp(&self, device: &DeviceId) -> bool {
        self.devices.get(device).is_some_and(Known::is_lamp)
    }

    /// Everything that is nothing but a lamp, also one that is away.
    pub fn lamps(&self) -> impl Iterator<Item = &DeviceId> {
        self.devices.iter().filter(|(_, known)| known.is_lamp()).map(|(id, _)| id)
    }

    /// What the device should show, and what it says it shows.
    pub fn values(&self, device: &DeviceId) -> (Want, Want) {
        // What is left from before a restart isn't known to be there still.
        let heard = self.devices.get(device).filter(|known| known.heard);
        let shows = heard.map(|known| want(&known.shows)).unwrap_or_default();
        (wanted(&self.control, device), shows)
    }

    pub fn asked_of(&self, device: &DeviceId) -> Asked {
        self.control.asked_of(device)
    }

    /// The user takes a change back. `shown` is what the lamp had where nobody had asked anything. It goes under everything
    /// else, as in [`Hub::rest_on`]: as a change by hand it would beat the next rule.
    pub fn put_back(&mut self, device: &DeviceId, asked: Asked, shown: Want, now: Moment) {
        let before = wanted(&self.control, device);
        self.control.put_back(device, asked);
        self.control.ask(device.clone(), shown, Source::Default, Until::SourceEnds);
        self.asks_what_shows(device, &before, now);
        self.changed = true;
    }

    /// The lamps a rule may touch: never a plug or an appliance. One that is offline counts too. One that hasn't said
    /// what it shows since the core started doesn't yet, because then nobody could give that back to it.
    pub fn rule_lamps(&self) -> impl Iterator<Item = &DeviceId> {
        self.devices.iter().filter(|(_, known)| known.is_lamp() && known.heard).map(|(id, _)| id)
    }

    /// What a scene asks of the lamps that answer now.
    pub fn scene_wants(&self, lamps: &SceneLamps) -> Vec<(DeviceId, Want)> {
        let here = |known: &Known| known.is_lamp() && matches!(known.health, Health::Online | Health::Slow);
        let wants = self.devices.iter().filter(|(_, known)| here(known)).filter_map(|(id, _)| {
            let set = lamps.own.get(id).or(lamps.all.as_ref()).filter(|set| says_something(set))?;
            Some((id.clone(), want(set.get())))
        });
        wants.collect()
    }

    /// What the lamp shows, or is about to, leaving the rules out.
    pub fn stands(&self, device: &DeviceId) -> LightState {
        let mut state = self.devices.get(device).map(|known| known.shows.clone()).unwrap_or_default();
        let outcome = self.control.outcome(device);
        let other = |by: &Source| !matches!(by, Source::Rule(_));
        let want = Want {
            on: outcome.on.filter(|won| other(won.by)).map(|won| won.value),
            brightness: outcome.brightness.filter(|won| other(won.by)).map(|won| won.value),
            tone: outcome.tone.filter(|won| other(won.by)).map(|won| won.value),
        };
        overlay(&mut state, &shown(&want));
        state
    }

    /// The rules that set something on this lamp now, by their names in [`Control`].
    pub fn rules_on(&self, device: &DeviceId) -> impl Iterator<Item = &str> {
        let outcome = self.control.outcome(device);
        let by = [outcome.on.map(|w| w.by), outcome.brightness.map(|w| w.by), outcome.tone.map(|w| w.by)];
        by.into_iter().flatten().filter_map(|by| match by {
            Source::Rule(name) => Some(name.as_str()),
            _ => None,
        })
    }

    /// What the rules set on this lamp now.
    pub fn set_by_rules(&self, device: &DeviceId) -> LightState {
        shown(&by_rules(&self.control, device))
    }

    /// What each lamp should show, for [`Hub::rules_asked`] after the rules had their turn.
    pub fn wanted_of_lamps(&self) -> BTreeMap<DeviceId, Want> {
        self.rule_lamps().map(|lamp| (lamp.clone(), wanted(&self.control, lamp))).collect()
    }

    /// What rules started or ended since `before` is on its way like a wish of the user, so a short gap in the Wi-Fi
    /// doesn't lose it. For a lamp that is away only what they started: when they end, [`Hub::rest_on`] looks first.
    pub fn rules_asked(&mut self, before: &BTreeMap<DeviceId, Want>, now: Moment) {
        for (device, before) in before {
            let Some(known) = self.devices.get_mut(device) else { continue };
            let mut new = changes(before, &wanted(&self.control, device));
            if known.left.is_some() {
                let started = new.only(&by_rules(&self.control, device));
                // A rule that ended takes its wish with it. Else what is below would count as just asked for.
                known.asked.on = known.asked.on.filter(|_| new.on == started.on);
                known.asked.brightness = known.asked.brightness.filter(|_| new.brightness == started.brightness);
                known.asked.tone = known.asked.tone.filter(|_| new.tone == started.tone);
                new = started;
            }
            known.notes(&new, now);
        }
    }

    /// The rules are done with this lamp. Under everything else it has what it had before them, but only in the fields
    /// where it still shows what they had `set`: another value came from somebody else. False when it doesn't answer,
    /// hasn't said yet what it shows, or is no lamp: then it has to wait.
    pub fn rest_on(&mut self, device: &DeviceId, before: &LightState, set: &LightState, now: Moment) -> bool {
        let Some(known) = self.devices.get_mut(device) else { return false };
        if !(known.is_lamp() && known.heard && known.here() && known.left.is_none()) {
            return false;
        }
        let (before, mut set) = (want(before), want(set));
        // A rule that had it match the PC set the last step.
        set.tone = set.tone.or(known.step.map(Tone::Color));
        let (shows, told, above) = (want(&known.shows), want(&known.told), wanted(&self.control, device));
        let mut rests = Want {
            on: rests(before.on, set.on, shows.on, told.on, above.on),
            brightness: rests(before.brightness, set.brightness, shows.brightness, told.brightness, above.brightness),
            tone: rests(before.tone, set.tone, shows.tone, told.tone, above.tone),
        };
        // Not where a scene or a hand asks: under them it would come out later, as something old.
        let outcome = self.control.outcome(device);
        let claimed = |by: &Source| *by != Source::Default;
        rests.on = rests.on.filter(|_| !outcome.on.is_some_and(|won| claimed(won.by)));
        rests.brightness = rests.brightness.filter(|_| !outcome.brightness.is_some_and(|won| claimed(won.by)));
        rests.tone = rests.tone.filter(|_| !outcome.tone.is_some_and(|won| claimed(won.by)));
        self.control.ask(device.clone(), rests, Source::Default, Until::SourceEnds);
        // A lamp that came back like this counts as told what is wanted, so that nobody is overruled. Here it is known
        // that only a rule wanted what it shows.
        let wanted = wanted(&self.control, device);
        let again = Want {
            on: wanted.on.filter(|w| known.asked.on.is_none() && set.on.is_some() && shows.on == set.on && set.on != Some(*w)),
            brightness: wanted.brightness.filter(|w| {
                known.asked.brightness.is_none()
                    && set.brightness.is_some()
                    && shows.brightness == set.brightness
                    && set.brightness != Some(*w)
            }),
            tone: wanted
                .tone
                .filter(|w| known.asked.tone.is_none() && set.tone.is_some() && shows.tone == set.tone && set.tone != Some(*w)),
        };
        known.forgets(&shown(&again));
        known.notes(&again, now);
        self.changed = true;
        true
    }

    /// The user picks a scene. Only lamps that are there now get its wishes, so none is changed by it later. A plug or
    /// an appliance is never touched, also when it has a light. Says what was left out.
    pub fn start_scene(&mut self, name: &str, lamps: &SceneLamps, now: Moment) -> Vec<Skipped> {
        let mut wants = Vec::new();
        let mut skipped = Vec::new();
        for (id, known) in &self.devices {
            let Some(set) = lamps.own.get(id).or(lamps.all.as_ref()).filter(|set| says_something(set)) else { continue };
            if !known.is_lamp() {
                continue;
            }
            if matches!(known.health, Health::Online | Health::Slow) {
                wants.push((id.clone(), want(set.get())));
            } else {
                let why = known.reason.clone().unwrap_or_else(|| "It isn't answering.".into());
                skipped.push(Skipped::Lamp { device: id.clone(), name: Some(known.name.clone()), why });
            }
        }
        // And those the scene names that aren't lamps here.
        for (id, _) in lamps.own.iter().filter(|(_, set)| says_something(set)) {
            let known = self.devices.get(id);
            if known.is_some_and(Known::is_lamp) {
                continue;
            }
            let why = if known.is_some() { "A scene only sets lamps." } else { "It isn't there." };
            let name = known.map(|known| known.name.clone());
            skipped.push(Skipped::Lamp { device: id.clone(), name, why: why.into() });
        }
        for (id, new) in &wants {
            if let Some(known) = self.devices.get_mut(id) {
                known.asks(new, now);
            }
        }
        self.control.pick_scene(name, wants);
        self.changed = true;
        skipped
    }

    /// The scene, or whatever else is below the user's own change, shows again.
    pub fn give_back(&mut self, device: &DeviceId, now: Moment) -> Result<(), RpcError> {
        if !self.devices.contains_key(device) {
            return Err(gone());
        }
        let before = wanted(&self.control, device);
        self.unused.forget(device);
        if self.control.give_back(device) {
            self.asks_what_shows(device, &before, now);
            self.changed = true;
        }
        Ok(())
    }

    /// After the user gave a lamp back or took a change back: what shows now is as much their wish as a click.
    fn asks_what_shows(&mut self, device: &DeviceId, before: &Want, now: Moment) {
        let new = changes(before, &wanted(&self.control, device));
        if let Some(known) = self.devices.get_mut(device) {
            known.asks(&new, now);
        }
    }

    /// The name of a plug that can be told to go off now. The hub keeps no wish for a plug, so nothing is ever sent
    /// later or again, and no scene or rule reaches one.
    pub fn plug(&self, device: &DeviceId) -> Result<&str, RpcError> {
        let Some(known) = self.devices.get(device) else { return Err(gone()) };
        if !known.capabilities.contains(&CapabilityKind::Switch) {
            return Err(RpcError::new(code::NOT_ALLOWED, "This device is no plug."));
        }
        if !matches!(known.health, Health::Online | Health::Slow) {
            return Err(RpcError::new(code::OFFLINE, "That plug isn't answering."));
        }
        Ok(&known.name)
    }

    pub fn control(&mut self) -> &mut Control {
        self.changed = true;
        &mut self.control
    }

    pub fn plugin_state(&mut self, id: &PluginId, state: State) {
        let Some(plugin) = self.plugins.get_mut(id) else { return };
        plugin.state = match state {
            State::Installed | State::Starting => PluginState::Starting,
            State::Running { .. } => PluginState::Running,
            State::Failed { .. } => PluginState::Restarting,
            State::Stopping | State::Stopped => PluginState::Off,
            State::Disabled => PluginState::GaveUp,
        };
        self.changed = true;
        if plugin.state == PluginState::Running {
            plugin.why = None;
            // The reason was about the plugin. One that isn't found again stays here, so it needs another.
            for (_, known) in self.devices.iter_mut().filter(|(device, _)| device.plugin() == id) {
                if known.health == Health::Offline {
                    known.reason = Some("Not found yet.".into());
                }
            }
            return;
        }
        let name = &plugin.name;
        let reason = match plugin.state {
            PluginState::Off => format!("{name} is turned off."),
            PluginState::GaveUp => format!("{name} failed too often. Turn it on again to use this."),
            _ => format!("{name} is starting again."),
        };
        for (_, known) in self.devices.iter_mut().filter(|(device, _)| device.plugin() == id) {
            // Nobody can say how the lamp is until the plugin finds it again.
            if known.here() {
                known.leaves();
            }
            (known.health, known.reason, known.busy) = (Health::Offline, Some(reason.clone()), false);
        }
    }

    /// The user has just typed something in, so what was wrong before may be right now.
    pub fn plugin_tries_again(&mut self, id: &PluginId) {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.why = None;
            self.changed = true;
        }
    }

    /// Why it stopped or didn't start, for the user.
    pub fn plugin_trouble(&mut self, id: &PluginId, why: String) {
        if let Some(plugin) = self.plugins.get_mut(id) {
            plugin.why = Some(why);
            self.changed = true;
        }
    }

    pub fn heard(&mut self, event: Event, now: Moment) {
        match event {
            Event::Added { device, name, model, capabilities } => {
                let was_more = self.devices.get(&device).is_some_and(|known| !known.is_lamp());
                let remembered = &mut self.remembered;
                let known = self.devices.entry(device.clone()).or_insert_with(|| Known::new(remembered.remove(&device)));
                (known.name, known.model, known.capabilities) = (name, model, capabilities);
                // An update of its plugin can tell us that a lamp is a plug or an appliance. What was asked of the lamp
                // would go out once it answers again. What the user sets from now on stays.
                if !known.is_lamp() && !was_more {
                    self.control.forget(&device);
                }
            }
            Event::Removed(device) => {
                if let Some(known) = self.devices.remove(&device)
                    && known.capabilities.contains(&CapabilityKind::Light)
                {
                    self.remembered.insert(device, known.memory());
                }
            }
            Event::Health { device, state, reason } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                let was_here = known.here();
                (known.health, known.reason) = (health(state), reason);
                if was_here && !known.here() {
                    known.leaves();
                } else if !was_here
                    && known.here()
                    && let Some(left) = &mut known.left
                {
                    left.back = Some(Fields::default());
                    if left.spoke {
                        let shows = known.shows.clone();
                        returns(&mut self.control, &device, known, shows, now);
                    }
                }
            }
            Event::Light { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.heard = true;
                if known.left.is_none() {
                    let wanted = known.now(wanted(&self.control, &device));
                    let by_hand = known.hears(&state, &wanted, now);
                    if by_hand != Want::default() {
                        self.control.ask(device, by_hand, Source::Outside, Until::GiveBack);
                    }
                } else if known.here() {
                    returns(&mut self.control, &device, known, state, now);
                } else {
                    // Shown, and judged when it is back.
                    known.shows = state;
                    if let Some(left) = &mut known.left {
                        left.spoke = true;
                    }
                }
            }
            Event::Battery { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.battery = Some(state);
            }
            Event::Pointer { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.pointer = Some(state);
            }
            Event::Network { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.network = Some(state);
            }
            Event::Appliance { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.appliance = Some(state);
            }
            Event::Switch { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.switch = Some(state);
            }
            Event::Zones { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.zones = Some(state);
            }
            // Nobody listens to these yet, and [`Event::Answered`] never gets here.
            _ => return,
        }
        self.changed = true;
    }

    /// The next change that has to go out now. Call it until it returns None.
    pub fn next_change(&mut self, now: Moment) -> Option<Change> {
        for (device, known) in &mut self.devices {
            let ready = !known.busy && now >= known.not_before && known.here();
            if !ready {
                continue;
            }
            let mut asked = wanted(&self.control, device);
            known.steps(follows(&asked).map(|follows| self.pc.get(&follows).copied()), now);
            // Nobody asked for it to be on, and a lamp that is off refuses a colour, or goes on.
            if follows(&asked).is_some() && asked.on.is_none() && known.shows.on == Some(false) {
                asked.tone = None;
            }
            let Some(set) = known.missing(&known.now(asked)) else { continue };
            known.sends(&set, now);
            return Some(Change { device: device.clone(), set });
        }
        None
    }

    pub fn done(&mut self, change: &Change, went: &Went, now: Moment) {
        let Some(known) = self.devices.get_mut(&change.device) else { return };
        known.busy = false;
        known.touches(change.set.get(), now);
        if *went == Went::NoRoom {
            known.not_before = now + TRY_AGAIN_AFTER;
            known.forgets(change.set.get());
        }
        if matches!(went, Went::Wrong(_)) && known.step.is_some() && change.set.get().color.is_some() {
            known.no_step_before = now + MATCHES_AGAIN_AFTER;
        }
        // After an error, the same change isn't sent again by itself: a lamp that says no would hear it forever. When
        // the lamp was only away, [`returns`] decides once it is back.
    }

    /// When [`Hub::next_change`] may have something new although nothing happened.
    pub fn wake_at(&self, now: Moment) -> Option<Moment> {
        self.devices.values().flat_map(|d| [Some(d.not_before), d.next_step]).flatten().filter(|at| *at > now).min()
    }

    /// What the window shows, if it changed since the last time.
    pub fn news(&mut self) -> Option<Snapshot> {
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        let now = self.snapshot();
        (now != self.told).then(|| {
            self.told.clone_from(&now);
            now
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        let devices = self.devices.iter().map(|(id, known)| {
            let outcome = self.control.outcome(id);
            let by = outcome.controlled_by();
            let wants = wanted(&self.control, id);
            wire::Device {
                id: id.clone(),
                name: known.name.clone(),
                model: known.model.clone(),
                capabilities: known.capabilities.clone(),
                health: known.health,
                reason: known.reason.clone(),
                // What is left from before a restart isn't what the lamp says now.
                light: if known.heard { known.shows.clone() } else { LightState::default() },
                wanted: shown(&wants),
                follows: follows(&wants),
                by: by.map(By::from),
                by_hand: by.is_some_and(|by| by.tier() == Tier::Hand),
                battery: known.battery,
                pointer: known.pointer,
                network: known.network.clone(),
                appliance: known.appliance,
                switch: known.switch,
                zones: known.zones.clone(),
            }
        });
        let plugins = self.plugins.iter().map(|(id, plugin)| wire::Plugin {
            id: id.clone(),
            name: plugin.name.clone(),
            state: plugin.state,
            why: plugin.why.clone(),
            setup: plugin.setup.clone(),
        });
        let lights = self.lights.clone().map(|lights| wire::Lights { connectors: self.offered.clone(), ..lights });
        let (scenes, rules, undo) = (self.scenes.clone(), self.rules.clone(), self.undo.clone());
        let notes = self.notes.clone();
        Snapshot { devices: devices.collect(), plugins: plugins.collect(), lights, scenes, rules, undo, notes }
    }
}

fn says_something(set: &LightSet) -> bool {
    *set.get() != LightState::default()
}

impl Known {
    /// One that is remembered counts as away until it has said what it shows.
    fn new(memory: Option<Memory>) -> Self {
        let left = memory.as_ref().map(|memory| Left { showed: memory.shows.clone(), spoke: false, back: None });
        let Memory { shows, told, asked } = memory.unwrap_or_default();
        Self {
            name: String::new(),
            model: None,
            capabilities: Vec::new(),
            health: Health::Unknown,
            reason: None,
            battery: None,
            pointer: None,
            network: None,
            appliance: None,
            switch: None,
            zones: None,
            heard: false,
            shows,
            told,
            sent: Times::default(),
            asked,
            left,
            busy: false,
            not_before: Moment::ZERO,
            step: None,
            next_step: None,
            no_step_before: Moment::ZERO,
        }
    }

    /// Brings the colour of a lamp that matches the PC up to date, at most once every [`MATCHES_EVERY`]. The outer None
    /// says that it doesn't match it, and the inner one that the PC shows no colour now: then it keeps the one it has.
    fn steps(&mut self, follows: Option<Option<Rgb>>, now: Moment) {
        self.next_step = None;
        let Some(color) = follows else { return self.step = None };
        let Some(color) = color.filter(|new| self.step.is_none_or(|old| !look_alike(old, *new))) else { return };
        let spaced = self.sent.tone.filter(|_| self.step.is_some()).map_or(Moment::ZERO, |at| at + MATCHES_EVERY);
        let due = spaced.max(self.no_step_before);
        if due > now {
            self.next_step = Some(due);
        } else {
            self.step = Some(color);
        }
    }

    /// With the colour that a lamp which matches the PC has now.
    fn now(&self, wanted: Want) -> Want {
        let tone = match wanted.tone {
            Some(Tone::FollowPc(_)) => self.step.map(Tone::Color),
            other => other,
        };
        Want { tone, ..wanted }
    }

    /// Of one that is away, what it showed before is what its next words are compared with.
    fn memory(&self) -> Memory {
        let shows = self.left.as_ref().map_or(&self.shows, |left| &left.showed);
        Memory { shows: shows.clone(), told: self.told.clone(), asked: self.asked }
    }

    /// A scene may set it. Anything that can also be a plug or an appliance is not for scenes.
    fn is_lamp(&self) -> bool {
        let has = |kind| self.capabilities.contains(&kind);
        has(CapabilityKind::Light) && !has(CapabilityKind::Switch) && !has(CapabilityKind::Appliance)
    }

    fn here(&self) -> bool {
        matches!(self.health, Health::Online | Health::Slow)
    }

    /// Call it while what it shows is still what it showed when it was reachable.
    fn leaves(&mut self) {
        match &mut self.left {
            // It left again before it said anything, so the old picture still counts.
            Some(left) => left.back = None,
            None => {
                self.left = Some(Left { showed: self.shows.clone(), spoke: false, back: None });
            }
        }
    }

    /// Notes what a person or a scene has just asked for.
    fn asks(&mut self, new: &Want, now: Moment) {
        let new = &self.now(*new);
        self.notes(new, now);
        let Some(fresh) = self.left.as_mut().and_then(|left| left.back.as_mut()) else { return };
        fresh.on |= new.on.is_some();
        fresh.brightness |= new.brightness.is_some();
        fresh.tone |= new.tone.is_some();
        // What it was told before it left says nothing about what it shows now.
        self.forgets(&shown(new));
    }

    /// Notes that this is on its way from now on. It still waits for the first words of a lamp that is back.
    fn notes(&mut self, new: &Want, now: Moment) {
        let new = self.now(*new);
        let can_show = self.here() && self.left.is_none();
        let (shows, told) = (want(&self.shows), want(&self.told));
        self.asked.on = waits(new.on, shows.on, told.on, self.asked.on, can_show, now);
        self.asked.brightness = waits(new.brightness, shows.brightness, told.brightness, self.asked.brightness, can_show, now);
        self.asked.tone = waits(new.tone, shows.tone, told.tone, self.asked.tone, can_show, now);
    }

    fn quiet(&self, sent: Option<Moment>, now: Moment) -> bool {
        !self.busy && sent.is_none_or(|at| now.saturating_sub(at) >= SETTLES_WITHIN)
    }

    /// Takes what the lamp says, and returns what somebody else changed.
    fn hears(&mut self, state: &LightState, wanted: &Want, now: Moment) -> Want {
        let (new, old, told) = (want(state), want(&self.shows), want(&self.told));
        let on = other(new.on, old.on, told.on).filter(|_| self.quiet(self.sent.on, now));
        let brightness = other(new.brightness, old.brightness, told.brightness).filter(|_| self.quiet(self.sent.brightness, now));
        let tone = other(new.tone, old.tone, told.tone).filter(|_| self.quiet(self.sent.tone, now));
        self.shows = state.clone();
        let by_hand = Want { on, brightness, tone };
        // It shows this already, so nobody has to tell it.
        self.remember(&shown(&by_hand));
        // Confirmed: it shows what we want and last told it. Or somebody else had the newer word.
        let told = want(&self.told);
        self.asked.on = self.asked.on.filter(|_| on.is_none() && !(new.on == wanted.on && told.on == wanted.on));
        self.asked.brightness = self
            .asked
            .brightness
            .filter(|_| brightness.is_none() && !(new.brightness == wanted.brightness && told.brightness == wanted.brightness));
        self.asked.tone = self.asked.tone.filter(|_| tone.is_none() && !(new.tone == wanted.tone && told.tone == wanted.tone));
        by_hand
    }

    /// What has to be sent so that the lamp shows this.
    fn missing(&self, wanted: &Want) -> Option<LightSet> {
        let told = want(&self.told);
        let mut set = shown(wanted);
        if wanted.on == told.on {
            set.on = None;
        }
        if wanted.on == Some(false) {
            // A lamp that is off refuses the rest, or goes on again. It gets the rest when it is turned on.
            (set.brightness, set.color, set.kelvin) = (None, None, None);
        }
        if wanted.brightness == told.brightness {
            set.brightness = None;
        }
        if wanted.tone == told.tone {
            (set.color, set.kelvin) = (None, None);
        }
        // Back, and not heard yet: only what was asked for since then.
        if let Some(fresh) = self.left.as_ref().and_then(|left| left.back) {
            if !fresh.on {
                set.on = None;
            }
            if !fresh.brightness {
                set.brightness = None;
            }
            if !fresh.tone {
                (set.color, set.kelvin) = (None, None);
            }
        }
        if set == LightState::default() { None } else { LightSet::new(set).ok() }
    }

    fn sends(&mut self, set: &LightSet, now: Moment) {
        self.busy = true;
        self.remember(set.get());
        self.touches(set.get(), now);
    }

    fn touches(&mut self, set: &LightState, now: Moment) {
        if set.on.is_some() {
            self.sent.on = Some(now);
        }
        if set.brightness.is_some() {
            self.sent.brightness = Some(now);
        }
        if set.color.is_some() || set.kelvin.is_some() {
            self.sent.tone = Some(now);
        }
    }

    fn remember(&mut self, set: &LightState) {
        self.told.on = set.on.or(self.told.on);
        self.told.brightness = set.brightness.or(self.told.brightness);
        if set.color.is_some() || set.kelvin.is_some() {
            (self.told.color, self.told.kelvin) = (set.color, set.kelvin);
        }
    }

    fn forgets(&mut self, set: &LightState) {
        if set.on.is_some() {
            self.told.on = None;
        }
        if set.brightness.is_some() {
            self.told.brightness = None;
        }
        if set.color.is_some() || set.kelvin.is_some() {
            (self.told.color, self.told.kelvin) = (None, None);
        }
    }
}

/// The first words of a lamp that was away. Here, and only here, it is decided what becomes of what was waiting.
/// There is no time limit on the words themselves: a wish is judged by its age when they arrive.
fn returns(control: &mut Control, device: &DeviceId, known: &mut Known, state: LightState, now: Moment) {
    let Some(left) = known.left.take() else { return };
    let fresh = left.back.unwrap_or_default();
    let (new, before, told) = (want(&state), want(&left.showed), want(&known.told));
    let matches_pc = follows(&wanted(control, device)).is_some();
    if matches_pc {
        // The next step starts from what it says now.
        known.step = None;
    }
    let asked_for = known.now(wanted(control, device));
    let on = Heard {
        new: new.on,
        before: before.on,
        told: told.on,
        wanted: asked_for.on,
        asked: known.asked.on,
        fresh: fresh.on,
        quiet: known.quiet(known.sent.on, now),
    }
    .verdict(now);
    let brightness = Heard {
        new: new.brightness,
        before: before.brightness,
        told: told.brightness,
        wanted: asked_for.brightness,
        asked: known.asked.brightness,
        fresh: fresh.brightness,
        quiet: known.quiet(known.sent.brightness, now),
    }
    .verdict(now);
    let tone = Heard {
        new: new.tone,
        before: before.tone,
        told: told.tone,
        wanted: asked_for.tone,
        asked: known.asked.tone,
        fresh: fresh.tone,
        quiet: known.quiet(known.sent.tone, now),
    }
    .verdict(now);
    // While the PC's lights move, a lamp is a step behind with what it says. Only when it had said the last one before
    // it left is another colour somebody else's.
    let tone = if matches_pc && tone == Verdict::Changed && before.tone != told.tone { Verdict::Stays } else { tone };
    known.shows = state;

    // A dropped wish goes, and so does whatever is below it that the lamp doesn't show either.
    loop {
        let left_over = wanted(control, device);
        let unmet = Want {
            on: left_over.on.filter(|w| on == Verdict::Dropped && Some(*w) != new.on),
            brightness: left_over.brightness.filter(|w| brightness == Verdict::Dropped && Some(*w) != new.brightness),
            // Matching the PC isn't a colour that could be missing.
            tone: left_over.tone.filter(|w| tone == Verdict::Dropped && Some(*w) != new.tone && !matches!(w, Tone::FollowPc(_))),
        };
        if unmet == Want::default() {
            break;
        }
        control.drop_shown(device, &unmet);
    }
    let by_hand = Want {
        on: new.on.filter(|_| on == Verdict::Changed),
        brightness: new.brightness.filter(|_| brightness == Verdict::Changed),
        tone: new.tone.filter(|_| tone == Verdict::Changed),
    };
    control.ask(device.clone(), by_hand, Source::Outside, Until::GiveBack);

    let wanted = known.now(wanted(control, device));
    let (told_on, asked_on) = settles(on, new.on, told.on, wanted.on, known.asked.on);
    let (told_brightness, asked_brightness) =
        settles(brightness, new.brightness, told.brightness, wanted.brightness, known.asked.brightness);
    let (told_tone, asked_tone) = settles(tone, new.tone, told.tone, wanted.tone, known.asked.tone);
    known.told = shown(&Want { on: told_on, brightness: told_brightness, tone: told_tone });
    known.asked = Times { on: asked_on, brightness: asked_brightness, tone: asked_tone };
    // What it was sent before it left, or before the restart, is judged now and has no say over its next words.
}

/// One field, at the moment a lamp that was away speaks.
struct Heard<T> {
    new: Option<T>,
    before: Option<T>,
    told: Option<T>,
    wanted: Option<T>,
    asked: Option<Wished>,
    fresh: bool,
    quiet: bool,
}

impl<T: Copy + PartialEq> Heard<T> {
    fn verdict(self, now: Moment) -> Verdict {
        let changed = other(self.new, self.before, self.told).is_some();
        if self.fresh {
            // One that hasn't gone out yet is newer than anything the lamp could say.
            return if changed && self.quiet && self.told.is_some() { Verdict::Changed } else { Verdict::Ours };
        }
        if self.new.is_some() && self.new == self.wanted {
            return Verdict::Stays;
        }
        match self.asked.filter(|_| self.wanted.is_some()) {
            Some(wished) if wished.is_young(now) => Verdict::Send,
            _ if changed => Verdict::Changed,
            Some(_) => Verdict::Dropped,
            None => Verdict::Stays,
        }
    }
}

/// What the lamp counts as told after its first words, and whether a wish still waits for it.
fn settles<T: Copy + PartialEq>(
    verdict: Verdict,
    new: Option<T>,
    told: Option<T>,
    wanted: Option<T>,
    asked: Option<Wished>,
) -> (Option<T>, Option<Wished>) {
    match verdict {
        Verdict::Send => (None, asked),
        Verdict::Ours => (told, asked.filter(|_| new != wanted || told != wanted)),
        // As if it had been told, so that nothing is sent.
        Verdict::Changed | Verdict::Dropped | Verdict::Stays => (wanted.or(new), None),
    }
}

/// When a wish was made that the lamp still has to confirm. It needn't if it shows it already and was told nothing else.
fn waits<T: Copy + PartialEq>(
    new: Option<T>,
    shows: Option<T>,
    told: Option<T>,
    before: Option<Wished>,
    can_show: bool,
    now: Moment,
) -> Option<Wished> {
    if new.is_none() {
        return before;
    }
    let shown_already = can_show && shows == new && told.is_none_or(|told| new == Some(told));
    (!shown_already).then_some(Wished::At(now))
}

/// What a lamp has in one field after the rules. `above` is what is asked now: what an earlier end left there gives way.
fn rests<T: Copy + PartialEq>(
    before: Option<T>,
    set: Option<T>,
    shows: Option<T>,
    told: Option<T>,
    above: Option<T>,
) -> Option<T> {
    let still_theirs = set.is_some() && (shows == set || told == set);
    before.filter(|_| still_theirs || shows == before || above.is_some())
}

/// The fields of `after` that weren't so before.
fn changes(before: &Want, after: &Want) -> Want {
    Want {
        on: after.on.filter(|_| after.on != before.on),
        brightness: after.brightness.filter(|_| after.brightness != before.brightness),
        tone: after.tone.filter(|_| after.tone != before.tone),
    }
}

fn by_rules(control: &Control, device: &DeviceId) -> Want {
    let outcome = control.outcome(device);
    let rule = |by: &Source| matches!(by, Source::Rule(_));
    Want {
        on: outcome.on.filter(|won| rule(won.by)).map(|won| won.value),
        brightness: outcome.brightness.filter(|won| rule(won.by)).map(|won| won.value),
        tone: outcome.tone.filter(|won| rule(won.by)).map(|won| won.value),
    }
}

/// What the lamp says now, if it is a change and not ours. Its first words only say how it is.
fn other<T: Copy + PartialEq>(new: Option<T>, old: Option<T>, told: Option<T>) -> Option<T> {
    new.filter(|_| old.is_some() && old != new && told != new)
}

/// A lamp that names a colour and a white shows the colour: the white is what it remembers.
pub(crate) fn want(light: &LightState) -> Want {
    let tone = light.color.map(Tone::Color).or(light.kelvin.map(Tone::White));
    Want { on: light.on, brightness: light.brightness, tone }
}

fn wanted(control: &Control, device: &DeviceId) -> Want {
    let outcome = control.outcome(device);
    Want {
        on: outcome.on.map(|won| won.value),
        brightness: outcome.brightness.map(|won| won.value),
        tone: outcome.tone.map(|won| won.value),
    }
}

/// What it matches, when nobody stronger wants another colour.
fn follows(wanted: &Want) -> Option<Follows> {
    match wanted.tone {
        Some(Tone::FollowPc(follows)) => Some(follows),
        _ => None,
    }
}

fn look_alike(a: Rgb, b: Rgb) -> bool {
    a.r.abs_diff(b.r) <= SAME_COLOR && a.g.abs_diff(b.g) <= SAME_COLOR && a.b.abs_diff(b.b) <= SAME_COLOR
}

pub(crate) fn shown(want: &Want) -> LightState {
    let (color, kelvin) = match want.tone {
        Some(Tone::Color(color)) => (Some(color), None),
        Some(Tone::White(kelvin)) => (None, Some(kelvin)),
        // No colour of its own: see [`Known::now`].
        Some(Tone::FollowPc(_)) | None => (None, None),
    };
    LightState { on: want.on, brightness: want.brightness, color, kelvin }
}

fn health(state: HealthState) -> Health {
    match state {
        HealthState::Online => Health::Online,
        HealthState::Slow => Health::Slow,
        HealthState::Offline => Health::Offline,
        HealthState::NeedsSetup => Health::NeedsSetup,
        HealthState::Unsupported => Health::Unsupported,
    }
}

fn gone() -> RpcError {
    RpcError::new(code::OFFLINE, "That device isn't there any more.")
}

#[cfg(test)]
mod tests;
