//! A pretend PC, for a look at the window without the service. The window always says that it is pretend.

use std::sync::Arc;

use cs_ipc::core::{self, Ask, Device, Field, Filled, Plugin, PluginState, Snapshot};
use cs_model::{Battery, CapabilityKind, DeviceId, LightState, Network, PartKind, Pointer, Switch, Zone as LightZone, Zones};
use cs_rules::{DeviceEvent, Do, Rule, SetDevice, When, WhenOver, Why};

use crate::health::{CoreLink, Service};
use crate::history::{self, History, Reading, WEEK};
use crate::scenes;
use crate::state::*;

pub const SCENES: [&str; 4] = ["Gaming", "Work", "Movie", "Night"];

/// What can go wrong, by the names `--state` takes.
pub const STATES: [&str; 22] = [
    "loading",
    "empty",
    "old",
    "no-service",
    "no-core",
    "core-waits",
    "setup-cut-off",
    "no-guardian",
    "bios-lost",
    "limit",
    "sensor-lost",
    "read-only",
    "versions",
    "service-version",
    "plugin-stopped",
    "damaged-files",
    "ping-lost",
    "offline",
    "speed-running",
    "speed-done",
    "speed-stopped",
    "metered",
];

/// The line of the pretend PC with one thing about it changed.
fn change_line(pc: &mut State, change: impl FnOnce(&mut core::Internet)) {
    if let Some(internet) = pc.core.as_mut().and_then(|core| core.internet.as_mut()) {
        change(internet);
    }
}

fn pretend_line() -> core::Internet {
    let pings = core::Pings { last_ms: Some(21.0), average_ms: Some(24.0), jitter_ms: Some(3.0), sent: 60, lost: 0, spikes: 1 };
    let ping = core::LivePing { running: true, pings: Some(pings), ..core::LivePing::default() };
    core::Internet { ping, ..core::Internet::default() }
}

/// What the switch and the two addresses do on the pretend PC.
pub fn change_internet(state: &mut State, ask: &Ask) {
    change_line(state, |internet| match ask {
        Ask::KeepPinging { on } => internet.ping.keeps = *on,
        Ask::SetPingTarget { target } => internet.ping.target = *target,
        _ => {}
    });
}

/// As the core says it.
const DAMAGED: [&str; 2] = [
    "Your scenes couldn't be read. Control Spawn starts with its own six again. The old file is kept as scenes.damaged.",
    "What you typed in for ZLT 5G router couldn't be read. Type it in again on the page Plugins. The old file is kept as com.controlspawn.zlt.damaged.",
];

/// The last minute of the made-up readings.
const END: i64 = 1_800_000_000;

