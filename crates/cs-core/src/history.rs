//! Readings over time, on disk. `cs-history` decides what is kept, at most 90 days or 50 MB. This stores its blocks,
//! one file each, so that a damaged file costs only its own block. Only numbers and ids go in: no names of devices,
//! programs or windows.
//!
//! [`Keeper`] does the work and is told the time. [`Recorder`] runs one on a thread of its own, so the core never waits
//! for the disk. Readings are written once a minute, so a crash loses that much at most.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_history::{BlockId, History, Limits, Query, Seconds};
use cs_ipc::core::Ask;
use cs_ipc::history::{DeviceReading, HistoryList, HistoryPoint, HistoryRange, MOST_SERIES, RangeAsk, Series, Spread};
use cs_ipc::rpc::{self, RpcError};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::store::{read_up_to, replace, save_keeps_history};

const SAVE_EVERY: Seconds = 60;
/// Without new readings there is only age to look after.
const SAVE_EVERY_QUIET: Seconds = 60 * 60;
/// Far more than a block can be. A larger file is damaged, and isn't read to its end.
const LONGEST_BLOCK: u64 = 16 * 1024 * 1024;
/// Readings are taken once a second. A longer silence than this is a gap.
const QUIET: Seconds = 5;
/// Questions and readings that wait for the disk. More are refused, so nobody can pile up work.
const WAITING: usize = 16;

pub struct Keeper {
    /// The core's data folder.
    data: PathBuf,
    on: bool,
    /// The file that says so couldn't be read, so it is left as it is.
    unread: bool,
    history: History,
    /// Files that couldn't be read. Nothing writes over them or deletes them.
    locked: BTreeSet<BlockId>,
    /// There are readings that aren't saved yet.
    fresh: bool,
    saved_at: Seconds,
    /// What is in memory may not be what is on disk. It is read again before anything more is recorded.
    lost: bool,
}

impl Keeper {
    /// `on` is what [`crate::store::Store::keeps_history`] read, or None when it couldn't.
    pub fn open(data: PathBuf, on: Option<bool>, now: Seconds) -> Self {
        let (on, unread) = (on.unwrap_or(false), on.is_none());
        let history = History::new(Limits::default());
        let locked = BTreeSet::new();
        let mut keeper = Self { data, on, unread, history, locked, fresh: false, saved_at: now, lost: true };
        keeper.load();
        keeper
    }

    fn load(&mut self) {
        let folder = self.folder();
        // A folder that can't be listed is tried again later.
        let Ok(ids) = blocks(&folder) else { return };
        let mut locked = BTreeSet::new();
        let read = ids.into_iter().filter_map(|id| match read_block(&folder, id) {
            Ok(bytes) => bytes.map(|bytes| (id, bytes)),
            Err(_) => {
                locked.insert(id);
                None
            }
        });
        // Damaged blocks are deleted by the next save. A newer version's are left alone.
        let (history, _) = History::load(Limits::default(), read);
        (self.history, self.locked, self.lost, self.fresh) = (history, locked, false, false);
    }

    /// Readings of this moment, by the names [`name_of`] gives.
    pub fn add(&mut self, now: Seconds, values: &[(String, f64)]) {
        if !self.on || self.lost {
            return;
        }
        for (name, value) in values {
            // Refused only when there are more series than a PC has. Then that one is left out.
            self.fresh |= self.history.add(now, name, Some(*value)).is_ok();
        }
    }

    /// Call it every few seconds. It saves when that is due.
    pub fn tick(&mut self, now: Seconds) {
        self.history.tick(now);
        let every = if self.fresh || self.lost { SAVE_EVERY } else { SAVE_EVERY_QUIET };
        if now.abs_diff(self.saved_at) >= every {
            self.save(now);
        }
    }

