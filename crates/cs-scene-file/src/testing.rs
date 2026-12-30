//! Made-up cases for the tests: files in memory, tiny pictures and hand-built zips.

use std::io;

use crate::files::{Entry, EntryKind, Files};

/// The two examples of docs/rust/other-pcs.md.
pub const DRAWN: &str = r#"{
  "schema": 1, "id": "glass-tower", "name": "Glass front", "kind": "drawn", "author": "Control Spawn", "licence": "CC-BY-4.0",
  "size": [2160, 1560],
  "choices": { "colour": ["black", "white"], "cooler": ["water", "air"] },
  "looks": [ {
    "when": { "colour": "black", "cooler": "water" }, "base": "black-water/base.png",
    "layers": [ { "follows": "fans.front", "mask": "black-water/front.png", "leds": "black-water/front-leds.png" },
                { "follows": "cooler", "mask": "black-water/pump.png" } ] } ],
  "labels": [ { "part": "gpu", "at": [0.58, 0.61] } ]
}"#;

pub const PHOTO: &str = r#"{ "schema": 1, "id": "my-photo", "name": "My PC", "kind": "photo", "size": [2160, 1560], "base": "photo.png", "darken": 0.66,
  "marks": [ { "shape": "ring", "at": [0.77, 0.17], "size": [0.021, 0.058], "turn": 0, "follows": "fans.front", "leds": 12, "first": 0 },
             { "shape": "strip", "at": [0.66, 0.27], "size": [0.007, 0.068], "turn": 0, "follows": "memory" } ] }"#;

/// A PNG with a right frame. Its picture data and checksums are empty, which nothing here reads.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    png_with(width, height, 8, 2, &[])
}

/// The same with a bit depth, a colour type and more chunks, empty ones, before the picture data.
pub fn png_with(width: u32, height: u32, depth: u8, colour: u8, more: &[&[u8; 4]]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[depth, colour, 0, 0, 0]].concat();
    let more = more.iter().map(|kind| (*kind, Vec::new()));
    let chunks = [(b"IHDR", header)].into_iter().chain(more).chain([(b"IDAT", vec![0]), (b"IEND", Vec::new())]);
    for (kind, body) in chunks {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(&body);
        out.extend_from_slice(&[0; 4]);
    }
    out
}

pub fn jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 8, 8];
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[1, 0xFF, 0xDA, 0, 2, 0, 0xFF, 0xD9]);
    out
}

struct One {
    entry: Entry,
    data: Vec<u8>,
}

/// A case folder in memory.
pub struct Mem {
    list: Vec<One>,
    pub reads: usize,
}

impl Mem {
    pub fn new(files: &[(&str, &[u8])]) -> Mem {
        let mut mem = Mem { list: Vec::new(), reads: 0 };
        for (path, data) in files {
            mem.add(path, data);
        }
        mem
    }

    pub fn add(&mut self, path: &str, data: &[u8]) {
        let entry = Entry { path: path.to_owned(), kind: EntryKind::File, size: data.len() as u64 };
        self.list.push(One { entry, data: data.to_vec() });
    }

    pub fn folder(&mut self, path: &str) {
        let entry = Entry { path: path.to_owned(), kind: EntryKind::Folder, size: 0 };
        self.list.push(One { entry, data: Vec::new() });
    }

    pub fn remove(&mut self, path: &str) {
        self.list.retain(|one| one.entry.path != path);
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        for one in self.list.iter_mut().filter(|one| one.entry.path == from) {
            one.entry.path = to.to_owned();
        }
    }

    /// Lists a file as another size than it is.
    pub fn claim(&mut self, path: &str, size: u64) {
        for one in self.list.iter_mut().filter(|one| one.entry.path == path) {
            one.entry.size = size;
        }
    }

    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        self.list.iter().map(|one| (one.entry.path.clone(), one.data.clone())).collect()
    }

    pub fn zipped(&self) -> Vec<Zipped> {
        self.list.iter().map(|one| Zipped::file(&one.entry.path, &one.data)).collect()
    }
}

impl Files for Mem {
    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        Ok(self.list.iter().map(|one| one.entry.clone()).collect())
    }

    fn read(&mut self, path: &str, _limit: u64) -> io::Result<Vec<u8>> {
        self.reads += 1;
        let found = self.list.iter().find(|one| one.entry.path == path);
        found.map(|one| one.data.clone()).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

/// The drawn case of the spec, with its four pictures.
pub fn drawn() -> Mem {
    let picture = png(16, 16);
    let mut mem = Mem::new(&[("scene.json", DRAWN.as_bytes())]);
    for name in ["base", "front", "front-leds", "pump"] {
        mem.add(&format!("black-water/{name}.png"), &picture);
    }
    mem
}

/// One stored file of a hand-built zip, with every part open to lying.
pub struct Zipped {
    pub name: String,
    pub local_name: Option<String>,
    pub data: Vec<u8>,
    pub crc: u32,
    pub size: Option<u32>,
    pub flags: u16,
    pub method: u16,
    pub attributes: u32,
    pub extra: Vec<u8>,
    /// The extra field before the data. `extra` is the one in the list.
    pub local_extra: Vec<u8>,
}

impl Zipped {
    pub fn file(name: &str, data: &[u8]) -> Zipped {
        Zipped {
            name: name.to_owned(),
            local_name: None,
            data: data.to_vec(),
            crc: crc(data),
            size: None,
            flags: 0,
            method: 0,
            attributes: 0,
            extra: Vec::new(),
            local_extra: Vec::new(),
        }
    }
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })
    })
}

fn put16(out: &mut Vec<u8>, numbers: &[u16]) {
    numbers.iter().for_each(|n| out.extend_from_slice(&n.to_le_bytes()));
}

fn put32(out: &mut Vec<u8>, numbers: &[u32]) {
    numbers.iter().for_each(|n| out.extend_from_slice(&n.to_le_bytes()));
}

pub fn zip_of(files: &[Zipped]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for file in files {
        let header = out.len() as u32;
        let packed = file.data.len() as u32;
        let size = file.size.unwrap_or(packed);
        let local_name = file.local_name.as_ref().unwrap_or(&file.name);
        out.extend_from_slice(b"PK\x03\x04");
        put16(&mut out, &[20, file.flags, file.method, 0, 0x21]);
        put32(&mut out, &[file.crc, packed, size]);
        put16(&mut out, &[local_name.len() as u16, file.local_extra.len() as u16]);
        out.extend_from_slice(local_name.as_bytes());
        out.extend_from_slice(&file.local_extra);
        out.extend_from_slice(&file.data);

        list.extend_from_slice(b"PK\x01\x02");
        put16(&mut list, &[0x0314, 20, file.flags, file.method, 0, 0x21]);
        put32(&mut list, &[file.crc, packed, size]);
        put16(&mut list, &[file.name.len() as u16, file.extra.len() as u16, 0, 0, 0]);
        put32(&mut list, &[file.attributes, header]);
        list.extend_from_slice(file.name.as_bytes());
        list.extend_from_slice(&file.extra);
    }
    let start = out.len() as u32;
    let count = files.len() as u16;
    out.extend_from_slice(&list);
    out.extend_from_slice(b"PK\x05\x06");
    put16(&mut out, &[0, 0, count, count]);
    put32(&mut out, &[list.len() as u32, start]);
    put16(&mut out, &[0]);
    out
}

pub fn good_zip() -> Vec<u8> {
    zip_of(&drawn().zipped())
}
