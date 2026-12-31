//! A pretend strip on this PC, asked over real HTTP, with the real core in front. Every value is made up.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{self as wire, Answers, Ask, Health, Snapshot};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::*;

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
    on: bool,
    bri: u64,
    effect: u64,
    colour: Value,
    /// Hears the request and hangs up without a word.
    deaf: bool,
    /// How many changes it still answers with "busy".
    busy: u32,
    changes: Vec<Value>,
    asked: Vec<std::time::Instant>,
}

impl Pretend {
    fn answer(&mut self, request: &str, body: &[u8]) -> Option<(&'static str, Value)> {
        self.asked.push(std::time::Instant::now());
        let change: Option<Value> = request.starts_with("POST /json/state ").then(|| serde_json::from_slice(body).unwrap());
        self.changes.extend(change.clone());
        if self.deaf {
            return None;
        }
        if let Some(change) = change {
            if self.busy > 0 {
                self.busy -= 1;
                return Some(("503 Service Unavailable", json!({ "error": 3 })));
            }
            self.on = change["on"].as_bool().unwrap_or(self.on);
            self.bri = change["bri"].as_u64().unwrap_or(self.bri);
            self.effect = change["seg"][0]["fx"].as_u64().unwrap_or(self.effect);
            if let Some(colour) = change["seg"][0]["col"].get(0) {
                self.colour = colour.clone();
            }
            return Some(("200 OK", json!({ "success": true })));
        }
        if request.starts_with("GET /json/eff ") {
            return Some(("200 OK", json!(["Solid", "Blink", "Wipe"])));
        }
        let segment = json!({ "id": 0, "start": 0, "stop": 30, "sel": true, "fx": self.effect, "col": [self.colour] });
        let light = json!({
            "state": { "on": self.on, "bri": self.bri, "seg": [segment] },
            "info": { "ver": "0.0.0-test", "name": "Made-up shelf", "fxcount": 3, "leds": { "count": 30, "seglc": [1] } }
        });
        Some(("200 OK", light))
    }
}

fn hear(stream: TcpStream, strip: &Mutex<Pretend>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let (mut request, mut length) = (String::new(), 0);
    reader.read_line(&mut request)?;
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
    let answer = strip.lock().unwrap().answer(&request, &body);
    if let Some((status, reply)) = answer {
        let reply = reply.to_string();
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close", reply.len());
        reader.get_mut().write_all(format!("{head}\r\n\r\n{reply}").as_bytes())?;
    }
    Ok(())
}

#[derive(Clone)]
struct House {
    address: String,
    strip: Arc<Mutex<Pretend>>,
}

impl House {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let strip = Arc::new(Mutex::new(Pretend {
            on: true,
            bri: 128,
            effect: 0,
            colour: json!([255, 160, 0]),
            deaf: false,
            busy: 0,
            changes: vec![],
            asked: vec![],
        }));
        let heard = strip.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // A connection that breaks is the plugin's business, and the tests see what it does.
                let _ = hear(stream, &heard);
            }
        });
        Self { address, strip }
    }

    fn strip(&self) -> MutexGuard<'_, Pretend> {
        self.strip.lock().unwrap()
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
        let plugin = Wled { config: self.0, ..Wled::default() };
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

const QUICK: Config = Config {
    read_every: Duration::from_millis(200),
    first_pause: Duration::from_millis(100),
    longest_pause: Duration::from_millis(400),
    loopback: true,
};

struct App {
    door: Door,
    stop: oneshot::Sender<()>,
    core: JoinHandle<()>,
    folder: PathBuf,
}

impl App {
    async fn start(name: &str, config: Config) -> Self {
        let folder = std::env::temp_dir().join(format!("controlspawn-wled-{name}-{}", std::process::id()));
        let manifest = include_str!("../../plugin.json");
        let manifest = Manifest::read(manifest, "com.controlspawn.wled", &SDK, Trust::Official).unwrap();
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

    async fn strip(&self, wanted: impl Fn(&wire::Device) -> bool) -> wire::Device {
        let found = self.until(|s| s.devices.iter().any(&wanted)).await;
        found.devices.into_iter().find(|d| wanted(d)).unwrap()
    }

    async fn why(&self, health: Health, words: &str) {
        self.strip(|d| d.health == health && d.reason.as_deref().is_some_and(|why| why.contains(words))).await;
    }

    async fn save(&self, address: &str) {
        let answers = Answers([("address".to_owned(), address.to_owned())].into());
        let plugin = "com.controlspawn.wled".parse().unwrap();
        self.door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
    }

    async fn set(&self, set: Value) {
        let device = "com.controlspawn.wled:strip".parse().unwrap();
        self.door.ask(Ask::SetLight { device, set: serde_json::from_value(set).unwrap() }).await.unwrap();
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(5), self.core).await.unwrap().unwrap();
        std::fs::remove_dir_all(self.folder).unwrap();
    }
}

