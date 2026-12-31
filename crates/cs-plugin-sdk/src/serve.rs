//! The loop between the pipe and the plugin.

use std::io;
use std::process::ExitCode;
use std::time::Duration;

use cs_ipc::line::{LineDecoder, LineError};
use cs_ipc::rpc::{self, Message, RpcError};
use cs_model::{CapabilityKind, LightSet, Rgb};
use cs_plugin_protocol::PROTOCOL_VERSION;
use cs_plugin_protocol::messages::{self as msg, LogLevel, ToPlugin, params};
use serde_json::{Value, json};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};

use crate::{Error, Host, Plugin, Settings};

/// The host gives us 5 seconds. A clean end of our own is better than being ended.
const STOP_WITHIN: Duration = Duration::from_secs(4);
/// A `switch.off` that had to wait this long is dropped. The host gives up after 5 seconds and tells the person, and a
/// plug must not go off long after that.
const OFF_STARTS_WITHIN: Duration = Duration::from_secs(4);

#[derive(Debug, thiserror::Error)]
pub enum Broken {
    #[error("this program is started by Control Spawn, not by hand")]
    NotStartedByTheApp,
    #[error("the pipe can't be used: {0}")]
    Pipe(#[from] io::Error),
    #[error("the app sent something unreadable: {0}")]
    Unreadable(#[from] LineError),
}

enum Work {
    Start(Settings),
    Settings(Settings),
    Discover { id: u64 },
    Light { id: u64, device: String, set: LightSet },
    Colors { id: u64, device: String, colors: Vec<Rgb> },
    SwitchOff { id: u64, device: String, until: Instant },
    Stop,
}

/// The whole of your `main`. Opens the pipe Control Spawn made and runs until it says stop.
pub fn run(plugin: impl Plugin) -> ExitCode {
    let done = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(Broken::Pipe).and_then(|runtime| {
        let done = runtime.block_on(async { serve(plugin, open().await?).await });
        // A task of the plugin that is still busy may not keep the process alive.
        runtime.shutdown_background();
        done
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn pipe_name() -> Result<String, Broken> {
    std::env::var("CONTROLSPAWN_PIPE").map_err(|_| Broken::NotStartedByTheApp)
}

#[cfg(windows)]
async fn open() -> Result<impl AsyncRead + AsyncWrite + Send + 'static, Broken> {
    Ok(tokio::net::windows::named_pipe::ClientOptions::new().open(pipe_name()?)?)
}

/// The app is for Windows. This lets a plugin be tested on other systems.
#[cfg(unix)]
async fn open() -> Result<impl AsyncRead + AsyncWrite + Send + 'static, Broken> {
    Ok(tokio::net::UnixStream::connect(pipe_name()?).await?)
}

/// Like [`run`], on a pipe of your own. For tests.
pub async fn serve<P: Plugin>(plugin: P, pipe: impl AsyncRead + AsyncWrite + Send + 'static) -> Result<(), Broken> {
    let (mut reader, mut writer) = tokio::io::split(pipe);
    let (lines, mut to_write) = mpsc::channel::<Vec<u8>>(64);
    let host = Host::new(lines);
    let writing = tokio::spawn(async move {
        while let Some(line) = to_write.recv().await {
            writer.write_all(&line).await?;
        }
        writer.shutdown().await
    });
    let (work, to_do) = mpsc::channel(32);
    let mut working = tokio::spawn(do_work(plugin, host.clone(), to_do));

    let (mut decoder, mut chunk) = (LineDecoder::default(), vec![0; 16 * 1024]);
    let result = 'pipe: loop {
        let got = tokio::select! {
            got = reader.read(&mut chunk) => got,
            // It panicked, in a build where that doesn't end the process. The host starts us again.
            _ = &mut working => break Err(Broken::Pipe(io::Error::other("the plugin crashed"))),
        };
        match got {
            Ok(0) => break Ok(()),
            Ok(n) => decoder.push(&chunk[..n]),
            // On Windows a pipe that the other side closed is an error, not an empty read.
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break Ok(()),
            Err(error) => break Err(error.into()),
        }
        loop {
            match decoder.next_line() {
                Ok(Some(line)) => {
                    if !heard::<P>(&line, &host, &work).await {
                        let _ = work.send(Work::Stop).await;
                        let _ = timeout(STOP_WITHIN, &mut working).await;
                        break 'pipe Ok(());
                    }
                }
                Ok(None) => break,
                Err(error) => break 'pipe Err(error.into()),
            }
        }
    };
    working.abort();
    drop((host, work));
    // What was said last still has to arrive. The plugin's own tasks may hold a Host for ever, so don't wait long.
    let _ = timeout(Duration::from_millis(200), writing).await;
    result
}

/// False when the app asks us to stop.
async fn heard<P: Plugin>(line: &str, host: &Host, work: &mpsc::Sender<Work>) -> bool {
    match Message::parse(line) {
        Ok(Message::Reply { id, result }) => host.answered(id, result),
        Ok(Message::Notification { method, params: value }) => {
            if ToPlugin::find(&method) == Some(ToPlugin::SettingsChanged)
                && let Ok(changed) = params::<msg::SettingsChanged>(value)
            {
                let _ = work.send(Work::Settings(changed.settings)).await;
            }
        }
        Ok(Message::Request { id, method, params: value }) => {
            let method = ToPlugin::find(&method);
            let answer = match method {
                Some(ToPlugin::Initialize) => hello::<P>(value, work).await.map(Some),
                Some(ToPlugin::Ping | ToPlugin::Shutdown) => Ok(Some(json!({}))),
                Some(ToPlugin::Discover) => queue(work, Work::Discover { id }),
                Some(ToPlugin::DeviceCommand) => command(id, value).and_then(|c| queue(work, c)),
                Some(ToPlugin::Colors) => colors(id, value).and_then(|c| queue(work, c)),
                Some(ToPlugin::SwitchOff) => switch_off(id, value).and_then(|c| queue(work, c)),
                Some(ToPlugin::SettingsChanged) | None => {
                    Err(RpcError::new(rpc::code::METHOD_NOT_FOUND, "This plugin kit doesn't know that method."))
                }
            };
            if let Some(result) = answer.transpose() {
                host.send(&Message::Reply { id, result }).await;
            }
            return method != Some(ToPlugin::Shutdown);
        }
        // The app writes these lines, so a bad one is a bug there. Skipping it keeps the lamps working.
        Err(_) => {}
    }
    true
}

async fn hello<P: Plugin>(value: Value, work: &mpsc::Sender<Work>) -> Result<Value, RpcError> {
    let hello: msg::Initialize = params(value)?;
    if hello.protocol != PROTOCOL_VERSION {
        return Err(RpcError::new(rpc::code::INVALID_REQUEST, "This plugin was made for another version of Control Spawn."));
    }
    let _ = work.send(Work::Start(hello.settings)).await;
    Ok(json!(msg::Initialized { sdk: env!("CARGO_PKG_VERSION").into(), capabilities: P::CAPABILITIES.to_vec() }))
}

fn command(id: u64, value: Value) -> Result<Work, RpcError> {
    let command: msg::DeviceCommand = params(value)?;
    match (command.capability, command.action.as_str()) {
        (CapabilityKind::Light, "set") => {
            Ok(Work::Light { id, device: command.device, set: params(Value::Object(command.args))? })
        }
        _ => Err(Error::Unsupported.into_rpc()),
    }
}

fn colors(id: u64, value: Value) -> Result<Work, RpcError> {
    let msg::Colors { device, colors } = params(value)?;
    let (colors, []) = colors.0.as_chunks() else {
        return Err(RpcError::new(rpc::code::INVALID_PARAMS, "A light has three bytes."));
    };
    Ok(Work::Colors { id, device, colors: colors.iter().map(|&[r, g, b]| Rgb { r, g, b }).collect() })
}

fn switch_off(id: u64, value: Value) -> Result<Work, RpcError> {
    let msg::SwitchOff { device } = params(value)?;
    Ok(Work::SwitchOff { id, device, until: Instant::now() + OFF_STARTS_WITHIN })
}

/// None: the answer comes when the work is done.
fn queue(work: &mpsc::Sender<Work>, item: Work) -> Result<Option<Value>, RpcError> {
    work.try_send(item).map(|()| None).map_err(|_| Error::other("The plugin is still busy.").into_rpc())
}

async fn do_work<P: Plugin>(mut plugin: P, host: Host, mut to_do: mpsc::Receiver<Work>) {
    while let Some(work) = to_do.recv().await {
        let (id, result) = match work {
            Work::Start(settings) => {
                let ready = match plugin.start(&host, &settings).await {
                    Ok(()) => plugin.discover(&host).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = ready {
                    host.log(LogLevel::Error, error.to_string()).await;
                }
                continue;
            }
            Work::Settings(settings) => {
                plugin.settings_changed(&host, &settings).await;
                continue;
            }
            Work::Discover { id } => (id, plugin.discover(&host).await),
            Work::Light { id, device, set } => (id, plugin.light(&host, &device, set).await),
            Work::Colors { id, device, colors } => (id, plugin.colors(&host, &device, &colors).await),
            Work::SwitchOff { id, device, until } if Instant::now() < until => (id, plugin.switch_off(&host, &device).await),
            Work::SwitchOff { id, .. } => (id, Err(Error::other("The plugin was busy, so nothing was sent to the plug."))),
            Work::Stop => return plugin.stop().await,
        };
        let result = result.map(|()| json!({})).map_err(Error::into_rpc);
        host.send(&Message::Reply { id, result }).await;
    }
}

#[cfg(test)]
mod tests;
