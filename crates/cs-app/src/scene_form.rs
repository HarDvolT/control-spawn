//! The page "Your scenes": each scene in words, and the form that makes or changes one.
//!
//! A scene keeps what shows now: the user sets the lights and lamps as they like them, and saves that. So colours are
//! picked in one place only, and nothing but lamps and the PC's lights can get into a scene here.

use std::collections::BTreeMap;

use cs_ipc::core::{Ask, Health, Lights, LightsLook, Scene, SceneLamps, SceneLights, SceneName, SceneSave, Snapshot};
use cs_model::{DeviceId, LightSet, LightState};
use cs_rules::Do;

use crate::devices::{self, Which};
use crate::lighting::{self, EFFECTS};
use crate::scene::Rgb;
use crate::scenes;
use crate::state::State;

const NO_CORE: &str = "The part that keeps your scenes isn't there, so this wasn't saved.";
const CHANGED: &str = "This scene was changed meanwhile, so it wasn't saved. Cancel and open it again to see it.";
const DELETED: &str = "This scene was deleted meanwhile, so it wasn't saved.";
const LOST: &str = "The part that keeps your scenes went away, so nobody knows if this was saved. Press Save again.";
const ONLY_BEFORE: &str = "Saved, but not what you changed after pressing Save. Press Save again for that.";
const NO_NAME: &str = "Give the scene a name.";
const TAKEN: &str = "There is a scene with that name already.";
const NOTHING: &str = "This scene would change nothing. Let it keep your PC's lights or your lamps.";

/// What a scene gets for the PC's lights, or for the lamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// What it has already.
    Kept,
    /// What shows now.
    Now,
    Nothing,
}

impl Takes {
    pub const fn words(self) -> &'static str {
        match self {
            Self::Kept => "As in this scene",
            Self::Now => "As they are now",
            Self::Nothing => "Leave them alone",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// The scene as the core had it when the form was opened. None for a new one.
    opened: Option<Scene>,
    /// What was sent last, and wasn't refused.
    sent: Option<Scene>,
    /// The core hasn't answered yet.
    pub waiting: bool,
    /// Something was changed while it waited.
    changed: bool,
    pub name: String,
    pub lights: Takes,
    pub lamps: Takes,
    /// "Delete this scene?" is on the page.
    pub asks: bool,
    /// Why it wasn't saved. Gone with the next change.
    pub said: Option<String>,
}

/// One half of the form: what can be picked, which is, and what the scene would have then.
#[derive(Debug, PartialEq, Eq)]
pub struct Half {
    pub choices: Vec<Takes>,
    pub picked: Option<usize>,
    pub words: String,
}

impl Draft {
    pub fn new(state: &State) -> Self {
        let takes = |now: bool| if now { Takes::Now } else { Takes::Nothing };
        let (lights, lamps) = (takes(lights_now(state).is_some()), takes(!lamps_now(state).0.is_empty()));
        Self { lights, lamps, ..Self::empty() }
    }

    pub fn of(scene: &Scene) -> Self {
        let takes = |empty: bool| if empty { Takes::Nothing } else { Takes::Kept };
        let (lights, lamps) = (takes(scene.lights.is_empty()), takes(scene.lamps.is_empty()));
        Self { opened: Some(scene.clone()), name: scene.name.clone(), lights, lamps, ..Self::empty() }
    }

    const fn empty() -> Self {
        let (lights, lamps) = (Takes::Nothing, Takes::Nothing);
        Self {
            opened: None,
            sent: None,
            waiting: false,
            changed: false,
            name: String::new(),
            lights,
            lamps,
            asks: false,
            said: None,
        }
    }

    pub fn is_known(&self) -> bool {
        self.opened.is_some()
    }

    pub fn lights(&self, state: &State) -> Half {
        let now = lights_now(state);
        let kept = self.opened.as_ref().is_some_and(|scene| !scene.lights.is_empty());
        let words = match (self.lights, &now) {
            (Takes::Now, None) | (Takes::Nothing, None) if !kept => "The new app doesn't set your PC's lights right now.".into(),
            _ => lights_words(&self.scene(state).lights).unwrap_or_else(|| "They stay as they are.".into()),
        };
        half(self.lights, kept, now.is_some(), words)
    }

