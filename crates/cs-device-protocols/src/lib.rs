//! What lamps and other gadgets say, as bytes.
//!
//! Nothing here opens a socket or reads a clock. A plugin passes in what it received and what time it is, and gets back
//! what to do next. So a late answer, a silent lamp or a busy minute can be tested in a millisecond.

pub mod pace;
pub mod yeelight;

/// Time since the plugin started, from a clock that never jumps back.
pub type Moment = std::time::Duration;
