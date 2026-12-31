//! The PC's lights: which part shows what, and what a change does. The effects themselves run in the service. The
//! picture stands still for now and shows an effect with several colours by spreading them over the parts.

use cs_ipc::core::{Ask, Asked, ConnectorLights, EveryPart, Health, LightPart, Lights, LightsLook, PartLook, PluginState, Tried};
use cs_model::{DeviceId, PartKind, Place};

use crate::health::Service;
use crate::scene::{Colours, LIGHTS, Light, Rgb};
use crate::state::{LightDevice, Lighting, Look, State};

pub const PARTS: [Light; LIGHTS] = [Light::CaseFans, Light::Radiator, Light::Pump, Light::Memory, Light::Card, Light::Board];

/// What the parts are called, in the order of [`PARTS`].
pub const PART_NAMES: [&str; LIGHTS] = ["Case fans", "Radiator", "Pump", "Memory", "Graphics card", "Board sign"];

pub struct Effect {
    /// Its name in the service.
    pub id: &'static str,
    pub name: &'static str,
    /// It shows the colour the user picked. The others bring their own.
    pub picks_colour: bool,
    pub colours: [Rgb; 5],
}

const OWN: [Rgb; 5] = [Rgb::WARM; 5];
const NORTHERN: [Rgb; 5] = [Rgb(14, 110, 96), Rgb(41, 252, 168), Rgb(40, 170, 204), Rgb(166, 101, 246), Rgb(41, 252, 168)];
const SPECTRUM: [Rgb; 5] = [Rgb(255, 49, 90), Rgb(255, 186, 50), Rgb(83, 224, 142), Rgb(88, 138, 255), Rgb(189, 100, 245)];
const FLAMES: [Rgb; 5] = [Rgb(202, 41, 7), Rgb(255, 100, 14), Rgb(255, 154, 19), Rgb(255, 200, 90), Rgb(255, 80, 10)];
const SEA: [Rgb; 5] = [Rgb(9, 80, 160), Rgb(9, 109, 173), Rgb(48, 221, 208), Rgb(130, 238, 230), Rgb(9, 109, 173)];
const CANDLE: [Rgb; 5] = [Rgb(200, 90, 20), Rgb(255, 150, 60), Rgb(255, 185, 77), Rgb(255, 226, 163), Rgb(255, 150, 60)];
const HEAT: [Rgb; 5] = [Rgb(54, 160, 255), Rgb(54, 207, 255), Rgb(46, 220, 134), Rgb(255, 160, 43), Rgb(255, 45, 45)];
const NONE: [Rgb; 5] = [Rgb::DARK; 5];

/// The first six stand on the page, the rest are under "More effects".
pub const EFFECTS: [Effect; 19] = {
    const fn effect(id: &'static str, name: &'static str, picks_colour: bool, colours: [Rgb; 5]) -> Effect {
        Effect { id, name, picks_colour, colours }
    }
    [
        effect("Static", "Solid", true, OWN),
        effect("Breathing", "Breathing", true, OWN),
        effect("Aurora", "Aurora", false, NORTHERN),
        effect("RainbowWave", "Rainbow", false, SPECTRUM),
        effect("Comet", "Comet", false, NORTHERN),
        effect("Smart", "Temperature", false, HEAT),
        effect("ColorCycle", "Colour cycle", false, SPECTRUM),
        effect("Plasma", "Plasma", false, SPECTRUM),
        effect("Scanner", "Scanner", false, NORTHERN),
        effect("Fire", "Fire", false, FLAMES),
        effect("OceanRipple", "Ocean", false, SEA),
        effect("Rain", "Rain", false, NORTHERN),
        effect("Candle", "Candle", false, CANDLE),
        effect("StarryNight", "Starry night", true, OWN),
        effect("Heartbeat", "Heartbeat", true, OWN),
        effect("LoadMeters", "Load meters", false, HEAT),
        effect("Music", "Music", false, SPECTRUM),
        effect("Adaptive", "Screen", false, SPECTRUM),
        effect("Off", "Off", false, NONE),
    ]
};

pub fn effect(id: &str) -> Option<usize> {
    EFFECTS.iter().position(|e| e.id == id)
}

/// The look of the whole PC, which every part without its own follows.
pub fn whole(lighting: &Lighting) -> Look {
    Look {
        effect: lighting.effect.clone(),
        color: lighting.color.clone(),
        brightness: lighting.brightness,
        speed: lighting.speed,
    }
}

