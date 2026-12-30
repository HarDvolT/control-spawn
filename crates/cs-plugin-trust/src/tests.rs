//! **The signatures here are pretend ones.** minisign-verify can't sign, so [`Pretend`] stands in for it: its
//! "signature" is the hash of the signed bytes. It shows what the checks do around a signature, and nothing about
//! minisign itself.
//!
//! The tests with REAL_KEYS are the exception. `signed/` holds a list signed by minisign with two keys that were made for
//! these tests only. Their secret halves were never saved.

use std::fs;

use proptest::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;

const ID: &str = "com.example.lamp";
const SDK: Version = Version::new(0, 1, 0);
const PROGRAM: &str = "backend/lamp.exe";
const FILES: [&str; 2] = [PROGRAM, MANIFEST];

struct Pretend;

impl SignatureCheck for Pretend {
    fn check(&self, signed: &[u8], signature: &str) -> Result<(), NotTrusted> {
        if signature == pretend_signature(signed) { Ok(()) } else { Err(NotTrusted::BadSignature) }
    }
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pretend_signature(signed: &[u8]) -> String {
    format!("pretend signature, for tests only: {}", hash(signed))
}

fn verifier(trust: Trust) -> Verifier {
    Verifier { key: Box::new(Pretend), trust, blocked: Vec::new() }
}

fn manifest() -> Value {
    json!({
        "id": ID, "name": "Lamp", "version": "1.0.0", "publisher": "Example", "sdk": "^0.1",
        "platforms": ["windows-x64"], "provides": { "capabilities": ["light@1"] }, "backend": { "run": PROGRAM }
    })
}

fn entry(path: &str, bytes: &[u8]) -> Value {
    json!({ "path": path, "size": bytes.len(), "sha256": hash(bytes) })
}

fn list_of(files: Vec<Value>) -> Value {
    json!({ "format": 1, "id": ID, "version": "1.0.0", "files": files })
}

/// A made-up plugin in a folder of its own, which goes away with it.
struct Plugin {
    root: PathBuf,
    folder: PathBuf,
}

impl Drop for Plugin {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Plugin {
    /// `test` keeps the folders apart, as tests run side by side.
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!("controlspawn-trust-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let folder = root.join(ID);
        fs::create_dir_all(folder.join("backend")).unwrap();
        let plugin = Self { root, folder };
        plugin.write(PROGRAM, b"not a real program");
        plugin.write(MANIFEST, manifest().to_string().as_bytes());
        plugin.sign(&plugin.list(&FILES));
        plugin
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        fs::write(self.folder.join(path), bytes).unwrap();
    }

    fn list(&self, files: &[&str]) -> Value {
        list_of(files.iter().map(|path| entry(path, &fs::read(self.folder.join(path)).unwrap())).collect())
    }

    fn sign(&self, list: &Value) {
        self.sign_bytes(list.to_string().as_bytes());
    }

    fn sign_bytes(&self, list: &[u8]) {
        self.write(LIST, list);
        self.write(SIGNATURE, pretend_signature(list).as_bytes());
    }

