//! Messages for the ASUS Aura light controller, USB ID 0B05:19AF, as plain bytes.
//!
//! **Not tested on a real device.** Nothing here opens one: the app moves the bytes. The facts come from
//! `docs/devices/asus-aura-19af.md`, called "the page" below. "Unconfirmed" means that nobody has shown it on our board.
//!
//! Every [`Message`] comes out of [`Sender::next`], one at a time and never too fast. There is no other way to get one:
//!
//! ```
//! use controlspawn_asus_aura::{Next, Question, Sender};
//! use std::time::Duration;
//!
//! let mut sender = Sender::new(Duration::ZERO);
//! sender.ask(Question::FirmwareName).expect("nothing else was asked");
//! assert_eq!(sender.next(Duration::ZERO), Next::Wait(Duration::from_millis(4)));
//! let Next::Send(message) = sender.next(Duration::from_millis(4)) else { panic!("it is due") };
//! assert_eq!(message.as_bytes()[..3], [0xEC, 0x82, 0x00]);
//! // The app writes the 65 bytes to the device here, and then says how that went.
//! sender.sent();
//! ```

mod answer;
mod board;
mod message;
mod sender;

pub use answer::{Answer, AnswerError, FirmwareName, HeaderMaximum, HeaderMode, Layout, ListedChannel, ListedKind};
pub use board::{Board, ChannelMap, ConnectedLights, SetupError};
pub use message::{ChannelNumber, Header, MESSAGE_LENGTH, Message, Question, Rgb, Zone};
pub use sender::{AlreadyAsking, MESSAGE_GAP, Next, Sender, ShowError};

pub const VENDOR_ID: u16 = 0x0B05;
pub const PRODUCT_ID: u16 = 0x19AF;
/// The maker's own HID page. The same chip can also show page 0x0059, Windows' lighting standard. OpenRGB waited forever
/// for an answer there, so that one must never be opened.
pub const USAGE_PAGE: u16 = 0xFF72;

/// Whether this HID device is the part of the light chip that these messages are for. It does not say that the *board* is a
/// known one: many ASUS boards share this ID and still need different channels, see [`ChannelMap`].
pub fn is_light_controller(vendor: u16, product: u16, usage_page: u16) -> bool {
    (vendor, product, usage_page) == (VENDOR_ID, PRODUCT_ID, USAGE_PAGE)
}
