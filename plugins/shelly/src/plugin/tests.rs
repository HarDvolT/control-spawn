//! A pretend Shelly on this PC, asked over real HTTP, with the real core in front. Every value is made up.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{self as wire, Answers, Ask, Health, Plug, Snapshot};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use super::*;

const ID: &str = "shellyplug-000000000000";
const PLUGIN: &str = "com.controlspawn.shelly";

struct Plain;
impl Vault for Plain {
    fn seal(&self, text: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(text.to_vec())
    }
    fn open(&self, sealed: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
}

struct Pretend {
    id: String,
    /// Such as `switch:0`, and whether it is on.
    outputs: BTreeMap<String, bool>,
    password: bool,
    /// Hears every request and hangs up without a word.
    deaf: bool,
    /// Does the same, but only for a change.
    deaf_to_changes: bool,
    /// Says it took a change, and does nothing.
    stuck: bool,
    heard: Vec<Value>,
    asked: Vec<std::time::Instant>,
}

impl Pretend {
    fn answer(&mut self, request: Value) -> Option<Value> {
        self.asked.push(std::time::Instant::now());
        self.heard.push(request.clone());
        let method = request["method"].as_str().unwrap();
        if self.deaf || (self.deaf_to_changes && method.ends_with(".Set")) {
            return None;
        }
        let result = match method {
            "Shelly.GetDeviceInfo" => {
                json!({ "id": self.id, "gen": 2, "model": "MADE-UP", "auth_en": self.password })
            }
            "Shelly.GetStatus" => self
                .outputs
                .iter()
                .map(|(key, on)| {
                    let part = json!({ "output": on, "apower": 12.4, "temperature": { "tC": 30.6 } });
                    (key.clone(), part)
                })
                .collect::<serde_json::Map<_, _>>()
                .into(),
            "Switch.Set" | "Light.Set" => {
                let kind = method.strip_suffix(".Set").unwrap().to_lowercase();
                let on = self.outputs.get_mut(&format!("{kind}:{}", request["params"]["id"])).unwrap();
                let was_on = *on;
                if !self.stuck {
                    *on = request["params"]["on"].as_bool().unwrap();
                }
                if kind == "switch" { json!({ "was_on": was_on }) } else { Value::Null }
            }
            other => panic!("nobody may ask for {other}"),
        };
        Some(json!({ "id": 1, "src": self.id, "result": result }))
    }

    /// Everything that wasn't a question.
    fn changes(&self) -> Vec<Value> {
        let asks = ["Shelly.GetDeviceInfo", "Shelly.GetStatus"];
        let changes = self.heard.iter().filter(|r| !asks.contains(&r["method"].as_str().unwrap()));
        changes.map(|r| json!([r["method"], r["params"]])).collect()
    }
}

fn hear(stream: TcpStream, shelly: &Mutex<Pretend>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let (mut request, mut length) = (String::new(), 0);
    reader.read_line(&mut request)?;
    assert!(request.starts_with("POST /rpc "), "{request}");
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        if header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let answer = shelly.lock().unwrap().answer(serde_json::from_slice(&body).unwrap());
    if let Some(reply) = answer {
        let reply = reply.to_string();
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close", reply.len());
        reader.get_mut().write_all(format!("{head}\r\n\r\n{reply}").as_bytes())?;
    }
    Ok(())
}

#[derive(Clone)]
struct House {
    address: String,
    shelly: Arc<Mutex<Pretend>>,
}

impl House {
    fn new(outputs: &[&str]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let shelly = Arc::new(Mutex::new(Pretend {
            id: ID.into(),
            outputs: outputs.iter().map(|key| (key.to_string(), true)).collect(),
            password: false,
            deaf: false,
            deaf_to_changes: false,
            stuck: false,
            heard: vec![],
            asked: vec![],
        }));
        let heard = shelly.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // A connection that breaks is the plugin's business, and the tests see what it does.
                let _ = hear(stream, &heard);
            }
        });
        Self { address, shelly }
    }

    fn shelly(&self) -> MutexGuard<'_, Pretend> {
        self.shelly.lock().unwrap()
    }
}

