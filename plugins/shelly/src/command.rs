//! The only message that changes an output: off. None is built that could switch one on, or set a brightness.

use serde_json::{Value, json};

use crate::request::Read;
use crate::{Device, Output, ReplyError, Request};

/// The device took the command. That says nothing about what it does now, so read the status again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

impl Device {
    /// Switches an output off.
    ///
    /// The device's own settings can switch it on again later, see the README.
    pub fn turn_off(&self, output: impl Into<Output>) -> Request<Done> {
        let (method, id, read): (_, _, Read<Done>) = match output.into() {
            Output::Switch(id) => ("Switch.Set", id.number(), switched),
            Output::Light(id) => ("Light.Set", id.number(), lit),
        };
        // Nothing else may ever be added: `toggle_after` would switch it on again.
        Request::new(method, Some(json!({ "id": id, "on": false })), Some(self.id()), read)
    }
}

fn switched(result: &Value) -> Result<Done, ReplyError> {
    result.get("was_on").and_then(Value::as_bool).map(|_| Done).ok_or(ReplyError::NotShelly)
}

fn lit(result: &Value) -> Result<Done, ReplyError> {
    // The docs: null on success.
    if result.is_null() { Ok(Done) } else { Err(ReplyError::NotShelly) }
}
