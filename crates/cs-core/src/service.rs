//! Talks to OpenRGB for its plugin. Windows doesn't let a boxed plugin reach a program on the same PC, so the core has
//! the connection, and looks at every message before it goes out.
//!
//! What comes back isn't checked here: reading it is the plugin's job, and that is what its box is for.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use cs_ipc::rpc::{self, RpcError};
use cs_model::MOST_LIGHTS;
use cs_plugin_host::runner::Order;
use cs_plugin_host::session::Ask;
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::{HexBytes, ServiceAnswer, ServiceRequest};
use serde_json::json;
use tokio::sync::mpsc;

use crate::desk::Question;

/// Where OpenRGB listens, for programs on this PC only.
pub const OPENRGB: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 6742);
const CONNECTS_WITHIN: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(2);
/// A plugin that is alive asks every few seconds.
const HANGS_UP_AFTER: Duration = Duration::from_secs(15);

// ---- How many lights hang on a connector: message 1000. ----
//
// Each one sets the whole device up again, so it isn't on the list of [`may_pass`]. The core names one zone and one
// number here, and one message with exactly those takes them away.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resize {
    pub zone: u32,
    pub lights: u32,
    /// The most the connector says it can have.
    pub most: u32,
}

#[derive(Debug, Default)]
pub struct Resizes(Mutex<Option<Resize>>);

impl Resizes {
    pub fn allow(&self, resize: Resize) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(resize);
    }

    /// Takes back what wasn't used. True if there was something: then nothing went out.
    pub fn take_back(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take().is_some()
    }

    /// True for the one message that was allowed, alone and whole, and only once. Which device it is for isn't checked:
    /// the core doesn't know OpenRGB's numbers.
    fn passes(&self, bytes: &[u8], colours: bool) -> bool {
        // A header of 16 bytes, then the zone and the number.
        let Ok(message) = <&[u8; 24]>::try_from(bytes) else { return false };
        let field = |at: usize| u32::from_le_bytes([message[at], message[at + 1], message[at + 2], message[at + 3]]);
        let mut allowed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let named =
            allowed.is_some_and(|resize| (field(16), field(20)) == (resize.zone, resize.lights) && resize.lights <= resize.most);
        let fine = colours && named && &message[..4] == b"ORGB" && (field(8), field(12)) == (1000, 8);
        if fine {
            *allowed = None;
        }
        fine
    }
}

// ----