/// The pretend PC with one thing wrong. None for a name it doesn't know.
pub fn in_state(name: &str, scene: &str) -> Option<State> {
    let mut pc = state(scene);
    // Only what says that it is pretend.
    let nothing = |service| State { service, health: Health { mock: true, ..Health::default() }, ..State::default() };
    match name {
        "loading" => return Some(nothing(Service::Loading)),
        "no-service" => return Some(State { core_link: CoreLink::Gone, ..nothing(Service::Absent) }),
        "no-guardian" => {
            return Some(alone(State { core: pc.core, ..nothing(Service::Absent) }, scene));
        }
        "service-version" => {
            return Some(alone(State { core: pc.core, ..nothing(Service::Differs) }, scene));
        }
        "empty" => {
            pc.fans = Vec::new();
            (pc.lamps, pc.appliances, pc.router) = (Some(Vec::new()), Some(Vec::new()), None);
            (pc.scenes, pc.automations) = (Some(Vec::new()), None);
            (pc.core, pc.rules) = (Some(Snapshot::default()), Some(RuleList::default()));
            pc.history = Arc::new(readings(&pc, WEEK));
        }
        "old" => (pc.service, pc.timestamp) = (Service::Old, "2026-12-30T22:14:00+01:00".into()),
        "no-core" => (pc.core, pc.core_link) = (None, CoreLink::Gone),
        "core-waits" => (pc.core, pc.core_link) = (None, CoreLink::Waits),
        "setup-cut-off" => (pc.core, pc.core_link) = (None, CoreLink::Disabled),
        "versions" => (pc.core, pc.core_link) = (None, CoreLink::Differs),
        "read-only" => pc.read_only = Some("The service lets this window look, and change nothing.".into()),
        "bios-lost" => {
            pc.health.bios_lost = true;
            full_speed(&mut pc);
        }
        "limit" => {
            pc.system.cpu_temp = Some(91.0);
            pc.health.fan_failsafe_active = true;
            pc.health.last_failsafe_reason = Some("Processor reached 91 °C".into());
            full_speed(&mut pc);
        }
        "sensor-lost" => {
            pc.system.cpu_temp = None;
            if let Some(fan) = pc.fans.first_mut() {
                fan.rpm = None;
            }
            // One more minute without them, so the chart's line stops and doesn't end in an old number.
            let now: Vec<_> = history::current(&pc).into_iter().map(|(reading, _, value)| (reading, value)).collect();
            Arc::make_mut(&mut pc.history).add(END + 60, now);
        }
        "plugin-stopped" => stop_the_plug(&mut pc),
        "ping-lost" => change_line(&mut pc, |line| {
            line.ping.pings = Some(core::Pings { sent: 60, lost: 60, ..core::Pings::default() });
        }),
        "offline" => change_line(&mut pc, |line| {
            line.ping.pings = Some(core::Pings { sent: 60, lost: 60, ..core::Pings::default() });
            line.speed = core::Speed::Failed { words: "No connection.".into(), used_bytes: 0 };
        }),
        "speed-running" => change_line(&mut pc, |line| {
            line.speed = core::Speed::Running { phase: core::SpeedPhase::Download, value: 212.0, fraction: 0.4 };
        }),
        "speed-done" => change_line(&mut pc, |line| {
            line.speed = core::Speed::Done {
                ping_ms: 24.0,
                jitter_ms: 3.0,
                down_mbps: 212.0,
                up_mbps: 34.0,
                used_bytes: 183_000_000,
                at: "14:05".into(),
            };
        }),
        "speed-stopped" => change_line(&mut pc, |line| {
            line.speed = core::Speed::Failed { words: "Stopped.".into(), used_bytes: 41_000_000 };
        }),
        "metered" => change_line(&mut pc, |line| line.metered = true),
        "damaged-files" => {
            if let Some(core) = &mut pc.core {
                core.notes = DAMAGED.map(String::from).to_vec();
            }
        }
        _ => return None,
    }
    Some(pc)
}

/// The new core without today's service. The scenes are the core's own then.
fn alone(mut pc: State, scene: &str) -> State {
    if let Some(core) = &mut pc.core {
        let look = core.lights.as_ref().map(|lights| lights.look.clone()).unwrap_or_default();
        let scene = |name: &str| {
            let (color, brightness, ..) = shows(name);
            let all = core::LightsLook { color: color.parse().unwrap_or(look.color), brightness, ..look.clone() };
            let lights = core::SceneLights { all: Some(all), parts: Default::default() };
            core::Scene { name: name.into(), lights, ..core::Scene::default() }
        };
        core.scenes = SCENES.map(scene).to_vec();
    }
    start(&mut pc, scene);
    pc
}

/// A scene of the pretend core. Only the PC's lights change, not its lamps.
fn start(pc: &mut State, scene: &str) {
    let found = pc.core.iter().flat_map(|core| &core.scenes).find(|known| known.name == scene).cloned();
    if let Some(core::SceneLights { all: Some(look), parts }) = found.map(|scene| scene.lights)
        && let Some(lights) = pc.core.as_mut().and_then(|core| core.lights.as_mut())
    {
        (lights.look, lights.own) = (look, parts);
        lights.from_scene = core::FromScene { all: Some(scene.into()), parts: Default::default() };
    }
    crate::lighting::use_core(pc);
}

