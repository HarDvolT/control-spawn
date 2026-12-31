//! Talks to OpenRGB for its plugin. Windows doesn't let a boxed plugin reach a program on the same PC, so the core has
//! the connection. It looks who listens before it connects, and at every message before it goes out ([`OpenRgb`]).
//!
//! What comes back is read for one thing: which devices there are, with how many zones and lights. Everything else in
//! it is the plugin's job, and that is what its box is for.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use cs_ipc::rpc::{self, RpcError};
use cs_plugin_host::runner::Order;
use cs_plugin_host::session::Ask;
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::{HexBytes, ServiceAnswer, ServiceRequest};
use serde_json::json;
use tokio::sync::mpsc;

use crate::desk::Question;
use crate::guard::OpenRgb;

/// Where OpenRGB listens, for programs on this PC only.
pub const OPENRGB: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 6742);
const CONNECTS_WITHIN: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(2);
/// A plugin that is alive asks every few seconds.
const HANGS_UP_AFTER: Duration = Duration::from_secs(15);

/// Why there is no connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum No {
    /// Nothing listens.
    Nobody,
    /// Somebody does, or we can't tell. A sentence for the user that says what to do. It is cut after 200 letters, so
    /// the advice comes first.
    Because(String),
}

/// The second look, once the connection is there. It gets our end of it.
pub type Again = Box<dyn FnOnce(SocketAddr) -> Result<(), No>>;
/// The first look, before a connection to this address.
pub type Check = fn(SocketAddr) -> Result<Again, No>;

/// Checks that tests put in place of the real one, for their pretend OpenRGB.
static INSTEAD: Mutex<BTreeMap<SocketAddr, Check>> = Mutex::new(BTreeMap::new());

/// Only for tests: their pretend OpenRGB isn't a program that only admins can change. Only code can call this, and
/// for OpenRGB's own port it does nothing, so the real check can't be turned off there.
pub fn check_in_tests(address: SocketAddr, check: Check) {
    if address.port() != OPENRGB.port() {
        INSTEAD.lock().unwrap_or_else(PoisonError::into_inner).insert(address, check);
    }
}

fn check_of(address: SocketAddr) -> Check {
    INSTEAD.lock().unwrap_or_else(PoisonError::into_inner).get(&address).copied().unwrap_or(who_listens)
}

/// The real check: one program listens, only admins can change its file, and it is OpenRGB. The same program has to
/// be there, and at the other end, once we are connected.
#[cfg(windows)]
fn who_listens(address: SocketAddr) -> Result<Again, No> {
    use std::collections::BTreeSet;

    let port = address.port();
    let cant_see = move |why: io::Error| {
        No::Because(format!("Restart the PC. Control Spawn can't see which program listens on port {port}: {why}"))
    };
    let found = cs_win::tcp::listeners(port).map_err(cant_see)?;
    let mut found = found.into_iter();
    let id = match (found.next(), found.next()) {
        (None, _) => return Err(No::Nobody),
        (Some(id), None) => id,
        _ => return Err(No::Because(format!("Close all but OpenRGB: more than one program listens on port {port}."))),
    };
    // Held until the second look, so that no newer program can get its number.
    let program = cs_win::Running::open(id);
    let program = program.and_then(|program| program.path().map(|path| (program, path)));
    let (program, path) = program.map_err(|why| {
        No::Because(format!("Start OpenRGB yourself, not as a service or another user. Windows hides it: {why}"))
    })?;
    match cs_win::protected::changeable(&path) {
        Ok(None) => {}
        Ok(Some(open)) => {
            return Err(No::Because(format!(
                r"Install OpenRGB in C:\Program Files. The program on port {port} can be changed without admin rights: {}",
                open.display()
            )));
        }
        Err(why) => {
            return Err(No::Because(format!(
                r"Install OpenRGB in C:\Program Files. Who may change the program on port {port} can't be read: {why}"
            )));
        }
    }
    // Windows has other programs that only admins can change and that anybody can make listen, such as PowerShell.
    if !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("OpenRGB.exe")) {
        let path = path.display();
        return Err(No::Because(format!("Close the program on port {port}, then start OpenRGB. It is {path}")));
    }
    Ok(Box::new(move |ours: SocketAddr| {
        let same = cs_win::tcp::listeners(port).map_err(cant_see)? == BTreeSet::from([id])
            && cs_win::tcp::other_end(port, ours.port()).map_err(cant_see)? == Some(id);
        drop(program);
        if same {
            Ok(())
        } else {
            Err(No::Because(format!("Start OpenRGB again: another program took port {port} while we connected.")))
        }
    }))
}

