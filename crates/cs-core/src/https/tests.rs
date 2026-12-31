//! Against a pretend server on this PC. Nothing here asks the internet.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;

use super::*;

/// Far longer than anything here takes, also on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

/// Serves one connection with `answer`, which gets the request's head. Says where it listens.
fn server(answer: impl FnOnce(String, BufReader<TcpStream>) + Send + 'static) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        stream.set_write_timeout(Some(PATIENCE)).unwrap();
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut head).unwrap() > 0);
        }
        answer(head.to_ascii_lowercase(), reader);
    });
    at
}

fn respond(reader: &mut BufReader<TcpStream>, status: &str, headers: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {status}\r\n{headers}content-length: {}\r\n\r\n", body.len());
    // The client may have gone already.
    let _ = reader.get_mut().write_all(head.as_bytes()).and_then(|()| reader.get_mut().write_all(body));
}

fn pretend(at: SocketAddr) -> Https {
    let mut https = Https::new().unwrap();
    https.pretend = Some(at);
    https
}

/// The bytes that moved, and how it ended.
fn finish(https: &mut Https, id: u64) -> (u64, Event) {
    let mut moved = 0;
    loop {
        match https.wait(PATIENCE).expect("no news") {
            (of, Event::Moved(bytes)) if of == id => moved += bytes,
            (of, end) if of == id => return (moved, end),
            _ => {}
        }
    }
}

fn ask(at: SocketAddr, ask: Ask) -> (u64, Event) {
    let mut https = pretend(at);
    https.start(1, 0, ask).unwrap();
    finish(&mut https, 1)
}

#[test]
fn a_download_asks_plainly_and_counts_what_comes() {
    let (tell, told) = mpsc::channel();
    let at = server(move |head, mut reader| {
        respond(&mut reader, "200 OK", "", &[7; 100_000]);
        tell.send(head).unwrap();
    });
    assert_eq!(ask(at, Ask::Download(100_000)), (100_000, Event::Done));
    let head = told.recv_timeout(PATIENCE).unwrap();
    assert!(head.starts_with("get /__down?bytes=100000 http/1.1\r\n"), "{head}");
    for header in ["user-agent", "cookie", "referer", "accept-encoding", "authorization"] {
        assert!(!head.contains(&format!("\r\n{header}:")), "{head}");
    }
}

#[test]
fn an_upload_sends_as_much_as_it_says() {
    let (tell, told) = mpsc::channel();
    let at = server(move |head, mut reader| {
        let mut body = vec![0; 300_000];
        reader.read_exact(&mut body).unwrap();
        respond(&mut reader, "200 OK", "", b"ok");
        tell.send((head, body)).unwrap();
    });
    assert_eq!(ask(at, Ask::Upload(300_000)), (300_000, Event::Done));
    let (head, body) = told.recv_timeout(PATIENCE).unwrap();
    assert!(head.starts_with("post /__up http/1.1\r\n"), "{head}");
    assert!(head.contains("\r\ncontent-length: 300000\r\n"), "{head}");
    // Not one byte over and over.
    assert!(body.windows(8).any(|w| w != &body[..8]));
}

#[test]
fn a_redirect_is_not_followed() {
    let elsewhere = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let location = format!("location: http://{}/\r\n", elsewhere.local_addr().unwrap());
    let at = server(move |_, mut reader| respond(&mut reader, "302 Found", &location, b""));
    assert_eq!(ask(at, Ask::Download(10)), (0, Event::Failed(NetError::Redirected)));
    assert!(elsewhere.accept().is_err(), "nobody came");
}

#[test]
fn another_status_is_no_success() {
    let at = server(|_, mut reader| respond(&mut reader, "403 Forbidden", "", b"no"));
    assert_eq!(ask(at, Ask::Download(10)), (0, Event::Failed(NetError::Status(403))));
}

#[test]
fn an_answer_longer_than_asked_is_left_unread() {
    let at = server(|_, mut reader| {
        let head = b"HTTP/1.1 200 OK\r\ncontent-length: 1000000000\r\n\r\n";
        let stream = reader.get_mut();
        let _ = stream.write_all(head);
        while stream.write_all(&[0; 4096]).is_ok() {}
    });
    let (moved, end) = ask(at, Ask::Download(1000));
    assert_eq!(end, Event::Done);
    // Past what was asked, so the test sees it, and by one piece at most.
    assert!(moved > 1000 && moved < 2_000_000, "{moved}");
}

#[test]
fn a_long_answer_to_an_upload_is_refused() {
    let at = server(|_, mut reader| {
        let mut body = [0; 10];
        reader.read_exact(&mut body).unwrap();
        respond(&mut reader, "200 OK", "", &[0; 100_000]);
    });
    assert_eq!(ask(at, Ask::Upload(10)), (10, Event::Failed(NetError::Broken)));
}

#[test]
fn nobody_there_is_no_connection() {
    let at = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap();
    assert_eq!(ask(at, Ask::Download(0)), (0, Event::Failed(NetError::Unreachable)));
}

#[test]
fn stopping_ends_a_download() {
    let (tell, told) = mpsc::channel();
    let at = server(move |_, mut reader| {
        let stream = reader.get_mut();
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1000000000\r\n\r\n");
        while stream.write_all(&[0; 4096]).is_ok() {}
        tell.send(()).unwrap();
    });
    let mut https = pretend(at);
    https.start(1, 0, Ask::Download(1_000_000_000)).unwrap();
    assert!(matches!(https.wait(PATIENCE), Some((1, Event::Moved(_)))));
    https.stop_all();
    // The server can't write any more: the connection is closed. A write that only waits would time out later.
    told.recv_timeout(PATIENCE / 2).unwrap();
}

#[test]
fn stopping_ends_an_upload() {
    const ALL: u64 = 100_000_000;
    let (go, going) = mpsc::channel::<()>();
    let (tell, told) = mpsc::channel();
    let at = server(move |_, mut reader| {
        going.recv_timeout(PATIENCE).unwrap();
        let mut arrived = 0;
        let mut room = [0; 4096];
        while let Ok(n @ 1..) = reader.read(&mut room) {
            arrived += n as u64;
        }
        tell.send(arrived).unwrap();
    });
    let mut https = pretend(at);
    https.start(1, 0, Ask::Upload(ALL)).unwrap();
    assert!(matches!(https.wait(PATIENCE), Some((1, Event::Moved(_)))));
    https.stop_all();
    go.send(()).unwrap();
    let arrived = told.recv_timeout(PATIENCE / 2).unwrap();
    assert!(arrived < ALL, "{arrived}");
}

#[test]
fn outside_tests_it_asks_the_one_address_over_https() {
    let https = Https::new().unwrap();
    for ask in [Ask::Download(0), Ask::Upload(5)] {
        assert_eq!(https.url(ask), ask.url());
        assert!(https.url(ask).starts_with("https://speed.cloudflare.com/"));
    }
}
