//! Ten seconds to take back a change of a look, a lamp or a scene.
//!
//! The core takes its own changes back: only it knows whether a rule, the wall switch or another app was there in
//! between, and whether the lamp is still one. Here is only the line for it. The rest is for the pretend PC, and has no
//! way to say anything about a plug or about heat: [`Revert`] only knows lights.

use std::time::{Duration, Instant};

use cs_ipc::core::{Changed, LampChange as CoreLamp, LookChange, Snapshot};

use crate::demo;
use crate::devices::{self, LampChange, Which};
use crate::lighting::{self, Change, PART_NAMES, PARTS};
use crate::scene::Light;
use crate::state::{Lamp, Lighting, State};

pub const FOR: Duration = Duration::from_secs(10);

/// How a change is taken back.
#[derive(Debug, Clone, PartialEq)]
pub enum Revert {
    Lighting(Box<Lighting>),
    Lamp { at: usize, before: Box<Lamp> },
    Scene(Box<State>),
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

    pub fn clear(&mut self) {
        self.offer = None;
    }
}

/// The line for what the core can take back. Empty when that is nothing.
pub fn of_core(core: Option<&Snapshot>) -> String {
    let Some((core, undo)) = core.and_then(|core| core.undo.as_ref().map(|undo| (core, undo))) else {
        return String::new();
    };
    match &undo.changed {
        Changed::Lamp { device, change } => {
            let Some(lamp) = core.devices.iter().find(|known| known.id == *device) else { return String::new() };
            let name = &lamp.name;
            match change {
                CoreLamp::On => format!("{name} is on."),
                CoreLamp::Off => format!("{name} is off."),
                CoreLamp::Brightness => format!("Brightness of {name} changed."),
                CoreLamp::Tone => format!("Colour of {name} changed."),
                CoreLamp::Matches => format!("{name} matches the PC."),
            }
        }
        Changed::Lights { part, change, parts_lost_theirs } => {
            let at = part.and_then(|part| PARTS.iter().position(|known| lighting::named(*known) == part));
            let name = at.map_or("the whole PC", |at| PART_NAMES[at]);
            let what = match change {
                LookChange::Follows => return format!("{name} follows the whole PC."),
                LookChange::Effect => "Effect",
                LookChange::Color => "Colour",
                LookChange::Brightness => "Brightness",
                LookChange::Speed => "Speed",
                LookChange::Look => "Look",
            };
            what_changed(what, name, *parts_lost_theirs)
        }
        Changed::Scene { name } => format!("{name} scene is on."),
    }
}

/// A change of the whole PC throws the parts' own looks away, and undo brings them back.
fn what_changed(what: &str, name: &str, parts_lost_theirs: bool) -> String {
    let parts = if parts_lost_theirs { ". The parts' own looks are gone" } else { "" };
    format!("{what} of {name} changed{parts}.")
}

/// Takes it back.
pub fn apply(revert: Revert, state: &mut State) {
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
            let lights = before.core.and_then(|core| core.lights);
            if let Some(core) = &mut state.core {
                core.lights = lights;
            }
            (state.lighting, state.lamps, state.automations) = (before.lighting, before.lamps, before.automations);
            // Fans that something forced to full speed since are left as they are.
            if state.health == before.health {
                (state.fan_mode, state.fans) = (before.fan_mode, before.fans);
            }
        }
    }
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
pub fn look(before: &State, part: Option<Light>, change: Option<&Change>) -> Option<Step> {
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
            (field, what_changed(what, name, part.is_none() && any_own))
        }
    };
    let revert = Revert::Lighting(Box::new(lighting.clone()));
    Some(Step { key: format!("look {name} {field}"), line, revert })
}

