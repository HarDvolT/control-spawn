//! The service's `settings.json`: scenes, lamps, lights, rules, devices and fans.

use cs_model::rules::{RuleSettings, TimeOfDay};

use crate::fans::{FanMode, SavedFans, saved_fans};
use crate::json::{self, Node};
use crate::lamps::{Lamp, LampLook, lamp, lamp_look, lamps};
use crate::lights::{CaseMap, LedLayers, Lighting, MAX_LEDS, SensorLook, case_map, led_layers, lighting, sensor_look, switches};
use crate::read::*;
use crate::time::{Timestamp, timestamp};

/// The only layout there is so far. Files from before it had a number are the same, without that field.
const SCHEMA: i64 = 1;
const MAX_ENTRIES: usize = 1024;

/// Zone number and how many lights it has.
pub type ZoneSizes = Vec<(u32, u16)>;

/// `None` means that the file didn't say, or that it couldn't be read and there is a note.
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceSettings {
    pub devices: Option<Vec<KnownDevice>>,
    pub discovery: Option<Discovery>,
    /// Only for the guardian. See [`SavedFans`].
    pub fans: SavedFans,
    pub lighting: Option<Lighting>,
    /// Parts that show a reading, by device id or `device/zone/0`.
    pub sensor_lights: Option<Vec<(String, SensorLook)>>,
    pub case_map: Option<CaseMap>,
    pub event_flashes: Option<EventFlashes>,
    /// Which devices follow the effect.
    pub synced_devices: Option<Vec<(String, bool)>>,
    pub led_layers: Option<Vec<(String, LedLayers)>>,
    /// Parts with an effect of their own.
    pub part_looks: Option<Vec<(String, Lighting)>>,
    /// The number of lights in each zone of a device.
    pub zone_sizes: Option<Vec<(String, ZoneSizes)>>,
    /// The one lamp from before there could be more. [`ServiceSettings::lamps_in_use`] picks the right one.
    pub lamp: Option<Lamp>,
    pub lamps: Option<Vec<Lamp>>,
    pub open_rgb_path: Option<String>,
    pub launch_open_rgb: Option<bool>,
    pub router_enabled: Option<bool>,
    pub router_host: Option<String>,
    pub rules: Option<SavedRules>,
    /// In the user's order. Today's app adds any of its six own scenes that is missing. That is up to the caller here.
    pub scenes: Option<Vec<Scene>>,
}

impl ServiceSettings {
    pub fn lamps_in_use(&self) -> &[Lamp] {
        self.lamps.as_deref().unwrap_or(self.lamp.as_slice())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub name: String,
    /// Which mode the scene asks for. As with [`SavedFans`], only the guardian may act on it.
    pub fan_mode: Option<FanMode>,
    pub lighting: Option<Lighting>,
    /// For all lamps.
    pub lamps: Option<LampLook>,
}

/// Like `cs_model::rules::RuleSettings`, but it shows what the file really had.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedRules {
    pub game_enabled: Option<bool>,
    pub game_scene: Option<String>,
    pub night_enabled: Option<bool>,
    pub night_scene: Option<String>,
    pub night_start: Option<String>,
    pub night_end: Option<String>,
    pub lock_enabled: Option<bool>,
    pub lock_scene: Option<String>,
    pub extra_games: Option<Vec<String>>,
}

impl SavedRules {
    /// Fills the gaps from `rest`, usually the defaults.
    pub fn or(self, rest: RuleSettings) -> RuleSettings {
        RuleSettings {
            game_enabled: self.game_enabled.unwrap_or(rest.game_enabled),
            game_scene: self.game_scene.unwrap_or(rest.game_scene),
            night_enabled: self.night_enabled.unwrap_or(rest.night_enabled),
            night_scene: self.night_scene.unwrap_or(rest.night_scene),
            night_start: self.night_start.unwrap_or(rest.night_start),
            night_end: self.night_end.unwrap_or(rest.night_end),
            lock_enabled: self.lock_enabled.unwrap_or(rest.lock_enabled),
            lock_scene: self.lock_scene.unwrap_or(rest.lock_scene),
            extra_games: self.extra_games.or(rest.extra_games),
        }
    }
}

/// Which events may flash the lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventFlashes {
    pub ping_spike: Option<bool>,
    pub poor_signal: Option<bool>,
    pub fan_failsafe: Option<bool>,
    pub scene_change: Option<bool>,
    pub notification: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Discovery {
    pub auto_join_new_rgb: Option<bool>,
    pub notify_new_devices: Option<bool>,
    pub cooking_light_flash: Option<bool>,
}

