//! The signed list, and which paths may stand on it.
//!
//! ```json
//! {"format": 1, "id": "com.example.lamp", "version": "1.0.0",
//!  "files": [{"path": "plugin.json", "size": 250, "sha256": "64 small hex digits"}]}
//! ```
//! A path is relative to the plugin's folder, with `/` between its parts.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::marker::PhantomData;

use cs_model::{PluginId, device::is_reserved_on_windows};
use semver::Version;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor, value::MapAccessDeserializer};

use crate::{LIST, NotTrusted, SIGNATURE};

/// The longest list that is read.
pub const MAX_LIST: u64 = 256 * 1024;
/// The most files a plugin may have.
pub const MAX_FILES: usize = 1000;
/// The biggest file a plugin may have.
pub const MAX_FILE: u64 = 64 << 20;
/// All its files together. They are all hashed at every start, so this is also a limit on how long that takes.
pub const MAX_TOTAL: u64 = 256 << 20;
/// Keeps paths short, as old Windows calls stop at 260 characters and the folder in front takes some of them.
const MAX_PATH: usize = 160;
const FORMAT: u32 = 1;

/// Read first and alone, so that a newer list is called newer, whatever else is in it.
#[derive(serde::Deserialize)]
struct Kind {
    format: u32,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(rename = "format")]
    _format: u32,
    id: PluginId,
    version: Version,
    files: Vec<Object<File>>,
}

/// Only `{...}`. A derived struct also reads `[...]` with the values in order, which is not our format.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OnlyMap<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for OnlyMap<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(OnlyMap(PhantomData))
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct File {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// A file on the list, or a folder that leads to one.
#[derive(Debug)]
pub(crate) struct Name {
    spelled: String,
    pub is_file: bool,
}

/// Every name the plugin's folder may hold, by its small-letter spelling.
#[derive(Debug, Default)]
pub(crate) struct Names(BTreeMap<String, Name>);

impl Names {
    /// Only the exact spelling counts.
    pub fn get(&self, path: &str) -> Option<&Name> {
        self.0.get(&path.to_ascii_lowercase()).filter(|name| name.spelled == path)
    }

    /// False if the name is taken: by the same file, by a file where a folder is needed, or in other capital letters.
    fn add(&mut self, path: &str, is_file: bool) -> bool {
        match self.0.entry(path.to_ascii_lowercase()) {
            Entry::Vacant(free) => {
                free.insert(Name { spelled: path.to_owned(), is_file });
                true
            }
            Entry::Occupied(taken) => !is_file && !taken.get().is_file && taken.get().spelled == path,
        }
    }
}

#[derive(Debug)]
pub(crate) struct List {
    pub id: PluginId,
    pub version: Version,
    pub files: Vec<File>,
    pub names: Names,
}

/// Only for bytes whose signature was checked. The limits hold anyway: we can sign a mistake.
pub(crate) fn read(bytes: &[u8]) -> Result<List, NotTrusted> {
    let Object(kind) = serde_json::from_slice::<Object<Kind>>(bytes).map_err(|_| NotTrusted::BadList)?;
    if kind.format != FORMAT {
        return Err(NotTrusted::UnknownFormat);
    }
    let Object(written) = serde_json::from_slice::<Object<Written>>(bytes).map_err(|_| NotTrusted::BadList)?;
    if written.files.len() > MAX_FILES {
        return Err(NotTrusted::TooManyFiles);
    }
    let files: Vec<File> = written.files.into_iter().map(|Object(file)| file).collect();
    let mut names = Names::default();
    let mut total = 0u64;
    for file in &files {
        let path = file.path.as_str();
        if !is_safe(path) {
            return Err(NotTrusted::UnsafePath(shortened(path)));
        }
        // A list can't hold its own hash, so these two are never on it.
        if path.eq_ignore_ascii_case(LIST) || path.eq_ignore_ascii_case(SIGNATURE) {
            return Err(NotTrusted::BadList);
        }
        if file.size > MAX_FILE {
            return Err(NotTrusted::TooBig(path.to_owned()));
        }
        total = total.saturating_add(file.size);
        let folders = path.match_indices('/').all(|(end, _)| names.add(&path[..end], false));
        if !folders || !names.add(path, true) {
            return Err(NotTrusted::SameName(path.to_owned()));
        }
    }
    if total > MAX_TOTAL {
        return Err(NotTrusted::TooBigTogether);
    }
    Ok(List { id: written.id, version: written.version, files, names })
}

fn shortened(path: &str) -> String {
    path.chars().take(80).collect()
}

/// Says what is allowed rather than what isn't. Plain ASCII only, so "differs only in capital letters" has one meaning.
/// Written for Windows' rules on any system.
pub(crate) fn is_safe(path: &str) -> bool {
    path.len() <= MAX_PATH
        && path.split('/').all(|part| {
            let plain = part.bytes().all(|b| (b == b' ' || b.is_ascii_graphic()) && !br#"\:*?"<>|"#.contains(&b));
            // `..` and `.` end with a dot, and `//server` and `/x` have an empty part.
            plain && !part.is_empty() && !part.ends_with(['.', ' ']) && !is_device(part) && !is_short_name(part)
        })
}

/// `LONGFI~1.DLL` is the second name Windows may give `longfilename.dll`. Listed, it would open that other file.
fn is_short_name(part: &str) -> bool {
    part.as_bytes().windows(2).any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

/// `nul`, `NUL.txt` and `nul .txt` are all the device.
fn is_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end_matches(' ');
    is_reserved_on_windows(stem) || ["conin$", "conout$", "clock$"].iter().any(|d| stem.eq_ignore_ascii_case(d))
}
