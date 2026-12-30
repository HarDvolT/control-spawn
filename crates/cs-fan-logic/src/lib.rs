//! The fan rules as pure logic: curves, response, limits and failsafe. See `docs/rust/fans.md`.
//!
//! [`LogicState::arm`] starts once the needed temperatures have been read, [`tick()`] turns one round of readings into a
//! speed for each header, and [`StallWatch`] says when a fan or the pump stopped turning.
//!
//! - **Unknown means full speed.** A missing, stale or senseless temperature never gives a slower fan.
//! - **The pump has no speed here.** [`CurveHeader`] has no value for it, so the writer alone sets it, to 100%.
//! - **A header nobody set up gets no speed.** The BIOS keeps it.
//!
//! Nothing here does I/O or reads a clock. Times are a [`std::time::Duration`] since any fixed start. Take them from a
//! clock that runs on through sleep, or a reading from before a sleep looks new after it.

#![forbid(unsafe_code)]

pub mod curve;
pub mod duty;
pub mod fan;
pub mod measure;
pub mod reading;
pub mod stall;
pub mod tick;

#[cfg(test)]
mod props;

pub use curve::{BadCurve, Choice, Curve, Edited, Point, Profile};
pub use duty::{BadDuty, CurveHeader, Duty};
pub use fan::{BadHysteresis, FanSettings, Hysteresis, Ramp, Response};
pub use measure::{FanMap, RpmPoint};
pub use reading::{Reading, SensorId, SensorKind, Source, TempReading};
pub use stall::{ChipSpeeds, FanId, StallWatch, Tachometer};
pub use tick::{
    Aborted, BadFloor, Failsafe, FanFrame, FullSpeed, Hot, LogicState, NotArmed, SafetyStatus, Shown, TestRefused, TestStatus,
    TickInput, tick,
};
