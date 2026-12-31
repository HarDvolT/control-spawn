//! `control.json`: who is in control of each lamp, and what each lamp showed, so that both outlive a restart. No I/O.
//!
//! An entry that can't be used here, damaged or from a newer version, stays in the file as it was. Nothing of it is
//! ever sent.

use std::collections::BTreeMap;

use cs_model::control::{Follows, Source, Standing, Tier, Tone, Until};
use cs_model::{DeviceId, LightSet, LightState};
use cs_rules::RuleId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::hub::{shown, want};
use crate::scenes::check_name;

const VERSION: u64 = 1;
/// Far more than a home has.
const MOST_WISHES: usize = 1024;
const MOST_LAMPS: usize = 256;

/// What a lamp showed, and what it had been told, when we last had to do with it. Without this, a change made in its
/// own app while we were away would look like how it has always been, and be painted over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remembered {
    pub shows: LightState,
    #[serde(default)]
    pub told: LightState,
    #[serde(default, skip_serializing_if = "Waiting::is_nothing")]
    pub waiting: Waiting,
}

impl Remembered {
    pub fn without_tone(mut self) -> Self {
        for state in [&mut self.shows, &mut self.told] {
            (state.color, state.kelvin) = (None, None);
        }
        self.waiting.tone = false;
        self
    }
}

/// The fields somebody asked for that the lamp never confirmed. When is not kept: after a restart it is long ago.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Waiting {
    pub on: bool,
    pub brightness: bool,
    pub tone: bool,
}

impl Waiting {
    fn is_nothing(&self) -> bool {
        *self == Self::default()
    }
}

/// What the file holds and this version can't use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unused {
    wishes: Vec<Value>,
    lamps: Map<String, Value>,
    /// Everything else in the file.
    other: Map<String, Value>,
}

