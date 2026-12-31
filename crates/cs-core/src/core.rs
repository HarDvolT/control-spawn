//! Keeps the plugins running, and carries what the [`Hub`] decides to them and to the window.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cs_ipc::core::{
    self as wire, Answers, Ask, ConnectorLights, Field, Filled, LightPart, LightsLook, PartLook, Plug, SceneLights, SceneSave,
    Skipped, Snapshot, Started, Tried,
};
use cs_ipc::history::Series;
use cs_ipc::rpc::{self, RpcError};
use cs_model::control::{Moment, Source};
use cs_model::{DeviceId, MOST_LIGHTS, PluginId, Rgb};
use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::session::Ask as Wants;
use cs_plugin_host::{Allowed, Ending, Event, State};
use cs_plugin_protocol::code;
use cs_plugin_protocol::manifest::{self, FieldKind, LocalService, Manifest};
use cs_plugin_protocol::messages::{HexBytes, LogLevel, Secret};
use cs_rules::DeviceEvent;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

use crate::connectors::{At, Step, Tries};
use crate::desk::Question;
use crate::guard::Resize;
use crate::history::{self, Recorder};
use crate::hub::{Change, Hub, Went};
use crate::keeper::Keeper;
use crate::lights::Lights;
use crate::scenes::{Refused, SavedScenes};
use crate::service::{self, Resizes, Rules};
use crate::store::{LONGEST_SECRET, SavedLights, Store};
use crate::ticker::Ticker;
use crate::usb::{self, Usb};
use crate::words::Words;

mod ruling;
mod undoing;

/// One change per lamp is on its way at most, so this is plenty for a scene with many lamps.
const ORDERS: usize = 64;
const REPORTS: usize = 64;
const ASKS: usize = 32;
/// A plugin that is being ended has a second. More would hold up Windows when the PC shuts down.
const PLUGINS_END_WITHIN: Duration = Duration::from_secs(3);

/// How often `control.json` is written at most: dragging a slider changes it many times a second.
const KEEPS_EVERY: Duration = Duration::from_secs(2);

/// How often we look whether another program sets the lights of the PC.
const LOOKS_AROUND_EVERY: Duration = Duration::from_secs(2);
/// While our colours go out. Until we notice the other one, both set them.
const LOOKS_CLOSELY_EVERY: Duration = Duration::from_millis(250);
/// How often a reading goes into the history.
const RECORDS_EVERY: Duration = Duration::from_secs(1);

/// Says why somebody else has the lights now, for the user, or None.
pub type OthersLight = Box<dyn Fn() -> Option<String> + Send>;

/// What goes back to the window: an empty object, except for `scene.start`.
pub type Answer = oneshot::Sender<Result<Value, RpcError>>;

/// The window's way in. One for each connection.
#[derive(Debug, Clone)]
pub struct Door {
    asks: mpsc::Sender<(Ask, Answer)>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
}

impl Door {
    /// Answered when the wish is noted, not when the lamp has done it. How the lamp is comes with the snapshots. Only
    /// `switch.off` waits for the plugin, because nobody will try it again.
    pub async fn ask(&self, ask: Ask) -> Result<(), RpcError> {
        self.reply(ask).await.map(drop)
    }

    /// The same, with what the pipe sends back.
    pub async fn reply(&self, ask: Ask) -> Result<Value, RpcError> {
        let closing = || RpcError::new(rpc::code::INTERNAL, "The core is closing.");
        let (answer, answered) = oneshot::channel();
        self.asks.send((ask, answer)).await.map_err(|_| closing())?;
        answered.await.map_err(|_| closing())?
    }

