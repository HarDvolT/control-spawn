//! Builds and reads the RPC messages of Shelly plugs and lights, Gen2 and newer.
//!
//! It opens nothing: no network, no file, no clock. The app sends each body as `POST /rpc` and hands the answer back.
//! **Nothing here was tested on a real device.** It follows Shelly's public documentation:
//! <https://shelly-api-docs.shelly.cloud/gen2/>, called "the docs" in the comments. Devices with a password can't be
//! used yet. The README says why, and what the first live test must settle.
//!
//! ```
//! use controlspawn_shelly::read_device_info;
//!
//! // The app sends each body and gets these answers back. Made-up ones here.
//! let who = br#"{"id":1,"src":"shellyplug-000000000000","result":{"id":"shellyplug-000000000000","gen":2}}"#;
//! let device = read_device_info().read(200, who)?;
//!
//! let status = br#"{"id":1,"src":"shellyplug-000000000000","result":{"switch:0":{"output":false,"apower":0}}}"#;
//! let status = device.read_status().read(200, status)?;
//! let switch = &status.switches()[0];
//! assert_eq!(switch.reading().on(), Some(false));
//!
//! // Somebody pressed "on" just now.
//! let (message, answer) = device.turn_on(switch.id()).send();
//! assert_eq!(
//!     message.into_body(),
//!     br#"{"id":1,"method":"Switch.Set","params":{"id":0,"on":true},"src":"controlspawn"}"#
//! );
//! // No answer came: `answer` is dropped, and with it the whole command.
//! drop(answer);
//! # Ok::<(), controlspawn_shelly::ReplyError>(())
//! ```
//!
//! # A heater may hang on a plug
//!
//! So nothing may switch an output on by itself. Only "off" and reading are a [`Request`], which may be sent again.
//! Whatever could switch something on is a [`Once`]. These don't compile.
//!
//! A second copy of a command:
//! ```compile_fail,E0599
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let again = device.turn_on(id).clone();
//! # }
//! ```
//! Sending it twice:
//! ```compile_fail,E0382
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let on = device.turn_on(id);
//! let first = on.send();
//! let second = on.send();
//! # }
//! ```
//! A second copy of its bytes' wrapper:
//! ```compile_fail,E0599
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let (message, _answer) = device.turn_on(id).send();
//! let again = message.clone();
//! # }
//! ```
//! Getting the command back from a failed answer:
//! ```compile_fail,E0382
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let (_message, answer) = device.turn_on(id).send();
//! let first = answer.read(500, b"");
//! let second = answer.read(500, b"");
//! # }
//! ```
//! Turning it into something that may be repeated:
//! ```compile_fail,E0616
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId) {
//! let again: Request<Done> = device.turn_on(id).0;
//! # }
//! ```
//! A request or a command of your own:
//! ```compile_fail,E0451
//! # use controlspawn_shelly::*;
//! let _ = Request::<Done> { body: vec![], from: None, read: |_| Ok(Done) };
//! ```
//! ```compile_fail,E0624
//! # use controlspawn_shelly::*;
//! let _ = Request::<Done>::new("Shelly.Reboot", None, None, |_| Ok(Done));
//! ```
//! ```compile_fail,E0423
//! # use controlspawn_shelly::*;
//! # fn f(request: Request<Done>) {
//! let _ = Once(request);
//! # }
//! ```
//! An output the device never listed:
//! ```compile_fail,E0423
//! # use controlspawn_shelly::*;
//! let _ = SwitchId(0);
//! ```
//! Brightness for a plain switch:
//! ```compile_fail,E0308
//! # use controlspawn_shelly::*;
//! # fn f(device: &Device, id: SwitchId, level: Brightness) {
//! let _ = device.set_brightness(id, level);
//! # }
//! ```

mod command;
mod device;
mod request;
mod status;
mod text;

pub use command::{Answer, Brightness, Done, Message, Once};
pub use device::{Device, read_device_info};
pub use request::{CONTENT_TYPE, MAX_REPLY, PATH, ReplyError, Request};
pub use status::{Fault, Light, LightId, MAX_OUTPUTS, Output, Reading, Status, Switch, SwitchId};
