//! The real thing: boxed plugins and a named pipe.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::{plugins, serve};
use cs_win::Boxed;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::Semaphore;
use tokio::time::{Instant, sleep};

/// The window, its widgets, and one that is just closing.
const WINDOWS: usize = 8;
const OLD_ONE_ENDS_WITHIN: Duration = Duration::from_secs(6);

pub fn run() -> io::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let watched = arguments.iter().any(|a| a == "--while-watched");
    let after = |name: &str| arguments.iter().position(|a| a == name).and_then(|i| arguments.get(i + 1)).map(PathBuf::from);
    let beside = std::env::current_exe()?.parent().map(PathBuf::from).unwrap_or_default();
    let installed = after("--plugins").unwrap_or_else(|| beside.join("plugins"));
    let data = match after("--data") {
        Some(folder) => folder,
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA isn't set"))?)
            .join("Control Spawn")
            .join("core"),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(async {
        // First, because a second core must not start a second set of plugins.
        let pipe = only_core().await?;
        let (mut core, door) = Core::new();
        for found in plugins::find(&installed)? {
            let manifest = match found.manifest {
                Ok(manifest) => manifest,
                Err(why) => {
                    eprintln!("{} was left out: {why}", found.folder.display());
                    continue;
                }
            };
            let own = data.join("plugins").join(manifest.id.as_str());
            std::fs::create_dir_all(&own)?;
            let boxed = Boxed::new(&manifest, &found.folder, &own.join("log.txt"))?;
            println!("{} {} starts", manifest.name, manifest.version);
            core.add_plugin(&manifest, boxed, own.display().to_string());
        }
        tokio::spawn(listen(pipe, door));
        core.run(async {
            tokio::select! {
                // Fails only when Windows has no console for us.
                Ok(()) = tokio::signal::ctrl_c() => {}
                () = nobody_watches(), if watched => {}
                else => std::future::pending().await,
            }
        })
        .await;
        Ok(())
    })
}

/// The first end of the pipe. Somebody who closes the window and opens it again meets the old core on its way out.
async fn only_core() -> io::Result<NamedPipeServer> {
    let until = Instant::now() + OLD_ONE_ENDS_WITHIN;
    loop {
        match pipe_end(true) {
            Ok(pipe) => return Ok(pipe),
            Err(error) if Instant::now() >= until => {
                return Err(io::Error::other(format!("a core runs already, or its pipe is taken: {error}")));
            }
            Err(_) => sleep(Duration::from_millis(250)).await,
        }
    }
}

/// Whoever started us holds our input. Windows closes it when that program ends, whichever way that is.
async fn nobody_watches() {
    let (tell, told) = tokio::sync::oneshot::channel();
    let wait = move || {
        // Nothing is ever sent. An error means the same as the end.
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        let _ = tell.send(());
    };
    // Not one of Tokio's threads: those have to end before we can, and this one may wait forever.
    if std::thread::Builder::new().name("input".into()).spawn(wait).is_ok() {
        let _ = told.await;
    }
}

/// Without a list of our own, Windows lets the user who started us write to it, and nobody else but admins. A plugin
/// in its box is somebody else. The service will need its own list and a check who the program is.
fn pipe_end(first: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .create(format!(r"\\.\pipe\{}", cs_ipc::core::PIPE_NAME))
}

async fn listen(mut pipe: NamedPipeServer, door: Door) {
    let places = Arc::new(Semaphore::new(WINDOWS));
    loop {
        // Never closed.
        let Ok(place) = places.clone().acquire_owned().await else { return };
        let connected = pipe.connect().await;
        // The next one has to be there before this one is used, or a window finds no pipe at all.
        let next = loop {
            match pipe_end(false) {
                Ok(next) => break next,
                Err(error) => {
                    eprintln!("no pipe for the next window: {error}");
                    sleep(Duration::from_secs(1)).await;
                }
            }
        };
        let this = std::mem::replace(&mut pipe, next);
        if connected.is_ok() {
            let door = door.clone();
            tokio::spawn(async move {
                if let Err(error) = serve::serve(this, door).await {
                    eprintln!("a window was cut off: {error}");
                }
                drop(place);
            });
        }
    }
}