fn brightness(device: &wire::Device) -> Option<u8> {
    device.light.brightness.map(|b| b.get())
}

#[tokio::test]
async fn typed_in_once_then_read_and_changed() {
    let house = House::new();
    let app = App::start("whole", QUICK).await;
    assert!(app.until(|_| true).await.devices.is_empty(), "nothing shows before an address is typed in");

    app.save(&format!(" http://{}/ ", house.address)).await;
    let shown = app.strip(|d| d.health == Health::Online && d.light.color.is_some()).await;
    assert_eq!((shown.name.as_str(), shown.capabilities.as_slice()), ("Made-up shelf", &[CapabilityKind::Light][..]));
    assert_eq!(serde_json::to_value(&shown.light).unwrap(), json!({ "on": true, "brightness": 50, "color": "#FFA000" }));

    app.set(json!({ "brightness": 40 })).await;
    app.strip(|d| brightness(d) == Some(40)).await;
    assert_eq!(house.strip().changes, [json!({ "bri": 102 })]);

    // Somebody else starts an effect. The brightness changes with it, so we can see when the app has heard.
    {
        let mut strip = house.strip();
        (strip.effect, strip.bri) = (2, 200);
    }
    let shown = app.strip(|d| brightness(d) == Some(78)).await;
    // We name no colour now, and `light@1` can't take one back: the app keeps the last plain one.
    assert_eq!(shown.light.color.map(|c| c.to_string()).as_deref(), Some("#FFA000"));
    app.set(json!({ "color": "#0000FF" })).await;
    app.strip(|d| d.light.color.is_some_and(|c| c.to_string() == "#0000FF")).await;
    assert_eq!(house.strip().changes.last(), Some(&json!({ "seg": [{ "id": 0, "fx": 0, "col": [[0, 0, 255]] }] })));

    // Somebody else switches it off.
    house.strip().on = false;
    app.strip(|d| d.light.on == Some(false)).await;
    app.close().await;
}

#[tokio::test]
async fn a_strip_found_running_an_effect_has_no_colour() {
    let house = House::new();
    house.strip().effect = 2;
    let app = App::start("effect", QUICK).await;
    app.save(&house.address).await;
    let shown = app.strip(|d| d.health == Health::Online && d.light.on.is_some()).await;
    assert_eq!(serde_json::to_value(&shown.light).unwrap(), json!({ "on": true, "brightness": 50 }));
    app.close().await;
}

#[tokio::test]
async fn a_busy_strip_is_asked_again() {
    let house = House::new();
    let app = App::start("busy", QUICK).await;
    app.save(&house.address).await;
    app.strip(|d| d.health == Health::Online && d.light.on.is_some()).await;
    house.strip().busy = 1;
    app.set(json!({ "brightness": 40 })).await;
    app.strip(|d| brightness(d) == Some(40)).await;
    assert_eq!(house.strip().changes, [json!({ "bri": 102 }), json!({ "bri": 102 })]);
    app.close().await;
}

#[tokio::test]
async fn a_change_that_got_no_answer_is_not_sent_again() {
    let house = House::new();
    // No reading on the way, so the change is the first to find the strip gone.
    let app = App::start("lost", Config { read_every: Duration::from_secs(60), ..QUICK }).await;
    app.save(&house.address).await;
    app.strip(|d| d.health == Health::Online && d.light.on.is_some()).await;
    house.strip().deaf = true;
    app.set(json!({ "brightness": 40 })).await;
    // It waits behind the first one, or goes in the same message.
    app.set(json!({ "on": false })).await;
    app.why(Health::Offline, "No answer").await;
    // The app itself would tell a lamp its wish again when it is back. Without the wish, only the plugin could.
    let device = "com.controlspawn.wled:strip".parse().unwrap();
    app.door.ask(Ask::GiveBack { device }).await.unwrap();
    house.strip().deaf = false;
    app.strip(|d| d.health == Health::Online).await;
    sleep(Duration::from_millis(700)).await;
    assert_eq!(house.strip().changes.len(), 1);
    app.close().await;
}

