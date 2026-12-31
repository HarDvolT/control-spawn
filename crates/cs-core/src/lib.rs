//! The core: runs the plugins, knows every device, and decides who controls it. It drives no fan. [`guardian`] shows
//! the fans and asks the guardian for a mode, and no plugin reaches it.
//!
//! [`hub`] makes every decision and does no I/O. [`core`] connects it to the running plugins and to time, [`serve`]
//! talks to the window, [`plugins`] finds what is installed, and [`store`] keeps what the user typed in for it.
//! [`usb`] opens devices for plugins, and [`guard`] says which messages may pass. [`service`] does both for OpenRGB.
//! [`saving`] lists the lights that may save every change. [`lights`] draws what the lights of the PC show, and
//! [`connectors`] says when OpenRGB hears how many hang on one. [`scenes`] holds the scenes, and says which ones can be
//! used. [`rules`] holds the user's rules and what tells them about the PC, and [`core`] runs them. [`standing`] is who
<<<<<<< HEAD
//! is in control, as it is kept over a restart. [`history`] keeps the readings over time.
=======
//! is in control, as it is kept over a restart. [`words`] notes what happened with OpenRGB.
>>>>>>> claude/who-is-in-control

pub mod connectors;
pub mod core;
pub mod desk;
pub mod guard;
<<<<<<< HEAD
pub mod history;
=======
pub mod guardian;
>>>>>>> claude/who-is-in-control
pub mod hub;
mod keeper;
pub mod lights;
pub mod places;
pub mod plugins;
pub mod rules;
pub mod saving;
pub mod scenes;
pub mod serve;
pub mod service;
pub mod standing;
pub mod store;
mod ticker;
pub mod usb;
pub mod words;
