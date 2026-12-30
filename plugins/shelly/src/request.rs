use serde_json::{Value, json};

/// The longest answer we look at. The app should stop receiving here too. Our own limit: the docs name none.
pub const MAX_REPLY: usize = 64 * 1024;

/// Every request is an HTTP `POST` to this path, with the whole RPC frame as its body. The answer is then a whole frame
/// too, which says who sent it.
pub const PATH: &str = "/rpc";

/// The `Content-Type` header of every request.
pub const CONTENT_TYPE: &str = "application/json";

/// One request per HTTP exchange, so one number is enough.
const FRAME_ID: u64 = 1;
/// The docs require `src`: a name for who is asking.
const SOURCE: &str = "controlspawn";

/// Why an answer gave no value. Holds nothing of the answer's text, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplyError {
    #[error("the answer is longer than {MAX_REPLY} bytes")]
    TooLong,
    #[error("the answer isn't JSON we can read")]
    NotJson,
    #[error("the answer doesn't look like a Shelly")]
    NotShelly,
    #[error("another device answered at this address")]
    WrongDevice,
    #[error("this Shelly is too old, Gen2 or newer is needed")]
    TooOld,
    /// This library can't log in. See the README.
    #[error("the device asks for a password")]
    PasswordNeeded,
    #[error("the device is refusing requests for a while")]
    TooManyRequests,
    #[error("the device didn't accept a value")]
    InvalidArgument,
    #[error("the device took too long")]
    DeadlineExceeded,
    #[error("the device has no such output")]
    NotFound,
    #[error("the device is out of a resource")]
    ResourceExhausted,
    /// The docs' examples: switching on while overpowered or too hot, or during a restart.
    #[error("the device won't do this in its present state")]
    FailedPrecondition,
    #[error("something the device needs isn't available")]
    Unavailable,
    #[error("the device reported error {0}")]
    Device(i64),
    #[error("the device answered with HTTP status {0}")]
    Status(u16),
}

pub(crate) type Read<A> = fn(&Value) -> Result<A, ReplyError>;

/// A message that may be sent again: it only reads, or it switches something off. Only this crate can make one.
#[derive(Debug, Clone)]
pub struct Request<A> {
    body: Vec<u8>,
    /// The device that must answer. `None` only for the question that asks who is there.
    from: Option<String>,
    read: Read<A>,
}

impl<A> Request<A> {
    pub(crate) fn new(method: &'static str, params: Option<Value>, from: Option<&str>, read: Read<A>) -> Self {
        let mut frame = json!({ "id": FRAME_ID, "src": SOURCE, "method": method });
        if let Some(params) = params {
            frame["params"] = params;
        }
        Self { body: frame.to_string().into_bytes(), from: from.map(str::to_owned), read }
    }

    /// The body to `POST` to [`PATH`].
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Reads the answer: its HTTP status and its body.
    pub fn read(&self, status: u16, reply: &[u8]) -> Result<A, ReplyError> {
        match status {
            401 => return Err(ReplyError::PasswordNeeded),
            429 => return Err(ReplyError::TooManyRequests),
            _ => {}
        }
        // The docs don't say which status comes with an error frame, so look for one under any status.
        let frame = parse(reply);
        if let Some(error) = frame.as_ref().ok().and_then(|f| f.get("error")) {
            return Err(device_error(error));
        }
        if status != 200 {
            return Err(ReplyError::Status(status));
        }
        let frame = frame?;
        if frame.get("id").and_then(Value::as_u64) != Some(FRAME_ID) {
            return Err(ReplyError::NotShelly);
        }
        let sender = frame.get("src").and_then(Value::as_str).ok_or(ReplyError::NotShelly)?;
        if self.from.as_deref().is_some_and(|expected| expected != sender) {
            return Err(ReplyError::WrongDevice);
        }
        (self.read)(frame.get("result").ok_or(ReplyError::NotShelly)?)
    }
}

fn parse(reply: &[u8]) -> Result<Value, ReplyError> {
    if reply.len() > MAX_REPLY {
        return Err(ReplyError::TooLong);
    }
    // serde_json refuses to go deeper than 128 levels, so nesting can't exhaust the stack.
    serde_json::from_str(&String::from_utf8_lossy(reply)).map_err(|_| ReplyError::NotJson)
}

/// The codes of the docs' "Common errors" page. Its message text is never kept.
fn device_error(error: &Value) -> ReplyError {
    match error.get("code").and_then(Value::as_i64) {
        Some(401) => ReplyError::PasswordNeeded,
        Some(-103) => ReplyError::InvalidArgument,
        Some(-104) => ReplyError::DeadlineExceeded,
        Some(-105) => ReplyError::NotFound,
        Some(-108) => ReplyError::ResourceExhausted,
        Some(-109) => ReplyError::FailedPrecondition,
        Some(-114) => ReplyError::Unavailable,
        Some(other) => ReplyError::Device(other),
        None => ReplyError::NotShelly,
    }
}
