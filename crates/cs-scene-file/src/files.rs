//! Where a case's files come from, and the rules for their names.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use crate::{Error, MAX_ENTRIES, MAX_FILES, MAX_UNPACKED, shown};

const MAX_PATH: usize = 100;
const MAX_DEPTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    /// A symbolic link, a junction or any other reparse point. It must not be followed.
    Link,
    /// A device, a pipe and so on.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// From the case's own folder, with `/` between the parts and none at either end.
    pub path: String,
    pub kind: EntryKind,
    /// In bytes, unpacked. 0 for a folder.
    pub size: u64,
}

/// The files of one case. A folder on disk or an opened case file.
pub trait Files {
    /// Everything in the case, folders inside folders too. A folder on disk must report links as [`EntryKind::Link`]
    /// without following them, and may stop after [`MAX_ENTRIES`] + 1 entries.
    fn entries(&mut self) -> io::Result<Vec<Entry>>;

    /// One file from [`Files::entries`]. Must fail rather than hand back more than `limit` bytes.
    fn read(&mut self, path: &str, limit: u64) -> io::Result<Vec<u8>>;
}

/// Counts, sizes, names and kinds, all from the list, before anything is read.
pub(crate) fn check_entries(entries: &[Entry]) -> Result<(), Error> {
    if entries.len() > MAX_ENTRIES || entries.iter().filter(|e| e.kind == EntryKind::File).count() > MAX_FILES {
        return Err(Error::TooMany);
    }
    let mut total = 0u64;
    let mut listed = BTreeSet::new();
    // Lower case path to how it is spelled and whether it is a folder.
    let mut seen: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    for entry in entries {
        check_path(&entry.path)?;
        if matches!(entry.kind, EntryKind::Link | EntryKind::Other) {
            return Err(Error::Link(shown(&entry.path)));
        }
        total = total.saturating_add(entry.size);
        if total > MAX_UNPACKED {
            return Err(Error::TooBig { what: "the unpacked case", limit: MAX_UNPACKED });
        }
        let path = entry.path.as_str();
        if !listed.insert(path.to_ascii_lowercase()) {
            return Err(Error::Duplicate(shown(path)));
        }
        // Each folder on the way must be spelled the same way every time, and can't also be a file.
        let ends = path.match_indices('/').map(|(at, _)| (at, true));
        for (end, folder) in ends.chain([(path.len(), entry.kind == EntryKind::Folder)]) {
            let part = &path[..end];
            let (spelled, was_folder) = *seen.entry(part.to_ascii_lowercase()).or_insert((part, folder));
            if spelled != part || was_folder != folder {
                return Err(Error::Duplicate(shown(part)));
            }
        }
    }
    Ok(())
}

/// Only names that mean the same plain file on every system. Plain ASCII, so upper and lower case is never in doubt.
pub(crate) fn check_path(path: &str) -> Result<(), Error> {
    match wrong(path) {
        None => Ok(()),
        Some(why) => Err(Error::BadName { name: shown(path), why }),
    }
}

fn wrong(path: &str) -> Option<&'static str> {
    if path.is_empty() {
        return Some("it is empty");
    }
    if path.len() > MAX_PATH {
        return Some("it is too long");
    }
    if path.contains('\\') {
        return Some("it has a backslash");
    }
    if path.contains(':') {
        return Some("it has a colon, as a drive or a hidden stream does");
    }
    if path.starts_with('/') {
        return Some("it starts at the top of a disk or a network share");
    }
    if !path.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_. /".contains(&b)) {
        return Some("only letters a to z, digits, spaces, dots, - and _ are allowed");
    }
    if path.split('/').count() > MAX_DEPTH {
        return Some("it has too many folders");
    }
    path.split('/').find_map(wrong_part)
}

fn wrong_part(part: &str) -> Option<&'static str> {
    if part.is_empty() {
        Some("it has an empty part")
    } else if part == "." || part == ".." {
        Some("it points outside its folder")
    } else if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
        Some("a part ends with a dot, or starts or ends with a space")
    } else if is_device(part) {
        Some("Windows keeps that name for a device")
    } else {
        None
    }
}

/// `con`, `NUL.png` and `com1 .txt` all open a device on Windows.
pub(crate) fn is_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_lowercase();
    let numbered =
        stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.ends_with(|c: char| c.is_ascii_digit());
    numbered || ["con", "prn", "aux", "nul", "conin", "conout", "clock"].contains(&stem.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn entry(path: &str, kind: EntryKind) -> Entry {
        Entry { path: path.to_owned(), kind, size: 0 }
    }

    #[test]
    fn names_that_leave_the_folder_or_fool_windows_are_refused() {
        let long = "a".repeat(MAX_PATH + 1);
        for path in [
            "",
            "..",
            ".",
            "../a.png",
            "a/../b.png",
            "a/..",
            "./a.png",
            "/a.png",
            "//server/share/a.png",
            "C:/a.png",
            "c:a.png",
            "a\\b.png",
            "..\\a.png",
            "\\\\server\\a",
            "a.png:stream",
            "a.png::$DATA",
            "a.",
            "a.png ",
            " a.png",
            "a /b.png",
            "a./b.png",
            "a//b.png",
            "a/",
            "CON",
            "nul",
            "Nul.png",
            "aux.tar.png",
            "com1",
            "LPT9.jpg",
            "com0.png",
            "con .png",
            "a/prn/b.png",
            "CONIN$",
            "a*b",
            "a?b",
            "a<b",
            "a|b",
            "a\"b",
            "a\0b",
            "a\nb",
            "é.png",
            "a~1.png",
            "a/b/c/d/e.png",
            long.as_str(),
        ] {
            assert!(check_path(path).is_err(), "{path:?}");
        }
        for path in ["a.png", "black-water/front_leds.png", "My PC/photo 1.jpg", "console.png", "com10.png", ".hidden.png"] {
            assert_eq!(check_path(path), Ok(()), "{path}");
        }
    }

    #[test]
    fn links_duplicates_and_case_twins_are_refused() {
        use EntryKind::{File, Folder, Link, Other};
        for kind in [Link, Other] {
            assert!(matches!(check_entries(&[entry("a.png", kind)]), Err(Error::Link(_))));
        }
        for twins in [
            [("a.png", File), ("a.png", File)],
            [("a.png", File), ("A.PNG", File)],
            [("a/x.png", File), ("A/y.png", File)],
            [("a", Folder), ("A/y.png", File)],
            [("a", File), ("a/y.png", File)],
            [("a/y.png", File), ("a", File)],
            [("a", Folder), ("a", Folder)],
        ] {
            let list: Vec<_> = twins.iter().map(|(p, k)| entry(p, *k)).collect();
            assert!(matches!(check_entries(&list), Err(Error::Duplicate(_))), "{twins:?}");
        }
        let fine = [entry("a/y.png", File), entry("a", Folder), entry("a/x.png", File)];
        assert_eq!(check_entries(&fine), Ok(()));
    }

    proptest! {
        #[test]
        fn an_accepted_name_stays_inside(path in "[a-zA-Z0-9./\\\\: _-]{0,40}") {
            if check_path(&path).is_ok() {
                prop_assert!(!path.starts_with('/') && !path.contains('\\') && !path.contains(':'));
                prop_assert!(path.split('/').all(|p| !p.is_empty() && p != "." && p != ".."));
            }
        }

        #[test]
        fn any_name_is_survived(path in ".{0,120}") {
            let _ = check_path(&path);
        }
    }
}
