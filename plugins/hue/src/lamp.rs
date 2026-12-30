//! The list of lamps, and what each one shows.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::Deserialize;

use crate::Error;
use crate::color::{Gamut, Rgb, Xy};
use crate::facts;
use crate::json::{self, Raw};

/// The bridge's name for one lamp, a UUID ([19] on the README's check list). It is kept as a number, so nothing else can ever end up in an address.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LampId(Uuid);

impl LampId {
    /// Reads "00000000-0000-0000-0000-000000000000", small letters only, exactly.
    pub fn parse(text: &str) -> Option<Self> {
        Uuid::parse(text).map(Self)
    }
}

impl fmt::Display for LampId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for LampId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Uuid(u128);

impl Uuid {
    fn parse(text: &str) -> Option<Self> {
        let mut number = 0;
        if text.len() != 36 {
            return None;
        }
        for (i, c) in text.bytes().enumerate() {
            let digit = match c {
                b'-' if matches!(i, 8 | 13 | 18 | 23) => continue,
                _ if matches!(i, 8 | 13 | 18 | 23) => return None,
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                _ => return None,
            };
            number = number << 4 | u128::from(digit);
        }
        Some(Self(number))
    }

    fn read(raw: Raw) -> Option<Self> {
        Self::parse(&json::string(raw)?)
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.0;
        let part = |shift: u32, digits: u32| (n >> shift) & ((1 << (digits * 4)) - 1);
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            part(96, 8),
            part(80, 4),
            part(64, 4),
            part(48, 4),
            part(0, 12)
        )
    }
}

/// What a lamp shows, or what it should show. The same fields as the app's `light@1` contract.
///
/// Read: `None` is "unknown". Set: `None` is "leave it as it is".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Light {
    pub on: Option<bool>,
    /// 1 to 100 percent. Off is `on: Some(false)`, never 0.
    pub brightness: Option<u8>,
    /// Full strength when read, because the lamp keeps brightness apart.
    pub color: Option<Rgb>,
    /// 1000 to 12000.
    pub kelvin: Option<u16>,
}

/// One lamp, as the bridge described it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lamp {
    id: LampId,
    device: Option<Uuid>,
    device_name: Option<String>,
    /// The light's own name. Deprecated in the public OpenHue description, so it only stands in for a missing device name.
    name: Option<String>,
    light: Light,
    reachable: Option<bool>,
    can: Can,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Can {
    pub on: bool,
    pub dim: bool,
    pub color: bool,
    pub gamut: Option<Gamut>,
    /// Smallest and largest mirek.
    pub white: Option<(u16, u16)>,
}

impl Lamp {
    pub fn id(&self) -> LampId {
        self.id
    }

    /// What the user called it: the device's name, or the light's own until [`LampList::add_devices`] knows one. Cleaned
    /// up, at most 64 characters.
    pub fn name(&self) -> Option<&str> {
        self.device_name.as_deref().or(self.name.as_deref())
    }

    pub fn light(&self) -> Light {
        self.light
    }

    /// `None` until [`LampList::add_connections`] knows. A lamp that isn't reachable shows old values.
    pub fn reachable(&self) -> Option<bool> {
        self.reachable
    }

    pub fn can_dim(&self) -> bool {
        self.can.dim
    }

    pub fn can_color(&self) -> bool {
        self.can.color
    }

    /// The warmest and coldest white in kelvin, or `None` for a lamp without white tones.
    pub fn whites(&self) -> Option<(u16, u16)> {
        let (small, large) = self.can.white?;
        Some((kelvin(large), kelvin(small)))
    }

    pub(crate) fn can(&self) -> Can {
        self.can
    }
}

/// Kelvin and mirek are each other's opposite: 1,000,000 divided by one gives the other. Never outside the contract.
fn kelvin(mirek: u16) -> u16 {
    (1_000_000 / u32::from(mirek).max(1)).clamp(1000, 12000) as u16
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LampList {
    pub lamps: Vec<Lamp>,
    /// `false` when an entry couldn't be read, there were too many, or the bridge had remarks. Then a lamp that is
    /// missing here isn't gone for sure.
    pub complete: bool,
}

impl LampList {
    /// Fills in the devices' names for [`Lamp::name`].
    pub fn add_devices(&mut self, devices: &Devices) {
        for lamp in &mut self.lamps {
            lamp.device_name = lamp.device.and_then(|device| devices.0.get(&device).cloned());
        }
    }

    /// Fills in [`Lamp::reachable`].
    pub fn add_connections(&mut self, connections: &Connections) {
        for lamp in &mut self.lamps {
            lamp.reachable = lamp.device.and_then(|device| connections.0.get(&device).copied().flatten());
        }
    }
}

/// The names of the devices. Give it to [`LampList::add_devices`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Devices(HashMap<Uuid, String>);

/// Which devices the bridge can reach. Give it to [`LampList::add_connections`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Connections(HashMap<Uuid, Option<bool>>);

// The field names below are [10] to [13] on the README's check list: not checked against the documentation yet.

/// Around every v2 answer.
#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    data: Raw<'a>,
    #[serde(borrow)]
    errors: Raw<'a>,
}

