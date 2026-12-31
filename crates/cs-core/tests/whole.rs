//! The whole way: a window on a pipe, the core, the Yeelight plugin, and a pretend lamp on this PC's own network.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::serve::serve;
use cs_ipc::core::{Ask, By, EveryPart, Health, LONGEST_SNAPSHOT, LightsLook, PluginState, Snapshot, UndoStep};
use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::{Message, RpcError};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use yeelight::Yeelight;

/// What the pretend lamp shows: on, brightness.
type Shows = Arc<Mutex<(bool, u64)>>;

/// While it is true the lamp has no power: it hangs up on whoever talks to it.
type Dark = Arc<AtomicBool>;

async fn pretend_lamp() -> (SocketAddr, Shows, Dark) {
    let shows = Shows::new(Mutex::new((true, 50)));
    let dark = Dark::default();
    let switch = dark.clone();
    let search = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = search.local_addr().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let lamp = shows.clone();
    tokio::spawn(async move {
        let mut asked = [0; 1024];
        loop {
            tokio::select! {
                got = search.recv_from(&mut asked) => {
                    let Ok((_, from)) = got else { continue };
                    let reply = format!("HTTP/1.1 200 OK\r\nLocation: yeelight://127.0.0.1:{port}\r\nid: 0x01\r\nmodel: color5\r\nsupport: set_power\r\n\r\n");
                    search.send_to(reply.as_bytes(), from).await.unwrap();
                }
                got = listener.accept() => {
                    tokio::spawn(talk(got.unwrap().0, lamp.clone(), switch.clone()));
                }
            }
        }
    });
    (address, shows, dark)
}

async fn talk(stream: tokio::net::TcpStream, shows: Shows, dark: Dark) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if dark.load(Ordering::Relaxed) {
            return;
        }
        let ask: Value = serde_json::from_str(&line).unwrap();
        let result = {
            let mut shows = shows.lock().unwrap();
            match ask["method"].as_str().unwrap() {
                "set_power" => shows.0 = ask["params"][0] == "on",
                "set_bright" => shows.1 = ask["params"][0].as_u64().unwrap(),
                _ => {}
            }
            match ask["method"].as_str().unwrap() {
                "get_prop" => json!([if shows.0 { "on" } else { "off" }, shows.1.to_string(), "255", "4000", "2"]),
                _ => json!(["ok"]),
            }
        };
        if writer.write_all(format!("{}\r\n", json!({ "id": ask["id"], "result": result })).as_bytes()).await.is_err() {
            return;
        }
    }
}

/// The plugin in this process. `kill` ends the one that runs, as a crash does.
struct InMemory {
    search: SocketAddr,
    kill: Arc<Mutex<Option<oneshot::Sender<()>>>>,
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
        let ((ours, mut one), (mut other, theirs)) = (tokio::io::duplex(4096), tokio::io::duplex(4096));
        let (kill, killed) = oneshot::channel();
        *self.kill.lock().unwrap() = Some(kill);
        let plugin = Yeelight::searching(self.search.to_string());
        let task = tokio::spawn(async move {
            tokio::select! {
                done = cs_plugin_sdk::serve(plugin, theirs) => done.unwrap(),
                _ = tokio::io::copy_bidirectional(&mut one, &mut other) => {}
                Ok(()) = killed => {}
            }
        });
        Ok((ours, Task(task)))
    }
}

/// The window's side of the pipe.
struct Window {
    pipe: DuplexStream,
    lines: LineDecoder,
    next: u64,
    newest: Snapshot,
}

