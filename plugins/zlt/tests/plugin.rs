//! The whole way: typed into the window, kept by the real core, and read by the plugin from a pretend router over
//! real HTTPS. All data is made up.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

mod pretend;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{Answers, Ask, Filled, Health, PluginState, Snapshot};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use pretend::{http, serve};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use zlt::plugin::Zlt;
use zlt::protocol::request::Request;

const PASSWORD: &str = "made-up";
const TOKEN: &str = "example-token";
const SESSION: &str = "example-session";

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
        let plugin = Zlt::asking_every(Duration::from_millis(100));
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

struct App {
    door: Door,
    stop: oneshot::Sender<()>,
    core: JoinHandle<()>,
}

impl App {
    fn start(folder: &Path) -> Self {
        let manifest = Manifest::read(include_str!("../plugin.json"), "com.controlspawn.zlt", &SDK, Trust::Official).unwrap();
        let (mut core, door) = Core::new();
        core.use_store(Store::new(folder.to_owned(), Backwards));
        core.add_plugin(&manifest, InMemory, String::new());
        let (stop, stopped) = oneshot::channel::<()>();
        Self { door, stop, core: tokio::spawn(core.run(async { drop(stopped.await) })) }
    }

    async fn until(&self, wanted: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut snapshots = self.door.snapshots();
        let found = timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await;
        found.expect("it never came").unwrap().as_ref().clone()
    }

    async fn until_router(&self, health: Health, reason: &str) -> Snapshot {
        let fits = |s: &Snapshot| {
            s.devices.iter().any(|d| d.health == health && d.reason.as_deref().unwrap_or_default().contains(reason))
        };
        self.until(fits).await
    }

    async fn save(&self, answers: &[(&str, &str)]) {
        let answers = Answers(answers.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect());
        let plugin = "com.controlspawn.zlt".parse().unwrap();
        self.door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(Duration::from_secs(5), self.core).await.unwrap().unwrap();
    }
}

fn router() -> (String, Receiver<Value>) {
    let right: Value = serde_json::from_slice(&Request::login("admin", PASSWORD, TOKEN).to_json()).unwrap();
    serve(move |body| {
        let reply = if *body == right {
            json!({ "success": true, "sessionId": SESSION })
        } else if body["method"] == "POST" {
            json!({ "success": false, "message": "PASSWD_ERR" })
        } else if body["sessionId"] == SESSION {
            json!({ "success": true, "network_type_str": "5G NSA", "RSRP_5G": "-95", "SINR_5G": "6", "signal_lvl": "3" })
        } else {
            json!({ "token": TOKEN })
        };
        http("200 OK", &reply.to_string())
    })
}

fn folder(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("controlspawn-router-{name}-{}", std::process::id()))
}

fn logins(sent: &Receiver<Value>) -> usize {
    sent.try_iter().filter(|body| body["method"] == "POST").count()
}

#[tokio::test]
async fn typed_in_once_and_read_from_then_on() {
    let (address, sent) = router();
    let folder = folder("whole");
    let app = App::start(&folder);
    let empty = app.until(|s| s.plugins.first().is_some_and(|p| p.state == PluginState::Running)).await;
    assert!(empty.devices.is_empty() && empty.plugins[0].setup.iter().all(|field| field.is_empty()));

    // A wrong password is said, and tried only once.
    app.save(&[("address", &format!(" https://{address}/index.html ")), ("password", "wrong")]).await;
    app.until_router(Health::NeedsSetup, "refused the password").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(logins(&sent), 1);

    // Only the password again: the address stays.
    app.save(&[("password", PASSWORD)]).await;
    let shown = app.until_router(Health::Online, "").await;
    let network = shown.devices[0].network.as_ref().unwrap();
    assert_eq!((network.connected, network.score(), network.bars()), (Some(true), Some(49), Some(3)));
    assert!(network.name().unwrap().starts_with("5G NSA"));
    assert_eq!(shown.plugins[0].setup[1].filled, Filled::Secret(true));
    let text = serde_json::to_string(&shown).unwrap();
    assert!(!text.contains(PASSWORD) && !text.contains(SESSION));
    assert_eq!(logins(&sent), 1);
    app.close().await;

    // After a restart the old session is still good, so nobody is thrown out.
    let app = App::start(&folder);
    app.until_router(Health::Online, "").await;
    assert_eq!(logins(&sent), 0);
    app.close().await;
    std::fs::remove_dir_all(folder).unwrap();
}

#[tokio::test]
async fn another_certificate_needs_the_user() {
    let (address, sent) = router();
    let folder = folder("certificate");
    let (store, plugin) = (Store::new(folder.clone(), Backwards), "com.controlspawn.zlt".parse().unwrap());
    store.save_settings(&plugin, json!({ "address": address }).as_object().unwrap()).unwrap();
    store.save_secret(&plugin, "password", PASSWORD).unwrap();
    store.save_secret(&plugin, "certificate", &format!("{address} {}", "00".repeat(32))).unwrap();
    let app = App::start(&folder);
    app.until_router(Health::NeedsSetup, "another certificate").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sent.try_iter().count(), 0, "nothing may be sent to it");

    app.save(&[]).await;
    app.until_router(Health::Online, "").await;
    app.close().await;
    assert!(!store.secret(&plugin, "certificate").unwrap().unwrap().contains("0000"));
    std::fs::remove_dir_all(folder).unwrap();
}

/// The router throws us out each time, as if another program signed in right after us.
#[tokio::test]
async fn it_does_not_fight_over_the_only_login() {
    let turn = std::cell::Cell::new(0);
    let (address, sent) = serve(move |body| {
        let reply = if body["method"] == "POST" {
            turn.set(turn.get() + 1);
            json!({ "success": true, "sessionId": format!("session-{}", turn.get()) })
        } else if body["sessionId"].as_str().is_some_and(|s| !s.is_empty()) {
            // Good for one reading.
            if body["sessionId"] == format!("session-{}", turn.get()) && turn.replace(turn.get() + 1) > 0 {
                json!({ "success": true, "signal_lvl": "3", "RSRP_5G": "-95", "SINR_5G": "6" })
            } else {
                json!({ "success": false, "message": "NO_AUTH" })
            }
        } else {
            json!({ "token": TOKEN })
        };
        http("200 OK", &reply.to_string())
    });
    let folder = folder("fight");
    let app = App::start(&folder);
    app.save(&[("address", &address), ("password", PASSWORD)]).await;
    app.until_router(Health::Offline, "Something else is signed in").await;
    let before = logins(&sent);
    assert!(before <= 5, "{before} logins");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(logins(&sent), 0);
    app.close().await;
    std::fs::remove_dir_all(folder).unwrap();
}
