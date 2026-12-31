//! The Devices page: what stands in the room, and what the panel beside it says about each thing.

use cs_ipc::core::{self as wire, Ask, LampMatch, LightPart};
use cs_model::control::Follows;
use cs_model::{CapabilityKind, DeviceId, Half, LightSet, LightState, Phase, Place, PluginId};

use crate::health::{self, Service};
use crate::lighting::{self, PART_NAMES, PARTS};
use crate::room::Thing;
use crate::scene::Rgb;
use crate::state::{Appliance, Lamp, Router, State};
use crate::view::{Icon, NO_READING, Row, degrees, fans};

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub thing: Thing,
    pub row: Row,
    /// The colours of its lights, in the order its pictures have them.
    pub colours: Vec<Rgb>,
    pub panel: Panel,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Panel {
    /// The line under the name.
    pub says: String,
    pub lines: Vec<(&'static str, String)>,
    /// The one large number, with its unit.
    pub big: Option<(String, &'static str)>,
    /// 0 to 5, for a signal.
    pub bars: Option<i32>,
    /// What this page can't do, and why.
    pub note: &'static str,
    pub source: &'static str,
    pub lamp: Option<LampPanel>,
    /// The plug that "Turn off" is offered for.
    pub plug: Option<DeviceId>,
    /// Who set it, as the core knows it. Empty for what the core doesn't know.
    pub set_by: String,
    /// The device that "Give back" is offered for.
    pub give_back: Option<DeviceId>,
    /// The stopped plugin that "Retry" turns on again.
    pub retry: Option<PluginId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LampPanel {
    pub which: Which,
    pub on: bool,
    pub brightness: f64,
    pub colour: Rgb,
    pub matches_pc: bool,
    pub can_match: bool,
    /// What of the PC it follows, as the core has it.
    pub follows: Option<Follows>,
    /// What it can follow. Empty for a lamp of today's service: that one only knows the whole PC.
    pub choices: Vec<Follows>,
}

/// As the page Lighting names the parts.
pub fn name_of(follows: Follows) -> &'static str {
    match follows {
        Follows::Pc => "Whole PC",
        Follows::Part(part) => {
            let at = PARTS.iter().position(|known| lighting::named(*known) == part);
            at.map_or("One part", |at| PART_NAMES[at])
        }
    }
}

/// The whole PC, and each part that has colours to follow. One it follows already is there too, also while it's gone.
fn to_follow(state: &State, now: Option<Follows>) -> Vec<Follows> {
    let lights = state.core.iter().filter_map(|core| core.lights.as_ref()).filter(|lights| lights.on);
    let there: Vec<LightPart> =
        lights.flat_map(|l| l.parts.iter().filter(|part| !l.left_alone.contains(part))).copied().collect();
    let parts = PARTS.into_iter().map(|part| Follows::Part(lighting::named(part)));
    let parts = parts.filter(|part| now == Some(*part) || matches!(part, Follows::Part(part) if there.contains(part)));
    let parts: Vec<Follows> = parts.collect();
    if parts.is_empty() && now.is_none() { Vec::new() } else { [Follows::Pc].into_iter().chain(parts).collect() }
}

/// Who has the lamp, and how they call it.
#[derive(Debug, Clone, PartialEq)]
pub enum Which {
    /// Today's service, by its place in the state's list.
    Service(usize),
    Core(DeviceId),
}

/// Everything in the room from left to right, with the PC beside the first lamp.
pub fn all(state: &State) -> Vec<Device> {
    let mut all = in_the_room(state);
    all.insert(usize::from(all.first().is_some_and(|d| d.thing == Thing::Globe)), finish(pc(state), state));
    all
}

/// What holds for every thing: old news says so, and a window that may only look offers nothing.
fn finish(mut shown: Device, state: &State) -> Device {
    if state.read_only.is_some() {
        (shown.panel.lamp, shown.panel.plug, shown.panel.retry) = (None, None, None);
        shown.panel.note = "Controls are off here. The message above says why.";
    }
    // Plugins have a pipe of their own, and theirs stay as they are.
    let todays = matches!(shown.panel.source, TODAYS_APP | BUILT_IN);
    if let Some(seen) = health::last_seen(state).filter(|_| todays) {
        (shown.row.value, shown.row.trouble, shown.row.dim) = (seen.clone(), false, true);
        (shown.panel.says, shown.panel.lamp) = (seen, None);
        shown.colours.iter_mut().for_each(|c| *c = c.dimmed(0.35));
    }
    shown
}

/// A plugin that stopped leaves its device behind, without readings.
fn stopped(mut shown: Device, device: &wire::Device, state: &State) -> Device {
    let mut plugins = state.core.iter().flat_map(|core| &core.plugins);
    let Some(plugin) = plugins.find(|p| p.id == *device.id.plugin()) else { return shown };
    let (value, says) = match plugin.state {
        wire::PluginState::GaveUp => ("Stopped", "Its plugin failed too often, so it was turned off."),
        wire::PluginState::Restarting => ("Starting again", "Its plugin stopped and is starting again."),
        wire::PluginState::Off => ("Turned off", "Its plugin is turned off. Turn it on under Plugins."),
        wire::PluginState::Running | wire::PluginState::Starting => return shown,
    };
    let trouble = plugin.state != wire::PluginState::Off;
    (shown.row.value, shown.row.note, shown.row.trouble, shown.row.dim) = (value.into(), says.into(), trouble, true);
    shown.colours.iter_mut().for_each(|c| *c = Rgb::DARK);
    let retry = (plugin.state == wire::PluginState::GaveUp).then(|| plugin.id.clone());
    shown.panel = Panel { says: says.into(), source: shown.panel.source, retry, ..Panel::default() };
    shown
}

pub fn in_the_room(state: &State) -> Vec<Device> {
    let mut plugged: Vec<&wire::Device> = Vec::new();
    for lamp in state.core.iter().flat_map(|core| &core.devices).filter(|d| is_lamp(d)) {
        // Yeelight and Mi Home can both know the same bulb. One of them is enough, and best the one that reaches it.
        match plugged.iter_mut().find(|other| number(other).is_some() && number(other) == number(lamp)) {
            Some(other) if !is_here(other) && is_here(lamp) => *other = lamp,
            Some(_) => {}
            None => plugged.push(lamp),
        }
    }
    let mut lamps = Vec::new();
    let mut taken = Vec::new();
    for (i, lamp) in state.lamps.iter().flatten().enumerate() {
        // The same bulb through a plugin counts first, because that one can be changed from here.
        match plugged.iter().find(|d| is_same(d, lamp) && is_here(d)) {
            Some(device) => {
                taken.push(&device.id);
                lamps.push((plugin_lamp(device), lamp.name.clone(), Which::Core(device.id.clone())));
            }
            None => {
                taken.extend(plugged.iter().filter(|d| is_same(d, lamp)).map(|d| &d.id));
                lamps.push((lamp.clone(), None, Which::Service(i)));
            }
        }
    }
    let new = plugged.iter().filter(|d| !taken.contains(&&d.id));
    lamps.extend(new.map(|d| (plugin_lamp(d), None, Which::Core(d.id.clone()))));
    let lamps = lamps.into_iter().enumerate().map(|(i, (shown, name, which))| {
        let from = match &which {
            Which::Core(id) => plugged.iter().find(|d| d.id == *id),
            Which::Service(_) => None,
        };
        let mut device = lamp(i, &shown, which);
        device.row.name = name.filter(|n| !n.is_empty()).unwrap_or(device.row.name);
        match from {
            Some(from) => {
                if let Some(lamp) = &mut device.panel.lamp {
                    (lamp.follows, lamp.choices) = (from.follows, to_follow(state, from.follows));
                    lamp.can_match = !lamp.choices.is_empty();
                }
                stopped(hold_back(says_who(device, from), from, reading(&from.light)), from, state)
            }
            None => device,
        }
    });
    let router = the_router(state);
    let all = lamps.chain(appliances(state)).chain(router).chain(plugs(state));
    all.map(|device| finish(device, state)).collect()
}

/// Only plugins know plugs. One that is also a lamp or a fryer is shown as that.
fn plugs(state: &State) -> impl Iterator<Item = Device> {
    let devices = state.core.iter().flat_map(|core| &core.devices);
    devices
        .filter(|d| d.capabilities.contains(&CapabilityKind::Switch))
        .filter(|d| !is_lamp(d) && !d.capabilities.contains(&CapabilityKind::Appliance))
        .map(move |d| stopped(plug(d), d, state))
}

fn plug(device: &wire::Device) -> Device {
    let here = is_here(device);
    // What it said before it went away may not be true any more.
    let state = device.switch.filter(|_| here).unwrap_or_default();
    let words = match state.on {
        _ if !here => "Not responding",
        Some(true) => "On",
        Some(false) => "Off",
        None => "Connected",
    };
    let value = match state.watts() {
        Some(watts) if state.on != Some(false) => format!("{watts} W"),
        _ => words.into(),
    };
    let shown = Device {
        thing: Thing::Box,
        row: Row {
            icon: Icon::Plug,
            name: device.name.clone(),
            note: String::new(),
            value,
            colour: Rgb::DARK,
            trouble: !here,
            dim: false,
        },
        colours: vec![if here { READY } else { Rgb::DARK }],
        panel: Panel {
            says: device.reason.clone().filter(|_| !here).unwrap_or_else(|| words.into()),
            lines: state.celsius().map(|c| ("Plug temperature", format!("{c} °C"))).into_iter().collect(),
            big: state.watts().map(|watts| (watts.to_string(), "watts")),
            note: "Control Spawn can turn it off, never on.",
            source: "Through a plugin",
            plug: (here && state.on != Some(false)).then(|| device.id.clone()),
            ..Panel::default()
        },
    };
    hold_back(says_who(shown, device), device, NOT_SUPPORTED.into())
}

/// Ours when a plugin reads one of the same name, or when nobody else does.
fn appliances(state: &State) -> Vec<Device> {
    let ours = state.core.iter().flat_map(|core| &core.devices).filter(|d| d.capabilities.contains(&CapabilityKind::Appliance));
    let todays = state.appliances.iter().flatten();
    let fryer = |name: &str| name.to_lowercase().contains("fryer");
    let mut shown: Vec<Device> = Vec::new();
    let mut taken = 0;
    for device in ours {
        // Today's app doesn't say which device it means, but nobody has two fryers.
        let same = todays.clone().any(|a| fryer(&a.name) && fryer(&device.name));
        if same && !is_here(device) {
            continue;
        }
        taken += usize::from(same);
        shown.push(stopped(plugin_appliance(device), device, state));
    }
    shown.extend(todays.filter(|a| taken == 0 || !fryer(&a.name)).map(|a| appliance(a, TODAYS_APP)));
    shown
}

fn plugin_appliance(device: &wire::Device) -> Device {
    let state = device.appliance.unwrap_or_default();
    let status = match state.phase {
        Phase::Idle => "Idle",
        Phase::Scheduled => "Starts later",
        Phase::Preheating => "Heating up",
        Phase::Cooking => "Cooking",
        Phase::Paused => "Paused",
        Phase::Done => "Done",
        Phase::Fault => "Something is wrong with it",
        Phase::Unknown => "Connected",
    };
    let warning = if is_here(device) {
        state.turn_food.then(|| "Turn the food now".into())
    } else {
        Some(device.reason.clone().unwrap_or_else(|| "Not responding".into()))
    };
    let shown = Appliance {
        name: device.name.clone(),
        connected: is_here(device),
        status: status.into(),
        temperature: None,
        target_temperature: state.set_to_celsius().map(f64::from),
        remaining_minutes: state.minutes_left().map(f64::from),
        warning,
    };
    hold_back(says_who(appliance(&shown, PLUGIN), device), device, NOT_SUPPORTED.into())
}

/// Through the plugin when that reads it, or when nobody else does.
fn the_router(state: &State) -> Option<Device> {
    let ours = state.core.iter().flat_map(|core| &core.devices).find(|d| d.capabilities.contains(&CapabilityKind::Network));
    let todays = state.router.as_ref().map(|r| router(r, state, TODAYS_APP));
    let Some(ours) = ours.filter(|d| is_here(d) || todays.is_none()) else { return todays };
    let network = ours.network.clone().unwrap_or_default();
    let read = Router {
        connected: is_here(ours),
        network: network.name().map(Into::into),
        score: network.score().map(Into::into),
        bars: network.bars().map(Into::into),
        ping_ms: None,
    };
    let mut device = says_who(router(&read, state, PLUGIN), ours);
    device.row.name.clone_from(&ours.name);
    let panel = &mut device.panel;
    if !read.connected {
        panel.says = ours.reason.clone().unwrap_or_else(|| "Not responding".into());
        if ours.health == wire::Health::NeedsSetup {
            device.row.value = "Needs setup".into();
        }
        return Some(stopped(hold_back(device, ours, NOT_SUPPORTED.into()), ours, state));
    }
    if network.connected == Some(false) {
        (panel.says, device.row.value) = ("No connection to the internet".into(), "No internet".into());
    }
    // The plugin doesn't measure it.
    panel.lines.retain(|(name, _)| *name != "Response time");
    panel.lines.extend(network.devices.map(|count| ("Devices using it", count.to_string())));
    Some(stopped(device, ours, state))
}

/// What stands on the desk. Only plugins know such things.
pub fn on_the_desk(state: &State) -> Vec<Device> {
    let desk = Place::Devices(Half::Desk);
    let plugged = state.core.iter().flat_map(|core| &core.devices);
    let here = plugged.filter(|d| Place::of(&d.capabilities, d.zones.as_ref().map(|z| z.part), true) == desk);
    here.map(|d| finish(stopped(hold_back(says_who(gear(d), d), d, NOT_SUPPORTED.into()), d, state), state)).collect()
}

fn pc(state: &State) -> Device {
    let running = state.automations.as_ref().and_then(|a| a.scene.clone());
    let (radiator, case, pump) = fans(&state.fans);
    let speeds = [("Radiator fans", radiator), ("Case fans", case), ("Pump", pump)];
    let read = |t: Option<f64>| Some(degrees(t)).filter(|words| words != "–").unwrap_or_else(|| NO_READING.into());
    let mut lines = vec![("Processor", read(state.system.cpu_temp)), ("Graphics", read(state.system.gpu_temp))];
    lines.extend(speeds.into_iter().filter(|(_, speed)| !speed.is_empty()));
    let mut shown = Device {
        thing: Thing::Pc,
        row: Row {
            icon: Icon::Pc,
            name: "Your PC".into(),
            note: String::new(),
            value: running.clone().unwrap_or_else(|| read(state.system.cpu_temp)),
            colour: Rgb::DARK,
            trouble: false,
            dim: false,
        },
        colours: lighting::colours(state).to_vec(),
        panel: Panel {
            says: running.map_or("Connected".into(), |scene| format!("{scene} scene")),
            lines,
            source: BUILT_IN,
            ..Panel::default()
        },
    };
    if matches!(state.service, Service::Absent | Service::Differs) {
        (shown.row.value, shown.row.dim) = ("Not known".into(), true);
        (shown.panel.says, shown.panel.lines) = ("We can't check your PC from here".into(), Vec::new());
    }
    shown
}

const TODAYS_APP: &str = "Through today's app";
const PLUGIN: &str = "Through a plugin";
const BUILT_IN: &str = "Built in, no plugin needed";

fn is_lamp(device: &wire::Device) -> bool {
    device.capabilities.contains(&CapabilityKind::Light)
}

/// False for one that can also cut the power or heat. It has its lamp's controls on its page, but the search and the undo
/// have to leave it alone.
pub fn only_a_lamp(state: &State, which: &Which) -> bool {
    let Which::Core(id) = which else { return true };
    let known = state.core.iter().flat_map(|core| &core.devices).find(|device| device.id == *id);
    known.is_some_and(|device| {
        let more = [CapabilityKind::Switch, CapabilityKind::Appliance];
        is_lamp(device) && !more.iter().any(|kind| device.capabilities.contains(kind))
    })
}

fn is_here(device: &wire::Device) -> bool {
    matches!(device.health, wire::Health::Online | wire::Health::Slow)
}

const NOT_SUPPORTED: &str = "Not supported";

/// It answers, but this version can't use it, or not all of it, and its plugin says why.
fn held_back(device: &wire::Device) -> Option<&str> {
    device.reason.as_deref().filter(|_| device.health == wire::Health::Unsupported)
}

/// Such a thing gives its real reason, and offers nothing that would do nothing.
fn hold_back(mut shown: Device, device: &wire::Device, value: String) -> Device {
    if let Some(why) = held_back(device) {
        shown.row.value = value;
        shown.row.note = why.into();
        shown.row.trouble = false;
        shown.panel = Panel { says: why.into(), source: shown.panel.source, ..Panel::default() };
    }
    shown
}

/// Who set it, and whether there is something of the user's to give back.
fn says_who(mut shown: Device, device: &wire::Device) -> Device {
    shown.panel.set_by = match &device.by {
        None | Some(wire::By::Default) => "Set by nobody".into(),
        Some(wire::By::App) => "Set by you".into(),
        Some(wire::By::Outside) => "Set by you, outside Control Spawn".into(),
        Some(wire::By::Scene(name)) => format!("Set by the {name} scene"),
        Some(wire::By::Rule(_)) => "Set by a rule".into(),
        Some(wire::By::Agent(_)) => "Set by a helper".into(),
        Some(wire::By::Alert(_)) => "Set by an alert".into(),
    };
    shown.panel.give_back = device.by_hand.then(|| device.id.clone());
    shown
}

/// What a lamp that is only read says it shows.
fn reading(light: &LightState) -> String {
    match (light.on, light.brightness) {
        (Some(false), _) => "Off".into(),
        (Some(true), Some(brightness)) => format!("{}%", brightness.get()),
        (Some(true), None) => "On".into(),
        (None, _) => NO_READING.into(),
    }
}

/// Yeelight's own name for a bulb is Xiaomi's number for it, in hexadecimal. If a bulb ever breaks that, it only shows
/// up twice.
fn is_same(device: &wire::Device, lamp: &Lamp) -> bool {
    number(device).is_some_and(|number| Some(number) == lamp.device_id)
}

fn number(device: &wire::Device) -> Option<u32> {
    device.id.local().strip_prefix("0x").and_then(|hex| u32::from_str_radix(hex, 16).ok())
}

/// What the user wants counts before what the lamp says: the lamp needs a second to say it, and a slider shouldn't
/// jump back.
fn plugin_lamp(device: &wire::Device) -> Lamp {
    let read_only = held_back(device).is_some();
    // What was asked of a lamp that is only read never reached it.
    let unasked = LightState::default();
    let (wanted, light) = (if read_only { &unasked } else { &device.wanted }, &device.light);
    let tone = if wanted.color.is_some() || wanted.kelvin.is_some() { wanted } else { light };
    Lamp {
        model: device.model.clone().unwrap_or_else(|| "Lamp".into()),
        name: Some(device.name.clone()),
        connected: is_here(device) || read_only,
        on: wanted.on.or(light.on).unwrap_or(false),
        brightness: wanted.brightness.or(light.brightness).map_or(100, |b| i32::from(b.get())),
        color: tone.color.map(|c| c.to_string()).unwrap_or_default(),
        follow: if device.follows.is_some() && !read_only { "pc" } else { "own" }.into(),
        kelvin: tone.kelvin.map(|k| i32::from(k.get())),
        device_id: None,
    }
}

fn lamp(index: usize, lamp: &Lamp, which: Which) -> Device {
    let lit = lamp.connected && lamp.on;
    let colour = lamp.kelvin.map(white).or_else(|| Rgb::parse(&lamp.color)).unwrap_or(Rgb::WARM);
    let value = match (lamp.connected, lamp.on) {
        (false, _) => "Not responding".into(),
        (true, false) => "Off".into(),
        (true, true) => format!("{}%", lamp.brightness),
    };
    Device {
        // Two shapes in turn, so two lamps can be told apart.
        thing: if index % 2 == 0 { Thing::Globe } else { Thing::Stem },
        row: Row {
            icon: Icon::Lamp,
            name: lamp.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| lamp.model.clone()),
            note: if lamp.matches_pc() { "Matches the PC".into() } else { "Own colour".into() },
            value: value.clone(),
            colour: if lit { colour } else { Rgb::DARK },
            trouble: !lamp.connected,
            dim: false,
        },
        // A dim lamp still looks lit: the eye sees far more than half at 10%. The middle of the ball is almost white.
        colours: if lit {
            let shown = 0.7 + 0.3 * f64::from(lamp.brightness) / 100.0;
            vec![colour.dimmed(shown), colour.towards(Rgb(255, 255, 255), 0.45).dimmed(shown)]
        } else {
            vec![Rgb::DARK; 2]
        },
        panel: Panel {
            says: if lamp.connected { "Connected".into() } else { value },
            note: if lamp.connected { "" } else { "Check that the lamp has power. It comes back by itself." },
            source: match which {
                Which::Service(_) => TODAYS_APP,
                Which::Core(_) => PLUGIN,
            },
            lamp: lamp.connected.then(|| LampPanel {
                can_match: matches!(which, Which::Service(_)),
                which,
                on: lamp.on,
                brightness: f64::from(lamp.brightness) / 100.0,
                colour,
                matches_pc: lamp.matches_pc(),
                follows: None,
                choices: Vec::new(),
            }),
            ..Panel::default()
        },
    }
}

/// From here on it is time to look for the cable.
const LOW_BATTERY: u8 = 15;

fn gear(device: &wire::Device) -> Device {
    let here = is_here(device);
    let mouse = device.capabilities.contains(&CapabilityKind::Pointer);
    let percent = device.battery.and_then(|b| b.percent());
    let charging = device.battery.and_then(|b| b.charging) == Some(true);
    let away = || device.reason.clone().unwrap_or_else(|| "Not responding".into());
    let lines = [
        ("Speed", device.pointer.and_then(|p| p.dpi()).map(|dpi| format!("{dpi} DPI"))),
        ("Updates", device.pointer.and_then(|p| p.rate_hz()).map(|hz| format!("{hz} per second"))),
        ("Lights", device.zones.as_ref().map(|z| z.lights().to_string())),
    ];
    Device {
        thing: if mouse { Thing::Mouse } else { Thing::Box },
        row: Row {
            icon: Icon::Mouse,
            name: device.name.clone(),
            note: String::new(),
            value: match percent {
                _ if !here => "Not responding".into(),
                Some(percent) if charging => format!("{percent}%, charging"),
                Some(percent) => format!("{percent}%"),
                None => "Connected".into(),
            },
            colour: Rgb::DARK,
            trouble: !here,
            dim: false,
        },
        colours: vec![if here { READY } else { Rgb::DARK }; if mouse { 0 } else { Thing::Box.lights() }],
        panel: Panel {
            says: match percent {
                _ if !here => away(),
                _ if charging => "Connected, charging".into(),
                Some(percent) if percent <= LOW_BATTERY => "Connected, the battery is low".into(),
                _ => "Connected".into(),
            },
            lines: lines.into_iter().filter_map(|(name, value)| Some((name, value?))).collect(),
            // The last reading stays while it sleeps. It is still about right, and says how old it is.
            big: percent.map(|percent| (percent.to_string(), if here { "% battery" } else { "% when last heard" })),
            note: if mouse {
                "Readings only. This version never changes your mouse."
            } else {
                "This version only finds it. It can't change its lights yet."
            },
            source: "Through a plugin",
            ..Panel::default()
        },
    }
}

fn appliance(appliance: &Appliance, source: &'static str) -> Device {
    let left = appliance.remaining_minutes.filter(|left| *left > 0.0);
    let idle = appliance.status.eq_ignore_ascii_case("idle");
    let value = match left {
        _ if !appliance.connected => "Not responding".into(),
        Some(left) => format!("{left:.0} min left"),
        _ if idle => "Ready".into(),
        _ => appliance.status.clone(),
    };
    let heat = |t: Option<f64>| t.map(|t| format!("{t:.0} °C"));
    let lines = [("Heat now", heat(appliance.temperature)), ("Set to", heat(appliance.target_temperature))];
    let fryer = appliance.name.to_lowercase().contains("fryer");
    Device {
        thing: if fryer { Thing::Fryer } else { Thing::Box },
        row: Row {
            icon: Icon::Fryer,
            name: appliance.name.clone(),
            note: String::new(),
            value: value.clone(),
            colour: Rgb::DARK,
            trouble: !appliance.connected,
            dim: false,
        },
        colours: vec![if appliance.connected { READY } else { Rgb::DARK }],
        panel: Panel {
            says: appliance.warning.clone().unwrap_or(value),
            lines: lines.into_iter().filter_map(|(name, value)| Some((name, value?))).collect(),
            big: left.map(|left| (format!("{left:.0}"), "min left")),
            note: "Readings only. This version never starts anything that heats.",
            source,
            ..Panel::default()
        },
    }
}

fn router(router: &Router, state: &State, source: &'static str) -> Device {
    // The speeds are the service's. Once it is quiet, a plugin's router mustn't show them as if they were now.
    let fresh = router.connected && (state.service != Service::Old || source == TODAYS_APP);
    let down = state.system.net_down_mbps.filter(|_| fresh);
    let words = match router.score {
        Some(score) if score >= 70 => "Connected, strong signal",
        Some(score) if score >= 40 => "Connected, fair signal",
        Some(_) => "Connected, weak signal",
        None => "Connected",
    };
    let lines = [
        ("Upload", state.system.net_up_mbps.filter(|_| fresh).map(|up| format!("{up:.0} Mb/s"))),
        ("Response time", router.ping_ms.map(|ping| format!("{ping:.0} ms"))),
        ("Network", router.network.clone().filter(|n| !n.is_empty())),
        ("Signal", router.score.map(|score| format!("{score} of 100"))),
    ];
    Device {
        thing: Thing::Router,
        row: Row {
            icon: Icon::Router,
            name: "5G router".into(),
            note: String::new(),
            value: match down {
                _ if !router.connected => "Not responding".into(),
                Some(down) => format!("{down:.0} Mb/s"),
                None => "Connected".into(),
            },
            colour: Rgb::DARK,
            trouble: !router.connected,
            dim: false,
        },
        colours: vec![if router.connected { READY } else { Rgb::DARK }],
        panel: if router.connected {
            Panel {
                says: words.into(),
                lines: lines.into_iter().map(|(name, value)| (name, value.unwrap_or_else(|| NO_READING.into()))).collect(),
                big: down.map(|down| (format!("{down:.0}"), "Mb/s down")),
                bars: router.bars,
                note: "Readings only. Control Spawn never changes your router.",
                source,
                ..Panel::default()
            }
        } else {
            Panel { says: "Not responding".into(), source, ..Panel::default() }
        },
    }
}

/// The small light of a thing that works.
const READY: Rgb = Rgb(244, 245, 250);

/// Roughly the colour of white light: 2700 is a warm bulb, 6500 is daylight.
fn white(kelvin: i32) -> Rgb {
    Rgb::WARM.towards(Rgb(226, 236, 255), (kelvin - 2700) as f32 / 3800.0)
}

/// What the user changed on a lamp. The rest stays.
#[derive(Debug, Clone, Default)]
pub struct LampChange {
    pub on: Option<bool>,
    pub brightness: Option<f64>,
    pub colour: Option<Rgb>,
    pub matches_pc: Option<bool>,
    /// Only a lamp of the core can follow one part.
    pub follows: Option<Follows>,
}

/// The lamps know 1 to 100. Off is a switch of its own.
fn percent(brightness: f64) -> u8 {
    (brightness * 100.0).round().clamp(1.0, 100.0) as u8
}

/// The same change for a lamp of the core.
pub fn to_core(device: DeviceId, change: &LampChange) -> Ask {
    let follows = change.follows.map(Some).or(change.matches_pc.map(|on| on.then_some(Follows::Pc)));
    if let Some(follows) = follows {
        return Ask::MatchLamp(LampMatch { device, follows });
    }
    let set = LightSet::new(LightState {
        on: change.on,
        brightness: change.brightness.and_then(|b| percent(b).try_into().ok()),
        color: change.colour.map(|Rgb(r, g, b)| cs_model::Rgb { r, g, b }),
        kelvin: None,
    })
    // Only a colour together with a white is refused.
    .unwrap_or_default();
    Ask::SetLight { device, set }
}

pub fn change(lamp: &mut Lamp, change: &LampChange) {
    lamp.on = change.on.unwrap_or(lamp.on);
    if let Some(brightness) = change.brightness {
        lamp.brightness = percent(brightness).into();
    }
    if let Some(colour) = change.colour {
        (lamp.color, lamp.kelvin, lamp.follow) = (colour.code(), None, "own".into());
    }
    if let Some(matches) = change.matches_pc {
        (lamp.kelvin, lamp.follow) = (None, if matches { "pc" } else { "own" }.into());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::demo;

    #[test]
    fn the_room_of_the_pretend_pc() {
        let all = all(&demo::state("Gaming"));
        let things: Vec<_> = all.iter().map(|d| d.thing).collect();
        assert_eq!(things, [Thing::Globe, Thing::Pc, Thing::Stem, Thing::Fryer, Thing::Router, Thing::Box]);
        let says: Vec<_> = all.iter().map(|d| d.panel.says.as_str()).collect();
        assert_eq!(says, ["Connected", "Gaming scene", "Connected", "Ready", "Connected, fair signal", "On"]);
        assert_eq!(all.iter().filter(|d| d.panel.plug.is_some()).count(), 1);
        for device in &all {
            assert_eq!(device.colours.len(), device.thing.lights(), "{:?}", device.thing);
        }
    }

    #[test]
    fn the_mouse_is_on_the_desk_and_not_in_the_room() {
        let mut state = demo::state("Gaming");
        let desk = on_the_desk(&state);
        assert_eq!((desk.len(), desk[0].thing, desk[0].row.value.as_str()), (1, Thing::Mouse, "87%"));
        assert_eq!(desk[0].panel.big, Some(("87".into(), "% battery")));
        assert_eq!(desk[0].colours.len(), Thing::Mouse.lights());
        assert_eq!(all(&state).len(), 6);

        let mouse = &mut state.core.as_mut().unwrap().devices[0];
        (mouse.health, mouse.reason) = (wire::Health::Offline, Some("It's asleep.".into()));
        let desk = on_the_desk(&state);
        assert_eq!((desk[0].row.value.as_str(), desk[0].panel.says.as_str()), ("Not responding", "It's asleep."));
        assert!(desk[0].panel.big.is_some(), "the last reading stays");

        let mouse = &mut state.core.as_mut().unwrap().devices[0];
        (mouse.battery, mouse.pointer) = (None, None);
        let desk = on_the_desk(&state);
        assert_eq!((desk[0].panel.big.as_ref(), desk[0].panel.lines.len()), (None, 0), "nothing is made up");
    }

    #[test]
    fn a_keyboard_with_lights_is_on_the_desk_and_a_memory_stick_is_not() {
        let zones = |part: &str| json!({ "part": part, "zones": [{ "name": "Keys", "lights": 104 }] });
        let device = |id: &str, part: &str| json!({ "id": format!("com.controlspawn.openrgb:{id}"), "name": part, "capabilities": ["zones@1"], "health": "online", "zones": zones(part) });
        let core = json!({ "devices": [device("1", "keyboard"), device("2", "memory")], "plugins": [] });
        let state = State { core: Some(serde_json::from_value(core).unwrap()), ..State::default() };
        let desk = on_the_desk(&state);
        assert_eq!((desk.len(), desk[0].row.name.as_str(), desk[0].thing), (1, "keyboard", Thing::Box));
        assert_eq!(desk[0].panel.lines, [("Lights", "104".to_owned())]);
        assert_eq!(all(&state).len(), 1, "only the PC is in the room");
    }

    #[test]
    fn the_router_comes_from_whoever_reads_it() {
        let mut state = demo::state("Gaming");
        let router = |state: &State| in_the_room(state).into_iter().find(|d| d.thing == Thing::Router);
        let ours = router(&state).unwrap();
        assert_eq!(ours.panel.source, "Through a plugin");
        assert_eq!(ours.panel.lines.last(), Some(&("Devices using it", "11".into())));

        let device = |state: &mut State| {
            let core = state.core.as_mut().unwrap();
            let router = core.devices.iter_mut().find(|d| d.network.is_some()).unwrap();
            (router.health, router.reason) = (wire::Health::NeedsSetup, Some("Type in its password.".into()));
        };
        device(&mut state);
        assert_eq!(router(&state).unwrap().panel.source, "Through today's app");
        state.router = None;
        let ours = router(&state).unwrap();
        assert_eq!((ours.row.value.as_str(), ours.panel.says.as_str()), ("Needs setup", "Type in its password."));
        state.core = None;
        assert!(router(&state).is_none());
    }

    #[test]
    fn a_fryer_and_a_bulb_are_shown_once() {
        let mut state = demo::state("Gaming");
        let device = |id: &str, capability: &str, health: &str, more: serde_json::Value| {
            let mut device = json!({ "id": id, "name": "Careli air fryer", "capabilities": [capability], "health": health });
            device.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            device
        };
        let cooking = json!({ "appliance": { "phase": "cooking", "setToCelsius": 180, "minutesLeft": 7, "turnFood": true } });
        let mut core = |fryer: &str, yeelight: &str| {
            let devices = [
                device("com.controlspawn.mihome:0x0000000000000abc", "light@1", "online", json!({})),
                device("com.controlspawn.mihome:0x01", "appliance@1", fryer, cooking.clone()),
                device("com.controlspawn.yeelight:0x0000000000000abc", "light@1", yeelight, json!({})),
            ];
            state.core = serde_json::from_value(json!({ "devices": devices, "plugins": [] })).unwrap();
            state.lamps = None;
            in_the_room(&state)
        };
        let room = core("online", "offline");
        let things: Vec<_> = room.iter().map(|d| d.thing).collect();
        assert_eq!(things, [Thing::Globe, Thing::Fryer, Thing::Router]);
        let fryer = &room[1];
        assert_eq!((fryer.row.value.as_str(), fryer.panel.says.as_str()), ("7 min left", "Turn the food now"));
        assert_eq!(fryer.panel.lines, [("Set to", "180 °C".to_owned())]);
        assert_eq!(
            room[0].panel.lamp.as_ref().map(|l| &l.which),
            Some(&Which::Core("com.controlspawn.mihome:0x0000000000000abc".parse().unwrap()))
        );

        let room = core("offline", "online");
        assert_eq!((room.len(), room[1].panel.source), (3, "Through today's app"), "whoever reaches it");
    }

    #[test]
    fn a_plug_says_what_it_draws_and_can_only_go_off() {
        let room = |health: &str, switch: serde_json::Value| {
            let device = json!({ "id": "com.example.plug:1", "name": "Kettle plug", "capabilities": ["switch@1"],
                "health": health, "switch": switch });
            let core = json!({ "devices": [device], "plugins": [] });
            let state = State { core: Some(serde_json::from_value(core).unwrap()), ..State::default() };
            in_the_room(&state).remove(0)
        };
        let id: DeviceId = "com.example.plug:1".parse().unwrap();
        let on = room("online", json!({ "on": true, "watts": 1800, "celsius": 41 }));
        assert_eq!((on.thing, on.row.value.as_str(), on.panel.says.as_str()), (Thing::Box, "1800 W", "On"));
        assert_eq!(on.panel.big, Some(("1800".into(), "watts")));
        assert_eq!(on.panel.lines, [("Plug temperature", "41 °C".to_owned())]);
        assert_eq!(on.panel.plug, Some(id.clone()));

        let off = room("online", json!({ "on": false, "watts": 0 }));
        assert_eq!((off.row.value.as_str(), off.panel.plug), ("Off", None));

        let silent = room("online", json!({}));
        assert_eq!((silent.row.value.as_str(), silent.panel.big, silent.panel.plug), ("Connected", None, Some(id)));

        let away = room("offline", json!({ "on": true, "watts": 1800 }));
        assert_eq!((away.row.value.as_str(), away.row.trouble), ("Not responding", true));
        assert_eq!((away.panel.big, away.panel.plug), (None, None), "an old reading isn't shown as if it were now");
    }

    const WHY: &str = "Only read, never changed: it is a ceiling fan.";

    fn unsupported(capability: &str, more: serde_json::Value) -> State {
        let mut device = json!({ "id": "com.example.thing:1", "name": "Ceiling light", "capabilities": [capability],
            "health": "unsupported", "reason": WHY });
        device.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let core = json!({ "devices": [device], "plugins": [] });
        State { core: Some(serde_json::from_value(core).unwrap()), ..State::default() }
    }

    #[test]
    fn a_lamp_that_is_only_read_shows_what_it_says_and_offers_nothing() {
        // Somebody asked for something else. It never got there.
        let asked = json!({ "on": false, "brightness": 90 });
        let lamp = |light| in_the_room(&unsupported("light@1", json!({ "light": light, "wanted": asked }))).remove(0);
        let on = lamp(json!({ "on": true, "brightness": 40 }));
        assert_eq!((on.row.value.as_str(), on.row.note.as_str(), on.row.trouble), ("40%", WHY, false));
        assert_eq!(on.panel, Panel { says: WHY.into(), source: "Through a plugin", ..Panel::default() });
        assert!(on.colours.iter().all(|c| *c != Rgb::DARK), "it is lit");

        assert_eq!(lamp(json!({ "on": false, "brightness": 40 })).row.value, "Off");
        assert_eq!(lamp(json!({ "on": true })).row.value, "On");
        let silent = lamp(json!({}));
        assert_eq!((silent.row.value.as_str(), silent.colours[0]), (NO_READING, Rgb::DARK), "nothing is made up");
    }

    #[test]
    fn anything_else_that_is_unsupported_gives_its_reason_too() {
        let switch = json!({ "switch": { "on": true, "watts": 50 } });
        let battery = json!({ "battery": { "percent": 50 } });
        for (capability, more) in
            [("switch@1", switch), ("appliance@1", json!({})), ("network@1", json!({})), ("pointer@1", battery)]
        {
            let state = unsupported(capability, more);
            let mut shown = in_the_room(&state);
            shown.extend(on_the_desk(&state));
            assert_eq!(shown.len(), 1, "{capability}");
            let row = &shown[0].row;
            assert_eq!((row.value.as_str(), row.note.as_str(), row.trouble), (NOT_SUPPORTED, WHY, false), "{capability}");
            let panel = Panel { says: WHY.into(), source: "Through a plugin", ..Panel::default() };
            assert_eq!(shown[0].panel, panel, "{capability}");
        }
    }

    #[test]
    fn without_a_reason_it_stays_as_it_was() {
        let mut state = unsupported("light@1", json!({}));
        state.core.as_mut().unwrap().devices[0].reason = None;
        let lamp = in_the_room(&state).remove(0);
        assert_eq!((lamp.row.value.as_str(), lamp.row.trouble), ("Not responding", true));
        assert_eq!(lamp.panel.lamp, None);
    }

    #[test]
    fn a_device_says_who_set_it_and_offers_to_give_back_what_is_yours() {
        let lamp = |health: &str, by: serde_json::Value, by_hand: bool| {
            let device = json!({ "id": "com.example.lamp:1", "name": "Desk", "capabilities": ["light@1"],
                "health": health, "by": by, "byHand": by_hand });
            let core = json!({ "devices": [device], "plugins": [] });
            let state = State { core: Some(serde_json::from_value(core).unwrap()), ..State::default() };
            let panel = in_the_room(&state).remove(0).panel;
            (panel.set_by, panel.give_back.is_some())
        };
        let night = json!({ "who": "scene", "name": "Night" });
        assert_eq!(lamp("online", json!(null), false), ("Set by nobody".into(), false));
        assert_eq!(lamp("online", json!({ "who": "app" }), true), ("Set by you".into(), true));
        assert_eq!(lamp("online", night, false), ("Set by the Night scene".into(), false));
        assert_eq!(lamp("online", json!({ "who": "rule", "name": "user:r1" }), false).0, "Set by a rule");
        // Also while it is away.
        let away = lamp("offline", json!({ "who": "outside" }), true);
        assert_eq!(away, ("Set by you, outside Control Spawn".into(), true));
    }

    #[test]
    fn a_pc_alone_is_a_room_too() {
        let all = all(&State::default());
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].panel.lines, [("Processor", NO_READING.into()), ("Graphics", NO_READING.into())]);
    }

    #[test]
    fn a_quiet_service_leaves_nothing_that_looks_new() {
        let old = demo::in_state("old", "Gaming").unwrap();
        for device in all(&old) {
            if device.panel.source == PLUGIN {
                assert!(!device.row.dim, "{}", device.row.name);
                assert!(device.panel.big.iter().all(|(_, unit)| *unit != "Mb/s down"));
            } else {
                assert_eq!((device.row.value.as_str(), device.row.dim), ("Last seen 22:14", true));
                assert_eq!(device.panel.lamp, None);
            }
        }
        let alone = all(&demo::in_state("no-guardian", "Gaming").unwrap());
        let pc = alone.iter().find(|d| d.thing == Thing::Pc).unwrap();
        assert_eq!((pc.row.value.as_str(), pc.panel.lines.len()), ("Not known", 0));
    }

    #[test]
    fn a_stopped_plugin_leaves_its_device_with_a_retry() {
        let state = demo::in_state("plugin-stopped", "Gaming").unwrap();
        let room = in_the_room(&state);
        let plug = room.iter().find(|d| d.row.icon == Icon::Plug).unwrap();
        assert_eq!((plug.row.value.as_str(), plug.row.dim, plug.panel.big.as_ref()), ("Stopped", true, None));
        assert_eq!(plug.panel.retry.as_ref().map(PluginId::as_str), Some("com.example.plug"));
        assert_eq!(plug.panel.plug, None);
    }

    #[test]
    fn a_window_that_may_only_look_offers_nothing() {
        let state = demo::in_state("read-only", "Gaming").unwrap();
        for device in all(&state).into_iter().chain(on_the_desk(&state)) {
            assert!(device.panel.lamp.is_none() && device.panel.plug.is_none(), "{}", device.row.name);
        }
    }

    #[test]
    fn silent_things_are_dark_and_say_so() {
        let mut state = demo::state("Gaming");
        state.lamps.as_mut().unwrap()[0].connected = false;
        (state.router, state.core) = (Some(Router::default()), None);
        state.appliances.as_mut().unwrap()[0].connected = false;
        for device in in_the_room(&state).iter().filter(|d| d.thing != Thing::Stem) {
            assert_eq!((device.row.value.as_str(), device.colours[0]), ("Not responding", Rgb::DARK));
            assert!(device.panel.lamp.is_none() && device.row.trouble);
        }
    }

    #[test]
    fn a_lamp_of_a_plugin_takes_the_place_of_the_same_lamp() {
        let device = |local: &str, health: &str| {
            json!({ "id": format!("com.controlspawn.yeelight:{local}"), "name": "Yeelight lamp", "capabilities": ["light@1"],
                "health": health, "light": { "on": true, "brightness": 50, "kelvin": 2700 }, "wanted": { "brightness": 20 } })
        };
        let core = |devices| Some(serde_json::from_value(json!({ "devices": devices, "plugins": [] })).unwrap());
        let mut state = demo::state("Gaming");
        state.lamps.as_mut().unwrap()[1].device_id = Some(0xABC);
        state.core = core(json!([device("0x0000000000000abc", "online"), device("0x01", "online")]));
        let room = in_the_room(&state);
        let names: Vec<_> = room.iter().map(|d| (d.row.name.as_str(), d.panel.source)).collect();
        let (old, new) = ("Through today's app", "Through a plugin");
        assert_eq!(names[..3], [("Room lamp", old), ("Desk lamp", new), ("Yeelight lamp", new)]);
        let lamp = room[1].panel.lamp.as_ref().unwrap();
        assert_eq!((lamp.brightness, lamp.can_match, lamp.colour), (0.2, false, white(2700)));
        assert_eq!(room[2].thing, Thing::Globe);

        state.core = core(json!([device("0x0000000000000abc", "offline")]));
        let room = in_the_room(&state);
        assert_eq!((room.len(), room[1].panel.source), (4, old), "while the plugin can't reach it, today's app has it");
    }

    #[test]
    fn a_change_for_the_core_says_only_what_changed() {
        let id: DeviceId = "com.example.lamp:1".parse().unwrap();
        let params = |change| serde_json::to_value(to_core(id.clone(), &change)).unwrap()["params"].take();
        let set = |change| params(change)["set"].take();
        assert_eq!(set(LampChange { brightness: Some(0.0), ..LampChange::default() }), json!({ "brightness": 1 }));
        assert_eq!(set(LampChange { colour: Some(Rgb(1, 2, 255)), ..LampChange::default() }), json!({ "color": "#0102FF" }));
        let follows = |change| params(change)["follows"].take();
        assert_eq!(follows(LampChange { matches_pc: Some(true), ..LampChange::default() }), json!("pc"));
        let ends = params(LampChange { matches_pc: Some(false), ..LampChange::default() });
        assert_eq!(ends, json!({ "device": "com.example.lamp:1", "follows": null }));
        let pump = Some(Follows::Part(LightPart::Pump));
        assert_eq!(follows(LampChange { follows: pump, ..LampChange::default() }), json!({ "part": "pump" }));
    }

    #[test]
    fn a_lamp_of_the_core_follows_the_parts_that_have_colours() {
        let lamp = |state: &State| in_the_room(state).swap_remove(0).panel.lamp.unwrap();
        let mut state = demo::in_state("lamp-matches", "Gaming").unwrap();
        let shown = lamp(&state);
        assert_eq!((shown.can_match, shown.matches_pc, shown.follows), (true, true, Some(Follows::Part(LightPart::Radiator))));
        let names: Vec<_> = shown.choices.iter().map(|follows| name_of(*follows)).collect();
        assert_eq!(names, ["Whole PC", "Case fans", "Radiator", "Pump", "Memory", "Graphics card", "Board sign"]);
        assert_eq!(in_the_room(&state)[0].row.note, "Matches the PC");

        // Without the radiator's lights it still says what it follows.
        let core = state.core.as_mut().unwrap();
        let lights = core.lights.as_mut().unwrap();
        (lights.parts, lights.left_alone) = (vec![LightPart::Memory, LightPart::Board], vec![LightPart::Memory]);
        let names: Vec<_> = lamp(&state).choices.iter().map(|follows| name_of(*follows)).collect();
        assert_eq!(names, ["Whole PC", "Radiator", "Board sign"]);

        // The core sets no lights, so there is nothing to match.
        let core = state.core.as_mut().unwrap();
        core.lights.as_mut().unwrap().on = false;
        core.devices.iter_mut().for_each(|device| device.follows = None);
        assert_eq!((lamp(&state).can_match, lamp(&state).choices), (false, Vec::new()));
    }

    #[test]
    fn a_lamp_does_what_it_is_told() {
        let mut lamp = Lamp { on: true, brightness: 70, follow: "pc".into(), kelvin: Some(4000), ..Lamp::default() };
        change(&mut lamp, &LampChange { brightness: Some(0.0), ..LampChange::default() });
        assert_eq!((lamp.brightness, lamp.kelvin, lamp.matches_pc()), (1, Some(4000), true));
        change(&mut lamp, &LampChange { colour: Some(Rgb(1, 2, 3)), ..LampChange::default() });
        assert_eq!((lamp.color.as_str(), lamp.kelvin, lamp.follow.as_str()), ("#010203", None, "own"));
        change(&mut lamp, &LampChange { on: Some(false), matches_pc: Some(true), ..LampChange::default() });
        assert!(!lamp.on && lamp.matches_pc());
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let room = all(&state);
            assert_eq!(room.iter().map(|d| d.thing).collect::<Vec<_>>(), [Thing::Pc], "only the PC itself");
            assert!(on_the_desk(&state).is_empty());
            crate::nothing::nameless(&crate::nothing::said(&room));
        }
    }
}
