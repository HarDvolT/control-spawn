//! Looks for the mouse, and reads it now and then. It never changes anything.

use std::sync::Arc;
use std::time::Duration;

use cs_plugin_sdk::prelude::{self as sdk, CapabilityKind, Device, HidDevice, Host, LogLevel, Plugin, Pointer};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::{
    CABLE_PRODUCT_ID, Charging, Connection, Error, Feature, Location, Request, Target, USAGE_PAGE, battery_abilities, connection,
    dpi, dpi_abilities, locate, model_ids, ping, rate,
};

/// Only one model is known, and one of it at a time is enough.
const MOUSE: &str = "superlight-2";
/// Rarely, so that asking doesn't keep the mouse awake. Its battery lasts for days.
const LOOKS_AGAIN: Duration = Duration::from_secs(5 * 60);
/// A mouse that sleeps isn't woken by this: the receiver itself says that it can't be reached.
const LOOKS_FOR_IT: Duration = Duration::from_secs(20);

pub struct Logitech {
    looks_for_it: Duration,
    now: Arc<Notify>,
    watch: Option<JoinHandle<()>>,
}

impl Default for Logitech {
    fn default() -> Self {
        Self::looking_every(LOOKS_FOR_IT)
    }
}

impl Logitech {
    /// How often to look for a mouse that isn't there. For tests.
    pub fn looking_every(looks_for_it: Duration) -> Self {
        Self { looks_for_it, now: Arc::default(), watch: None }
    }
}

impl Plugin for Logitech {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Pointer, CapabilityKind::Battery];

    async fn discover(&mut self, host: &Host) -> sdk::Result<()> {
        self.now.notify_one();
        if self.watch.as_ref().is_none_or(JoinHandle::is_finished) {
            self.watch = Some(tokio::spawn(watch(host.clone(), self.now.clone(), self.looks_for_it)));
        }
        Ok(())
    }

    async fn stop(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.abort();
        }
    }
}

async fn watch(host: Host, now: Arc<Notify>, looks_for_it: Duration) {
    let mut wait = looks_for_it;
    let mut told = false;
    let mut last_trouble = None;
    loop {
        // Too long is the normal case: then it is time to look again.
        let _ = timeout(wait, now.notified()).await;
        let found = look(&host).await;
        wait = if found.is_ok() { LOOKS_AGAIN } else { looks_for_it };
        match found {
            Ok(mouse) => {
                last_trouble = None;
                if !told {
                    let device = Device::new(MOUSE, "PRO X Superlight 2", Logitech::CAPABILITIES).model("Logitech");
                    told = host.add(device).await.is_ok();
                }
                host.battery(MOUSE, &mouse.battery).await;
                host.pointer(MOUSE, &mouse.pointer).await;
                host.online(MOUSE).await;
            }
            // A mouse that was never seen isn't worth a word: it may not be theirs.
            Err(away) => {
                if told {
                    let why = match &away {
                        Away::Unplugged => "Its receiver isn't plugged in.",
                        Away::Silent => "It's asleep or switched off. Move it to wake it up.",
                        Away::Other(_) => "It can't be read right now.",
                    };
                    host.offline(MOUSE, why).await;
                }
                if let Away::Other(why) = away
                    && last_trouble.as_ref() != Some(&why)
                {
                    host.log(LogLevel::Warning, why.clone()).await;
                    last_trouble = Some(why);
                }
            }
        }
    }
}

struct Mouse {
    battery: sdk::Battery,
    pointer: Pointer,
}

enum Away {
    Unplugged,
    Silent,
    /// For the log.
    Other(String),
}

impl From<Error> for Away {
    fn from(error: Error) -> Self {
        match error {
            Error::Unreachable => Away::Silent,
            error => Away::Other(error.to_string()),
        }
    }
}

