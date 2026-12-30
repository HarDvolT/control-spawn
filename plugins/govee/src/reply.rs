//! Reading what comes back. Anything on the network can send a packet, so none of it is trusted.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use serde_json::{Map, Value};

use crate::message::{command, status_question};
use crate::{Brightness, Change, ChangeError, Colour, Kelvin, Message, Tone};

/// The longest packet we look at. Our own limit: the guide names none, and its answers are a few hundred bytes.
pub const MAX_REPLY: usize = 4096;
const LONGEST_MODEL: usize = 16;

/// Ceiling fans with lights, from the guide's list of models. It doesn't say whether "turn" also moves the fan, so no
/// change is built for them.
const CEILING_FANS: [&str; 8] = ["H1310", "R1310", "H1311", "R1311", "H1312", "R1312", "R1372", "H1370"];

/// Why a packet gave no value. Holds nothing of the packet itself, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplyError {
    #[error("the answer is longer than {MAX_REPLY} bytes")]
    TooLong,
    #[error("the answer isn't JSON we can read")]
    NotJson,
    #[error("the answer isn't the Govee answer we asked for")]
    NotGovee,
    #[error("the light's address isn't a private IPv4 address")]
    NotLocal,
    #[error("the answer didn't come from the light's address")]
    WrongSender,
}

/// A light's own unique id. It is personal, so Debug hides it and there is no Display.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DeviceId(String);

impl DeviceId {
    /// Eight hex pairs with colons, and nothing else.
    fn parse(text: &str) -> Option<Self> {
        let pairs = |(i, b): (usize, u8)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() };
        (text.len() == 23 && text.bytes().enumerate().all(pairs)).then(|| Self(text.to_ascii_uppercase()))
    }

    /// For the app to tell lights apart. Never log it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceId(hidden)")
    }
}

/// One light that answered a scan. Only [`read_scan`] makes one that other code can get, so its address is private and
/// was the sender's. The plugin's tests use loopback addresses instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    address: Ipv4Addr,
    id: Option<DeviceId>,
    model: Option<String>,
}

/// Reads a packet that arrived on [`SCAN_ANSWER_PORT`](crate::SCAN_ANSWER_PORT). `sender` is where the packet really
/// came from. An answer that names another address is refused, so nobody can point the app at a different machine.
pub fn read_scan(reply: &[u8], sender: IpAddr) -> Result<Found, ReplyError> {
    scan_at(reply, sender, Ipv4Addr::is_private)
}

/// For tests with a pretend light: loopback addresses and no others, so it can't point anywhere off this PC.
pub(crate) fn read_scan_on_this_pc(reply: &[u8], sender: IpAddr) -> Result<Found, ReplyError> {
    scan_at(reply, sender, Ipv4Addr::is_loopback)
}

fn scan_at(reply: &[u8], sender: IpAddr, allowed: fn(&Ipv4Addr) -> bool) -> Result<Found, ReplyError> {
    let data = data(reply, "scan")?;
    let address = data.get("ip").and_then(Value::as_str).ok_or(ReplyError::NotGovee)?;
    let address: Ipv4Addr = address.parse().map_err(|_| ReplyError::NotLocal)?;
    if !allowed(&address) {
        return Err(ReplyError::NotLocal);
    }
    from(address, sender)?;
    Ok(Found {
        address,
        id: data.get("device").and_then(Value::as_str).and_then(DeviceId::parse),
        model: data.get("sku").and_then(Value::as_str).and_then(model),
    })
}

impl Found {
    pub fn address(&self) -> Ipv4Addr {
        self.address
    }

    pub fn id(&self) -> Option<&DeviceId> {
        self.id.as_ref()
    }

    /// Such as `H6072`.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// True for ceiling fans, and when the model is unknown, because it could be one.
    pub fn is_read_only(&self) -> bool {
        // By the start of the name, so that a variant with a letter added is caught too.
        self.model.as_deref().is_none_or(|model| CEILING_FANS.iter().any(|fan| model.starts_with(fan)))
    }