/// What the core does with a scene that was saved, moved or deleted.
pub fn change_scenes(state: &mut State, ask: &Ask) {
    let Some(core) = &mut state.core else { return };
    match ask {
        Ask::SaveScene(save) => match core.scenes.iter_mut().find(|scene| Some(&**scene) == save.was.as_ref()) {
            Some(old) => *old = save.scene.clone(),
            None => core.scenes.push(save.scene.clone()),
        },
        Ask::DeleteScene(gone) => core.scenes.retain(|scene| scene.name != gone.name),
        Ask::PutSceneFirst(first) => {
            if let Some(at) = core.scenes.iter().position(|scene| scene.name == first.name) {
                core.scenes[..=at].rotate_right(1);
            }
        }
        _ => {}
    }
}

fn full_speed(pc: &mut State) {
    for fan in &mut pc.fans {
        fan.percent = Some(100.0);
        fan.rpm = fan.rpm.map(|rpm| if fan.is_pump { rpm } else { rpm * 1.6 });
    }
}

fn stop_the_plug(pc: &mut State) {
    let Some(core) = &mut pc.core else { return };
    for device in core.devices.iter_mut().filter(|d| d.switch.is_some()) {
        device.health = core::Health::Offline;
    }
    if let Ok(id) = "com.example.plug".parse() {
        let why = Some("It stopped answering.".into());
        let plug = Plugin { id, name: "Pretend plug".into(), state: PluginState::GaveUp, why, setup: Vec::new() };
        core.plugins.push(plug);
    }
}

/// The colour of a scene, how bright, its fan mode and how fast its fans turn.
fn shows(scene: &str) -> (&'static str, f64, &'static str, f64) {
    match scene {
        "Work" => ("#FFE9CF", 1.0, "Silent", 940.0),
        "Movie" => ("#7A4DFF", 1.0, "Silent", 910.0),
        "Night" => ("#2A55E0", 0.6, "Silent", 890.0),
        _ => ("#FF5A1F", 1.0, "Standard", 1268.0),
    }
}

pub fn state(scene: &str) -> State {
    let (color, brightness, mode, rpm) = shows(scene);
    // The built-in curves, and what they ask for at the pretend processor temperature below.
    let (percents, percent) = match mode {
        "Silent" => ([20.0, 22.0, 25.0, 27.5, 30.0, 42.0, 55.0, 100.0], 24.4),
        _ => ([26.0, 34.0, 45.0, 52.5, 60.0, 80.0, 100.0, 100.0], 42.8),
    };
    let points = [30.0, 40.0, 50.0, 55.0, 60.0, 67.0, 70.0, 100.0].into_iter().zip(percents);
    let points = points.map(|(at, percent)| Point { temperature: Some(at), percent: Some(percent) }).collect();
    let setup = FanSetup { points, source: Some("Cpu".into()), minimum: Some(20.0) };
    let fan = |header, name: &str, rpm, is_pump: bool| Fan {
        header,
        name: name.into(),
        rpm: Some(rpm),
        is_pump,
        percent: Some(if is_pump { 100.0 } else { percent }),
        controllable: Some(!is_pump),
        curve: (!is_pump).then(|| mode.into()),
        configuration: (!is_pump).then(|| setup.clone()),
        following: (!is_pump).then_some(48.0),
        ..Fan::default()
    };
    let lamp = |name: &str, color: &str, brightness, follow: &str| Lamp {
        model: "Yeelight".into(),
        name: Some(name.into()),
        connected: true,
        on: true,
        brightness,
        color: color.into(),
        follow: follow.into(),
        kelvin: None,
        device_id: None,
    };
    let mut pc = State {
        service: Service::Live,
        core_link: CoreLink::Fine,
        read_only: None,
        timestamp: String::new(),
        samples: Vec::new(),
        history_is_delta: false,
        history: Default::default(),
        system: System {
            cpu_temp: Some(48.0),
            cpu_load: Some(22.0),
            gpu_temp: Some(52.0),
            gpu_load: Some(31.0),
            net_down_mbps: Some(60.0),
            net_up_mbps: Some(14.0),
            gpu_hotspot: Some(61.0),
            board_temp: Some(36.0),
            ..System::default()
        },
        fans: vec![fan(2, "Radiator", rpm, false), fan(6, "Case fans", rpm / 2.0, false), fan(7, "Pump", 2801.0, true)],
        fan_mode: Some(mode.into()),
        lighting: lighting(scene, color, brightness),
        lamps: Some(vec![lamp("Room lamp", color, 70, "pc"), lamp("Desk lamp", "#FFD9A0", 60, "own")]),
        appliances: Some(vec![Appliance {
            name: "Air fryer".into(),
            connected: true,
            status: "Idle".into(),
            ..Appliance::default()
        }]),
        router: Some(Router {
            connected: true,
            network: Some("5G · n78".into()),
            score: Some(46),
            bars: Some(3),
            ping_ms: Some(21.0),
        }),
        scenes: Some(SCENES.iter().map(|name| Scene { name: (*name).into() }).collect()),
        automations: Some(Automations { scene: Some(scene.into()) }),
        health: Health { mock: true, handback: Some("Armed".into()), ..Health::default() },
        core: Some(plugins()),
        rules: Some(rules(PRETEND_RULES)),
        clock: None,
    };
    pc.history = Arc::new(readings(&pc, WEEK));
    pc
}

