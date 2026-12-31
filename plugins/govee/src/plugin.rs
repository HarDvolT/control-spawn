//! The plugin: one task that looks for lights, asks each how it is, and passes changes on.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use cs_plugin_sdk::prelude::{self as sdk, CapabilityKind, Device, HealthState, Host, LightSet, LightState, Plugin, Rgb};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until};

use crate::reply::read_scan_on_this_pc;
use crate::{Brightness, Change, Colour, Found, Kelvin, MAX_REPLY, ReplyError, SCAN_ANSWER_PORT, Status, Tone, read_scan, scan};

/// Every wait below counts in these. A test makes them short.
const TICK: Duration = Duration::from_secs(1);
/// Wi-Fi drops such messages now and then, so each search asks three times, a tick apart.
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
/// Addresses of fans we remember. Beyond this, every light is only read.
const MOST_FANS: usize = 256;
/// So that a network that is down doesn't keep the processor busy.
const REST_AFTER_ERROR: Duration = Duration::from_millis(50);

const SILENT: &str = "No answer. Is it switched on, and is LAN on for it in the Govee Home app?";
const MOVED: &str = "Another light answers at its address now.";
const ONLY_READ: &str = "Only read, never changed: it is a ceiling fan, or it can't be told apart from one.";
const NO_PORT: &str = "Can't listen on UDP port 4002, where Govee lights answer. Is another program for them running?";
const NOT_SENT: &str = "The search couldn't be sent. Is this PC on a network?";

/// Where it talks, and how fast its clock runs.
#[derive(Clone, Copy)]
struct Setup {
    search: SocketAddr,
    listen: SocketAddr,
    read: fn(&[u8], IpAddr) -> Result<Found, ReplyError>,
    tick: Duration,
}

type Done = oneshot::Sender<sdk::Result<()>>;

enum Order {
    Look(Done),
    Set { device: String, set: LightSet, done: Done },
}

pub struct Govee {
    setup: Setup,
    /// The line to the task. The task ends when this is dropped.
    orders: Option<mpsc::Sender<Order>>,
}

impl Default for Govee {
    fn default() -> Self {
        let listen = SocketAddr::from((Ipv4Addr::UNSPECIFIED, SCAN_ANSWER_PORT));
        Self { setup: Setup { search: scan().to().into(), listen, read: read_scan, tick: TICK }, orders: None }
    }
}

impl Govee {
    /// Talks to pretend lights on this PC's own loopback addresses, and to nothing else. For tests.
    pub fn on_this_pc(search: SocketAddr, listen: SocketAddr, tick: Duration) -> Self {
        assert!(search.ip().is_loopback() && listen.ip().is_loopback(), "only for this PC");
        Self { setup: Setup { search, listen, read: read_scan_on_this_pc, tick }, orders: None }
    }

    async fn ask(&self, order: impl FnOnce(Done) -> Order) -> sdk::Result<()> {
        let orders = self.orders.as_ref().ok_or(sdk::Error::Offline)?;
        let (done, result) = oneshot::channel();
        orders.send(order(done)).await.map_err(|_| sdk::Error::Offline)?;
        result.await.map_err(|_| sdk::Error::Offline)?
    }
}

impl Plugin for Govee {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, host: &Host) -> sdk::Result<()> {
        if self.orders.as_ref().is_none_or(mpsc::Sender::is_closed) {
            let (orders, to_do) = mpsc::channel(8);
            tokio::spawn(watch(host.clone(), self.setup, to_do));
            self.orders = Some(orders);
        }
        self.ask(Order::Look).await
    }

    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> sdk::Result<()> {
        let device = device.to_owned();
        self.ask(|done| Order::Set { device, set, done }).await
    }

    async fn stop(&mut self) {
        self.orders = None;
    }
}

/// The newest wish for each value. Older ones are never sent.
#[derive(Debug, Default, PartialEq)]
struct Wanted {
    on: Option<bool>,
    tone: Option<Tone>,
    brightness: Option<Brightness>,
}

