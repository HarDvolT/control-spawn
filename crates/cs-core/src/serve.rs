//! One connection of the window, from hello to its end.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use cs_ipc::core::{Ask, LONGEST_SNAPSHOT, PROTOCOL_VERSION, SNAPSHOT, Snapshot};
use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::{self, Message, RpcError};
use cs_plugin_host::RateLimit;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};

use crate::core::Door;

const HELLO_WITHIN: Duration = Duration::from_secs(5);
/// A window that takes nothing for this long is stuck, and its connection is worth more to another one.
const TAKES_WITHIN: Duration = Duration::from_secs(10);
/// Dragging a slider sends one for each picture on the screen.
const REQUESTS_PER_SECOND: u32 = 250;

pub async fn serve<S: AsyncRead + AsyncWrite + Unpin>(pipe: S, door: Door) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(pipe);
    let mut lines = Lines { decoder: LineDecoder::default(), chunk: vec![0; 4096] };
    let start = Instant::now();
    let hello = timeout(HELLO_WITHIN, lines.next(&mut reader)).await??;
    let Some(hello) = hello else { return Ok(()) };
    let (id, answer) = greet(&hello);
    let welcome = answer.is_ok();
    write(&mut writer, &Message::Reply { id, result: answer }).await?;
    if !welcome {
        return Ok(());
    }
    let mut snapshots = door.snapshots();
    let mut limit = RateLimit::new(REQUESTS_PER_SECOND);
    let first = snapshots.borrow_and_update().clone();
    tell(&mut writer, &first).await?;
    // Answers that wait for a plugin. Waiting for them here would hold up the news and every other request.
    let mut later = JoinSet::new();
    // Kept while this window shows the ping. It goes with the connection, however that ends.
    let mut _looking = None;
    loop {
        // Both can be dropped halfway without losing anything: the decoder keeps the bytes it has.
        tokio::select! {
            Some(Ok((id, result))) = later.join_next() => write(&mut writer, &Message::Reply { id, result }).await?,
            line = lines.next(&mut reader) => {
                let Some(line) = line? else { return Ok(()) };
                let reply = match Message::parse(&line) {
                    Ok(Message::Request { id, method, params }) => {
                        let ask = limit.allow(start.elapsed()).and_then(|()| Ask::from_request(&method, params));
                        let result = match ask {
                            Ok(ask @ (Ask::SwitchOff(_) | Ask::StartSpeedTest { .. })) => {
                                let door = door.clone();
                                later.spawn(async move { (id, door.reply(ask).await) });
                                continue;
                            }
                            Ok(Ask::ShowInternet { shows }) => {
                                _looking = shows.then(|| door.look());
                                Ok(json!({}))
                            }
                            Ok(ask) => door.reply(ask).await,
                            Err(error) => Err(error),
                        };
                        Message::Reply { id, result }
                    }
                    // The window has nothing else to say.
                    Ok(_) => continue,
                    Err(bad) => return Err(io::Error::other(bad)),
                };
                write(&mut writer, &reply).await?;
            }
            changed = snapshots.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                let news = snapshots.borrow_and_update().clone();
                tell(&mut writer, &news).await?;
            }
        }
    }
}

/// Something that isn't a hello gets an answer too, so that whoever writes a client sees why it is cut off.
fn greet(line: &str) -> (u64, Result<Value, RpcError>) {
    match Message::parse(line) {
        Ok(Message::Request { id, method, params }) => {
            let answer = match Ask::from_request(&method, params) {
                Ok(Ask::Hello { protocol: PROTOCOL_VERSION }) => {
                    Ok(json!({ "protocol": PROTOCOL_VERSION, "version": env!("CARGO_PKG_VERSION") }))
                }
                Ok(Ask::Hello { .. }) => {
                    Err(RpcError::new(rpc::code::INVALID_REQUEST, "The window and the core are from different versions."))
                }
                Ok(_) => Err(RpcError::new(rpc::code::INVALID_REQUEST, "Say hello first.")),
                Err(error) => Err(error),
            };
            (id, answer)
        }
        Ok(_) => (0, Err(RpcError::new(rpc::code::INVALID_REQUEST, "Say hello first."))),
        Err(bad) => (0, Err(bad.to_error())),
    }
}

struct Lines {
    decoder: LineDecoder,
    chunk: Vec<u8>,
}

impl Lines {
    /// None when the window has closed the pipe.
    async fn next(&mut self, reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<String>> {
        loop {
            if let Some(line) = self.decoder.next_line().map_err(io::Error::other)? {
                return Ok(Some(line));
            }
            match reader.read(&mut self.chunk).await {
                Ok(0) => return Ok(None),
                Ok(n) => self.decoder.push(&self.chunk[..n]),
                // How Windows says that the other end is closed.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(None),
                Err(error) => return Err(error),
            }
        }
    }
}

async fn tell(writer: &mut (impl AsyncWrite + Unpin), snapshot: &Arc<Snapshot>) -> io::Result<()> {
    let params = serde_json::to_value(&**snapshot)?;
    write(writer, &Message::Notification { method: SNAPSHOT.into(), params }).await
}

async fn write(writer: &mut (impl AsyncWrite + Unpin), message: &Message) -> io::Result<()> {
    let line = line::encode_up_to(message, LONGEST_SNAPSHOT).map_err(io::Error::other)?;
    timeout(TAKES_WITHIN, writer.write_all(&line)).await?
}
