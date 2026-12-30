//! The devices whose keys we have: one thread for each, and a search now and then for the ones that are missing.
//!
//! The user pastes a key without saying whose it is. A device answers only to its own, so we ask all that are there.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use cs_plugin_sdk::prelude::{
    Appliance, CapabilityKind, Device as Shown, Error, HealthState, Host, LightSet, LightState, LogLevel, Phase, Plugin, Result,
    Settings,
};
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;
use zeroize::Zeroizing;

use crate::fryer::{self, Fryer, FryerState};
use crate::lamp::{self, Change, Lamp, Reading, Tone};
use crate::models::{Kind, describe, kind};
use crate::net::{Connection, search};
use crate::search::{Found, PORT};
use crate::{Device, DeviceId, Event, Status, Token};

const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// A change waits this long at most before its thread sees it.
const LISTEN_FOR: Duration = Duration::from_millis(100);
/// Enough for three tries, and a "no" in between.
const TRY_KEY_FOR: Duration = Duration::from_secs(20);
/// Nobody owns this many, and anything on the network can pretend to be one.
const MOST: usize = 64;
const NOT_A_KEY: &str = "That isn't a key. A key has 32 characters, 0 to 9 and a to f.";
const NO_DEVICE: &str = "No device took that key. Is the device switched on, and is the key from the same Mi Home account?";

/// Asks everybody who they are, and these ones directly.
type Search = Arc<dyn Fn(&[Ipv4Addr]) -> io::Result<Vec<Found>> + Send + Sync>;

pub struct MiHome {
    home: Arc<Home>,
}

impl Default for MiHome {
    fn default() -> Self {
        Self::searching(Arc::new(search), PORT)
    }
}

struct Home {
    search: Search,
    port: u16,
    devices: Mutex<HashMap<u32, Running>>,
    /// One search at a time. They would only be in each other's way.
    looking: Mutex<BTreeMap<u32, Ipv4Addr>>,
}

/// What we keep about a device that took its key, by its number.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    key: Zeroizing<String>,
    model: String,
}

enum Tell {
    Set(Change),
    Move(Ipv4Addr),
}

/// The thread of a device. It ends when this is dropped.
struct Running {
    tell: mpsc::Sender<Tell>,
    online: Arc<AtomicBool>,
}

impl Running {
    fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }
}

impl Plugin for MiHome {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light, CapabilityKind::Appliance];

    async fn start(&mut self, host: &Host, _: &Settings) -> Result<()> {
        let (host, home) = (host.clone(), Arc::downgrade(&self.home));
        tokio::spawn(async move {
            loop {
                sleep(LOOK_AGAIN).await;
                let Some(home) = home.upgrade() else { return };
                if home.misses_one(&host).await {
                    home.look(&host).await;
                }
            }
        });
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        self.home.look(host).await;
        self.home.take_new_key(host).await;
        Ok(())
    }

    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> Result<()> {
        let devices = self.home.devices.lock().await;
        let lamp = number(device).and_then(|id| devices.get(&id)).filter(|lamp| lamp.is_online()).ok_or(Error::Offline)?;
        lamp.tell.send(Tell::Set(change(set.get()))).map_err(|_| Error::Offline)
    }

    async fn settings_changed(&mut self, host: &Host, _: &Settings) {
        // It takes seconds, and the lamps have to answer meanwhile.
        let (home, host) = (self.home.clone(), host.clone());
        tokio::spawn(async move { home.take_new_key(&host).await });
    }

    async fn stop(&mut self) {
        self.home.devices.lock().await.clear();
    }
}

impl MiHome {
    fn searching(search: Search, port: u16) -> Self {
        Self { home: Arc::new(Home { search, port, devices: Mutex::default(), looking: Mutex::default() }) }
    }
}

/// Written like the Yeelight plugin does it, so the app sees when both know the same lamp.
fn name(id: u32) -> String {
    format!("0x{id:016x}")
}

fn number(name: &str) -> Option<u32> {
    u32::from_str_radix(name.strip_prefix("0x")?, 16).ok()
}

impl Home {
    async fn kept(&self, host: &Host) -> BTreeMap<u32, Kept> {
        let text = Zeroizing::new(host.secret("keys").await.ok().flatten().unwrap_or_default());
        serde_json::from_str(&text).unwrap_or_default()
    }

    async fn misses_one(&self, host: &Host) -> bool {
        let kept = self.kept(host).await;
        let devices = self.devices.lock().await;
        kept.keys().any(|id| !devices.get(id).is_some_and(Running::is_online))
    }

    /// Finds out who is there, and starts the ones whose keys we have.
    async fn look(&self, host: &Host) {
        let mut addresses = self.looking.lock().await;
        self.look_now(host, &mut addresses).await;
    }

    async fn look_now(&self, host: &Host, addresses: &mut BTreeMap<u32, Ipv4Addr>) {
        let (search, known): (_, Vec<_>) = (self.search.clone(), addresses.values().copied().collect());
        // No network now is no news: the devices already show as offline.
        let Ok(Ok(found)) = spawn_blocking(move || search(&known)).await else { return };
        for one in found.into_iter().take(MOST) {
            addresses.insert(one.device.get(), one.address);
        }
        for (id, kept) in self.kept(host).await {
            self.run(host, id, &kept, addresses.get(&id).copied()).await;
        }
    }

