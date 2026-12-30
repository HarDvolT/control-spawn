//! The messages we send. This list is complete on purpose: there is no way to build another kind.

use crate::controller::{Mode, Rgb};
use crate::{Error, MAX_MESSAGE};

pub const HEADER: usize = 16;
const MAGIC: &[u8; 4] = b"ORGB";

/// The kinds of message we use. "Save mode" (1102) isn't here, and must never be.
pub mod id {
    pub const DEVICE_COUNT: u32 = 0;
    pub const DEVICE_DATA: u32 = 1;
    pub const VERSION: u32 = 40;
    pub const CLIENT_NAME: u32 = 50;
    /// Only from the server.
    pub const LIST_CHANGED: u32 = 100;
    pub const RESIZE_ZONE: u32 = 1000;
    pub const SET_COLORS: u32 = 1050;
    pub const SET_ZONE_COLORS: u32 = 1051;
    pub const DIRECT_MODE: u32 = 1100;
    pub const SET_MODE: u32 = 1101;
}

pub struct Header {
    pub device: u32,
    pub id: u32,
    pub size: usize,
}

/// Reads the header at the start of `bytes`, or `None` if it isn't all there yet.
pub fn header(bytes: &[u8]) -> Result<Option<Header>, Error> {
    let Some((head, _)) = bytes.split_first_chunk::<HEADER>() else { return Ok(None) };
    let (magic, fields) = head.split_at(4);
    if magic != MAGIC {
        return Err(Error::NotOpenRgb);
    }
    let mut fields = Reader(fields);
    let (device, id, size) = (fields.u32()?, fields.u32()?, fields.u32()?);
    match usize::try_from(size) {
        Ok(size) if size <= MAX_MESSAGE => Ok(Some(Header { device, id, size })),
        _ => Err(Error::TooLarge),
    }
}

fn message(device: u32, id: u32, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + data.len());
    bytes.extend(MAGIC);
    for field in [device, id, data.len() as u32] {
        bytes.extend(field.to_le_bytes());
    }
    bytes.extend(data);
    bytes
}

/// Data that starts with its own length, that length included.
fn sized(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32 + 4).to_le_bytes(), data].concat()
}

pub fn version(newest: u32) -> Vec<u8> {
    message(0, id::VERSION, &newest.to_le_bytes())
}

pub fn client_name() -> Vec<u8> {
    message(0, id::CLIENT_NAME, b"Control Spawn\0")
}

pub fn device_count() -> Vec<u8> {
    message(0, id::DEVICE_COUNT, &[])
}

pub fn device_data(device: u32, version: u32) -> Vec<u8> {
    // Protocol 0 doesn't know the version field.
    let data = version.to_le_bytes();
    message(device, id::DEVICE_DATA, if version == 0 { &[] } else { &data })
}

/// Asks OpenRGB to choose the mode in which it sets every light itself.
pub fn direct_mode(device: u32) -> Vec<u8> {
    message(device, id::DIRECT_MODE, &[])
}

pub fn set_colors(device: u32, colors: &[Rgb]) -> Result<Vec<u8>, Error> {
    let mut data = Vec::with_capacity(2 + 4 * colors.len());
    put_colors(&mut data, colors)?;
    Ok(message(device, id::SET_COLORS, &sized(&data)))
}

/// OpenRGB then writes only this zone to the device, not every zone.
pub fn set_zone_colors(device: u32, zone: u32, colors: &[Rgb]) -> Result<Vec<u8>, Error> {
    let mut data = zone.to_le_bytes().to_vec();
    put_colors(&mut data, colors)?;
    Ok(message(device, id::SET_ZONE_COLORS, &sized(&data)))
}

pub fn resize_zone(device: u32, zone: u32, lights: u32) -> Vec<u8> {
    message(device, id::RESIZE_ZONE, &[zone.to_le_bytes(), lights.to_le_bytes()].concat())
}

pub fn set_mode(device: u32, index: u32, mode: &Mode, version: u32) -> Result<Vec<u8>, Error> {
    let mut data = index.to_le_bytes().to_vec();
    let name = mode.name.as_bytes();
    data.extend(u16::try_from(name.len() + 1).map_err(|_| Error::TooLarge)?.to_le_bytes());
    data.extend(name);
    data.push(0);
    data.extend(mode.value.to_le_bytes());
    let (new, brightness) = (&mode.settings, version >= 3);
    put(&mut data, &[mode.flags, mode.speed.0, mode.speed.1]);
    if brightness {
        put(&mut data, &[mode.brightness.0, mode.brightness.1]);
    }
    put(&mut data, &[mode.colors.0, mode.colors.1, new.speed]);
    if brightness {
        put(&mut data, &[new.brightness]);
    }
    put(&mut data, &[new.direction, new.color_mode]);
    put_colors(&mut data, &new.colors)?;
    Ok(message(device, id::SET_MODE, &sized(&data)))
}

fn put(data: &mut Vec<u8>, values: &[u32]) {
    data.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn put_colors(data: &mut Vec<u8>, colors: &[Rgb]) -> Result<(), Error> {
    data.extend(u16::try_from(colors.len()).map_err(|_| Error::TooLarge)?.to_le_bytes());
    data.extend(colors.iter().flat_map(|color| [color.r, color.g, color.b, 0]));
    Ok(())
}

/// Takes values off the front of a message and never reads past its end.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(Error::Malformed("it is cut off"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (taken, rest) = self.0.split_first_chunk().ok_or(Error::Malformed("it is cut off"))?;
        self.0 = rest;
        Ok(*taken)
    }

    pub fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn i32(&mut self) -> Result<i32, Error> {
        self.array().map(i32::from_le_bytes)
    }

    pub fn text(&mut self) -> Result<String, Error> {
        let length = self.u16()?;
        match self.take(length.into())?.split_last() {
            Some((0, text)) => Ok(String::from_utf8_lossy(text).into_owned()),
            _ => Err(Error::Malformed("a text without its end mark")),
        }
    }

    pub fn colors(&mut self) -> Result<Vec<Rgb>, Error> {
        self.list(|reader| reader.array().map(|[r, g, b, _]| Rgb { r, g, b }))
    }

    /// A count and then that many items. Memory grows with the bytes that are really there, not with the count.
    pub fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Result<T, Error>) -> Result<Vec<T>, Error> {
        let count = self.u16()?;
        (0..count).map(|_| item(self)).collect()
    }

    pub fn end(&self) -> Result<(), Error> {
        if self.0.is_empty() { Ok(()) } else { Err(Error::Malformed("it is longer than it should be")) }
    }
}
