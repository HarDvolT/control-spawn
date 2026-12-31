//! LIFX lights on the local network: their messages, and the plugin that sends them ([`Lifx`]).
//!
//! Everything but the plugin opens nothing: no network, no file, no clock. It builds each [`Request`], whose bytes go
//! over UDP, and [`Request::read`] takes the packets that come back. **Nothing here was tested on a real light.** It
//! follows LIFX's public documentation at <https://lan.developer.lifx.com>, called "the docs" in the comments.
//! "Unconfirmed" marks what the docs don't settle. The README lists those.
//!
//! ```
//! use lifx::{Serial, Source, read_model};
//!
//! let serial = Serial::new([0x02, 0, 0, 0, 0, 1]).unwrap();
//! let request = read_model(serial, Source::new(7).unwrap(), 1);
//! assert_eq!(request.bytes().len(), 36);
//! // The plugin sends the bytes to the light and passes what comes back to `request.read`.
//! ```
//!
//! # What can't be built
//!
//! Firmware, Wi-Fi, reset, label, group, location, effect and zone changing messages don't exist here. All fields are private and nothing
//! takes a message type or raw bytes, so another crate can't make one either. These don't compile:
//!
//! ```compile_fail,E0616
//! # use lifx::*;
//! # let serial = Serial::new([2, 0, 0, 0, 0, 1]).unwrap();
//! let mut request = read_model(serial, Source::new(7).unwrap(), 1);
//! request.bytes = vec![0; 36];
//! ```
//! ```compile_fail,E0594
//! # use lifx::*;
//! # let serial = Serial::new([2, 0, 0, 0, 0, 1]).unwrap();
//! let request = read_model(serial, Source::new(7).unwrap(), 1);
//! request.bytes()[32] = 38;
//! ```
//! A made-up light state, to send values that no light reported:
//! ```compile_fail,E0451
//! # use lifx::*;
//! # fn f(state: LightState) {
//! let _ = LightState { saturation: 1, ..state };
//! # }
//! ```
//! Values outside their range:
//! ```compile_fail,E0423
//! # use lifx::*;
//! let _ = Kelvin(9000);
//! ```
//! ```compile_fail,E0423
//! # use lifx::*;
//! let _ = Brightness(0);
//! ```

mod light;
mod message;
mod plugin;
mod request;
mod text;

pub use light::{Ability, Brightness, Change, ChangeError, Colour, Kelvin, LightState};
pub use message::{MAX_ANSWER, PORT, ReplyError, Serial, Source};
pub use plugin::Lifx;
pub use request::{Done, Model, Request, Service, Zoned, find_lights, read_chain, read_light, read_model, read_zones, set_power};