    /// Starts the device, or tells it its new address.
    async fn run(&self, host: &Host, id: u32, kept: &Kept, address: Option<Ipv4Addr>) {
        let mut devices = self.devices.lock().await;
        if let Some(running) = devices.get(&id) {
            if let Some(address) = address.filter(|_| !running.is_online()) {
                // Its thread ends only when we want it to.
                let _ = running.tell.send(Tell::Move(address));
            }
            return;
        }
        let (Some(kind), Some(device)) = (kind(&kept.model), DeviceId::new(id)) else { return };
        let Ok(token) = Token::from_hex(&kept.key) else { return };
        let capability = match kind {
            Kind::Lamp => CapabilityKind::Light,
            Kind::AirFryer => CapabilityKind::Appliance,
        };
        let id_text = name(id);
        if host.add(Shown::new(&id_text, describe(&kept.model), &[capability]).model(&kept.model)).await.is_err() {
            return;
        }
        // Nobody has heard from it yet. It gets its thread when it is found.
        let Some(address) = address else { return host.offline(&id_text, SILENT).await };
        let (tell, told) = mpsc::channel();
        let online = Arc::new(AtomicBool::new(false));
        let line = Line {
            host: host.clone(),
            runtime: Handle::current(),
            id: id_text,
            told,
            online: online.clone(),
            connection: Connection::at(SocketAddrV4::new(address, self.port)),
        };
        let work = move || match kind {
            Kind::Lamp => line.lamp(Lamp::new(device, token)),
            Kind::AirFryer => line.fryer(Fryer::new(device, token)),
        };
        if std::thread::Builder::new().name("device".into()).spawn(work).is_ok() {
            devices.insert(id, Running { tell, online });
        }
    }

    /// Finds the device that a key belongs to, if the user has typed one in.
    async fn take_new_key(&self, host: &Host) {
        let mut addresses = self.looking.lock().await;
        let key = Zeroizing::new(host.secret("key").await.ok().flatten().unwrap_or_default());
        if key.is_empty() {
            return;
        }
        let taken = self.whose(host, &key, &mut addresses).await;
        let trouble = match taken {
            Ok((id, model)) if kind(&model).is_some() => {
                let mut all = self.kept(host).await;
                let kept = Kept { key, model };
                all.insert(id, kept.clone());
                let text = Zeroizing::new(serde_json::to_string(&all).unwrap_or_default());
                match host.set_secret("keys", &text).await {
                    Ok(()) => {
                        // It may have been running with its old key.
                        self.devices.lock().await.remove(&id);
                        self.run(host, id, &kept, addresses.get(&id).copied()).await;
                        None
                    }
                    Err(why) => Some(why.to_string()),
                }
            }
            Ok((_, model)) => {
                Some(format!("The key is right, but Control Spawn can't use this device yet: {}.", describe(&model)))
            }
            Err(why) => Some(why.to_owned()),
        };
        // Used up either way. The form is empty for the next one.
        let _ = host.set_secret("key", "").await;
        if let Some(trouble) = trouble {
            host.log(LogLevel::Warning, trouble).await;
        }
    }

    async fn whose(
        &self,
        host: &Host,
        key: &str,
        addresses: &mut BTreeMap<u32, Ipv4Addr>,
    ) -> std::result::Result<(u32, String), &'static str> {
        Token::from_hex(key).map_err(|_| NOT_A_KEY)?;
        self.look_now(host, addresses).await;
        let mut tries = JoinSet::new();
        {
            let devices = self.devices.lock().await;
            // One that works has its key already.
            for (id, address) in addresses.iter().filter(|(id, _)| !devices.get(id).is_some_and(Running::is_online)) {
                let (Some(device), Ok(token)) = (DeviceId::new(*id), Token::from_hex(key)) else { continue };
                let connection = Connection::at(SocketAddrV4::new(*address, self.port));
                tries.spawn_blocking(move || ask_model(device, token, connection).map(|model| (device.get(), model)));
            }
        }
        while let Some(tried) = tries.join_next().await {
            if let Ok(Some(taken)) = tried {
                // The others are still asking. They end by themselves in a few seconds.
                return Ok(taken);
            }
        }
        Err(NO_DEVICE)
    }
}

/// None when it doesn't take the key. A lamp's first question fits every device: what are you?
fn ask_model(device: DeviceId, token: Token, mut connection: Connection) -> Option<String> {
    let (mut lamp, started) = (Lamp::new(device, token), Instant::now());
    while started.elapsed() < TRY_KEY_FOR {
        for event in connection.step(&mut lamp, LISTEN_FOR)? {
            match event {
                Event::Info(info) => return Some(info.model),
                Event::Status(Status::TokenNotAccepted | Status::Offline(_)) => return None,
                _ => {}
            }
        }
    }
    None
}

