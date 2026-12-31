//! The update manifest.
//!
//! ```json
//! {"schema": 1, "version": "2.0.1", "oldest_from": "2.0.0", "date": "2030-01-31",
//!  "file": {"name": "setup-2.0.1.exe", "size": 1000, "sha256": "64 small hex digits"},
//!  "notes": "What is new.\nOne line each."}
//! ```

use std::fmt;

use cs_model::device::is_reserved_on_windows;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::NotUpdated;

/// The longest manifest that is read.
pub const MAX_MANIFEST: usize = 32 * 1024;
/// The biggest installer that is downloaded.
pub const MAX_INSTALLER: u64 = 512 << 20;
/// The most characters the notes may have.
pub const MAX_NOTES: usize = 4000;
const MAX_NAME: usize = 100;
const MAX_VERSION: usize = 32;
const SCHEMA: u32 = 1;

/// A day, as `2030-01-31`. Written this way, the order of the text is the order of the days.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Date(String);

impl TryFrom<String> for Date {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let shaped = text.len() == 10
            && text.bytes().enumerate().all(|(at, b)| if at == 4 || at == 7 { b == b'-' } else { b.is_ascii_digit() });
        let number = |from: usize, to: usize| text.get(from..to).and_then(|t| t.parse::<u32>().ok()).unwrap_or(0);
        let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
        let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => 0,
        };
        if shaped && (1..=days).contains(&day) { Ok(Self(text)) } else { Err("not a date") }
    }
}

impl From<Date> for String {
    fn from(date: Date) -> Self {
        date.0
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The installer a manifest names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerFile {
    /// A plain file name ending in `.exe`, never a path.
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// What a signed manifest says, after every limit was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// The oldest installed version this installer may run over.
    pub oldest_from: Version,
    pub date: Date,
    pub file: InstallerFile,
    /// Plain text. Lines end with `\n`.
    pub notes: String,
}

/// Read first and alone, so that a newer schema is called newer, whatever else is in it.
#[derive(Deserialize)]
struct Kind {
    schema: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(rename = "schema")]
    _schema: u32,
    version: String,
    oldest_from: String,
    date: String,
    file: InstallerFile,
    notes: String,
}

/// Only for bytes whose signature was checked. The limits hold anyway: we can sign a mistake.
pub(crate) fn read(bytes: &[u8]) -> Result<Manifest, NotUpdated> {
    let kind: Kind = serde_json::from_slice(bytes).map_err(|_| NotUpdated::BadManifest("form"))?;
    if kind.schema != SCHEMA {
        return Err(NotUpdated::UnknownSchema);
    }
    let written: Written = serde_json::from_slice(bytes).map_err(|_| NotUpdated::BadManifest("form"))?;
    let version = plain_version(&written.version).ok_or(NotUpdated::BadManifest("version"))?;
    let oldest_from = plain_version(&written.oldest_from).filter(|oldest| *oldest <= version);
    let oldest_from = oldest_from.ok_or(NotUpdated::BadManifest("oldest_from"))?;
    let date = Date::try_from(written.date).map_err(|_| NotUpdated::BadManifest("date"))?;
    let file = written.file;
    if !is_installer_name(&file.name) {
        return Err(NotUpdated::BadManifest("file name"));
    }
    if file.size == 0 || file.size > MAX_INSTALLER {
        return Err(NotUpdated::BadManifest("file size"));
    }
    if file.sha256.len() != 64 || !file.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(NotUpdated::BadManifest("file hash"));
    }
    let notes = written.notes;
    if notes.chars().count() > MAX_NOTES || notes.chars().any(|c| c != '\n' && hidden(c)) {
        return Err(NotUpdated::BadManifest("notes"));
    }
    Ok(Manifest { version, oldest_from, date, file, notes })
}

/// Only `1.2.3`. With `-beta` or `+build` behind it, "the same version" would be a matter of opinion.
fn plain_version(text: &str) -> Option<Version> {
    if text.len() > MAX_VERSION {
        return None;
    }
    let version = Version::parse(text).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

/// Says what is allowed: the name is used to make a file.
fn is_installer_name(name: &str) -> bool {
    let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let stem = name.split('.').next().unwrap_or_default();
    plain
        && name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.to_ascii_lowercase().ends_with(".exe")
        && !is_reserved_on_windows(stem)
}

/// Characters that turn the writing around, break the line or can't be seen. The two joiners (U+200C and U+200D) and the
/// emoji selectors stay: some languages and emoji need them.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{200B}' | '\u{200E}')
        || matches!(c, '\u{200F}' | '\u{2800}' | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}')
        || matches!(c, '\u{180B}'..='\u{180F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}')
        || matches!(c, '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}
