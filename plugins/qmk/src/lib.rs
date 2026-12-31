//! Asks a QMK or VIA keyboard which protocol version it speaks, and nothing else.
//!
//! It opens nothing: the app writes the bytes and hands the answer back. **Nothing here was tested on a real keyboard.**
//! The README lists what the first live test must settle.
//!
//! ```
//! use controlspawn_qmk::{Keyboard, Refused};
//!
//! // A made-up keyboard.
//! let question = Keyboard::accept(0x1234, 0x0001, 0xFF60, 0x61)?.version_question();
//! // The app writes `question.as_bytes()` and reads this back. A made-up answer.
//! let mut answer = *question.as_bytes();
//! answer[3] = 12;
//! assert_eq!(question.read(&answer), Ok(12));
//!
//! // The same keyboard's ordinary typing side.
//! assert_eq!(Keyboard::accept(0x1234, 0x0001, 0x0001, 0x06), Err(Refused::NotRawHid));
//! # Ok::<(), Refused>(())
//! ```
//!
//! A [`Keyboard`] can't be made without passing the check:
//! ```compile_fail,E0451
//! let keyboard = controlspawn_qmk::Keyboard { vendor: 0x258A, product: 0x0049 };
//! ```

mod question;

pub use question::{MESSAGE_LENGTH, REPORT_LENGTH, ReplyError, VersionQuestion};

/// QMK's raw HID channel, unless a keyboard's maker changed it: <https://docs.qmk.fm/features/rawhid>. One that did is
/// refused.
pub const USAGE_PAGE: u16 = 0xFF60;
pub const USAGE: u16 = 0x61;

/// Vendor and product ids that never get a message, whatever else they say about themselves. A wrong message can break
/// these. Both are the Redragon K632, from docs/devices/redragon-k632nb.md: on its cable, and its wireless receiver.
/// Other keyboards share these numbers, and are refused with it.
pub const NEVER_TALK_TO: [(u16, u16); 2] = [(0x258A, 0x0049), (0x25A7, 0xFA70)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("this device is on the list of those never to talk to")]
    NeverTalkTo,
    #[error("this is not the raw HID channel of a QMK keyboard")]
    NotRawHid,
}

/// A device that passed the check. It may still be any keyboard, or no keyboard: the check only reads what the device
/// says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keyboard {
    vendor: u16,
    product: u16,
}

impl Keyboard {
    /// The never list comes first, so no later rule can let one of its devices through.
    pub fn accept(vendor: u16, product: u16, usage_page: u16, usage: u16) -> Result<Self, Refused> {
        if NEVER_TALK_TO.contains(&(vendor, product)) {
            return Err(Refused::NeverTalkTo);
        }
        if (usage_page, usage) != (USAGE_PAGE, USAGE) {
            return Err(Refused::NotRawHid);
        }
        Ok(Self { vendor, product })
    }

    pub fn vendor(self) -> u16 {
        self.vendor
    }

    pub fn product(self) -> u16 {
        self.product
    }
}