    pub fn lamps(&self, state: &State) -> Half {
        let (now, silent) = lamps_now(state);
        let kept = self.opened.as_ref().is_some_and(|scene| !scene.lamps.is_empty());
        let words = match self.lamps {
            Takes::Now | Takes::Nothing if now.is_empty() && !kept => "No lamp answers right now.".into(),
            _ => {
                let words = lamps_words(state, &self.scene(state).lamps).unwrap_or_else(|| "They stay as they are.".into());
                match silent.len() {
                    0 => words,
                    _ if self.lamps != Takes::Now => words,
                    1 => format!("{words} One lamp doesn't answer, so nothing new is kept for it."),
                    more => format!("{words} {more} lamps don't answer, so nothing new is kept for them."),
                }
            }
        };
        half(self.lamps, kept, !now.is_empty(), words)
    }

    /// The scene as it would be saved now.
    fn scene(&self, state: &State) -> Scene {
        let old = self.opened.clone().unwrap_or_default();
        let lights = match self.lights {
            Takes::Kept => old.lights,
            Takes::Now => lights_now(state).unwrap_or_default(),
            Takes::Nothing => SceneLights::default(),
        };
        let lamps = match self.lamps {
            Takes::Kept => old.lamps,
            Takes::Now => {
                let (mut now, silent) = lamps_now(state);
                // A lamp that doesn't answer, or isn't there, keeps what the scene had for it.
                let all = old.lamps.all;
                let before = silent.into_iter().filter_map(|id| Some((id, all.clone()?)));
                let before: BTreeMap<DeviceId, LightSet> = before.chain(old.lamps.own).collect();
                for (id, set) in before {
                    now.own.entry(id).or_insert(set);
                }
                now
            }
            Takes::Nothing => SceneLamps::default(),
        };
        Scene { name: self.name.trim().to_owned(), lights, lamps }
    }

    /// The name, the lights or the lamps were changed in the form.
    pub fn was_changed(&mut self) {
        (self.changed, self.said) = (self.waiting, None);
    }

    /// Save was pressed. What to send, or None with the reason in `said`.
    pub fn save(&mut self, state: &State) -> Option<SceneSave> {
        if self.waiting {
            return None;
        }
        match self.ready(state) {
            Ok(save) => {
                (self.sent, self.waiting, self.changed, self.said) = (Some(save.scene.clone()), true, false, None);
                Some(save)
            }
            Err(why) => {
                self.said = Some(why.into());
                None
            }
        }
    }

    fn ready(&self, state: &State) -> Result<SceneSave, &'static str> {
        let core = state.core.as_ref().ok_or(NO_CORE)?;
        let was = self.replaces(core)?;
        let scene = self.scene(state);
        if scene.name.is_empty() {
            return Err(NO_NAME);
        }
        let name = scene.name.to_lowercase();
        let mut others = core.scenes.iter().filter(|other| Some(*other) != was);
        if others.any(|other| other.name.to_lowercase() == name) {
            return Err(TAKEN);
        }
        if scene.lights.is_empty() && scene.lamps.is_empty() {
            return Err(NOTHING);
        }
        Ok(SceneSave { scene, was: was.cloned() })
    }

