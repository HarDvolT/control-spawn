//! What a plugin prints goes to its own log, each line made fit to be written first. A plugin that never stops printing
//! may not fill the disk, and one that never ends a line may not fill the memory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

/// Takes one line, without its line break, and gives what may be written of it.
// Only `Boxed` names it, and that is Windows only.
#[cfg(windows)]
pub type Clean = std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>;

/// When the log is this long, it becomes `<name>.old` and a new one starts. So the newest text is always there.
const LONGEST: usize = 1 << 20;
/// A longer line is left out, all of it. Writing its start could write half of a key: the cut may go through one, and
/// half a key isn't found. So `clean` only ever sees whole lines.
const LONGEST_LINE: usize = 8 << 10;
const LEFT_OUT: &str = "[a line longer than 8 KB was left out]";

/// Copies until the plugin and everything it started are gone. It keeps reading when the file can't be written, or the
/// plugin would hang in its next `println!`.
pub fn keep(mut from: impl Read, path: &Path, clean: &dyn Fn(&str) -> String) {
    // A line is only written once it is whole, because a key may come in two pieces.
    let (mut chunk, mut line, mut too_long, mut log) = ([0; 4096], Vec::new(), false, None);
    while let Ok(n @ 1..) = from.read(&mut chunk) {
        for piece in chunk[..n].split_inclusive(|&byte| byte == b'\n') {
            let (text, ends) = match piece.strip_suffix(b"\n") {
                Some(text) => (text, true),
                None => (piece, false),
            };
            if !too_long {
                if line.len() + text.len() > LONGEST_LINE {
                    too_long = true;
                    line.clear();
                    // Said at once: its end may never come.
                    add(&mut log, path, LEFT_OUT);
                } else {
                    line.extend_from_slice(text);
                    if ends {
                        add(&mut log, path, &cleaned(&line, clean));
                        line.clear();
                    }
                }
            }
            too_long &= !ends;
        }
    }
    if !line.is_empty() {
        add(&mut log, path, &cleaned(&line, clean));
    }
}

fn cleaned(line: &[u8], clean: &dyn Fn(&str) -> String) -> String {
    clean(&String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)))
}

/// Adds a line, if the file lets us. The next line tries again.
fn add(log: &mut Option<(File, usize)>, path: &Path, line: &str) {
    if log.is_none() {
        *log = open(path).ok();
    }
    if let Some((file, length)) = log {
        let line = format!("{line}\n");
        *length += line.len();
        let written = file.write_all(line.as_bytes());
        if written.is_err() || *length >= LONGEST {
            *log = None;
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
    use std::path::PathBuf;

    use super::*;

    const KEY: &str = "made-up-key-for-this-test";

    fn hides(line: &str) -> String {
        line.replace(KEY, "[hidden]")
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("cs-win-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// What the log holds after a plugin printed this.
    fn written(name: &str, printed: impl Read) -> String {
        let folder = folder(name);
        let path = folder.join("plugin.log");
        keep(printed, &path, &hides);
        let text = fs::read_to_string(path).unwrap();
        fs::remove_dir_all(folder).unwrap();
        text
    }

    #[test]
    fn a_key_in_a_line_is_not_written() {
        let printed = format!("the key is {KEY}.\r\n\nnext\n");
        assert_eq!(written("line", printed.as_bytes()), "the key is [hidden].\n\nnext\n");
    }

    #[test]
    fn a_key_that_comes_in_two_pieces_is_not_written() {
        // A chain gives each part in a read of its own.
        let (start, end) = KEY.split_at(9);
        let printed = start.as_bytes().chain(end.as_bytes()).chain(&b"\n"[..]);
        assert_eq!(written("pieces", printed), "[hidden]\n");
    }

    #[test]
    fn a_key_at_the_end_without_a_line_break_is_not_written() {
        let printed = format!("first\n{KEY}");
        assert_eq!(written("end", printed.as_bytes()), "first\n[hidden]\n");
    }

    #[test]
    fn nothing_of_a_line_that_is_far_too_long_is_written() {
        // One key across the limit, more of them far past it.
        let start = "x".repeat(LONGEST_LINE - 9);
        let printed = format!("{start}{}\nnext {KEY}\n", KEY.repeat(2000));
        assert_eq!(written("long", printed.as_bytes()), format!("{LEFT_OUT}\nnext [hidden]\n"));

        let endless = io::repeat(b'x').take(3 * LONGEST as u64);
        assert_eq!(written("endless", endless), format!("{LEFT_OUT}\n"));

        let longest = "y".repeat(LONGEST_LINE);
        assert_eq!(written("longest", format!("{longest}\n").as_bytes()), format!("{longest}\n"));
    }

    #[test]
    fn bytes_that_are_not_text_stop_nothing() {
        let printed = &b"a \xff\xfe b\nnext\n"[..];
        assert_eq!(written("bytes", printed), "a \u{fffd}\u{fffd} b\nnext\n");
    }

    #[test]
    fn keeps_reading_when_the_file_can_t_be_written() {
        // A folder is where the file should be.
        let folder = folder("shut");
        let mut printed = io::Cursor::new("a line\n".repeat(2000));
        keep(&mut printed, &folder, &hides);
        assert_eq!(printed.position(), printed.get_ref().len() as u64);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn keeps_the_newest_text_and_never_much_more_than_two_megabytes() {
        let folder = folder("newest");
        let path = folder.join("plugin.log");
        keep(&b"first\n"[..], &path, &hides);
        keep(&b"second\n"[..], &path, &hides);
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");

        let much = format!("{}\n", "x".repeat(999)).repeat(5 * LONGEST / 1000);
        keep(much.as_bytes().chain(&b"the end"[..]), &path, &hides);
        assert!(fs::read_to_string(&path).unwrap().ends_with("the end\n"));
        let kept: u64 = fs::read_dir(&folder).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
        assert!(kept <= 2 * LONGEST as u64 + 8192, "{kept}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
