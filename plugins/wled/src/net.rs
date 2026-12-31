//! Sends one [`Request`] over plain HTTP. The only file that uses the network.

use std::net::SocketAddrV4;
use std::time::Duration;

use tokio::task::spawn_blocking;
use ureq::{Agent, Error};

use crate::{CONTENT_TYPE, MAX_REPLY, Method, ReplyError, Request};

const ANSWER_WITHIN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// The connection failed or broke. Nobody knows whether the message arrived.
    NoAnswer,
    Reply(ReplyError),
}

pub(crate) async fn send<A: Send + 'static>(to: SocketAddrV4, request: Request<A>) -> Result<A, Trouble> {
    // It waits for the network in the old way, so it gets a thread of its own.
    spawn_blocking(move || exchange(to, &request)).await.unwrap_or(Err(Trouble::NoAnswer))
}

fn exchange<A>(to: SocketAddrV4, request: &Request<A>) -> Result<A, Trouble> {
    let config = Agent::config_builder()
        // A proxy or a redirect would take the message out of the home.
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(ANSWER_WITHIN))
        .build();
    // A new one each time: nothing goes out on an old connection that broke, and so nothing is ever sent twice.
    let agent = Agent::new_with_config(config);
    let url = format!("http://{to}{}", request.path());
    let sent = match request.method() {
        Method::Get => agent.get(&url).call(),
        Method::Post => agent.post(&url).content_type(CONTENT_TYPE).send(request.body()),
    };
    let mut response = sent.map_err(|_| Trouble::NoAnswer)?;
    // One byte more than we take, so that `read` sees an answer that is too long.
    let body = response.body_mut().with_config().limit(MAX_REPLY as u64 + 1).read_to_vec().map_err(|error| match error {
        Error::BodyExceedsLimit(_) => Trouble::Reply(ReplyError::TooLong),
        _ => Trouble::NoAnswer,
    })?;
    match (response.status().as_u16(), request.read(&body)) {
        (200, read) => read.map_err(Trouble::Reply),
        (_, Err(ReplyError::Busy)) => Err(Trouble::Reply(ReplyError::Busy)),
        _ => Err(Trouble::Reply(ReplyError::NotWled)),
    }
}
