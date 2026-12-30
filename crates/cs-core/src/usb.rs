//! Opens USB devices for the plugins. A plugin sees neither the device nor anything it says without being asked: it
//! hands in one message, the [`guard`](crate::guard) looks at it, and the one answer goes back.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use cs_ipc::rpc::{self, RpcError};
use cs_plugin_host::runner::Order;
use cs_plugin_host::session::Ask;
use cs_plugin_protocol::code;
use cs_plugin_protocol::manifest::{Hid, HidProtocol};
use cs_plugin_protocol::messages::{HexBytes, HidAnswer, HidDevice, HidDevices};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::guard::Hidpp20;

/// A mouse that is awake answers in a few hundredths of a second.
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);
/// Then the device is closed, and the guard forgets what it learned. By then another mouse may be there.
const CLOSED_AFTER: Duration = Duration::from_secs(3);

/// One settings channel of one device that is plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugged {
    /// The system's name for it.
    pub name: String,
    /// The entry of the manifest that it fits.
    pub hid: Hid,
}

/// The system's USB devices. Only the parts that their makers set aside for settings.
pub trait Usb: Send + Sync {
    fn plugged(&self, wanted: &[Hid]) -> io::Result<Vec<Plugged>>;
    fn open(&self, device: &Plugged) -> io::Result<Box<dyn Line>>;
}

/// An open device.
pub trait Line {
    fn send(&mut self, message: &[u8]) -> io::Result<()>;
    /// The next thing it says. None when it says nothing for this long.
    fn next(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>>;
}

pub struct Question {
    /// Both as in [`Order::Answer`].
    pub run: u64,
    pub id: u64,
    pub ask: Ask,
}

/// Answers one plugin's questions, one after the other, until nobody can ask any more. It waits for devices, so it
/// needs a thread of its own.
pub fn answer(usb: &Arc<dyn Usb>, wanted: &[Hid], questions: &Receiver<Question>, answers: &mpsc::Sender<Order>) {
    let mut desk = Desk { usb: usb.as_ref(), wanted, known: BTreeMap::new(), last: 0, open: None };
    loop {
        match questions.recv_timeout(CLOSED_AFTER) {
            Ok(Question { run, id, ask }) => {
                let result = desk.answer(ask);
                if answers.blocking_send(Order::Answer { run, id, result }).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => desk.open = None,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

struct Desk<'a> {
    usb: &'a dyn Usb,
    wanted: &'a [Hid],
    /// The names a plugin gets are made up here. The system's own names say more than it has to know.
    known: BTreeMap<String, Plugged>,
    last: u64,
    open: Option<Open>,
}

struct Open {
    id: String,
    line: Box<dyn Line>,
    guard: Hidpp20,
}

impl Desk<'_> {
    fn answer(&mut self, ask: Ask) -> Result<Value, RpcError> {
        match ask {
            Ask::HidList => self.list().map(|devices| json!(devices)),
            Ask::HidRequest(request) => {
                self.request(&request.device, &request.message.0).map(|message| json!(HidAnswer { message: HexBytes(message) }))
            }
            _ => Err(RpcError::new(rpc::code::INTERNAL, "That isn't about a USB device.")),
        }
    }

    fn list(&mut self) -> Result<HidDevices, RpcError> {
        let plugged = self.usb.plugged(self.wanted).map_err(|error| offline(&error))?;
        let mut known = BTreeMap::new();
        for device in plugged {
            let old = self.known.iter().find(|(_, old)| **old == device).map(|(id, _)| id.clone());
            let id = old.unwrap_or_else(|| {
                self.last += 1;
                format!("usb-{}", self.last)
            });
            known.insert(id, device);
        }
        self.known = known;
        self.open.take_if(|open| !self.known.contains_key(&open.id));
        let devices = self.known.iter().map(|(id, d)| HidDevice { id: id.clone(), vendor: d.hid.vendor, product: d.hid.product });
        Ok(HidDevices { devices: devices.collect() })
    }

    fn request(&mut self, id: &str, message: &[u8]) -> Result<Vec<u8>, RpcError> {
        let gone = || RpcError::new(code::OFFLINE, "The device isn't plugged in any more.");
        let device = self.known.get(id).ok_or_else(gone)?;
        if device.hid.protocol != HidProtocol::Hidpp20 {
            return Err(RpcError::new(code::NOT_ALLOWED, "This version of the core has no guard for that protocol yet."));
        }
        self.open.take_if(|open| open.id != id);
        if self.open.is_none() {
            let line = self.usb.open(device).map_err(|error| offline(&error))?;
            self.open = Some(Open { id: id.to_owned(), line, guard: Hidpp20::default() });
        }
        // Always there now. An error closes it, so that the next message starts afresh.
        let mut open = self.open.take().ok_or_else(gone)?;
        let answer = open.ask(message)?;
        if let Some(again) = Hidpp20::second_look(message)
            && open.ask(&again)?[4..] != answer[4..]
        {
            open.guard.forget();
            return Err(RpcError::new(code::OFFLINE, "Another program is talking to this device."));
        }
        self.open = Some(open);
        Ok(answer)
    }
}

impl Open {
    fn ask(&mut self, message: &[u8]) -> Result<Vec<u8>, RpcError> {
        self.guard.outgoing(message).map_err(|why| RpcError::new(code::NOT_ALLOWED, why))?;
        self.line.send(message).map_err(|error| offline(&error))?;
        let until = Instant::now() + ANSWERS_WITHIN;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.line.next(left).map_err(|error| offline(&error))? {
                Some(report) if self.guard.incoming(&report) => return Ok(report),
                // A mouse that says a lot by itself may not keep us here.
                Some(_) if !left.is_zero() => {}
                _ => return Err(RpcError::new(code::OFFLINE, "The device didn't answer.")),
            }
        }
    }
}

fn offline(error: &io::Error) -> RpcError {
    RpcError::new(code::OFFLINE, format!("The device can't be reached: {error}"))
}
