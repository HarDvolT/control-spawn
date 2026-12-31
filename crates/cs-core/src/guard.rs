//! Checks what a plugin says to a USB device or to OpenRGB, and what it gets to hear from a device. No I/O.
//!
//! These are lists of what may pass, never of what may not. A maker's settings channel can also carry typed keys, new
//! firmware and a reset, and there is no complete list of those.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use cs_model::MOST_LIGHTS;

use crate::saving::{self, KEEPS};

const LONG_REPORT: u8 = 0x11;
const LONG: usize = 20;
const SHORT_REPORT: u8 = 0x10;
const SHORT: usize = 7;
/// The feature that says where the others are. It is always first.
const ROOT: u8 = 0;
/// What the receiver says when a mouse comes or goes.
const CONNECTION: u8 = 0x41;

/// Logitech's features that may be used, and their functions that only read. Nothing that changes a mouse is here yet.
const READS: [(u16, &[u8]); 6] = [
    (0x0003, &[0]),       // model numbers
    (0x0005, &[0, 1]),    // name
    (0x1004, &[0, 1]),    // battery
    (0x2202, &[1, 2, 5]), // DPI: what it can do, the values it has, the value now
    (0x8061, &[0, 2]),    // report rate: the values it has, the value now
    (0x8100, &[2]),       // whether the mouse follows its saved profile. The others here reach its memory
];

/// The guard for Logitech's HID++ 2.0. A mouse gives every feature a number of its own, so the guard learns those from
/// the mouse's answers. A plugin that says "this one is the battery" isn't believed.
#[derive(Debug, Default)]
pub struct Hidpp20 {
    /// By device behind the receiver, and the number it gave the feature.
    places: BTreeMap<(u8, u8), u16>,
    waiting: Option<Waiting>,
}

#[derive(Debug, Clone, Copy)]
struct Waiting {
    device: u8,
    place: u8,
    /// The function, and the mark that comes back with the answer.
    call: u8,
    /// The feature whose place it asks for.
    looks_for: Option<u16>,
}

impl Hidpp20 {
    /// Before each message. After an error nothing may be sent.
    pub fn outgoing(&mut self, message: &[u8]) -> Result<(), &'static str> {
        self.waiting = None;
        let Ok(&[LONG_REPORT, device, place, call, high, low, ..]) = <&[u8; LONG]>::try_from(message) else {
            return Err("That isn't a message this guard knows.");
        };
        // 0 marks what a mouse says by itself, and its answer couldn't be told from that.
        if !matches!(device, 1..=6 | 0xFF) || call & 0xF == 0 {
            return Err("That isn't a message this guard knows.");
        }
        let (function, asked) = (call >> 4, u16::from_be_bytes([high, low]));
        let looks_for = (place == ROOT && function == 0).then_some(asked);
        let fine = match (looks_for, place) {
            (Some(feature), _) => READS.iter().any(|(id, _)| *id == feature),
            (None, ROOT) => function == 1, // "Are you there?"
            (None, _) => match self.places.get(&(device, place)) {
                Some(feature) => READS.iter().any(|(id, functions)| id == feature && functions.contains(&function)),
                None => return Err("Ask the device where this feature is first."),
            },
        };
        if !fine {
            return Err("Plugins may not do that to a device.");
        }
        self.waiting = Some(Waiting { device, place, call, looks_for });
        Ok(())
    }

    /// True for the answer to the last message, also when it is an error. Nothing else may reach a plugin.
    pub fn incoming(&mut self, report: &[u8]) -> bool {
        let (device, place, call, first) = match report {
            [LONG_REPORT, rest @ ..] if report.len() == LONG => (rest[0], rest[1], rest[2], rest[3]),
            [SHORT_REPORT, rest @ ..] if report.len() == SHORT => (rest[0], rest[1], rest[2], rest[3]),
            _ => return false,
        };
        if report[0] == SHORT_REPORT && place == CONNECTION {
            // Maybe another mouse is there now, with other numbers.
            self.places.retain(|(known, _), _| *known != device);
            self.waiting.take_if(|w| w.device == device);
            return false;
        }
        let Some(waiting) = self.waiting.filter(|w| w.device == device) else { return false };
        // An error names what it is about one byte later.
        if matches!(place, 0x8F | 0xFF) && (call, first) == (waiting.place, waiting.call) {
            self.waiting = None;
            return true;
        }
        if (place, call) != (waiting.place, waiting.call) {
            return false;
        }
        if let Some(feature) = waiting.looks_for {
            self.places.retain(|(known, _), id| *known != device || *id != feature);
            // 0 means that the mouse doesn't have it.
            if first != ROOT {
                self.places.insert((device, first), feature);
            }
        }
        self.waiting = None;
        true
    }

    /// Whoever else talks to this mouse gets the same reports as we do. When another program looks for a feature in
    /// the same moment with the same mark, its answer looks like ours, and then a place would have a wrong name. So
    /// every place is asked for twice, the second time with this message.
    pub fn second_look(message: &[u8]) -> Option<Vec<u8>> {
        let [LONG_REPORT, _, ROOT, call @ 1..=15, ..] = *message else { return None };
        let mut again = message.to_vec();
        again[3] = call % 15 + 1;
        Some(again)
    }

    /// The two looks didn't agree.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

const HEADER: usize = 16;
const MAGIC: &[u8] = b"ORGB";
/// The newest way of describing a device that we can read.
const NEWEST: u32 = 3;
/// The same limits as the plugin's.
const MOST_DEVICES: u32 = 256;
const LONGEST_MESSAGE: usize = 4 * 1024 * 1024;

/// Kinds of message, by OpenRGB's numbers.
const COUNT: u32 = 0;
const DESCRIBE: u32 = 1;
const VERSION: u32 = 40;
const NAME: u32 = 50;
const LIST_CHANGED: u32 = 100;
const COLORS: u32 = 1050;
const ZONE_COLORS: u32 = 1051;
const DIRECT_MODE: u32 = 1100;
const CONNECTOR: u32 = 1000;

const NOT_WHOLE: &str = "That isn't a whole message.";
const NOT_LISTED: &str = "Plugins may not send that to OpenRGB.";
const NOT_THERE: &str = "OpenRGB has no such device or zone, or it wasn't asked about it yet.";
const WRONG_LIGHTS: &str = "The device or zone has another number of lights.";
const SAVES: &str = "The device would save that to its own memory.";
const TOO_OLD: &str = "Update OpenRGB: this version doesn't say what a device saves to its own memory.";
const UNSURE: &str = "OpenRGB has to be asked again first whether the device saves its colours.";
const WRONG_COUNT: &str = "That many lights can't hang on this connector.";
const SPARED: &str = "The lights of the PC's memory are left alone for now.";
const UNREADABLE: &str = "OpenRGB sent something that can't be read.";