    /// The newest snapshot, and a sign for each newer one. Who is slow misses the ones between.
    pub fn snapshots(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Desk {
    Usb,
    Service,
}

pub struct Core {
    hub: Hub,
    plugins: BTreeMap<PluginId, mpsc::Sender<Order>>,
    usb: Option<Arc<dyn Usb>>,
    openrgb: SocketAddr,
    /// One thread for each plugin that may use a USB device or talk to OpenRGB. It ends when this end is dropped.
    desks: BTreeMap<(PluginId, Desk), std::sync::mpsc::Sender<Question>>,
    lights: Lights,
    /// What the user chose for them, as it is kept.
    chosen: SavedLights,
    /// None when `scenes.json` couldn't be read. Then nothing may write it.
    scenes: Option<SavedScenes>,
    rules: ruling::Ruling,
    /// Writes `control.json`. None without a store, or when the file couldn't be read: then nothing may write it.
    keeper: Option<Keeper>,
    undoing: undoing::Undoing,
    others_light: Option<OthersLight>,
    looks_around_at: Moment,
    /// Somebody else sets them, or we may not, so we don't.
    waits: Option<String>,
    /// Read by the thread that talks to OpenRGB. Without it, no colour gets through.
    may_colour: Arc<AtomicBool>,
    /// Set by that thread: OpenRGB is shown, but may not be told anything.
    hidden: Arc<AtomicBool>,
    /// What `hidden` was when we last looked around.
    saw_hidden: bool,
    /// When OpenRGB hears how many lights hang on a connector.
    tries: Tries,
    /// For each plugin that talks to OpenRGB: the one such message its thread lets through.
    resizes: BTreeMap<PluginId, Arc<Resizes>>,
    /// What happened with OpenRGB, for afterwards.
    words: Words,
    /// How many devices its plugin has told of, once it runs.
    told: Option<usize>,
    ticker: Ticker,
    coloured: JoinSet<(DeviceId, bool)>,
    store: Option<Store>,
    /// The readings over time. None without a store.
    history: Option<Recorder>,
    records_at: Moment,
    forms: BTreeMap<PluginId, Vec<manifest::Field>>,
    runners: JoinSet<()>,
    reports: mpsc::Receiver<(PluginId, Report)>,
    for_plugins: mpsc::Sender<(PluginId, Report)>,
    asks: mpsc::Receiver<(Ask, Answer)>,
    snapshots: watch::Sender<Arc<Snapshot>>,
    on_the_way: JoinSet<(Change, Went)>,
    since: Instant,
}

impl Core {
    pub fn new() -> (Self, Door) {
        let (for_plugins, reports) = mpsc::channel(REPORTS);
        let (for_door, asks) = mpsc::channel(ASKS);
        let (snapshots, for_windows) = watch::channel(Arc::default());
        let core = Self {
            hub: Hub::default(),
            plugins: BTreeMap::new(),
            usb: None,
            openrgb: service::OPENRGB,
            desks: BTreeMap::new(),
            lights: Lights::default(),
            chosen: SavedLights::default(),
            scenes: Some(SavedScenes::default()),
            rules: ruling::Ruling::default(),
            keeper: None,
            undoing: undoing::Undoing::default(),
            others_light: None,
            looks_around_at: Moment::ZERO,
            waits: None,
            may_colour: Arc::default(),
            hidden: Arc::default(),
            saw_hidden: false,
            tries: Tries::default(),
            resizes: BTreeMap::new(),
            words: Words::default(),
            told: None,
            ticker: Ticker::start(),
            coloured: JoinSet::new(),
            store: None,
            history: None,
            records_at: Moment::ZERO,
            forms: BTreeMap::new(),
            runners: JoinSet::new(),
            reports,
            for_plugins,
            asks,
            snapshots,
            on_the_way: JoinSet::new(),
            since: Instant::now(),
        };
        (core, Door { asks: for_door, snapshots: for_windows })
    }

    /// Before the plugins. Without it, they are told that there is no USB.
    pub fn use_usb(&mut self, usb: Arc<dyn Usb>) {
        self.usb = Some(usb);
    }

    /// Before the plugins, and only for tests: everybody else has it in the usual place.
    pub fn find_openrgb_at(&mut self, address: SocketAddr) {
        self.openrgb = address;
    }

    /// Before the plugins, and only for tests: the PC's memory gets colours too.
    pub fn colour_memory_too(&mut self) {
        self.lights.memory_too = true;
    }

    /// Before the plugins. Without it, nothing is written down about OpenRGB.
    pub fn keep_words(&mut self, words: Words) {
        self.words = words;
    }

    /// Before the plugins. Without it, nothing can be typed in for them.
    pub fn use_store(&mut self, store: Store) {
        self.chosen = store.lights();
        self.lights.pump(self.chosen.pump_lights);
        self.scenes = store.scenes().ok();
        self.load_rules(&store);
        self.load_control(&store);
        self.history = Recorder::start(store.folder().to_owned());
        self.store = Some(store);
        self.tell_notes();
    }

    fn tell_notes(&mut self) {
        self.hub.notes(self.store.as_ref().map(Store::notes).unwrap_or_default());
    }

    /// Before the plugins find anything.
    fn load_control(&mut self, store: &Store) {
        if let Ok(saved) = store.control() {
            self.hub.restore(saved);
            self.keeper = Keeper::start(self.hub.kept(), KEEPS_EVERY, store.control_writer());
        }
        // A scene that is gone, because we ended between saving the two files, sets nothing.
        if let Some(scenes) = &self.scenes {
            self.hub.control().retain(|_, source| match source {
                Source::Scene(name) => scenes.find(name).is_some(),
                _ => true,
            });
        }
    }

    /// Has who is in control written, if that changed. A power cut may lose the last [`KEEPS_EVERY`] of it.
    fn keep_control(&mut self) {
        if let Some(keeper) = &mut self.keeper {
            keeper.keep(self.hub.kept());
        }
    }

    /// Two programs that set the same lights make them flicker. As long as this gives a reason, we don't.
    pub fn ask_who_lights(&mut self, others: OthersLight) {
        self.others_light = Some(others);
    }

    /// Has to be called inside Tokio.
    pub fn add_plugin<L: Launcher + 'static>(&mut self, manifest: &Manifest, launcher: L, data_dir: String) {
        let id = manifest.id.clone();
        let (orders, for_runner) = mpsc::channel(ORDERS);
        let (tell, mut told) = mpsc::channel(8);
        let settings = self.store.as_ref().and_then(|store| store.settings(&id, &manifest.name).ok()).unwrap_or_default();
        self.tell_notes();
        let runner = Runner::new(launcher, Allowed::from(manifest), data_dir, settings, for_runner, tell);
        self.runners.spawn(runner.run());
        let (everyone, name) = (self.for_plugins.clone(), id.clone());
        self.runners.spawn(async move {
            while let Some(report) = told.recv().await {
                if everyone.send((name.clone(), report)).await.is_err() {
                    return;
                }
            }
        });
        if let Some(usb) = self.usb.clone().filter(|_| !manifest.permissions.hid.is_empty()) {
            let (wanted, answers) = (manifest.permissions.hid.clone(), orders.clone());
            self.open_desk(&id, Desk::Usb, move |questions| usb::answer(&usb, &wanted, &questions, &answers));
        }
        if let Some(LocalService::OpenRgb) = manifest.permissions.local_service {
            let (address, may, answers) = (self.openrgb, self.may_colour.clone(), orders.clone());
            let (hidden, memory_too) = (self.hidden.clone(), self.lights.memory_too);
            let resizes = Arc::<Resizes>::default();
            self.resizes.insert(id.clone(), resizes.clone());
            let words = self.words.clone();
            self.open_desk(&id, Desk::Service, move |questions| {
                let rules = Rules { colours: &may, resizes: &resizes, memory_too };
                service::answer(address, &rules, &hidden, &questions, &answers, &words);
            });
        }
        self.hub.add_plugin(id.clone(), manifest.name.clone());
        self.plugins.insert(id.clone(), orders);
        self.forms.insert(id.clone(), manifest.setup.clone());
        self.show_form(&id);
    }

    fn open_desk(
        &mut self,
        id: &PluginId,
        desk: Desk,
        answer: impl FnOnce(std::sync::mpsc::Receiver<Question>) + Send + 'static,
    ) {
        let (ask, questions) = std::sync::mpsc::channel();
        // Without a thread, its questions are answered as if there were nothing to reach.
        if std::thread::Builder::new().name(format!("{desk:?}")).spawn(move || answer(questions)).is_ok() {
            self.desks.insert((id.clone(), desk), ask);
        }
    }

    /// Runs until `stop` is done. The plugins' processes are gone when this returns.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        tokio::pin!(stop);
        self.tell_lights();
        self.tell_scenes();
        loop {
            // Before the changes go out, so that what a rule asks or gives back goes with them.
            self.run_rules(self.now());
            self.send_changes();
            self.look_around();
            self.set_connectors();
            self.offer_undo(self.now());
            if let Some(mut snapshot) = self.hub.news() {
                self.lights.are(&snapshot.devices);
                // The hub only passes the lights on, and these follow from its devices.
                if let Some(lights) = &mut snapshot.lights {
                    lights.parts = self.lights.found();
                    lights.left_alone = self.lights.left_alone();
                }
                self.note_devices(&snapshot.devices);
                self.snapshots.send_replace(Arc::new(snapshot));
            }
            self.send_colours();
            self.ticker.run(self.lights.moves());
            self.record();
            let now = self.now();
            let looks_around = self.chosen.on.then_some(self.looks_around_at);
<<<<<<< HEAD
            let records = self.history.is_some().then_some(self.records_at);
            let wake = [self.hub.wake_at(now), self.lights.wake_at(now), looks_around, records, self.rules_wake()];
=======
            let wake = [self.hub.wake_at(now), self.lights.wake_at(now), looks_around, self.rules_wake(), self.undo_wakes()];
>>>>>>> claude/who-is-in-control
            let wake = wake.into_iter().flatten().min().map(|at| self.since + at);
            tokio::select! {
                () = &mut stop => break,
                // Never None: we hold a sender ourselves.
                Some((plugin, report)) = self.reports.recv() => self.heard(&plugin, report),
                Some((ask, answer)) = self.asks.recv() => self.asked(ask, answer),
                Some(Ok((change, went))) = self.on_the_way.join_next() => self.hub.done(&change, &went, self.since.elapsed()),
                Some(Ok((device, well))) = self.coloured.join_next() => self.lights.done(&device, well, self.since.elapsed()),
                () = self.ticker.tick() => {}
                () = sleep_until(wake.unwrap_or(self.since)), if wake.is_some() => {}
            }
        }
        // Without orders a runner ends its plugin and then itself. It must be able to say so until the end.
        self.plugins.clear();
        self.desks.clear();
        self.reports.close();
        let _ = timeout(PLUGINS_END_WITHIN, async { while self.runners.join_next().await.is_some() {} }).await;
    }

