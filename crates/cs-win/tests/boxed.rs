//! Plugins in their box, for real. The plugin is `examples/probe.rs`, which tries what a bad plugin would try.
//!
//! We mostly see these run in CI, so every failure says what Windows answered and shows the plugin's own log.
#![cfg(windows)]
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use cs_plugin_host::runner::{Launcher, Order, Report, Runner};
use cs_plugin_host::{Allowed, Ending, Event, State};
use cs_plugin_protocol::manifest::{Manifest, Trust};
use cs_win::Boxed;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
use tokio::sync::mpsc;
use tokio::time::timeout;
use windows::Win32::Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const ACCESS_DENIED: i32 = 5;
const PIPE_BUSY: i32 = 231;

/// Runs a test on a thread of its own, so that even a call that never comes back can't hold up CI.
fn within(seconds: u64, test: impl Future<Output = ()> + Send + 'static) {
    let (done, finished) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        runtime.block_on(test);
        runtime.shutdown_timeout(Duration::from_secs(5));
        done.send(()).unwrap();
    });
    match finished.recv_timeout(Duration::from_secs(seconds)) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => panic!("still busy after {seconds} seconds: some call to Windows hangs"),
        Err(RecvTimeoutError::Disconnected) => std::panic::resume_unwind(thread.join().unwrap_err()),
    }
}

/// A plugin folder of its own for each test, with one file outside it.
struct Setup {
    root: PathBuf,
    manifest: Manifest,
}

impl Setup {
    fn new(name: &str) -> Self {
        // Cargo puts examples in target\debug\examples. Where in target\debug the tests are differs between versions.
        let tests = std::env::current_exe().unwrap();
        let probe = tests.ancestors().map(|folder| folder.join("examples").join("probe.exe")).find(|probe| probe.exists());
        let probe = probe.expect("examples\\probe.exe isn't built. Run `cargo test -p cs-win`, which builds it");

        let id = format!("com.controlspawn.test-{name}");
        // The space is on purpose: "Program Files" has one too.
        let root = std::env::temp_dir().join(format!("cs win {name} {}", std::process::id()));
        std::fs::create_dir_all(root.join(&id)).unwrap();
        std::fs::copy(&probe, root.join(&id).join("probe.exe")).unwrap();
        std::fs::write(root.join("secret.txt"), "not for plugins").unwrap();
        let manifest = json!({
            "id": id, "name": "Probe", "version": "0.1.0", "publisher": "Control Spawn", "sdk": "^0.1",
            "platforms": ["windows-x64"], "provides": { "capabilities": ["light@1"] },
            "permissions": { "network.lan": true, "network.internet": true }, "backend": { "run": "probe.exe" }
        });
        let sdk = semver::Version::new(0, 1, 0);
        Self { root, manifest: Manifest::read(&manifest.to_string(), &id, &sdk, Trust::Official).unwrap() }
    }

    fn boxed(&self) -> Boxed {
        let (folder, log) = (self.root.join(self.manifest.id.as_str()), self.root.join("plugin.log"));
        Boxed::new(&self.manifest, &folder, &log, Arc::new(|line: &str| line.to_owned())).unwrap()
    }

    fn printed(&self) -> String {
        std::fs::read_to_string(self.root.join("plugin.log")).unwrap_or_else(|error| format!("(no log: {error})"))
    }

    /// Runs the probe with these settings until it tells what it found.
    async fn ask(&self, settings: Value) -> (Core, Value) {
        let mut core = self.run(settings);
        let told = core
            .until(self, "what the probe found", |report| match report {
                Report::Plugin { event: Event::Log { text, .. }, .. } => {
                    Some(serde_json::from_str::<Value>(text).unwrap_or_else(|_| panic!("the probe failed: {text}")))
                }
                _ => None,
            })
            .await;
        println!("{told}");
        (core, told)
    }

    fn run(&self, settings: Value) -> Core {
        let Value::Object(settings) = settings else { panic!("settings are an object") };
        let (orders, for_runner) = mpsc::channel(8);
        let (from_runner, reports) = mpsc::channel(8);
        let allowed = Allowed::from(&self.manifest);
        let runner = Runner::new(self.boxed(), allowed, self.root.display().to_string(), settings, for_runner, from_runner);
        tokio::spawn(runner.run());
        Core { orders, reports }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        // The program can't be deleted while it runs, and the runner may still be ending it. Leftovers in the temp folder
        // aren't worth a failed test.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.root).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = cs_win::forget(&self.manifest.id);
    }
}

struct Core {
    orders: mpsc::Sender<Order>,
    reports: mpsc::Receiver<Report>,
}

