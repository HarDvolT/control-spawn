//! What the user typed in for a plugin. Settings are plain JSON, one file for each plugin. Secrets are files of their
//! own, locked by a [`Vault`]. The plugin's own folder has none of this, so it can't change it behind our back.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cs_ipc::core::{Asked, FromScene, LightPart, LightsLook};
use cs_model::{DeviceId, MOST_LIGHTS, MOST_ZONES, PluginId};
pub use cs_plugin_protocol::limits::LONGEST_SECRET;
use cs_rules::NotLoaded;
use serde_json::{Map, Value, json};

use crate::lights::Lights;
use crate::rules::{Journal, SavedRules};
use crate::scenes::{SavedScenes, check_name};
use crate::standing;

/// Far more than any of our files can hold of its own.
const LONGEST: u64 = 1024 * 1024;
/// Behind the name of a file that is damaged.
const ASIDE: [&str; 3] = ["damaged", "damaged-2", "damaged-3"];

/// Locks a text for this account. On Windows that is Windows' own key.
pub trait Vault: Send + Sync {
    /// `purpose` has to be the same to open it again.
    fn seal(&self, text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>>;
    fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>>;
}

/// What `lights.json` holds. Each entry is read by itself: one that is damaged, or from a newer version, doesn't lose
/// the others.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedLights {
    /// The core sets the lights of the PC.
    pub on: bool,
    pub look: LightsLook,
    /// The parts with a look of their own.
    pub own: BTreeMap<LightPart, LightsLook>,
    /// `pumpLights` in the file: how many lights at the start of the board's first connector are the pump's. 0 says
    /// there is none. Only written there by hand. Without it, [`crate::places::pieces`] guesses.
    pub pump_lights: Option<u16>,
    /// How many lights the user said hang on a connector, by device and zone.
    pub connectors: BTreeMap<(DeviceId, u8), Asked>,
    /// Which of the looks a scene set.
    pub from_scene: FromScene,
    /// Entries of `connectors` that can't be used here. Written back as they were, and never sent.
    other_connectors: Map<String, Value>,
    /// Entries of `parts` that can't be used here, written back as they were.
    other_parts: Map<String, Value>,
    /// The same for everything else in the file.
    other: Map<String, Value>,
}

impl SavedLights {
    /// The part follows the whole PC again. With None all of them do.
    pub fn follow(&mut self, part: Option<LightPart>) {
        let Some(part) = part else {
            self.own.clear();
            self.other_parts.clear();
            self.from_scene.parts.clear();
            return;
        };
        self.own.remove(&part);
        self.from_scene.parts.remove(&part);
        if let Value::String(name) = json!(part) {
            self.other_parts.remove(&name);
        }
    }

    /// Takes over what the lights show, and nothing else.
    pub fn looks_from(&mut self, other: &SavedLights) {
        self.look.clone_from(&other.look);
        self.own.clone_from(&other.own);
        self.other_parts.clone_from(&other.other_parts);
        self.from_scene.clone_from(&other.from_scene);
    }

    /// What [`SavedLights::looks_from`] takes over is the same.
    pub fn has_looks_of(&self, other: &SavedLights) -> bool {
        self.look == other.look
            && self.own == other.own
            && self.other_parts == other.other_parts
            && self.from_scene == other.from_scene
    }