/// A change of a lamp. None when it changes nothing, and for one of the core.
pub fn lamp(before: &State, device: &devices::Device, change: &LampChange) -> Option<Step> {
    let shown = device.panel.lamp.as_ref()?;
    let Which::Service(at) = &shown.which else { return None };
    let name = &device.row.name;
    let (field, line) = match change {
        LampChange { on: Some(on), .. } => ("power", format!("{name} is {}.", if *on { "on" } else { "off" })),
        LampChange { brightness: Some(_), .. } => ("brightness", format!("Brightness of {name} changed.")),
        LampChange { colour: Some(_), .. } => ("colour", format!("Colour of {name} changed.")),
        LampChange { matches_pc: Some(true), .. } => ("match", format!("{name} follows the PC.")),
        _ => ("match", format!("{name} no longer follows the PC.")),
    };
    let was = before.lamps.as_ref()?.get(*at)?;
    let mut now = was.clone();
    devices::change(&mut now, change);
    let revert = Revert::Lamp { at: *at, before: Box::new(was.clone()) };
    (now != *was).then(|| Step { key: format!("lamp {at} {field}"), line, revert })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn paint(color: &str) -> Change {
        Change { color: Some(color.into()), ..Change::default() }
    }

    fn dim(brightness: f64) -> LampChange {
        LampChange { brightness: Some(brightness), ..LampChange::default() }
    }

    #[test]
    fn it_lasts_ten_seconds_and_works_once() {
        let state = demo::state("Gaming");
        let step = look(&state, None, Some(&paint("#0000FF"))).unwrap();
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
        apply(undo.take(start + Duration::from_secs(3)).unwrap(), &mut state);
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
        let step = look(&state, Some(Light::Pump), None).unwrap();
        assert_eq!(step.line, "Pump follows the whole PC.");
        lighting::follow(&mut state.lighting, Light::Pump);
        assert_ne!(state.lighting, before);
        apply(step.revert, &mut state);
        assert_eq!(state.lighting, before);

        let every = look(&state, None, Some(&paint("#000009"))).unwrap();
        assert!(every.line.ends_with("The parts' own looks are gone."), "{}", every.line);
        lighting::change(&mut state.lighting, None, &paint("#000009"));
        apply(every.revert, &mut state);
        assert_eq!(state.lighting, before);
        assert_eq!(look(&demo::state("Gaming"), Some(Light::Pump), None), None);
        assert_eq!(look(&demo::state("Gaming"), None, Some(&paint("#FF5A1F"))), None);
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
        // The core's own scenes, without today's service.
        let before = demo::in_state("no-guardian", "Gaming").unwrap();
        let mut state = demo::choose(&before, "Night");
        apply(scene(&before, &state, "Night").unwrap().revert, &mut state);
        assert_eq!(state, before);
    }

    #[test]
    fn the_cores_offer_gets_its_line() {
        let mut core = demo::state("Gaming").core.unwrap();
        assert_eq!((of_core(None), of_core(Some(&core))), (String::new(), String::new()));
        let id = serde_json::to_value(&core.devices[0].id).unwrap();
        let name = core.devices[0].name.clone();
        for (changed, line) in [
            (json!({ "what": "lamp", "device": id, "change": "off" }), format!("{name} is off.")),
            (json!({ "what": "lamp", "device": id, "change": "tone" }), format!("Colour of {name} changed.")),
            (json!({ "what": "lamp", "device": "com.example.lamp:gone", "change": "on" }), String::new()),
            (json!({ "what": "lights", "part": "pump", "change": "follows" }), "Pump follows the whole PC.".into()),
            (json!({ "what": "lights", "part": "board", "change": "effect" }), "Effect of Board sign changed.".into()),
            (
                json!({ "what": "lights", "change": "brightness", "partsLostTheirs": true }),
                "Brightness of the whole PC changed. The parts' own looks are gone.".into(),
            ),
            (json!({ "what": "scene", "name": "Night" }), "Night scene is on.".into()),
        ] {
            core.undo = Some(serde_json::from_value(json!({ "number": 1, "changed": changed })).unwrap());
            assert_eq!(of_core(Some(&core)), line);
        }
    }

    #[test]
    fn a_lamp_of_the_core_is_not_offered_here() {
        let mut state = demo::state("Gaming");
        let there = json!({ "id": "com.example.lamp:1", "name": "Real lamp", "capabilities": ["light@1"], "health": "online",
            "light": { "on": true, "brightness": 40 } });
        state.core.as_mut().unwrap().devices.push(serde_json::from_value(there).unwrap());
        let device = devices::all(&state).into_iter().find(|d| d.row.name == "Real lamp").unwrap();
        assert_eq!(lamp(&state, &device, &dim(0.1)), None);
    }
}