impl Window {
    fn open(door: &Door) -> Self {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(theirs, door.clone()));
        Self { pipe: ours, lines: LineDecoder::with_limit(LONGEST_SNAPSHOT), next: 0, newest: Snapshot::default() }
    }

    async fn hello(door: &Door) -> Self {
        let mut window = Self::open(door);
        window.ask(Ask::Hello { protocol: 1 }).await.unwrap();
        window
    }

    /// None when the core has closed the pipe.
    async fn message(&mut self) -> Option<Message> {
        let mut chunk = [0; 4096];
        loop {
            if let Some(line) = self.lines.next_line().unwrap() {
                let message = Message::parse(&line).unwrap();
                if let Message::Notification { method, params } = &message {
                    assert_eq!(method, "snapshot");
                    self.newest = serde_json::from_value(params.clone()).unwrap();
                }
                return Some(message);
            }
            match timeout(Duration::from_secs(20), self.pipe.read(&mut chunk)).await.expect("the core says nothing").unwrap() {
                0 => return None,
                n => self.lines.push(&chunk[..n]),
            }
        }
    }

    async fn ask(&mut self, ask: Ask) -> Result<Value, RpcError> {
        self.next += 1;
        let id = self.next;
        self.pipe.write_all(&line::encode(&ask.into_request(id)).unwrap()).await.unwrap();
        loop {
            if let Message::Reply { id: got, result } = self.message().await.expect("no answer") {
                assert_eq!(got, id);
                return result;
            }
        }
    }

    async fn until(&mut self, wanted: impl Fn(&Snapshot) -> bool) -> Snapshot {
        while !wanted(&self.newest) {
            self.message().await.expect("the core closed the pipe");
        }
        self.newest.clone()
    }
}

fn manifest() -> Manifest {
    Manifest::read(include_str!("../../../plugins/yeelight/plugin.json"), "com.controlspawn.yeelight", &SDK, Trust::Official)
        .unwrap()
}

fn online(snapshot: &Snapshot) -> bool {
    snapshot.devices.first().is_some_and(|d| d.health == Health::Online && d.light.on.is_some())
}

#[tokio::test]
async fn a_window_drives_a_lamp_through_a_plugin_also_after_a_crash() {
    let (search, shows, _) = pretend_lamp().await;
    let kill = Arc::default();
    let (mut core, door) = Core::new();
    core.add_plugin(&manifest(), InMemory { search, kill: Arc::clone(&kill) }, String::new());
    let (stop, stopped) = oneshot::channel::<()>();
    let core = tokio::spawn(core.run(async { drop(stopped.await) }));

    let mut window = Window::hello(&door).await;
    let found = window.until(online).await;
    let lamp = found.devices[0].clone();
    assert_eq!((lamp.name.as_str(), lamp.light.brightness.unwrap().get(), lamp.by), ("Yeelight lamp", 50, None));

    let dim = |percent: u8| serde_json::from_value(json!({ "brightness": percent })).unwrap();
    // A slider: many at once. The last one counts.
    for percent in (10..=70).rev() {
        window.ask(Ask::SetLight { device: lamp.id.clone(), set: dim(percent) }).await.unwrap();
    }
    let brightness = |s: &Snapshot| s.devices[0].light.brightness.map(|b| b.get());
    window.until(|s| s.devices[0].wanted.brightness.map(|b| b.get()) == Some(10)).await;
    let changed = window.until(|s| brightness(s) == Some(10)).await;
    assert_eq!((shows.lock().unwrap().1, changed.devices[0].by.clone()), (10, Some(By::App)));

<<<<<<< HEAD
    // The plugin crashes, and somebody changes the lamp. It stays as they left it, until it is given back.
=======
    // Undo goes back to before the slider, and works once.
    let undo = Ask::Undo(UndoStep { number: changed.undo.unwrap().number });
    window.ask(undo.clone()).await.unwrap();
    assert!(window.until(|s| brightness(s) == Some(50)).await.undo.is_none());
    window.ask(undo).await.unwrap_err();
    window.ask(Ask::SetLight { device: lamp.id.clone(), set: dim(10) }).await.unwrap();
    window.until(|s| brightness(s) == Some(10)).await;

    // The plugin crashes, and somebody changes the lamp. The lamp had confirmed our wish, so their change stays.
>>>>>>> origin/claude/believe-a-lamp
    kill.lock().unwrap().take().unwrap().send(()).unwrap();
    let down = window.until(|s| s.plugins[0].state == PluginState::Restarting).await;
    assert_eq!(down.devices[0].reason.as_deref(), Some("Yeelight is starting again."));
    shows.lock().unwrap().1 = 99;
<<<<<<< HEAD
    let back = window.until(|s| online(s) && brightness(s) == Some(99)).await;
    assert_eq!((back.devices[0].by.clone(), shows.lock().unwrap().1), (Some(By::Outside), 99));
    window.ask(Ask::GiveBack { device: lamp.id.clone() }).await.unwrap();
    window.until(|s| s.devices[0].by.is_none()).await;
    assert_eq!(shows.lock().unwrap().1, 99, "nobody else asks for anything");
=======
    window.until(|s| online(s) && brightness(s) == Some(99) && s.devices[0].by == Some(By::Outside)).await;
    assert_eq!(shows.lock().unwrap().1, 99);
>>>>>>> origin/claude/believe-a-lamp

    // A second window sees the same at once.
    let mut second = Window::hello(&door).await;
    assert!(online(&second.until(|s| !s.devices.is_empty()).await));
    drop(second);

    let plugin = lamp.id.plugin().clone();
    window.ask(Ask::TurnPlugin { plugin, on: false }).await.unwrap();
    let off = window.until(|s| s.plugins[0].state == PluginState::Off).await;
    assert_eq!(off.devices[0].reason.as_deref(), Some("Yeelight is turned off."));

    stop.send(()).unwrap();
    timeout(Duration::from_secs(5), core).await.unwrap().unwrap();
    while window.message().await.is_some() {}
}