impl Wanted {
    /// "Off" drops everything else that was waiting: it could switch the light on again.
    /// For the same reason nothing joins an unsent "off", unless it says "on".
    fn add(&mut self, set: &LightState) {
        if set.on == Some(false) {
            *self = Self { on: Some(false), ..Self::default() };
            return;
        }
        if self.on == Some(false) && set.on.is_none() {
            return;
        }
        let color = set.color.map(|c| Tone::Colour(Colour::rgb(c.r, c.g, c.b)));
        // The app's range is wider than Govee's.
        let white = set.kelvin.and_then(|k| Kelvin::new(k.get().clamp(2000, 9000))).map(Tone::Temperature);
        self.on = set.on.or(self.on);
        self.tone = color.or(white).or(self.tone);
        self.brightness = set.brightness.and_then(|b| Brightness::new(b.get())).or(self.brightness);
    }

    /// One message at a time, power first.
    fn take(&mut self) -> Option<Change> {
        let tone = |tone: Tone| match tone {
            Tone::Colour(colour) => Change::Colour(colour),
            Tone::Temperature(kelvin) => Change::Temperature(kelvin),
        };
        self.on
            .take()
            .map(Change::On)
            .or_else(|| self.tone.take().map(tone))
            .or_else(|| self.brightness.take().map(Change::Brightness))
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

struct Light {
    found: Found,
    /// False when another light has answered from its address.
    here: bool,
    /// Once true it stays true: a fan stays a fan.
    read_only: bool,
    /// None until it has answered, or has been silent too often.
    online: Option<bool>,
    silences: usize,
    /// Until when the question that is out may be answered. Without one, a status is not listened to.
    asked: Option<Instant>,
    next_ask: Instant,
    wanted: Wanted,
    next_change: Instant,
    told: LightState,
}

impl Light {
    fn new(found: Found, read_only: bool, now: Instant) -> Self {
        Self {
            found,
            here: true,
            read_only,
            online: None,
            silences: 0,
            asked: None,
            next_ask: now,
            wanted: Wanted::default(),
            next_change: now,
            told: LightState::default(),
        }
    }

    /// Nothing that was waiting is kept: it would come true hours later.
    async fn lose(&mut self, host: &Host, id: &str, why: &str) {
        self.wanted = Wanted::default();
        if self.online != Some(false) {
            self.online = Some(false);
            host.offline(id, why).await;
        }
    }

    async fn only_read(&mut self, host: &Host, id: &str) {
        if !self.read_only {
            self.read_only = true;
            self.wanted = Wanted::default();
            if self.online == Some(true) {
                host.health(id, HealthState::Unsupported, Some(ONLY_READ)).await;
                // The app forgets what a lamp showed while it can't be changed.
                self.told = LightState::default();
            }
        }
    }
}

struct Watch {
    host: Host,
    setup: Setup,
    socket: UdpSocket,
    /// By the light's own id. Never log it.
    lights: HashMap<String, Light>,
    fans: HashSet<Ipv4Addr>,
    /// Who waits for the search to end. None when no search is running.
    searching: Option<Vec<Done>>,
    searches_left: u32,
    search_sent: bool,
    search_at: Instant,
}

async fn watch(host: Host, setup: Setup, mut orders: mpsc::Receiver<Order>) {
    let mut tries = 0;
    let socket = loop {
        if let Ok(socket) = UdpSocket::bind(setup.listen).await {
            break socket;
        }
        let pause = sleep(setup.tick * PAUSES[tries.min(PAUSES.len() - 1)]);
        tries += 1;
        tokio::pin!(pause);
        loop {
            tokio::select! {
                () = &mut pause => break,
                order = orders.recv() => match order {
                    Some(Order::Look(done) | Order::Set { done, .. }) => {
                        let _ = done.send(Err(sdk::Error::other(NO_PORT)));
                    }
                    None => return,
                },
            }
        }
    };
    let mut watch = Watch {
        host,
        setup,
        socket,
        lights: HashMap::new(),
        fans: HashSet::new(),
        searching: None,
        searches_left: 0,
        search_sent: false,
        search_at: Instant::now(),
    };
    watch.search();
    let mut packet = [0; MAX_REPLY + 1];
    loop {
        watch.search_step().await;
        watch.lights_step().await;
        let wake = watch.wake_at();
        tokio::select! {
            got = watch.socket.recv_from(&mut packet) => match got {
                Ok((length, from)) => watch.heard(&packet[..length], from.ip()).await,
                // Windows reports here that some earlier message found nobody.
                Err(_) => sleep(REST_AFTER_ERROR).await,
            },
            order = orders.recv() => match order {
                Some(order) => watch.order(order),
                None => return,
            },
            () = sleep_until(wake) => {}
        }
    }
}

impl Watch {
    fn order(&mut self, order: Order) {
        match order {
            Order::Look(done) => {
                self.search();
                if let Some(waiting) = &mut self.searching {
                    waiting.push(done);
                }
            }
            Order::Set { device, set, done } => {
                // It may have stopped waiting.
                let _ = done.send(self.set(&device, &set));
            }
        }
    }

    fn set(&mut self, device: &str, set: &LightSet) -> sdk::Result<()> {
        let light = self.lights.get_mut(device).ok_or(sdk::Error::Offline)?;
        if light.read_only {
            return Err(sdk::Error::Unsupported);
        }
        if light.online != Some(true) {
            return Err(sdk::Error::Offline);
        }
        light.wanted.add(set.get());
        Ok(())
    }

    /// Starts a search, unless one is running.
    fn search(&mut self) {
        if self.searching.is_none() {
            self.searching = Some(Vec::new());
            (self.searches_left, self.search_sent, self.search_at) = (SEARCH_TIMES, false, Instant::now());
        }
    }

    async fn search_step(&mut self) {
        let now = Instant::now();
        if now < self.search_at {
            return;
        }
        if self.searches_left > 0 {
            self.searches_left -= 1;
            self.search_sent |= self.socket.send_to(scan().body(), self.setup.search).await.is_ok();
            self.search_at = now + self.setup.tick;
        } else if let Some(waiting) = self.searching.take() {
            for done in waiting {
                let result = if self.search_sent { Ok(()) } else { Err(sdk::Error::other(NOT_SENT)) };
                let _ = done.send(result);
            }
            self.search_at = now + self.setup.tick * LOOK_AGAIN;
        } else if self.lights.is_empty() || self.lights.values().any(|light| light.online == Some(false)) {
            self.search();
        } else {
            self.search_at = now + self.setup.tick * LOOK_AGAIN;
        }
    }

    /// Does what is due for each light: gives up on a question, sends a change, or asks how it is.
    async fn lights_step(&mut self) {
        let (now, tick) = (Instant::now(), self.setup.tick);
        for (id, light) in self.lights.iter_mut().filter(|(_, light)| light.here) {
            if light.asked.is_some_and(|until| now >= until) {
                light.asked = None;
                light.next_ask = now + tick * PAUSES[light.silences.min(PAUSES.len() - 1)];
                light.silences += 1;
                if light.silences >= GONE_AFTER {
                    light.lose(&self.host, id, SILENT).await;
                }
            }
            if !light.wanted.is_empty() {
                if now >= light.next_change
                    && let Some(change) = light.wanted.take()
                    && let Ok(message) = light.found.set(change)
                {
                    // Sent once. If it gets lost, the next status shows that.
                    let _ = self.socket.send_to(message.body(), message.to()).await;
                    // A few a second at most, so that a slider doesn't flood the light.
                    light.next_change = now + tick / 4;
                    // An answer that is on its way may be older than this change.
                    (light.asked, light.next_ask) = (None, now + tick / 2);
                }
            } else if light.asked.is_none() && now >= light.next_ask {
                let question = light.found.ask_status();
                // A question that can't go out counts like one that gets no answer.
                let _ = self.socket.send_to(question.body(), question.to()).await;
                light.asked = Some(now + tick * ANSWER_WITHIN);
            }
        }
    }

    fn wake_at(&self) -> Instant {
        let lights = self
            .lights
            .values()
            .filter(|light| light.here)
            .map(|light| if light.wanted.is_empty() { light.asked.unwrap_or(light.next_ask) } else { light.next_change });
        lights.fold(self.search_at, Instant::min)
    }

    async fn heard(&mut self, packet: &[u8], sender: IpAddr) {
        match (self.setup.read)(packet, sender) {
            Ok(found) => self.meet(found).await,
            Err(_) => self.status(packet, sender).await,
        }
    }

    /// An answer to a search.
    async fn meet(&mut self, found: Found) {
        let (address, now) = (found.address(), Instant::now());
        if found.is_read_only() {
            if self.fans.len() < MOST_FANS {
                self.fans.insert(address);
            }
            for (id, light) in &mut self.lights {
                if light.found.address() == address {
                    light.only_read(&self.host, id).await;
                }
            }
        }
        // Without its own id there is no telling it from the next one.
        let Some(id) = found.id().map(|id| id.as_str().to_owned()) else { return };
        let read_only = found.is_read_only() || self.fans.contains(&address) || self.fans.len() >= MOST_FANS;
        if let Some(light) = self.lights.get_mut(&id) {
            if light.found.address() != address || !light.here {
                (light.asked, light.next_ask) = (None, now);
            } else if light.online != Some(true) && light.asked.is_none() {
                // It is there after all, so don't sit out the pause.
                light.next_ask = now;
            }
            (light.found, light.here) = (found, true);
            if read_only {
                light.only_read(&self.host, &id).await;
            }
        } else {
            if self.lights.len() >= MOST {
                return;
            }
            let mut device = Device::light(&id, "Govee light");
            if let Some(model) = found.model() {
                device = device.model(model);
            }
            // The next search tries again.
            if self.host.add(device).await.is_err() {
                return;
            }
            self.lights.insert(id.clone(), Light::new(found, read_only, now));
        }
        // A status doesn't say which light it is from, so one address is one light.
        for (other, light) in &mut self.lights {
            if *other != id && light.here && light.found.address() == address {
                (light.here, light.asked) = (false, None);
                light.lose(&self.host, other, MOVED).await;
            }
        }
    }

    async fn status(&mut self, packet: &[u8], sender: IpAddr) {
        let now = Instant::now();
        for (id, light) in &mut self.lights {
            if !light.here || light.asked.is_none() {
                continue;
            }
            // It refuses every sender but this light's own address.
            let Ok(status) = light.found.read_status(packet, sender) else { continue };
            (light.asked, light.silences, light.next_ask) = (None, 0, now + self.setup.tick * READ_EVERY);
            if light.online != Some(true) {
                light.online = Some(true);
                if light.read_only {
                    self.host.health(id, HealthState::Unsupported, Some(ONLY_READ)).await;
                } else {
                    self.host.online(id).await;
                }
                // The app forgets what a lamp showed while it was gone.
                light.told = LightState::default();
            }
            let state = shown(&status);
            if state != light.told {
                self.host.shows(id, &state).await;
                light.told = state;
            }
            return;
        }
    }
}

/// What the light says, in the app's words. The unknown is left out, so the app keeps what it knew.
fn shown(status: &Status) -> LightState {
    let (color, kelvin) = match status.tone() {
        Some(Tone::Colour(colour)) => {
            let [r, g, b] = colour.channels();
            (Some(Rgb { r, g, b }), None)
        }
        Some(Tone::Temperature(kelvin)) => (None, sdk::Kelvin::try_from(kelvin.get()).ok()),
        None => (None, None),
    };
    let brightness = status.brightness().and_then(|b| sdk::Brightness::try_from(b.get()).ok());
    LightState { on: status.on(), brightness, color, kelvin }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(json: serde_json::Value) -> LightState {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn a_real_search_goes_where_the_guide_says() {
        let setup = Govee::default().setup;
        assert_eq!(setup.search.to_string(), "239.255.255.250:4001");
        assert_eq!(setup.listen.to_string(), "0.0.0.0:4002");
    }

    #[test]
    fn only_the_newest_wish_is_sent_and_off_drops_the_rest() {
        let mut wanted = Wanted::default();
        wanted.add(&set(serde_json::json!({ "brightness": 10, "kelvin": 1000 })));
        wanted.add(&set(serde_json::json!({ "on": true, "brightness": 20 })));
        assert_eq!(wanted.take(), Some(Change::On(true)));
        assert_eq!(wanted.take(), Kelvin::new(2000).map(Change::Temperature));
        assert_eq!(wanted.take(), Brightness::new(20).map(Change::Brightness));
        assert!(wanted.take().is_none() && wanted.is_empty());

        wanted.add(&set(serde_json::json!({ "brightness": 30, "color": "#010203" })));
        wanted.add(&set(serde_json::json!({ "on": false })));
        assert_eq!(wanted.take(), Some(Change::On(false)));
        assert!(wanted.is_empty());
    }
}
