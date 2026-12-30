//! Builds and reads the messages of Govee lights on the local network (LAN API).
//!
//! It opens nothing: no network, no file, no clock. The app sends each [`Message`] over UDP and hands every packet that
//! comes back to this library, together with the address it really came from.
//! **Nothing here was tried on a real device.** It follows Govee's guide, called "the guide" in the comments:
//! <https://app-h5.govee.com/user-manual/wlan-guide>. The page is drawn by a script, so its facts were read in a
//! browser on 30 December 2026. "Unconfirmed" marks what the guide doesn't settle. The README lists those for the first
//! live test.
//!
//! ```
//! use controlspawn_govee::{Brightness, Change, read_scan, scan};
//!
//! assert_eq!(scan().to().to_string(), "239.255.255.250:4001");
//!
//! // A made-up answer, and the address the packet came from.
//! let answer = br#"{"msg":{"cmd":"scan","data":{"ip":"192.168.1.23","device":"AA:BB:CC:DD:EE:FF:00:11",
//!                   "sku":"H6072"}}}"#;
//! let light = read_scan(answer, "192.168.1.23".parse()?)?;
//!
//! let message = light.set(Change::Brightness(Brightness::new(40).unwrap()))?;
//! assert_eq!(message.to().to_string(), "192.168.1.23:4003");
//! assert_eq!(message.body(), br#"{"msg":{"cmd":"brightness","data":{"value":40}}}"#);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What can't be built
//!
//! There is no message for firmware, resets, Wi-Fi, schedules or scripts. All fields are private and nothing takes text
//! or raw JSON, so another crate can't make one either. These don't compile:
//!
//! A message of your own:
//! ```compile_fail,E0451
//! # use controlspawn_govee::*;
//! let _ = Message { to: "192.168.1.23:4003".parse().unwrap(), body: vec![] };
//! ```
//! Another body or address in a message that was built properly:
//! ```compile_fail,E0616
//! # use controlspawn_govee::*;
//! let mut message = scan();
//! message.body = vec![];
//! ```
//! ```compile_fail,E0616
//! # use controlspawn_govee::*;
//! let mut message = scan();
//! message.to = "192.168.1.23:4003".parse().unwrap();
//! ```
//! ```compile_fail,E0594
//! # use controlspawn_govee::*;
//! let message = scan();
//! message.body()[0] = b'{';
//! ```
//! A made-up light, to get past the checks on its address and model:
//! ```compile_fail,E0451
//! # use controlspawn_govee::*;
//! let _ = Found { address: std::net::Ipv4Addr::LOCALHOST, id: None, model: None };
//! ```
//! A value outside the guide's ranges:
//! ```compile_fail,E0423
//! # use controlspawn_govee::*;
//! let _ = Brightness(200);
//! ```
//! ```compile_fail,E0423
//! # use controlspawn_govee::*;
//! let _ = Kelvin(100);
//! ```

mod message;
mod reply;
mod value;

pub use message::{COMMAND_PORT, Change, ChangeError, Message, SCAN_ANSWER_PORT, SCAN_GROUP, SCAN_PORT, scan};
pub use reply::{DeviceId, Found, MAX_REPLY, ReplyError, Status, read_scan};
pub use value::{Brightness, Colour, Kelvin, Tone};
