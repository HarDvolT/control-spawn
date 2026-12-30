//! The Logitech PRO X Superlight 2: its HID++ 2.0 messages as plain bytes, and the plugin that reads it with them.
//!
//! Nothing here opens a device. The app sends [`Request::bytes`] to the mouse and gives every
//! report that comes back to [`Request::read`]. Only the requests in this crate can be built, and
//! none of them touches firmware, pairing, macros, buttons or the mouse's saved profiles.

mod features;
mod message;
mod plugin;

pub use features::*;
pub use message::*;
pub use plugin::Logitech;

pub const VENDOR_ID: u16 = 0x046D;
/// The wireless receiver. The mouse itself is behind it, see [`Target::receiver`].
pub const RECEIVER_PRODUCT_ID: u16 = 0xC54D;
/// The mouse on its cable, see [`Target::cable`].
pub const CABLE_PRODUCT_ID: u16 = 0xC09B;
/// The mouse's own number behind a receiver.
pub const WIRELESS_ID: u16 = 0x40A9;
/// The vendor-defined HID page that carries HID++. The mouse and keyboard pages are never needed.
pub const USAGE_PAGE: u16 = 0xFF00;

/// How this USB device reaches a Superlight 2, or `None` if it isn't one we know. A receiver can
/// have another mouse paired, so check [`ModelIds::is_superlight_2`] before changing anything.
pub fn connection(vendor: u16, product: u16, usage_page: u16) -> Option<Connection> {
    match (vendor, product, usage_page) {
        (VENDOR_ID, RECEIVER_PRODUCT_ID, USAGE_PAGE) => Some(Connection::Wireless),
        (VENDOR_ID, CABLE_PRODUCT_ID, USAGE_PAGE) => Some(Connection::Cable),
        _ => None,
    }
}
