//! The whole way: the plugin host, the plugin, and pretend lights on this PC's loopback addresses. No real light.
//! Each test has addresses of its own, 127.0.N.x, so they can run at the same time. The real program is never started:
//! it would search the network.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::{Allowed, Event};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_plugin_sdk::prelude::*;
use lifx::Lifx;
use serde_json::{Map, Value, json};
use tokio::io::DuplexStream;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// The plugin's "second" in these tests.
const TICK: Duration = Duration::from_millis(100);

// The message types a pretend light hears and says, from LIFX's documentation.
const GET_SERVICE: u16 = 2;
const STATE_SERVICE: u16 = 3;
const GET_VERSION: u16 = 32;
const STATE_VERSION: u16 = 33;
const ACKNOWLEDGEMENT: u16 = 45;
const GET_COLOR: u16 = 101;
const SET_COLOR: u16 = 102;
const LIGHT_STATE: u16 = 107;
const SET_LIGHT_POWER: u16 = 117;
const STATE_UNHANDLED: u16 = 223;
const GET_COLOR_ZONES: u16 = 502;
const STATE_MULTI_ZONE: u16 = 506;
const GET_DEVICE_CHAIN: u16 = 701;
const STATE_DEVICE_CHAIN: u16 = 702;

fn manifest() -> Manifest {
    let sdk = semver::Version::new(0, 1, 0);
    Manifest::read(include_str!("../plugin.json"), "com.controlspawn.lifx", &sdk, Trust::Official).unwrap()
}

fn serial(number: u8) -> [u8; 6] {
    [2, 0, 0, 0, 0, number]
}

/// The id the app knows light `number` by.
fn id(number: u8) -> String {
    format!("0200000000{number:02x}")
}

fn kind_of(packet: &[u8]) -> u16 {
    u16::from_le_bytes([packet[32], packet[33]])
}

/// An answer to `question`, from the light with this serial number.
fn reply(question: &[u8], serial: [u8; 6], kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut packet = ((36 + payload.len()) as u16).to_le_bytes().to_vec();
    packet.extend(0x1400u16.to_le_bytes());
    packet.extend(&question[4..8]); // source
    packet.extend(serial);
    packet.extend([0; 2 + 6 + 1]);
    packet.push(question[23]); // sequence
    packet.extend([0; 8]);
    packet.extend(kind.to_le_bytes());
    packet.extend([0; 2]);
    packet.extend(payload);
    packet
}

fn light_state(power: u16, hsbk: [u16; 4], label: &str) -> Vec<u8> {
    let mut payload: Vec<u8> = hsbk.into_iter().flat_map(u16::to_le_bytes).collect();
    payload.extend([0; 2]);
    payload.extend(power.to_le_bytes());
    let mut name = [0; 32];
    name[..label.len()].copy_from_slice(label.as_bytes());
    payload.extend(name);
    payload.extend([0; 8]);
    payload
}

#[derive(Clone, Copy, PartialEq)]
enum Odd {
    No,
    /// A relay: it has a model and no light.
    Switch,
    /// They answer the question about their zones. A plain bulb says nothing.
    Strip,
    Tile,
    /// Answers about itself with another source, sequence or serial number than asked.
    WrongSource,
    WrongSequence,
    WrongSerial,
}

struct Told {
    label: &'static str,
    odd: Odd,
    /// It says nothing, as if it had no power.
    silent: bool,
    power: u16,
    hsbk: [u16; 4],
    /// Every message that reached it: which, and what came with it.
    heard: Vec<(u16, Vec<u8>)>,
}

#[derive(Clone)]
struct PretendLight {
    number: u8,
    told: Arc<Mutex<Told>>,
    socket: Arc<UdpSocket>,
}

impl PretendLight {
    async fn start(address: &str, number: u8, label: &'static str) -> Self {
        let socket = Arc::new(UdpSocket::bind(format!("{address}:0")).await.unwrap());
        // On, white at 4000 K, half bright.
        let hsbk = [0, 0, 32768, 4000];
        let told = Told { label, odd: Odd::No, silent: false, power: u16::MAX, hsbk, heard: Vec::new() };
        let light = Self { number, told: Arc::new(Mutex::new(told)), socket };
        tokio::spawn(light.clone().listen());
        light
    }

