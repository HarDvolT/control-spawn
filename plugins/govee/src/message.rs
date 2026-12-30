//! Every message that can be sent. Nothing else in the library writes JSON.

use std::net::{Ipv4Addr, SocketAddrV4};

use serde_json::{Value, json};

use crate::{Brightness, Colour, Kelvin};

/// The multicast group a scan goes to.
pub const SCAN_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
/// The port a scan goes to.
pub const SCAN_PORT: u16 = 4001;
/// The port on the app's side where lights answer a scan.
pub const SCAN_ANSWER_PORT: u16 = 4002;
/// The light's port for everything else.
pub const COMMAND_PORT: u16 = 4003;

/// One UDP packet: where it goes and what is in it. Only this crate can make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    to: SocketAddrV4,
    body: Vec<u8>,
}

impl Message {
    fn new(to: Ipv4Addr, port: u16, cmd: &'static str, data: Value) -> Self {
        let body = json!({ "msg": { "cmd": cmd, "data": data } }).to_string().into_bytes();
        Self { to: SocketAddrV4::new(to, port), body }
    }

    pub fn to(&self) -> SocketAddrV4 {
        self.to
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// What should be different. The guide has one message for each, so each is sent on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Unconfirmed: whether [`Change::Brightness`] also turns a light on. Send this too, to be sure.
    On(bool),
    Brightness(Brightness),
    Colour(Colour),
    Temperature(Kelvin),
}

/// Why no message was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChangeError {
    #[error("this device can only be read: it is a ceiling fan, or its model isn't known")]
    ReadOnly,
}

/// Asks every light on the network to say who it is.
pub fn scan() -> Message {
    // The guide fixes this value. It is not an account.
    Message::new(SCAN_GROUP, SCAN_PORT, "scan", json!({ "account_topic": "reserve" }))
}

pub(crate) fn status_question(to: Ipv4Addr) -> Message {
    Message::new(to, COMMAND_PORT, "devStatus", json!({}))
}

pub(crate) fn command(to: Ipv4Addr, change: Change) -> Message {
    let (cmd, data) = match change {
        Change::On(on) => ("turn", json!({ "value": u8::from(on) })),
        Change::Brightness(brightness) => ("brightness", json!({ "value": brightness.get() })),
        Change::Colour(colour) => ("colorwc", colour_data(colour, 0)),
        // The light works out the colour itself. White is our own choice, in case a model looks at it after all.
        Change::Temperature(kelvin) => ("colorwc", colour_data(Colour::rgb(255, 255, 255), kelvin.get())),
    };
    Message::new(to, COMMAND_PORT, cmd, data)
}

fn colour_data(colour: Colour, kelvin: u16) -> Value {
    let [r, g, b] = colour.channels();
    json!({ "color": { "r": r, "g": g, "b": b }, "colorTemInKelvin": kelvin })
}
