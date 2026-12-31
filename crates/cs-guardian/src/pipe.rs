//! The guardian's end of its pipe: one core at a time. It belongs on a small thread of its own, and the fan thread
//! never waits for it. See `docs/rust/core-and-plugins.md`, section 1.
//!
//! Nothing that comes in is trusted. A line that isn't a request ends the connection, and so does a first request that
//! isn't a good hello.

use std::io;
use std::time::Duration;

use cs_ipc::guardian::{PROTOCOL_VERSION, SetMode, method};
use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::{Message, RpcError, code};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, sleep_until, timeout};

use crate::PipeSide;

const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// The fan thread answers within a step. Longer, and it is stuck or the PC is asleep.
const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
/// A core that takes nothing for this long is stuck, and its place is worth more to a new one.
const TAKES_WITHIN: Duration = Duration::from_secs(10);
const LINES_PER_SECOND: u32 = 10;

/// The server end of the one instance of the pipe.
pub trait Pipe: AsyncRead + AsyncWrite + Unpin {
    /// Waits until somebody opens it, and gives the number of that process.
    fn connect(&mut self) -> impl Future<Output = io::Result<u32>>;
    /// Ends the connection. The same instance then waits again, so the name is never free for another program.
    fn disconnect(&mut self) -> io::Result<()>;
}

/// The `ControlSpawnCore` service, as Windows knows it.
pub trait CoreService {
    /// The number of its process, while it runs.
    fn process(&mut self) -> Option<u32>;
}

/// Serves the core, one connection after the other. Anybody else is hung up on unheard. Never returns.
pub async fn listen(mut pipe: impl Pipe, mut core: impl CoreService, guardian: PipeSide) {
    let mut pace = Pace::default();
    loop {
        // Also before a connection, or a program that comes and goes would spin this thread.
        pace.wait().await;
        if let Ok(client) = pipe.connect().await
            && core.process() == Some(client)
        {
            // However it ended, the next one starts afresh.
            let _ = serve(&mut pipe, &guardian, &mut pace).await;
        }
        // Fails when nobody is connected any more, which is what we want.
        let _ = pipe.disconnect();
    }
}

/// Ten a second. More isn't refused but left in the pipe, so a flood costs the sender its time and us nothing.
#[derive(Debug, Default)]
pub(crate) struct Pace {
    second: Option<Instant>,
    taken: u32,
}

impl Pace {
    async fn wait(&mut self) {
        let second = Duration::from_secs(1);
        match self.second {
            Some(start) if start.elapsed() < second => {
                if self.taken >= LINES_PER_SECOND {
                    sleep_until(start + second).await;
                    (self.second, self.taken) = (Some(Instant::now()), 0);
                }
            }
            _ => (self.second, self.taken) = (Some(Instant::now()), 0),
        }
        self.taken += 1;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    protocol: u32,
    /// The core's own version. Nothing depends on it.
    #[serde(rename = "version")]
    _version: String,
}

/// One connection, from hello to its end.
pub(crate) async fn serve(
    pipe: &mut (impl AsyncRead + AsyncWrite + Unpin),
    guardian: &PipeSide,
    pace: &mut Pace,
) -> io::Result<()> {
    let mut lines = Lines { decoder: LineDecoder::default(), chunk: vec![0; 4096] };
    // None until hello. Then whether this core may only look.
    let mut read_only = None;
    loop {
        let next = match read_only {
            None => timeout(HELLO_WITHIN, lines.next(pipe)).await??,
            Some(_) => lines.next(pipe).await?,
        };
        let Some(text) = next else { return Ok(()) };
        pace.wait().await;
        let Message::Request { id, method, params } = Message::parse(&text).map_err(io::Error::other)? else {
            return Err(io::Error::other("the core only sends requests"));
        };
        let result = match read_only {
            None => greet(&method, params).map(|theirs| {
                let other = theirs != PROTOCOL_VERSION;
                read_only = Some(other);
                json!({ "protocol": PROTOCOL_VERSION, "version": env!("CARGO_PKG_VERSION"), "readOnly": other })
            }),
            Some(read_only) => answer(&method, params, read_only, guardian).await,
        };
        let line = line::encode(&Message::Reply { id, result }).map_err(io::Error::other)?;
        timeout(TAKES_WITHIN, pipe.write_all(&line)).await??;
        if read_only.is_none() {
            return Ok(());
        }
    }
}

/// The protocol the core speaks.
fn greet(method: &str, params: Value) -> Result<u32, RpcError> {
    if method != method::HELLO {
        return Err(RpcError::new(code::INVALID_REQUEST, "Say hello first."));
    }
    read::<Hello>(params).map(|hello| hello.protocol)
}

async fn answer(method: &str, params: Value, read_only: bool, guardian: &PipeSide) -> Result<Value, RpcError> {
    let internal = |why: &str| RpcError::new(code::INTERNAL, why);
    match method {
        method::FANS_GET => {
            if params != json!({}) {
                return Err(RpcError::new(code::INVALID_PARAMS, "fans.get takes nothing."));
            }
            let picture = guardian.picture().ok_or_else(|| internal("The guardian is still starting."))?;
            serde_json::to_value(&*picture).map_err(|_| internal("The fans can't be shown."))
        }
        method::FANS_SET_MODE if read_only => {
            Err(RpcError::new(code::INVALID_REQUEST, "The core and the guardian are from different versions."))
        }
        method::FANS_SET_MODE => {
            let ask: SetMode = read(params)?;
            let done = json!({ "group": ask.group, "mode": ask.mode });
            let answered = guardian.set_mode(ask)?;
            match timeout(ANSWERS_WITHIN, answered).await {
                Ok(Ok(result)) => result.map(|()| done),
                _ => Err(internal("The guardian didn't answer in time.")),
            }
        }
        method::HELLO => Err(RpcError::new(code::INVALID_REQUEST, "Hello was said already.")),
        _ => Err(RpcError::new(code::METHOD_NOT_FOUND, "The guardian doesn't know that request.")),
    }
}

fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| RpcError::new(code::INVALID_PARAMS, error.to_string()))
}

struct Lines {
    decoder: LineDecoder,
    chunk: Vec<u8>,
}

impl Lines {
    /// None when the core has closed the pipe. May be dropped halfway: the decoder keeps what it has.
    async fn next(&mut self, pipe: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<String>> {
        loop {
            if let Some(line) = self.decoder.next_line().map_err(io::Error::other)? {
                return Ok(Some(line));
            }
            match pipe.read(&mut self.chunk).await {
                Ok(0) => return Ok(None),
                Ok(n) => self.decoder.push(&self.chunk[..n]),
                // How Windows says that the other end is closed.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(windows)]
impl Pipe for tokio::net::windows::named_pipe::NamedPipeServer {
    async fn connect(&mut self) -> io::Result<u32> {
        // The pipe's own `connect`, not this one.
        tokio::net::windows::named_pipe::NamedPipeServer::connect(self).await?;
        cs_win::client_process(self)
    }

    fn disconnect(&mut self) -> io::Result<()> {
        tokio::net::windows::named_pipe::NamedPipeServer::disconnect(self)
    }
}
