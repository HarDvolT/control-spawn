//! The part of today's `state` message this window shows. The full list is in `PipeContract.cs`.
//!
//! Everything may be missing. A missing reading stays missing: it is never 0.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use cs_ipc::core::Snapshot;
use cs_model::DeviceId;
use cs_rules::{Rule, Why};
use serde::Deserialize;

use crate::health::{CoreLink, Service};
use crate::history::{History, Sample};
use crate::scale::Scale;
use crate::scene::LIGHTS;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    pub system: System,
    pub fans: Vec<Fan>,
    pub fan_mode: Option<String>,
    pub lighting: Lighting,
    pub lamps: Option<Vec<Lamp>>,
    pub appliances: Option<Vec<Appliance>>,
    pub router: Option<Router>,
    pub scenes: Option<Vec<Scene>>,
    pub automations: Option<Automations>,
    pub health: Health,
    /// When the service put this message together.
    pub timestamp: String,
    /// The history in this message: all of it first, then with `history_is_delta` only what is new.
    #[serde(rename = "history")]
    pub samples: Vec<Sample>,
    pub history_is_delta: bool,
    /// All that was heard, kept from message to message.
    #[serde(skip)]
    pub history: Arc<History>,
    /// What the new core says. It comes over a pipe of its own, and not at all when no core runs.
    #[serde(skip)]
    pub core: Option<Snapshot>,
    /// The pretend PC's own rules. The real ones come with [`State::core`]: see [`crate::rules::list`].
    #[serde(skip)]
    pub rules: Option<RuleList>,
    /// To word when a rule ran.
    #[serde(skip)]
    pub clock: Option<Clock>,
    /// Whether the service is heard now. A message that came is fresh.
    #[serde(skip)]
    pub service: Service,
    #[serde(skip)]
    pub core_link: CoreLink,
    /// Why this window may only look. Nothing real says so yet, so only the pretend PC fills this.
    #[serde(skip)]
    pub read_only: Option<String>,
    /// How the user reads temperatures. The numbers in here are Celsius whatever it says.
    #[serde(skip)]
    pub scale: Scale,
}

/// This moment, as the user's own clock shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// Seconds since 1970, as the core counts.
    pub unix: u64,
    /// Minutes since 1970 on the clock at the wall.
    pub local: u64,
}

impl Clock {
    pub fn now() -> Self {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        #[cfg(windows)]
        let local = {
            let at = cs_win::session::local_time();
            u64::from(at.day) * DAY + u64::from(at.hour) * 60 + u64::from(at.minute)
        };
        // The window only runs elsewhere to be looked at.
        #[cfg(not(windows))]
        let local = unix / 60;
        Self { unix, local }
    }

    /// "today at 14:05", "yesterday at 14:05", "3 days ago at 14:05".
    pub fn words(self, unix: u64) -> String {
        // One from the future, after the clock was put back, counts as now.
        let ago = (self.unix / 60).saturating_sub(unix / 60);
        let at = self.local.saturating_sub(ago);
        let time = format!("{:02}:{:02}", at % DAY / 60, at % 60);
        match self.local / DAY - at / DAY {
            0 => format!("today at {time}"),
            1 => format!("yesterday at {time}"),
            days => format!("{days} days ago at {time}"),
        }
    }
}

