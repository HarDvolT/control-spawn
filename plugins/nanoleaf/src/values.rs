/// The warmest and coldest colour temperature any panels take, by the reference.
pub const LOWEST_KELVIN: u16 = 1200;
pub const HIGHEST_KELVIN: u16 = 6500;

/// Brightness to set, 1 to 100 percent. There is no 0: off is [`set_on`](crate::set_on), a message of its own, because
/// the reference doesn't say whether 0 turns the panels off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Brightness(u8);

impl Brightness {
    pub fn new(percent: u8) -> Option<Self> {
        (1..=100).contains(&percent).then_some(Self(percent))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

/// The colour's place on the colour wheel, 0 to 360 degrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hue(u16);

impl Hue {
    pub fn new(degrees: u16) -> Option<Self> {
        (degrees <= 360).then_some(Self(degrees))
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

/// How strong the colour is, 0 (white) to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Saturation(u8);

impl Saturation {
    pub fn new(percent: u8) -> Option<Self> {
        (percent <= 100).then_some(Self(percent))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

/// A colour temperature these panels take. Only [`CtRange::kelvin`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kelvin(u16);

impl Kelvin {
    pub fn get(self) -> u16 {
        self.0
    }
}

/// The colour temperatures the panels say they take. It differs between models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtRange {
    min: u16,
    max: u16,
}

impl CtRange {
    pub(crate) fn from_limits(min: Option<u64>, max: Option<u64>) -> Option<Self> {
        let (min, max) = (u16::try_from(min?).ok()?, u16::try_from(max?).ok()?);
        // A known issue in the reference: firmware 1.5.0 says 0 to 100 where it means 1200 to 6500.
        let (min, max) = if (min, max) == (0, 100) { (LOWEST_KELVIN, HIGHEST_KELVIN) } else { (min, max) };
        (min >= LOWEST_KELVIN && max <= HIGHEST_KELVIN && min < max).then_some(Self { min, max })
    }

    pub fn min(self) -> u16 {
        self.min
    }

    pub fn max(self) -> u16 {
        self.max
    }

    /// `None` outside the range.
    pub fn kelvin(self, value: u16) -> Option<Kelvin> {
        (self.min..=self.max).contains(&value).then_some(Kelvin(value))
    }
}

/// The colour temperature the panels report. A `None` means unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Temperature {
    value: Option<u16>,
    range: Option<CtRange>,
}

impl Temperature {
    pub(crate) fn new(value: Option<u64>, range: Option<CtRange>) -> Self {
        let (min, max) = range.map_or((LOWEST_KELVIN, HIGHEST_KELVIN), |r| (r.min, r.max));
        let value = value.and_then(|v| u16::try_from(v).ok()).filter(|v| (min..=max).contains(v));
        Self { value, range }
    }

    /// In kelvin.
    pub fn value(self) -> Option<u16> {
        self.value
    }

    /// Needed to change the temperature.
    pub fn range(self) -> Option<CtRange> {
        self.range
    }
}

/// Which of the settings the panels are showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourMode {
    /// An effect.
    Effect,
    /// A colour by hue and saturation.
    HueSaturation,
    /// White by colour temperature.
    Temperature,
}
