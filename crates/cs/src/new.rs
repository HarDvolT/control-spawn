//! `cs plugin new`: a folder with a small plugin that works. It never writes over anything.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cs_model::PluginId;

const FILES: [(&str, &str); 5] = [
    ("plugin.json", include_str!("../template/plugin.json")),
    // Not called Cargo.toml here, or Cargo would take the template for a package.
    ("Cargo.toml", include_str!("../template/Cargo.toml.txt")),
    ("README.md", include_str!("../template/README.md")),
    ("src/main.rs", include_str!("../template/main.rs")),
    ("src/tests.rs", include_str!("../template/tests.rs")),
];

const KIT_ON_GITHUB: &str = "{ git = \"https://github.com/HarDvolT/control-spawn\" }";

#[derive(Debug, thiserror::Error)]
enum Refused {
    #[error("{0:?} can't be a plugin's id: {1}. An id looks like com.example.lamp")]
    BadId(String, cs_model::device::BadId),
    #[error("{} already exists. Nothing was written", .0.display())]
    Exists(PathBuf),
    #[error("there's no cs-plugin-sdk in {}", .0.display())]
    NoKit(PathBuf),
    #[error("{} can't be written: {why}", .0.display(), why = .1)]
    Write(PathBuf, io::Error),
}

pub fn command(args: &[OsString]) -> ExitCode {
    let (mut id, mut parent, mut kit) = (None, PathBuf::from("."), None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--in") => match args.next() {
                Some(folder) => parent = folder.into(),
                None => return crate::wrong_use(),
            },
            Some("--sdk") => match args.next() {
                Some(folder) => kit = Some(PathBuf::from(folder)),
                None => return crate::wrong_use(),
            },
            Some(word) if id.is_none() && !word.starts_with("--") => id = Some(word),
            _ => return crate::wrong_use(),
        }
    }
    let Some(id) = id else { return crate::wrong_use() };
    match make(&parent, id, kit.as_deref()) {
        Ok(folder) => {
            println!("Made {}. Its README.md says what to do next.", folder.display());
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}.");
            ExitCode::from(crate::UNABLE)
        }
    }
}

fn make(parent: &Path, id: &str, kit: Option<&Path>) -> Result<PathBuf, Refused> {
    // An id has no slash, no colon and no "..", so the folder can only be a new one right inside `parent`.
    let id: PluginId = id.parse().map_err(|why| Refused::BadId(id.to_owned(), why))?;
    let kit = match kit {
        Some(folder) => local_kit(folder)?,
        None => KIT_ON_GITHUB.to_owned(),
    };
    let name = display_name(&id);
    let folder = parent.join(id.as_str());
    // Not `create_dir_all`: whatever is there already, folder, file or link, stays as it is.
    fs::create_dir(&folder).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => Refused::Exists(folder.clone()),
        _ => Refused::Write(folder.clone(), error),
    })?;
    let source = folder.join("src");
    fs::create_dir(&source).map_err(|e| Refused::Write(source, e))?;
    for (file, template) in FILES {
        let path = folder.join(file);
        let text = template.replace("@ID@", id.as_str()).replace("@NAME@", &name).replace("@SDK@", &kit);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| Refused::Write(path, e))?;
    }
    Ok(folder)
}

/// The line for Cargo.toml. The path is made whole, because a relative one would count from the new folder.
fn local_kit(folder: &Path) -> Result<String, Refused> {
    let no = || Refused::NoKit(folder.to_owned());
    if !folder.join("Cargo.toml").is_file() {
        return Err(no());
    }
    let whole = std::path::absolute(folder).map_err(|_| no())?;
    let text = whole.to_str().filter(|t| !t.chars().any(char::is_control)).ok_or_else(no)?;
    Ok(format!("{{ path = \"{}\" }}", text.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// `com.example.desk-lamp` is shown as "Desk lamp".
fn display_name(id: &PluginId) -> String {
    let last = id.as_str().rsplit('.').next().unwrap_or_default().replace('-', " ");
    let mut letters = last.chars();
    letters.next().map(|first| first.to_ascii_uppercase()).into_iter().chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_comes_from_the_end_of_the_id() {
        for (id, name) in [("com.example.lamp", "Lamp"), ("io.github.someone.desk-lamp", "Desk lamp"), ("a.2", "2")] {
            assert_eq!(display_name(&id.parse().unwrap()), name);
        }
    }
}
