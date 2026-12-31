//! A `.cscase` file: a zip.
//!
//! The zip's list is checked by our own code first, and only then does the `zip` crate unpack. Two readers of one zip
//! can disagree about what is in it, so we open only the plain kind: one disk, no zip64, no comment, nothing before or
//! between the list and its end, the same story in the list and before the data, and no bytes used by two files.

use std::io::{self, Cursor, Read};
use std::ops::Range;

use zip::ZipArchive;

use crate::files::{Entry, EntryKind, Files, check_entries};
use crate::{Error, MAX_ENTRIES, check_packed_size, shown};

const END: usize = 22;
const CENTRAL: usize = 46;
const LOCAL: usize = 30;

const CUT: Error = Error::Damaged("it is cut off or damaged");

struct Item {
    entry: Entry,
    /// The name as the zip has it, with a folder's last `/`.
    name: String,
    header: u64,
}

/// An opened case file. Nothing is unpacked until it is read.
pub struct CaseFile<'a> {
    items: Vec<Item>,
    archive: ZipArchive<Cursor<&'a [u8]>>,
}

impl<'a> CaseFile<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        check_packed_size(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
        let items = list(bytes)?;
        // Before the crate sees it: it keeps one of two files with the same name and says nothing.
        check_entries(&items.iter().map(|i| i.entry.clone()).collect::<Vec<_>>())?;
        let archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| CUT)?;
        if archive.len() != items.len() {
            return Err(CUT);
        }
        Ok(Self { items, archive })
    }
}

impl Files for CaseFile<'_> {
    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        Ok(self.items.iter().map(|i| i.entry.clone()).collect())
    }

    fn read(&mut self, path: &str, limit: u64) -> io::Result<Vec<u8>> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let found = self.items.iter().enumerate().find(|(_, i)| i.entry.kind == EntryKind::File && i.entry.path == path);
        let (index, item) = found.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        if item.entry.size > limit {
            return Err(bad());
        }
        let file = self.archive.by_index(index).map_err(|_| bad())?;
        // The crate must be looking at the very entry we checked.
        if file.name_raw() != item.name.as_bytes() || file.header_start() != item.header || file.size() != item.entry.size {
            return Err(bad());
        }
        let mut out = Vec::new();
        // One byte more than listed shows a file that unpacks to more than it said.
        file.take(item.entry.size.saturating_add(1)).read_to_end(&mut out)?;
        if u64::try_from(out.len()).is_ok_and(|len| len == item.entry.size) { Ok(out) } else { Err(bad()) }
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Error> {
    let found = bytes.get(at..).and_then(|b| b.first_chunk::<2>());
    found.map(|b| u16::from_le_bytes(*b)).ok_or(CUT)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let found = bytes.get(at..).and_then(|b| b.first_chunk::<4>());
    found.map(|b| u32::from_le_bytes(*b)).ok_or(CUT)
}

fn size_at(bytes: &[u8], at: usize) -> Result<usize, Error> {
    usize::try_from(u32_at(bytes, at)?).map_err(|_| CUT)
}

fn part(bytes: &[u8], at: usize, len: usize) -> Result<&[u8], Error> {
    at.checked_add(len).and_then(|end| bytes.get(at..end)).ok_or(CUT)
}

/// The list at the end of the zip.
fn list(bytes: &[u8]) -> Result<Vec<Item>, Error> {
    let end = bytes.len().checked_sub(END).ok_or(CUT)?;
    if part(bytes, end, 4)? != b"PK\x05\x06" || u16_at(bytes, end + 20)? != 0 {
        return Err(Error::Damaged("it is no zip, it is cut off, or something was added at its end"));
    }
    let count = u16_at(bytes, end + 10)?;
    if u16_at(bytes, end + 4)? != 0 || u16_at(bytes, end + 6)? != 0 || u16_at(bytes, end + 8)? != count {
        return Err(Error::Unsupported("a zip split over several disks"));
    }
    let zip64_mark = end.checked_sub(20).is_some_and(|at| bytes[at..].starts_with(b"PK\x06\x07"));
    let (length, start) = (u32_at(bytes, end + 12)?, u32_at(bytes, end + 16)?);
    if zip64_mark || count == u16::MAX || length == u32::MAX || start == u32::MAX {
        return Err(Error::Unsupported("zip64"));
    }
    if usize::from(count) > MAX_ENTRIES {
        return Err(Error::TooMany);
    }
    let (length, start) = (size_at(bytes, end + 12)?, size_at(bytes, end + 16)?);
    if start.checked_add(length) != Some(end) {
        return Err(CUT);
    }
    let mut items = Vec::new();
    let mut used = Vec::new();
    let mut at = start;
    for _ in 0..count {
        let (item, bytes_used, next) = one(bytes, at, start)?;
        items.push(item);
        used.push(bytes_used);
        at = next;
    }
    if at != end {
        return Err(CUT);
    }
    // Files inside one another would have the same bytes unpacked again and again.
    used.sort_unstable_by_key(|range| range.start);
    if used.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(Error::Damaged("two of its files share the same bytes"));
    }
    Ok(items)
}

