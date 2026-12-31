//! The whole way: the plugin host, the plugin, and pretend lights on this PC's loopback addresses. No real light.
//! Each test has addresses of its own, 127.0.N.x, so they can run at the same time.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::{Allowed, Event};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::*;
use govee::Govee;
use serde_json::{Map, Value, json};
use tokio::io::DuplexStream;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

/// The plugin's "second" in these tests.
const TICK: Duration = Duration::from_millis(100);
/// For tests that need a change to still be waiting: the plugin holds it a quarter of this, a whole second.
const SLOW_TICK: Duration = Duration::from_secs(4);
const FIRST: &str = "AA:BB:CC:DD:EE:FF:00:01";
const SECOND: &str = "AA:BB:CC:DD:EE:FF:00:02";

fn manifest() -> Manifest {
    let sdk = semver::Version::new(0, 1, 0);
    Manifest::read(include_str!("../plugin.json"), "com.controlspawn.govee", &sdk, Trust::Official).unwrap()
}

/// A light that remembers what it was told.
struct Told {
    id: &'static str,
    model: &'static str,
    /// It says nothing, as if it had no power.
    silent: bool,
    on: u64,
    brightness: u64,
    color: Value,
    kelvin: u64,
    /// Every message that reached it: when, which and what.
    heard: Vec<(Instant, String, Value)>,
}

#[derive(Clone)]
struct PretendLight {
    told: Arc<Mutex<Told>>,
    socket: Arc<UdpSocket>,
}

impl PretendLight {
    async fn start(address: &str, id: &'static str, model: &'static str) -> Self {
        let socket = Arc::new(UdpSocket::bind(format!("{address}:4003")).await.unwrap());
        let color = json!({ "r": 0, "g": 0, "b": 0 });
        let told = Told { id, model, silent: false, on: 0, brightness: 50, color, kelvin: 4000, heard: Vec::new() };
        let light = Self { told: Arc::new(Mutex::new(told)), socket };
        tokio::spawn(light.clone().listen());
        light
    }

    async fn listen(self) {
        let mut packet = [0; 1024];
        loop {
            // Windows reports here that an earlier answer found nobody.
            let Ok((length, from)) = self.socket.recv_from(&mut packet).await else { continue };
            let message: Value = serde_json::from_slice(&packet[..length]).unwrap();
            let cmd = message["msg"]["cmd"].as_str().unwrap().to_owned();
            let data = message["msg"]["data"].clone();
            let answer = {
                let mut told = self.told.lock().unwrap();
                told.heard.push((Instant::now(), cmd.clone(), data.clone()));
                if told.silent {
                    continue;
                }
                match cmd.as_str() {
                    "turn" => told.on = data["value"].as_u64().unwrap(),
                    "brightness" => told.brightness = data["value"].as_u64().unwrap(),
                    "colorwc" => {
                        told.color = data["color"].clone();
                        told.kelvin = data["colorTemInKelvin"].as_u64().unwrap();
                    }
                    _ => {}
                }
                (cmd == "devStatus").then(|| {
                    let data = json!({ "onOff": told.on, "brightness": told.brightness, "color": told.color,
                                       "colorTemInKelvin": told.kelvin });
                    json!({ "msg": { "cmd": "devStatus", "data": data } }).to_string()
                })
            };
            if let Some(answer) = answer {
                self.socket.send_to(answer.as_bytes(), from).await.unwrap();
            }
        }
    }

    async fn answer_search(&self, to: SocketAddr) {
        let answer = {
            let told = self.told.lock().unwrap();
            if told.silent {
                return;
            }
            let ip = self.socket.local_addr().unwrap().ip().to_string();
            json!({ "msg": { "cmd": "scan", "data": { "ip": ip, "device": told.id, "sku": told.model } } })
        };
        self.socket.send_to(answer.to_string().as_bytes(), to).await.unwrap();
    }

    fn heard(&self, wanted: &str) -> Vec<(Instant, Value)> {
        let told = self.told.lock().unwrap();
        told.heard.iter().filter(|(_, cmd, _)| cmd == wanted).map(|(at, _, data)| (*at, data.clone())).collect()
    }

    fn changes(&self) -> Vec<String> {
        let told = self.told.lock().unwrap();
        told.heard.iter().filter(|(_, cmd, _)| cmd != "devStatus").map(|(_, cmd, _)| cmd.clone()).collect()
    }
}

