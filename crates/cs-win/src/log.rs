//! What a plugin prints goes to its own log. A plugin that never stops printing may not fill the disk.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

/// When the log is this long, it becomes `<name>.old` and a new one starts. So the newest text is always there.
const LONGEST: usize = 1 << 20;

/// Copies until the plugin and everything it started are gone. It keeps reading when the file can't be written, or the
/// plugin would hang in its next `println!`.
pub fn keep(mut from: impl Read, path: &Path) {
    let (mut chunk, mut log) = ([0; 4096], None);
    while let Ok(n @ 1..) = from.read(&mut chunk) {
        if log.is_none() {
            log = open(path).ok();
        }
        if let Some((file, length)) = &mut log {
            *length += n;
            let written = file.write_all(&chunk[..n]);
            if written.is_err() || *length >= LONGEST {
                log = None;
            }
        }
    }
}

/// The log and how long it is.
fn open(path: &Path) -> io::Result<(File, usize)> {
    if fs::metadata(path).is_ok_and(|m| m.len() >= LONGEST as u64) {
        let mut old = path.as_os_str().to_owned();
        old.push(".old");
        fs::rename(path, old)?;
    }
    let file = OpenOptions::new().append(true).create(true).open(path)?;
    let length = file.metadata()?.len().try_into().unwrap_or(LONGEST);
    Ok((file, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_text_and_never_much_more_than_two_megabytes() {
        let folder = std::env::temp_dir().join(format!("cs-win-log-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("plugin.log");
        keep(&b"first\n"[..], &path);
        keep(&b"second\n"[..], &path);
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");

        let endless = io::repeat(b'x').take(5 * LONGEST as u64);
        keep(endless.chain(&b"the end"[..]), &path);
        assert!(fs::read_to_string(&path).unwrap().ends_with("the end"));
        let kept: u64 = fs::read_dir(&folder).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(kept <= 2 * LONGEST as u64 + 8192, "{kept}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
