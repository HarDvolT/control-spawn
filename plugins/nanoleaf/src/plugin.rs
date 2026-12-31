//! The panels as one lamp. A task of their own reads them now and then, and sends them the user's changes.
//!
//! The user types in the address. To pair, they hold the button on the panels and press Save.

use std::net::SocketAddrV4;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cs_plugin_sdk::prelude::{
    CapabilityKind, Device, Error, HealthState, Host, Kelvin, LightSet, LightState, LogLevel, Plugin, Result, Rgb, Settings,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::net::{self, Failed, Line};
use crate::{
    Brightness, ColourMode, Hue, ReplyError, Saturation, Token, pair, read_brightness, read_colour_mode, read_hue, read_on,
    read_saturation, read_temperature, set_brightness, set_colour, set_on, set_temperature,
};

/// One set of panels for each home, for now.
const PANELS: &str = "panels";

const NO_ADDRESS: &str = "Type in the address of the panels.";
const BAD_ADDRESS: &str = "That isn't an address on the home network. It looks like 192.168.0.20.";
const HOW_TO_PAIR: &str = "To pair, hold the panels' on-off button 5 to 7 seconds until the light flashes, then press Save \
                           within 30 seconds. Skylight: choose Connect to API in Nanoleaf's app.";
const NOT_READY: &str = "The panels weren't ready to pair. Hold their on-off button until the light flashes, then press Save \
                         within 30 seconds.";
const KEY_REFUSED: &str = "The panels no longer take their key. Hold their on-off button until the light flashes, then press \
                           Save within 30 seconds.";
const NOT_SAVED: &str = "The key couldn't be saved. Hold the button on the panels again, then press Save.";
const NO_ANSWER: &str = "No answer. Do the panels have power, and is the address still right?";
const NO_ANSWER_PAIRING: &str = "No answer. Check the address and the power, then hold the button again and press Save.";
const NOT_PANELS: &str = "Something answers there, but not like Nanoleaf panels. Is the address right?";

/// How long the task waits for what. Nanoleaf names no limit, so these are our own, gentle choice.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between two readings of panels that answer.
    pub reads_every: Duration,
    /// After the first silence. Each further one doubles the pause, up to `longest_retry`.
    pub first_retry: Duration,
    pub longest_retry: Duration,
    /// Between two changes. What the user does meanwhile is put together, and only the newest goes out.
    pub between_changes: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            reads_every: Duration::from_secs(10),
            first_retry: Duration::from_secs(5),
            longest_retry: Duration::from_secs(5 * 60),
            between_changes: Duration::from_millis(250),
        }
    }
}

#[derive(Default)]
pub struct Nanoleaf {
    timing: Timing,
    this_pc_too: bool,
    /// The address, as the user typed it.
    typed: String,
    /// The app has been told about the panels.
    added: bool,
    panels: Option<Panels>,
}

/// The plugin's side of the task.
struct Panels {
    tell: mpsc::UnboundedSender<Tell>,
    online: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Drop for Panels {
    fn drop(&mut self) {
        self.task.abort();
    }
}

enum Tell {
    Change(LightState),
    /// Find devices: ask now, don't sit out the pause.
    Look,
}

impl Plugin for Nanoleaf {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn start(&mut self, _: &Host, settings: &Settings) -> Result<()> {
        self.typed = typed(settings);
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        match &self.panels {
            // The task only ends when we end it, so it hears this.
            Some(panels) => {
                let _ = panels.tell.send(Tell::Look);
                Ok(())
            }
            None => self.begin(host, false).await,
        }
    }

    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> Result<()> {
        // Panels that are offline refuse: the wish would otherwise come true hours later.
        let panels = self.panels.as_ref().filter(|p| device == PANELS && p.online.load(Ordering::Relaxed));
        let panels = panels.ok_or(Error::Offline)?;
        panels.tell.send(Tell::Change(set.get().clone())).map_err(|_| Error::Offline)
    }

    async fn settings_changed(&mut self, host: &Host, settings: &Settings) {
        self.typed = typed(settings);
        self.panels = None;
        // Pressing Save is the only thing that may ask the panels for a key.
        if let Err(error) = self.begin(host, true).await {
            host.log(LogLevel::Error, error.to_string()).await;
        }
    }

