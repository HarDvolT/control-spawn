//! Keeps the plugins running, and carries what the [`Hub`] decides to them and to the window.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cs_ipc::core::{Ask, Snapshot};
use cs_ipc::rpc::{self, RpcError};
use cs_model::PluginId;
use cs_model::control::Moment;
use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::session::Ask as Wants;
use cs_plugin_host::{Allowed, Ending, Event, State};
use cs_plugin_protocol::code;
use cs_plugin_protocol::manifest::Manifest;
use cs_plugin_protocol::messages::LogLevel;
use serde_json::Map;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

use crate::hub::{Change, Hub, Went};
use crate::usb::{self, Question, Usb};

/// One change per lamp is on its way at most, so this is plenty for a scene with many lamps.
const ORDERS: usize = 64;
const REPORTS: usize = 64;
const ASKS: usize = 32;
/// A plugin that is being ended has a second. More would hold up Windows when the PC shuts down.
const PLUGINS_END_WITHIN: Duration = Duration::from_secs(3);

pub type Answer = oneshot::Sender<Result<(), RpcError>>;

/// The window's way in. One for each connection.
#[derive(Debug, Clone)]
pub struct Door {
    asks: mpsc::Sender<(Ask, Answer)>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
}

impl Door {
    /// Answered when the wish is noted, not when the lamp has done it. How the lamp is comes with the snapshots.
    pub async fn ask(&self, ask: Ask) -> Result<(), RpcError> {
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

pub struct Core {
    hub: Hub,
    plugins: BTreeMap<PluginId, mpsc::Sender<Order>>,
    usb: Option<Arc<dyn Usb>>,
    /// One thread for each plugin that may use a USB device. It ends when this end is dropped.
    usb_desks: BTreeMap<PluginId, std::sync::mpsc::Sender<Question>>,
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
            usb_desks: BTreeMap::new(),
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

    /// Has to be called inside Tokio.
    pub fn add_plugin<L: Launcher + 'static>(&mut self, manifest: &Manifest, launcher: L, data_dir: String) {
        let id = manifest.id.clone();
        let (orders, for_runner) = mpsc::channel(ORDERS);
        let (tell, mut told) = mpsc::channel(8);
        let runner = Runner::new(launcher, Allowed::from(manifest), data_dir, Map::new(), for_runner, tell);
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
            let (ask, questions) = std::sync::mpsc::channel();
            let (wanted, answers) = (manifest.permissions.hid.clone(), orders.clone());
            let desk = move || usb::answer(&usb, &wanted, &questions, &answers);
            // Without a thread, its questions are answered as if there were no USB.
            if std::thread::Builder::new().name("usb".into()).spawn(desk).is_ok() {
                self.usb_desks.insert(id.clone(), ask);
            }
        }
        self.hub.add_plugin(id.clone(), manifest.name.clone());
        self.plugins.insert(id, orders);
    }

    /// Runs until `stop` is done. The plugins' processes are gone when this returns.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        tokio::pin!(stop);
        loop {
            self.send_changes();
            if let Some(snapshot) = self.hub.news() {
                self.snapshots.send_replace(Arc::new(snapshot));
            }
            let wake = self.hub.wake_at(self.now()).map(|at| self.since + at);
            tokio::select! {
                () = &mut stop => break,
                // Never None: we hold a sender ourselves.
                Some((plugin, report)) = self.reports.recv() => self.heard(&plugin, report),
                Some((ask, answer)) = self.asks.recv() => {
                    // Whoever asked may have gone.
                    let _ = answer.send(self.asked(ask));
                }
                Some(Ok((change, went))) = self.on_the_way.join_next() => self.hub.done(&change, &went, self.since.elapsed()),
                () = sleep_until(wake.unwrap_or(self.since)), if wake.is_some() => {}
            }
        }
        // Without orders a runner ends its plugin and then itself. It must be able to say so until the end.
        self.plugins.clear();
        self.usb_desks.clear();
        self.reports.close();
        let _ = timeout(PLUGINS_END_WITHIN, async { while self.runners.join_next().await.is_some() {} }).await;
    }

    fn now(&self) -> Moment {
        self.since.elapsed()
    }

    fn send_changes(&mut self) {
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
        }
    }

    fn heard(&mut self, id: &PluginId, report: Report) {
        match report {
            Report::State(state) => {
                self.hub.plugin_state(id, state);
                if let State::Running { .. } = state {
                    self.find_devices(id);
                }
            }
            Report::NotStarted(why) => self.hub.plugin_trouble(id, format!("It couldn't be started: {why}")),
            Report::Plugin { event: Event::Over(Ending::Stopped), .. } => {}
            Report::Plugin { event: Event::Over(ending), .. } => self.hub.plugin_trouble(id, format!("Last time, {ending}.")),
            Report::Plugin { event: Event::Asks { id: ask, ask: wants }, run } => {
                if matches!(wants, Wants::HidList | Wants::HidRequest(_))
                    && let Some(desk) = self.usb_desks.get(id)
                    && desk.send(Question { run, id: ask, ask: wants }).is_ok()
                {
                    return;
                }
                let no = Err(RpcError::new(code::NOT_ALLOWED, "This version of the core can't do that yet."));
                self.order(id, Order::Answer { run, id: ask, result: no });
            }
            // The window shows it as long as the plugin has nothing better to show.
            Report::Plugin { event: Event::Log { level: LogLevel::Warning | LogLevel::Error, text }, .. } => {
                self.hub.plugin_trouble(id, text);
            }
            Report::Plugin { event, .. } => self.hub.heard(event, self.since.elapsed()),
        }
    }

    fn asked(&mut self, ask: Ask) -> Result<(), RpcError> {
        match ask {
            // The connection said hello for itself.
            Ask::Hello { .. } => Ok(()),
            Ask::SetLight { device, set } => self.hub.set(&device, &set),
            Ask::GiveBack { device } => self.hub.give_back(&device),
            Ask::FindDevices {} => {
                for id in self.plugins.keys().cloned().collect::<Vec<_>>() {
                    self.find_devices(&id);
                }
                Ok(())
            }
            Ask::TurnPlugin { plugin, on } => {
                let sent = self.order(&plugin, if on { Order::TurnOn } else { Order::TurnOff });
                if sent { Ok(()) } else { Err(RpcError::new(code::NOT_ALLOWED, "That plugin can't be turned on or off now.")) }
            }
        }
    }

    /// What it finds comes as news. If it can't look now, it looks again by itself or when somebody asks.
    fn find_devices(&self, id: &PluginId) {
        self.order(id, Order::Discover { done: oneshot::channel().0 });
    }

    fn order(&self, id: &PluginId, order: Order) -> bool {
        self.plugins.get(id).is_some_and(|plugin| plugin.try_send(order).is_ok())
    }
}