    pub(crate) fn read(file: Value) -> Self {
        let mut file = match file {
            Value::Object(file) => file,
            // How the first version wrote it: `[on, look]`.
            Value::Array(old) => ["on", "look"].map(String::from).into_iter().zip(old).collect(),
            _ => Map::new(),
        };
        let usable =
            |look: Value| -> Option<LightsLook> { serde_json::from_value(look).ok().filter(|look| Lights::check(look).is_ok()) };
        let look = file.remove("look").and_then(usable);
        // Without a look that can be used, the lights stay off, and the user picks again.
        let on = file.remove("on").and_then(|on| on.as_bool()).unwrap_or(false) && look.is_some();
        let mut saved = Self { on, look: look.unwrap_or_default(), ..Self::default() };
        let from = file.get("fromScene").and_then(|from| serde_json::from_value::<FromScene>(from.clone()).ok());
        if let Some(from) = from.filter(|from| from.names().into_iter().all(|name| check_name(name).is_ok())) {
            saved.from_scene = from;
            file.remove("fromScene");
        }
        saved.pump_lights = file.get("pumpLights").and_then(Value::as_u64).and_then(|n| u16::try_from(n).ok());
        if saved.pump_lights.is_some() {
            file.remove("pumpLights");
        }
        if let Some(Value::Object(parts)) = file.get("parts") {
            for (name, value) in parts {
                let part = serde_json::from_value(Value::String(name.clone())).ok();
                match part.zip(usable(value.clone())) {
                    Some((part, look)) => drop(saved.own.insert(part, look)),
                    None => drop(saved.other_parts.insert(name.clone(), value.clone())),
                }
            }
            file.remove("parts");
        }
        if let Some(Value::Object(connectors)) = file.get("connectors") {
            for (name, value) in connectors {
                let asked = serde_json::from_value::<Asked>(value.clone()).ok();
                let asked = asked.filter(|asked| usize::from(asked.lights) <= MOST_LIGHTS);
                match connector(name).zip(asked) {
                    Some((at, asked)) => drop(saved.connectors.insert(at, asked)),
                    None => drop(saved.other_connectors.insert(name.clone(), value.clone())),
                }
            }
            file.remove("connectors");
        }
        saved.other = file;
        saved
    }

    pub(crate) fn write(&self) -> Value {
        let mut file = self.other.clone();
        file.insert("on".into(), self.on.into());
        file.insert("look".into(), json!(self.look));
        let mut parts = self.other_parts.clone();
        for (part, look) in &self.own {
            if let Value::String(name) = json!(part) {
                parts.insert(name, json!(look));
            }
        }
        if !parts.is_empty() {
            file.insert("parts".into(), parts.into());
        }
        if !self.from_scene.is_empty() {
            file.insert("fromScene".into(), json!(self.from_scene));
        }
        if let Some(lights) = self.pump_lights {
            file.insert("pumpLights".into(), lights.into());
        }
        let mut connectors = self.other_connectors.clone();
        for ((device, zone), asked) in &self.connectors {
            connectors.insert(format!("{device}/{zone}"), json!(asked));
        }
        if !connectors.is_empty() {
            file.insert("connectors".into(), connectors.into());
        }
        file.into()
    }
}

/// `<device>/<zone>`, written the one way we write it.
fn connector(name: &str) -> Option<(DeviceId, u8)> {
    let (device, zone) = name.rsplit_once('/')?;
    let number: u8 = zone.parse().ok()?;
    let ours = usize::from(number) < MOST_ZONES && number.to_string() == zone;
    ours.then_some((device.parse().ok()?, number))
}

/// A file that is damaged as a whole is set aside, so that nothing writes over it, and the core starts without it. One
/// that can't be read now is left alone and not written. The user hears of both, in a note.
pub struct Store {
    folder: PathBuf,
    vault: Box<dyn Vault>,
    notes: Mutex<Vec<Note>>,
    /// Files that are there and couldn't be read. Nothing is written to them.
    unread: Arc<Mutex<BTreeSet<PathBuf>>>,
}

struct Note {
    text: String,
    /// Kept, so that it doesn't come back as long as this core runs.
    closed: bool,
}

impl Store {
    pub fn new(folder: PathBuf, vault: impl Vault + 'static) -> Self {
        Self { folder, vault: Box::new(vault), notes: Mutex::default(), unread: Arc::default() }
    }

    /// Where all of it lies.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// What the user should know about files that couldn't be used, until they close it.
    pub fn notes(&self) -> Vec<String> {
        self.all_notes().iter().filter(|note| !note.closed).map(|note| note.text.clone()).collect()
    }

    pub fn close_note(&self, text: &str) {
        self.all_notes().iter_mut().filter(|note| note.text == text).for_each(|note| note.closed = true);
    }

