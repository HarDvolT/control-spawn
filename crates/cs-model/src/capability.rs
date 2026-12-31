//! What a device can do. Each one is a versioned contract, such as `light@1`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

macro_rules! capabilities {
    ($($name:ident = $text:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "&'static str")]
        pub enum CapabilityKind { $($name),+ }

        impl CapabilityKind {
            pub const ALL: &[CapabilityKind] = &[$(CapabilityKind::$name),+];
            pub fn as_str(self) -> &'static str {
                match self { $(CapabilityKind::$name => $text),+ }
            }
        }
    };
}

capabilities! {
    Light = "light@1", Switch = "switch@1", Appliance = "appliance@1", Network = "network@1", Sensor = "sensor@1",
    Pointer = "pointer@1", Buttons = "buttons@1", Battery = "battery@1", Zones = "zones@1", Headset = "headset@1", Onboard = "onboard@1",
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("this version doesn't know the capability {0}")]
pub struct UnknownCapability(pub String);

impl FromStr for CapabilityKind {
    type Err = UnknownCapability;
    fn from_str(text: &str) -> Result<Self, UnknownCapability> {
        Self::ALL.iter().copied().find(|c| c.as_str() == text).ok_or_else(|| UnknownCapability(text.to_owned()))
    }
}

impl TryFrom<String> for CapabilityKind {
    type Error = UnknownCapability;
    fn try_from(text: String) -> Result<Self, UnknownCapability> {
        text.parse()
    }
}

impl From<CapabilityKind> for &'static str {
    fn from(kind: CapabilityKind) -> Self {
        kind.as_str()
    }
}

impl fmt::Display for CapabilityKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The two halves of the Devices page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Half {
    Desk,
    Room,
}

/// What a device with `zones@1` is. Its lights alone don't tell a keyboard from a memory stick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PartKind {
    Board,
    Memory,
    GraphicsCard,
    Cooler,
    Strip,
    Case,
    Keyboard,
    Mouse,
    Mousepad,
    Headset,
    Other,
}

/// A part of the PC that can have a look of its own. Which lights belong to it is the core's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightPart {
    CaseFans,
    Radiator,
    Pump,
    Memory,
    GraphicsCard,
    /// The board's own lights, not what hangs on its connectors.
    Board,
}

impl PartKind {
    /// Parts of the PC itself.
    pub fn is_pc_part(self) -> bool {
        use PartKind::*;
        match self {
            Board | Memory | GraphicsCard | Cooler | Strip | Case => true,
            Keyboard | Mouse | Mousepad | Headset | Other => false,
        }
    }
}

/// The page that shows a device. PC parts are never in the device lists: their lights are on the Lighting page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Devices(Half),
    Lighting,
}

impl Place {
    /// Where a device goes until the user moves it. `part` comes with `zones@1`. `wired_or_bluetooth` settles the
    /// ones that only show a battery or a reading, because those exist both on a desk and in a room.
    pub fn of(capabilities: &[CapabilityKind], part: Option<PartKind>, wired_or_bluetooth: bool) -> Place {
        use CapabilityKind::*;
        let has = |wanted: &[CapabilityKind]| capabilities.iter().any(|c| wanted.contains(c));
        // One desk capability is enough: a mouse with a lamp in it is still a mouse.
        if has(&[Pointer, Buttons, Headset, Onboard]) {
            return Place::Devices(Half::Desk);
        }
        if has(&[Zones]) {
            return if part.is_some_and(PartKind::is_pc_part) { Place::Lighting } else { Place::Devices(Half::Desk) };
        }
        if has(&[Light, Switch, Appliance, Network]) {
            return Place::Devices(Half::Room);
        }
        Place::Devices(if wired_or_bluetooth { Half::Desk } else { Half::Room })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CapabilityKind::*;

    #[test]
    fn every_name_reads_back_and_carries_a_version() {
        for kind in CapabilityKind::ALL {
            assert_eq!(kind.as_str().parse(), Ok(*kind));
            assert!(kind.as_str().ends_with("@1"), "{kind}");
        }
        for unknown in ["light", "light@2", "fan.channel", "leds@1"] {
            assert!(unknown.parse::<CapabilityKind>().is_err(), "{unknown}");
        }
    }

    #[test]
    fn no_capability_is_about_fans() {
        assert!(CapabilityKind::ALL.iter().all(|c| !c.as_str().contains("fan")));
    }

    #[test]
    fn desk_gear_room_things_and_pc_parts_never_mix() {
        let (desk, room) = (Place::Devices(Half::Desk), Place::Devices(Half::Room));
        for (caps, part, usb, place) in [
            (&[Pointer, Buttons, Battery][..], None, true, desk),
            (&[Pointer, Zones], Some(PartKind::Mouse), true, desk),
            (&[Zones, Light], Some(PartKind::Keyboard), true, desk),
            (&[Zones], Some(PartKind::Other), true, desk),
            (&[Zones], Some(PartKind::Memory), false, Place::Lighting),
            // The board's lights are on USB too. That doesn't make it desk gear.
            (&[Zones], Some(PartKind::Board), true, Place::Lighting),
            (&[Zones, Sensor], Some(PartKind::GraphicsCard), false, Place::Lighting),
            (&[Light], None, false, room),
            (&[Appliance, Sensor], None, false, room),
            (&[Network], None, false, room),
            (&[Battery], None, true, desk),
            (&[Sensor], None, false, room),
        ] {
            assert_eq!(Place::of(caps, part, usb), place, "{caps:?} {part:?}");
        }
    }

    #[test]
    fn part_names_on_the_wire_stay_the_same() {
        for (part, text) in [(PartKind::GraphicsCard, "\"graphicsCard\""), (PartKind::Mousepad, "\"mousepad\"")] {
            assert_eq!(serde_json::to_string(&part).unwrap(), text);
        }
    }
}
