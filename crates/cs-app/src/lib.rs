//! The new window, "Night scene".
//!
//! [`service`] listens to the C# service, [`state`] reads what it says, [`view`] turns that into words, and [`scene`]
//! colours the picture of the PC. Only `main.rs` knows the window itself.
//!
//! It asks for nothing but the state. Today's service answers any other program than today's app only that much, so
//! this window can't change a fan or a light, even by mistake.

pub mod demo;
pub mod scene;
pub mod service;
pub mod state;
pub mod view;
