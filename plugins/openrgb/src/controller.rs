//! A device as OpenRGB describes it.

use std::ops::Range;

use crate::message::Reader;
use crate::{Error, MAX_VERSION};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// OpenRGB calls a device a controller. Texts come from the server unchanged, so they can hold anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controller {
    /// See [`kind_name`].
    pub kind: i32,
    pub name: String,
    /// Empty in protocol 0.
    pub vendor: String,
    pub description: String,
    pub firmware: String,
    pub serial: String,
    pub location: String,
    pub modes: Vec<Mode>,
    /// The place in `modes` of the mode that is on. `None` if OpenRGB names one that isn't there.
    pub active_mode: Option<usize>,
    pub zones: Vec<Zone>,
    pub leds: Vec<Led>,
    /// The colours OpenRGB last had. As many as [`Client::set_colors`](crate::Client::set_colors) takes.
    pub colors: Vec<Rgb>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Led {
    pub name: String,
    pub value: u32,
}

/// A group of lights, such as one connector on the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    /// 0 single, 1 in a line, 2 a grid. Newer servers have more.
    pub kind: i32,
    pub min: u32,
    pub max: u32,
    pub count: u32,
    pub matrix: Option<Matrix>,
}

/// Where the lights of a zone sit in a grid, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    pub height: u32,
    pub width: u32,
    /// The light in each cell, counted within the zone. Always `height * width` cells.
    pub cells: Vec<Option<u32>>,
}

/// An effect the device runs itself, or the mode in which we set every light.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode {
    pub name: String,
    pub(crate) value: i32,
    pub flags: u32,
    /// Slowest and fastest. The first can be the bigger number.
    pub speed: (u32, u32),
    /// Darkest and brightest. Both 0 before protocol 3.
    pub brightness: (u32, u32),
    /// Fewest and most colours in `settings.colors`.
    pub colors: (u32, u32),
    pub settings: ModeSettings,
}

/// The part of a mode that can be changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeSettings {
    pub speed: u32,
    /// 0 before protocol 3.
    pub brightness: u32,
    /// 0 left, 1 right, 2 up, 3 down, 4 horizontal, 5 vertical.
    pub direction: u32,
    /// 0 none, 1 each light its own, 2 the colours below, 3 random.
    pub color_mode: u32,
    pub colors: Vec<Rgb>,
}

const SAVES_ITSELF: u32 = 1 << 9;

impl Mode {
    /// The device writes to its own memory every time this mode is set or changed. We never use such a mode.
    pub fn saves_itself(&self) -> bool {
        self.flags & SAVES_ITSELF != 0
    }

    /// Keeps to what the device offers. A value that stays as it is always passes: some devices report one outside
    /// their own range.
    pub(crate) fn check(&self, new: &ModeSettings) -> Result<(), Error> {
        let now = &self.settings;
        let within = |value: u32, (a, b): (u32, u32)| (a.min(b)..=a.max(b)).contains(&value);
        let count = u32::try_from(new.colors.len()).map_err(|_| Error::TooLarge)?;
        for (fine, what) in [
            (new.speed == now.speed || within(new.speed, self.speed), "speed"),
            (new.brightness == now.brightness || within(new.brightness, self.brightness), "brightness"),
            (new.direction == now.direction || new.direction <= 5, "direction"),
            (new.color_mode == now.color_mode || new.color_mode <= 3, "colour choice"),
            (new.colors.len() == now.colors.len() || within(count, self.colors), "number of colours"),
        ] {
            if !fine {
                return Err(Error::WrongModeSetting(what));
            }
        }
        Ok(())
    }
}

impl Controller {
    /// Where the lights of a zone sit in `leds` and `colors`. `None` if OpenRGB promised more lights than it listed.
    pub fn zone_lights(&self, zone: usize) -> Option<Range<usize>> {
        let mut start = 0usize;
        for before in self.zones.get(..zone)? {
            start = start.checked_add(before.count.try_into().ok()?)?;
        }
        let end = start.checked_add(self.zones.get(zone)?.count.try_into().ok()?)?;
        (end <= self.colors.len()).then_some(start..end)
    }

    /// The mode OpenRGB picks when we ask for direct colours: "Direct", else "Custom", else "Static", and only one that
    /// is set to colours of our own right now. What its flags say it could do doesn't count. `Ok(None)` if there is none.
    /// OpenRGB doesn't tell us its pick, so one it should pass over is refused too if it saves.
    pub(crate) fn direct_mode(&self) -> Result<Option<usize>, Error> {
        for name in ["Direct", "Custom", "Static"] {
            for (index, mode) in self.modes.iter().enumerate().filter(|(_, mode)| mode.name == name) {
                if mode.saves_itself() {
                    return Err(Error::SavesToDevice);
                }
                if matches!(mode.settings.color_mode, 1 | 2) {
                    return Ok(Some(index));
                }
            }
        }
        Ok(None)
    }