struct InMemory(Config);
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
        let plugin = Shelly { config: self.0, ..Shelly::default() };
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

const QUICK: Config = Config {
    read_every: Duration::from_millis(200),
    first_pause: Duration::from_millis(100),
    longest_pause: Duration::from_millis(400),
    loopback: true,
};
/// No reading comes on its own, so what is heard after the first one is an "off" and nothing else.
const ONE_READING: Config = Config { read_every: Duration::from_secs(60), ..QUICK };

struct App {
    door: Door,
    stop: oneshot::Sender<()>,
    core: JoinHandle<()>,
    folder: PathBuf,
}

impl App {
    async fn start(name: &str, config: Config) -> Self {
        let folder = std::env::temp_dir().join(format!("controlspawn-shelly-{name}-{}", std::process::id()));
        let manifest = include_str!("../../plugin.json");
        let manifest = Manifest::read(manifest, PLUGIN, &SDK, Trust::Official).unwrap();
        let (mut core, door) = Core::new();
        core.use_store(Store::new(folder.clone(), Plain));
        core.add_plugin(&manifest, InMemory(config), String::new());
        let (stop, stopped) = oneshot::channel::<()>();
        let app = Self { door, stop, core: tokio::spawn(core.run(async { drop(stopped.await) })), folder };
        app.until(|s| s.plugins.iter().any(|p| p.state == wire::PluginState::Running)).await;
        app
    }

    async fn until(&self, wanted: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut snapshots = self.door.snapshots();
        let found = timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await;
        found.expect("it never came").unwrap().as_ref().clone()
    }

    async fn plug(&self, output: &str, wanted: impl Fn(&wire::Device) -> bool) -> wire::Device {
        let id = format!("{PLUGIN}:{ID}:{output}");
        let fits = |d: &wire::Device| d.id.to_string() == id && wanted(d);
        let found = self.until(|s| s.devices.iter().any(fits)).await;
        found.devices.into_iter().find(|d| fits(d)).unwrap()
    }

    async fn shows(&self, output: &str, on: bool) -> wire::Device {
        self.plug(output, |d| d.health == Health::Online && d.switch.is_some_and(|s| s.on == Some(on))).await
    }

    async fn why(&self, health: Health, words: &str) -> Snapshot {
        let fits = |d: &wire::Device| d.health == health && d.reason.as_deref().is_some_and(|why| why.contains(words));
        self.until(|s| s.devices.iter().any(fits)).await
    }

    async fn save(&self, address: &str) {
        let answers = Answers([("address".to_owned(), address.to_owned())].into());
        let plugin = PLUGIN.parse().unwrap();
        self.door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
    }

    /// The words the user would see, if it goes wrong.
    async fn off(&self, output: &str) -> std::result::Result<(), String> {
        let device = format!("{PLUGIN}:{ID}:{output}").parse().unwrap();
        self.door.ask(Ask::SwitchOff(Plug { device })).await.map_err(|error| error.message)
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(5), self.core).await.unwrap().unwrap();
        std::fs::remove_dir_all(self.folder).unwrap();
    }
}

