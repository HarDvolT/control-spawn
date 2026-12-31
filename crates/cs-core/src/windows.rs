//! The real thing: boxed plugins and a named pipe, as a normal program or as a service.

use std::collections::BTreeMap;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_core::core::{Core, Door};
use cs_core::https::Https;
use cs_core::internet::Means;
use cs_core::rules::{Now, Surroundings};
use cs_core::store::{Store, Vault};
use cs_core::usb::{Line, Plugged, Usb};
use cs_core::words::Words;
use cs_core::{plugins, serve};
use cs_internet::ping::Ping;
use cs_internet::speed::Network;
use cs_plugin_protocol::manifest::Hid;
use cs_rules::LocalClock;
use cs_win::service::{self, Service};
use cs_win::{Boxed, Caller, hid, internet, secret, session};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::Semaphore;
use tokio::time::{Instant, sleep};

/// The service's name, the same as in installer/rust.
const SERVICE: &str = "ControlSpawnCore";
/// The window, its widgets, and one that is just closing.
const WINDOWS: usize = 8;
const OLD_ONE_ENDS_WITHIN: Duration = Duration::from_secs(6);
/// More refusals than this aren't written down: a program that keeps trying would fill the disk.
const REFUSALS_LOGGED: u32 = 20;

struct Options {
    watched: bool,
    installed: PathBuf,
    data: PathBuf,
    /// Only the service asks who is there.
    window: Option<OurWindow>,
}

/// The one program that a service lets in. Setup puts both beside the core, where only admins can write.
struct OurWindow {
    program: PathBuf,
    hashes: PathBuf,
}

impl OurWindow {
    fn beside(folder: &Path) -> Self {
        Self { program: folder.join("ControlSpawn-Preview.exe"), hashes: folder.join("window-hashes.txt") }
    }
}

pub fn run() -> io::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| arguments.iter().any(|a| a == name);
    let after = |name: &str| arguments.iter().position(|a| a == name).and_then(|i| arguments.get(i + 1)).map(PathBuf::from);
    let as_service = has("--service");
    let beside = std::env::current_exe()?.parent().map(PathBuf::from).unwrap_or_default();
    let data = match after("--data") {
        Some(folder) => folder,
        // The service's account has a profile of its own, which nobody would think to look in.
        None if as_service => return Err(io::Error::other("the service needs --data <folder>")),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(|| io::Error::other("LOCALAPPDATA isn't set"))?)
            .join("Control Spawn")
            .join("core"),
    };
    let installed = after("--plugins").unwrap_or_else(|| beside.join("plugins"));
    let window = as_service.then(|| OurWindow::beside(&beside));
    let options = Options { watched: has("--while-watched"), installed, data, window };
    if !as_service {
        return host(options, None);
    }
    service::run(SERVICE, move |service| {
        std::fs::create_dir_all(&options.data)?;
        service::print_to(&options.data.join("core.log"))?;
        host(options, Some(service))
    })
}

fn host(options: Options, service: Option<Service>) -> io::Result<()> {
    let Options { watched, installed, data, window } = options;
    let as_service = service.is_some();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    runtime.block_on(async {
        // First, because a second core must not start a second set of plugins.
        let pipe = only_core(as_service).await?;
        let (mut core, door) = Core::new();
        core.keep_words(Words::into_file(data.join("last-words.txt")));
        core.use_usb(Arc::new(WindowsUsb));
        core.ask_who_lights(Box::new(|| todays_app_runs().then(|| TODAYS_APP.to_owned())));
        core.use_store(Store::new(data.clone(), WindowsVault));
        core.use_surroundings(Box::new(WindowsSurroundings));
        core.use_internet(windows_internet());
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
        tokio::spawn(listen(pipe, door, window.map(Arc::new)));
        if let Some(mut service) = service {
            service.running()?;
            core.run(service.stopped()).await;
        } else {
            core.run(async {
                tokio::select! {
                    // Fails only when Windows has no console for us.
                    Ok(()) = tokio::signal::ctrl_c() => {}
                    () = nobody_watches(), if watched => {}
                    else => std::future::pending().await,
                }
            })
            .await;
        }
        Ok(())
    })
}

const TODAYS_APP: &str = "Today's Control Spawn runs and sets the colours. Stop its service first.";

