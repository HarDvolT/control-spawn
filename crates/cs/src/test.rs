//! `cs plugin test`: starts a plugin and plays the host's side, with the same [`Session`] the core uses.
//!
//! The plugin gets no settings, no secret and no USB device. It isn't boxed, so what it finds by itself on the network
//! is out of our hands. That is why a lamp is only switched when the author asks for it with `--change`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_ipc::rpc::{Message, RpcError};
use cs_model::{Brightness, CapabilityKind, DeviceId, LightSet, LightState};
use cs_plugin_host::runner::Launcher;
use cs_plugin_host::unboxed::Unboxed;
use cs_plugin_host::{Allowed, Ask, Ending, Event, RateLimit, Session};
use cs_plugin_protocol::manifest::{MAX_MANIFEST, Manifest, Trust};
use cs_plugin_protocol::messages::{self as msg, LogLevel, ToHost, params};
use cs_plugin_protocol::{code, limits};
use semver::Version;
use serde_json::{Map, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::time::{Instant, sleep_until, timeout};

/// The plugin kit this tool knows. The same as the core's.
const SDK: Version = Version::new(0, 1, 0);
/// A lamp may say what it shows just after it answered.
const SETTLE: Duration = Duration::from_secs(2);
/// The session keeps its own time limits. We wait a little longer, so that it is the one to say what happened.
const SLACK: Duration = Duration::from_secs(1);
/// Enough to see what is wrong.
const MOST_SHOWN: usize = 10;

type Pipe = <Unboxed as Launcher>::Pipe;

#[derive(Debug, Clone, Copy, Default)]
struct Options {
    official: bool,
    change: bool,
}

pub fn command(args: &[OsString]) -> ExitCode {
    let (mut folder, mut options) = (None, Options::default());
    for arg in args {
        match arg.to_str() {
            Some("--official") => options.official = true,
            Some("--change") => options.change = true,
            Some(word) if word.starts_with("--") => return crate::wrong_use(),
            _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
            _ => return crate::wrong_use(),
        }
    }
    let Some(folder) = folder else { return crate::wrong_use() };
    if !folder.is_dir() {
        eprintln!("There's no folder {}.", folder.display());
        return ExitCode::from(crate::UNABLE);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("The test can't start: {error}.");
            return ExitCode::from(crate::UNABLE);
        }
    };
    let mut report = Report::default();
    runtime.block_on(run(&folder, options, &mut report));
    match report.failed {
        0 => {
            println!("\nPassed.");
            ExitCode::SUCCESS
        }
        n => {
            println!("\nFailed: {n} {}.", if n == 1 { "problem" } else { "problems" });
            ExitCode::FAILURE
        }
    }
}

/// What passed and what didn't, said as it happens.
#[derive(Default)]
struct Report {
    failed: usize,
}

impl Report {
    fn ok(&mut self, text: impl AsRef<str>) {
        println!("ok    {}", text.as_ref());
    }
    fn skip(&mut self, text: impl AsRef<str>) {
        println!("skip  {}", text.as_ref());
    }
    fn fail(&mut self, text: impl AsRef<str>) {
        println!("FAIL  {}", text.as_ref());
        self.failed += 1;
    }
}

fn read_manifest(folder: &Path, trust: Trust) -> Result<Manifest, String> {
    let mut text = String::new();
    File::open(folder.join("plugin.json"))
        .and_then(|file| file.take(MAX_MANIFEST as u64 + 1).read_to_string(&mut text))
        .map_err(|e| format!("it can't be read: {e}"))?;
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    Manifest::read(&text, name, &SDK, trust).map_err(|e| e.to_string())
}

