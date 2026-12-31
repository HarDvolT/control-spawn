//! The new window, "Night scene".
//!
//! [`service`] listens to the C# service, [`state`] reads what it says, [`view`] turns that into words, [`lighting`]
//! knows which light shows what, and [`scene`] colours the picture of the PC. [`cooling`] words the temperatures and
//! fans, [`history`] the readings over time, and [`rules`] the user's rules. [`core`] talks to the new core, which runs
//! the plugins. [`health`] words what can go wrong. [`search`] is what Ctrl+K finds, and [`undo`] takes a change back.
//! [`alerts`] is the bell, and [`notices`] its Windows notices. [`settings`] is what the window keeps for the user, and
//! [`scale`] turns temperatures into the user's scale. Only `main.rs` knows the window itself.
//!
//! It asks today's service for nothing but the state. That service answers any other program than today's app only that
//! much, so this window can't change a fan, even by mistake. What it can change are the devices of the new core.

pub mod alerts;
pub mod cooling;
pub mod core;
pub mod demo;
pub mod devices;
pub mod health;
pub mod history;
pub mod lighting;
#[cfg(test)]
mod nothing;
pub mod notices;
pub mod plugins;
pub mod room;
pub mod rule_form;
pub mod rules;
pub mod scale;
pub mod scene;
pub mod scene_form;
pub mod scenes;
pub mod search;
pub mod service;
pub mod settings;
pub mod start;
pub mod state;
pub mod undo;
pub mod view;
