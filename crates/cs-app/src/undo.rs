//! Ten seconds to take back a change of a look, a lamp or a scene.
//!
//! There is no way in here to say anything about a plug or about heat: [`Revert`] only knows lights. A lamp that can also
//! cut the power or heat isn't offered at all.

use std::time::{Duration, Instant};

use cs_ipc::core::{self as wire, Ask, By, EveryPart, PartLook};
use cs_model::{LightSet, LightState};

use crate::demo;
use crate::devices::{self, LampChange, Which};
use crate::lighting::{self, Change, PART_NAMES, PARTS};
use crate::scene::Light;
use crate::state::{Lamp, Lighting, State};

pub const FOR: Duration = Duration::from_secs(10);

/// How a change is taken back. The first three are the pretend PC's, the last goes to the core.
#[derive(Debug, Clone, PartialEq)]
pub enum Revert {
    Lighting(Box<Lighting>),
    Lamp { at: usize, before: Box<Lamp> },
    Scene(Box<State>),
    Core(Vec<Ask>),
}

/// One change that can be taken back.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Changes of the same control count as one.
    key: String,
    /// The line that says what was changed.
    pub line: String,
    pub revert: Revert,
}

/// Only the last change can be taken back.
#[derive(Debug, Default)]
pub struct Undo {
    offer: Option<(Step, Instant)>,
}

impl Undo {
    /// A slider sends many changes. Undo goes back to before the first of them.
    pub fn offer(&mut self, mut step: Step, now: Instant) {
        if let Some((old, until)) = self.offer.take()
            && old.key == step.key
            && now < until
        {
            step.revert = old.revert;
        }
        self.offer = Some((step, now + FOR));
    }

    /// Empty when there is nothing to take back.
    pub fn line(&self) -> &str {
        self.offer.as_ref().map_or("", |(step, _)| &step.line)
    }

    pub fn expire(&mut self, now: Instant) {
        if self.offer.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.offer = None;
        }
    }

    /// Once, and not after its time.
    pub fn take(&mut self, now: Instant) -> Option<Revert> {
        self.expire(now);
        self.offer.take().map(|(step, _)| step.revert)
    }

    /// The core went away or said no. What would have gone to it is not offered any more.
    pub fn forget_core(&mut self) {
        if matches!(&self.offer, Some((Step { revert: Revert::Core(_), .. }, _))) {
            self.offer = None;
        }
    }

    pub fn clear(&mut self) {
        self.offer = None;
    }
}

/// Takes it back on the pretend PC, or says what to ask the core.
pub fn apply(revert: Revert, state: &mut State) -> Vec<Ask> {
    match revert {
        Revert::Lighting(before) => {
            state.lighting = *before;
            demo::match_lamps(state);
        }
        Revert::Lamp { at, before } => {
            if let Some(lamp) = state.lamps.as_mut().and_then(|lamps| lamps.get_mut(at)) {
                *lamp = *before;
                demo::match_lamps(state);
            }
        }
        // Only what a scene changes. A plug that was turned off since stays off.
        Revert::Scene(before) => {
            (state.lighting, state.lamps, state.automations) = (before.lighting, before.lamps, before.automations);
            // Fans that something forced to full speed since are left as they are.
            if state.health == before.health {
                (state.fan_mode, state.fans) = (before.fan_mode, before.fans);
            }
        }
        Revert::Core(asks) => return asks,
    }
    Vec::new()
}

/// A scene of the pretend PC. None when it changed nothing.
pub fn scene(before: &State, after: &State, name: &str) -> Option<Step> {
    let same = before.lighting == after.lighting && before.lamps == after.lamps && before.automations == after.automations;
    (!same).then(|| Step {
        key: "scene".into(),
        line: format!("{name} scene is on."),
        revert: Revert::Scene(Box::new(before.clone())),
    })
}

