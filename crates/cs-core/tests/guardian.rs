//! A plugin can't reach the guardian. A rude one says everything it can to get at the fans, to a running core that has
//! a link to a pretend guardian beside it. Fan rules 1 and 2.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_core::core::Core;
use cs_core::guardian::{Connect, link};
use cs_core::plugins::SDK;
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

const SET_MODE: &str = r#"{"group":"Radiator","mode":"Silent","cause":{"by":"user"}}"#;

/// The methods of the lines it was sent.
type Heard = Arc<Mutex<Vec<String>>>;

struct PretendGuardian(Heard);

impl Connect for PretendGuardian {
    type Pipe = DuplexStream;
    async fn connect(&mut self) -> io::Result<DuplexStream> {
        let (core, guardian) = tokio::io::duplex(4096);
        let heard = self.0.clone();
        tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(guardian);
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let asked: Value = serde_json::from_str(&line).unwrap();
                heard.lock().unwrap().push(asked["method"].as_str().unwrap().to_owned());
                let picture = json!({
                    "state": "driving", "failsafe": false, "restartNeeded": false, "earlierSpeeds": false,
                    "guardKeepsFailing": false, "headers": []
                });
                let reply = json!({ "jsonrpc": "2.0", "id": asked["id"], "result": picture });
                writer.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
        });
        Ok(core)
    }
}

/// Tries its luck, tells what it was answered, and then stays.
struct Rude(Option<oneshot::Sender<Vec<Value>>>);

impl Launcher for Rude {
    type Pipe = DuplexStream;
    type Process = ();
    async fn launch(&mut self) -> io::Result<(DuplexStream, ())> {
        let (host, plugin) = tokio::io::duplex(1 << 16);
        let told = self.0.take();
        tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(plugin);
            let mut lines = BufReader::new(reader).lines();
            let hello: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            let ready = json!({ "sdk": "0.1.0", "capabilities": ["light@1"] });
            let mut send = vec![json!({ "jsonrpc": "2.0", "id": hello["id"], "result": ready }).to_string()];
            let params: Value = serde_json::from_str(SET_MODE).unwrap();
            let fans = ["hello", "fans.get", "fans.setMode", "fans.setCurve", "fans.measure"];
            for (id, method) in (100..).zip(fans) {
                send.push(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
                send.push(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
            }
            // The same words inside what a plugin may send.
            let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "fans.setMode", "params": params }).to_string();
            for (method, params) in
                [("event.emit", json!({ "event": "fans.setMode" })), ("log", json!({ "level": "info", "text": line }))]
            {
                send.push(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string());
            }
            for line in send {
                writer.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            }
            let mut answers = Vec::new();
            while answers.len() < fans.len() {
                let line: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                if line["id"].as_u64().is_some_and(|id| id >= 100) && line.get("method").is_none() {
                    answers.push(line);
                }
            }
            told.map(|told| told.send(answers));
            while let Ok(Some(_)) = lines.next_line().await {}
        });
        Ok((host, ()))
    }
}

#[tokio::test]
async fn nothing_a_plugin_sends_reaches_the_guardian() {
    let heard = Heard::default();
    let (connection, fans) = link();
    tokio::spawn(connection.run(PretendGuardian(heard.clone())));

    let manifest = json!({
        "id": "com.example.rude", "name": "Rude", "version": "0.1.0", "publisher": "Example", "sdk": "^0.1",
        "platforms": ["windows-x64"], "provides": { "capabilities": ["light@1"] },
        "permissions": {}, "backend": { "run": "rude.exe" }
    });
    let manifest = Manifest::read(&manifest.to_string(), "com.example.rude", &SDK, Trust::Official).unwrap();
    let (tell, told) = oneshot::channel();
    let (mut core, _door) = Core::new();
    core.add_plugin(&manifest, Rude(Some(tell)), String::new());
    let (stop, stopped) = oneshot::channel::<()>();
    let running = tokio::spawn(core.run(async {
        let _ = stopped.await;
    }));

    let answers = timeout(Duration::from_secs(60), told).await.unwrap().unwrap();
    for answer in answers {
        assert_eq!(answer["error"]["code"], -32601, "{answer}");
    }
    // Long enough for two looks at the fans, so anything that was passed on would be here.
    let mut shown = fans.picture();
    timeout(Duration::from_secs(60), shown.wait_for(Option::is_some)).await.unwrap().unwrap();
    sleep(Duration::from_millis(2500)).await;
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.first().map(String::as_str), Some("hello"));
    assert!(heard[1..].iter().all(|method| method == "fans.get"), "{heard:?}");

    stop.send(()).unwrap();
    let _ = timeout(Duration::from_secs(60), running).await;
}

/// The test above can only see what is connected today. Whoever first gives a part of the core the way to the guardian
/// has to come here, and show that nothing of a plugin's can take it.
#[test]
fn no_other_part_of_the_core_uses_the_link() {
    fn look(folder: &Path, users: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                look(&path, users);
            } else if !path.ends_with("guardian.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("guardian::") || text.contains("cs_ipc::guardian") {
                    users.push(path.display().to_string());
                }
            }
        }
    }
    let mut users = Vec::new();
    look(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut users);
    assert!(users.is_empty(), "{users:?}");
}