/// Made-up readings, a minute apart, that end at what the pretend PC says now. With less than a week they are what
/// today's service would have.
pub fn readings(pc: &State, keeps: i64) -> History {
    let mut now = history::current(pc);
    if keeps < WEEK {
        now.retain(|(reading, ..)| reading.in_service_history());
    }
    let mut all = History::new(keeps, 90);
    for minute in (0..=keeps / 60).rev() {
        // The PC slept a few minutes ago, and was off every night.
        if (12..15).contains(&minute) || (540..1020).contains(&(minute % 1440)) {
            continue;
        }
        let m = minute as f64;
        // Zero at the last minute, so the chart ends where the numbers are.
        let wave = (m / 7.0).sin() * 0.6 + (m / 2.3).sin() * 0.25 + (m / 41.0).sin() * 0.5;
        let values = now.iter().map(|(reading, _, value)| {
            // The graphics card didn't answer for a moment.
            let lost = *reading == Reading::GpuTemp && (20..23).contains(&minute);
            let swing = if *reading == Reading::Board { 0.04 } else { 0.15 };
            (*reading, value.filter(|_| !lost).map(|v| v * (1.0 + swing * wave)))
        });
        all.add(END - minute * 60, values);
    }
    all
}

/// Another scene of the same pretend PC. What plugins have stays as it is, so a plug that was turned off stays off,
/// and what is wrong with the PC stays wrong.
pub fn choose(before: &State, scene: &str) -> State {
    if scenes::list(before).of_core {
        let mut after = before.clone();
        start(&mut after, scene);
        return after;
    }
    let mut after = state(scene);
    (after.core, after.core_link) = (before.core.clone(), before.core_link);
    if before.health != after.health {
        (after.health, after.system, after.fans) = (before.health.clone(), before.system.clone(), before.fans.clone());
    }
    after
}

/// "Turn off" of the pretend PC. As with a real plug, nothing here turns one on.
pub fn turn_off(state: &mut State, plug: &DeviceId) {
    let devices = state.core.iter_mut().flat_map(|core| &mut core.devices);
    for device in devices.filter(|d| d.id == *plug) {
        if let Some(was) = device.switch {
            device.switch = Switch::new(Some(false), Some(0), was.celsius()).ok();
        }
    }
}

/// What the core does with a rule that was saved or deleted. No pretend rule ever runs.
pub fn change_rules(state: &mut State, ask: &Ask) {
    let Some(list) = &mut state.rules else { return };
    match ask {
        Ask::SaveRule(save) => {
            let new = SeenRule { rule: save.rule.clone(), last: Last::NotYet };
            match list.rules.iter_mut().find(|seen| seen.rule.id == new.rule.id) {
                // Switching it on or off leaves what it did.
                Some(old) if (Rule { enabled: old.rule.enabled, ..new.rule.clone() }) == old.rule => old.rule = new.rule,
                Some(old) => *old = new,
                None => list.rules.push(new),
            }
        }
        Ask::DeleteRule(gone) => list.rules.retain(|seen| seen.rule.id != gone.id),
        _ => {}
    }
}

/// How many pretend rules differ from each other.
const PRETEND_RULES: usize = 9;

