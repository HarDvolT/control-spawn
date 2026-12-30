//! The only place where bytes for the device are made. It knows five things to say, and none of them saves.

/// Every message and every answer is this long, the leading EC included.
pub const MESSAGE_LENGTH: usize = 65;
/// Every message and every answer starts with this.
pub(crate) const PREFIX: u8 = 0xEC;
const LIGHTS_PER_MESSAGE: usize = 20;
/// "Show it now", added to the zone on the last message of a zone.
const SHOW: u8 = 0x80;
/// Added to the zone when the first light is number 256 or later.
const SECOND_HALF: u8 = 0x10;
/// The position of the first light has nine bits: one byte and `SECOND_HALF`.
const MOST_LIGHTS: usize = 512;

/// One finished message. It can be read, but not made or changed outside this crate, so a command that saves to the
/// controller's memory can't be built with it. All of these are refused by the compiler.
///
/// Its field is private, so it can't be filled in:
/// ```compile_fail,E0451
/// let message = controlspawn_asus_aura::Message { bytes: [0; 65] };
/// ```
/// Bytes don't turn into a message:
/// ```compile_fail,E0277
/// let message: controlspawn_asus_aura::Message = [0u8; 65].into();
/// ```
/// ```compile_fail,E0277
/// let bytes: &[u8] = &[0; 65];
/// let message: controlspawn_asus_aura::Message = bytes.try_into().unwrap();
/// ```
/// There is no empty one to start from:
/// ```compile_fail,E0599
/// let message = controlspawn_asus_aura::Message::default();
/// ```
/// A finished one can't be changed, neither directly nor through what it shows:
/// ```compile_fail,E0616
/// fn change(message: &mut controlspawn_asus_aura::Message) { message.bytes[1] = 0; }
/// ```
/// ```compile_fail,E0594
/// fn change(message: &mut controlspawn_asus_aura::Message) { message.as_bytes()[1] = 0; }
/// ```
/// It can't be copied to be sent again behind the [`Sender`](crate::Sender)'s back:
/// ```compile_fail,E0599
/// fn again(message: controlspawn_asus_aura::Message) { let copy = message.clone(); }
/// ```
/// And the part that builds messages can't be reached:
/// ```compile_fail,E0603
/// use controlspawn_asus_aura::message::Command;
/// ```
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a message that isn't written leaves the lights wrong: write it, or call Sender::failed"]
pub struct Message {
    bytes: [u8; MESSAGE_LENGTH],
}

impl Message {
    /// What to write to the device, exactly as it is.
    pub fn as_bytes(&self) -> &[u8; MESSAGE_LENGTH] {
        &self.bytes
    }
}

/// Everything this crate can say to the device: section 8 of the page, nothing more. Never add 3F, 3E, 36, 38, 3B or 52
/// here. They save, prepare a save, or do something nobody is sure of.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Command<'a> {
    Ask(Question),
    /// Hand the lights of a channel to the PC. Without it the chip accepts colours and shows nothing.
    DirectMode(ChannelNumber),
    /// Always the whole zone. If only a part is sent, the rest goes dark.
    Zone(Zone, &'a [Rgb]),
}

impl Command<'_> {
    /// The messages in the order they must go, with nothing in between.
    pub(crate) fn messages(self) -> Vec<Message> {
        match self {
            Command::Ask(Question::FirmwareName) => vec![message(&[0x82], &[])],
            Command::Ask(Question::LayoutTable) => vec![message(&[0xB0], &[])],
            Command::Ask(Question::Channel(n)) => vec![message(&[0x31, n.0], &[]), message(&[0xB1], &[])],
            // The fourth number here is the page's "fifth byte". With 01 it would set the look for when the PC is off.
            Command::DirectMode(n) => vec![message(&[0x35, n.0, 0x00, 0x00, 0xFF], &[])],
            Command::Zone(zone, colours) => {
                // `Board` allows far fewer. This only keeps the position below from ever wrapping.
                let colours = &colours[..colours.len().min(MOST_LIGHTS)];
                let part = |(i, part): (usize, &[Rgb])| {
                    let [high, low] = ((i * LIGHTS_PER_MESSAGE) as u16).to_be_bytes();
                    let last = (i + 1) * LIGHTS_PER_MESSAGE >= colours.len();
                    let flags = if last { SHOW } else { 0 } | if high > 0 { SECOND_HALF } else { 0 };
                    message(&[0x40, zone.code() | flags, low, part.len() as u8], part)
                };
                colours.chunks(LIGHTS_PER_MESSAGE).enumerate().map(part).collect()
            }
        }
    }
}