    fn check(&self) -> Result<Checked, NotTrusted> {
        verifier(Trust::Official).check(&self.folder, &SDK)
    }
}

#[test]
fn a_folder_that_matches_its_list_passes() {
    let plugin = Plugin::new("good");
    let checked = plugin.check().unwrap();
    assert_eq!(checked.manifest.id.as_str(), ID);
    assert_eq!(checked.program, plugin.folder.join("backend").join("lamp.exe"));
}

#[test]
fn the_signature_is_over_the_exact_bytes_and_comes_before_reading_them() {
    let plugin = Plugin::new("bytes");
    plugin.write(LIST, format!("{} ", plugin.list(&FILES)).as_bytes());
    assert!(matches!(plugin.check(), Err(NotTrusted::BadSignature)));
    // Nonsense without our signature is never parsed. With it, it is parsed and refused.
    plugin.write(LIST, b"nonsense");
    assert!(matches!(plugin.check(), Err(NotTrusted::BadSignature)));
    plugin.sign_bytes(b"nonsense");
    assert!(matches!(plugin.check(), Err(NotTrusted::BadList)));
}

#[test]
fn both_the_list_and_its_signature_have_to_be_there() {
    for missing in [LIST, SIGNATURE] {
        let plugin = Plugin::new(&format!("unsigned-{missing}"));
        fs::remove_file(plugin.folder.join(missing)).unwrap();
        assert!(matches!(plugin.check(), Err(NotTrusted::NotSigned(name)) if name == missing));
    }
}

#[test]
fn a_changed_resized_or_missing_file_is_refused() {
    let plugin = Plugin::new("changed");
    plugin.write(PROGRAM, b"NOT a real program");
    assert!(matches!(plugin.check(), Err(NotTrusted::Changed(path)) if path == PROGRAM));
    plugin.write(PROGRAM, b"not a real program, and longer");
    assert!(matches!(plugin.check(), Err(NotTrusted::WrongSize(path)) if path == PROGRAM));
    fs::remove_file(plugin.folder.join(PROGRAM)).unwrap();
    assert!(matches!(plugin.check(), Err(NotTrusted::Missing(path)) if path == PROGRAM));
}

#[test]
fn nothing_may_lie_beside_the_listed_files() {
    for extra in ["planted.dll", "backend/planted.dll", "Files.json.bak", "backend/files.json"] {
        let plugin = Plugin::new(&format!("extra-{}", extra.replace('/', "-")));
        plugin.write(extra, b"x");
        assert!(matches!(plugin.check(), Err(NotTrusted::NotListed(path)) if path == extra), "{extra}");
    }
    let plugin = Plugin::new("extra-folder");
    fs::create_dir(plugin.folder.join("empty")).unwrap();
    assert!(matches!(plugin.check(), Err(NotTrusted::NotListed(path)) if path == "empty"));
}

#[test]
fn a_name_in_other_capital_letters_is_another_name() {
    let plugin = Plugin::new("capitals");
    fs::rename(plugin.folder.join(PROGRAM), plugin.folder.join("backend/Lamp.exe")).unwrap();
    assert!(matches!(plugin.check(), Err(NotTrusted::NotListed(path)) if path == "backend/Lamp.exe"));
}

#[test]
fn a_signed_list_cannot_be_moved_to_another_plugin_or_version() {
    let plugin = Plugin::new("moved");
    let mut list = plugin.list(&FILES);
    list["id"] = json!("com.example.other");
    plugin.sign(&list);
    assert!(matches!(plugin.check(), Err(NotTrusted::OtherPlugin)));
    list["id"] = json!(ID);
    list["version"] = json!("1.0.1");
    plugin.sign(&list);
    assert!(matches!(plugin.check(), Err(NotTrusted::OtherVersion)));

    plugin.sign(&plugin.list(&FILES));
    let elsewhere = plugin.root.join("com.example.other");
    fs::rename(&plugin.folder, &elsewhere).unwrap();
    assert!(matches!(
        verifier(Trust::Official).check(&elsewhere, &SDK),
        Err(NotTrusted::Manifest(BadManifest::WrongFolder { .. }))
    ));
}

#[test]
fn the_manifest_and_the_program_have_to_be_on_the_list() {
    let plugin = Plugin::new("program");
    let mut other = manifest();
    other["backend"]["run"] = json!("other.exe");
    plugin.write(MANIFEST, other.to_string().as_bytes());
    plugin.sign(&plugin.list(&FILES));
    assert!(matches!(plugin.check(), Err(NotTrusted::ProgramNotListed)));

    fs::remove_file(plugin.folder.join(MANIFEST)).unwrap();
    plugin.sign(&plugin.list(&[PROGRAM]));
    assert!(matches!(plugin.check(), Err(NotTrusted::ManifestNotListed)));
}

#[test]
fn only_our_own_key_allows_what_only_our_own_plugins_may_do() {
    let plugin = Plugin::new("heat");
    let mut fryer = manifest();
    fryer["provides"]["capabilities"] = json!(["appliance@1"]);
    plugin.write(MANIFEST, fryer.to_string().as_bytes());
    plugin.sign(&plugin.list(&FILES));
    assert!(plugin.check().is_ok());
    assert!(matches!(
        verifier(Trust::Community).check(&plugin.folder, &SDK),
        Err(NotTrusted::Manifest(BadManifest::HeatNeedsOfficial))
    ));
}

#[test]
fn a_blocked_plugin_does_not_start() {
    let plugin = Plugin::new("blocked");
    let check = |id: &str, version: Option<Version>| {
        let blocked = vec![Blocked { id: id.parse().unwrap(), version }];
        verifier(Trust::Official).block(blocked).check(&plugin.folder, &SDK)
    };
    assert!(matches!(check(ID, None), Err(NotTrusted::Blocked)));
    assert!(matches!(check(ID, Some(Version::new(1, 0, 0))), Err(NotTrusted::Blocked)));
    assert!(check(ID, Some(Version::new(0, 9, 0))).is_ok());
    assert!(check("com.example.other", None).is_ok());
}

#[test]
fn another_build_of_a_blocked_version_is_blocked_too() {
    let plugin = Plugin::new("blocked-build");
    let mut list = plugin.list(&FILES);
    list["version"] = json!("1.0.0+2");
    plugin.sign(&list);
    let check = |version: &str| {
        let blocked = vec![Blocked { id: ID.parse().unwrap(), version: Some(version.parse().unwrap()) }];
        verifier(Trust::Official).block(blocked).check(&plugin.folder, &SDK)
    };
    assert!(matches!(check("1.0.0"), Err(NotTrusted::Blocked)));
    assert!(matches!(check("1.0.0+2"), Err(NotTrusted::Blocked)));
    // One build can be blocked alone. This one gets as far as the manifest, which says 1.0.0.
    assert!(matches!(check("1.0.0+1"), Err(NotTrusted::OtherVersion)));
}

#[test]
fn a_second_block_list_does_not_undo_the_first() {
    let plugin = Plugin::new("blocked-twice");
    let blocked = vec![Blocked { id: ID.parse().unwrap(), version: None }];
    let verifier = verifier(Trust::Official).block(blocked).block(Vec::new());
    assert!(matches!(verifier.check(&plugin.folder, &SDK), Err(NotTrusted::Blocked)));
}

#[test]
fn the_folder_is_named_by_its_full_path() {
    // Tests run in the crate's own folder, so this one is there.
    assert!(matches!(verifier(Trust::Official).check(Path::new("src"), &SDK), Err(NotTrusted::BadFolder)));
}

#[test]
fn a_list_or_signature_that_is_too_long_is_not_read() {
    let plugin = Plugin::new("long");
    plugin.sign_bytes(&vec![b' '; MAX_LIST as usize + 1]);
    assert!(matches!(plugin.check(), Err(NotTrusted::TooBig(name)) if name == LIST));
    plugin.sign(&plugin.list(&FILES));
    plugin.write(SIGNATURE, &vec![b' '; MAX_SIGNATURE as usize + 1]);
    assert!(matches!(plugin.check(), Err(NotTrusted::TooBig(name)) if name == SIGNATURE));
}

fn read(list: &Value) -> Result<list::List, NotTrusted> {
    list::read(list.to_string().as_bytes())
}

fn named(paths: &[&str]) -> Result<list::List, NotTrusted> {
    read(&list_of(paths.iter().map(|path| entry(path, b"")).collect()))
}

#[test]
fn paths_that_windows_could_misread_are_refused() {
    for good in ["plugin.json", "backend/lamp.exe", "a b/c-d_e.1.dll", ".hidden", "console.txt", "com10", "a~b", "a~"] {
        assert!(named(&[good]).is_ok(), "{good}");
    }
    for bad in [
        "",
        ".",
        "..",
        "../x",
        "a/../x",
        "a/./x",
        "/x",
        "a//x",
        "a/",
        "//server/share/x",
        r"\\server\share\x",
        r"a\x",
        "C:/x",
        "C:x",
        "x.exe:stream",
        "x.",
        "x ",
        "a./x",
        "a /x",
        "nul",
        "NUL.txt",
        "nul .txt",
        "a/com1.dll",
        "lpt9",
        "CONIN$",
        "a*",
        "a?",
        "a<b",
        "a|b",
        "a\"b",
        "a\nb",
        "a\0b",
        "lámpara",
        "LONGFI~1.DLL",
        "backen~1/lamp.exe",
    ] {
        assert!(matches!(named(&[bad]), Err(NotTrusted::UnsafePath(_))), "{bad:?}");
    }
    assert!(matches!(named(&[&"a".repeat(161)]), Err(NotTrusted::UnsafePath(_))));
}

#[test]
fn a_name_is_used_once() {
    for paths in
        [["a.dll", "a.dll"], ["a.dll", "A.dll"], ["bin/a", "Bin/b"], ["bin", "bin/a"], ["bin/a", "bin"], ["bin/a", "BIN"]]
    {
        assert!(matches!(named(&paths), Err(NotTrusted::SameName(_))), "{paths:?}");
    }
    assert!(named(&["bin/a", "bin/b", "bin/c/d"]).is_ok());
}

#[test]
fn a_list_of_a_kind_we_do_not_know_is_refused() {
    let good = list_of(vec![entry("a", b"")]);
    assert!(read(&good).is_ok());
    let mut newer = good.clone();
    newer["format"] = json!(2);
    assert!(matches!(read(&newer), Err(NotTrusted::UnknownFormat)));
    for (field, value) in [("extra", json!(1)), ("id", json!("Not An Id")), ("version", json!("1")), ("files", json!({}))] {
        let mut bad = good.clone();
        bad[field] = value;
        assert!(matches!(read(&bad), Err(NotTrusted::BadList)), "{field}");
    }
    let twice = good.to_string().replacen('{', r#"{"format":1,"#, 1);
    assert!(matches!(list::read(twice.as_bytes()), Err(NotTrusted::BadList)));
    for own in ["files.json", "FILES.JSON.minisig"] {
        assert!(matches!(named(&[own]), Err(NotTrusted::BadList)), "{own}");
    }
}

#[test]
fn a_newer_list_is_called_newer_whatever_is_in_it() {
    let mut newer = list_of(vec![entry("a", b"")]);
    newer["format"] = json!(2);
    newer["expires"] = json!("2030-01-01");
    assert!(matches!(read(&newer), Err(NotTrusted::UnknownFormat)));
}

#[test]
fn the_list_and_its_files_are_objects_not_rows_of_values() {
    let row = json!([1, ID, "1.0.0", []]);
    assert!(matches!(read(&row), Err(NotTrusted::BadList)));
    let row_inside = list_of(vec![json!(["a", 0, hash(b"")])]);
    assert!(matches!(read(&row_inside), Err(NotTrusted::BadList)));
}

#[test]
fn a_list_has_limits() {
    let sized = |sizes: Vec<u64>| {
        let files = sizes.iter().enumerate().map(|(n, size)| json!({ "path": format!("f{n}"), "size": size, "sha256": "" }));
        read(&list_of(files.collect()))
    };
    assert!(sized(vec![0; MAX_FILES]).is_ok());
    assert!(matches!(sized(vec![0; MAX_FILES + 1]), Err(NotTrusted::TooManyFiles)));
    assert!(matches!(sized(vec![MAX_FILE + 1]), Err(NotTrusted::TooBig(_))));
    assert!(sized(vec![MAX_FILE; (MAX_TOTAL / MAX_FILE) as usize]).is_ok());
    assert!(matches!(sized(vec![MAX_FILE; (MAX_TOTAL / MAX_FILE) as usize + 1]), Err(NotTrusted::TooBigTogether)));
}

/// A junction needs no special right on Windows, unlike a symbolic link.
fn link_folder(to: &Path, at: &Path) {
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output().unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
}

#[test]
fn links_are_refused() {
    let plugin = Plugin::new("link-inside");
    let outside = plugin.root.join("outside");
    fs::create_dir(&outside).unwrap();
    link_folder(&outside, &plugin.folder.join("assets"));
    assert!(matches!(plugin.check(), Err(NotTrusted::Link(path)) if path == "assets"));

    // And the plugin's folder itself.
    let plugin = Plugin::new("link-folder");
    let real = plugin.root.join("real");
    fs::rename(&plugin.folder, &real).unwrap();
    link_folder(&real, &plugin.folder);
    assert!(matches!(plugin.check(), Err(NotTrusted::BadFolder)));
}

/// Made up: the two letters minisign starts a public key with, then zeros. Nobody can sign for it. For tests only.
fn made_up_key() -> String {
    format!("RWQ{}", "A".repeat(53))
}

#[test]
fn minisign_refuses_what_is_not_a_signature_of_ours() {
    for bad in ["", "not a key", "RWQ"] {
        assert!(matches!(Verifier::official(bad), Err(NotTrusted::BadKey)), "{bad}");
    }
    let plugin = Plugin::new("minisign");
    let real = Verifier::official(&made_up_key()).unwrap();
    assert!(matches!(real.check(&plugin.folder, &SDK), Err(NotTrusted::BadSignature)));
}

/// A public key and its signature over `signed/files.json`: the kind every minisign knows, and minisign 2's default.
const REAL_KEYS: [(&str, &str); 2] = [
    (include_str!("signed/ed25519.pub"), include_str!("signed/ed25519.minisig")),
    (include_str!("signed/slhdsa.pub"), include_str!("signed/slhdsa.minisig")),
];
const REAL_LIST: &str = include_str!("signed/files.json");

fn really_signed(test: &str, list: &str, signature: &str) -> Plugin {
    let plugin = Plugin::new(test);
    plugin.write(MANIFEST, include_bytes!("signed/plugin.json"));
    plugin.write(LIST, list.as_bytes());
    plugin.write(SIGNATURE, signature.as_bytes());
    plugin
}

#[test]
fn a_real_signature_passes() {
    for (key, signature) in REAL_KEYS {
        let real = Verifier::official(key).unwrap();
        // Some editors and Git on Windows change the ends of the lines.
        for signature in [signature.to_owned(), signature.replace('\n', "\r\n")] {
            let plugin = really_signed("real", REAL_LIST, &signature);
            assert_eq!(real.check(&plugin.folder, &SDK).unwrap().manifest.id.as_str(), ID);
        }
    }
}

#[test]
fn a_real_signature_is_for_one_list_one_key_and_one_comment() {
    let [(key, signature), (other_key, other_signature)] = REAL_KEYS;
    let one_byte_changed = REAL_LIST.replacen("1.0.0", "1.0.1", 1);
    for (key, list, signature) in [
        (key, one_byte_changed.as_str(), signature.to_owned()),
        (other_key, &one_byte_changed, other_signature.to_owned()),
        (key, REAL_LIST, other_signature.to_owned()),
        (other_key, REAL_LIST, signature.to_owned()),
        (key, REAL_LIST, signature.replace("trusted comment: test only", "trusted comment: other")),
        (other_key, REAL_LIST, other_signature.replace("trusted comment: test only", "trusted comment: other")),
    ] {
        let plugin = really_signed("forged", list, &signature);
        let answer = Verifier::official(key).unwrap().check(&plugin.folder, &SDK);
        assert!(matches!(answer, Err(NotTrusted::BadSignature)), "{answer:?}");
    }
}

proptest! {
    #[test]
    fn any_bytes_are_survived(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let _ = list::read(&bytes);
    }

    #[test]
    fn a_safe_path_stays_inside_the_folder(path in r"[a-zA-Z0-9 ./\\:$-]{0,40}") {
        if list::is_safe(&path) {
            prop_assert!(!path.contains(['\\', ':']));
            prop_assert!(path.split('/').all(|part| !matches!(part, "" | "." | "..")));
        }
    }
}
