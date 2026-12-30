//! One lamp: keeps its connection, and does what [`Lamp`] decides.

use std::net::SocketAddr;
use std::time::Duration;

use cs_device_protocols::yeelight::{Do, Event, Lamp};
use cs_plugin_sdk::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until, timeout};

const CONNECT_WITHIN: Duration = Duration::from_secs(5);
const SEND_WITHIN: Duration = Duration::from_secs(5);
const WHY_OFFLINE: &str = "No answer. Is it switched on at the wall, and is LAN Control on in the Yeelight app?";

/// The plugin's side of a lamp's task. The task ends when this is dropped.
pub struct Bulb {
    /// It moves when the router gives the lamp a new address.
    pub address: watch::Sender<SocketAddr>,
    wishes: mpsc::Sender<LightSet>,
    /// None until the first try.
    online: watch::Receiver<Option<bool>>,
}

impl Bulb {
    pub fn start(host: Host, id: String, address: SocketAddr) -> Self {
        let (address, at) = watch::channel(address);
        let (wishes, to_do) = mpsc::channel(8);
        let (tell, online) = watch::channel(None);
        tokio::spawn(run(host, id, at, to_do, tell));
        Self { address, wishes, online }
    }

    pub fn is_offline(&self) -> bool {
        *self.online.borrow() == Some(false)
    }

    /// Done when the lamp's task has it. A lamp that is offline refuses: the wish would otherwise come true hours
    /// later, when somebody plugs the lamp in.
    pub async fn set(&self, set: LightSet) -> Result<()> {
        if self.is_offline() {
            return Err(Error::Offline);
        }
        self.wishes.send(set).await.map_err(|_| Error::Offline)
    }
}

async fn run(
    host: Host,
    id: String,
    mut address: watch::Receiver<SocketAddr>,
    mut wishes: mpsc::Receiver<LightSet>,
    online: watch::Sender<Option<bool>>,
) {
    let start = Instant::now();
    let (mut lamp, mut connection, mut chunk) = (Lamp::default(), None::<TcpStream>, [0; 4096]);
    loop {
        let (todo, mut events) = lamp.next(start.elapsed());
        match todo {
            Do::Connect => {
                let at = *address.borrow_and_update();
                match timeout(CONNECT_WITHIN, TcpStream::connect(at)).await {
                    Ok(Ok(stream)) => {
                        connection = Some(stream);
                        lamp.connected(start.elapsed());
                    }
                    _ => events.extend(lamp.lost(start.elapsed())),
                }
            }
            Do::Send(line) => {
                let sent = match &mut connection {
                    Some(stream) => matches!(timeout(SEND_WITHIN, stream.write_all(&line)).await, Ok(Ok(()))),
                    None => false,
                };
                if !sent {
                    connection = None;
                    events.extend(lamp.lost(start.elapsed()));
                }
            }
            Do::Close => connection = None,
            // We wait for the connection above, so this can't happen. If it does, start over instead of spinning.
            Do::WaitForConnection => events.extend(lamp.lost(start.elapsed())),
            Do::WaitUntil(moment) => tokio::select! {
                () = sleep_until(start + moment) => {}
                got = read(&mut connection, &mut chunk) => match got {
                    Some(n) => events.extend(lamp.received(&chunk[..n], start.elapsed())),
                    None => {
                        connection = None;
                        events.extend(lamp.lost(start.elapsed()));
                    }
                },
                wish = wishes.recv() => match wish {
                    Some(set) => lamp.set(&set),
                    None => return,
                },
            },
        }
        for event in events {
            match event {
                Event::Online => {
                    online.send_replace(Some(true));
                    host.online(&id).await;
                }
                Event::Offline => {
                    online.send_replace(Some(false));
                    host.offline(&id, WHY_OFFLINE).await;
                }
                Event::Shows(state) => host.shows(&id, &state).await,
                Event::Refused { method, why } => host.log(LogLevel::Warning, format!("{id} refused {method}: {why}")).await,
            }
        }
    }
}

/// None when the lamp closed the connection. Without a connection there is nothing to read, ever.
async fn read(connection: &mut Option<TcpStream>, chunk: &mut [u8]) -> Option<usize> {
    match connection {
        Some(stream) => stream.read(chunk).await.ok().filter(|n| *n > 0),
        None => std::future::pending().await,
    }
}
