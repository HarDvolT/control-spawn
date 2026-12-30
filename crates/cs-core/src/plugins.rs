//! Finds the plugins that came with the program: one folder each, named after the plugin, with a `plugin.json` in it.
//!
//! Only our own are looked for, in the program's own folder. Checking a signature over their files comes before the
//! installer puts them there (docs/rust/core-and-plugins.md, "Trust"). Plugins from other people come later still.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use cs_plugin_protocol::manifest::{BadManifest, Manifest, Trust};
use semver::Version;

/// The plugin kit this core knows. A plugin says which one it needs.
pub const SDK: Version = Version::new(0, 1, 0);
/// More than any real one. The manifest's own check comes after reading it.
const LONGEST: u64 = 256 * 1024;

#[derive(Debug)]
pub struct Found {
    pub folder: PathBuf,
    pub manifest: Result<Manifest, Unusable>,
}

#[derive(Debug, thiserror::Error)]
pub enum Unusable {
    #[error("plugin.json can't be read: {0}")]
    Read(#[from] io::Error),
    #[error(transparent)]
    Bad(#[from] BadManifest),
}

/// All of them in the same order each time. One bad plugin doesn't hide the others.
pub fn find(folder: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let folder = entry?.path();
        // Something else may lie around there. A folder without the file isn't a plugin.
        if folder.join("plugin.json").is_file() {
            found.push(Found { manifest: read(&folder), folder });
        }
    }
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    Ok(found)
}

fn read(folder: &Path) -> Result<Manifest, Unusable> {
    let mut text = String::new();
    File::open(folder.join("plugin.json"))?.take(LONGEST).read_to_string(&mut text)?;
    // A name that isn't text can't be a plugin's id, and then the check says that it is the wrong folder.
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    Ok(Manifest::read(&text, name, &SDK, Trust::Official)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_plugin_does_not_hide_the_others() {
        let folder = std::env::temp_dir().join(format!("controlspawn-plugins-{}", std::process::id()));
        let yeelight = include_str!("../../../plugins/yeelight/plugin.json");
        for (name, text) in
            [("com.controlspawn.yeelight", yeelight), ("com.example.other", yeelight), ("com.example.broken", "{")]
        {
            fs::create_dir_all(folder.join(name)).unwrap();
            fs::write(folder.join(name).join("plugin.json"), text).unwrap();
        }
        fs::create_dir_all(folder.join("not a plugin")).unwrap();
        let found = find(&folder).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        let [yeelight, broken, wrong] = &found[..] else { panic!("{found:?}") };
        assert_eq!(yeelight.manifest.as_ref().map(|m| m.name.as_str()).unwrap(), "Yeelight");
        assert!(matches!(wrong.manifest, Err(Unusable::Bad(BadManifest::WrongFolder { .. }))));
        assert!(matches!(broken.manifest, Err(Unusable::Bad(_))));
        assert!(find(Path::new("/there/is/nothing/here")).is_err());
    }
}
