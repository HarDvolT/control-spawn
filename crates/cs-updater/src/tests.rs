//! Everything outside the crate is pretend: the server, the installer, the memory and the PC. The key and the signatures
//! are real minisign ones, made by [`key`].

mod key;

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::sync::OnceLock;

use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use key::TestKey;

const ADDRESS: &str = "https://updates.example.invalid/update.json";
const SETUP: &[u8] = b"not a real installer";
const NAME: &str = "setup-2.1.0.exe";

fn our_key() -> &'static TestKey {
    static KEY: OnceLock<TestKey> = OnceLock::new();
    KEY.get_or_init(|| TestKey::new(7))
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn manifest() -> Value {
    json!({
        "schema": 1, "version": "2.1.0", "oldest_from": "2.0.0", "date": "2030-01-31",
        "file": { "name": NAME, "size": SETUP.len(), "sha256": hash(SETUP) },
        "notes": "Better.\nFaster."
    })
}

fn with(field: &str, value: Value) -> Value {
    let mut changed = manifest();
    changed[field] = value;
    changed
}

/// What happens to the pretend installer, seen from outside.
#[derive(Default)]
struct Disk {
    file: Vec<u8>,
    started: Vec<Vec<u8>>,
    held: usize,
    refuses_to_start: bool,
    unreadable: bool,
}

struct Held(Rc<RefCell<Disk>>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.borrow_mut().held -= 1;
    }
}

impl Installer for Held {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let disk = self.0.borrow();
        if disk.unreadable {
            return Err(io::Error::other("bad sector"));
        }
        let rest = disk.file.get(offset as usize..).unwrap_or_default();
        // A few bytes at a time, as a real read may.
        let read = rest.len().min(buffer.len()).min(3);
        buffer[..read].copy_from_slice(&rest[..read]);
        Ok(read)
    }

    fn start(&mut self) -> io::Result<()> {
        let mut disk = self.0.borrow_mut();
        if disk.refuses_to_start {
            return Err(io::Error::other("no"));
        }
        let file = disk.file.clone();
        disk.started.push(file);
        Ok(())
    }
}

#[derive(Default)]
struct Web {
    pages: BTreeMap<String, Vec<u8>>,
    setup: Vec<u8>,
    downloads: usize,
    disk: Rc<RefCell<Disk>>,
}

impl Web {
    fn new(manifest: &Value) -> Self {
        let mut web = Self { setup: SETUP.to_vec(), ..Self::default() };
        web.publish(manifest.to_string().as_bytes());
        web
    }

    fn publish(&mut self, manifest: &[u8]) {
        self.publish_signed(manifest, our_key().sign(manifest).as_bytes());
    }

    fn publish_signed(&mut self, manifest: &[u8], signature: &[u8]) {
        self.pages.insert(ADDRESS.to_owned(), manifest.to_vec());
        self.pages.insert(format!("{ADDRESS}.minisig"), signature.to_vec());
    }
}

impl Server for Web {
    type Installer = Held;

    fn small(&mut self, address: &str, _most: usize) -> io::Result<Vec<u8>> {
        self.pages.get(address).cloned().ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn installer(&mut self, address: &str, name: &str, size: u64) -> io::Result<Held> {
        assert_eq!((address, name, size), (ADDRESS, NAME, SETUP.len() as u64));
        self.downloads += 1;
        let mut disk = self.disk.borrow_mut();
        disk.file.clone_from(&self.setup);
        disk.held += 1;
        Ok(Held(Rc::clone(&self.disk)))
    }
}

#[derive(Default)]
struct Remembered {
    seen: Option<Seen>,
    unreadable: bool,
    unwritable: bool,
}

impl Memory for Remembered {
    fn seen(&mut self) -> io::Result<Option<Seen>> {
        if self.unreadable { Err(io::Error::other("damaged")) } else { Ok(self.seen.clone()) }
    }