    async fn listen(self) {
        let mut packet = [0; 1024];
        loop {
            // Windows reports here that an earlier answer found nobody.
            let Ok((length, from)) = self.socket.recv_from(&mut packet).await else { continue };
            let answer = self.answer(&packet[..length]);
            if let Some(answer) = answer {
                self.socket.send_to(&answer, from).await.unwrap();
            }
        }
    }

    fn answer(&self, packet: &[u8]) -> Option<Vec<u8>> {
        let (kind, payload) = (kind_of(packet), &packet[36..]);
        let mut told = self.told.lock().unwrap();
        told.heard.push((kind, payload.to_vec()));
        if told.silent {
            return None;
        }
        let mut serial = serial(self.number);
        assert_eq!(packet[8..14], serial, "a message for another light");
        let (kind, payload) = match kind {
            GET_VERSION => (STATE_VERSION, [1u32, 27, 0].into_iter().flat_map(u32::to_le_bytes).collect()),
            GET_COLOR if told.odd == Odd::Switch => (STATE_UNHANDLED, GET_COLOR.to_le_bytes().to_vec()),
            GET_COLOR => (LIGHT_STATE, light_state(told.power, told.hsbk, told.label)),
            SET_COLOR => {
                told.hsbk = std::array::from_fn(|i| u16::from_le_bytes([payload[1 + 2 * i], payload[2 + 2 * i]]));
                (ACKNOWLEDGEMENT, Vec::new())
            }
            SET_LIGHT_POWER => {
                told.power = u16::from_le_bytes([payload[0], payload[1]]);
                (ACKNOWLEDGEMENT, Vec::new())
            }
            GET_COLOR_ZONES if told.odd == Odd::Strip => (STATE_MULTI_ZONE, vec![0; 66]),
            // As long as a real one, to see that it fits.
            GET_DEVICE_CHAIN if told.odd == Odd::Tile => (STATE_DEVICE_CHAIN, vec![0; 882]),
            GET_COLOR_ZONES | GET_DEVICE_CHAIN => return None,
            other => panic!("a message of type {other}"),
        };
        let mut question = packet.to_vec();
        match told.odd {
            Odd::WrongSource => question[4] ^= 1,
            Odd::WrongSequence => question[23] = question[23].wrapping_add(1),
            Odd::WrongSerial => serial[5] ^= 0x80,
            Odd::No | Odd::Switch | Odd::Strip | Odd::Tile => {}
        }
        Some(reply(&question, serial, kind, &payload))
    }

    async fn answer_search(&self, question: &[u8], to: SocketAddr) {
        if self.told.lock().unwrap().silent {
            return;
        }
        let mut payload = vec![1];
        payload.extend(u32::from(self.socket.local_addr().unwrap().port()).to_le_bytes());
        let answer = reply(question, serial(self.number), STATE_SERVICE, &payload);
        self.socket.send_to(&answer, to).await.unwrap();
    }

    fn heard(&self, wanted: u16) -> Vec<Vec<u8>> {
        let told = self.told.lock().unwrap();
        told.heard.iter().filter(|(kind, _)| *kind == wanted).map(|(_, payload)| payload.clone()).collect()
    }

    fn changes(&self) -> Vec<u16> {
        let told = self.told.lock().unwrap();
        let kinds = told.heard.iter().map(|(kind, _)| *kind);
        kinds.filter(|kind| [SET_COLOR, SET_LIGHT_POWER].contains(kind)).collect()
    }
}

/// Stands for the broadcast address: every light answers what is asked here.
async fn network(net: u8, lights: Vec<PretendLight>) -> SocketAddr {
    let socket = UdpSocket::bind(format!("127.0.{net}.1:0")).await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut packet = [0; 1024];
        loop {
            let Ok((length, from)) = socket.recv_from(&mut packet).await else { continue };
            assert_eq!((length, kind_of(&packet)), (36, GET_SERVICE));
            for light in &lights {
                light.answer_search(&packet[..length], from).await;
            }
        }
    });
    address
}