    fn all_notes(&self) -> MutexGuard<'_, Vec<Note>> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, text: String) {
        let mut notes = self.all_notes();
        if notes.iter().all(|note| note.text != text) {
            notes.push(Note { text, closed: false });
        }
    }

    /// None when there is no file, or a damaged one, which is set aside then. With an error it mustn't be written.
    /// `what` and `now` are for the user: what was in it, and what they have instead.
    fn load<T>(
        &self,
        file: &Path,
        what: &str,
        now: &str,
        read: impl FnOnce(&[u8]) -> io::Result<Option<T>>,
    ) -> io::Result<Option<T>> {
        let whole = |text: &Vec<u8>| text.len() as u64 <= LONGEST;
        let used = read_up_to(file, LONGEST).and_then(|text| {
            let Some(text) = text else { return Ok(None) };
            // Some editors put a mark before the text.
            let used = |text: Vec<u8>| read(text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&text));
            match Some(text).filter(whole).map(used).transpose()?.flatten() {
                Some(used) => Ok(Some(used)),
                None => set_aside(file).map(|aside| {
                    self.note(format!("{what} couldn't be read. {now} The old file is kept as {aside}."));
                    None
                }),
            }
        });
        match used {
            Ok(_) => drop(locked(&self.unread).remove(file)),
            Err(_) => drop(locked(&self.unread).insert(file.to_owned())),
        }
        used.inspect_err(|_| {
            self.note(format!(
                "{what} can't be read. The file is left as it is, and nothing new is saved in it until the next start."
            ));
        })
    }

    fn save(&self, file: &Path, bytes: &[u8]) -> io::Result<()> {
        save_unless_unread(&self.unread, file, bytes)
    }

    /// Nothing typed in yet is an empty form. `name` is what the user calls the plugin.
    pub fn settings(&self, plugin: &PluginId, name: &str) -> io::Result<Map<String, Value>> {
        let what = format!("What you typed in for {name}");
        let settings = self.load(&self.settings_file(plugin), &what, "Type it in again on the page Plugins.", |text| {
            Ok(serde_json::from_slice(text).ok())
        });
        settings.map(Option::unwrap_or_default)
    }

    pub fn save_settings(&self, plugin: &PluginId, settings: &Map<String, Value>) -> io::Result<()> {
        self.save(&self.settings_file(plugin), &serde_json::to_vec_pretty(settings)?)
    }

    /// Whether the core sets the lights of the PC, and to what. No file, or one that can't be used, is off.
    pub fn lights(&self) -> SavedLights {
        let now = "Control Spawn leaves them alone until you switch them on again on the page Lighting.";
        let lights = self.load(&self.folder.join("lights.json"), "The settings of your PC's lights", now, |text| {
            let file = serde_json::from_slice(text).ok().filter(|file: &Value| file.is_object() || file.is_array());
            Ok(file.map(SavedLights::read))
        });
        lights.ok().flatten().unwrap_or_default()
    }

    pub fn save_lights(&self, lights: &SavedLights) -> io::Result<()> {
        self.save(&self.folder.join("lights.json"), &serde_json::to_vec_pretty(&lights.write())?)
    }

    /// Whether readings over time are recorded: yes, unless the user switched it off. A damaged file is off too, as they
    /// may have. With an error it is off, and the file mustn't be written.
    pub fn keeps_history(&self) -> io::Result<bool> {
        let file = self.folder.join("history.json");
        let there = file.exists();
        let now = "Nothing new is recorded until you switch it on again on the page Your PC.";
        let on = self.load(&file, "Your choice whether to keep history", now, |text| {
            Ok(serde_json::from_slice::<Value>(text).ok().and_then(|file| file.get("on")?.as_bool()))
        })?;
        let on = on.unwrap_or(!there);
        // The damaged one was set aside, and no file would be on again after a restart.
        if !on && !file.exists() {
            // If this fails, the note has said it all the same.
            let _ = save_keeps_history(&self.folder, false);
        }
        Ok(on)
    }

    /// No file gives the six to begin with.
    pub fn scenes(&self) -> io::Result<SavedScenes> {
        let now = "Control Spawn starts with its own six again.";
        let scenes = self.load(&self.folder.join("scenes.json"), "Your scenes", now, |text| {
            Ok(serde_json::from_slice(text).ok().and_then(SavedScenes::read))
        });
        scenes.map(Option::unwrap_or_default)
    }

    pub fn save_scenes(&self, scenes: &SavedScenes) -> io::Result<()> {
        self.save(&self.folder.join("scenes.json"), &serde_json::to_vec_pretty(&scenes.write())?)
    }

    /// No file is no rules. One from another version is an error: it stays where it is.
    pub fn rules(&self) -> io::Result<SavedRules> {
        let rules = self.load(&self.folder.join("rules.json"), "Your rules", "There are none now.", |text| {
            // Bytes that aren't text are damage.
            match std::str::from_utf8(text).map_err(|_| NotLoaded::Broken).and_then(SavedRules::read) {
                Ok(rules) => Ok(Some(rules)),
                Err(why @ NotLoaded::OtherVersion(_)) => Err(io::Error::other(why)),
                Err(_) => Ok(None),
            }
        });
        rules.map(Option::unwrap_or_default)
    }

    pub fn save_rules(&self, rules: &SavedRules) -> io::Result<()> {
        let text = rules.write().map_err(io::Error::other)?;
        self.save(&self.folder.join("rules.json"), text.as_bytes())
    }

    /// Who is in control. No file is nobody. One from another version is an error: it stays where it is.
    pub fn control(&self) -> io::Result<standing::Saved> {
        let now = "Your lamps stay as they are, and nobody is in control of them.";
        let control = self.load(&self.folder.join("control.json"), "Who set each of your lamps", now, |text| {
            // What isn't JSON reads as null, which is damage.
            match standing::Saved::read(serde_json::from_slice(text).unwrap_or_default()) {
                Ok(saved) => Ok(Some(saved)),
                Err(standing::Unread::OtherVersion) => Err(io::Error::other("control.json is from another version")),
                Err(standing::Unread::Damaged) => Ok(None),
            }
        });
        control.map(Option::unwrap_or_default)
    }

    pub fn save_control(&self, control: &Value) -> io::Result<()> {
        write_control(&self.unread, &self.folder, control)
    }

    /// The same as [`Store::save_control`], for a thread of its own. Says whether it could.
    pub(crate) fn control_writer(&self) -> impl FnMut(&Value) -> bool + Send + 'static {
        let (unread, folder) = (Arc::clone(&self.unread), self.folder.clone());
        move |control| write_control(&unread, &folder, control).is_ok()
    }

    /// What was running. No file, or one that can't be used, is nothing.
    pub fn rule_state(&self) -> Journal {
        let now = "A lamp or a light that a rule had changed may stay as it is.";
        let state = self.load(&self.folder.join("rules-state.json"), "What your rules were doing", now, |text| {
            Ok(serde_json::from_slice(text).ok().filter(Value::is_object).map(Journal::read))
        });
        state.ok().flatten().unwrap_or_default()
    }

    pub fn save_rule_state(&self, state: &Value) -> io::Result<()> {
        self.save(&self.folder.join("rules-state.json"), &serde_json::to_vec_pretty(state)?)
    }

    /// None when there is none.
    pub fn secret(&self, plugin: &PluginId, name: &str) -> io::Result<Option<String>> {
        let Some(sealed) = read_up_to(&self.secret_file(plugin, name), LONGEST)? else { return Ok(None) };
        let text = self.vault.open(&sealed, purpose(plugin, name).as_bytes())?;
        String::from_utf8(text).map(Some).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    }

    /// An empty one is forgotten.
    pub fn save_secret(&self, plugin: &PluginId, name: &str, text: &str) -> io::Result<()> {
        let file = self.secret_file(plugin, name);
        if text.is_empty() {
            return match fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        replace(&file, &self.vault.seal(text.as_bytes(), purpose(plugin, name).as_bytes())?)
    }

    fn settings_file(&self, plugin: &PluginId) -> PathBuf {
        self.folder.join("settings").join(format!("{plugin}.json"))
    }

    /// The manifest allows only small letters, numbers and dashes in a name.
    fn secret_file(&self, plugin: &PluginId, name: &str) -> PathBuf {
        self.folder.join("secrets").join(plugin.as_str()).join(name)
    }
}

