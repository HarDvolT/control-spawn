//! The picture of a PC: `scene.json` and its pictures, from a case folder or a shared `.cscase` file.
//!
//! A shared file comes from a stranger. Everything is checked before it is handed on, and anything odd refuses the whole
//! file with a sentence that can be shown. The rules are in docs/rust/other-pcs.md, section 5.
//!
//! Nothing here opens a file, uses the network or draws. [`open_case`] takes the bytes of a `.cscase` file, and [`load`]
//! takes anything that implements [`Files`]. **Check the file's size with [`check_packed_size`] before reading it.**
//!
//! **For the caller that draws:** only the header of each picture is read here. Decode with your own limits, and remember
//! that many pictures of the largest size need gigabytes once decoded. Don't write a path from a case file to disk
//! without keeping it inside your own folder.

mod case;
mod files;
mod picture;
mod scene;
#[cfg(test)]
mod testing;

use std::collections::BTreeMap;

pub use case::CaseFile;
pub use files::{Entry, EntryKind, Files};
pub use picture::{Format, Picture};
pub use scene::{Kind, Label, Layer, Look, Mark, Role, Scene, Shape};

/// A `.cscase` file. "MB" is read as a million bytes, the smaller of the two meanings.
pub const MAX_PACKED: u64 = 30_000_000;
pub const MAX_UNPACKED: u64 = 150_000_000;
/// Files, `scene.json` included. Folders aren't files.
pub const MAX_FILES: usize = 40;
/// Files and folders, so a list of empty folders ends too.
pub const MAX_ENTRIES: usize = 80;
/// The longest side of a picture, and of the scene itself.
pub const MAX_SIDE: u32 = 4096;
/// Far more than a full scene needs.
pub const MAX_JSON: u64 = 256 * 1024;
/// The only schema this version knows.
pub const SCHEMA: u64 = 1;
const SCENE: &str = "scene.json";

