//! `zones@1`: a device with many small lights, and which parts of it have how many. Which colours they show comes with the
//! light effects.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::PartKind;
use crate::text::without_marks;

/// More than any device has.
pub const MOST_ZONES: usize = 64;
/// All zones of a device together.
pub const MOST_LIGHTS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadZones {
    #[error("a device has 1 to {MOST_ZONES} zones, with {MOST_LIGHTS} lights together at most")]
    TooMany,
    #[error("a zone's name is 1 to 80 characters on one line")]
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawZones")]
pub struct Zones {
    /// What the device is. It decides on which page it is shown.
    pub part: PartKind,
    zones: Vec<Zone>,
}

/// Lights that belong together, such as one connector on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub name: String,
    /// 0 for a connector when nobody said yet how many lights hang on it.
    pub lights: u16,
    /// Only for a connector, where the user has to say how many lights hang on it: the most it can have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most: Option<u16>,
    /// The number that came with core's last request to set this connector's lights, once the plugin has tried it and
    /// read the list again. `lights` then says whether it was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawZones {
    part: PartKind,
    zones: Vec<Zone>,
}

impl Zones {
    pub fn new(part: PartKind, mut zones: Vec<Zone>) -> Result<Self, BadZones> {
        let lights: usize = zones.iter().map(|zone| usize::from(zone.lights)).sum();
        if !(1..=MOST_ZONES).contains(&zones.len()) || lights > MOST_LIGHTS {
            return Err(BadZones::TooMany);
        }
        for zone in &mut zones {
            zone.name = without_marks(std::mem::take(&mut zone.name));
        }
        let fits = |zone: &Zone| (1..=80).contains(&zone.name.chars().count()) && !zone.name.chars().any(char::is_control);
        if zones.iter().all(fits) { Ok(Self { part, zones }) } else { Err(BadZones::Name) }
    }
    pub fn zones(&self) -> &[Zone] {
        &self.zones
    }
    pub fn lights(&self) -> usize {
        self.zones.iter().map(|zone| usize::from(zone.lights)).sum()
    }
}

impl TryFrom<RawZones> for Zones {
    type Error = BadZones;
    fn try_from(raw: RawZones) -> Result<Self, BadZones> {
        Self::new(raw.part, raw.zones)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the schema can't say.
    #[test]
    fn all_lights_count_together() {
        let zone = |lights| Zone { name: "Connector".into(), lights, most: Some(1024), tried: None };
        assert_eq!(Zones::new(PartKind::Board, vec![zone(1000), zone(24)]).unwrap().lights(), 1024);
        assert_eq!(Zones::new(PartKind::Board, vec![zone(1000), zone(25)]), Err(BadZones::TooMany));
    }

    #[test]
    fn a_zone_name_cannot_turn_the_text_around() {
        let zone = |name: &str| vec![Zone { name: name.into(), lights: 1, most: None, tried: None }];
        assert_eq!(Zones::new(PartKind::Board, zone("Logo\u{202e}")).unwrap().zones()[0].name, "Logo");
        assert_eq!(Zones::new(PartKind::Board, zone("\u{200f}")), Err(BadZones::Name));
    }
}
