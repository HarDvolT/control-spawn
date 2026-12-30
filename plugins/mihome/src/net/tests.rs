//! Real sockets, but only inside this PC, against a pretend device.

use std::thread;

use super::*;
use crate::lamp::{Brightness, Change, Lamp};
use crate::pretend::{LAMP, Pretend, id, token};

const HOME: Ipv4Addr = Ipv4Addr::LOCALHOST;

/// Answers `count` packets and then goes away.
fn pretend_lamp(count: usize) -> (u16, thread::JoinHandle<Pretend>) {
    let socket = UdpSocket::bind((HOME, 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    let device = thread::spawn(move || {
        let (mut lamp, started, mut buffer) = (Pretend::new(LAMP, &[]), Instant::now(), [0; 2048]);
        socket.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        for _ in 0..count {
            let (length, from) = socket.recv_from(&mut buffer).unwrap();
            for (_, answer) in lamp.hears(&buffer[..length], started.elapsed()) {
                socket.send_to(&answer, from).unwrap();
            }
        }
        lamp
    });
    (port, device)
}

#[test]
fn a_change_goes_over_a_real_socket() {
    let (port, device) = pretend_lamp(4);
    let mut lamp = Lamp::new(id(123), token());
    lamp.set(Change { brightness: Some(Brightness::new(40).unwrap()), ..Change::default() });
    let mut connection = Connection::at(SocketAddrV4::new(HOME, port));
    let mut events = vec![];
    while !device.is_finished() {
        events.extend(connection.step(&mut lamp, Duration::from_millis(50)).unwrap());
    }
    assert_eq!(device.join().unwrap().bright, 40);
    assert!(events.contains(&Event::Status(Status::Online)));
    assert!(events.iter().any(|e| matches!(e, Event::Shows(_))));
}

#[test]
fn nobody_there_is_offline_and_does_not_keep_the_processor_busy() {
    // A port that was just free, so the system answers "nobody listens there".
    let port = UdpSocket::bind((HOME, 0)).unwrap().local_addr().unwrap().port();
    let (mut lamp, mut connection) = (Lamp::new(id(123), token()), Connection::at(SocketAddrV4::new(HOME, port)));
    let (started, mut steps) = (Instant::now(), 0);
    loop {
        steps += 1;
        let events = connection.step(&mut lamp, Duration::from_secs(1)).unwrap();
        if events.iter().any(|e| matches!(e, Event::Status(Status::Offline(_)))) {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20));
    }
    assert!(started.elapsed() >= Duration::from_secs(5), "three tries of two seconds");
    assert!(steps < 50, "{steps}");
}

#[test]
fn a_search_finds_a_device() {
    let (port, device) = pretend_lamp(1);
    let found = search_at(&[HOME], port, Duration::from_millis(500)).unwrap();
    device.join().unwrap();
    assert_eq!(found, [Found { device: id(123), address: HOME }]);
}