/// A change on the Lighting page, of one part or with `None` of the whole PC. Without a change the part's own look is
/// thrown away.
pub fn look(before: &State, part: Option<Light>, change: Option<&Change>, pretend: bool) -> Option<Step> {
    let lighting = &before.lighting;
    let own = part.and_then(|part| lighting::own(lighting, part));
    let any_own = PARTS.iter().any(|part| lighting::own(lighting, *part).is_some());
    let nothing = match (part, change) {
        (Some(_), None) => own.is_none(),
        (Some(_), Some(change)) => own.is_some_and(|own| change.on(own.clone()) == *own),
        (None, Some(change)) => !any_own && change.on(lighting::whole(lighting)) == lighting::whole(lighting),
        (None, None) => true,
    };
    if nothing {
        return None;
    }
    let name = part.and_then(|part| PARTS.iter().position(|p| *p == part)).map_or("the whole PC", |i| PART_NAMES[i]);
    let (field, line) = match change {
        None => ("follow", format!("{name} follows the whole PC.")),
        Some(change) => {
            let (field, what) = match change {
                Change { effect: Some(_), .. } => ("effect", "Effect"),
                Change { color: Some(_), .. } => ("colour", "Colour"),
                Change { brightness: Some(_), .. } => ("brightness", "Brightness"),
                _ => ("speed", "Speed"),
            };
            // A change of the whole PC throws the parts' own looks away, and undo brings them back.
            let parts = if part.is_none() && any_own { ". The parts' own looks are gone" } else { "" };
            (field, format!("{what} of {name} changed{parts}."))
        }
    };
    let revert = if pretend {
        Revert::Lighting(Box::new(lighting.clone()))
    } else {
        Revert::Core(core_looks(before.core.as_ref()?.lights.as_ref()?, part))
    };
    Some(Step { key: format!("look {name} {field}"), line, revert })
}

/// What puts the core's looks back as they are now.
fn core_looks(lights: &wire::Lights, part: Option<Light>) -> Vec<Ask> {
    let own = |part| Ask::SetPart(PartLook { part, look: lights.own.get(&part).cloned() });
    match part {
        Some(part) => vec![own(lighting::named(part))],
        // Every part first, then each look of its own again.
        None => {
            let every = Ask::SetEveryPart(EveryPart { look: lights.look.clone() });
            std::iter::once(every).chain(lights.own.keys().map(|part| own(*part))).collect()
        }
    }
}

/// A change of a lamp. None when it changes nothing, or when nobody knows what it showed before.
pub fn lamp(before: &State, device: &devices::Device, change: &LampChange) -> Option<Step> {
    let shown = device.panel.lamp.as_ref()?;
    if !devices::only_a_lamp(before, &shown.which) {
        return None;
    }
    let name = &device.row.name;
    let (field, line) = match change {
        LampChange { on: Some(on), .. } => ("power", format!("{name} is {}.", if *on { "on" } else { "off" })),
        LampChange { brightness: Some(_), .. } => ("brightness", format!("Brightness of {name} changed.")),
        LampChange { colour: Some(_), .. } => ("colour", format!("Colour of {name} changed.")),
        LampChange { matches_pc: Some(true), .. } => ("match", format!("{name} follows the PC.")),
        _ => ("match", format!("{name} no longer follows the PC.")),
    };
    let (key, revert) = match &shown.which {
        Which::Service(at) => {
            let was = before.lamps.as_ref()?.get(*at)?;
            let mut now = was.clone();
            devices::change(&mut now, change);
            if now == *was {
                return None;
            }
            (format!("lamp {at} {field}"), Revert::Lamp { at: *at, before: Box::new(was.clone()) })
        }
        Which::Core(id) => {
            let lamp = before.core.as_ref()?.devices.iter().find(|d| d.id == *id)?;
            (format!("lamp {id} {field}"), Revert::Core(vec![core_lamp(lamp, change)?]))
        }
    };
    Some(Step { key, line, revert })
}

