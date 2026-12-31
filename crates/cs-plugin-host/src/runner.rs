//! Keeps one plugin running: starts it, talks to it, and starts it again when it fails.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::io;

use cs_ipc::rpc::RpcError;
use cs_model::{DeviceId, LightSet};
use cs_plugin_protocol::messages::HexBytes;
use cs_plugin_protocol::{code, limits};
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};

use crate::lifecycle::{Lifecycle, Moment, State};
use crate::session::{Allowed, Ending, Event, Session};

/// Starts the plugin's process, in its box, and hands over the pipe once the right process has opened it.
pub trait Launcher: Send {
    type Pipe: AsyncRead + AsyncWrite + Send + Unpin;
    /// Dropping it ends the process and everything it started.
    type Process: Send;

    fn launch(&mut self) -> impl Future<Output = io::Result<(Self::Pipe, Self::Process)>> + Send;
}

pub type Done = oneshot::Sender<Result<(), RpcError>>;

#[derive(Debug)]
pub enum Order {
    Light {
        device: DeviceId,
        set: LightSet,
        done: Done,
    },
    /// Three bytes for each light of a `zones@1` device.
    Colors {
        device: DeviceId,
        colors: HexBytes,
        done: Done,
    },
    /// A person pressed "Turn off". Refused when the plugin isn't running, and never kept for later.
    SwitchOff {
        device: DeviceId,
        done: Done,
    },
    Discover {
        done: Done,
    },
    /// All settings, not only the new ones. A restarted plugin gets them too.
    Settings(Map<String, Value>),
    /// The answer to an [`Event::Asks`]. `run` is the one it came with: an answer may come after a restart, and the
    /// new process counts from 1 again.
    Answer {
        run: u64,
        id: u64,
        result: Result<Value, RpcError>,
    },
    TurnOff,
    /// Turned on again, or Try again was pressed.
    TurnOn,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    State(State),
    /// Couldn't even be started.
    NotStarted(String),
    Plugin {
        run: u64,
        event: Event,
    },
}

/// The core has gone, so there is nobody left to run the plugin for.
struct CoreGone;

pub struct Runner<L> {
    launcher: L,
    allowed: Allowed,
    data_dir: String,
    settings: Map<String, Value>,
    orders: mpsc::Receiver<Order>,
    reports: mpsc::Sender<Report>,
    life: Lifecycle,
    told: Option<State>,
    /// Turned on again while it was still stopping.
    on_again: bool,
    run: u64,
    since: Instant,
}

impl<L: Launcher> Runner<L> {
    pub fn new(
        launcher: L,
        allowed: Allowed,
        data_dir: String,
        settings: Map<String, Value>,
        orders: mpsc::Receiver<Order>,
        reports: mpsc::Sender<Report>,
    ) -> Self {
        let life = Lifecycle::default();
        Self {
            launcher,
            allowed,
            data_dir,
            settings,
            orders,
            reports,
            life,
            told: None,
            on_again: false,
            run: 0,
            since: Instant::now(),
        }
    }

    /// Runs until the core drops its end of `orders` or `reports`. The process is gone when this returns.
    pub async fn run(mut self) {
        while self.step().await.is_ok() {}
    }

    fn now(&self) -> Moment {
        self.since.elapsed()
    }

    async fn step(&mut self) -> Result<(), CoreGone> {
        self.tell_state().await?;
        let now = self.now();
        if self.life.start(now) {
            self.tell_state().await?;
            return self.one_run().await;
        }
        let order = match self.life.state() {
            State::Failed { retry_at } => tokio::select! {
                order = self.orders.recv() => order,
                () = sleep_until(self.since + retry_at) => return Ok(()),
            },
            _ => self.orders.recv().await,
        };
        self.while_down(order.ok_or(CoreGone)?);
        Ok(())
    }

    fn while_down(&mut self, order: Order) {
        match order {
            Order::Light { done, .. } | Order::Colors { done, .. } | Order::SwitchOff { done, .. } | Order::Discover { done } => {
                // Nobody listening any more is fine.
                let _ = done.send(Err(RpcError::new(code::OFFLINE, "The plugin isn't running.")));
            }
            Order::Settings(settings) => self.settings = settings,
            Order::Answer { .. } => {}
            Order::TurnOff => {
                let _ = self.life.stop();
            }
            Order::TurnOn => self.life.try_again(),
        }
    }

    /// The state, if the core hasn't heard it yet.
    fn new_state(&mut self) -> Option<Report> {
        let state = self.life.state();
        (self.told.replace(state) != Some(state)).then_some(Report::State(state))
    }

    async fn tell_state(&mut self) -> Result<(), CoreGone> {
        match self.new_state() {
            Some(report) => self.reports.send(report).await.map_err(|_| CoreGone),
            None => Ok(()),
        }
    }

