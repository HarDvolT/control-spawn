//! The core's last words about OpenRGB: which program listens, when its plugin started, how many devices that told of,
//! and what was refused. A small file, so that a test that went wrong can be understood afterwards. No names of devices,
//! no addresses and no keys go in here.
//!
//! A thread of its own writes it, so that a slow or full disk holds up nothing. What can't be written is lost.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The file stays under this. When it is full it starts over, so the newest words are there.
const MOST: u64 = 1024 * 1024;
const LONGEST_LINE: usize = 300;
/// Lines that wait for the disk. More are dropped.
const WAITING: usize = 256;

/// Where to say something. Without a file, nothing is kept.
#[derive(Debug, Clone)]
pub struct Words {
    lines: Option<SyncSender<(Duration, String)>>,
    since: Instant,
}

impl Default for Words {
    fn default() -> Self {
        Self { lines: None, since: Instant::now() }
    }
}

impl Words {
    /// Adds to this file. The first line says when.
    pub fn into_file(file: PathBuf) -> Self {
        let (lines, said) = sync_channel(WAITING);
        let writes = std::thread::Builder::new().name("words".into()).spawn(move || write(&file, &said));
        let words = Self { lines: writes.is_ok().then_some(lines), since: Instant::now() };
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let version = env!("CARGO_PKG_VERSION");
        words.say(format!("The core {version} started, {unix} seconds after the start of 1970."));
        words
    }

    /// Never waits.
    pub fn say(&self, line: impl AsRef<str>) {
        if let Some(lines) = &self.lines {
            let _ = lines.try_send((self.since.elapsed(), plain(line.as_ref())));
        }
    }
}

/// One line, and without the name of a user in a path.
pub(crate) fn plain(text: &str) -> String {
    let mut rest: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut out = String::new();
    while let Some(at) = after_users(&rest) {
        let after = rest.split_off(at);
        out += &rest;
        out += "...";
        rest = after.find(SLASHES).map_or_else(String::new, |end| after[end..].to_owned());
    }
    out += &rest;
    out.chars().take(LONGEST_LINE).collect()
}

const SLASHES: [char; 2] = ['\\', '/'];

/// Where the user's name starts in the first path with one: `C:\Users\`, `C:/Users/`, or with the slashes doubled, as
/// `{:?}` prints them.
fn after_users(text: &str) -> Option<usize> {
    // Lower case ASCII keeps every letter at its place.
    let low = text.to_ascii_lowercase();
    low.match_indices("users").find_map(|(at, users)| {
        let after = &low[at + users.len()..];
        let name = after.trim_start_matches(SLASHES);
        (low[..at].ends_with(SLASHES) && name.len() < after.len()).then(|| low.len() - name.len())
    })
}

/// Until nobody can say anything any more. The same words twice in a row are written once.
fn write(file: &Path, said: &Receiver<(Duration, String)>) {
    let mut last = String::new();
    while let Ok((after, line)) = said.recv() {
        if line != last && add(file, &format!("{:.1} s: {line}\n", after.as_secs_f64())).is_ok() {
            last = line;
        }
    }
}

fn add(file: &Path, line: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::metadata(file).is_ok_and(|found| found.len() + line.len() as u64 > MOST) {
        return fs::write(file, line);
    }
    OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(file: &Path, lines: &[&str]) {
        let (say, said) = sync_channel(lines.len());
        for line in lines {
            say.send((Duration::from_millis(1500), (*line).to_owned())).unwrap();
        }
        drop(say);
        write(file, &said);
    }

    #[test]
    fn the_file_stays_small_and_a_line_is_not_said_twice_in_a_row() {
        let folder = std::env::temp_dir().join(format!("controlspawn-words-{}", std::process::id()));
        let file = folder.join("last-words.txt");
        written(&file, &["One.", "One.", "Two.", "One."]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "1.5 s: One.\n1.5 s: Two.\n1.5 s: One.\n");

        fs::write(&file, vec![b'x'; MOST as usize - 5]).unwrap();
        written(&file, &["Newest."]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "1.5 s: Newest.\n");

        // A file that can't be written stops nothing.
        written(&folder, &["Lost."]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_has_no_user_s_name_in_it() {
        let found = plain("Close C:\\Users\\Somebody Made Up\\tool.exe,\r\nor c:\\USERS\\other");
        assert_eq!(found, r"Close C:\Users\...\tool.exe,  or c:\USERS\...");
        for (path, wanted) in [
            ("C:/Users/Jane/a.exe", "C:/Users/.../a.exe"),
            (r#"at "C:\\Users\\Jane Doe\\a.exe""#, r#"at "C:\\Users\\...\\a.exe""#),
            (r"\\?\c:\users/Jane\a and D:/USERS//Jane/b", r"\\?\c:\users/...\a and D:/USERS//.../b"),
            ("The users of C:/Users", "The users of C:/Users"),
        ] {
            assert_eq!(plain(path), wanted);
        }
        assert_eq!(plain(&"é".repeat(500)).chars().count(), LONGEST_LINE);
        Words::default().say("Nobody keeps this.");
    }
}
