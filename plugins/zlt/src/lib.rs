//! Read-only client for the ZLT X17M 5G router, ported from `src/ControlSpawn.Router`.
//!
//! - [`protocol`]: builds the messages and understands the replies. No network, no clock.
//! - [`client`]: the login and session rules, over any [`client::Transport`].
//! - [`poll`]: how often to ask, and when to hold back.
//! - [`net`]: the real HTTPS connection. The only module that touches the network.
//! - [`plugin`]: all of it as a plugin of Control Spawn.

pub mod client;
pub mod error;
pub mod net;
pub mod plugin;
pub mod poll;
pub mod protocol;