    fn now(&self) -> Moment {
        self.since.elapsed()
    }

<<<<<<< HEAD
    /// Hands what can be read now to the history.
    fn record(&mut self) {
        let now = self.now();
        if self.history.is_none() || now < self.records_at {
            return;
        }
        self.records_at = now + RECORDS_EVERY;
        let devices = self.hub.readings().map(|(series, value)| (history::name_of(&series), value));
        let mut values: Vec<(String, f64)> = devices.collect();
        for (name, value) in self.pc_readings() {
            if let Ok(name) = name.try_into()
                && value.is_finite()
            {
                values.push((history::name_of(&Series::Pc { name }), value));
            }
        }
        if let Some(history) = self.history.as_ref().filter(|_| !values.is_empty()) {
            history.add(values);
=======
    fn note_devices(&mut self, devices: &[wire::Device]) {
        let found = devices.iter().filter(|device| self.resizes.contains_key(device.id.plugin())).count();
        if self.told.is_some_and(|told| told != found) {
            self.told = Some(found);
            self.words.say(format!("Devices the plugin has told of: {found}."));
        }
    }

    /// Only of the plugin that talks to OpenRGB: what other plugins say can name a lamp or an address.
    fn note_plugin(&mut self, id: &PluginId, report: &Report) {
        if !self.resizes.contains_key(id) {
            return;
        }
        match report {
            Report::State(State::Running { .. }) => {
                self.told = Some(0);
                self.words.say("The OpenRGB plugin started. Devices it has told of so far: 0.");
            }
            Report::NotStarted(why) => self.words.say(format!("The OpenRGB plugin couldn't be started: {why}")),
            Report::Plugin { event: Event::Over(ending), .. } => self.words.say(format!("The OpenRGB plugin ended: {ending}.")),
            Report::Plugin { event: Event::Log { level: LogLevel::Warning | LogLevel::Error, text }, .. } => {
                self.words.say(format!("The plugin says: {text}"));
            }
            _ => {}
>>>>>>> claude/who-is-in-control
        }
    }

    fn look_around(&mut self) {
        // It is set before the plugin hears about such a program, so this is noticed before its devices get a colour.
        let hidden = self.hidden.load(Ordering::Relaxed);
        if !self.chosen.on || (self.now() < self.looks_around_at && hidden == self.saw_hidden) {
            return;
        }
        self.saw_hidden = hidden;
        let others = self.others_light.as_ref().and_then(|others| others());
        let waits = others.or_else(|| hidden.then(|| service::HIDDEN.to_owned()));
        let shows = waits.is_none();
        self.looks_around_at = self.now() + if shows { LOOKS_CLOSELY_EVERY } else { LOOKS_AROUND_EVERY };
        if waits != self.waits || self.may_colour.load(Ordering::Relaxed) != shows {
            match &waits {
                Some(why) => self.words.say(format!("No colours go out: {why}")),
                None => self.words.say("Colours may go out."),
            }
            self.waits = waits;
            self.tell_lights();
        }
    }

    /// After every change of a look, or of who sets the lights.
    fn tell_lights(&mut self) {
        let SavedLights { on, look, own, .. } = &self.chosen;
        let shows = *on && self.waits.is_none() && self.looks_around_at > Moment::ZERO;
        self.may_colour.store(shows, Ordering::Relaxed);
        // Every look is checked before it gets here.
        let _ = self.lights.own(own);
        let _ = self.lights.show(shows.then_some(look));
        let waits = self.waits.clone().filter(|_| *on);
        // The parts are filled in when the news goes out, and the hub has the connectors from [`Core::set_connectors`].
        let (look, own, from_scene) = (look.clone(), own.clone(), self.chosen.from_scene.clone());
        let (parts, left_alone, connectors) = Default::default();
        self.hub.lights(wire::Lights { on: *on, look, own, parts, left_alone, waits, connectors, from_scene });
    }

    /// Has OpenRGB told how many lights hang on a connector, when that is due. See [`crate::connectors`].
    fn set_connectors(&mut self) {
        let before = self.chosen.connectors.clone();
        loop {
            let (hub, resizes) = (&self.hub, &self.resizes);
            let see = |at: &At| hub.connector(&at.0, at.1).filter(|_| resizes.contains_key(at.0.plugin()));
            let unused = |plugin: &PluginId| resizes.get(plugin).is_some_and(|resizes| resizes.take_back());
            let may = self.may_colour.load(Ordering::Relaxed);
            match self.tries.step(&mut self.chosen.connectors, see, may, unused) {
                Step::Rest => break,
                // So a plugin that is started again isn't told again.
                Step::Over(plugin) => {
                    self.order(&plugin, Order::Settings(self.settings_of(&plugin)));
                }
                Step::Try { at: (device, zone), lights, seen, ticket } => {
                    // Kept before it goes out. If we end in between, it isn't sent a second time.
                    if self.save_lights().is_err() {
                        self.tries.not_sent(&mut self.chosen.connectors);
                        if let Some(asked) = self.chosen.connectors.get_mut(&(device, zone)) {
                            asked.state = Tried::Refused;
                        }
                        break;
                    }
                    let plugin = device.plugin();
                    let Some(resizes) = self.resizes.get(plugin) else { break };
                    resizes.allow(Resize {
                        zone: zone.into(),
                        lights: lights.into(),
                        before: seen.lights.into(),
                        most: seen.most.into(),
                        others: seen.others as u32,
                    });
                    let mut settings = self.settings_of(plugin);
                    let resize = json!({ "device": device.local(), "zone": zone, "lights": lights, "try": ticket });
                    settings.insert("resize".into(), resize);
                    if !self.order(plugin, Order::Settings(settings)) {
                        resizes.take_back();
                        self.tries.not_sent(&mut self.chosen.connectors);
                        break;
                    }
                }
            }
        }
        if self.chosen.connectors != before {
            // If it can't be saved now, the next change saves it too.
            let _ = self.save_lights();
        }
        let found = self.hub.connectors().filter(|(device, ..)| self.resizes.contains_key(device.plugin()));
        let offered = found.filter_map(|(device, zone, lights)| {
            let asked = self.chosen.connectors.get(&(device.clone(), zone)).copied();
            (lights == 0 || asked.is_some()).then(|| wire::Connector { device: device.clone(), zone, asked })
        });
        let offered = offered.collect();
        self.hub.offer(offered);
    }

    /// The user says how many lights hang on a connector.
    fn set_connector(&mut self, ConnectorLights { device, zone, lights }: ConnectorLights) -> Result<(), RpcError> {
        let wrong = |words: String| RpcError::new(rpc::code::INVALID_PARAMS, words);
        let seen = self.hub.connector(&device, zone).filter(|_| self.resizes.contains_key(device.plugin()));
        let seen = seen.ok_or_else(|| RpcError::new(code::OFFLINE, "That connector isn't there right now."))?;
        if lights > seen.most {
            return Err(wrong(format!("That connector takes {} lights at most.", seen.most)));
        }
        if usize::from(lights) + seen.others > MOST_LIGHTS {
            return Err(wrong(format!("With its other lights, that is more than {MOST_LIGHTS} for one device.")));
        }
        let at = (device, zone);
        // Saved twice: the first is still on its way.
        let on_its_way = wire::Asked { lights, state: Tried::Trying };
        if self.chosen.connectors.get(&at) != Some(&on_its_way) {
            self.chosen.connectors.insert(at, wire::Asked { lights, state: Tried::Waiting });
        }
        self.save_lights()
    }

    fn settings_of(&self, plugin: &PluginId) -> Map<String, Value> {
        self.store.as_ref().and_then(|store| store.settings(plugin, self.hub.name_of(plugin)).ok()).unwrap_or_default()
    }

    fn save_lights(&self) -> Result<(), RpcError> {
        match &self.store {
            Some(store) => store.save_lights(&self.chosen).map_err(|why| not_kept("saved", &why)),
            None => Ok(()),
        }
    }

    fn set_lights(&mut self, on: bool, look: LightsLook) -> Result<(), RpcError> {
        checked(&look)?;
        let switched = on && !self.chosen.on;
        if switched {
            // Look before the first colour, not two seconds later.
            self.looks_around_at = Moment::ZERO;
        }
        if on {
            // A new look for the whole PC isn't one for a part with a look of its own.
            self.lights.picked(|part| switched || part.is_none_or(|part| !self.chosen.own.contains_key(&part)));
        }
        // Only the switch leaves a scene's look the scene's.
        if look != self.chosen.look {
            self.chosen.from_scene.all = None;
            // It stays when a rule's scene is over.
            if let Some(before) = self.rules.looks_before() {
                before.look = look.clone();
                before.from_scene.all = None;
            }
        }
        (self.chosen.on, self.chosen.look) = (on, look);
        self.keep_lights()
    }

    fn set_every_part(&mut self, look: LightsLook) -> Result<(), RpcError> {
        checked(&look)?;
        if let Some(before) = self.rules.looks_before() {
            before.look = look.clone();
            before.from_scene.all = None;
            before.follow(None);
        }
        self.chosen.look = look;
        self.chosen.from_scene.all = None;
        self.chosen.follow(None);
        self.lights.picked(|_| true);
        self.keep_lights()
    }

    fn start_scene(&mut self, name: &str) -> Result<Started, RpcError> {
        let scenes = self.scenes.as_ref().ok_or_else(unread)?;
        let scene = scenes.find(name).cloned();
        let scene = scene.ok_or_else(|| RpcError::new(rpc::code::INVALID_PARAMS, "There is no scene with that name."))?;
        let mut skipped = Vec::new();
        // First, because it can fail: then no lamp has changed.
        self.scene_lights(&scene.name, &scene.lights, &mut skipped)?;
        skipped.extend(self.hub.start_scene(&scene.name, &scene.lamps, self.now()));
        self.rules_scene_picked();
        self.keep_control();
        Ok(Started { skipped })
    }

    /// The scene's looks for the lights of the PC, for what is there now. A part with a look of its own that isn't there
    /// keeps it. While the user left the lights to another program, nothing changes.
    fn scene_lights(&mut self, name: &str, lights: &SceneLights, skipped: &mut Vec<Skipped>) -> Result<(), RpcError> {
        if lights.is_empty() {
            return Ok(());
        }
        let mut leave = |why: &str| {
            skipped.push(Skipped::Lights { why: why.into() });
            Ok(())
        };
        if !self.chosen.on {
            return leave("Control Spawn doesn't set them. Switch that on in Lighting.");
        }
        let Some(here) = self.lights.here() else { return leave("None of them can be set right now.") };
        let mut named: BTreeSet<LightPart> = lights.parts.keys().copied().collect();
        if let Some(look) = &lights.all {
            named.extend(self.chosen.own.keys());
            self.chosen.look = look.clone();
            self.chosen.from_scene.all = Some(name.to_owned());
            here.iter().for_each(|part| self.chosen.follow(Some(*part)));
        }
        let left_alone = self.lights.left_alone();
        skipped.extend(named.difference(&here).map(|part| {
            let why = if left_alone.contains(part) { "It is left alone for now." } else { "It isn't there right now." };
            Skipped::Part { part: *part, why: why.into() }
        }));
        for (part, look) in lights.parts.iter().filter(|(part, _)| here.contains(*part)) {
            self.chosen.follow(Some(*part));
            self.chosen.own.insert(*part, look.clone());
            self.chosen.from_scene.parts.insert(*part, name.to_owned());
        }
        self.lights.picked(|_| true);
        self.keep_lights()
    }

    /// Changes the list, and keeps it only if it could be saved.
    fn change_scenes<T>(&mut self, change: impl FnOnce(&mut SavedScenes) -> Result<T, Refused>) -> Result<T, RpcError> {
        let mut scenes = self.scenes.clone().ok_or_else(unread)?;
        let done = change(&mut scenes).map_err(|why| RpcError::new(rpc::code::INVALID_PARAMS, why))?;
        if let Some(store) = &self.store {
            store.save_scenes(&scenes).map_err(|why| not_kept("saved", &why))?;
        }
        self.scenes = Some(scenes);
        self.tell_scenes();
        Ok(done)
    }

    fn save_scene(&mut self, SceneSave { scene, was }: SceneSave) -> Result<(), RpcError> {
        // Tried on a copy first, so that what can't be saved writes nothing.
        let old = self.scenes.clone().ok_or_else(unread)?.save(scene.clone(), was.as_ref());
        let name = scene.name.clone();
        let save = |scenes: &mut SavedScenes| scenes.save(scene, was.as_ref()).map(drop);
        match old.map_err(|why| RpcError::new(rpc::code::INVALID_PARAMS, why))? {
            Some(old) if old != name => self.scene_with_new_name(&old, &name, save),
            _ => self.change_scenes(save),
        }
    }

    /// The rules that show the scene get its new name too, or neither has it: nobody would know that a rule died of it.
    /// Should the power go between the two files, the rule names a scene that isn't there and says so. Picking the scene
    /// again repairs it.
    fn scene_with_new_name(
        &mut self,
        old: &str,
        new: &str,
        change: impl FnOnce(&mut SavedScenes) -> Result<(), Refused>,
    ) -> Result<(), RpcError> {
        let rules = self.rename_in_rules(old, new)?;
        if let Err(why) = self.change_scenes(change) {
            self.keep_old_rules(rules);
            return Err(why);
        }
        self.renamed_in_rules(rules, old, new);
        self.scene_is_now(old, Some(new))
    }

    fn delete_scene(&mut self, name: &str) -> Result<(), RpcError> {
        let old = self.change_scenes(|scenes| scenes.delete(name))?;
        self.scene_is_now(&old, None)
    }

    /// What a scene asked for carries its new name, or ends with it. Nothing is sent: lamps and lights stay as they are.
    fn scene_is_now(&mut self, old: &str, new: Option<&str>) -> Result<(), RpcError> {
        match new {
            Some(new) => self.hub.control().rename_scene(old, new),
            None => self.hub.control().end(&Source::Scene(old.to_owned())),
        }
        if let Some(before) = self.rules.looks_before() {
            before.from_scene.rename(old, new);
        }
        self.undoing.scene_is_now(old, new);
        let before = self.chosen.from_scene.clone();
        self.chosen.from_scene.rename(old, new);
        if before == self.chosen.from_scene { Ok(()) } else { self.keep_lights() }
    }

    fn tell_scenes(&mut self) {
        let list = self.scenes.as_ref().map(|scenes| scenes.list().to_vec()).unwrap_or_default();
        self.hub.scenes(list);
    }

    /// Also for a part that isn't there: it may be back later.
    fn set_part(&mut self, PartLook { part, look }: PartLook) -> Result<(), RpcError> {
        look.as_ref().map(checked).transpose()?;
        if let Some(before) = self.rules.looks_before() {
            before.follow(Some(part));
            if let Some(look) = &look {
                before.own.insert(part, look.clone());
            }
        }
        self.chosen.follow(Some(part));
        if let Some(look) = look {
            self.chosen.own.insert(part, look);
        }
        self.lights.picked(|of| of == Some(part));
        self.keep_lights()
    }

    /// Shows what was chosen, and saves it.
    fn keep_lights(&mut self) -> Result<(), RpcError> {
        self.tell_lights();
        let saved = self.save_lights();
        // After the lights: what a rule has to give back is only forgotten once they are on disk again.
        self.rules.save(self.store.as_ref());
        saved
    }

    fn send_colours(&mut self) {
        while let Some((device, colors)) = self.lights.next(self.now()) {
            let (done, answered) = oneshot::channel();
            let colors = HexBytes(colors.iter().flat_map(|Rgb { r, g, b }| [*r, *g, *b]).collect());
            let order = Order::Colors { device: device.clone(), colors, done };
            if self.plugins.get(device.plugin()).is_some_and(|plugin| plugin.try_send(order).is_ok()) {
                self.coloured.spawn(async move { (device, matches!(answered.await, Ok(Ok(())))) });
            } else {
                self.lights.done(&device, false, self.now());
            }
        }
    }

    fn send_changes(&mut self) {
        let mut sent_any = false;
        while let Some(change) = self.hub.next_change(self.now()) {
            let (done, answered) = oneshot::channel();
            let order = Order::Light { device: change.device.clone(), set: change.set.clone(), done };
            // Never wait here: a plugin that is slow would hold up all others, and it may be waiting for us.
            let sent = self.plugins.get(change.device.plugin()).is_some_and(|plugin| plugin.try_send(order).is_ok());
            if !sent {
                self.hub.done(&change, &Went::NoRoom, self.now());
                continue;
            }
            self.on_the_way.spawn(async move {
                let went = match answered.await {
                    Ok(Ok(())) => Went::Well,
                    Ok(Err(error)) => Went::Wrong(error),
                    Err(_) => Went::Wrong(RpcError::new(code::OFFLINE, "The plugin has stopped.")),
                };
                (change, went)
            });
            sent_any = true;
        }
        // What a lamp was told counts after a restart, also when it never says that it shows it.
        if sent_any {
            self.keep_control();
        }
    }

    fn heard(&mut self, id: &PluginId, report: Report) {
        self.note_plugin(id, &report);
        match report {
            Report::State(state) => {
                self.hub.plugin_state(id, state);
                if let State::Running { .. } = state {
                    self.find_devices(id);
                }
            }
            Report::Plugin { event: Event::Happened { event, device: Some(device) }, .. } => {
                self.happened(DeviceEvent { device, event });
            }
            Report::NotStarted(why) => self.hub.plugin_trouble(id, format!("It couldn't be started: {why}")),
            Report::Plugin { event: Event::Over(Ending::Stopped), .. } => {}
            Report::Plugin { event: Event::Over(ending), .. } => self.hub.plugin_trouble(id, format!("Last time, {ending}.")),
            Report::Plugin { event: Event::Asks { id: ask, ask: wants }, run } => {
                let desk = match wants {
                    Wants::HidList | Wants::HidRequest(_) => Some(Desk::Usb),
                    Wants::Service(_) => Some(Desk::Service),
                    Wants::SecretGet(_) | Wants::SecretSet(_) | Wants::Notify(_) => None,
                };
                let mut question = Question { run, id: ask, ask: wants };
                if let Some(desk) = desk.and_then(|desk| self.desks.get(&(id.clone(), desk))) {
                    match desk.send(question) {
                        Ok(()) => return,
                        Err(back) => question = back.0,
                    }
                }
                let result = self.kept(id, question.ask);
                self.order(id, Order::Answer { run, id: ask, result });
            }
            // The window shows it as long as the plugin has nothing better to show.
            Report::Plugin { event: Event::Log { level: LogLevel::Warning | LogLevel::Error, text }, .. } => {
                self.hub.plugin_trouble(id, text);
            }
            Report::Plugin { event, .. } => {
                if let Event::Added { .. } = event {
                    self.rules_look_soon();
                }
                self.hub.heard(event, self.since.elapsed());
            }
        }
        self.keep_control();
    }

    fn asked(&mut self, ask: Ask, answer: Answer) {
        let result = match ask {
            Ask::SwitchOff(Plug { device }) => return self.switch_off(device, answer),
<<<<<<< HEAD
            // The history's own thread answers these.
            ask @ (Ask::HistoryList(_) | Ask::HistoryRange(_) | Ask::KeepHistory(_) | Ask::DeleteHistory(_)) => {
                return match &self.history {
                    Some(history) => history.ask(ask, answer),
                    None => drop(answer.send(Err(cannot()))),
                };
            }
            Ask::StartScene(scene) => return drop(answer.send(self.start_scene(&scene.name).map(|started| json!(started)))),
            Ask::SaveScene(save) => self.save_scene(save.scene),
            Ask::RenameScene(scene) => self.rename_scene(&scene.name, &scene.to),
=======
            Ask::StartScene(scene) => {
                return drop(answer.send(self.pick_scene(&scene.name, self.now()).map(|started| json!(started))));
            }
            Ask::SaveScene(save) => self.save_scene(save),
>>>>>>> claude/who-is-in-control
            Ask::DeleteScene(scene) => self.delete_scene(&scene.name),
            Ask::PutSceneFirst(scene) => self.change_scenes(|scenes| scenes.put_first(&scene.name)),
            Ask::SaveRule(save) => self.save_rule(save),
            Ask::DeleteRule(rule) => self.delete_rule(&rule.id),
            // The connection said hello for itself.
            Ask::Hello { .. } => Ok(()),
            Ask::SetLight { device, set } => self.set_lamp(&device, &set, self.now()),
            Ask::SetLights { on, look } => self.set_lights(on, look),
            Ask::SetEveryPart(every) => self.set_every_look(every, self.now()),
            Ask::SetPart(part) => self.set_part_look(part, self.now()),
            Ask::CloseNote(note) => {
                if let Some(store) = &self.store {
                    store.close_note(&note.text);
                }
                self.tell_notes();
                Ok(())
            }
            Ask::Undo(step) => self.undo(step.number, self.now()),
            Ask::SetConnector(connector) => self.set_connector(connector),
            Ask::GiveBack { device } => self.hub.give_back(&device, self.now()).map(|()| self.lamp_given_back(&device)),
            Ask::FindDevices {} => {
                for id in self.plugins.keys().cloned().collect::<Vec<_>>() {
                    self.find_devices(&id);
                }
                Ok(())
            }
            Ask::SetUpPlugin { plugin, answers } => self.set_up(&plugin, &answers),
            Ask::TurnPlugin { plugin, on } => {
                let sent = self.order(&plugin, if on { Order::TurnOn } else { Order::TurnOff });
                if sent { Ok(()) } else { Err(RpcError::new(code::NOT_ALLOWED, "That plugin can't be turned on or off now.")) }
            }
        };
        self.keep_control();
        // Whoever asked may have gone.
        let _ = answer.send(result.map(|()| json!({})));
    }

    /// Sends it once. Nothing is noted, so nothing sends it again, whatever happens.
    fn switch_off(&mut self, device: DeviceId, answer: Answer) {
        let name = match self.hub.plug(&device) {
            Ok(name) => name.to_owned(),
            Err(error) => return drop(answer.send(Err(error))),
        };
        let may_be_on = move |why: RpcError| RpcError::new(why.code, format!("{name} may still be on. {}", why.message));
        let (done, answered) = oneshot::channel();
        let plugin = device.plugin().clone();
        if !self.order(&plugin, Order::SwitchOff { device, done }) {
            return drop(answer.send(Err(may_be_on(RpcError::new(code::OFFLINE, "The plugin is busy.")))));
        }
        tokio::spawn(async move {
            let went = answered.await.unwrap_or_else(|_| Err(RpcError::new(code::OFFLINE, "The plugin has stopped.")));
            let _ = answer.send(went.map(|()| json!({})).map_err(may_be_on));
        });
    }

    /// Small files, so this doesn't get a thread of its own.
    fn kept(&mut self, plugin: &PluginId, wants: Wants) -> Result<Value, RpcError> {
        let Some(store) = &self.store else { return Err(cannot()) };
        // The host checked that the manifest names the secret.
        match wants {
            Wants::SecretGet(name) => {
                let value = store.secret(plugin, &name).map_err(|why| not_kept("read", &why))?;
                Ok(json!(Secret { value }))
            }
            Wants::SecretSet(set) => {
                if set.value.len() > LONGEST_SECRET {
                    return Err(RpcError::new(rpc::code::INVALID_PARAMS, "That secret is too long."));
                }
                store.save_secret(plugin, &set.name, &set.value).map_err(|why| not_kept("saved", &why))?;
                self.show_form(plugin);
                Ok(json!({}))
            }
            _ => Err(cannot()),
        }
    }

    fn set_up(&mut self, plugin: &PluginId, answers: &Answers) -> Result<(), RpcError> {
        let wrong = |words: String| RpcError::new(rpc::code::INVALID_PARAMS, words);
        let (Some(store), Some(form)) = (&self.store, self.forms.get(plugin)) else { return Err(cannot()) };
        // All of it is checked before any of it is kept.
        for (name, text) in &answers.0 {
            let Some(field) = form.iter().find(|field| field.name == *name) else {
                return Err(wrong("The plugin doesn't ask for that.".into()));
            };
            if text.len() > LONGEST_SECRET || text.chars().any(char::is_control) {
                return Err(wrong(format!("{} can't be used like that.", field.label)));
            }
        }
        // With one that can't be read, what else was typed in would be lost.
        let mut settings = store.settings(plugin, self.hub.name_of(plugin)).map_err(|why| not_kept("saved", &why))?;
        // One that can't be opened counts as kept: better one question too many.
        let kept = |name: &str| !matches!(store.secret(plugin, name), Ok(None));
        if let Some(field) = would_follow(form, &settings, answers, kept) {
            return Err(wrong(format!("Nothing is saved yet. Type this in again too: {}.", field.label)));
        }
        for field in form {
            let Some(text) = answers.0.get(&field.name) else { continue };
            match field.kind {
                FieldKind::Secret => {
                    store.save_secret(plugin, &field.name, text).map_err(|why| not_kept("saved", &why))?;
                }
                FieldKind::Text if text.trim().is_empty() => drop(settings.remove(&field.name)),
                FieldKind::Text => drop(settings.insert(field.name.clone(), text.trim().into())),
            }
        }
        store.save_settings(plugin, &settings).map_err(|why| not_kept("saved", &why))?;
        self.show_form(plugin);
        self.hub.plugin_tries_again(plugin);
        // Also when only a secret is new, or nothing: to the plugin it means that the user wants it to try again.
        if self.order(plugin, Order::Settings(settings)) {
            Ok(())
        } else {
            Err(RpcError::new(code::OFFLINE, "It's saved, but the plugin is busy. Turn it off and on again."))
        }
    }

    fn show_form(&mut self, plugin: &PluginId) {
        let (Some(store), Some(form)) = (&self.store, self.forms.get(plugin)) else { return };
        let settings = self.settings_of(plugin);
        let fields = form.iter().map(|field| Field {
            name: field.name.clone(),
            label: field.label.clone(),
            hint: field.hint.clone(),
            optional: field.optional,
            filled: match field.kind {
                FieldKind::Text => Filled::Text(settings.get(&field.name).and_then(Value::as_str).unwrap_or_default().to_owned()),
                // One that can't be opened has to be typed in again.
                FieldKind::Secret => Filled::Secret(matches!(store.secret(plugin, &field.name), Ok(Some(_)))),
            },
        });
        let fields = fields.collect();
        self.hub.plugin_setup(plugin, fields);
    }

    /// What it finds comes as news. If it can't look now, it looks again by itself or when somebody asks.
    fn find_devices(&self, id: &PluginId) {
        self.order(id, Order::Discover { done: oneshot::channel().0 });
    }

    fn order(&self, id: &PluginId, order: Order) -> bool {
        self.plugins.get(id).is_some_and(|plugin| plugin.try_send(order).is_ok())
    }
}

/// The kept secret that would go along to a new address. A program that posed as the window could have a password sent to
/// itself that way, without ever knowing it. So whoever changes the address has to know the password.
fn would_follow<'a>(
    form: &'a [manifest::Field],
    settings: &Map<String, Value>,
    answers: &Answers,
    kept: impl Fn(&str) -> bool,
) -> Option<&'a manifest::Field> {
    let moves = form.iter().filter(|field| field.kind == FieldKind::Text).any(|field| {
        let old = settings.get(&field.name).and_then(Value::as_str).unwrap_or_default();
        answers.0.get(&field.name).is_some_and(|new| new.trim() != old)
    });
    // An empty answer takes the secret away, so that is fine too.
    form.iter()
        .find(|field| moves && field.kind == FieldKind::Secret && !answers.0.contains_key(&field.name) && kept(&field.name))
}