/// The name the core has for a part of the picture.
pub fn named(part: Light) -> LightPart {
    match part {
        Light::CaseFans => LightPart::CaseFans,
        Light::Radiator => LightPart::Radiator,
        Light::Pump => LightPart::Pump,
        Light::Memory => LightPart::Memory,
        Light::Card => LightPart::GraphicsCard,
        Light::Board => LightPart::Board,
    }
}

/// The looks the core has, when this is what the PC shows. With only the core there is no other.
pub fn of_core(state: &State) -> Option<&Lights> {
    let lights = state.core.as_ref()?.lights.as_ref()?;
    (state.service == Service::Absent || (lights.on && lights.waits.is_none())).then_some(lights)
}

/// Whether the plugin runs, or starts, and no list has come yet. Then nobody can say that there are no lights. Once it
/// has said what is wrong, such as that OpenRGB isn't running, that counts.
pub fn looking(state: &State) -> bool {
    let plugin = state.core.iter().flat_map(|core| &core.plugins).find(|p| p.id.as_str() == "com.controlspawn.openrgb");
    let waits = plugin.is_some_and(|plugin| match plugin.state {
        PluginState::Starting | PluginState::Restarting => true,
        PluginState::Running => plugin.why.is_none(),
        PluginState::Off | PluginState::GaveUp => false,
    });
    waits && found(state).is_empty()
}

/// Whether the core has found no lights for this part.
pub fn missing(state: &State, part: Light) -> bool {
    !looking(state) && of_core(state).is_some_and(|lights| !lights.parts.contains(&named(part)))
}

/// Whether this part has lights that keep the colours they have, whatever is picked.
pub fn left_alone(state: &State, part: Light) -> bool {
    of_core(state).is_some_and(|lights| lights.left_alone.contains(&named(part)))
}

/// Puts the core's looks in the place of today's.
pub fn use_core(state: &mut State) {
    let Some(lights) = of_core(state) else { return };
    let look = from_core(&lights.look);
    let own = PARTS.map(|part| lights.own.get(&named(part)).map(from_core));
    let lighting = &mut state.lighting;
    (lighting.effect, lighting.color) = (look.effect, look.color);
    (lighting.speed, lighting.brightness) = (look.speed, look.brightness);
    (lighting.part_looks, lighting.core_looks) = (None, Some(own));
}

fn from_core(LightsLook { effect, color, speed, brightness }: &LightsLook) -> Look {
    Look { effect: effect.clone(), color: color.to_string(), brightness: *brightness, speed: *speed }
}

/// None when the colour isn't one. The core checks the rest.
fn to_core(Look { effect, color, brightness, speed }: Look) -> Option<LightsLook> {
    Some(LightsLook { effect, color: color.parse().ok()?, speed, brightness })
}

/// What the core is asked for a change on the page: of one part, or with `None` of all of them. Without a change the
/// part follows the whole PC again.
pub fn ask(lighting: &Lighting, part: Option<Light>, change: Option<&Change>) -> Option<Ask> {
    let Some(part) = part else {
        let look = to_core(change?.on(whole(lighting)))?;
        return Some(Ask::SetEveryPart(EveryPart { look }));
    };
    let look = match change {
        Some(change) => Some(to_core(change.on(own(lighting, part).cloned().unwrap_or_else(|| whole(lighting))))?),
        None => None,
    };
    Some(Ask::SetPart(PartLook { part: named(part), look }))
}

/// Who sets the colours of the lights that a plugin found: the core, and what the user should know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setter {
    pub core: bool,
    pub words: String,
    pub trouble: bool,
}

pub fn setter(state: &State) -> Option<Setter> {
    let lights = state.core.as_ref()?.lights.as_ref()?;
    let (words, trouble) = match &lights.waits {
        Some(why) if lights.on => (why.clone(), true),
        _ if lights.on => ("The lights stay as they are when you close this window.".into(), false),
        _ => ("Off: this window leaves the lights alone.".into(), false),
    };
    Some(Setter { core: lights.on, words, trouble })
}

/// The look a part has of its own, if it has one.
pub fn own(lighting: &Lighting, part: Light) -> Option<&Look> {
    if let Some(looks) = &lighting.core_looks {
        return PARTS.iter().zip(looks).find(|(at, _)| **at == part)?.1.as_ref();
    }
    let looks = lighting.part_looks.as_ref()?;
    // The narrowest name wins, as in the service.
    names(lighting, part).iter().rev().find_map(|name| looks.get(name))
}

