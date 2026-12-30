//! The real HTTPS code against a pretend router on this computer, with a certificate made on the
//! spot. The real router is not involved.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use controlspawn_zlt::client::{RouterClient, Transport};
use controlspawn_zlt::error::RouterError;
use controlspawn_zlt::net::HttpsTransport;
use controlspawn_zlt::protocol::request::Request;
use native_tls::{Identity, TlsAcceptor};
use serde_json::{Value, json};

/// Starts a server that answers each connection with `answer(body)`. Gives back its address and
/// the bodies it received.
fn serve(answer: impl Fn(&Value) -> String + Send + 'static) -> (String, Receiver<Value>) {
    let made = rcgen::generate_simple_self_signed(vec!["router.example".to_owned()]).unwrap();
    let identity =
        Identity::from_pkcs8(made.cert.pem().as_bytes(), made.signing_key.serialize_pem().as_bytes()).unwrap();
    let acceptor = TlsAcceptor::new(identity).unwrap();
    let listener = TcpListener::bind(("localhost", 0)).unwrap();
    let address = format!("localhost:{}", listener.local_addr().unwrap().port());
    let (sender, received) = channel();
    thread::spawn(move || {
        for tcp in listener.incoming() {
            // A client that hangs up during the handshake is part of one test.
            let Ok(tls) = acceptor.accept(tcp.unwrap()) else { continue };
            let mut stream = BufReader::new(tls);
            let (mut line, mut length) = (String::new(), 0);
            while stream.read_line(&mut line).unwrap_or(0) > 2 {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            if length == 0 || stream.read_exact(&mut body).is_err() {
                continue;
            }
            let body: Value = serde_json::from_slice(&body).unwrap();
            let reply = answer(&body);
            let _ = sender.send(body);
            let _ = stream.get_mut().write_all(reply.as_bytes());
            let _ = stream.get_mut().shutdown();
        }
    });
    (address, received)
}

fn http(status: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

#[test]
fn full_login_and_reading_over_https() {
    let (address, received) = serve(|body| {
        let reply = if body["method"] == "POST" {
            json!({"success": true, "sessionId": "example-session"})
        } else if body["sessionId"] == "example-session" {
            json!({"success": true, "RSRP_5G": "-95", "SINR_5G": "6", "signal_lvl": "3"})
        } else {
            json!({"token": "example-token"})
        };
        http("200 OK", &format!("junk{reply}"))
    });
    let transport = HttpsTransport::new(&address, None).unwrap();
    let mut client = RouterClient::new(transport, "made-up".to_owned().into()).unwrap();
    let status = client.status().unwrap();
    assert_eq!((status.summary.bars, status.summary.score), (3, Some(49)));
    assert!(client.transport().fingerprint().is_some());

    let sent: Vec<Value> = received.try_iter().collect();
    assert_eq!(sent.len(), 3);
    assert!(!sent.iter().any(|body| body.to_string().contains("made-up")), "the password itself is never sent");
}

#[test]
fn another_certificate_stops_before_anything_is_sent() {
    let (first, _received) = serve(|_| http("200 OK", "{}"));
    let mut transport = HttpsTransport::new(&first, None).unwrap();
    transport.send(&Request::GetToken).unwrap();
    let remembered = transport.fingerprint();

    // The same router again: fine.
    HttpsTransport::new(&first, remembered).unwrap().send(&Request::GetToken).unwrap();

    // Something else with its own certificate: stopped.
    let (other, received) = serve(|_| http("200 OK", "{}"));
    let mut transport = HttpsTransport::new(&other, remembered).unwrap();
    assert_eq!(transport.send(&Request::GetToken), Err(RouterError::CertificateChanged));
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(transport.fingerprint(), remembered);
}

#[test]
fn http_errors_and_redirects_are_errors() {
    let (address, _received) = serve(|_| http("500 Oops", ""));
    let mut transport = HttpsTransport::new(&address, None).unwrap();
    assert_eq!(transport.send(&Request::GetToken), Err(RouterError::HttpStatus(500)));

    let (target, received) = serve(|_| http("200 OK", "{}"));
    let (address, _received) = serve(move |_| {
        format!("HTTP/1.1 307 Moved\r\nLocation: https://{target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    });
    let mut transport = HttpsTransport::new(&address, None).unwrap();
    assert_eq!(transport.send(&Request::GetToken), Err(RouterError::HttpStatus(307)));
    assert!(received.recv_timeout(Duration::from_millis(300)).is_err(), "the redirect was followed");
}

#[test]
fn huge_replies_are_refused() {
    let (address, _received) = serve(|_| http("200 OK", &"x".repeat(2 * 1024 * 1024)));
    let mut transport = HttpsTransport::new(&address, None).unwrap();
    assert_eq!(transport.send(&Request::GetToken), Err(RouterError::Unreachable("the reply was too long")));
}

#[test]
fn silent_router_times_out_after_4_seconds() {
    let (address, _received) = serve(|_| {
        thread::sleep(Duration::from_secs(8));
        String::new()
    });
    let started = Instant::now();
    let mut transport = HttpsTransport::new(&address, None).unwrap();
    assert_eq!(transport.send(&Request::GetToken), Err(RouterError::Unreachable("no answer in time")));
    let took = started.elapsed();
    assert!(took >= Duration::from_secs(3) && took < Duration::from_secs(7), "{took:?}");
}

#[test]
fn nobody_there() {
    let port = TcpListener::bind(("localhost", 0)).unwrap().local_addr().unwrap().port();
    let mut transport = HttpsTransport::new(&format!("localhost:{port}"), None).unwrap();
    assert!(matches!(transport.send(&Request::GetToken), Err(RouterError::Unreachable(_))));
}
