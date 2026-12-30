use std::borrow::Cow;

use serde_json::Value;

use crate::{Effects, Light, State};

/// The longest answer we look at. The app should stop receiving here too. Our own limit: the docs name none, and the
/// largest honest answer (64 segments) should stay well below it.
pub const MAX_REPLY: usize = 64 * 1024;

/// The `Content-Type` header for a [`Method::Post`], as in the docs' example.
pub const CONTENT_TYPE: &str = "application/json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Why an answer gave no value. Holds nothing of the answer itself, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplyError {
    #[error("the answer is longer than {MAX_REPLY} bytes")]
    TooLong,
    #[error("the answer isn't JSON we can read")]
    NotJson,
    #[error("the answer doesn't look like WLED")]
    NotWled,
    /// Error 3. The docs say: try again after a moment.
    #[error("the controller is busy")]
    Busy,
    /// Error 9. Part of the change may be missing, so read the light again.
    #[error("the controller couldn't take a message this long")]
    MessageTooLong,
    #[error("the controller reported error {0}")]
    Other(i64),
    #[error("the controller didn't accept the change")]
    NotAccepted,
}

/// The controller took a change. That says nothing about what it shows now, so read it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

type Read<A> = fn(&Value) -> Result<A, ReplyError>;

/// One HTTP message to the controller, and how to read its answer. Only this crate can make one.
#[derive(Debug, Clone)]
pub struct Request<A> {
    method: Method,
    path: &'static str,
    body: Vec<u8>,
    read: Read<A>,
}

impl<A> Request<A> {
    fn new(method: Method, path: &'static str, body: Vec<u8>, read: Read<A>) -> Self {
        Self { method, path, body, read }
    }

    pub fn method(&self) -> Method {
        self.method
    }

    pub fn path(&self) -> &'static str {
        self.path
    }

    /// Empty for a [`Method::Get`].
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Reads the body of the answer. The app checks the HTTP status first.
    pub fn read(&self, reply: &[u8]) -> Result<A, ReplyError> {
        if reply.len() > MAX_REPLY {
            return Err(ReplyError::TooLong);
        }
        // One broken letter in a name shouldn't hide the whole light, so it becomes a � instead of an error.
        let text: Cow<'_, str> = String::from_utf8_lossy(reply);
        // serde_json refuses to go deeper than 128 levels, so nesting can't exhaust the stack.
        let reply: Value = serde_json::from_str(&text).map_err(|_| ReplyError::NotJson)?;
        (self.read)(&reply).map_err(|e| if e == ReplyError::NotWled { device_error(&reply).unwrap_or(e) } else { e })
    }
}

/// Everything about the light except its effect names: state and info in one request.
pub fn read_light() -> Request<Light> {
    Request::new(Method::Get, "/json/si", vec![], Light::from_json)
}

/// Only what the light shows now, for [`Light::update`].
pub fn read_state() -> Request<State> {
    Request::new(Method::Get, "/json/state", vec![], State::from_json)
}

/// The effect names, for [`Light::with_effects`]. They only change with the firmware, so once per connection is enough.
pub fn read_effects() -> Request<Effects> {
    Request::new(Method::Get, "/json/eff", vec![], Effects::from_json)
}

/// The only message that changes anything. The docs say to stick to this path for it.
pub(crate) fn post_state(body: &Value) -> Request<Done> {
    Request::new(Method::Post, "/json/state", body.to_string().into_bytes(), done)
}

fn done(reply: &Value) -> Result<Done, ReplyError> {
    match reply.get("success") {
        Some(Value::Bool(true)) => Ok(Done),
        Some(Value::Bool(false)) => Err(ReplyError::NotAccepted),
        _ => Err(ReplyError::NotWled),
    }
}

/// Unconfirmed: the docs describe `{"error":3}` and `{"error":9}` for WebSocket. We expect the same over HTTP.
fn device_error(reply: &Value) -> Option<ReplyError> {
    Some(match reply.get("error")?.as_i64()? {
        3 => ReplyError::Busy,
        9 => ReplyError::MessageTooLong,
        other => ReplyError::Other(other),
    })
}
