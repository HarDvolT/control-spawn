//! Reads the plugin's folder. Nothing is written.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::list::{self, Names};
use crate::{LIST, NotTrusted, SIGNATURE};

fn inside(folder: &Path, path: &str) -> PathBuf {
    let mut full = folder.to_path_buf();
    full.extend(path.split('/'));
    full
}

/// The list or its signature: an ordinary file of at most `most` bytes.
pub(crate) fn small(folder: &Path, name: &'static str, most: u64) -> Result<Vec<u8>, NotTrusted> {
    let path = folder.join(name);
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => NotTrusted::NotSigned(name),
        _ => NotTrusted::Unreadable(name.to_owned(), error),
    };
    if !path.symlink_metadata().map_err(failed)?.is_file() {
        return Err(NotTrusted::Link(name.to_owned()));
    }
    let mut bytes = Vec::new();
    // One byte more than allowed shows that it is too long, however long it is.
    File::open(path).map_err(failed)?.take(most + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > most {
        return Err(NotTrusted::TooBig(name.to_owned()));
    }
    Ok(bytes)
}

/// Everything in the folder is on the list, as a file or as a folder that leads to one. It stops at the first thing that
/// isn't, and only goes into listed folders, so a full disk in there costs no time.
pub(crate) fn nothing_else(folder: &Path, names: &Names) -> Result<(), NotTrusted> {
    let mut left = vec![String::new()];
    while let Some(parent) = left.pop() {
        let failed = |error| NotTrusted::Unreadable(parent.clone(), error);
        let dir = if parent.is_empty() { folder.to_path_buf() } else { inside(folder, &parent) };
        for entry in fs::read_dir(dir).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { return Err(NotTrusted::NotListed(name.to_string_lossy().into_owned())) };
            let path = if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") };
            // This doesn't follow links. On Windows a junction counts as one too.
            let kind = entry.file_type().map_err(failed)?;
            if kind.is_symlink() {
                return Err(NotTrusted::Link(path));
            }
            let ours = parent.is_empty() && (name == LIST || name == SIGNATURE);
            match names.get(&path) {
                Some(listed) if listed.is_file && kind.is_file() => {}
                Some(listed) if !listed.is_file && kind.is_dir() => left.push(path),
                None if ours && kind.is_file() => {}
                _ => return Err(NotTrusted::NotListed(path)),
            }
        }
    }
    Ok(())
}

/// The file has the listed size and hash. `seen` gets the very bytes that were hashed.
pub(crate) fn matches(folder: &Path, listed: &list::File, mut seen: impl FnMut(&[u8])) -> Result<(), NotTrusted> {
    let name = || listed.path.clone();
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => NotTrusted::Missing(name()),
        _ => NotTrusted::Unreadable(name(), error),
    };
    let file = File::open(inside(folder, &listed.path)).map_err(failed)?;
    let found = file.metadata().map_err(failed)?;
    if !found.is_file() || found.len() != listed.size {
        return Err(NotTrusted::WrongSize(name()));
    }
    // It can still grow while we read, so the reading has its own end.
    let mut file = file.take(listed.size.saturating_add(1));
    let mut hash = Sha256::new();
    let mut part = vec![0; 64 * 1024];
    let mut length = 0u64;
    loop {
        let read = file.read(&mut part).map_err(failed)?;
        if read == 0 {
            break;
        }
        length += read as u64;
        hash.update(&part[..read]);
        seen(&part[..read]);
    }
    if length != listed.size {
        return Err(NotTrusted::WrongSize(name()));
    }
    let hash: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if hash != listed.sha256 {
        return Err(NotTrusted::Changed(name()));
    }
    Ok(())
}
