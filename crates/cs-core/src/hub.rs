//! Every device we know, what it shows, what it should show, and who asked for that. No I/O and no clock.
//!
//! A lamp has at most one change on its way. While that one runs, newer wishes only change what the lamp should show
//! in the end. So dragging a slider sends a lamp as many steps as it can take, and always the last one.
//!
//! A lamp that was away, or the core itself, reads before it writes: what was changed meanwhile counts as by hand and
//! stays. Only what the lamp never got is sent.

use std::collections::BTreeMap;
use std::time::Duration;

use cs_ipc::core::{self as wire, By, Health, PluginState, Scene, SceneLamps, SeenRule, Skipped, Snapshot};
use cs_ipc::history::{DeviceReading, Series};
use cs_ipc::rpc::RpcError;
use cs_model::control::{Control, Moment, Source, Tier, Tone, Until, Want};
use cs_model::{Appliance, Battery, CapabilityKind, DeviceId, LightSet, LightState, Network, PluginId, Pointer, Switch, Zones};
use cs_plugin_host::{Event, State};
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::HealthState;

use crate::connectors::Seen;
use crate::rules::overlay;
use crate::standing::{self, Left, Saved, Unused};

/// A lamp that shows something else this soon after our own change is still busy with ours: it fades, or it answers late.
const SETTLES_WITHIN: Duration = Duration::from_secs(5);
/// How long a change waits that the plugin had no room for.
const TRY_AGAIN_AFTER: Duration = Duration::from_millis(250);
/// How long a lamp that is back has to say what it shows, before it is told everything without that.
const FIRST_WORDS: Duration = Duration::from_secs(5);
/// A lamp that goes and comes again within this waits for the rest of it, so one that flaps isn't flooded.
const CALM: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct Hub {
    control: Control,
    plugins: BTreeMap<PluginId, Plugin>,
    devices: BTreeMap<DeviceId, Known>,
    /// What lamps that aren't known right now showed, from before a restart or a removal.
    left: BTreeMap<DeviceId, Left>,
    unused: Unused,
    lights: Option<wire::Lights>,
    /// Part of `lights`, but it follows the devices, so it comes on its own.
    offered: Vec<wire::Connector>,
    scenes: Vec<Scene>,
    rules: Vec<SeenRule>,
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
    sent: Sent,
    /// A change is on its way.
    busy: bool,
    not_before: Moment,
    /// It was away, and came back or will.
    gone: bool,
    /// `shows` is from before it was away, so what it says next is compared with that.
    stale: bool,
    /// It is back, and until then we wait for it to say what it shows.
    back: Option<Moment>,
    /// We stopped waiting for that. Its next words only say how it is: `shows` is too old to see a change in them.
    silent: bool,
    /// The last time it came back without having to wait.
    came: Option<Moment>,
}

#[derive(Debug, Default)]
struct Sent {
    on: Option<Moment>,
    brightness: Option<Moment>,
    tone: Option<Moment>,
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

    /// What the devices that answer say about themselves in numbers. What one said before it went away is old, and what
    /// was never said is left out.
    pub fn readings(&self) -> impl Iterator<Item = (Series, f64)> {
        let here = self.devices.iter().filter(|(_, known)| matches!(known.health, Health::Online | Health::Slow));
        here.flat_map(|(device, known)| {
            let all = [
                (DeviceReading::Battery, known.battery.and_then(|b| b.percent()).map(f64::from)),
                (DeviceReading::Watts, known.switch.and_then(Switch::watts).map(f64::from)),
                (DeviceReading::PlugCelsius, known.switch.and_then(Switch::celsius).map(f64::from)),
                (DeviceReading::Signal, known.network.as_ref().and_then(Network::score).map(f64::from)),
                (DeviceReading::Clients, known.network.as_ref().and_then(|n| n.devices).map(f64::from)),
            ];
            let said = all.into_iter().filter_map(|(reading, value)| Some((reading, value?)));
            said.map(move |(reading, value)| (Series::Device { device: device.clone(), reading }, value))
        })
    }

    /// The user changes a light.
    pub fn set(&mut self, device: &DeviceId, set: &LightSet) -> Result<(), RpcError> {
        let Some(known) = self.devices.get(device) else { return Err(gone()) };
        if !known.capabilities.contains(&CapabilityKind::Light) {
            return Err(RpcError::new(code::NOT_ALLOWED, "This device has no light."));
        }
        self.control.ask(device.clone(), want(set.get()), Source::App, Until::GiveBack);
        self.hurry(device);
        self.changed = true;
        Ok(())
    }

    /// A person doesn't wait for a lamp to calm down.
    fn hurry(&mut self, device: &DeviceId) {
        if let Some(known) = self.devices.get_mut(device) {
            known.not_before = Moment::ZERO;
        }
    }

    /// Before any device: who was in control, and what the lamps showed.
    pub fn restore(&mut self, saved: Saved) {
        self.control = Control::restore(saved.wishes, saved.scene_rule);
        (self.left, self.unused) = (saved.lamps, saved.unused);
        self.changed = true;
    }

