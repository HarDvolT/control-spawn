//! The whole way: the plugin host, the plugin, and a pretend lamp on this PC's own network. No real lamp.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_device_protocols::yeelight::SEARCH;
use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::unboxed::Unboxed;
use cs_plugin_host::{Allowed, Ending, Event, State};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::*;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use yeelight::Yeelight;

fn manifest() -> Manifest {
    let sdk = semver::Version::new(0, 1, 0);
    Manifest::read(include_str!("../plugin.json"), "com.controlspawn.yeelight", &sdk, Trust::Official).unwrap()
}

/// A lamp that remembers what it was told.
#[derive(Default)]
struct Told {
    on: bool,
    brightness: u64,
    methods: Vec<String>,
    /// How many commands it still refuses.
    refuse: u32,
}

struct PretendLamp {
    told: Arc<Mutex<Told>>,
    task: JoinHandle<()>,
}

impl PretendLamp {
    /// Answers searches on `search`, and commands on a port of its own.
    async fn start(search: Arc<UdpSocket>) -> Self {
        let told = Arc::new(Mutex::new(Told { brightness: 50, ..Told::default() }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let for_task = told.clone();
        let task = tokio::spawn(async move {
            let mut asked = [0; 1024];
            // Dropping the set ends every conversation, as pulling the plug does.
            let mut talks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    got = search.recv_from(&mut asked) => {
                        // Windows reports here that an earlier reply came too late.
                        let Ok((n, from)) = got else { continue };
                        assert_eq!(&asked[..n], SEARCH.as_bytes());
                        let reply = format!("HTTP/1.1 200 OK\r\nLocation: yeelight://127.0.0.1:{port}\r\nid: 0x01\r\nmodel: color5\r\nsupport: set_power\r\n\r\n");
                        search.send_to(reply.as_bytes(), from).await.unwrap();
                    }
                    got = listener.accept() => {
                        let (stream, _) = got.unwrap();
                        talks.spawn(talk(stream, for_task.clone()));
                    }
                }
            }
        });
        Self { told, task }
    }
    fn unplug(self) {
        self.task.abort();
    }
}

async fn talk(stream: tokio::net::TcpStream, told: Arc<Mutex<Told>>) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let ask: Value = serde_json::from_str(&line).unwrap();
        let method = ask["method"].as_str().unwrap().to_owned();
        let answer = {
            let mut told = told.lock().unwrap();
            told.methods.push(method.clone());
            if method != "get_prop" && told.refuse > 0 {
                told.refuse -= 1;
                json!({"id":ask["id"],"error":{"code":-1,"message":"general error"}})
            } else {
                match method.as_str() {
                    "set_power" => told.on = ask["params"][0] == "on",
                    "set_bright" => told.brightness = ask["params"][0].as_u64().unwrap(),
                    _ => {}
                }
                let power = if told.on { "on" } else { "off" };
                let props = json!([power, told.brightness.to_string(), "255", "4000", "2"]);
                json!({"id":ask["id"],"result":if method == "get_prop" { props } else { json!(["ok"]) }})
            }
        };
        writer.write_all(format!("{answer}\r\n").as_bytes()).await.unwrap();
    }
}

struct InMemory(SocketAddr);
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
        let plugin = Yeelight::searching(self.0.to_string());
        let task = tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() });
        Ok((ours, Task(task)))
    }
}

struct Core {
    orders: mpsc::Sender<Order>,
    reports: mpsc::Receiver<Report>,
}

impl Core {
    fn start(launcher: impl Launcher + 'static) -> Self {
        let (orders, for_runner) = mpsc::channel(8);
        let (from_runner, reports) = mpsc::channel(8);
        let allowed = Allowed::from(&manifest());
        let runner =
            Runner::new(launcher, allowed, std::env::temp_dir().display().to_string(), Map::new(), for_runner, from_runner);
        tokio::spawn(runner.run());
        Self { orders, reports }
    }

