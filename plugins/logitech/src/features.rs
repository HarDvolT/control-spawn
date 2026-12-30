// The DPI, report rate and onboard mode messages are ported from libratbag (MIT), see
// LICENSE-libratbag.txt. The battery, name and model layouts are facts read in the Linux kernel and
// Solaar, both GPL. No code was taken from those two.

use crate::{Error, Params, Request, Target};

/// The features we use. The mouse gives each one its own place, so ask with [`locate`] first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    ModelIds,
    Name,
    Battery,
    Dpi,
    ReportRate,
    OnboardProfiles,
}

impl Feature {
    pub fn id(self) -> u16 {
        match self {
            Self::ModelIds => 0x0003,
            Self::Name => 0x0005,
            Self::Battery => 0x1004,
            Self::Dpi => 0x2202,
            Self::ReportRate => 0x8061,
            Self::OnboardProfiles => 0x8100,
        }
    }
}

/// Where the mouse keeps a feature. Only the mouse's own answer makes one, because a wrong place
/// could be a dangerous feature. Ask again after the mouse reconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Location {
    feature: Feature,
    index: u8,
}

impl Location {
    fn of(self, feature: Feature) -> Result<u8, Error> {
        if self.feature == feature { Ok(self.index) } else { Err(Error::WrongFeature) }
    }
}

// Root, always at index 0.

/// Is anything there? Answers with the protocol version, such as (4, 2). `mark` comes back.
pub fn ping(to: Target, mark: u8) -> Request<(u8, u8)> {
    Request::new(to, 0, 1, &[0, 0, mark], 2..3, |p| Ok((p.u8(0)?, p.u8(1)?)))
}

pub fn locate(to: Target, feature: Feature) -> Request<Location> {
    Request::new(to, 0, 0, &feature.id().to_be_bytes(), 0..0, move |p| match p.u8(0)? {
        0 => Err(Error::Missing(feature)),
        index => Ok(Location { feature, index }),
    })
}

// 0x0003 and 0x0005: which mouse is it?

/// The model numbers. The same answer holds a number unique to one mouse, which we leave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelIds {
    pub wireless: Option<u16>,
    pub usb: Option<u16>,
}

impl ModelIds {
    /// Check this before any change: other mice can share the receiver's USB number.
    pub fn is_superlight_2(&self) -> bool {
        self.wireless == Some(crate::WIRELESS_ID) && self.usb == Some(crate::CABLE_PRODUCT_ID)
    }
}

pub fn model_ids(to: Target, at: Location) -> Result<Request<ModelIds>, Error> {
    Ok(Request::new(to, at.of(Feature::ModelIds)?, 0, &[], 0..0, |p| {
        // One bit for each way to connect, then one number for each bit that is set, in this order:
        // Bluetooth, Bluetooth LE, receiver, USB. There is room for three.
        let ways = p.u8(6)?;
        let mut next = 7;
        let mut take = |bit: u8| -> Result<Option<u16>, Error> {
            if ways & bit == 0 {
                return Ok(None);
            }
            if next > 11 {
                return Err(Error::Unexpected("too many model numbers"));
            }
            next += 2;
            p.u16(next - 2).map(Some)
        };
        take(1)?;
        take(2)?;
        Ok(ModelIds { wireless: take(4)?, usb: take(8)? })
    }))
}

pub fn name_length(to: Target, at: Location) -> Result<Request<u8>, Error> {
    Ok(Request::new(to, at.of(Feature::Name)?, 0, &[], 0..0, |p| p.u8(0)))
}

/// Up to 16 letters of the name, from letter `start`. Join the parts and cut at [`name_length`].
pub fn name_part(to: Target, at: Location, start: u8) -> Result<Request<Vec<u8>>, Error> {
    Ok(Request::new(to, at.of(Feature::Name)?, 1, &[start], 0..0, |p| p.from(0)))
}

// 0x1004: battery.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryAbilities {
    pub percent: bool,
    pub rechargeable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// `None` if the mouse doesn't measure it, never 0 in that case.
    pub percent: Option<u8>,
    pub charging: Charging,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charging {
    No,
    Yes,
    Full,
    Error,
    Unknown,
}

pub fn battery_abilities(to: Target, at: Location) -> Result<Request<BatteryAbilities>, Error> {
    Ok(Request::new(to, at.of(Feature::Battery)?, 0, &[], 0..0, |p| {
        let flags = p.u8(1)?;
        Ok(BatteryAbilities { rechargeable: flags & 1 != 0, percent: flags & 2 != 0 })
    }))
}