    /// The scene whose place this one takes, if it is still as the form knows it.
    fn replaces<'a>(&self, core: &'a Snapshot) -> Result<Option<&'a Scene>, &'static str> {
        // An earlier try may have arrived, though the answer didn't.
        if let Some(sent) = core.scenes.iter().find(|scene| Some(*scene) == self.sent.as_ref()) {
            return Ok(Some(sent));
        }
        let Some(opened) = &self.opened else { return Ok(None) };
        match core.scenes.iter().find(|scene| scene.name == opened.name) {
            Some(now) if now == opened => Ok(Some(now)),
            Some(_) => Err(CHANGED),
            None => Err(DELETED),
        }
    }

    /// The core's word on a save. None when it isn't about what this form waits for, else whether the form is done.
    pub fn answered(&mut self, scene: &Scene, refused: Option<&str>) -> Option<bool> {
        if !self.waiting || self.sent.as_ref() != Some(scene) {
            return None;
        }
        self.waiting = false;
        if let Some(why) = refused {
            (self.sent, self.said) = (None, Some(why.into()));
            return Some(false);
        }
        if !self.changed {
            return Some(true);
        }
        (self.opened, self.said) = (self.sent.take(), Some(ONLY_BEFORE.into()));
        Some(false)
    }

    /// The core went away.
    pub fn lost(&mut self) {
        if std::mem::take(&mut self.waiting) {
            self.said = Some(LOST.into());
        }
    }

    pub fn delete(&self) -> Option<Ask> {
        self.opened.as_ref().map(|scene| Ask::DeleteScene(SceneName { name: scene.name.clone() }))
    }

    /// The question before that. A rule that shows the scene doesn't run without it.
    pub fn delete_words(&self, state: &State) -> String {
        let name = self.opened.as_ref().map(|scene| scene.name.to_lowercase());
        let rules = state.core.iter().flat_map(|core| &core.rules);
        let uses = rules.filter(|seen| matches!(&seen.rule.action, Do::Scene(scene) if Some(scene.to_lowercase()) == name));
        match uses.count() {
            0 => "Delete this scene? It can't be brought back.".into(),
            1 => "Delete this scene? It can't be brought back, and the rule that uses it stops working.".into(),
            more => format!("Delete this scene? It can't be brought back, and the {more} rules that use it stop working."),
        }
    }
}

fn half(picked: Takes, kept: bool, now: bool, words: String) -> Half {
    let mut choices = vec![Takes::Kept, Takes::Now, Takes::Nothing];
    choices.retain(|takes| match takes {
        Takes::Kept => kept,
        // The picked one stays, so that the page doesn't jump while a lamp is away for a moment.
        Takes::Now => now || picked == Takes::Now,
        Takes::Nothing => true,
    });
    Half { picked: choices.iter().position(|takes| *takes == picked), choices, words }
}

/// None when the core doesn't set them, because then nobody knows what they show.
fn lights_now(state: &State) -> Option<SceneLights> {
    let lights = state.core.as_ref()?.lights.as_ref()?;
    let ours = |lights: &&Lights| lights.on && lights.waits.is_none() && !lights.parts.is_empty();
    Some(lights).filter(ours).map(|lights| SceneLights { all: Some(lights.look.clone()), parts: lights.own.clone() })
}

/// What the lamps show, each on its own, and those that don't answer.
fn lamps_now(state: &State) -> (SceneLamps, Vec<DeviceId>) {
    let (mut own, mut silent) = (BTreeMap::new(), Vec::new());
    for device in state.core.iter().flat_map(|core| &core.devices) {
        if !devices::only_a_lamp(state, &Which::Core(device.id.clone())) {
            continue;
        }
        let shows = shown(&device.wanted, &device.light).filter(|_| matches!(device.health, Health::Online | Health::Slow));
        match shows {
            Some(set) => drop(own.insert(device.id.clone(), set)),
            None => silent.push(device.id.clone()),
        }
    }
    (SceneLamps { all: None, own }, silent)
}

/// A lamp takes a second to say that it did what was asked, so what was asked counts first.
fn shown(wanted: &LightState, says: &LightState) -> Option<LightSet> {
    let on = wanted.on.or(says.on);
    if on == Some(false) {
        return LightSet::new(LightState { on, ..LightState::default() }).ok();
    }
    let tone = if wanted.color.is_some() || wanted.kelvin.is_some() { wanted } else { says };
    let brightness = wanted.brightness.or(says.brightness);
    let state = LightState { on, brightness, color: tone.color, kelvin: tone.kelvin };
    if state == LightState::default() { None } else { LightSet::new(state).ok() }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub words: String,
    /// Of the PC's lights. None when the scene leaves them alone, or gives each part its own.
    pub colour: Option<Rgb>,
    pub on: bool,
}

/// The scenes can be made and changed here: the core has them, and a scene would change something.
pub fn can_edit(state: &State) -> bool {
    let Some(core) = &state.core else { return false };
    let today = state.scenes.as_ref().is_some_and(|scenes| !scenes.is_empty());
    let none_left = core.scenes.is_empty() && !today && scenes::does_something(state, core);
    state.read_only.is_none() && (none_left || scenes::list(state).of_core)
}

