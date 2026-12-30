//! Builds and reads the messages for Philips Hue lamps, through a Hue Bridge on the home network.
//!
//! **Not tested on a real bridge or lamp, and not checked against the documentation yet.** See the README.
//!
//! It opens no connection and no file, and has no clock. The app sends what it is handed, gives back what arrives, and
//! says what time it is.
//!
//! - [`Pairing`]: ask for a key while the user presses the button on the bridge.
//! - [`Bridge`]: one paired bridge. Lists the lamps, sends changes, keeps the pace.
//! - [`Lamp`]: what one lamp can do and shows. [`Lamp::change`] makes a checked [`Change`].
//!
//! # What can't be done from outside
//!
//! No message of your own, not to any address and not with any JSON:
//! ```compile_fail,E0451
//! use controlspawn_hue::{Method, Request, Ticket};
//! fn send(ticket: Ticket) -> Request {
//!     Request { ticket, method: Method::Put, path: "/anything".into(), key: None, body: vec![] }
//! }
//! ```
//! ```compile_fail,E0624
//! use controlspawn_hue::{AppKey, Request, Ticket};
//! fn send(ticket: Ticket, key: &AppKey) -> Request {
//!     Request::put(ticket, "/anything".into(), b"{}".to_vec(), key)
//! }
//! ```
//! No change of a message that was made here:
//! ```compile_fail,E0616
//! fn turn(mut request: controlspawn_hue::Request) {
//!     request.path = "/anything".into();
//! }
//! ```
//! No change that skips the check of what the lamp can do, or that skips the queue:
//! ```compile_fail,E0451
//! use controlspawn_hue::{Change, LampId};
//! fn make(lamp: LampId) -> Change {
//!     Change { lamp, on: Some(true), brightness: None, tone: None }
//! }
//! ```
//! ```compile_fail,E0624
//! fn skip(change: controlspawn_hue::Change) -> Vec<u8> {
//!     change.body()
//! }
//! ```
//! No other pace:
//! ```compile_fail,E0616
//! fn hurry(bridge: &mut controlspawn_hue::Bridge) {
//!     bridge.due = std::time::Duration::ZERO;
//! }
//! ```
//! No id that isn't one:
//! ```compile_fail,E0423
//! let id = controlspawn_hue::LampId("../../config");
//! ```
//! The key can't be printed, copied, compared or read by accident:
//! ```compile_fail,E0277
//! fn show(key: controlspawn_hue::AppKey) -> String {
//!     format!("{key}")
//! }
//! ```
//! ```compile_fail,E0599
//! fn copy(key: controlspawn_hue::AppKey) -> controlspawn_hue::AppKey {
//!     key.clone()
//! }
//! ```
//! ```compile_fail,E0369
//! fn compare(one: controlspawn_hue::AppKey, two: controlspawn_hue::AppKey) -> bool {
//!     one == two
//! }
//! ```
//! ```compile_fail,E0277
//! fn save(key: &controlspawn_hue::AppKey) -> String {
//!     serde_json::to_string(key).unwrap()
//! }
//! ```
//! ```compile_fail,E0616
//! fn take(key: controlspawn_hue::AppKey) {
//!     let _ = key.0;
//! }
//! ```
//! The same types used the right way do compile, so the examples above fail for the reason they name:
//! ```
//! use controlspawn_hue::{AppKey, Bridge, Lamp, Light, Next, Rgb};
//! fn orange(bridge: &mut Bridge, lamp: &Lamp) -> Result<(), Box<dyn std::error::Error>> {
//!     let color = Rgb::from_hex("#FF8000");
//!     bridge.set(lamp.change(Light { on: Some(true), brightness: Some(40), color, ..Light::default() })?)?;
//!     Ok(())
//! }
//! let mut bridge = Bridge::new(AppKey::from_secret_store("MADE-UP-KEY-FOR-THE-EXAMPLE")?);
//! bridge.ask_lamps();
//! assert!(matches!(bridge.next(std::time::Duration::ZERO), Next::Wait(_)));
//! # Ok::<(), controlspawn_hue::BadKey>(())
//! ```

mod bridge;
mod change;
mod clock;
mod color;
mod error;
mod facts;
mod json;
mod key;
mod lamp;
mod pair;
mod request;

pub use bridge::{Answer, Bridge, Next, TooMany};
pub use change::{CantChange, Change};
pub use color::Rgb;
pub use error::Error;
pub use key::{AppKey, BadKey};
pub use lamp::{Connections, Devices, Lamp, LampId, LampList, Light};
pub use pair::{PairStep, Paired, Pairing};
pub use request::{Header, Method, Request, Ticket};