    fn remember(&mut self, seen: &Seen) -> io::Result<()> {
        if self.unwritable {
            return Err(io::Error::other("full"));
        }
        self.seen = Some(seen.clone());
        Ok(())
    }
}

/// Answers in turn, and then keeps saying [`Now::Good`].
#[derive(Default)]
struct Moments(VecDeque<Now>);

impl Pc for Moments {
    fn now(&mut self) -> Now {
        self.0.pop_front().unwrap_or(Now::Good)
    }
}

fn good() -> Moments {
    Moments::default()
}

fn updater(installed: &str) -> Updater<Held> {
    Updater::new(&our_key().public(), installed.parse().unwrap()).unwrap()
}

fn look(web: &mut Web, memory: &mut Remembered) -> Result<Manifest, NotUpdated> {
    updater("2.0.0").look(web, memory, ADDRESS)
}

/// Up to a checked download.
fn ready(web: &mut Web) -> Updater<Held> {
    let mut updater = updater("2.0.0");
    updater.look(web, &mut Remembered::default(), ADDRESS).unwrap();
    updater.download(web).unwrap();
    updater
}

fn seen(version: &str, date: &str) -> Seen {
    Seen { version: version.parse().unwrap(), date: Date::try_from(date.to_owned()).unwrap() }
}

#[test]
fn a_good_update_goes_through_the_three_steps() {
    let mut web = Web::new(&manifest());
    let mut memory = Remembered::default();
    let mut updater = updater("2.0.0");
    assert_eq!(updater.step(), Step::Idle);
    let found = updater.look(&mut web, &mut memory, ADDRESS).unwrap();
    assert_eq!(found.version, Version::new(2, 1, 0));
    assert_eq!(found.notes, "Better.\nFaster.");
    assert_eq!(memory.seen, Some(seen("2.1.0", "2030-01-31")));
    assert_eq!(updater.step(), Step::Found);
    updater.download(&mut web).unwrap();
    assert_eq!(updater.step(), Step::Ready);
    updater.start(&mut good(), By::Itself).unwrap();
    assert_eq!(updater.step(), Step::Idle);
    let disk = web.disk.borrow();
    assert_eq!(disk.started, [SETUP]);
    assert_eq!(disk.held, 0);
}

#[test]
fn a_step_out_of_order_does_nothing() {
    let mut web = Web::new(&manifest());
    let mut updater = updater("2.0.0");
    assert!(matches!(updater.download(&mut web), Err(NotUpdated::NothingFound)));
    assert!(matches!(updater.start(&mut good(), By::User), Err(NotUpdated::NothingReady)));
    updater.look(&mut web, &mut Remembered::default(), ADDRESS).unwrap();
    assert!(matches!(updater.start(&mut good(), By::User), Err(NotUpdated::NothingReady)));
    assert_eq!((web.downloads, updater.step()), (0, Step::Found));
}

#[test]
fn stopping_lets_go_of_the_file() {
    let mut web = Web::new(&manifest());
    let mut updater = ready(&mut web);
    assert_eq!(web.disk.borrow().held, 1);
    updater.stop();
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Idle, 0));
}

#[test]
fn the_signature_is_over_the_exact_bytes_and_comes_before_reading_them() {
    let good = manifest().to_string();
    let signature = our_key().sign(good.as_bytes());
    let mut web = Web::new(&manifest());
    for changed in [format!("{good} "), good.replace("2.1.0\"", "2.1.1\""), "nonsense".to_owned()] {
        web.publish_signed(changed.as_bytes(), signature.as_bytes());
        assert!(matches!(look(&mut web, &mut Remembered::default()), Err(NotUpdated::BadSignature)), "{changed}");
    }
    web.publish(b"nonsense");
    assert!(matches!(look(&mut web, &mut Remembered::default()), Err(NotUpdated::BadManifest("form"))));
}