impl Unused {
    /// What the user gives back is gone, also the part that only another version could read.
    pub fn forget(&mut self, device: &DeviceId) {
        let name = device.to_string();
        self.wishes.retain(|entry| entry["device"].as_str() != Some(name.as_str()));
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved {
    /// Oldest first.
    pub wishes: Vec<Standing>,
    pub scene_rule: Option<String>,
    pub lamps: BTreeMap<DeviceId, Remembered>,
    pub unused: Unused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// Another version wrote it. It mustn't be written over.
    OtherVersion,
    Damaged,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wish {
    device: DeviceId,
    by: Who,
    want: LightSet,
    /// It matches the PC's lights. Then `want` names no colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follows: Option<Follows>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waiting: bool,
}

/// Alerts and helpers end on their own, so they aren't kept.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Who {
    Default,
    App,
    Outside,
    Scene(String),
    Rule(String),
}

fn lasts(source: &Source) -> Until {
    if source.tier() == Tier::Hand { Until::GiveBack } else { Until::SourceEnds }
}

fn is_rule(name: &str) -> bool {
    name.strip_prefix("user:").is_some_and(|id| id.parse::<RuleId>().is_ok())
}

impl Wish {
    fn read(self) -> Option<Standing> {
        let source = match self.by {
            Who::Default => Source::Default,
            Who::App => Source::App,
            Who::Outside => Source::Outside,
            Who::Scene(name) => Source::Scene(check_name(&name).ok().map(|()| name)?),
            Who::Rule(name) => Source::Rule(Some(name).filter(|name| is_rule(name))?),
        };
        let (mut want, until) = (want(self.want.get()), lasts(&source));
        match (self.follows, want.tone) {
            (Some(_), Some(_)) => return None,
            (Some(follows), None) => want.tone = Some(Tone::FollowPc(follows)),
            (None, _) if *self.want.get() == LightState::default() => return None,
            (None, _) => {}
        }
        Some(Standing { device: self.device, want, source, until, waiting: self.waiting })
    }

    fn of(standing: Standing) -> Option<Self> {
        if standing.until != lasts(&standing.source) {
            return None;
        }
        let by = match standing.source {
            Source::Default => Who::Default,
            Source::App => Who::App,
            Source::Outside => Who::Outside,
            Source::Scene(name) => Who::Scene(name),
            Source::Rule(name) => Who::Rule(name),
            Source::Agent(_) | Source::Alert(_) => return None,
        };
        let follows = match standing.want.tone {
            Some(Tone::FollowPc(follows)) => Some(follows),
            _ => None,
        };
        let want = LightSet::new(shown(&standing.want)).ok()?;
        Some(Self { device: standing.device, by, want, follows, waiting: standing.waiting })
    }
}

impl Saved {
    pub fn read(file: Value) -> Result<Self, Unread> {
        let Value::Object(mut other) = file else { return Err(Unread::Damaged) };
        match other.remove("version").and_then(|version| version.as_u64()) {
            Some(VERSION) => {}
            Some(_) => return Err(Unread::OtherVersion),
            None => return Err(Unread::Damaged),
        }
        let mut saved = Self::default();
        if let Some(Value::Array(entries)) = other.remove("wishes") {
            for entry in entries {
                let wish = serde_json::from_value::<Wish>(entry.clone()).ok().and_then(Wish::read);
                match wish {
                    Some(wish) if saved.wishes.len() < MOST_WISHES => saved.wishes.push(wish),
                    _ => saved.unused.wishes.push(entry),
                }
            }
        }
        if let Some(Value::Object(lamps)) = other.remove("lamps") {
            for (name, entry) in lamps {
                let lamp = serde_json::from_value::<Remembered>(entry.clone()).ok();
                match name.parse::<DeviceId>().ok().zip(lamp) {
                    Some((id, lamp)) if saved.lamps.len() < MOST_LAMPS => drop(saved.lamps.insert(id, lamp)),
                    _ => drop(saved.unused.lamps.insert(name, entry)),
                }
            }
        }
        saved.scene_rule = other.remove("sceneRule").and_then(|name| name.as_str().map(str::to_owned));
        saved.scene_rule = saved.scene_rule.filter(|name| is_rule(name));
        saved.unused.other = other;
        Ok(saved)
    }
}

/// The file. When there is too much, the oldest wishes go.
pub fn write<'a>(
    wishes: impl Iterator<Item = Standing>,
    scene_rule: Option<&str>,
    lamps: impl Iterator<Item = (&'a DeviceId, Remembered)>,
    unused: &Unused,
) -> Value {
    let wishes: Vec<Value> = wishes.filter_map(Wish::of).map(|wish| json!(wish)).collect();
    let too_many = wishes.len().saturating_sub(MOST_WISHES);
    let wishes: Vec<Value> = wishes.into_iter().skip(too_many).chain(unused.wishes.iter().cloned()).collect();
    let mut all = unused.lamps.clone();
    all.extend(lamps.take(MOST_LAMPS).map(|(id, lamp)| (id.to_string(), json!(lamp))));
    let mut file = unused.other.clone();
    file.insert("version".into(), VERSION.into());
    file.insert("wishes".into(), wishes.into());
    file.insert("lamps".into(), all.into());
    if let Some(rule) = scene_rule {
        file.insert("sceneRule".into(), rule.into());
    }
    file.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(saved: &Saved) -> Value {
        let lamps = saved.lamps.iter().map(|(id, lamp)| (id, lamp.clone()));
        write(saved.wishes.iter().cloned(), saved.scene_rule.as_deref(), lamps, &saved.unused)
    }

    #[test]
    fn a_bad_entry_loses_no_other_and_is_not_used() {
        let lamp = "com.example.lamp:1";
        let wish = |by: Value, want: Value| json!({ "device": lamp, "by": by, "want": want });
        let good = [
            wish(json!("app"), json!({ "brightness": 20 })),
            wish(json!({ "scene": "Night" }), json!({ "on": false })),
            wish(json!({ "rule": "user:r1" }), json!({ "kelvin": 2700 })),
            json!({ "device": lamp, "by": "app", "want": {}, "follows": "pc" }),
            json!({ "device": lamp, "by": "app", "want": { "on": true }, "follows": { "part": "pump" } }),
        ];
        let bad = [
            wish(json!("app"), json!({})),
            wish(json!("app"), json!({ "brightness": 0 })),
            wish(json!("app"), json!({ "color": "#112233", "kelvin": 2700 })),
            wish(json!("app"), json!({ "on": true, "start": true })),
            json!({ "device": lamp, "by": "app", "want": { "kelvin": 2700 }, "follows": "pc" }),
            json!({ "device": lamp, "by": "app", "want": {}, "follows": "screen" }),
            wish(json!("fans"), json!({ "on": true })),
            wish(json!({ "alert": "x" }), json!({ "on": true })),
            wish(json!({ "rule": "lock" }), json!({ "on": true })),
            wish(json!({ "scene": " x " }), json!({ "on": true })),
            json!({ "device": "no colon", "by": "app", "want": { "on": true } }),
            json!({ "device": lamp, "by": "app", "want": { "on": true }, "heat": true }),
            json!(7),
        ];
        let left = json!({ "shows": { "on": true }, "told": {}, "waiting": { "brightness": true } });
        let wishes: Vec<Value> = good.iter().chain(&bad).cloned().collect();
        let saved = Saved::read(json!({
            "version": 1,
            "wishes": wishes,
            "lamps": { lamp: left, "com.example.lamp:2": { "shows": { "fan": 1 } }, "no colon": left, "com.example.lamp:3": 7 },
            "sceneRule": "lock",
            "later": [1],
        }))
        .unwrap();
        assert_eq!(saved.wishes.len(), good.len());
        assert_eq!(saved.lamps.keys().map(ToString::to_string).collect::<Vec<_>>(), [lamp]);
        assert_eq!(saved.scene_rule, None);
        let waiting = Waiting { brightness: true, ..Waiting::default() };
        assert_eq!(saved.lamps.values().next().map(|lamp| lamp.waiting), Some(waiting));
        let written = again(&saved);
        assert_eq!(written["wishes"], Value::Array(wishes), "what we can't use stays as it was");
        assert_eq!(written["lamps"].as_object().unwrap().len(), 4);
        assert_eq!(written["later"], json!([1]));
        assert_eq!(Saved::read(written), Ok(saved.clone()));

        // Giving back takes the lamp's unusable ones along.
        let mut unused = saved.unused;
        unused.forget(&lamp.parse().unwrap());
        assert_eq!(unused.wishes, [bad[10].clone(), json!(7)]);
    }

    #[test]
    fn a_file_from_elsewhere_is_not_taken() {
        assert_eq!(Saved::read(json!({ "version": 2 })), Err(Unread::OtherVersion));
        for damaged in [json!(null), json!([]), json!({}), json!({ "version": "1" })] {
            assert_eq!(Saved::read(damaged.clone()), Err(Unread::Damaged), "{damaged}");
        }
        assert_eq!(Saved::read(json!({ "version": 1, "wishes": 7, "lamps": [] })), Ok(Saved::default()));
    }
}