/// Stands for the multicast group: every light answers what is asked here.
async fn network(net: u8, lights: Vec<PretendLight>) -> SocketAddr {
    let socket = UdpSocket::bind(format!("127.0.{net}.1:0")).await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut packet = [0; 1024];
        loop {
            let Ok((length, from)) = socket.recv_from(&mut packet).await else { continue };
            assert_eq!(&packet[..length], govee::scan().body());
            // Like a real light, on port 4002.
            assert_eq!(from.port(), govee::SCAN_ANSWER_PORT);
            for light in &lights {
                light.answer_search(from).await;
            }
        }
    });
    address
}

struct InMemory {
    search: SocketAddr,
    net: u8,
    tick: Duration,
}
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
        let listen = format!("127.0.{}.1:{}", self.net, govee::SCAN_ANSWER_PORT).parse().unwrap();
        let plugin = Govee::on_this_pc(self.search, listen, self.tick);
        let task = tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() });
        Ok((ours, Task(task)))
    }
}

struct Core {
    orders: mpsc::Sender<Order>,
    reports: mpsc::Receiver<Report>,
}

impl Core {
    async fn start(net: u8, lights: Vec<PretendLight>) -> Self {
        Self::at_pace(net, lights, TICK).await
    }

    async fn at_pace(net: u8, lights: Vec<PretendLight>, tick: Duration) -> Self {
        let search = network(net, lights).await;
        let (orders, for_runner) = mpsc::channel(8);
        let (from_runner, reports) = mpsc::channel(64);
        let allowed = Allowed::from(&manifest());
        let data = std::env::temp_dir().display().to_string();
        let runner = Runner::new(InMemory { search, net, tick }, allowed, data, Map::new(), for_runner, from_runner);
        tokio::spawn(runner.run());
        Self { orders, reports }
    }

    async fn until<T>(&mut self, what: &str, mut wanted: impl FnMut(&Event) -> Option<T>) -> T {
        let mut seen = Vec::new();
        let search = async {
            loop {
                let report = self.reports.recv().await.expect("the runner stopped");
                if let Report::Plugin { event, .. } = &report
                    && let Some(found) = wanted(event)
                {
                    return found;
                }
                seen.push(report);
            }
        };
        let found = timeout(Duration::from_secs(30), search).await;
        found.unwrap_or_else(|_| panic!("never saw {what}, only {seen:?}"))
    }

    /// The reason that came with it.
    async fn health(&mut self, id: &str, wanted: HealthState) -> String {
        let device = format!("com.controlspawn.govee:{id}");
        self.until("health", |event| match event {
            Event::Health { device: of, state, reason } if of.to_string() == device && *state == wanted => {
                Some(reason.clone().unwrap_or_default())
            }
            _ => None,
        })
        .await
    }

    async fn shows(&mut self, what: &str, wanted: impl Fn(&LightState) -> bool) {
        self.until(what, |event| match event {
            Event::Light { state, .. } => wanted(state).then_some(()),
            _ => None,
        })
        .await;
    }

    async fn light(&self, id: &str, set: Value) -> std::result::Result<(), String> {
        let (done, result) = oneshot::channel();
        let device = format!("com.controlspawn.govee:{id}").parse().unwrap();
        let set = serde_json::from_value(set).unwrap();
        self.orders.send(Order::Light { device, set, done }).await.unwrap();
        result.await.unwrap().map_err(|e| e.message)
    }

