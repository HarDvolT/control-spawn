//! The speed test's network: HTTPS to the one server that [`cs_internet`] names, by what its README asks for.
//!
//! The requests run on a small runtime of their own. Stopping throws that runtime away, which closes every connection
//! at once, also one that is halfway through sending.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_internet::speed::{Ask, Event, NetError, Network};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Body, Client, Response, redirect};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_util::io::ReaderStream;

const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// A whole request. Far longer than any phase of a test.
const REQUEST_WITHIN: Duration = Duration::from_secs(30);
/// How often an upload says how far it is.
const TELLS_EVERY: Duration = Duration::from_millis(20);
const PIECE: usize = 16 * 1024;
/// The server has nothing to say about an upload.
const LONGEST_ANSWER_TO_AN_UPLOAD: usize = 4096;
/// Bounded, so a fast server can't fill the memory.
const NEWS: usize = 64;

type News = mpsc::Sender<(u64, Event)>;

pub struct Https {
    /// Waits for news. It runs nothing else.
    waits: Runtime,
    /// Runs the requests. None until the first one, and after a stop.
    carries: Option<Runtime>,
    /// One for each lane, so each keeps its own connection.
    clients: Vec<Option<Client>>,
    tell: News,
    news: mpsc::Receiver<(u64, Event)>,
    /// Only tests can point it at a pretend server on this PC, which speaks plain HTTP.
    #[cfg(test)]
    pretend: Option<std::net::SocketAddr>,
}

impl Https {
    /// Not from inside a runtime: it has two of its own.
    pub fn new() -> io::Result<Self> {
        let waits = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
        let (tell, news) = mpsc::channel(NEWS);
        Ok(Self {
            waits,
            carries: None,
            clients: Vec::new(),
            tell,
            news,
            #[cfg(test)]
            pretend: None,
        })
    }

    fn url(&self, ask: Ask) -> String {
        #[cfg(test)]
        if let Some(at) = self.pretend {
            return ask.url().replacen(&format!("https://{}", cs_internet::speed::HOST), &format!("http://{at}"), 1);
        }
        ask.url()
    }

    fn client(&mut self, lane: usize) -> reqwest::Result<Client> {
        if self.clients.len() <= lane {
            self.clients.resize(lane + 1, None);
        }
        if let Some(client) = &self.clients[lane] {
            return Ok(client.clone());
        }
        #[cfg(test)]
        let secure = self.pretend.is_none();
        #[cfg(not(test))]
        let secure = true;
        // No cookies, no name of ours and no compression: none of these is switched on in this build.
        let client = Client::builder()
            .https_only(secure)
            .redirect(redirect::Policy::none())
            .referer(false)
            .no_proxy()
            .connect_timeout(CONNECT_WITHIN)
            .timeout(REQUEST_WITHIN)
            .build()?;
        self.clients[lane] = Some(client.clone());
        Ok(client)
    }
}

impl Network for Https {
    fn start(&mut self, id: u64, lane: usize, ask: Ask) -> Result<(), NetError> {
        let client = self.client(lane).map_err(|_| NetError::Unreachable)?;
        let url = self.url(ask);
        if self.carries.is_none() {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
            self.carries = Some(runtime.map_err(|_| NetError::Unreachable)?);
        }
        let tell = self.tell.clone();
        if let Some(runtime) = &self.carries {
            runtime.spawn(async move {
                let end = match carry(&client, ask, url, id, &tell).await {
                    Ok(()) => Event::Done,
                    Err(why) => Event::Failed(why),
                };
                // Fails only when nobody waits any more.
                let _ = tell.send((id, end)).await;
            });
        }
        Ok(())
    }

    fn wait(&mut self, limit: Duration) -> Option<(u64, Event)> {
        let news = &mut self.news;
        self.waits.block_on(async { timeout(limit, news.recv()).await.ok().flatten() })
    }

    fn stop_all(&mut self) {
        if let Some(runtime) = self.carries.take() {
            runtime.shutdown_background();
        }
        self.clients.clear();
    }
}

impl Drop for Https {
    fn drop(&mut self) {
        self.stop_all();
    }
}

async fn carry(client: &Client, ask: Ask, url: String, id: u64, tell: &News) -> Result<(), NetError> {
    match ask {
        Ask::Download(bytes) => {
            let mut response = client.get(url).send().await.map_err(|why| trouble(&why))?;
            succeeded(&response)?;
            let mut left = bytes;
            while let Some(piece) = response.chunk().await.map_err(|why| trouble(&why))? {
                let length = piece.len() as u64;
                if length == 0 {
                    continue;
                }
                let _ = tell.send((id, Event::Moved(length))).await;
                // The test has seen that this is too much, and nothing more is read.
                let Some(rest) = left.checked_sub(length) else { break };
                left = rest;
            }
            Ok(())
        }
        Ask::Upload(bytes) => upload(client, bytes, url, id, tell).await,
    }
}

async fn upload(client: &Client, bytes: u64, url: String, id: u64, tell: &News) -> Result<(), NetError> {
    let sent = Arc::new(AtomicU64::new(0));
    let noise = Noise { left: bytes, state: seed(id), sent: sent.clone() };
    let request = client
        .post(url)
        .header(CONTENT_LENGTH, bytes)
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::wrap_stream(ReaderStream::with_capacity(noise, PIECE)))
        .send();
    tokio::pin!(request);
    let mut told = 0;
    let answer = loop {
        let answer = tokio::select! {
            answer = &mut request => Some(answer),
            () = sleep(TELLS_EVERY) => None,
        };
        let now = sent.load(Ordering::Relaxed);
        if now > told {
            let _ = tell.send((id, Event::Moved(now - told))).await;
            told = now;
        }
        if let Some(answer) = answer {
            break answer;
        }
    };
    let mut response = answer.map_err(|why| trouble(&why))?;
    succeeded(&response)?;
    let mut length = 0;
    while let Some(piece) = response.chunk().await.map_err(|why| trouble(&why))? {
        length += piece.len();
        if length > LONGEST_ANSWER_TO_AN_UPLOAD {
            return Err(NetError::Broken);
        }
    }
    Ok(())
}

fn succeeded(response: &Response) -> Result<(), NetError> {
    let status = response.status();
    if status.is_redirection() {
        Err(NetError::Redirected)
    } else if status.is_success() {
        Ok(())
    } else {
        Err(NetError::Status(status.as_u16()))
    }
}

fn trouble(why: &reqwest::Error) -> NetError {
    if why.is_connect() {
        NetError::Unreachable
    } else if why.is_timeout() {
        NetError::Silent
    } else {
        NetError::Broken
    }
}

/// Never 0, which the generator would stay at.
fn seed(id: u64) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    (now ^ id.wrapping_mul(0x9E37_79B9_7F4A_7C15)) | 1
}

/// Bytes that don't pack smaller, for an upload. They are no secret, so a simple generator will do.
struct Noise {
    left: u64,
    state: u64,
    /// Counted when the client takes them, which is a little before they leave the PC.
    sent: Arc<AtomicU64>,
}

impl AsyncRead for Noise {
    fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut now = buffer.remaining().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        self.left -= now as u64;
        self.sent.fetch_add(now as u64, Ordering::Relaxed);
        while now > 0 {
            // xorshift64
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            let word = self.state.to_le_bytes();
            let some = now.min(word.len());
            buffer.put_slice(&word[..some]);
            now -= some;
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests;
