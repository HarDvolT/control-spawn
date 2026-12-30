use crate::Feature;
use std::{fmt, ops::Range};

/// Every request is a long report. The answer can be long, and an error can also be short.
pub const LONG_REPORT: u8 = 0x11;
pub const SHORT_REPORT: u8 = 0x10;
pub const LONG_LENGTH: usize = 20;
pub const SHORT_LENGTH: usize = 7;
const HEADER: usize = 4;

/// Which device a message is for, and which number marks our messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    index: u8,
    software_id: u8,
}

impl Target {
    /// The mouse on its cable. `software_id` as in [`Target::receiver`].
    pub fn cable(software_id: u8) -> Option<Self> {
        Self::new(0xFF, software_id)
    }

    /// A device behind a receiver, slot 1 to 6. A single paired mouse is normally in slot 1.
    ///
    /// The mouse repeats `software_id` (1 to 15) in its answer. Use another one for the next
    /// request, so a late answer isn't taken for the new one. 0 marks the mouse's own events.
    pub fn receiver(slot: u8, software_id: u8) -> Option<Self> {
        if (1..=6).contains(&slot) { Self::new(slot, software_id) } else { None }
    }

    fn new(index: u8, software_id: u8) -> Option<Self> {
        (1..=15).contains(&software_id).then_some(Self { index, software_id })
    }
}

/// Why there is no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The mouse doesn't have this feature.
    Missing(Feature),
    /// The mouse answered with an error.
    Refused(Refusal),
    /// The receiver can't reach the mouse: it is off, asleep, or not in this slot.
    Unreachable,
    /// The answer doesn't have the shape we know. Stop, and write nothing.
    Unexpected(&'static str),
    /// The mouse doesn't offer this value, so no message was built.
    NotOffered,
    /// The caller passed the location of another feature, so no message was built.
    WrongFeature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    InvalidArgument,
    OutOfRange,
    HardwareError,
    InvalidFeature,
    InvalidFunction,
    Busy,
    Unsupported,
    Other(u8),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(feature) => write!(f, "the mouse has no {feature:?} feature"),
            Self::Refused(why) => write!(f, "the mouse refused: {why:?}"),
            Self::Unreachable => f.write_str("the mouse is off, asleep or not in this slot"),
            Self::Unexpected(what) => write!(f, "unexpected answer: {what}"),
            Self::NotOffered => f.write_str("the mouse doesn't offer this value"),
            Self::WrongFeature => f.write_str("this location belongs to another feature"),
        }
    }
}

impl std::error::Error for Error {}

type Decode<A> = Box<dyn Fn(&Params<'_>) -> Result<A, Error> + Send + Sync>;

/// One message to the mouse, and how to read its answer.
pub struct Request<A> {
    bytes: [u8; LONG_LENGTH],
    changes_mouse: bool,
    echo: Range<usize>,
    decode: Decode<A>,
}

impl<A> Request<A> {
    /// `function` is 0 to 15. The answer must repeat the parameters in `echo`.
    pub(crate) fn new(
        to: Target,
        feature_index: u8,
        function: u8,
        params: &[u8],
        echo: Range<usize>,
        decode: impl Fn(&Params<'_>) -> Result<A, Error> + Send + Sync + 'static,
    ) -> Self {
        let mut bytes = [0; LONG_LENGTH];
        bytes[..HEADER].copy_from_slice(&[LONG_REPORT, to.index, feature_index, function << 4 | to.software_id]);
        bytes[HEADER..HEADER + params.len()].copy_from_slice(params);
        Self { bytes, changes_mouse: false, echo, decode: Box::new(decode) }
    }

    pub(crate) fn changing(mut self) -> Self {
        self.changes_mouse = true;
        self
    }

    /// The whole report, report number included.
    pub fn bytes(&self) -> &[u8; LONG_LENGTH] {
        &self.bytes
    }

    /// False for everything that only reads.
    pub fn changes_mouse(&self) -> bool {
        self.changes_mouse
    }

    /// Reads a report from the mouse, report number included. `Ok(None)` means it isn't the answer
    /// to this request (an event, or another program's answer), so keep waiting.
    pub fn read(&self, report: &[u8]) -> Result<Option<A>, Error> {
        let length = match report.first() {
            Some(&LONG_REPORT) => LONG_LENGTH,
            Some(&SHORT_REPORT) => SHORT_LENGTH,
            _ => return Ok(None),
        };
        let Some(report) = report.get(..length) else { return Ok(None) };
        let (ours, body) = (&self.bytes, &report[HEADER..]);
        if report[1] != ours[1] {
            return Ok(None);
        }
        // An error names the feature and function it is about, one byte later than an answer does.
        if matches!(report[2], 0x8F | 0xFF) && report[3] == ours[2] && body[0] == ours[3] {
            return Err(if report[2] == 0x8F { receiver_error(body[1]) } else { Error::Refused(refusal(body[1])) });
        }
        if report[2..HEADER] != ours[2..HEADER] {
            return Ok(None);
        }
        if body.get(self.echo.clone()) != Some(&ours[HEADER..][self.echo.clone()]) {
            return Err(Error::Unexpected("it is about something else"));
        }
        (self.decode)(&Params(body)).map(Some)
    }
}

/// Old-style (HID++ 1.0) errors. The receiver sends these for a mouse it can't reach.
fn receiver_error(code: u8) -> Error {
    match code {
        0x04 | 0x08 | 0x09 => Error::Unreachable, // connect failed, unknown device, resource error
        code => Error::Refused(Refusal::Other(code)),
    }
}

fn refusal(code: u8) -> Refusal {
    match code {
        2 => Refusal::InvalidArgument,
        3 => Refusal::OutOfRange,
        4 => Refusal::HardwareError,
        6 => Refusal::InvalidFeature,
        7 => Refusal::InvalidFunction,
        8 => Refusal::Busy,
        9 => Refusal::Unsupported,
        code => Refusal::Other(code),
    }
}

/// The answer's parameters. A short report has 3, so reading past the end is an error, not a 0.
pub(crate) struct Params<'a>(pub(crate) &'a [u8]);

impl Params<'_> {
    pub(crate) fn u8(&self, at: usize) -> Result<u8, Error> {
        self.0.get(at).copied().ok_or(Error::Unexpected("it is too short"))
    }

    pub(crate) fn u16(&self, at: usize) -> Result<u16, Error> {
        Ok(u16::from_be_bytes([self.u8(at)?, self.u8(at + 1)?]))
    }

    pub(crate) fn from(&self, at: usize) -> Result<Vec<u8>, Error> {
        self.u8(at)?;
        Ok(self.0[at..].to_vec())
    }
}
