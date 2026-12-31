//! The program itself: what `cs plugin new` writes, and what `cs plugin test` says about good and bad plugins.
//! The plugins it tests are the examples of this crate, which `cargo test` builds. No real device.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cs_plugin_protocol::manifest::{Manifest, Trust};

/// A folder of this test's own, on the same disk as the build so that a program can be linked into it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The exit code, and all it printed.
fn cs(here: &Path, args: &[&str]) -> (i32, String) {
    let run = Command::new(env!("CARGO_BIN_EXE_cs")).current_dir(here).args(args).output().unwrap();
    let said = [run.stdout, run.stderr].concat();
    (run.status.code().unwrap(), String::from_utf8_lossy(&said).into_owned())
}

/// An example of this crate, as Cargo built it. Where the test itself lies differs between Cargo's versions, so we
/// look beside `cs` first, and then in every folder above the test.
fn example(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let test = std::env::current_exe().unwrap();
    let beside_cs = Path::new(env!("CARGO_BIN_EXE_cs")).parent().into_iter();
    let places: Vec<PathBuf> =
        beside_cs.chain(test.ancestors().skip(1)).map(|folder| folder.join("examples").join(&file)).collect();
    places.iter().find(|place| place.is_file()).cloned().unwrap_or_else(|| {
        let looked: Vec<String> = places.iter().map(|place| place.display().to_string()).collect();
        panic!(
            "The example {name} isn't built. `cargo test -p cs` builds it, but `--test cli` alone doesn't: then run \
             `cargo build -p cs --examples` first, with the same --release and target folder. Looked for:\n{}",
            looked.join("\n")
        )
    })
}

/// Puts a built example where the manifest of a made plugin looks for its program.
fn install(name: &str, plugin: &Path) {
    let built = example(name);
    let release = plugin.join("target/release");
    fs::create_dir_all(&release).unwrap();
    let program = release.join("plugin.exe");
    // A link, because Linux may refuse to start a program that was written a moment ago. A copy where the build lies
    // on another disk than its temporary folder.
    fs::hard_link(&built, &program)
        .or_else(|_| fs::copy(&built, &program).map(drop))
        .unwrap_or_else(|e| panic!("{}: {e}", built.display()));
}

/// Makes a plugin, gives it the program of `example`, and tests it.
fn tested(scratch: &Scratch, id: &str, example: &str, extra: &[&str]) -> (i32, String) {
    let (code, said) = cs(&scratch.0, &["plugin", "new", id]);
    assert_eq!(code, 0, "{said}");
    install(example, &scratch.0.join(id));
    cs(&scratch.0, &[&["plugin", "test", id][..], extra].concat())
}

#[test]
fn the_made_plugin_has_its_files_and_a_manifest_the_app_accepts() {
    let scratch = Scratch::new("new");
    let (code, said) = cs(&scratch.0, &["plugin", "new", "com.example.desk-lamp"]);
    assert_eq!(code, 0, "{said}");
    let folder = scratch.0.join("com.example.desk-lamp");
    for file in ["plugin.json", "Cargo.toml", "README.md", "src/main.rs", "src/tests.rs"] {
        let text = fs::read_to_string(folder.join(file)).unwrap();
        for left in ["@ID@", "@NAME@", "@SDK@"] {
            assert!(!text.contains(left), "{file} still has {left}");
        }
    }
    let text = fs::read_to_string(folder.join("plugin.json")).unwrap();
    let sdk = semver::Version::new(0, 1, 0);
    let manifest = Manifest::read(&text, "com.example.desk-lamp", &sdk, Trust::Local).unwrap();
    assert_eq!((manifest.name.as_str(), manifest.backend.run.as_str()), ("Desk lamp", "target/release/plugin.exe"));
    let cargo = fs::read_to_string(folder.join("Cargo.toml")).unwrap();
    assert!(cargo.contains("cs-plugin-sdk = { git = ") && cargo.contains("[workspace]"), "{cargo}");
}

#[test]
fn a_local_kit_is_named_by_its_whole_path() {
    let scratch = Scratch::new("kit");
    fs::create_dir(scratch.0.join("kit")).unwrap();
    let (code, said) = cs(&scratch.0, &["plugin", "new", "com.example.lamp", "--sdk", "kit"]);
    assert_eq!(code, 2, "a folder without the kit: {said}");
    assert!(!scratch.0.join("com.example.lamp").exists());

    fs::write(scratch.0.join("kit/Cargo.toml"), "").unwrap();
    let (code, said) = cs(&scratch.0, &["plugin", "new", "com.example.lamp", "--sdk", "kit"]);
    assert_eq!(code, 0, "{said}");
    let cargo = fs::read_to_string(scratch.0.join("com.example.lamp/Cargo.toml")).unwrap();
    let line = cargo.lines().find(|l| l.starts_with("cs-plugin-sdk")).unwrap();
    assert!(line.starts_with("cs-plugin-sdk = { path = \"") && !line.contains("\"kit\""), "{line}");
}