/// In minutes.
const DAY: u64 = 24 * 60;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleList {
    pub rules: Vec<SeenRule>,
    /// What the user calls a device or a reading, by the id the rule holds.
    pub names: BTreeMap<String, String>,
    /// What a rule can do: the scenes, and the devices that are nothing but a lamp.
    pub scenes: Vec<String>,
    pub lamps: Vec<(DeviceId, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeenRule {
    pub rule: Rule,
    pub last: Last,
}

/// What the rule did last. The times are words, such as "today at 07:00".
#[derive(Debug, Clone, PartialEq)]
pub enum Last {
    NotYet,
    Running {
        since: String,
    },
    /// It left things that way, so it has no end.
    Ran {
        at: String,
    },
    Ended {
        at: String,
        why: Why,
    },
    /// Another rule's scene shows.
    Waits,
    NoReading,
    NoScene,
    NoLamp,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct System {
    pub cpu_temp: Option<f64>,
    pub cpu_load: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub gpu_load: Option<f64>,
    pub net_down_mbps: Option<f64>,
    pub net_up_mbps: Option<f64>,
    pub gpu_hotspot: Option<f64>,
    pub gpu_memory_junction: Option<f64>,
    pub board_temp: Option<f64>,
    pub dimm_temps: Option<Vec<Option<f64>>>,
    pub disks: Option<Vec<Disk>>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Disk {
    pub name: String,
    pub temp_c: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Fan {
    pub header: i32,
    pub name: String,
    pub rpm: Option<f64>,
    pub is_pump: bool,
    pub stalled: bool,
    /// The duty on the chip now, 0 to 100.
    pub percent: Option<f64>,
    pub controllable: Option<bool>,
    /// The mode's name, `BIOS` or `Fixed 100%`.
    pub curve: Option<String>,
    pub configuration: Option<FanSetup>,
    /// The temperature the curve is reading, averaged.
    pub following: Option<f64>,
    /// Set while the fan is being measured, like `60%`.
    pub measuring: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FanSetup {
    pub points: Vec<Point>,
    pub source: Option<String>,
    pub minimum: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Point {
    pub temperature: Option<f64>,
    pub percent: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lighting {
    pub effect: String,
    pub color: String,
    pub brightness: f64,
    pub speed: f64,
    pub devices: Vec<LightDevice>,
    /// Parts with their own effect: `device`, `device/zone/N` or `device/leds/first+count`.
    pub part_looks: Option<HashMap<String, Look>>,
    /// The core's own looks, one place for each part of the picture. It names parts and not lights, so while it shows
    /// its looks this takes the place of `part_looks`.
    #[serde(skip)]
    pub core_looks: Option<[Option<Look>; LIGHTS]>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Look {
    pub effect: String,
    pub color: String,
    pub brightness: f64,
    pub speed: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LightDevice {
    pub id: String,
    pub kind: String,
    pub zones: Option<Vec<Zone>>,
}

/// A header for light strips has a changeable number of LEDs, so its most is over its least.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Zone {
    pub first_led: u32,
    pub led_count: u32,
    pub min_leds: u32,
    pub max_leds: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lamp {
    pub model: String,
    pub name: Option<String>,
    pub connected: bool,
    pub on: bool,
    pub brightness: i32,
    pub color: String,
    /// `own`, or a way to match the PC: `pc`, `average` or `map`.
    pub follow: String,
    /// Set when it shows white of this warmth instead of `color`.
    pub kelvin: Option<i32>,
    /// The number Xiaomi gave it.
    pub device_id: Option<u32>,
}

impl Lamp {
    pub fn matches_pc(&self) -> bool {
        matches!(self.follow.as_str(), "pc" | "average" | "map")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Appliance {
    pub name: String,
    pub connected: bool,
    pub status: String,
    pub temperature: Option<f64>,
    pub target_temperature: Option<f64>,
    pub remaining_minutes: Option<f64>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Router {
    pub connected: bool,
    pub network: Option<String>,
    /// How good the signal is, 0 to 100, and as 0 to 5 bars.
    pub score: Option<i32>,
    pub bars: Option<i32>,
    pub ping_ms: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scene {
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Automations {
    pub scene: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Health {
    pub mock: bool,
    pub fan_failsafe_active: bool,
    pub handback: Option<String>,
    pub last_failsafe_reason: Option<String>,
    /// When the fans last went to 100% for safety, as the service writes a time.
    pub last_failsafe: Option<String>,
    /// What the service says is wrong, in its own words.
    pub warnings: Vec<String>,
    /// Today's service doesn't say this, so only the pretend PC fills it.
    #[serde(skip)]
    pub bios_lost: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when_in_the_users_own_time() {
        // 10 January 1970, 00:30 where the user is, which is two hours ahead.
        let (day, hour) = (24 * 3600, 3600);
        let clock = Clock { unix: 8 * day + 22 * hour + 1859, local: 9 * 1440 + 30 };
        for (ago, words) in [
            (0, "today at 00:30"),
            (29 * 60, "today at 00:01"),
            (31 * 60, "yesterday at 23:59"),
            (24 * hour, "yesterday at 00:30"),
            (24 * hour + 31 * 60, "2 days ago at 23:59"),
        ] {
            assert_eq!(clock.words(clock.unix - ago), words);
        }
        assert_eq!(clock.words(clock.unix + hour), "today at 00:30");
        assert_eq!(clock.words(0), "9 days ago at 02:00");
    }
}