choices! {
    DeviceKind {
        Lamp = "Lamp", RgbController = "RgbController", FanHeader = "FanHeader", Router = "Router",
        NetworkDevice = "NetworkDevice", Appliance = "Appliance",
    }
}
choices! {
    DeviceStatus { Ready = "Ready", NeedsToken = "NeedsToken", Unsupported = "Unsupported", Offline = "Offline" }
}

/// A device the app found before. Addresses are private: they don't belong in a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownDevice {
    pub id: String,
    pub kind: DeviceKind,
    pub name: Option<String>,
    /// The name the user typed in.
    pub user_name: Option<String>,
    pub detected_name: Option<String>,
    /// How it was found, such as "miio".
    pub source: Option<String>,
    pub sources: Option<Vec<String>>,
    pub first_seen: Option<Timestamp>,
    pub last_seen: Option<Timestamp>,
    pub status: Option<DeviceStatus>,
    pub online_status: Option<DeviceStatus>,
    pub capabilities: Option<Vec<String>>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub vendor: Option<String>,
    /// The number Mi Home gave it.
    pub device_id: Option<u32>,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub dismissed: Option<bool>,
    pub configured: Option<bool>,
}

/// Reads the service's `settings.json`.
pub fn service_settings(text: &str) -> Import<ServiceSettings> {
    import(text, |node, at| {
        record(node, at, |r| {
            if !r.field("schemaVersion").with(is_ours).unwrap_or(true) {
                r.ignore_rest();
                return None;
            }
            Some(settings(r))
        })?
    })
}

/// False for a file from a newer version. Taking over half of it would quietly drop what we don't know.
fn is_ours(node: &Node, at: &At) -> Option<bool> {
    let version = match node {
        Node::Number(n) => Some(*n),
        Node::Text(t) => json::number(t),
        _ => None,
    };
    let Some(version) = version else {
        // As today: a version that isn't a number is a broken field, and the rest is still worth reading.
        at.note(Why::WrongType);
        return None;
    };
    let ours = version.whole.is_some_and(|v| (0..=SCHEMA).contains(&v));
    if !ours {
        at.note(if version.value > 0.0 { Why::NewerVersion } else { Why::OutOfRange });
    }
    Some(ours)
}

fn settings(r: &mut Record) -> ServiceSettings {
    let fans = saved_fans(r);
    ServiceSettings {
        devices: r.field("devices").with(devices),
        discovery: r.field("discovery").with(|n, at| {
            record(n, at, |r| Discovery {
                auto_join_new_rgb: r.field("autoJoinNewRgb").read(flag),
                notify_new_devices: r.field("notifyNewDevices").read(flag),
                cooking_light_flash: r.field("cookingLightFlash").read(flag),
            })
        }),
        fans,
        lighting: r.field("lighting").with(lighting(true)),
        sensor_lights: r.field("bindings").with(by_part(sensor_look)),
        case_map: r.field("map").with(case_map),
        event_flashes: r.field("events").with(|n, at| {
            record(n, at, |r| EventFlashes {
                ping_spike: r.field("pingSpike").read(flag),
                poor_signal: r.field("poorSignal").read(flag),
                fan_failsafe: r.field("fanFailsafe").read(flag),
                scene_change: r.field("sceneChange").read(flag),
                notification: r.field("notification").read(flag),
            })
        }),
        synced_devices: r.field("syncedDevices").with(switches),
        led_layers: r.field("ledLayers").with(by_part(led_layers)),
        part_looks: r.field("partLooks").with(by_part(lighting(false))),
        zone_sizes: r.field("zoneSizes").with(by_part(|n, at| {
            let lights = |n: &Node, at: &At| at.keep(whole(0, MAX_LEDS as i64)(n));
            pairs(n, at, MAX_ENTRIES, whole_key(0, i64::from(i32::MAX)), lights)
        })),
        lamp: r.field("lamp").with(lamp),
        lamps: r.field("lamps").nullable().with(lamps),
        open_rgb_path: r.field("openRgbPath").nullable().read(maybe_empty(1024)).flatten(),
        launch_open_rgb: r.field("launchOpenRgb").read(flag),
        router_enabled: r.field("routerEnabled").read(flag),
        router_host: r.field("routerHost").read(host),
        rules: r.field("automations").with(rules),
        scenes: r.field("scenes").with(scenes),
    }
}