/// Pretend rules, as many as asked for: the same nine again and again, to look at none, one or thirty.
pub fn rules(count: usize) -> RuleList {
    let names = [
        (DESK, "the desk lamp"),
        (ROOM, "the room lamp"),
        (FRYER, "the air fryer"),
        (FLOOR, "the floor lamp in the far corner beside the tall bookshelf in the living room"),
        ("gpu", "the graphics card's temperature"),
        ("room", "the temperature in the small room at the back of the house"),
    ];
    let names = names.into_iter().map(|(id, name)| (id.to_owned(), name.to_owned())).collect();
    let nine = nine_rules().unwrap_or_default();
    let rules = nine.iter().cycle().take(count).enumerate().filter_map(|(i, seen)| {
        let id = format!("r{}", i + 1).parse().ok()?;
        Some(SeenRule { rule: Rule { id, ..seen.rule.clone() }, last: seen.last.clone() })
    });
    let lamps = [(DESK, "Desk lamp"), (ROOM, "Room lamp"), (FLOOR, "Floor lamp")];
    let lamps = lamps.into_iter().filter_map(|(id, name)| Some((id.parse().ok()?, name.to_owned())));
    RuleList { rules: rules.collect(), names, scenes: SCENES.map(str::to_owned).to_vec(), lamps: lamps.collect() }
}

const DESK: &str = "com.controlspawn.yeelight:pretend-desk";
const ROOM: &str = "com.controlspawn.yeelight:pretend-room";
const FLOOR: &str = "com.controlspawn.yeelight:pretend-floor";
const FRYER: &str = "com.controlspawn.mihome:pretend-fryer";

/// None only if one of the made-up values is wrong, and a test counts them.
fn nine_rules() -> Option<Vec<SeenRule>> {
    let set = |device: &str| device.parse::<DeviceId>().ok().map(SetDevice::new);
    let over = |reading: &str, limit, minutes| When::ReadingOver { reading: reading.into(), limit, minutes, unit: "°C".into() };
    let scene = |name: &str| Do::Scene(name.into());
    let seen = |when, action, then, enabled, last| -> Option<SeenRule> {
        let id = "r".parse().ok()?;
        Some(SeenRule { rule: Rule { id, enabled, when, action, then }, last })
    };
    let at = |time: &str| time.parse().ok().map(When::Time);
    let ended = |at: &str, why| Last::Ended { at: at.into(), why };
    use WhenOver::{GoBackAfterMinutes, GoBackWhenItEnds, Stay};

    let off = SetDevice { on: Some(false), ..set(DESK)? };
    let bright = SetDevice { brightness: Some(100.try_into().ok()?), kelvin: Some(5000.try_into().ok()?), ..set(DESK)? };
    let green =
        SetDevice { on: Some(true), brightness: Some(100.try_into().ok()?), color: Some("#00C864".parse().ok()?), ..set(ROOM)? };
    let red = SetDevice { color: Some("#FF0000".parse().ok()?), ..set(ROOM)? };
    let lit = SetDevice { on: Some(true), ..set(FLOOR)? };
    let done = When::Device(DeviceEvent { device: FRYER.parse().ok()?, event: "done".into() });
    let photo = When::ProgramRuns("photoedit.exe".into());
    // Unbroken, to see that a long file name wraps.
    let long = When::ProgramRuns("a-photo-tool-with-a-very-long-file-name-and-no-spaces-at-all-version-2026.exe".into());

    [
        seen(When::PcLocked, Do::Set(off), GoBackWhenItEnds, true, ended("today at 12:10", Why::Over)),
        seen(at("23:00")?, scene("Night"), Stay, true, Last::Ran { at: "yesterday at 23:00".into() }),
        seen(photo, Do::Set(bright), GoBackWhenItEnds, true, Last::Running { since: "14:05".into() }),
        seen(done, Do::Set(green), GoBackAfterMinutes(2), true, ended("today at 12:42", Why::TimeUp)),
        seen(over("gpu", 80.0, 5), Do::Set(red), GoBackWhenItEnds, true, Last::NotYet),
        seen(over("room", 28.0, 10), Do::Set(lit), GoBackWhenItEnds, true, Last::NoReading),
        seen(When::GameRuns, scene("Gaming"), GoBackWhenItEnds, false, Last::NotYet),
        seen(at("7:00")?, scene("Focus"), Stay, true, Last::NoScene),
        seen(long, scene("Work"), GoBackWhenItEnds, true, Last::Waits),
    ]
    .into_iter()
    .collect()
}