pub fn battery(to: Target, at: Location, abilities: BatteryAbilities) -> Result<Request<Battery>, Error> {
    Ok(Request::new(to, at.of(Feature::Battery)?, 1, &[], 0..0, move |p| {
        let percent = p.u8(0)?;
        Ok(Battery {
            percent: (abilities.percent && percent <= 100).then_some(percent),
            charging: match p.u8(2)? {
                0 => Charging::No,
                1 | 2 => Charging::Yes, // 2 is slow charging
                3 => Charging::Full,
                4 => Charging::Error,
                _ => Charging::Unknown,
            },
        })
    }))
}

// 0x2202: DPI. The mouse has one sensor, number 0.

const SENSOR: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiAbilities {
    /// Up-down can differ from left-right.
    pub separate_y: bool,
    pub lift_off: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X = 0,
    Y = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dpi {
    pub x: u16,
    /// The same as `x` if the mouse has no separate one.
    pub y: u16,
    /// The mouse's own number for how high it still tracks. We only pass it back unchanged.
    pub lift_off: u8,
}

pub fn dpi_abilities(to: Target, at: Location) -> Result<Request<DpiAbilities>, Error> {
    Ok(Request::new(to, at.of(Feature::Dpi)?, 1, &[SENSOR], 0..1, |p| {
        let flags = p.u8(2)?;
        Ok(DpiAbilities { separate_y: flags & 1 != 0, lift_off: flags & 2 != 0 })
    }))
}

pub fn dpi(to: Target, at: Location, abilities: DpiAbilities) -> Result<Request<Dpi>, Error> {
    Ok(Request::new(to, at.of(Feature::Dpi)?, 5, &[SENSOR], 0..1, move |p| {
        let x = p.u16(1)?; // 3 and 7 are the defaults
        let y = if abilities.separate_y { p.u16(5)? } else { x };
        if x == 0 || y == 0 {
            return Err(Error::Unexpected("DPI is 0"));
        }
        Ok(Dpi { x, y, lift_off: if abilities.lift_off { p.u8(9)? } else { 0 } })
    }))
}

/// The DPI values an axis accepts. It comes in pages: send [`DpiList::next`], [`DpiList::add`] the
/// answer, and repeat until `add` returns the choices.
#[derive(Debug, Clone)]
pub struct DpiList {
    axis: Axis,
    page: u8,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpiChoices {
    axis: Axis,
    ranges: Vec<DpiRange>,
}

/// `from`, then every `step` up to and including `to`. A single value has `from == to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiRange {
    pub from: u16,
    pub to: u16,
    pub step: u16,
}

pub struct DpiPage {
    axis: Axis,
    page: u8,
    bytes: Vec<u8>,
}

impl DpiList {
    const MAX_PAGES: u8 = 16; // a mouse that never ends its list must not keep us asking

    pub fn new(axis: Axis) -> Self {
        Self { axis, page: 0, bytes: Vec::new() }
    }

    pub fn next(&self, to: Target, at: Location) -> Result<Request<DpiPage>, Error> {
        let (axis, page) = (self.axis, self.page);
        Ok(Request::new(to, at.of(Feature::Dpi)?, 2, &[SENSOR, axis as u8, page], 0..3, move |p| {
            Ok(DpiPage { axis, page, bytes: p.from(3)? })
        }))
    }

    pub fn add(&mut self, page: DpiPage) -> Result<Option<DpiChoices>, Error> {
        if (page.axis, page.page) != (self.axis, self.page) {
            return Err(Error::Unexpected("DPI pages are out of order"));
        }
        // Values can start on one page and end on the next, so read from the start each time.
        self.bytes.extend(page.bytes);
        self.page += 1;
        match parse_dpi_list(&self.bytes)? {
            Some(ranges) if ranges.is_empty() => Err(Error::Unexpected("the DPI list is empty")),
            Some(ranges) => Ok(Some(DpiChoices { axis: self.axis, ranges })),
            None if self.page >= Self::MAX_PAGES => Err(Error::Unexpected("the DPI list has no end")),
            None => Ok(None),
        }
    }
}

/// `None` if the end hasn't come yet.
fn parse_dpi_list(bytes: &[u8]) -> Result<Option<Vec<DpiRange>>, Error> {
    let mut values = bytes.as_chunks().0.iter().map(|pair| u16::from_be_bytes(*pair));
    let mut ranges: Vec<DpiRange> = Vec::new();
    while let Some(value) = values.next() {
        if value == 0 {
            return Ok(Some(ranges));
        }
        if value >> 13 != 7 {
            ranges.push(DpiRange { from: value, to: value, step: 1 });
            continue;
        }
        // Top three bits set: "from the last value, in steps of the other 13 bits, up to the next value".
        let Some(end) = values.next() else { return Ok(None) };
        let step = value & 0x1FFF;
        match ranges.last().map(|r| r.to) {
            // The end counts only if a step lands on it, as in libratbag.
            Some(from) if step > 0 && end > from => {
                ranges.push(DpiRange { from, to: end - (end - from) % step, step });
            }
            _ => return Err(Error::Unexpected("a DPI range makes no sense")),
        }
    }
    Ok(None)
}

impl DpiChoices {
    pub fn axis(&self) -> Axis {
        self.axis
    }

    pub fn ranges(&self) -> &[DpiRange] {
        &self.ranges
    }

    pub fn offers(&self, dpi: u16) -> bool {
        self.ranges.iter().any(|r| (r.from..=r.to).contains(&dpi) && (dpi - r.from).is_multiple_of(r.step))
    }
}

/// Sets the same DPI for both directions and keeps the lift-off height from `now`. An empty answer
/// only means the mouse took the message: read [`dpi`] again to see what it uses.
///
/// `y` is `None` only for a mouse without a separate one.
pub fn set_dpi(
    to: Target,
    at: Location,
    now: Dpi,
    x: &DpiChoices,
    y: Option<&DpiChoices>,
    dpi: u16,
) -> Result<Request<()>, Error> {
    let index = at.of(Feature::Dpi)?;
    if x.axis != Axis::X || y.is_some_and(|y| y.axis != Axis::Y) {
        return Err(Error::NotOffered);
    }
    if !x.offers(dpi) || y.is_some_and(|y| !y.offers(dpi)) {
        return Err(Error::NotOffered);
    }
    let [high, low] = dpi.to_be_bytes();
    Ok(Request::new(to, index, 6, &[SENSOR, high, low, high, low, now.lift_off], 0..0, |_| Ok(())).changing())
}

// 0x8061: polling rate. The mouse keeps one for the cable and one for wireless.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    Cable = 0,
    Wireless = 1,
}

