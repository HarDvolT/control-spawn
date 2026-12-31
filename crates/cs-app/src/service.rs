//! Listens to today's service on its app pipe, and keeps trying when it isn't there.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use cs_ipc::app::{Client, Command, FromService, Request};
use cs_ipc::line::{self, LineDecoder};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{sleep, timeout};

use crate::history::History;
use crate::state::State;

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    State(Box<State>),
    /// It was there and has stopped talking, or it never answered.
    Gone,
    /// It answers, and speaks another version.
    Differs,
}

/// The first push holds an hour of history, about half a megabyte.
const LONGEST_LINE: usize = 8 * 1024 * 1024;
/// It pushes once a second. After this long what it said counts as old.
const SILENCE: Duration = Duration::from_secs(5);
/// What the service answers a hello of another version, word for word as in `PipeServer.cs`.
const MISMATCH: &str = "Protocol version or client mismatch.";
const TRY_AGAIN: [Duration; 4] =
    [Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5)];

/// Runs until `tell` says there is nobody left to tell, by returning false.
pub async fn follow(mut tell: impl FnMut(News) -> bool) {
    let mut tries = 0;
    loop {
        let mut news = News::Gone;
        if let Ok(pipe) = open().await {
            let mut heard = false;
            let end = listen(pipe, |state| {
                heard = true;
                tell(News::State(Box::new(state)))
            })
            .await;
            match end {
                Ok(End::NobodyLeft) => return,
                Ok(End::Differs) => news = News::Differs,
                Ok(End::Closed) | Err(_) => {}
            }
            if heard {
                tries = 0;
            }
        }
        if !tell(news) {
            return;
        }
        sleep(TRY_AGAIN[tries.min(TRY_AGAIN.len() - 1)]).await;
        tries += 1;
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Closed,
    NobodyLeft,
    Differs,
}

/// One connection, from hello to its end.
pub async fn listen<S>(mut pipe: S, mut tell: impl FnMut(State) -> bool) -> io::Result<End>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // "Widget" and not "app": this window only looks.
    for request in [Request::hello(1, Client::Widget), Request::new(2, Command::Subscribe, None)] {
        pipe.write_all(&line::encode(&request).map_err(io::Error::other)?).await?;
    }
    let (mut lines, mut chunk) = (LineDecoder::with_limit(LONGEST_LINE), vec![0; 64 * 1024]);
    // Each connection starts with the whole history again.
    let mut history = Arc::<History>::default();
    loop {
        let got = timeout(SILENCE, pipe.read(&mut chunk)).await??;
        if got == 0 {
            return Ok(End::Closed);
        }
        lines.push(&chunk[..got]);
        while let Some(line) = lines.next_line().map_err(io::Error::other)? {
            match FromService::parse(&line) {
                Ok(FromService::State(state)) => {
                    let mut state: State = serde_json::from_value(state).map_err(io::Error::other)?;
                    let samples = std::mem::take(&mut state.samples);
                    Arc::make_mut(&mut history).take(&samples, state.history_is_delta, &state.timestamp);
                    state.history = history.clone();
                    if !tell(state) {
                        return Ok(End::NobodyLeft);
                    }
                }
                Ok(FromService::Response(answer)) if !answer.ok && answer.error.as_deref() == Some(MISMATCH) => {
                    return Ok(End::Differs);
                }
                Ok(FromService::Response(answer)) if !answer.ok => {
                    return Err(io::Error::other(answer.error.unwrap_or_else(|| "the service said no".into())));
                }
                // A newer service may say more than we know.
                Ok(FromService::Response(_)) | Err(_) => {}
            }
        }
    }
}

#[cfg(windows)]
async fn open() -> io::Result<impl AsyncRead + AsyncWrite + Unpin> {
    tokio::net::windows::named_pipe::ClientOptions::new().open(format!(r"\\.\pipe\{}", cs_ipc::app::PIPE_NAME))
}

#[cfg(not(windows))]
async fn open() -> io::Result<tokio::io::DuplexStream> {
    Err(io::Error::other("today's service only runs on Windows"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};

    /// The service's side of the talk, with a first line far over the normal limit.
    #[tokio::test]
    async fn says_hello_only_asks_to_listen_and_reads_the_long_first_line() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let service = tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(theirs);
            let mut lines = BufReader::new(reader).lines();
            let mut asked = Vec::new();
            for id in 1..=2 {
                asked.push(lines.next_line().await.unwrap().unwrap());
                writer.write_all(format!("{{\"id\":{id},\"ok\":true,\"type\":\"response\"}}\n").as_bytes()).await.unwrap();
            }
            let history = "x".repeat(600_000);
            let state = format!(r#"{{"type":"state","system":{{"cpuTemp":48.3,"cpuCoreLoads":[]}},"old":"{history}"}}"#);
            writer.write_all(format!("{state}\n").as_bytes()).await.unwrap();
            writer.write_all(b"{\"type\":\"news\"}\n{\"type\":\"state\",\"system\":{}}\n").await.unwrap();
            asked
        });
        let mut temperatures = Vec::new();
        let end = listen(ours, |state| {
            temperatures.push(state.system.cpu_temp);
            temperatures.len() < 2
        });
        assert_eq!(end.await.unwrap(), End::NobodyLeft);
        assert_eq!(temperatures, [Some(48.3), None], "a missing reading is missing, not 0");
        let asked = service.await.unwrap();
        assert_eq!(asked[1], r#"{"id":2,"command":"subscribe"}"#);
    }

    #[tokio::test]
    async fn the_history_grows_from_message_to_message() {
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let line = |second: u32, delta: bool| {
            let time = format!("2026-12-30T09:00:0{second}+00:00");
            format!(
                "{{\"type\":\"state\",\"timestamp\":\"{time}\",\"historyIsDelta\":{delta},\
                 \"history\":[{{\"timestamp\":\"{time}\",\"cpuTemp\":4{second}}}]}}\n"
            )
        };
        // Both fit in the pipe's buffer, so nobody has to read while they are written.
        theirs.write_all(format!("{}{}", line(1, false), line(2, true)).as_bytes()).await.unwrap();
        let mut states = Vec::new();
        let end = listen(ours, |state| {
            states.push(state);
            states.len() < 2
        });
        assert_eq!(end.await.unwrap(), End::NobodyLeft);
        let highest = |state: &State| crate::history::page(state, Default::default(), Default::default()).chart.highest;
        assert_eq!(highest(&states[0]), "Highest 41 °C, just now");
        assert_eq!(highest(&states[1]), "Highest 42 °C, just now");
        assert!(states[1].history != states[0].history && states[1].samples.is_empty());
    }

    #[tokio::test]
    async fn another_version_is_told_apart_from_trouble() {
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let answer = format!("{{\"id\":1,\"ok\":false,\"error\":\"{MISMATCH}\",\"type\":\"response\"}}\n");
        theirs.write_all(answer.as_bytes()).await.unwrap();
        assert_eq!(listen(ours, |_| true).await.unwrap(), End::Differs);
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_that_goes_quiet_counts_as_gone() {
        let (ours, _theirs) = tokio::io::duplex(1 << 16);
        assert_eq!(listen(ours, |_| true).await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
