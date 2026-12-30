//! Yeelight lamps with "LAN Control" switched on.

mod bulb;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use cs_device_protocols::yeelight::{Found, SEARCH, SEARCH_ADDRESS, read_reply};
use cs_plugin_sdk::prelude::*;
use tokio::net::UdpSocket;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep, timeout_at};

use bulb::Bulb;

/// Wi-Fi drops such messages now and then, so we ask three times.
const ASK_TIMES: u32 = 3;
const ASK_EVERY: Duration = Duration::from_secs(1);
/// While a lamp is missing. It may have a new address, or it was plugged in after the PC started.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// Nobody owns this many lamps, and any device on the network can pretend to be one.
const MOST: usize = 64;

pub struct Yeelight {
    search: String,
    bulbs: Arc<Mutex<HashMap<String, Bulb>>>,
}

impl Default for Yeelight {
    fn default() -> Self {
        Self::searching(SEARCH_ADDRESS)
    }
}

impl Plugin for Yeelight {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn start(&mut self, host: &Host, _: &Settings) -> Result<()> {
        let (host, search, bulbs) = (host.clone(), self.search.clone(), Arc::downgrade(&self.bulbs));
        tokio::spawn(async move {
            loop {
                sleep(LOOK_AGAIN).await;
                let Some(bulbs) = bulbs.upgrade() else { return };
                let missing = {
                    let known = bulbs.lock().await;
                    known.is_empty() || known.values().any(Bulb::is_offline)
                };
                // No network now is no news: the lamps already show as offline.
                if missing {
                    let _ = look(&search, &bulbs, &host).await;
                }
            }
        });
        Ok(())
    }

    async fn discover(&mut self, host: &Host) -> Result<()> {
        look(&self.search, &self.bulbs, host).await
    }

    async fn light(&mut self, _: &Host, device: &str, set: LightSet) -> Result<()> {
        self.bulbs.lock().await.get(device).ok_or(Error::Offline)?.set(set).await
    }
}

impl Yeelight {
    /// Looks for lamps at another address than the usual one. For tests.
    pub fn searching(address: impl Into<String>) -> Self {
        Self { search: address.into(), bulbs: Arc::default() }
    }
}

async fn look(search: &str, bulbs: &Mutex<HashMap<String, Bulb>>, host: &Host) -> Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    let mut reply = [0; 4096];
    for _ in 0..ASK_TIMES {
        socket.send_to(SEARCH.as_bytes(), search).await?;
        let until = Instant::now() + ASK_EVERY;
        while let Ok(got) = timeout_at(until, socket.recv_from(&mut reply)).await {
            // Windows reports here that some earlier message found nobody. That isn't the end of the search.
            let Ok((length, from)) = got else { continue };
            if let Ok(found) = read_reply(&reply[..length], from.ip()) {
                meet(found, bulbs, host).await?;
            }
        }
    }
    Ok(())
}

async fn meet(found: Found, bulbs: &Mutex<HashMap<String, Bulb>>, host: &Host) -> Result<()> {
    let mut bulbs = bulbs.lock().await;
    if let Some(known) = bulbs.get(&found.id) {
        known.address.send_if_modified(|at: &mut SocketAddr| std::mem::replace(at, found.address) != found.address);
        return Ok(());
    }
    if bulbs.len() >= MOST {
        return Ok(());
    }
    host.add(Device::light(&found.id, "Yeelight lamp").model(found.model)).await?;
    let bulb = Bulb::start(host.clone(), found.id.clone(), found.address);
    bulbs.insert(found.id, bulb);
    Ok(())
}
