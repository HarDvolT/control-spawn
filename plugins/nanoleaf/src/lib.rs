//! Builds and reads the messages of Nanoleaf light panels.
//!
//! It opens nothing: no network, no file, no clock. The app sends each [`Request`] to the panels, and hands the answer's
//! status and body back. **Nothing here was tried on a real device.** It follows Nanoleaf's own pages, above all
//! "the reference" in the comments, which was read in a browser:
//! <https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2789310530/Nanoleaf+Light+Panels+Open+API+Documentation>.
//! "Unconfirmed" marks what it leaves open. The README lists that for the first live test.
//!
//! ```
//! use controlspawn_nanoleaf::{Brightness, pair, read_effects, select_effect, set_brightness};
//!
//! // The user holds the button on the panels, then the app sends this. Made-up answers here.
//! let request = pair();
//! assert_eq!((request.method().as_str(), request.address().reveal()), ("POST", "/api/v1/new"));
//! let token = request.read(200, br#"{"auth_token":"MadeUpToken123"}"#)?;
//!
//! let request = set_brightness(&token, Brightness::new(40).unwrap(), None);
//! assert_eq!(request.address().reveal(), "/api/v1/MadeUpToken123/state");
//! assert_eq!(request.body(), br#"{"brightness":{"value":40}}"#);
//! request.read(204, b"")?;
//!
//! let effects = read_effects(&token).read(200, br#"["Example","Other"]"#)?;
//! let request = select_effect(&token, effects.find("Example").unwrap());
//! assert_eq!(request.body(), br#"{"select":"Example"}"#);
//! # Ok::<(), controlspawn_nanoleaf::ReplyError>(())
//! ```
//!
//! # What can't be done
//!
//! All fields are private and nothing takes text or JSON from outside, so another crate can't make a message of its own.
//! An address and a token can't be printed by accident. These don't compile:
//!
//! ```compile_fail,E0451
//! # use controlspawn_nanoleaf::*;
//! let _ = Request::<Done> { method: Method::Put, address: todo!(), body: vec![], read: |_| Ok(Done) };
//! ```
//! ```compile_fail,E0616
//! # use controlspawn_nanoleaf::*;
//! let mut request = pair();
//! request.body = b"{}".to_vec();
//! ```
//! An effect name of your own:
//! ```compile_fail,E0423
//! # use controlspawn_nanoleaf::*;
//! let _ = EffectName("Example".to_owned());
//! ```
//! ```compile_fail,E0277
//! # use controlspawn_nanoleaf::*;
//! let _ = format!("{}", pair().address());
//! ```
//! ```compile_fail,E0277
//! # use controlspawn_nanoleaf::*;
//! let _ = format!("{}", Token::new("MadeUpToken123").unwrap());
//! ```

mod effect;
mod request;
mod token;
mod values;

pub use effect::{EffectName, Effects, LONGEST_NAME, MAX_EFFECTS, Shown};
pub use request::{
    Address, CONTENT_TYPE, DEFAULT_PORT, Done, MAX_REPLY, Method, PAIRING_WINDOW, ReplyError, Request, pair,
    read_brightness, read_colour_mode, read_effect, read_effects, read_hue, read_on, read_saturation, read_temperature,
    select_effect, set_brightness, set_colour, set_on, set_temperature,
};
pub use token::{BadToken, LONGEST_TOKEN, Token};
pub use values::{
    Brightness, ColourMode, CtRange, HIGHEST_KELVIN, Hue, Kelvin, LOWEST_KELVIN, Saturation, Temperature,
};
