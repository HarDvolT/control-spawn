//! OpenRGB's network messages, as plain bytes.
//!
//! Nothing here opens a connection. The app connects to OpenRGB and carries the bytes, and `plugin.rs` does the rest:
//!
//! 1. [`Client::connect`] gives the first bytes to send.
//! 2. Every byte that comes back goes into [`Client::receive`]. It says what to send next and what happened.
//!    If nothing comes back in time, [`Client::no_answer`] says what now.
//! 3. After [`Event::Devices`], the list is in [`Client::devices`], and colours can be sent.
//!
//! Only the messages in `message.rs` can be built. None of them saves to a device, and a mode that saves by itself is
//! refused ([`Error::SavesToDevice`]).

mod client;
mod controller;
mod error;
mod message;
mod plugin;
/// The core's list of devices that may save without saying so. The same file, so both have one list. The core decides;
/// here it is for better words.
#[path = "../../../crates/cs-core/src/saving.rs"]
#[allow(dead_code)] // the plugin doesn't read where each entry comes from
mod saving;

pub use client::{Client, Event, Received};
pub use controller::{Controller, Led, Matrix, Mode, ModeSettings, Rgb, Zone, kind_name};
pub use error::Error;
pub use plugin::OpenRgb;

/// The newest protocol version we ask for. OpenRGB 1.0 and 1.1 speak 6 and step down to what a client asks for.
pub const MAX_VERSION: u32 = 3;
/// The largest message we accept. A device with 65,535 lights needs less than half of this.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;
/// The largest device list we accept, all messages together. Read into memory it stays well under a plugin's 256 MB.
pub const MAX_LIST: usize = 16 * 1024 * 1024;
/// The most devices we accept.
pub const MAX_DEVICES: u32 = 256;