#[derive(Deserialize)]
struct Entry<'a> {
    #[serde(borrow)]
    id: Raw<'a>,
    #[serde(borrow, rename = "type")]
    kind: Raw<'a>,
    #[serde(borrow)]
    owner: Raw<'a>,
    #[serde(borrow)]
    metadata: Raw<'a>,
    #[serde(borrow)]
    on: Raw<'a>,
    #[serde(borrow)]
    dimming: Raw<'a>,
    #[serde(borrow)]
    color: Raw<'a>,
    #[serde(borrow)]
    color_temperature: Raw<'a>,
    /// Only in the list of connections.
    #[serde(borrow)]
    status: Raw<'a>,
}

#[derive(Deserialize)]
struct Owner<'a> {
    #[serde(borrow)]
    rid: Raw<'a>,
    #[serde(borrow)]
    rtype: Raw<'a>,
}

#[derive(Deserialize)]
struct Metadata<'a> {
    #[serde(borrow)]
    name: Raw<'a>,
}

#[derive(Deserialize)]
struct On<'a> {
    #[serde(borrow)]
    on: Raw<'a>,
}

#[derive(Deserialize)]
struct Dimming<'a> {
    #[serde(borrow)]
    brightness: Raw<'a>,
}

#[derive(Deserialize)]
struct Color<'a> {
    #[serde(borrow)]
    xy: Raw<'a>,
    #[serde(borrow)]
    gamut: Raw<'a>,
}

#[derive(Deserialize)]
struct Point<'a> {
    #[serde(borrow)]
    x: Raw<'a>,
    #[serde(borrow)]
    y: Raw<'a>,
}

#[derive(Deserialize)]
struct Corners<'a> {
    #[serde(borrow)]
    red: Raw<'a>,
    #[serde(borrow)]
    green: Raw<'a>,
    #[serde(borrow)]
    blue: Raw<'a>,
}

#[derive(Deserialize)]
struct White<'a> {
    #[serde(borrow)]
    mirek: Raw<'a>,
    #[serde(borrow)]
    mirek_valid: Raw<'a>,
    #[serde(borrow)]
    mirek_schema: Raw<'a>,
}

#[derive(Deserialize)]
struct WhiteRange<'a> {
    #[serde(borrow)]
    mirek_minimum: Raw<'a>,
    #[serde(borrow)]
    mirek_maximum: Raw<'a>,
}

fn envelope(body: &[u8]) -> Result<Envelope<'_>, Error> {
    if body.len() > json::MAX_BYTES {
        return Err(Error::TooBig);
    }
    json::text(body).and_then(json::object).ok_or(Error::Unreadable)
}

/// `true` when "errors" is there and empty.
fn no_remarks(errors: Raw) -> bool {
    json::items(errors).is_some_and(|errors| errors.kept.is_empty())
}

