//! One WLED controller as one lamp: reads it every few seconds, and hands it what the user wants.

use std::convert::Infallible;
use std::future::pending;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use cs_plugin_sdk::prelude::{
    CapabilityKind, Device, Error, HealthState, Host, LightSet, LightState, LogLevel, Plugin, Result, Rgb, Settings,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until};

use crate::net::{self, Trouble};
use crate::{Brightness, Change, Changes, Colour, Light, MAX_REPEATS, Pace, ReplyError, Request, Target};
use crate::{read_effects, read_light};

/// One strip for now.
const STRIP: &str = "strip";
const UNNAMED: &str = "WLED light";
/// The effect WLED calls "Solid": one plain colour.
const SOLID: u8 = 0;

const NO_ADDRESS: &str = "Type in its address.";
const NOT_AT_HOME: &str = "Type in its address as numbers, such as 192.168.0.20. It has to be on your home network.";
const SILENT: &str = "No answer. Is it switched on, and is the address right?";
const NOT_WLED: &str = "It answers, but not like WLED. Is that the right address?";
const BUSY: &str = "It keeps saying that it is busy.";
const NOT_TAKEN: &str = "The strip didn't take a change.";

#[derive(Debug, Clone, Copy)]
struct Config {
    read_every: Duration,
    /// The pause after the first failure. It doubles with each one that follows.
    first_pause: Duration,
    longest_pause: Duration,
    /// Only for tests, where the strip is a pretend one on this PC.
    loopback: bool,
}

pub struct Wled {
    config: Config,
    /// The address, and a new value each time the user presses Save.
    typed: watch::Sender<String>,
    watch: Option<Watch>,
}

/// The plugin's side of the watch task.
struct Watch {
    wishes: mpsc::UnboundedSender<Change>,
    /// What the strip is, while it answers. None while it doesn't.
    light: watch::Receiver<Option<Arc<Light>>>,
    task: JoinHandle<()>,
}

impl Default for Wled {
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

impl Plugin for Wled {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn start(&mut self, _: &Host, settings: &Settings) -> Result<()> {
        self.typed.send_replace(address(settings));
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        if self.watch.as_ref().is_none_or(|watch| watch.task.is_finished()) {
            let (wishes, to_do) = mpsc::unbounded_channel();
            let (shown, light) = watch::channel(None);
            let strip =
                Strip { host: host.clone(), config: self.config, wishes: to_do, shown, told: None, start: Instant::now() };
            let task = tokio::spawn(strip.watch(self.typed.subscribe()));
            self.watch = Some(Watch { wishes, light, task });
        }
        Ok(())
    }

