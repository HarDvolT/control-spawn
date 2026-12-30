//! Pretend devices on this PC, asked over real sockets, with the real core in front. Every number and key is made up.

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::Mutex as Shared;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{self as wire, Answers, Ask, Health, Snapshot};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::json;
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::*;
use crate::net::search_at;
use crate::pretend::{FRYER, LAMP, Pretend, id};

const LAMP_KEY: &str = "07070707070707070707070707070707";
const FRYER_KEY: &str = "09090909090909090909090909090909";

struct Plain;
impl Vault for Plain {
    fn seal(&self, text: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(text.to_vec())
    }
    fn open(&self, sealed: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
}

/// A lamp and a fryer, each at an address of its own.
#[derive(Clone)]
struct House {
    port: u16,
    lamp: Arc<Shared<Pretend>>,
    fryer: Arc<Shared<Pretend>>,
}

const LAMP_AT: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const FRYER_AT: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 3);

impl House {
    fn new() -> Self {
        let lamp = Pretend::new(LAMP, &[]);
        let mut fryer = Pretend::new(FRYER, &[]);
        (fryer.id, fryer.token) = (id(456), Token::from_hex(FRYER_KEY).unwrap());
        let first = UdpSocket::bind((LAMP_AT, 0)).unwrap();
        let port = first.local_addr().unwrap().port();
        let second = UdpSocket::bind((FRYER_AT, port)).unwrap();
        let house = Self { port, lamp: Arc::new(Shared::new(lamp)), fryer: Arc::new(Shared::new(fryer)) };
        for (socket, device) in [(first, house.lamp.clone()), (second, house.fryer.clone())] {
            std::thread::spawn(move || {
                let (started, mut buffer) = (Instant::now(), [0; 2048]);
                loop {
                    let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
                    for (_, answer) in device.lock().unwrap().hears(&buffer[..length], started.elapsed()) {
                        socket.send_to(&answer, from).unwrap();
                    }
                }
            });
        }
        house
    }

    fn plugin(&self) -> MiHome {
        let port = self.port;
        let search = move |_: &[Ipv4Addr]| search_at(&[LAMP_AT, FRYER_AT], port, Duration::from_millis(200));
        MiHome::searching(Arc::new(search), port)
    }
}