    async fn stop(&mut self) {
        self.panels = None;
    }
}

impl Nanoleaf {
    /// Also takes an address on this PC, for a pretend device. For tests.
    pub fn on_this_pc(timing: Timing) -> Self {
        Self { timing, this_pc_too: true, ..Self::default() }
    }

    /// Starts the task, if there is an address it may talk to.
    async fn begin(&mut self, host: &Host, may_pair: bool) -> Result<()> {
        let Some(at) = net::address(&self.typed, self.this_pc_too) else {
            let why = if self.typed.is_empty() { NO_ADDRESS } else { BAD_ADDRESS };
            // Before there is a device, only the plugin itself can say what is wrong.
            if !self.typed.is_empty() {
                host.log(LogLevel::Warning, BAD_ADDRESS).await;
            }
            if self.added {
                host.health(PANELS, HealthState::NeedsSetup, Some(why)).await;
            }
            return Ok(());
        };
        host.add(Device::light(PANELS, "Nanoleaf panels")).await?;
        self.added = true;
        let (tell, told) = mpsc::unbounded_channel();
        let online = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(watch(host.clone(), at, self.timing, may_pair, told, online.clone()));
        self.panels = Some(Panels { tell, online, task });
        Ok(())
    }
}

fn typed(settings: &Settings) -> String {
    settings.get("address").and_then(|v| v.as_str()).unwrap_or_default().trim().to_owned()
}

/// Why there is nothing to show.
struct Wrong {
    state: HealthState,
    why: &'static str,
    /// Without it, only the user can go on from here.
    ask_again: bool,
}

impl Wrong {
    fn needs_user(why: &'static str) -> Self {
        Self { state: HealthState::NeedsSetup, why, ask_again: false }
    }

    fn reading(failed: Failed) -> Self {
        match failed {
            Failed::Reply(ReplyError::Unauthorized) => Self::needs_user(KEY_REFUSED),
            Failed::NoAnswer => Self { state: HealthState::Offline, why: NO_ANSWER, ask_again: true },
            _ => Self { state: HealthState::Offline, why: NOT_PANELS, ask_again: true },
        }
    }

