//! The 36 byte header that every message starts with. All numbers are little-endian.

use std::fmt;

/// The UDP port of the lights.
pub const PORT: u16 = 56700;
/// The longest answer expected here, a chain of tiles: 16 places of 55 bytes and two more. Receive into a bigger
/// buffer: Windows drops a packet that doesn't fit, and a tile's answer must not get lost that way.
pub const MAX_ANSWER: usize = HEADER + 882;

pub(crate) const HEADER: usize = 36;
const PROTOCOL: u16 = 1024;
const PROTOCOL_BITS: u16 = 0x0FFF;
const ADDRESSABLE: u16 = 1 << 12;
/// Only for a broadcast.
const TAGGED: u16 = 1 << 13;
const ACK_REQUIRED: u8 = 1 << 1;

/// A light's serial number, which is also its address inside a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Serial([u8; 6]);

impl Serial {
    /// `None` for all zeros, which means "every device".
    pub fn new(bytes: [u8; 6]) -> Option<Self> {
        (bytes != [0; 6]).then_some(Self(bytes))
    }

    pub fn bytes(self) -> [u8; 6] {
        self.0
    }

    fn target(self) -> [u8; 8] {
        let [a, b, c, d, e, f] = self.0;
        [a, b, c, d, e, f, 0, 0]
    }
}

impl fmt::Display for Serial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// The app's own number, which a light repeats in its answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source(u32);

impl Source {
    /// `None` for 0 and 1. The docs say to avoid them: 0 can make a light answer everyone, and some old firmware
    /// ignores 1.
    pub fn new(number: u32) -> Option<Self> {
        (number > 1).then_some(Self(number))
    }
}

/// Why a packet was not taken as the answer. Anything on the network can send one, so after `NotOurs`, and after any
/// other error too, the app may keep listening until its own time is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    #[error("the packet's length is wrong")]
    Length,
    #[error("not a LIFX answer")]
    Format,
    #[error("an answer to another question, or from another light")]
    NotOurs,
    #[error("an answer of another type")]
    Type,
    #[error("the light does not handle this message")]
    Unhandled,
    #[error("a value in the answer makes no sense")]
    Value,
}

/// `target` is `None` for a broadcast.
pub(crate) fn build(
    kind: u16,
    target: Option<Serial>,
    source: Source,
    sequence: u8,
    acknowledge: bool,
    payload: &[u8],
) -> Vec<u8> {
    // Payloads are our own and at most 13 bytes.
    let size = (HEADER + payload.len()) as u16;
    // The origin bits, the two at the top, stay 0.
    let tagged = if target.is_none() { TAGGED } else { 0 };
    let frame = PROTOCOL | ADDRESSABLE | tagged;
    let mut packet = Vec::with_capacity(usize::from(size));
    packet.extend(size.to_le_bytes());
    packet.extend(frame.to_le_bytes());
    packet.extend(source.0.to_le_bytes());
    packet.extend(target.map_or([0; 8], Serial::target));
    packet.extend([0; 6]);
    packet.push(if acknowledge { ACK_REQUIRED } else { 0 });
    packet.push(sequence);
    packet.extend([0; 8]);
    packet.extend(kind.to_le_bytes());
    packet.extend([0; 2]);
    packet.extend(payload);
    packet
}

/// A packet whose header holds up and which answers our question.
pub(crate) struct Answer<'a> {
    pub from: Serial,
    pub kind: u16,
    pub payload: &'a [u8],
}

/// `asked` is the light the question went to, `None` after a broadcast.
///
/// Reserved fields, the flags and the tagged and origin bits are not looked at: "reserved" means send zero and don't
/// rely on what comes. That is our reading, unconfirmed on a real light.
pub(crate) fn open(packet: &[u8], asked: Option<Serial>, source: Source, sequence: u8) -> Result<Answer<'_>, ReplyError> {
    let (header, payload) = packet.split_first_chunk::<HEADER>().ok_or(ReplyError::Length)?;
    #[rustfmt::skip]
    let &[
        s0, s1, f0, f1, o0, o1, o2, o3, t0, t1, t2, t3, t4, t5, t6, t7,
        _, _, _, _, _, _, _, number,
        _, _, _, _, _, _, _, _, k0, k1, _, _,
    ] = header;

    if usize::from(u16::from_le_bytes([s0, s1])) != packet.len() {
        return Err(ReplyError::Length);
    }
    if u16::from_le_bytes([f0, f1]) & (PROTOCOL_BITS | ADDRESSABLE) != PROTOCOL | ADDRESSABLE {
        return Err(ReplyError::Format);
    }
    let from = Serial::new([t0, t1, t2, t3, t4, t5]).ok_or(ReplyError::NotOurs)?;
    // The two bytes after the serial are part of the target, and zero in it.
    if [t6, t7] != [0, 0]
        || u32::from_le_bytes([o0, o1, o2, o3]) != source.0
        || number != sequence
        || asked.is_some_and(|s| s != from)
    {
        return Err(ReplyError::NotOurs);
    }
    Ok(Answer { from, kind: u16::from_le_bytes([k0, k1]), payload })
}