/// The core sends it only once the strip has said what it shows, though that is the same as before.
#[tokio::test]
async fn a_wish_made_while_the_strip_was_away_gets_there() {
    let house = House::new();
    let app = App::start("back", QUICK).await;
    app.save(&house.address).await;
    app.strip(|d| d.health == Health::Online && d.light.on.is_some()).await;
    house.strip().deaf = true;
    app.why(Health::Offline, "No answer").await;
    app.set(json!({ "brightness": 40 })).await;
    house.strip().deaf = false;
    app.strip(|d| d.health == Health::Online && brightness(d) == Some(40)).await;
    assert_eq!(house.strip().changes.first(), Some(&json!({ "bri": 102 })));
    app.close().await;
}

#[tokio::test]
async fn a_silent_strip_is_offline_and_asked_less_and_less_often() {
    let house = House::new();
    house.strip().deaf = true;
    let app = App::start("silent", QUICK).await;
    app.save(&house.address).await;
    app.why(Health::Offline, "No answer").await;
    timeout(Duration::from_secs(20), async {
        while house.strip().asked.len() < 4 {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let asked = house.strip().asked.clone();
    for (pair, least) in asked.windows(2).zip([100, 200, 400]) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(least), "{:?}", pair[1] - pair[0]);
    }
    app.close().await;
}

#[tokio::test]
async fn only_an_address_at_home_is_used() {
    let app = App::start("away", QUICK).await;
    app.save("192.0.2.1").await;
    app.why(Health::NeedsSetup, "home network").await;
    app.save("").await;
    app.why(Health::NeedsSetup, "Type in its address.").await;
    app.close().await;
}

#[test]
fn what_counts_as_an_address_at_home() {
    for good in ["192.168.0.20", "10.0.0.7:8080", "172.16.5.5", "172.31.255.1", "169.254.3.4"] {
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
        "192.168.0.20:0",
        "192.168.0.20:70000",
        "me@192.168.0.20",
        "192.168.0.20?x",
        "wled.local",
        "[fd00::1]:80",
    ] {
        assert_eq!(home(bad, false), None, "{bad}");
    }
    assert_eq!(home("192.168.0.20", false).map(|at| at.port()), Some(80));
    let typed = json!({ "address": " http://192.168.0.20/settings " });
    assert_eq!(address(typed.as_object().unwrap()), "192.168.0.20");
    assert_eq!(address(&Settings::default()), "");
}

#[test]
fn only_what_the_strip_can_do_and_plainly_shows_is_named() {
    let light = |abilities: u8, effect: u8, colour: Value| {
        let reply = json!({
            "state": { "on": true, "bri": 255, "seg": [{ "id": 0, "sel": true, "fx": effect, "col": [colour] }] },
            "info": { "ver": "0.0.0-test", "leds": { "seglc": [abilities] } }
        });
        let effects = read_effects().read(br#"["Solid","Blink"]"#).unwrap();
        read_light().read(reply.to_string().as_bytes()).unwrap().with_effects(effects)
    };
    let set = |set: Value| serde_json::from_value::<LightState>(set).unwrap();
    let coloured = light(1, 0, json!([1, 2, 3]));
    let white_only = light(2, 0, json!([0, 0, 0, 9]));

    // There is no white tone: the rest of the wish still goes.
    assert_eq!(change(&set(json!({ "kelvin": 3000 })), &coloured), None);
    assert_eq!(change(&set(json!({ "on": true, "kelvin": 3000 })), &coloured), Some(Change::new().on(true)));
    assert_eq!(change(&set(json!({ "color": "#FF0000" })), &white_only), None);
    assert_eq!(change(&set(json!({ "on": false, "color": "#FF0000" })), &white_only), Some(Change::new().on(false)));

    assert_eq!(shows(&coloured), set(json!({ "on": true, "brightness": 100, "color": "#010203" })));
    for unclear in [light(1, 1, json!([1, 2, 3])), light(3, 0, json!([1, 2, 3, 4])), white_only] {
        assert_eq!(shows(&unclear), set(json!({ "on": true, "brightness": 100 })));
    }
}
