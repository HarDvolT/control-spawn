//! The OpenRGB plugin with the real core, and a pretend OpenRGB on a real connection. All devices are made up.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_ipc::core::{Health, Snapshot};
use cs_model::PartKind;
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Manifest, Trust};
use openrgb::OpenRgb;
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use tokio::time::timeout;

#[path = "../../../plugins/openrgb/tests/common/mod.rs"]
mod theirs;

#[derive(Default)]
struct State {
    devices: Vec<Vec<u8>>,
    /// The kinds of message it was sent.
    heard: Vec<u32>,
    talks: Option<TcpStream>,
}

#[derive(Clone, Default)]
struct Pretend(Arc<Mutex<State>>);

impl Pretend {
    fn listen(&self, listener: TcpListener) {
        let this = self.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                this.0.lock().unwrap().talks = Some(stream.try_clone().unwrap());
                // It ends when either side hangs up.
                let _ = this.talk(stream);
            }
        });
    }

    fn talk(&self, mut stream: TcpStream) -> io::Result<()> {
        loop {
            let mut head = [0; 16];
            stream.read_exact(&mut head)?;
            let field = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
            stream.read_exact(&mut vec![0; field(12) as usize])?;
            let mut state = self.0.lock().unwrap();
            state.heard.push(field(8));
            let answer = match field(8) {
                40 => theirs::speaks(6),
                0 => theirs::count(state.devices.len() as u32),
                1 => theirs::packet(field(4), 1, &state.devices[field(4) as usize]),
                _ => continue,
            };
            drop(state);
            // In two pieces, as it can happen on a real connection.
            let (start, end) = answer.split_at(answer.len() / 2);
            stream.write_all(start)?;
            std::thread::sleep(Duration::from_millis(5));
            stream.write_all(end)?;
        }
    }

    fn hangs_up(&self) {
        let talks = self.0.lock().unwrap().talks.take();
        talks.unwrap().shutdown(std::net::Shutdown::Both).unwrap();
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
        let plugin = OpenRgb::calling_again_after(Duration::from_millis(100));
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

async fn until(door: &Door, wanted: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
    let mut snapshots = door.snapshots();
    timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await.expect("too slow").unwrap().clone()
}

/// A place where nobody listens yet.
fn free_place() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
}

#[tokio::test]
async fn the_lights_are_found_and_never_changed() {
    let manifest = include_str!("../../../plugins/openrgb/plugin.json");
    let manifest = Manifest::read(manifest, "com.controlspawn.openrgb", &SDK, Trust::Official).unwrap();
    let place = free_place();
    let (mut core, door) = Core::new();
    core.find_openrgb_at(place);
    core.add_plugin(&manifest, InMemory, String::new());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let core = tokio::spawn(core.run(async { drop(stopped.await) }));

    let none = until(&door, |s| s.plugins.iter().any(|p| p.why.as_deref() == Some("OpenRGB isn't running on this PC."))).await;
    assert!(none.devices.is_empty());

    // It starts, with a board that has a sign and two connectors. Nobody said yet what hangs on the second one.
    let openrgb = Pretend::default();
    openrgb.0.lock().unwrap().devices = vec![theirs::board(&[theirs::DIRECT], 0, &[(2, 2, 2), (0, 120, 48), (0, 120, 0)])];
    openrgb.listen(TcpListener::bind(place).unwrap());
    let found = until(&door, |s| s.devices.first().is_some_and(|d| d.zones.is_some() && d.health == Health::Online)).await;
    let board = &found.devices[0];
    let zones = board.zones.as_ref().unwrap();
    assert_eq!((board.name.as_str(), board.model.as_deref(), zones.part), ("Pretend board", Some("Nobody"), PartKind::Board));
    assert_eq!(zones.zones().iter().map(|z| z.lights).collect::<Vec<_>>(), [2, 48, 0]);

    // It finds more, and says so by itself.
    {
        let mut state = openrgb.0.lock().unwrap();
        let another = theirs::board(&[theirs::DIRECT], 0, &[(8, 8, 8)]);
        state.devices.push(another);
        state.talks.as_mut().unwrap().write_all(&theirs::packet(0, 100, &[])).unwrap();
    }
    until(&door, |s| s.devices.len() == 2).await;

    // It is closed, and comes back.
    openrgb.hangs_up();
    let gone = until(&door, |s| s.devices.iter().all(|d| d.health == Health::Offline)).await;
    assert_eq!(gone.devices[0].reason.as_deref(), Some("OpenRGB isn't running on this PC."));
    until(&door, |s| s.devices.iter().all(|d| d.health == Health::Online)).await;

    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), core).await.expect("the core ends").unwrap();
    let mut heard = openrgb.0.lock().unwrap().heard.clone();
    heard.sort_unstable();
    heard.dedup();
    assert_eq!(heard, [0, 1, 40, 50], "only questions");
}
