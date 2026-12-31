//! The Logitech plugin with the real core and its guard, and a pretend mouse that speaks its language. The answers are
//! written from the documented layouts. **None were recorded from a real mouse.**
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::usb::{Line, Plugged, Usb};
use cs_ipc::core::{Device, Health, Snapshot};
use cs_model::{Battery, Pointer};
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::{Hid, Manifest, Trust};
use logitech::Logitech;
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use tokio::time::timeout;

#[derive(Default)]
struct State {
    plugged: bool,
    awake: bool,
    /// The second model number. The real one is C09B.
    model: [u8; 2],
    percent: u8,
    /// Messages that would change something.
    changes: usize,
    opened: usize,
}

#[derive(Clone, Default)]
struct Pretend(Arc<Mutex<State>>);

impl Usb for Pretend {
    fn plugged(&self, wanted: &[Hid]) -> io::Result<Vec<Plugged>> {
        let receiver = wanted.iter().find(|hid| hid.product.0 == 0xC54D).unwrap();
        Ok(self
            .0
            .lock()
            .unwrap()
            .plugged
            .then(|| Plugged { name: "receiver".into(), hid: receiver.clone() })
            .into_iter()
            .collect())
    }
    fn open(&self, _device: &Plugged) -> io::Result<Box<dyn Line>> {
        self.0.lock().unwrap().opened += 1;
        Ok(Box::new(Receiver { state: self.0.clone(), says: VecDeque::new() }))
    }
}

struct Receiver {
    state: Arc<Mutex<State>>,
    says: VecDeque<Vec<u8>>,
}

impl Line for Receiver {
    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        let (slot, place, call) = (message[1], message[2], message[3]);
        if slot != 1 || !state.awake {
            self.says.push_back(vec![0x10, slot, 0x8F, place, call, 9, 0]);
            return Ok(());
        }
        let answer: &[u8] = match (place, call >> 4) {
            (0, 0) => match u16::from_be_bytes([message[4], message[5]]) {
                0x0003 => &[2],
                0x1004 => &[6],
                0x2202 => &[9],
                0x8061 => &[13],
                _ => &[0],
            },
            (0, 1) => &[4, 2, message[6]],
            (2, 0) => &[3, 0x11, 0x22, 0x33, 0x44, 0, 0b1100, 0x40, 0xA9, state.model[0], state.model[1]],
            (6, 0) => &[0x0F, 0b11],
            (6, 1) => &[state.percent, 4, 0],
            (9, 1) => &[0, 5, 0b11],
            (9, 5) => &[0, 0x06, 0x40, 0x03, 0x20, 0x04, 0xB0, 0x03, 0x20, 2],
            (13, 2) => &[4],
            _ => {
                state.changes += 1;
                &[]
            }
        };
        let mut report = vec![0x11, slot, place, call];
        report.extend(answer);
        report.resize(20, 0);
        // A real one also says things that nobody asked for.
        self.says.extend([vec![0x11; 20], report]);
        Ok(())
    }
    fn next(&mut self, _within: Duration) -> io::Result<Option<Vec<u8>>> {
        Ok(self.says.pop_front())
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
        let plugin = Logitech::looking_every(Duration::from_millis(100));
        Ok((ours, Task(tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() }))))
    }
}

async fn until(door: &Door, wanted: impl Fn(&Device) -> bool) -> Device {
    let found = |s: &Snapshot| s.devices.first().filter(|d| wanted(d)).cloned();
    let mut snapshots = door.snapshots();
    let Ok(snapshot) = timeout(Duration::from_secs(20), snapshots.wait_for(|s| found(s).is_some())).await else {
        // What was there instead tells which step never came, and why.
        let last = door.snapshots().borrow().clone();
        panic!("too slow. Devices: {:?}. Plugins: {:?}", last.devices, last.plugins);
    };
    found(&snapshot.unwrap()).unwrap()
}

#[tokio::test]
async fn the_mouse_is_read_and_never_changed() {
    let usb = Pretend::default();
    let manifest = include_str!("../../../plugins/logitech/plugin.json");
    let manifest = Manifest::read(manifest, "com.controlspawn.logitech", &SDK, Trust::Official).unwrap();
    let (mut core, door) = Core::new();
    core.use_usb(Arc::new(usb.clone()));
    core.add_plugin(&manifest, InMemory, String::new());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let core = tokio::spawn(core.run(async { drop(stopped.await) }));

    // A receiver whose mouse sleeps: nothing to show yet.
    usb.0.lock().unwrap().plugged = true;
    while usb.0.lock().unwrap().opened == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(door.snapshots().borrow().devices.is_empty());

    // Another mouse is left alone, and the window can say so.
    let another = |state: &mut State| (state.awake, state.model) = (true, [0xC0, 0xA8]);
    another(&mut usb.0.lock().unwrap());
    let says = "A mouse answered, but not one this plugin knows (model 40A9 and C0A8).";
    let mut snapshots = door.snapshots();
    let told = snapshots.wait_for(|s| s.plugins[0].why.as_deref() == Some(says));
    assert!(timeout(Duration::from_secs(20), told).await.expect("too slow").unwrap().devices.is_empty());

    let ours = |state: &mut State| (state.model, state.percent) = ([0xC0, 0x9B], 87);
    ours(&mut usb.0.lock().unwrap());
    let mouse = until(&door, |d| d.health == Health::Online).await;
    assert_eq!((mouse.name.as_str(), mouse.id.local()), ("PRO X Superlight 2", "superlight-2"));
    assert_eq!(mouse.battery, Some(Battery::new(Some(87), Some(false)).unwrap()));
    assert_eq!(mouse.pointer, Some(Pointer::new(Some(1600), Some(2000)).unwrap()));

    // It goes to sleep, and the last reading stays.
    usb.0.lock().unwrap().awake = false;
    door.ask(cs_ipc::core::Ask::FindDevices {}).await.unwrap();
    let asleep = until(&door, |d| d.health == Health::Offline).await;
    assert_eq!(asleep.reason.as_deref(), Some("It's asleep or switched off. Move it to wake it up."));
    assert_eq!(asleep.battery, mouse.battery);

    usb.0.lock().unwrap().plugged = false;
    until(&door, |d| d.reason.as_deref() == Some("Its receiver isn't plugged in.")).await;

    let back = |state: &mut State| (state.plugged, state.awake, state.percent) = (true, true, 86);
    back(&mut usb.0.lock().unwrap());
    until(&door, |d| d.battery.and_then(|b| b.percent()) == Some(86)).await;
    assert_eq!(usb.0.lock().unwrap().changes, 0);

    stop.send(()).unwrap();
    timeout(Duration::from_secs(5), core).await.unwrap().unwrap();
}