fn plugins() -> Snapshot {
    let running = |id: &str, name: &str, setup| {
        id.parse().ok().map(|id| Plugin { id, name: name.into(), state: PluginState::Running, why: None, setup })
    };
    let device = |id: &str, name: &str, model: &str, capabilities| {
        id.parse().ok().map(|id| Device {
            id,
            name: name.into(),
            model: Some(model.into()),
            capabilities,
            health: core::Health::Online,
            reason: None,
            light: LightState::default(),
            wanted: LightState::default(),
            by: None,
            by_hand: false,
            battery: None,
            pointer: None,
            network: None,
            appliance: None,
            switch: None,
            zones: None,
        })
    };
    let desk = vec![CapabilityKind::Pointer, CapabilityKind::Battery];
    let mouse = device("com.controlspawn.logitech:pretend", "PRO X Superlight 2", "Logitech", desk).map(|mouse| Device {
        battery: Battery::new(Some(87), Some(false)).ok(),
        pointer: Pointer::new(Some(1600), Some(2000)).ok(),
        ..mouse
    });
    let mut network = Network::new(Some(true), Some("5G NSA, n78".into()), Some(64), Some(4)).ok();
    if let Some(network) = &mut network {
        network.devices = Some(11);
    }
    let router = device("com.controlspawn.zlt:pretend", "5G router", "ZLT X17M", vec![CapabilityKind::Network]);
    let router = router.map(|router| Device { network, ..router });
    let plug = device("com.example.plug:pretend", "Coffee machine", "Pretend plug", vec![CapabilityKind::Switch]);
    let plug = plug.map(|plug| Device { switch: Switch::new(Some(true), Some(1200), Some(38)).ok(), ..plug });
    let lights = [
        (
            "board",
            "ASUS ROG STRIX B850-F",
            PartKind::Board,
            &[("Sign", 2), ("Connector 1", 48), ("Connector 2", 36), ("Connector 3", 0)][..],
        ),
        ("memory-1", "Corsair Vengeance RGB", PartKind::Memory, &[("Memory", 10)]),
        ("memory-2", "Corsair Vengeance RGB", PartKind::Memory, &[("Memory", 10)]),
        ("card", "ASRock Taichi RX 9070 XT", PartKind::GraphicsCard, &[("Card", 4)]),
    ];
    let lights = lights.into_iter().filter_map(|(id, name, part, zones)| {
        let id = format!("com.controlspawn.openrgb:{id}");
        let zones = zones.iter().map(|(name, lights)| LightZone {
            name: (*name).into(),
            lights: *lights,
            most: name.starts_with("Connector").then_some(120),
            tried: None,
        });
        let zones = zones.collect();
        let found = device(&id, name, "Pretend", vec![CapabilityKind::Zones])?;
        Some(Device { zones: Zones::new(part, zones).ok(), ..found })
    });
    let field = |name: &str, label: &str, hint: &str, filled| Field {
        name: name.into(),
        label: label.into(),
        hint: Some(hint.into()),
        filled,
        optional: name == "key",
    };
    let form = vec![
        field("address", "Address", "What you type in the browser to open the router's page", Filled::Text("192.0.2.1".into())),
        field("password", "Password", "The one of the router's page, not of the Wi-Fi", Filled::Secret(true)),
    ];
    let hint = "32 letters and numbers. Each device has its own";
    let keys = vec![field("key", "Key of a device", hint, Filled::Secret(false))];
    let plugins = [
        running("com.controlspawn.logitech", "Logitech", Vec::new()),
        running("com.controlspawn.yeelight", "Yeelight", Vec::new()),
        running("com.controlspawn.mihome", "Mi Home", keys),
        running("com.controlspawn.openrgb", "OpenRGB", Vec::new()),
        running("com.controlspawn.zlt", "ZLT 5G router", form),
    ];
    Snapshot {
        devices: mouse.into_iter().chain(router).chain(plug).chain(lights).collect(),
        plugins: plugins.into_iter().flatten().collect(),
        // The pretend PC has scenes of its own, except when it has nothing but the core.
        scenes: Vec::new(),
        // The pretend PC has rules of its own.
        rules: Vec::new(),
        lights: Some(core::Lights {
            from_scene: Default::default(),
            on: true,
            look: core::LightsLook::default(),
            own: Default::default(),
            parts: crate::lighting::PARTS.map(crate::lighting::named).to_vec(),
            left_alone: Vec::new(),
            waits: None,
            // The board's third connector has no lights.
            connectors: "com.controlspawn.openrgb:board"
                .parse::<cs_model::DeviceId>()
                .map(|device| core::Connector { device, zone: 3, asked: None })
                .into_iter()
                .collect(),
        }),
        undo: None,
        notes: Vec::new(),
        internet: Some(pretend_line()),
    }
}

