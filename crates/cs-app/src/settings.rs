//! The window's own settings: the file they are kept in, and what the Settings page says, About included.
//!
//! Nothing here changes Windows. "Start with Windows" is only a trait with a pretend switch behind it.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};

use crate::health::Service;
use crate::scale::Scale;
use crate::start;
use crate::state::State;

/// Ours are a few dozen bytes. A file far over that isn't ours, and isn't read into memory.
const MOST: u64 = 64 * 1024;

/// The page, as the window numbers it.
pub const SETTINGS: i32 = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub scale: Scale,
    /// None until the user chooses: Windows' own setting counts then.
    pub less_motion: Option<bool>,
    /// Kept from the start, though there is no tray to close to yet.
    pub close_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { scale: Scale::Celsius, less_motion: None, close_to_tray: true }
    }
}

/// Where the window keeps what is the user's: beside the core's folder.
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|base| !base.is_empty())?;
    Some(PathBuf::from(base).join("Control Spawn"))
}

pub fn file() -> Option<PathBuf> {
    Some(folder()?.join("window").join("settings.json"))
}

/// The settings, and whether something in the file couldn't be read. No file is no trouble.
pub fn load(file: &Path) -> (Settings, bool) {
    let mut settings = Settings::default();
    let mut text = Vec::new();
    if let Err(error) = File::open(file).and_then(|open| open.take(MOST + 1).read_to_end(&mut text)) {
        return (settings, error.kind() != io::ErrorKind::NotFound);
    }
    // Notepad may put a mark at the start.
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text);
    let read = (text.len() as u64 <= MOST).then(|| serde_json::from_slice::<Map<String, Value>>(text).ok()).flatten();
    let Some(read) = read else { return (settings, true) };
    // One at a time, so that one bad value doesn't lose the others.
    let mut damaged = false;
    if let Some(value) = read.get("temperature") {
        match value.as_str().and_then(Scale::parse) {
            Some(scale) => settings.scale = scale,
            None => damaged = true,
        }
    }
    match read.get("lessMotion") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(less)) => settings.less_motion = Some(*less),
        Some(_) => damaged = true,
    }
    match read.get("closeToTray") {
        None => {}
        Some(Value::Bool(close)) => settings.close_to_tray = *close,
        Some(_) => damaged = true,
    }
    (settings, damaged)
}

impl Settings {
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let all = json!({
            "temperature": self.scale.key(),
            "lessMotion": self.less_motion,
            "closeToTray": self.close_to_tray,
        });
        write_whole(file, &serde_json::to_vec_pretty(&all)?)
    }
}

/// Written to a new file beside the old one, put on the disk, and only then put in its place. After a crash there is the
/// old file or the new one, never half of one.
pub fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = file.parent().ok_or_else(|| io::Error::other("the file has no folder"))?;
    std::fs::create_dir_all(folder)?;
    // With a name of its own, so two windows don't write into each other's.
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    new.write_all(bytes)?;
    new.as_file().sync_all()?;
    new.persist(file).map_err(|error| error.error)?;
    Ok(())
}

/// Whether the window starts when the user signs in. Nothing real does this yet.
pub trait Autostart: Send + Sync {
    fn is_on(&self) -> bool;
    fn turn(&self, on: bool) -> Result<(), String>;
}

/// The pretend PC's: it only remembers.
#[derive(Debug, Default)]
pub struct PretendAutostart {
    on: AtomicBool,
    refuses: bool,
}

impl PretendAutostart {
    /// `refuses` for a Windows that says no.
    pub fn new(on: bool, refuses: bool) -> Self {
        PretendAutostart { on: AtomicBool::new(on), refuses }
    }
}

impl Autostart for PretendAutostart {
    fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    fn turn(&self, on: bool) -> Result<(), String> {
        if self.refuses {
            return Err("this pretend Windows says no".into());
        }
        self.on.store(on, Ordering::Relaxed);
        Ok(())
    }
}