#[test]
fn bad_ids_are_refused_and_nothing_is_written() {
    let scratch = Scratch::new("ids");
    let inside = scratch.0.join("inside");
    fs::create_dir(&inside).unwrap();
    for id in [
        "",
        "lamp",
        "..",
        "../com.example.lamp",
        r"..\com.example.lamp",
        "com.example/lamp",
        r"C:\com.example.lamp",
        "com..lamp",
        "Com.Example.lamp",
        "con.example.lamp",
    ] {
        let (code, said) = cs(&inside, &["plugin", "new", id]);
        assert_eq!(code, 2, "{id}: {said}");
    }
    assert_eq!(fs::read_dir(&inside).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1, "nothing beside it either");
}

#[test]
fn nothing_that_exists_is_written_over() {
    let scratch = Scratch::new("over");
    let folder = scratch.0.join("com.example.lamp");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("plugin.json"), "mine").unwrap();
    fs::write(scratch.0.join("com.example.file"), "mine too").unwrap();
    for id in ["com.example.lamp", "com.example.file"] {
        let (code, said) = cs(&scratch.0, &["plugin", "new", id]);
        assert_eq!(code, 2, "{said}");
        assert!(said.contains("already exists"), "{said}");
    }
    assert_eq!(fs::read_to_string(folder.join("plugin.json")).unwrap(), "mine");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
}

#[test]
fn a_good_plugin_passes() {
    let scratch = Scratch::new("good");
    let (code, said) = tested(&scratch, "com.example.lamp", "made-plugin", &["--change"]);
    assert_eq!(code, 0, "{said}");
    for line in [
        "ok    plugin.json is fine",
        "ok    It started and answered hello",
        "ok    It answered a ping",
        "ok    Find devices: it answered. Devices: 1 Demo lamp",
        "ok    A change of a light: the lamp is on at 40%",
        "ok    New settings: it still answers",
        "ok    It stopped when asked",
        "ok    It kept to the rules",
        "Passed.",
    ] {
        assert!(said.contains(line), "no \"{line}\" in:\n{said}");
    }
    // Without the flag no lamp is switched. And "." is the folder we are in.
    let (code, said) = cs(&scratch.0.join("com.example.lamp"), &["plugin", "test", "."]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("asks for nothing"), "{said}");
}

#[test]
fn a_plugin_that_breaks_a_rule_fails_and_hears_which() {
    let scratch = Scratch::new("rude");
    for (id, why) in [
        ("com.example.secret", "asked for secret.get and was refused"),
        ("com.example.capability", "asked for device.add and was refused"),
        ("com.example.stranger", "ignored something it sent: device.health"),
        ("com.example.quiet", "not what the lamp shows now"),
        ("com.example.crash", "it stopped by itself"),
        ("com.example.stays", "didn't stop within 5 seconds"),
    ] {
        let (code, said) = tested(&scratch, id, "rude-plugin", &["--change"]);
        assert_eq!(code, 1, "{id}:\n{said}");
        assert!(said.contains(why), "{id}: no \"{why}\" in:\n{said}");
    }
}

#[test]
fn a_wrong_manifest_and_a_missing_program_fail() {
    let scratch = Scratch::new("manifest");
    assert_eq!(cs(&scratch.0, &["plugin", "new", "com.example.lamp"]).0, 0);
    let (code, said) = cs(&scratch.0, &["plugin", "test", "com.example.lamp"]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("Build the plugin first"), "{said}");

    fs::rename(scratch.0.join("com.example.lamp"), scratch.0.join("com.example.other")).unwrap();
    let (code, said) = cs(&scratch.0, &["plugin", "test", "com.example.other"]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("FAIL  plugin.json: the folder is called com.example.other"), "{said}");
}

#[test]
fn wrong_use_is_not_a_failed_plugin() {
    let scratch = Scratch::new("use");
    for args in [&["plugin"][..], &["plugin", "new"], &["plugin", "test"], &["plugin", "test", "nowhere"], &["fly"]] {
        assert_eq!(cs(&scratch.0, args).0, 2, "{args:?}");
    }
    assert_eq!(cs(&scratch.0, &["--help"]).0, 0);
}