const SILENT: &str = "No answer. Is it switched on at the wall?";

/// One device's thread.
struct Line {
    host: Host,
    runtime: Handle,
    id: String,
    told: mpsc::Receiver<Tell>,
    online: Arc<AtomicBool>,
    connection: Connection,
}

impl Line {
    fn lamp(self, lamp: Lamp) {
        let shows = |line: &Line, reading: Reading| line.runtime.block_on(line.host.shows(&line.id, &light(&reading)));
        self.go(lamp, Lamp::set, Lamp::look_now, shows);
    }

    fn fryer(self, fryer: Fryer) {
        let shows = |line: &Line, state: FryerState| line.runtime.block_on(line.host.appliance(&line.id, &appliance(&state)));
        // There is no change for a fryer, and nobody can send one: the app doesn't show it as a light.
        self.go(fryer, |_, _| {}, Fryer::look_now, shows);
    }

    fn go<D: Device>(
        mut self,
        mut device: D,
        set: impl Fn(&mut D, Change),
        look_now: impl Fn(&mut D),
        shows: impl Fn(&Self, D::State),
    ) {
        loop {
            loop {
                match self.told.try_recv() {
                    Ok(Tell::Set(change)) => set(&mut device, change),
                    Ok(Tell::Move(address)) => {
                        self.connection.move_to(address);
                        look_now(&mut device);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            let Some(events) = self.connection.step(&mut device, LISTEN_FOR) else { return };
            for event in events {
                match event {
                    Event::Status(status) => self.status(status),
                    Event::Shows(state) => shows(&self, state),
                    Event::Refused { method, why } => {
                        let text = format!("A device refused {method}: {why}");
                        self.runtime.block_on(self.host.log(LogLevel::Info, text));
                    }
                    Event::NotSupported { .. } => {
                        let why = "It says it is another kind of device now.";
                        self.runtime.block_on(self.host.health(&self.id, HealthState::Unsupported, Some(why)));
                    }
                    Event::Info(_) => {}
                }
            }
        }
    }

    fn status(&self, status: Status) {
        self.online.store(status == Status::Online, Ordering::Relaxed);
        let (state, why) = match status {
            Status::Online => (HealthState::Online, None),
            Status::TokenNotAccepted => {
                let why = "It doesn't take its key any more. That happens when it was added to Mi Home again. Paste the new key \
                           on the Plugins page.";
                (HealthState::NeedsSetup, Some(why))
            }
            Status::Offline(_) => (HealthState::Offline, Some(SILENT)),
        };
        self.runtime.block_on(self.host.health(&self.id, state, why));
    }
}

fn change(set: &LightState) -> Change {
    let tone = match (set.color, set.kelvin) {
        (Some(color), _) => {
            let color = lamp::Rgb { r: color.r, g: color.g, b: color.b };
            // A white that is mixed from colours is much dimmer than the lamp's own.
            Some(lamp::Kelvin::closest_to(color).map_or(Tone::Color(color), Tone::White))
        }
        (None, Some(kelvin)) => lamp::Kelvin::new(kelvin.get().clamp(1700, 6500)).ok().map(Tone::White),
        (None, None) => None,
    };
    Change { on: set.on, brightness: set.brightness.and_then(|b| lamp::Brightness::new(b.get()).ok()), tone }
}

fn light(reading: &Reading) -> LightState {
    let [_, r, g, b] = reading.rgb.to_be_bytes();
    LightState {
        on: Some(reading.on),
        brightness: u8::try_from(reading.brightness).ok().and_then(|b| b.try_into().ok()),
        color: (reading.mode == 1).then_some(cs_plugin_sdk::prelude::Rgb { r, g, b }),
        kelvin: u16::try_from(reading.kelvin).ok().filter(|_| reading.is_white()).and_then(|k| k.try_into().ok()),
    }
}

fn appliance(state: &FryerState) -> Appliance {
    let phase = match state.phase {
        fryer::Phase::Idle => Phase::Idle,
        fryer::Phase::Scheduled => Phase::Scheduled,
        fryer::Phase::Preheating => Phase::Preheating,
        fryer::Phase::Cooking => Phase::Cooking,
        fryer::Phase::Paused => Phase::Paused,
        fryer::Phase::Done => Phase::Done,
        fryer::Phase::Fault => Phase::Fault,
        fryer::Phase::Unknown => Phase::Unknown,
    };
    let whole = |value: Option<f64>, most: f64| value.filter(|v| (0.0..=most).contains(v)).map(|v| v.round() as u16);
    // What it left over from last time isn't news while it does nothing.
    let busy = !matches!(state.phase, fryer::Phase::Idle | fryer::Phase::Unknown);
    let (heat, left) = (whole(state.target_temperature, 400.0), whole(state.minutes_left, 2880.0));
    let mut shown = Appliance::new(phase, heat.filter(|_| busy), left.filter(|_| busy)).unwrap_or_default();
    shown.turn_food = state.turn_food;
    shown
}

#[cfg(test)]
mod tests;
