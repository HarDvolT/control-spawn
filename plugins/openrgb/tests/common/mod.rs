//! A pretend OpenRGB. All devices are made up. The bytes are put together here by hand, not by the code under test.
#![allow(dead_code)] // each test file uses its own part
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use openrgb::*;

pub const DIRECT: (&str, u32) = ("Direct", 1 << 5);
pub const SAVES: u32 = 1 << 9;

pub fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u32> = text.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16).unwrap()).collect();
    digits.chunks(2).map(|pair| (pair[0] * 16 + pair[1]) as u8).collect()
}

pub fn packet(device: u32, id: u32, data: &[u8]) -> Vec<u8> {
    [b"ORGB", &device.to_le_bytes(), &id.to_le_bytes(), &(data.len() as u32).to_le_bytes(), data].concat()
}

pub fn count(devices: u32) -> Vec<u8> {
    packet(0, 0, &devices.to_le_bytes())
}

pub fn speaks(version: u32) -> Vec<u8> {
    packet(0, 40, &version.to_le_bytes())
}

/// Splits what the client sent into (device, id, data).
pub fn split(mut bytes: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let field = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let mut packets = Vec::new();
    while !bytes.is_empty() {
        assert_eq!(&bytes[..4], b"ORGB");
        let end = 16 + field(bytes, 12) as usize;
        packets.push((field(bytes, 4), field(bytes, 8), bytes[16..end].to_vec()));
        bytes = &bytes[end..];
    }
    packets
}

pub fn ids(bytes: &[u8]) -> Vec<u32> {
    split(bytes).iter().map(|packet| packet.1).collect()
}

#[derive(Default)]
pub struct Bytes(pub Vec<u8>);

impl Bytes {
    pub fn u16(&mut self, value: u16) {
        self.0.extend(value.to_le_bytes());
    }
    pub fn u32s(&mut self, values: &[u32]) {
        values.iter().for_each(|value| self.0.extend(value.to_le_bytes()));
    }
    pub fn text(&mut self, text: &str) {
        self.u16(text.len() as u16 + 1);
        self.0.extend(text.as_bytes());
        self.0.push(0);
    }
    /// Puts the length in front, itself included.
    pub fn sized(self) -> Vec<u8> {
        [&(self.0.len() as u32 + 4).to_le_bytes()[..], &self.0].concat()
    }
}

/// A board (protocol 3) with these modes (name, flags) and zones (least, most, lights now). Every light is off.
pub fn board(modes: &[(&str, u32)], active: u32, zones: &[(u32, u32, u32)]) -> Vec<u8> {
    let modes: Vec<_> = modes.iter().map(|&(name, flags)| (name, flags, 1)).collect();
    board_in(&modes, active, zones)
}

/// The same, with the colour choice each mode is set to now (name, flags, colour mode).
pub fn board_in(modes: &[(&str, u32, u32)], active: u32, zones: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut b = Bytes::default();
    b.u32s(&[0]);
    ["Pretend board", "Nobody", "", "", "serial", "USB"].iter().for_each(|text| b.text(text));
    b.u16(modes.len() as u16);
    b.u32s(&[active]);
    for (name, flags, color_mode) in modes {
        b.text(name);
        // value, flags, speed 10 to 1, brightness 0 to 100, 1 to 2 colours, speed, brightness, direction, colour mode
        b.u32s(&[77, *flags, 10, 1, 0, 100, 1, 2, 5, 80, 0, *color_mode]);
        b.u16(1);
        b.u32s(&[0]);
    }
    b.u16(zones.len() as u16);
    for (min, max, count) in zones {
        b.text("Connector");
        b.u32s(&[1, *min, *max, *count]);
        b.u16(0);
    }
    let lights: u32 = zones.iter().map(|zone| zone.2).sum();
    b.u16(lights as u16);
    for light in 0..lights {
        b.text(&format!("LED {light}"));
        b.u32s(&[light]);
    }
    b.u16(lights as u16);
    b.u32s(&vec![0; lights as usize]);
    b.sized()
}

/// The same device as another kind, with another maker and description.
pub fn called(device: &[u8], kind: u32, vendor: &str, description: &str) -> Vec<u8> {
    // Its size and kind come first, then the texts, each with its length: name, maker, description.
    let after = |at: usize| at + 2 + usize::from(u16::from_le_bytes([device[at], device[at + 1]]));
    let (name, rest) = (8..after(8), after(after(after(8))));
    let mut b = Bytes::default();
    b.u32s(&[kind]);
    b.0.extend(&device[name]);
    b.text(vendor);
    b.text(description);
    b.0.extend(&device[rest..]);
    b.sized()
}

/// A client that has read these devices from a server of this version.
pub fn try_connected(version: u32, devices: &[Vec<u8>]) -> Result<Client, Error> {
    let mut client = Client::connect().0;
    let _ = client.receive(&speaks(version))?;
    let _ = client.receive(&count(devices.len() as u32))?;
    for (index, device) in (0..).zip(devices) {
        let _ = client.receive(&packet(index, 1, device))?;
    }
    Ok(client)
}

/// The same from the OpenRGB that today's app brings.
pub fn connected(devices: &[Vec<u8>]) -> Client {
    try_connected(6, devices).unwrap()
}

pub fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}
