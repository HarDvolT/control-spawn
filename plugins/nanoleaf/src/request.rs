use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use crate::{Brightness, ColourMode, CtRange, EffectName, Effects, Hue, Kelvin, Saturation, Shown, Temperature, Token};

/// The port the panels usually listen on. Take the real one from mDNS: the reference advises against fixing it.
pub const DEFAULT_PORT: u16 = 16021;

/// How long after the button was held the app may still send [`pair`].
pub const PAIRING_WINDOW: Duration = Duration::from_secs(30);

/// The `Content-Type` header for a [`Method::Put`], as in the Quick Start Guide's example.
pub const CONTENT_TYPE: &str = "application/json";

/// The longest answer we look at. The app should stop receiving here too. Our own limit: the reference names none.
pub const MAX_REPLY: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

/// Where a message goes: the path after the panels' address and port. Most hold the token, so it is as secret as the
/// token itself.
#[derive(Clone)]
pub struct Address(String);

impl Address {
    /// The path itself, for sending. Never for a log.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(hidden)")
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
    #[error("the answer doesn't look like Nanoleaf")]
    NotNanoleaf,
    #[error("the panels sent a token we can't use")]
    UnusableToken,
    /// 400 or 422.
    #[error("the panels didn't understand the message")]
    NotUnderstood,
    /// 401. After pairing, this means the token is no longer valid.
    #[error("the panels didn't authorize this")]
    Unauthorized,
    /// 403.
    #[error("the panels don't allow this")]
    Forbidden,
    /// 404.
    #[error("there are no panels at this address")]
    NotFound,
    #[error("the panels answered with HTTP status {0}")]
    Status(u16),
}

/// The panels took a change. That says nothing about what they show now, so read it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

type Read<A> = fn(&[u8]) -> Result<A, ReplyError>;

/// One HTTP message to the panels, and how to read its answer. Only this crate can make one. The app must not follow a
/// redirect: the address may hold the token.
#[derive(Clone)]
pub struct Request<A> {
    method: Method,
    address: Address,
    body: Vec<u8>,
    read: Read<A>,
}

impl<A> Request<A> {
    fn new(method: Method, address: String, body: Vec<u8>, read: Read<A>) -> Self {
        Self { method, address: Address(address), body, read }
    }

    pub fn method(&self) -> Method {
        self.method
    }

    pub fn address(&self) -> &Address {
        &self.address
    }

    /// Empty except for a [`Method::Put`].
    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// Reads the answer: its HTTP status and its body.
    pub fn read(&self, status: u16, reply: &[u8]) -> Result<A, ReplyError> {
        // A change is answered with 204, everything else with 200.
        let success = if self.method == Method::Put { 204 } else { 200 };
        match status {
            _ if status == success => {}
            400 | 422 => return Err(ReplyError::NotUnderstood),
            401 => return Err(ReplyError::Unauthorized),
            403 => return Err(ReplyError::Forbidden),
            404 => return Err(ReplyError::NotFound),
            other => return Err(ReplyError::Status(other)),
        }
        if reply.len() > MAX_REPLY {
            return Err(ReplyError::TooLong);
        }
        (self.read)(reply)
    }
}

impl<A> fmt::Debug for Request<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request").field("method", &self.method).field("address", &self.address).finish_non_exhaustive()
    }
}

/// Asks for a token. It only works for [`PAIRING_WINDOW`] after the user held the panels' on-off button for 5 to 7
/// seconds, until its light flashes. The Skylight has no button: there the user chooses "Connect to API" under the
/// device settings in Nanoleaf's app.
pub fn pair() -> Request<Token> {
    Request::new(Method::Post, "/api/v1/new".to_owned(), vec![], token)
}

/// Whether the panels are on. This and the other readings give `None` when the answer doesn't say.
pub fn read_on(token: &Token) -> Request<Option<bool>> {
    get(token, "state/on", on)
}

/// In percent, 0 to 100.
pub fn read_brightness(token: &Token) -> Request<Option<u8>> {
    get(token, "state/brightness", brightness)
}

pub fn read_hue(token: &Token) -> Request<Option<Hue>> {
    get(token, "state/hue", hue)
}

pub fn read_saturation(token: &Token) -> Request<Option<Saturation>> {
    get(token, "state/sat", saturation)
}

/// The colour temperature, and the range these panels take.
pub fn read_temperature(token: &Token) -> Request<Temperature> {
    get(token, "state/ct", temperature)
}

/// Whether an effect, a colour or a colour temperature is showing.
pub fn read_colour_mode(token: &Token) -> Request<Option<ColourMode>> {
    get(token, "state/colorMode", colour_mode)
}

/// The effect that is showing.
pub fn read_effect(token: &Token) -> Request<Option<Shown>> {
    get(token, "effects/select", shown)
}

/// The saved effects.
pub fn read_effects(token: &Token) -> Request<Effects> {
    get(token, "effects/effectsList", effects)
}

/// Switches the panels on or off.
pub fn set_on(token: &Token, on: bool) -> Request<Done> {
    put(token, "state", &json!({"on": {"value": on}}))
}