#[tokio::test(start_paused = true)]
async fn an_undo_that_nobody_uses_goes_away_by_itself() {
    let (core, door) = Core::new();
    tokio::spawn(core.run(std::future::pending()));
    let mut window = Window::hello(&door).await;
    let look = LightsLook { brightness: 0.4, ..LightsLook::default() };
    window.ask(Ask::SetEveryPart(EveryPart { look })).await.unwrap();
    window.until(|s| s.undo.is_some()).await;
    let start = tokio::time::Instant::now();
    window.until(|s| s.undo.is_none()).await;
    let after = start.elapsed();
    assert!((Duration::from_secs(9)..Duration::from_secs(11)).contains(&after), "{after:?}");
}

#[tokio::test]
async fn a_window_makes_a_scene_and_starts_it() {
    let (search, shows, _) = pretend_lamp().await;
    let (mut core, door) = Core::new();
    core.add_plugin(&manifest(), InMemory { search, kill: Arc::default() }, String::new());
    tokio::spawn(core.run(std::future::pending()));
    let mut window = Window::hello(&door).await;
    assert_eq!(window.until(online).await.scenes.len(), 6);
    let asks = |method: &str, params: Value| Ask::from_request(method, params).unwrap();

    let scene = json!({ "name": "Reading", "lamps": { "all": { "brightness": 33 } } });
    assert_eq!(window.ask(asks("scene.save", json!({ "scene": scene }))).await, Ok(json!({})));
    let look = json!({ "effect": "Disco", "color": "#112233", "speed": 1.0, "brightness": 1.0 });
    let unknown = json!({ "scene": { "name": "Odd", "lights": { "all": look } } });
    assert!(window.ask(asks("scene.save", unknown)).await.unwrap_err().message.contains("effect"));
    let start = asks("scene.start", json!({ "name": "reading" }));
    assert_eq!(window.ask(start).await, Ok(json!({ "skipped": [] })));
    let started = window.until(|s| s.devices[0].light.brightness.is_some_and(|b| b.get() == 33)).await;
    assert_eq!(started.devices[0].by, Some(By::Scene("Reading".into())));
    assert_eq!((shows.lock().unwrap().1, started.scenes.len()), (33, 7));

    window.ask(asks("scene.rename", json!({ "name": "Reading", "to": "Book" }))).await.unwrap();
    window.until(|s| s.devices[0].by == Some(By::Scene("Book".into()))).await;
    window.ask(asks("scene.delete", json!({ "name": "Book" }))).await.unwrap();
    let gone = window.until(|s| s.scenes.len() == 6 && s.devices[0].by.is_none()).await;
    assert_eq!(gone.devices[0].light.brightness.map(|b| b.get()), Some(33), "the lamp stays as it is");
}