    pub fn save(&mut self, now: Seconds) {
        self.saved_at = now;
        if self.lost {
            return self.load();
        }
        let folder = self.folder();
        let changes = self.history.save(|id| read_block(&folder, id).ok().flatten());
        self.fresh = false;
        let open = |id: &BlockId| !self.locked.contains(id);
        // Written first and deleted last, so that a crash in between loses nothing.
        let done = changes
            .write
            .iter()
            .filter(|(id, _)| open(id))
            .try_for_each(|(id, bytes)| replace(&folder.join(file_name(*id)), bytes))
            .and_then(|()| changes.delete.iter().filter(|id| open(id)).try_for_each(|id| remove(&folder.join(file_name(*id)))));
        self.lost = done.is_err();
    }

    pub fn list(&self) -> HistoryList {
        // A name that means nothing to this version is never sent.
        let series = self.history.series().into_iter().filter_map(series_of).take(MOST_SERIES).collect();
        HistoryList { on: self.on, bytes: self.history.stored_bytes(), series }
    }

    pub fn range(&self, ask: &RangeAsk) -> HistoryRange {
        let (name, folder) = (name_of(ask.series()), self.folder());
        let (from, to) = (ask.from(), ask.to());
        let query = Query { series: &name, from, to, max_points: ask.points().into(), quiet: QUIET };
        let points = self.history.points(&query, |id| read_block(&folder, id).ok().flatten());
        let points = points.into_iter().map(|p| HistoryPoint {
            start: p.start,
            end: p.end,
            values: p.values.map(|v| Spread { min: v.min, max: v.max, mean: v.mean }),
            gap_before: p.gap_before,
            gap_inside: p.gap_inside,
        });
        HistoryRange { series: ask.series().clone(), from, to, points: points.collect() }
    }

    /// Off stops the recording. What is there stays, and still ages.
    pub fn keep(&mut self, on: bool, now: Seconds) -> io::Result<()> {
        if !on && self.on {
            self.save(now);
            // Off at once, even if that can't be written down.
            self.on = false;
        }
        if self.unread {
            return Err(io::Error::other("history.json couldn't be read, so it is left as it is"));
        }
        save_keeps_history(&self.data, on)?;
        self.on = on;
        Ok(())
    }

    /// Every block, also a newer version's. Files that aren't ours stay.
    pub fn delete_all(&mut self) -> io::Result<()> {
        let folder = self.folder();
        self.history = History::new(Limits::default());
        self.locked.clear();
        self.fresh = false;
        let done = ours(&folder).and_then(|files| files.iter().try_for_each(|file| remove(file)));
        // What couldn't be deleted is still there, and is shown again.
        self.lost = done.is_err();
        if self.lost {
            self.load();
        }
        done
    }

    /// Answers one of the pipe's questions about the history.
    pub fn answer(&mut self, ask: Ask, now: Seconds) -> Result<Value, RpcError> {
        let failed = |what: &str, why: io::Error| RpcError::new(rpc::code::INTERNAL, format!("It couldn't be {what}: {why}"));
        match ask {
            Ask::HistoryList(_) => Ok(json!(self.list())),
            Ask::HistoryRange(range) => Ok(json!(self.range(&range))),
            Ask::KeepHistory(keep) => {
                self.keep(keep.on, now).map_err(|why| failed("saved", why))?;
                Ok(json!(self.list()))
            }
            Ask::DeleteHistory(_) => {
                self.delete_all().map_err(|why| failed("deleted", why))?;
                Ok(json!(self.list()))
            }
            _ => Err(RpcError::new(rpc::code::INTERNAL, "That isn't about the history.")),
        }
    }

    fn folder(&self) -> PathBuf {
        self.data.join("history")
    }
}

/// How a series is named inside the blocks.
pub fn name_of(series: &Series) -> String {
    match series {
        Series::Device { device, reading } => {
            let reading = match reading {
                DeviceReading::Battery => "battery",
                DeviceReading::Watts => "watts",
                DeviceReading::PlugCelsius => "plugCelsius",
                DeviceReading::Signal => "signal",
                DeviceReading::Clients => "clients",
            };
            format!("d/{device}/{reading}")
        }
        Series::Pc { name } => format!("p/{}", name.as_str()),
    }
}

