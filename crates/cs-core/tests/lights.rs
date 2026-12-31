//! The OpenRGB plugin with the real core, and a pretend OpenRGB on a real connection. All devices are made up.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cs_core::core::{Core, Door};
use cs_core::plugins::SDK;
use cs_core::saving::KEEPS;
use cs_core::service::{Again, HIDDEN, No, Program, check_in_tests};
use cs_core::store::{Store, Vault};
use cs_core::words::Words;
use cs_ipc::core::{Ask, ConnectorLights, EveryPart, Health, LightPart, LightsLook, PartLook, Snapshot, Tried};
use cs_model::{PartKind, Rgb};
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
    /// What becomes of a device that is told to take our colours. The others stay as they are.
    switched: BTreeMap<u32, Vec<u8>>,
    /// The kinds of message it was sent.
    heard: Vec<u32>,
    /// Colours: when, for which device, and the first light.
    colours: Vec<(Instant, u32, [u8; 3])>,
    talks: Option<TcpStream>,
    /// Each time it was told how many lights hang on a connector: device, zone and number.
    resizes: Vec<(u32, u32, u32)>,
    /// What the device looks like after that. None: it says no, without a word, as OpenRGB does.
    resized: Option<Vec<u8>>,
    /// How long that takes, and what is on its way.
    resizes_in: Duration,
    resizing: Option<(Instant, u32, Vec<u8>)>,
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
            let mut data = vec![0; field(12) as usize];
            stream.read_exact(&mut data)?;
            let mut state = self.0.lock().unwrap();
            state.heard.push(field(8));
            if field(8) == 1000 {
                let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                let (device, resize) = (field(4), (number(0), number(4)));
                state.resizes.push((device, resize.0, resize.1));
                state.resizing = state.resized.clone().map(|after| (Instant::now() + state.resizes_in, device, after));
            }
            if let Some((_, device, after)) = state.resizing.take_if(|(at, ..)| *at <= Instant::now()) {
                state.devices[device as usize] = after;
            }
            let light = match field(8) {
                1050 => data.get(6..9),
                1051 => data.get(10..13),
                _ => None,
            };
            if let Some(light) = light {
                state.colours.push((Instant::now(), field(4), light.try_into().unwrap()));
            }
            if field(8) == 1100
                && let Some(device) = state.switched.remove(&field(4))
            {
                state.devices[field(4) as usize] = device;
            }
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
    if let Ok(found) = timeout(Duration::from_secs(20), snapshots.wait_for(|s| wanted(s))).await {
        return found.unwrap().clone();
    }
    // On one line, and what differs between the steps first: a long report gets cut off.
    let last = snapshots.borrow();
    let connectors = last.lights.as_ref().map(|lights| &lights.connectors);
    panic!("too slow. Connectors: {connectors:?}. Plugins: {:?}. Devices: {:?}", last.plugins, last.devices);
}

fn manifest() -> Manifest {
    let manifest = include_str!("../../../plugins/openrgb/plugin.json");
    Manifest::read(manifest, "com.controlspawn.openrgb", &SDK, Trust::Official).unwrap()
}

/// A place where nobody listens yet.
fn free_place() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
}

/// The core looks for OpenRGB here, and takes this test for it. The real check would refuse a test.
fn pretend_at(core: &mut Core, place: SocketAddr) {
    core.find_openrgb_at(place);
    core.colour_memory_too();
    check_in_tests(place, |_| Ok((Program::Proven, Box::new(|_: SocketAddr| Ok(())))));
}

#[tokio::test]
async fn the_lights_are_found_and_left_alone() {
    let (manifest, place) = (manifest(), free_place());
    let (mut core, door) = Core::new();
    pretend_at(&mut core, place);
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

/// The real check, all the way through. This test listens, and it lies in a folder that whoever built it may change.
#[cfg(windows)]
#[tokio::test]
async fn a_program_that_anyone_could_change_gets_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let (mut core, door) = Core::new();
    core.find_openrgb_at(listener.local_addr().unwrap());
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    let advice = r"Install OpenRGB in C:\Program Files.";
    let told = |s: &Snapshot| s.plugins.iter().any(|p| p.why.as_deref().is_some_and(|why| why.starts_with(advice)));
    assert!(until(&door, told).await.devices.is_empty());
    core.abort();
    assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock, "nobody connected");
}