fn purpose(plugin: &PluginId, name: &str) -> String {
    format!("controlspawn/{plugin}/{name}")
}

/// None when there is no file. Never takes more than one byte beyond `longest`.
<<<<<<< HEAD
pub(crate) fn read_up_to(file: &Path, longest: u64) -> io::Result<Option<Vec<u8>>> {
    let open = match File::open(file) {
=======
fn read_up_to(file: &Path, longest: u64) -> io::Result<Option<Vec<u8>>> {
    let mut open = File::open(file);
    for _ in 0..5 {
        // Windows' words for a file that another program has open, such as a virus scanner: 32 and 33.
        if !cfg!(windows) || !matches!(&open, Err(error) if matches!(error.raw_os_error(), Some(32 | 33))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        open = File::open(file);
    }
    let open = match open {
>>>>>>> 93445940ffb0783ba22b8d8193de03cef4ddf8bf
        Ok(open) => open,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut text = Vec::new();
    open.take(longest + 1).read_to_end(&mut text)?;
    Ok(Some(text))
}

<<<<<<< HEAD
/// Read by [`Store::keeps_history`], and written from the history's own thread.
pub(crate) fn save_keeps_history(folder: &Path, on: bool) -> io::Result<()> {
    save(&folder.join("history.json"), &serde_json::to_vec(&json!({ "on": on }))?)
}

fn write_control(folder: &Path, control: &Value) -> io::Result<()> {
    save(&folder.join("control.json"), &serde_json::to_vec_pretty(control)?)
=======
fn locked(unread: &Mutex<BTreeSet<PathBuf>>) -> MutexGuard<'_, BTreeSet<PathBuf>> {
    unread.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Behind [`Store::save`], and on its own for a thread that has no [`Store`].
fn save_unless_unread(unread: &Mutex<BTreeSet<PathBuf>>, file: &Path, bytes: &[u8]) -> io::Result<()> {
    if locked(unread).contains(file) {
        return Err(io::Error::other("the old file couldn't be read, so it is left as it is"));
    }
    // What is written must be read back, and not be taken for damaged.
    if bytes.len() as u64 > LONGEST {
        return Err(io::Error::other("there is too much in it"));
    }
    replace(file, bytes)
}

fn write_control(unread: &Mutex<BTreeSet<PathBuf>>, folder: &Path, control: &Value) -> io::Result<()> {
    save_unless_unread(unread, &folder.join("control.json"), &serde_json::to_vec_pretty(control)?)
>>>>>>> 93445940ffb0783ba22b8d8193de03cef4ddf8bf
}

/// Gives a damaged file another name, and says which. Three are kept, then the oldest makes way.
fn set_aside(file: &Path) -> io::Result<String> {
    let written = |to: &PathBuf| fs::metadata(to).and_then(|there| there.modified()).ok();
    let names = ASIDE.map(|end| file.with_extension(end));
    // None is before any time: a name that is still free.
    let to = names.iter().min_by_key(|to| written(to)).ok_or(io::ErrorKind::NotFound)?;
    fs::rename(file, to)?;
    Ok(to.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// The old file stays whole until the new one is, also when the power goes.
pub(crate) fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension("new");
    let mut written = File::create(&new)?;
    written.write_all(bytes)?;
    written.sync_all()?;
    drop(written);
    fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keeper::Keeper;

    /// Turns it around, and notes what it is for. Good enough to see that nothing lies about in the open.
    struct Pretend;
    impl Vault for Pretend {
        fn seal(&self, text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
            Ok([purpose, b"|", &text.iter().rev().copied().collect::<Vec<_>>()].concat())
        }
        fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
            let text = sealed.strip_prefix(purpose).and_then(|rest| rest.strip_prefix(b"|"));
            Ok(text.ok_or(io::ErrorKind::InvalidData)?.iter().rev().copied().collect())
        }
    }

    #[test]
    fn keeps_what_was_typed_and_only_for_that_plugin() {
        let folder = std::env::temp_dir().join(format!("controlspawn-store-{}", std::process::id()));
        let store = Store::new(folder.clone(), Pretend);
        let (router, other): (PluginId, PluginId) = ("com.example.router".parse().unwrap(), "com.example.other".parse().unwrap());
        assert!(store.settings(&router, "Router").unwrap().is_empty() && store.secret(&router, "password").unwrap().is_none());

        let settings = json!({ "address": "192.0.2.1" }).as_object().unwrap().clone();
        store.save_settings(&router, &settings).unwrap();
        store.save_secret(&router, "password", "geheim").unwrap();
        store.save_secret(&router, "password", "geheim2").unwrap();
        assert_eq!(store.settings(&router, "Router").unwrap(), settings);
        assert_eq!(store.secret(&router, "password").unwrap().as_deref(), Some("geheim2"));
        assert!(store.settings(&other, "Other").unwrap().is_empty() && store.secret(&other, "password").unwrap().is_none());

        assert_eq!(store.lights(), SavedLights::default());
        let mut lights = SavedLights { on: true, pump_lights: Some(16), ..SavedLights::default() };
        lights.own.insert(LightPart::Pump, LightsLook { brightness: 0.5, ..LightsLook::default() });
        store.save_lights(&lights).unwrap();
        assert_eq!(store.lights(), lights);

        // A locked file moved to another plugin stays locked.
        let file = |plugin: &str| folder.join("secrets").join(plugin).join("password");
        fs::create_dir_all(file("com.example.other").parent().unwrap()).unwrap();
        fs::copy(file("com.example.router"), file("com.example.other")).unwrap();
        assert!(store.secret(&other, "password").is_err());

        store.save_secret(&router, "password", "").unwrap();
        store.save_secret(&router, "password", "").unwrap();
        assert!(store.secret(&router, "password").unwrap().is_none());
        fs::write(folder.join("settings").join("com.example.router.json"), "{").unwrap();
        assert!(store.settings(&router, "Router").unwrap().is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    fn look(effect: &str) -> Value {
        json!({ "effect": effect, "color": "#112233", "speed": 1.0, "brightness": 1.0 })
    }

    #[test]
    fn a_bad_entry_loses_no_other() {
        let newer = look("Disco");
        let file = json!({
            "on": true,
            "look": look("Static"),
            "parts": { "pump": look("Fire"), "memory": newer, "board": 7, "lid": look("Static") },
            "pumpLights": "twelve",
            "later": [1],
        });
        let mut saved = SavedLights::read(file.clone());
        assert!(saved.on && saved.pump_lights.is_none());
        assert_eq!(saved.own.keys().collect::<Vec<_>>(), [&LightPart::Pump]);
        assert_eq!(saved.write(), file, "what we can't use stays as it was");

        // A new look for a part takes the place of what couldn't be used, and following drops it.
        saved.own.insert(LightPart::Memory, LightsLook::default());
        saved.follow(Some(LightPart::Board));
        let parts = saved.write()["parts"].clone();
        assert_eq!(parts["memory"]["effect"], "Static");
        assert!(parts.get("board").is_none() && parts["lid"] == look("Static"));
        saved.follow(None);
        assert_eq!(saved.write().get("parts"), None);

        // The look of the whole PC is damaged: the lights stay off, and the parts are kept.
        let saved = SavedLights::read(json!({ "on": true, "look": 7, "parts": { "pump": look("Fire") } }));
        assert!(!saved.on && saved.look == LightsLook::default() && saved.own.len() == 1);
        for damaged in [json!(null), json!("on"), json!([]), json!({ "parts": [1] })] {
            assert!(!SavedLights::read(damaged).on);
        }
    }

    #[test]
    fn a_bad_connector_loses_no_other() {
        let good = json!({ "lights": 30, "state": "taken" });
        let file = json!({
            "on": false,
            "look": look("Static"),
            "connectors": {
                "com.example.lights:board/1": good,
                "com.example.lights:board/2": { "lights": 1025, "state": "waiting" },
                "com.example.lights:board/3": { "lights": 30, "state": "again" },
                "com.example.lights:board/4": { "lights": 30, "state": "waiting", "more": 1 },
                "com.example.lights:board/5": { "lights": -1, "state": "waiting" },
                "com.example.lights:board/6": 30,
                "com.example.lights:board/64": good,
                "com.example.lights:board/07": good,
                "com.example.lights:board": good,
                "no colon/1": good,
            },
        });
        let saved = SavedLights::read(file.clone());
        let used: Vec<_> = saved.connectors.keys().map(|(device, zone)| (device.local(), *zone)).collect();
        assert_eq!(used, [("board", 1)]);
        assert_eq!(saved.write(), file, "what we can't use stays as it was");
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_said_once() {
        let folder = std::env::temp_dir().join(format!("controlspawn-scenes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let store = Store::new(folder.clone(), Pretend);
        let file = folder.join("scenes.json");
        let aside = |end: &str| fs::read_to_string(file.with_extension(end)).ok();
        assert_eq!(store.scenes().unwrap(), SavedScenes::default());
        assert!(!file.exists(), "reading writes nothing");

        let mut scenes = SavedScenes::default();
        scenes.delete("Away").unwrap();
        store.save_scenes(&scenes).unwrap();
        assert_eq!((store.scenes().unwrap(), store.notes()), (scenes, vec![]));

        let too_long = format!(r#"{{"scenes":[]{}}}"#, " ".repeat(LONGEST as usize));
        let damaged = ["{", "[]", r#"{"scenes":7}"#, too_long.as_str(), ""];
        for (i, text) in damaged.into_iter().enumerate() {
            fs::write(&file, text).unwrap();
            // As if a day lay between them.
            let then = std::time::UNIX_EPOCH + Duration::from_secs(86_400 * (1 + i as u64));
            File::options().write(true).open(&file).unwrap().set_modified(then).unwrap();
            assert_eq!(store.scenes().unwrap(), SavedScenes::default());
            assert!(!file.exists());
            assert_eq!(aside(ASIDE[i % 3]).as_deref(), Some(text));
        }
        assert_eq!(aside("damaged-3").as_deref(), Some(damaged[2]), "the oldest made way");
        let notes = store.notes();
        assert_eq!(notes.len(), 3);
        assert!(notes[0].starts_with("Your scenes couldn't be read.") && notes[0].ends_with("kept as scenes.damaged."));
        assert!(notes[1].ends_with("scenes.damaged-2."));

        // A closed one stays closed.
        store.close_note(&notes[0]);
        store.note(notes[0].clone());
        assert_eq!(store.notes(), notes[1..]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_choice_about_history_stays_off_after_a_restart() {
        let folder = std::env::temp_dir().join(format!("controlspawn-keeps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let file = folder.join("history.json");
        let store = || Store::new(folder.clone(), Pretend);
        assert!(store().keeps_history().unwrap() && !file.exists(), "no file is on, and reading writes nothing");

        for damaged in ["{", "[]", r#"{"on":"yes"}"#, ""] {
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(&file, damaged).unwrap();
            let first = store();
            assert!(!first.keeps_history().unwrap(), "{damaged}");
            let note = "Your choice whether to keep history couldn't be read. Nothing new is recorded until you switch \
                        it on again on the page Your PC. The old file is kept as history.damaged.";
            assert_eq!(first.notes(), [note]);
            assert_eq!(fs::read_to_string(folder.join("history.damaged")).unwrap(), damaged);
            let again = store();
            assert_eq!((again.keeps_history().unwrap(), again.notes()), (false, vec![]), "{damaged}");
        }

        // A folder can't be read as a file, and stays.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let unread = store();
        assert!(unread.keeps_history().is_err() && file.is_dir());
        assert!(unread.notes()[0].contains("can't be read. "));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_can_t_be_read_or_set_aside_is_not_written() {
        let folder = std::env::temp_dir().join(format!("controlspawn-unread-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        // A folder can't be read as a file, and a full one can't be written over.
        let full = |name: &str| {
            fs::create_dir_all(folder.join(name)).unwrap();
            fs::write(folder.join(name).join("keep.txt"), "keep").unwrap();
        };
        let store = Store::new(folder.clone(), Pretend);
        full("scenes.json");
        ASIDE.iter().for_each(|end| full(&format!("lights.{end}")));
        fs::write(folder.join("lights.json"), "{").unwrap();
        assert!(store.scenes().is_err() && folder.join("scenes.json").exists());
        assert_eq!(store.lights(), SavedLights::default());
        assert!(store.save_lights(&SavedLights::default()).is_err());
        assert_eq!(fs::read_to_string(folder.join("lights.json")).unwrap(), "{");
        let notes = store.notes();
        assert!(notes.len() == 2 && notes.iter().all(|note| note.contains("can't be read. ")), "{notes:?}");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_damaged_file_of_control_is_set_aside_and_a_newer_one_left_alone() {
        let folder = std::env::temp_dir().join(format!("controlspawn-control-{}", std::process::id()));
        let store = Store::new(folder.clone(), Pretend);
        let (file, aside) = (folder.join("control.json"), folder.join("control.damaged"));
        assert_eq!(store.control().unwrap(), standing::Saved::default());
        store.save_control(&json!({ "version": 1 })).unwrap();
        assert_eq!(store.control().unwrap(), standing::Saved::default());

        fs::write(&file, "{").unwrap();
        assert_eq!(store.control().unwrap(), standing::Saved::default());
        assert!(!file.exists() && aside.exists());

        fs::write(&file, r#"{"version":2}"#).unwrap();
        assert!(store.control().is_err() && file.exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_of_control_that_couldn_t_be_read_is_not_written_by_its_thread_either() {
        let folder = std::env::temp_dir().join(format!("controlspawn-control-thread-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("control.json");
        fs::write(&file, r#"{"version":2}"#).unwrap();
        let store = Store::new(folder.clone(), Pretend);
        // Taken before the file is read: what is found out later counts too.
        let writer = store.control_writer();
        assert!(store.control().is_err());
        let mut keeper = Keeper::start(Value::Null, Duration::from_secs(3600), writer).unwrap();
        keeper.keep(json!({ "version": 1 }));
        // Waits for the thread, which has tried to write by then.
        drop(keeper);
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"version":2}"#);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_rules_were_doing_is_not_lost_either() {
        let folder = std::env::temp_dir().join(format!("controlspawn-doing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let store = Store::new(folder.clone(), Pretend);
        let file = folder.join("rules-state.json");
        fs::create_dir_all(&file).unwrap();
        assert_eq!(store.rule_state(), Journal::default());
        // Also once it could be written again: this core never knew what was in it.
        fs::remove_dir(&file).unwrap();
        assert!(store.save_rule_state(&json!({})).is_err() && !file.exists());
        assert_eq!(store.notes().len(), 1);

        let next = Store::new(folder.clone(), Pretend);
        next.save_rule_state(&json!({})).unwrap();
        assert!(next.notes().is_empty());
        fs::write(&file, "[]").unwrap();
        assert_eq!(next.rule_state(), Journal::default());
        assert_eq!(fs::read_to_string(folder.join("rules-state.damaged")).unwrap(), "[]");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_mark_before_the_text_is_no_damage() {
        let folder = std::env::temp_dir().join(format!("controlspawn-mark-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let store = Store::new(folder.clone(), Pretend);
        let marked = |name: &str, text: Value| fs::write(folder.join(name), format!("\u{feff}{text}")).unwrap();
        marked("lights.json", json!({ "on": true, "look": look("Fire") }));
        marked("scenes.json", json!({ "scenes": [] }));
        marked("rules.json", json!({ "version": 1, "rules": [] }));
        assert!(store.lights().on && store.scenes().unwrap().list().is_empty() && store.rules().is_ok());
        assert_eq!(store.notes(), [""; 0]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_another_program_holds_is_tried_again_and_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("controlspawn-held-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("lights.json");
        let text = json!({ "on": true, "look": look("Fire") }).to_string();
        fs::write(&file, &text).unwrap();
        let hold = || File::options().read(true).share_mode(0).open(&file).unwrap();

        // For a moment, as a virus scanner does.
        let (store, held) = (Store::new(folder.clone(), Pretend), hold());
        let lets_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        assert!(store.lights().on && store.notes().is_empty());
        lets_go.join().unwrap();

        // All the time.
        let held = hold();
        assert!(!store.lights().on);
        drop(held);
        assert!(store.save_lights(&SavedLights::default()).is_err());
        assert_eq!((fs::read_to_string(&file).unwrap(), store.notes().len()), (text, 1));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn keeps_which_looks_a_scene_set() {
        let file = json!({ "on": true, "look": look("Static"), "fromScene": { "all": "Night", "parts": { "pump": "Work" } } });
        let mut saved = SavedLights::read(file.clone());
        assert_eq!(saved.from_scene.all.as_deref(), Some("Night"));
        assert_eq!(saved.write(), file);
        saved.follow(Some(LightPart::Pump));
        assert!(saved.from_scene.parts.is_empty());

        // A damaged one says nothing, and stays.
        for wrong in [json!(7), json!({ "all": " x " }), json!({ "parts": { "fan": "Work" } }), json!({ "more": 1 })] {
            let file = json!({ "on": true, "look": look("Static"), "fromScene": wrong });
            let saved = SavedLights::read(file.clone());
            assert!(saved.on && saved.from_scene.is_empty(), "{file}");
            assert_eq!(saved.write(), file);
        }
    }

    #[test]
    fn reads_what_the_first_version_wrote() {
        let saved = SavedLights::read(json!([true, look("Fire")]));
        assert!(saved.on && saved.look.effect == "Fire" && saved.own.is_empty());
    }
}