/// One line of the list, the bytes its file takes up, and where the next line starts. `data_end` is where the list starts:
/// all data lies before it.
fn one(bytes: &[u8], at: usize, data_end: usize) -> Result<(Item, Range<usize>, usize), Error> {
    let head = part(bytes, at, CENTRAL)?;
    if !head.starts_with(b"PK\x01\x02") {
        return Err(CUT);
    }
    // Bits 0, 6 and 13 all mean encrypted.
    if u16_at(head, 8)? & 0x2041 != 0 {
        return Err(Error::Unsupported("a password"));
    }
    let method = u16_at(head, 10)?;
    if method != 0 && method != 8 {
        return Err(Error::Unsupported("a way of packing other than store or deflate"));
    }
    let (packed, size) = (u32_at(head, 20)?, u32_at(head, 24)?);
    if packed == u32::MAX || size == u32::MAX || u32_at(head, 42)? == u32::MAX {
        return Err(Error::Unsupported("zip64"));
    }
    if method == 0 && packed != size {
        return Err(CUT);
    }
    let name_len = usize::from(u16_at(head, 28)?);
    let extra_len = usize::from(u16_at(head, 30)?);
    let comment_len = usize::from(u16_at(head, 32)?);
    let raw = part(bytes, at + CENTRAL, name_len)?;
    extras(part(bytes, at + CENTRAL + name_len, extra_len)?)?;
    let next = at + CENTRAL + name_len + extra_len + comment_len;
    let name = std::str::from_utf8(raw)
        .map_err(|_| Error::BadName { name: shown(&String::from_utf8_lossy(raw)), why: "only plain letters are allowed" })?;

    let header = size_at(head, 42)?;
    let local = part(bytes, header, LOCAL)?;
    if !local.starts_with(b"PK\x03\x04") || usize::from(u16_at(local, 26)?) != name_len {
        return Err(CUT);
    }
    if part(bytes, header + LOCAL, name_len)? != raw {
        return Err(CUT);
    }
    // A reader that goes through the zip from the front must find the same file as we do.
    let flags = u16_at(local, 6)?;
    if flags & 0x2041 != 0 || u16_at(local, 8)? != method {
        return Err(CUT);
    }
    // Checksum and both sizes. With bit 3 they follow the data, and zero may stand here.
    for (here, listed) in [(14, 16), (18, 20), (22, 24)] {
        let here = u32_at(local, here)?;
        if here != u32_at(head, listed)? && (flags & 8 == 0 || here != 0) {
            return Err(CUT);
        }
    }
    let local_extra_len = usize::from(u16_at(local, 28)?);
    extras(part(bytes, header + LOCAL + name_len, local_extra_len)?)?;
    let data = header + LOCAL + name_len + local_extra_len;
    let stop = data.checked_add(size_at(head, 20)?).filter(|&stop| stop <= data_end).ok_or(CUT)?;

    let (path, folder) = match name.strip_suffix('/') {
        Some(path) => (path, true),
        None => (name, false),
    };
    let kind = kind(u32_at(head, 38)?, folder);
    if folder && size != 0 {
        return Err(CUT);
    }
    let entry = Entry { path: path.to_owned(), kind, size: u64::from(size) };
    Ok((Item { entry, name: name.to_owned(), header: header as u64 }, header..stop, next))
}