#[test]
fn only_our_key_counts() {
    let text = manifest().to_string();
    let mut web = Web::new(&manifest());
    web.publish_signed(text.as_bytes(), TestKey::new(8).sign(text.as_bytes()).as_bytes());
    let mut memory = Remembered::default();
    assert!(matches!(look(&mut web, &mut memory), Err(NotUpdated::BadSignature)));
    // Nothing is remembered from a manifest that isn't ours.
    assert_eq!(memory.seen, None);
    for bad in ["", "not a key", "RWQ"] {
        assert!(matches!(Updater::<Held>::new(bad, Version::new(1, 0, 0)), Err(NotUpdated::BadKey)), "{bad}");
    }
}

#[test]
fn the_trusted_comment_is_signed_too() {
    let text = manifest().to_string();
    let signature = our_key().sign(text.as_bytes()).replace("trusted comment: test only", "trusted comment: other");
    let mut web = Web::new(&manifest());
    web.publish_signed(text.as_bytes(), signature.as_bytes());
    assert!(matches!(look(&mut web, &mut Remembered::default()), Err(NotUpdated::BadSignature)));
}

#[test]
fn too_long_a_manifest_or_signature_is_not_read() {
    let mut web = Web::new(&manifest());
    web.publish_signed(&vec![b' '; MAX_MANIFEST + 1], b"x");
    assert!(matches!(look(&mut web, &mut Remembered::default()), Err(NotUpdated::TooBig)));
    web.publish_signed(b"x", &vec![b' '; MAX_SIGNATURE + 1]);
    assert!(matches!(look(&mut web, &mut Remembered::default()), Err(NotUpdated::TooBig)));
}

#[test]
fn an_unknown_schema_is_refused_in_a_plain_sentence() {
    let mut newer = with("schema", json!(2));
    newer["channel"] = json!("new thing");
    let error = look(&mut Web::new(&newer), &mut Remembered::default()).unwrap_err();
    assert!(matches!(error, NotUpdated::UnknownSchema));
    assert!(error.to_string().contains("install it by hand"));
}

fn read(manifest: &Value) -> Result<Manifest, NotUpdated> {
    manifest::read(manifest.to_string().as_bytes())
}

#[test]
fn every_field_has_its_limits() {
    let file = |field: &str, value: Value| {
        let mut changed = manifest();
        changed["file"][field] = value;
        changed
    };
    for (what, bad) in [
        ("form", with("extra", json!(1))),
        ("form", file("url", json!("x"))),
        ("form", with("version", json!(2))),
        ("version", with("version", json!("2.1"))),
        ("version", with("version", json!("2.1.0-beta"))),
        ("version", with("version", json!("2.1.0+1"))),
        // A good version in every other way, only long.
        ("version", with("version", json!("1111111111111111.1111111111111111.1"))),
        ("oldest_from", with("oldest_from", json!("2.1.1"))),
        ("date", with("date", json!("2030-1-31"))),
        ("date", with("date", json!("2030-02-29"))),
        ("date", with("date", json!("2030-13-01"))),
        ("date", with("date", json!("2030-01-00"))),
        ("date", with("date", json!("+030-01-01"))),
        ("file size", file("size", json!(0))),
        ("file size", file("size", json!(MAX_INSTALLER + 1))),
        ("file hash", file("sha256", json!("ab"))),
        ("file hash", file("sha256", json!("A".repeat(64)))),
        ("notes", with("notes", json!("a".repeat(MAX_NOTES + 1)))),
    ] {
        assert!(matches!(read(&bad), Err(NotUpdated::BadManifest(field)) if field == what), "{bad}");
    }
    assert!(read(&with("notes", json!("ä".repeat(MAX_NOTES)))).is_ok());
    assert!(read(&with("date", json!("2028-02-29"))).is_ok());
    assert!(read(&file("size", json!(MAX_INSTALLER))).is_ok());
}

#[test]
fn hidden_and_reversing_characters_are_refused() {
    for bad in ['\r', '\t', '\0', '\u{202E}', '\u{2066}', '\u{200B}', '\u{200F}', '\u{FEFF}', '\u{3164}', '\u{E0041}'] {
        let notes = with("notes", json!(format!("a{bad}b")));
        assert!(matches!(read(&notes), Err(NotUpdated::BadManifest("notes"))), "{bad:?}");
    }
    // Some scripts and emoji need the joiners.
    assert!(read(&with("notes", json!("a\u{200D}b\u{200C}c"))).is_ok());
}