/// A mode with this flag is written to the device's own memory every time it is set or changed. That memory wears out,
/// and a stick of RAM keeps in it what the PC needs to start.
const SAVES_ITSELF: u32 = 1 << 9;
/// OpenRGB's names for "take our colours", in the order in which it tries them.
const DIRECT_NAMES: [&[u8]; 3] = [b"Direct", b"Custom", b"Static"];

/// The first version that marks the modes that save.
const SAYS_WHAT_IT_SAVES: u32 = 3;
/// Before this version, "take our colours" only changes a number inside OpenRGB, and the device stays as it was.
const REALLY_SWITCHES: u32 = 6;
/// Somebody can pick another mode in OpenRGB's own window, and it doesn't tell us. So for a device with a mode that
/// saves, what it said counts this long. The plugin asks again every 2 seconds.
const COUNTS_FOR: Duration = Duration::from_secs(5);
/// OpenRGB's number for the PC's memory.
const MEMORY: u32 = 1;

/// How many lights a device has, and each of its zones, and what it saves.
#[derive(Debug, PartialEq, Eq)]
struct Shape {
    kind: u32,
    zones: Vec<Zone>,
    lights: u32,
    direct: Direct,
    /// The mode that is on saves by itself, so colours would be saved too.
    saves: bool,
    /// It has any mode that saves.
    could_save: bool,
    /// It is on the list of devices that may save without saying so. See [`saving`].
    keeps: bool,
}

/// Some lights of a device. On a connector somebody has to say how many there are, from the fewest to the most.
#[derive(Debug, PartialEq, Eq)]
struct Zone {
    lights: u32,
    fewest: u32,
    most: u32,
}

/// What we know about a device.
#[derive(Debug)]
struct Known {
    shape: Shape,
    /// The version it was described in.
    version: u32,
    heard: Instant,
}

/// What "take our colours" does to a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direct {
    /// Another mode is on afterwards, one that doesn't save.
    Switches,
    /// It has no such mode, so nothing changes.
    Nothing,
    Saves,
}

/// The guard for one connection to OpenRGB. OpenRGB can do much more than set colours, such as save into a chip and
/// change its settings, so only listed messages pass. And a message has to fit what OpenRGB itself said on this
/// connection about its devices.
#[derive(Debug, Default)]
pub struct OpenRgb {
    /// The version OpenRGB says it speaks. 0 for the oldest, which doesn't say.
    speaks: u32,
    /// Whether we asked how many devices there are, since the list last changed.
    counting: bool,
    count: Option<u32>,
    /// The devices we asked about since the list last changed, and with which version.
    asked: BTreeMap<u32, u32>,
    devices: BTreeMap<u32, Known>,
    /// Without it nothing that changes a light goes to a stick of memory. A mistake there can cost the stick.
    pub memory_too: bool,
    /// The start of an answer we read, whose end hasn't arrived yet.
    buffer: Vec<u8>,
    /// What is still to come of an answer we don't read.
    skip: usize,
}

/// A new number of lights on a connector, and how it looked until then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resize {
    pub zone: u32,
    pub lights: u32,
    pub before: u32,
    pub most: u32,
    /// The lights of all other zones of the device.
    pub others: u32,
}

/// The number at this place, if the bytes are there.
fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

