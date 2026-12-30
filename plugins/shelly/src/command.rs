//! What changes an output. Switching off may be repeated. Everything else is a [`Once`].

use serde_json::{Value, json};

use crate::{Device, LightId, Output, ReplyError, Request};

/// The device took a command. That says nothing about what it does now, so read the status again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

/// Brightness in percent, 1 to 100. There is no 0: off is [`Device::turn_off`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Brightness(u8);

impl Brightness {
    pub fn new(percent: u8) -> Option<Self> {
        (1..=100).contains(&percent).then_some(Self(percent))
    }

    pub fn percent(self) -> u8 {
        self.0
    }
}

/// A command that may switch something on, so it goes out at most once. Make it only when somebody asks for it right
/// now: never from a saved state, a status reading, a reconnect or a failure.
///
/// It can't be cloned, and [`Once::send`] uses it up. If sending fails or no answer comes, drop the [`Answer`]. There
/// is nothing left to send again.
#[derive(Debug)]
#[must_use = "nothing happens until it is sent"]
pub struct Once(Request<Done>);

impl Once {
    /// Gives up the command for its bytes. Don't keep them to send later.
    pub fn send(self) -> (Message, Answer) {
        let message = Message(self.0.body().to_vec());
        (message, Answer(self.0))
    }
}

/// The body of a [`Once`], to `POST` to [`PATH`](crate::PATH). It can't be cloned either.
///
/// The app must see to it that its HTTP client doesn't send it a second time by itself: no automatic retry, no
/// following of redirects.
#[derive(Debug)]
pub struct Message(Vec<u8>);

impl Message {
    pub fn into_body(self) -> Vec<u8> {
        self.0
    }
}

/// Reads the one answer to a [`Once`]. It holds no way back to the command.
#[derive(Debug)]
pub struct Answer(Request<Done>);

impl Answer {
    pub fn read(self, status: u16, reply: &[u8]) -> Result<Done, ReplyError> {
        self.0.read(status, reply)
    }
}

impl Device {
    /// Switches an output off. Safe to send again.
    ///
    /// The device's own settings can switch it on again later, see the README.
    pub fn turn_off(&self, output: impl Into<Output>) -> Request<Done> {
        self.set(output.into(), json!({ "on": false }))
    }

    /// Switches an output on, once. Only for a direct request, see [`Once`].
    pub fn turn_on(&self, output: impl Into<Output>) -> Once {
        Once(self.set(output.into(), json!({ "on": true })))
    }

    /// Sets a light's brightness. It is a [`Once`] because the docs don't say that this leaves a dark light dark.
    pub fn set_brightness(&self, light: LightId, brightness: Brightness) -> Once {
        Once(self.set(Output::Light(light), json!({ "brightness": brightness.percent() })))
    }

    /// Switches a light on at this brightness, once.
    pub fn turn_on_at(&self, light: LightId, brightness: Brightness) -> Once {
        Once(self.set(Output::Light(light), json!({ "on": true, "brightness": brightness.percent() })))
    }

    // The only place that builds a command. `toggle_after` must never appear: after "off" it would switch on again.
    fn set(&self, output: Output, mut params: Value) -> Request<Done> {
        let (method, id, read): (_, _, fn(&Value) -> Result<Done, ReplyError>) = match output {
            Output::Switch(id) => ("Switch.Set", id.number(), switched),
            Output::Light(id) => ("Light.Set", id.number(), lit),
        };
        params["id"] = id.into();
        Request::new(method, Some(params), Some(self.id()), read)
    }
}

fn switched(result: &Value) -> Result<Done, ReplyError> {
    result.get("was_on").and_then(Value::as_bool).map(|_| Done).ok_or(ReplyError::NotShelly)
}

fn lit(result: &Value) -> Result<Done, ReplyError> {
    // The docs: null on success.
    if result.is_null() { Ok(Done) } else { Err(ReplyError::NotShelly) }
}