#[test]
fn the_file_name_is_a_plain_program_name() {
    let named = |name: &str| {
        let mut changed = manifest();
        changed["file"]["name"] = json!(name);
        read(&changed)
    };
    for good in ["setup.exe", "Control-Spawn_2.1.0.EXE"] {
        assert!(named(good).is_ok(), "{good}");
    }
    let long = format!("{}.exe", "a".repeat(97));
    for bad in [
        "",
        ".exe",
        "setup",
        "setup.msi",
        "../setup.exe",
        r"a\setup.exe",
        "C:setup.exe",
        "set up.exe",
        "-x.exe",
        "nul.exe",
        "com1.2.exe",
        "setup.exe.",
        "setup\u{202E}.exe",
        long.as_str(),
    ] {
        assert!(matches!(named(bad), Err(NotUpdated::BadManifest("file name"))), "{bad:?}");
    }
}

#[test]
fn the_same_or_an_older_version_is_refused() {
    for installed in ["2.1.0", "2.2.0", "3.0.0", "2.1.0+5"] {
        let mut web = Web::new(&manifest());
        let mut memory = Remembered::default();
        let mut updater = updater(installed);
        assert!(matches!(updater.look(&mut web, &mut memory, ADDRESS), Err(NotUpdated::NotNewer)), "{installed}");
        assert_eq!(updater.step(), Step::Idle);
        // Still worth remembering.
        assert_eq!(memory.seen, Some(seen("2.1.0", "2030-01-31")));
    }
    // A test build before the release is older than the release.
    let mut web = Web::new(&manifest());
    assert!(updater("2.1.0-rc.1").look(&mut web, &mut Remembered::default(), ADDRESS).is_ok());
}

#[test]
fn a_version_below_the_oldest_allowed_is_refused() {
    let mut web = Web::new(&manifest());
    let answer = updater("1.9.9").look(&mut web, &mut Remembered::default(), ADDRESS);
    assert!(matches!(answer, Err(NotUpdated::TooOldHere(oldest)) if oldest == Version::new(2, 0, 0)));
}

#[test]
fn an_older_manifest_than_one_seen_is_refused() {
    for newest in [seen("2.2.0", "2030-01-31"), seen("2.1.0", "2030-02-01")] {
        let mut memory = Remembered { seen: Some(newest.clone()), ..Remembered::default() };
        assert!(matches!(look(&mut Web::new(&manifest()), &mut memory), Err(NotUpdated::Stale)), "{newest:?}");
        assert_eq!(memory.seen, Some(newest));
    }
    // The newest one again is fine, and so is a newer one.
    for before in [seen("2.1.0", "2030-01-31"), seen("2.0.5", "2029-12-31")] {
        let mut memory = Remembered { seen: Some(before), ..Remembered::default() };
        assert!(look(&mut Web::new(&manifest()), &mut memory).is_ok());
        assert_eq!(memory.seen, Some(seen("2.1.0", "2030-01-31")));
    }
}

#[test]
fn without_its_memory_nothing_is_offered() {
    for mut memory in
        [Remembered { unreadable: true, ..Remembered::default() }, Remembered { unwritable: true, ..Remembered::default() }]
    {
        let mut updater = updater("2.0.0");
        let answer = updater.look(&mut Web::new(&manifest()), &mut memory, ADDRESS);
        assert!(matches!(answer, Err(NotUpdated::Memory(_))));
        assert_eq!(updater.step(), Step::Idle);
    }
}

#[test]
fn what_is_remembered_can_be_saved_as_text() {
    let newest = seen("2.1.0", "2030-01-31");
    let text = serde_json::to_string(&newest).unwrap();
    assert_eq!(serde_json::from_str::<Seen>(&text).unwrap(), newest);
    assert!(serde_json::from_str::<Seen>(&text.replace("01-31", "99-99")).is_err());
}

