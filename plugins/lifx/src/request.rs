//! The messages that can be built, each with the way to read its answer.

use std::time::Duration;

use crate::message::{self, Answer};
use crate::{LightState, ReplyError, Serial, Source};

// Message types, from the docs. This is the whole list of what is ever sent or understood.
const GET_SERVICE: u16 = 2;
const STATE_SERVICE: u16 = 3;
const GET_VERSION: u16 = 32;
const STATE_VERSION: u16 = 33;
const ACKNOWLEDGEMENT: u16 = 45;
const GET_COLOR: u16 = 101;
const SET_COLOR: u16 = 102;
const LIGHT_STATE: u16 = 107;
const SET_LIGHT_POWER: u16 = 117;
const STATE_UNHANDLED: u16 = 223;
const GET_COLOR_ZONES: u16 = 502;
const STATE_ZONE: u16 = 503;
const STATE_MULTI_ZONE: u16 = 506;
const GET_DEVICE_CHAIN: u16 = 701;
const STATE_DEVICE_CHAIN: u16 = 702;

/// The only service the docs describe for talking to a light.
const UDP: u8 = 1;

/// One message to send, and what its answer looks like.
#[derive(Debug, Clone)]
pub struct Request<T> {
    bytes: Vec<u8>,
    target: Option<Serial>,
    source: Source,
    sequence: u8,
    asked: u16,
    answers: &'static [u16],
    read: fn(Serial, &[u8]) -> Result<T, ReplyError>,
}

impl<T> Request<T> {
    fn new(
        asked: u16,
        target: Option<Serial>,
        source: Source,
        sequence: u8,
        payload: &[u8],
        answers: &'static [u16],
        read: fn(Serial, &[u8]) -> Result<T, ReplyError>,
    ) -> Self {
        // A change is acknowledged. A question is answered anyway.
        let acknowledge = answers.contains(&ACKNOWLEDGEMENT);
        let bytes = message::build(asked, target, source, sequence, acknowledge, payload);
        Self { bytes, target, source, sequence, asked, answers, read }
    }

    /// The UDP payload: to port [`PORT`](crate::PORT) of the light, or of the broadcast address for
    /// [`find_lights`].
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Takes one received packet. An error leaves the request as it was, so the next packet can be tried.
    pub fn read(&self, packet: &[u8]) -> Result<T, ReplyError> {
        let Answer { from, kind, payload } = message::open(packet, self.target, self.source, self.sequence)?;
        if kind == STATE_UNHANDLED {
            let unhandled: [u8; 2] = payload.try_into().map_err(|_| ReplyError::Length)?;
            let ours = u16::from_le_bytes(unhandled) == self.asked;
            return Err(if ours { ReplyError::Unhandled } else { ReplyError::NotOurs });
        }
        if !self.answers.contains(&kind) {
            return Err(ReplyError::Type);
        }
        (self.read)(from, payload)
    }
}

/// A light that answered the search. The app takes its address from the packet's sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    pub serial: Serial,
    pub port: u16,
}

/// What the light says it is. There is no table here of what each number can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub vendor: u32,
    pub product: u32,
}

/// The light has zones: it is a strip, a tile or a candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zoned;

/// The light accepted the message. That is not a proof of what it now shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

/// To be broadcast. Every light answers on its own, so keep reading until the app's time is up, and expect the same
/// light more than once. A service other than UDP gives [`ReplyError::Value`].
pub fn find_lights(source: Source, sequence: u8) -> Request<Service> {
    Request::new(GET_SERVICE, None, source, sequence, &[], &[STATE_SERVICE], |serial, payload| {
        let &[service, p0, p1, p2, p3] = payload else { return Err(ReplyError::Length) };
        let port = u16::try_from(u32::from_le_bytes([p0, p1, p2, p3])).ok().filter(|port| *port != 0);
        match port {
            Some(port) if service == UDP => Ok(Service { serial, port }),
            _ => Err(ReplyError::Value),
        }
    })
}

pub fn read_model(light: Serial, source: Source, sequence: u8) -> Request<Model> {
    Request::new(GET_VERSION, Some(light), source, sequence, &[], &[STATE_VERSION], |_, payload| {
        // The last four bytes are reserved.
        let &[v0, v1, v2, v3, p0, p1, p2, p3, _, _, _, _] = payload else { return Err(ReplyError::Length) };
        Ok(Model { vendor: u32::from_le_bytes([v0, v1, v2, v3]), product: u32::from_le_bytes([p0, p1, p2, p3]) })
    })
}

/// Label, power and colour in one question.
pub fn read_light(light: Serial, source: Source, sequence: u8) -> Request<LightState> {
    Request::new(GET_COLOR, Some(light), source, sequence, &[], &[LIGHT_STATE], LightState::read)
}

/// Asks for all zones of a strip. Only the type of an answer counts, so its length and values aren't looked at: an
/// answer that looks odd must not pass for no answer.
pub fn read_zones(light: Serial, source: Source, sequence: u8) -> Request<Zoned> {
    // The first and the last zone wanted.
    let all = [0, u8::MAX];
    let answers = &[STATE_ZONE, STATE_MULTI_ZONE];
    Request::new(GET_COLOR_ZONES, Some(light), source, sequence, &all, answers, |_, _| Ok(Zoned))
}

/// Asks for the chain of a tile or a candle. As with [`read_zones`], only the type of the answer counts.
pub fn read_chain(light: Serial, source: Source, sequence: u8) -> Request<Zoned> {
    Request::new(GET_DEVICE_CHAIN, Some(light), source, sequence, &[], &[STATE_DEVICE_CHAIN], |_, _| Ok(Zoned))
}

/// Turns the light on or off, over the time `fade`.
pub fn set_power(light: Serial, source: Source, sequence: u8, on: bool, fade: Duration) -> Request<Done> {
    let level: u16 = if on { u16::MAX } else { 0 };
    let [l0, l1] = level.to_le_bytes();
    let [d0, d1, d2, d3] = milliseconds(fade).to_le_bytes();
    change(SET_LIGHT_POWER, light, source, sequence, &[l0, l1, d0, d1, d2, d3])
}

pub(crate) fn set_colour(light: Serial, source: Source, sequence: u8, hsbk: [u16; 4], fade: Duration) -> Request<Done> {
    // One reserved byte, the four values, the time.
    let mut payload = vec![0];
    payload.extend(hsbk.into_iter().flat_map(u16::to_le_bytes));
    payload.extend(milliseconds(fade).to_le_bytes());
    change(SET_COLOR, light, source, sequence, &payload)
}

fn change(kind: u16, light: Serial, source: Source, sequence: u8, payload: &[u8]) -> Request<Done> {
    Request::new(kind, Some(light), source, sequence, payload, &[ACKNOWLEDGEMENT], |_, payload| {
        if payload.is_empty() { Ok(Done) } else { Err(ReplyError::Length) }
    })
}

fn milliseconds(time: Duration) -> u32 {
    u32::try_from(time.as_millis()).unwrap_or(u32::MAX)
}