struct InMemory(House);
struct Task(JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl Launcher for InMemory {
    type Pipe = DuplexStream;
    type Process = Task;
    async fn launch(&mut self) -> io::Result<(DuplexStream, Task)> {
        let (ours, theirs) = tokio::io::duplex(4096);
        let plugin = self.0.plugin();
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

struct App {
    door: Door,
    stop: oneshot::Sender<()>,
    core: JoinHandle<()>,
}

impl App {
    fn start(house: &House, folder: &Path) -> Self {
        let manifest = include_str!("../../plugin.json");
        let manifest = Manifest::read(manifest, "com.controlspawn.mihome", &SDK, Trust::Official).unwrap();
        let (mut core, door) = Core::new();
        core.use_store(Store::new(folder.to_owned(), Plain));
        core.add_plugin(&manifest, InMemory(house.clone()), String::new());
        let (stop, stopped) = oneshot::channel::<()>();
        Self { door, stop, core: tokio::spawn(core.run(async { drop(stopped.await) })) }
    }

    async fn until(&self, wanted: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut snapshots = self.door.snapshots();
        let found = timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await;
        found.expect("it never came").unwrap().as_ref().clone()
    }

    async fn device(&self, id: u32, wanted: impl Fn(&wire::Device) -> bool) -> wire::Device {
        let mine = |s: &Snapshot| s.devices.iter().find(|d| d.id.local() == name(id) && wanted(d)).cloned();
        mine(&self.until(|s| mine(s).is_some()).await).unwrap()
    }

    async fn paste(&self, key: &str) {
        let answers = Answers([("key".to_owned(), key.to_owned())].into());
        let plugin = "com.controlspawn.mihome".parse().unwrap();
        self.door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
    }

    async fn says(&self, words: &str) {
        self.until(|s| s.plugins.iter().any(|p| p.why.as_deref().is_some_and(|why| why.contains(words)))).await;
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(5), self.core).await.unwrap().unwrap();
    }
}

fn folder(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("controlspawn-mihome-{name}-{}", std::process::id()))
}

#[tokio::test]
async fn a_key_finds_its_own_device() {
    let (house, folder) = (House::new(), folder("keys"));
    let app = App::start(&house, &folder);
    app.until(|s| s.plugins.iter().any(|p| p.state == wire::PluginState::Running)).await;
    app.paste("not a key").await;
    app.says("32 characters").await;

    app.paste(LAMP_KEY).await;
    let shown = app.device(123, |d| d.health == Health::Online && d.light.brightness.is_some()).await;
    assert_eq!((shown.name.as_str(), shown.light.on), ("Yeelight bulb", Some(true)));
    app.paste(FRYER_KEY).await;
    let shown = app.device(456, |d| d.health == Health::Online && d.appliance.is_some()).await;
    assert_eq!(shown.capabilities, [CapabilityKind::Appliance]);

    // The lamp does what the window asks, and says that it did.
    let set = serde_json::from_value(json!({ "brightness": 40 })).unwrap();
    let lamp = "com.controlspawn.mihome:0x000000000000007b".parse().unwrap();
    app.door.ask(Ask::SetLight { device: lamp, set }).await.unwrap();
    app.device(123, |d| d.light.brightness.is_some_and(|b| b.get() == 40)).await;
    assert_eq!(house.lamp.lock().unwrap().bright, 40);
    let seen = app.until(|_| true).await;
    let text = serde_json::to_string(&seen).unwrap();
    assert!(!text.contains(LAMP_KEY) && !text.contains(FRYER_KEY));
    app.close().await;

    // Nothing was ever asked of the fryer but what it is and how it is.
    let asked = house.fryer.lock().unwrap().methods().iter().map(ToString::to_string).collect::<Vec<_>>();
    assert!(asked.iter().all(|method| ["miIO.info", "get_properties"].contains(&method.as_str())), "{asked:?}");

    // Next time they come back by themselves.
    let app = App::start(&house, &folder);
    app.device(123, |d| d.health == Health::Online).await;
    app.device(456, |d| d.health == Health::Online).await;
    app.close().await;
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn a_key_that_nobody_takes_is_said() {
    let (house, folder) = (House::new(), folder("nobody"));
    let app = App::start(&house, &folder);
    app.until(|s| s.plugins.iter().any(|p| p.state == wire::PluginState::Running)).await;
    app.paste(&"ab".repeat(16)).await;
    app.says("No device took that key").await;
    assert!(app.until(|_| true).await.devices.is_empty());
    app.close().await;
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn values_are_carried_over_and_never_made_up() {
    let set = |set| change(&serde_json::from_value(set).unwrap());
    assert_eq!(set(json!({ "on": false })), Change { on: Some(false), ..Change::default() });
    let red = lamp::Rgb { r: 255, g: 0, b: 0 };
    assert_eq!(set(json!({ "color": "#FF0000" })).tone, Some(Tone::Color(red)));
    assert!(matches!(set(json!({ "color": "#FFF4E5" })).tone, Some(Tone::White(_))), "a near-white uses the white light");
    assert_eq!(set(json!({ "kelvin": 9000 })).tone, lamp::Kelvin::new(6500).ok().map(Tone::White));

    let reading = |mode| light(&Reading { on: true, brightness: 0, mode, kelvin: 4000, rgb: 0x0102FF });
    assert_eq!(serde_json::to_value(reading(1)).unwrap(), json!({ "on": true, "color": "#0102FF" }));
    assert_eq!(serde_json::to_value(reading(2)).unwrap(), json!({ "on": true, "kelvin": 4000 }));
    assert_eq!(serde_json::to_value(reading(3)).unwrap(), json!({ "on": true }));

    let state = |phase, minutes| FryerState {
        phase,
        target_temperature: Some(180.0),
        target_minutes: None,
        minutes_left: Some(minutes),
        turn_food: false,
        values: vec![],
    };
    let cooking = appliance(&state(fryer::Phase::Cooking, 7.0));
    assert_eq!((cooking.phase, cooking.set_to_celsius(), cooking.minutes_left()), (Phase::Cooking, Some(180), Some(7)));
    assert_eq!(appliance(&state(fryer::Phase::Idle, 7.0)).minutes_left(), None);
    assert_eq!(appliance(&state(fryer::Phase::Cooking, -1.0)).minutes_left(), None);
    assert_eq!((name(0xABC).as_str(), number("0x0000000000000abc")), ("0x0000000000000abc", Some(0xABC)));
}