/// What the page is worked out from, besides the state.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub settings: Settings,
    /// Windows asks programs to hold still. None when it couldn't be asked: not Windows, or no answer.
    pub windows_less: Option<bool>,
    pub tray: bool,
    /// None where nothing can start the window with Windows.
    pub start: Option<bool>,
    pub start_refused: bool,
    pub pretend: bool,
    pub unreadable: bool,
    pub unsaved: bool,
}

impl Facts {
    /// The user's choice, and until there is one what Windows asks for.
    pub fn still(&self) -> bool {
        self.settings.less_motion.or(self.windows_less).unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub fahrenheit: bool,
    /// The processor now, in both, or only the signs when there is no reading.
    pub celsius_says: String,
    pub fahrenheit_says: String,
    pub sample: &'static str,
    /// 0 like Windows, 1 less, 2 full.
    pub motion: i32,
    pub motion_words: &'static str,
    pub tray_on: bool,
    pub tray_can: bool,
    pub tray_words: &'static str,
    pub start_on: bool,
    pub start_can: bool,
    pub start_words: &'static str,
    /// Trouble with the file, or empty.
    pub file: &'static str,
}

pub fn page(facts: &Facts, state: &State) -> Page {
    let settings = &facts.settings;
    // Old numbers would look like new ones here.
    let now = state.system.cpu_temp.filter(|t| state.service == Service::Live && t.is_finite() && *t > 0.0);
    let says = |scale: Scale| now.map_or(scale.symbol().to_owned(), |t| scale.short(t));
    let motion_words = match (settings.less_motion, facts.windows_less) {
        (Some(true), _) => "Colours jump and panels don't glide, whatever Windows says.",
        // Slint follows Windows by itself, so the choice here is sure only for the lights.
        (Some(false), Some(true)) => "The lights fade. Windows asks for less motion, so panels may still hold still.",
        (Some(false), Some(false)) => "Colours and panels glide.",
        (Some(false), None) => "The lights fade. This preview couldn't ask Windows, so panels may hold still.",
        (None, Some(true)) => "Windows asks for less motion, so colours jump and panels don't glide.",
        (None, Some(false)) => "Windows lets things move, so colours and panels glide.",
        (None, None) => "This preview couldn't ask Windows, so the lights fade until you choose.",
    };
    let tray_words = match (facts.tray, settings.close_to_tray) {
        (false, _) => "There is no tray icon yet, so closing the window ends it. Your choice is kept for later.",
        (true, true) => "Closing the window keeps Control Spawn in the tray.",
        (true, false) => "Closing the window ends Control Spawn.",
    };
    let start_words = match facts.start {
        None => "This preview can't start with Windows yet.",
        _ if facts.start_refused => "Windows didn't take that. Nothing changed.",
        _ if facts.pretend => "A pretend switch: nothing in Windows changes.",
        Some(true) => "Control Spawn starts when you sign in.",
        Some(false) => "Control Spawn starts only when you open it.",
    };
    let file = if facts.unsaved {
        "That couldn't be saved. It holds until the window closes."
    } else if facts.unreadable {
        "Some of what was saved can't be read, so the usual is used there. Changing a setting writes the file anew."
    } else {
        ""
    };
    Page {
        fahrenheit: settings.scale == Scale::Fahrenheit,
        celsius_says: says(Scale::Celsius),
        fahrenheit_says: says(Scale::Fahrenheit),
        sample: if now.is_some() { "Your processor now, in each." } else { "There is no temperature to show it with now." },
        motion: match settings.less_motion {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        },
        motion_words,
        tray_on: settings.close_to_tray,
        tray_can: facts.tray,
        tray_words,
        start_on: facts.start == Some(true),
        start_can: facts.start.is_some(),
        start_words,
        file,
    }
}

/// Shows the folder in Windows' file manager, and says how that went.
pub fn open_data(pretend: bool, folder: Option<&Path>) -> &'static str {
    match folder {
        _ if pretend => "This is a pretend PC: nothing was opened.",
        None => "Windows doesn't say where your files are.",
        Some(folder) if !folder.is_dir() => "There is no folder yet. It is made when something is first saved.",
        Some(folder) if start::folder(folder) => "The folder is opening.",
        Some(_) => "Windows couldn't open the folder.",
    }
}

