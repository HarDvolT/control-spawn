//! The conversation with one running plugin, from `initialize` until it ends.
//!
//! Nothing a plugin sends is trusted. It can only name its own devices, only use what its manifest declares, and has
//! no method for a fan. Bytes and the time go in; bytes to send and events come out.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::{self, Message, RpcError};
use cs_model::{
    Appliance, Battery, CapabilityKind, DeviceId, LightSet, LightState, Network, PluginId, Pointer, Switch, Zones, turns_text,
};
use cs_plugin_protocol::manifest::Manifest;
use cs_plugin_protocol::messages::{self as msg, HealthState, HexBytes, LogLevel, ToHost, ToPlugin, params};
use cs_plugin_protocol::{PROTOCOL_VERSION, code, limits};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::lifecycle::Moment;
use crate::limits::{InFlight, Liveness, Patience, Pulse, RateLimit};

/// More than this waiting to be sent means the plugin has stopped reading.
const MOST_UNSENT: usize = 256;
/// A shorter secret would black out ordinary words in the log.
const SHORTEST_SECRET: usize = 4;
/// A plugin that sets a new secret all the time must not fill our memory, or make every log line slow.
const SECRETS_HIDDEN: usize = 32;

/// What the manifest declared and the user agreed to.
#[derive(Debug, Clone)]
pub struct Allowed {
    pub id: PluginId,
    pub capabilities: Vec<CapabilityKind>,
    pub secrets: BTreeSet<String>,
    pub notifications: bool,
    /// Which devices is for the core to check, because it opens them.
    pub hid: bool,
    /// Which one is for the core to know, because it does the talking.
    pub service: bool,
}