/// `start` goes behind the EC, then the colours. The rest stays 0. Private on purpose: only `Command` may use it.
fn message(start: &[u8], colours: &[Rgb]) -> Message {
    let mut bytes = [0; MESSAGE_LENGTH];
    bytes[0] = PREFIX;
    let content = start.iter().copied().chain(colours.iter().flat_map(|c| [c.red, c.green, c.blue]));
    bytes[1..].iter_mut().zip(content).for_each(|(byte, value)| *byte = value);
    Message { bytes }
}

/// A question to the chip. None of them changes anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Question {
    FirmwareName,
    LayoutTable,
    /// What one channel is. Newer OpenRGB asks this for all sixteen, one after the other.
    Channel(ChannelNumber),
}

/// The number of a channel to ask about, 0 to 15. It is only for questions. To *use* a channel, see
/// [`ChannelMap`](crate::ChannelMap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelNumber(u8);

impl ChannelNumber {
    pub fn new(number: u8) -> Option<Self> {
        (number <= 0x0F).then_some(Self(number))
    }

    /// All sixteen, to ask for the whole list.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..=0x0F).map(Self)
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

/// One of the board's connectors for addressable (5 V) lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Header {
    One,
    Two,
    Three,
}

impl Header {
    pub const ALL: [Self; 3] = [Self::One, Self::Two, Self::Three];

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

impl std::fmt::Display for Header {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "light header {}", self.index() + 1)
    }
}

/// A group of lights that is always sent as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Zone {
    Header(Header),
    /// The board's own lights, with its 12 V headers.
    Board,
}

impl Zone {
    pub const ALL: [Self; 4] = [Self::Header(Header::One), Self::Header(Header::Two), Self::Header(Header::Three), Self::Board];

    /// The same on every board, unlike the channel. There is no zone 3.
    fn code(self) -> u8 {
        match self {
            Self::Header(Header::One) => 0,
            Self::Header(Header::Two) => 1,
            Self::Header(Header::Three) => 2,
            Self::Board => 4,
        }
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Header(header) => header.index(),
            Self::Board => 3,
        }
    }
}

impl std::fmt::Display for Zone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Header(header) => header.fmt(f),
            Self::Board => f.write_str("the board's own lights"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Rgb {
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No board can get here through the public types (a header stops at 120, the board at 255), so it is tested inside.
    #[test]
    fn a_light_after_255_adds_10_to_the_zone() {
        let messages = Command::Zone(Zone::Header(Header::Two), &[Rgb::new(1, 2, 3); 300]).messages();
        assert_eq!(messages.len(), 15);
        // Lights 240 to 259: the first one is below 256, so no 10 yet. Lights 260 and 280 are written as 4 and 24, with the 10.
        assert_eq!(messages[12].as_bytes()[..5], [0xEC, 0x40, 0x01, 240, 20]);
        assert_eq!(messages[13].as_bytes()[..5], [0xEC, 0x40, 0x11, 4, 20]);
        assert_eq!(messages[14].as_bytes()[..5], [0xEC, 0x40, 0x91, 24, 20]);
    }

    #[test]
    fn a_far_too_long_zone_stops_at_the_last_position_there_is() {
        let messages = Command::Zone(Zone::Board, &[Rgb::default(); 5000]).messages();
        assert_eq!(messages.len(), 26);
        assert_eq!(messages[25].as_bytes()[..5], [0xEC, 0x40, 0x94, (500 - 256) as u8, 12]);
        assert!(Command::Zone(Zone::Board, &[]).messages().is_empty());
    }
}
