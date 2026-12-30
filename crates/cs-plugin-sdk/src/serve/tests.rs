use std::time::Instant as RealInstant;

use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream, ReadHalf, WriteHalf};

use super::*;
use crate::prelude::{Device, Plugin, Result};

/// A lamp that takes ten seconds for every change.
struct Slow;

impl Plugin for Slow {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];
    async fn discover(&mut self, host: &Host) -> Result<()> {
        host.add(Device::light("1", "Slow lamp").model("s1")).await
    }
    async fn light(&mut self, _: &Host, device: &str, _: LightSet) -> Result<()> {
        tokio::time::sleep(Duration::from_secs(10)).await;
        if device == "1" { Ok(()) } else { Err(Error::Offline) }
    }
}

struct App {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    pipe: WriteHalf<DuplexStream>,
    plugin: tokio::task::JoinHandle<std::result::Result<(), Broken>>,
}

impl App {
    fn start(plugin: impl Plugin) -> Self {
        let (ours, theirs) = tokio::io::duplex(1024);
        let (reader, pipe) = tokio::io::split(ours);
        Self { lines: BufReader::new(reader).lines(), pipe, plugin: tokio::spawn(serve(plugin, theirs)) }
    }
    async fn says(&mut self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        self.pipe.write_all(format!("{message}\n").as_bytes()).await.unwrap();
    }
    async fn hears(&mut self) -> Value {
        serde_json::from_str(&self.lines.next_line().await.unwrap().unwrap()).unwrap()
    }
    async fn hello(&mut self, protocol: u32) -> Value {
        let params = json!({"protocol":protocol,"pluginId":"com.example.slow","dataDir":"x","settings":{}});
        self.says(json!({"id":1,"method":"initialize","params":params})).await;
        self.hears().await
    }
}

#[tokio::test(start_paused = true)]
async fn a_busy_plugin_still_answers_pings_and_stops_when_asked() {
    let mut app = App::start(Slow);
    assert_eq!(app.hello(1).await["result"]["capabilities"], json!(["light@1"]));
    let add = app.hears().await;
    assert_eq!((&add["method"], &add["params"]["model"]), (&json!("device.add"), &json!("s1")));
    app.says(json!({"id":add["id"],"result":{"device":"com.example.slow:1"}})).await;

    let args = json!({"device":"1","capability":"light@1","action":"set","args":{"on":true}});
    app.says(json!({"id":2,"method":"device.command","params":args})).await;
    app.says(json!({"id":3,"method":"ping"})).await;
    assert_eq!(app.hears().await["id"], 3, "the ping comes first");
    assert_eq!(app.hears().await["id"], 2);

    app.says(json!({"id":4,"method":"device.command","params":args})).await;
    app.says(json!({"id":5,"method":"shutdown"})).await;
    assert_eq!(app.hears().await["id"], 5);
    app.plugin.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn wrong_commands_get_an_error_and_the_plugin_goes_on() {
    let mut app = App::start(Slow);
    assert!(app.hello(2).await["error"]["message"].as_str().unwrap().contains("another version"));
    app.pipe.write_all(b"not json\n").await.unwrap();
    let args = |capability: &str, args: Value| json!({"device":"1","capability":capability,"action":"set","args":args});
    for (method, params) in [
        ("fan.set", json!({})),
        ("device.command", args("zones@1", json!({}))),
        ("device.command", args("light@1", json!({"brightness":0}))),
        ("device.command", args("light@1", json!({"color":"#FF0000","kelvin":3000}))),
    ] {
        app.says(json!({"id":7,"method":method,"params":params})).await;
        assert!(app.hears().await["error"]["code"].is_i64(), "{method} {params}");
    }
    drop(app.pipe);
    drop(app.lines);
    app.plugin.await.unwrap().unwrap();
}

/// The host counts 20 requests and 100 notifications in a second, and ends a plugin that doesn't stop.
#[tokio::test(start_paused = true)]
async fn the_kit_keeps_a_chatty_plugin_inside_the_limits() {
    let (lines, mut out) = mpsc::channel(1000);
    let host = Host::new(lines);
    let start = tokio::time::Instant::now();
    let real = RealInstant::now();
    let chat = tokio::spawn({
        let host = host.clone();
        async move {
            for i in 0..500 {
                host.log(LogLevel::Info, format!("{i}")).await;
            }
        }
    });
    let mut times = Vec::new();
    while times.len() < 500 {
        out.recv().await.unwrap();
        times.push(start.elapsed());
    }
    chat.await.unwrap();
    let most = times.iter().map(|t| times.iter().filter(|u| **u >= *t && **u < *t + Duration::from_secs(1)).count()).max();
    assert!(most.unwrap() <= 80, "{most:?} in one second");
    assert!(real.elapsed() < Duration::from_secs(5));
}
