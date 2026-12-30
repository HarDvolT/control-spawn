//! Talks to OpenRGB for its plugin. Windows doesn't let a boxed plugin reach a program on the same PC, so the core has
//! the connection, and looks at every message before it goes out.
//!
//! What comes back isn't checked here: reading it is the plugin's job, and that is what its box is for.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use cs_ipc::rpc::{self, RpcError};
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

/// Answers one plugin's questions, one after the other, until nobody can ask any more. It waits for OpenRGB, so it
/// needs a thread of its own.
pub fn answer(address: SocketAddr, questions: &Receiver<Question>, answers: &mpsc::Sender<Order>) {
    let mut line: Option<(u64, TcpStream)> = None;
    loop {
        match questions.recv_timeout(HANGS_UP_AFTER) {
            Ok(Question { run, id, ask }) => {
                // A plugin that was started again knows nothing about the old connection.
                line.take_if(|(old, _)| *old != run);
                let result = match ask {
                    Ask::Service(request) => talk(address, run, &mut line, &request).map(|received| json!(received)),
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
    may_pass(&ask.message.0).map_err(|why| RpcError::new(code::NOT_ALLOWED, why))?;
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
    // Zero would mean "wait forever".
    open.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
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
    received.truncate(count);
    Ok(received)
}

/// The messages that may go to OpenRGB, by number and the sizes they can have: whole ones only, and only questions so
/// far. It has many more, such as "save into the device" and "change your settings". None of those are listed, and
/// neither are the ones that change a light.
fn may_pass(mut bytes: &[u8]) -> Result<(), &'static str> {
    const HEADER: usize = 16;
    while !bytes.is_empty() {
        let (head, rest) = bytes.split_first_chunk::<HEADER>().ok_or("That isn't a whole message.")?;
        let field = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (kind, size) = (field(8), field(12) as usize);
        if &head[..4] != b"ORGB" || size > rest.len() {
            return Err("That isn't a whole message.");
        }
        let fine = match kind {
            0 => size == 0,              // how many devices
            1 => size == 0 || size == 4, // what is this device
            40 => size == 4,             // which version do you speak
            50 => size <= 64,            // my name is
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
        let passes: Vec<u32> =
            (0..2000).filter(|kind| [0, 4].iter().any(|size| may_pass(&message(*kind, *size)).is_ok())).collect();
        assert_eq!(passes, [0, 1, 40, 50]);
        assert_eq!(may_pass(&[message(40, 4), message(50, 14), message(0, 0)].concat()), Ok(()));
        assert_eq!(may_pass(&[]), Ok(()));
    }

    #[test]
    fn nothing_hides_behind_a_good_message() {
        let good = message(0, 0);
        for bad in [message(1050, 8), message(0, 4), message(50, 65), good[..15].to_vec(), b"GET / HTTP/1.1\r\n".to_vec()] {
            assert!(may_pass(&[good.clone(), bad].concat()).is_err());
        }
        let mut short = message(1, 4);
        short.pop();
        assert!(may_pass(&short).is_err(), "the rest of it could be anything");
    }
}
