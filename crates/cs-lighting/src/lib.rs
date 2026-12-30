//! The light effects, as maths only: the time, the settings and where the lights are go in, one colour per light comes out.
//!
//! Nothing here talks to a device, opens a file or reads a clock, and nothing is random: the same input always gives the
//! same colours. Effects that look random take a seed ([`Tuning::seed`]).
//!
//! One frame is built in this order, each step on top of the one before:
//! 1. [`render_at`]: the effect, with its time from a [`PhaseClock`].
//! 2. [`layer`]: lights the user painted.
//! 3. [`SensorLights`]: parts that show a temperature or a load.
//! 4. [`Flashes`]: short alerts.
//!
//! The effects were moved from `src/ControlSpawn.Lighting` in C#. `tests/csharp.rs` compares frames with it.

mod clock;
mod effect;
mod flash;
mod layers;
mod math;
mod palette;
mod render;
mod sensor;

use thiserror::Error;

pub use clock::PhaseClock;
pub use effect::{Effect, UnknownEffect};
pub use flash::{FlashKind, FlashSettings, Flashes};
pub use layers::{Paint, layer};
pub use math::BLACK;
pub use palette::{BuiltIn, Palette, Stop};
pub use render::{Inputs, Look, Part, Point, Smoother, Tuning, pace, render, render_at};
pub use sensor::{SensorLights, SensorLook, SensorReading, SensorStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadSetting {
    #[error("the time isn't a number")]
    Time,
    #[error("speed goes from 0 to 2")]
    Speed,
    #[error("brightness goes from 0 to 1")]
    Brightness,
    #[error("the direction goes from 0 to 360 degrees")]
    Angle,
    #[error("the size goes from 0.1 to 8")]
    Scale,
    #[error("the intensity goes from 0 to 1")]
    Intensity,
    #[error("there can be 1 to 8 comets")]
    Comets,
    #[error("a comet's tail goes from 0.02 to 1")]
    Tail,
    #[error("a palette has 2 to 6 colours, in order, at different places from 0 to 1")]
    Palette,
    #[error("a sensor's palette has to start at 0 and end at 1")]
    SensorPalette,
    #[error("the sensor's range has to go from a lower to a higher number")]
    Range,
    #[error("smoothing goes from 0 to 5 seconds")]
    Smoothing,
    #[error("the gap before a threshold switches back can't be negative")]
    Hysteresis,
    #[error("the alert level isn't a number")]
    Alert,
}
