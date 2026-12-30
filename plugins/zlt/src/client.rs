//! Login and session rules. The router allows one login at a time, so a session is reused for as
//! long as the router accepts it.

use zeroize::Zeroizing;

use crate::error::RouterError;
use crate::protocol::devices::{self, ConnectedDevice};
use crate::protocol::reply;
use crate::protocol::request::{Request, hex};
use crate::protocol::status::{self, Status};
use crate::protocol::value::{Reply, is_false};

/// Sends one message and returns the raw reply. Tests use a fake, so they need no router.
pub trait Transport {
    fn send(&mut self, request: &Request) -> Result<Vec<u8>, RouterError>;
}

pub struct RouterClient<T> {
    transport: T,
    username: String,
    password: Zeroizing<String>,
    session: String,
}

impl<T: Transport> RouterClient<T> {
    pub fn new(transport: T, password: Zeroizing<String>) -> Result<Self, RouterError> {
        if password.is_empty() {
            return Err(RouterError::EmptyPassword);
        }
        Ok(Self { transport, username: "admin".to_owned(), password, session: String::new() })
    }

    /// Starts with the session of the last run. The router keeps that one alive for a while, and
    /// a second login could be refused in the meantime.
    pub fn with_session(mut self, session: String) -> Self {
        self.session = session;
        self
    }

    /// The session to keep for the next run. Treat it like a password. Empty when there is none.
    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn login(&mut self) -> Result<(), RouterError> {
        let token = reply::token(&self.call(&Request::GetToken)?)?;
        let request = Request::login(&self.username, &self.password, &token);
        self.session = match reply::login(&self.call(&request)?)? {
            Some(session) => session,
            None => random_session()?,
        };
        Ok(())
    }

    /// Reads the signal. Logs in first, or again, when needed.
    pub fn status(&mut self) -> Result<Status, RouterError> {
        if self.session.is_empty() {
            self.login()?;
        }
        let mut data = self.read_signal()?;
        if reply::session_lost(&data) {
            self.session.clear();
            self.login()?;
            data = self.read_signal()?;
            if reply::session_lost(&data) {
                self.session.clear();
                return Err(RouterError::SessionRejected);
            }
        }
        if is_false(&data, "success") {
            return Err(RouterError::Router(reply::message(&data)));
        }
        Ok(status::from_signal(&data))
    }

    /// Reads the connected devices, or `None` when there is no valid session. Never logs in, so it
    /// can't fight [`Self::status`] for the router's single login.
    pub fn devices(&mut self) -> Result<Option<Vec<ConnectedDevice>>, RouterError> {
        if self.session.is_empty() {
            return Ok(None);
        }
        let data = self.call(&Request::Devices { session: self.session.clone() })?;
        if reply::session_lost(&data) || is_false(&data, "success") {
            return Ok(None);
        }
        Ok(devices::parse(&data))
    }

    fn read_signal(&mut self) -> Result<Reply, RouterError> {
        self.call(&Request::Signal { session: self.session.clone() })
    }

    fn call(&mut self, request: &Request) -> Result<Reply, RouterError> {
        reply::parse(&self.transport.send(request)?)
    }
}

/// Used when the router accepts a login but names no session: 64 random hex digits.
fn random_session() -> Result<String, RouterError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| RouterError::NoRandomness)?;
    Ok(hex(&bytes))
}
