//! The plugin's line to the app.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cs_ipc::line;
use cs_ipc::rpc::{Message, RpcError};
use cs_model::{Appliance, Battery, CapabilityKind, LightState, Network, Pointer, Switch, Zones};
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::{self as msg, HealthState, HexBytes, HidDevice, LogLevel, ToHost};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};

use crate::{Error, Result};

/// A little under the host's 20 a second. The two clocks don't start their seconds at the same time.
const REQUESTS_PER_SECOND: usize = 15;
/// For the program of `local.service`, a little under the host's 600.
const SERVICE_REQUESTS_PER_SECOND: usize = 550;
const NOTIFICATIONS_PER_SECOND: usize = 80;
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// A device, as you tell the app about it. `id` is your own name for it, such as its serial number. It has to stay the
/// same after a restart, because the user's choices hang on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device(msg::DeviceAdd);

impl Device {
    pub fn new(id: impl Into<String>, name: impl Into<String>, capabilities: &[CapabilityKind]) -> Self {
        Self(msg::DeviceAdd { id: id.into(), name: name.into(), model: None, capabilities: capabilities.to_vec() })
    }

    pub fn light(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::new(id, name, &[CapabilityKind::Light])
    }

    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.0.model = Some(model.into());
        self
    }
}

type Pending = HashMap<u64, oneshot::Sender<std::result::Result<Value, RpcError>>>;

#[derive(Debug, Default)]
struct Waiting {
    last_id: u64,
    pending: Pending,
}

/// Never sends more than `most` in any one second.
#[derive(Debug)]
struct Pacer {
    most: usize,
    sent: tokio::sync::Mutex<VecDeque<Instant>>,
}

impl Pacer {
    fn new(most: usize) -> Self {
        Self { most, sent: tokio::sync::Mutex::default() }
    }

    async fn turn(&self) {
        let mut sent = self.sent.lock().await;
        if sent.len() >= self.most
            && let Some(oldest) = sent.pop_front()
        {
            sleep_until(oldest + Duration::from_millis(1050)).await;
        }
        sent.push_back(Instant::now());
    }
}

/// Cheap to clone, so every task of yours can have one.
#[derive(Debug, Clone)]
pub struct Host {
    lines: mpsc::Sender<Vec<u8>>,
    waiting: Arc<Mutex<Waiting>>,
    requests: Arc<Pacer>,
    services: Arc<Pacer>,
    notifications: Arc<Pacer>,
}

impl Host {
    pub(crate) fn new(lines: mpsc::Sender<Vec<u8>>) -> Self {
        Self {
            lines,
            waiting: Arc::default(),
            requests: Arc::new(Pacer::new(REQUESTS_PER_SECOND)),
            services: Arc::new(Pacer::new(SERVICE_REQUESTS_PER_SECOND)),
            notifications: Arc::new(Pacer::new(NOTIFICATIONS_PER_SECOND)),
        }
    }

    /// Tells the app about a device. Telling it again is fine, and updates the name.
    pub async fn add(&self, device: Device) -> Result<()> {
        self.request(ToHost::DeviceAdd, &device.0).await.map(drop)
    }

    /// The device is gone for good. For one that is only switched off, use [`Host::offline`].
    pub async fn remove(&self, device: &str) {
        self.notify_host(ToHost::DeviceRemove, &msg::DeviceRemove { device: device.into() }).await;
    }

    /// The device is there. For a lamp that was away, say this first, and then what it shows with [`Host::shows`].
    pub async fn online(&self, device: &str) {
        self.health(device, HealthState::Online, None).await;
    }

    /// `why` is for the user: "Is it plugged in?"
    ///
    /// When you lose a lamp, forget every change that still waits for it. Kept, it would come true hours later, over
    /// what somebody did at the switch. The app remembers what was asked, and decides what to send when the lamp is
    /// back.
    pub async fn offline(&self, device: &str, why: &str) {
        self.health(device, HealthState::Offline, Some(why)).await;
    }

    /// Any state but online and slow means the lamp is away: what [`Host::offline`] and [`Host::shows`] say about that
    /// holds for it too.
    pub async fn health(&self, device: &str, state: HealthState, reason: Option<&str>) {
        let health = msg::DeviceHealth { device: device.into(), state, reason: reason.map(Into::into) };
        self.notify_host(ToHost::DeviceHealth, &health).await;
    }

    /// What a lamp shows now. Send what you know; the app keeps the rest. Never guess.
    ///
    /// After a lamp was away, say what it shows once it is back, even if nothing changed: until you do, the app sends
    /// it nothing that was waiting. Say it after its health, and only what you have just read from the lamp, never what
    /// you remember from before. If you only call this on a change, forget what you said last when you lose the lamp.
    pub async fn shows(&self, device: &str, state: &LightState) {
        self.update(device, CapabilityKind::Light, state).await;
    }

    /// The battery, whole each time. Leave out what the device doesn't measure.
    pub async fn battery(&self, device: &str, state: &Battery) {
        self.update(device, CapabilityKind::Battery, state).await;
    }

    /// How a mouse is set, whole each time.
    pub async fn pointer(&self, device: &str, state: &Pointer) {
        self.update(device, CapabilityKind::Pointer, state).await;
    }

    /// How a router is connected, whole each time.
    pub async fn network(&self, device: &str, state: &Network) {
        self.update(device, CapabilityKind::Network, state).await;
    }

    /// What a fryer or an oven does, whole each time.
    pub async fn appliance(&self, device: &str, state: &Appliance) {
        self.update(device, CapabilityKind::Appliance, state).await;
    }

