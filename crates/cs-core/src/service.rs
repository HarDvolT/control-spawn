//! Talks to OpenRGB for its plugin. Windows doesn't let a boxed plugin reach a program on the same PC, so the core has
//! the connection. It looks who listens before it connects, and at every message before it goes out ([`OpenRgb`]).
//! A program that Windows hides from us may only be asked about its lights ([`Program::Hidden`]).
//!
//! What comes back is read for one thing: which devices there are, with how many zones and lights. Everything else in
//! it is the plugin's job, and that is what its box is for.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use cs_ipc::rpc::{self, RpcError};
use cs_plugin_host::runner::Order;
use cs_plugin_host::session::Ask;
use cs_plugin_protocol::code;
use cs_plugin_protocol::messages::{HexBytes, ServiceAnswer, ServiceRequest};
use serde_json::json;
use tokio::sync::mpsc;

use crate::desk::Question;
use crate::guard::{OpenRgb, Resize};
use crate::words::Words;

/// Where OpenRGB listens, for programs on this PC only.
pub const OPENRGB: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 6742);
const CONNECTS_WITHIN: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(2);
/// More than this without a question from us, and it isn't OpenRGB.
const MOST_WAITING: usize = 1024 * 1024;
/// A plugin that is alive asks every few seconds.
const HANGS_UP_AFTER: Duration = Duration::from_secs(15);
/// How often we look again at a hidden program. Each look reads Windows' tables, so not for every message.
const LOOKS_AGAIN_AFTER: Duration = Duration::from_secs(5);
/// What the user reads while OpenRGB is only asked.
const NOT_NOW: &str = "Nobody asked for that number of lights on this connector.";
pub const HIDDEN: &str = "The lights are shown, but can't be changed yet: OpenRGB was started by today's app or by Windows.";

/// What a check found out about the program that listens. A wrong one is a [`No`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// It is OpenRGB, and only admins can change it.
    Proven,
    /// Windows refuses to show it, and nothing else is wrong. Nothing that writes may go to it.
    Hidden,
}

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
pub type Check = fn(SocketAddr) -> Result<(Program, Again), No>;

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
/// be there, and at the other end, once we are connected. When Windows won't let us see the file, the rest still has
/// to hold, and the program counts as hidden.
#[cfg(windows)]
fn who_listens(address: SocketAddr) -> Result<(Program, Again), No> {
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
    let program = match program.and_then(|program| program.path().map(|path| (program, path))) {
        Ok(program) => Some(program),
        // Such as a program of SYSTEM, when we aren't an admin. Any other error is a no.
        Err(why) if why.kind() == io::ErrorKind::PermissionDenied => None,
        Err(why) => {
            return Err(No::Because(format!("Start OpenRGB again. Which program listens on port {port} can't be read: {why}")));
        }
    };
    if let Some((_, path)) = &program {
        match cs_win::protected::changeable(path) {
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
    }
    let shown = if program.is_some() { Program::Proven } else { Program::Hidden };
    let again = move |ours: SocketAddr| -> Result<(), No> {
        let same = cs_win::tcp::listeners(port).map_err(cant_see)? == BTreeSet::from([id])
            && cs_win::tcp::other_end(port, ours.port()).map_err(cant_see)? == Some(id);
        drop(program);
        if same {
            Ok(())
        } else {
            Err(No::Because(format!("Start OpenRGB again: another program took port {port} while we connected.")))
        }
    };
    Ok((shown, Box::new(again)))
}

#[cfg(not(windows))]
fn who_listens(_: SocketAddr) -> Result<(Program, Again), No> {
    Err(No::Because("Use Windows: only there can Control Spawn see which program listens.".into()))
}

/// One connection, with what was learned on it.
struct Line {
    run: u64,
    open: TcpStream,
    knows: OpenRgb,
    /// What arrived before we sent something, and the plugin hasn't got yet.
    early: Vec<u8>,
    program: Program,
    /// Only for a hidden one.
    looks_again_at: Instant,
}

/// The one message about a connector that may go out. Each one sets the whole device up again, so the guard alone isn't
/// enough: the core names the connector and the number, and one message with exactly those uses that up.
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

    fn use_up(&self, resize: Resize) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take_if(|allowed| *allowed == resize).is_some()
    }
}

