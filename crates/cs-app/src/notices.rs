//! The Windows notices of the bell: who sends them, and which kinds the user switched off.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use crate::alerts::{KINDS, Kind};

/// How Windows knows who sends. It has to be on a Start menu shortcut, which no installer of ours does yet. Without
/// that Windows drops the notice without a word.
#[cfg(windows)]
const APP_ID: &str = "ControlSpawn.Preview";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: Kind,
    pub title: String,
    pub words: String,
}

pub trait Notifier: Send + Sync {
    fn show(&self, notice: &Notice) -> Result<(), String>;
}

#[cfg(windows)]
struct Toasts;

#[cfg(windows)]
impl Notifier for Toasts {
    fn show(&self, notice: &Notice) -> Result<(), String> {
        let toast = tauri_winrt_notification::Toast::new(APP_ID).title(&notice.title).text1(&notice.words);
        toast.show().map_err(|error| error.to_string())
    }
}

/// The one that really sends. None where there is no Windows.
pub fn windows() -> Option<Box<dyn Notifier>> {
    #[cfg(windows)]
    {
        Some(Box::new(Toasts))
    }
    #[cfg(not(windows))]
    None
}

/// What the page says under the switches.
pub fn words(pretend: bool, can_send: bool, failed: bool) -> &'static str {
    if pretend {
        "This is a pretend PC, so no notice is sent."
    } else if !can_send {
        "Notices need Windows, so none is sent here."
    } else if failed {
        "Windows didn't take the last notice. The list above is still right."
    } else {
        "Windows may not show them yet, because no installer introduces this preview to it."
    }
}

/// The kinds that are switched off. Everything else is told.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Muted(BTreeSet<Kind>);

impl Muted {
    pub fn has(&self, kind: Kind) -> bool {
        self.0.contains(&kind)
    }

    pub fn set(&mut self, kind: Kind, off: bool) {
        if off {
            self.0.insert(kind);
        } else {
            self.0.remove(&kind);
        }
    }

    /// From names with commas between them. A name nobody knows is left out.
    pub fn parse(names: &str) -> Muted {
        Muted(names.split(',').filter_map(|name| Kind::parse(name.trim())).collect())
    }

    /// A file that is missing or damaged switches nothing off: better a notice too many.
    pub fn load(file: &Path) -> Muted {
        let off: Option<Vec<String>> = std::fs::read(file).ok().and_then(|text| serde_json::from_slice(&text).ok());
        Muted(off.iter().flatten().filter_map(|name| Kind::parse(name)).collect())
    }

    /// Written beside the old file and then put in its place, so half a file is never read.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        let off: Vec<&str> = KINDS.into_iter().filter(|kind| self.has(*kind)).map(Kind::key).collect();
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec(&off)?)?;
        std::fs::rename(new, file)
    }
}

/// Where the switches are kept: the user's own folder, beside the core's.
pub fn file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("Control Spawn").join("window").join("notices-off.json"))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;
    use crate::alerts::Log;
    use crate::demo;

    #[derive(Default)]
    struct Pretend(Mutex<Vec<String>>);

    impl Notifier for Pretend {
        fn show(&self, notice: &Notice) -> Result<(), String> {
            self.0.lock().unwrap().push(notice.title.clone());
            Ok(())
        }
    }

    #[test]
    fn what_is_due_goes_to_whoever_sends() {
        let (to, mut log) = (Pretend::default(), Log::default());
        let state = demo::in_state("fan-stopped", "Gaming").unwrap();
        for second in 0..60 {
            for notice in log.update(&state, Duration::from_secs(second), &Muted::default()) {
                to.show(&notice).unwrap();
            }
        }
        assert_eq!(*to.0.lock().unwrap(), ["Radiator is not turning"]);
    }

    #[test]
    fn the_switches_are_kept() {
        let folder = std::env::temp_dir().join(format!("controlspawn-notices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let file = folder.join("in").join("off.json");
        assert_eq!(Muted::load(&file), Muted::default(), "no file yet");
        let muted = Muted::parse("heat, devices,nonsense");
        assert!(muted.has(Kind::Heat) && muted.has(Kind::Devices) && !muted.has(Kind::Fans));
        muted.save(&file).unwrap();
        assert_eq!(Muted::load(&file), muted);
        // Saving again takes the old file's place.
        Muted::default().save(&file).unwrap();
        assert_eq!(Muted::load(&file), Muted::default());
        std::fs::write(&file, "{ broken").unwrap();
        assert_eq!(Muted::load(&file), Muted::default());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_page_says_why_nothing_arrives() {
        assert!(words(true, true, true).contains("pretend"));
        assert!(words(false, false, false).contains("Windows"));
        assert!(words(false, true, true).contains("didn't take"));
        assert!(words(false, true, false).contains("installer"));
    }
}
