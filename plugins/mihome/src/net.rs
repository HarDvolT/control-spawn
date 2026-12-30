//! The sockets. This is the only part that touches the network or a clock.
//!
//! ```no_run
//! # use std::time::Duration;
//! # use mihome::{Token, lamp::Lamp, net};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let token_from_the_safe = "";
//! let found = net::search(&[])?.into_iter().next().ok_or("no device answered")?;
//! let mut lamp = Lamp::new(found.device, Token::from_hex(token_from_the_safe)?);
//! let mut connection = net::Connection::new(found.address);
//! while let Some(events) = connection.step(&mut lamp, Duration::from_millis(100)) {
//!     // Look at the events, and call lamp.set(...) for a change.
//! }
//! # Ok(())
//! # }
//! ```

use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use crate::packet::hello;
use crate::search::{Found, PORT, read_answers, targets};
use crate::{Device, Do, Event, Moment, Status};

const SEARCH_FOR: Duration = Duration::from_millis(1500);
/// So that a network that is down doesn't keep the processor busy.
const REST_AFTER_ERROR: Duration = Duration::from_millis(50);

/// The way to one device.
#[derive(Debug)]
pub struct Connection {
    address: SocketAddr,
    socket: Option<UdpSocket>,
    /// Get a new socket for the next packet: this PC's own address may have changed.
    renew: bool,
    started: Instant,
    buffer: Vec<u8>,
}

impl Connection {
    /// Opens nothing yet.
    pub fn new(address: Ipv4Addr) -> Self {
        Self::at(SocketAddrV4::new(address, PORT))
    }

    /// The same at another port, for a pretend device.
    pub(crate) fn at(address: SocketAddrV4) -> Self {
        Self { address: address.into(), socket: None, renew: false, started: Instant::now(), buffer: vec![0; 65_536] }
    }

    /// For when the router gave the device another address. Then call `look_now` on the device.
    pub fn move_to(&mut self, address: Ipv4Addr) {
        self.address.set_ip(address.into());
        self.socket = None;
    }

    /// Does what the device needs now, then waits for a packet, but never longer than `at_most`. Returns what happened,
    /// or None when there is nothing left to do with this device.
    pub fn step<D: Device>(&mut self, device: &mut D, at_most: Duration) -> Option<Vec<Event<D::State>>> {
        let mut all = vec![];
        loop {
            let (todo, events) = device.next(self.now());
            self.renew |= events.iter().any(|e| matches!(e, Event::Status(Status::Offline(_))));
            all.extend(events);
            match todo {
                Do::Finished => return if all.is_empty() { None } else { Some(all) },
                // A packet that can't go out is the same as a device that doesn't answer.
                Do::Send(packet) => self.send(&packet),
                Do::WaitUntil(_) if !all.is_empty() => return Some(all),
                Do::WaitUntil(at) => {
                    let wait = at.saturating_sub(self.now()).min(at_most);
                    if let Some(length) = self.receive(wait) {
                        all = device.received(&self.buffer[..length], self.now());
                    }
                    return Some(all);
                }
            }
        }
    }

    fn now(&self) -> Moment {
        self.started.elapsed()
    }

    fn send(&mut self, packet: &[u8]) {
        if std::mem::take(&mut self.renew) {
            self.socket = None;
        }
        if self.socket.is_none() {
            // Connected, so the system only lets packets from this address through.
            let open = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|s| s.connect(self.address).map(|()| s));
            self.socket = open.ok();
        }
        if let Some(Err(error)) = self.socket.as_ref().map(|s| s.send(packet))
            && !is_only_news(&error)
        {
            self.socket = None;
        }
    }

    fn receive(&mut self, wait: Duration) -> Option<usize> {
        let Some(socket) = &self.socket else {
            std::thread::sleep(wait);
            return None;
        };
        match receive_within(socket, &mut self.buffer, wait) {
            Ok(got) => got.map(|(length, _)| length),
            Err(error) => {
                if !is_only_news(&error) {
                    self.socket = None;
                }
                std::thread::sleep(wait.min(REST_AFTER_ERROR));
                None
            }
        }
    }
}

/// Windows and Linux report "nobody listens there" on the next call. The socket is still fine.
fn is_only_news(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused | ErrorKind::Interrupted)
}

/// None when nothing came in time.
fn receive_within(socket: &UdpSocket, buffer: &mut [u8], wait: Duration) -> io::Result<Option<(usize, SocketAddr)>> {
    // Zero would mean "wait for ever".
    socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
    match socket.recv_from(buffer) {
        Ok(got) => Ok(Some(got)),
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Asks everybody on the home network who they are, and listens for 1.5 seconds. The addresses in `known` are asked
/// directly too, for networks that don't pass on a message to everybody.
pub fn search(known: &[Ipv4Addr]) -> io::Result<Vec<Found>> {
    search_at(&targets(&own_networks(), known), PORT, SEARCH_FOR)
}

fn own_networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|network| network.is_oper_up())
        .filter_map(|network| match network.addr {
            if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.netmask)),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect()
}

pub(crate) fn search_at(targets: &[Ipv4Addr], port: u16, listen: Duration) -> io::Result<Vec<Found>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    for target in targets {
        // One network that is down must not stop the search on the others.
        socket.send_to(&hello(), (*target, port)).ok();
    }
    let (end, mut buffer, mut answers) = (Instant::now() + listen, vec![0; 65_536], vec![]);
    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|left| !left.is_zero()) {
        match receive_within(&socket, &mut buffer, left) {
            Ok(Some((length, SocketAddr::V4(from)))) if from.port() == port => {
                answers.push((*from.ip(), buffer[..length].to_vec()));
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(left.min(REST_AFTER_ERROR)),
        }
    }
    Ok(read_answers(answers.iter().map(|(address, packet)| (*address, &packet[..]))))
}

#[cfg(test)]
mod tests;