    /// The only question a light answers after the scan.
    pub fn ask_status(&self) -> Message {
        status_question(self.address)
    }

    /// The message for a change. The light doesn't answer it, so ask for its status to see what happened.
    pub fn set(&self, change: Change) -> Result<Message, ChangeError> {
        if self.is_read_only() {
            return Err(ChangeError::ReadOnly);
        }
        Ok(command(self.address, change))
    }

    /// Reads the answer to [`Found::ask_status`]. The answer doesn't name the light, so the sender is all that tells
    /// lights apart.
    pub fn read_status(&self, reply: &[u8], sender: IpAddr) -> Result<Status, ReplyError> {
        from(self.address, sender)?;
        Status::from_data(&data(reply, "devStatus")?)
    }
}

/// What a light says it shows. A `None` means unknown: missing, or outside the guide's ranges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    on: Option<bool>,
    brightness: Option<Brightness>,
    tone: Option<Tone>,
}

impl Status {
    fn from_data(data: &Map<String, Value>) -> Result<Self, ReplyError> {
        if !["onOff", "brightness", "color", "colorTemInKelvin"].iter().any(|key| data.contains_key(*key)) {
            return Err(ReplyError::NotGovee);
        }
        let on = match data.get("onOff").and_then(Value::as_u64) {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        };
        let brightness = data.get("brightness").and_then(as_byte).and_then(Brightness::new);
        let tone = match data.get("colorTemInKelvin").and_then(Value::as_u64) {
            // Unconfirmed: the guide doesn't say what stands here while a plain colour is shown. 0 is likely.
            Some(0) => data.get("color").and_then(colour).map(Tone::Colour),
            Some(n) => u16::try_from(n).ok().and_then(Kelvin::new).map(Tone::Temperature),
            None => None,
        };
        Ok(Self { on, brightness, tone })
    }

    pub fn on(&self) -> Option<bool> {
        self.on
    }

    pub fn brightness(&self) -> Option<Brightness> {
        self.brightness
    }

    /// The colour or the colour temperature that is shown.
    pub fn tone(&self) -> Option<Tone> {
        self.tone
    }
}

/// The `data` of a packet with this `cmd`.
fn data(reply: &[u8], cmd: &str) -> Result<Map<String, Value>, ReplyError> {
    if reply.len() > MAX_REPLY {
        return Err(ReplyError::TooLong);
    }
    // serde_json refuses to go deeper than 128 levels, so nesting can't exhaust the stack.
    let mut reply: Value = serde_json::from_slice(reply).map_err(|_| ReplyError::NotJson)?;
    let message = reply.get_mut("msg").ok_or(ReplyError::NotGovee)?;
    if message.get("cmd").and_then(Value::as_str) != Some(cmd) {
        return Err(ReplyError::NotGovee);
    }
    match message.get_mut("data").map(Value::take) {
        Some(Value::Object(data)) => Ok(data),
        _ => Err(ReplyError::NotGovee),
    }
}

fn from(address: Ipv4Addr, sender: IpAddr) -> Result<(), ReplyError> {
    // A socket for both IP versions reports an IPv4 sender in IPv6 form.
    if sender.to_canonical() == IpAddr::V4(address) { Ok(()) } else { Err(ReplyError::WrongSender) }
}

/// Only letters and digits. Anything else is unknown, which also makes the light read only.
fn model(text: &str) -> Option<String> {
    let fits = (1..=LONGEST_MODEL).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
    fits.then(|| text.to_ascii_uppercase())
}

fn as_byte(value: &Value) -> Option<u8> {
    value.as_u64()?.try_into().ok()
}

fn colour(value: &Value) -> Option<Colour> {
    let part = |name| as_byte(value.get(name)?);
    Some(Colour::rgb(part("r")?, part("g")?, part("b")?))
}
