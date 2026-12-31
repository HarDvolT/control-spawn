//! One Shelly, each output as a plug: reads it every few seconds, and turns an output off when a person asks. Nothing
//! here can turn one on.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::ops::RangeInclusive;
use std::time::Duration;

use cs_plugin_sdk::prelude::{
    CapabilityKind, Device as Entry, Error, HealthState, Host, Plugin, Result, Settings, Switch as State,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use crate::net::{self, Trouble};
use crate::{Device, Done, Output, Reading, ReplyError, Status, read_device_info};

const CAPABILITY: &[CapabilityKind] = &[CapabilityKind::Switch];
/// The entry while we don't know the outputs, so that there is something to show the reason on.
const UNKNOWN: &str = "shelly";
const NAME: &str = "Shelly";
/// For a reading.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// For each of the three messages around an "off". Together they stay under the 5 seconds the app waits.
const OFF_ANSWER_WITHIN: Duration = Duration::from_millis(1400);

const NOT_AT_HOME: &str = "Type in its address as numbers, such as 192.168.0.30. It has to be on your home network.";
const SILENT: &str = "No answer. Does it have power, and is the address right?";
const NOT_SHELLY: &str = "It answers, but not like a Shelly. Is that the right address?";
const PASSWORD: &str = "It has a password on. Logging in isn't built yet, so it can't be read or turned off.";
const TOO_OLD: &str = "This Shelly is too old. Gen2 or newer is needed.";
const ANOTHER: &str = "Another device answers at this address now. If that is right, press Save.";
const NO_OUTPUTS: &str = "It has no switch or light that can be shown.";
const REFUSING: &str = "It is refusing requests for a while.";
const AN_ERROR: &str = "It answers with an error.";

#[derive(Debug, Clone, Copy)]
struct Config {
    read_every: Duration,
    /// The pause after the first failure. It doubles with each one that follows.
    first_pause: Duration,
    longest_pause: Duration,
    /// Only for tests, where the Shelly is a pretend one on this PC.
    loopback: bool,
}

pub struct Shelly {
    config: Config,
    /// The address, and a new value each time the user presses Save.
    typed: watch::Sender<String>,
    watch: Option<Watch>,
}

/// The plugin's side of the watch task.
struct Watch {
    orders: mpsc::UnboundedSender<Order>,
    task: JoinHandle<()>,
}

/// A person pressed "Turn off".
struct Order {
    entry: String,
    done: oneshot::Sender<Result<()>>,
}

impl Default for Shelly {
    fn default() -> Self {
        Self {
            config: Config {
                read_every: Duration::from_secs(5),
                first_pause: Duration::from_secs(2),
                longest_pause: Duration::from_secs(60),
                loopback: false,
            },
            typed: watch::Sender::default(),
            watch: None,
        }
    }
}

impl Plugin for Shelly {
    const CAPABILITIES: &'static [CapabilityKind] = CAPABILITY;

    async fn start(&mut self, _: &Host, settings: &Settings) -> Result<()> {
        self.typed.send_replace(address(settings));
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        if self.watch.as_ref().is_none_or(|watch| watch.task.is_finished()) {
            let (orders, to_do) = mpsc::unbounded_channel();
            let watcher = Watcher { host: host.clone(), config: self.config, orders: to_do, shown: Vec::new() };
            let task = tokio::spawn(watcher.watch(self.typed.subscribe()));
            self.watch = Some(Watch { orders, task });
        }
        Ok(())
    }

    async fn switch_off(&mut self, _: &Host, device: &str) -> Result<()> {
        let watch = self.watch.as_ref().ok_or_else(not_connected)?;
        let (done, answered) = oneshot::channel();
        watch.orders.send(Order { entry: device.to_owned(), done }).map_err(|_| not_connected())?;
        answered.await.unwrap_or_else(|_| Err(not_connected()))
    }

    async fn settings_changed(&mut self, _: &Host, settings: &Settings) {
        self.typed.send_replace(address(settings));
    }

    async fn stop(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.task.abort();
        }
    }
}

/// People copy it from the browser.
fn address(settings: &Settings) -> String {
    let typed = settings.get("address").and_then(|v| v.as_str()).unwrap_or_default().trim();
    let host = typed.strip_prefix("http://").or_else(|| typed.strip_prefix("https://")).unwrap_or(typed);
    host.split('/').next().unwrap_or_default().to_owned()
}

/// Only numbers from the ranges a home network uses. A name could point anywhere.
fn home(typed: &str, loopback: bool) -> Option<SocketAddrV4> {
    let with_port = typed.parse::<SocketAddrV4>();
    let at = with_port.or_else(|_| typed.parse::<Ipv4Addr>().map(|ip| SocketAddrV4::new(ip, 80))).ok()?;
    let ip = at.ip();
    let near = ip.is_private() || ip.is_link_local() || (loopback && ip.is_loopback());
    (near && at.port() != 0).then_some(at)
}