/// Lamps that match the PC take its new colour, as the service would tell them to.
pub fn match_lamps(state: &mut State) {
    let color = crate::lighting::colours(state)[0].code();
    for lamp in state.lamps.iter_mut().flatten().filter(|l| l.matches_pc()) {
        lamp.color = color.clone();
    }
}

/// Lights like the owner's: the board's logo, a header with the pump and the radiator, one with the case fans, the
/// memory and the card. In "Movie" the parts have looks of their own.
fn lighting(scene: &str, color: &str, brightness: f64) -> Lighting {
    let zone = |first_led, led_count, header: bool| Zone {
        first_led,
        led_count,
        min_leds: if header { 0 } else { led_count },
        max_leds: if header { 120 } else { led_count },
    };
    let device = |id: &str, kind: &str, zones| LightDevice { id: id.into(), kind: kind.into(), zones: Some(zones) };
    let own = [
        ("board/zone/2", "#5B3DF5"),
        ("board/leds/2+12", "#FF4FA3"),
        ("board/leds/14+36", "#3D6BFF"),
        ("board/zone/0", "#FF4FA3"),
        ("ram", "#3FC8FF"),
        ("gpu", "#FF8A3D"),
    ];
    let looks = own.map(|(part, color)| {
        (part.to_owned(), Look { effect: "Static".into(), color: color.into(), brightness: 1.0, speed: 0.8 })
    });
    Lighting {
        effect: "Static".into(),
        color: color.into(),
        brightness,
        speed: 0.8,
        devices: vec![
            device("board", "Motherboard", vec![zone(0, 2, false), zone(2, 48, true), zone(50, 36, true)]),
            device("ram", "RAM", vec![zone(0, 10, false)]),
            device("gpu", "GPU", vec![zone(0, 4, false)]),
        ],
        part_looks: (scene == "Movie").then(|| looks.into_iter().collect()),
        core_looks: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices;
    use crate::scene_form::Draft;

    #[test]
    fn pretend_rules_can_be_made_switched_and_deleted() {
        let mut pc = state("Gaming");
        let save = |pc: &mut State, rule: Rule| change_rules(pc, &Ask::SaveRule(core::RuleSave { rule, was: None }));
        let list = |pc: &State| pc.rules.clone().unwrap().rules;
        let first = list(&pc)[0].clone();
        assert_ne!(first.last, Last::NotYet);
        save(&mut pc, Rule { enabled: false, ..first.rule.clone() });
        assert_eq!((list(&pc).len(), list(&pc)[0].rule.enabled, &list(&pc)[0].last), (9, false, &first.last));
        save(&mut pc, Rule { then: WhenOver::Stay, ..first.rule.clone() });
        assert_eq!((list(&pc).len(), &list(&pc)[0].last), (9, &Last::NotYet));
        save(&mut pc, Rule { id: "new".parse().unwrap(), ..first.rule.clone() });
        assert_eq!((list(&pc).len(), list(&pc)[9].rule.id.as_str()), (10, "new"));
        change_rules(&mut pc, &Ask::DeleteRule(core::RuleName { id: first.rule.id.clone() }));
        assert!(list(&pc).len() == 9 && list(&pc).iter().all(|seen| seen.rule.id != first.rule.id));
    }

    #[test]
    fn pretend_scenes_can_be_made_renamed_and_deleted() {
        let mut pc = in_state("no-guardian", "Gaming").unwrap();
        let mut late = Draft::new(&choose(&pc, "Night"));
        late.name = "Late".into();
        let save = late.save(&choose(&pc, "Night")).unwrap();
        change_scenes(&mut pc, &Ask::SaveScene(save));
        let names = |pc: &State| pc.core.iter().flat_map(|core| &core.scenes).map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&pc), ["Gaming", "Work", "Movie", "Night", "Late"]);
        // It shows what showed when it was saved.
        let look = |pc: &State| pc.core.as_ref().unwrap().lights.as_ref().unwrap().look.clone();
        assert_eq!(look(&choose(&pc, "Late")), look(&choose(&pc, "Night")));
        assert_eq!(scenes::list(&choose(&pc, "Late")).on, Some("Late"));

        let mut other = Draft::of(&pc.core.as_ref().unwrap().scenes[4]);
        other.name = "Later".into();
        let save = other.save(&pc).unwrap();
        change_scenes(&mut pc, &Ask::SaveScene(save));
        assert_eq!(names(&pc)[3..], ["Night", "Later"]);
        // Overview has the first four.
        assert_eq!(crate::view::home(&pc).scenes, ["Gaming", "Work", "Movie", "Night"]);
        change_scenes(&mut pc, &Ask::PutSceneFirst(core::SceneName { name: "Later".into() }));
        assert_eq!(crate::view::home(&pc).scenes, ["Later", "Gaming", "Work", "Movie"]);
        let gone = Draft::of(&pc.core.as_ref().unwrap().scenes[0]).delete().unwrap();
        change_scenes(&mut pc, &gone);
        assert_eq!(names(&pc).len(), 4);
    }

    #[test]
    fn the_pretend_plug_goes_off_and_stays_off() {
        let plug = |state: &State| {
            let room = devices::in_the_room(state).into_iter();
            room.filter(|d| d.row.icon == crate::view::Icon::Plug).collect::<Vec<_>>()
        };
        let mut pc = state("Gaming");
        let before = plug(&pc);
        assert_eq!(before.len(), 1);
        let id = before[0].panel.plug.clone().unwrap();

        turn_off(&mut pc, &id);
        for pc in [choose(&pc, "Night"), pc] {
            let off = plug(&pc).remove(0);
            assert_eq!((off.row.value.as_str(), off.panel.says.as_str(), off.panel.plug), ("Off", "Off", None));
        }
    }

    #[test]
    fn the_pretend_pc_draws_every_range_with_its_gaps() {
        let pc = state("Gaming");
        for range in history::RANGES {
            for reading in [Reading::CpuTemp, Reading::Hotspot, Reading::Fan(7), Reading::Download] {
                let chart = history::page(&pc, reading, range).chart;
                assert!(chart.empty.is_empty() && chart.path.matches('M').count() > 1, "{reading:?} {range:?}");
            }
        }
        let short = State { history: Arc::new(readings(&pc, history::HOUR)), ..pc };
        let day = history::page(&short, Reading::CpuTemp, history::Range::Day).chart;
        assert!(day.path.is_empty() && day.empty.contains("one hour"), "{}", day.empty);
        let hotspot = history::page(&short, Reading::Hotspot, history::Range::HalfHour).chart;
        assert!(hotspot.empty.contains("no history of this reading"), "{}", hotspot.empty);
    }

    #[test]
    fn the_core_alone_has_scenes_that_only_change_its_lights() {
        for what in ["no-guardian", "service-version"] {
            let before = in_state(what, "Gaming").unwrap();
            let night = choose(&before, "Night");
            assert_eq!((scenes::list(&before).on, scenes::list(&night).on), (Some("Gaming"), Some("Night")));
            assert_eq!(night, in_state(what, "Night").unwrap());
            assert_ne!(night.lighting, before.lighting);
            assert_eq!((&night.service, night.core.unwrap().devices), (&before.service, before.core.unwrap().devices));
        }
    }

    #[test]
    fn a_scene_leaves_a_plug_that_is_on_alone() {
        let night = choose(&state("Gaming"), "Night");
        assert_eq!(night, state("Night"));
    }
}