/// The real plugin takes some seconds to count a lamp as gone, and to find it again.
#[tokio::test]
async fn a_lamp_that_was_away_gets_a_fresh_wish_and_keeps_what_the_wall_switch_did() {
    let (search, shows, dark) = pretend_lamp().await;
    let (mut core, door) = Core::new();
    core.add_plugin(&manifest(), InMemory { search, kill: Arc::default() }, String::new());
    tokio::spawn(core.run(std::future::pending()));
    let mut window = Window::hello(&door).await;
    let lamp = window.until(online).await.devices[0].id.clone();
    let offline = |s: &Snapshot| s.devices[0].health == Health::Offline;

    // It comes back as it was, and what was asked for meanwhile gets there.
    dark.store(true, Ordering::Relaxed);
    window.until(offline).await;
    let set = serde_json::from_value(json!({ "brightness": 20 })).unwrap();
    window.ask(Ask::SetLight { device: lamp, set }).await.unwrap();
    dark.store(false, Ordering::Relaxed);
    window.until(|s| online(s) && s.devices[0].light.brightness.is_some_and(|b| b.get() == 20)).await;
    assert_eq!(*shows.lock().unwrap(), (true, 20));

    let night = Ask::from_request("scene.start", json!({ "name": "Night" })).unwrap();
    window.ask(night).await.unwrap();
    window.until(|s| s.devices[0].light.on == Some(false)).await;

    // Off and on again at the wall: it comes back lit.
    dark.store(true, Ordering::Relaxed);
    window.until(offline).await;
    shows.lock().unwrap().0 = true;
    dark.store(false, Ordering::Relaxed);
    // The wall switch now has the say over "on".
    window.until(|s| online(s) && s.devices[0].light.on == Some(true) && s.devices[0].wanted.on == Some(true)).await;
    // Anything "Night" still sent would go out at once.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(shows.lock().unwrap().0);
}

#[tokio::test]
async fn a_window_keeps_rules_over_the_pipe() {
    let (core, door) = Core::new();
    tokio::spawn(core.run(std::future::pending()));
    let mut window = Window::hello(&door).await;
    let rule = |action: Value| json!({ "rule": { "id": "r1", "enabled": true, "when": "pcLocked", "do": action, "then": "goBackWhenItEnds" } });
    let save = Ask::from_request("rule.save", rule(json!({ "scene": "Night" }))).unwrap();
    assert_eq!(window.ask(save).await, Ok(json!({})));
    let told = window.until(|s| !s.rules.is_empty()).await;
    assert_eq!((told.rules[0].rule.id.as_str(), told.rules[0].ran), ("r1", None));

    // What a window can't even say as an `Ask` is sent as it is.
    let params = rule(json!({ "scene": "Night", "fans": "Silent" }));
    let line = json!({ "jsonrpc": "2.0", "id": 99, "method": "rule.save", "params": params }).to_string();
    window.pipe.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    loop {
        if let Message::Reply { id: 99, result } = window.message().await.expect("no answer") {
            assert!(result.is_err());
            break;
        }
    }

    let delete = Ask::from_request("rule.delete", json!({ "id": "r1" })).unwrap();
    assert_eq!(window.ask(delete).await, Ok(json!({})));
    window.until(|s| s.rules.is_empty()).await;
}

#[tokio::test]
async fn whoever_does_not_say_hello_gets_nothing() {
    let (core, door) = Core::new();
    tokio::spawn(core.run(std::future::pending()));
    for (line, why) in [
        (&br#"{"jsonrpc":"2.0","id":1,"method":"devices.find"}"#[..], "Say hello first."),
        (br#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":2}}"#, "different versions"),
        (b"GET / HTTP/1.1", "that isn't JSON"),
    ] {
        let mut stranger = Window::open(&door);
        stranger.pipe.write_all(line).await.unwrap();
        stranger.pipe.write_all(b"\n").await.unwrap();
        let Some(Message::Reply { result: Err(error), .. }) = stranger.message().await else { panic!("no refusal") };
        assert!(error.message.contains(why), "{error}");
        assert_eq!(stranger.message().await, None, "and the pipe is closed");
    }
    let mut window = Window::hello(&door).await;
    let unknown = Ask::SetLight { device: "com.example.lamp:1".parse().unwrap(), set: Default::default() };
    assert!(window.ask(unknown).await.unwrap_err().message.contains("isn't there"));
}