struct InMemory {
    search: SocketAddr,
    net: u8,
    tick: Duration,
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
        let (ours, theirs) = tokio::io::duplex(4096);
        let listen = format!("127.0.{}.10:0", self.net).parse().unwrap();
        let plugin = Lifx::on_this_pc(self.search, listen, self.tick);
        let task = tokio::spawn(async move { cs_plugin_sdk::serve(plugin, theirs).await.unwrap() });
        Ok((ours, Task(task)))
    }
}

fn settings(bulbs: &str) -> Map<String, Value> {
    Map::from_iter([("bulbs".to_owned(), json!(bulbs))])
}

struct Core {
    orders: mpsc::Sender<Order>,
    reports: mpsc::Receiver<Report>,
}

impl Core {
    async fn start(net: u8, lights: Vec<PretendLight>, bulbs: &str) -> Self {
        let search = network(net, lights).await;
        Self::with(InMemory { search, net, tick: TICK }, bulbs)
    }

    fn with(launcher: InMemory, bulbs: &str) -> Self {
        let (orders, for_runner) = mpsc::channel(8);
        let (from_runner, reports) = mpsc::channel(64);
        let allowed = Allowed::from(&manifest());
        let data = std::env::temp_dir().display().to_string();
        let runner = Runner::new(launcher, allowed, data, settings(bulbs), for_runner, from_runner);
        tokio::spawn(runner.run());
        Self { orders, reports }
    }

    async fn until<T>(&mut self, what: &str, mut wanted: impl FnMut(&Event) -> Option<T>) -> T {
        let mut seen = Vec::new();
        let search = async {
            loop {
                let report = self.reports.recv().await.expect("the runner stopped");
                if let Report::Plugin { event, .. } = &report
                    && let Some(found) = wanted(event)
                {
                    return found;
                }
                seen.push(report);
            }
        };
        let found = timeout(Duration::from_secs(30), search).await;
        found.unwrap_or_else(|_| panic!("never saw {what}, only {seen:?}"))
    }

    /// The reason that came with it.
    async fn health(&mut self, number: u8, wanted: HealthState) -> String {
        let device = format!("com.controlspawn.lifx:{}", id(number));
        self.until("health", |event| match event {
            Event::Health { device: of, state, reason } if of.to_string() == device && *state == wanted => {
                Some(reason.clone().unwrap_or_default())
            }
            _ => None,
        })
        .await
    }

    async fn shows(&mut self, what: &str, wanted: impl Fn(&LightState) -> bool) {
        self.until(what, |event| match event {
            Event::Light { state, .. } => wanted(state).then_some(()),
            _ => None,
        })
        .await;
    }

    async fn light(&self, number: u8, set: Value) -> std::result::Result<(), String> {
        let (done, result) = oneshot::channel();
        let device = format!("com.controlspawn.lifx:{}", id(number)).parse().unwrap();
        let set = serde_json::from_value(set).unwrap();
        self.orders.send(Order::Light { device, set, done }).await.unwrap();
        result.await.unwrap().map_err(|e| e.message)
    }

    async fn discover(&self) {
        let (done, found) = oneshot::channel();
        self.orders.send(Order::Discover { done }).await.unwrap();
        found.await.unwrap().unwrap();
    }
}

fn brightness(state: &LightState) -> Option<u8> {
    state.brightness.map(u8::from)
}

fn colour(state: &LightState) -> Option<String> {
    state.color.map(|c| c.to_string())
}