/// The upper half holds a Unix file type, where links are marked. The lower half holds the DOS marks.
fn kind(attributes: u32, folder: bool) -> EntryKind {
    const REPARSE_POINT: u32 = 0x400;
    if attributes & REPARSE_POINT != 0 {
        return EntryKind::Link;
    }
    match (attributes >> 16) & 0o170_000 {
        0 if folder => EntryKind::Folder,
        0 => EntryKind::File,
        0o040_000 if folder => EntryKind::Folder,
        0o100_000 if !folder => EntryKind::File,
        0o120_000 => EntryKind::Link,
        _ => EntryKind::Other,
    }
}

/// Some extra fields give a file another name, size or type than the list shows.
fn extras(mut extra: &[u8]) -> Result<(), Error> {
    while !extra.is_empty() {
        let id = u16_at(extra, 0)?;
        let len = usize::from(u16_at(extra, 2)?);
        match id {
            0x0001 => return Err(Error::Unsupported("zip64")),
            0x7075 => return Err(Error::Unsupported("a second name for a file")),
            0x756E => return Err(Error::Unsupported("Unix links")),
            _ => {}
        }
        extra = extra.get(4 + len..).ok_or(CUT)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Zipped, good_zip, png, zip_of};
    use crate::{MAX_PACKED, MAX_UNPACKED, open_case};
    use proptest::prelude::*;
    use std::io::Write;

    fn with(change: impl Fn(&mut Zipped)) -> Result<(), Error> {
        let mut odd = Zipped::file("odd.png", &png(1, 1));
        change(&mut odd);
        let mut files = crate::testing::drawn().zipped();
        files.push(odd);
        open_case(&zip_of(&files)).map(drop)
    }

    #[test]
    fn a_good_case_file_opens() {
        assert_eq!(with(|_| {}), Ok(()));
        assert_eq!(open_case(&good_zip()).unwrap().pictures.len(), 4);
    }

    #[test]
    fn a_deflated_zip_with_folders_opens() {
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.add_directory("black-water", options).unwrap();
        for (name, bytes) in crate::testing::drawn().files() {
            writer.start_file(name, options).unwrap();
            writer.write_all(&bytes).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        assert_eq!(open_case(&bytes).unwrap().pictures.len(), 4);
    }

    #[test]
    fn bad_names_links_and_twins_in_a_zip_are_refused() {
        for name in ["../odd.png", "/odd.png", "C:/odd.png", "a\\odd.png", "nul.png", "odd.png:x", "odd.png.", "é.png"] {
            assert!(matches!(with(|f| f.name = name.to_owned()), Err(Error::BadName { .. })), "{name}");
        }
        for name in ["scene.json", "SCENE.JSON", "Black-Water/x.png"] {
            assert!(matches!(with(|f| f.name = name.to_owned()), Err(Error::Duplicate(_))), "{name}");
        }
        for mode in [0o120_777u32, 0o010_644, 0o020_644, 0o040_755] {
            assert!(matches!(with(|f| f.attributes = mode << 16), Err(Error::Link(_))), "{mode:o}");
        }
        assert!(matches!(with(|f| f.attributes = 0x400), Err(Error::Link(_))));
        assert_eq!(with(|f| f.attributes = 0o100_644 << 16), Ok(()));
    }

    #[test]
    fn odd_kinds_of_zip_are_refused() {
        let unsupported = |result| matches!(result, Err(Error::Unsupported(_)));
        assert!(unsupported(with(|f| f.flags = 1)));
        assert!(unsupported(with(|f| f.method = 12)));
        for id in [0x0001u16, 0x7075, 0x756E] {
            assert!(unsupported(with(|f| f.extra = [&id.to_le_bytes()[..], &[0, 0]].concat())), "{id:x}");
        }
        // A field nobody knows is left alone.
        assert_eq!(with(|f| f.extra = vec![0x34, 0x12, 1, 0, 0]), Ok(()));
        assert!(matches!(with(|f| f.extra = vec![1, 2, 9, 0]), Err(Error::Damaged(_))));
    }

    #[test]
    fn lies_about_a_file_are_refused() {
        // Another name before the data than in the list.
        assert!(matches!(with(|f| f.local_name = Some("eve.png".to_owned())), Err(Error::Damaged(_))));
        // Wrong checksum, too long and too short.
        assert!(matches!(with(|f| f.crc ^= 1), Err(Error::Read(_))));
        assert!(with(|f| f.size = Some(f.data.len() as u32 + 1)).is_err());
        assert!(with(|f| f.size = Some(f.data.len() as u32 - 1)).is_err());
    }

    #[test]
    fn another_story_before_the_data_is_refused() {
        // The first file's header starts the zip: flags at 6, method at 8, checksum at 14, sizes at 18 and 22.
        for at in [6, 8, 14, 18, 22] {
            let mut bytes = good_zip();
            bytes[at] ^= if at == 8 { 8 } else { 1 };
            assert!(matches!(open_case(&bytes), Err(Error::Damaged(_))), "{at}");
        }
        for id in [0x0001u16, 0x7075, 0x756E] {
            let result = with(|f| f.local_extra = [&id.to_le_bytes()[..], &[0, 0]].concat());
            assert!(matches!(result, Err(Error::Unsupported(_))), "{id:x}");
        }
        // A zip written as a stream has zeros there and says so with bit 3.
        let mut bytes = good_zip();
        bytes[6] |= 8;
        bytes[14..26].fill(0);
        assert!(open_case(&bytes).is_ok());
    }

    #[test]
    fn files_that_share_bytes_are_refused() {
        let inner = Zipped::file("b.png", &png(1, 1));
        let record = 30 + inner.name.len() + inner.data.len();
        let outer = Zipped::file("a.png", &zip_of(std::slice::from_ref(&inner))[..record]);
        let mut files = vec![outer];
        files.extend(crate::testing::drawn().zipped());
        files.push(inner);
        let mut bytes = zip_of(&files);
        // Point the last line of the list at the copy inside the first file, after its 30 bytes and 5 letters.
        let line = bytes.len() - END - CENTRAL - "b.png".len();
        bytes[line + 42..line + 46].copy_from_slice(&35u32.to_le_bytes());
        assert_eq!(open_case(&bytes).map(drop), Err(Error::Damaged("two of its files share the same bytes")));
    }

    #[test]
    fn a_huge_file_is_refused_before_it_is_unpacked() {
        let big = |f: &mut Zipped| {
            f.method = 8;
            f.size = Some(MAX_UNPACKED as u32 + 1);
        };
        assert!(matches!(with(big), Err(Error::TooBig { .. })));
        let packed = vec![0; MAX_PACKED as usize + 1];
        assert!(matches!(open_case(&packed), Err(Error::TooBig { .. })));
    }

    #[test]
    fn too_many_entries_are_refused() {
        let files: Vec<_> = (0..=MAX_ENTRIES).map(|n| Zipped::file(&format!("{n}.png"), b"")).collect();
        assert_eq!(open_case(&zip_of(&files)), Err(Error::TooMany));
    }

    #[test]
    fn a_cut_or_extended_file_is_refused() {
        let good = good_zip();
        for len in 0..good.len() {
            assert!(open_case(&good[..len]).is_err(), "{len}");
        }
        for start in 1..40 {
            assert!(open_case(&good[start..]).is_err(), "{start}");
        }
        assert!(open_case(&[&good[..], b"x"].concat()).is_err());
        assert!(open_case(&[b"x", &good[..]].concat()).is_err());
    }

    proptest! {
        #[test]
        fn random_bytes_are_survived(mut bytes in prop::collection::vec(any::<u8>(), 0..600), end in any::<bool>()) {
            let _ = open_case(&bytes);
            if end {
                // A right end gets the noise as far as the list reader.
                let length = bytes.len() as u32;
                bytes.extend_from_slice(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
                bytes.extend_from_slice(&length.to_le_bytes());
                bytes.extend_from_slice(&[0; 6]);
                let _ = open_case(&bytes);
            }
        }

        #[test]
        fn a_damaged_good_file_is_survived(
            hits in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8),
            cut in any::<prop::sample::Index>(), removed in 0..30usize,
        ) {
            let mut bytes = good_zip();
            for (at, value) in hits {
                let at = at.index(bytes.len());
                bytes[at] = value;
            }
            let _ = open_case(&bytes);
            let at = cut.index(bytes.len());
            let end = (at + removed).min(bytes.len());
            bytes.drain(at..end);
            let _ = open_case(&bytes);
        }
    }
}
