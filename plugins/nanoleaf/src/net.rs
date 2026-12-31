//! The only part that opens a connection: where the panels may be, and how one message gets there.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use tokio::task::spawn_blocking;
use ureq::Agent;

use crate::{CONTENT_TYPE, DEFAULT_PORT, MAX_REPLY, Method, ReplyError, Request};

/// For the whole of one message, from connecting to the last byte of the answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(4);

/// What the user typed, if it is an address on the home network. Names are refused: a name can lead anywhere, and
/// somewhere else tomorrow. This PC itself counts only in tests.
pub(crate) fn address(typed: &str, this_pc_too: bool) -> Option<SocketAddrV4> {
    let typed = typed.trim();
    // People copy it from a browser.
    let typed = typed.strip_prefix("http://").or_else(|| typed.strip_prefix("https://")).unwrap_or(typed);
    let typed = typed.split('/').next().unwrap_or_default();
    let with_port = typed.parse::<SocketAddrV4>().ok();
    let address = with_port.or_else(|| typed.parse::<Ipv4Addr>().ok().map(|ip| SocketAddrV4::new(ip, DEFAULT_PORT)))?;
    let ip = address.ip();
    let at_home = ip.is_private() || ip.is_link_local() || (this_pc_too && ip.is_loopback());
    (at_home && address.port() != 0).then_some(address)
}

/// Why a message got nowhere. Holds nothing of the address or the answer, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Failed {
    #[error("there was no answer")]
    NoAnswer,
    #[error("the panels didn't say which white tones they take")]
    NoRange,
    #[error(transparent)]
    Reply(#[from] ReplyError),
}

/// The way to one set of panels.
pub(crate) struct Line {
    agent: Agent,
    at: SocketAddrV4,
}

impl Line {
    pub(crate) fn new(at: SocketAddrV4) -> Self {
        let config = Agent::config_builder()
            // The token is part of the address. No proxy and no other address may ever see it.
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            // Each message gets a connection of its own, so an old one that died can't fail a change.
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .timeout_global(Some(ANSWER_WITHIN))
            .build();
        Self { agent: Agent::new_with_config(config), at }
    }

    /// Sends it once. Nothing here tries again.
    pub(crate) async fn ask<A: Send + 'static>(&self, request: Request<A>) -> Result<A, Failed> {
        let (agent, at) = (self.agent.clone(), self.at);
        // It waits for the network in the old way, so it gets a thread of its own.
        spawn_blocking(move || exchange(&agent, at, &request)).await.unwrap_or(Err(Failed::NoAnswer))
    }
}

fn exchange<A>(agent: &Agent, at: SocketAddrV4, request: &Request<A>) -> Result<A, Failed> {
    // It holds the token. ureq's own error words may hold it too, so they are never passed on.
    let url = format!("http://{at}{}", request.address().reveal());
    let sent = match request.method() {
        Method::Get => agent.get(url.as_str()).call(),
        Method::Post => agent.post(url.as_str()).send_empty(),
        Method::Put => agent.put(url.as_str()).content_type(CONTENT_TYPE).send(request.body()),
    };
    let mut response = sent.map_err(|_| Failed::NoAnswer)?;
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(MAX_REPLY as u64).read_to_vec().map_err(|error| match error {
        ureq::Error::BodyExceedsLimit(_) => Failed::Reply(ReplyError::TooLong),
        _ => Failed::NoAnswer,
    })?;
    Ok(request.read(status, &body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_on_the_home_network_are_taken() {
        for (typed, wanted) in [
            ("192.168.1.20", "192.168.1.20:16021"),
            (" http://10.0.0.7:8000/ ", "10.0.0.7:8000"),
            ("https://172.16.4.4/api", "172.16.4.4:16021"),
            ("169.254.3.3", "169.254.3.3:16021"),
        ] {
            assert_eq!(address(typed, false).map(|at| at.to_string()).as_deref(), Some(wanted), "{typed}");
        }
        for bad in [
            "",
            "203.0.113.5",
            "172.32.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "panels.local",
            "[fd00::1]:16021",
            "192.168.1.20:0",
            "192.168.1.20:70000",
            "user@192.168.1.20",
            "192.168.1.20 x",
        ] {
            assert_eq!(address(bad, false), None, "{bad}");
        }
        assert!(address("127.0.0.1:5000", true).is_some());
        assert_eq!(address("203.0.113.5", true), None);
    }
}
