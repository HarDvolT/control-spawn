//! Talks to Xiaomi / Mi Home devices on the home network, over their local protocol (miIO).
//!
//! Everything except [`net`] and [`plugin`] works without a network and without a clock: it is told what arrived and what time it is,
//! and says what to do next. So a late answer or a silent lamp can be tested in a millisecond.
//!
//! - [`packet`]: builds, encrypts and reads the packets.
//! - [`lamp`]: one Yeelight bulb. Reads it and changes it.
//! - [`fryer`]: one air fryer. **Only reads it.** This library has no message that could change a fryer.
//! - [`search`]: finds devices. [`models`] says what they are.
//! - [`net`]: the sockets.
//! - [`plugin`]: all of it as a plugin of Control Spawn. The only part that knows the app.

pub mod fryer;
pub mod lamp;
pub mod models;
pub mod net;
mod pace;
pub mod packet;
pub mod plugin;
#[cfg(test)]
mod pretend;
pub mod search;
mod session;

use std::fmt;

pub use packet::{DeviceId, Token};
pub use session::{Status, WhyOffline};

/// Time since the program started, from a clock that never jumps back.
pub type Moment = std::time::Duration;

/// What the network part has to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Send(Vec<u8>),
    /// Nothing before this moment, unless a packet arrives or somebody asks for a change.
    WaitUntil(Moment),
    /// This isn't a device we can use, so nothing more will be sent to it.
    Finished,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event<S> {
    Status(Status),
    /// What the device says it is. Comes once, before anything else is asked.
    Info(Info),
    /// What the device shows now. Only sent when it changed.
    Shows(S),
    /// The device said no twice.
    Refused {
        method: &'static str,
        why: String,
    },
    /// The device answers, but it isn't one we can use here.
    NotSupported {
        model: String,
    },
}

/// Something that [`net::Connection`] can carry packets for.
pub trait Device {
    type State;
    /// What to do now. Call it again after every other call, and when the time it names has come.
    fn next(&mut self, now: Moment) -> (Do, Vec<Event<Self::State>>);
    /// A packet arrived from the device's address.
    fn received(&mut self, packet: &[u8], now: Moment) -> Vec<Event<Self::State>>;
}

/// What a device says about itself.
#[derive(Clone, PartialEq, Eq)]
pub struct Info {
    pub model: String,
    pub firmware: Option<String>,
    /// The hardware address. It identifies the owner's device, so keep it out of logs.
    pub mac: Option<String>,
}

impl fmt::Debug for Info {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Info").field("model", &self.model).field("firmware", &self.firmware).finish_non_exhaustive()
    }
}

impl Info {
    fn read(answer: &serde_json::Value) -> Option<Self> {
        let text = |name| answer.get(name).and_then(serde_json::Value::as_str).map(clean);
        Some(Self { model: text("model").filter(|m| !m.is_empty())?, firmware: text("fw_ver"), mac: text("mac") })
    }
}

/// Text from a device ends up on screen and in the log, so no control characters and no novels.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}