pub fn colours(state: &State) -> Colours {
    let lighting = &state.lighting;
    let whole = whole(lighting);
    // Colours nobody has heard of lately glow faintly: the picture shouldn't pass them off as now.
    let fresh = if state.service == Service::Old && of_core(state).is_none() { 0.35 } else { 1.0 };
    PARTS.map(|part| {
        let look = own(lighting, part).unwrap_or(&whole);
        let shown = match effect(&look.effect).map(|i| &EFFECTS[i]) {
            Some(Effect { id: "Smart", colours, .. }) => {
                let heat = ((state.system.cpu_temp.unwrap_or(45.0) - 30.0) / 60.0 * 4.0).clamp(0.0, 3.999);
                colours[heat as usize].towards(colours[heat as usize + 1], heat.fract() as f32)
            }
            Some(effect) if !effect.picks_colour => effect.colours[part as usize % effect.colours.len()],
            _ => Rgb::parse(&look.color).unwrap_or(Rgb::WARM),
        };
        shown.dimmed(look.brightness * fresh)
    })
}

/// A connector where the user can say how many lights hang on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Free {
    /// Tells this one from the others.
    pub key: String,
    pub device: DeviceId,
    pub zone: u8,
    pub most: u16,
    /// The part and the connector, as they name themselves.
    pub name: String,
    pub words: String,
    pub trouble: bool,
}

impl Free {
    /// What to ask the core for what was typed in, or what to tell the user.
    pub fn ask(&self, typed: &str) -> Result<Ask, String> {
        let lights = typed.trim().parse::<u16>().ok().filter(|lights| *lights <= self.most);
        let lights = lights.ok_or_else(|| format!("Type a number from 0 to {}.", self.most))?;
        Ok(Ask::SetConnector(ConnectorLights { device: self.device.clone(), zone: self.zone, lights }))
    }
}

pub fn connectors(state: &State) -> Vec<Free> {
    let Some(core) = &state.core else { return Vec::new() };
    let Some(lights) = &core.lights else { return Vec::new() };
    let found = lights.connectors.iter().filter_map(|connector| {
        let device = core.devices.iter().find(|device| device.id == connector.device)?;
        let zone = device.zones.as_ref()?.zones().get(usize::from(connector.zone))?;
        let most = zone.most?;
        let words = match connector.asked {
            None => "No lights yet.".to_owned(),
            Some(Asked { lights: n, state: Tried::Waiting }) if !lights.on => {
                format!("{n} saved. It's sent when the colours are set here.")
            }
            Some(Asked { lights: n, state: Tried::Waiting }) => match &lights.waits {
                Some(why) => format!("{n} saved, and it waits. {why}"),
                None => format!("{n} saved. It's sent in a moment."),
            },
            Some(Asked { lights: n, state: Tried::Trying }) => format!("Setting it to {n}…"),
            Some(Asked { lights: n, state: Tried::Taken }) if n == zone.lights => format!("Set to {n}."),
            Some(Asked { lights: n, state: Tried::Taken }) => format!("It has {} now. You saved {n}.", zone.lights),
            Some(Asked { lights: n, state: Tried::Refused }) => {
                format!("Setting it to {n} didn't work. It isn't tried again unless you save a number.")
            }
        };
        Some(Free {
            key: format!("{}/{}", connector.device, connector.zone),
            device: connector.device.clone(),
            zone: connector.zone,
            most,
            name: format!("{}, {}", device.name, zone.name),
            words,
            trouble: connector.asked.is_some_and(|asked| asked.state == Tried::Refused),
        })
    });
    found.collect()
}

/// A part of the PC whose lights a plugin found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub words: String,
    pub trouble: bool,
    /// It has a connector to ask about.
    pub asks: bool,
}

