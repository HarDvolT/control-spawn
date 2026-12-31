//! The words every other crate shares: devices, what they can do, who controls them, and which rule wins.
//!
//! Nothing here does I/O or reads a clock. Callers pass the time in, so every rule can be tested.
//! There is deliberately no fan type: fans belong to the guardian, and nothing in this crate can ask for one.

pub mod capability;
pub mod control;
pub mod device;
pub mod gear;
pub mod light;
pub mod rules;
pub mod text;
pub mod zones;

pub use capability::{CapabilityKind, Half, LightPart, PartKind, Place};
pub use device::{DeviceId, PluginId};
pub use gear::{Appliance, Battery, Network, Phase, Pointer, Switch};
pub use light::{Brightness, Kelvin, LightSet, LightState, Rgb};
pub use text::turns_text;
pub use zones::{MOST_LIGHTS, MOST_ZONES, Zone, Zones};