    /// In a mode that saves by itself, new colours land in the device's memory as well.
    pub(crate) fn colors_are_saved(&self) -> bool {
        match self.active_mode.and_then(|index| self.modes.get(index)) {
            Some(mode) => mode.saves_itself(),
            None => self.modes.iter().any(Mode::saves_itself),
        }
    }

    /// Whether this is the same device with the same lights. What changes while it is in use doesn't count.
    pub(crate) fn is_same_as(&self, other: &Self) -> bool {
        let fixed = |d: &Self| {
            let mut d = d.clone();
            d.active_mode = None;
            d.colors.fill(Rgb::default());
            d.modes.iter_mut().for_each(|mode| mode.settings = ModeSettings::default());
            d
        };
        fixed(self) == fixed(other)
    }

    /// Reads the answer to "describe this device". `version` is the one we asked with.
    pub(crate) fn read(data: &[u8], version: u32) -> Result<Self, Error> {
        debug_assert!(version <= MAX_VERSION);
        let mut r = Reader(data);
        if usize::try_from(r.u32()?) != Ok(data.len()) {
            return Err(Error::Malformed("its size field is wrong"));
        }
        let kind = r.i32()?;
        let name = r.text()?;
        let vendor = if version >= 1 { r.text()? } else { String::new() };
        let (description, firmware, serial, location) = (r.text()?, r.text()?, r.text()?, r.text()?);
        // The active mode sits between the number of modes and the modes.
        let (count, active) = (r.u16()?, r.i32()?);
        let modes = (0..count).map(|_| mode(&mut r, version)).collect::<Result<Vec<_>, _>>()?;
        let active_mode = usize::try_from(active).ok().filter(|&index| index < modes.len());
        let zones = r.list(zone)?;
        let leds = r.list(|r| Ok(Led { name: r.text()?, value: r.u32()? }))?;
        let colors = r.colors()?;
        r.end()?;
        Ok(Self {
            kind,
            name,
            vendor,
            description,
            firmware,
            serial,
            location,
            modes,
            active_mode,
            zones,
            leds,
            colors,
        })
    }
}

fn mode(r: &mut Reader, version: u32) -> Result<Mode, Error> {
    let has_brightness = version >= 3;
    let (name, value, flags) = (r.text()?, r.i32()?, r.u32()?);
    let speed = (r.u32()?, r.u32()?);
    let brightness = if has_brightness { (r.u32()?, r.u32()?) } else { (0, 0) };
    let colors = (r.u32()?, r.u32()?);
    let settings = ModeSettings {
        speed: r.u32()?,
        brightness: if has_brightness { r.u32()? } else { 0 },
        direction: r.u32()?,
        color_mode: r.u32()?,
        colors: r.colors()?,
    };
    Ok(Mode { name, value, flags, speed, brightness, colors, settings })
}

fn zone(r: &mut Reader) -> Result<Zone, Error> {
    let (name, kind, min, max, count) = (r.text()?, r.i32()?, r.u32()?, r.u32()?, r.u32()?);
    let length = r.u16()?;
    let map = r.take(length.into())?;
    let matrix = if map.is_empty() { None } else { Some(matrix(map, count)?) };
    Ok(Zone { name, kind, min, max, count, matrix })
}

fn matrix(map: &[u8], lights: u32) -> Result<Matrix, Error> {
    let mut r = Reader(map);
    let (height, width) = (r.u32()?, r.u32()?);
    if r.0.len() % 4 != 0 || u64::from(height) * u64::from(width) != (r.0.len() / 4) as u64 {
        return Err(Error::Malformed("a grid of the wrong size"));
    }
    let mut cells = Vec::with_capacity(r.0.len() / 4);
    while !r.0.is_empty() {
        cells.push(Some(r.u32()?).filter(|&light| light < lights)); // an empty cell is 0xFFFFFFFF
    }
    Ok(Matrix { height, width, cells })
}

/// The same names as today's app. OpenRGB moves "unknown" up when it adds a kind, so the numbers after 18 mean
/// different things in different versions.
pub fn kind_name(kind: i32) -> &'static str {
    const NAMES: [&str; 19] = [
        "Motherboard",
        "RAM",
        "GPU",
        "Cooler",
        "LED strip",
        "Keyboard",
        "Mouse",
        "Mousemat",
        "Headset",
        "Headset stand",
        "Gamepad",
        "Light",
        "Speaker",
        "Virtual",
        "Storage",
        "Case",
        "Microphone",
        "Accessory",
        "Keypad",
    ];
    usize::try_from(kind).ok().and_then(|kind| NAMES.get(kind)).unwrap_or(&"Other")
}
