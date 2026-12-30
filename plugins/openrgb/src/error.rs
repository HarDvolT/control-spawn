use std::fmt;

/// Why something was refused. After an error from [`receive`](crate::Client::receive) or
/// [`no_answer`](crate::Client::no_answer), and after any [`NoAnswer`](Self::NoAnswer), the connection can't be used any more: the app closes it and starts over. Every other error leaves the connection as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The other side doesn't speak OpenRGB's language.
    NotOpenRgb,
    /// More than we accept from a server: a huge message, or too many devices.
    TooLarge,
    /// A message that is cut off or contradicts itself.
    Malformed(&'static str),
    /// An answer to something we didn't ask.
    Unexpected {
        id: u32,
        device: u32,
    },
    /// Nobody answered the greeting. It may be the oldest OpenRGB: open a new connection and use
    /// [`connect_oldest`](crate::Client::connect_oldest).
    NoGreeting,
    /// OpenRGB stopped answering.
    NoAnswer,
    /// The connection failed earlier. Start over with a new connection.
    Broken,
    /// The device list isn't there or no longer right. Wait for it, or call [`refresh`](crate::Client::refresh).
    NoDeviceList,
    /// The list is already being read.
    Busy,
    NoSuchDevice,
    NoSuchZone,
    NoSuchMode,
    /// The number of colours isn't the number of lights.
    WrongColorCount {
        expected: usize,
    },
    /// The zone doesn't take this many lights.
    WrongZoneSize {
        min: u32,
        max: u32,
    },
    /// A mode setting the device doesn't offer.
    WrongModeSetting(&'static str),
    /// The device would write this into its own memory, which wears out.
    SavesToDevice,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOpenRgb => f.write_str("the other side isn't OpenRGB"),
            Self::TooLarge => f.write_str("OpenRGB sent more than we accept"),
            Self::Malformed(what) => write!(f, "OpenRGB sent a broken message: {what}"),
            Self::Unexpected { id, device } => {
                write!(f, "OpenRGB sent an answer nobody asked for: {id}, device {device}")
            }
            Self::NoGreeting => f.write_str("OpenRGB didn't answer the greeting"),
            Self::NoAnswer => f.write_str("OpenRGB stopped answering"),
            Self::Broken => f.write_str("the connection broke earlier, start a new one"),
            Self::NoDeviceList => f.write_str("the device list has to be read first"),
            Self::Busy => f.write_str("the device list is being read"),
            Self::NoSuchDevice => f.write_str("no such device"),
            Self::NoSuchZone => f.write_str("no such zone"),
            Self::NoSuchMode => f.write_str("no such mode"),
            Self::WrongColorCount { expected } => write!(f, "expected {expected} colours"),
            Self::WrongZoneSize { min, max } => write!(f, "the zone takes {min} to {max} lights"),
            Self::WrongModeSetting(what) => write!(f, "the mode doesn't offer this {what}"),
            Self::SavesToDevice => f.write_str("the device would save this to its own memory"),
        }
    }
}

impl std::error::Error for Error {}