    async fn until<T>(&mut self, what: &str, mut wanted: impl FnMut(&Report) -> Option<T>) -> T {
        let mut seen = Vec::new();
        let search = async {
            loop {
                let report = self.reports.recv().await.expect("the runner stopped");
                if let Some(found) = wanted(&report) {
                    return found;
                }
                seen.push(report);
            }
        };
        let found = timeout(Duration::from_secs(30), search).await;
        found.unwrap_or_else(|_| panic!("never saw {what}, only {seen:?}"))
    }

    async fn light(&self, set: LightState) -> std::result::Result<(), String> {
        let (done, result) = oneshot::channel();
        let device = "com.controlspawn.yeelight:0x01".parse().unwrap();
        self.orders.send(Order::Light { device, set: LightSet::new(set).unwrap(), done }).await.unwrap();
        result.await.unwrap().map_err(|e| e.message)
    }

    async fn health(&mut self, wanted: HealthState) {
        self.until("health", |r| match r {
            Report::Plugin { event: Event::Health { state, .. }, .. } => (*state == wanted).then_some(()),
            _ => None,
        })
        .await;
    }
}

#[tokio::test]
async fn finds_a_lamp_changes_it_loses_it_and_finds_it_at_its_new_address() {
    let search = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let lamp = PretendLamp::start(search.clone()).await;
    let mut core = Core::start(InMemory(search.local_addr().unwrap()));
    core.health(HealthState::Online).await;

    // It says no to the first command, as real ones do now and then. Nobody may notice.
    lamp.told.lock().unwrap().refuse = 1;
    core.light(LightState { on: Some(true), brightness: Some(30.try_into().unwrap()), ..LightState::default() }).await.unwrap();
    let mut gone = false;
    core.until("on at 30%", |r| match r {
        Report::Plugin { event: Event::Health { state, .. }, .. } => {
            gone |= *state != HealthState::Online;
            None
        }
        Report::Plugin { event: Event::Light { state, .. }, .. } => {
            (state.on == Some(true) && state.brightness.map(u8::from) == Some(30)).then_some(())
        }
        _ => None,
    })
    .await;
    assert!(!gone, "one refusal isn't offline");
    let told = lamp.told.clone();
    assert!(told.lock().unwrap().methods.iter().filter(|m| *m == "set_power").count() == 2);

    lamp.unplug();
    core.health(HealthState::Offline).await;
    let set = LightState { on: Some(false), ..LightState::default() };
    assert_eq!(core.light(set.clone()).await.unwrap_err(), "The device didn't answer.");

    // Back, with another port.
    let lamp = PretendLamp::start(search).await;
    let (done, found) = oneshot::channel();
    core.orders.send(Order::Discover { done }).await.unwrap();
    core.health(HealthState::Online).await;
    found.await.unwrap().unwrap();
    core.light(set).await.unwrap();
    let methods = lamp.told.lock().unwrap().methods.clone();
    assert!(!methods.contains(&"set_power".to_owned()), "nothing from before was kept for later: {methods:?}");
}

#[tokio::test]
async fn the_real_program_starts_answers_and_stops() {
    let program = env!("CARGO_BIN_EXE_yeelight").into();
    let mut core = Core::start(Unboxed { program, id: manifest().id });
    core.until("ready", |r| matches!(r, Report::Plugin { event: Event::Ready { .. }, .. }).then_some(())).await;
    // Unknown lamp: an answer, not a wait.
    assert!(core.light(LightState::default()).await.is_err());
    core.orders.send(Order::TurnOff).await.unwrap();
    let ending = core
        .until("the end", |r| match r {
            Report::Plugin { event: Event::Over(ending), .. } => Some(ending.clone()),
            _ => None,
        })
        .await;
    assert_eq!(ending, Ending::Stopped);
    core.until("off", |r| (*r == Report::State(State::Stopped)).then_some(())).await;
}

/// Started by hand it says so, and doesn't hang.
#[test]
fn started_by_hand_it_explains_itself() {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_yeelight")).env_remove("CONTROLSPAWN_PIPE").output().unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("started by Control Spawn"));
}