/// The mouse numbers its rates in this order, from 0.
const RATES_HZ: [u16; 7] = [125, 250, 500, 1000, 2000, 4000, 8000];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateChoices {
    pub connection: Connection,
    pub hz: Vec<u16>,
}

pub fn rate_choices(to: Target, at: Location, connection: Connection) -> Result<Request<RateChoices>, Error> {
    Ok(Request::new(to, at.of(Feature::ReportRate)?, 0, &[connection as u8], 0..0, move |p| {
        let bits = p.u16(0)?;
        let hz = (0..).zip(RATES_HZ).filter(|(bit, _)| bits >> bit & 1 == 1).map(|(_, hz)| hz).collect();
        Ok(RateChoices { connection, hz })
    }))
}

/// The polling rate in Hz.
pub fn rate(to: Target, at: Location, connection: Connection) -> Result<Request<u16>, Error> {
    Ok(Request::new(to, at.of(Feature::ReportRate)?, 2, &[connection as u8], 0..0, |p| {
        RATES_HZ.get(usize::from(p.u8(0)?)).copied().ok_or(Error::Unexpected("unknown polling rate"))
    }))
}

/// Sets the polling rate of the connection in use, so `choices` must be the ones for that
/// connection. As with [`set_dpi`], read [`rate`] again to see what the mouse uses.
pub fn set_rate(to: Target, at: Location, choices: &RateChoices, hz: u16) -> Result<Request<()>, Error> {
    let index = at.of(Feature::ReportRate)?;
    let code = (0u8..).zip(RATES_HZ).find(|&(_, rate)| rate == hz && choices.hz.contains(&hz));
    let (code, _) = code.ok_or(Error::NotOffered)?;
    Ok(Request::new(to, index, 3, &[code], 0..0, |_| Ok(())).changing())
}

// 0x8100: we only ask who is in charge. Its functions that write memory aren't here on purpose.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// The mouse follows its saved profile, and may refuse or undo our DPI and polling rate.
    SavedProfile,
    /// The mouse follows programs on the PC.
    Pc,
}

pub fn control(to: Target, at: Location) -> Result<Request<Control>, Error> {
    Ok(Request::new(to, at.of(Feature::OnboardProfiles)?, 2, &[], 0..0, |p: &Params<'_>| match p.u8(0)? {
        1 => Ok(Control::SavedProfile),
        2 => Ok(Control::Pc),
        _ => Err(Error::Unexpected("unknown control mode")),
    }))
}