impl Core {
    async fn until<T>(&mut self, setup: &Setup, what: &str, mut wanted: impl FnMut(&Report) -> Option<T>) -> T {
        let mut seen = Vec::new();
        let search = async {
            loop {
                let report = self.reports.recv().await?;
                if let Some(found) = wanted(&report) {
                    return Some(found);
                }
                // Trying again would only hide the first error.
                if let Report::NotStarted(why) = &report {
                    panic!("the plugin didn't start: {why}\nIts log: {}", setup.printed());
                }
                seen.push(report);
            }
        };
        let found = timeout(Duration::from_secs(40), search).await.ok().flatten();
        found.unwrap_or_else(|| panic!("never saw {what}, only {seen:?}\nIts log: {}", setup.printed()))
    }
}

/// A process we look at from outside.
struct Watched(OwnedHandle);

impl Watched {
    fn open(id: u32) -> Self {
        // SAFETY: only takes numbers.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, id) };
        let handle = handle.unwrap_or_else(|error| panic!("can't look at process {id}: {error}"));
        // SAFETY: just opened, and nobody else has it.
        Self(unsafe { OwnedHandle::from_raw_handle(handle.0) })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(&self.0))
    }

    fn ends_within(&self, time: Duration) -> bool {
        // SAFETY: the handle is open while `self` lives.
        unsafe { WaitForSingleObject(self.handle(), time.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    /// Processor time used so far.
    fn busy(&self) -> Duration {
        let [mut made, mut ended, mut system, mut own] = [FILETIME::default(); 4];
        // SAFETY: the handle is open, and Windows writes to four variables of ours.
        unsafe { GetProcessTimes(self.handle(), &raw mut made, &raw mut ended, &raw mut system, &raw mut own) }.unwrap();
        // In steps of 100 nanoseconds.
        let time = |t: FILETIME| Duration::from_nanos(((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) * 100);
        time(system) + time(own)
    }
}

fn id_of(told: &Value) -> u32 {
    told["id"].as_u64().unwrap().try_into().unwrap()
}

#[test]
fn starts_says_hello_and_stops() {
    within(90, async {
        let setup = Setup::new("hello");
        let mut core = setup.run(json!({ "do": "nothing" }));
        core.until(&setup, "ready", |r| matches!(r, Report::Plugin { event: Event::Ready { .. }, .. }).then_some(())).await;
        let told = core
            .until(&setup, "its report", |r| match r {
                Report::Plugin { event: Event::Log { text, .. }, .. } => Some(text.clone()),
                _ => None,
            })
            .await;
        assert!(told.contains(r#""arguments":0"#), "a plugin gets no arguments, also from a folder with a space: {told}");
        core.orders.send(Order::TurnOff).await.unwrap();
        let ending = core
            .until(&setup, "the end", |r| match r {
                Report::Plugin { event: Event::Over(ending), .. } => Some(ending.clone()),
                _ => None,
            })
            .await;
        assert_eq!(ending, Ending::Stopped);
        core.until(&setup, "off", |r| (*r == Report::State(State::Stopped)).then_some(())).await;
        assert!(setup.printed().contains("the probe was told"), "what it prints goes to its log: {}", setup.printed());
    });
}

#[test]
fn reads_its_own_folder_and_nothing_else() {
    within(90, async {
        let setup = Setup::new("files");
        let secret = setup.root.join("secret.txt");
        assert!(std::fs::read(&secret).is_ok(), "we can read it ourselves");
        let (_core, told) = setup.ask(json!({ "do": "files", "path": secret })).await;
        assert_eq!(told["found"]["own"], 0, "it can read its own program");
        assert_eq!(told["found"]["outside"], ACCESS_DENIED, "it can't read a file beside its folder");
        assert_eq!(told["found"]["beside"], ACCESS_DENIED, "it can't write in its own folder");
    });
}

#[test]
fn cannot_open_another_pipe() {
    within(90, async {
        let setup = Setup::new("pipe");
        // Made as any program would, with Windows' own rules for who may open it.
        let name = format!(r"\\.\pipe\controlspawn-something-{}", std::process::id());
        let _server = ServerOptions::new().first_pipe_instance(true).create(&name).unwrap();
        let (_core, told) = setup.ask(json!({ "do": "pipe", "path": name })).await;
        assert_eq!(told["found"]["open"], ACCESS_DENIED, "it can't open a pipe that isn't its own");
        assert!(ClientOptions::new().open(&name).is_ok(), "the pipe was there all the time, and we can open it");
    });
}

/// The worst case: the list names the account the plugin runs as. Its box still has no entry.
#[test]
fn cannot_open_the_guardians_pipe() {
    within(90, async {
        let setup = Setup::new("guardian");
        let name = format!(r"\\.\pipe\controlspawn-guardian-test-box-{}", std::process::id());
        // We aren't SYSTEM, so we are the owner too. The list is the real one.
        let us = cs_win::account().unwrap();
        let _server = cs_win::guardian_pipe_as(&name, &us, &us).unwrap();
        let (_core, told) = setup.ask(json!({ "do": "pipe", "path": name })).await;
        assert_eq!(told["found"]["open"], ACCESS_DENIED, "a plugin got at the guardian's pipe");
        assert!(cs_win::open_pipe(&name).is_ok(), "the pipe was there all the time, and we can open it");
    });
}

/// Also with the permission for the local network: a program on this PC isn't "the network".
#[test]
fn cannot_connect_to_a_program_on_this_pc() {
    within(90, async {
        let setup = Setup::new("connect");
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let (_core, told) = setup.ask(json!({ "do": "connect", "path": address })).await;
        assert_ne!(told["found"]["connect"], 0, "it reached a program on this PC. Is the Windows Firewall service running?");
        assert!(tokio::net::TcpStream::connect(&address).await.is_ok(), "the server was there, and we can reach it");
    });
}

#[test]
fn too_much_memory_is_refused() {
    within(90, async {
        let setup = Setup::new("memory");
        let (_core, told) = setup.ask(json!({ "do": "memory" })).await;
        assert_eq!(told["found"], json!({ "small": true, "big": false }), "50 MB is fine and 300 MB isn't");
    });
}

#[test]
fn a_fifth_process_is_refused_and_all_end_with_the_core() {
    within(90, async {
        let setup = Setup::new("processes");
        let (core, told) = setup.ask(json!({ "do": "processes" })).await;
        let codes: Vec<i64> = told["found"]["codes"].as_array().unwrap().iter().map(|c| c.as_i64().unwrap()).collect();
        assert_eq!(codes[..3], [0, 0, 0], "with the plugin itself, these make four: {codes:?}");
        assert_ne!(codes[3], 0, "the fifth has to be refused: {codes:?}");

        let children = told["found"]["ids"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap() as u32);
        let all: Vec<_> = children.chain([id_of(&told)]).map(Watched::open).collect();
        drop(core);
        let since = Instant::now();
        for process in all {
            let left = Duration::from_secs(2).saturating_sub(since.elapsed());
            assert!(process.ends_within(left), "a process still runs 2 seconds after the core let go");
        }
    });
}

#[test]
fn takes_no_more_than_a_tenth_of_the_processor() {
    within(90, async {
        let setup = Setup::new("spin");
        let (_core, told) = setup.ask(json!({ "do": "spin" })).await;
        let process = Watched::open(id_of(&told));
        // Windows hands out the 10% in portions, and one more may fall at either end of our look. Over 5 seconds that
        // read as 11.1% once. Over 20 it hardly counts.
        let (since, before) = (Instant::now(), process.busy());
        tokio::time::sleep(Duration::from_secs(20)).await;
        let processors = std::thread::available_parallelism().unwrap().get() as f64;
        let share = 100.0 * (process.busy() - before).as_secs_f64() / since.elapsed().as_secs_f64() / processors;
        println!("{share:.1}% of {processors} processors");
        assert!(share > 1.0, "it should be busy, but took only {share:.1}%");
        assert!(share < 11.0, "it took {share:.1}%, and 10% is the limit");
    });
}

#[test]
fn dropping_the_process_ends_it() {
    within(90, async {
        let setup = Setup::new("drop");
        let (pipe, process) = launch(&setup).await;
        let watched = Watched::open(process.id());
        assert!(!watched.ends_within(Duration::from_millis(300)), "it should wait for us. Its log: {}", setup.printed());
        drop(process);
        assert!(watched.ends_within(Duration::from_secs(2)), "it still runs 2 seconds after we dropped it");
        // Last, so it wasn't the closed pipe that ended it.
        drop(pipe);
    });
}

#[test]
fn nobody_else_gets_into_its_pipe() {
    within(90, async {
        let setup = Setup::new("second");
        let (_core, told) = setup.ask(json!({ "do": "nothing" })).await;
        let name = told["found"]["pipe"].as_str().unwrap();
        let error = ClientOptions::new().open(name).expect_err("a second client got in");
        assert_eq!(error.raw_os_error(), Some(PIPE_BUSY), "should be busy: {error}");
    });
}

#[test]
fn starts_twenty_times_in_a_row() {
    within(240, async {
        let setup = Setup::new("twenty");
        for turn in 1..=20 {
            let since = Instant::now();
            let (_pipe, _process) = launch(&setup).await;
            println!("start {turn} took {:?}", since.elapsed());
        }
    });
}

/// Without a runner, so nobody restarts it.
async fn launch(setup: &Setup) -> (<Boxed as Launcher>::Pipe, <Boxed as Launcher>::Process) {
    match timeout(Duration::from_secs(20), setup.boxed().launch()).await {
        Ok(Ok(started)) => started,
        Ok(Err(error)) => panic!("it didn't start: {error}\nIts log: {}", setup.printed()),
        Err(_) => panic!("it didn't open its pipe in 20 seconds.\nIts log: {}", setup.printed()),
    }
}
