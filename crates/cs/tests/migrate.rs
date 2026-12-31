//! `cs migrate` on made-up files in a folder of the test's own. No test reads this PC's real settings: each one names
//! its folders, or points the two variables somewhere else.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SERVICE: &str = include_str!("../../cs-import/tests/today/service-settings.json");
const APP: &str = r##"{"startWithWindows":true,"temperatureUnit":"°C","accentColor":"#FF4D1A","sceneAutoGame":true,
    "openRgbPath":"","routerHost":"192.0.2.1","routerEnabled":true,"sceneLedPresets":{},
    "fryerPresets":[{"name":"Made-up chips","icon":"x","temperature":180,"minutes":12}]}"##;
/// Shaped like a Mi Home token, but made up.
const TOKEN: &str = "0badc0de0badc0de0badc0de0badc0de";

struct Scratch(PathBuf);

impl Scratch {
    /// With an empty folder for the service and one for the app.
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("migrate-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("service")).unwrap();
        fs::create_dir_all(folder.join("app")).unwrap();
        Self(folder)
    }

    fn write(&self, file: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The exit code, and all it printed.
    fn cs(&self, args: &[&str]) -> (i32, String) {
        let run = Command::new(env!("CARGO_BIN_EXE_cs"))
            .current_dir(&self.0)
            .env("ProgramData", self.0.join("program-data"))
            .env("APPDATA", self.0.join("app-data"))
            .args(args)
            .output()
            .unwrap();
        let said = [run.stdout, run.stderr].concat();
        (run.status.code().unwrap(), String::from_utf8_lossy(&said).into_owned())
    }

    fn migrate(&self) -> (i32, String) {
        self.cs(&["migrate", "--service", "service", "--app", "app"])
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every file and folder below `folder`, with what the files hold and when they were last written.
fn everything(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.push(path.display().to_string());
            found.extend(everything(&path));
        } else {
            let written = fs::metadata(&path).unwrap().modified().unwrap();
            found.push(format!("{} {written:?} {:?}", path.display(), fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

fn says(said: &str, lines: &[&str]) {
    for line in lines {
        assert!(said.contains(line), "no \"{line}\" in:\n{said}");
    }
}

fn keeps_quiet_about(said: &str, words: &[&str]) {
    for word in words {
        assert!(!said.contains(word), "\"{word}\" shows in:\n{said}");
    }
}

#[test]
fn healthy_files_come_over_and_nothing_private_is_said() {
    let scratch = Scratch::new("healthy");
    scratch.write("service/settings.json", SERVICE);
    scratch.write(
        "service/cooks.json",
        r#"{"appliance:9001":[{"observedSince":"2026-05-01T18:00:00+02:00","endedAt":"2026-05-01T18:15:00+02:00","outcome":"Finished"}]}"#,
    );
    scratch.write(
        "service/lamps-left.json",
        r#"{"lamp:1001":{"reading":{"on":true,"brightness":60,"mode":2,"kelvin":3500},"moving":false}}"#,
    );
    scratch.write(
        "service/fan-rpm.json",
        r#"{"1":{"points":[{"percent":100,"rpm":1810}],"stopsBelow":20,"measured":"2026-05-01T10:00:00+02:00"}}"#,
    );
    scratch.write("app/settings.json", APP);
    scratch.write("app/widgets.json", r#"{"version":1,"widgets":[{"id":"a","kind":"Cpu","monitor":"Made-up screen"}]}"#);
    scratch
        .write("app/led-presets.json", r##"[{"device":"board-1","name":"Made-up flag","layer":"custom","colors":["#FF0000"]}]"##);
    let before = everything(&scratch.0);
    let (code, said) = scratch.migrate();
    assert_eq!(code, 0, "{said}");
    says(
        &said,
        &[
            "take  3 scenes",
            "take  2 lamps, without their keys",
            "take  an address is set for 1 of the lamps",
            "take  2 devices that were found before",
            "take  the look of the case lights, with the effect RainbowWave",
            "take  the router: an address is set",
            "take  where OpenRGB is: a path is set",
            "take  fan settings: 2 groups, 2 headers and 1 reshaped profile.",
            "take  1 earlier cook, to look at",
            "take  1 lamp's last look",
            "take  1 fan's measured speeds",
            "take  1 air fryer preset of your own",
            "drop  the app's copy of the OpenRGB and router settings",
            "drop  sceneAutoGame: the new version doesn't use this any more",
            "take  1 widget",
            "take  1 saved layout of painted lights",
            "never opens",
        ],
    );
    keeps_quiet_about(
        &said,
        &[
            "left  ",
            "192.0.2",
            "02:00:00",
            "1001",
            "9001",
            "Desk lamp",
            "Shelf",
            "My evening",
            "Made-up",
            "board-1",
            "ram-1",
            "OpenRGB.exe",
            "example.exe",
            "#FF4D1A",
        ],
    );
    assert_eq!(everything(&scratch.0), before, "it changes nothing");
}

#[test]
fn secrets_in_the_wrong_place_never_show() {
    let scratch = Scratch::new("secrets");
    scratch.write(
        "service/settings.json",
        format!(
            r#"{{"schemaVersion":1,"routerPassword":"hunter2","routerHost":"admin:hunter2@192.0.2.1",
                "hunter2":1,"lamps":[{{"id":"lamp:7","name":"{TOKEN}","token":"{TOKEN}","host":"{TOKEN}"}}],
                "scenes":{{"{TOKEN}":{{}}}},"automations":{{"extraGames":["{TOKEN}"]}}}}"#
        ),
    );
    scratch.write("service/secrets/lamp", "hunter2");
    scratch.write("service/secrets/settings.json", "hunter2");
    let before = everything(&scratch.0);
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["left  lamps[0]: this looks like a password or a key", "take  1 lamp, without its key"]);
    keeps_quiet_about(&said, &[TOKEN, "hunter2", "192.0.2", "lamp:7"]);
    assert_eq!(everything(&scratch.0), before);

    let (code, said) = scratch.cs(&["migrate", "--service", "service/secrets"]);
    assert_eq!(code, 2, "{said}");
    says(&said, &["the secrets folder is never opened"]);
    keeps_quiet_about(&said, &["take  ", "hunter2"]);
}

#[test]
fn a_damaged_file_gives_way_to_its_copy() {
    let scratch = Scratch::new("damaged");
    scratch.write("service/settings.json", "\0\0\0\0");
    scratch.write("service/settings.json.bak", SERVICE);
    scratch.write("app/settings.json", &APP[..APP.len() / 2]);
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(
        &said,
        &[
            "left  the file: this isn't a readable settings file",
            "(settings.json.bak) can be read, so that is used:",
            "take  3 scenes",
            "There is no copy of it to use instead.",
        ],
    );

    scratch.write("app/settings.json.bak", "[");
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["Its copy (settings.json.bak) can't be used either"]);
}

#[test]
fn a_newer_file_is_left_alone_and_so_is_its_copy() {
    let scratch = Scratch::new("newer");
    scratch.write("service/settings.json", r#"{"schemaVersion":2}"#);
    scratch.write("service/settings.json.bak", SERVICE);
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["a newer version of Control Spawn wrote this", "The whole file is left as it is."]);
    keeps_quiet_about(&said, &["take  "]);
}

#[test]
fn a_huge_file_and_a_folder_in_a_files_place_get_a_sentence() {
    let scratch = Scratch::new("huge");
    scratch.write("service/settings.json", vec![b' '; cs_import::MAX_FILE_BYTES + 100]);
    fs::create_dir(scratch.0.join("service/cooks.json")).unwrap();
    scratch.write("service/fan-rpm.json", [0xFF, 0xFE, b'{', 0]);
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["left  the file: the file is too big", "left  the file: it isn't a file", "isn't a readable settings file"]);
    keeps_quiet_about(&said, &["panicked"]);
}

#[test]
fn a_very_broken_file_is_not_printed_without_end() {
    let scratch = Scratch::new("many");
    scratch.write("app/led-presets.json", format!("[{}null]", "null,".repeat(999)));
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["left  and 950 more"]);
    assert!(said.lines().count() < 100, "{said}");
}

#[test]
fn without_options_it_looks_in_todays_two_folders() {
    let scratch = Scratch::new("today");
    let (code, said) = scratch.cs(&["migrate"]);
    assert_eq!(code, 2, "{said}");
    says(&said, &["There is no service's folder", "There is no app's folder", "nothing to report"]);

    scratch.write("program-data/Control Spawn/settings.json", SERVICE);
    scratch.write("app-data/Control Spawn/settings.json", APP);
    let (code, said) = scratch.cs(&["migrate"]);
    assert_eq!(code, 0, "{said}");
    says(&said, &["%ProgramData%\\Control Spawn", "take  3 scenes", "take  1 air fryer preset of your own"]);
    // The full path has the user's name in it on a real PC.
    keeps_quiet_about(&said, &["program-data", "app-data"]);

    // With one folder given, the other isn't today's.
    let (code, said) = scratch.cs(&["migrate", "--service", "service"]);
    assert_eq!(code, 2, "{said}");
    says(&said, &["The app's folder wasn't looked at. Name it with --app."]);
    keeps_quiet_about(&said, &["take  "]);
}

#[test]
fn wrong_use_and_a_missing_folder_end_with_2() {
    let scratch = Scratch::new("use");
    scratch.write("app/settings.json", APP);
    scratch.write("a-file", "");
    for args in [
        &["migrate", "--service"][..],
        &["migrate", "app"],
        &["migrate", "--fix"],
        &["migrate", "--app", "app", "--app", "app"],
        &["migrate", "--app", "nowhere"],
        &["migrate", "--app", "a-file"],
        &["migrate", "--app", "app", "--service", "nowhere"],
    ] {
        let (code, said) = scratch.cs(args);
        assert_eq!(code, 2, "{args:?}: {said}");
        keeps_quiet_about(&said, &["take  "]);
    }
}

/// Windows lets only some users make links, so this runs where anyone may.
#[cfg(unix)]
#[test]
fn links_are_not_followed() {
    use std::os::unix::fs::symlink;

    let scratch = Scratch::new("links");
    scratch.write("secrets/settings.json", SERVICE);
    symlink(scratch.0.join("secrets/settings.json"), scratch.0.join("service/settings.json")).unwrap();
    let (code, said) = scratch.migrate();
    assert_eq!(code, 1, "{said}");
    says(&said, &["it's a link to another place, so it wasn't opened"]);
    keeps_quiet_about(&said, &["take  "]);

    symlink(scratch.0.join("secrets"), scratch.0.join("innocent")).unwrap();
    for folder in ["innocent", "innocent/"] {
        let (code, said) = scratch.cs(&["migrate", "--service", folder]);
        assert_eq!(code, 2, "{folder}: {said}");
        keeps_quiet_about(&said, &["take  "]);
    }
}
