//! Reads the router every few seconds with what the user typed in. It never changes anything on it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use cs_plugin_sdk::prelude::{CapabilityKind, Device, HealthState, Host, Network, Plugin, Result, Settings};
use tokio::sync::watch;
use tokio::task::{JoinHandle, spawn_blocking};
use zeroize::Zeroizing;

use crate::client::RouterClient;
use crate::error::RouterError;
use crate::net::{Fingerprint, HttpsTransport};
use crate::poll::Poller;
use crate::protocol::request::hex;
use crate::protocol::signal::Summary;

/// There is one for each home.
const ROUTER: &str = "router";
/// Often enough for a page that shows the signal, and little work for the router.
const ASKS_EVERY: Duration = Duration::from_secs(5);
/// Somebody else is signed in. Asking again and again could throw them out.
const TAKEN_WAIT: Duration = Duration::from_secs(60);
/// The router lets in one at a time. When we have to sign in again and again, another program throws us out, and we
/// it. So we are the one who stops.
const MOST_LOGINS: usize = 3;
const LOGINS_WITHIN: Duration = Duration::from_secs(10 * 60);
const FIGHT_WAIT: Duration = Duration::from_secs(30 * 60);
const TAKEN: &str = "Something else is signed in to the router, and it lets in one at a time. Turn the router off in \
                     today's app, or close its web page.";

pub struct Zlt {
    asks_every: Duration,
    /// The address, and a new value each time the user presses Save.
    typed: watch::Sender<String>,
    watch: Option<JoinHandle<()>>,
}

impl Default for Zlt {
    fn default() -> Self {
        Self::asking_every(ASKS_EVERY)
    }
}

impl Zlt {
    /// How often to read the router. For tests.
    pub fn asking_every(asks_every: Duration) -> Self {
        Self { asks_every, typed: watch::Sender::default(), watch: None }
    }
}

impl Plugin for Zlt {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Network];

    async fn start(&mut self, _host: &Host, settings: &Settings) -> Result<()> {
        self.typed.send_replace(address(settings));
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        // It doesn't cut a wait short: that is there so the router doesn't lock the login.
        if self.watch.as_ref().is_none_or(JoinHandle::is_finished) {
            self.watch = Some(tokio::spawn(watch(host.clone(), self.typed.subscribe(), self.asks_every)));
        }
        Ok(())
    }

    async fn settings_changed(&mut self, _host: &Host, settings: &Settings) {
        self.typed.send_replace(address(settings));
    }

    async fn stop(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.abort();
        }
    }
}

/// People copy it from the browser.
fn address(settings: &Settings) -> String {
    let typed = settings.get("address").and_then(|v| v.as_str()).unwrap_or_default().trim();
    let host = typed.strip_prefix("https://").or_else(|| typed.strip_prefix("http://")).unwrap_or(typed);
    host.split('/').next().unwrap_or_default().to_owned()
}

/// Goes on for as long as the plugin runs. Each round is one address and one password.
async fn watch(host: Host, mut typed: watch::Receiver<String>, asks_every: Duration) {
    // Pressing Save after the certificate changed means: yes, that is my router. It counts for the same address only.
    let mut refused_at = None;
    let mut told = false;
    loop {
        let address = typed.borrow_and_update().clone();
        let trust_new = refused_at.take().is_some_and(|at| at == address);
        let password = Zeroizing::new(host.secret("password").await.ok().flatten().unwrap_or_default());
        if address.is_empty() || password.is_empty() {
            if told {
                host.health(ROUTER, HealthState::NeedsSetup, Some("Type in its address and password.")).await;
            }
        } else {
            if !told {
                let device = Device::new(ROUTER, "5G router", Zlt::CAPABILITIES).model("ZLT X17M");
                told = host.add(device).await.is_ok();
            }
            let mut reads = Reads { host: &host, address: &address, asks_every };
            let wrong = tokio::select! {
                wrong = reads.go(password, trust_new) => wrong,
                changed = typed.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    continue;
                }
            };
            if let Some(error) = wrong {
                let (state, why) = words(&error);
                host.health(ROUTER, state, Some(&why)).await;
                refused_at = (error == RouterError::CertificateChanged).then_some(address);
            }
        }
        // Only the user can go on from here.
        if typed.changed().await.is_err() {
            return;
        }
    }
}

struct Reads<'a> {
    host: &'a Host,
    address: &'a str,
    asks_every: Duration,
}