impl OpenRgb {
    /// Before bytes go out: whole messages, all of them fine, or none is sent. Without `colours`, nothing that changes
    /// a light passes.
    pub fn outgoing(&mut self, mut bytes: &[u8], colours: bool) -> Result<(), &'static str> {
        let (mut counting, mut asked, mut sized) = (false, Vec::new(), None);
        // Nobody knows the device after a new number of lights, so nothing else can come with that.
        let alone = bytes.len() == HEADER + 8;
        while !bytes.is_empty() {
            let (head, rest) = bytes.split_first_chunk::<HEADER>().ok_or(NOT_WHOLE)?;
            let field = |at: usize| number(head, at).unwrap_or_default();
            let (device, kind, size) = (field(4), field(8), field(12) as usize);
            if !head.starts_with(MAGIC) || size > rest.len() {
                return Err(NOT_WHOLE);
            }
            let data = &rest[..size];
            match kind {
                COUNT if size == 0 => counting = true,
                DESCRIBE if size == 0 || size == 4 => {
                    let version = number(data, 0).unwrap_or(0);
                    if version > NEWEST {
                        return Err(NOT_LISTED);
                    }
                    if device >= self.count.unwrap_or(MOST_DEVICES).min(MOST_DEVICES) {
                        return Err(NOT_THERE);
                    }
                    asked.push((device, version));
                }
                VERSION if size == 4 && number(data, 0).is_some_and(|version| version <= NEWEST) => {}
                NAME if size <= 64 => {}
                COLORS if colours => {
                    let lights = says(data, 0)?;
                    let known = self.known(device)?;
                    if known.shape.lights != lights {
                        return Err(WRONG_LIGHTS);
                    }
                    self.takes_colours(known)?;
                }
                ZONE_COLORS if colours => {
                    let lights = says(data, 4)?;
                    let zone = number(data, 4).ok_or(NOT_LISTED)?;
                    let known = self.known(device)?;
                    if known.shape.zones.get(zone as usize).ok_or(NOT_THERE)?.lights != lights {
                        return Err(WRONG_LIGHTS);
                    }
                    self.takes_colours(known)?;
                }
                // How many lights hang on a connector. OpenRGB sets the whole device up again, so its lights are written.
                CONNECTOR if colours && alone && size == 8 => {
                    let zone = number(data, 0).ok_or(NOT_LISTED)?;
                    let lights = number(data, 4).ok_or(NOT_LISTED)?;
                    let known = self.known(device)?;
                    let old = known.shape.zones.get(zone as usize).ok_or(NOT_THERE)?;
                    let others = known.shape.lights.saturating_sub(old.lights);
                    let fits = old.fewest < old.most && (old.fewest..=old.most).contains(&lights);
                    if !fits || others.saturating_add(lights) > MOST_LIGHTS as u32 {
                        return Err(WRONG_COUNT);
                    }
                    self.takes_colours(known)?;
                    sized = Some(device);
                }
                // Take our colours from now on. That alone never lets colours pass: when a mode was on that saves, OpenRGB
                // has to say first that another one is on now.
                DIRECT_MODE if colours && size == 0 => {
                    let known = self.known(device)?;
                    self.may_change(known)?;
                    let stays = known.shape.saves && self.speaks < REALLY_SWITCHES;
                    if known.shape.direct == Direct::Saves || stays {
                        return Err(SAVES);
                    }
                }
                _ => return Err(NOT_LISTED),
            }
            bytes = &rest[size..];
        }
        self.counting |= counting;
        self.asked.extend(asked);
        if let Some(device) = sized {
            // Also a question from before that: its answer may still have the old number.
            self.asked.remove(&device);
            self.devices.remove(&device);
        }
        Ok(())
    }

    /// What a message says about a connector, if it is one and we know the device. It doesn't say that it may pass.
    pub fn resize(&self, message: &[u8]) -> Option<Resize> {
        if message.len() != HEADER + 8 || number(message, 8) != Some(CONNECTOR) {
            return None;
        }
        let shape = &self.devices.get(&number(message, 4)?)?.shape;
        let (zone, lights) = (number(message, HEADER)?, number(message, HEADER + 4)?);
        let old = shape.zones.get(zone as usize)?;
        let most = old.most.min(u16::MAX.into());
        Some(Resize { zone, lights, before: old.lights, most, others: shape.lights.saturating_sub(old.lights) })
    }

    fn known(&self, device: u32) -> Result<&Known, &'static str> {
        self.devices.get(&device).ok_or(NOT_THERE)
    }

    /// Whether anything that changes a light may go to this device now.
    fn may_change(&self, known: &Known) -> Result<(), &'static str> {
        if known.shape.kind == MEMORY && !self.memory_too {
            return Err(SPARED);
        }
        if known.shape.keeps {
            return Err(KEEPS);
        }
        if known.version < SAYS_WHAT_IT_SAVES {
            return Err(TOO_OLD);
        }
        if known.shape.could_save && known.heard.elapsed() > COUNTS_FOR { Err(UNSURE) } else { Ok(()) }
    }

    fn takes_colours(&self, known: &Known) -> Result<(), &'static str> {
        self.may_change(known)?;
        if known.shape.saves { Err(SAVES) } else { Ok(()) }
    }

    /// What came back, in pieces of any size. True: OpenRGB said that its list changed. After an error the connection is
    /// of no use.
    pub fn incoming(&mut self, mut bytes: &[u8]) -> Result<bool, &'static str> {
        let mut changed = false;
        loop {
            let skipped = self.skip.min(bytes.len());
            (self.skip, bytes) = (self.skip - skipped, &bytes[skipped..]);
            let head = HEADER.saturating_sub(self.buffer.len()).min(bytes.len());
            self.buffer.extend(&bytes[..head]);
            bytes = &bytes[head..];
            if self.buffer.len() < HEADER {
                return Ok(changed);
            }
            let field = |at: usize| number(&self.buffer, at).unwrap_or_default();
            let (device, kind, size) = (field(4), field(8), field(12) as usize);
            if !self.buffer.starts_with(MAGIC) || size > LONGEST_MESSAGE {
                return Err(UNREADABLE);
            }
            let wanted = match kind {
                COUNT => self.counting,
                DESCRIBE => self.asked.contains_key(&device),
                VERSION => true,
                _ => false,
            };
            if !wanted {
                if kind == LIST_CHANGED {
                    self.forget();
                    changed = true;
                }
                self.buffer.clear();
                self.skip = size;
                if bytes.is_empty() {
                    return Ok(changed);
                }
                continue;
            }
            // It grows with what is really there, not with the size it says.
            let more = (HEADER + size - self.buffer.len()).min(bytes.len());
            self.buffer.extend(&bytes[..more]);
            bytes = &bytes[more..];
            if self.buffer.len() < HEADER + size {
                return Ok(changed);
            }
            let whole = std::mem::take(&mut self.buffer);
            self.heard(kind, device, &whole[HEADER..]);
        }
    }

    fn heard(&mut self, kind: u32, device: u32, data: &[u8]) {
        let alone = number(data, 0).filter(|_| data.len() == 4);
        match kind {
            VERSION => self.speaks = alone.unwrap_or(0),
            COUNT => self.count = alone,
            _ => {
                let version = self.asked.get(&device).copied().unwrap_or(0).min(self.speaks);
                // One that can't be read counts as not there.
                match shape(data, version) {
                    Some(shape) => {
                        let heard = Instant::now();
                        self.devices.insert(device, Known { shape, version, heard });
                    }
                    None => drop(self.devices.remove(&device)),
                }
            }
        }
    }

    /// Its numbers may mean other devices now. An answer to an older question no longer counts.
    fn forget(&mut self) {
        self.counting = false;
        self.count = None;
        self.asked.clear();
        self.devices.clear();
    }
}

/// How many lights a message with colours is for. It says its own length, then `before` other bytes, then the count,
/// and four bytes for each light.
fn says(data: &[u8], before: usize) -> Result<u32, &'static str> {
    let count = data.get(4 + before..).and_then(|rest| rest.first_chunk()).map(|count| u16::from_le_bytes(*count));
    let count = usize::from(count.ok_or(NOT_LISTED)?);
    let fits = number(data, 0) == u32::try_from(data.len()).ok() && data.len() == 6 + before + 4 * count;
    if fits && count <= MOST_LIGHTS { Ok(count as u32) } else { Err(NOT_LISTED) }
}

/// Takes values off the front of a description, and never reads past its end.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn skip(&mut self, count: usize) -> Option<()> {
        self.0 = self.0.get(count..)?;
        Some(())
    }
    fn u16(&mut self) -> Option<u16> {
        let (value, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u16::from_le_bytes(*value))
    }
    fn u32(&mut self) -> Option<u32> {
        let value = number(self.0, 0)?;
        self.skip(4)?;
        Some(value)
    }
    /// A text, or anything else that says its length first.
    fn text(&mut self) -> Option<()> {
        self.name().map(drop)
    }
    /// A text without the zero at its end.
    fn name(&mut self) -> Option<&'a [u8]> {
        let length = self.u16()?;
        let all = self.0;
        let text = all.get(..length.into())?;
        self.0 = &all[text.len()..];
        text.split(|byte| *byte == 0).next()
    }
    fn colors(&mut self) -> Option<u16> {
        let count = self.u16()?;
        self.skip(4 * usize::from(count))?;
        Some(count)
    }
}

