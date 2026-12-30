//! The core: runs the plugins, knows every device, and decides who controls it. It has no fans and can't ask for one.
//!
//! [`hub`] makes every decision and does no I/O. [`core`] connects it to the running plugins and to time, [`serve`]
//! talks to the window, [`plugins`] finds what is installed, and [`store`] keeps what the user typed in for it. [`usb`] opens devices for plugins, and [`guard`] says
//! which messages may pass.

pub mod core;
pub mod guard;
pub mod hub;
pub mod plugins;
pub mod serve;
pub mod store;
pub mod usb;
