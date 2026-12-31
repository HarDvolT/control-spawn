//! The core's end of the guardian's pipe. The core asks and shows, and the guardian decides.
//!
//! [`Fans`] is the only way in, and nothing that comes from a plugin holds one. [`Link`] keeps the connection, looks at
//! the fans once a second, and keeps trying while there is no guardian.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use cs_ipc::guardian::{FanGroup, FanMode, PROTOCOL_VERSION, SetMode, method};
use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::{Message, RpcError, code};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

const LOOK: Duration = Duration::from_secs(1);
const AGAIN: Duration = Duration::from_secs(2);
/// Longer than the guardian takes to give up on its own fan thread.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
const ASKS: usize = 8;

/// The answer to `fans.get`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    /// Such as `driving` or `notVerified`. Text, so a newer guardian can say more.
    pub state: String,
    pub failsafe: bool,
    pub restart_needed: bool,
    pub earlier_speeds: bool,
    pub guard_keeps_failing: bool,
    /// The confirmed headers. The others are the BIOS's, and the pump is always at 100%.
    pub headers: Vec<Header>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Header {
    pub header: u8,
    pub group: Option<FanGroup>,
    /// None: its curve can't be read, so it runs at full speed.
    pub mode: Option<FanMode>,
}

/// How to reach the guardian's pipe.
pub trait Connect {
    type Pipe: AsyncRead + AsyncWrite + Send + Unpin;
    /// An error when there is no guardian, or what answers isn't it.
    fn connect(&mut self) -> impl Future<Output = io::Result<Self::Pipe>> + Send;
}

type Asked = (SetMode, oneshot::Sender<Result<(), RpcError>>);

#[derive(Debug, Clone)]
pub struct Fans {
    asks: mpsc::Sender<Asked>,
    picture: watch::Receiver<Option<Arc<Picture>>>,
}

fn gone() -> RpcError {
    RpcError::new(code::INTERNAL, "The guardian isn't running.")
}

impl Fans {
    /// Asks the guardian. It checks the cause and everything else itself.
    pub async fn set_mode(&self, ask: SetMode) -> Result<(), RpcError> {
        let (answer, answered) = oneshot::channel();
        self.asks.try_send((ask, answer)).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => RpcError::new(code::INTERNAL, "The guardian is busy."),
            mpsc::error::TrySendError::Closed(_) => gone(),
        })?;
        answered.await.map_err(|_| gone())?
    }

    /// What the guardian last showed. None while there is no guardian.
    pub fn picture(&self) -> watch::Receiver<Option<Arc<Picture>>> {
        self.picture.clone()
    }
}

#[derive(Debug)]
pub struct Link {
    asks: mpsc::Receiver<Asked>,
    picture: watch::Sender<Option<Arc<Picture>>>,
}

/// The connection to run, and the handle to ask through.
pub fn link() -> (Link, Fans) {
    let (ask, asks) = mpsc::channel(ASKS);
    let (picture, shown) = watch::channel(None);
    (Link { asks, picture }, Fans { asks: ask, picture: shown })
}

impl Link {
    /// Until every [`Fans`] is dropped.
    pub async fn run(mut self, mut guardian: impl Connect) {
        loop {
            if let Ok(pipe) = guardian.connect().await
                && self.talk(pipe).await.is_ok()
            {
                return;
            }
            self.picture.send_replace(None);
            let wait = sleep(AGAIN);
            tokio::pin!(wait);
            loop {
                tokio::select! {
                    () = &mut wait => break,
                    asked = self.asks.recv() => match asked {
                        // At once: a change that happens much later would surprise.
                        Some((_, answer)) => _ = answer.send(Err(gone())),
                        None => return,
                    },
                }
            }
        }
    }

    /// One connection. Ok when nobody is left to ask, an error when the connection is no good.
    async fn talk(&mut self, pipe: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<()> {
        let mut talk = Talk { pipe, decoder: LineDecoder::default(), chunk: vec![0; 4096], last: 0 };
        let hello = json!({ "protocol": PROTOCOL_VERSION, "version": env!("CARGO_PKG_VERSION") });
        talk.ask(method::HELLO, hello).await?.map_err(io::Error::other)?;
        let mut look = interval(LOOK);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = look.tick() => {
                    let picture = match talk.ask(method::FANS_GET, json!({})).await? {
                        Ok(shown) => Some(Arc::new(serde_json::from_value::<Picture>(shown)?)),
                        Err(_) => None,
                    };
                    self.picture.send_if_modified(|old| {
                        let news = *old != picture;
                        *old = picture;
                        news
                    });
                }
                asked = self.asks.recv() => {
                    let Some((ask, answer)) = asked else { return Ok(()) };
                    // Whoever asked has stopped waiting.
                    if answer.is_closed() {
                        continue;
                    }
                    match talk.ask(method::FANS_SET_MODE, serde_json::to_value(&ask)?).await {
                        Ok(result) => _ = answer.send(result.map(drop)),
                        Err(error) => {
                            let _ = answer.send(Err(gone()));
                            return Err(error);
                        }
                    }
                    look.reset_immediately();
                }
            }
        }
    }
}

struct Talk<P> {
    pipe: P,
    decoder: LineDecoder,
    chunk: Vec<u8>,
    last: u64,
}

impl<P: AsyncRead + AsyncWrite + Unpin> Talk<P> {
    /// One request and its answer. The outer error ends the connection, the inner one is the guardian saying no.
    async fn ask(&mut self, method: &str, params: Value) -> io::Result<Result<Value, RpcError>> {
        self.last += 1;
        let request = Message::Request { id: self.last, method: method.into(), params };
        let line = line::encode(&request).map_err(io::Error::other)?;
        timeout(ANSWERS_WITHIN, async {
            self.pipe.write_all(&line).await?;
            loop {
                while let Some(line) = self.decoder.next_line().map_err(io::Error::other)? {
                    match Message::parse(&line).map_err(io::Error::other)? {
                        Message::Reply { id, result } if id == self.last => return Ok(result),
                        // Nothing else is sent yet.
                        _ => {}
                    }
                }
                match self.pipe.read(&mut self.chunk).await? {
                    0 => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                    n => self.decoder.push(&self.chunk[..n]),
                }
            }
        })
        .await?
    }
}

/// The real pipe. What made it has to be the guardian's service: any program can make a pipe with a name that is free.
#[cfg(windows)]
pub struct GuardianPipe {
    pub name: String,
    /// The number of the running guardian service's process.
    pub guardian: Box<dyn FnMut() -> Option<u32> + Send>,
}

#[cfg(windows)]
impl Connect for GuardianPipe {
    type Pipe = tokio::net::windows::named_pipe::NamedPipeClient;

    async fn connect(&mut self) -> io::Result<Self::Pipe> {
        // Not Tokio's client, which asks for a right the guardian's pipe doesn't give. The guardian may see who we are,
        // and not act as us.
        let pipe = cs_win::open_pipe(&self.name)?;
        if (self.guardian)() != Some(cs_win::server_process(&pipe)?) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "that pipe isn't the guardian's"));
        }
        Ok(pipe)
    }
}
