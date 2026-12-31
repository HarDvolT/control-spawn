//! Reads which lights OpenRGB knows, keeps the list right, passes on the colours that the app sends, and tells OpenRGB
//! how many lights hang on a connector when the app asks.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use cs_plugin_sdk::prelude::{self as sdk, CapabilityKind, Device, HealthState, Host, LogLevel, PartKind, Plugin};
use serde::Deserialize;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until};

use crate::saving;
use crate::{Client, Controller, Error, Event, Rgb};

/// OpenRGB doesn't wait for us, so somebody has to look whether it said that its list changed.
const LISTENS_EVERY: Duration = Duration::from_secs(2);
/// As long as today's app waits. OpenRGB needs a while to start.
const CALLS_AGAIN_AFTER: Duration = Duration::from_secs(5);
/// It can say many times in a row that its list changed.
const LIST_SETTLES: Duration = Duration::from_secs(1);
/// While it has no lights we ask how many there are. It may still be looking, and its word that the list changed can
/// get lost.
const ASKS_AGAIN_AFTER: Duration = Duration::from_secs(5);
const NONE_FOUND: &str = "OpenRGB is running, but it found no lights.";
/// How long a connector may take to have its new number. After that the app hears that it wasn't taken.
const SIZES_WITHIN: Duration = Duration::from_secs(8);
/// Somebody can switch a device to a mode that saves by itself, and then each of our colours would be saved too. So a
/// device with such a mode is looked at again before a colour goes to it. The app refuses colours after 5 seconds.
const LOOKS_AGAIN_AFTER: Duration = Duration::from_secs(2);

pub struct OpenRgb {
    calls_again_after: Duration,
    now: Arc<Notify>,
    watch: Option<(JoinHandle<()>, mpsc::Sender<Order>)>,
}

/// What the task that has the connection is asked to do.
enum Order {
    Colors(Frame),
    Resize(Resize),
}

impl Order {
    fn device(&self) -> &str {
        match self {
            Self::Colors(frame) => &frame.device,
            Self::Resize(wanted) => &wanted.device,
        }
    }
}

/// A connector that OpenRGB was told about, until its new number shows.
struct Sizing {
    wanted: Resize,
    /// It may not have been sent.
    again: bool,
    looks_at: Instant,
    until: Instant,
}

/// `resize` in the settings: the user said how many lights hang on a connector. The app asks once for each try.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Resize {
    device: String,
    zone: u8,
    lights: u16,
    /// Said back with the zone, so the app knows that this try is over.
    #[serde(rename = "try")]
    number: u32,
}

/// The colours of one device, on their way to the task that has the connection.
struct Frame {
    device: String,
    colors: Vec<Rgb>,
    done: oneshot::Sender<sdk::Result<()>>,
}

impl Default for OpenRgb {
    fn default() -> Self {
        Self::calling_again_after(CALLS_AGAIN_AFTER)
    }
}

impl OpenRgb {
    /// How long to wait for an OpenRGB that isn't there. For tests.
    pub fn calling_again_after(calls_again_after: Duration) -> Self {
        Self { calls_again_after, now: Arc::default(), watch: None }
    }
}

impl Plugin for OpenRgb {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Zones];

    async fn discover(&mut self, host: &Host) -> sdk::Result<()> {
        self.now.notify_one();
        if self.watch.as_ref().is_none_or(|(watch, _)| watch.is_finished()) {
            // The app sends the next colours after the answer to these, so there is never a queue.
            let (send, frames) = mpsc::channel(1);
            self.watch = Some((tokio::spawn(watch(host.clone(), self.now.clone(), frames, self.calls_again_after)), send));
        }
        Ok(())
    }

    async fn colors(&mut self, _host: &Host, device: &str, colors: &[sdk::Rgb]) -> sdk::Result<()> {
        let Some((_, frames)) = &self.watch else { return Err(sdk::Error::Offline) };
        let (done, sent) = oneshot::channel();
        let colors = colors.iter().map(|c| Rgb { r: c.r, g: c.g, b: c.b }).collect();
        let frame = Order::Colors(Frame { device: device.into(), colors, done });
        frames.send(frame).await.map_err(|_| sdk::Error::Offline)?;
        sent.await.unwrap_or(Err(sdk::Error::Offline))
    }

    async fn settings_changed(&mut self, host: &Host, settings: &sdk::Settings) {
        let Some(resize) = settings.get("resize") else { return };
        let Ok(resize) = Resize::deserialize(resize) else {
            return host.log(LogLevel::Warning, "The app asked for a connector in a way this plugin doesn't know.").await;
        };
        if let Some((_, orders)) = &self.watch {
            // Without the task nothing is there to resize, and the app sees that by the devices.
            let _ = orders.send(Order::Resize(resize)).await;
        }
    }

    async fn stop(&mut self) {
        if let Some((watch, _)) = self.watch.take() {
            watch.abort();
        }
    }
}