pub const ABOUT: &str = "A first look at the new Control Spawn, written in Rust. It only shows what today's app does. It \
                         changes only the devices of its own plugins, and the lights of the PC when you let it.";
/// What isn't among the texts below, said openly.
pub const NOT_INSIDE: &str = "The window is made with Slint, under its royalty-free licence, and its letters are Geist. \
                              The licence texts of the Rust libraries, and of Skia which draws it, aren't inside this \
                              preview yet.";

/// The licences whose texts the program carries: what the button says, and the text.
pub const LICENCES: [(&str, &str); 2] = [
    ("Control Spawn's licence (MPL-2.0)", include_str!("../../../LICENSE")),
    ("The Geist font's licence (OFL 1.1)", include_str!("../assets/Geist-OFL.txt")),
];

pub fn version() -> String {
    format!("Preview, version {}", env!("CARGO_PKG_VERSION"))
}

/// A licence's text to fit a narrow panel: its lines joined into paragraphs, without the rules and boxes drawn with
/// signs. The words stay as they are.
pub fn paragraphs(text: &str) -> Vec<String> {
    let mut all = vec![String::new()];
    for line in text.lines() {
        let line = line.trim().trim_matches('*').trim();
        let open = all.last_mut();
        if line.chars().all(|c| matches!(c, '=' | '-' | '*')) {
            if open.is_some_and(|open| !open.is_empty()) {
                all.push(String::new());
            }
        } else if let Some(open) = open {
            if !open.is_empty() {
                open.push(' ');
            }
            open.push_str(line);
        }
    }
    all.retain(|paragraph| !paragraph.is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    /// A folder of the test's own, empty.
    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("controlspawn-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn what_is_saved_comes_back() {
        let folder = scratch("kept");
        let file = folder.join("in").join("settings.json");
        assert_eq!(load(&file), (Settings::default(), false), "no file yet is no trouble");
        let chosen = Settings { scale: Scale::Fahrenheit, less_motion: Some(false), close_to_tray: false };
        chosen.save(&file).unwrap();
        assert_eq!(load(&file), (chosen, false));
        // Saving again takes the old file's place, and nothing else is left beside it.
        Settings::default().save(&file).unwrap();
        assert_eq!(load(&file), (Settings::default(), false));
        assert_eq!(std::fs::read_dir(folder.join("in")).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_file_is_said_and_what_can_be_read_is_kept() {
        let folder = scratch("damaged");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.json");
        let huge = format!("{{\"temperature\":\"fahrenheit\"}}{}", " ".repeat(MOST as usize));
        for text in ["", "{ broken", "[1]", "null", huge.as_str()] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(load(&file), (Settings::default(), true), "{} bytes", text.len());
        }
        std::fs::write(&file, r#"{"temperature":"fahrenheit","lessMotion":"yes","closeToTray":false}"#).unwrap();
        let (read, damaged) = load(&file);
        assert!(damaged);
        assert_eq!(read, Settings { scale: Scale::Fahrenheit, less_motion: None, close_to_tray: false });
        std::fs::write(&file, "\u{feff}{\"lessMotion\":true,\"somethingNewer\":7}").unwrap();
        assert_eq!(load(&file), (Settings { less_motion: Some(true), ..Settings::default() }, false));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_save_that_fails_says_so_and_leaves_no_rubbish() {
        let folder = scratch("fails");
        // A folder stands where the file should go.
        let file = folder.join("settings.json");
        std::fs::create_dir_all(file.join("something")).unwrap();
        assert!(Settings::default().save(&file).is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn motion_follows_windows_until_the_user_chooses() {
        let state = demo::state("Gaming");
        for (chosen, windows, still, motion) in [
            (None, None, false, 0),
            (None, Some(false), false, 0),
            (None, Some(true), true, 0),
            (Some(false), Some(true), false, 2),
            (Some(true), Some(false), true, 1),
        ] {
            let settings = Settings { less_motion: chosen, ..Settings::default() };
            let facts = Facts { settings, windows_less: windows, ..Facts::default() };
            assert_eq!((facts.still(), page(&facts, &state).motion), (still, motion), "{chosen:?} {windows:?}");
        }
    }

    #[test]
    fn the_page_promises_only_what_is_sure() {
        let words = |less_motion, windows_less| {
            let settings = Settings { less_motion, ..Settings::default() };
            page(&Facts { settings, windows_less, ..Facts::default() }, &State::default()).motion_words
        };
        assert!(words(Some(false), Some(true)).contains("may still hold still"));
        assert!(!words(Some(false), None).contains("panels glide"));
        // Only without an answer does it say that Windows couldn't be asked.
        for chosen in [None, Some(true), Some(false)] {
            for windows in [Some(true), Some(false)] {
                assert!(!words(chosen, windows).contains("couldn't ask"), "{chosen:?} {windows:?}");
            }
        }
        assert!(words(None, None).contains("couldn't ask Windows"));
    }

    #[test]
    fn the_temperature_tiles_show_a_reading_only_when_there_is_one() {
        let shown = page(&Facts::default(), &demo::state("Gaming"));
        assert_eq!((shown.celsius_says.as_str(), shown.fahrenheit_says.as_str()), ("48°", "118°"));
        for name in ["old", "sensor-lost", "no-service", "loading"] {
            let shown = page(&Facts::default(), &demo::in_state(name, "Gaming").unwrap());
            assert_eq!((shown.celsius_says.as_str(), shown.fahrenheit_says.as_str()), ("°C", "°F"), "{name}");
        }
    }

    #[test]
    fn what_cannot_be_done_is_greyed_and_says_why() {
        let state = State::default();
        let none = page(&Facts::default(), &state);
        assert!(!none.tray_can && none.tray_on && none.tray_words.contains("no tray"));
        assert!(!none.start_can && !none.start_on && none.start_words.contains("yet"));
        let tray = page(&Facts { tray: true, ..Facts::default() }, &state);
        assert!(tray.tray_can && tray.tray_words.contains("in the tray"));
        let pretend = page(&Facts { start: Some(true), pretend: true, ..Facts::default() }, &state);
        assert!(pretend.start_can && pretend.start_on && pretend.start_words.contains("pretend"));
        assert!(page(&Facts { unreadable: true, ..Facts::default() }, &state).file.contains("can't be read"));
        assert!(page(&Facts { unsaved: true, unreadable: true, ..Facts::default() }, &state).file.contains("saved"));
    }

    #[test]
    fn the_pretend_autostart_only_remembers() {
        let start = PretendAutostart::default();
        assert!(!start.is_on());
        start.turn(true).unwrap();
        assert!(start.is_on());
        let no = PretendAutostart::new(false, true);
        assert!(no.turn(true).is_err() && !no.is_on());
    }

    #[test]
    fn the_folder_is_not_opened_when_it_should_not_be() {
        assert!(open_data(true, None).contains("pretend"));
        assert!(open_data(false, None).contains("doesn't say"));
        assert!(open_data(false, Some(&scratch("none"))).contains("no folder yet"));
    }

    #[test]
    fn the_licences_are_inside_and_read_as_paragraphs() {
        let [mpl, font] = LICENCES.map(|(_, text)| paragraphs(text));
        assert_eq!(mpl[0], "Mozilla Public License Version 2.0");
        assert!(mpl.iter().any(|p| p.starts_with("1.1. \"Contributor\" means each individual")), "{:?}", &mpl[..4]);
        assert!(font.iter().any(|p| p.contains("SIL OPEN FONT LICENSE Version 1.1")));
        assert_eq!(paragraphs("a\nb\n\n---\n* c  *\n"), ["a b", "c"]);
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let shown = page(&Facts::default(), &state);
            crate::nothing::nameless(&crate::nothing::said(&shown));
        }
    }
}