#[tokio::test]
async fn an_unnamed_light_is_only_read_until_the_user_names_it() {
    let light = PretendLight::start("127.0.1.2", 1, "Desk").await;
    light.told.lock().unwrap().power = 0;
    let mut core = Core::start(1, vec![light.clone()], "").await;
    let why = core.health(1, HealthState::Unsupported).await;
    assert!(why.contains("type its name"), "{why}");
    core.shows("how it was", |s| s.on == Some(false) && brightness(s) == Some(50) && s.color.is_none() && s.kelvin.is_none())
        .await;

    for set in [json!({ "on": true, "brightness": 30 }), json!({ "on": false }), json!({ "color": "#0000FF" })] {
        assert_eq!(core.light(1, set).await.unwrap_err(), "This device can't do that.");
    }
    sleep(TICK * 8).await;
    assert!(light.changes().is_empty());
    assert!(light.heard(GET_COLOR_ZONES).is_empty() && light.heard(GET_DEVICE_CHAIN).is_empty());

    core.orders.send(Order::Settings(settings("Desk"))).await.unwrap();
    core.health(1, HealthState::Online).await;
    // Each question went out twice before that, more on a PC so slow that an answer was late.
    let asked = (light.heard(GET_COLOR_ZONES).len(), light.heard(GET_DEVICE_CHAIN).len());
    assert!(asked.0 >= 2 && asked.1 >= 2, "{asked:?}");
    core.light(1, json!({ "on": true, "brightness": 30 })).await.unwrap();
    core.shows("the change", |s| s.on == Some(true) && brightness(s) == Some(30)).await;
    // Nothing is sent a second time.
    sleep(TICK * 8).await;
    assert_eq!(light.changes(), [SET_LIGHT_POWER, SET_COLOR]);
    // Hue, saturation and kelvin are the light's own.
    assert_eq!(light.told.lock().unwrap().hsbk, [0, 0, 19661, 4000]);
    // Silent on both, and the changes brought no new questions.
    assert_eq!((light.heard(GET_COLOR_ZONES).len(), light.heard(GET_DEVICE_CHAIN).len()), asked);
}

#[tokio::test]
async fn a_named_strip_and_tile_are_never_changed() {
    let strip = PretendLight::start("127.0.8.2", 1, "Strip").await;
    strip.told.lock().unwrap().odd = Odd::Strip;
    let tile = PretendLight::start("127.0.8.3", 2, "Tile").await;
    tile.told.lock().unwrap().odd = Odd::Tile;
    let mut core = Core::start(8, vec![strip.clone(), tile.clone()], "Strip, Tile").await;
    // Either may come first, and each says it once.
    let mut found = 0;
    core.until("both found to have zones", |event| {
        if let Event::Health { state: HealthState::Unsupported, reason: Some(why), .. } = event
            && why.contains("answers like")
        {
            found += 1;
        }
        (found == 2).then_some(())
    })
    .await;

    for number in [1, 2] {
        for set in [json!({ "on": true, "brightness": 30 }), json!({ "on": false })] {
            assert_eq!(core.light(number, set).await.unwrap_err(), "This device can't do that.");
        }
    }
    sleep(TICK * 8).await;
    assert!(strip.changes().is_empty() && tile.changes().is_empty());
}

#[tokio::test]
async fn zones_are_asked_again_after_an_absence_and_an_answer_holds_for_good() {
    let light = PretendLight::start("127.0.9.2", 1, "Desk").await;
    let mut core = Core::start(9, vec![light.clone()], "Desk").await;
    core.health(1, HealthState::Online).await;

    // Gone, and back as something with zones.
    light.told.lock().unwrap().silent = true;
    core.health(1, HealthState::Offline).await;
    {
        let mut told = light.told.lock().unwrap();
        (told.silent, told.odd) = (false, Odd::Strip);
    }
    core.discover().await;
    let why = core.health(1, HealthState::Unsupported).await;
    assert!(why.contains("answers like"), "{why}");
    assert!(core.light(1, json!({ "on": false })).await.is_err());

    // Silent about zones from now on. That changes nothing, and it isn't asked.
    {
        let mut told = light.told.lock().unwrap();
        (told.silent, told.odd) = (true, Odd::No);
    }
    core.health(1, HealthState::Offline).await;
    let asked = light.heard(GET_COLOR_ZONES).len();
    light.told.lock().unwrap().silent = false;
    core.discover().await;
    let why = core.health(1, HealthState::Unsupported).await;
    assert!(why.contains("answers like"), "{why}");
    assert!(core.light(1, json!({ "on": false })).await.is_err());
    sleep(TICK * 8).await;
    assert_eq!(light.heard(GET_COLOR_ZONES).len(), asked);
    assert!(light.changes().is_empty());
}