/// One output as the Shelly reports it now.
struct Found {
    entry: String,
    name: String,
    output: Output,
    state: State,
}

fn outputs(device: &Device, status: &Status) -> Vec<Found> {
    let switches = status.switches().iter().map(|s| ("switch", s.id().number(), Output::from(s.id()), s.reading()));
    let lights = status.lights().iter().map(|l| ("light", l.id().number(), Output::from(l.id()), l.reading()));
    let all: Vec<_> = switches.chain(lights).collect();
    let alone = all.len() == 1;
    all.into_iter()
        .map(|(kind, number, output, reading)| Found {
            entry: format!("{}:{kind}:{number}", device.id()),
            // People count from 1, the messages from 0.
            name: if alone { NAME.to_owned() } else { format!("{NAME} {kind} {}", u16::from(number) + 1) },
            output,
            state: state(reading),
        })
        .collect()
}

/// What `switch@1` can carry. A number it can't, such as power flowing back, is unknown and not 0.
fn state(reading: &Reading) -> State {
    let within = |value: Option<f64>, range: RangeInclusive<f64>| value.map(f64::round).filter(|v| range.contains(v));
    let watts = within(reading.watts(), 0.0..=100_000.0).map(|w| w as u32);
    let celsius = within(reading.celsius(), -50.0..=200.0).map(|c| c as i16);
    State::new(reading.on(), watts, celsius).unwrap_or_default()
}

/// An entry the app has.
struct Shown {
    entry: String,
    name: String,
    /// None for [`UNKNOWN`].
    output: Option<Output>,
    /// None while it isn't online.
    told: Option<State>,
}

/// The watch task's side. Everything that goes to the Shelly goes from here.
struct Watcher {
    host: Host,
    config: Config,
    orders: mpsc::UnboundedReceiver<Order>,
    shown: Vec<Shown>,
}