async fn look(host: &Host) -> Result<Mouse, Away> {
    let mut plugged = host.usb().await.map_err(|e| Away::Other(e.to_string()))?;
    // A mouse on its cable no longer answers through the receiver, so the cable comes first.
    plugged.sort_by_key(|device| device.product.0 != CABLE_PRODUCT_ID);
    let mut away = Away::Unplugged;
    for device in &plugged {
        let Some(connection) = connection(device.vendor.0, device.product.0, USAGE_PAGE) else { continue };
        let slots: &[u8] = match connection {
            Connection::Cable => &[0],
            // This receiver holds one mouse, normally in the first place.
            Connection::Wireless => &[1, 2],
        };
        for slot in slots {
            let mut talk = Talk { host, device, connection, slot: *slot, mark: 0 };
            match talk.read().await {
                Ok(mouse) => return Ok(mouse),
                // What the first one says counts. The second place is nearly always empty.
                Err(why) => away = if matches!(away, Away::Unplugged) { why } else { away },
            }
        }
    }
    Err(away)
}

struct Talk<'a> {
    host: &'a Host,
    device: &'a HidDevice,
    connection: Connection,
    slot: u8,
    mark: u8,
}

impl Talk<'_> {
    async fn read(&mut self) -> Result<Mouse, Away> {
        self.ask(|to| Ok(ping(to, 0x5A))).await?;
        let unknown = |numbers: String| Away::Other(format!("A mouse answered, but not one this plugin knows ({numbers})."));
        let Some(at) = self.find(Feature::ModelIds).await? else { return Err(unknown("no model number".into())) };
        let ids = self.ask(|to| model_ids(to, at)).await?;
        if !ids.is_superlight_2() {
            let text = |id: Option<u16>| id.map_or("none".into(), |id| format!("{id:04X}"));
            return Err(unknown(format!("model {} and {}", text(ids.wireless), text(ids.usb))));
        }
        let mut battery = sdk::Battery::default();
        if let Some(at) = self.find(Feature::Battery).await? {
            let abilities = self.ask(|to| battery_abilities(to, at)).await?;
            let now = self.ask(|to| crate::battery(to, at, abilities)).await?;
            let charging = match now.charging {
                Charging::Yes => Some(true),
                Charging::No | Charging::Full | Charging::Error => Some(false),
                Charging::Unknown => None,
            };
            battery = sdk::Battery::new(now.percent, charging).unwrap_or_default();
        }
        let mut speed = None;
        if let Some(at) = self.find(Feature::Dpi).await? {
            let abilities = self.ask(|to| dpi_abilities(to, at)).await?;
            speed = Some(self.ask(|to| dpi(to, at, abilities)).await?.x.into());
        }
        let mut hz = None;
        if let Some(at) = self.find(Feature::ReportRate).await? {
            let connection = self.connection;
            hz = Some(self.ask(|to| rate(to, at, connection)).await?.into());
        }
        Ok(Mouse { battery, pointer: Pointer::new(speed, hz).unwrap_or_default() })
    }

    /// None when the mouse doesn't have it.
    async fn find(&mut self, feature: Feature) -> Result<Option<Location>, Away> {
        match self.answer(|to| Ok(locate(to, feature))).await? {
            Err(Error::Missing(_)) => Ok(None),
            answer => Ok(Some(answer?)),
        }
    }

    async fn ask<A>(&mut self, make: impl FnOnce(Target) -> Result<Request<A>, Error>) -> Result<A, Away> {
        Ok(self.answer(make).await??)
    }

    async fn answer<A>(&mut self, make: impl FnOnce(Target) -> Result<Request<A>, Error>) -> Result<Result<A, Error>, Away> {
        // The app marks its own second look at a place with the next number, so this skips one.
        self.mark = (self.mark + 2) % 15 + 1;
        let to = match self.connection {
            Connection::Cable => Target::cable(self.mark),
            Connection::Wireless => Target::receiver(self.slot, self.mark),
        };
        let request = make(to.ok_or(Error::NotOffered)?)?;
        // The app wouldn't send one either.
        if request.changes_mouse() {
            return Err(Error::NotOffered.into());
        }
        let report = match self.host.ask_usb(self.device, request.bytes()).await {
            Ok(report) => report,
            Err(sdk::Error::Offline) => return Err(Away::Silent),
            Err(other) => return Err(Away::Other(other.to_string())),
        };
        Ok(request.read(&report).and_then(|answer| answer.ok_or(Error::Unexpected("it is about something else"))))
    }
}
