//! Builds and reads the JSON messages of WLED light controllers.
//!
//! It opens nothing: no network, no file, no clock. The app sends each [`Request`] and hands the answer's body back.
//! **Nothing here was tested on a real controller.** It follows WLED's public documentation:
//! <https://github.com/wled/WLED-Docs/blob/main/docs/interfaces/json-api.md>, called "the docs" in the comments.
//! "Unconfirmed" marks what the docs don't settle. The README lists those for the first live test.
//!
//! ```
//! use controlspawn_wled::{Brightness, Change, Target, read_effects, read_light};
//!
//! // The app sends each request and gets these bodies back. Made-up answers here.
//! let light = br#"{"state":{"on":true,"bri":128,"seg":[{"id":0,"start":0,"stop":30,"fx":0}]},
//!                  "info":{"ver":"0.0.0","name":"Example","leds":{"count":30}}}"#;
//! let light = read_light().read(light)?.with_effects(read_effects().read(br#"["Solid","Blink"]"#)?);
//! assert_eq!(light.info().led_count(), Some(30));
//!
//! let change = Change::new().on(true).brightness(Brightness::from_percent(40).unwrap()).effect(1);
//! let request = light.set(Target::WholeLight, &change)?;
//! assert_eq!((request.method().as_str(), request.path()), ("POST", "/json/state"));
//! assert_eq!(request.body(), br#"{"bri":102,"on":true,"seg":[{"fx":1,"id":0}]}"#);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What can't be built
//!
//! Presets, playlists, settings, segment borders, restarts and live data have no message here. All fields are private
//! and nothing takes raw JSON, so another crate can't make one either. These don't compile:
//!
//! A request of your own:
//! ```compile_fail,E0451
//! # use controlspawn_wled::*;
//! let _ = Request::<Done> { method: Method::Post, path: "/json/cfg", body: vec![], read: |_| Ok(Done) };
//! ```
//! ```compile_fail,E0624
//! # use controlspawn_wled::*;
//! let _ = Request::<Done>::new(Method::Post, "/json/state", br#"{"psave":1}"#.to_vec(), |_| Ok(Done));
//! ```
//! Another body or path in a request that was built properly:
//! ```compile_fail,E0616
//! # use controlspawn_wled::*;
//! let mut request = read_light();
//! request.body = br#"{"rb":true}"#.to_vec();
//! ```
//! ```compile_fail,E0616
//! # use controlspawn_wled::*;
//! let mut request = read_light();
//! request.path = "/json/cfg";
//! ```
//! ```compile_fail,E0594
//! # use controlspawn_wled::*;
//! let request = read_light();
//! request.body()[0] = b'{';
//! ```
//! A change with a field that isn't one of the four:
//! ```compile_fail,E0599
//! # use controlspawn_wled::*;
//! let _ = Change::new().psave(1);
//! ```
//! ```compile_fail,E0560
//! # use controlspawn_wled::*;
//! let _ = Change { psave: Some(1), ..Change::new() };
//! ```
//! A made-up controller, to get past the check that a segment or effect exists:
//! ```compile_fail,E0451
//! # use controlspawn_wled::*;
//! # fn f(info: Info, state: State) {
//! let _ = Light { info, state, effects: None };
//! # }
//! ```
//! Brightness 0, which would be "off" in disguise:
//! ```compile_fail,E0423
//! # use controlspawn_wled::*;
//! let _ = Brightness(std::num::NonZeroU8::MIN);
//! ```

mod change;
mod light;
mod pace;
mod request;
mod text;
mod value;

pub use change::{Change, ChangeError, Target};
pub use light::{Effect, Effects, Info, Light, MAX_SEGMENTS, Segment, State};
pub use pace::{BUSY_PAUSE, Changes, MAX_REPEATS, PAUSE, Pace};
pub use request::{CONTENT_TYPE, Done, MAX_REPLY, Method, ReplyError, Request, read_effects, read_light, read_state};
pub use value::{Brightness, Colour};