    async fn one_run(&mut self) -> Result<(), CoreGone> {
        self.run += 1;
        let started = timeout(limits::START_WITHIN, self.launcher.launch()).await;
        let (pipe, process) = match started.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into())) {
            Ok(started) => started,
            Err(error) => {
                self.life.failed(self.now());
                return self.reports.send(Report::NotStarted(error.to_string())).await.map_err(|_| CoreGone);
            }
        };
        let ending = self.talk(pipe).await;
        // Gone before anyone hears about it, so a restart never meets the old process.
        drop(process);
        match ending? {
            Ending::Stopped => self.life.stopped(),
            _ => {
                self.life.failed(self.now());
            }
        }
        if std::mem::take(&mut self.on_again) && self.life.state() == State::Stopped {
            self.life.try_again();
        }
        Ok(())
    }

    async fn talk(&mut self, pipe: L::Pipe) -> Result<Ending, CoreGone> {
        let (mut reader, mut writer) = tokio::io::split(pipe);
        let mut session = Session::new(self.allowed.clone(), self.data_dir.clone(), self.settings.clone(), self.now());
        let mut calls: BTreeMap<u64, Done> = BTreeMap::new();
        let (mut chunk, mut unsent) = (vec![0; 16 * 1024], Vec::new());
        // One step makes few reports, and the next step waits until they are gone, so this stays small.
        let (mut news, mut ending) = (VecDeque::new(), None);
        loop {
            while let Some(event) = session.next_event() {
                match &event {
                    Event::Answered { call, result } => {
                        if let Some(done) = calls.remove(call) {
                            let _ = done.send(result.clone());
                        }
                        continue;
                    }
                    Event::Ready { .. } => self.life.ready(self.now()),
                    Event::Over(why) => ending = Some(why.clone()),
                    _ => {}
                }
                news.push_back(Report::Plugin { run: self.run, event });
            }
            news.extend(self.new_state());
            if news.is_empty()
                && let Some(ending) = ending
            {
                return Ok(ending);
            }
            if unsent.is_empty() {
                unsent = session.next_output().unwrap_or_default();
            }
            let wake = session.wake_at().map_or_else(Instant::now, |at| self.since + at);
            // When the core is slow to take the news, we stop reading, and the plugin has to wait. It isn't frozen
            // then, so the clock stands still too.
            let listening = news.is_empty();
            tokio::select! {
                room = self.reports.reserve(), if !listening => {
                    let room = room.map_err(|_| CoreGone)?;
                    if let Some(report) = news.pop_front() {
                        room.send(report);
                    }
                }
                sent = writer.write(&unsent), if !unsent.is_empty() && !session.is_over() => match sent {
                    Ok(n) if n > 0 => drop(unsent.drain(..n)),
                    _ => session.closed(),
                },
                got = reader.read(&mut chunk), if listening => match got {
                    Ok(n) if n > 0 => session.received(&chunk[..n], self.since.elapsed()),
                    _ => session.closed(),
                },
                order = self.orders.recv(), if listening => match order {
                    Some(Order::Light { device, set, done }) => {
                        let call = session.light(&device, &set, self.since.elapsed());
                        keep(&mut calls, call, done);
                    }
                    Some(Order::Colors { device, colors, done }) => {
                        let call = session.colors(&device, colors, self.since.elapsed());
                        keep(&mut calls, call, done);
                    }
                    Some(Order::SwitchOff { device, done }) => {
                        let call = session.switch_off(&device, self.since.elapsed());
                        keep(&mut calls, call, done);
                    }
                    Some(Order::Discover { done }) => {
                        let call = session.discover(self.since.elapsed());
                        keep(&mut calls, call, done);
                    }
                    Some(Order::Settings(settings)) => {
                        self.settings = settings.clone();
                        session.settings_changed(settings);
                    }
                    Some(Order::Answer { run, id, result }) if run == self.run => session.answer(id, result),
                    Some(Order::Answer { .. }) => {}
                    Some(Order::TurnOn) => self.on_again = true,
                    Some(Order::TurnOff) => {
                        self.on_again = false;
                        let _ = self.life.stop();
                        session.stop(self.since.elapsed());
                    }
                    None => return Err(CoreGone),
                },
                () = sleep_until(wake), if listening => session.tick(self.since.elapsed()),
            }
        }
    }
}

fn keep(calls: &mut BTreeMap<u64, Done>, call: Result<u64, RpcError>, done: Done) {
    match call {
        Ok(call) => {
            calls.insert(call, done);
        }
        Err(error) => {
            let _ = done.send(Err(error));
        }
    }
}

#[cfg(test)]
mod tests;
