//! Builds and reads the messages of LIFX's LAN protocol.
//!
//! It opens nothing: no network, no file, no clock. The app sends each [`Request`]'s bytes over UDP and hands the
//! packets that come back to [`Request::read`]. **Nothing here was tested on a real light.** It follows LIFX's public
//! documentation at <https://lan.developer.lifx.com>, called "the docs" in the comments. "Unconfirmed" marks what the
//! docs don't settle. The README lists those.
//!
//! ```
//! use controlspawn_lifx::{Serial, Source, read_model};
//!
//! let serial = Serial::new([0x02, 0, 0, 0, 0, 1]).unwrap();
//! let request = read_model(serial, Source::new(7).unwrap(), 1);
//! assert_eq!(request.bytes().len(), 36);
//! // The app sends the bytes to the light and passes what comes back to `request.read`.
//! ```
//!
//! # What can't be built
//!
//! Firmware, Wi-Fi, reset, label, group and location messages don't exist here. All fields are private and nothing
//! takes a message type or raw bytes, so another crate can't make one either. These don't compile:
//!
//! ```compile_fail,E0616
//! # use controlspawn_lifx::*;
//! # let serial = Serial::new([2, 0, 0, 0, 0, 1]).unwrap();
//! let mut request = read_model(serial, Source::new(7).unwrap(), 1);
//! request.bytes = vec![0; 36];
//! ```
//! ```compile_fail,E0594
//! # use controlspawn_lifx::*;
//! # let serial = Serial::new([2, 0, 0, 0, 0, 1]).unwrap();
//! let request = read_model(serial, Source::new(7).unwrap(), 1);
//! request.bytes()[32] = 38;
//! ```
//! A made-up light state, to send values that no light reported:
//! ```compile_fail,E0451
//! # use controlspawn_lifx::*;
//! # fn f(state: LightState) {
//! let _ = LightState { saturation: 1, ..state };
//! # }
//! ```
//! Values outside their range:
//! ```compile_fail,E0423
//! # use controlspawn_lifx::*;
//! let _ = Kelvin(9000);
//! ```
//! ```compile_fail,E0423
//! # use controlspawn_lifx::*;
//! let _ = Brightness(0);
//! ```

mod light;
mod message;
mod request;
mod text;

pub use light::{Ability, Brightness, Change, ChangeError, Colour, Kelvin, LightState};
pub use message::{MAX_ANSWER, PORT, ReplyError, Serial, Source};
pub use request::{Done, Model, Request, Service, find_lights, read_light, read_model, set_power};