/// Real parts, by the names they give themselves. The six of the picture are what today's app makes of them.
pub fn found(state: &State) -> Vec<Found> {
    let devices = state.core.iter().flat_map(|core| &core.devices);
    let spares_memory = left_alone(state, Light::Memory);
    let parts = devices.filter(|d| Place::of(&d.capabilities, d.zones.as_ref().map(|z| z.part), true) == Place::Lighting);
    let found = parts.map(|device| {
        let here = matches!(device.health, Health::Online | Health::Slow);
        let words = match device.zones.as_ref().filter(|_| here) {
            Some(zones) => {
                let lights = match zones.lights() {
                    1 => "1 light".to_owned(),
                    count => format!("{count} lights"),
                };
                // A connector says 0 until somebody told OpenRGB what hangs on it. Often that is nothing.
                match zones.zones().iter().filter(|zone| zone.lights == 0).count() {
                    0 if spares_memory && zones.part == PartKind::Memory => format!("{lights}, own colours for now"),
                    0 => lights,
                    1 => format!("{lights}, one free connector"),
                    free => format!("{lights}, {free} free connectors"),
                }
            }
            None => device.reason.clone().unwrap_or_else(|| "Not responding".into()),
        };
        let lights = state.core.as_ref().and_then(|core| core.lights.as_ref());
        let asks = here && lights.is_some_and(|lights| lights.connectors.iter().any(|c| c.device == device.id));
        Found { name: device.name.clone(), words, trouble: !here, asks }
    });
    found.collect()
}

/// What the user changed. The rest stays.
#[derive(Debug, Clone, Default)]
pub struct Change {
    pub effect: Option<String>,
    pub color: Option<String>,
    pub brightness: Option<f64>,
    pub speed: Option<f64>,
}

impl Change {
    pub(crate) fn on(&self, mut look: Look) -> Look {
        look.effect = self.effect.clone().unwrap_or(look.effect);
        look.color = self.color.clone().unwrap_or(look.color);
        look.brightness = self.brightness.unwrap_or(look.brightness);
        look.speed = self.speed.unwrap_or(look.speed);
        look
    }
}

/// Changes one part, or with `None` the whole PC. After a change of the whole PC no part has a look of its own.
pub fn change(lighting: &mut Lighting, part: Option<Light>, change: &Change) {
    let Some(part) = part else {
        let look = change.on(whole(lighting));
        (lighting.effect, lighting.color, lighting.brightness, lighting.speed) =
            (look.effect, look.color, look.brightness, look.speed);
        lighting.part_looks = None;
        return;
    };
    let look = change.on(own(lighting, part).cloned().unwrap_or_else(|| whole(lighting)));
    // Two sticks of memory are two devices, and both change.
    let narrowest: Vec<String> = lighting
        .devices
        .iter()
        .flat_map(places)
        .filter(|(light, _)| *light == part)
        .filter_map(|(_, mut names)| names.pop())
        .collect();
    lighting.part_looks.get_or_insert_default().extend(narrowest.into_iter().map(|name| (name, look.clone())));
}

/// Lets a part follow the whole PC again.
pub fn follow(lighting: &mut Lighting, part: Light) {
    let names = names(lighting, part);
    if let Some(looks) = &mut lighting.part_looks {
        looks.retain(|name, _| !names.contains(name));
    }
}

/// Every name under which a part's lights may have a look of their own, from wide to narrow.
fn names(lighting: &Lighting, part: Light) -> Vec<String> {
    lighting.devices.iter().flat_map(places).filter(|(light, _)| *light == part).flat_map(|(_, names)| names).collect()
}