/// Why a case wasn't opened. Names from the file are cut short and shown escaped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{what} is bigger than the {limit} bytes allowed")]
    TooBig { what: &'static str, limit: u64 },
    #[error("this isn't a whole case file: {0}")]
    Damaged(&'static str),
    #[error("this case file uses something we don't open: {0}")]
    Unsupported(&'static str),
    #[error("the case has too many files or folders")]
    TooMany,
    #[error("the name {name:?} isn't allowed: {why}")]
    BadName { name: String, why: &'static str },
    #[error("{0:?} is a link or something else that isn't a plain file")]
    Link(String),
    #[error("{0:?} is there twice, perhaps with other upper and lower case")]
    Duplicate(String),
    #[error("{0:?} isn't scene.json, a PNG or a JPEG")]
    OtherFile(String),
    #[error("the case has no scene.json")]
    NoScene,
    #[error("this case is made for a newer app (schema {0}). Update Control Spawn to open it")]
    Newer(u64),
    #[error("scene.json can't be read at line {line}, column {column}: {message}")]
    Json { line: usize, column: usize, message: String },
    #[error("scene.json: {field} {why}")]
    Field { field: &'static str, why: &'static str },
    #[error("the picture {name:?} can't be used: {why}")]
    Picture { name: String, why: &'static str },
    #[error("scene.json names {0:?}, which isn't in the case")]
    Missing(String),
    #[error("{0:?} can't be read")]
    Read(String),
}

/// A name from a stranger, short enough for an error message.
fn shown(name: &str) -> String {
    name.chars().take(60).collect()
}

/// A case that passed every check.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub scene: Scene,
    /// The pictures the scene names, by the path it uses.
    pub pictures: BTreeMap<String, Picture>,
}

/// Call this with the size of a `.cscase` file before reading it into memory.
pub fn check_packed_size(len: u64) -> Result<(), Error> {
    if len > MAX_PACKED { Err(Error::TooBig { what: "the case file", limit: MAX_PACKED }) } else { Ok(()) }
}

/// Opens the bytes of a shared `.cscase` file.
pub fn open_case(bytes: &[u8]) -> Result<Loaded, Error> {
    load(&mut CaseFile::new(bytes)?)
}

/// Reads and checks a case: a folder of a drawn case, or an opened case file.
pub fn load(files: &mut impl Files) -> Result<Loaded, Error> {
    let entries = files.entries().map_err(|_| Error::Read("the list of files".to_owned()))?;
    files::check_entries(&entries)?;
    let plain = || entries.iter().filter(|e| e.kind == EntryKind::File);

    let json = plain().find(|e| e.path == SCENE).ok_or(Error::NoScene)?;
    if json.size > MAX_JSON {
        return Err(Error::TooBig { what: SCENE, limit: MAX_JSON });
    }
    // Every name is judged before anything is unpacked.
    if let Some(other) = plain().find(|e| e.path != SCENE && Format::of_name(&e.path).is_none()) {
        return Err(Error::OtherFile(shown(&other.path)));
    }
    let scene = Scene::parse(&read(files, json)?)?;

    let wanted = scene.pictures();
    for path in &wanted {
        if !plain().any(|e| e.path == *path) {
            return Err(Error::Missing(shown(path)));
        }
    }
    let maps = scene.led_maps();
    let mut pictures = BTreeMap::new();
    for entry in plain().filter(|e| e.path != SCENE) {
        // A picture nobody names is checked too, then dropped.
        let led_map = maps.contains(entry.path.as_str());
        let picture = Picture::check(&entry.path, read(files, entry)?, led_map)?;
        if wanted.contains(entry.path.as_str()) {
            pictures.insert(entry.path.clone(), picture);
        }
    }
    drop((wanted, maps));
    Ok(Loaded { scene, pictures })
}

/// The sizes were added up from the list, so a file that is another size than it said is refused.
fn read(files: &mut impl Files, entry: &Entry) -> Result<Vec<u8>, Error> {
    let bytes = files.read(&entry.path, entry.size).map_err(|_| Error::Read(shown(&entry.path)))?;
    if u64::try_from(bytes.len()).is_ok_and(|len| len == entry.size) { Ok(bytes) } else { Err(Error::Read(shown(&entry.path))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{DRAWN, Mem, PHOTO, drawn, jpeg, png, png_with};

    #[test]
    fn a_good_case_folder_loads() {
        let loaded = load(&mut drawn()).unwrap();
        assert_eq!(loaded.scene.id, "glass-tower");
        assert_eq!(loaded.pictures.len(), 4);
    }

    #[test]
    fn the_photo_of_the_spec_loads_with_a_jpeg_too() {
        let mut files = Mem::new(&[("scene.json", PHOTO.as_bytes()), ("photo.png", &png(2160, 1560))]);
        assert!(load(&mut files).is_ok());
        let json = PHOTO.replace("photo.png", "photo.jpg");
        let mut files = Mem::new(&[("scene.json", json.as_bytes()), ("photo.jpg", &jpeg(64, 32))]);
        assert_eq!(load(&mut files).unwrap().pictures["photo.jpg"].width, 64);
    }

    #[test]
    fn a_missing_scene_or_picture_is_refused() {
        assert_eq!(load(&mut Mem::new(&[])), Err(Error::NoScene));
        assert_eq!(load(&mut Mem::new(&[("Scene.json", b"{}")])), Err(Error::NoScene));
        let mut files = drawn();
        files.remove("black-water/pump.png");
        assert_eq!(load(&mut files), Err(Error::Missing("black-water/pump.png".to_owned())));
        // The same name in other case isn't the same file for us.
        let mut files = drawn();
        files.rename("black-water/pump.png", "black-water/Pump.png");
        assert_eq!(load(&mut files), Err(Error::Missing("black-water/pump.png".to_owned())));
    }

    #[test]
    fn other_files_and_false_pictures_are_refused() {
        for name in ["run.exe", "black-water/notes.txt", "other.json", "a.svg", "png"] {
            let mut files = drawn();
            files.add(name, b"x");
            assert_eq!(load(&mut files), Err(Error::OtherFile(name.to_owned())), "{name}");
        }
        for (name, bytes) in [("extra.png", jpeg(1, 1)), ("extra.jpg", png(1, 1)), ("extra.png", png(4097, 1))] {
            let mut files = drawn();
            files.add(name, &bytes);
            assert!(matches!(load(&mut files), Err(Error::Picture { .. })), "{name}");
        }
    }

    #[test]
    fn an_led_map_keeps_exact_values() {
        const MAP: &str = "black-water/front-leds.png";
        let with = |name: &str, picture: Vec<u8>| {
            let mut files = drawn();
            files.remove(name);
            files.add(name, &picture);
            load(&mut files).map(drop)
        };
        let refused = |result| matches!(result, Err(Error::Picture { .. }));
        for colour in [0, 2] {
            assert_eq!(with(MAP, png_with(16, 16, 8, colour, &[])), Ok(()), "{colour}");
        }
        for (depth, colour) in [(1, 0), (4, 0), (16, 0), (16, 2), (8, 3), (8, 4), (8, 6)] {
            let picture = png_with(16, 16, depth, colour, &[]);
            assert!(refused(with(MAP, picture.clone())), "{depth} {colour}");
            // Any other picture may be of that kind.
            assert_eq!(with("black-water/front.png", picture), Ok(()), "{depth} {colour}");
        }
        for chunk in [b"tRNS", b"acTL", b"gAMA", b"cHRM", b"iCCP", b"cICP"] {
            assert!(refused(with(MAP, png_with(16, 16, 8, 0, &[chunk]))), "{chunk:?}");
        }
    }

    #[test]
    fn sizes_are_checked_before_reading() {
        let mut files = drawn();
        files.claim("scene.json", MAX_JSON + 1);
        assert_eq!(load(&mut files), Err(Error::TooBig { what: SCENE, limit: MAX_JSON }));
        let mut files = drawn();
        files.claim("black-water/base.png", MAX_UNPACKED);
        assert!(matches!(load(&mut files), Err(Error::TooBig { .. })));
        files.claim("black-water/base.png", u64::MAX);
        assert!(matches!(load(&mut files), Err(Error::TooBig { .. })));
        assert_eq!(files.reads, 0);
        assert!(check_packed_size(MAX_PACKED).is_ok());
        assert!(check_packed_size(MAX_PACKED + 1).is_err());
    }

    #[test]
    fn a_file_of_another_size_than_listed_is_refused() {
        let mut files = drawn();
        files.claim("scene.json", DRAWN.len() as u64 - 1);
        assert_eq!(load(&mut files), Err(Error::Read("scene.json".to_owned())));
    }

    #[test]
    fn counts_are_limited() {
        let mut files = drawn();
        for n in 0..MAX_FILES - 5 {
            files.add(&format!("more{n}.png"), &png(1, 1));
        }
        assert!(load(&mut files).is_ok());
        files.add("last.png", &png(1, 1));
        assert_eq!(load(&mut files), Err(Error::TooMany));
        let mut files = drawn();
        for n in 0..MAX_ENTRIES {
            files.folder(&format!("empty{n}"));
        }
        assert_eq!(load(&mut files), Err(Error::TooMany));
    }
}
