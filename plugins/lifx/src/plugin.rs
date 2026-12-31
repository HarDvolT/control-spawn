//! The plugin: one task that looks for lights, asks each how it is, and passes changes on.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_plugin_sdk::prelude::{self as sdk, CapabilityKind, Device, HealthState, Host, LightSet, Plugin, Rgb, Settings};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until};

use crate::{
    Ability, Brightness, Change, Colour, Done, Kelvin, LightState, MAX_ANSWER, Model, PORT, ReplyError, Request, Serial, Service,
    Source, Zoned, find_lights, read_chain, read_light, read_model, read_zones, set_power,
};

/// Every wait below counts in these. A test makes them short.
const TICK: Duration = Duration::from_secs(1);
/// One light gets one message in this part of a tick at most. LIFX warns about too many and names no number.
const PER_TICK: u32 = 4;
/// Wi-Fi drops messages now and then, so each search asks three times, a tick apart.
const SEARCH_TIMES: u32 = 3;
/// While a light is missing. It may have a new address, or it was switched on after the PC started.
const LOOK_AGAIN: u32 = 60;
const READ_EVERY: u32 = 5;
const ANSWER_WITHIN: u32 = 3;
/// UDP can lose a packet, so one silence says nothing.
const GONE_AFTER: usize = 3;
/// How long to wait after each silence in a row.
const PAUSES: [u32; 6] = [1, 1, 5, 10, 30, 60];
/// Nobody owns this many lights, and any device on the network can pretend to be one.
const MOST: usize = 64;
/// So that a network that is down doesn't keep the processor busy.
const REST_AFTER_ERROR: Duration = Duration::from_millis(50);
/// Each of the two questions about zones goes out twice: one lost packet must not make a strip look like a bulb.
const ZONE_SENDS: usize = 4;
/// Room for any packet that isn't split on the way, so that a long answer isn't dropped.
const ROOM: usize = 2048;
const _: () = assert!(ROOM > MAX_ANSWER);

const UNNAMED: &str = "Only read. If it is a plain bulb, type its name under Set up: never a strip, tile or candle.";
const ZONED: &str = "Only read, never changed: it answers like a strip, tile or candle.";
const CHECKING: &str = "Still checking what kind of light it is. Try again in a moment.";
const SILENT: &str = "No answer. Is it switched on at the wall, and on this network?";
const NO_SOCKET: &str = "This PC didn't let us open a connection to the network.";
const NOT_SENT: &str = "The search couldn't be sent. Is this PC on a network?";

/// Where it talks, and how fast its clock runs.
#[derive(Clone, Copy)]
struct Setup {
    search: SocketAddr,
    listen: SocketAddr,
    /// Only for tests, where the lights are pretend ones on this PC.
    loopback: bool,
    tick: Duration,
}

type Answered = oneshot::Sender<sdk::Result<()>>;

enum Order {
    Look(Answered),
    Set {
        device: String,
        set: LightSet,
        done: Answered,
    },
    /// The names of the lights that the user says are plain bulbs.
    Named(HashSet<String>),
}

pub struct Lifx {
    setup: Setup,
    named: HashSet<String>,
    /// The line to the task. The task ends when this is dropped.
    orders: Option<mpsc::Sender<Order>>,
}

impl Default for Lifx {
    fn default() -> Self {
        let setup = Setup {
            search: SocketAddr::from((Ipv4Addr::BROADCAST, PORT)),
            listen: SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
            loopback: false,
            tick: TICK,
        };
        Self { setup, named: HashSet::new(), orders: None }
    }
}

impl Lifx {
    /// Talks to pretend lights on this PC's own loopback addresses, and to nothing else. For tests.
    pub fn on_this_pc(search: SocketAddr, listen: SocketAddr, tick: Duration) -> Self {
        assert!(search.ip().is_loopback() && listen.ip().is_loopback(), "only for this PC");
        Self { setup: Setup { search, listen, loopback: true, tick }, ..Self::default() }
    }