#[test]
fn a_bad_answer_later_keeps_what_was_found() {
    let mut web = Web::new(&manifest());
    let mut memory = Remembered::default();
    let mut updater = updater("2.0.0");
    updater.look(&mut web, &mut memory, ADDRESS).unwrap();
    updater.download(&mut web).unwrap();

    // The same news keeps the download.
    updater.look(&mut web, &mut memory, ADDRESS).unwrap();
    assert_eq!(updater.step(), Step::Ready);
    // So do an old manifest, a broken signature and no answer at all.
    web.publish(with("date", json!("2029-01-01")).to_string().as_bytes());
    assert!(matches!(updater.look(&mut web, &mut memory, ADDRESS), Err(NotUpdated::Stale)));
    web.publish_signed(b"{}", b"x");
    assert!(matches!(updater.look(&mut web, &mut memory, ADDRESS), Err(NotUpdated::BadSignature)));
    web.pages.clear();
    assert!(matches!(updater.look(&mut web, &mut memory, ADDRESS), Err(NotUpdated::Fetch(_))));
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Ready, 1));

    // Newer news replaces it.
    web.publish(with("date", json!("2030-03-01")).to_string().as_bytes());
    updater.look(&mut web, &mut memory, ADDRESS).unwrap();
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Found, 0));
}

#[test]
fn a_download_with_another_size_or_content_is_not_kept() {
    let longer = [SETUP, b"x"].concat();
    let shorter = SETUP[1..].to_vec();
    let mut changed = SETUP.to_vec();
    changed[0] ^= 1;
    for (setup, wrong_size) in [(longer, true), (shorter, true), (Vec::new(), true), (changed, false)] {
        let mut web = Web::new(&manifest());
        web.setup = setup;
        let mut updater = updater("2.0.0");
        updater.look(&mut web, &mut Remembered::default(), ADDRESS).unwrap();
        let answer = updater.download(&mut web);
        match answer {
            Err(NotUpdated::WrongSize) => assert!(wrong_size),
            Err(NotUpdated::Changed) => assert!(!wrong_size),
            other => panic!("{other:?}"),
        }
        assert_eq!((updater.step(), web.disk.borrow().held), (Step::Found, 0));
    }
}

#[test]
fn a_file_changed_after_the_download_is_not_started() {
    let mut web = Web::new(&manifest());
    let mut updater = ready(&mut web);
    web.disk.borrow_mut().file[0] ^= 1;
    assert!(matches!(updater.start(&mut good(), By::User), Err(NotUpdated::Changed)));
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Found, 0));
    assert!(web.disk.borrow().started.is_empty());
    // And it can be fetched again.
    updater.download(&mut web).unwrap();
    updater.start(&mut good(), By::User).unwrap();
    assert_eq!(web.disk.borrow().started, [SETUP]);
}

#[test]
fn a_file_that_cannot_be_read_is_not_started() {
    let mut web = Web::new(&manifest());
    let mut updater = ready(&mut web);
    web.disk.borrow_mut().unreadable = true;
    assert!(matches!(updater.start(&mut good(), By::User), Err(NotUpdated::Unreadable(_))));
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Found, 0));
    assert!(matches!(updater.download(&mut web), Err(NotUpdated::Unreadable(_))));
    assert_eq!((updater.step(), web.disk.borrow().held), (Step::Found, 0));
    assert!(web.disk.borrow().started.is_empty());
}

