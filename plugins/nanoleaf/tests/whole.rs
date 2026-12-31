//! The whole way: typed into the window, kept by the real core, and sent by the plugin to pretend panels on this PC's
//! own network. No real panels. All data is made up.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{Answers, Ask, Device, Health, PluginState, Snapshot};
use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::unboxed::Unboxed;
use cs_plugin_host::{Allowed, Ending, Event, State};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::{LightSet, LightState};
use nanoleaf::plugin::{Nanoleaf, Timing};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const TOKEN: &str = "MadeUpToken123";

fn manifest() -> Manifest {
    Manifest::read(include_str!("../plugin.json"), "com.controlspawn.nanoleaf", &SDK, Trust::Official).unwrap()
}

/// What the pretend panels show, and what they were asked.
struct Told {
    on: bool,
    brightness: u64,
    hue: u64,
    sat: u64,
    ct: u64,
    mode: &'static str,
    token: &'static str,
    /// As if the button was just held.
    pairing: bool,
    /// Takes the call and hangs up.
    silent: bool,
    refuse_saturation: bool,
    /// "METHOD path body".
    asked: Vec<String>,
}

impl Told {
    fn answer(&mut self, method: &str, path: &str, body: &[u8]) -> (&'static str, String) {
        self.asked.push(format!("{method} {path} {}", String::from_utf8_lossy(body)));
        if method == "POST" && path == "/api/v1/new" {
            return if std::mem::take(&mut self.pairing) {
                ("200 OK", json!({ "auth_token": self.token }).to_string())
            } else {
                ("403 Forbidden", String::new())
            };
        }
        let Some(what) = path.strip_prefix(&format!("/api/v1/{}/", self.token)) else {
            return ("401 Unauthorized", String::new());
        };
        if method == "PUT" {
            let body: Value = serde_json::from_slice(body).unwrap();
            if self.refuse_saturation && !body["sat"].is_null() {
                return ("500 Internal Server Error", String::new());
            }
            if let Some(on) = body["on"]["value"].as_bool() {
                self.on = on;
            }
            if let Some(brightness) = body["brightness"]["value"].as_u64() {
                self.brightness = brightness;
            }
            if let Some(hue) = body["hue"]["value"].as_u64() {
                (self.hue, self.mode) = (hue, "hs");
            }
            if let Some(sat) = body["sat"]["value"].as_u64() {
                (self.sat, self.mode) = (sat, "hs");
            }
            if let Some(ct) = body["ct"]["value"].as_u64() {
                (self.ct, self.mode) = (ct, "ct");
            }
            return ("204 No Content", String::new());
        }
        let reply = match what {
            "state/on" => json!({ "value": self.on }),
            "state/brightness" => json!({ "value": self.brightness, "max": 100, "min": 0 }),
            "state/colorMode" => json!(self.mode),
            "state/hue" => json!({ "value": self.hue }),
            "state/sat" => json!({ "value": self.sat }),
            "state/ct" => json!({ "value": self.ct, "max": 6500, "min": 1200 }),
            _ => return ("404 Not Found", String::new()),
        };
        ("200 OK", reply.to_string())
    }
}

struct Pretend {
    told: Arc<Mutex<Told>>,
    address: String,
    task: JoinHandle<()>,
}

impl Drop for Pretend {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Pretend {
    async fn start() -> Self {
        let told = Arc::new(Mutex::new(Told {
            on: false,
            brightness: 50,
            hue: 0,
            sat: 100,
            ct: 4000,
            mode: "hs",
            token: TOKEN,
            pairing: false,
            silent: false,
            refuse_saturation: false,
            asked: Vec::new(),
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let for_task = told.clone();
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                talk(stream, &for_task).await;
            }
        });
        Self { told, address, task }
    }

    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap()
    }

    /// How many messages began like this.
    fn count(&self, start: &str) -> usize {
        self.told().asked.iter().filter(|line| line.starts_with(start)).count()
    }