    /// Pairing is never tried again by itself: it only works right after the button was held.
    fn pairing(failed: Failed) -> Self {
        let why = match failed {
            // Unconfirmed: which of the two the panels say when nobody held the button.
            Failed::Reply(ReplyError::Unauthorized | ReplyError::Forbidden) => return Self::needs_user(NOT_READY),
            Failed::NoAnswer => NO_ANSWER_PAIRING,
            _ => NOT_PANELS,
        };
        Self { state: HealthState::Offline, why, ask_again: false }
    }
}

/// What the user last asked for, and what we sent for it.
type Asked = Option<(Hue, Saturation, Rgb)>;

/// Goes on until the plugin drops its end of `told`.
async fn watch(
    host: Host,
    at: SocketAddrV4,
    timing: Timing,
    mut may_pair: bool,
    mut told: mpsc::UnboundedReceiver<Tell>,
    online: Arc<AtomicBool>,
) {
    let line = Line::new(at);
    let mut token = saved(&host, at).await;
    let mut asked = None;
    // The reason last given to the app, or None for "online".
    let mut said: Option<Option<&str>> = None;
    let mut pause = timing.first_retry;
    loop {
        let mut seen = match &token {
            Some(token) => look(&line, token, asked).await.map_err(Wrong::reading),
            None => Err(Wrong::needs_user(HOW_TO_PAIR)),
        };
        // Once, and only when there is no key or the panels refuse it.
        if std::mem::take(&mut may_pair) && seen.as_ref().is_err_and(|w| w.state == HealthState::NeedsSetup) {
            seen = match new_token(&host, &line, at).await {
                Ok(new) => {
                    let seen = look(&line, &new, asked).await.map_err(Wrong::reading);
                    token = Some(new);
                    seen
                }
                Err(wrong) => Err(wrong),
            };
        }
        online.store(seen.is_ok(), Ordering::Relaxed);
        let wait = match seen {
            Ok(state) => {
                // Online first: the app forgets what a lamp showed when it comes back.
                if said != Some(None) {
                    host.online(PANELS).await;
                    said = Some(None);
                }
                host.shows(PANELS, &state).await;
                pause = timing.first_retry;
                Some(timing.reads_every)
            }
            Err(wrong) => {
                // What was asked for just now is dropped, not kept for later.
                while told.try_recv().is_ok() {}
                if said != Some(Some(wrong.why)) {
                    host.health(PANELS, wrong.state, Some(wrong.why)).await;
                    said = Some(Some(wrong.why));
                }
                wrong.ask_again.then(|| {
                    let now = pause;
                    pause = longer(pause, timing.longest_retry);
                    now
                })
            }
        };
        let first = match wait {
            Some(wait) => match timeout(wait, told.recv()).await {
                Ok(first) => first,
                Err(_) => continue,
            },
            None => told.recv().await,
        };
        let Some(first) = first else { return };
        let mut wish = LightState::default();
        let mut next = Some(first);
        while let Some(tell) = next {
            if let Tell::Change(set) = tell {
                newest(&mut wish, &set);
            }
            next = told.try_recv().ok();
        }
        if wish != LightState::default()
            && online.load(Ordering::Relaxed)
            && let Some(token) = &token
        {
            // Whatever happened, the next round asks what the panels really show.
            if let Err(why) = change(&line, token, &wish, &mut asked).await {
                host.log(LogLevel::Warning, format!("The panels didn't take all of a change: {why}.")).await;
            }
            sleep(timing.between_changes).await;
        }
    }
}

fn longer(pause: Duration, longest: Duration) -> Duration {
    pause.saturating_mul(2).min(longest)
}

/// The key, if it was made at this address. It never goes to another one: whatever is there could read it.
async fn saved(host: &Host, at: SocketAddrV4) -> Option<Token> {
    let kept = host.secret("token").await.ok().flatten()?;
    let (address, token) = kept.split_once(' ')?;
    if address != at.to_string() {
        return None;
    }
    Token::new(token).ok()
}

async fn new_token(host: &Host, line: &Line, at: SocketAddrV4) -> std::result::Result<Token, Wrong> {
    let token = line.ask(pair()).await.map_err(Wrong::pairing)?;
    let kept = format!("{at} {}", token.reveal());
    host.set_secret("token", &kept).await.map_err(|_| Wrong::needs_user(NOT_SAVED))?;
    Ok(token)
}

/// What the panels show. What they don't say is left out, and the app keeps what it had.
async fn look(line: &Line, token: &Token, asked: Asked) -> std::result::Result<LightState, Failed> {
    let on = line.ask(read_on(token)).await?;
    let brightness = line.ask(read_brightness(token)).await?;
    let (mut color, mut kelvin) = (None, None);
    match line.ask(read_colour_mode(token)).await? {
        Some(ColourMode::HueSaturation) => {
            let hue = line.ask(read_hue(token)).await?;
            let saturation = line.ask(read_saturation(token)).await?;
            color = hue.zip(saturation).map(|(hue, saturation)| match asked {
                // The panels count in coarser steps. If they show what we sent, it is the colour that was asked for.
                Some((h, s, color)) if (h, s) == (hue, saturation) => color,
                _ => rgb(hue, saturation),
            });
        }
        Some(ColourMode::Temperature) => {
            let shown = line.ask(read_temperature(token)).await?.value();
            kelvin = shown.and_then(|k| Kelvin::try_from(k).ok());
        }
        // An effect has no one colour.
        Some(ColourMode::Effect) | None => {}
    }
    // The app has no brightness 0, so that one counts as unknown.
    Ok(LightState { on, brightness: brightness.and_then(|b| b.try_into().ok()), color, kelvin })
}

/// Newer wishes win. A colour and a white tone end each other.
fn newest(wish: &mut LightState, set: &LightState) {
    wish.on = set.on.or(wish.on);
    wish.brightness = set.brightness.or(wish.brightness);
    if set.color.is_some() || set.kelvin.is_some() {
        (wish.color, wish.kelvin) = (set.color, set.kelvin);
    }
}

/// Stops at the first message that fails, and sends none of them twice.
async fn change(line: &Line, token: &Token, set: &LightState, asked: &mut Asked) -> std::result::Result<(), Failed> {
    if let Some(on) = set.on {
        line.ask(set_on(token, on)).await?;
        // Unconfirmed: whether a brightness or a colour would turn them on again. So off is the only message.
        if !on {
            return Ok(());
        }
    }
    if let Some(brightness) = set.brightness.and_then(|b| Brightness::new(b.get())) {
        line.ask(set_brightness(token, brightness, None)).await?;
    }
    if let Some(color) = set.color
        && let Some((hue, saturation)) = hue_saturation(color)
    {
        *asked = Some((hue, saturation, color));
        for request in set_colour(token, hue, saturation) {
            line.ask(request).await?;
        }
    } else if let Some(kelvin) = set.kelvin {
        let range = line.ask(read_temperature(token)).await?.range().ok_or(Failed::NoRange)?;
        let kelvin = range.kelvin(kelvin.get().clamp(range.min(), range.max())).ok_or(Failed::NoRange)?;
        line.ask(set_temperature(token, kelvin)).await?;
    }
    Ok(())
}

/// The colour without its darkness: how bright the panels are is a setting of its own.
fn hue_saturation(color: Rgb) -> Option<(Hue, Saturation)> {
    let (r, g, b) = (f32::from(color.r), f32::from(color.g), f32::from(color.b));
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let span = most - least;
    let sixth = if span == 0.0 {
        0.0
    } else if most == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if most == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    let percent = if most == 0.0 { 0.0 } else { 100.0 * span / most };
    Some((Hue::new((60.0 * sixth).round() as u16 % 360)?, Saturation::new(percent.round() as u8)?))
}

/// The same colour, at full brightness.
fn rgb(hue: Hue, saturation: Saturation) -> Rgb {
    let (sixth, part) = (f32::from(hue.get()) / 60.0, f32::from(saturation.get()) / 100.0);
    let channel = |from: f32| {
        let k = (from + sixth) % 6.0;
        (255.0 * (1.0 - part * k.min(4.0 - k).clamp(0.0, 1.0))).round() as u8
    };
    Rgb { r: channel(5.0), g: channel(3.0), b: channel(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(text: &str) -> Rgb {
        text.parse().unwrap()
    }

    #[test]
    fn colours_go_to_the_panels_and_back() {
        for (text, degrees, percent) in [
            ("#FF0000", 0, 100),
            ("#00FF00", 120, 100),
            ("#0000FF", 240, 100),
            ("#FF00FF", 300, 100),
            ("#80FF80", 120, 50),
            ("#FFFFFF", 0, 0),
        ] {
            let (hue, saturation) = hue_saturation(color(text)).unwrap();
            assert_eq!((hue.get(), saturation.get()), (degrees, percent), "{text}");
            assert_eq!(rgb(hue, saturation), color(text), "{text}");
        }
        // Darkness is left to the brightness.
        let (hue, saturation) = hue_saturation(color("#800000")).unwrap();
        assert_eq!(rgb(hue, saturation), color("#FF0000"));
        assert_eq!(hue_saturation(color("#000000")), hue_saturation(color("#FFFFFF")));
        // Just under a full turn is the start again.
        assert_eq!(hue_saturation(color("#FF0001")).unwrap().0.get(), 0);
    }

    #[test]
    fn the_pauses_grow_and_stop_growing() {
        let longest = Duration::from_secs(300);
        let mut pause = Duration::from_secs(5);
        let pauses: Vec<u64> = std::iter::from_fn(|| {
            let now = pause;
            pause = longer(pause, longest);
            Some(now.as_secs())
        })
        .take(9)
        .collect();
        assert_eq!(pauses, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
    }

    #[test]
    fn a_colour_and_a_white_tone_end_each_other() {
        let mut wish = LightState::default();
        newest(&mut wish, &LightState { on: Some(true), color: Some(color("#FF0000")), ..LightState::default() });
        newest(&mut wish, &LightState { kelvin: Kelvin::try_from(4000).ok(), ..LightState::default() });
        assert_eq!((wish.on, wish.color, wish.kelvin.map(Kelvin::get)), (Some(true), None, Some(4000)));
    }

    #[test]
    fn every_reason_fits_in_the_app() {
        for why in
            [NO_ADDRESS, BAD_ADDRESS, HOW_TO_PAIR, NOT_READY, KEY_REFUSED, NOT_SAVED, NO_ANSWER, NO_ANSWER_PAIRING, NOT_PANELS]
        {
            // The app cuts a reason off after 200 characters.
            assert!(why.chars().count() <= 200, "{why}");
        }
    }
}