/// `seconds` is how long the change should take. Without it, the panels decide. Unconfirmed: whether this turns on
/// panels that are off.
pub fn set_brightness(token: &Token, brightness: Brightness, seconds: Option<u8>) -> Request<Done> {
    let mut to = json!({"value": brightness.get()});
    if let Some(seconds) = seconds {
        to["duration"] = seconds.into();
    }
    put(token, "state", &json!({"brightness": to}))
}

/// A colour is **two messages**, because the reference doesn't say that one may hold both. Send the first, wait for its
/// answer, then send the second. In between, and if the second fails, the panels show a mix of old and new.
pub fn set_colour(token: &Token, hue: Hue, saturation: Saturation) -> [Request<Done>; 2] {
    [
        put(token, "state", &json!({"hue": {"value": hue.get()}})),
        put(token, "state", &json!({"sat": {"value": saturation.get()}})),
    ]
}

/// White of a certain warmth. The [`Kelvin`] comes from the range the panels reported.
pub fn set_temperature(token: &Token, kelvin: Kelvin) -> Request<Done> {
    put(token, "state", &json!({"ct": {"value": kelvin.get()}}))
}

/// Shows a saved effect. The name comes from the panels' own list.
pub fn select_effect(token: &Token, effect: &EffectName) -> Request<Done> {
    // Only "select" may ever be sent here: the same address takes commands that write and delete effects.
    put(token, "effects", &json!({"select": effect.name()}))
}

// The two below and `pair` are the only places that make a message.

fn get<A>(token: &Token, what: &'static str, read: Read<A>) -> Request<A> {
    Request::new(Method::Get, format!("/api/v1/{}/{what}", token.reveal()), vec![], read)
}

fn put(token: &Token, what: &'static str, body: &Value) -> Request<Done> {
    let address = format!("/api/v1/{}/{what}", token.reveal());
    Request::new(Method::Put, address, body.to_string().into_bytes(), done)
}

fn parse(reply: &[u8]) -> Result<Value, ReplyError> {
    // serde_json refuses to go deeper than 128 levels, so nesting can't exhaust the stack.
    serde_json::from_slice(reply).map_err(|_| ReplyError::NotJson)
}

fn token(reply: &[u8]) -> Result<Token, ReplyError> {
    let reply = parse(reply)?;
    let text = reply.get("auth_token").and_then(Value::as_str).ok_or(ReplyError::NotNanoleaf)?;
    Token::new(text).map_err(|_| ReplyError::UnusableToken)
}

/// The "value" of a reading.
fn value(reply: &Value) -> Result<&Value, ReplyError> {
    reply.get("value").ok_or(ReplyError::NotNanoleaf)
}

fn number(reply: &[u8]) -> Result<Option<u64>, ReplyError> {
    Ok(value(&parse(reply)?)?.as_u64())
}

fn on(reply: &[u8]) -> Result<Option<bool>, ReplyError> {
    Ok(value(&parse(reply)?)?.as_bool())
}

fn brightness(reply: &[u8]) -> Result<Option<u8>, ReplyError> {
    Ok(number(reply)?.and_then(|n| u8::try_from(n).ok()).filter(|n| *n <= 100))
}

fn hue(reply: &[u8]) -> Result<Option<Hue>, ReplyError> {
    Ok(number(reply)?.and_then(|n| u16::try_from(n).ok()).and_then(Hue::new))
}

fn saturation(reply: &[u8]) -> Result<Option<Saturation>, ReplyError> {
    Ok(number(reply)?.and_then(|n| u8::try_from(n).ok()).and_then(Saturation::new))
}

fn temperature(reply: &[u8]) -> Result<Temperature, ReplyError> {
    let reply = parse(reply)?;
    let limit = |name| reply.get(name).and_then(Value::as_u64);
    let range = CtRange::from_limits(limit("min"), limit("max"));
    Ok(Temperature::new(value(&reply)?.as_u64(), range))
}

/// Unconfirmed: that the mode and the effect come as JSON strings. Nothing else is accepted.
fn colour_mode(reply: &[u8]) -> Result<Option<ColourMode>, ReplyError> {
    Ok(match parse(reply)?.as_str() {
        Some("effect") => Some(ColourMode::Effect),
        Some("hs") => Some(ColourMode::HueSaturation),
        Some("ct") => Some(ColourMode::Temperature),
        _ => None,
    })
}

fn shown(reply: &[u8]) -> Result<Option<Shown>, ReplyError> {
    Ok(parse(reply)?.as_str().and_then(Shown::from_name))
}

fn effects(reply: &[u8]) -> Result<Effects, ReplyError> {
    let reply = parse(reply)?;
    let names = reply.as_array().ok_or(ReplyError::NotNanoleaf)?;
    Ok(Effects::from_names(names.iter().filter_map(Value::as_str)))
}

/// The status said it all. A successful change has no body.
fn done(_: &[u8]) -> Result<Done, ReplyError> {
    Ok(Done)
}
