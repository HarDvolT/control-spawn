//! The HTTPS connection to the router.
//!
//! The router signs its own certificate, so the usual check can't pass. This connection accepts a
//! certificate nobody vouches for, but only here, only for the router, and only the same one each
//! time: the first certificate is remembered, and a different one stops the connection before
//! anything is sent.

use std::fmt;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use native_tls::{TlsConnector, TlsStream};
use sha2::{Digest, Sha256};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, TcpConnector, Transport as Socket,
    TransportAdapter,
};
use ureq::{Agent, Error};

use crate::client::Transport;
use crate::error::RouterError;
use crate::protocol::request::Request;

const TIMEOUT: Duration = Duration::from_secs(4);
/// Real replies are a few kilobytes.
const LONGEST_REPLY: u64 = 1024 * 1024;

/// SHA-256 of the router's certificate.
pub type Fingerprint = [u8; 32];

pub struct HttpsTransport {
    agent: Agent,
    url: String,
    certificate: Arc<Mutex<Certificate>>,
}

#[derive(Debug, Default)]
struct Certificate {
    expected: Option<Fingerprint>,
    changed: bool,
}

impl HttpsTransport {
    /// `address` is a host name or an IPv4 address, with `:port` if needed. `expected` is the
    /// fingerprint saved from an earlier run. Without one, the first certificate is trusted.
    pub fn new(address: &str, expected: Option<Fingerprint>) -> Result<Self, RouterError> {
        let host = host_of(address)?;
        let tls = TlsConnector::builder()
            // Safe only because `RouterTls` compares the certificate itself, before sending.
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true)
            .use_sni(host.parse::<IpAddr>().is_err())
            .build()
            .map_err(|_| RouterError::Unreachable("no secure connection possible on this PC"))?;
        let certificate = Arc::new(Mutex::new(Certificate { expected, changed: false }));
        let config = Agent::config_builder()
            .https_only(true)
            // The router is on the home network. A proxy or another address must never see a login.
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build();
        let connector = ().chain(TcpConnector::default()).chain(RouterTls { tls, certificate: certificate.clone() });
        Ok(Self {
            agent: Agent::with_parts(config, connector, DefaultResolver::default()),
            url: format!("https://{address}/cgi-bin/http.cgi"),
            certificate,
        })
    }

    /// The certificate in use, to save and pass to [`Self::new`] next time. It isn't a secret.
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        lock(&self.certificate).expected
    }
}

impl Transport for HttpsTransport {
    fn send(&mut self, request: &Request) -> Result<Vec<u8>, RouterError> {
        lock(&self.certificate).changed = false;
        let result = self
            .agent
            .post(&self.url)
            .content_type("application/json; charset=utf-8")
            .send(request.to_json().as_slice());
        let mut response = result.map_err(|error| {
            if lock(&self.certificate).changed { RouterError::CertificateChanged } else { unreachable(&error) }
        })?;
        if !response.status().is_success() {
            return Err(RouterError::HttpStatus(response.status().as_u16()));
        }
        response.body_mut().with_config().limit(LONGEST_REPLY).read_to_vec().map_err(|error| unreachable(&error))
    }
}

/// Fixed words only: ureq's own text can hold the address.
fn unreachable(error: &Error) -> RouterError {
    RouterError::Unreachable(match error {
        Error::Timeout(_) => "no answer in time",
        Error::HostNotFound => "address not found",
        Error::BodyExceedsLimit(_) => "the reply was too long",
        Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => "connection refused",
        Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => "no answer in time",
        Error::Other(e) if e.is::<native_tls::Error>() => "the secure connection failed",
        _ => "the connection failed",
    })
}

/// Refuses anything but a plain host, because the text becomes part of a web address.
fn host_of(address: &str) -> Result<&str, RouterError> {
    let (host, port) = match address.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (address, None),
    };
    let label_ok = |label: &str| {
        !label.is_empty()
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let port_ok = port
        .is_none_or(|port| port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port != 0));
    if host.len() <= 253 && host.split('.').all(label_ok) && port_ok {
        Ok(host)
    } else {
        Err(RouterError::InvalidAddress)
    }
}

fn lock(certificate: &Mutex<Certificate>) -> MutexGuard<'_, Certificate> {
    certificate.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds TLS to a plain connection and checks the certificate.
struct RouterTls {
    tls: TlsConnector,
    certificate: Arc<Mutex<Certificate>>,
}

impl RouterTls {
    fn check(&self, stream: &TlsStream<TransportAdapter>) -> Result<(), Error> {
        let shown = stream.peer_certificate().map_err(tls_error)?.ok_or(Error::ConnectionFailed)?;
        let shown: Fingerprint = Sha256::digest(shown.to_der().map_err(tls_error)?).into();
        let mut certificate = lock(&self.certificate);
        if *certificate.expected.get_or_insert(shown) == shown {
            Ok(())
        } else {
            certificate.changed = true;
            Err(Error::ConnectionFailed)
        }
    }
}

impl<In: Socket> Connector<In> for RouterTls {
    type Out = TlsSocket;

    fn connect(&self, details: &ConnectionDetails, chained: Option<In>) -> Result<Option<TlsSocket>, Error> {
        let Some(tcp) = chained else { return Err(Error::ConnectionFailed) };
        let host = details.uri.host().ok_or(Error::HostNotFound)?;
        let mut adapter = TransportAdapter::new(Box::new(tcp) as Box<dyn Socket>, details.current_time.clone());
        adapter.set_timeout(details.timeout);
        let stream = self.tls.connect(host, adapter).map_err(|error| match error {
            native_tls::HandshakeError::Failure(error) => tls_error(error),
            native_tls::HandshakeError::WouldBlock(_) => Error::ConnectionFailed,
        })?;
        self.check(&stream)?;
        let buffers = LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size());
        Ok(Some(TlsSocket { stream, buffers }))
    }
}

fn tls_error(error: native_tls::Error) -> Error {
    Error::Other(Box::new(error))
}

struct TlsSocket {
    stream: TlsStream<TransportAdapter>,
    buffers: LazyBuffers,
}

impl Socket for TlsSocket {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        self.stream.get_mut().set_timeout(timeout);
        self.stream.write_all(&self.buffers.output()[..amount])?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        self.stream.get_mut().set_timeout(timeout);
        let amount = self.stream.read(self.buffers.input_append_buf())?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

impl fmt::Debug for RouterTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RouterTls")
    }
}

impl fmt::Debug for TlsSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsSocket")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_addresses_are_accepted() {
        for good in ["192.0.2.1", "router.example", "router.example:8443", "localhost"] {
            assert!(host_of(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            " ",
            "https://192.0.2.1",
            "192.0.2.1/x",
            "me@192.0.2.1",
            "a b",
            "a?b",
            "a#b",
            "a\\b",
            "-a",
            "a..b",
            "a:",
            "a:0",
            "a:70000",
            "a:+80",
            "a:1:2",
            "[2001:db8::1]",
        ] {
            assert_eq!(host_of(bad), Err(RouterError::InvalidAddress), "{bad}");
        }
    }
}
