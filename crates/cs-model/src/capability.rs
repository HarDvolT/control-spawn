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

/// The two halves of the Devices page. PC parts are in neither: they live in Cooling and Lighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Half {
    Desk,
    Room,
}

impl Half {
    /// Where a device goes until the user moves it. `wired_or_bluetooth` settles the ones that only show a
    /// battery or a reading, because those exist both on a desk and in a room.
    pub fn of(capabilities: &[CapabilityKind], wired_or_bluetooth: bool) -> Half {
        use CapabilityKind::*;
        // One desk capability is enough: a mouse with a lamp in it is still a mouse.
        if capabilities.iter().any(|c| matches!(c, Pointer | Buttons | Zones | Headset | Onboard)) {
            return Half::Desk;
        }
        if capabilities.iter().any(|c| matches!(c, Light | Switch | Appliance | Network)) {
            return Half::Room;
        }
        if wired_or_bluetooth { Half::Desk } else { Half::Room }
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
    fn desk_gear_and_room_things_never_mix() {
        for (caps, usb, half) in [
            (&[Pointer, Buttons, Battery][..], true, Half::Desk),
            (&[Zones, Light], true, Half::Desk),
            (&[Light], false, Half::Room),
            (&[Appliance, Sensor], false, Half::Room),
            (&[Network], false, Half::Room),
            (&[Battery], true, Half::Desk),
            (&[Sensor], false, Half::Room),
        ] {
            assert_eq!(Half::of(caps, usb), half, "{caps:?}");
        }
    }
}