#[tokio::test]
async fn each_output_is_a_plug_and_goes_off_on_its_own() {
    let house = House::new(&["switch:0", "light:0"]);
    let app = App::start("whole", ONE_READING).await;
    assert!(app.until(|_| true).await.devices.is_empty(), "nothing shows before an address is typed in");

    app.save(&format!(" http://{}/ ", house.address)).await;
    let plug = app.shows("switch:0", true).await;
    let light = app.shows("light:0", true).await;
    assert_eq!((plug.name.as_str(), light.name.as_str()), ("Shelly switch 1", "Shelly light 1"));
    assert_eq!(light.capabilities, [CapabilityKind::Switch], "never a lamp");
    let state = plug.switch.unwrap();
    assert_eq!((state.watts(), state.celsius()), (Some(12), Some(31)));
    assert_eq!(app.until(|_| true).await.devices.len(), 2);

    let before = house.shelly().heard.len();
    app.off("switch:0").await.unwrap();
    app.shows("switch:0", false).await;
    let heard = house.shelly().heard.clone();
    let methods: Vec<_> = heard[before..].iter().map(|r| r["method"].as_str().unwrap()).collect();
    assert_eq!(methods, ["Shelly.GetDeviceInfo", "Switch.Set", "Shelly.GetStatus"]);
    app.shows("light:0", true).await;

    app.off("light:0").await.unwrap();
    app.shows("light:0", false).await;
    assert_eq!(
        house.shelly().changes(),
        [json!(["Switch.Set", { "id": 0, "on": false }]), json!(["Light.Set", { "id": 0, "on": false }])]
    );
    app.close().await;
}

#[tokio::test]
async fn nothing_turns_it_on_not_even_after_a_restart() {
    let house = House::new(&["switch:0"]);
    let app = App::start("on", QUICK).await;
    app.save(&house.address).await;
    assert_eq!(app.shows("switch:0", true).await.name, "Shelly");
    app.off("switch:0").await.unwrap();
    app.shows("switch:0", false).await;

    let device = format!("{PLUGIN}:{ID}:switch:0");
    for set in [json!({ "on": true }), json!({ "brightness": 40 })] {
        let ask = Ask::SetLight { device: device.parse().unwrap(), set: serde_json::from_value(set).unwrap() };
        assert_eq!(app.door.ask(ask).await.unwrap_err().message, "This device has no light.");
    }
    assert_eq!(house.shelly().changes().len(), 1);

    // Somebody presses the button on the plug, and the plugin starts anew.
    house.shelly().outputs.insert("switch:0".into(), true);
    app.shows("switch:0", true).await;
    let plugin: cs_model::PluginId = PLUGIN.parse().unwrap();
    app.door.ask(Ask::TurnPlugin { plugin: plugin.clone(), on: false }).await.unwrap();
    app.until(|s| s.plugins[0].state == wire::PluginState::Off).await;
    app.door.ask(Ask::TurnPlugin { plugin, on: true }).await.unwrap();
    app.shows("switch:0", true).await;
    sleep(Duration::from_millis(500)).await;
    assert_eq!(house.shelly().changes().len(), 1, "no change of anyone's own");
    app.close().await;
}

#[tokio::test]
async fn another_device_at_the_address_is_not_told_anything() {
    let house = House::new(&["switch:0"]);
    let app = App::start("moved", ONE_READING).await;
    app.save(&house.address).await;
    app.shows("switch:0", true).await;
    house.shelly().id = "shellyplug-111111111111".into();
    let why = app.off("switch:0").await.unwrap_err();
    assert!(why.contains("may still be on") && why.contains("Another device"), "{why}");
    assert!(house.shelly().changes().is_empty());
    app.close().await;
}

#[tokio::test]
async fn another_device_at_the_address_waits_for_save() {
    let house = House::new(&["switch:0"]);
    let app = App::start("swapped", QUICK).await;
    app.save(&house.address).await;
    app.shows("switch:0", true).await;
    house.shelly().id = "shellyplug-111111111111".into();
    app.why(Health::Offline, "Another device").await;
    app.save(&house.address).await;
    let new = |d: &wire::Device| d.id.local().starts_with("shellyplug-111111111111") && d.health == Health::Online;
    app.until(|s| s.devices.len() == 1 && s.devices.iter().any(new)).await;
    app.close().await;
}