pub fn rows(state: &State) -> Vec<Row> {
    let list = scenes::list(state);
    let on = list.on.filter(|_| list.of_core);
    let scenes = state.core.iter().flat_map(|core| &core.scenes);
    let rows = scenes.map(|scene| {
        let words: Vec<_> = lights_words(&scene.lights).into_iter().chain(lamps_words(state, &scene.lamps)).collect();
        let words = if words.is_empty() { "Changes nothing yet.".into() } else { words.join(" ") };
        Row {
            on: on == Some(scene.name.as_str()),
            name: scene.name.clone(),
            words,
            colour: scene.lights.all.as_ref().map(colour),
        }
    });
    rows.collect()
}

fn colour(look: &LightsLook) -> Rgb {
    match lighting::effect(&look.effect).map(|at| &EFFECTS[at]).filter(|effect| !effect.picks_colour) {
        Some(effect) => effect.colours[1],
        None => Rgb(look.color.r, look.color.g, look.color.b),
    }
}

fn percent(of: f64) -> String {
    format!("{:.0}%", of * 100.0)
}

fn lights_words(lights: &SceneLights) -> Option<String> {
    let look = |look: &LightsLook| {
        let name = lighting::effect(&look.effect).map_or(look.effect.as_str(), |at| EFFECTS[at].name);
        format!("{name} at {}", percent(look.brightness))
    };
    Some(match (&lights.all, lights.parts.len()) {
        (None, 0) => return None,
        (Some(all), 0) => format!("PC lights: {}.", look(all)),
        (Some(all), 1) => format!("PC lights: {}, and one part different.", look(all)),
        (Some(all), parts) => format!("PC lights: {}, and {parts} parts different.", look(all)),
        (None, 1) => "PC lights: one part.".into(),
        (None, parts) => format!("PC lights: {parts} parts."),
    })
}