fn checked(look: &LightsLook) -> Result<(), RpcError> {
    Lights::check(look).map_err(|why| RpcError::new(rpc::code::INVALID_PARAMS, why.to_string()))
}

fn unread() -> RpcError {
    RpcError::new(rpc::code::INTERNAL, "scenes.json couldn't be read, so scenes can't be used or changed.")
}

fn cannot() -> RpcError {
    RpcError::new(code::NOT_ALLOWED, "This version of the core can't do that yet.")
}

/// The reason is Windows' own words about a file. It never holds what is in it.
fn not_kept(what: &str, why: &io::Error) -> RpcError {
    RpcError::new(rpc::code::INTERNAL, format!("It couldn't be {what}: {why}"))
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::Scene;
    use cs_model::{CapabilityKind, PartKind};
    use cs_plugin_protocol::messages::HealthState;

    use super::*;
    use crate::lights::FRAME;
    use crate::lights::tests::{device, wear_out};

    /// A core whose lights are on, and whose memory and board rest for a minute. Says when they were last tried.
    fn resting() -> (Core, Moment) {
        let (mut core, _) = Core::new();
        core.colour_memory_too();
        core.lights.are(&[device("memory", PartKind::Memory, 10), device("board", PartKind::Board, 1)]);
        core.set_lights(true, LightsLook::default()).unwrap();
        core.look_around();
        let last = wear_out(&mut core.lights);
        assert_eq!(core.lights.next(last + Duration::from_secs(1)), None);
        (core, last)
    }

    /// Who gets colours at this moment. None of them takes them.
    fn tried(core: &mut Core, now: Moment) -> Vec<String> {
        let mut who = Vec::new();
        while let Some((id, _)) = core.lights.next(now) {
            core.lights.done(&id, false, now);
            who.push(id.local().to_owned());
        }
        who
    }

    #[test]
    fn a_new_look_is_tried_without_the_rest_of_the_wait() {
        let (mut core, last) = resting();
        let part = |part| PartLook { part, look: Some(LightsLook::default()) };
        let mut now = last + Duration::from_secs(1);
        core.set_part(part(LightPart::Memory)).unwrap();
        assert_eq!(tried(&mut core, now), ["memory"], "the board's look is the same");

        // Picked again at once, it still keeps the usual spacing.
        core.set_part(part(LightPart::Memory)).unwrap();
        assert_eq!(tried(&mut core, now), [""; 0]);
        now += FRAME * 2;
        assert_eq!(tried(&mut core, now), ["memory"]);

        now += FRAME * 2;
        core.set_lights(true, LightsLook::default()).unwrap();
        assert_eq!(tried(&mut core, now), ["board"], "the memory has a look of its own");

        now += FRAME * 2;
        core.set_every_part(LightsLook::default()).unwrap();
        assert_eq!(tried(&mut core, now), ["board", "memory"]);
    }

    #[test]
    fn switching_the_lights_on_tries_everything_again() {
        let (mut core, last) = resting();
        let switch_off_and_on = |core: &mut Core| {
            core.set_lights(false, LightsLook::default()).unwrap();
            core.set_lights(true, LightsLook::default()).unwrap();
            core.look_around();
        };
        let now = last + Duration::from_secs(1);
        switch_off_and_on(&mut core);
        assert_eq!(tried(&mut core, now), ["board", "memory"]);

        // Flicking the switch doesn't send more than usual.
        switch_off_and_on(&mut core);
        assert_eq!(tried(&mut core, now), [""; 0]);
        assert_eq!(tried(&mut core, now + FRAME * 2), ["board", "memory"]);
    }

    /// Lights on: memory, and a board without connectors.
    fn lit() -> Core {
        let (mut core, _) = Core::new();
        core.colour_memory_too();
        core.lights.are(&[device("memory", PartKind::Memory, 10), device("board", PartKind::Board, 1)]);
        core.set_lights(true, LightsLook::default()).unwrap();
        core
    }
    /// As a window that knows what is there.
    impl Core {
        pub(crate) fn put_scene(&mut self, scene: Scene) -> Result<(), RpcError> {
            let was = self.scenes.as_ref().and_then(|scenes| scenes.find(&scene.name)).cloned();
            self.save_scene(SceneSave { scene, was })
        }
        pub(crate) fn rename_scene(&mut self, name: &str, to: &str) -> Result<(), RpcError> {
            let was = self.scenes.as_ref().and_then(|scenes| scenes.find(name)).cloned().unwrap();
            self.save_scene(SceneSave { scene: Scene { name: to.into(), ..was.clone() }, was: Some(was) })
        }
    }
    fn dimmed(brightness: f64) -> LightsLook {
        LightsLook { brightness, ..LightsLook::default() }
    }
    fn named(name: &str) -> Scene {
        Scene { name: name.into(), ..Scene::default() }
    }

    #[test]
    fn a_scene_sets_the_pc_s_lights_that_are_there_and_says_the_rest() {
        let mut core = lit();
        for (part, brightness) in [(LightPart::Pump, 0.2), (LightPart::Board, 0.3)] {
            core.set_part(PartLook { part, look: Some(dimmed(brightness)) }).unwrap();
        }
        let parts = [(LightPart::Memory, dimmed(0.6)), (LightPart::CaseFans, dimmed(0.7))].into();
        let lights = SceneLights { all: Some(dimmed(0.5)), parts };
        core.put_scene(Scene { lights, ..named("Dim") }).unwrap();

        let started = core.start_scene("dim").unwrap();
        let skipped = started.skipped.iter().map(|skipped| match skipped {
            Skipped::Part { part, .. } => *part,
            other => panic!("{other:?}"),
        });
        assert_eq!(skipped.collect::<Vec<_>>(), [LightPart::CaseFans, LightPart::Pump]);
        assert_eq!(core.chosen.look, dimmed(0.5));
        // The board follows the whole PC now, and the pump that isn't there keeps what it had.
        assert_eq!(core.chosen.own, [(LightPart::Memory, dimmed(0.6)), (LightPart::Pump, dimmed(0.2))].into());
        let from = |core: &Core| (core.chosen.from_scene.all.clone(), core.chosen.from_scene.parts.clone());
        let dim = Some("Dim".to_owned());
        assert_eq!(from(&core), (dim.clone(), [(LightPart::Memory, "Dim".to_owned())].into()));

        // What a person changes is theirs from then on. The switch alone changes no look.
        core.set_part(PartLook { part: LightPart::Memory, look: Some(dimmed(0.1)) }).unwrap();
        core.set_lights(false, dimmed(0.5)).unwrap();
        assert_eq!(from(&core), (dim.clone(), BTreeMap::new()));
        core.set_lights(true, dimmed(0.9)).unwrap();
        assert_eq!(from(&core), (None, BTreeMap::new()));
        core.start_scene("Dim").unwrap();
        core.set_every_part(dimmed(0.5)).unwrap();
        assert_eq!(from(&core), (None, BTreeMap::new()), "also when they pick the same");
    }

    #[test]
    fn a_scene_doesn_t_touch_memory_that_is_left_alone() {
        let (mut core, _) = Core::new();
        core.lights.are(&[device("memory", PartKind::Memory, 10), device("board", PartKind::Board, 1)]);
        core.set_lights(true, LightsLook::default()).unwrap();
        let lights = SceneLights { all: None, parts: [(LightPart::Memory, dimmed(0.6))].into() };
        core.put_scene(Scene { lights, ..named("Memory") }).unwrap();
        let started = core.start_scene("Memory").unwrap();
        let why = "It is left alone for now.".to_owned();
        assert_eq!(started.skipped, [Skipped::Part { part: LightPart::Memory, why }]);
        assert!(core.chosen.own.is_empty() && core.chosen.from_scene.is_empty());
    }

    #[test]
    fn a_scene_leaves_the_lights_alone_that_aren_t_ours_or_aren_t_there() {
        let (mut core, _) = Core::new();
        core.lights.are(&[device("memory", PartKind::Memory, 10)]);
        let left_alone = |core: &mut Core| {
            let before = core.chosen.clone();
            let started = core.start_scene("Work").unwrap();
            assert!(matches!(started.skipped[..], [Skipped::Lights { .. }]), "{started:?}");
            assert_eq!(core.chosen, before);
        };
        left_alone(&mut core);
        core.set_lights(true, LightsLook::default()).unwrap();
        core.lights.are(&[]);
        left_alone(&mut core);
    }

    #[test]
    fn a_new_name_goes_along_and_a_deleted_scene_leaves_the_looks() {
        let mut core = lit();
        core.start_scene("Work").unwrap();
        let look = core.chosen.look.clone();
        core.rename_scene("work", "Day").unwrap();
        assert_eq!(core.chosen.from_scene.all.as_deref(), Some("Day"));
        core.put_scene(named("DAY")).unwrap();
        assert_eq!(core.chosen.from_scene.all.as_deref(), Some("DAY"));
        core.delete_scene("day").unwrap();
        assert!(core.chosen.from_scene.is_empty());
        assert_eq!(core.chosen.look, look);
        assert!(core.start_scene("DAY").unwrap_err().message.contains("no scene"));
    }

    struct NoVault;
    impl crate::store::Vault for NoVault {
        fn seal(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn open(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    #[test]
    fn scenes_are_kept_and_a_file_that_can_t_be_read_is_not_written_over() {
        let folder = std::env::temp_dir().join(format!("controlspawn-core-scenes-{}", std::process::id()));
        let open = || {
            let (mut core, _) = Core::new();
            core.use_store(Store::new(folder.clone(), NoVault));
            core
        };
        let count = |core: &Core| core.scenes.as_ref().map(|scenes| scenes.list().len());
        let mut core = open();
        core.put_scene(named("Mine")).unwrap();
        assert_eq!(count(&open()), Some(7));
        assert_eq!(core.put_scene(named(" ")).unwrap_err().code, rpc::code::INVALID_PARAMS);

        // What couldn't be saved didn't happen.
        std::fs::create_dir(folder.join("scenes.new")).unwrap();
        assert_eq!(core.delete_scene("Mine").unwrap_err().code, rpc::code::INTERNAL);
        assert_eq!(count(&core), Some(7));

        // Neither does a scene start for the lamps when the look of the PC's lights couldn't be kept.
        core.colour_memory_too();
        core.lights.are(&[device("memory", PartKind::Memory, 10)]);
        core.set_lights(true, LightsLook::default()).unwrap();
        let lamp: DeviceId = "com.example.lamp:1".parse().unwrap();
        let now = core.now();
        let (name, capabilities) = ("Desk".to_owned(), vec![CapabilityKind::Light]);
        core.hub.heard(Event::Added { device: lamp.clone(), name, model: None, capabilities }, now);
        core.hub.heard(Event::Health { device: lamp, state: HealthState::Online, reason: None }, now);
        std::fs::create_dir(folder.join("lights.new")).unwrap();
        assert_eq!(core.start_scene("Work").unwrap_err().code, rpc::code::INTERNAL);
        assert_eq!(core.hub.next_change(now), None);
        std::fs::remove_dir(folder.join("lights.new")).unwrap();
        core.start_scene("Work").unwrap();
        assert!(core.hub.next_change(now).is_some());

        // Or it would still write while the folder goes.
        drop(core);
        std::fs::remove_file(folder.join("scenes.json")).unwrap();
        std::fs::create_dir(folder.join("scenes.json")).unwrap();
        let mut core = open();
        assert_eq!(count(&core), None);
        for refused in [core.start_scene("Work").map(drop), core.put_scene(named("Mine")), core.delete_scene("Work")] {
            assert!(refused.unwrap_err().message.contains("couldn't be read"));
        }
        drop(core);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_window_hears_of_a_damaged_control_json() {
        let folder = std::env::temp_dir().join(format!("controlspawn-core-control-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("control.json"), "{").unwrap();
        let (mut core, _) = Core::new();
        core.use_store(Store::new(folder.clone(), NoVault));
        let note = "Who set each of your lamps couldn't be read. Your lamps stay as they are, and nobody is in control of \
                    them. The old file is kept as control.damaged.";
        assert_eq!(core.hub.snapshot().notes, [note]);
        drop(core);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_a_device_reads_goes_into_the_history_while_it_answers() {
        let folder = std::env::temp_dir().join(format!("controlspawn-core-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let (mut core, _) = Core::new();
        core.use_store(Store::new(folder.clone(), NoVault));
        let mouse: DeviceId = "com.example.mouse:1".parse().unwrap();
        let (name, capabilities) = ("Mouse".to_owned(), vec![CapabilityKind::Battery]);
        let now = core.now();
        core.hub.heard(Event::Added { device: mouse.clone(), name, model: None, capabilities }, now);
        let state = cs_model::Battery::new(Some(80), None).unwrap();
        core.hub.heard(Event::Battery { device: mouse.clone(), state }, now);
        assert_eq!(core.hub.readings().count(), 0, "it doesn't answer yet");
        core.hub.heard(Event::Health { device: mouse, state: HealthState::Online, reason: None }, now);
        core.record();

        let (answer, answered) = oneshot::channel();
        core.asked(Ask::HistoryList(Default::default()), answer);
        let list = answered.blocking_recv().unwrap().unwrap();
        assert_eq!(list["series"], json!([{ "of": "device", "device": "com.example.mouse:1", "reading": "battery" }]));
        drop(core);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_kept_password_does_not_follow_to_a_new_address() {
        let form: Vec<manifest::Field> = serde_json::from_value(json!([
            { "name": "address", "label": "Address", "kind": "text" },
            { "name": "password", "label": "Password", "kind": "secret" },
        ]))
        .unwrap();
        let old = Map::from_iter([("address".to_owned(), json!("192.0.2.1"))]);
        let asks = |settings: &Map<String, Value>, answers: Value, kept: bool| {
            would_follow(&form, settings, &serde_json::from_value(answers).unwrap(), |_| kept).is_some()
        };
        assert!(asks(&old, json!({ "address": "192.0.2.9" }), true));
        assert!(asks(&old, json!({ "address": "" }), true), "or it could go in two steps");
        assert!(asks(&Map::new(), json!({ "address": "192.0.2.9" }), true));
        for fine in [
            json!({}),
            json!({ "address": " 192.0.2.1 " }),
            json!({ "password": "new" }),
            json!({ "address": "192.0.2.9", "password": "new" }),
            json!({ "address": "192.0.2.9", "password": "" }),
        ] {
            assert!(!asks(&old, fine.clone(), true), "{fine}");
        }
        assert!(!asks(&old, json!({ "address": "192.0.2.9" }), false));
    }
}