    /// What `control.json` holds now.
    pub fn kept(&self) -> serde_json::Value {
        let known = self.devices.iter().filter(|(_, known)| known.shows != LightState::default());
        let known = known.map(|(id, known)| (id, known.left()));
        let others = self.left.iter().map(|(id, left)| (id, left.clone()));
        standing::write(self.control.standing(), self.control.scene_rule(), known.chain(others), &self.unused)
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

    /// The rules are done with this lamp. Under everything else it has what it had before them. False when it doesn't
    /// answer, or is no lamp: then it has to wait.
    pub fn rest_on(&mut self, device: &DeviceId, state: &LightState) -> bool {
        let here = |known: &Known| matches!(known.health, Health::Online | Health::Slow);
        if !self.devices.get(device).is_some_and(|known| known.is_lamp() && known.heard && here(known)) {
            return false;
        }
        // Only where nobody else asks. Under a scene or a hand it would come out later, as something old.
        let outcome = self.control.outcome(device);
        let claimed = |by: &Source| *by != Source::Default;
        let mut want = want(state);
        want.on = want.on.filter(|_| !outcome.on.is_some_and(|won| claimed(won.by)));
        want.brightness = want.brightness.filter(|_| !outcome.brightness.is_some_and(|won| claimed(won.by)));
        want.tone = want.tone.filter(|_| !outcome.tone.is_some_and(|won| claimed(won.by)));
        self.control.ask(device.clone(), want, Source::Default, Until::SourceEnds);
        self.changed = true;
        true
    }

    /// The user picks a scene. Only lamps that are there now get its wishes, so none is changed by it later. A plug or
    /// an appliance is never touched, also when it has a light. Says what was left out.
    pub fn start_scene(&mut self, name: &str, lamps: &SceneLamps) -> Vec<Skipped> {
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
        for (id, _) in &wants {
            self.hurry(id);
        }
        self.control.pick_scene(name, wants);
        self.changed = true;
        skipped
    }

    /// The scene, or whatever else is below the user's own change, shows again.
    pub fn give_back(&mut self, device: &DeviceId) -> Result<(), RpcError> {
        if !self.devices.contains_key(device) {
            return Err(gone());
        }
        self.changed |= self.control.give_back(device);
        self.unused.forget(device);
        self.hurry(device);
        Ok(())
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
            if matches!(known.health, Health::Online | Health::Slow) {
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
                let left = &mut self.left;
                let known = self.devices.entry(device.clone()).or_insert_with(|| {
                    let left = left.remove(&device);
                    let stale = left.is_some();
                    let Left { shows, told } = left.unwrap_or_default();
                    Known {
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
                        sent: Sent::default(),
                        busy: false,
                        not_before: Moment::ZERO,
                        gone: false,
                        stale,
                        back: None,
                        silent: false,
                        came: None,
                    }
                });
                (known.name, known.model, known.capabilities) = (name, model, capabilities);
                // An update of its plugin can tell us that a lamp is a plug or an appliance. What was asked of the lamp
                // would go out once it answers again. What the user sets from now on stays.
                if !known.is_lamp() && !was_more {
                    self.control.forget(&device);
                }
            }
            Event::Removed(device) => {
                if let Some(known) = self.devices.remove(&device)
                    && known.shows != LightState::default()
                {
                    self.left.insert(device, known.left());
                }
            }
            Event::Health { device, state, reason } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                let was_here = matches!(known.health, Health::Online | Health::Slow);
                (known.health, known.reason) = (health(state), reason);
                match (was_here, matches!(known.health, Health::Online | Health::Slow)) {
                    (true, false) => known.leaves(),
                    (false, true) => known.returns(now),
                    _ => {}
                }
            }
            Event::Light { device, state } => {
                let Some(known) = self.devices.get_mut(&device) else { return };
                known.heard = true;
                let by_hand = if known.stale {
                    known.hears_again(&state, &wanted(&self.control, &device))
                } else {
                    known.hears(&state, now)
                };
                if by_hand != Want::default() {
                    self.control.ask(device, by_hand, Source::Outside, Until::GiveBack);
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
            let ready = !known.busy && now >= known.not_before && matches!(known.health, Health::Online | Health::Slow);
            if !ready {
                continue;
            }
            if let Some(until) = known.back {
                if now < until {
                    continue;
                }
                known.says_nothing();
            }
            let Some(set) = known.missing(&wanted(&self.control, device)) else { continue };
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
        // After an error, the same change isn't sent again by itself: a lamp that says no would hear it forever. When
        // the lamp was only away, what it turns out not to show is sent once it is back.
    }

    /// When [`Hub::next_change`] may have something new although nothing happened.
    pub fn wake_at(&self, now: Moment) -> Option<Moment> {
        self.devices.values().flat_map(|d| [Some(d.not_before), d.back]).flatten().filter(|at| *at > now).min()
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
            wire::Device {
                id: id.clone(),
                name: known.name.clone(),
                model: known.model.clone(),
                capabilities: known.capabilities.clone(),
                health: known.health,
                reason: known.reason.clone(),
                // What is left from before a restart isn't what the lamp says now.
                light: if known.heard { known.shows.clone() } else { LightState::default() },
                wanted: shown(&wanted(&self.control, id)),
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
        let (scenes, rules) = (self.scenes.clone(), self.rules.clone());
        Snapshot { devices: devices.collect(), plugins: plugins.collect(), lights, scenes, rules }
    }
}

fn says_something(set: &LightSet) -> bool {
    *set.get() != LightState::default()
}

impl Known {
    /// A scene may set it. Anything that can also be a plug or an appliance is not for scenes.
    fn is_lamp(&self) -> bool {
        let has = |kind| self.capabilities.contains(&kind);
        has(CapabilityKind::Light) && !has(CapabilityKind::Switch) && !has(CapabilityKind::Appliance)
    }

    fn left(&self) -> Left {
        Left { shows: self.shows.clone(), told: self.told.clone() }
    }

    fn leaves(&mut self) {
        (self.gone, self.stale, self.back, self.silent) = (true, true, None, false);
    }

    fn returns(&mut self, now: Moment) {
        if std::mem::take(&mut self.gone) {
            match self.came {
                Some(came) if now < came + CALM => self.not_before = came + CALM,
                _ => self.came = Some(now),
            }
        }
        // Without stale, it has spoken already, or it is new.
        if !self.stale {
            return;
        }
        self.sent = Sent::default();
        if self.shows == LightState::default() {
            self.says_nothing();
        } else {
            self.back = Some(now + FIRST_WORDS);
        }
    }

    /// Nothing to go by, so it is told everything.
    fn says_nothing(&mut self) {
        (self.told, self.stale, self.back, self.silent) = (LightState::default(), false, None, true);
    }

    /// The first words after it was away. Returns what somebody changed meanwhile.
    fn hears_again(&mut self, state: &LightState, wanted: &Want) -> Want {
        let (new, left, told) = (want(state), want(&self.shows), want(&self.told));
        // A lamp that is off keeps what it had, and may say anything about it.
        let lit = state.on != Some(false);
        let by_hand = Want {
            on: elsewhere(new.on, left.on, told.on, wanted.on, |a, b| a == b),
            brightness: elsewhere(new.brightness, left.brightness, told.brightness, wanted.brightness, |a, b| {
                a.get().abs_diff(b.get()) <= 1
            })
            .filter(|_| lit),
            tone: elsewhere(new.tone, left.tone, told.tone, wanted.tone, same_tone).filter(|_| lit),
        };
        (self.shows, self.stale, self.back) = (state.clone(), false, None);
        // From here on it has been told what it shows, so only the rest of what it should show goes out.
        self.remember(state);
        by_hand
    }

    /// Takes what the lamp says, and returns what somebody else changed.
    fn hears(&mut self, state: &LightState, now: Moment) -> Want {
        if std::mem::take(&mut self.silent) {
            self.shows = state.clone();
            return Want::default();
        }
        let quiet = |sent: Option<Moment>| !self.busy && sent.is_none_or(|at| now.saturating_sub(at) >= SETTLES_WITHIN);
        let (new, old, told) = (want(state), want(&self.shows), want(&self.told));
        let on = other(new.on, old.on, told.on).filter(|_| quiet(self.sent.on));
        let brightness = other(new.brightness, old.brightness, told.brightness).filter(|_| quiet(self.sent.brightness));
        let tone = other(new.tone, old.tone, told.tone).filter(|_| quiet(self.sent.tone));
        self.shows = state.clone();
        let by_hand = Want { on, brightness, tone };
        // It shows this already, so nobody has to tell it.
        self.remember(&shown(&by_hand));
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

/// What the lamp says now, if it is a change and not ours. Its first words only say how it is.
fn other<T: Copy + PartialEq>(new: Option<T>, old: Option<T>, told: Option<T>) -> Option<T> {
    new.filter(|_| old.is_some() && old != new && told != new)
}

/// Changed while the lamp was away: it isn't what it showed, was told or should show. What it never got is still
/// owed to it, and that goes first: nobody can tell which of the two is newer.
fn elsewhere<T: Copy>(
    new: Option<T>,
    left: Option<T>,
    told: Option<T>,
    wanted: Option<T>,
    same: impl Fn(T, T) -> bool,
) -> Option<T> {
    let (new, left) = (new?, left?);
    let owed = wanted.is_some_and(|wanted| told.is_none_or(|told| !same(wanted, told)));
    let ours = [Some(left), told, wanted].into_iter().flatten().any(|old| same(new, old));
    (!owed && !ours).then_some(new)
}

/// Lamps round a white to what they can do.
fn same_tone(a: Tone, b: Tone) -> bool {
    match (a, b) {
        (Tone::White(a), Tone::White(b)) => a.get().abs_diff(b.get()) <= 50,
        _ => a == b,
    }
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

pub(crate) fn shown(want: &Want) -> LightState {
    let (color, kelvin) = match want.tone {
        Some(Tone::Color(color)) => (Some(color), None),
        Some(Tone::White(kelvin)) => (None, Some(kelvin)),
        // Comes with the lights of the PC. Until then the lamp keeps its colour.
        Some(Tone::FollowPc) | None => (None, None),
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
