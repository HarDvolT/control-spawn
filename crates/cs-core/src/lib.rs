//! The core: runs the plugins, knows every device, and decides who controls it. It has no fans and can't ask for one.
//!
//! [`hub`] makes every decision and does no I/O. [`core`] connects it to the running plugins and to time, [`serve`]
//! talks to the window, and [`plugins`] finds what is installed.

pub mod core;
pub mod hub;
pub mod plugins;
pub mod serve;