fn series_of(name: &str) -> Option<Series> {
    if let Some(sensor) = name.strip_prefix("p/") {
        return Some(Series::Pc { name: sensor.to_owned().try_into().ok()? });
    }
    let (device, reading) = name.strip_prefix("d/")?.rsplit_once('/')?;
    let reading = serde_json::from_value(Value::String(reading.to_owned())).ok()?;
    Some(Series::Device { device: device.parse().ok()?, reading })
}

fn file_name(id: BlockId) -> String {
    format!("{}-{}-{}.blk", id.version, id.level, id.start)
}

/// Only a name written the one way we write it.
fn block_of(name: &str) -> Option<BlockId> {
    let mut parts = name.strip_suffix(".blk")?.split('-');
    let version = parts.next()?.parse().ok()?;
    let level = parts.next()?.parse().ok()?;
    let start = parts.next()?.parse().ok()?;
    let id = BlockId { version, level, start };
    (file_name(id) == name).then_some(id)
}

/// The blocks, and what a save that was cut off left behind.
fn ours(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        let block = name.strip_suffix(".new").map_or(name.clone(), |stem| format!("{stem}.blk"));
        if block_of(&block).is_some() && entry.file_type()?.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

fn blocks(folder: &Path) -> io::Result<Vec<BlockId>> {
    Ok(ours(folder)?.iter().filter_map(|file| block_of(file.file_name()?.to_str()?)).collect())
}

fn read_block(folder: &Path, id: BlockId) -> io::Result<Option<Vec<u8>>> {
    read_up_to(&folder.join(file_name(id)), LONGEST_BLOCK)
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

enum Job {
    Add(Vec<(String, f64)>),
    /// Boxed: a request can hold two whole scenes, and a reading waits in the same queue.
    Ask(Box<Ask>, oneshot::Sender<Result<Value, RpcError>>),
}

/// A [`Keeper`] on a thread of its own. Dropping it saves what isn't saved yet, and waits for that.
pub struct Recorder {
    jobs: Option<mpsc::SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// None when there is no thread to be had. Then there is no history.
    pub fn start(data: PathBuf, on: Option<bool>) -> Option<Self> {
        let (jobs, waiting) = mpsc::sync_channel(WAITING);
        let thread = std::thread::Builder::new().name("history".into()).spawn(move || work(data, on, &waiting)).ok()?;
        Some(Self { jobs: Some(jobs), thread: Some(thread) })
    }

    /// Left out when the disk is far behind: that shows as a gap.
    pub fn add(&self, values: Vec<(String, f64)>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.try_send(Job::Add(values));
        }
    }

    pub fn ask(&self, ask: Ask, answer: oneshot::Sender<Result<Value, RpcError>>) {
        let Some(jobs) = &self.jobs else { return };
        if let Err(TrySendError::Full(Job::Ask(_, answer)) | TrySendError::Disconnected(Job::Ask(_, answer))) =
            jobs.try_send(Job::Ask(Box::new(ask), answer))
        {
            let busy = RpcError::new(rpc::code::INTERNAL, "The history is busy. Try again in a moment.");
            let _ = answer.send(Err(busy));
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Without a sender the thread saves and ends.
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn unix_now() -> Seconds {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn work(data: PathBuf, on: Option<bool>, jobs: &mpsc::Receiver<Job>) {
    let mut keeper = Keeper::open(data, on, unix_now());
    loop {
        match jobs.recv_timeout(Duration::from_secs(5)) {
            Ok(Job::Add(values)) => keeper.add(unix_now(), &values),
            Ok(Job::Ask(ask, answer)) => {
                // Whoever asked may have gone.
                let _ = answer.send(keeper.answer(*ask, unix_now()));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        keeper.tick(unix_now());
    }
    keeper.save(unix_now());
}

#[cfg(test)]
mod tests {
    use cs_ipc::history::Keep;

    use super::*;
    use crate::store::{Store, Vault};

    const T0: Seconds = 1_800_000_000;

    /// No secret is kept here.
    struct NoVault;
    impl Vault for NoVault {
        fn seal(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
        fn open(&self, _: &[u8], _: &[u8]) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// A data folder of its own.
    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("controlspawn-history-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        /// As the core does it.
        fn open(&self, now: Seconds) -> Keeper {
            let on = Store::new(self.0.clone(), NoVault).keeps_history().ok();
            Keeper::open(self.0.clone(), on, now)
        }
        fn files(&self) -> Vec<String> {
            let Ok(entries) = fs::read_dir(self.0.join("history")) else { return Vec::new() };
            let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn battery() -> Series {
        Series::Device { device: "com.example.mouse:usb/1".parse().unwrap(), reading: DeviceReading::Battery }
    }
    fn reading(value: f64) -> [(String, f64); 1] {
        [(name_of(&battery()), value)]
    }
    /// The highest of each point.
    fn highs(keeper: &Keeper, from: Seconds, to: Seconds) -> Vec<f32> {
        let range = keeper.range(&RangeAsk::new(battery(), from, to, 1000).unwrap());
        // What the core sends is what the window takes.
        assert_eq!(serde_json::from_value::<HistoryRange>(json!(range)).unwrap(), range);
        range.points.iter().filter_map(|p| p.values).map(|v| v.max).collect()
    }
    /// Two blocks on disk, ten minutes apart.
    fn two_blocks(folder: &Folder) {
        let mut keeper = folder.open(T0);
        keeper.add(T0, &reading(10.0));
        keeper.add(T0 + 600, &reading(20.0));
        keeper.save(T0 + 600);
    }

    #[test]
    fn readings_are_written_in_batches_and_are_there_after_a_restart() {
        let folder = Folder::new("batches");
        let mut keeper = folder.open(T0);
        keeper.add(T0, &reading(80.0));
        keeper.tick(T0 + SAVE_EVERY - 1);
        assert!(folder.files().is_empty(), "not each second");
        assert_eq!(highs(&keeper, T0, T0 + 100), [80.0], "and still shown");
        keeper.tick(T0 + SAVE_EVERY);
        assert_eq!(folder.files(), ["1-0-1800000000.blk", "1-255-0.blk"]);
        let again = folder.open(T0 + 100);
        assert_eq!(highs(&again, T0, T0 + 100), [80.0]);
        let list = again.list();
        assert_eq!((list.on, list.series), (true, vec![battery()]));
        assert!(list.bytes > 0);
    }

    #[test]
    fn nothing_is_written_without_a_reading() {
        let folder = Folder::new("nothing");
        let mut keeper = folder.open(T0);
        keeper.add(T0, &[]);
        keeper.tick(T0 + SAVE_EVERY_QUIET);
        keeper.save(T0 + SAVE_EVERY_QUIET);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_file_loses_only_its_part() {
        let folder = Folder::new("damaged");
        for damage in ["flipped", "cut", "empty"] {
            two_blocks(&folder);
            let file = folder.0.join("history").join("1-0-1800000000.blk");
            let mut bytes = fs::read(&file).unwrap();
            match damage {
                "flipped" => bytes[30] ^= 1,
                "cut" => bytes.truncate(9),
                _ => bytes.clear(),
            }
            fs::write(&file, bytes).unwrap();
            let mut keeper = folder.open(T0 + 700);
            assert_eq!(highs(&keeper, T0, T0 + 700), [20.0], "{damage}");
            keeper.save(T0 + 700);
            assert!(!file.exists(), "{damage}");
            assert_eq!(highs(&keeper, T0, T0 + 700), [20.0], "{damage}");
        }
    }

    #[test]
    fn what_this_version_doesn_t_know_is_never_sent() {
        let folder = Folder::new("unknown");
        let mut keeper = folder.open(T0);
        for name in ["program/game.exe", "d/com.example.mouse:1/password", "d/no colon/battery", "p/two words"] {
            keeper.add(T0, &[(name.to_owned(), 1.0)]);
        }
        keeper.add(T0, &reading(50.0));
        keeper.save(T0);
        fs::write(folder.0.join("history").join("2-0-1800000000.blk"), "newer").unwrap();
        fs::write(folder.0.join("history").join("notes.txt"), "not ours").unwrap();
        fs::write(folder.0.join("history").join("1-0-01800000000.blk"), "not ours").unwrap();
        let mut keeper = folder.open(T0 + 1);
        assert_eq!(keeper.list().series, [battery()]);
        keeper.save(T0 + 1);
        assert_eq!(folder.files().len(), 5, "what we can't use stays");

        keeper.delete_all().unwrap();
        assert_eq!(folder.files(), ["1-0-01800000000.blk", "notes.txt"]);
        assert_eq!((keeper.list().bytes, keeper.list().series.len()), (0, 0));
        assert!(highs(&keeper, T0, T0 + 10).is_empty());
    }

    #[test]
    fn off_records_nothing_and_is_remembered() {
        let folder = Folder::new("off");
        let mut keeper = folder.open(T0);
        keeper.add(T0, &reading(1.0));
        keeper.keep(false, T0 + 1).unwrap();
        keeper.add(T0 + 2, &reading(2.0));
        assert_eq!(highs(&keeper, T0, T0 + 10), [1.0], "what was there stays");
        let mut keeper = folder.open(T0 + 3);
        keeper.add(T0 + 3, &reading(3.0));
        assert!(!keeper.list().on);
        assert_eq!(highs(&keeper, T0, T0 + 10), [1.0]);
        keeper.keep(true, T0 + 4).unwrap();
        keeper.add(T0 + 4, &reading(4.0));
        assert_eq!(highs(&keeper, T0, T0 + 10), [1.0, 4.0]);

        for damaged in ["{", "[]", r#"{"on":"yes"}"#] {
            fs::write(folder.0.join("history.json"), damaged).unwrap();
            assert!(!folder.open(T0).list().on, "{damaged}");
        }

        // One that couldn't be read isn't written over.
        fs::write(folder.0.join("history.json"), "left").unwrap();
        let mut keeper = Keeper::open(folder.0.clone(), None, T0);
        assert!(!keeper.list().on && keeper.keep(true, T0).is_err() && !keeper.list().on);
        assert_eq!(fs::read_to_string(folder.0.join("history.json")).unwrap(), "left");
    }

    #[test]
    fn a_save_that_fails_is_read_again_before_more_is_recorded() {
        let folder = Folder::new("fails");
        let mut keeper = folder.open(T0);
        let in_the_way = folder.0.join("history").join("1-0-1800000000.new");
        fs::create_dir_all(&in_the_way).unwrap();
        keeper.add(T0, &reading(1.0));
        keeper.save(T0);
        keeper.add(T0 + 1, &reading(2.0));
        assert!(keeper.lost);
        fs::remove_dir(in_the_way).unwrap();
        keeper.tick(T0 + SAVE_EVERY);
        keeper.add(T0 + SAVE_EVERY, &reading(3.0));
        keeper.save(T0 + SAVE_EVERY);
        assert_eq!(highs(&folder.open(T0 + 100), T0, T0 + 100), [3.0]);
    }

    #[test]
    fn the_thread_answers_and_saves_when_it_ends() {
        let folder = Folder::new("thread");
        let recorder = Recorder::start(folder.0.clone(), Some(true)).unwrap();
        recorder.add(reading(7.0).into());
        let (answer, answered) = oneshot::channel();
        recorder.ask(Ask::HistoryList(Default::default()), answer);
        let list: HistoryList = serde_json::from_value(answered.blocking_recv().unwrap().unwrap()).unwrap();
        assert_eq!(list.series, [battery()]);
        drop(recorder);
        assert_eq!(folder.files().len(), 2);
    }

    #[test]
    fn the_thread_doesn_t_write_over_a_choice_that_couldn_t_be_read() {
        let folder = Folder::new("thread-unread");
        let file = folder.0.join("history.json");
        fs::write(&file, "left").unwrap();
        let recorder = Recorder::start(folder.0.clone(), None).unwrap();
        let (answer, answered) = oneshot::channel();
        recorder.ask(Ask::KeepHistory(Keep { on: true }), answer);
        assert!(answered.blocking_recv().unwrap().is_err());
        drop(recorder);
        assert_eq!(fs::read_to_string(&file).unwrap(), "left");
    }
}