/// Its service always has this pipe. Reading the list of all pipes doesn't open one, so the service notices nothing. If
/// the list can't be read, we leave the lights alone.
fn todays_app_runs() -> bool {
    let Ok(pipes) = std::fs::read_dir(r"\\.\pipe\") else { return true };
    pipes.flatten().any(|pipe| pipe.file_name().eq_ignore_ascii_case(cs_ipc::app::PIPE_NAME))
}

/// The real pings and the real speed test. Nothing is sent until a window asks.
fn windows_internet() -> Means {
    Means {
        pinger: Box::new(Echo),
        network: Arc::new(|| Https::new().map(|https| Box::new(https) as Box<dyn Network>)),
        // When Windows can't say, it doesn't call the connection metered. The warning before a test stands either way.
        metered: Arc::new(|| internet::metered().unwrap_or(false)),
        time: Arc::new(|| {
            let now = session::local_time();
            format!("{}:{:02}", now.hour, now.minute)
        }),
    }
}

struct Echo;

impl Ping for Echo {
    fn ping(&mut self, to: Ipv4Addr, timeout: Duration) -> Option<Duration> {
        internet::ping(to, timeout)
    }
}

/// What the rules go by. It only reads.
struct WindowsSurroundings;

impl Surroundings for WindowsSurroundings {
    fn now(&mut self) -> Now {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let local = session::local_time();
        let clock = LocalClock::new(local.day, local.hour, local.minute).expect("Windows gives a time of day");
        Now { unix, clock }
    }
    fn locked(&mut self) -> Option<bool> {
        session::locked().ok()
    }
    fn programs(&mut self) -> Option<Vec<String>> {
        session::programs().ok()
    }
    /// The core reads no sensors yet, so a rule about a reading says that it has none.
    fn readings(&mut self) -> BTreeMap<String, f64> {
        BTreeMap::new()
    }
}

struct WindowsVault;

impl Vault for WindowsVault {
    fn seal(&self, text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
        secret::seal(text, purpose)
    }
    fn open(&self, sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
        secret::open(sealed, purpose)
    }
}

struct WindowsUsb;

impl Usb for WindowsUsb {
    fn plugged(&self, wanted: &[Hid]) -> io::Result<Vec<Plugged>> {
        let devices: Vec<_> = wanted.iter().map(|hid| (hid.vendor.0, hid.product.0)).collect();
        let fits = |c: &hid::Channel, h: &Hid| (c.vendor, c.product, c.page) == (h.vendor.0, h.product.0, h.page.0);
        let plugged = hid::channels(&devices)?.into_iter().filter_map(|channel| {
            let hid = wanted.iter().find(|hid| fits(&channel, hid))?.clone();
            Some(Plugged { name: channel.name, hid })
        });
        Ok(plugged.collect())
    }

    fn open(&self, device: &Plugged) -> io::Result<Box<dyn Line>> {
        let hid = &device.hid;
        let channels = hid::channels(&[(hid.vendor.0, hid.product.0)])?;
        let channel = channels.iter().find(|c| c.name == device.name && c.page == hid.page.0);
        let channel = channel.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "it isn't plugged in any more"))?;
        Ok(Box::new(WindowsLine(channel.open()?)))
    }
}

struct WindowsLine(hid::Open);

impl Line for WindowsLine {
    fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.0.send(message)
    }
    fn next(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>> {
        self.0.next(within)
    }
}

/// The first end of the pipe. Somebody who closes the window and opens it again meets the old core on its way out.
async fn only_core(as_service: bool) -> io::Result<NamedPipeServer> {
    let until = Instant::now() + OLD_ONE_ENDS_WITHIN;
    loop {
        match pipe_end(true, as_service) {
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

/// As a normal program, Windows' own list lets the user who started us write to it, and nobody else but admins. A
/// plugin in its box is somebody else. The service's account isn't the user's, so it needs a list of its own.
fn pipe_end(first: bool, as_service: bool) -> io::Result<NamedPipeServer> {
    let name = format!(r"\\.\pipe\{}", cs_ipc::core::PIPE_NAME);
    if as_service {
        return cs_win::window_pipe(&name, first);
    }
    ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true).create(name)
}

/// `window` is what a service lets in. A core that is a normal program has none, and Windows' list is its only guard.
async fn listen(mut pipe: NamedPipeServer, door: Door, window: Option<Arc<OurWindow>>) {
    let places = Arc::new(Semaphore::new(WINDOWS));
    let refusals = Arc::new(AtomicU32::new(0));
    loop {
        let connected = pipe.connect().await;
        // Looked at before anything else: the longer we wait, the likelier its number is another program's by then.
        let asks = window.as_ref().map(|window| (window.clone(), cs_win::caller(&pipe)));
        // The next one has to be there before this one is used, or a window finds no pipe at all.
        let next = loop {
            match pipe_end(false, window.is_some()) {
                Ok(next) => break next,
                Err(error) => {
                    eprintln!("no pipe for the next window: {error}");
                    sleep(Duration::from_secs(1)).await;
                }
            }
        };
        let this = std::mem::replace(&mut pipe, next);
        if connected.is_err() {
            continue;
        }
        // Dropping the pipe cuts off the one too many. A window tries again a second later.
        let Ok(place) = places.clone().try_acquire_owned() else { continue };
        let (door, refusals) = (door.clone(), refusals.clone());
        tokio::spawn(async move {
            // Kept until the connection ends, so that the program's number stays its own.
            let _caller = match asks {
                None => None,
                Some((window, caller)) => match let_in(window, caller).await {
                    Ok(caller) => Some(caller),
                    Err(why) => {
                        if refusals.fetch_add(1, Ordering::Relaxed) < REFUSALS_LOGGED {
                            eprintln!("somebody was refused: {why}");
                        }
                        return;
                    }
                },
            };
            if let Err(error) = serve::serve(this, door).await {
                eprintln!("a window was cut off: {error}");
            }
            drop(place);
        });
    }
}

/// Reading a whole program takes a moment, so not on one of the two threads that everything runs on.
async fn let_in(window: Arc<OurWindow>, caller: io::Result<Caller>) -> io::Result<Caller> {
    let caller = caller?;
    let check = move || caller.check(&window.program, &window.hashes).map(|()| caller);
    tokio::task::spawn_blocking(check).await.map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only where today's app doesn't run, such as in CI.
    #[tokio::test]
    async fn notices_today_s_app() {
        if todays_app_runs() {
            return;
        }
        let name = format!(r"\\.\pipe\{}", cs_ipc::app::PIPE_NAME);
        let pipe = ServerOptions::new().first_pipe_instance(true).create(name).unwrap();
        assert!(todays_app_runs());
        drop(pipe);
        assert!(!todays_app_runs());
    }
}
