//! When to ask the router for what: the signal every 2 seconds, the device list every minute.
//! The caller does the waiting and says what time it is, so this is easy to test.

use std::time::{Duration, Instant};

use crate::client::{RouterClient, Transport};
use crate::error::RouterError;
use crate::protocol::devices::ConnectedDevice;
use crate::protocol::status::Status;

const SIGNAL_EVERY: Duration = Duration::from_secs(2);
const DEVICES_EVERY: Duration = Duration::from_secs(60);
const REFUSED_FIRST_WAIT: Duration = Duration::from_secs(30);
const REFUSED_LONGEST_WAIT: Duration = Duration::from_secs(600);

pub struct Poller<T> {
    client: RouterClient<T>,
    devices_due: Option<Instant>,
    refused_wait: Duration,
}

#[derive(Debug)]
pub struct Update {
    pub status: Result<Status, RouterError>,
    /// A fresh list, or `None` when there is nothing new. Keep showing the last one then.
    pub devices: Option<Vec<ConnectedDevice>>,
    /// Wait this long, counted from the start of this poll, before the next one.
    pub next: Duration,
}

impl<T: Transport> Poller<T> {
    /// Make a new one when the address or the password changes. That also ends a long wait.
    pub fn new(client: RouterClient<T>) -> Self {
        Self { client, devices_due: None, refused_wait: REFUSED_FIRST_WAIT }
    }

    pub fn client(&self) -> &RouterClient<T> {
        &self.client
    }

    pub fn poll(&mut self, now: Instant) -> Update {
        let status = self.client.status();
        let mut next = SIGNAL_EVERY;
        let mut devices = None;
        match &status {
            Ok(_) => {
                self.refused_wait = REFUSED_FIRST_WAIT;
                if self.devices_due.is_none_or(|due| now >= due) {
                    self.devices_due = Some(now + DEVICES_EVERY);
                    // A failed list must not hide a signal that was read fine.
                    devices = self.client.devices().ok().flatten();
                }
            }
            // The same wrong password every 2 seconds could make the router lock the login.
            Err(RouterError::LoginRefused(_)) => {
                next = self.refused_wait;
                self.refused_wait = (self.refused_wait * 2).min(REFUSED_LONGEST_WAIT);
            }
            Err(_) => {}
        }
        Update { status, devices, next }
    }
}