/// Answers one plugin's questions, one after the other, until nobody can ask any more. It waits for OpenRGB, so it
/// needs a thread of its own. Without `colours`, nothing that changes a light goes out.
pub fn answer(
    address: SocketAddr,
    colours: &AtomicBool,
    resizes: &Resizes,
    questions: &Receiver<Question>,
    answers: &mpsc::Sender<Order>,
) {
    let mut line: Option<(u64, TcpStream)> = None;
    loop {
        match questions.recv_timeout(HANGS_UP_AFTER) {
            Ok(Question { run, id, ask }) => {
                // A plugin that was started again knows nothing about the old connection.
                line.take_if(|(old, _)| *old != run);
                let result = match ask {
                    Ask::Service(request) => may_pass(&request.message.0, colours.load(Ordering::Relaxed))
                        .or_else(|why| {
                            let resize = resizes.passes(&request.message.0, colours.load(Ordering::Relaxed));
                            if resize { Ok(()) } else { Err(why) }
                        })
                        .map_err(|why| RpcError::new(code::NOT_ALLOWED, why))
                        .and_then(|()| talk(address, run, &mut line, &request))
                        .map(|received| json!(received)),
                    _ => Err(RpcError::new(rpc::code::INTERNAL, "That isn't about a program.")),
                };
                if answers.blocking_send(Order::Answer { run, id, result }).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => line = None,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn talk(
    address: SocketAddr,
    run: u64,
    line: &mut Option<(u64, TcpStream)>,
    ask: &ServiceRequest,
) -> Result<ServiceAnswer, RpcError> {
    if ask.fresh {
        *line = None;
        let new = TcpStream::connect_timeout(&address, CONNECTS_WITHIN).map_err(|error| offline(&error))?;
        // Small messages, each waiting for its answer.
        new.set_nodelay(true).and_then(|()| new.set_write_timeout(Some(CONNECTS_WITHIN))).map_err(|error| offline(&error))?;
        *line = Some((run, new));
    }
    // After any error the plugin has to call again. Nobody knows what of it arrived.
    let (run, mut open) = line.take().ok_or_else(|| RpcError::new(code::OFFLINE, "The connection was closed."))?;
    let received = exchange(&mut open, &ask.message.0, Duration::from_millis(ask.wait_ms.into()).min(LONGEST_WAIT));
    let received = received.map_err(|error| offline(&error))?;
    *line = Some((run, open));
    Ok(ServiceAnswer { received: HexBytes(received) })
}

fn exchange(open: &mut TcpStream, message: &[u8], wait: Duration) -> io::Result<Vec<u8>> {
    open.write_all(message)?;
    // Zero as a time would mean "wait forever", and Windows makes a very short one much longer.
    open.set_nonblocking(wait.is_zero())?;
    if !wait.is_zero() {
        open.set_read_timeout(Some(wait))?;
    }
    let mut received = vec![0; HexBytes::MOST];
    let count = loop {
        match open.read(&mut received) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => break count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Linux and Windows have different names for "nothing came".
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break 0,
            Err(error) => return Err(error),
        }
    };
    open.set_nonblocking(false)?;
    received.truncate(count);
    Ok(received)
}

/// The messages that may go to OpenRGB, by number and the sizes they can have: whole ones only. It has many
/// more, such as "save into the device" and "change your settings". None of those are listed.
fn may_pass(mut bytes: &[u8], colours: bool) -> Result<(), &'static str> {
    const HEADER: usize = 16;
    while !bytes.is_empty() {
        let (head, rest) = bytes.split_first_chunk::<HEADER>().ok_or("That isn't a whole message.")?;
        let field = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (kind, size) = (field(8), field(12) as usize);
        if &head[..4] != b"ORGB" || size > rest.len() {
            return Err("That isn't a whole message.");
        }
        let data = &rest[..size];
        // It says its own length, and how many lights it has, after `before` other bytes. Each takes four.
        let lights = |before: usize| {
            let count = data.get(4 + before..6 + before).map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
            data.starts_with(&(size as u32).to_le_bytes()) && count <= MOST_LIGHTS && size == 6 + before + 4 * count
        };
        let fine = match kind {
            0 => size == 0,               // how many devices
            1 => size == 0 || size == 4,  // what is this device
            40 => size == 4,              // which version do you speak
            50 => size <= 64,             // my name is
            1050 => colours && lights(0), // all lights of a device
            1051 => colours && lights(4), // the lights of one zone
            1100 => colours && size == 0, // take our colours from now on
            _ => false,
        };
        if !fine {
            return Err("Plugins may not send that to OpenRGB.");
        }
        bytes = &rest[size..];
    }
    Ok(())
}

fn offline(error: &io::Error) -> RpcError {
    RpcError::new(code::OFFLINE, format!("OpenRGB can't be reached: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(kind: u32, size: usize) -> Vec<u8> {
        let fields = [0, kind, size as u32].map(u32::to_le_bytes).concat();
        [b"ORGB".to_vec(), fields, vec![0; size]].concat()
    }

    #[test]
    fn only_questions_pass() {
        // By number, everything that OpenRGB 1.1 knows and some it doesn't.
        let passes = |colours| -> Vec<u32> {
            let shapes = |kind| [message(kind, 0), message(kind, 4), lights(kind, 0, 3, 3), lights(kind, 4, 3, 3)];
            (0..2000).filter(|kind| shapes(*kind).iter().any(|m| may_pass(m, colours).is_ok())).collect()
        };
        assert_eq!(passes(false), [0, 1, 40, 50]);
        assert_eq!(passes(true), [0, 1, 40, 50, 1050, 1051, 1100]);
        assert_eq!(may_pass(&[message(40, 4), message(50, 14), message(0, 0)].concat(), false), Ok(()));
        assert_eq!(may_pass(&[], false), Ok(()));
    }

    /// `says` lights, with room for `real` ones.
    fn lights(kind: u32, before: usize, says: u16, real: usize) -> Vec<u8> {
        let size = 6 + before + 4 * real;
        let mut whole = message(kind, size);
        whole[16..20].copy_from_slice(&(size as u32).to_le_bytes());
        whole[20 + before..22 + before].copy_from_slice(&says.to_le_bytes());
        whole
    }

    #[test]
    fn colours_have_the_size_they_say() {
        assert_eq!(may_pass(&lights(1050, 0, 1024, 1024), true), Ok(()));
        assert_eq!(may_pass(&lights(1051, 4, 0, 0), true), Ok(()));
        let mut wrong_length = lights(1050, 0, 3, 3);
        wrong_length[16] += 1;
        let bad = [lights(1050, 0, 4, 3), lights(1050, 0, 2, 3), lights(1050, 0, 1025, 1025), wrong_length, message(1050, 0)];
        for bad in [&bad[..], &[message(1051, 6), message(1100, 1)]].concat() {
            assert!(may_pass(&bad, true).is_err(), "{bad:?}");
        }
    }

    /// Message 1000 with these numbers.
    fn resize(zone: u32, lights: u32) -> Vec<u8> {
        let mut whole = message(1000, 8);
        whole[16..20].copy_from_slice(&zone.to_le_bytes());
        whole[20..24].copy_from_slice(&lights.to_le_bytes());
        whole
    }

    #[test]
    fn one_named_resize_passes_once() {
        let resizes = Resizes::default();
        assert!(!resizes.passes(&resize(1, 30), true), "nothing was allowed");
        resizes.allow(Resize { zone: 1, lights: 30, most: 120 });
        let good = resize(1, 30);
        let mut longer = good.clone();
        longer.push(0);
        let mut other_size = good.clone();
        other_size[12] = 9;
        let mut other_kind = good.clone();
        other_kind[8..12].copy_from_slice(&1002_u32.to_le_bytes());
        let mut not_openrgb = good.clone();
        not_openrgb[0] = b'X';
        let twice = [good.clone(), good.clone()].concat();
        let behind = [message(0, 0), good.clone()].concat();
        for bad in [resize(0, 30), resize(1, 31), longer, good[..23].to_vec(), other_size, other_kind, not_openrgb, twice, behind]
        {
            assert!(!resizes.passes(&bad, true), "{bad:?}");
        }
        assert!(!resizes.passes(&good, false), "somebody else has the lights");
        assert!(may_pass(&good, true).is_err(), "it isn't on the list");
        assert!(resizes.passes(&good, true));
        assert!(!resizes.passes(&good, true), "only once");
        assert!(!resizes.take_back(), "it is used up");

        // A number over the most never passes, whoever named it.
        resizes.allow(Resize { zone: 1, lights: 121, most: 120 });
        assert!(!resizes.passes(&resize(1, 121), true));
        assert!(resizes.take_back());
        assert!(!resizes.passes(&resize(1, 121), true));
    }

    #[test]
    fn nothing_hides_behind_a_good_message() {
        let good = message(0, 0);
        for bad in [message(1000, 8), message(0, 4), message(50, 65), good[..15].to_vec(), b"GET / HTTP/1.1\r\n".to_vec()] {
            assert!(may_pass(&[good.clone(), bad].concat(), true).is_err());
        }
        let mut short = message(1, 4);
        short.pop();
        assert!(may_pass(&short, true).is_err(), "the rest of it could be anything");
    }
}