#[tokio::test]
async fn a_light_that_the_user_names_gets_colour_until_the_name_is_taken_out() {
    let light = PretendLight::start("127.0.2.2", 1, "Desk").await;
    let mut core = Core::start(2, vec![light.clone()], "shelf, DESK").await;
    core.health(1, HealthState::Online).await;
    core.shows("white", |s| s.kelvin.map(u16::from) == Some(4000) && s.color.is_none()).await;

    core.light(1, json!({ "color": "#0000FF" })).await.unwrap();
    core.shows("blue", |s| colour(s).as_deref() == Some("#0000FF") && s.kelvin.is_none()).await;
    // Colder than we go: as far as we go.
    core.light(1, json!({ "kelvin": 12000 })).await.unwrap();
    core.shows("cold white", |s| s.kelvin.map(u16::from) == Some(6500) && s.color.is_none()).await;

    core.orders.send(Order::Settings(settings(""))).await.unwrap();
    let refused = core.light(1, json!({ "color": "#FF0000" })).await.unwrap_err();
    assert_eq!(refused, "This device can't do that.");
    core.health(1, HealthState::Unsupported).await;
    assert_eq!(light.changes(), [SET_COLOR, SET_COLOR]);
}

#[tokio::test]
async fn nothing_but_power_goes_to_a_light_that_is_off() {
    let light = PretendLight::start("127.0.3.2", 1, "Desk").await;
    light.told.lock().unwrap().power = 0;
    let mut core = Core::start(3, vec![light.clone()], "Desk").await;
    core.health(1, HealthState::Online).await;
    core.shows("off", |s| s.on == Some(false)).await;

    // It waits until the user turns the light on.
    core.light(1, json!({ "brightness": 20 })).await.unwrap();
    sleep(TICK * 8).await;
    assert!(light.changes().is_empty());
    core.light(1, json!({ "on": true })).await.unwrap();
    core.shows("on, as dim as asked", |s| s.on == Some(true) && brightness(s) == Some(20)).await;

    core.light(1, json!({ "on": false })).await.unwrap();
    core.shows("off again", |s| s.on == Some(false)).await;
    core.light(1, json!({ "brightness": 90 })).await.unwrap();
    sleep(TICK * 2).await;
    // Somebody else switches it on: what waited is older than that, and is dropped.
    light.told.lock().unwrap().power = u16::MAX;
    core.shows("on by hand", |s| s.on == Some(true)).await;
    sleep(TICK * 8).await;
    assert_eq!(light.changes(), [SET_LIGHT_POWER, SET_COLOR, SET_LIGHT_POWER]);
}

#[tokio::test]
async fn a_slider_asks_the_light_between_changes_and_ends_at_the_last_place() {
    let light = PretendLight::start("127.0.4.2", 1, "Desk").await;
    let mut core = Core::start(4, vec![light.clone()], "Desk").await;
    core.health(1, HealthState::Online).await;
    for percent in 1..=40 {
        core.light(1, json!({ "brightness": percent })).await.unwrap();
        sleep(Duration::from_millis(2)).await;
    }
    core.shows("the last place", |s| brightness(s) == Some(40)).await;

    let heard: Vec<u16> = light.told.lock().unwrap().heard.iter().map(|(kind, _)| *kind).collect();
    for pair in heard.windows(2) {
        assert_ne!(pair, [SET_COLOR, SET_COLOR], "{heard:?}");
    }
    let last = light.heard(SET_COLOR).pop().unwrap();
    assert_eq!(u16::from_le_bytes([last[5], last[6]]), 26214);
}