/// A board with a sign and two connectors, two sticks of memory and a graphics card, about as many lights as a real PC.
fn whole_pc() -> Pretend {
    let of_kind = |kind: u8, zones: &[(u32, u32, u32)]| {
        let mut device = theirs::board(&[theirs::DIRECT], 0, zones);
        // The kind comes after the length.
        device[4] = kind;
        device
    };
    let memory = of_kind(1, &[(10, 10, 10)]);
    let board = of_kind(0, &[(2, 2, 2), (0, 120, 48), (0, 120, 36)]);
    let openrgb = Pretend::default();
    openrgb.0.lock().unwrap().devices = vec![board, memory.clone(), memory, of_kind(2, &[(4, 4, 4), (8, 8, 8)])];
    openrgb
}

fn look(effect: &str, color: Rgb) -> Ask {
    Ask::SetLights { on: true, look: LightsLook { effect: effect.into(), color, ..LightsLook::default() } }
}

#[tokio::test]
async fn colours_reach_every_device_and_stop_for_today_s_app() {
    let openrgb = whole_pc();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let others = Arc::new(Mutex::new(Some("Somebody else has them.")));
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    let theirs = others.clone();
    core.ask_who_lights(Box::new(move || theirs.lock().unwrap().map(str::to_owned)));
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    until(&door, |s| s.devices.len() == 4 && s.devices.iter().all(|d| d.zones.is_some() && d.health == Health::Online)).await;

    let count = || openrgb.0.lock().unwrap().colours.len();
    let last = |device: u32| openrgb.0.lock().unwrap().colours.iter().rfind(|c| c.1 == device).map(|c| c.2);
    let shows = |wanted: Option<[u8; 3]>| async move {
        let until = Instant::now() + Duration::from_secs(20);
        while !(0..4).all(|device| last(device) == wanted) {
            assert!(Instant::now() < until, "{:?}", (0..4).map(last).collect::<Vec<_>>());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };

    // Not while somebody else sets them.
    door.ask(look("Static", Rgb { r: 200, g: 40, b: 30 })).await.unwrap();
    let waits = until(&door, |s| s.lights.as_ref().is_some_and(|l| l.waits.is_some())).await;
    assert_eq!(waits.lights.as_ref().unwrap().waits.as_deref(), Some("Somebody else has them."));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(count(), 0);

    // They stop, and it starts by itself.
    *others.lock().unwrap() = None;
    shows(Some([200, 40, 30])).await;
    door.ask(look("Static", Rgb { r: 30, g: 40, b: 200 })).await.unwrap();
    shows(Some([30, 40, 200])).await;
    let refused = door.ask(look("Music", Rgb { r: 0, g: 0, b: 0 })).await.unwrap_err();
    assert!(refused.message.contains("can't read yet"), "{refused}");

    // OpenRGB starts again, and has forgotten everything.
    openrgb.0.lock().unwrap().colours.clear();
    openrgb.hangs_up();
    shows(Some([30, 40, 200])).await;

    // Turned off, nothing more comes.
    door.ask(Ask::SetLights { on: false, look: LightsLook::default() }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = count();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(count(), before);
    core.abort();

    let state = openrgb.0.lock().unwrap();
    let heard: std::collections::BTreeSet<u32> = state.heard.iter().copied().collect();
    assert_eq!(heard, [0, 1, 40, 50, 1050, 1051, 1100].into(), "1051 is the card, one zone at a time");
}

/// A mouse on the list of devices that may save without saying so. It has a connector too, to show that nobody is asked
/// about it.
#[tokio::test]
async fn a_device_on_the_list_is_shown_and_gets_nothing() {
    let openrgb = whole_pc();
    let mouse = theirs::board(&[theirs::DIRECT], 0, &[(3, 3, 3), (0, 120, 0)]);
    let mouse = theirs::called(&mouse, 6, "Logitech", "Logitech Wireless Lightspeed Device");
    openrgb.0.lock().unwrap().devices.push(mouse);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    let found = until(&door, |s| s.devices.len() == 5 && s.devices.iter().all(|d| d.health != Health::Unknown)).await;
    let kept: Vec<_> = found.devices.iter().filter(|d| d.health == Health::Unsupported).collect();
    assert_eq!(kept.len(), 1, "{:#?}", found.devices);
    assert_eq!(kept[0].reason.as_deref(), Some(KEEPS));
    assert_eq!(kept[0].zones.as_ref().map(|zones| zones.part), Some(PartKind::Mouse), "it is shown with its lights");

    door.ask(look("Static", Rgb { r: 200, g: 40, b: 30 })).await.unwrap();
    first_lights(&openrgb, [[200, 40, 30]; 4]).await;
    let connector = ConnectorLights { device: kept[0].id.clone(), zone: 1, lights: 30 };
    door.ask(Ask::SetConnector(connector)).await.unwrap_err();
    // Long enough for the next colours.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    core.abort();
    let state = openrgb.0.lock().unwrap();
    assert!(state.colours.iter().all(|colour| colour.1 != 4), "no colour for it");
    assert_eq!(state.heard.iter().filter(|kind| **kind == 1100).count(), 4, "only the others take our colours");
    assert!(state.resizes.is_empty());
}

/// The user searches again in OpenRGB: the devices have other numbers, one is gone, and one is in a mode that saves.
#[tokio::test]
async fn a_changed_list_is_read_before_the_next_colour() {
    let openrgb = whole_pc();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    door.ask(look("Static", Rgb { r: 200, g: 40, b: 30 })).await.unwrap();
    first_lights(&openrgb, [[200, 40, 30]; 4]).await;
    // Colours that stay are sent again every 2 seconds, so nothing is on its way now.
    tokio::time::sleep(Duration::from_millis(300)).await;
    {
        let mut state = openrgb.0.lock().unwrap();
        let mut card = state.devices.pop().unwrap();
        card[4] = 2;
        let [memory, switched] = [0, 1].map(|active| {
            let mut memory = theirs::board(&[("Static", theirs::SAVES), theirs::DIRECT], active, &[(10, 10, 10)]);
            memory[4] = 1;
            memory
        });
        state.devices = vec![card, memory];
        state.switched.insert(1, switched);
        (state.heard, state.colours) = (Vec::new(), Vec::new());
        state.talks.as_mut().unwrap().write_all(&theirs::packet(0, 100, &[])).unwrap();
    }
    door.ask(look("Static", Rgb { r: 30, g: 40, b: 200 })).await.unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    let shown = || openrgb.0.lock().unwrap().colours.iter().map(|c| (c.1, c.2)).collect::<Vec<_>>();
    while ![0, 1].iter().all(|device| shown().contains(&(*device, [30, 40, 200]))) {
        assert!(Instant::now() < until, "{:?}", shown());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    core.abort();
    let heard = openrgb.0.lock().unwrap().heard.clone();
    assert_eq!(heard[..3], [0, 1, 1], "the new list comes first: {heard:?}");
    // The memory twice: with its first colours it is told again.
    assert_eq!(heard.iter().filter(|kind| **kind == 1100).count(), 3, "each one is told again: {heard:?}");
    let told = heard.windows(2).position(|pair| pair == [1100, 1]).expect("it says itself that it switched");
    assert!(heard[told + 2..].contains(&1050));
}

/// Somebody picks a mode in OpenRGB's own window while an effect runs. OpenRGB doesn't say so.
#[tokio::test]
async fn a_device_that_starts_to_save_gets_no_more_colours() {
    let board = |active| theirs::board(&[theirs::DIRECT, ("Static", theirs::SAVES)], active, &[(48, 48, 48)]);
    let openrgb = Pretend::default();
    openrgb.0.lock().unwrap().devices = vec![board(0)];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    door.ask(look("RainbowWave", Rgb { r: 0, g: 0, b: 0 })).await.unwrap();
    let colours = || openrgb.0.lock().unwrap().colours.len();
    let more = async |than: usize| {
        let until = Instant::now() + Duration::from_secs(20);
        while colours() <= than {
            assert!(Instant::now() < until, "{:?}", openrgb.0.lock().unwrap().heard);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    // Long enough for a first look in between, which stops nothing.
    more(150).await;

    openrgb.0.lock().unwrap().devices = vec![board(1)];
    // The device is looked at every 2 seconds. That gap is known.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let before = colours();
    openrgb.0.lock().unwrap().heard.clear();
    tokio::time::sleep(Duration::from_secs(2)).await;
    // It is asked to leave that mode, and says each time that it didn't. The waits between the tries grow, so the next
    // one may come later than this.
    eventually("asked to leave that mode", || openrgb.0.lock().unwrap().heard.contains(&1100)).await;
    assert_eq!(colours(), before);
    let heard = openrgb.0.lock().unwrap().heard.clone();
    assert!(heard.contains(&1100) && heard.iter().all(|kind| [1, 1100].contains(kind)), "{heard:?}");

    openrgb.0.lock().unwrap().switched.insert(0, board(0));
    more(before + 10).await;
    core.abort();
}

/// The core refuses to switch a device whose description is old, and a refusal ends the connection. All devices would
/// be set up again, and lights can flash.
#[tokio::test]
async fn one_device_that_saves_does_not_cost_the_others_their_connection() {
    let saving = |active| theirs::board(&[theirs::DIRECT, ("Static", theirs::SAVES)], active, &[(8, 8, 8)]);
    let openrgb = Pretend::default();
    {
        let mut state = openrgb.0.lock().unwrap();
        // The first one leaves the mode when it is told to, the second never does, and the third has no such mode.
        state.devices = vec![saving(1), saving(1), theirs::board(&[theirs::DIRECT], 0, &[(48, 48, 48)])];
        state.switched.insert(0, saving(0));
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    until(&door, |s| s.devices.len() == 3 && s.devices.iter().all(|d| d.health == Health::Online)).await;
    // Longer than a description counts.
    tokio::time::sleep(Duration::from_millis(5500)).await;
    door.ask(look("RainbowWave", Rgb { r: 0, g: 0, b: 0 })).await.unwrap();
    // The waits of the second one get longer than that too.
    tokio::time::sleep(Duration::from_secs(20)).await;
    core.abort();
    let state = openrgb.0.lock().unwrap();
    let coloured: Vec<_> = (0..3).map(|device| state.colours.iter().any(|c| c.1 == device)).collect();
    assert_eq!(coloured, [true, false, true]);
    assert_eq!(state.heard.iter().filter(|kind| **kind == 50).count(), 1, "one connection for all of it");
    assert!(state.heard.iter().filter(|kind| **kind == 1100).count() >= 5, "the second one is asked again and again");
}

#[tokio::test]
async fn a_hidden_openrgb_is_only_asked_until_it_is_shown() {
    static SHOWN: AtomicBool = AtomicBool::new(false);
    let openrgb = whole_pc();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let place = listener.local_addr().unwrap();
    let (mut core, door) = Core::new();
    core.find_openrgb_at(place);
    core.colour_memory_too();
    check_in_tests(place, |_| {
        let program = if SHOWN.load(Ordering::Relaxed) { Program::Proven } else { Program::Hidden };
        let again: Again = Box::new(|_: SocketAddr| Ok(()));
        Ok((program, again))
    });
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));

    // The lights are switched on: the devices are all there, and the core says why they keep their colours.
    door.ask(look("Static", Rgb { r: 200, g: 40, b: 30 })).await.unwrap();
    let all_here = |s: &Snapshot| s.devices.len() == 4 && s.devices.iter().all(|d| d.health == Health::Online);
    let waits = |s: &Snapshot| s.lights.as_ref().and_then(|l| l.waits.clone());
    until(&door, |s| all_here(s) && waits(s).as_deref() == Some(HIDDEN)).await;
    // A look of its own for one part doesn't get through either.
    let own = LightsLook { color: Rgb { r: 0, g: 200, b: 0 }, ..LightsLook::default() };
    door.ask(Ask::SetPart(PartLook { part: LightPart::Board, look: Some(own) })).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    {
        let mut state = openrgb.0.lock().unwrap();
        assert!(state.heard.iter().all(|kind| [0, 1, 40, 50].contains(kind)), "only questions: {:?}", state.heard);
        state.heard.clear();
    }

    // The core looks again by itself, and the plugin comes back by itself.
    SHOWN.store(true, Ordering::Relaxed);
    let until_colours = Instant::now() + Duration::from_secs(30);
    while openrgb.0.lock().unwrap().colours.is_empty() {
        assert!(Instant::now() < until_colours, "no colour arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    until(&door, |s| waits(s).is_none()).await;
    core.abort();

    let heard = openrgb.0.lock().unwrap().heard.clone();
    let first_write = heard.iter().position(|kind| [1050, 1051, 1100].contains(kind)).unwrap();
    let before = &heard[..first_write];
    assert!(before.contains(&40), "a new connection: {before:?}");
    assert_eq!(before.iter().filter(|kind| **kind == 1).count(), 4, "every device is described again: {before:?}");
}

/// No secret is kept here.
struct NoVault;

impl Vault for NoVault {
    fn seal(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn open(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// A core with a store, and a pretend OpenRGB of its own.
fn kept_core(folder: &std::path::Path) -> (Pretend, Door, tokio::sync::oneshot::Sender<()>, JoinHandle<()>) {
    let openrgb = whole_pc();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    let place = listener.local_addr().unwrap();
    core.find_openrgb_at(place);
    core.colour_memory_too();
    check_in_tests(place, |_| Ok((Program::Proven, Box::new(|_: SocketAddr| Ok(())))));
    openrgb.listen(listener);
    core.use_store(Store::new(folder.to_owned(), NoVault));
    core.add_plugin(&manifest(), InMemory, String::new());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    (openrgb, door, stop, tokio::spawn(core.run(async { drop(stopped.await) })))
}

/// Waits until the first light of each device has its colour: board, two sticks of memory, card.
async fn first_lights(openrgb: &Pretend, wanted: [[u8; 3]; 4]) {
    let last = |device: u32| openrgb.0.lock().unwrap().colours.iter().rfind(|c| c.1 == device).map(|c| c.2);
    let until = Instant::now() + Duration::from_secs(20);
    while !(0..4).all(|device| last(device) == Some(wanted[device as usize])) {
        assert!(Instant::now() < until, "{:?}", (0..4).map(last).collect::<Vec<_>>());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn parts_keep_their_own_look_over_a_restart() {
    const RED: [u8; 3] = [200, 0, 0];
    const GREEN: [u8; 3] = [0, 200, 0];
    const BLUE: [u8; 3] = [0, 0, 200];
    let folder = std::env::temp_dir().join(format!("cs looks {}", std::process::id()));
    let solid = |[r, g, b]: [u8; 3]| LightsLook { color: Rgb { r, g, b }, ..LightsLook::default() };
    let part = |part, color| Ask::SetPart(PartLook { part, look: Some(solid(color)) });

    let (openrgb, door, stop, core) = kept_core(&folder);
    until(&door, |s| s.lights.as_ref().is_some_and(|l| l.parts.len() == 6)).await;
    door.ask(Ask::SetLights { on: true, look: solid(RED) }).await.unwrap();
    // The board's first light is its own sign.
    door.ask(part(LightPart::Board, GREEN)).await.unwrap();
    door.ask(part(LightPart::Memory, BLUE)).await.unwrap();
    first_lights(&openrgb, [GREEN, BLUE, BLUE, RED]).await;
    let music = LightsLook { effect: "Music".into(), ..LightsLook::default() };
    door.ask(Ask::SetPart(PartLook { part: LightPart::Memory, look: Some(music) })).await.unwrap_err();
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), core).await.expect("the core ends").unwrap();

    let (openrgb, door, stop, core) = kept_core(&folder);
    first_lights(&openrgb, [GREEN, BLUE, BLUE, RED]).await;
    door.ask(Ask::SetPart(PartLook { part: LightPart::Memory, look: None })).await.unwrap();
    first_lights(&openrgb, [GREEN, RED, RED, RED]).await;
    door.ask(Ask::SetEveryPart(EveryPart { look: solid(BLUE) })).await.unwrap();
    first_lights(&openrgb, [BLUE; 4]).await;
    let all = until(&door, |s| s.lights.as_ref().is_some_and(|l| l.own.is_empty())).await;
    assert!(all.lights.as_ref().unwrap().on);
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), core).await.expect("the core ends").unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

/// A board with a sign, a connector with fans, and one that nobody said anything about yet or that has this many.
fn open_board(second: u32) -> Vec<u8> {
    theirs::board(&[theirs::DIRECT], 0, &[(2, 2, 2), (0, 120, 48), (0, 120, second)])
}

/// What the window is told about the free connector: the number that was typed in, and how far it got.
fn connector(snapshot: &Snapshot) -> Option<Option<(u16, Tried)>> {
    let lights = snapshot.lights.as_ref()?;
    let found = lights.connectors.iter().find(|connector| connector.zone == 2)?;
    Some(found.asked.map(|asked| (asked.lights, asked.state)))
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_connector_is_told_once_and_again_only_to_an_openrgb_that_forgot() {
    let folder = std::env::temp_dir().join(format!("cs connector {}", std::process::id()));
    let start = |openrgb: &Pretend| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (mut core, door) = Core::new();
        pretend_at(&mut core, listener.local_addr().unwrap());
        openrgb.listen(listener);
        core.use_store(Store::new(folder.clone(), NoVault));
        core.add_plugin(&manifest(), InMemory, String::new());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        (door, stop, tokio::spawn(core.run(async { drop(stopped.await) })))
    };
    let openrgb = Pretend::default();
    openrgb.0.lock().unwrap().devices = vec![open_board(0)];
    openrgb.0.lock().unwrap().resized = Some(open_board(30));
    let told = || openrgb.0.lock().unwrap().resizes.clone();
    let greeted = || openrgb.0.lock().unwrap().heard.iter().filter(|kind| **kind == 40).count();

    let (door, stop, core) = start(&openrgb);
    let found = until(&door, |s| connector(s) == Some(None)).await;
    let device = found.devices[0].id.clone();
    let say = |zone, lights| Ask::SetConnector(ConnectorLights { device: device.clone(), zone, lights });
    assert!(door.ask(say(2, 121)).await.unwrap_err().message.contains("120"));
    door.ask(say(0, 2)).await.unwrap_err();
    door.ask(say(3, 2)).await.unwrap_err();

    // While the core leaves the lights alone, the number waits.
    door.ask(say(2, 30)).await.unwrap();
    until(&door, |s| connector(s) == Some(Some((30, Tried::Waiting)))).await;
    assert!(told().is_empty());
    door.ask(look("Static", Rgb { r: 200, g: 40, b: 30 })).await.unwrap();
    let taken = until(&door, |s| connector(s) == Some(Some((30, Tried::Taken)))).await;
    assert_eq!(taken.devices[0].zones.as_ref().unwrap().zones()[2].lights, 30);
    assert_eq!(told(), [(0, 2, 30)]);

    // It starts anew and has forgotten: once more.
    openrgb.0.lock().unwrap().devices = vec![open_board(0)];
    openrgb.hangs_up();
    eventually("told again", || told().len() == 2).await;
    until(&door, |s| connector(s) == Some(Some((30, Tried::Taken)))).await;

    // It needs a while, and says nothing meanwhile.
    openrgb.0.lock().unwrap().resizes_in = Duration::from_secs(3);
    openrgb.0.lock().unwrap().resized = Some(open_board(24));
    door.ask(say(2, 24)).await.unwrap();
    until(&door, |s| connector(s) == Some(Some((24, Tried::Taken)))).await;
    assert_eq!(told(), [(0, 2, 30), (0, 2, 30), (0, 2, 24)]);
    // The colours come again, for all the lights it has now.
    let coloured = openrgb.0.lock().unwrap().colours.len();
    eventually("coloured again", || openrgb.0.lock().unwrap().colours.len() > coloured).await;

    // Its list changes at the same moment, so the message is held back and goes out after the new list.
    {
        let mut state = openrgb.0.lock().unwrap();
        (state.resizes_in, state.resized) = (Duration::ZERO, Some(open_board(30)));
        state.talks.as_mut().unwrap().write_all(&theirs::packet(0, 100, &[])).unwrap();
    }
    door.ask(say(2, 30)).await.unwrap();
    // Apart from the wait below, so that a failure says whether the message got out at all.
    eventually("the held message never reached OpenRGB", || told().len() > 3).await;
    until(&door, |s| connector(s) == Some(Some((30, Tried::Taken)))).await;
    assert_eq!(told()[3..], [(0, 2, 30)]);

    // Now it says no.
    openrgb.0.lock().unwrap().resized = None;
    door.ask(say(2, 36)).await.unwrap();
    until(&door, |s| connector(s) == Some(Some((36, Tried::Refused)))).await;
    assert_eq!(told()[4..], [(0, 2, 36)]);

    // Not after a new start of OpenRGB, and not after one of the core.
    let before = greeted();
    openrgb.0.lock().unwrap().devices = vec![open_board(0)];
    openrgb.hangs_up();
    eventually("called again", || greeted() > before).await;
    until(&door, |s| s.devices[0].health == Health::Online && s.devices[0].zones.as_ref().unwrap().lights() == 50).await;
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), core).await.expect("the core ends").unwrap();
    let (door, stop, core) = start(&openrgb);
    until(&door, |s| connector(s) == Some(Some((36, Tried::Refused)))).await;
    // Long enough for a try to show, if there were one.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(told().len(), 5);
    stop.send(()).unwrap();
    timeout(Duration::from_secs(10), core).await.expect("the core ends").unwrap();
    std::fs::remove_dir_all(folder).unwrap();
}

/// How steady an effect arrives. The limits are wide, because a shared machine is no gaming PC: they only catch something
/// that is really wrong. The numbers themselves are printed, and in CI they are a note on the run.
async fn measure(name: &str, launcher: impl Launcher + 'static) {
    const LONG: Duration = Duration::from_secs(5);
    let openrgb = whole_pc();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), launcher, std::env::temp_dir().display().to_string());
    let core = tokio::spawn(core.run(std::future::pending()));
    until(&door, |s| s.devices.len() == 4 && s.devices.iter().all(|d| d.zones.is_some() && d.health == Health::Online)).await;
    door.ask(look("RainbowWave", Rgb { r: 0, g: 0, b: 0 })).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let from = Instant::now();
    tokio::time::sleep(LONG).await;
    core.abort();
    let state = openrgb.0.lock().unwrap();
    for (device, what, least) in [(0, "board", 30.0), (1, "memory", 15.0), (3, "graphics card", 1.0)] {
        let times: Vec<_> = state.colours.iter().filter(|c| c.1 == device && c.0 >= from).map(|c| c.0).collect();
        let mut gaps: Vec<_> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
        gaps.sort_unstable();
        let rate = times.len() as f64 / LONG.as_secs_f64();
        let at = |part: usize| {
            gaps.get(gaps.len().saturating_sub(1) * part / 100).copied().unwrap_or_default().as_micros() as f64 / 1000.0
        };
        // A low rate with short gaps means that frames began late or ended early. This says which.
        let after = |time: Option<&Instant>| time.map_or(0, |time| time.duration_since(from).as_millis());
        println!(
            "::notice title=Lights, {name}::{what}: {rate:.1} frames a second, gaps {:.1} ms in the middle, {:.1} ms for 99 of 100, {:.1} ms at most, first after {} ms, last after {} ms",
            at(50),
            at(99),
            at(100),
            after(times.first()),
            after(times.last())
        );
        assert!(rate >= least, "{what} got only {rate:.1} frames a second");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_effect_arrives_steadily() {
    measure("plugin in this process", InMemory).await;
}

/// The real program in its real box.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_effect_arrives_steadily_from_the_box() {
    // Cargo puts programs in target\debug, and this test somewhere below it.
    let test = std::env::current_exe().unwrap();
    let program = test.ancestors().map(|folder| folder.join("openrgb.exe")).find(|program| program.exists());
    let program = program.expect("openrgb.exe isn't built. Run `cargo build -p openrgb` with the same options");
    let root = std::env::temp_dir().join(format!("cs lights {}", std::process::id()));
    let folder = root.join("com.controlspawn.openrgb");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(program, folder.join("openrgb.exe")).unwrap();
    let as_it_is = std::sync::Arc::new(|line: &str| line.to_owned());
    let boxed = cs_win::Boxed::new(&manifest(), &folder, &root.join("log.txt"), as_it_is).unwrap();
    measure("plugin in its box", boxed).await;
}

/// OpenRGB opens its door before it looks for lights. While it looks, it says how far it is and names one part after the
/// other.
#[tokio::test]
async fn an_openrgb_that_still_looks_for_lights_is_read_again() {
    let openrgb = Pretend::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    let asked = |kind| openrgb.0.lock().unwrap().heard.contains(&kind);
    eventually("it asks how many there are", || asked(0)).await;
    let parts = whole_pc().0.lock().unwrap().devices.clone();
    for part in parts {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut state = openrgb.0.lock().unwrap();
        state.devices.push(part);
        let news =
            [101, 102, 102, 100, 102, 103].map(|kind| theirs::packet(0, kind, &[0; 12][..if kind == 102 { 12 } else { 0 }]));
        state.talks.as_mut().unwrap().write_all(&news.concat()).unwrap();
    }
    let began = Instant::now();
    until(&door, |s| s.devices.iter().filter(|d| d.zones.is_some() && d.health == Health::Online).count() == 4).await;
    println!("all four after {:?}", began.elapsed());
    core.abort();
}

/// The parts appear and OpenRGB never says that its list changed. So the plugin asks by itself while it has none.
#[tokio::test]
async fn lights_that_appear_without_a_word_are_found_and_written_down() {
    let file = std::env::temp_dir().join(format!("cs words {}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let openrgb = Pretend::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut core, door) = Core::new();
    pretend_at(&mut core, listener.local_addr().unwrap());
    openrgb.listen(listener);
    core.keep_words(Words::into_file(file.clone()));
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    let none = "OpenRGB is running, but it found no lights.";
    until(&door, |s| s.plugins.iter().any(|p| p.why.as_deref() == Some(none))).await;

    let parts = whole_pc().0.lock().unwrap().devices.clone();
    openrgb.0.lock().unwrap().devices = parts;
    until(&door, |s| s.devices.iter().filter(|d| d.zones.is_some() && d.health == Health::Online).count() == 4).await;

    // With parts there, it stops asking.
    let counted = || openrgb.0.lock().unwrap().heard.iter().filter(|kind| **kind == 0).count();
    let before = counted();
    tokio::time::sleep(Duration::from_secs(7)).await;
    assert_eq!(counted(), before);

    let words = || std::fs::read_to_string(&file).unwrap_or_default();
    eventually("written down", || words().contains("has told of: 4.")).await;
    core.abort();
    let words = words();
    for wanted in ["The core ", "proven to be OpenRGB", "The OpenRGB plugin started.", none] {
        assert!(words.contains(wanted), "{wanted} isn't in {words}");
    }
    assert!(!words.contains("Pretend board") && !words.contains("127.0.0.1"), "{words}");
    let _ = std::fs::remove_file(&file);
}

#[tokio::test]
async fn why_there_is_no_connection_is_written_down_without_a_user_s_name() {
    let file = std::env::temp_dir().join(format!("cs refusal {}.txt", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let place = free_place();
    let (mut core, _door) = Core::new();
    core.find_openrgb_at(place);
    check_in_tests(place, |_| Err(No::Because(r"Close it. It is C:\Users\somebody-made-up\tool.exe".into())));
    core.keep_words(Words::into_file(file.clone()));
    core.add_plugin(&manifest(), InMemory, String::new());
    let core = tokio::spawn(core.run(std::future::pending()));
    let words = || std::fs::read_to_string(&file).unwrap_or_default();
    eventually("written down", || words().contains(r"No connection: Close it. It is C:\Users\...\tool.exe")).await;
    core.abort();
    assert!(!words().contains("somebody-made-up"), "{}", words());
    let _ = std::fs::remove_file(&file);
}