/// What the core lets through right now.
pub struct Rules<'a> {
    /// Without it, nothing that changes a light goes out.
    pub colours: &'a AtomicBool,
    pub resizes: &'a Resizes,
    /// Without it, the PC's memory keeps its colours.
    pub memory_too: bool,
}

/// Answers one plugin's questions, one after the other, until nobody can ask any more. It waits for OpenRGB, so it
/// needs a thread of its own. It sets `hidden` while the program it talks to is hidden.
pub fn answer(
    address: SocketAddr,
    rules: &Rules<'_>,
    hidden: &AtomicBool,
    questions: &Receiver<Question>,
    answers: &mpsc::Sender<Order>,
    words: &Words,
) {
    let mut line: Option<Line> = None;
    loop {
        match questions.recv_timeout(HANGS_UP_AFTER) {
            Ok(Question { run, id, ask }) => {
                // A plugin that was started again knows nothing about the old connection.
                line.take_if(|old| old.run != run);
                let result = match ask {
                    Ask::Service(request) => {
                        let check = check_of(address);
                        let answer = talk(address, &check, run, &mut line, &request, rules, hidden);
                        note(words, request.fresh, line.as_ref(), answer.as_ref().err());
                        answer.map(|received| json!(received))
                    }
                    _ => Err(RpcError::new(rpc::code::INTERNAL, "That isn't about a program.")),
                };
                if let Some(line) = &mut line {
                    line.knows.memory_too = rules.memory_too;
                }
                if answers.blocking_send(Order::Answer { run, id, result }).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                line = None;
                hidden.store(false, Ordering::Relaxed);
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Writes down which program was found, and every no. `line` is what is left of the connection afterwards.
fn note(words: &Words, fresh: bool, line: Option<&Line>, no: Option<&RpcError>) {
    if let Some(line) = line.filter(|_| fresh) {
        words.say(match line.program {
            Program::Proven => "Connected. The program that listens is proven to be OpenRGB.",
            Program::Hidden => "Connected. Windows hides the program that listens, so it is only asked.",
        });
    }
    let Some(no) = no else { return };
    let what = match line {
        Some(_) => "Refused",
        None if fresh => "No connection",
        None => "The connection ended",
    };
    words.say(format!("{what}: {}", no.message));
}

/// A new connection, only to a program that passes the check before and after.
fn connect(address: SocketAddr, check: &dyn Fn(SocketAddr) -> Result<(Program, Again), No>, run: u64) -> Result<Line, RpcError> {
    let (program, again) = check(address).map_err(refused)?;
    let open = TcpStream::connect_timeout(&address, CONNECTS_WITHIN).map_err(|error| offline(&error))?;
    let ours = open.local_addr().map_err(|error| offline(&error))?;
    // Dropped on a no, before a single byte went out.
    again(ours).map_err(refused)?;
    // Small messages, each waiting for its answer.
    open.set_nodelay(true).and_then(|()| open.set_write_timeout(Some(CONNECTS_WITHIN))).map_err(|error| offline(&error))?;
    let looks_again_at = Instant::now() + LOOKS_AGAIN_AFTER;
    Ok(Line { run, open, knows: OpenRgb::default(), early: Vec::new(), program, looks_again_at })
}

fn talk(
    address: SocketAddr,
    check: &dyn Fn(SocketAddr) -> Result<(Program, Again), No>,
    run: u64,
    line: &mut Option<Line>,
    ask: &ServiceRequest,
    rules: &Rules<'_>,
    hidden: &AtomicBool,
) -> Result<ServiceAnswer, RpcError> {
    if ask.fresh {
        *line = None;
        let made = connect(address, check, run);
        // Before the plugin hears an answer, so that the core knows before it draws the first colour.
        hidden.store(made.as_ref().is_ok_and(|made| made.program == Program::Hidden), Ordering::Relaxed);
        *line = Some(made?);
    }
    // After any error the plugin has to call again. Nobody knows what of it arrived.
    let mut open = line.take().ok_or_else(|| RpcError::new(code::OFFLINE, "The connection was closed."))?;
    if open.program == Program::Hidden && Instant::now() >= open.looks_again_at {
        // On a no the connection is dropped, and a wrong program gets not one byte more.
        let (program, _) = check(address).map_err(refused)?;
        if program == Program::Proven {
            // What the guard learned goes with the connection, so the list is read anew. `hidden` stays until then.
            return Err(not_allowed("Reading OpenRGB's lights again."));
        }
        open.looks_again_at = Instant::now() + LOOKS_AGAIN_AFTER;
    }
    let message = &ask.message.0;
    let mut changed = false;
    if !message.is_empty() {
        // "My list changed" may be waiting there already. From then on a number can mean another device, so it has to be
        // heard first. The moment until OpenRGB reads our message stays: only the number of lights helps there.
        let waiting = waiting(&mut open.open).map_err(|error| offline(&error))?;
        changed = open.knows.incoming(&waiting).map_err(not_allowed)?;
        open.early.extend(waiting);
    }
    let proven = open.program == Program::Proven;
    // Before the guard forgets the device for it.
    let resize = open.knows.resize(message);
    let fits = open.knows.outgoing(message, rules.colours.load(Ordering::Relaxed) && proven);
    // The last look, so that what was allowed is only used up when it goes out.
    let allowed =
        fits.and_then(|()| if resize.is_none_or(|resize| rules.resizes.use_up(resize)) { Ok(()) } else { Err(NOT_NOW) });
    match allowed {
        Ok(()) => open.open.write_all(message).map_err(|error| offline(&error))?,
        // Not sent. The plugin reads in the answer that the list changed, and asks for the new one.
        Err(_) if changed => {}
        Err(why) => {
            // Nothing was sent, so the connection is as good as before.
            *line = Some(open);
            return Err(not_allowed(if proven { why } else { HIDDEN }));
        }
    }
    let received = if open.early.is_empty() {
        let wait = Duration::from_millis(ask.wait_ms.into()).min(LONGEST_WAIT);
        let received = read(&mut open.open, wait).map_err(|error| offline(&error))?;
        open.knows.incoming(&received).map_err(not_allowed)?;
        received
    } else {
        // The plugin asks again for what is missing.
        let rest = open.early.split_off(open.early.len().min(HexBytes::MOST));
        std::mem::replace(&mut open.early, rest)
    };
    *line = Some(open);
    Ok(ServiceAnswer { received: HexBytes(received) })
}

/// Everything that is there already, without waiting for more.
fn waiting(open: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    loop {
        let more = read(open, Duration::ZERO)?;
        if more.is_empty() {
            return Ok(all);
        }
        all.extend(more);
        if all.len() > MOST_WAITING {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it doesn't stop talking"));
        }
    }
}

/// What arrives within this time. Nothing is fine too.
fn read(open: &mut TcpStream, wait: Duration) -> io::Result<Vec<u8>> {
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

    /// With nothing allowed for a connector.
    fn talk(
        address: SocketAddr,
        check: &dyn Fn(SocketAddr) -> Result<(Program, Again), No>,
        run: u64,
        line: &mut Option<Line>,
        ask: &ServiceRequest,
        colours: bool,
        hidden: &AtomicBool,
    ) -> Result<ServiceAnswer, RpcError> {
        let rules = Rules { colours: &AtomicBool::new(colours), resizes: &Resizes::default(), memory_too: false };
        super::talk(address, check, run, line, ask, &rules, hidden)
    }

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

    fn found(program: Program) -> Result<(Program, Again), No> {
        Ok((program, Box::new(|_: SocketAddr| Ok(()))))
    }

    fn yes(_: SocketAddr) -> Result<(Program, Again), No> {
        found(Program::Proven)
    }

    fn unseen(_: SocketAddr) -> Result<(Program, Again), No> {
        found(Program::Hidden)
    }

    fn packet(kind: u32, data: &[u8]) -> Vec<u8> {
        let fields = [0, kind, data.len() as u32].map(u32::to_le_bytes).concat();
        [&b"ORGB"[..], &fields, data].concat()
    }

    fn send(message: Vec<u8>, fresh: bool) -> ServiceRequest {
        ServiceRequest { message: HexBytes(message), fresh, wait_ms: 2000 }
    }

    /// An OpenRGB with one device of one light, as the oldest version describes it. It takes this many connections, one
    /// after the other, and tells the kind of each message it got.
    fn one_light(connections: usize) -> (SocketAddr, Receiver<u32>, usize) {
        let (listener, address) = pretend();
        let (tell, told) = std::sync::mpsc::channel();
        // Kind of device, six empty texts, no modes, one zone of one light, no names of lights, one colour.
        let mut device = [0u8; 4].to_vec();
        device.extend([1, 0, 0].repeat(6));
        device.extend([0; 6]);
        device.extend([1, 0, 1, 0, 0]);
        // The zone: its kind, the fewest, the most and its lights now.
        device.extend([1, 0, 1, 1].map(u32::to_le_bytes).concat());
        // No grid, no names of lights, and one colour.
        device.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 0]);
        let device = [&(device.len() as u32 + 4).to_le_bytes()[..], &device].concat();
        let [speaks, answer] = [packet(40, &6u32.to_le_bytes()), packet(1, &device)];
        let long = speaks.len() + answer.len();
        std::thread::spawn(move || {
            for _ in 0..connections {
                let mut theirs = listener.accept().unwrap().0;
                let mut head = [0; 16];
                while theirs.read_exact(&mut head).is_ok() {
                    let field = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
                    let mut data = vec![0; field(12) as usize];
                    theirs.read_exact(&mut data).unwrap();
                    tell.send(field(8)).unwrap();
                    match field(8) {
                        1 => theirs.write_all(&answer).unwrap(),
                        40 => theirs.write_all(&speaks).unwrap(),
                        _ => {}
                    }
                }
            }
        });
        (address, told, long)
    }

    /// Asks about the device until the whole answer is there. `fresh` starts a new connection first.
    fn learn(address: SocketAddr, check: Check, line: &mut Option<Line>, hidden: &AtomicBool, long: usize, fresh: bool) {
        let mut ask = send([40, 1].map(|kind| packet(kind, &3u32.to_le_bytes())).concat(), fresh);
        let mut got = 0;
        while got < long {
            got += talk(address, &check, 1, line, &ask, true, hidden).unwrap().received.0.len();
            ask = send(Vec::new(), false);
        }
    }

    /// "Take our colours from now on", and one colour. Both change a light.
    fn writes() -> [Vec<u8>; 2] {
        [packet(1100, &[]), packet(1050, &[10, 0, 0, 0, 1, 0, 9, 9, 9, 0])]
    }

    #[test]
    fn a_hidden_program_is_asked_and_never_told() {
        for (check, told) in [(unseen as Check, false), (yes as Check, true)] {
            let (address, heard, long) = one_light(1);
            let (mut line, hidden) = (None, AtomicBool::new(false));
            learn(address, check, &mut line, &hidden, long, true);
            assert_eq!(hidden.load(Ordering::Relaxed), !told);
            for message in writes() {
                let result = talk(address, &check, 1, &mut line, &send(message, false), true, &hidden);
                let refused = result.err().map(|error| (error.code, error.message));
                assert_eq!(refused, (!told).then(|| (code::NOT_ALLOWED, HIDDEN.to_owned())));
            }
            drop(line);
            let expected: &[u32] = if told { &[40, 1, 1100, 1050] } else { &[40, 1] };
            assert_eq!(heard.iter().collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn a_connector_is_set_once_and_only_as_it_was_named() {
        let (address, heard, long) = one_light(3);
        let resizes = Resizes::default();
        let colours = AtomicBool::new(true);
        let rules = Rules { colours: &colours, resizes: &resizes, memory_too: false };
        let hidden = AtomicBool::new(false);
        let named = Resize { zone: 0, lights: 0, before: 1, most: 1, others: 0 };
        let message = || send(packet(1000, &[0; 8]), false);
        // Nobody asked for it, it's about another connector, or OpenRGB is hidden.
        for (allowed, check) in
            [(None, yes as Check), (Some(Resize { before: 0, ..named }), yes as Check), (Some(named), unseen as Check)]
        {
            let mut line = None;
            learn(address, check, &mut line, &hidden, long, true);
            if let Some(allowed) = allowed {
                resizes.allow(allowed);
            }
            let error = super::talk(address, &check, 1, &mut line, &message(), &rules, &hidden).unwrap_err();
            assert_eq!(error.code, code::NOT_ALLOWED);
            assert_eq!(resizes.take_back(), allowed.is_some(), "it wasn't used up");
            if allowed == Some(named) {
                break;
            }
        }
        assert_eq!(heard.try_iter().filter(|kind| *kind == 1000).count(), 0);

        let (address, heard, long) = one_light(1);
        let mut line = None;
        learn(address, yes, &mut line, &hidden, long, true);
        resizes.allow(named);
        super::talk(address, &yes, 1, &mut line, &message(), &rules, &hidden).unwrap();
        assert!(!resizes.take_back());
        let [_, colour] = writes();
        for after in [send(colour, false), message()] {
            let error = super::talk(address, &yes, 1, &mut line, &after, &rules, &hidden).unwrap_err();
            assert_eq!(error.code, code::NOT_ALLOWED, "the device has to be described again first");
        }
        drop(line);
        assert_eq!(heard.iter().collect::<Vec<_>>(), [40, 1, 1000]);
    }

    #[test]
    fn a_hidden_program_that_is_shown_is_connected_to_anew() {
        let (address, heard, long) = one_light(2);
        let (mut line, hidden) = (None, AtomicBool::new(false));
        learn(address, unseen, &mut line, &hidden, long, true);
        let [direct, colour] = writes();
        // Not for every message: it isn't time to look yet.
        talk(address, &yes, 1, &mut line, &send(Vec::new(), false), true, &hidden).unwrap();
        line.as_mut().unwrap().looks_again_at = Instant::now();
        let error = talk(address, &yes, 1, &mut line, &send(colour.clone(), false), true, &hidden).unwrap_err();
        assert_eq!(error.code, code::NOT_ALLOWED);
        assert!(line.is_none(), "and with it everything the guard learned");
        assert!(hidden.load(Ordering::Relaxed), "no colour is drawn before there is a new connection");

        talk(address, &yes, 1, &mut line, &question(true), true, &hidden).unwrap();
        assert!(!hidden.load(Ordering::Relaxed));
        talk(address, &yes, 1, &mut line, &send(direct, false), true, &hidden).expect_err("the old list is gone");
        learn(address, yes, &mut line, &hidden, long, false);
        talk(address, &yes, 1, &mut line, &send(colour, false), true, &hidden).unwrap();
        drop(line);
        assert_eq!(heard.iter().collect::<Vec<_>>(), [40, 1, 0, 40, 1, 1050]);
    }

    #[test]
    fn a_hidden_program_that_turns_out_wrong_gets_nothing_more() {
        let (address, heard, long) = one_light(1);
        let (mut line, hidden) = (None, AtomicBool::new(false));
        learn(address, unseen, &mut line, &hidden, long, true);
        line.as_mut().unwrap().looks_again_at = Instant::now();
        let wrong = |_: SocketAddr| Err::<(Program, Again), _>(No::Because("Another one.".into()));
        // A question about the list, which a hidden program would still get.
        let error = talk(address, &wrong, 1, &mut line, &send(packet(0, &[]), false), true, &hidden).unwrap_err();
        assert_eq!(error.message, "Another one.");
        assert!(line.is_none());
        assert_eq!(heard.iter().collect::<Vec<_>>(), [40, 1]);
    }

    #[test]
    fn a_list_that_changed_is_heard_before_a_colour_goes_out() {
        let (listener, address) = pretend();
        let (mut line, hidden) = (None, AtomicBool::new(false));
        talk(address, &yes, 1, &mut line, &question(true), true, &hidden).unwrap();
        let mut theirs = listener.accept().unwrap().0;
        let mut got = [0; 16];
        theirs.read_exact(&mut got).unwrap();
        let mut say = |bytes: &[u8], line: &Option<Line>| {
            theirs.write_all(bytes).unwrap();
            // Until all of it is there.
            let open = &line.as_ref().unwrap().open;
            while open.peek(&mut vec![0; bytes.len()]).unwrap() < bytes.len() {}
        };
        let [direct, colour] = writes();

        // Something else is waiting. A refusal keeps it for the next answer.
        let news = packet(150, &[7; 8]);
        say(&news, &line);
        let error = talk(address, &yes, 1, &mut line, &send(direct.clone(), false), true, &hidden).unwrap_err();
        assert_eq!(error.code, code::NOT_ALLOWED);
        let next = talk(address, &yes, 1, &mut line, &send(Vec::new(), false), true, &hidden).unwrap();
        assert_eq!(next.received.0, news);

        // The list changed: the colours stay here, and the plugin reads why.
        let changed = packet(100, &[]);
        say(&[&changed[..], &news].concat(), &line);
        let answer = talk(address, &yes, 1, &mut line, &send(colour, false), true, &hidden).unwrap();
        assert_eq!(answer.received.0, [&changed[..], &news].concat());
        talk(address, &yes, 1, &mut line, &send(direct, false), true, &hidden).expect_err("nothing is known any more");

        // A question still goes out, and what was waiting comes back first.
        say(&changed, &line);
        let answer = talk(address, &yes, 1, &mut line, &question(false), true, &hidden).unwrap();
        assert_eq!(answer.received.0, changed);
        // More than fits into one answer comes in several.
        let long = packet(150, &vec![7; HexBytes::MOST]);
        say(&long, &line);
        let first = talk(address, &yes, 1, &mut line, &question(false), true, &hidden).unwrap().received.0;
        let second = talk(address, &yes, 1, &mut line, &send(Vec::new(), false), true, &hidden).unwrap().received.0;
        assert_eq!((first.len(), [first, second].concat()), (HexBytes::MOST, long));

        drop(line);
        let mut heard = Vec::new();
        theirs.read_to_end(&mut heard).unwrap();
        assert_eq!(heard, question(false).message.0.repeat(2), "two questions, and nothing that changes a light");
    }

    #[test]
    fn a_no_before_means_no_connection() {
        let (listener, address) = pretend();
        listener.set_nonblocking(true).unwrap();
        let (mut line, hidden) = (None, AtomicBool::new(true));
        for (no, code, words) in [
            (No::Nobody, code::OFFLINE, "OpenRGB isn't running on this PC."),
            (No::Because("Do this.".into()), code::NOT_ALLOWED, "Do this."),
        ] {
            let check = |_: SocketAddr| Err::<(Program, Again), _>(no.clone());
            let error = talk(address, &check, 1, &mut line, &question(true), false, &hidden).unwrap_err();
            assert_eq!((error.code, error.message.as_str()), (code, words));
        }
        assert!(line.is_none());
        assert!(!hidden.load(Ordering::Relaxed), "a wrong one isn't called hidden");
        assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn a_no_afterwards_drops_the_connection_before_anything_is_sent() {
        let (listener, address) = pretend();
        let (mut line, hidden) = (None, AtomicBool::new(false));
        let check = |_: SocketAddr| {
            let again: Again = Box::new(|_: SocketAddr| Err(No::Because("Another one.".into())));
            Ok::<_, No>((Program::Hidden, again))
        };
        let error = talk(address, &check, 1, &mut line, &question(true), false, &hidden).unwrap_err();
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
            let again: Again = Box::new(move |ours: SocketAddr| {
                tell.send(ours).unwrap();
                Ok(())
            });
            Ok::<_, No>((Program::Proven, again))
        };
        let (mut line, hidden) = (None, AtomicBool::new(false));
        for (fresh, after) in [(true, 1), (false, 1), (true, 2)] {
            talk(address, &check, 1, &mut line, &question(fresh), false, &hidden).unwrap();
            assert_eq!(looks.get(), after);
        }
        for ours in [told.recv().unwrap(), told.recv().unwrap()] {
            assert_eq!(listener.accept().unwrap().1, ours, "the second look gets our end");
        }
    }

    #[test]
    fn colours_for_a_device_nobody_told_about_are_refused() {
        let (_listener, address) = pretend();
        let (mut line, hidden) = (None, AtomicBool::new(false));
        talk(address, &yes, 1, &mut line, &question(true), true, &hidden).unwrap();
        // "Take our colours from now on", for the first device.
        let mut message = question(false);
        message.message.0[8..12].copy_from_slice(&1100u32.to_le_bytes());
        let error = talk(address, &yes, 1, &mut line, &message, true, &hidden).unwrap_err();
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
