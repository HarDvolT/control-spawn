//! A start with nothing: no hardware, no plugins, empty settings (docs/rust/other-pcs.md, section 6).
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use cs_core::core::Core;
use cs_core::plugins::{self, SDK};
use cs_core::serve::serve;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{Filled, Health, LightsLook, PluginState, Snapshot};
use cs_ipc::rpc::{Message, RpcError};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};

/// Makers and product names from docs/rust and the plugins' own names.
const BRANDS: &[&str] = &[
    "AMD",
    "Armoury",
    "ASRock",
    "ASUS",
    "Careli",
    "Corsair",
    "Fintek",
    "G HUB",
    "GeForce",
    "Govee",
    "Home Assistant",
    "Hue",
    "HyperX",
    "iCUE",
    "Intel",
    "ITE",
    "LIFX",
    "Logitech",
    "Mi Home",
    "Nanoleaf",
    "Nuvoton",
    "NVIDIA",
    "OpenRGB",
    "Philips",
    "Radeon",
    "Razer",
    "Redragon",
    "ROG",
    "Ryzen",
    "Shelly",
    "SteelSeries",
    "Superlight",
    "Taichi",
    "TP-Link",
    "Tuya",
    "Vengeance",
    "Winbond",
    "WLED",
    "Xiaomi",
    "Yeelight",
    "ZLT",
];
/// Things nobody found on a PC with nothing.
const UNFOUND: &[&str] = &["fan", "fans", "header", "headers", "pump", "radiator", "lamp", "lamps", "bulb", "router", "fryer"];

/// Which of these stand in the text, as whole words: "rog" isn't in "program".
fn found<'a>(text: &str, list: &[&'a str]) -> Vec<&'a str> {
    let words = |text: &str| {
        let parts = text.split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty());
        format!(" {} ", parts.map(str::to_lowercase).collect::<Vec<_>>().join(" "))
    };
    let text = words(text);
    list.iter().copied().filter(|name| text.contains(&words(name))).collect()
}

/// The key of the scenes' lamps is no lamp that somebody found.
fn names_nothing(text: &str) {
    let text = &text.replace("\"lamps\":", "");
    let named = [found(text, BRANDS), found(text, UNFOUND)].concat();
    assert!(named.is_empty(), "{named:?} in {text}");
}

/// A data folder of its own.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("controlspawn-nothing-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn write(&self, file: &str, bytes: &[u8]) {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    /// Everything in it: each file with what it holds, and each folder with a `/` at its end.
    fn holds(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, folder: &Path, all: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if path.is_dir() {
                    all.insert(format!("{name}/"), Vec::new());
                    walk(root, &path, all);
                } else {
                    all.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut all = BTreeMap::new();
        walk(&self.0, &self.0, &mut all);
        all
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Turns it around behind what it is for. Nothing here is a real secret.
struct Backwards;
impl Vault for Backwards {
    fn seal(&self, text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
        Ok([purpose, &text.iter().rev().copied().collect::<Vec<_>>()].concat())
    }
    fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
        let text = sealed.strip_prefix(purpose).ok_or(io::ErrorKind::InvalidData)?;
        Ok(text.iter().rev().copied().collect())
    }
}

/// A plugin in this process, with one light or none.
#[derive(Clone, Copy)]
struct Quiet {
    light: bool,
}

impl Plugin for Quiet {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, host: &Host) -> Result<()> {
        if self.light {
            host.add(Device::light("1", "Pretend light")).await?;
            host.online("1").await;
        }
        Ok(())
    }
}