impl Watcher {
    async fn watch(mut self, mut typed: watch::Receiver<String>) {
        let mut before = String::new();
        loop {
            let address = typed.borrow_and_update().clone();
            if address != before {
                // They belong to the old address, which nobody watches any more.
                self.keep(&[]).await;
                before.clone_from(&address);
            }
            tokio::select! {
                () = self.follow(&address) => {}
                changed = typed.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// Stays with one address. The caller drops it when the user presses Save.
    async fn follow(&mut self, typed: &str) {
        if typed.is_empty() {
            return self.refuse_all().await;
        }
        let Some(to) = home(typed, self.config.loopback) else {
            self.trouble(HealthState::NeedsSetup, NOT_AT_HOME).await;
            return self.refuse_all().await;
        };
        // The Shelly that was here first. Another one is only taken over when the user says so.
        let mut first: Option<String> = None;
        // The one that answered last time, while it does.
        let mut live: Option<Device> = None;
        let mut pause = self.config.first_pause;
        let mut next = Instant::now();
        loop {
            tokio::select! {
                // An "off" doesn't wait for a reading: that one is dropped, so it can't report an older state.
                biased;
                Some(order) = self.orders.recv() => {
                    let went = match &live {
                        Some(device) => self.off(to, device, &order.entry).await,
                        None => Err(not_connected()),
                    };
                    // Nobody listening any more is fine.
                    let _ = order.done.send(went);
                }
                read = look(to, next) => {
                    let wrong = match read {
                        Ok((device, status)) => {
                            let found = outputs(&device, &status);
                            if first.get_or_insert_with(|| device.id().to_owned()) != device.id() {
                                Some((HealthState::Offline, ANOTHER))
                            } else if found.is_empty() {
                                Some((HealthState::Unsupported, NO_OUTPUTS))
                            } else {
                                self.show(device.model(), found).await;
                                live = Some(device);
                                None
                            }
                        }
                        Err(trouble) => Some(words(trouble)),
                    };
                    if let Some((state, why)) = wrong {
                        live = None;
                        self.trouble(state, why).await;
                        next = Instant::now() + pause;
                        pause = (pause * 2).min(self.config.longest_pause);
                    } else {
                        pause = self.config.first_pause;
                        next = Instant::now() + self.config.read_every;
                    }
                }
            }
        }
    }

    /// There is no address to send to.
    async fn refuse_all(&mut self) {
        while let Some(order) = self.orders.recv().await {
            let _ = order.done.send(Err(not_connected()));
        }
        std::future::pending().await
    }

    /// Sends "off" once, to the Shelly it was meant for, and then says what that one shows.
    async fn off(&mut self, to: SocketAddrV4, device: &Device, entry: &str) -> Result<()> {
        let output = self.shown.iter().find(|s| s.entry == entry).and_then(|s| s.output).ok_or_else(not_connected)?;
        // An address can move to another plug, and an answer only names its sender after the command was done.
        let there = net::send(to, read_device_info(), OFF_ANSWER_WITHIN)
            .await
            .map_err(|trouble| Error::other(format!("Nothing was sent to it. {}", words(trouble).1)))?;
        if there.id() != device.id() {
            return Err(Error::other("Another device answers at its address now, so nothing was sent to it."));
        }

        let sent = net::send(to, device.turn_off(output), OFF_ANSWER_WITHIN).await;
        let mut on = None;
        if let Ok(status) = net::send(to, device.read_status(), OFF_ANSWER_WITHIN).await {
            let found = outputs(device, &status);
            on = found.iter().find(|f| f.output == output).and_then(|f| f.state.on);
            if !found.is_empty() {
                self.show(device.model(), found).await;
            }
        }

        match sent {
            Err(Trouble::NoAnswer) => Err(Error::other("It didn't answer.")),
            Err(Trouble::Reply(error)) => Err(Error::other(format!("It didn't take the command: {error}."))),
            Ok(Done) => match on {
                Some(false) => Ok(()),
                Some(true) => Err(Error::other("It took the command, but says it is still on.")),
                None => Err(Error::other("It took the command, but didn't say whether it is off.")),
            },
        }
    }

    /// Removes the entries that aren't in the list.
    async fn keep(&mut self, wanted: &[&str]) {
        for gone in self.shown.extract_if(.., |s| !wanted.contains(&s.entry.as_str())).collect::<Vec<_>>() {
            self.host.remove(&gone.entry).await;
        }
    }

    async fn show(&mut self, model: Option<&str>, found: Vec<Found>) {
        self.keep(&found.iter().map(|f| f.entry.as_str()).collect::<Vec<_>>()).await;
        for Found { entry, name, output, state } in found {
            let known = self.shown.iter().position(|s| s.entry == entry);
            let at = match known {
                Some(at) if self.shown[at].name == name => at,
                _ => {
                    let mut new = Entry::new(&entry, &name, CAPABILITY);
                    if let Some(model) = model {
                        new = new.model(model);
                    }
                    // Tried again at the next reading.
                    if self.host.add(new).await.is_err() {
                        continue;
                    }
                    match known {
                        Some(at) => {
                            self.shown[at].name = name;
                            at
                        }
                        None => {
                            self.shown.push(Shown { entry, name, output: Some(output), told: None });
                            self.shown.len() - 1
                        }
                    }
                }
            };
            let shown = &mut self.shown[at];
            if shown.told.is_none() {
                self.host.online(&shown.entry).await;
            }
            if shown.told != Some(state) {
                self.host.switch(&shown.entry, &state).await;
                shown.told = Some(state);
            }
        }
    }

    async fn trouble(&mut self, state: HealthState, why: &str) {
        if self.shown.is_empty() && self.host.add(Entry::new(UNKNOWN, NAME, CAPABILITY)).await.is_ok() {
            self.shown.push(Shown { entry: UNKNOWN.into(), name: NAME.into(), output: None, told: None });
        }
        for shown in &mut self.shown {
            shown.told = None;
            self.host.health(&shown.entry, state, Some(why)).await;
        }
    }
}

/// Who is there, and what its outputs do.
async fn look(to: SocketAddrV4, at: Instant) -> std::result::Result<(Device, Status), Trouble> {
    sleep_until(at).await;
    let device = net::send(to, read_device_info(), ANSWER_WITHIN).await?;
    if device.password_on() == Some(true) {
        return Err(Trouble::Reply(ReplyError::PasswordNeeded));
    }
    let status = net::send(to, device.read_status(), ANSWER_WITHIN).await?;
    Ok((device, status))
}

/// For the user.
fn words(trouble: Trouble) -> (HealthState, &'static str) {
    use HealthState::{NeedsSetup, Offline, Unsupported};
    let Trouble::Reply(error) = trouble else { return (Offline, SILENT) };
    match error {
        ReplyError::PasswordNeeded => (NeedsSetup, PASSWORD),
        ReplyError::TooOld => (Unsupported, TOO_OLD),
        ReplyError::TooManyRequests => (Offline, REFUSING),
        ReplyError::WrongDevice => (Offline, ANOTHER),
        ReplyError::TooLong | ReplyError::NotJson | ReplyError::NotShelly => (Offline, NOT_SHELLY),
        _ => (Offline, AN_ERROR),
    }
}

fn not_connected() -> Error {
    Error::other("It isn't connected right now, so nothing was sent.")
}

#[cfg(test)]
mod tests;