impl From<&Manifest> for Allowed {
    fn from(m: &Manifest) -> Self {
        Self {
            id: m.id.clone(),
            capabilities: m.provides.capabilities.clone(),
            secrets: m.permissions.secrets.clone(),
            notifications: m.permissions.notifications,
            hid: !m.permissions.hid.is_empty(),
            service: m.permissions.local_service.is_some(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Ready {
        sdk: String,
    },
    /// New, or the same device with new details.
    Added {
        device: DeviceId,
        name: String,
        model: Option<String>,
        capabilities: Vec<CapabilityKind>,
    },
    Removed(DeviceId),
    Health {
        device: DeviceId,
        state: HealthState,
        reason: Option<String>,
    },
    /// All we know about the lamp now, not only what changed.
    Light {
        device: DeviceId,
        state: LightState,
    },
    Battery {
        device: DeviceId,
        state: Battery,
    },
    Pointer {
        device: DeviceId,
        state: Pointer,
    },
    Network {
        device: DeviceId,
        state: Network,
    },
    Appliance {
        device: DeviceId,
        state: Appliance,
    },
    Switch {
        device: DeviceId,
        state: Switch,
    },
    Zones {
        device: DeviceId,
        state: Zones,
    },
    Happened {
        event: String,
        device: Option<DeviceId>,
    },
    Log {
        level: LogLevel,
        text: String,
    },
    /// Answer with [`Session::answer`].
    Asks {
        id: u64,
        ask: Ask,
    },
    /// The end of a call made with [`Session::light`], [`Session::colors`], [`Session::switch_off`] or
    /// [`Session::discover`].
    Answered {
        call: u64,
        result: Result<(), RpcError>,
    },
    /// Always the last one. The process has to go now, if it hasn't.
    Over(Ending),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    SecretGet(String),
    SecretSet(msg::SecretSet),
    Notify(msg::Notify),
    HidList,
    HidRequest(msg::HidRequest),
    Service(msg::ServiceRequest),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Ending {
    #[error("it was turned off")]
    Stopped,
    #[error("it didn't start within {} seconds", limits::START_WITHIN.as_secs())]
    NeverReady,
    #[error("it said it can do something its manifest doesn't")]
    Overreach,
    #[error("it couldn't start: {0}")]
    Refused(String),
    #[error("it stopped answering")]
    Frozen,
    #[error("it kept breaking the rules")]
    BrokeRules,
    #[error("it sent something unreadable: {0}")]
    Unreadable(line::LineError),
    #[error("it stopped by itself")]
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting { until: Moment },
    Running,
    Stopping { until: Moment },
    Over,
}

#[derive(Debug, Clone, Copy)]
struct Waiting {
    method: ToPlugin,
    /// Pings have none: [`Liveness`] counts those.
    until: Option<Moment>,
}

#[derive(Debug)]
struct Known {
    id: DeviceId,
    capabilities: Vec<CapabilityKind>,
    light: LightState,
    /// Not reachable: its last health said neither online nor slow. The core counts the same states.
    away: bool,
    /// The next light state is passed on even if it is the same. The core waits for it after an absence.
    again: bool,
}

#[derive(Debug)]
pub struct Session {
    allowed: Allowed,
    phase: Phase,
    decoder: LineDecoder,
    next_id: u64,
    waiting: BTreeMap<u64, Waiting>,
    asked: BTreeMap<u64, Ask>,
    /// By the plugin's own name for the device.
    devices: BTreeMap<String, Known>,
    requests: RateLimit,
    services: RateLimit,
    notifications: RateLimit,
    in_flight: InFlight,
    patience: Patience,
    liveness: Liveness,
    /// The newest ones seen in this run, so they can be blacked out of the log.
    secrets: VecDeque<String>,
    /// Changed before it was ready for them.
    late_settings: Option<Map<String, Value>>,
    out: VecDeque<Vec<u8>>,
    events: VecDeque<Event>,
}

impl Session {
    /// The pipe is open. `data_dir` and `settings` go to the plugin with `initialize`.
    pub fn new(allowed: Allowed, data_dir: String, settings: Map<String, Value>, now: Moment) -> Self {
        let hello = msg::Initialize { protocol: PROTOCOL_VERSION, plugin_id: allowed.id.clone(), data_dir, settings };
        let mut session = Self {
            allowed,
            phase: Phase::Starting { until: now + limits::START_WITHIN },
            decoder: LineDecoder::default(),
            next_id: 1,
            waiting: BTreeMap::new(),
            asked: BTreeMap::new(),
            devices: BTreeMap::new(),
            requests: RateLimit::default(),
            services: RateLimit::new(limits::SERVICE_REQUESTS_PER_SECOND),
            notifications: RateLimit::new(limits::NOTIFICATIONS_PER_SECOND),
            in_flight: InFlight::default(),
            patience: Patience::default(),
            liveness: Liveness::default(),
            secrets: VecDeque::new(),
            late_settings: None,
            out: VecDeque::new(),
            events: VecDeque::new(),
        };
        session.request(ToPlugin::Initialize, &hello, None);
        session
    }

    pub fn is_over(&self) -> bool {
        self.phase == Phase::Over
    }

    /// The next bytes to send, one whole line at a time.
    pub fn next_output(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// When [`Session::tick`] has to be called next, if nothing else happens.
    pub fn wake_at(&self) -> Option<Moment> {
        let phase = match self.phase {
            Phase::Over => return None,
            Phase::Starting { until } | Phase::Stopping { until } => Some(until),
            Phase::Running => Some(self.liveness.next_check()),
        };
        self.waiting.values().filter_map(|w| w.until).chain(phase).min()
    }

    pub fn tick(&mut self, now: Moment) {
        match self.phase {
            Phase::Over => return,
            Phase::Starting { until } if now >= until => return self.end(Ending::NeverReady),
            Phase::Stopping { until } if now >= until => return self.end(Ending::Stopped),
            Phase::Running => match self.liveness.check(now) {
                Pulse::Fine => {}
                Pulse::PingNow => {
                    self.request(ToPlugin::Ping, &json!({}), None);
                }
                Pulse::Frozen => return self.end(Ending::Frozen),
            },
            Phase::Starting { .. } | Phase::Stopping { .. } => {}
        }
        let late: Vec<u64> = self.waiting.iter().filter(|(_, w)| w.until.is_some_and(|t| now >= t)).map(|(id, _)| *id).collect();
        for call in late {
            self.waiting.remove(&call);
            let error = RpcError::new(code::OFFLINE, "It didn't answer in time.");
            self.events.push_back(Event::Answered { call, result: Err(error) });
        }
    }

    /// Changes a lamp. The answer comes as [`Event::Answered`] with this number.
    pub fn light(&mut self, device: &DeviceId, set: &LightSet, now: Moment) -> Result<u64, RpcError> {
        let known = self.devices.get(device.local()).filter(|d| d.id == *device);
        if !known.is_some_and(|d| d.capabilities.contains(&CapabilityKind::Light)) {
            return Err(RpcError::new(code::OFFLINE, "That lamp isn't there."));
        }
        let Ok(Value::Object(args)) = serde_json::to_value(set) else {
            return Err(RpcError::new(rpc::code::INTERNAL, "That change can't be sent."));
        };
        let command = msg::DeviceCommand {
            device: device.local().to_owned(),
            capability: CapabilityKind::Light,
            action: "set".into(),
            args,
        };
        self.call(ToPlugin::DeviceCommand, &command, now + limits::REPLY_WITHIN)
    }

    /// Three bytes for each light. The answer comes as [`Event::Answered`] with this number.
    pub fn colors(&mut self, device: &DeviceId, colors: HexBytes, now: Moment) -> Result<u64, RpcError> {
        let known = self.devices.get(device.local()).filter(|d| d.id == *device);
        if !known.is_some_and(|d| d.capabilities.contains(&CapabilityKind::Zones)) {
            return Err(RpcError::new(code::OFFLINE, "Those lights aren't there."));
        }
        self.call(ToPlugin::Colors, &msg::Colors { device: device.local().to_owned(), colors }, now + limits::REPLY_WITHIN)
    }

    /// Turns a plug off. There is nothing to turn one on with. The answer comes as [`Event::Answered`] with this number.
    pub fn switch_off(&mut self, device: &DeviceId, now: Moment) -> Result<u64, RpcError> {
        let known = self.devices.get(device.local()).filter(|d| d.id == *device);
        if !known.is_some_and(|d| d.capabilities.contains(&CapabilityKind::Switch)) {
            return Err(RpcError::new(code::OFFLINE, "That plug isn't there."));
        }
        let off = msg::SwitchOff { device: device.local().to_owned() };
        self.call(ToPlugin::SwitchOff, &off, now + limits::REPLY_WITHIN)
    }

    /// "Find devices". What it finds comes as [`Event::Added`].
    pub fn discover(&mut self, now: Moment) -> Result<u64, RpcError> {
        self.call(ToPlugin::Discover, &json!({}), now + limits::DISCOVER_WITHIN)
    }

    /// All settings, not only the new ones.
    pub fn settings_changed(&mut self, settings: Map<String, Value>) {
        match self.phase {
            Phase::Running => {
                let params = json!(msg::SettingsChanged { settings });
                self.send(&Message::Notification { method: ToPlugin::SettingsChanged.as_str().into(), params });
            }
            // It was sent the old ones with `initialize`, and may be working with them by now.
            Phase::Starting { .. } => self.late_settings = Some(settings),
            Phase::Stopping { .. } | Phase::Over => {}
        }
    }

    /// Asks it to stop. It gets 5 seconds, then the process has to be ended.
    pub fn stop(&mut self, now: Moment) {
        match self.phase {
            Phase::Over | Phase::Stopping { .. } => {}
            Phase::Starting { .. } | Phase::Running => {
                self.give_up_calls("The plugin is being turned off.");
                self.phase = Phase::Stopping { until: now + limits::STOP_WITHIN };
                self.request(ToPlugin::Shutdown, &json!({}), None);
            }
        }
    }

    /// The answer to an [`Event::Asks`]. For [`Ask::SecretGet`] it is a [`msg::Secret`], for [`Ask::HidList`]
    /// [`msg::HidDevices`], for [`Ask::HidRequest`] a [`msg::HidAnswer`], for [`Ask::Service`] a [`msg::ServiceAnswer`], and for the
    /// others `{}`.
    pub fn answer(&mut self, id: u64, result: Result<Value, RpcError>) {
        let Some(ask) = self.asked.remove(&id) else { return };
        self.in_flight.end();
        if let (Ask::SecretGet(_), Ok(value)) = (&ask, &result)
            && let Some(secret) = value.get("value").and_then(Value::as_str)
        {
            self.keep_out_of_log(secret);
        }
        self.reply(id, result);
    }

    /// The pipe closed, or the process ended.
    pub fn closed(&mut self) {
        match self.phase {
            Phase::Over => {}
            Phase::Stopping { .. } => self.end(Ending::Stopped),
            Phase::Starting { .. } | Phase::Running => self.end(Ending::Closed),
        }
    }

    pub fn received(&mut self, bytes: &[u8], now: Moment) {
        if self.is_over() {
            return;
        }
        self.decoder.push(bytes);
        while !self.is_over() {
            match self.decoder.next_line() {
                Ok(Some(line)) if line.is_empty() => {}
                Ok(Some(line)) => self.line(&line, now),
                Ok(None) => break,
                Err(error) => self.end(Ending::Unreadable(error)),
            }
        }
    }

    fn line(&mut self, line: &str, now: Moment) {
        match Message::parse(line) {
            Ok(Message::Request { id, method, params }) => {
                let busy_line = self.allowed.service && method == ToHost::ServiceRequest.as_str();
                let budget = if busy_line { &mut self.services } else { &mut self.requests };
                if let Err(error) = budget.allow(now) {
                    self.reply(id, Err(error));
                    self.bad(now);
                } else if let Some(result) = self.asks(id, &method, params) {
                    self.reply(id, result);
                }
            }
            Ok(Message::Notification { method, params }) => {
                if self.notifications.allow(now).is_err() {
                    self.bad(now);
                } else if self.phase == Phase::Running
                    && let Err(error) = self.tells(&method, params)
                {
                    // There is nobody to answer, but the author will look in the log.
                    self.warn(&format!("{method}: {}", error.message));
                }
            }
            Ok(Message::Reply { id, result }) => self.replied(id, result, now),
            Err(error) => {
                let id = if let rpc::BadMessage::Invalid { id, .. } = &error { *id } else { None };
                match id {
                    Some(id) => self.reply(id, Err(error.to_error())),
                    None => self.warn(&error.to_string()),
                }
                self.bad(now);
            }
        }
    }

    /// A request from the plugin. None when the answer comes later, through [`Session::answer`].
    fn asks(&mut self, id: u64, method: &str, value: Value) -> Option<Result<Value, RpcError>> {
        let Some(method) = ToHost::find(method).filter(|m| m.is_request()) else {
            return Some(Err(RpcError::new(rpc::code::METHOD_NOT_FOUND, format!("There is no method {}.", clean(method, 60)))));
        };
        if self.phase != Phase::Running {
            return Some(Err(RpcError::new(rpc::code::INVALID_REQUEST, "The plugin isn't running yet, or any more.")));
        }
        let ask = match method {
            ToHost::DeviceAdd => return Some(params(value).and_then(|add| self.add(add))),
            ToHost::SecretGet => params::<msg::SecretGet>(value).and_then(|get| {
                self.may_use_secret(&get.name)?;
                Ok(Ask::SecretGet(get.name))
            }),
            ToHost::SecretSet => params::<msg::SecretSet>(value).and_then(|set| {
                self.may_use_secret(&set.name)?;
                if set.value.len() > limits::LONGEST_SECRET {
                    return Err(RpcError::new(rpc::code::INVALID_PARAMS, "That secret is too long."));
                }
                // Also when it is refused further on: the plugin may well write in the log what it couldn't save.
                self.keep_out_of_log(&set.value);
                Ok(Ask::SecretSet(set))
            }),
            ToHost::Notify => params::<msg::Notify>(value).and_then(|n| {
                if !self.allowed.notifications {
                    return Err(RpcError::new(code::NOT_ALLOWED, "The manifest doesn't ask for notifications."));
                }
                Ok(Ask::Notify(msg::Notify { title: self.text(&n.title, 80), text: self.text(&n.text, 300) }))
            }),
            ToHost::HidList => self.may_use_hid().map(|()| Ask::HidList),
            ToHost::HidRequest => self.may_use_hid().and_then(|()| params::<msg::HidRequest>(value)).map(Ask::HidRequest),
            ToHost::ServiceRequest if !self.allowed.service => {
                Err(RpcError::new(code::NOT_ALLOWED, "The manifest doesn't declare that program."))
            }
            ToHost::ServiceRequest => params::<msg::ServiceRequest>(value).map(Ask::Service),
            // Not requests, so `find` and the filter above never let them through.
            ToHost::DeviceRemove | ToHost::DeviceHealth | ToHost::StateUpdate | ToHost::EventEmit | ToHost::Log => {
                Err(RpcError::new(rpc::code::METHOD_NOT_FOUND, "That isn't a request."))
            }
        };
        let begun = ask.and_then(|ask| {
            if self.asked.contains_key(&id) {
                return Err(RpcError::new(rpc::code::INVALID_REQUEST, "That id is already in use."));
            }
            self.in_flight.begin().map(|()| ask)
        });
        match begun {
            Ok(ask) => {
                self.asked.insert(id, ask.clone());
                self.events.push_back(Event::Asks { id, ask });
                None
            }
            Err(error) => Some(Err(error)),
        }
    }

    fn add(&mut self, add: msg::DeviceAdd) -> Result<Value, RpcError> {
        let id = self.allowed.id.device(&add.id).map_err(|e| RpcError::new(rpc::code::INVALID_PARAMS, e.to_string()))?;
        if add.capabilities.is_empty() {
            return Err(RpcError::new(rpc::code::INVALID_PARAMS, "A device has to do something."));
        }
        if let Some(extra) = add.capabilities.iter().find(|c| !self.allowed.capabilities.contains(c)) {
            return Err(RpcError::new(code::NOT_ALLOWED, format!("The manifest doesn't declare {extra}.")));
        }
        if !self.devices.contains_key(&add.id) && self.devices.len() >= limits::DEVICES {
            return Err(RpcError::new(code::NOT_ALLOWED, "That is too many devices."));
        }
        let name = Some(self.text(&add.name, 80)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Unnamed device".into());
        let model = add.model.map(|m| self.text(&m, 80)).filter(|m| !m.is_empty());
        // Found again: what we knew about its light still holds.
        let before = self.devices.remove(&add.id).map(|known| (known.light, known.away, known.again));
        let (light, away, again) = before.unwrap_or_default();
        let known = Known { id: id.clone(), capabilities: add.capabilities.clone(), light, away, again };
        self.devices.insert(add.id, known);
        let full = json!(msg::Added { device: id.to_string() });
        self.events.push_back(Event::Added { device: id, name, model, capabilities: add.capabilities });
        Ok(full)
    }

    fn tells(&mut self, method: &str, value: Value) -> Result<(), RpcError> {
        let unknown = || RpcError::new(rpc::code::METHOD_NOT_FOUND, "There is no such notification.");
        match ToHost::find(method).ok_or_else(unknown)? {
            ToHost::DeviceRemove => {
                let gone: msg::DeviceRemove = params(value)?;
                let known = self.devices.remove(&gone.device).ok_or_else(not_yours)?;
                self.events.push_back(Event::Removed(known.id));
            }
            ToHost::DeviceHealth => {
                let health: msg::DeviceHealth = params(value)?;
                let known = self.devices.get_mut(&health.device).ok_or_else(not_yours)?;
                known.away = !matches!(health.state, HealthState::Online | HealthState::Slow);
                known.again |= known.away;
                let device = known.id.clone();
                let reason = health.reason.map(|r| self.text(&r, 200)).filter(|r| !r.is_empty());
                self.events.push_back(Event::Health { device, state: health.state, reason });
            }
            ToHost::StateUpdate => {
                let update: msg::StateUpdate = params(value)?;
                let known = self.devices.get_mut(&update.device).ok_or_else(not_yours)?;
                if !known.capabilities.contains(&update.capability) {
                    return Err(RpcError::new(code::NOT_ALLOWED, format!("That device has no {}.", update.capability)));
                }
                // One bad value refuses the whole update: half a state would be a guess.
                let (device, state) = (known.id.clone(), Value::Object(update.state));
                match update.capability {
                    CapabilityKind::Light => {
                        let news: LightSet = params(state)?;
                        // Merged first: what the lamp leaves out is still what we knew.
                        if merge(&mut known.light, news.get()) || known.again {
                            self.events.push_back(Event::Light { device, state: known.light.clone() });
                        }
                        // One said while it is still away doesn't count: the first after it is back must get through.
                        known.again = known.away;
                    }
                    // These are read whole each time, so there is nothing to keep from before.
                    CapabilityKind::Battery => self.events.push_back(Event::Battery { device, state: params(state)? }),
                    CapabilityKind::Pointer => self.events.push_back(Event::Pointer { device, state: params(state)? }),
                    CapabilityKind::Network => self.events.push_back(Event::Network { device, state: params(state)? }),
                    CapabilityKind::Appliance => self.events.push_back(Event::Appliance { device, state: params(state)? }),
                    CapabilityKind::Switch => self.events.push_back(Event::Switch { device, state: params(state)? }),
                    CapabilityKind::Zones => self.events.push_back(Event::Zones { device, state: params(state)? }),
                    other => return Err(RpcError::new(code::NOT_ALLOWED, format!("{other} can't be shown yet."))),
                }
            }
            ToHost::EventEmit => {
                let emit: msg::EventEmit = params(value)?;
                let device = match emit.device {
                    Some(local) => Some(self.devices.get(&local).ok_or_else(not_yours)?.id.clone()),
                    None => None,
                };
                self.events.push_back(Event::Happened { event: self.text(&emit.event, 80), device });
            }
            ToHost::Log => {
                let log: msg::Log = params(value)?;
                self.events.push_back(Event::Log { level: log.level, text: self.text(&log.text, 1000) });
            }
            ToHost::DeviceAdd
            | ToHost::SecretGet
            | ToHost::SecretSet
            | ToHost::Notify
            | ToHost::HidList
            | ToHost::HidRequest
            | ToHost::ServiceRequest => {
                return Err(RpcError::new(rpc::code::INVALID_REQUEST, "That needs an id, because it gets an answer."));
            }
        }
        Ok(())
    }

    fn replied(&mut self, id: u64, result: Result<Value, RpcError>, now: Moment) {
        let Some(waiting) = self.waiting.remove(&id) else {
            // Late answers are normal: we stopped waiting. An answer to nothing isn't.
            if id == 0 || id >= self.next_id {
                self.bad(now);
            }
            return;
        };
        match waiting.method {
            ToPlugin::Initialize => self.hello(result),
            ToPlugin::Ping => self.liveness.answered(),
            ToPlugin::Discover | ToPlugin::DeviceCommand | ToPlugin::Colors | ToPlugin::SwitchOff => {
                let result = match result {
                    Ok(_) => Ok(()),
                    Err(e) => Err(RpcError::new(e.code, self.text(&e.message, 200))),
                };
                self.events.push_back(Event::Answered { call: id, result });
            }
            // It said yes, and now it may finish what it was doing. The closing pipe tells us it is gone.
            ToPlugin::Shutdown => {}
            ToPlugin::SettingsChanged => {}
        }
    }

    fn hello(&mut self, result: Result<Value, RpcError>) {
        if !matches!(self.phase, Phase::Starting { .. }) {
            return;
        }
        let hello = match result.and_then(params::<msg::Initialized>) {
            Ok(hello) => hello,
            Err(error) => {
                let why = self.text(&error.message, 200);
                return self.end(Ending::Refused(why));
            }
        };
        if hello.capabilities.iter().any(|c| !self.allowed.capabilities.contains(c)) {
            return self.end(Ending::Overreach);
        }
        self.phase = Phase::Running;
        self.events.push_back(Event::Ready { sdk: clean(&hello.sdk, 40) });
        if let Some(settings) = self.late_settings.take() {
            self.settings_changed(settings);
        }
    }

    fn call(&mut self, method: ToPlugin, params: &impl Serialize, until: Moment) -> Result<u64, RpcError> {
        if self.phase != Phase::Running {
            return Err(RpcError::new(code::OFFLINE, "The plugin isn't running."));
        }
        if self.waiting.values().filter(|w| w.until.is_some()).count() >= limits::REQUESTS_IN_FLIGHT {
            return Err(RpcError::new(code::OFFLINE, "The plugin is still busy."));
        }
        Ok(self.request(method, params, Some(until)))
    }

    fn request(&mut self, method: ToPlugin, params: &impl Serialize, until: Option<Moment>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.waiting.insert(id, Waiting { method, until });
        self.send(&Message::Request { id, method: method.as_str().into(), params: json!(params) });
        id
    }

    fn reply(&mut self, id: u64, result: Result<Value, RpcError>) {
        self.send(&Message::Reply { id, result });
    }

    fn send(&mut self, message: &Message) {
        if self.is_over() {
            return;
        }
        match line::encode(message) {
            Ok(line) => self.out.push_back(line),
            // Only settings or a secret can be this big. The plugin runs into its own time limit, and the log says why.
            Err(error) => self.warn(&format!("a message to the plugin was dropped: {error}")),
        }
        if self.out.len() > MOST_UNSENT {
            self.end(Ending::Frozen);
        }
    }

    fn bad(&mut self, now: Moment) {
        if self.patience.is_lost(now) {
            self.end(Ending::BrokeRules);
        }
    }

    fn end(&mut self, ending: Ending) {
        if self.is_over() {
            return;
        }
        self.give_up_calls("The plugin stopped.");
        self.phase = Phase::Over;
        self.out.clear();
        self.events.push_back(Event::Over(ending));
    }

    /// Nobody may wait forever for an answer that can't come.
    fn give_up_calls(&mut self, why: &str) {
        for (call, waiting) in std::mem::take(&mut self.waiting) {
            if waiting.until.is_some() {
                self.events.push_back(Event::Answered { call, result: Err(RpcError::new(code::OFFLINE, why)) });
            }
        }
    }

    fn may_use_secret(&self, name: &str) -> Result<(), RpcError> {
        if self.allowed.secrets.contains(name) {
            Ok(())
        } else {
            Err(RpcError::new(code::NOT_ALLOWED, "The manifest doesn't declare that secret."))
        }
    }

    fn may_use_hid(&self) -> Result<(), RpcError> {
        let no = || RpcError::new(code::NOT_ALLOWED, "The manifest doesn't declare any USB device.");
        if self.allowed.hid { Ok(()) } else { Err(no()) }
    }

    fn keep_out_of_log(&mut self, secret: &str) {
        if secret.chars().count() >= SHORTEST_SECRET {
            self.secrets.retain(|known| known != secret);
            self.secrets.push_back(secret.to_owned());
            if self.secrets.len() > SECRETS_HIDDEN {
                self.secrets.pop_front();
            }
        }
    }

    /// A plugin's own words, made safe to show: no secrets, no control characters, no endless text.
    fn text(&self, text: &str, longest: usize) -> String {
        // Longest first, or a secret that holds another one would leave its tail behind.
        let mut secrets: Vec<&String> = self.secrets.iter().collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let hidden = secrets.into_iter().fold(text.to_owned(), |text, secret| text.replace(secret.as_str(), "[hidden]"));
        clean(&hidden, longest)
    }

    fn warn(&mut self, text: &str) {
        let text = self.text(text, 300);
        self.events.push_back(Event::Log { level: LogLevel::Warning, text });
    }
}

fn not_yours() -> RpcError {
    RpcError::new(rpc::code::INVALID_PARAMS, "This plugin has no such device.")
}

/// One line, without control characters or the marks that turn text around.
fn clean(text: &str, longest: usize) -> String {
    let one_line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !turns_text(*c)).collect();
    one_line.trim().chars().take(longest).collect()
}

/// Newer values win, absent ones leave the old. True when something changed.
fn merge(state: &mut LightState, news: &LightState) -> bool {
    let before = state.clone();
    state.on = news.on.or(state.on);
    state.brightness = news.brightness.or(state.brightness);
    // A lamp shows a colour or a white tone, so one ends the other.
    if news.color.is_some() {
        (state.color, state.kelvin) = (news.color, None);
    } else if news.kelvin.is_some() {
        (state.color, state.kelvin) = (None, news.kelvin);
    }
    *state != before
}

#[cfg(test)]
mod tests;