    async fn ask(&self, order: impl FnOnce(Answered) -> Order) -> sdk::Result<()> {
        let orders = self.orders.as_ref().ok_or(sdk::Error::Offline)?;
        let (done, result) = oneshot::channel();
        orders.send(order(done)).await.map_err(|_| sdk::Error::Offline)?;
        result.await.map_err(|_| sdk::Error::Offline)?
    }
}

impl Plugin for Lifx {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn start(&mut self, _: &Host, settings: &Settings) -> sdk::Result<()> {
        self.named = named(settings);
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> sdk::Result<()> {
        if self.orders.as_ref().is_none_or(mpsc::Sender::is_closed) {
            let socket = UdpSocket::bind(self.setup.listen).await.map_err(|_| sdk::Error::other(NO_SOCKET))?;
            socket.set_broadcast(true).map_err(|_| sdk::Error::other(NO_SOCKET))?;
            let (orders, to_do) = mpsc::channel(8);
            let watch = Watch::new(host.clone(), self.setup, socket, self.named.clone());
            tokio::spawn(watch.run(to_do));
            self.orders = Some(orders);
        }
        self.ask(Order::Look).await
    }

    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> sdk::Result<()> {
        let device = device.to_owned();
        self.ask(|done| Order::Set { device, set, done }).await
    }

    async fn settings_changed(&mut self, _: &Host, settings: &Settings) {
        self.named = named(settings);
        if let Some(orders) = &self.orders {
            // A task that has ended gets the names when it is started again.
            let _ = orders.send(Order::Named(self.named.clone())).await;
        }
    }

    async fn stop(&mut self) {
        self.orders = None;
    }
}

/// The form holds names with commas between them. Capital letters don't matter.
fn named(settings: &Settings) -> HashSet<String> {
    let typed = settings.get("bulbs").and_then(|v| v.as_str()).unwrap_or_default();
    typed.split(',').map(|name| name.trim().to_lowercase()).filter(|name| !name.is_empty()).collect()
}

/// Only addresses that a home network uses.
fn at_home(address: IpAddr, loopback: bool) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || (loopback && ip.is_loopback()),
        IpAddr::V6(_) => false,
    }
}

/// A number of our own for this run, which lights repeat in their answers. It is no secret.
fn source() -> Source {
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
    Source::new((time ^ std::process::id()) | 2).expect("2 or more")
}

/// The app's colour without how bright it is: that is a value of its own.
fn colour_of(Rgb { r, g, b }: Rgb) -> Option<Colour> {
    let [r, g, b] = [r, g, b].map(f32::from);
    let most = r.max(g).max(b);
    let span = most - r.min(g).min(b);
    let sixths = if span == 0.0 {
        0.0
    } else if most == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if most == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    let saturation = if most == 0.0 { 0.0 } else { span / most * 100.0 };
    Colour::new((sixths * 60.0).round() as u16 % 360, saturation.round() as u8)
}

fn rgb_of(degrees: u16, saturation_percent: u8) -> Rgb {
    let saturation = f32::from(saturation_percent) / 100.0;
    let channel = |start: f32| {
        let at = (start + f32::from(degrees) / 60.0) % 6.0;
        (255.0 * (1.0 - saturation * at.min(4.0 - at).clamp(0.0, 1.0))).round() as u8
    };
    Rgb { r: channel(5.0), g: channel(3.0), b: channel(1.0) }
}