async fn run(folder: &Path, options: Options, report: &mut Report) {
    let trust = if options.official { Trust::Official } else { Trust::Local };
    // Whole, so that "." has the folder's name.
    let folder = match std::path::absolute(folder) {
        Ok(folder) => folder,
        Err(error) => return report.fail(format!("The folder can't be used: {error}")),
    };
    let manifest = match read_manifest(&folder, trust) {
        Ok(manifest) => manifest,
        Err(why) => return report.fail(format!("plugin.json: {why}")),
    };
    println!("Testing {} ({} {})", manifest.id, manifest.name, manifest.version);
    println!("It runs as a normal program here, without the sandbox and the limits of the app.\n");
    report.ok("plugin.json is fine");

    let program = folder.join(&manifest.backend.run);
    if !program.is_file() {
        return report.fail(format!("There is no program {}. Build the plugin first.", manifest.backend.run));
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_nanos());
    let data = std::env::temp_dir().join(format!("cs-plugin-test-{}-{nanos}", std::process::id()));
    // Fails if it is there already, so what we remove at the end is only ever our own.
    if let Err(error) = fs::create_dir(&data) {
        return report.fail(format!("No data folder can be made for it: {error}"));
    }
    let mut launcher = Unboxed { program, id: manifest.id.clone() };
    match timeout(limits::START_WITHIN, launcher.launch()).await {
        Ok(Ok((pipe, mut process))) => {
            let mut talk = Talk::new(pipe, Allowed::from(&manifest), data.display().to_string());
            if talk.play(&mut process.0, options.change, report).await.is_none() {
                let why = talk.seen.over.as_ref().map_or_else(|| "it didn't answer".to_owned(), Ending::to_string);
                report.fail(format!("The test ended early: {why}."));
            }
            talk.sum_up(report);
        }
        Ok(Err(error)) => report.fail(format!("It couldn't be started: {error}")),
        Err(_) => report.fail("It didn't open its pipe within 10 seconds."),
    }
    // A plugin that is still ending may hold a file. Then the folder stays in the temporary files.
    let _ = fs::remove_dir_all(&data);
}

/// What the plugin has done so far.
#[derive(Default)]
struct Seen {
    ready: Option<String>,
    over: Option<Ending>,
    stopping: bool,
    /// By the plugin's own name for the device.
    devices: BTreeMap<String, (DeviceId, String, Vec<CapabilityKind>)>,
    lights: BTreeMap<String, LightState>,
    /// The lamps it has spoken about since this was last emptied.
    updated: BTreeSet<String>,
    /// Our requests, by id.
    asked: BTreeMap<u64, String>,
    replied: BTreeSet<u64>,
    answers: BTreeMap<u64, Result<(), RpcError>>,
    broke: Vec<String>,
    log: Vec<String>,
}

impl Seen {
    fn broke(&mut self, what: String) {
        if self.broke.len() < MOST_SHOWN && !self.broke.contains(&what) {
            self.broke.push(what);
        }
    }

    fn replied_to(&self, method: &str) -> bool {
        self.replied.iter().any(|id| self.asked.get(id).is_some_and(|m| m == method))
    }
}

/// How a call to the plugin ended.
enum Answer {
    Done,
    /// It answered that the device is away or not set up, which is fine in a test.
    Away(String),
    Wrong(String),
}

struct Talk {
    session: Session,
    reader: ReadHalf<Pipe>,
    writer: WriteHalf<Pipe>,
    since: Instant,
    unsent: Vec<u8>,
    /// The line the plugin is in the middle of, so we know what each of the session's answers is about.
    line: Vec<u8>,
    notifications: RateLimit,
    seen: Seen,
}

impl Talk {
    fn new(pipe: Pipe, allowed: Allowed, data_dir: String) -> Self {
        let (reader, writer) = tokio::io::split(pipe);
        let since = Instant::now();
        Self {
            session: Session::new(allowed, data_dir, Map::new(), since.elapsed()),
            reader,
            writer,
            since,
            unsent: Vec::new(),
            line: Vec::new(),
            notifications: RateLimit::new(limits::NOTIFICATIONS_PER_SECOND),
            seen: Seen::default(),
        }
    }

