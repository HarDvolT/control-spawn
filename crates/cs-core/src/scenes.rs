//! The scenes: the six to begin with, what a usable one is, and the list as `scenes.json` holds it. No I/O.
//!
//! A scene that can't be used here, damaged or from a newer version, stays in the file as it was. It isn't shown and
//! nothing of it is ever sent.

use std::collections::BTreeMap;

use cs_ipc::core::{LONGEST_SCENE_NAME, LightsLook, MOST_SCENE_LAMPS, MOST_SCENES, Scene, SceneLamps, SceneLights};
use cs_model::{LightSet, LightState, turns_text};
use serde_json::{Map, Value, json};

use crate::lights::Lights;

/// Why a scene or a name is refused, for the user.
pub type Refused = String;

const CHANGED: &str = "This scene was changed meanwhile, so your change wasn't kept. Look at it again.";
const DELETED: &str = "This scene was deleted meanwhile, so your change wasn't kept.";

/// A name is shown on screen and written by rules, so it has no spaces around it, no control characters and no marks
/// that turn text around.
pub fn check_name(name: &str) -> Result<(), Refused> {
    let fine = !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= LONGEST_SCENE_NAME
        && !name.chars().any(|c| c.is_control() || turns_text(c));
    fine.then_some(()).ok_or_else(|| format!("A scene's name has 1 to {LONGEST_SCENE_NAME} letters, and no spaces around it."))
}

/// What the types can't say: the name, the number of lamps, and whether this version can show each look.
pub fn check(scene: &Scene) -> Result<(), Refused> {
    check_name(&scene.name)?;
    if scene.lamps.own.len() > MOST_SCENE_LAMPS {
        return Err(format!("A scene can set {MOST_SCENE_LAMPS} lamps one by one at most."));
    }
    let mut looks = scene.lights.all.iter().chain(scene.lights.parts.values());
    looks.try_for_each(|look| Lights::check(look).map_err(|why| why.to_string()))
}

