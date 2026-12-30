use std::num::NonZeroU8;

/// Brightness as WLED counts it, 1 to 255. There is no 0: the docs advise against sending it, off is `on: false`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Brightness(NonZeroU8);

impl Brightness {
    /// From WLED's own number. `None` for 0.
    pub fn new(value: u8) -> Option<Self> {
        NonZeroU8::new(value).map(Self)
    }

    /// From the app's percent, 1 to 100. `None` for anything else.
    pub fn from_percent(percent: u8) -> Option<Self> {
        if !(1..=100).contains(&percent) {
            return None;
        }
        Self::new(((u16::from(percent) * 255 + 50) / 100) as u8)
    }

    pub fn get(self) -> u8 {
        self.0.get()
    }

    /// For the app, 1 to 100. Never 0: the weakest light is still on.
    pub fn percent(self) -> u8 {
        ((u16::from(self.get()) * 100 + 127) / 255).max(1) as u8
    }
}

/// The first (primary) of a segment's three colours. Some LEDs have a separate white light besides red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Colour([u8; 4]);

impl Colour {
    /// A plain colour, with the separate white light off.
    pub fn rgb(red: u8, green: u8, blue: u8) -> Self {
        Self::rgbw(red, green, blue, 0)
    }

    /// Colour plus the separate white light. More than 0 of it only works on segments that are known to have one.
    pub fn rgbw(red: u8, green: u8, blue: u8, white: u8) -> Self {
        Self([red, green, blue, white])
    }

    /// From the app's `#RRGGBB`.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let [_, red, green, blue] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self::rgb(red, green, blue))
    }

    /// `#RRGGBB`, without the white light.
    pub fn hex(self) -> String {
        let [red, green, blue, _] = self.0;
        format!("#{red:02X}{green:02X}{blue:02X}")
    }

    /// Red, green, blue and white.
    pub fn channels(self) -> [u8; 4] {
        self.0
    }
}