    fn changes(&self) -> Vec<String> {
        let start = format!("PUT /api/v1/{TOKEN}/state ");
        self.told().asked.iter().filter_map(|line| line.strip_prefix(&start).map(str::to_owned)).collect()
    }
}

/// One message and its answer.
async fn talk(stream: TcpStream, told: &Mutex<Told>) {
    let mut stream = BufReader::new(stream);
    if told.lock().unwrap().silent {
        return;
    }
    let (mut first, mut length) = (String::new(), 0);
    if stream.read_line(&mut first).await.unwrap_or(0) == 0 {
        return;
    }
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    if stream.read_exact(&mut body).await.is_err() {
        return;
    }
    let mut words = first.split(' ');
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let (status, reply) = told.lock().unwrap().answer(method, path, &body);
    let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
    // It may have given up waiting.
    let _ = stream.write_all(reply.as_bytes()).await;
}

/// Turns it around. Enough to see that nothing lies about as it is.
struct Backwards;
impl Vault for Backwards {
    fn seal(&self, text: &[u8], _purpose: &[u8]) -> io::Result<Vec<u8>> {
        Ok(text.iter().rev().copied().collect())
    }
    fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
        self.seal(sealed, purpose)
    }
}

struct InMemory;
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
        let plugin = Nanoleaf::on_this_pc(Timing {
            reads_every: Duration::from_millis(100),
            first_retry: Duration::from_millis(100),
            longest_retry: Duration::from_millis(400),
            between_changes: Duration::from_millis(10),
        });
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

struct App {
    door: Door,
    folder: PathBuf,
    stop: oneshot::Sender<()>,
    core: JoinHandle<()>,
}

fn folder(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("controlspawn-nanoleaf-{name}-{}", std::process::id()))
}

impl App {
    fn start(folder: &Path) -> Self {
        let (mut core, door) = Core::new();
        core.use_store(Store::new(folder.to_owned(), Backwards));
        core.add_plugin(&manifest(), InMemory, String::new());
        let (stop, stopped) = oneshot::channel::<()>();
        Self { door, folder: folder.to_owned(), stop, core: tokio::spawn(core.run(async { drop(stopped.await) })) }
    }

    async fn until(&self, what: &str, wanted: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut snapshots = self.door.snapshots();
        let found = timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await;
        match found {
            Ok(snapshot) => snapshot.unwrap().as_ref().clone(),
            Err(_) => panic!("never saw {what}, only {:?}", self.door.snapshots().borrow()),
        }
    }

    async fn until_panels(&self, what: &str, wanted: impl Fn(&Device) -> bool) -> Snapshot {
        self.until(what, |s| s.devices.first().is_some_and(&wanted)).await
    }

    async fn until_health(&self, health: Health, reason: &str) -> Snapshot {
        self.until_panels(reason, |d| d.health == health && d.reason.as_deref().unwrap_or_default().contains(reason)).await
    }

    /// What pressing Save in the window does.
    async fn save(&self, answers: &[(&str, &str)]) {
        self.until("the plugin running", |s| s.plugins.first().is_some_and(|p| p.state == PluginState::Running)).await;
        let answers = Answers(answers.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect());
        let plugin = "com.controlspawn.nanoleaf".parse().unwrap();
        self.door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
    }

    async fn pair(&self, panels: &Pretend) {
        panels.told().pairing = true;
        self.save(&[("address", &panels.address)]).await;
        self.until_health(Health::Online, "").await;
    }

    async fn light(&self, state: LightState) {
        let device = "com.controlspawn.nanoleaf:panels".parse().unwrap();
        self.door.ask(Ask::SetLight { device, set: LightSet::new(state).unwrap() }).await.unwrap();
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(5), self.core).await.unwrap().unwrap();
    }

    /// Nothing that was kept or shown may hold the token as it is.
    fn keeps_the_token_to_itself(&self) {
        let shown = serde_json::to_string(self.door.snapshots().borrow().as_ref()).unwrap();
        assert!(!shown.contains(TOKEN), "{shown}");
        let mut folders = vec![self.folder.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                    assert!(!text.contains(TOKEN), "{}", path.display());
                }
            }
        }
    }
}