/// The answer to a change: `true` when the bridge took it without a remark.
pub(crate) fn change_went_well(status: u16, body: &[u8]) -> Result<bool, Error> {
    match envelope(body) {
        Ok(answer) => Ok(status == 200 && no_remarks(answer.errors)),
        Err(Error::Unreadable) => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn read_lamps(body: &[u8]) -> Result<LampList, Error> {
    let answer = envelope(body)?;
    let entries = json::items(answer.data).ok_or(Error::Unreadable)?;
    let mut list = LampList { lamps: Vec::new(), complete: no_remarks(answer.errors) && !entries.more };
    let mut seen = HashSet::new();
    for entry in entries.kept {
        match json::part(Some(entry)).and_then(lamp) {
            // The same id twice: the first one counts, so one lamp never shows up as two.
            Some(lamp) if seen.insert(lamp.id) => list.lamps.push(lamp),
            _ => list.complete = false,
        }
    }
    Ok(list)
}

/// `None` when it isn't a lamp or has no usable id.
fn lamp(entry: Entry) -> Option<Lamp> {
    if json::string(entry.kind)? != "light" {
        return None;
    }
    let part_on: Option<On> = json::part(entry.on);
    let dimming: Option<Dimming> = json::part(entry.dimming);
    let color: Option<Color> = json::part(entry.color);
    let white: Option<White> = json::part(entry.color_temperature);

    let xy = color.as_ref().and_then(|c| point(c.xy));
    // A lamp shows either a colour or a white. This flag says which. Without it we don't guess.
    let shows_white = white.as_ref().map_or(Some(false), |w| json::flag(w.mirek_valid));
    let light = Light {
        on: part_on.as_ref().and_then(|on| json::flag(on.on)),
        brightness: dimming.as_ref().and_then(|d| percent(json::number(d.brightness)?)),
        color: xy.filter(|_| shows_white == Some(false)).and_then(Xy::to_rgb),
        kelvin: white.as_ref().filter(|_| shows_white == Some(true)).and_then(|w| mirek(w.mirek)).map(kelvin),
    };
    let can = Can {
        on: part_on.is_some(),
        dim: dimming.is_some(),
        color: color.is_some(),
        gamut: color.and_then(|c| gamut(c.gamut)),
        white: white.map(|w| white_range(w.mirek_schema).unwrap_or(facts::MIREK_USUAL)),
    };
    let id = LampId(Uuid::read(entry.id)?);
    let name = json::part(entry.metadata).and_then(|m: Metadata| json::name(m.name));
    Some(Lamp { id, device: device(entry.owner), device_name: None, name, light, reachable: None, can })
}

fn device(owner: Raw) -> Option<Uuid> {
    let owner: Owner = json::part(owner)?;
    if json::string(owner.rtype)? == "device" { Uuid::read(owner.rid) } else { None }
}

/// The bridge counts from 0, its dimmest, to 100. For the app, 0 would mean off, so the dimmest is 1.
fn percent(value: f64) -> Option<u8> {
    (0.0..=100.0).contains(&value).then(|| (value.round() as u8).max(1))
}

fn point(raw: Raw) -> Option<Xy> {
    let point: Point = json::part(raw)?;
    Xy::sensible(json::number(point.x)?, json::number(point.y)?)
}

fn gamut(raw: Raw) -> Option<Gamut> {
    let corners: Corners = json::part(raw)?;
    Gamut::new([point(corners.red)?, point(corners.green)?, point(corners.blue)?])
}

fn mirek(raw: Raw) -> Option<u16> {
    json::whole(raw).and_then(|m| u16::try_from(m).ok()).filter(|m| facts::MIREK_SANE.contains(m))
}

fn white_range(raw: Raw) -> Option<(u16, u16)> {
    let range: WhiteRange = json::part(raw)?;
    let (small, large) = (mirek(range.mirek_minimum)?, mirek(range.mirek_maximum)?);
    (small <= large).then_some((small, large))
}

pub(crate) fn read_devices(body: &[u8]) -> Result<Devices, Error> {
    let entries = json::items(envelope(body)?.data).ok_or(Error::Unreadable)?;
    let mut names = HashMap::new();
    for entry in entries.kept {
        let Some(entry) = json::part::<Entry>(Some(entry)) else { continue };
        if json::string(entry.kind).as_deref() != Some("device") {
            continue;
        }
        let name = json::part(entry.metadata).and_then(|m: Metadata| json::name(m.name));
        if let (Some(device), Some(name)) = (Uuid::read(entry.id), name) {
            // The same id twice: the first one counts, as with lamps.
            names.entry(device).or_insert(name);
        }
    }
    Ok(Devices(names))
}

pub(crate) fn read_connections(body: &[u8]) -> Result<Connections, Error> {
    let entries = json::items(envelope(body)?.data).ok_or(Error::Unreadable)?;
    let mut found = HashMap::new();
    for entry in entries.kept {
        let Some(entry) = json::part::<Entry>(Some(entry)) else { continue };
        let Some(device) = device(entry.owner) else { continue };
        let now = json::string(entry.status).and_then(|s| facts::connected(&s));
        // Two entries that disagree about one device: unknown.
        found.entry(device).and_modify(|before| *before = if *before == now { now } else { None }).or_insert(now);
    }
    Ok(Connections(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_a_uuid_and_nothing_else() {
        let good = "0123abcd-0000-4000-8000-00000000fa4e";
        assert_eq!(LampId::parse(good).unwrap().to_string(), good);
        let zero = "00000000-0000-0000-0000-000000000000";
        assert_eq!(LampId::parse(zero).unwrap().to_string(), zero);
        for bad in [
            "",
            "0123ABCD-0000-4000-8000-00000000fa4e",
            "0123abcd00004000800000000000fa4e",
            "0123abcd-0000-4000-8000-00000000fa4",
            "0123abcd-0000-4000-8000-00000000fa4e0",
            "0123abcd-0000-4000-8000-00000000fa4/",
            "0123abcd-0000-4000-8000-0000/../fa4e",
            "0123abcd-0000-4000-8000-00000000fa\r\n",
            "0123abcd-0000-4000-8000-0000000é0a4",
            "0123abcd-0000-4000-80000-0000000fa4e",
            "-123abcd-0000-4000-8000-00000000fa4e",
        ] {
            assert_eq!(LampId::parse(bad), None, "{bad:?}");
        }
    }
}