#[cfg(not(windows))]
fn who_listens(_: SocketAddr) -> Result<Again, No> {
    Err(No::Because("Use Windows: only there can Control Spawn see which program listens.".into()))
}

/// One connection, with what was learned on it.
struct Line {
    run: u64,
    open: TcpStream,
    knows: OpenRgb,
}

/// Answers one plugin's questions, one after the other, until nobody can ask any more. It waits for OpenRGB, so it
/// needs a thread of its own. Without `colours`, nothing that changes a light goes out.
pub fn answer(address: SocketAddr, colours: &AtomicBool, questions: &Receiver<Question>, answers: &mpsc::Sender<Order>) {
    let mut line: Option<Line> = None;
    loop {
        match questions.recv_timeout(HANGS_UP_AFTER) {
            Ok(Question { run, id, ask }) => {
                // A plugin that was started again knows nothing about the old connection.
                line.take_if(|old| old.run != run);
                let result = match ask {
                    Ask::Service(request) => {
                        let colours = colours.load(Ordering::Relaxed);
                        talk(address, &check_of(address), run, &mut line, &request, colours).map(|received| json!(received))
                    }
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

/// A new connection, only to a program that passes the check before and after.
fn connect(address: SocketAddr, check: &dyn Fn(SocketAddr) -> Result<Again, No>, run: u64) -> Result<Line, RpcError> {
    let again = check(address).map_err(refused)?;
    let open = TcpStream::connect_timeout(&address, CONNECTS_WITHIN).map_err(|error| offline(&error))?;
    let ours = open.local_addr().map_err(|error| offline(&error))?;
    // Dropped on a no, before a single byte went out.
    again(ours).map_err(refused)?;
    // Small messages, each waiting for its answer.
    open.set_nodelay(true).and_then(|()| open.set_write_timeout(Some(CONNECTS_WITHIN))).map_err(|error| offline(&error))?;
    Ok(Line { run, open, knows: OpenRgb::default() })
}

fn talk(
    address: SocketAddr,
    check: &dyn Fn(SocketAddr) -> Result<Again, No>,
    run: u64,
    line: &mut Option<Line>,
    ask: &ServiceRequest,
    colours: bool,
) -> Result<ServiceAnswer, RpcError> {
    if ask.fresh {
        *line = None;
        *line = Some(connect(address, check, run)?);
    }
    // After any error the plugin has to call again. Nobody knows what of it arrived.
    let mut open = line.take().ok_or_else(|| RpcError::new(code::OFFLINE, "The connection was closed."))?;
    if let Err(why) = open.knows.outgoing(&ask.message.0, colours) {
        // Nothing was sent, so the connection is as good as before.
        *line = Some(open);
        return Err(not_allowed(why));
    }
    let wait = Duration::from_millis(ask.wait_ms.into()).min(LONGEST_WAIT);
    let received = exchange(&mut open.open, &ask.message.0, wait).map_err(|error| offline(&error))?;
    open.knows.incoming(&received).map_err(not_allowed)?;
    *line = Some(open);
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

/// The plugin shows the words of this one, and says "isn't running" for [`code::OFFLINE`].
fn not_allowed(why: impl Into<String>) -> RpcError {
    RpcError::new(code::NOT_ALLOWED, why.into())
}

fn refused(no: No) -> RpcError {
    match no {
        No::Nobody => RpcError::new(code::OFFLINE, "OpenRGB isn't running on this PC."),
        No::Because(why) => not_allowed(why),
    }
}

fn offline(error: &io::Error) -> RpcError {
    RpcError::new(code::OFFLINE, format!("OpenRGB can't be reached: {error}"))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// How many devices there are: a question that may always go out.
    fn question(fresh: bool) -> ServiceRequest {
        let message = [&b"ORGB"[..], &[0; 12]].concat();
        ServiceRequest { message: HexBytes(message), fresh, wait_ms: 0 }
    }

    fn pretend() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        (listener, address)
    }

    fn yes(_: SocketAddr) -> Result<Again, No> {
        Ok(Box::new(|_: SocketAddr| Ok(())))
    }

    #[test]
    fn a_no_before_means_no_connection() {
        let (listener, address) = pretend();
        listener.set_nonblocking(true).unwrap();
        let mut line = None;
        for (no, code, words) in [
            (No::Nobody, code::OFFLINE, "OpenRGB isn't running on this PC."),
            (No::Because("Do this.".into()), code::NOT_ALLOWED, "Do this."),
        ] {
            let check = |_: SocketAddr| Err::<Again, _>(no.clone());
            let error = talk(address, &check, 1, &mut line, &question(true), false).unwrap_err();
            assert_eq!((error.code, error.message.as_str()), (code, words));
        }
        assert!(line.is_none());
        assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn a_no_afterwards_drops_the_connection_before_anything_is_sent() {
        let (listener, address) = pretend();
        let mut line = None;
        let check = |_: SocketAddr| Ok::<Again, No>(Box::new(|_: SocketAddr| Err(No::Because("Another one.".into()))));
        let error = talk(address, &check, 1, &mut line, &question(true), false).unwrap_err();
        assert_eq!(error.message, "Another one.");
        assert!(line.is_none());
        let mut theirs = listener.accept().unwrap().0;
        let mut heard = Vec::new();
        theirs.read_to_end(&mut heard).unwrap();
        assert!(heard.is_empty());
    }

    #[test]
    fn each_new_connection_is_looked_at_twice() {
        let (listener, address) = pretend();
        let looks = std::cell::Cell::new(0);
        let (tell, told) = std::sync::mpsc::channel();
        let check = |_: SocketAddr| {
            looks.set(looks.get() + 1);
            let tell = tell.clone();
            Ok::<Again, No>(Box::new(move |ours: SocketAddr| {
                tell.send(ours).unwrap();
                Ok(())
            }))
        };
        let mut line = None;
        for (fresh, after) in [(true, 1), (false, 1), (true, 2)] {
            talk(address, &check, 1, &mut line, &question(fresh), false).unwrap();
            assert_eq!(looks.get(), after);
        }
        for ours in [told.recv().unwrap(), told.recv().unwrap()] {
            assert_eq!(listener.accept().unwrap().1, ours, "the second look gets our end");
        }
    }

    #[test]
    fn colours_for_a_device_nobody_told_about_are_refused() {
        let (_listener, address) = pretend();
        let mut line = None;
        talk(address, &yes, 1, &mut line, &question(true), true).unwrap();
        // "Take our colours from now on", for the first device.
        let mut message = question(false);
        message.message.0[8..12].copy_from_slice(&1100u32.to_le_bytes());
        let error = talk(address, &yes, 1, &mut line, &message, true).unwrap_err();
        assert_eq!(error.code, code::NOT_ALLOWED);
        assert!(line.is_some(), "nothing was sent, so it can go on");
    }

    #[test]
    fn a_test_s_check_never_stands_in_for_openrgb_s_port() {
        check_in_tests(OPENRGB, yes);
        assert!(!INSTEAD.lock().unwrap().contains_key(&OPENRGB));
    }

    /// The real check. This test listens, and it lies in a folder that whoever built it may change.
    #[cfg(windows)]
    #[test]
    fn this_test_is_not_openrgb() {
        let (_listener, address) = pretend();
        let Err(No::Because(why)) = who_listens(address).map(drop) else { panic!("it passed") };
        assert!(why.starts_with(r"Install OpenRGB in C:\Program Files."), "{why}");
        let free = pretend().1;
        assert_eq!(who_listens(free).map(drop), Err(No::Nobody));
    }
}
