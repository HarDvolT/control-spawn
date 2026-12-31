//! The rules a user builds as a sentence: "When the PC is locked, switch to the Night scene, and go back when it ends."
//!
//! [`Rule::check`] says if a rule makes sense, [`Rule::sentence`] says it back, [`saved`] keeps rules as text, and
//! [`Engine`] decides which rules start and end. The engine hands the result to [`cs_model::control::Control`], which
//! decides who wins. Today's lock, game and night rules live in [`cs_model::rules`]. They are only a fact here.
//!
//! **Rules never set fans and never start anything that heats.**
//! - No type in this crate has a place for a fan or for starting an appliance, and a saved rule that tries is refused.
//! - A rule touches only the devices in [`Facts::allowed`]. A smart plug with a heater on it must not be in that list.
//!   A device that leaves the list is let go at the next tick, and a request waits at most 5 minutes for its device.
//! - A scene can hold a fan mode of its own. When one of these rules picks the scene, the core must leave that out:
//!   [`TRIGGER`] says so in the words the core and the guardian use.
//!
//! Nothing here does I/O or reads a clock.

pub mod engine;
pub mod rule;
pub mod saved;
mod watch;
mod words;

pub use engine::{Engine, Facts, Happened, Kept, KeptRun, Scene, Why};
pub use rule::{BadRule, DeviceEvent, Do, MAX_RULES, Rule, RuleId, SetDevice, TimeText, When, WhenOver};
pub use saved::{Loaded, MAX_TEXT, NotLoaded, NotSaved, Refused, VERSION, load, save};
pub use watch::LocalClock;
pub use words::Name;

/// What to tell the guardian about a scene from any rule in this crate, also one at a daily time. Its `may_change_fans` is false.
pub const TRIGGER: cs_model::rules::Trigger = cs_model::rules::Trigger::Event;