#[tokio::test]
async fn a_silent_light_is_offline_asked_rarely_and_found_at_its_new_address() {
    let old = PretendLight::start("127.0.5.2", 1, "Desk").await;
    let new = PretendLight::start("127.0.5.3", 1, "Desk").await;
    old.told.lock().unwrap().power = 0;
    {
        let mut told = new.told.lock().unwrap();
        (told.silent, told.power) = (true, 0);
    }
    let mut core = Core::start(5, vec![old.clone(), new.clone()], "Desk").await;
    core.health(1, HealthState::Online).await;
    core.shows("how it was", |s| s.on == Some(false)).await;
    // Waits for "on", and must not outlive the light's absence.
    core.light(1, json!({ "brightness": 20 })).await.unwrap();

    old.told.lock().unwrap().silent = true;
    let why = core.health(1, HealthState::Offline).await;
    assert!(why.contains("switched on"), "{why}");
    assert_eq!(core.light(1, json!({ "on": true })).await.unwrap_err(), "The device didn't answer.");
    // With pauses that stayed at five ticks it would be five questions or more in this time.
    let before = old.heard(GET_COLOR).len();
    sleep(TICK * 40).await;
    let asked = old.heard(GET_COLOR).len() - before;
    assert!((1..=3).contains(&asked), "{asked}");

    new.told.lock().unwrap().silent = false;
    core.discover().await;
    core.health(1, HealthState::Online).await;
    core.shows("said again, though nothing changed", |s| s.on == Some(false) && brightness(s) == Some(50)).await;
    core.light(1, json!({ "on": true })).await.unwrap();
    core.shows("on", |s| s.on == Some(true)).await;
    sleep(TICK * 8).await;
    assert_eq!(new.changes(), [SET_LIGHT_POWER], "nothing from before was kept for later");
    assert!(old.changes().is_empty());
    // At its new address it was asked about zones anew.
    assert!(!new.heard(GET_COLOR_ZONES).is_empty() && !new.heard(GET_DEVICE_CHAIN).is_empty());
}

#[tokio::test]
async fn a_switch_and_answers_that_do_not_fit_make_no_light() {
    let mut odd = Vec::new();
    for (number, kind) in [(2, Odd::Switch), (3, Odd::WrongSource), (4, Odd::WrongSequence), (5, Odd::WrongSerial)] {
        let light = PretendLight::start(&format!("127.0.6.{number}"), number, "Odd").await;
        light.told.lock().unwrap().odd = kind;
        odd.push(light);
    }
    let good = PretendLight::start("127.0.6.20", 1, "Desk").await;
    let mut all = odd.clone();
    all.push(good);
    let mut core = Core::start(6, all, "Desk, Odd").await;
    core.health(1, HealthState::Online).await;

    let asked = async {
        while odd.iter().any(|light| light.heard(GET_COLOR).is_empty()) {
            sleep(TICK).await;
        }
    };
    timeout(Duration::from_secs(30), asked).await.expect("they were never asked");
    sleep(TICK * 8).await;
    while let Ok(report) = core.reports.try_recv() {
        if let Report::Plugin { event: Event::Added { device, .. }, .. } = report {
            assert!(device.to_string().ends_with(&id(1)), "{device}");
        }
    }
    for light in &odd {
        assert!(core.light(light.number, json!({ "on": false })).await.is_err());
        assert!(light.changes().is_empty());
    }
    // A switch is asked once and then left alone.
    assert_eq!(odd[0].heard(GET_COLOR).len(), 1);
}

#[tokio::test]
async fn no_more_than_64_lights_are_kept() {
    // One pretend socket that claims to be seventy lights.
    let socket = UdpSocket::bind("127.0.7.1:0").await.unwrap();
    let search = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut packet = [0; 1024];
        loop {
            let Ok((_, from)) = socket.recv_from(&mut packet).await else { continue };
            let asked: [u8; 6] = packet[8..14].try_into().unwrap();
            let answers = match kind_of(&packet) {
                GET_SERVICE => {
                    let mut payload = vec![1];
                    payload.extend(u32::from(search.port()).to_le_bytes());
                    (1..=70).map(|number| reply(&packet, serial(number), STATE_SERVICE, &payload)).collect()
                }
                GET_VERSION => vec![reply(&packet, asked, STATE_VERSION, &[0; 12])],
                GET_COLOR => vec![reply(&packet, asked, LIGHT_STATE, &light_state(0, [0; 4], ""))],
                other => panic!("a message of type {other}"),
            };
            for answer in answers {
                socket.send_to(&answer, from).await.unwrap();
            }
        }
    });
    // The real tick: adding many devices is paced by the kit, and that may not look like silence.
    let mut core = Core::with(InMemory { search, net: 7, tick: Duration::from_secs(1) }, "");

    let mut added = 0;
    core.until("64 lights", |event| {
        added += usize::from(matches!(event, Event::Added { .. }));
        (added == 64).then_some(())
    })
    .await;
    let another = core.until("another", |event| matches!(event, Event::Added { .. }).then_some(()));
    // Long enough for the other six to be asked, and shorter than `until` waits.
    assert!(timeout(Duration::from_secs(5), another).await.is_err());
}