/// The first used header of the board carries the pump's ring of 12 LEDs and then the radiator fans, the second the
/// case fans: the same reading as `SpatialEffects.PartName` and `Pieces` in the service.
fn places(device: &LightDevice) -> Vec<(Light, Vec<String>)> {
    let id = &device.id;
    let kind = device.kind.to_lowercase();
    if kind.contains("ram") || kind.contains("memory") {
        return vec![(Light::Memory, vec![id.clone()])];
    }
    if kind.contains("gpu") || kind.contains("graphics") {
        return vec![(Light::Card, vec![id.clone()])];
    }
    if !kind.contains("motherboard") {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut headers = 0;
    for (index, zone) in device.zones.iter().flatten().enumerate() {
        let wide = vec![id.clone(), format!("{id}/zone/{index}")];
        if zone.max_leds <= zone.min_leds {
            found.push((Light::Board, wide));
            continue;
        }
        if zone.led_count == 0 {
            continue;
        }
        let piece =
            |first: u32, count: u32| wide.iter().cloned().chain([format!("{id}/leds/{first}+{count}")]).collect::<Vec<_>>();
        match headers {
            0 => {
                found.push((Light::Pump, piece(zone.first_led, 12)));
                if zone.led_count > 12 {
                    found.push((Light::Radiator, piece(zone.first_led + 12, zone.led_count - 12)));
                }
            }
            1 => found.push((Light::CaseFans, wide)),
            _ => {}
        }
        headers += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn blue_of(state: &State) -> [u8; LIGHTS] {
        colours(state).map(|c| c.2)
    }

    #[test]
    fn every_part_can_have_its_own_colour() {
        let mut state = demo::state("Gaming");
        let paint = |color: &str| Change { effect: Some("Static".into()), color: Some(color.into()), ..Change::default() };
        change(&mut state.lighting, None, &paint("#0000FF"));
        assert_eq!(colours(&state), [Rgb(0, 0, 255); LIGHTS]);
        for (i, part) in PARTS.into_iter().enumerate() {
            change(&mut state.lighting, Some(part), &paint(&format!("#00000{}", i + 1)));
        }
        assert_eq!(blue_of(&state), [1, 2, 3, 4, 5, 6]);
        follow(&mut state.lighting, Light::Pump);
        assert_eq!(blue_of(&state), [1, 2, 255, 4, 5, 6]);
        change(&mut state.lighting, None, &paint("#000009"));
        assert_eq!(blue_of(&state), [9; LIGHTS], "the whole PC means every part");
    }

    /// Names as the service writes them, for a board with its sign, a header with the pump and three radiator fans,
    /// one with the case fans, and an empty one.
    #[test]
    fn finds_the_parts_as_the_service_names_them() {
        let lighting = demo::state("Gaming").lighting;
        let narrow = PARTS.map(|part| names(&lighting, part).pop().unwrap_or_default());
        assert_eq!(narrow, ["board/zone/2", "board/leds/14+36", "board/leds/2+12", "ram", "gpu", "board/zone/0"]);
        assert_eq!(names(&lighting, Light::Pump), ["board", "board/zone/1", "board/leds/2+12"]);
    }

    #[test]
    fn a_change_keeps_what_it_does_not_name() {
        let mut lighting = demo::state("Gaming").lighting;
        change(&mut lighting, Some(Light::Card), &Change { brightness: Some(0.5), ..Change::default() });
        let card = own(&lighting, Light::Card).unwrap();
        assert_eq!((card.effect.as_str(), card.color.as_str(), card.brightness), ("Static", "#FF5A1F", 0.5));
        assert_eq!(own(&lighting, Light::Memory), None);
    }

    #[test]
    fn the_core_s_looks_show_and_changes_go_back_to_it() {
        let mut state = demo::state("Gaming");
        let lights = state.core.as_mut().and_then(|core| core.lights.as_mut()).unwrap();
        let blue = LightsLook { color: "#0000FF".parse().unwrap(), ..LightsLook::default() };
        lights.own.insert(LightPart::Pump, blue.clone());
        lights.parts.retain(|part| *part != LightPart::Radiator);
        use_core(&mut state);
        assert_eq!(blue_of(&state), [31, 31, 255, 31, 31, 31]);
        assert!(missing(&state, Light::Radiator) && !missing(&state, Light::Pump));
        assert!(!PARTS.iter().any(|part| left_alone(&state, *part)));
        let lights = state.core.as_mut().and_then(|core| core.lights.as_mut()).unwrap();
        lights.left_alone.push(LightPart::Memory);
        assert!(left_alone(&state, Light::Memory));
        assert_eq!(found(&state).iter().filter(|found| found.words.ends_with("own colours for now")).count(), 2);

        let dimmer = Change { brightness: Some(0.5), ..Change::default() };
        let half = |look: &LightsLook| LightsLook { brightness: 0.5, ..look.clone() };
        // A part without its own starts from the whole PC's, one with its own from that.
        for (part, part_named, from) in
            [(Light::Pump, LightPart::Pump, blue), (Light::Card, LightPart::GraphicsCard, LightsLook::default())]
        {
            let wanted = PartLook { part: part_named, look: Some(half(&from)) };
            assert_eq!(ask(&state.lighting, Some(part), Some(&dimmer)), Some(Ask::SetPart(wanted)));
        }
        let follow = PartLook { part: LightPart::Pump, look: None };
        assert_eq!(ask(&state.lighting, Some(Light::Pump), None), Some(Ask::SetPart(follow)));
        let every = EveryPart { look: half(&LightsLook::default()) };
        assert_eq!(ask(&state.lighting, None, Some(&dimmer)), Some(Ask::SetEveryPart(every)));
        assert_eq!(ask(&state.lighting, None, None), None);
    }

    #[test]
    fn found_parts_say_how_many_lights_they_have() {
        let mut state = demo::state("Gaming");
        let words: Vec<_> = found(&state).into_iter().map(|part| part.words).collect();
        assert_eq!(words, ["86 lights, one free connector", "10 lights", "10 lights", "4 lights"]);
        let card = state.core.as_mut().unwrap().devices.iter_mut().rfind(|d| d.zones.is_some()).unwrap();
        (card.health, card.reason) = (Health::Offline, Some("OpenRGB isn't running on this PC.".into()));
        let card = found(&state).pop().unwrap();
        assert_eq!((card.words.as_str(), card.trouble), ("OpenRGB isn't running on this PC.", true));
        assert_eq!(found(&State::default()), []);
    }

    #[test]
    fn a_free_connector_takes_a_number_up_to_its_limit() {
        let mut state = demo::state("Gaming");
        let free = connectors(&state);
        assert_eq!(free.len(), 1);
        assert_eq!((free[0].name.as_str(), free[0].most), ("ASUS ROG STRIX B850-F, Connector 3", 120));
        assert_eq!((free[0].words.as_str(), free[0].trouble), ("No lights yet.", false));
        assert_eq!(found(&state).iter().map(|part| part.asks).collect::<Vec<_>>(), [true, false, false, false]);
        for wrong in ["", "-1", "121", "1.5", "many", "70000"] {
            assert_eq!(free[0].ask(wrong), Err("Type a number from 0 to 120.".to_owned()), "{wrong}");
        }
        let wanted = ConnectorLights { device: free[0].device.clone(), zone: 3, lights: 120 };
        assert_eq!(free[0].ask(" 120 "), Ok(Ask::SetConnector(wanted)));

        let lights = state.core.as_mut().and_then(|core| core.lights.as_mut()).unwrap();
        lights.connectors[0].asked = Some(Asked { lights: 30, state: Tried::Refused });
        let free = connectors(&state);
        assert!(free[0].trouble && free[0].words.contains("30 didn't work"), "{}", free[0].words);
        assert_eq!(connectors(&State::default()), []);
    }

    #[test]
    fn it_looks_for_lights_until_the_first_list() {
        let mut state = demo::state("Gaming");
        assert!(!looking(&state), "they are there");
        let core = state.core.as_mut().unwrap();
        core.devices.clear();
        core.lights.as_mut().unwrap().parts.clear();
        let openrgb = |state: &mut State, to: PluginState, why: Option<&str>| {
            let plugins = &mut state.core.as_mut().unwrap().plugins;
            let plugin = plugins.iter_mut().find(|p| p.id.as_str() == "com.controlspawn.openrgb").unwrap();
            (plugin.state, plugin.why) = (to, why.map(str::to_owned));
        };
        for (to, why, wanted) in [
            (PluginState::Starting, None, true),
            (PluginState::Running, None, true),
            (PluginState::Running, Some("OpenRGB isn't running on this PC."), false),
            (PluginState::Running, Some("OpenRGB is running, but it found no lights."), false),
            (PluginState::Off, None, false),
        ] {
            openrgb(&mut state, to, why);
            assert_eq!(looking(&state), wanted, "{to:?} {why:?}");
            assert_eq!(missing(&state, Light::Board), !wanted);
        }
    }

    #[test]
    fn a_hotter_pc_looks_hotter() {
        let mut state = demo::state("Gaming");
        change(&mut state.lighting, None, &Change { effect: Some("Smart".into()), ..Change::default() });
        state.system.cpu_temp = Some(30.0);
        let cool = colours(&state)[0];
        state.system.cpu_temp = Some(95.0);
        let hot = colours(&state)[0];
        assert!(cool.2 > cool.0 && hot.0 > hot.2, "{cool:?} {hot:?}");
    }

    #[test]
    fn an_effect_we_do_not_know_shows_the_picked_colour() {
        let mut state = demo::state("Gaming");
        change(&mut state.lighting, None, &Change { effect: Some("New one".into()), ..Change::default() });
        assert_eq!(colours(&state), [Rgb(255, 90, 31); LIGHTS]);
        change(&mut state.lighting, None, &Change { effect: Some("Off".into()), ..Change::default() });
        assert_eq!(colours(&state), [Rgb::DARK; LIGHTS]);
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        let [before, alone] = crate::nothing::states();
        for state in [&before, &alone] {
            assert!(found(state).is_empty() && connectors(state).is_empty());
            crate::nothing::nameless(&crate::nothing::said(&setter(state)));
        }
        // Once the core has looked, every part of the picture is one it didn't find.
        assert!(PARTS.into_iter().all(|part| missing(&alone, part)));
        for effect in &EFFECTS {
            crate::nothing::nameless(effect.name);
        }
    }
}