struct Task(JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Launcher for Quiet {
    type Pipe = DuplexStream;
    type Process = Task;
    async fn launch(&mut self) -> io::Result<(DuplexStream, Task)> {
        let (ours, theirs) = tokio::io::duplex(4096);
        let plugin = *self;
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

fn manifest(id: &str, more: Value) -> Manifest {
    let mut manifest = json!({
        "id": id, "name": "Pretend", "version": "0.1.0", "publisher": "Example",
        "sdk": "^0.1", "platforms": ["windows-x64"],
        "provides": { "capabilities": ["light@1"] },
        "backend": { "run": "pretend.exe" }
    });
    manifest.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    Manifest::read(&manifest.to_string(), id, &SDK, Trust::Official).unwrap()
}

/// Counts how often the future inside is woken and run.
struct Counted<F> {
    inner: Pin<Box<F>>,
    polls: Arc<AtomicUsize>,
}

impl<F: Future> Future for Counted<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<F::Output> {
        self.polls.fetch_add(1, Ordering::Relaxed);
        self.inner.as_mut().poll(context)
    }
}

/// The window's side of the pipe, in raw lines, so that it can also ask what no `Ask` can.
struct Window {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
    pipe: tokio::io::WriteHalf<DuplexStream>,
    newest: Snapshot,
    /// Every snapshot, as it came.
    heard: Vec<String>,
}

impl Window {
    fn take(&mut self, line: String) -> Message {
        let message = Message::parse(&line).unwrap();
        if let Message::Notification { params, .. } = &message {
            self.newest = serde_json::from_value(params.clone()).unwrap();
            self.heard.push(line);
        }
        message
    }

    async fn hears(&mut self) -> Message {
        let line = timeout(Duration::from_secs(20), self.lines.next_line()).await.expect("the core says nothing");
        self.take(line.unwrap().expect("the core closed the pipe"))
    }

    async fn says(&mut self, method: &str, params: Value) -> std::result::Result<Value, RpcError> {
        let line = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        self.pipe.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        loop {
            if let Message::Reply { result, .. } = self.hears().await {
                return result;
            }
        }
    }

    async fn until(&mut self, wanted: impl Fn(&Snapshot) -> bool) {
        while !wanted(&self.newest) {
            self.hears().await;
        }
    }
}

struct Running {
    window: Window,
    core: JoinHandle<()>,
    stop: oneshot::Sender<()>,
    polls: Arc<AtomicUsize>,
}

/// A core on this data folder, with a window that has heard from it.
async fn start(data: &Folder, add: impl FnOnce(&mut Core)) -> Running {
    let (mut core, door) = Core::new();
    core.use_store(Store::new(data.0.clone(), Backwards));
    add(&mut core);
    let (stop, stopped) = oneshot::channel::<()>();
    let polls = Arc::new(AtomicUsize::new(0));
    let run = core.run(async { drop(stopped.await) });
    let core = tokio::spawn(Counted { inner: Box::pin(run), polls: polls.clone() });
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    tokio::spawn(serve(theirs, door));
    let (reader, pipe) = tokio::io::split(ours);
    let lines = BufReader::new(reader).lines();
    let mut window = Window { lines, pipe, newest: Snapshot::default(), heard: Vec::new() };
    window.says("hello", json!({ "protocol": 1 })).await.unwrap();
    // The one the core holds before it runs has no word about the lights.
    window.until(|s| s.lights.is_some()).await;
    Running { window, core, stop, polls }
}

impl Running {
    /// Fails when the core has panicked.
    async fn end(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(20), self.core).await.expect("the core doesn't end").unwrap();
    }
}

fn look(effect: &str) -> Value {
    json!({ "effect": effect, "color": "#112233", "speed": 1.0, "brightness": 0.5 })
}

fn lights_are_off(snapshot: &Snapshot) -> bool {
    snapshot.lights.as_ref().is_some_and(|l| !l.on && l.look == LightsLook::default() && l.waits.is_none())
}

/// So that a new plugin's maker can't be forgotten in the list above.
#[test]
fn the_list_of_brands_has_every_plugin_of_ours() {
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut seen = 0;
    for folder in fs::read_dir(ours).unwrap() {
        let Ok(text) = fs::read_to_string(folder.unwrap().path().join("plugin.json")) else { continue };
        let manifest: Value = serde_json::from_str(&text).unwrap();
        let name = manifest["name"].as_str().unwrap();
        assert!(!found(name, BRANDS).is_empty(), "add {name} to the list");
        seen += 1;
    }
    assert!(seen > 0);
    assert_eq!(found("A program for Mi-Home.", BRANDS), ["Mi Home"], "whole words only");
}

#[tokio::test]
async fn a_start_with_nothing_has_no_device_and_names_nothing() {
    let (installed, data) = (Folder::new("installed"), Folder::new("first"));
    assert!(plugins::find(&installed.0).unwrap().is_empty());
    let mut running = start(&data, |_| {}).await;
    let window = &mut running.window;
    assert!(lights_are_off(&window.newest), "{:?}", window.newest);
    window.says("devices.find", json!({})).await.unwrap();

    assert!(!window.heard.is_empty());
    for line in &window.heard {
        let Ok(Message::Notification { params, .. }) = Message::parse(line) else { panic!("{line}") };
        let snapshot: Snapshot = serde_json::from_value(params).unwrap();
        assert!(snapshot.devices.is_empty() && snapshot.plugins.is_empty(), "{line}");
        names_nothing(line);
    }
    running.end().await;
    assert_eq!(data.holds(), BTreeMap::new(), "nothing is written before the user chooses something");
}

#[tokio::test]
async fn what_is_asked_of_nothing_is_refused_in_plain_words() {
    let data = Folder::new("asked");
    let mut running = start(&data, |_| {}).await;
    let window = &mut running.window;
    window.says("lights.set", json!({ "on": true, "look": look("Breathing") })).await.unwrap();
    window.says("lights.all", json!({ "look": look("Fire") })).await.unwrap();
    let chosen = |s: &Snapshot| s.lights.as_ref().is_some_and(|l| l.on && l.look.effect == "Fire");
    window.until(chosen).await;

    // The core has no rules to ask for yet.
    let unknown = "The core doesn't know that request.";
    let gone = "That device isn't there any more.";
    let nobody = "com.example.nobody:1";
    for (method, params, why) in [
        ("scene.start", json!({ "name": "Nowhere" }), "There is no scene with that name."),
        ("rule.run", json!({ "rule": "nowhere" }), unknown),
        ("lights.set", json!({ "on": true, "look": look("Nowhere") }), "This version doesn't know that effect."),
        ("light.set", json!({ "device": nobody, "set": { "on": true } }), gone),
        ("device.giveBack", json!({ "device": nobody }), gone),
        ("switch.off", json!({ "device": nobody }), gone),
        ("lights.connector", json!({ "device": nobody, "zone": 0, "lights": 1 }), "That connector isn't there right now."),
        ("plugin.turn", json!({ "plugin": "com.example.nobody", "on": true }), "That plugin can't be turned on or off now."),
        ("plugin.setUp", json!({ "plugin": "com.example.nobody", "answers": {} }), "This version of the core can't do that yet."),
    ] {
        let error = window.says(method, params).await.unwrap_err();
        assert_eq!(error.message, why, "{method}");
        names_nothing(&error.message);
    }
    let history = window.says("history.list", json!({})).await.unwrap();
    assert_eq!(history, json!({ "on": true, "bytes": 0, "series": [] }));
    let wrong = window.says("history.range", json!({ "from": 1 })).await.unwrap_err();
    assert_eq!(wrong.code, cs_ipc::rpc::code::INVALID_PARAMS);
    // The core still answers, and nothing of the above changed anything.
    window.says("devices.find", json!({})).await.unwrap();
    assert!(chosen(&window.newest) && window.newest.devices.is_empty() && window.newest.plugins.is_empty());
    for line in &window.heard {
        names_nothing(line);
    }
    running.end().await;

    let written = data.holds();
    assert_eq!(written.keys().collect::<Vec<_>>(), ["lights.json"]);
    names_nothing(&String::from_utf8_lossy(&written["lights.json"]));

    // The next start has the lights on, and still nothing else.
    let mut again = start(&data, |_| {}).await;
    again.window.until(chosen).await;
    assert!(again.window.newest.devices.is_empty());
    again.end().await;
}

/// It starts as if there were none. The old files are kept, and the user hears of them.
#[tokio::test]
async fn broken_files_do_not_stop_the_start_and_are_kept() {
    const PLUGIN: &str = "com.example.box";
    const FILES: [&str; 3] = ["lights.json", "settings/com.example.box.json", "secrets/com.example.box/password"];
    let form = json!({
        "permissions": { "secrets": ["password"] },
        "setup": [
            { "name": "address", "label": "Address", "kind": "text" },
            { "name": "password", "label": "Password", "kind": "secret" }
        ]
    });
    let huge = vec![b'x'; 10_000_000];
    let cases: [(&str, Option<[&[u8]; 3]>); 5] = [
        ("empty", Some([b"", b"", b""])),
        ("half", Some([br#"{"on":true,"look":{"eff"#, br#"{"address":"192.0."#, b"controlspawn/com.exam"])),
        ("not-json", Some([b"not JSON at all", b"not JSON at all", b"not locked at all"])),
        ("huge", Some([&huge, &huge, &huge])),
        // A folder where each file should be, with something in it that must not get lost.
        ("folder", None),
    ];
    for (name, contents) in cases {
        let data = Folder::new(name);
        for (i, file) in FILES.iter().enumerate() {
            match contents {
                Some(contents) => data.write(file, contents[i]),
                None => data.write(&format!("{file}/keep.txt"), b"keep"),
            }
        }
        let before = data.holds();
        let mut running =
            start(&data, |core| core.add_plugin(&manifest(PLUGIN, form.clone()), Quiet { light: false }, String::new())).await;
        let window = &mut running.window;
        window.until(|s| s.plugins.first().is_some_and(|p| p.state == PluginState::Running)).await;
        assert!(window.newest.devices.is_empty() && lights_are_off(&window.newest), "{name}");
        // An empty form is all the user gets to see of it.
        let filled: Vec<_> = window.newest.plugins[0].setup.iter().map(|field| field.filled.clone()).collect();
        assert_eq!(filled, [Filled::Text(String::new()), Filled::Secret(false)], "{name}");
        // What is locked can only be typed in again, so nobody needs the old one.
        let aside = |name: String| if name.contains("secrets") { name } else { name.replace(".json", ".damaged") };
        let kept: BTreeMap<_, _> = match contents {
            Some(_) => before.into_iter().map(|(name, holds)| (aside(name), holds)).collect(),
            None => before,
        };
        assert!(data.holds() == kept, "{name}: something was lost by starting");
        let notes = window.newest.notes.clone();
        let says = if contents.is_some() { "couldn't be read." } else { "can't be read." };
        assert!(notes.len() == 2 && notes.iter().all(|note| note.contains(says)), "{name}: {notes:?}");
        assert!(notes[1].starts_with("What you typed in for Pretend"));
        window.says("note.close", json!({ "text": notes[0] })).await.unwrap();
        window.until(|s| s.notes == notes[1..]).await;

        let answers = json!({ "plugin": PLUGIN, "answers": { "address": "192.0.2.1", "password": "pretend" } });
        let lights = json!({ "on": false, "look": look("Fire") });
        if contents.is_some() {
            window.says("lights.set", lights).await.unwrap();
            window.says("plugin.setUp", answers).await.unwrap();
            let after = data.holds();
            // The password was typed in again.
            let mut old = kept.iter().filter(|(name, _)| !name.contains("password"));
            assert!(old.all(|(name, holds)| after.get(name) == Some(holds)), "{name}");
            assert_eq!(after.len(), kept.len() + 2);
        } else {
            assert!(window.says("plugin.setUp", answers).await.unwrap_err().message.starts_with("It couldn't be saved: "));
            // Saving over a folder can't work, and it says so.
            let error = window.says("lights.set", lights).await.unwrap_err();
            assert!(error.message.starts_with("It couldn't be saved: "), "{error}");
            assert_eq!(fs::read(data.0.join("lights.json/keep.txt")).unwrap(), b"keep");
        }
        running.end().await;
    }
}

/// How much an idle core does. Run it by hand, and see the numbers:
/// `cargo test -p cs-core --test nothing --locked -- --ignored --nocapture`
#[tokio::test]
#[ignore = "takes half a minute and only prints numbers"]
async fn an_idle_core_wakes_and_says_little() {
    for lights in [false, true] {
        let data = Folder::new("idle");
        let mut running = start(&data, |core| {
            for n in 1..=5 {
                let id = format!("com.example.quiet{n}");
                core.add_plugin(&manifest(&id, json!({})), Quiet { light: true }, String::new());
            }
        })
        .await;
        let window = &mut running.window;
        window.until(|s| s.devices.len() == 5 && s.devices.iter().all(|d| d.health == Health::Online)).await;
        if lights {
            window.says("lights.set", json!({ "on": true, "look": look("Static") })).await.unwrap();
        }
        // What the start still has to say goes by first.
        let settled = Instant::now() + Duration::from_secs(3);
        while let Ok(line) = timeout_at(settled, window.lines.next_line()).await {
            window.take(line.unwrap().unwrap());
        }

        let before = running.polls.load(Ordering::Relaxed);
        let (mut messages, mut bytes) = (0, 0);
        let until = Instant::now() + Duration::from_secs(10);
        while let Ok(line) = timeout_at(until, window.lines.next_line()).await {
            (messages, bytes) = (messages + 1, bytes + line.unwrap().unwrap().len() + 1);
        }
        let wakes = running.polls.load(Ordering::Relaxed) - before;
        let setting = if lights { "on" } else { "off" };
        println!("lights {setting}: the core woke {wakes} times and sent {messages} messages, {bytes} bytes, in 10 s");
        // Very wide: only something that spins or repeats itself gets past these.
        assert!(wakes < 2000 && bytes < 1_000_000);
        running.end().await;
    }
}