#[test]
fn it_never_starts_by_itself_while_a_fan_is_driven_or_the_pc_sleeps() {
    let mut web = Web::new(&manifest());
    let mut updater = ready(&mut web);
    // Said at once, or only after the file was read again.
    for moments in [vec![Now::FanDriven], vec![Now::Good, Now::FanDriven]] {
        let answer = updater.start(&mut Moments(moments.into()), By::Itself);
        assert!(matches!(answer, Err(NotUpdated::FanDriven)));
    }
    for by in [By::Itself, By::User] {
        for moments in [vec![Now::Asleep], vec![Now::Good, Now::Asleep]] {
            let answer = updater.start(&mut Moments(moments.into()), by);
            assert!(matches!(answer, Err(NotUpdated::Asleep)), "{by:?}");
        }
    }
    assert!(web.disk.borrow().started.is_empty());
    assert_eq!(updater.step(), Step::Ready);
    // The user may, with a fan driven.
    updater.start(&mut Moments([Now::FanDriven, Now::FanDriven].into()), By::User).unwrap();
    assert_eq!(web.disk.borrow().started, [SETUP]);
}

#[test]
fn an_installer_that_does_not_start_can_be_tried_again() {
    let mut web = Web::new(&manifest());
    let mut updater = ready(&mut web);
    web.disk.borrow_mut().refuses_to_start = true;
    assert!(matches!(updater.start(&mut good(), By::User), Err(NotUpdated::Start(_))));
    assert_eq!(updater.step(), Step::Ready);
    web.disk.borrow_mut().refuses_to_start = false;
    updater.start(&mut good(), By::User).unwrap();
}

/// A good manifest with its signature, signed once for all the cases below.
fn published() -> &'static (Vec<u8>, Vec<u8>) {
    static GOOD: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    GOOD.get_or_init(|| {
        let text = manifest().to_string().into_bytes();
        let signature = our_key().sign(&text).into_bytes();
        (text, signature)
    })
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..400)
}

proptest! {
    #[test]
    fn any_bytes_are_survived(manifest in bytes(), signature in bytes()) {
        let _ = manifest::read(&manifest);
        let mut web = Web::default();
        web.publish_signed(&manifest, &signature);
        prop_assert!(look(&mut web, &mut Remembered::default()).is_err());
    }

    #[test]
    fn a_changed_manifest_is_never_trusted(at in any::<prop::sample::Index>(), byte in any::<u8>(), how in 0..3) {
        let (good, signature) = published();
        let mut changed = good.clone();
        let at = at.index(changed.len());
        match how {
            0 => changed[at] = byte,
            1 => changed.insert(at, byte),
            _ => {
                changed.remove(at);
            }
        }
        prop_assume!(&changed != good);
        let mut web = Web::default();
        web.publish_signed(&changed, signature);
        let mut memory = Remembered::default();
        prop_assert!(matches!(look(&mut web, &mut memory), Err(NotUpdated::BadSignature)));
        prop_assert_eq!(memory.seen, None);
    }

    #[test]
    fn a_changed_signature_changes_nothing_that_is_read(at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let (good, signature) = published();
        let mut changed = signature.clone();
        let at = at.index(changed.len());
        changed[at] = byte;
        let mut web = Web::default();
        web.publish_signed(good, &changed);
        // Some bytes don't matter, such as the comment nobody signs.
        match look(&mut web, &mut Remembered::default()) {
            Ok(found) => prop_assert_eq!(Some(found), manifest::read(good).ok()),
            Err(error) => prop_assert!(matches!(error, NotUpdated::BadSignature), "{}", error),
        }
    }

    #[test]
    fn whatever_is_read_stays_within_the_limits(at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let mut changed = published().0.clone();
        let at = at.index(changed.len());
        changed[at] = byte;
        if let Ok(read) = manifest::read(&changed) {
            prop_assert!(read.file.size > 0 && read.file.size <= MAX_INSTALLER);
            prop_assert!(read.oldest_from <= read.version);
            prop_assert!(read.notes.chars().count() <= MAX_NOTES);
            prop_assert!(!read.file.name.contains(['/', '\\', ':']));
        }
    }

    #[test]
    fn only_the_signed_installer_starts(setup in bytes()) {
        let mut web = Web::new(&manifest());
        web.setup.clone_from(&setup);
        let mut updater = updater("2.0.0");
        updater.look(&mut web, &mut Remembered::default(), ADDRESS).unwrap();
        prop_assert_eq!(updater.download(&mut web).is_ok(), setup == SETUP);
    }
}