async fn watch(host: Host, now: Arc<Notify>, mut orders: mpsc::Receiver<Order>, calls_again_after: Duration) {
    let mut lights = Lights {
        host: &host,
        known: BTreeSet::new(),
        here: Vec::new(),
        looked: Vec::new(),
        shown: BTreeMap::new(),
        sizing: None,
        tried: None,
        said: String::new(),
    };
    let mut oldest = false;
    loop {
        let Err(why) = follow(&host, &now, &mut orders, &mut lights, oldest).await;
        // The oldest OpenRGB doesn't answer a greeting, so that one is left out the next time.
        oldest = !oldest && why == Trouble::Protocol(Error::NoGreeting);
        if oldest {
            continue;
        }
        let words = match why {
            Trouble::Away => "OpenRGB isn't running on this PC.".to_owned(),
            Trouble::Protocol(error) => format!("OpenRGB can't be read: {error}."),
            Trouble::App(error) => error,
        };
        lights.away(&words).await;
        lights.say(words).await;
        let again = Instant::now() + calls_again_after;
        loop {
            tokio::select! {
                () = now.notified() => break,
                () = sleep_until(again) => break,
                // Nobody asks for more once the plugin ends, and then this task is ended too.
                // A connector can't be set now. The app sees that the devices are away.
                Some(order) = orders.recv() => if let Order::Colors(frame) = order {
                    let _ = frame.done.send(Err(sdk::Error::Offline));
                },
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Trouble {
    Away,
    Protocol(Error),
    App(String),
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Self::Protocol(error)
    }
}

impl From<sdk::Error> for Trouble {
    fn from(error: sdk::Error) -> Self {
        match error {
            sdk::Error::Offline => Self::Away,
            other => Self::App(other.to_string()),
        }
    }
}

/// One connection, from the greeting until it breaks.
async fn follow(
    host: &Host,
    now: &Notify,
    orders: &mut mpsc::Receiver<Order>,
    lights: &mut Lights<'_>,
    oldest: bool,
) -> Result<Never, Trouble> {
    // OpenRGB sets the devices up again for each connection.
    lights.shown.clear();
    (lights.sizing, lights.tried) = (None, None);
    let (mut client, mut send) = if oldest { Client::connect_oldest() } else { Client::connect() };
    let mut fresh = true;
    let mut answer_by = Instant::now();
    let mut listens_next = Instant::now() + LISTENS_EVERY;
    // Only while the list is empty.
    let mut asks_again: Option<Instant> = None;
    // This waits until its device was looked at again.
    let mut held: Option<(Order, Told)> = None;
    loop {
        if !send.is_empty() {
            answer_by = Instant::now() + client.reply_timeout().unwrap_or_default();
        }
        let waits = client.reply_timeout().is_some();
        let mut frame = None;
        if !waits && send.is_empty() {
            let next = match held.take() {
                Some(next) => Some(next),
                None => tokio::select! {
                    // Somebody pressed Find devices: ask again, also when OpenRGB says nothing new.
                    () = now.notified() => {
                        send = client.refresh()?;
                        continue;
                    }
                    Some(next) = orders.recv() => Some((next, Told::Nothing)),
                    () = sleep_until(listens_next) => None,
                    () = sleep_until(asks_again.unwrap_or(listens_next)), if asks_again.is_some() => {
                        asks_again = None;
                        send = client.refresh()?;
                        continue;
                    }
                    () = sleep_until(lights.sizing.as_ref().map_or(listens_next, |s| s.looks_at)), if lights.sizing.is_some() => {
                        send = client.refresh()?;
                        continue;
                    }
                },
            };
            if let Some((next, told)) = next {
                match (lights.step(&mut client, next.device(), told), next) {
                    (Ok(Step::Look(bytes, told)), next) => {
                        (send, held) = (bytes, Some((next, told)));
                        continue;
                    }
                    (Ok(Step::Go), Order::Resize(wanted)) => {
                        send = lights.resize(&mut client, wanted).await?;
                        continue;
                    }
                    // The list then says that nothing changed.
                    (Err(error), Order::Resize(wanted)) => {
                        host.log(LogLevel::Warning, format!("The connector wasn't set: {error}")).await;
                        lights.tried = Some((wanted.device, wanted.zone, wanted.number));
                        send = client.refresh()?;
                        continue;
                    }
                    (Ok(Step::Go), Order::Colors(next)) => match lights.colors(&mut client, &next) {
                        Ok(bytes) => (send, frame) = (bytes, Some(next)),
                        Err(error) => {
                            let _ = next.done.send(Err(error));
                            continue;
                        }
                    },
                    (Err(error), Order::Colors(next)) => {
                        let _ = next.done.send(Err(error));
                        continue;
                    }
                }
            }
        }
        let wait = if waits { answer_by.saturating_duration_since(Instant::now()) } else { Duration::ZERO };
        let answer = host.ask_service(&std::mem::take(&mut send), std::mem::take(&mut fresh), wait).await;
        listens_next = Instant::now() + LISTENS_EVERY;
        let received = answer.as_deref().map(|bytes| client.receive(bytes)).map_err(Clone::clone);
        let changed = received.as_ref().is_ok_and(|r| r.as_ref().is_ok_and(|r| r.events.contains(&Event::ListChanged)));
        if changed {
            // OpenRGB may have set the devices up again, each in a mode of its own.
            lights.shown.clear();
            match held.take() {
                Some((Order::Colors(frame), _)) => drop(frame.done.send(Err(sdk::Error::Offline))),
                // It waits for the new list.
                Some((order, _)) => held = Some((order, Told::Nothing)),
                None => {}
            }
        }
        if let Some(Frame { device, colors, done }) = frame {
            // When the list changed, the app didn't send them, or nobody knows where they landed.
            if answer.is_ok() && !changed {
                lights.shown.insert(device, colors);
            }
            // A light changes too often to wait for whoever asked.
            let _ = done.send(if changed { Err(sdk::Error::Offline) } else { answer.as_ref().map(drop).map_err(Clone::clone) });
        }
        let bytes = answer?;
        if bytes.is_empty() {
            if waits && Instant::now() >= answer_by {
                send = client.no_answer()?;
            }
            continue;
        }
        let received = received??;
        send = received.send;
        // Only the last one counts: a list that changed again isn't worth showing.
        match received.events.last() {
            Some(Event::Devices) => {
                asks_again = client.devices().is_empty().then(|| Instant::now() + ASKS_AGAIN_AFTER);
                if let Some(order) = lights.are(&client).await? {
                    held = Some((order, Told::Nothing));
                }
            }
            Some(Event::Checked { device }) => lights.looked[*device] = Instant::now(),
            Some(Event::ListChanged) => {
                sleep(LIST_SETTLES).await;
                send = client.refresh()?;
            }
            None => {}
        }
    }
}

enum Never {}

/// What has to be sent now to change the lights of a device.
enum Step {
    /// The change itself.
    Go,
    /// A question about the device. The change goes out after its answer.
    Look(Vec<u8>, Told),
}

/// What a device was told for the change that waits.
#[derive(Clone, Copy, PartialEq)]
enum Told {
    Nothing,
    /// To leave a mode that saves.
    ToSwitch,
}

struct Lights<'a> {
    host: &'a Host,
    /// Every device the app was told about.
    known: BTreeSet<String>,
    /// The devices of the list, by OpenRGB's own numbers. Those change, and the names don't.
    here: Vec<String>,
    /// When each of them was last described.
    looked: Vec<Instant>,
    /// What was sent last over this connection. A device that is missing isn't set to our colours yet.
    shown: BTreeMap<String, Vec<Rgb>>,
    /// A try to set a connector whose end doesn't show yet.
    sizing: Option<Sizing>,
    /// The device, zone and number of a try to set a connector, until the list that shows its end is read.
    tried: Option<(String, u8, u32)>,
    /// The last trouble the app was told, so that it isn't told again and again.
    said: String,
}

impl Lights<'_> {
    async fn say(&mut self, words: String) {
        if words != self.said {
            self.host.log(LogLevel::Warning, words.clone()).await;
            self.said = words;
        }
    }

    /// What a device needs before anything that writes its lights. One step at a time: the app refuses to switch a
    /// device whose description is old, and a refusal ends the connection for all of them. So the question goes first,
    /// alone.
    fn step(&self, client: &mut Client, device: &str, told: Told) -> sdk::Result<Step> {
        let number = self.here.iter().position(|id| *id == device).ok_or(sdk::Error::Offline)?;
        let device = client.devices().get(number).ok_or(sdk::Error::Offline)?;
        // Sending it would end the connection for all devices, because the app refuses it.
        if keeps(device) {
            return Err(sdk::Error::other(saving::KEEPS));
        }
        let old = device.could_save() && self.looked.get(number).is_none_or(|at| at.elapsed() >= LOOKS_AGAIN_AFTER);
        if old {
            return Ok(Step::Look(client.check(number).map_err(refused)?, told));
        }
        match (device.colors_are_saved(), told) {
            (false, _) => Ok(Step::Go),
            (true, Told::ToSwitch) => Err(refused(Error::SavesToDevice)),
            (true, Told::Nothing) => {
                let switch = client.set_direct_mode(number).map_err(refused)?;
                let look = client.check(number).map_err(refused)?;
                Ok(Step::Look([switch, look].concat(), Told::ToSwitch))
            }
        }
    }

    /// Tells OpenRGB how many lights hang on a connector. Gives the message that asks for the list again, which says
    /// whether that was taken.
    async fn resize(&mut self, client: &mut Client, wanted: Resize) -> Result<Vec<u8>, Trouble> {
        let number = self.here.iter().position(|id| *id == wanted.device);
        let message = number.map(|number| client.resize_zone(number, wanted.zone.into(), wanted.lights.into()));
        // The app only names a connector it was told about, and a number that fits.
        let Some(Ok(message)) = message else {
            self.tried = Some((wanted.device, wanted.zone, wanted.number));
            return Ok(client.refresh()?);
        };
        // Alone: the app lets it through only like that.
        let changed = match self.host.ask_service(&message, false, Duration::ZERO).await {
            Ok(bytes) => client.receive(&bytes)?.changed,
            Err(sdk::Error::Offline) => return Err(Trouble::Away),
            Err(error) => {
                self.host.log(LogLevel::Warning, format!("The connector wasn't set: {error}")).await;
                self.tried = Some((wanted.device, wanted.zone, wanted.number));
                return Ok(client.refresh()?);
            }
        };
        // The device is set up again: it forgets our mode, and a question in this time can stay unanswered.
        self.shown.remove(&wanted.device);
        let now = Instant::now();
        // When the list changed just before, the app didn't send it. Once more then: if it did, it refuses the second.
        self.sizing = Some(Sizing { wanted, again: changed, looks_at: now, until: now + SIZES_WITHIN });
        sleep(LIST_SETTLES).await;
        Ok(client.refresh()?)
    }

    /// Whether a connector has its new number, now that the list is there. Gives the order back when it has to go once
    /// more.
    fn sized(&mut self, client: &Client) -> Option<Order> {
        let mut sizing = self.sizing.take()?;
        let device = self.here.iter().position(|id| *id == sizing.wanted.device).and_then(|at| client.devices().get(at));
        let lights = device.and_then(|device| device.zones.get(usize::from(sizing.wanted.zone))).map(|zone| zone.count);
        let now = Instant::now();
        if lights == Some(sizing.wanted.lights.into()) || now >= sizing.until {
            let Resize { device, zone, number, .. } = sizing.wanted;
            self.tried = Some((device, zone, number));
        } else if sizing.again {
            return Some(Order::Resize(sizing.wanted));
        } else {
            // OpenRGB may need longer. It says nothing when it's done, and nothing when it says no.
            sizing.looks_at = now + LIST_SETTLES;
            self.sizing = Some(sizing);
        }
        None
    }

    /// The messages that put these colours on a device.
    fn colors(&self, client: &mut Client, frame: &Frame) -> sdk::Result<Vec<u8>> {
        let number = self.here.iter().position(|id| *id == frame.device).ok_or(sdk::Error::Offline)?;
        let Some(shown) = self.shown.get(&frame.device).filter(|shown| shown.len() == frame.colors.len()) else {
            let ready = client.set_direct_mode(number).map_err(refused)?;
            return Ok([ready, client.set_colors(number, &frame.colors).map_err(refused)?].concat());
        };
        let Some(device) = client.devices().get(number).filter(|d| part(d.kind) == PartKind::GraphicsCard) else {
            return client.set_colors(number, &frame.colors).map_err(refused);
        };
        // Each write to a graphics card's lights can make them flash, so only the zones that change are written.
        let zones: Vec<_> = (0..device.zones.len()).filter_map(|zone| Some((zone, device.zone_lights(zone)?))).collect();
        let mut messages = Vec::new();
        for (zone, lights) in zones.into_iter().filter(|(_, lights)| shown[lights.clone()] != frame.colors[lights.clone()]) {
            messages.extend(client.set_zone_colors(number, zone, &frame.colors[lights]).map_err(refused)?);
        }
        // The same colours again are meant for a device that missed the first ones.
        if messages.is_empty() { client.set_colors(number, &frame.colors).map_err(refused) } else { Ok(messages) }
    }

    /// The list is there. Gives back an order that has to go once more.
    async fn are(&mut self, client: &Client) -> sdk::Result<Option<Order>> {
        let devices = client.devices();
        let mut here = BTreeSet::new();
        self.here.clear();
        for device in devices {
            let id = name_of(device, &here);
            self.here.push(id.clone());
            here.insert(id);
        }
        self.looked = vec![Instant::now(); devices.len()];
        let again = self.sized(client);
        for (device, id) in devices.iter().zip(&self.here) {
            let name = Some(one_line(&device.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Unnamed lights".into());
            let model = one_line(&device.vendor);
            let new = Device::new(id, name, OpenRgb::CAPABILITIES);
            self.host.add(if model.is_empty() { new } else { new.model(model) }).await?;
            let tried = self.tried.as_ref().filter(|(of, ..)| of == id).map(|&(_, zone, number)| (zone, number));
            match zones(device, tried) {
                _ if !client.says_what_is_saved() => {
                    let why = "Update OpenRGB: this version doesn't say what a device saves to its own memory.";
                    self.host.health(id, HealthState::Unsupported, Some(why)).await;
                }
                Some(zones) => {
                    self.host.zones(id, &zones).await;
                    if keeps(device) {
                        self.host.health(id, HealthState::Unsupported, Some(saving::KEEPS)).await;
                    } else {
                        self.host.online(id).await;
                    }
                }
                None => {
                    let why = "This version can't show lights of this size.";
                    self.host.health(id, HealthState::Unsupported, Some(why)).await;
                }
            }
        }
        for gone in self.known.difference(&here) {
            self.host.offline(gone, "OpenRGB doesn't find it any more.").await;
        }
        if here.is_empty() {
            self.say(NONE_FOUND.to_owned()).await;
        } else {
            self.said.clear();
        }
        self.known.extend(here);
        self.tried = None;
        Ok(again)
    }

    async fn away(&self, why: &str) {
        for device in &self.known {
            self.host.offline(device, why).await;
        }
    }
}

/// On the list of devices that may save without saying so.
fn keeps(device: &Controller) -> bool {
    // A kind that isn't a number OpenRGB knows is on no list by its kind.
    let kind = u32::try_from(device.kind).unwrap_or(u32::MAX);
    saving::keeps(kind, device.vendor.as_bytes(), device.description.as_bytes())
}

fn refused(error: Error) -> sdk::Error {
    sdk::Error::other(format!("OpenRGB can't show that: {error}."))
}

/// None when the app has no room for it, or there is nothing on it.
fn zones(device: &Controller, tried: Option<(u8, u32)>) -> Option<sdk::Zones> {
    let zones = device.zones.iter().zip(0_u32..).map(|(zone, index)| {
        let name = Some(one_line(&zone.name)).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Zone {}", index + 1));
        let most = (zone.max > zone.min).then(|| zone.max.try_into().unwrap_or(u16::MAX));
        let tried = tried.filter(|&(of, _)| u32::from(of) == index).map(|(_, number)| number);
        Some(sdk::Zone { name, lights: zone.count.try_into().ok()?, most, tried })
    });
    sdk::Zones::new(part(device.kind), zones.collect::<Option<_>>()?).ok()
}

/// The first numbers never changed. Later ones moved between versions, so those are only trusted where today's app
/// trusts them too.
fn part(kind: i32) -> PartKind {
    match kind {
        0 => PartKind::Board,
        1 => PartKind::Memory,
        2 => PartKind::GraphicsCard,
        3 => PartKind::Cooler,
        4 => PartKind::Strip,
        5 => PartKind::Keyboard,
        6 => PartKind::Mouse,
        7 => PartKind::Mousepad,
        8 => PartKind::Headset,
        15 => PartKind::Case,
        _ => PartKind::Other,
    }
}

/// A name that stays the same after a restart, although OpenRGB's own numbers don't. Two sticks of memory differ only
/// in their place, so that counts as well. It is hashed: a serial number is nobody's business but the device's.
fn name_of(device: &Controller, taken: &BTreeSet<String>) -> String {
    // FNV-1a. It only has to be the same every time, on every PC and in every version.
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    for text in [&device.name, &device.vendor, &device.serial, &device.location] {
        // 0xFF never stands in a text, so "ab" and "c" differ from "a" and "bc".
        for byte in text.bytes().chain([0xFF]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
        }
    }
    let id = format!("{hash:016x}");
    // Twins that OpenRGB itself can't tell apart are counted.
    let twins = (2..).map(|number| format!("{id}-{number}"));
    std::iter::once(id.clone()).chain(twins).find(|id| !taken.contains(id)).unwrap_or(id)
}

fn one_line(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    text.trim().chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Zone;

    fn device(name: &str, location: &str, lights: &[u32]) -> Controller {
        let zone = |count: &u32| Zone { name: String::new(), kind: 1, min: 0, max: 120, count: *count, matrix: None };
        Controller {
            kind: 1,
            name: name.into(),
            vendor: "Nobody".into(),
            description: String::new(),
            firmware: String::new(),
            serial: String::new(),
            location: location.into(),
            modes: Vec::new(),
            active_mode: None,
            zones: lights.iter().map(zone).collect(),
            leds: Vec::new(),
            colors: Vec::new(),
        }
    }

    #[test]
    fn names_stay_and_twins_differ() {
        let mut taken = BTreeSet::new();
        let mut name = |name: &str, place: &str| {
            let id = name_of(&device(name, place, &[]), &taken);
            taken.insert(id.clone());
            id
        };
        // Written down, because every choice the user makes hangs on it.
        assert_eq!(name("Pretend memory", "I2C: 1"), "690f4ebc1c6c7bcc");
        let other = name("Pretend memory", "I2C: 2");
        assert_ne!(other, "690f4ebc1c6c7bcc");
        assert_eq!(name("Pretend memory", "I2C: 2"), format!("{other}-2"));
    }

    #[test]
    fn a_zone_without_a_name_gets_a_number() {
        let found = zones(&device("Pretend board", "", &[48, 0]), Some((1, 7))).unwrap();
        let found: Vec<_> = found.zones().iter().map(|z| (z.name.as_str(), z.lights, z.tried)).collect();
        assert_eq!(found, [("Zone 1", 48, None), ("Zone 2", 0, Some(7))]);
        for too_many in [&[2000][..], &[70_000], &[]] {
            assert!(zones(&device("Pretend strip", "", too_many), None).is_none());
        }
    }

    #[test]
    fn a_wrong_request_for_a_connector_is_refused() {
        let good = serde_json::json!({ "device": "690f4ebc1c6c7bcc", "zone": 1, "lights": 30, "try": 1 });
        assert!(Resize::deserialize(&good).is_ok());
        for (name, wrong) in [
            ("device", serde_json::json!(5)),
            ("zone", serde_json::json!(256)),
            ("zone", serde_json::json!(-1)),
            ("lights", serde_json::json!(65_536)),
            ("lights", serde_json::json!("30")),
            ("try", serde_json::json!(null)),
            ("more", serde_json::json!(1)),
        ] {
            let mut bad = good.clone();
            bad[name] = wrong;
            assert!(Resize::deserialize(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_text_is_one_short_line() {
        assert_eq!(one_line("  Pretend\nboard\0 "), "Pretend board");
        assert_eq!(one_line(&"é".repeat(200)).chars().count(), 80);
    }
}
