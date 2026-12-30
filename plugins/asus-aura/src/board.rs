//! What has to be known about a board before its lights may be driven: channels, and lights on each header.

use std::fmt;

use crate::answer::{HeaderMode, Layout, ListedChannel, ListedKind};
use crate::message::{ChannelNumber, Header, Zone};

/// The manual's limit for a header in Gen1. OpenRGB allows more, we don't.
const HEADER_LIMIT: u8 = 120;

/// How many lights **the user says** are connected to a header, 1 to 120. In Gen1 the chip can't know it: it only reports the
/// most it could drive, see [`HeaderMaximum`](crate::HeaderMaximum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnectedLights(u8);

impl ConnectedLights {
    /// 0 is refused: with it every message succeeds and nothing lights up, which looks like a broken board. If nothing is
    /// connected, give `None` for that header to [`Board::new`].
    pub fn told_by_user(count: u16) -> Result<Self, SetupError> {
        u8::try_from(count).ok().filter(|c| (1..=HEADER_LIMIT).contains(c)).map(Self).ok_or(SetupError::BadCount(count))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

/// Which channels to switch to direct mode.
///
/// **The trap:** boards with the same USB ID, even with the same firmware name, use different channels. With a wrong one there
/// is no error, only no light. So there is no default, and no way to type in numbers. The caller picks one of the two below
/// knowingly, and then asks the user once "Do you see red?".
/// ```compile_fail,E0599
/// let channels = controlspawn_asus_aura::ChannelMap::default();
/// ```
/// ```compile_fail,E0451
/// let channels = controlspawn_asus_aura::ChannelMap { board: 1, headers: [2, 4, 8] };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelMap {
    /// One bit for each channel, 0 to 15.
    board: u16,
    headers: [u16; 3],
}

impl ChannelMap {
    /// 0 for the board, and 1, 2, 3 for headers 1, 2, 3.
    ///
    /// **Known:** it works on the owner's ROG STRIX B850-F, after OpenRGB 1.1's own start-up. **Unconfirmed:** that it works
    /// there without that start-up, which also sends a message we never send. On other boards it is known to be wrong (ProArt
    /// X670E, ROG STRIX B760-F). The app must check the board's name before it uses this.
    pub fn rog_strix_b850f_as_seen_after_openrgb_start() -> Self {
        Self { board: 1, headers: [1 << 1, 1 << 2, 1 << 3] }
    }

    /// Every channel the chip lists. Ask [`Question::Channel`](crate::Question::Channel) for
    /// [all sixteen](ChannelNumber::all) and give all the answers. The page calls this the most general way for live colours,
    /// and newer OpenRGB does it. **Unconfirmed on our board.**
    ///
    /// The list doesn't say which header a channel belongs to. So if one header is used, the channels of all headers go into
    /// direct mode.
    pub fn from_chip_list(channels: &[ListedChannel]) -> Self {
        let of = |kind| channels.iter().filter(|c| c.kind() == kind).fold(0, |all, c| all | 1 << c.number().get());
        Self { board: of(ListedKind::BoardLight), headers: [of(ListedKind::Header); 3] }
    }

    fn of(self, zone: Zone) -> u16 {
        match zone {
            Zone::Header(header) => self.headers[header.index()],
            Zone::Board => self.board,
        }
    }
}

/// Why a board isn't driven. The app should leave it to OpenRGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupError {
    /// Not 1 to 120.
    BadCount(u16),
    Gen2(Header),
    UnknownMode(Header, u8),
    /// The user gave a count for a header that the board doesn't have.
    NoSuchHeader(Header),
    /// More lights than the chip says it can drive on this header.
    AboveMaximum {
        header: Header,
        count: u8,
        maximum: u8,
    },
    /// The channel map has nothing for these lights, so they would stay dark without any error.
    NoChannel(Zone),
    /// The board has no lights of its own, and no header has a count.
    NoLights,
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadCount(count) => write!(f, "{count} lights can't be connected to a header, it must be 1 to {HEADER_LIMIT}"),
            Self::Gen2(header) => write!(f, "{header} is in Gen2 mode, which only OpenRGB can drive"),
            Self::UnknownMode(header, mode) => write!(f, "{header} is in an unknown mode ({mode:02X}), so it is left to OpenRGB"),
            Self::NoSuchHeader(header) => write!(f, "this board has no {header}"),
            Self::AboveMaximum { header, count, maximum } => write!(f, "{header} can drive {maximum} lights, not {count}"),
            Self::NoChannel(zone) => write!(f, "no channel is known for {zone}"),
            Self::NoLights => f.write_str("there are no lights to drive"),
        }
    }
}

impl std::error::Error for SetupError {}

/// A board that may be driven: its zones with their lights, and the channels to switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    /// In the order of [`Zone::ALL`]. 0: not driven.
    lights: [u8; 4],
    channels: u16,
}

impl Board {
    /// `connected` is what the user says about headers 1, 2 and 3, `None` for a header with nothing on it.
    ///
    /// One header in Gen2 or in an unknown mode refuses the **whole** board, also if nothing is connected there. OpenRGB then has
    /// to drive that header, and two programs on one chip make the lights flicker.
    pub fn new(layout: &Layout, channels: ChannelMap, connected: [Option<ConnectedLights>; 3]) -> Result<Self, SetupError> {
        let mut lights = [0, 0, 0, layout.board_lights()];
        for (header, connected) in Header::ALL.into_iter().zip(connected) {
            match layout.header_mode(header) {
                Some(HeaderMode::Gen2) => return Err(SetupError::Gen2(header)),
                Some(HeaderMode::Unknown(mode)) => return Err(SetupError::UnknownMode(header, mode)),
                Some(HeaderMode::Gen1) | None => {}
            }
            let Some(ConnectedLights(count)) = connected else { continue };
            let maximum = layout.header_maximum(header).ok_or(SetupError::NoSuchHeader(header))?.get();
            if count > maximum {
                return Err(SetupError::AboveMaximum { header, count, maximum });
            }
            lights[header.index()] = count;
        }
        let mut board = Self { lights, channels: 0 };
        for zone in Zone::ALL.into_iter().filter(|z| lights[z.index()] > 0) {
            match channels.of(zone) {
                0 => return Err(SetupError::NoChannel(zone)),
                some => board.channels |= some,
            }
        }
        if board.channels == 0 { Err(SetupError::NoLights) } else { Ok(board) }
    }

    /// How many lights a zone has, or `None` if it isn't driven.
    pub fn lights(&self, zone: Zone) -> Option<usize> {
        Some(self.lights[zone.index()]).filter(|n| *n > 0).map(usize::from)
    }

    /// The channels to put into direct mode, each once. Two headers can share one.
    pub(crate) fn channels(&self) -> impl Iterator<Item = ChannelNumber> + use<> {
        let channels = self.channels;
        ChannelNumber::all().filter(move |n| channels & (1 << n.get()) != 0)
    }
}