/// The first few by name, because a room can have many.
fn lamps_words(state: &State, lamps: &SceneLamps) -> Option<String> {
    const NAMED: usize = 3;
    if lamps.is_empty() {
        return None;
    }
    let known: Vec<_> = state.core.iter().flat_map(|core| &core.devices).collect();
    let name = |id: &DeviceId| known.iter().find(|device| device.id == *id).map_or("a lamp that isn't here", |d| d.name.as_str());
    let own = lamps.own.iter().take(NAMED).map(|(id, set)| format!("{} {}", name(id), set_words(set.get())));
    let words: Vec<_> = lamps.all.iter().map(|all| format!("all {}", set_words(all.get()))).chain(own).collect();
    let more = match lamps.own.len().saturating_sub(NAMED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    Some(format!("Lamps: {}{more}.", words.join(", ")))
}

fn set_words(set: &LightState) -> String {
    match (set.on, set.brightness) {
        (Some(false), _) => "off".into(),
        (_, Some(brightness)) => format!("{}%", brightness.get()),
        (Some(true), None) => "on".into(),
        (None, None) if set.color.is_some() || set.kelvin.is_some() => "in a colour".into(),
        (None, None) => "as it is".into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn lamp(local: &str, health: &str, light: Value) -> Value {
        json!({ "id": format!("com.example.lamp:{local}"), "name": format!("Lamp {local}"), "capabilities": ["light@1"],
            "health": health, "light": light })
    }

    fn state(devices: Value) -> State {
        let core = json!({ "devices": devices, "plugins": [],
            "lights": { "on": true, "look": { "effect": "Breathing", "color": "#FF0000", "speed": 1.0, "brightness": 0.6 },
                "own": { "pump": { "effect": "Static", "color": "#00FF00", "speed": 1.0, "brightness": 1.0 } }, "parts": ["pump"] },
            "scenes": [{ "name": "Night", "lamps": { "all": { "brightness": 10 } } }, { "name": "Work" }] });
        State { core: Some(serde_json::from_value(core).unwrap()), ..State::default() }
    }

    fn id(local: &str) -> DeviceId {
        format!("com.example.lamp:{local}").parse().unwrap()
    }

    fn set(value: Value) -> LightSet {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_new_scene_keeps_what_shows_now() {
        let mut plug = lamp("plug", "online", json!({ "on": true, "brightness": 90 }));
        plug["capabilities"] = json!(["light@1", "switch@1"]);
        let mut asked = lamp("2", "online", json!({ "on": true, "brightness": 80, "kelvin": 4000 }));
        asked["wanted"] = json!({ "brightness": 30, "color": "#0000FF" });
        let off = lamp("1", "online", json!({ "on": false, "brightness": 50 }));
        let state = state(json!([off, asked, lamp("3", "offline", json!({ "on": true })), lamp("4", "online", json!({})), plug]));
        let mut draft = Draft { name: " Evening ".into(), ..Draft::new(&state) };
        assert_eq!((draft.lights, draft.lamps), (Takes::Now, Takes::Now));
        assert_eq!(draft.lights(&state).words, "PC lights: Breathing at 60%, and one part different.");
        let lamps = draft.lamps(&state);
        assert_eq!(lamps.words, "Lamps: Lamp 1 off, Lamp 2 30%. 2 lamps don't answer, so nothing new is kept for them.");
        assert_eq!((lamps.choices, lamps.picked), (vec![Takes::Now, Takes::Nothing], Some(0)));

        let scene = draft.save(&state).unwrap().scene;
        let lights = state.core.as_ref().unwrap().lights.as_ref().unwrap();
        assert_eq!(
            (scene.name.as_str(), &scene.lights.all, &scene.lights.parts),
            ("Evening", &Some(lights.look.clone()), &lights.own)
        );
        let own =
            [(id("1"), set(json!({ "on": false }))), (id("2"), set(json!({ "on": true, "brightness": 30, "color": "#0000FF" })))];
        assert_eq!(scene.lamps, SceneLamps { all: None, own: own.into() });
    }

    #[test]
    fn a_lamp_that_is_away_keeps_what_the_scene_had() {
        let state = state(json!([lamp("1", "online", json!({ "on": true, "brightness": 70 })), lamp("2", "offline", json!({}))]));
        let mut draft = Draft::of(&state.core.as_ref().unwrap().scenes[0]);
        assert_eq!((draft.lights, draft.lamps), (Takes::Nothing, Takes::Kept));
        assert_eq!(draft.lamps(&state).choices, [Takes::Kept, Takes::Now, Takes::Nothing]);
        assert_eq!(draft.lamps(&state).words, "Lamps: all 10%.");
        // Nothing was picked: it is as it was.
        let night = &state.core.as_ref().unwrap().scenes[0];
        assert_eq!(draft.clone().save(&state), Some(SceneSave { scene: night.clone(), was: Some(night.clone()) }));
        draft.lamps = Takes::Now;
        let own = [(id("1"), set(json!({ "on": true, "brightness": 70 }))), (id("2"), set(json!({ "brightness": 10 })))];
        assert_eq!(draft.save(&state).unwrap().scene.lamps, SceneLamps { all: None, own: own.into() });
    }

    #[test]
    fn a_new_name_never_writes_over_another_scene() {
        let state = state(json!([]));
        let night = &state.core.as_ref().unwrap().scenes[0];
        let named = |name: &str| Draft { name: name.into(), ..Draft::of(night) };
        for (name, why) in [("work", TAKEN), ("  ", NO_NAME)] {
            let mut draft = named(name);
            assert_eq!((draft.save(&state), draft.said.as_deref()), (None, Some(why)));
        }
        // Other capitals are the same name.
        for name in ["Late", "NIGHT"] {
            let scene = Scene { name: name.into(), ..night.clone() };
            assert_eq!(named(name).save(&state), Some(SceneSave { scene, was: Some(night.clone()) }));
        }
        let mut new = Draft { name: "night".into(), ..Draft::new(&state) };
        assert_eq!((new.save(&state), new.said.as_deref()), (None, Some(TAKEN)));
    }

    #[test]
    fn what_changed_meanwhile_is_not_written_over() {
        let before = state(json!([]));
        let mut draft = Draft::of(&before.core.as_ref().unwrap().scenes[0]);
        let with = |scenes: Value| {
            let mut state = before.clone();
            state.core.as_mut().unwrap().scenes = serde_json::from_value(scenes).unwrap();
            state
        };
        let other = with(json!([{ "name": "Night", "lamps": { "all": { "on": false } } }]));
        for (state, why) in [(other, CHANGED), (with(json!([])), DELETED), (State::default(), NO_CORE)] {
            assert_eq!((draft.save(&state), draft.said.as_deref()), (None, Some(why)));
        }
        let mut empty = Draft { lamps: Takes::Nothing, ..Draft::of(&before.core.as_ref().unwrap().scenes[0]) };
        assert_eq!((empty.save(&before), empty.said.as_deref()), (None, Some(NOTHING)));
    }

    #[test]
    fn what_was_typed_stays_until_the_core_says_yes() {
        let state = state(json!([lamp("1", "online", json!({ "on": true }))]));
        let evening = || Draft { name: "Evening".into(), ..Draft::new(&state) };
        let mut draft = evening();
        let sent = draft.save(&state).unwrap().scene;
        assert!(draft.waiting && draft.save(&state).is_none(), "once is enough");
        assert_eq!(draft.answered(&Scene::default(), None), None, "about another one");
        assert_eq!(draft.answered(&sent, Some("No room.")), Some(false));
        assert_eq!((draft.said.as_deref(), draft.waiting, draft.name.as_str()), (Some("No room."), false, "Evening"));
        draft.save(&state).unwrap();
        assert_eq!(draft.answered(&sent, None), Some(true));

        // Changed while it waited: the next Save changes the scene that is there now.
        let mut with = state.clone();
        with.core.as_mut().unwrap().scenes.push(sent.clone());
        let mut draft = evening();
        draft.save(&state).unwrap();
        draft.name = "Late".into();
        draft.was_changed();
        assert_eq!((draft.answered(&sent, None), draft.said.as_deref()), (Some(false), Some(ONLY_BEFORE)));
        assert_eq!(draft.save(&with).unwrap().was, Some(sent.clone()));

        // The core went away before it answered, and had saved it or not.
        let before = &state;
        for (state, was) in [(before, None), (&with, Some(sent.clone()))] {
            let mut draft = evening();
            draft.save(before).unwrap();
            draft.lost();
            assert_eq!((draft.said.as_deref(), draft.waiting), (Some(LOST), false));
            assert_eq!(draft.save(state).unwrap().was, was);
        }
    }

    #[test]
    fn lights_that_the_core_does_not_set_are_not_offered() {
        for wrong in ["off", "waits"] {
            let mut state = state(json!([lamp("1", "online", json!({ "on": true }))]));
            let lights = state.core.as_mut().unwrap().lights.as_mut().unwrap();
            if wrong == "off" {
                lights.on = false
            } else {
                lights.waits = Some("Not yet.".into())
            }
            let draft = Draft::new(&state);
            assert_eq!((draft.lights, draft.lights(&state).choices), (Takes::Nothing, vec![Takes::Nothing]), "{wrong}");
            assert!(draft.lights(&state).words.contains("doesn't set"));
        }
    }

    #[test]
    fn says_what_each_scene_does_and_which_rules_need_it() {
        let mut state = state(json!([]));
        let words: Vec<_> = rows(&state).into_iter().map(|row| row.words).collect();
        assert_eq!(words, ["Lamps: all 10%.", "Changes nothing yet."]);
        let night = Draft::of(&state.core.as_ref().unwrap().scenes[0]);
        assert!(!night.delete_words(&state).contains("rule"));
        let rule = json!([{ "rule": { "id": "r1", "enabled": true, "when": "pcLocked", "do": { "scene": "NIGHT" }, "then": "stay" },
            "state": "waits" }]);
        state.core.as_mut().unwrap().rules = serde_json::from_value(rule).unwrap();
        assert!(night.delete_words(&state).contains("the rule that uses it stops working"));
        assert_eq!(night.delete(), Some(Ask::DeleteScene(SceneName { name: "Night".into() })));
        assert!(can_edit(&state) && !can_edit(&State { read_only: Some("No.".into()), ..state.clone() }));
        assert!(!can_edit(&State::default()));
    }
}