#[tokio::test]
async fn an_off_that_goes_wrong_is_an_error_and_is_not_repeated() {
    let house = House::new(&["switch:0"]);
    let app = App::start("wrong", QUICK).await;
    app.save(&house.address).await;
    app.shows("switch:0", true).await;

    house.shelly().deaf_to_changes = true;
    let why = app.off("switch:0").await.unwrap_err();
    assert!(why.contains("may still be on") && why.contains("didn't answer"), "{why}");

    (house.shelly().deaf_to_changes, house.shelly().stuck) = (false, true);
    let why = app.off("switch:0").await.unwrap_err();
    assert!(why.contains("still on"), "{why}");

    sleep(Duration::from_millis(700)).await;
    assert_eq!(house.shelly().changes().len(), 2, "one for each press");
    app.close().await;
}

#[tokio::test]
async fn a_silent_shelly_is_offline_and_asked_less_and_less_often() {
    let house = House::new(&["switch:0"]);
    house.shelly().deaf = true;
    let app = App::start("silent", QUICK).await;
    app.save(&house.address).await;
    let shown = app.why(Health::Offline, "No answer").await;
    assert_eq!(shown.devices[0].name, "Shelly");
    timeout(Duration::from_secs(20), async {
        while house.shelly().asked.len() < 4 {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let asked = house.shelly().asked.clone();
    for (pair, least) in asked.windows(2).zip([100, 200, 400]) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(least), "{:?}", pair[1] - pair[0]);
    }
    // When it is back, the entry for the reason makes way for the real one.
    house.shelly().deaf = false;
    app.shows("switch:0", true).await;
    app.until(|s| s.devices.len() == 1).await;
    app.close().await;
}

#[tokio::test]
async fn a_password_is_said_and_nothing_more_is_asked() {
    let house = House::new(&["switch:0"]);
    house.shelly().password = true;
    let app = App::start("password", QUICK).await;
    app.save(&house.address).await;
    app.why(Health::NeedsSetup, "password").await;
    assert!(house.shelly().heard.iter().all(|r| r["method"] == "Shelly.GetDeviceInfo"));
    app.close().await;
}

#[tokio::test]
async fn only_an_address_at_home_is_used() {
    let app = App::start("away", QUICK).await;
    app.save("192.0.2.1").await;
    app.why(Health::NeedsSetup, "home network").await;
    app.save("").await;
    app.until(|s| s.devices.is_empty()).await;
    app.close().await;
}

#[test]
fn what_counts_as_an_address_at_home() {
    for good in ["192.168.0.30", "10.0.0.7:8080", "172.16.5.5", "172.31.255.1", "169.254.3.4"] {
        assert!(home(good, false).is_some(), "{good}");
    }
    for bad in [
        "",
        "8.8.8.8",
        "192.0.2.1",
        "172.32.0.1",
        "127.0.0.1",
        "0.0.0.0",
        "255.255.255.255",
        "192.168.0.30:0",
        "192.168.0.30:70000",
        "me@192.168.0.30",
        "192.168.0.30?x",
        "shelly.local",
        "[fd00::1]:80",
    ] {
        assert_eq!(home(bad, false), None, "{bad}");
    }
    assert_eq!(home("192.168.0.30", false).map(|at| at.port()), Some(80));
    let typed = json!({ "address": " http://192.168.0.30/#/home " });
    assert_eq!(address(typed.as_object().unwrap()), "192.168.0.30");
    assert_eq!(address(&Settings::default()), "");
}

#[test]
fn a_number_the_app_cannot_carry_is_unknown() {
    let read = |part: Value| {
        let frame = |result: Value| json!({ "id": 1, "src": ID, "result": result }).to_string().into_bytes();
        let device = read_device_info().read(200, &frame(json!({ "id": ID, "gen": 2 }))).unwrap();
        let status = device.read_status().read(200, &frame(json!({ "switch:0": part }))).unwrap();
        state(status.switches()[0].reading())
    };
    let back = read(json!({ "apower": -5, "temperature": { "tC": 220 } }));
    assert_eq!((back.on, back.watts(), back.celsius()), (None, None, None));
    assert_eq!(read(json!({ "apower": -0.2 })).watts(), Some(0));
}