/// What the light says, in the app's words. Colour and white are only named for a light that may be changed.
fn shown(reading: &LightState, colour: bool) -> sdk::LightState {
    let white = reading.saturation_percent() == 0;
    sdk::LightState {
        on: reading.is_on(),
        brightness: reading.brightness_percent().try_into().ok(),
        color: (colour && !white).then(|| rgb_of(reading.hue_degrees(), reading.saturation_percent())),
        kelvin: (colour && white).then(|| sdk::Kelvin::try_from(reading.kelvin()).ok()).flatten(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tone {
    Colour(Colour),
    White(Kelvin),
}

/// The newest wish for each value. Older ones are never sent.
#[derive(Debug, Default, PartialEq)]
struct Wanted {
    on: Option<bool>,
    tone: Option<Tone>,
    brightness: Option<Brightness>,
}

impl Wanted {
    /// False when there is nothing in it for a light. "Off" drops everything else that was waiting.
    fn add(&mut self, set: &sdk::LightState) -> bool {
        if set.on == Some(false) {
            *self = Self { on: Some(false), ..Self::default() };
            return true;
        }
        let white = |k: sdk::Kelvin| Kelvin::new(k.get().clamp(Kelvin::MIN, Kelvin::MAX)).map(Tone::White);
        let tone = set.color.and_then(colour_of).map(Tone::Colour).or_else(|| set.kelvin.and_then(white));
        let brightness = set.brightness.and_then(|b| Brightness::from_percent(b.get()));
        if set.on.is_none() && tone.is_none() && brightness.is_none() {
            return false;
        }
        self.on = set.on.or(self.on);
        self.tone = tone.or(self.tone);
        self.brightness = brightness.or(self.brightness);
        true
    }
}

/// A question that is out. Without one, nothing a light says is listened to.
enum Question {
    Model(Request<Model>),
    Light(Request<LightState>),
}

enum Heard {
    Model(Model),
    Light(LightState),
}

/// The two questions that only a strip, a tile or a candle answers.
struct Probe {
    asks: [Request<Zoned>; 2],
    sent: usize,
    /// From then on their silence counts, once all are sent.
    until: Instant,
}

struct Light {
    at: SocketAddr,
    /// It said that it can't tell about a light: a switch, say. It is left alone.
    no_lamp: bool,
    model_asked: bool,
    model: Option<Model>,
    /// The last answer. A change is built on it.
    reading: Option<LightState>,
    /// From the last answer. None after we switched it on, until it says so itself.
    on: Option<bool>,
    /// The name the app has for it. None until the app knows about it.
    name: Option<String>,
    /// None until it has answered, or has been silent too often.
    online: Option<bool>,
    silences: usize,
    /// And until when it may be answered.
    asked: Option<(Question, Instant)>,
    next_ask: Instant,
    /// No message goes to this light before then.
    next_send: Instant,
    /// A change went out, and the light is asked before the next one.
    check: bool,
    wanted: Wanted,
    told: sdk::LightState,
    /// Kept after its silence too, so that a late answer still counts. Forgotten when the light is lost, which it has
    /// to be before it gets another address.
    probe: Option<Probe>,
    /// Silent about zones, and still there afterwards.
    plain: bool,
    /// It answered about zones. It stays read only for good.
    zoned: bool,
    /// What the app was last told about whether it may be changed. None while it is offline.
    standing: Option<(HealthState, Option<&'static str>)>,
}

impl Light {
    fn new(at: SocketAddr, now: Instant) -> Self {
        Self {
            at,
            no_lamp: false,
            model_asked: false,
            model: None,
            reading: None,
            on: None,
            name: None,
            online: None,
            silences: 0,
            asked: None,
            next_ask: now,
            next_send: now,
            check: false,
            wanted: Wanted::default(),
            told: sdk::LightState::default(),
            probe: None,
            plain: false,
            zoned: false,
            standing: None,
        }
    }

    fn is_named(&self, named: &HashSet<String>) -> bool {
        self.name.as_ref().is_some_and(|name| named.contains(&name.to_lowercase()))
    }

    fn may_change(&self, named: &HashSet<String>) -> bool {
        self.is_named(named) && self.plain && !self.zoned
    }

    /// Named, and not yet known to be a bulb or a thing with zones.
    fn checking(&self, named: &HashSet<String>) -> bool {
        self.is_named(named) && !self.plain && !self.zoned
    }

    fn probing(&self) -> bool {
        self.probe.as_ref().is_some_and(|probe| probe.sent < ZONE_SENDS)
    }

    /// Colour and brightness wait while it is off. They go out after the user has turned it on.
    fn sendable(&self) -> bool {
        let Wanted { on, tone, brightness } = &self.wanted;
        on.is_some() || (self.on == Some(true) && (tone.is_some() || brightness.is_some()))
    }

    /// When something has to be done for it next.
    fn due(&self) -> Instant {
        match &self.asked {
            Some((_, until)) => *until,
            None if self.probing() || self.check || self.sendable() => self.next_send,
            None => self.next_ask.max(self.next_send),
        }
    }

    /// The next message of what is wanted, power first.
    fn change(&mut self, serial: Serial, source: Source, sequence: u8) -> Option<Request<Done>> {
        if let Some(on) = self.wanted.on.take() {
            // After "off" it counts as off at once. After "on" the light has to say so.
            self.on = (!on).then_some(false);
            return Some(set_power(serial, source, sequence, on, Duration::ZERO));
        }
        let mut change = Change::new();
        match self.wanted.tone.take() {
            Some(Tone::Colour(colour)) => change = change.colour(colour),
            Some(Tone::White(kelvin)) => change = change.white(kelvin),
            None => {}
        }
        if let Some(brightness) = self.wanted.brightness.take() {
            change = change.brightness(brightness);
        }
        // Only a light that the user named gets here, and a named one gets colour too.
        self.reading.as_mut()?.set(source, sequence, &change, Ability::Colour, Duration::ZERO).ok()
    }

    /// Tells the app whether the light may be changed. A named light says nothing new until it is checked.
    async fn report(&mut self, host: &Host, id: &str, named: &HashSet<String>) {
        if self.online != Some(true) || self.checking(named) {
            return;
        }
        let standing = if self.zoned {
            (HealthState::Unsupported, Some(ZONED))
        } else if !self.is_named(named) {
            (HealthState::Unsupported, Some(UNNAMED))
        } else {
            (HealthState::Online, None)
        };
        if self.standing != Some(standing) {
            self.standing = Some(standing);
            host.health(id, standing.0, standing.1).await;
            // The app forgets what a lamp showed while it couldn't be changed or was gone.
            self.told = sdk::LightState::default();
        }
    }

    /// It answered one of the questions about zones.
    async fn has_zones(&mut self, host: &Host, id: &str, named: &HashSet<String>) {
        (self.zoned, self.probe, self.wanted) = (true, None, Wanted::default());
        self.report(host, id, named).await;
    }

    /// An answer about the light.
    async fn hear(&mut self, host: &Host, id: &str, reading: LightState, named: &HashSet<String>, next_ask: Instant) {
        (self.asked, self.silences, self.check, self.next_ask) = (None, 0, false, next_ask);
        // Somebody else switched it on. What waited for that is older than what they did.
        if self.on == Some(false) && reading.is_on() == Some(true) && self.wanted.on.is_none() {
            (self.wanted.tone, self.wanted.brightness) = (None, None);
        }
        self.on = reading.is_on();
        // A light without a name gets the end of its serial number, so that the user can tell them apart.
        let name = reading.label().map_or_else(|| format!("LIFX light {}", &id[id.len() - 6..]), str::to_owned);
        if self.name.as_ref() != Some(&name) {
            let mut device = Device::light(id, &name);
            if let Some(model) = self.model {
                device = device.model(format!("LIFX product {}", model.product));
            }
            // The next answer tries again.
            if host.add(device).await.is_err() {
                return;
            }
            self.name = Some(name);
        }
        self.online = Some(true);
        // An answer after the wait shows that it was there to hear the questions about zones.
        if let Some(probe) = &self.probe
            && !self.plain
            && probe.sent == ZONE_SENDS
        {
            if Instant::now() >= probe.until {
                self.plain = true;
            } else {
                self.next_ask = probe.until;
            }
        }
        self.report(host, id, named).await;
        // No state before the check is over. The app clears what a lamp shows when it comes online, and the host passes
        // on only what changed, so the same state sent again afterwards would never arrive.
        if !self.checking(named) {
            let state = shown(&reading, self.is_named(named) && !self.zoned);
            if state != self.told {
                host.shows(id, &state).await;
                self.told = state;
            }
        }
        self.reading = Some(reading);
    }

    /// Nothing that was waiting is kept: it would come true hours later.
    async fn lose(&mut self, host: &Host, id: &str) {
        (self.wanted, self.on, self.check) = (Wanted::default(), None, false);
        // It is asked about zones again when it comes back.
        (self.probe, self.plain, self.standing) = (None, false, None);
        if self.online != Some(false) {
            self.online = Some(false);
            host.offline(id, SILENT).await;
        }
    }
}

struct Search {
    question: Request<Service>,
    left: u32,
    sent: bool,
    /// Who waits for it to end.
    waiting: Vec<Answered>,
}

struct Watch {
    host: Host,
    setup: Setup,
    socket: UdpSocket,
    source: Source,
    sequence: u8,
    named: HashSet<String>,
    lights: HashMap<Serial, Light>,
    searching: Option<Search>,
    search_at: Instant,
}

impl Watch {
    fn new(host: Host, setup: Setup, socket: UdpSocket, named: HashSet<String>) -> Self {
        let (lights, search_at) = (HashMap::new(), Instant::now());
        Self { host, setup, socket, source: source(), sequence: 0, named, lights, searching: None, search_at }
    }

    async fn run(mut self, mut orders: mpsc::Receiver<Order>) {
        self.search();
        let mut packet = [0; ROOM];
        loop {
            self.search_step().await;
            self.lights_step().await;
            let lights = self.lights.values().filter(|light| !light.no_lamp);
            let wake = lights.map(Light::due).fold(self.search_at, Instant::min);
            tokio::select! {
                got = self.socket.recv_from(&mut packet) => match got {
                    Ok((length, from)) => self.heard(&packet[..length], from.ip()).await,
                    // Windows reports here that some earlier message found nobody.
                    Err(_) => sleep(REST_AFTER_ERROR).await,
                },
                order = orders.recv() => match order {
                    Some(order) => self.order(order),
                    None => return,
                },
                () = sleep_until(wake) => {}
            }
        }
    }

    fn order(&mut self, order: Order) {
        match order {
            Order::Look(done) => {
                self.search();
                if let Some(search) = &mut self.searching {
                    search.waiting.push(done);
                }
            }
            Order::Set { device, set, done } => {
                // It may have stopped waiting.
                let _ = done.send(self.set(&device, &set));
            }
            Order::Named(named) => {
                self.named = named;
                for light in self.lights.values_mut() {
                    // So that the app soon shows what is now known about it.
                    if light.online == Some(true) {
                        light.next_ask = Instant::now();
                    }
                }
                self.search();
            }
        }
    }

    fn set(&mut self, device: &str, set: &LightSet) -> sdk::Result<()> {
        let found = self.lights.iter_mut().find(|(serial, _)| serial.to_string() == device);
        let (_, light) = found.ok_or(sdk::Error::Offline)?;
        if light.online != Some(true) {
            return Err(sdk::Error::Offline);
        }
        if light.zoned || !light.is_named(&self.named) {
            return Err(sdk::Error::Unsupported);
        }
        if !light.plain {
            return Err(sdk::Error::other(CHECKING));
        }
        if light.wanted.add(set.get()) { Ok(()) } else { Err(sdk::Error::Unsupported) }
    }

    /// Starts a search, unless one is running.
    fn search(&mut self) {
        if self.searching.is_none() {
            self.sequence = self.sequence.wrapping_add(1);
            let question = find_lights(self.source, self.sequence);
            self.searching = Some(Search { question, left: SEARCH_TIMES, sent: false, waiting: Vec::new() });
            self.search_at = Instant::now();
        }
    }

    async fn search_step(&mut self) {
        let now = Instant::now();
        if now < self.search_at {
            return;
        }
        let tick = self.setup.tick;
        if let Some(search) = &mut self.searching
            && search.left > 0
        {
            search.left -= 1;
            search.sent |= self.socket.send_to(search.question.bytes(), self.setup.search).await.is_ok();
            self.search_at = now + tick;
        } else if let Some(search) = self.searching.take() {
            for done in search.waiting {
                let result = if search.sent { Ok(()) } else { Err(sdk::Error::other(NOT_SENT)) };
                let _ = done.send(result);
            }
            self.search_at = now + tick * LOOK_AGAIN;
        } else if self.lights.is_empty() || self.lights.values().any(|light| light.online == Some(false)) {
            self.search();
        } else {
            self.search_at = now + tick * LOOK_AGAIN;
        }
    }

    /// Does what is due for each light: gives up on a question, sends a change, or asks.
    async fn lights_step(&mut self) {
        let (now, tick) = (Instant::now(), self.setup.tick);
        let mut never_answered = Vec::new();
        for (&serial, light) in self.lights.iter_mut().filter(|(_, light)| !light.no_lamp) {
            // Its name may have been taken out, or changed, since the change was asked for.
            if !light.may_change(&self.named) {
                light.wanted = Wanted::default();
            }
            if light.online == Some(true) && light.is_named(&self.named) && !light.zoned && light.probe.is_none() {
                let asks = [read_zones, read_chain].map(|ask| {
                    self.sequence = self.sequence.wrapping_add(1);
                    ask(serial, self.source, self.sequence)
                });
                light.probe = Some(Probe { asks, sent: 0, until: now });
            }
            if now < light.due() {
                continue;
            }
            if let Some((question, _)) = light.asked.take() {
                light.check = false;
                // The model is only for show, so a light without one is still a light.
                if matches!(question, Question::Model(_)) {
                    light.next_ask = now;
                    continue;
                }
                light.next_ask = now + tick * PAUSES[light.silences.min(PAUSES.len() - 1)];
                light.silences += 1;
                // Perhaps the questions about zones got lost as well, so they are asked again.
                if !light.plain {
                    light.probe = None;
                }
                if light.silences >= GONE_AFTER {
                    if light.name.is_some() {
                        light.lose(&self.host, &serial.to_string()).await;
                    } else {
                        // It only answered the search. Its place is free for a real one.
                        never_answered.push(serial);
                    }
                }
                continue;
            }
            light.next_send = now + tick / PER_TICK;
            if let Some(probe) = &mut light.probe
                && probe.sent < ZONE_SENDS
            {
                let _ = self.socket.send_to(probe.asks[probe.sent % 2].bytes(), light.at).await;
                probe.sent += 1;
                if probe.sent == ZONE_SENDS {
                    probe.until = now + tick;
                    light.next_ask = probe.until;
                }
                continue;
            }
            self.sequence = self.sequence.wrapping_add(1);
            if !light.check && light.sendable() {
                if let Some(message) = light.change(serial, self.source, self.sequence) {
                    // Sent once. If it gets lost, the next answer shows that.
                    let _ = self.socket.send_to(message.bytes(), light.at).await;
                    light.check = true;
                }
                continue;
            }
            let question = if light.model_asked {
                Question::Light(read_light(serial, self.source, self.sequence))
            } else {
                light.model_asked = true;
                Question::Model(read_model(serial, self.source, self.sequence))
            };
            let bytes = match &question {
                Question::Model(request) => request.bytes(),
                Question::Light(request) => request.bytes(),
            };
            // A question that can't go out counts like one that gets no answer.
            let _ = self.socket.send_to(bytes, light.at).await;
            light.asked = Some((question, now + tick * ANSWER_WITHIN));
        }
        for serial in never_answered {
            self.lights.remove(&serial);
        }
    }

    async fn heard(&mut self, packet: &[u8], sender: IpAddr) {
        if !at_home(sender, self.setup.loopback) {
            return;
        }
        if let Some(search) = &self.searching
            && let Ok(found) = search.question.read(packet)
        {
            self.meet(found, sender);
            return;
        }
        let now = Instant::now();
        for (serial, light) in self.lights.iter_mut().filter(|(_, light)| light.at.ip() == sender) {
            // Each refuses another source, sequence or serial number.
            if light.probe.as_ref().is_some_and(|probe| probe.asks.iter().any(|ask| ask.read(packet).is_ok())) {
                light.has_zones(&self.host, &serial.to_string(), &self.named).await;
                return;
            }
            let Some((question, _)) = &light.asked else { continue };
            let answer = match question {
                Question::Model(request) => request.read(packet).map(Heard::Model),
                Question::Light(request) => request.read(packet).map(Heard::Light),
            };
            match answer {
                Ok(Heard::Model(model)) => (light.model, light.asked, light.next_ask) = (Some(model), None, now),
                Ok(Heard::Light(reading)) => {
                    let next_ask = now + self.setup.tick * READ_EVERY;
                    light.hear(&self.host, &serial.to_string(), reading, &self.named, next_ask).await;
                }
                Err(ReplyError::Unhandled) if matches!(question, Question::Model(_)) => {
                    (light.asked, light.next_ask) = (None, now);
                }
                Err(ReplyError::Unhandled) if light.name.is_none() => (light.no_lamp, light.asked) = (true, None),
                Err(_) => continue,
            }
            return;
        }
    }

    /// An answer to a search.
    fn meet(&mut self, found: Service, sender: IpAddr) {
        let (at, now) = (SocketAddr::new(sender, found.port), Instant::now());
        if let Some(light) = self.lights.get_mut(&found.serial) {
            // A light that answers keeps its address: anyone can send a search answer with its serial number.
            if light.online != Some(true) && (light.at != at || light.asked.is_none()) {
                (light.at, light.asked, light.next_ask) = (at, None, now);
            }
        } else if self.lights.len() < MOST {
            self.lights.insert(found.serial, Light::new(at, now));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn set(json: Value) -> sdk::LightState {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_real_search_goes_to_the_whole_home_network() {
        let setup = Lifx::default().setup;
        assert_eq!(setup.search.to_string(), "255.255.255.255:56700");
        assert_eq!(setup.listen.to_string(), "0.0.0.0:0");
        assert!(!setup.loopback);
    }

    #[test]
    fn only_addresses_at_home_are_listened_to() {
        for good in ["192.168.0.20", "10.0.0.7", "172.31.255.1", "169.254.3.4"] {
            assert!(at_home(good.parse().unwrap(), false), "{good}");
        }
        for bad in ["8.8.8.8", "192.0.2.1", "172.32.0.1", "127.0.0.1", "0.0.0.0", "255.255.255.255", "fd00::1"] {
            assert!(!at_home(bad.parse().unwrap(), false), "{bad}");
        }
    }

    #[test]
    fn off_drops_the_rest_and_the_newest_wish_counts() {
        let mut wanted = Wanted::default();
        assert!(!wanted.add(&set(json!({}))));
        // The app's range is wider than ours.
        assert!(wanted.add(&set(json!({ "kelvin": 12000 }))));
        assert_eq!(wanted.tone, Kelvin::new(6500).map(Tone::White));
        assert!(wanted.add(&set(json!({ "brightness": 20 }))));
        assert_eq!((wanted.tone.is_some(), wanted.brightness), (true, Brightness::from_percent(20)));

        assert!(wanted.add(&set(json!({ "on": false, "brightness": 30 }))));
        assert_eq!(wanted, Wanted { on: Some(false), ..Wanted::default() });
    }

    #[test]
    fn colours_turn_into_hue_and_back() {
        for (text, degrees, percent) in [("#FF0000", 0, 100), ("#00FF00", 120, 100), ("#0000FF", 240, 100), ("#FF00FF", 300, 100)]
        {
            let rgb: Rgb = text.parse().unwrap();
            assert_eq!(colour_of(rgb), Colour::new(degrees, percent), "{text}");
            assert_eq!(rgb_of(degrees, percent), rgb, "{text}");
        }
        assert_eq!(colour_of("#FFFFFF".parse().unwrap()), Colour::new(0, 0));
        assert_eq!(rgb_of(77, 0), "#FFFFFF".parse().unwrap());
        // A dark colour is the same hue: how bright it is, is a value of its own.
        assert_eq!(colour_of("#400000".parse().unwrap()), Colour::new(0, 100));
    }

    #[test]
    fn names_are_split_at_commas() {
        let typed = json!({ "bulbs": " Desk, , SHELF " });
        assert_eq!(named(typed.as_object().unwrap()), HashSet::from(["desk".to_owned(), "shelf".to_owned()]));
        assert!(named(&Settings::default()).is_empty());
    }
}