/// Names count as the same in any capitals, as in the rules.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Today's six. Today's app follows temperatures in Gaming and the screen in Movie. This version can read neither, so
/// those two have a plain colour.
pub fn six() -> Vec<Scene> {
    let look = |effect: &str, color: &str, speed, brightness| {
        let color = color.parse().unwrap_or_else(|_| LightsLook::default().color);
        LightsLook { effect: effect.into(), color, speed, brightness }
    };
    let lamp = |brightness: u8, color: Option<&str>, kelvin: Option<u16>| {
        let state = LightState {
            on: Some(true),
            brightness: brightness.try_into().ok(),
            color: color.and_then(|color| color.parse().ok()),
            kelvin: kelvin.and_then(|kelvin| kelvin.try_into().ok()),
        };
        LightSet::new(state).unwrap_or_default()
    };
    let off = LightSet::new(LightState { on: Some(false), ..LightState::default() }).unwrap_or_default();
    let scene = |name: &str, all, lamps| Scene {
        name: name.into(),
        lights: SceneLights { all: Some(all), parts: BTreeMap::new() },
        lamps: SceneLamps { all: Some(lamps), own: BTreeMap::new() },
    };
    vec![
        scene("Gaming", look("Static", "#FF4D1A", 1.0, 1.0), lamp(60, Some("#FF4D1A"), None)),
        scene("Work", look("Static", "#E4E4E7", 1.0, 1.0), lamp(90, None, Some(3500))),
        scene("Night", look("Breathing", "#6366F1", 0.5, 0.15), off.clone()),
        scene("Movie", look("Static", "#F5A524", 1.0, 0.4), lamp(30, Some("#F5A524"), None)),
        scene("Focus", look("Static", "#36D6FF", 1.0, 0.7), lamp(80, None, Some(5500))),
        scene("Away", look("Off", "#FF4D1A", 1.0, 1.0), off),
    ]
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedScenes {
    /// In the user's order.
    list: Vec<Scene>,
    /// Entries that can't be used here, written back as they were.
    unusable: Vec<Value>,
    /// Everything else in the file.
    other: Map<String, Value>,
}

impl Default for SavedScenes {
    fn default() -> Self {
        Self { list: six(), unusable: Vec::new(), other: Map::new() }
    }
}

impl SavedScenes {
    /// None when the file as a whole isn't a list of scenes.
    pub fn read(file: Value) -> Option<Self> {
        let Value::Object(mut other) = file else { return None };
        let Some(Value::Array(entries)) = other.remove("scenes") else { return None };
        let mut saved = Self { list: Vec::new(), unusable: Vec::new(), other };
        for entry in entries {
            let scene = serde_json::from_value::<Scene>(entry.clone()).ok().filter(|scene| check(scene).is_ok());
            match scene {
                Some(scene) if saved.list.len() < MOST_SCENES && saved.find(&scene.name).is_none() => saved.list.push(scene),
                _ => saved.unusable.push(entry),
            }
        }
        Some(saved)
    }

    pub fn write(&self) -> Value {
        let mut file = self.other.clone();
        let usable = self.list.iter().map(|scene| json!(scene));
        file.insert("scenes".into(), usable.chain(self.unusable.iter().cloned()).collect());
        file.into()
    }

    pub fn list(&self) -> &[Scene] {
        &self.list
    }

    pub fn find(&self, name: &str) -> Option<&Scene> {
        self.list.iter().find(|scene| same(&scene.name, name))
    }

    fn at(&self, name: &str) -> Result<usize, Refused> {
        self.list.iter().position(|scene| same(&scene.name, name)).ok_or_else(|| "There is no scene with that name.".into())
    }

    /// A scene that is saved or gone takes what couldn't be used under its name with it, or that would be back later.
    fn forget(&mut self, name: &str) {
        self.unusable.retain(|entry| !entry["name"].as_str().is_some_and(|other| same(other, name)));
    }

    /// Adds it, or puts it in the place of `was`, whatever name it has now. Says what that one was called.
    pub fn save(&mut self, scene: Scene, was: Option<&Scene>) -> Result<Option<String>, Refused> {
        check(&scene)?;
        let named = self.at(&scene.name).ok();
        // Saved by an earlier try whose answer got lost.
        let there = named.is_some_and(|at| self.list[at] == scene);
        let at = match was {
            Some(was) => match self.at(&was.name).ok() {
                Some(at) if self.list[at] != *was && self.list[at] != scene => return Err(CHANGED.into()),
                None if !there => return Err(DELETED.into()),
                at => at.or(named),
            },
            None => named.filter(|_| there),
        };
        if named.is_some() && named != at {
            return Err("There is a scene with that name already.".into());
        }
        if at.is_none() && self.list.len() >= MOST_SCENES {
            return Err(format!("There is room for {MOST_SCENES} scenes. Delete one first."));
        }
        self.forget(&scene.name);
        let Some(at) = at else {
            self.list.push(scene);
            return Ok(None);
        };
        let old = std::mem::replace(&mut self.list[at], scene).name;
        self.forget(&old);
        Ok(Some(old))
    }

    /// Says what it was called.
    pub fn delete(&mut self, name: &str) -> Result<String, Refused> {
        let at = self.at(name)?;
        let old = self.list.remove(at).name;
        self.forget(&old);
        Ok(old)
    }

    /// The others keep their order.
    pub fn put_first(&mut self, name: &str) -> Result<(), Refused> {
        let at = self.at(name)?;
        self.list[..=at].rotate_right(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Scene {
        Scene { name: name.into(), ..Scene::default() }
    }
    fn names(saved: &SavedScenes) -> Vec<&str> {
        saved.list().iter().map(|scene| scene.name.as_str()).collect()
    }

    #[test]
    fn the_six_to_begin_with_can_be_used() {
        let saved = SavedScenes::default();
        assert_eq!(names(&saved), ["Gaming", "Work", "Night", "Movie", "Focus", "Away"]);
        for scene in saved.list() {
            assert_eq!(check(scene), Ok(()), "{}", scene.name);
            assert!(scene.lights.all.is_some() && scene.lamps.all.as_ref().is_some_and(|l| l.get().on.is_some()));
        }
        assert_eq!(saved.find("work").unwrap().lamps.all.as_ref().unwrap().get().kelvin.unwrap().get(), 3500);
        assert_eq!(SavedScenes::read(saved.write()), Some(saved));
    }

    #[test]
    fn a_bad_entry_loses_no_other_and_is_not_used() {
        let look = |effect: &str| json!({ "effect": effect, "color": "#112233", "speed": 1.0, "brightness": 1.0 });
        let bad = [
            json!({ "name": "Newer", "lights": { "all": look("Disco") } }),
            json!({ "name": "Heat", "fans": "Turbo" }),
            json!({ "name": "Plug", "plug": "on" }),
            json!({ "name": "Readings", "lights": { "parts": { "pump": look("Music") } } }),
            json!({ "name": " spaces " }),
            json!({ "name": "" }),
            json!({ "name": "x".repeat(33) }),
            json!({ "name": "turned \u{202E}" }),
            json!({ "name": "GOOD" }),
            json!(7),
        ];
        let entries: Vec<Value> =
            [json!({ "name": "Good" })].into_iter().chain(bad.clone()).chain([json!({ "name": "Also" })]).collect();
        let saved = SavedScenes::read(json!({ "scenes": entries, "later": 1 })).unwrap();
        assert_eq!(names(&saved), ["Good", "Also"]);
        let written = saved.write();
        assert_eq!(written["later"], 1);
        let kept: Vec<Value> = [json!({ "name": "Good" }), json!({ "name": "Also" })].into_iter().chain(bad).collect();
        assert_eq!(written["scenes"], Value::Array(kept), "what we can't use stays as it was");

        for damaged in [json!(null), json!([]), json!({}), json!({ "scenes": {} })] {
            assert_eq!(SavedScenes::read(damaged), None);
        }
        assert!(SavedScenes::read(json!({ "scenes": [] })).unwrap().list().is_empty(), "all were deleted");
    }

    #[test]
    fn there_are_limits() {
        let many: Vec<Value> = (0..MOST_SCENES + 1).map(|n| json!({ "name": n.to_string() })).collect();
        let mut saved = SavedScenes::read(json!({ "scenes": many.clone() })).unwrap();
        assert_eq!(saved.list().len(), MOST_SCENES);
        assert_eq!(saved.write()["scenes"], Value::Array(many), "the one too many stays in the file");
        assert!(saved.save(named("One more"), None).unwrap_err().contains("32"));
        assert_eq!(saved.save(named("One more"), Some(&named("0"))), Ok(Some("0".into())), "changing one is fine");

        assert_eq!(check_name(&"ä".repeat(LONGEST_SCENE_NAME)), Ok(()));
        let mut scene = named("Lamps");
        let lamp = |n: usize| (format!("com.example.lamp:{n}").parse::<cs_model::DeviceId>().unwrap(), LightSet::default());
        scene.lamps.own = (0..MOST_SCENE_LAMPS).map(lamp).collect();
        assert_eq!(check(&scene), Ok(()));
        scene.lamps.own.extend([lamp(MOST_SCENE_LAMPS)]);
        assert!(check(&scene).is_err());
    }

    #[test]
    fn scenes_are_added_renamed_and_deleted() {
        let mut saved = SavedScenes::read(json!({ "scenes": [{ "name": "A" }, { "name": "B", "new": 1 }] })).unwrap();
        assert_eq!(saved.save(named("C"), None), Ok(None));
        assert_eq!(saved.save(named("a"), Some(&named("A"))), Ok(Some("A".into())), "new capitals");
        assert_eq!(names(&saved), ["a", "C"]);
        for (name, was) in [("c", Some(named("a"))), ("A", None)] {
            assert!(saved.save(named(name), was.as_ref()).unwrap_err().contains("already"));
        }
        assert!(saved.save(named(""), Some(&named("a"))).is_err() && saved.delete("nobody").is_err());
        assert_eq!(saved.write()["scenes"].as_array().unwrap().len(), 3);
        // The unusable "B" makes way, or the file would have two.
        assert_eq!(saved.save(named("b"), Some(&named("C"))), Ok(Some("C".into())));
        assert_eq!(saved.write()["scenes"], json!([{ "name": "a" }, { "name": "b" }]));
        assert_eq!(saved.delete("B"), Ok("b".into()));
        assert_eq!(names(&saved), ["a"]);
    }

    #[test]
    fn what_another_window_did_is_not_written_over() {
        let mut saved = SavedScenes::read(json!({ "scenes": [{ "name": "A" }, { "name": "B" }] })).unwrap();
        let dark = |name: &str| {
            let lamps = SceneLamps { all: Some(LightSet::default()), own: BTreeMap::new() };
            Scene { lamps, ..named(name) }
        };
        saved.save(dark("A"), Some(&named("A"))).unwrap();
        let before = saved.clone();
        assert_eq!(saved.save(named("New"), Some(&named("A"))), Err(CHANGED.into()));
        assert_eq!(saved.save(named("New"), Some(&named("Gone"))), Err(DELETED.into()));
        assert_eq!(saved, before);
        // The same once more, because the first answer got lost.
        assert_eq!(saved.save(dark("A"), Some(&named("A"))), Ok(Some("A".into())));
        saved.save(dark("New"), Some(&dark("A"))).unwrap();
        for was in [Some(dark("A")), None] {
            assert_eq!(saved.save(dark("New"), was.as_ref()), Ok(Some("New".into())));
        }
        assert_eq!(names(&saved), ["New", "B"]);
    }

    #[test]
    fn a_scene_can_be_put_first() {
        let mut saved = SavedScenes::read(json!({ "scenes": [{ "name": "A" }, { "name": "B" }, { "name": "C" }] })).unwrap();
        for (name, order) in [("b", ["B", "A", "C"]), ("B", ["B", "A", "C"]), ("C", ["C", "B", "A"])] {
            saved.put_first(name).unwrap();
            assert_eq!(names(&saved), order);
        }
        assert!(saved.put_first("D").is_err());
        assert_eq!(names(&SavedScenes::read(saved.write()).unwrap()), ["C", "B", "A"], "kept");
    }
}