fn by_part<T>(read: impl Fn(&Node, &At) -> Option<T>) -> impl Fn(&Node, &At) -> Option<Vec<(String, T)>> {
    move |node, at| pairs(node, at, MAX_ENTRIES, id_key(MAX_ID), &read)
}

fn scenes(node: &Node, at: &At) -> Option<Vec<Scene>> {
    let scene = |node: &Node, at: &At| {
        record(node, at, |r| {
            let fan_mode = r.field("fans").required().read(|node| match choice(FanMode::NAMES)(node)? {
                // A custom curve belongs to one fan, so no scene can ask for it.
                FanMode::Custom => Err(Why::NotAllowed),
                mode => Ok(mode),
            });
            let lighting = r.field("lighting").required().with(lighting(true));
            Scene { name: String::new(), fan_mode, lighting, lamps: r.field("lamp").required().with(lamp_look) }
        })
    };
    let scenes = pairs(node, at, MAX_ENTRIES, text_key(MAX_ID), scene)?;
    Some(scenes.into_iter().map(|(name, scene)| Scene { name, ..scene }).collect())
}

fn rules(node: &Node, at: &At) -> Option<SavedRules> {
    let time = |node: &Node| {
        let time = raw_text(node)?;
        TimeOfDay::parse(time).map(|_| time.trim().to_owned()).ok_or(Why::BadTime)
    };
    record(node, at, |r| SavedRules {
        game_enabled: r.field("gameEnabled").read(flag),
        game_scene: r.field("gameScene").read(text(MAX_ID)),
        night_enabled: r.field("nightEnabled").read(flag),
        night_scene: r.field("nightScene").read(text(MAX_ID)),
        night_start: r.field("nightStart").read(time),
        night_end: r.field("nightEnd").read(time),
        lock_enabled: r.field("lockEnabled").read(flag),
        lock_scene: r.field("lockScene").read(text(MAX_ID)),
        extra_games: r.field("extraGames").nullable().with(texts(1024)),
    })
}

fn texts(max: usize) -> impl Fn(&Node, &At) -> Option<Vec<String>> {
    move |node, at| list(node, at, MAX_ENTRIES, |node, at| at.keep(text(max)(node)))
}

fn devices(node: &Node, at: &At) -> Option<Vec<KnownDevice>> {
    let seen = std::cell::RefCell::new(Vec::new());
    list(node, at, MAX_ENTRIES, |node, at| {
        let device = record(node, at, device)??;
        if seen.borrow().contains(&device.id) {
            at.note(Why::Duplicate);
            return None;
        }
        seen.borrow_mut().push(device.id.clone());
        Some(device)
    })
}

fn device(r: &mut Record) -> Option<KnownDevice> {
    let (id, kind) = (r.field("id").required().read(id), r.field("kind").required().read(choice(DeviceKind::NAMES)));
    let device = KnownDevice {
        id: id.clone().unwrap_or_default(),
        kind: kind.unwrap_or(DeviceKind::NetworkDevice),
        name: r.field("name").read(text(MAX_ID)),
        user_name: r.field("userName").nullable().read(text(40)),
        detected_name: r.field("detectedName").nullable().read(text(MAX_ID)),
        source: r.field("source").read(text(MAX_ID)),
        sources: r.field("sources").nullable().with(texts(MAX_ID)),
        first_seen: r.field("firstSeen").read(timestamp),
        last_seen: r.field("lastSeen").read(timestamp),
        status: r.field("status").read(choice(DeviceStatus::NAMES)),
        online_status: r.field("onlineStatus").nullable().read(choice(DeviceStatus::NAMES)),
        capabilities: r.field("capabilities").with(texts(MAX_ID)),
        model: r.field("model").nullable().read(text(MAX_ID)),
        firmware: r.field("firmware").nullable().read(text(MAX_ID)),
        vendor: r.field("vendor").nullable().read(text(MAX_ID)),
        device_id: r.field("deviceId").nullable().read(whole(0, i64::from(u32::MAX))),
        ip: r.field("ip").nullable().read(host),
        mac: r.field("mac").nullable().read(text(64)),
        dismissed: r.field("dismissed").read(flag),
        configured: r.field("configured").read(flag),
    };
    id.and(kind).map(|_| device)
}
