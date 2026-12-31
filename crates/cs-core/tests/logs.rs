//! Nothing the user typed in reaches the log, also when a plugin writes it there itself. A running core, its files on
//! disk, and a pretend plugin that says everything it is told.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::logs::Logs;
use cs_core::plugins::SDK;
use cs_core::store::{Store, Vault};
use cs_ipc::core::{Answers, Ask, LogsAt, Nothing};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout};

/// All made up. None of them looks like a key, so only knowing them keeps them out.
const KEY: &str = "correct-made-up-key";
const ADDRESS: &str = "made-up-host";
const PASSWORD: &str = "Made-Up-Password";
const TOKEN: &str = "a-made-up-token";
const NEW_KEY: &str = "second-made-up-key";
/// These nobody typed in: they are hidden for what they look like.
const LOOKS: [&str; 4] = ["192.0.2.44", "00:00:5E:00:53:01", "com.example.chatty:0x01", "Made0Up1Token23456789"];

struct Plain;
impl Vault for Plain {
    fn seal(&self, text: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(text.to_vec())
    }
    fn open(&self, sealed: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
}

struct Pipe {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    writer: WriteHalf<DuplexStream>,
}

impl Pipe {
    async fn read(&mut self) -> Option<Value> {
        let line = self.lines.next_line().await.ok()??;
        Some(serde_json::from_str(&line).unwrap())
    }
    async fn send(&mut self, message: Value) {
        // The core may have ended.
        let _ = self.writer.write_all(format!("{message}\n").as_bytes()).await;
    }
    async fn log(&mut self, text: String) {
        self.send(json!({ "jsonrpc": "2.0", "method": "log", "params": { "level": "info", "text": text } })).await;
    }
    /// What the core answers, past whatever it asks in between.
    async fn ask(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await;
        loop {
            let message = self.read().await.expect("no answer");
            if message["id"] == id && message.get("method").is_none() {
                return message["result"].clone();
            }
        }
    }
    async fn say_settings(&mut self, settings: &Value) {
        let (key, address) = (settings["key"].as_str().unwrap(), settings["address"].as_str().unwrap());
        self.log(format!("settings: {key} {} {address}", key.to_uppercase())).await;
    }
}

struct Chatty;

impl Launcher for Chatty {
    type Pipe = DuplexStream;
    type Process = ();
    async fn launch(&mut self) -> io::Result<(DuplexStream, ())> {
        let (host, plugin) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let (reader, writer) = tokio::io::split(plugin);
            let mut pipe = Pipe { lines: BufReader::new(reader).lines(), writer };
            let hello = pipe.read().await.unwrap();
            let ready = json!({ "sdk": "0.1.0", "capabilities": ["light@1"] });
            pipe.send(json!({ "jsonrpc": "2.0", "id": hello["id"], "result": ready })).await;
            pipe.say_settings(&hello["params"]["settings"]).await;
            let password = pipe.ask(100, "secret.get", json!({ "name": "password" })).await;
            pipe.log(format!("password: {}", password["value"].as_str().unwrap())).await;
            pipe.ask(101, "secret.set", json!({ "name": "token", "value": TOKEN })).await;
            pipe.log(format!("token: {TOKEN}")).await;
            pipe.log(format!("found {}", LOOKS.join(" and "))).await;
            pipe.log("first round said".into()).await;
            while let Some(message) = pipe.read().await {
                if message["method"] == "settings.changed" {
                    pipe.say_settings(&message["params"]["settings"]).await;
                    pipe.log("second round said".into()).await;
                }
            }
        });
        Ok((host, ()))
    }
}

fn manifest() -> Manifest {
    let manifest = json!({
        "id": "com.example.chatty", "name": "Chatty", "version": "0.1.0", "publisher": "Example", "sdk": "^0.1",
        "platforms": ["windows-x64"], "provides": { "capabilities": ["light@1"] },
        "permissions": { "secrets": ["password", "token"] }, "backend": { "run": "chatty.exe" },
        "setup": [
            { "name": "address", "label": "Address", "kind": "text" },
            { "name": "key", "label": "Key", "kind": "text" },
            { "name": "password", "label": "Password", "kind": "secret" },
        ],
    });
    Manifest::read(&manifest.to_string(), "com.example.chatty", &SDK, Trust::Official).unwrap()
}

fn all_lines(folder: &Path) -> String {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    files.map(|file| std::fs::read_to_string(file.path()).unwrap_or_default()).collect()
}

async fn until_said(logs: &Logs, folder: &Path, marker: &str) -> String {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        logs.flush(Duration::from_secs(60));
        let text = all_lines(folder);
        if text.contains(marker) {
            return text;
        }
        assert!(Instant::now() < until, "never said {marker}: {text}");
        sleep(Duration::from_millis(20)).await;
    }
}

/// The user types it all in again, with a new key.
async fn type_in(door: &Door) {
    let answers = [("address", ADDRESS), ("key", NEW_KEY), ("password", PASSWORD)];
    let answers = Answers(answers.map(|(name, text)| (name.to_owned(), text.to_owned())).into());
    let plugin = "com.example.chatty".parse().unwrap();
    door.ask(Ask::SetUpPlugin { plugin, answers }).await.unwrap();
}

#[tokio::test]
async fn what_was_typed_in_is_in_no_log_line() {
    let root: PathBuf = std::env::temp_dir().join(format!("controlspawn-logs-whole-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let folder = root.join("logs");
    let store = Store::new(root.join("data"), Plain);
    let id = "com.example.chatty".parse().unwrap();
    let settings = json!({ "address": ADDRESS, "key": KEY });
    store.save_settings(&id, settings.as_object().unwrap()).unwrap();
    store.save_secret(&id, "password", PASSWORD).unwrap();

    let logs = Logs::into_folder(folder.clone(), io::sink());
    let (mut core, door) = Core::new();
    core.keep_logs(logs.clone());
    core.use_store(store);
    core.add_plugin(&manifest(), Chatty, String::new());
    let (stop, stopped) = oneshot::channel::<()>();
    let running = tokio::spawn(core.run(async {
        let _ = stopped.await;
    }));

    until_said(&logs, &folder, "first round said").await;
    type_in(&door).await;
    let text = until_said(&logs, &folder, "second round said").await;

    let at = door.reply(Ask::LogsFolder(Nothing {})).await.unwrap();
    assert_eq!(serde_json::from_value::<LogsAt>(at).unwrap().folder, folder.to_str().unwrap());

    let low = text.to_lowercase();
    for secret in [KEY, ADDRESS, PASSWORD, TOKEN, NEW_KEY].into_iter().chain(LOOKS) {
        assert!(!low.contains(&secret.to_lowercase()), "{secret} is in the log:\n{text}");
    }
    // The lines are there, without what they held.
    assert!(text.contains("[com.example.chatty] info: settings: [hidden] [hidden] [hidden]"), "{text}");
    assert!(text.contains("info: password: [hidden]") && text.contains("info: token: [hidden]"), "{text}");
    assert!(text.contains("info: found [hidden] and [hidden] and [hidden] and [hidden]"), "{text}");
    assert!(text.contains("[com.example.chatty] It runs."), "{text}");

    stop.send(()).unwrap();
    timeout(Duration::from_secs(60), running).await.unwrap().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_core_without_a_log_says_so() {
    let (core, door) = Core::new();
    tokio::spawn(core.run(std::future::pending()));
    let refused = door.reply(Ask::LogsFolder(Nothing {})).await.unwrap_err();
    assert!(refused.message.contains("no log"), "{refused}");
}
