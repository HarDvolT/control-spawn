//! Everything this crate believes about the bridge, in one place.
//!
//! **Not checked against the documentation yet.** The official pages (developers.meethue.com) couldn't be opened when
//! this was written. It comes from general knowledge of the public API. The numbers in brackets are the ones in the
//! README's check list.

use std::time::Duration;

// [1] Pairing: POST, with one JSON object. The answer is a list with one "success" or "error" object.
pub const PAIR_PATH: &str = "/api";
/// [2] "app name#device name", at most 20 and 19 characters. Fixed, so the PC's name never leaves the PC.
pub const DEVICE_TYPE: &str = "control_spawn#pc";
/// [3] The error number for "the button on the bridge wasn't pressed".
pub const PRESS_BUTTON: u64 = 101;
/// [4] The button counts for about 30 seconds after the press. We ask for twice that long, so there is time to walk.
pub const PAIR_TIME: Duration = Duration::from_secs(60);
/// Our own choice, not the bridge's: often enough to feel quick.
pub const PAIR_PAUSE: Duration = Duration::from_secs(2);

/// [5] The header that carries the key.
pub const KEY_HEADER: &str = "hue-application-key";
/// [6] Keys are 40 characters today: letters, digits and "-". We leave some room.
pub const KEY_LENGTH: std::ops::RangeInclusive<usize> = 10..=64;
pub fn key_character(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

/// [7] GET lists all lamps. PUT to the same path, "/" and the lamp's id changes one.
pub const LIGHTS_PATH: &str = "/clip/v2/resource/light";
/// [8] GET lists which devices the bridge can reach over Zigbee.
pub const CONNECTIONS_PATH: &str = "/clip/v2/resource/zigbee_connectivity";
/// [10] GET lists the devices. A lamp is one service of a device, and the device has the name.
pub const DEVICES_PATH: &str = "/clip/v2/resource/device";
/// [9] The words for it. A word that isn't here means "unknown".
pub fn connected(status: &str) -> Option<bool> {
    match status {
        "connected" => Some(true),
        "disconnected" | "connectivity_issue" => Some(false),
        // The bridge is still looking for it.
        "pending_discovery" => None,
        _ => None,
    }
}

// [10] to [14] are the field names in lamp.rs and change.rs.

/// [15] 1,000,000 / kelvin. A lamp's own range outside this is taken for nonsense.
pub const MIREK_SANE: std::ops::RangeInclusive<u16> = 50..=1000;
/// [15] For a lamp with white tones that doesn't say its range: 2000 to 6500 K.
pub const MIREK_USUAL: (u16, u16) = (153, 500);

/// [16] About 10 commands a second to lamps, counted over the whole bridge.
pub const LIGHT_PAUSE: Duration = Duration::from_millis(100);
/// [17] About 1 a second to groups. We never address a group, but a full list is heavy too, so it gets the same pause.
pub const LIST_PAUSE: Duration = Duration::from_secs(1);

/// [18] What an HTTP status means.
pub fn meaning(status: u16) -> Meaning {
    match status {
        200 | 207 => Meaning::Fine,
        401 | 403 => Meaning::KeyRefused,
        404 => Meaning::NotFound,
        429 | 503 => Meaning::Busy,
        _ => Meaning::Other,
    }
}

pub enum Meaning {
    /// 207: done, but with remarks in "errors".
    Fine,
    KeyRefused,
    NotFound,
    Busy,
    Other,
}
