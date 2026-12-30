//! Reads what the chip answers. Nothing in it is trusted: every number is checked before it is used.

use std::fmt;

use crate::message::{ChannelNumber, Header, MESSAGE_LENGTH, PREFIX, Question};

const TABLE_START: usize = 4;
const TABLE_LENGTH: usize = 60;
const NAME_LENGTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    FirmwareName(FirmwareName),
    Layout(Layout),
    Channel(ListedChannel),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerError {
    /// Not 65 bytes. The question stays open, because this can't be its answer.
    WrongLength(usize),
    /// The name is empty or has something else than plain letters, digits and signs.
    BadFirmwareName,
    /// More than three headers. We have no zone number for a fourth.
    TooManyHeaders(u8),
    /// More 12 V headers than lights, though the lights include them.
    ImpossibleBoardLights { lights: u8, twelve_volt: u8 },
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongLength(length) => write!(f, "the light controller sent {length} bytes instead of {MESSAGE_LENGTH}"),
            Self::BadFirmwareName => f.write_str("the light controller sent a firmware name that can't be read"),
            Self::TooManyHeaders(count) => {
                write!(f, "the light controller says it has {count} light headers, but we know only 3")
            }
            Self::ImpossibleBoardLights { lights, twelve_volt } => {
                write!(f, "the light controller says {twelve_volt} of its {lights} board lights are 12 V headers")
            }
        }
    }
}

impl std::error::Error for AnswerError {}

/// `Ok(None)`: this isn't the answer to that question. Perhaps it is a late one to an older question.
pub(crate) fn read(question: Question, report: &[u8]) -> Result<Option<Answer>, AnswerError> {
    let report: &[u8; MESSAGE_LENGTH] = report.try_into().map_err(|_| AnswerError::WrongLength(report.len()))?;
    Ok(match (question, report) {
        // Unconfirmed: the page gives no position for the name. Right behind the start is our reading.
        (Question::FirmwareName, [PREFIX, 0x02, rest @ ..]) => Some(Answer::FirmwareName(FirmwareName::read(rest)?)),
        (Question::LayoutTable, [PREFIX, 0x30, ..]) => Some(Answer::Layout(Layout::read(report)?)),
        // Unconfirmed: the page doesn't say which byte holds the kind. The one behind the number is our reading.
        (Question::Channel(asked), [PREFIX, 0x31, number, kind, ..]) if *number == asked.get() => {
            Some(Answer::Channel(ListedChannel { number: asked, kind: *kind }))
        }
        _ => None,
    })
}

/// Such as `AULA3-AR32-0309`. The same name can sit on boards that need different channels, so it isn't enough to know a
/// board. Compare it at each start: a BIOS update can change the light chip too.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FirmwareName(String);

impl FirmwareName {
    fn read(bytes: &[u8]) -> Result<Self, AnswerError> {
        let name = bytes.iter().take(NAME_LENGTH).copied().take_while(|b| *b != 0).map(char::from).collect::<String>();
        let name = name.trim_end_matches(' ');
        let readable = !name.is_empty() && name.chars().all(|c| c == ' ' || c.is_ascii_graphic());
        if readable { Ok(Self(name.to_owned())) } else { Err(AnswerError::BadFirmwareName) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The chip's table about its board. It says how many lights the *board* has, but not how many are connected to a header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    table: [u8; TABLE_LENGTH],
}

impl Layout {
    fn read(report: &[u8; MESSAGE_LENGTH]) -> Result<Self, AnswerError> {
        let mut table = [0; TABLE_LENGTH];
        table.iter_mut().zip(&report[TABLE_START..]).for_each(|(to, from)| *to = *from);
        let layout = Self { table };
        let (lights, twelve_volt) = (layout.board_lights(), layout.twelve_volt_headers());
        if usize::from(layout.header_count()) > Header::ALL.len() {
            return Err(AnswerError::TooManyHeaders(layout.header_count()));
        }
        if twelve_volt > lights {
            return Err(AnswerError::ImpossibleBoardLights { lights, twelve_volt });
        }
        Ok(layout)
    }

    /// Addressable (5 V) headers, 0 to 3.
    pub fn header_count(&self) -> u8 {
        self.table[0x02]
    }

    /// The board's own lights, 12 V headers included. The chip knows this number, so nobody has to count.
    pub fn board_lights(&self) -> u8 {
        self.table[0x1B]
    }

    /// How many of [`board_lights`](Self::board_lights) are 12 V headers.
    pub fn twelve_volt_headers(&self) -> u8 {
        self.table[0x1D]
    }

    /// `None` if the board doesn't have this header.
    pub fn header_mode(&self, header: Header) -> Option<HeaderMode> {
        // Unconfirmed on our board: these positions, and that 00 is Gen1. Sources differ on whether Gen2 is 01 or 02, so both
        // count as Gen2.
        self.of_header(header, 0x04).map(|mode| match mode {
            0 => HeaderMode::Gen1,
            1 | 2 => HeaderMode::Gen2,
            other => HeaderMode::Unknown(other),
        })
    }

    /// The most lights the chip can drive on this header in Gen1. **Not** how many are connected.
    pub fn header_maximum(&self, header: Header) -> Option<HeaderMaximum> {
        // Unconfirmed on our board: the position, and that it is 120.
        self.of_header(header, 0x06).map(HeaderMaximum)
    }

    /// The whole table, to write down or to compare at the next start.
    pub fn table(&self) -> &[u8; TABLE_LENGTH] {
        &self.table
    }

    /// The headers' entries are six bytes apart.
    fn of_header(&self, header: Header, first: usize) -> Option<u8> {
        let present = header.index() < usize::from(self.header_count());
        present.then(|| self.table[first + 6 * header.index()])
    }
}

/// How a header talks to its lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderMode {
    Gen1,
    /// Each fan is its own device. This crate can't drive that. OpenRGB has to.
    Gen2,
    Unknown(u8),
}

/// The most lights a header can drive. The number of *connected* lights is [`ConnectedLights`](crate::ConnectedLights), and
/// only the user knows that one. The two are different types so that they can't be mixed up:
/// ```compile_fail,E0308
/// # use controlspawn_asus_aura::*;
/// fn guess(maximum: HeaderMaximum) -> ConnectedLights { maximum }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeaderMaximum(pub(crate) u8);

impl HeaderMaximum {
    pub fn get(self) -> u8 {
        self.0
    }
}

/// What the chip said about one channel. Only an answer makes one, so nobody can type in a channel number:
/// ```compile_fail,E0451
/// # use controlspawn_asus_aura::*;
/// let channel = ListedChannel { number: ChannelNumber::new(3).unwrap(), kind: 0x20 };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListedChannel {
    number: ChannelNumber,
    kind: u8,
}

impl ListedChannel {
    pub fn number(self) -> ChannelNumber {
        self.number
    }

    pub fn kind(self) -> ListedKind {
        match self.kind >> 4 {
            1 => ListedKind::BoardLight,
            2 => ListedKind::Header,
            _ => ListedKind::Other(self.kind),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListedKind {
    BoardLight,
    Header,
    /// Nothing we know, perhaps an unused number. It is never put into direct mode.
    Other(u8),
}