    /// The whole test. None when the plugin is gone before the end.
    async fn play(&mut self, child: &mut tokio::process::Child, change: bool, report: &mut Report) -> Option<()> {
        self.until(limits::START_WITHIN + SLACK, |s| s.ready.is_some()).await;
        let kit = self.seen.ready.clone()?;
        report.ok(format!("It started and answered hello (kit {kit})"));

        self.until(limits::PING_EVERY, |s| s.replied_to("ping")).await;
        if self.seen.replied_to("ping") {
            report.ok("It answered a ping");
        } else {
            self.still_there()?;
            report.fail("It didn't answer a ping within 5 seconds.");
        }

        let call = self.session.discover(self.since.elapsed());
        match self.answer(call, limits::DISCOVER_WITHIN).await? {
            Answer::Done => {
                let names: Vec<&str> = self.seen.devices.values().map(|(_, name, _)| name.as_str()).take(MOST_SHOWN).collect();
                let count = self.seen.devices.len();
                report.ok(format!("Find devices: it answered. Devices: {count} {}", names.join(", ")));
            }
            Answer::Away(why) => report.ok(format!("Find devices: it answered \"{why}\"")),
            Answer::Wrong(why) => report.fail(format!("Find devices: {why}")),
        }

        self.change_a_light(change, report).await?;

        self.session.settings_changed(Map::new());
        // A notification has no answer, so ask something after it.
        let call = self.session.discover(self.since.elapsed());
        match self.answer(call, limits::DISCOVER_WITHIN).await? {
            Answer::Done | Answer::Away(_) => report.ok("New settings: it still answers"),
            Answer::Wrong(why) => report.fail(format!("After new settings: {why}")),
        }

        self.stop(child, report).await;
        Some(())
    }

    async fn change_a_light(&mut self, change: bool, report: &mut Report) -> Option<()> {
        let lamp = self.seen.devices.values().find(|(_, _, can)| can.contains(&CapabilityKind::Light));
        let Some(device) = lamp.map(|(device, _, _)| device.clone()) else {
            report.skip("A change of a light: it reported no lamp");
            return Some(());
        };
        let local = device.local().to_owned();
        let wanted = LightState { on: Some(true), brightness: Brightness::try_from(40).ok(), ..LightState::default() };
        let set = if change { LightSet::new(wanted.clone()).unwrap_or_default() } else { LightSet::default() };
        self.seen.updated.clear();
        let call = self.session.light(&device, &set, self.since.elapsed());
        match self.answer(call, limits::REPLY_WITHIN).await? {
            Answer::Done if !change => {
                report.ok("A change of a light that asks for nothing: it answered. --change sends a real one");
            }
            Answer::Done => {
                self.until(SETTLE, |s| s.updated.contains(&local)).await;
                if !self.seen.updated.contains(&local) {
                    self.still_there()?;
                    report.fail("A change of a light: it said yes, but not what the lamp shows now (state.update).");
                } else {
                    let now = self.seen.lights.get(&local);
                    if now.is_some_and(|s| s.on == wanted.on && s.brightness == wanted.brightness) {
                        report.ok("A change of a light: the lamp is on at 40%");
                    } else {
                        let now = now.map(|s| json!(s).to_string()).unwrap_or_default();
                        report.ok(format!("A change of a light: it answered. Asked for on at 40%, the lamp shows {now}"));
                    }
                }
            }
            Answer::Away(why) => report.skip(format!("A change of a light: it answered \"{why}\"")),
            Answer::Wrong(why) => report.fail(format!("A change of a light: {why}")),
        }
        Some(())
    }

    async fn stop(&mut self, child: &mut tokio::process::Child, report: &mut Report) {
        let started = Instant::now();
        self.seen.stopping = true;
        self.session.stop(self.since.elapsed());
        self.until(limits::STOP_WITHIN + SLACK, |_| false).await;
        // At least a moment, to notice a process that is gone already.
        let left = limits::STOP_WITHIN.saturating_sub(started.elapsed()).max(Duration::from_millis(500));
        let gone = timeout(left, child.wait()).await.is_ok();
        if !self.seen.replied_to("shutdown") {
            report.fail("It didn't answer when asked to stop.");
        } else if !gone {
            report.fail("It didn't stop within 5 seconds, so the app would end it.");
        } else {
            report.ok("It stopped when asked");
        }
    }

    fn sum_up(&self, report: &mut Report) {
        if self.seen.broke.is_empty() {
            if self.seen.ready.is_some() {
                report.ok("It kept to the rules");
            }
        } else {
            for what in &self.seen.broke {
                report.fail(what);
            }
        }
        for line in &self.seen.log {
            println!("      its log: {line}");
        }
    }