    /// What a plug says, whole each time.
    pub async fn switch(&self, device: &str, state: &Switch) {
        self.update(device, CapabilityKind::Switch, state).await;
    }

    /// The lights of a device, whole each time.
    pub async fn zones(&self, device: &str, state: &Zones) {
        self.update(device, CapabilityKind::Zones, state).await;
    }

    async fn update(&self, device: &str, capability: CapabilityKind, state: &impl Serialize) {
        if let Ok(Value::Object(state)) = serde_json::to_value(state) {
            self.notify_host(ToHost::StateUpdate, &msg::StateUpdate { device: device.into(), capability, state }).await;
        }
    }

    /// Something happened that a rule may wait for, such as `finished`.
    pub async fn event(&self, event: &str, device: Option<&str>) {
        let event = msg::EventEmit { event: event.into(), device: device.map(Into::into) };
        self.notify_host(ToHost::EventEmit, &event).await;
    }

    /// Reads one of the secrets your manifest declares. None when the user hasn't typed it in.
    pub async fn secret(&self, name: &str) -> Result<Option<String>> {
        let value = self.request(ToHost::SecretGet, &msg::SecretGet { name: name.into() }).await?;
        let secret: msg::Secret = serde_json::from_value(value).map_err(|_| Error::other("The app sent no secret."))?;
        Ok(secret.value)
    }

    pub async fn set_secret(&self, name: &str, value: &str) -> Result<()> {
        self.request(ToHost::SecretSet, &msg::SecretSet { name: name.into(), value: value.into() }).await.map(drop)
    }

    /// Shows a notification. Your manifest has to ask for `notifications`.
    pub async fn notify(&self, title: &str, text: &str) -> Result<()> {
        self.request(ToHost::Notify, &msg::Notify { title: title.into(), text: text.into() }).await.map(drop)
    }

    /// The USB devices your manifest names that are plugged in now.
    pub async fn usb(&self) -> Result<Vec<HidDevice>> {
        let value = self.request(ToHost::HidList, &json!({})).await?;
        let found: msg::HidDevices = serde_json::from_value(value).map_err(|_| Error::other("The app sent no list."))?;
        Ok(found.devices)
    }

    /// Sends one message to a USB device and waits for its answer. The app does the sending, and refuses everything
    /// that isn't on its list for your protocol.
    pub async fn ask_usb(&self, device: &HidDevice, message: &[u8]) -> Result<Vec<u8>> {
        let ask = msg::HidRequest { device: device.id.clone(), message: HexBytes(message.to_vec()) };
        let value = self.request(ToHost::HidRequest, &ask).await?;
        let answer: msg::HidAnswer = serde_json::from_value(value).map_err(|_| Error::other("The app sent no answer."))?;
        Ok(answer.message.0)
    }

    /// Talks to the program your manifest names in `local.service`: sends whole messages, and gives back what arrives
    /// within `wait`, 2 seconds at most. That can be nothing. `fresh` starts a new connection.
    pub async fn ask_service(&self, message: &[u8], fresh: bool, wait: Duration) -> Result<Vec<u8>> {
        let wait_ms = wait.as_millis().try_into().unwrap_or(u16::MAX);
        let ask = msg::ServiceRequest { fresh, message: HexBytes(message.to_vec()), wait_ms };
        let value = self.request(ToHost::ServiceRequest, &ask).await?;
        let answer: msg::ServiceAnswer = serde_json::from_value(value).map_err(|_| Error::other("The app sent no answer."))?;
        Ok(answer.received.0)
    }

    /// Goes to your plugin's log. Don't put keys or passwords in it.
    pub async fn log(&self, level: LogLevel, text: impl Into<String>) {
        self.notify_host(ToHost::Log, &msg::Log { level, text: text.into() }).await;
    }

    async fn request(&self, method: ToHost, params: &impl Serialize) -> Result<Value> {
        let budget = if method == ToHost::ServiceRequest { &self.services } else { &self.requests };
        budget.turn().await;
        let (answer, answered) = oneshot::channel();
        let id = {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            waiting.last_id += 1;
            let id = waiting.last_id;
            waiting.pending.insert(id, answer);
            id
        };
        let sent = self.send(&Message::Request { id, method: method.as_str().into(), params: json!(params) }).await;
        let answer = if sent { timeout(ANSWER_WITHIN, answered).await.ok().and_then(std::result::Result::ok) } else { None };
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).pending.remove(&id);
        answer.ok_or_else(|| Error::other("The app didn't answer."))?.map_err(|e| match e.code {
            code::OFFLINE => Error::Offline,
            _ => Error::Other(e.message),
        })
    }

    async fn notify_host(&self, method: ToHost, params: &impl Serialize) {
        self.notifications.turn().await;
        self.send(&Message::Notification { method: method.as_str().into(), params: json!(params) }).await;
    }

    /// False when the app has gone, or the message is too long for the pipe.
    pub(crate) async fn send(&self, message: &Message) -> bool {
        match line::encode(message) {
            Ok(line) => self.lines.send(line).await.is_ok(),
            Err(_) => false,
        }
    }

    pub(crate) fn answered(&self, id: u64, result: std::result::Result<Value, RpcError>) {
        let answer = self.waiting.lock().unwrap_or_else(PoisonError::into_inner).pending.remove(&id);
        if let Some(answer) = answer {
            // It may have stopped waiting a moment ago.
            let _ = answer.send(result);
        }
    }
}