impl Reads<'_> {
    /// Reads until something is wrong that only the user can change.
    async fn go(&mut self, password: Zeroizing<String>, trust_new: bool) -> Option<RouterError> {
        let known = if trust_new { None } else { self.saved("certificate").await.and_then(|text| fingerprint(&text)) };
        let mut session = self.saved("session").await.unwrap_or_default();
        let client = HttpsTransport::new(self.address, known).and_then(|line| RouterClient::new(line, password));
        let mut poller = match client {
            Ok(client) => Poller::new(client.with_session(session.clone())),
            Err(error) => return Some(error),
        };
        let mut certificate = known;
        let mut shown = None;
        let mut devices = None;
        let mut logins = VecDeque::new();
        loop {
            let started = Instant::now();
            // It waits for the network in the old way, so it gets a thread of its own.
            let read = spawn_blocking(move || {
                let update = poller.poll(started);
                (poller, update)
            });
            let Ok((back, update)) = read.await else { return Some(RouterError::UnexpectedReply) };
            poller = back;
            let seen = poller.client().transport().fingerprint();
            if seen != certificate {
                certificate = seen;
                self.save("certificate", &seen.map(|print| hex(&print)).unwrap_or_default()).await;
            }
            if poller.client().session() != session {
                session = poller.client().session().to_owned();
                self.save("session", &session).await;
                if !session.is_empty() {
                    logins.push_back(started);
                }
            }
            while logins.front().is_some_and(|at| started.duration_since(*at) > LOGINS_WITHIN) {
                logins.pop_front();
            }
            devices = update.devices.map(|list| u16::try_from(list.len()).unwrap_or(u16::MAX)).or(devices);
            let mut wait = update.next.max(self.asks_every);
            let now = match &update.status {
                _ if logins.len() > MOST_LOGINS => {
                    logins.clear();
                    wait = FIGHT_WAIT;
                    Err((HealthState::Offline, TAKEN.to_owned()))
                }
                Ok(status) => Ok(network(&status.summary, devices)),
                Err(RouterError::CertificateChanged) => return Some(RouterError::CertificateChanged),
                Err(error) => {
                    if matches!(error, RouterError::LoggedInElsewhere | RouterError::SessionRejected) {
                        wait = TAKEN_WAIT;
                    }
                    Err(words(error))
                }
            };
            if shown.as_ref() != Some(&now) {
                match &now {
                    Ok(network) => {
                        self.host.network(ROUTER, network).await;
                        self.host.online(ROUTER).await;
                    }
                    Err((state, why)) => self.host.health(ROUTER, *state, Some(why)).await,
                }
                shown = Some(now);
            }
            tokio::time::sleep(wait.saturating_sub(started.elapsed())).await;
        }
    }

    /// Both are only good for the address they came from.
    async fn saved(&self, name: &str) -> Option<String> {
        let text = self.host.secret(name).await.ok().flatten()?;
        text.split_once(' ').filter(|(address, _)| *address == self.address).map(|(_, rest)| rest.to_owned())
    }

    /// If it can't be saved, the next start signs in again. The app has already said why in its answer to the user.
    async fn save(&self, name: &str, text: &str) {
        let text = if text.is_empty() { String::new() } else { format!("{} {text}", self.address) };
        let _ = self.host.set_secret(name, &text).await;
    }
}

fn fingerprint(text: &str) -> Option<Fingerprint> {
    let mut print = Fingerprint::default();
    if text.len() != 2 * print.len() || !text.is_ascii() {
        return None;
    }
    for (i, byte) in print.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(print)
}

fn network(summary: &Summary, devices: Option<u16>) -> Network {
    let connected = summary.network != "No service";
    let parts = [&summary.network, &summary.band];
    let parts: Vec<&str> = parts.into_iter().map(|part| part.trim()).filter(|part| !part.is_empty()).collect();
    let name: String = parts.join(", ").chars().filter(|c| !c.is_control()).take(40).collect();
    let name = Some(name).filter(|name| connected && !name.is_empty());
    // A score above 100 or a sixth bar would be a mistake of ours. Then nothing is shown rather than something wrong.
    let mut network = Network::new(Some(connected), name, summary.score, Some(summary.bars)).unwrap_or_default();
    network.devices = devices;
    network
}

/// For the user.
fn words(error: &RouterError) -> (HealthState, String) {
    use HealthState::{NeedsSetup, Offline};
    let (state, words) = match error {
        RouterError::InvalidAddress => (NeedsSetup, "That address can't be right. It looks like 192.168.0.1."),
        RouterError::EmptyPassword => (NeedsSetup, "Type in its password."),
        RouterError::LoginRefused(_) => {
            (NeedsSetup, "The router refused the password. Check it before you try again: too many wrong ones can lock it.")
        }
        RouterError::CertificateChanged => (
            NeedsSetup,
            "This isn't the router we know: it shows another certificate, so nothing was sent to it. If your router is \
             new or was just updated, press Set up and then Save to trust it.",
        ),
        RouterError::LoggedInElsewhere | RouterError::SessionRejected => (Offline, TAKEN),
        RouterError::Unreachable(_) | RouterError::HttpStatus(_) => {
            (Offline, "The router doesn't answer. Check its address, and that this PC is on its network.")
        }
        RouterError::NotJson | RouterError::UnexpectedReply | RouterError::NoToken => {
            (Offline, "It answers, but not like a ZLT X17M. Is that the right address?")
        }
        RouterError::Router(_) | RouterError::NoRandomness => (Offline, "The router can't be read right now."),
    };
    (state, words.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_address_from_the_browser_works() {
        for (typed, wanted) in [
            (" https://192.0.2.1/index.html ", "192.0.2.1"),
            ("http://router.example", "router.example"),
            ("192.0.2.1:8443", "192.0.2.1:8443"),
            ("", ""),
        ] {
            assert_eq!(address(json!({ "address": typed }).as_object().unwrap()), wanted);
        }
        assert_eq!(address(&Settings::default()), "");
    }

    #[test]
    fn a_fingerprint_reads_back() {
        let print: Fingerprint = std::array::from_fn(|i| i as u8 * 7);
        assert_eq!(fingerprint(&hex(&print)), Some(print));
        for bad in ["", "ab", &"g".repeat(64), &"é".repeat(32)] {
            assert_eq!(fingerprint(bad), None);
        }
    }
}
