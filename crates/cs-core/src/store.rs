//! What the user typed in for a plugin. Settings are plain JSON, one file for each plugin. Secrets are files of their
//! own, locked by a [`Vault`]. The plugin's own folder has none of this, so it can't change it behind our back.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use cs_ipc::core::LightsLook;
use cs_model::PluginId;
use serde_json::{Map, Value};

/// More than any key or session has.
pub const LONGEST_SECRET: usize = 4096;

/// Locks a text for this account. On Windows that is Windows' own key.
pub trait Vault: Send + Sync {
    /// `purpose` has to be the same to open it again.
    fn seal(&self, text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>>;
    fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>>;
}

pub struct Store {
    folder: PathBuf,
    vault: Box<dyn Vault>,
}

impl Store {
    pub fn new(folder: PathBuf, vault: impl Vault + 'static) -> Self {
        Self { folder, vault: Box::new(vault) }
    }

    /// Nothing typed in yet, or a file that can't be read, are both an empty form. The user fills it in again.
    pub fn settings(&self, plugin: &PluginId) -> Map<String, Value> {
        let text = fs::read(self.settings_file(plugin)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    pub fn save_settings(&self, plugin: &PluginId, settings: &Map<String, Value>) -> io::Result<()> {
        replace(&self.settings_file(plugin), &serde_json::to_vec_pretty(settings)?)
    }

    /// Whether the core sets the lights of the PC, and to what.
    pub fn lights(&self) -> Option<(bool, LightsLook)> {
        serde_json::from_slice(&fs::read(self.folder.join("lights.json")).ok()?).ok()
    }

    pub fn save_lights(&self, on: bool, look: &LightsLook) -> io::Result<()> {
        replace(&self.folder.join("lights.json"), &serde_json::to_vec(&(on, look))?)
    }

    /// None when there is none.
    pub fn secret(&self, plugin: &PluginId, name: &str) -> io::Result<Option<String>> {
        let sealed = match fs::read(self.secret_file(plugin, name)) {
            Ok(sealed) => sealed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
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

/// The old file stays whole until the new one is, also when the power goes.
fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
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
    use serde_json::json;

    use super::*;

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
        assert!(store.settings(&router).is_empty() && store.secret(&router, "password").unwrap().is_none());

        let settings = json!({ "address": "192.0.2.1" }).as_object().unwrap().clone();
        store.save_settings(&router, &settings).unwrap();
        store.save_secret(&router, "password", "geheim").unwrap();
        store.save_secret(&router, "password", "geheim2").unwrap();
        assert_eq!(store.settings(&router), settings);
        assert_eq!(store.secret(&router, "password").unwrap().as_deref(), Some("geheim2"));
        assert!(store.settings(&other).is_empty() && store.secret(&other, "password").unwrap().is_none());

        assert_eq!(store.lights(), None);
        store.save_lights(true, &LightsLook::default()).unwrap();
        assert_eq!(store.lights(), Some((true, LightsLook::default())));

        // A locked file moved to another plugin stays locked.
        let file = |plugin: &str| folder.join("secrets").join(plugin).join("password");
        fs::create_dir_all(file("com.example.other").parent().unwrap()).unwrap();
        fs::copy(file("com.example.router"), file("com.example.other")).unwrap();
        assert!(store.secret(&other, "password").is_err());

        store.save_secret(&router, "password", "").unwrap();
        store.save_secret(&router, "password", "").unwrap();
        assert!(store.secret(&router, "password").unwrap().is_none());
        fs::write(folder.join("settings").join("com.example.router.json"), "{").unwrap();
        assert!(store.settings(&router).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }
}