fn color(device: &Device) -> Option<String> {
    device.light.color.map(|color| color.to_string())
}

fn asks_for(text: &str) -> LightState {
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn paired_by_holding_the_button_then_read_and_changed() {
    let panels = Pretend::start().await;
    let folder = folder("whole");
    let app = App::start(&folder);

    // Save before the button was held: one try, and then it waits for the user.
    app.save(&[("address", &panels.address)]).await;
    app.until_health(Health::NeedsSetup, "weren't ready").await;
    sleep(Duration::from_millis(500)).await;
    assert_eq!(panels.count(""), 1);

    panels.told().pairing = true;
    app.save(&[]).await;
    app.until_panels("what they show", |d| {
        d.health == Health::Online && d.light.on == Some(false) && color(d).as_deref() == Some("#FF0000")
    })
    .await;
    assert_eq!(panels.count("POST"), 2);
    assert!(panels.changes().is_empty(), "reading changes nothing");

    app.light(asks_for(r##"{"on":true,"color":"#00FF00"}"##)).await;
    app.until_panels("green", |d| d.light.on == Some(true) && color(d).as_deref() == Some("#00FF00")).await;
    assert_eq!(panels.changes(), [r#"{"on":{"value":true}}"#, r#"{"hue":{"value":120}}"#, r#"{"sat":{"value":100}}"#]);

    app.light(asks_for(r#"{"brightness":30}"#)).await;
    app.until_panels("30%", |d| d.light.brightness.map(u8::from) == Some(30)).await;

    // Warmer than any panels go: they get the nearest they say they take.
    app.light(asks_for(r#"{"kelvin":1000}"#)).await;
    app.until_panels("white", |d| d.light.kelvin.map(u16::from) == Some(1200) && d.light.color.is_none()).await;
    assert_eq!(panels.changes().last().unwrap(), r#"{"ct":{"value":1200}}"#);
    app.keeps_the_token_to_itself();
    app.close().await;

    // The key is kept: no button after a restart.
    let app = App::start(&folder);
    app.until_health(Health::Online, "").await;
    assert_eq!(panels.count("POST"), 2);
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn half_a_colour_is_shown_as_it_is_and_not_sent_again() {
    let panels = Pretend::start().await;
    let folder = folder("half");
    let app = App::start(&folder);
    app.pair(&panels).await;

    panels.told().refuse_saturation = true;
    app.light(asks_for(r##"{"color":"#80FF80"}"##)).await;
    // The new hue with the old saturation.
    app.until_panels("the mix", |d| color(d).as_deref() == Some("#00FF00")).await;
    app.until("the warning", |s| s.plugins[0].why.as_deref().unwrap_or_default().contains("all of a change")).await;
    sleep(Duration::from_millis(500)).await;
    assert_eq!(panels.changes(), [r#"{"hue":{"value":120}}"#, r#"{"sat":{"value":50}}"#]);
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn silent_panels_are_offline_until_they_answer_again() {
    let panels = Pretend::start().await;
    let folder = folder("silent");
    let app = App::start(&folder);
    app.pair(&panels).await;

    panels.told().silent = true;
    app.until_health(Health::Offline, "No answer").await;
    panels.told().silent = false;
    app.until_health(Health::Online, "").await;
    assert_eq!(panels.count("POST"), 1);
    assert!(panels.changes().is_empty());
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

/// The core sends it only once the panels have said what they show, though that is the same as before.
#[tokio::test]
async fn a_wish_made_while_the_panels_were_away_gets_there() {
    let panels = Pretend::start().await;
    let folder = folder("back");
    let app = App::start(&folder);
    app.pair(&panels).await;

    panels.told().silent = true;
    app.until_health(Health::Offline, "No answer").await;
    app.light(asks_for(r#"{"brightness":30}"#)).await;
    panels.told().silent = false;
    app.until_panels("30%", |d| d.health == Health::Online && d.light.brightness.map(u8::from) == Some(30)).await;
    assert_eq!(panels.changes().first().map(String::as_str), Some(r#"{"brightness":{"value":30}}"#));
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn a_change_the_panels_missed_is_not_kept_by_the_plugin() {
    let panels = Pretend::start().await;
    let folder = folder("missed");
    let app = App::start(&folder);
    app.pair(&panels).await;

    // Silent panels note nothing, so any change that is noted later was kept.
    panels.told().silent = true;
    app.light(asks_for(r#"{"brightness":30}"#)).await;
    app.light(asks_for(r#"{"on":true}"#)).await;
    app.until_health(Health::Offline, "No answer").await;
    // The app itself would tell a lamp its wish again when it is back. Without the wish, only the plugin could.
    let device = "com.controlspawn.nanoleaf:panels".parse().unwrap();
    app.door.ask(Ask::GiveBack { device }).await.unwrap();
    panels.told().silent = false;
    app.until_health(Health::Online, "").await;
    sleep(Duration::from_millis(500)).await;
    assert!(panels.changes().is_empty(), "{:?}", panels.changes());
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn a_refused_key_needs_the_button_again() {
    let panels = Pretend::start().await;
    let folder = folder("refused");
    let app = App::start(&folder);
    app.pair(&panels).await;

    // As after a reset.
    panels.told().token = "AnotherMadeUpToken456";
    app.until_health(Health::NeedsSetup, "no longer take").await;
    sleep(Duration::from_millis(500)).await;
    assert_eq!(panels.count("POST"), 1);

    panels.told().pairing = true;
    app.save(&[]).await;
    app.until_health(Health::Online, "").await;
    assert_eq!(panels.count("POST"), 2);
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn the_token_never_goes_to_another_address() {
    let (panels, other) = (Pretend::start().await, Pretend::start().await);
    let folder = folder("elsewhere");
    let app = App::start(&folder);
    app.pair(&panels).await;

    app.save(&[("address", &other.address)]).await;
    app.until_health(Health::NeedsSetup, "weren't ready").await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(other.told().asked, ["POST /api/v1/new "]);

    // And back: the key is still good there.
    app.save(&[("address", &panels.address)]).await;
    app.until_health(Health::Online, "").await;
    assert_eq!(panels.count("POST"), 1);
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn an_address_outside_the_home_is_refused() {
    let folder = folder("outside");
    let app = App::start(&folder);
    app.save(&[("address", "203.0.113.5")]).await;
    let shown = app.until("why", |s| s.plugins[0].why.as_deref().unwrap_or_default().contains("on the home network")).await;
    assert!(shown.devices.is_empty());
    app.close().await;
    fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn the_real_program_starts_answers_and_stops() {
    let program = env!("CARGO_BIN_EXE_nanoleaf").into();
    let (orders, for_runner) = mpsc::channel(8);
    let (from_runner, mut reports) = mpsc::channel(8);
    let runner = Runner::new(
        Unboxed { program, id: manifest().id },
        Allowed::from(&manifest()),
        std::env::temp_dir().display().to_string(),
        serde_json::Map::new(),
        for_runner,
        from_runner,
    );
    tokio::spawn(runner.run());
    let seen = async {
        let mut ending = None;
        while let Some(report) = reports.recv().await {
            match report {
                Report::Plugin { event: Event::Ready { .. }, .. } => orders.send(Order::TurnOff).await.unwrap(),
                Report::Plugin { event: Event::Over(over), .. } => ending = Some(over),
                Report::State(State::Stopped) => break,
                _ => {}
            }
        }
        ending
    };
    assert_eq!(timeout(Duration::from_secs(30), seen).await.unwrap(), Some(Ending::Stopped));
}

/// Started by hand it says so, and doesn't hang.
#[test]
fn started_by_hand_it_explains_itself() {
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_nanoleaf")).env_remove("CONTROLSPAWN_PIPE").output().unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("started by Control Spawn"));
}