    fn still_there(&self) -> Option<()> {
        self.seen.over.is_none().then_some(())
    }

    /// Waits for the end of a call. None when the plugin is gone.
    async fn answer(&mut self, call: Result<u64, RpcError>, within: Duration) -> Option<Answer> {
        let call = match call {
            Ok(call) => call,
            Err(error) => {
                self.still_there()?;
                return Some(Answer::Wrong(error.message));
            }
        };
        self.until(within + SLACK, |s| s.answers.contains_key(&call)).await;
        // The session also ends a call itself, when its time is up or the plugin is gone.
        if !self.seen.replied.contains(&call) {
            self.still_there()?;
            return Some(Answer::Wrong(format!("it didn't answer within {} seconds.", within.as_secs())));
        }
        Some(match self.seen.answers.get(&call)? {
            Ok(()) => Answer::Done,
            Err(e) if e.code == code::OFFLINE || e.code == code::NEEDS_SETUP => Answer::Away(e.message.clone()),
            Err(e) => Answer::Wrong(format!("it answered with an error: {}", e.message)),
        })
    }

    /// Talks until `done`, until the plugin is gone, or until the time is up.
    async fn until(&mut self, within: Duration, done: impl Fn(&Seen) -> bool) {
        let end = Instant::now() + within;
        while !done(&self.seen) && self.seen.over.is_none() && Instant::now() < end {
            self.pump(end).await;
        }
    }

    async fn pump(&mut self, end: Instant) {
        self.session.tick(self.since.elapsed());
        self.settle();
        if self.session.is_over() {
            return;
        }
        let wake = self.session.wake_at().map_or(end, |at| end.min(self.since + at));
        let mut chunk = [0; 4096];
        enum Did {
            Wrote(std::io::Result<usize>),
            Read(std::io::Result<usize>),
            Waited,
        }
        let did = tokio::select! {
            wrote = self.writer.write(&self.unsent), if !self.unsent.is_empty() => Did::Wrote(wrote),
            read = self.reader.read(&mut chunk) => Did::Read(read),
            () = sleep_until(wake) => Did::Waited,
        };
        match did {
            Did::Wrote(Ok(n)) if n > 0 => drop(self.unsent.drain(..n)),
            // Reading says when it is gone, after what it still had to say.
            Did::Wrote(_) => self.unsent.clear(),
            Did::Read(Ok(n)) if n > 0 => {
                for piece in chunk[..n].split_inclusive(|b| *b == b'\n') {
                    self.heard(piece);
                }
            }
            Did::Read(_) => self.session.closed(),
            Did::Waited => {}
        }
        self.settle();
    }

    /// Takes what the session has to say when it isn't about a line of the plugin's.
    fn settle(&mut self) {
        self.collect();
        self.events();
        self.collect();
    }