    /// A strip that doesn't answer refuses: the wish would otherwise come true hours later.
    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> Result<()> {
        let watch = self.watch.as_ref().filter(|_| device == STRIP).ok_or(Error::Offline)?;
        let light = watch.light.borrow().clone().ok_or(Error::Offline)?;
        let change = change(set.get(), &light).ok_or(Error::Unsupported)?;
        watch.wishes.send(change).map_err(|_| Error::Offline)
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

/// The watch task's side.
struct Strip {
    host: Host,
    config: Config,
    wishes: mpsc::UnboundedReceiver<Change>,
    shown: watch::Sender<Option<Arc<Light>>>,
    /// The name the app has for it. None until the app knows about it.
    told: Option<String>,
    /// [`Pace`] counts from here.
    start: Instant,
}

impl Strip {
    async fn watch(mut self, mut typed: watch::Receiver<String>) {
        loop {
            let address = typed.borrow_and_update().clone();
            self.shown.send_replace(None);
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

    /// Stays with one address. It never returns: the caller drops it when the user types something else.
    async fn follow(&mut self, typed: &str) {
        if typed.is_empty() {
            if self.told.is_some() {
                self.host.health(STRIP, HealthState::NeedsSetup, Some(NO_ADDRESS)).await;
            }
            return pending().await;
        }
        if self.told.is_none() {
            self.name(UNNAMED).await;
        }
        let Some(address) = home(typed, self.config.loopback) else {
            self.host.health(STRIP, HealthState::NeedsSetup, Some(NOT_AT_HOME)).await;
            return pending().await;
        };
        let mut pause = self.config.first_pause;
        loop {
            let Err(why) = self.session(address, &mut pause).await;
            self.shown.send_replace(None);
            self.host.offline(STRIP, why).await;
            sleep(pause).await;
            pause = (pause * 2).min(self.config.longest_pause);
        }
    }

    /// From the first answer until the strip is lost. Changes that wait are dropped with it.
    async fn session(&mut self, to: SocketAddrV4, pause: &mut Duration) -> std::result::Result<Infallible, &'static str> {
        let mut pace = Pace::new();
        let effects = self.read(&mut pace, to, read_effects()).await?;
        let mut light = self.read(&mut pace, to, read_light()).await?.with_effects(effects.clone());
        *pause = self.config.first_pause;
        // Anything still here was meant for the connection that is gone.
        while self.wishes.try_recv().is_ok() {}
        self.name(light.info().name().unwrap_or(UNNAMED)).await;
        // Online first: the app forgets what a lamp showed when it comes back.
        self.host.online(STRIP).await;
        let mut said = None;
        self.tell(&light, &mut said).await;
        let mut changes = Changes::new();
        let mut read_at = self.start.elapsed() + self.config.read_every;
        loop {
            let from = if changes.is_empty() { read_at } else { self.start.elapsed() };
            let due = pace.due(from).unwrap_or(from);
            tokio::select! {
                // All wishes first, so only the latest is sent.
                biased;
                Some(change) = self.wishes.recv() => {
                    changes.push(Target::WholeLight, change);
                    continue;
                }
                () = sleep_until(self.start + due) => {}
            }
            match changes.take(&light) {
                Some(Ok(request)) => {
                    pace.sent();
                    let went = net::send(to, request).await;
                    let now = self.start.elapsed();
                    match went {
                        // It said that it did nothing, so this is no repeat of something that may have happened.
                        Err(Trouble::Reply(ReplyError::Busy)) => {
                            pace.busy(now);
                            if !changes.put_back() {
                                self.host.log(LogLevel::Warning, NOT_TAKEN).await;
                            }
                            continue;
                        }
                        Err(Trouble::NoAnswer) => return Err(SILENT),
                        Err(Trouble::Reply(_)) => self.host.log(LogLevel::Warning, NOT_TAKEN).await,
                        Ok(_) => {}
                    }
                    pace.finished(now);
                    changes.done();
                    // To see what it really shows.
                    read_at = now;
                }
                // It could do this when the user asked, so the strip was set up anew since.
                Some(Err(_)) => self.host.log(LogLevel::Warning, NOT_TAKEN).await,
                None => {
                    light = self.read(&mut pace, to, read_light()).await?.with_effects(effects.clone());
                    self.name(light.info().name().unwrap_or(UNNAMED)).await;
                    self.tell(&light, &mut said).await;
                    read_at = self.start.elapsed() + self.config.read_every;
                }
            }
        }
    }

    /// Asks until it isn't busy, a few times at most.
    async fn read<A: Clone + Send + 'static>(
        &self,
        pace: &mut Pace,
        to: SocketAddrV4,
        request: Request<A>,
    ) -> std::result::Result<A, &'static str> {
        for _ in 0..=MAX_REPEATS {
            let now = self.start.elapsed();
            sleep_until(self.start + pace.due(now).unwrap_or(now)).await;
            pace.sent();
            match net::send(to, request.clone()).await {
                Err(Trouble::Reply(ReplyError::Busy)) => pace.busy(self.start.elapsed()),
                got => {
                    pace.finished(self.start.elapsed());
                    return got.map_err(|trouble| if trouble == Trouble::NoAnswer { SILENT } else { NOT_WLED });
                }
            }
        }
        Err(BUSY)
    }

    async fn name(&mut self, name: &str) {
        if self.told.as_deref() != Some(name) && self.host.add(Device::light(STRIP, name).model("WLED")).await.is_ok() {
            self.told = Some(name.to_owned());
        }
    }

    async fn tell(&self, light: &Light, said: &mut Option<LightState>) {
        self.shown.send_replace(Some(Arc::new(light.clone())));
        let shows = shows(light);
        if said.as_ref() != Some(&shows) {
            self.host.shows(STRIP, &shows).await;
            *said = Some(shows);
        }
    }
}

/// What the strip can do of the wish. None when that is nothing, such as a white tone alone.
fn change(set: &LightState, light: &Light) -> Option<Change> {
    let mut plain = Change::new();
    if let Some(on) = set.on {
        plain = plain.on(on);
    }
    if let Some(brightness) = set.brightness.and_then(|b| Brightness::from_percent(b.get())) {
        plain = plain.brightness(brightness);
    }
    if let Some(Rgb { r, g, b }) = set.color {
        // Most other effects ignore the colour.
        let coloured = plain.colour(Colour::rgb(r, g, b)).effect(SOLID);
        if light.set(Target::WholeLight, &coloured).is_ok() {
            return Some(coloured);
        }
    }
    (!plain.is_empty()).then_some(plain)
}

/// The colour is only named when the strip plainly shows it: "Solid", and no separate white light on top. Leaving it
/// out doesn't take it back: the app keeps the last one it heard (see the README).
fn shows(light: &Light) -> LightState {
    let state = light.state();
    let plain = state.shown().filter(|s| s.effect() == Some(SOLID) && light.info().has_colour(s.id()) != Some(false));
    let color = plain.and_then(|segment| segment.colour()).map(Colour::channels);
    LightState {
        on: state.on(),
        brightness: state.brightness().and_then(|b| b.percent().try_into().ok()),
        color: color.filter(|[.., white]| *white == 0).map(|[r, g, b, _]| Rgb { r, g, b }),
        kelvin: None,
    }
}

#[cfg(test)]
mod tests;
