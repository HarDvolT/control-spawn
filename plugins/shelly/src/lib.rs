//! Shelly plugs and lights, Gen2 and newer: their RPC messages, and the plugin that sends them.
//!
//! The messages open nothing: no network, no file, no clock. Whoever builds a [`Request`] sends its body as
//! `POST /rpc` and hands the answer back. [`plugin`] does that.
//! **Nothing here was tested on a real device.** It follows Shelly's public documentation:
//! <https://shelly-api-docs.shelly.cloud/gen2/>, called "the docs" in the comments. Devices with a password can't be
//! used yet. The README says why, and what the first live test must settle.
//!
//! ```
//! use shelly::read_device_info;
//!
//! // Each request is sent and these answers come back. Made-up ones here.
//! let who = br#"{"id":1,"src":"shellyplug-000000000000","result":{"id":"shellyplug-000000000000","gen":2}}"#;
//! let device = read_device_info().read(200, who)?;
//!
//! let status = br#"{"id":1,"src":"shellyplug-000000000000","result":{"switch:0":{"output":true,"apower":9}}}"#;
//! let status = device.read_status().read(200, status)?;
//! let off = device.turn_off(status.switches()[0].id());
//! assert_eq!(
//!     off.body(),
//!     br#"{"id":1,"method":"Switch.Set","params":{"id":0,"on":false},"src":"controlspawn"}"#
//! );
//! # Ok::<(), shelly::ReplyError>(())
//! ```
//!
//! # A heater may hang on a plug
//!
//! So there is no message that switches an output on. These don't compile.
//!
//! "On", or a brightness:
//! ```compile_fail,E0599
//! # use shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let _ = device.turn_on(id);
//! # }
//! ```
//! ```compile_fail,E0599
//! # use shelly::*;
//! # fn f(device: &Device, id: LightId) {
//! let _ = device.set_brightness(id, 50);
//! # }
//! ```
//! A request of your own:
//! ```compile_fail,E0451
//! # use shelly::*;
//! let _ = Request::<Done> { body: vec![], from: None, read: |_| Ok(Done) };
//! ```
//! ```compile_fail,E0624
//! # use shelly::*;
//! let _ = Request::<Done>::new("Shelly.Reboot", None, None, |_| Ok(Done));
//! ```
//! An output the device never listed:
//! ```compile_fail,E0423
//! # use shelly::*;
//! let _ = SwitchId(0);
//! ```

mod command;
mod device;
mod net;
pub mod plugin;
mod request;
mod status;
mod text;

pub use command::Done;
pub use device::{Device, read_device_info};
pub use request::{CONTENT_TYPE, MAX_REPLY, PATH, ReplyError, Request};
pub use status::{Fault, Light, LightId, MAX_OUTPUTS, Output, Reading, Status, Switch, SwitchId};