/// The zones, lights and modes in OpenRGB's description of a device. The rest is only stepped over.
fn shape(data: &[u8], version: u32) -> Option<Shape> {
    let mut b = Bytes(data);
    if usize::try_from(b.u32()?) != Ok(data.len()) || version > NEWEST {
        return None;
    }
    let kind = b.u32()?;
    // Name, maker, description, firmware, serial number, place. The oldest doesn't name a maker.
    b.text()?;
    let vendor = if version >= 1 { b.name()? } else { &[] };
    let description = b.name()?;
    for _ in 0..3 {
        b.text()?;
    }
    let keeps = saving::keeps(kind, vendor, description);
    let (count, active) = (b.u16()?, b.u32()?);
    // Which of the direct names each mode has, whether it takes colours of our own as it is set now, and whether it saves.
    let mut modes = Vec::new();
    for _ in 0..count {
        let name = b.name()?;
        let direct = DIRECT_NAMES.iter().position(|direct| *direct == name);
        b.skip(4)?; // the device's own number for it
        let saves = b.u32()? & SAVES_ITSELF != 0;
        // Speed, brightness, colours and direction. Three of these numbers are about brightness, which came with version 3.
        b.skip(if version >= 3 { 36 } else { 24 })?;
        let ours = matches!(b.u32()?, 1 | 2);
        b.colors()?;
        modes.push((direct, ours, saves));
    }
    let could_save = modes.iter().any(|(_, _, saves)| *saves);
    let saves = modes.get(active as usize).map_or(could_save, |(_, _, saves)| *saves);
    // OpenRGB takes the first mode that fits, by name first. It doesn't tell us which, so one that it should pass over
    // counts too if it saves.
    let mut fits = (0..DIRECT_NAMES.len()).flat_map(|name| modes.iter().filter(move |(direct, ..)| *direct == Some(name)));
    let direct = match fits.find(|(_, ours, saves)| *ours || *saves) {
        Some((_, _, true)) => Direct::Saves,
        Some(_) => Direct::Switches,
        None => Direct::Nothing,
    };
    // None of these counts makes room before the bytes are read.
    let zones = (0..b.u16()?)
        .map(|_| {
            b.text()?;
            b.skip(4)?; // kind
            let (fewest, most, lights) = (b.u32()?, b.u32()?, b.u32()?);
            b.text()?; // the grid
            Some(Zone { lights, fewest, most })
        })
        .collect::<Option<Vec<_>>>()?;
    for _ in 0..b.u16()? {
        b.text()?;
        b.skip(4)?;
    }
    let lights = b.colors()?.into();
    b.0.is_empty().then_some(Shape { kind, zones, lights, direct, saves, could_save, keeps })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn packet(device: u32, kind: u32, data: &[u8]) -> Vec<u8> {
        let fields = [device, kind, data.len() as u32].map(u32::to_le_bytes).concat();
        [MAGIC, &fields, data].concat()
    }

    fn message(kind: u32, size: usize) -> Vec<u8> {
        packet(0, kind, &vec![0; size])
    }

    /// A made-up device as version `version` describes it, with one mode, which takes our colours, and these zones.
    fn description(version: u32, zones: &[u32]) -> Vec<u8> {
        description_with(version, zones, &[("Direct", 0, 1)], 0)
    }

    /// The same with these modes (name, flags, colour choice) and the number of the one that is on.
    fn description_with(version: u32, zones: &[u32], modes: &[(&str, u32, u32)], active: u32) -> Vec<u8> {
        let text = |text: &str| [&(text.len() as u16 + 1).to_le_bytes()[..], text.as_bytes(), &[0]].concat();
        let mut b = 0u32.to_le_bytes().to_vec();
        let texts = if version >= 1 { 6 } else { 5 };
        for _ in 0..texts {
            b.extend(text("Pretend"));
        }
        b.extend((modes.len() as u16).to_le_bytes());
        b.extend(active.to_le_bytes());
        for (name, flags, choice) in modes {
            b.extend(text(name));
            b.extend([77, *flags].map(u32::to_le_bytes).concat());
            // Every bit set, so that a number read from the wrong place shows.
            b.extend(vec![0xFF; if version >= 3 { 36 } else { 24 }]);
            b.extend(choice.to_le_bytes());
            b.extend([1, 0, 9, 9, 9, 0]);
        }
        b.extend((zones.len() as u16).to_le_bytes());
        for lights in zones {
            b.extend(text("Connector"));
            b.extend([1, 0, *lights, *lights].map(u32::to_le_bytes).concat());
            b.extend([0, 0]);
        }
        let lights = zones.iter().sum::<u32>() as u16;
        b.extend(lights.to_le_bytes());
        for _ in 0..lights {
            b.extend(text("LED"));
            b.extend(0u32.to_le_bytes());
        }
        b.extend(lights.to_le_bytes());
        b.extend(vec![0; 4 * usize::from(lights)]);
        [&(b.len() as u32 + 4).to_le_bytes()[..], &b].concat()
    }

    /// `says` lights, with room for `real` ones. `zone` for one zone only.
    fn colours(device: u32, zone: Option<u32>, says: u16, real: usize) -> Vec<u8> {
        let mut data = zone.map(|zone| zone.to_le_bytes().to_vec()).unwrap_or_default();
        data.extend(says.to_le_bytes());
        data.extend(vec![0; 4 * real]);
        let data = [&(data.len() as u32 + 4).to_le_bytes()[..], &data].concat();
        packet(device, if zone.is_some() { ZONE_COLORS } else { COLORS }, &data)
    }

    fn for_zone(device: u32, zone: u32, lights: u16) -> Vec<u8> {
        colours(device, Some(zone), lights, lights.into())
    }

    fn for_device(device: u32, lights: u16) -> Vec<u8> {
        colours(device, None, lights, lights.into())
    }

    /// A guard that asked for and got these devices, each with its zones, in this version.
    fn knows(version: u32, devices: &[&[u32]]) -> OpenRgb {
        let mut guard = OpenRgb::default();
        guard.outgoing(&[packet(0, VERSION, &version.to_le_bytes()), packet(0, COUNT, &[])].concat(), false).unwrap();
        guard.incoming(&packet(0, VERSION, &6u32.to_le_bytes())).unwrap();
        guard.incoming(&packet(0, COUNT, &(devices.len() as u32).to_le_bytes())).unwrap();
        for (device, zones) in (0..).zip(devices) {
            guard.outgoing(&packet(device, DESCRIBE, &version.to_le_bytes()), false).unwrap();
            guard.incoming(&packet(device, DESCRIBE, &description(version, zones))).unwrap();
        }
        guard
    }

    #[test]
    fn only_listed_messages_pass() {
        // By number, everything that OpenRGB 1.1 knows and some it doesn't.
        let passes = |colours| -> Vec<u32> {
            let shapes = |kind| {
                let mut both = [for_device(0, 3), for_zone(0, 0, 3)];
                both.iter_mut().for_each(|m| m[8..12].copy_from_slice(&u32::to_le_bytes(kind)));
                let [device, zone] = both;
                [message(kind, 0), message(kind, 4), message(kind, 8), device, zone]
            };
            let passes = |m: Vec<u8>| knows(3, &[&[3]]).outgoing(&m, colours).is_ok();
            (0..2000).filter(|kind| shapes(*kind).into_iter().any(passes)).collect()
        };
        assert_eq!(passes(false), [0, 1, 40, 50]);
        assert_eq!(passes(true), [0, 1, 40, 50, 1000, 1050, 1051, 1100]);
        let mut guard = OpenRgb::default();
        assert_eq!(guard.outgoing(&[message(40, 4), message(50, 14), message(0, 0)].concat(), false), Ok(()));
        assert_eq!(guard.outgoing(&[], false), Ok(()));
        assert!(guard.outgoing(&packet(0, VERSION, &4u32.to_le_bytes()), false).is_err(), "can't read that");
        assert!(guard.outgoing(&packet(0, DESCRIBE, &4u32.to_le_bytes()), false).is_err());
    }

    #[test]
    fn colours_wait_for_the_answers() {
        let all = [for_device(0, 3), for_zone(0, 0, 3), message(DIRECT_MODE, 0)];
        let refused = |guard: &mut OpenRgb| all.iter().all(|m| guard.outgoing(m, true).is_err());
        let mut guard = OpenRgb::default();
        guard.incoming(&packet(0, VERSION, &6u32.to_le_bytes())).unwrap();
        assert!(refused(&mut guard));
        // An answer nobody asked for teaches nothing.
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[3]))).unwrap();
        assert!(refused(&mut guard));
        guard.outgoing(&packet(0, DESCRIBE, &3u32.to_le_bytes()), false).unwrap();
        assert!(refused(&mut guard), "asked, but not answered");
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[3]))).unwrap();
        assert!(all.iter().all(|m| guard.outgoing(m, true).is_ok()));
        // A description that is cut off, and then nothing is known about that device.
        let mut cut = description(3, &[3]);
        cut.pop();
        guard.incoming(&packet(0, DESCRIBE, &cut)).unwrap();
        assert!(refused(&mut guard));
    }

    #[test]
    fn a_message_has_to_fit_the_device() {
        for version in 0..=NEWEST {
            let mut guard = knows(version, &[&[2, 48, 0], &[5]]);
            for fine in [for_device(0, 50), for_zone(0, 1, 48), for_zone(0, 2, 0), for_device(1, 5), for_zone(1, 0, 5)] {
                // The older ones don't say what a device saves.
                let expected = if version < 3 { Err(TOO_OLD) } else { Ok(()) };
                assert_eq!(guard.outgoing(&fine, true), expected, "version {version}");
            }
            for wrong in [for_device(0, 49), for_device(0, 51), for_zone(0, 1, 47), for_zone(1, 0, 6), for_device(1, 50)] {
                assert_eq!(guard.outgoing(&wrong, true), Err(WRONG_LIGHTS), "version {version}");
            }
            let described = packet(2, DESCRIBE, &version.to_le_bytes());
            for missing in [for_device(2, 5), for_zone(0, 3, 0), for_zone(1, 1, 5), packet(2, DIRECT_MODE, &[]), described] {
                assert_eq!(guard.outgoing(&missing, true), Err(NOT_THERE), "version {version}");
            }
        }
    }

    #[test]
    fn nothing_is_sent_that_a_device_would_save() {
        const S: u32 = SAVES_ITSELF;
        let expected = |passes: bool| if passes { Ok(()) } else { Err(SAVES) };
        // The modes, the one that is on, and then: whether colours pass, and "take our colours".
        for (modes, active, colours, direct) in [
            (&[("Direct", 0, 1), ("Static", S, 1)][..], 0, true, true),
            (&[("Breathing", S, 2), ("Direct", !S, 1)], 0, false, true),
            (&[("Static", S, 1), ("Custom", 0, 2)], 1, true, true),
            (&[("Direct", S, 1), ("Custom", 0, 1)], 1, true, false),
            (&[("Direct", 0, 0), ("Static", S, 0)], 1, false, false),
            // No such mode, so OpenRGB leaves on what is on.
            (&[("Breathing", S, 1), ("Direct", 0, 0)], 0, false, true),
            (&[("direct", S, 1), ("Wave", 0, 1)], 1, true, true),
            // Nobody knows which one is on.
            (&[("Wave", 0, 1), ("Breathing", S, 1)], u32::MAX, false, true),
        ] {
            let mut guard = knows(3, &[&[2, 1]]);
            guard.incoming(&packet(0, DESCRIBE, &description_with(3, &[2, 1], modes, active))).unwrap();
            let switch = packet(0, DIRECT_MODE, &[]);
            // That OpenRGB was told to switch proves nothing, so what comes after it changes nothing.
            for (message, passes) in [
                (for_device(0, 3), colours),
                (switch.clone(), direct),
                (for_device(0, 3), colours),
                (for_zone(0, 0, 2), colours),
                ([&switch[..], &for_device(0, 3)].concat(), direct && colours),
            ] {
                assert_eq!(guard.outgoing(&message, true), expected(passes), "{modes:?}");
            }
            // OpenRGB says itself that another one is on now.
            let other = modes.iter().position(|(_, flags, _)| flags & S == 0).filter(|_| direct);
            if let Some(other) = other {
                guard.incoming(&packet(0, DESCRIBE, &description_with(3, &[2, 1], modes, other as u32))).unwrap();
                assert_eq!(guard.outgoing(&for_device(0, 3), true), Ok(()), "{modes:?}");
            }
        }
    }

    #[test]
    fn an_older_openrgb_does_not_switch_the_device_itself() {
        for (speaks, saves, expected) in [(5, true, Err(SAVES)), (5, false, Ok(())), (6, true, Ok(()))] {
            let mut guard = knows(3, &[&[3]]);
            guard.incoming(&packet(0, VERSION, &u32::to_le_bytes(speaks))).unwrap();
            let modes = [("Breathing", SAVES_ITSELF, 1), ("Direct", 0, 1)];
            let described = description_with(3, &[3], &modes, u32::from(!saves));
            guard.incoming(&packet(0, DESCRIBE, &described)).unwrap();
            assert_eq!(guard.outgoing(&packet(0, DIRECT_MODE, &[]), true), expected, "version {speaks}");
        }
    }

    /// Somebody can switch the device to a mode that saves, and nobody says so.
    #[test]
    fn what_a_device_said_counts_only_for_a_while() {
        let described = |saving: u32| description_with(3, &[3], &[("Direct", 0, 1), ("Breathing", saving, 1)], 0);
        let all = [for_device(0, 3), for_zone(0, 0, 3), packet(0, DIRECT_MODE, &[])];
        for (saving, later) in [(SAVES_ITSELF, Err(UNSURE)), (0, Ok(()))] {
            let mut guard = knows(3, &[&[3]]);
            guard.incoming(&packet(0, DESCRIBE, &described(saving))).unwrap();
            assert!(all.iter().all(|m| guard.outgoing(m, true).is_ok()));
            let known = guard.devices.get_mut(&0).unwrap();
            known.heard = known.heard.checked_sub(COUNTS_FOR + Duration::from_millis(1)).unwrap();
            assert!(all.iter().all(|m| guard.outgoing(m, true) == later));
            guard.incoming(&packet(0, DESCRIBE, &described(saving))).unwrap();
            assert!(all.iter().all(|m| guard.outgoing(m, true).is_ok()), "it was asked again");
        }
    }

    fn connector(device: u32, zone: u32, lights: u32) -> Vec<u8> {
        packet(device, CONNECTOR, &[zone, lights].map(u32::to_le_bytes).concat())
    }

    #[test]
    fn a_connector_takes_a_number_and_then_nothing_is_known() {
        // Each of these zones is a connector for 0 to 48 lights.
        let mut guard = knows(3, &[&[2, 48], &[5]]);
        let good = connector(0, 1, 36);
        assert_eq!(guard.resize(&good), Some(Resize { zone: 1, lights: 36, before: 48, most: 48, others: 2 }));
        let [mut longer, mut other_size] = [good.clone(), good.clone()];
        longer.push(0);
        other_size[12] = 9;
        for bad in [
            [good.clone(), for_device(0, 50)].concat(),
            [message(0, 0), good.clone()].concat(),
            [good.clone(), good.clone()].concat(),
            good[..23].to_vec(),
            longer,
            other_size,
        ] {
            assert!(guard.outgoing(&bad, true).is_err(), "{bad:?}");
        }
        for (wrong, why) in [
            (connector(0, 1, 49), WRONG_COUNT),
            (connector(0, 2, 1), NOT_THERE),
            (connector(2, 0, 1), NOT_THERE),
            (connector(1, 0, u32::MAX), WRONG_COUNT),
        ] {
            assert_eq!(guard.outgoing(&wrong, true), Err(why));
        }
        assert_eq!(guard.outgoing(&good, false), Err(NOT_LISTED), "somebody else has the lights");
        assert_eq!(guard.outgoing(&for_device(0, 50), true), Ok(()), "none of that changed anything");

        // A question from before that is answered late.
        guard.outgoing(&packet(0, DESCRIBE, &3u32.to_le_bytes()), true).unwrap();
        assert_eq!(guard.outgoing(&good, true), Ok(()));
        for lights in [38, 50] {
            assert_eq!(guard.outgoing(&for_device(0, lights), true), Err(NOT_THERE));
        }
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[2, 48]))).unwrap();
        assert_eq!(guard.outgoing(&for_device(0, 50), true), Err(NOT_THERE));
        assert_eq!(guard.outgoing(&for_device(1, 5), true), Ok(()), "the others are still known");
        guard.outgoing(&packet(0, DESCRIBE, &3u32.to_le_bytes()), true).unwrap();
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[2, 36]))).unwrap();
        assert_eq!(guard.outgoing(&for_device(0, 38), true), Ok(()));
    }

    /// OpenRGB writes the lights of the device again, so the same rules hold as for colours.
    #[test]
    fn a_connector_follows_the_rules_for_colours() {
        let mut memory = description(3, &[3]);
        memory[4..8].copy_from_slice(&MEMORY.to_le_bytes());
        let saves = description_with(3, &[3], &[("Breathing", SAVES_ITSELF, 1), ("Direct", 0, 1)], 0);
        let mut old = knows(2, &[&[3]]);
        assert_eq!(old.outgoing(&connector(0, 0, 1), true), Err(TOO_OLD));
        for (described, why) in [(memory, SPARED), (saves, SAVES)] {
            let mut guard = knows(3, &[&[3]]);
            guard.incoming(&packet(0, DESCRIBE, &described)).unwrap();
            assert_eq!(guard.outgoing(&connector(0, 0, 1), true), Err(why));
        }
        // More than a device may have, and lights that nobody can change the number of.
        let mut full = knows(3, &[&[1000, 24]]);
        full.devices.get_mut(&0).unwrap().shape.zones[1].most = 48;
        assert_eq!(full.outgoing(&connector(0, 1, 25), true), Err(WRONG_COUNT));
        full.devices.get_mut(&0).unwrap().shape.zones[1].fewest = 48;
        assert_eq!(full.outgoing(&connector(0, 1, 48), true), Err(WRONG_COUNT));
    }

    #[test]
    fn the_memory_is_only_asked() {
        let mut memory = description(3, &[3]);
        memory[4..8].copy_from_slice(&MEMORY.to_le_bytes());
        let mut guard = knows(3, &[&[3], &[3]]);
        guard.incoming(&packet(1, DESCRIBE, &memory)).unwrap();
        let all = |device| [for_device(device, 3), for_zone(device, 0, 3), packet(device, DIRECT_MODE, &[])];
        assert!(all(0).iter().all(|m| guard.outgoing(m, true).is_ok()));
        assert!(all(1).iter().all(|m| guard.outgoing(m, true) == Err(SPARED)));
        assert_eq!(guard.outgoing(&packet(1, DESCRIBE, &3u32.to_le_bytes()), true), Ok(()));
        guard.memory_too = true;
        assert!(all(1).iter().all(|m| guard.outgoing(m, true).is_ok()));
    }

    /// A device of this kind with these words about it, three lights and a mode that takes our colours.
    fn called(kind: u32, name: &str, vendor: &str, description: &str) -> Vec<u8> {
        let text = |text: &str| [&(text.len() as u16 + 1).to_le_bytes()[..], text.as_bytes(), &[0]].concat();
        let plain = self::description(3, &[3]);
        // Its length and kind come first, then the six texts, each "Pretend".
        let rest = &plain[8 + 6 * text("Pretend").len()..];
        let words = [name, vendor, description, "Pretend", "Pretend", "Pretend"].map(text).concat();
        let body = [&kind.to_le_bytes()[..], &words, rest].concat();
        [&(body.len() as u32 + 4).to_le_bytes()[..], &body].concat()
    }

    /// Every message that changes a light of such a device.
    fn changes() -> [Vec<u8>; 4] {
        [for_device(0, 3), for_zone(0, 0, 3), packet(0, DIRECT_MODE, &[]), connector(0, 0, 3)]
    }

    /// What the guard says to each of them, each time on a new connection.
    fn answers_to(described: &[u8], memory_too: bool) -> [Result<(), &'static str>; 4] {
        changes().map(|message| {
            let mut guard = knows(3, &[&[3]]);
            guard.memory_too = memory_too;
            guard.incoming(&packet(0, DESCRIBE, described)).unwrap();
            guard.outgoing(&message, true)
        })
    }

    #[test]
    fn a_device_on_the_list_is_only_asked() {
        let listed = called(0, "Pretend board", "ASRock", "ASRock Polychrome USB Device");
        assert_eq!(answers_to(&listed, false), [Err(KEEPS); 4]);
        let board = called(0, "Pretend board", "ASUS", "ASUS Aura USB Mainboard Device");
        assert_eq!(answers_to(&board, false), [Ok(()); 4]);
        let card = called(2, "ASRock Radeon RX 9070 XT Taichi 16GB OC", "ASRock", "ASRock GPU RGB Controller");
        assert_eq!(answers_to(&card, false), [Ok(()); 4]);
        // Also a stick of memory that had its test.
        let memory = called(MEMORY, "Pretend memory", "Corsair", "Corsair Vengeance RGB Device");
        assert_eq!(answers_to(&memory, false), [Err(SPARED); 4]);
        assert_eq!(answers_to(&memory, true), [Err(KEEPS); 4]);
    }

    #[test]
    fn colours_have_the_size_they_say() {
        let mut guard = knows(3, &[&[3], &[1024]]);
        assert_eq!(guard.outgoing(&for_device(1, 1024), true), Ok(()));
        let mut wrong_length = for_device(0, 3);
        wrong_length[16] += 1;
        let short_zone = packet(0, ZONE_COLORS, &[6, 0, 0, 0, 0, 0]);
        for bad in [
            colours(0, None, 4, 3),
            colours(0, None, 2, 3),
            colours(0, None, 1025, 1025),
            wrong_length,
            message(COLORS, 0),
            message(ZONE_COLORS, 6),
            short_zone,
            message(DIRECT_MODE, 1),
        ] {
            assert!(guard.outgoing(&bad, true).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nothing_hides_behind_a_good_message() {
        let good = message(0, 0);
        for bad in [message(1000, 8), message(0, 4), message(50, 65), good[..15].to_vec(), b"GET / HTTP/1.1\r\n".to_vec()] {
            assert!(knows(3, &[&[3]]).outgoing(&[good.clone(), bad].concat(), true).is_err());
        }
        let mut short = message(1, 4);
        short.pop();
        assert!(OpenRgb::default().outgoing(&short, true).is_err(), "the rest of it could be anything");
        // A batch that is refused asks nothing, so its answer teaches nothing.
        let mut guard = OpenRgb::default();
        assert!(guard.outgoing(&[packet(0, DESCRIBE, &[]), message(1000, 0)].concat(), true).is_err());
        guard.incoming(&packet(0, DESCRIBE, &description(0, &[3]))).unwrap();
        assert!(guard.outgoing(&for_device(0, 3), true).is_err());
    }

    #[test]
    fn a_changed_list_forgets_everything() {
        let changed = packet(0, LIST_CHANGED, &[]);
        let mut guard = knows(3, &[&[3]]);
        assert_eq!(guard.incoming(&changed[..15]), Ok(false));
        assert_eq!(guard.incoming(&changed[15..]), Ok(true));
        assert_eq!(guard.outgoing(&for_device(0, 3), true), Err(NOT_THERE));
        // The answer to a question from before the change comes late.
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[3]))).unwrap();
        assert_eq!(guard.outgoing(&for_device(0, 3), true), Err(NOT_THERE));
        guard.outgoing(&packet(0, DESCRIBE, &3u32.to_le_bytes()), false).unwrap();
        guard.incoming(&packet(0, DESCRIBE, &description(3, &[4]))).unwrap();
        assert_eq!(guard.outgoing(&for_device(0, 4), true), Ok(()));
    }

    #[test]
    fn answers_may_come_in_pieces() {
        let questions = [packet(0, VERSION, &3u32.to_le_bytes()), packet(0, DESCRIBE, &3u32.to_le_bytes())].concat();
        let answers = [
            packet(0, VERSION, &6u32.to_le_bytes()),
            // Something newer, which isn't for us.
            packet(0, 150, &[7; 40]),
            packet(0, DESCRIBE, &description(3, &[2, 48])),
        ]
        .concat();
        for size in [1, 3, 16, 17, answers.len()] {
            let mut guard = OpenRgb::default();
            guard.outgoing(&questions, false).unwrap();
            answers.chunks(size).for_each(|piece| assert_eq!(guard.incoming(piece), Ok(false)));
            assert_eq!(guard.outgoing(&for_zone(0, 1, 48), true), Ok(()), "pieces of {size}");
        }
    }

    #[test]
    fn a_size_alone_makes_no_room() {
        let mut huge = packet(0, VERSION, &[]);
        huge[12..].copy_from_slice(&(LONGEST_MESSAGE as u32).to_le_bytes());
        let mut guard = OpenRgb::default();
        guard.incoming(&huge).unwrap();
        assert!(guard.buffer.capacity() < 1024);
        huge[12..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(OpenRgb::default().incoming(&huge), Err(UNREADABLE));
        assert_eq!(OpenRgb::default().incoming(b"HTTP/1.1 200 OK\r\n"), Err(UNREADABLE));
    }

    proptest! {
        /// A description that is damaged anywhere is read or refused, and nothing worse.
        #[test]
        fn damaged_descriptions_do_no_harm(version in 0..4u32, at in any::<prop::sample::Index>(), with in any::<u8>(), cut in any::<prop::sample::Index>()) {
            let mut data = description(version, &[2, 48]);
            let at = at.index(data.len());
            data[at] = with;
            let _ = shape(&data, version);
            data.truncate(cut.index(data.len()));
            prop_assert_eq!(shape(&data, version), None);
        }

        /// What a device says about itself can only take away: at most what a device that nobody knows gets.
        #[test]
        fn words_never_give_more(
            kind in 0..24u32,
            name in prop_oneof![".{0,40}", Just("ASRock Polychrome USB Device".to_owned())],
            vendor in prop_oneof![".{0,20}", "(ASRock|Corsair|Cooler Master|Logitech|MSI|Razer)"],
            description in prop_oneof![".{0,60}", "(ASRock Polychrome USB|Logitech Wireless Lightspeed|Corsair Vengeance RGB) Device"],
            memory_too in any::<bool>(),
        ) {
            let plain = answers_to(&called(kind, "Pretend", "Nobody", ""), memory_too);
            let said = answers_to(&called(kind, &name, &vendor, &description), memory_too);
            // The same answer, or a no from the list.
            for (said, plain) in said.into_iter().zip(plain) {
                prop_assert!(said == plain || said == Err(KEEPS), "{said:?} and {plain:?}");
            }
        }

        /// Whatever comes back, in whatever pieces.
        #[test]
        fn any_answer_does_no_harm(pieces in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..64), 0..16), kind in 0..200u32) {
            let mut guard = knows(3, &[&[3]]);
            let _ = guard.incoming(&packet(0, kind, &[])[..12]);
            for piece in pieces {
                if guard.incoming(&piece).is_err() {
                    break;
                }
            }
        }
    }

    fn long(start: &[u8]) -> Vec<u8> {
        let mut report = vec![LONG_REPORT];
        report.extend(start);
        report.resize(LONG, 0);
        report
    }

    /// A guard that knows where the DPI is: at 9.
    fn knows_dpi() -> Hidpp20 {
        let mut guard = Hidpp20::default();
        guard.outgoing(&long(&[1, 0, 0x01, 0x22, 0x02])).unwrap();
        assert!(guard.incoming(&long(&[1, 0, 0x01, 9])));
        guard
    }

    #[test]
    fn reading_passes_and_changing_does_not() {
        let mut guard = knows_dpi();
        for function in 0..16u8 {
            let sent = guard.outgoing(&long(&[1, 9, function << 4 | 3]));
            assert_eq!(sent.is_ok(), [1, 2, 5].contains(&function), "function {function}");
        }
    }

    #[test]
    fn dangerous_features_can_not_even_be_looked_for() {
        // Firmware, reset, hidden features, buttons, a spy on buttons, macros.
        for feature in [0x00C0u16, 0x00C2, 0x00C3, 0x00D0, 0x1802, 0x1E00, 0x1B04, 0x8110, 0x8010] {
            let [high, low] = feature.to_be_bytes();
            assert!(Hidpp20::default().outgoing(&long(&[1, 0, 0x01, high, low])).is_err(), "{feature:04X}");
        }
    }

    #[test]
    fn a_place_comes_from_the_mouse_and_only_for_that_mouse() {
        assert!(Hidpp20::default().outgoing(&long(&[1, 9, 0x51])).is_err(), "nobody asked where 9 is");
        let mut guard = knows_dpi();
        assert!(guard.outgoing(&long(&[2, 9, 0x51])).is_err(), "another mouse");
        assert!(!guard.incoming(&[SHORT_REPORT, 2, CONNECTION, 0, 0, 0, 0]));
        assert!(guard.outgoing(&long(&[1, 9, 0x51])).is_ok());
        assert!(!guard.incoming(&[SHORT_REPORT, 1, CONNECTION, 0, 0, 0, 0]));
        assert!(!guard.incoming(&long(&[1, 9, 0x51])), "the mouse that was asked is gone");
        assert!(guard.outgoing(&long(&[1, 9, 0x51])).is_err(), "maybe another mouse now");
    }

    #[test]
    fn only_the_answer_gets_through_and_only_once() {
        let mut guard = knows_dpi();
        let answer = long(&[1, 9, 0x51, 0, 6, 64]);
        assert!(!guard.incoming(&answer), "nobody asked yet");
        guard.outgoing(&long(&[1, 9, 0x51])).unwrap();
        // A button press, another program's answer, another mouse, and things of other lengths.
        for other in [long(&[1, 9, 0x00]), long(&[1, 9, 0x52]), long(&[2, 9, 0x51]), answer[..19].to_vec(), vec![], vec![0x11]] {
            assert!(!guard.incoming(&other), "{other:?}");
        }
        assert!(guard.incoming(&answer));
        assert!(!guard.incoming(&answer));
        for error in [&[SHORT_REPORT, 1, 0x8F, 9, 0x51, 9, 0][..], &long(&[1, 0xFF, 9, 0x51, 8])] {
            guard.outgoing(&long(&[1, 9, 0x51])).unwrap();
            assert!(guard.incoming(error), "{error:?}");
        }
    }

    #[test]
    fn the_second_look_differs_only_in_its_mark() {
        let first = long(&[1, 0, 0x0F, 0x22, 0x02]);
        let second = Hidpp20::second_look(&first).unwrap();
        assert_eq!((second[3], &second[4..]), (1, &first[4..]));
        assert_eq!(Hidpp20::second_look(&long(&[1, 0, 0x11])), None, "only for places");
    }

    proptest! {
        /// Whatever a plugin and a device say: only listed messages go out, and only what was asked for comes in.
        #[test]
        fn nothing_else_passes(steps in prop::collection::vec((any::<bool>(), 0..3u8, prop_oneof![0..12u8, any::<u8>()], any::<u8>(), any::<[u8; 2]>()), 1..60)) {
            let mut guard = Hidpp20::default();
            let mut open = false;
            for (ours, device, place, call, [a, b]) in steps {
                let report = long(&[device, place, call, a, b]);
                if ours {
                    let names_a_feature = place == ROOT && call >> 4 == 0;
                    open = guard.outgoing(&report).is_ok();
                    if open {
                        prop_assert!(call & 0xF != 0 && device != 0);
                        prop_assert!(!names_a_feature || READS.iter().any(|(id, _)| id.to_be_bytes() == [a, b]));
                        prop_assert!(place == ROOT || guard.places.contains_key(&(device, place)));
                        prop_assert!(call >> 4 != 6 && call >> 4 != 3, "no function that sets a value");
                    }
                } else if guard.incoming(&report) {
                    prop_assert!(open);
                    open = false;
                }
            }
        }
    }
}
