//! A pretend plug, from the window's pipe through the real core and the plugin kit.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_core::core::Core;
use cs_core::plugins::SDK;
use cs_core::serve::serve;
use cs_ipc::core::{Ask, Health, Plug, Snapshot};
use cs_ipc::rpc::Message;
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

#[derive(Default)]
struct State {
    /// How often it was told to go off.
    told: usize,
    /// It doesn't answer the next time.
    broken: bool,
}

#[derive(Clone, Default)]
struct Pretend(Arc<Mutex<State>>);

impl Plugin for Pretend {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Switch];

    async fn discover(&mut self, host: &Host) -> Result<()> {
        host.add(Device::new("1", "Kettle plug", Self::CAPABILITIES)).await?;
        host.online("1").await;
        host.switch("1", &Switch::new(Some(true), Some(1800), None).unwrap()).await;
        Ok(())
    }

    async fn switch_off(&mut self, host: &Host, device: &str) -> Result<()> {
        let broken = {
            let mut state = self.0.lock().unwrap();
            state.told += 1;
            state.broken
        };
        if broken {
            return Err(Error::Offline);
        }
        host.switch(device, &Switch::new(Some(false), Some(0), None).unwrap()).await;
        Ok(())
    }
}

struct Task(JoinHandle<()>);
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Launcher for Pretend {
    type Pipe = DuplexStream;
    type Process = Task;
    async fn launch(&mut self) -> io::Result<(DuplexStream, Task)> {
        let (ours, theirs) = tokio::io::duplex(4096);
        let plugin = self.clone();
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

/// The window's side of the pipe, in raw lines, so that it can also say what no [`Ask`] can.
struct Window {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
    pipe: tokio::io::WriteHalf<DuplexStream>,
    newest: Snapshot,
}

impl Window {
    async fn hears(&mut self) -> Message {
        let line = timeout(Duration::from_secs(20), self.lines.next_line()).await.expect("the core says nothing");
        let message = Message::parse(&line.unwrap().unwrap()).unwrap();
        if let Message::Notification { params, .. } = &message {
            self.newest = serde_json::from_value(params.clone()).unwrap();
        }
        message
    }

    async fn says(&mut self, method: &str, params: Value) -> std::result::Result<Value, String> {
        let line = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        self.pipe.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        loop {
            if let Message::Reply { result, .. } = self.hears().await {
                return result.map_err(|error| error.message);
            }
        }
    }

    async fn until(&mut self, wanted: impl Fn(&Snapshot) -> bool) {
        while !wanted(&self.newest) {
            self.hears().await;
        }
    }
}

fn shows(snapshot: &Snapshot, on: bool) -> bool {
    snapshot.devices.first().is_some_and(|d| d.health == Health::Online && d.switch.is_some_and(|s| s.on == Some(on)))
}

#[tokio::test]
async fn a_plug_goes_off_once_and_nothing_turns_it_on() {
    let manifest = json!({
        "id": "com.example.plug", "name": "Plugs", "version": "0.1.0", "publisher": "Example",
        "sdk": "^0.1", "platforms": ["windows-x64"],
        "provides": { "capabilities": ["switch@1"] },
        "backend": { "run": "plug.exe" }
    });
    let manifest = Manifest::read(&manifest.to_string(), "com.example.plug", &SDK, Trust::Official).unwrap();
    let plug = Pretend::default();
    let (mut core, door) = Core::new();
    core.add_plugin(&manifest, plug.clone(), String::new());
    tokio::spawn(core.run(std::future::pending()));

    let (ours, theirs) = tokio::io::duplex(1 << 16);
    tokio::spawn(serve(theirs, door.clone()));
    let (reader, pipe) = tokio::io::split(ours);
    let mut window = Window { lines: BufReader::new(reader).lines(), pipe, newest: Snapshot::default() };
    window.says("hello", json!({ "protocol": 1 })).await.unwrap();
    window.until(|s| shows(s, true)).await;

    let device = "com.example.plug:1";
    for params in [json!({ "device": device, "on": true }), json!({ "on": true })] {
        assert!(window.says("switch.off", params.clone()).await.is_err(), "{params}");
    }
    assert!(window.says("switch.on", json!({ "device": device })).await.is_err());
    assert!(window.says("light.set", json!({ "device": device, "set": { "on": true } })).await.is_err());
    assert_eq!(plug.0.lock().unwrap().told, 0);

    plug.0.lock().unwrap().broken = true;
    let why = window.says("switch.off", json!({ "device": device })).await.unwrap_err();
    assert_eq!(why, "Kettle plug may still be on. The device didn't answer.");
    // The plug is found and reports again. A second try of the core's own would show in the count at the end.
    plug.0.lock().unwrap().broken = false;
    window.says("devices.find", json!({})).await.unwrap();

    door.ask(Ask::SwitchOff(Plug { device: device.parse().unwrap() })).await.unwrap();
    window.until(|s| shows(s, false)).await;
    assert_eq!(plug.0.lock().unwrap().told, 2);
}