fn core_lamp(lamp: &wire::Device, change: &LampChange) -> Option<Ask> {
    // Something else had it, and giving it back shows that again.
    if !lamp.by_hand && !matches!(lamp.by, None | Some(By::App | By::Outside)) {
        return Some(Ask::GiveBack { device: lamp.id.clone() });
    }
    let (wanted, light) = (&lamp.wanted, &lamp.light);
    let mut back = LightState::default();
    if change.on.is_some() {
        back.on = Some(wanted.on.or(light.on)?);
    }
    if change.brightness.is_some() {
        back.brightness = Some(wanted.brightness.or(light.brightness)?);
    }
    if change.colour.is_some() {
        let tone = if wanted.color.is_some() || wanted.kelvin.is_some() { wanted } else { light };
        back.color = tone.color;
        back.kelvin = tone.kelvin.filter(|_| tone.color.is_none());
        if back.color.is_none() && back.kelvin.is_none() {
            return None;
        }
    }
    if back == LightState::default() {
        return None;
    }
    Some(Ask::SetLight { device: lamp.id.clone(), set: LightSet::new(back).ok()? })
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::{LightPart, LightsLook};
    use serde_json::json;

    use super::*;
    use crate::scene::Rgb;

    fn paint(color: &str) -> Change {
        Change { color: Some(color.into()), ..Change::default() }
    }

    fn dim(brightness: f64) -> LampChange {
        LampChange { brightness: Some(brightness), ..LampChange::default() }
    }

    #[test]
    fn it_lasts_ten_seconds_and_works_once() {
        let state = demo::state("Gaming");
        let step = look(&state, None, Some(&paint("#0000FF")), true).unwrap();
        let start = Instant::now();
        let mut undo = Undo::default();
        undo.offer(step.clone(), start);
        undo.expire(start + FOR - Duration::from_millis(1));
        assert_eq!(undo.line(), "Colour of the whole PC changed.");
        undo.expire(start + FOR);
        assert_eq!(undo.line(), "");
        assert_eq!(undo.take(start + FOR), None);
        undo.offer(step.clone(), start);
        assert_eq!(undo.take(start + FOR), None, "too late, also before the clock was looked at");
        undo.offer(step, start);
        assert!(undo.take(start).is_some());
        assert_eq!(undo.take(start), None);
    }

    #[test]
    fn a_dragged_slider_goes_back_to_where_it_started() {
        let mut state = demo::state("Gaming");
        let (start, mut undo) = (Instant::now(), Undo::default());
        let room = devices::all(&state);
        let lamp_at = room.iter().position(|d| d.row.name == "Room lamp").unwrap();
        for (i, brightness) in [0.5, 0.3, 0.1].into_iter().enumerate() {
            let device = devices::all(&state).remove(lamp_at);
            undo.offer(lamp(&state, &device, &dim(brightness)).unwrap(), start + Duration::from_secs(i as u64));
            devices::change(&mut state.lamps.as_mut().unwrap()[0], &dim(brightness));
        }
        assert!(apply(undo.take(start + Duration::from_secs(3)).unwrap(), &mut state).is_empty());
        assert_eq!(state.lamps.as_ref().unwrap()[0].brightness, 70);
        // Another control is another change.
        let device = devices::all(&state).remove(lamp_at);
        undo.offer(lamp(&state, &device, &dim(0.5)).unwrap(), start);
        let off = LampChange { on: Some(false), ..LampChange::default() };
        undo.offer(lamp(&state, &device, &off).unwrap(), start);
        assert_eq!(undo.line(), "Room lamp is off.");
        assert_eq!(lamp(&state, &device, &dim(0.7)), None, "no change, nothing to take back");
    }

    #[test]
    fn a_thrown_away_look_comes_back() {
        let mut state = demo::state("Movie");
        let before = state.lighting.clone();
        let step = look(&state, Some(Light::Pump), None, true).unwrap();
        assert_eq!(step.line, "Pump follows the whole PC.");
        lighting::follow(&mut state.lighting, Light::Pump);
        assert_ne!(state.lighting, before);
        apply(step.revert, &mut state);
        assert_eq!(state.lighting, before);

        let every = look(&state, None, Some(&paint("#000009")), true).unwrap();
        assert!(every.line.ends_with("The parts' own looks are gone."), "{}", every.line);
        lighting::change(&mut state.lighting, None, &paint("#000009"));
        apply(every.revert, &mut state);
        assert_eq!(state.lighting, before);
        assert_eq!(look(&demo::state("Gaming"), Some(Light::Pump), None, true), None);
        assert_eq!(look(&demo::state("Gaming"), None, Some(&paint("#FF5A1F")), true), None);
    }

    #[test]
    fn a_scene_is_taken_back_and_a_plug_stays_off() {
        let before = demo::state("Gaming");
        let mut state = demo::choose(&before, "Night");
        let step = scene(&before, &state, "Night").unwrap();
        let plug = devices::all(&state).into_iter().find_map(|d| d.panel.plug).unwrap();
        demo::turn_off(&mut state, &plug);
        let off = state.core.clone();
        apply(step.revert, &mut state);
        assert_eq!((&state.lighting, &state.lamps), (&before.lighting, &before.lamps));
        assert_eq!((&state.fan_mode, &state.automations), (&before.fan_mode, &before.automations));
        assert_eq!(state.core, off);
        assert_eq!(scene(&before, &demo::choose(&before, "Gaming"), "Gaming"), None);
    }

    #[test]
    fn the_core_is_asked_for_what_it_had() {
        let mut state = demo::state("Gaming");
        let lights = state.core.as_mut().and_then(|core| core.lights.as_mut()).unwrap();
        let blue = LightsLook { color: "#0000FF".parse().unwrap(), ..LightsLook::default() };
        lights.own.insert(LightPart::Pump, blue.clone());
        lighting::use_core(&mut state);
        let green = paint("#00FF00");
        let part = |part, look| Ask::SetPart(PartLook { part, look });

        let card = look(&state, Some(Light::Card), Some(&green), false).unwrap();
        assert_eq!(card.revert, Revert::Core(vec![part(LightPart::GraphicsCard, None)]));
        let every = look(&state, None, Some(&green), false).unwrap();
        let back = Ask::SetEveryPart(EveryPart { look: LightsLook::default() });
        assert_eq!(every.revert, Revert::Core(vec![back, part(LightPart::Pump, Some(blue))]));

        let mut undo = Undo::default();
        undo.offer(every, Instant::now());
        undo.forget_core();
        assert_eq!(undo.line(), "");
    }

    #[test]
    fn a_lamp_that_also_switches_power_or_heats_is_not_offered() {
        for (more, offered) in [(None, true), (Some("switch@1"), false), (Some("appliance@1"), false)] {
            let mut state = demo::state("Gaming");
            let capabilities: Vec<&str> = std::iter::once("light@1").chain(more).collect();
            let lamp_there = json!({ "id": "com.example.lamp:1", "name": "Heat lamp", "capabilities": capabilities,
                "health": "online", "light": { "on": true, "brightness": 40 } });
            state.core.as_mut().unwrap().devices.push(serde_json::from_value(lamp_there).unwrap());
            let device = devices::all(&state).into_iter().find(|d| d.row.name == "Heat lamp").unwrap();
            assert!(device.panel.lamp.is_some());
            for change in [dim(0.1), LampChange { on: Some(false), ..LampChange::default() }] {
                assert_eq!(lamp(&state, &device, &change).is_some(), offered, "{more:?}");
            }
        }
    }

    #[test]
    fn a_lamp_of_the_core_gets_back_only_what_was_changed() {
        let asked = |more: serde_json::Value, change: LampChange| {
            let mut device = json!({ "id": "com.example.lamp:1", "name": "Lamp", "capabilities": ["light@1"],
                "health": "online" });
            device.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            core_lamp(&serde_json::from_value(device).unwrap(), &change)
        };
        let id: cs_model::DeviceId = "com.example.lamp:1".parse().unwrap();
        let set = |set: serde_json::Value| Some(Ask::SetLight { device: id.clone(), set: serde_json::from_value(set).unwrap() });
        let lit = json!({ "light": { "on": true, "brightness": 40, "kelvin": 2700 }, "wanted": { "brightness": 80 } });
        assert_eq!(asked(lit.clone(), dim(0.1)), set(json!({ "brightness": 80 })));
        let red = LampChange { colour: Some(Rgb(255, 0, 0)), ..LampChange::default() };
        assert_eq!(asked(lit, red.clone()), set(json!({ "kelvin": 2700 })));
        assert_eq!(asked(json!({}), dim(0.1)), None, "nothing is made up");
        assert_eq!(asked(json!({}), red), None);
        let ruled = json!({ "by": { "who": "scene", "name": "Night" } });
        assert_eq!(asked(ruled, dim(0.1)), Some(Ask::GiveBack { device: id.clone() }));
    }
}