    async fn discover(&self) {
        let (done, found) = oneshot::channel();
        self.orders.send(Order::Discover { done }).await.unwrap();
        found.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn finds_a_light_changes_it_once_and_reads_it_again() {
    let light = PretendLight::start("127.0.1.2", FIRST, "H6072").await;
    let mut core = Core::start(1, vec![light.clone()]).await;
    core.health(FIRST, HealthState::Online).await;
    core.shows("how it was", |s| s.on == Some(false) && s.kelvin.map(u16::from) == Some(4000)).await;

    core.light(FIRST, json!({ "on": true, "brightness": 30, "color": "#FF4D1A" })).await.unwrap();
    let ember: Rgb = "#FF4D1A".parse().unwrap();
    core.shows("the change", |s| {
        s.on == Some(true) && s.brightness.map(u8::from) == Some(30) && s.color == Some(ember) && s.kelvin.is_none()
    })
    .await;
    // Nothing is sent a second time, and the status was asked for afterwards.
    sleep(TICK * 8).await;
    assert_eq!(light.changes(), ["turn", "colorwc", "brightness"]);
    let last_change = light.heard("brightness")[0].0;
    assert!(light.heard("devStatus").iter().any(|(at, _)| *at > last_change));

    // Warmer or colder than it can: as far as it goes.
    core.light(FIRST, json!({ "kelvin": 12000 })).await.unwrap();
    core.shows("white", |s| s.kelvin.map(u16::from) == Some(9000) && s.color.is_none()).await;
}

#[tokio::test]
async fn a_slider_sends_the_latest_place_a_few_times_a_second() {
    let light = PretendLight::start("127.0.2.2", FIRST, "H6072").await;
    let mut core = Core::start(2, vec![light.clone()]).await;
    core.health(FIRST, HealthState::Online).await;
    for brightness in 1..=40 {
        core.light(FIRST, json!({ "brightness": brightness })).await.unwrap();
        sleep(Duration::from_millis(2)).await;
    }
    core.shows("the last place", |s| s.brightness.map(u8::from) == Some(40)).await;

    let sent = light.heard("brightness");
    let took = sent[sent.len() - 1].0 - sent[0].0;
    // One each quarter tick at most, with room for a late packet.
    let most = took.as_millis() / (TICK / 4).as_millis() + 2;
    assert!((sent.len() as u128) <= most && sent.len() < 40, "{} in {took:?}", sent.len());
    assert_eq!(sent[sent.len() - 1].1["value"], 40);
}

/// A light that was just told "on", so the "off" that follows has to wait its turn.
async fn with_an_off_waiting(net: u8) -> (PretendLight, Core) {
    let light = PretendLight::start(&format!("127.0.{net}.2"), FIRST, "H6072").await;
    let mut core = Core::at_pace(net, vec![light.clone()], SLOW_TICK).await;
    core.health(FIRST, HealthState::Online).await;
    // The first search holds up every order. This one is answered after it.
    core.discover().await;
    core.light(FIRST, json!({ "on": true })).await.unwrap();
    core.light(FIRST, json!({ "on": false })).await.unwrap();
    (light, core)
}

#[tokio::test]
async fn nothing_goes_out_after_an_off_that_is_still_waiting() {
    let (light, core) = with_an_off_waiting(7).await;
    core.light(FIRST, json!({ "brightness": 30 })).await.unwrap();
    core.light(FIRST, json!({ "color": "#FF4D1A" })).await.unwrap();
    core.light(FIRST, json!({ "kelvin": 3000 })).await.unwrap();
    // Time for all of them to go out, one a quarter tick.
    sleep(SLOW_TICK).await;
    assert_eq!(light.changes(), ["turn", "turn"]);
    assert_eq!(light.heard("turn")[1].1["value"], 0);
}

#[tokio::test]
async fn on_with_a_colour_takes_the_place_of_a_waiting_off() {
    let (light, core) = with_an_off_waiting(8).await;
    core.light(FIRST, json!({ "on": true, "color": "#FF4D1A" })).await.unwrap();
    sleep(SLOW_TICK).await;
    assert_eq!(light.changes(), ["turn", "turn", "colorwc"]);
    assert_eq!(light.heard("turn")[1].1["value"], 1);
    assert_eq!(light.heard("colorwc")[0].1["color"], json!({ "r": 255, "g": 77, "b": 26 }));
}

#[tokio::test]
async fn a_change_that_was_waiting_when_the_light_was_lost_is_forgotten() {
    let (light, mut core) = with_an_off_waiting(9).await;
    // Another light answers at its address, so this one is lost while its "off" still waits.
    light.told.lock().unwrap().id = SECOND;
    let (done, _found) = oneshot::channel();
    core.orders.send(Order::Discover { done }).await.unwrap();
    core.health(FIRST, HealthState::Offline).await;

    // The same search asks twice more, and finds it again.
    light.told.lock().unwrap().id = FIRST;
    core.health(FIRST, HealthState::Online).await;
    sleep(SLOW_TICK).await;
    assert_eq!(light.changes(), ["turn"]);
}

#[tokio::test]
async fn a_silent_light_is_offline_asked_more_and_more_rarely_and_found_at_its_new_address() {
    let old = PretendLight::start("127.0.3.2", FIRST, "H6072").await;
    let new = PretendLight::start("127.0.3.3", FIRST, "H6072").await;
    new.told.lock().unwrap().silent = true;
    let mut core = Core::start(3, vec![old.clone(), new.clone()]).await;
    core.health(FIRST, HealthState::Online).await;

    old.told.lock().unwrap().silent = true;
    let why = core.health(FIRST, HealthState::Offline).await;
    assert!(why.contains("Govee Home"), "{why}");
    assert_eq!(core.light(FIRST, json!({ "on": true })).await.unwrap_err(), "The device didn't answer.");
    // With pauses that stayed at five ticks it would be five questions in this time.
    let before = old.heard("devStatus").len();
    sleep(TICK * 40).await;
    let asked = old.heard("devStatus").len() - before;
    assert!((1..=2).contains(&asked), "{asked}");

    new.told.lock().unwrap().silent = false;
    core.discover().await;
    core.health(FIRST, HealthState::Online).await;
    core.shows("said again, though nothing changed", |s| s.on == Some(false) && s.brightness.map(u8::from) == Some(50)).await;
    core.light(FIRST, json!({ "brightness": 70 })).await.unwrap();
    core.shows("the change", |s| s.brightness.map(u8::from) == Some(70)).await;
    assert_eq!(new.changes(), ["brightness"], "nothing from before was kept for later");
    assert!(old.changes().is_empty());
}

#[tokio::test]
async fn a_fan_or_an_unknown_model_is_read_and_never_changed() {
    let fan = PretendLight::start("127.0.4.2", FIRST, "H1310").await;
    let unknown = PretendLight::start("127.0.4.3", SECOND, "").await;
    let mut core = Core::start(4, vec![fan.clone(), unknown.clone()]).await;
    let mut read = Vec::new();
    let mut shown = Vec::new();
    core.until("both, read only", |event| {
        match event {
            Event::Health { device, state: HealthState::Unsupported, .. } => read.push(device.clone()),
            Event::Light { device, .. } => shown.push(device.clone()),
            _ => {}
        }
        (read.len() == 2 && shown.len() == 2).then_some(())
    })
    .await;

    // Later answers that call them lamps change nothing.
    for light in [&fan, &unknown] {
        light.told.lock().unwrap().model = "H6072";
    }
    core.discover().await;
    for id in [FIRST, SECOND] {
        let refused = core.light(id, json!({ "on": false })).await.unwrap_err();
        assert_eq!(refused, "This device can't do that.");
    }
    sleep(TICK * 4).await;
    assert!(fan.changes().is_empty() && unknown.changes().is_empty());
}

#[tokio::test]
async fn a_light_that_turns_out_to_be_a_fan_stays_one_and_so_does_its_address() {
    let light = PretendLight::start("127.0.5.2", FIRST, "H6072").await;
    let mut core = Core::start(5, vec![light.clone()]).await;
    core.health(FIRST, HealthState::Online).await;

    light.told.lock().unwrap().model = "H1310";
    core.discover().await;
    core.health(FIRST, HealthState::Unsupported).await;
    core.shows("said again, though nothing changed", |s| s.on == Some(false)).await;

    // Another id from the fan's address.
    {
        let mut told = light.told.lock().unwrap();
        (told.id, told.model) = (SECOND, "H6072");
    }
    core.discover().await;
    core.health(SECOND, HealthState::Unsupported).await;
    assert!(core.light(SECOND, json!({ "on": true })).await.is_err());
    assert!(light.changes().is_empty());
}

#[tokio::test]
async fn a_taken_port_is_said_and_tried_again() {
    let other = UdpSocket::bind(format!("127.0.6.1:{}", govee::SCAN_ANSWER_PORT)).await.unwrap();
    let light = PretendLight::start("127.0.6.2", FIRST, "H6072").await;
    let mut core = Core::start(6, vec![light]).await;
    core.until("the reason", |event| match event {
        Event::Log { text, .. } => text.contains("4002").then_some(()),
        _ => None,
    })
    .await;
    drop(other);
    core.health(FIRST, HealthState::Online).await;
}

/// Started by hand it says so, and doesn't hang. The real program is not run further than this: it would search the
/// real network.
#[test]
fn started_by_hand_it_explains_itself() {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_govee")).env_remove("CONTROLSPAWN_PIPE").output().unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("started by Control Spawn"));
}