    /// At most one line ends in `piece`, so what the session does now is about that line.
    fn heard(&mut self, piece: &[u8]) {
        self.settle();
        self.line.extend_from_slice(piece);
        let said = piece.ends_with(b"\n").then(|| {
            let line = std::mem::take(&mut self.line);
            Message::parse(String::from_utf8_lossy(&line).trim_end())
        });
        let now = self.since.elapsed();
        self.session.received(piece, now);
        let refused = self.collect();
        let logs = self.events();
        // Our own answers. A "no" from us, such as "no USB device", isn't the plugin's fault.
        self.collect();
        let Some(said) = said else { return };

        let own_log = matches!(&said, Ok(Message::Notification { method, params: p })
            if method == ToHost::Log.as_str() && params::<msg::Log>(p.clone()).is_ok());
        let ignored = !own_log && !logs.is_empty();
        for (level, text) in logs {
            if !own_log {
                self.seen.broke(format!("The app ignored something it sent: {text}"));
            } else if self.seen.log.len() < MOST_SHOWN {
                let level = match level {
                    LogLevel::Info => "info",
                    LogLevel::Warning => "warning",
                    LogLevel::Error => "error",
                };
                self.seen.log.push(format!("{level}: {text}"));
            }
        }
        // While it stops, a late request is refused. That is a race, not a fault.
        if self.seen.stopping && !matches!(said, Ok(Message::Reply { .. })) {
            return;
        }
        match said {
            Ok(Message::Request { method, .. }) => {
                let method = ToHost::find(&method).map_or("something", ToHost::as_str);
                for why in refused {
                    self.seen.broke(format!("It asked for {method} and was refused: {why}"));
                }
            }
            Ok(Message::Notification { method, params: p }) => {
                if self.notifications.allow(now).is_err() {
                    self.seen.broke("It sent more than 100 notifications in one second.".into());
                }
                if self.seen.ready.is_none() && method != ToHost::Log.as_str() {
                    self.seen.broke("It sent news before it answered hello, so the app ignored it.".into());
                } else if method == ToHost::StateUpdate.as_str()
                    && !ignored
                    && let Ok(update) = params::<msg::StateUpdate>(p)
                    && update.capability == CapabilityKind::Light
                {
                    self.seen.updated.insert(update.device);
                }
            }
            Ok(Message::Reply { id, .. }) => {
                if self.seen.asked.contains_key(&id) {
                    self.seen.replied.insert(id);
                } else {
                    self.seen.broke("It answered a question nobody asked.".into());
                }
            }
            Err(_) => {
                for why in refused {
                    self.seen.broke(format!("It sent a line that isn't right: {why}"));
                }
            }
        }
    }

    /// Queues what the session wants sent. Returns the refusals among it.
    fn collect(&mut self) -> Vec<String> {
        let mut refused = Vec::new();
        while let Some(line) = self.session.next_output() {
            match Message::parse(String::from_utf8_lossy(&line).trim_end()) {
                Ok(Message::Request { id, method, .. }) => {
                    self.seen.asked.insert(id, method);
                }
                Ok(Message::Reply { result: Err(error), .. }) => refused.push(error.message),
                _ => {}
            }
            self.unsent.extend(line);
        }
        refused
    }

    /// Takes in the session's news and answers what the plugin asks. Returns the log lines.
    fn events(&mut self) -> Vec<(LogLevel, String)> {
        let mut logs = Vec::new();
        while let Some(event) = self.session.next_event() {
            match event {
                Event::Ready { sdk } => self.seen.ready = Some(sdk),
                Event::Added { device, name, capabilities, .. } => {
                    self.seen.devices.insert(device.local().to_owned(), (device, name, capabilities));
                }
                Event::Removed(device) => {
                    self.seen.devices.remove(device.local());
                }
                Event::Light { device, state } => {
                    self.seen.lights.insert(device.local().to_owned(), state);
                }
                Event::Log { level, text } => logs.push((level, text)),
                Event::Asks { id, ask } => {
                    // Nothing real: no secret was typed in, nothing is saved and no USB device is plugged in.
                    let answer = match ask {
                        Ask::SecretGet(_) => Ok(json!(msg::Secret { value: None })),
                        Ask::SecretSet(_) | Ask::Notify(_) => Ok(json!({})),
                        Ask::HidList => Ok(json!(msg::HidDevices { devices: Vec::new() })),
                        Ask::HidRequest(_) => Err(RpcError::new(code::OFFLINE, "A test has no USB device.")),
                        Ask::Service(_) => Err(RpcError::new(code::OFFLINE, "A test has no other program to talk to.")),
                    };
                    self.session.answer(id, answer);
                }
                Event::Answered { call, result } => {
                    self.seen.answers.insert(call, result);
                }
                Event::Over(ending) => self.seen.over = Some(ending),
                Event::Health { .. }
                | Event::Battery { .. }
                | Event::Pointer { .. }
                | Event::Network { .. }
                | Event::Zones { .. }
                | Event::Switch { .. }
                | Event::Appliance { .. }
                | Event::Happened { .. } => {}
            }
        }
        logs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_the_plugin_kit_of_today() {
        let kit = include_str!("../../cs-plugin-sdk/Cargo.toml");
        assert!(kit.contains(&format!("version = \"{SDK}\"")), "raise SDK here and in cs-core together");
    }
}
