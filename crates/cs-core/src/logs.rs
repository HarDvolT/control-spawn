//! The core's log: one file for each day, kept for a week, `core-2026-12-31.log`. Days and times are UTC.
//!
//! No key, password, address or device id goes in. What the user typed in is told to [`Logs::hide`], and what only
//! looks like such a thing is hidden too, because a plugin can say anything.
//!
//! A thread of its own writes, so that a slow or full disk holds up nothing. What can't be written is lost. Plugins
//! have a smaller part of each day's file and of the queue, so that one that never stops can't push out the core's own
//! lines.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cs_model::PluginId;

use crate::words::plain;

/// Today's and the six before it.
const DAYS: u64 = 7;
const DAY: u64 = 24 * 60 * 60;
/// Lines that wait for the disk, and how many of them may be a plugin's. More are dropped.
const WAITING: usize = 1024;
const PLUGINS_WAITING: usize = 768;
/// The core's own lines are also printed, where a service keeps them in `core.log`. Not without end.
const PRINTED: usize = 1000;
/// Shorter, and ordinary words would be hidden. The plugin host has the same limit.
const SHORTEST_HIDDEN: usize = 4;
/// For each plugin, the newest ones. One that saves a new secret all the time must not fill the memory.
const MOST_HIDDEN: usize = 64;
const HIDDEN: &str = "[hidden]";

#[derive(Debug, Clone, Copy)]
struct Limits {
    /// How long a day's file may get.
    file: u64,
    /// Plugins' lines only go in while the file is shorter than this. The rest is the core's.
    plugins: u64,
    /// What one plugin may add in a day, so that it leaves room for the others.
    each: u64,
}

const LIMITS: Limits = Limits { file: 10 << 20, plugins: 6 << 20, each: 2 << 20 };

enum Told {
    Line { from: Option<PluginId>, unix: u64, text: String },
    Flush(SyncSender<()>),
}

#[derive(Debug)]
struct To {
    folder: PathBuf,
    told: SyncSender<Told>,
    plugins_waiting: Arc<AtomicUsize>,
}

type Secrets = BTreeMap<PluginId, VecDeque<String>>;

/// Where to log. Without a folder nothing is kept, but [`Logs::clean`] still works.
#[derive(Clone, Default)]
pub struct Logs {
    hidden: Arc<Mutex<Secrets>>,
    to: Option<Arc<To>>,
}

// Written by hand, so that `{:?}` can't print what is to be hidden.
impl fmt::Debug for Logs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Logs({:?})", self.folder())
    }
}

impl Logs {
    /// Writes into this folder, and prints the core's own lines to `print` too.
    pub fn into_folder(folder: PathBuf, print: impl Write + Send + 'static) -> Self {
        let (told, lines) = sync_channel(WAITING);
        let plugins_waiting = Arc::new(AtomicUsize::new(0));
        let writer = Writer::new(folder.clone(), LIMITS);
        let waiting = plugins_waiting.clone();
        let writes = std::thread::Builder::new().name("logs".into()).spawn(move || write(writer, &lines, &waiting, print));
        let to = writes.is_ok().then(|| Arc::new(To { folder, told, plugins_waiting }));
        let logs = Self { hidden: Arc::default(), to };
        logs.say(format!("The core {} started. Times are UTC.", env!("CARGO_PKG_VERSION")));
        logs
    }

    pub fn folder(&self) -> Option<&Path> {
        self.to.as_ref().map(|to| to.folder.as_path())
    }

    /// One of the core's own lines. Never waits.
    pub fn say(&self, line: impl AsRef<str>) {
        if let Some(to) = &self.to {
            let _ = to.told.try_send(Told::Line { from: None, unix: unix(), text: self.clean(line.as_ref()) });
        }
    }

    /// A plugin's line, or one that only came about because of what it did. Never waits.
    pub fn plugin(&self, plugin: &PluginId, line: impl AsRef<str>) {
        let Some(to) = &self.to else { return };
        if to.plugins_waiting.fetch_add(1, Ordering::Relaxed) < PLUGINS_WAITING {
            let text = self.clean(line.as_ref());
            let line = Told::Line { from: Some(plugin.clone()), unix: unix(), text };
            if to.told.try_send(line).is_ok() {
                return;
            }
        }
        to.plugins_waiting.fetch_sub(1, Ordering::Relaxed);
    }

    /// From now on this text is in no line. For what was typed in for a plugin, and what it keeps.
    pub fn hide(&self, plugin: &PluginId, secret: &str) {
        let secret = secret.trim();
        if secret.chars().count() < SHORTEST_HIDDEN {
            return;
        }
        let mut hidden = self.all_hidden();
        let kept = hidden.entry(plugin.clone()).or_default();
        kept.retain(|known| known != secret);
        kept.push_back(secret.to_owned());
        if kept.len() > MOST_HIDDEN {
            kept.pop_front();
        }
    }

    /// The line as it may be written down.
    pub fn clean(&self, line: &str) -> String {
        let mut secrets: Vec<String> = self.all_hidden().values().flatten().cloned().collect();
        // Longest first, or one that holds another would leave its tail behind.
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let known = secrets.iter().fold(line.to_owned(), |line, secret| without(&line, secret));
        // Cut short only at the end, or half a key could be left.
        plain(&without_telling_words(&known))
    }

    /// Waits until what was said so far is written, at most this long.
    pub fn flush(&self, within: Duration) -> bool {
        let Some(to) = &self.to else { return true };
        let (done, told) = sync_channel(1);
        let until = std::time::Instant::now() + within;
        let mut ask = Told::Flush(done);
        // The queue may be full just now.
        while let Err(full) = to.told.try_send(ask) {
            let std::sync::mpsc::TrySendError::Full(back) = full else { return false };
            if std::time::Instant::now() >= until {
                return false;
            }
            ask = back;
            std::thread::sleep(Duration::from_millis(10));
        }
        told.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).is_ok()
    }

    fn all_hidden(&self) -> MutexGuard<'_, Secrets> {
        self.hidden.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Every place where `secret` stands, whatever its capitals.
fn without(line: &str, secret: &str) -> String {
    // Only ASCII changes its case here, so every letter keeps its place.
    let (low, secret) = (line.to_ascii_lowercase(), secret.to_ascii_lowercase());
    let mut out = String::new();
    let mut from = 0;
    for (at, found) in low.match_indices(&secret) {
        out += &line[from..at];
        out += HIDDEN;
        from = at + found.len();
    }
    out + &line[from..]
}

/// Hides each word that looks like an address, a key or a device's id.
fn without_telling_words(line: &str) -> String {
    let between = |c: char| c.is_whitespace() || c.is_control() || "\"'`()[]{}<>,;=|".contains(c);
    let mut out = String::new();
    for piece in line.split_inclusive(between) {
        let word = piece.strip_suffix(between).unwrap_or(piece);
        let end = &piece[word.len()..];
        let bare = word.trim_end_matches(['.', '!', '?']);
        if is_code_place(bare) {
            // Each name of the path by itself. The whole often looks like a key, and then a panic doesn't say where.
            for part in word.split_inclusive(['/', '\\']) {
                let name = part.strip_suffix(['/', '\\']).unwrap_or(part);
                if tells(name) {
                    out += HIDDEN;
                    out += &part[name.len()..];
                } else {
                    out += part;
                }
            }
        } else if tells(bare) {
            out += HIDDEN;
            out += &word[bare.len()..];
        } else {
            out += word;
        }
        out += end;
    }
    out
}

/// `src\lib.rs:7:9`, as a panic says it. Not a web address that ends like that.
fn is_code_place(word: &str) -> bool {
    let mut parts = word.trim_end_matches(':').rsplitn(3, ':');
    let number = |part: Option<&str>| part.is_some_and(|part| part.parse::<u32>().is_ok());
    number(parts.next()) && number(parts.next()) && parts.next().is_some_and(|file| file.ends_with(".rs") && !file.contains("//"))
}

fn tells(word: &str) -> bool {
    // A web address, or somebody's e-mail.
    let link = word.contains("://") || word.split_once('@').is_some_and(|(_, host)| host.contains('.'));
    link || has_ip4(word)
        || is_ip6(word)
        || has_hardware_address(word)
        || is_device_id(word)
        || is_home_name(word)
        || is_key(word)
}

fn has_ip4(word: &str) -> bool {
    word.split(|c: char| !c.is_ascii_digit() && c != '.').any(|numbers| {
        let parts: Vec<&str> = numbers.split('.').collect();
        parts.windows(4).any(|four| four.iter().all(|part| part.len() <= 3 && part.parse::<u8>().is_ok()))
    })
}

fn is_ip6(word: &str) -> bool {
    let address = word.split('%').next().unwrap_or_default();
    let colons = address.matches(':').count();
    address.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        && address.chars().any(|c| c.is_ascii_hexdigit())
        && (address.contains("::") || colons >= 5)
}

/// Twelve hex digits: in six pairs, in three fours (`0000.5e00.5301`), or in one go with a digit among them.
fn has_hardware_address(word: &str) -> bool {
    let hex = |part: &str, length: usize| part.len() == length && part.bytes().all(|b| b.is_ascii_hexdigit());
    let digit = |part: &&str| part.bytes().any(|b| b.is_ascii_digit());
    let parts: Vec<&str> = word.split([':', '-', '.']).collect();
    parts.windows(6).any(|six| six.iter().all(|pair| hex(pair, 2)))
        || parts.windows(3).any(|three| three.iter().all(|four| hex(four, 4)) && three.iter().any(digit))
        || word.split(|c: char| !c.is_ascii_alphanumeric()).any(|run| hex(run, 12) && digit(&run))
}

/// `<plugin>:<the device>`. Two dots, so that `main.rs:12` in a plugin's panic stays.
fn is_device_id(word: &str) -> bool {
    word.split_once(':').is_some_and(|(plugin, device)| {
        !device.is_empty() && plugin.matches('.').count() >= 2 && plugin.parse::<PluginId>().is_ok()
    })
}

/// A name that only means something on the home network.
fn is_home_name(word: &str) -> bool {
    let host = word.split([':', '/']).next().unwrap_or_default().to_ascii_lowercase();
    [".local", ".lan", ".home", ".arpa", ".internal", ".fritz.box"]
        .iter()
        .any(|end| host.ends_with(end) && host.len() > end.len())
}

/// Sixteen or more letters and digits in one go, with a digit among them. Words don't look like that; keys, tokens and
/// serial numbers do.
fn is_key(word: &str) -> bool {
    word.split(|c: char| !c.is_ascii_alphanumeric() && !"+/_-".contains(c))
        .any(|run| run.len() >= 16 && run.bytes().any(|b| b.is_ascii_digit()))
}

/// Until nobody can say anything any more.
fn write(mut writer: Writer, lines: &Receiver<Told>, plugins_waiting: &AtomicUsize, mut print: impl Write) {
    let mut printed = 0;
    while let Ok(told) = lines.recv() {
        match told {
            Told::Line { from, unix, text } => {
                if from.is_some() {
                    plugins_waiting.fetch_sub(1, Ordering::Relaxed);
                }
                writer.line(from.as_ref(), unix, &text);
                if from.is_none() && printed < PRINTED {
                    printed += 1;
                    let _ = writeln!(print, "{text}");
                }
            }
            Told::Flush(done) => {
                let _ = done.try_send(());
            }
        }
    }
}

/// What the writing thread knows.
struct Writer {
    folder: PathBuf,
    limits: Limits,
    /// Days since 1970 of the last line, or none yet.
    day: Option<u64>,
    /// What each plugin has added today.
    used: BTreeMap<PluginId, u64>,
    /// Who was told off today for having no room. None is everybody.
    told_off: Vec<Option<PluginId>>,
    /// So that the same words twice in a row are written once.
    last: (Option<PluginId>, String),
}

impl Writer {
    fn new(folder: PathBuf, limits: Limits) -> Self {
        Self { folder, limits, day: None, used: BTreeMap::new(), told_off: Vec::new(), last: Default::default() }
    }

    fn line(&mut self, from: Option<&PluginId>, unix: u64, text: &str) {
        let day = unix / DAY;
        if self.day != Some(day) {
            self.day = Some(day);
            self.used.clear();
            self.told_off.clear();
            self.last = Default::default();
            prune(&self.folder, day);
        }
        if self.last.0.as_ref() == from && self.last.1 == text {
            return;
        }
        let time = format!("{:02}:{:02}:{:02}", unix % DAY / 3600, unix / 60 % 60, unix % 60);
        let line = match from {
            Some(plugin) => format!("{time} [{plugin}] {text}\n"),
            None => format!("{time} {text}\n"),
        };
        let file = self.folder.join(name(day));
        let length = fs::metadata(&file).map_or(0, |found| found.len());
        let after = length + line.len() as u64;
        if let Some(plugin) = from {
            let used = self.used.get(plugin).copied().unwrap_or_default() + line.len() as u64;
            if after > self.limits.plugins {
                return self.full(None, unix, "Today's log has no more room for what plugins say.");
            }
            if used > self.limits.each {
                let why = format!("Today's log has no more room for what {plugin} says.");
                return self.full(Some(plugin.clone()), unix, &why);
            }
            self.used.insert(plugin.clone(), used);
        }
        if after <= self.limits.file && add(&file, &line).is_ok() {
            self.last = (from.cloned(), text.to_owned());
        }
    }

    /// Says once a day that lines are left out.
    fn full(&mut self, who: Option<PluginId>, unix: u64, why: &str) {
        if !self.told_off.contains(&who) {
            self.told_off.push(who);
            self.line(None, unix, why);
        }
    }
}

fn add(file: &Path, line: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    OpenOptions::new().create(true).append(true).open(file)?.write_all(line.as_bytes())
}

/// Takes away our files of more than a week ago, and any from a day that hasn't come. Other files stay.
fn prune(folder: &Path, today: u64) {
    let Ok(found) = fs::read_dir(folder) else { return };
    for entry in found.flatten() {
        let day = entry.file_name().to_str().and_then(day_of);
        if day.is_some_and(|day| day > today || today - day >= DAYS) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn name(day: u64) -> String {
    // Howard Hinnant's way from a count of days to a date, with years that start in March.
    let days = day + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march = (5 * of_year + 2) / 153;
    let date = of_year - (153 * march + 2) / 5 + 1;
    let month = if march < 10 { march + 3 } else { march - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("core-{year:04}-{month:02}-{date:02}.log")
}

/// The day of one of our files, or None for any other name.
fn day_of(file: &str) -> Option<u64> {
    let date = file.strip_prefix("core-")?.strip_suffix(".log")?;
    let mut parts = date.split('-').map(|part| part.parse::<u64>().ok());
    let (Some(Some(year)), Some(Some(month)), Some(Some(date)), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&date) {
        return None;
    }
    let year = year - u64::from(month <= 2);
    let (era, year_of_era) = (year / 400, year % 400);
    let march = if month > 2 { month - 3 } else { month + 9 };
    let of_year = (153 * march + 2) / 5 + date - 1;
    let day = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + of_year;
    let day = day.checked_sub(719_468)?;
    // Only written as we write it, and only a date that there is.
    (name(day) == file).then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-31, 12:00:00 UTC.
    const NOON: u64 = 1_798_718_400;
    const TODAY: &str = "core-2026-12-31.log";

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("controlspawn-logs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn plugin(name: &str) -> PluginId {
        format!("com.example.{name}").parse().unwrap()
    }

    fn files(folder: &Path) -> Vec<String> {
        let mut files: Vec<String> =
            fs::read_dir(folder).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        files.sort();
        files
    }

    #[test]
    fn a_day_has_its_name_and_a_name_its_day() {
        for (day, file) in [
            (0, "core-1970-01-01.log"),
            (11_016, "core-2000-02-29.log"),
            (NOON / DAY, TODAY),
            (NOON / DAY + 1, "core-2027-01-01.log"),
        ] {
            assert_eq!((name(day).as_str(), day_of(file)), (file, Some(day)));
        }
        for other in [
            "core.log",
            "core-2026-02-30.log",
            "core-2026-13-01.log",
            "core-2026-1-01.log",
            "core-+2026-12-31.log",
            "core-2026-12-31.log.old",
            "core-2026-12-31-1.log",
            "core-99999999999999999999-01-01.log",
            "core-1969-12-31.log",
        ] {
            assert_eq!(day_of(other), None, "{other}");
        }
    }

    #[test]
    fn a_week_is_kept_and_other_files_are_left_alone() {
        let folder = folder("week");
        fs::create_dir_all(&folder).unwrap();
        let today = NOON / DAY;
        for day in today - 9..=today + 1 {
            fs::write(folder.join(name(day)), "old\n").unwrap();
        }
        fs::write(folder.join("notes.txt"), "mine").unwrap();
        fs::write(folder.join("core-2020-02-30.log"), "no day").unwrap();
        let mut writer = Writer::new(folder.clone(), LIMITS);
        writer.line(None, NOON, "Now.");
        let mut kept: Vec<String> = (today - 6..=today).map(name).collect();
        kept.extend(["core-2020-02-30.log".into(), "notes.txt".into()]);
        kept.sort();
        assert_eq!(files(&folder), kept);
        assert_eq!(fs::read_to_string(folder.join(TODAY)).unwrap(), "old\n12:00:00 Now.\n");

        // The next day takes the oldest one along.
        writer.line(None, NOON + DAY, "Now.");
        assert!(!folder.join(name(today - 6)).exists() && folder.join("core-2027-01-01.log").exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_plugin_that_never_stops_leaves_room_for_the_others_and_the_core() {
        let folder = folder("endless");
        let limits = Limits { file: 3000, plugins: 2000, each: 800 };
        let mut writer = Writer::new(folder.clone(), limits);
        let flood = |writer: &mut Writer, who: &str| {
            for i in 0..500 {
                writer.line(Some(&plugin(who)), NOON, &format!("line {i} of {who}"));
            }
        };
        let text = || fs::read_to_string(folder.join(TODAY)).unwrap();
        flood(&mut writer, "a");
        let alone = text().len();
        assert!(alone <= 900, "{alone}");
        assert_eq!(text().matches("no more room for what com.example.a says").count(), 1);
        flood(&mut writer, "b");
        flood(&mut writer, "c");
        flood(&mut writer, "d");
        assert!(text().len() <= 2100, "{}", text().len());
        assert_eq!(text().matches("no more room for what plugins say").count(), 1);
        writer.line(None, NOON, "The core still has its say.");
        assert!(text().ends_with("The core still has its say.\n"));

        // Also after a restart, which forgets who said how much.
        let mut writer = Writer::new(folder.clone(), limits);
        flood(&mut writer, "a");
        assert!(text().len() <= 2200, "{}", text().len());

        // Nor do the core's own go on without end.
        for i in 0..500 {
            writer.line(None, NOON, &format!("core line {i}"));
        }
        assert!((2900..=3000).contains(&text().len()), "{}", text().len());

        // Tomorrow there is room again.
        writer.line(Some(&plugin("a")), NOON + DAY, "Back.");
        assert_eq!(fs::read_to_string(folder.join("core-2027-01-01.log")).unwrap(), "12:00:00 [com.example.a] Back.\n");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_can_t_be_written_stops_nothing() {
        let folder = folder("shut");
        fs::write(&folder, "a file where the folder should be").unwrap();
        let mut writer = Writer::new(folder.clone(), LIMITS);
        writer.line(None, NOON, "Lost.");
        writer.line(Some(&plugin("a")), NOON, "Lost too.");
        fs::remove_file(&folder).unwrap();
        writer.line(None, NOON, "Lost.");
        assert_eq!(fs::read_to_string(folder.join(TODAY)).unwrap(), "12:00:00 Lost.\n", "it wasn't written before");
        writer.line(None, NOON, "Lost.");
        assert_eq!(fs::read_to_string(folder.join(TODAY)).unwrap(), "12:00:00 Lost.\n", "once is enough");
        fs::remove_dir_all(folder).unwrap();
    }

    #[derive(Clone, Default)]
    struct Printed(Arc<Mutex<Vec<u8>>>);
    impl Write for Printed {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn writes_on_its_own_thread_and_prints_only_the_core_s_lines() {
        let folder = folder("thread");
        let printed = Printed::default();
        let logs = Logs::into_folder(folder.clone(), printed.clone());
        logs.say("The core's.");
        logs.plugin(&plugin("a"), "The plugin's.");
        assert!(logs.flush(Duration::from_secs(60)));
        let text: String = files(&folder).iter().map(|file| fs::read_to_string(folder.join(file)).unwrap()).collect();
        assert!(text.contains(" The core's.\n") && text.contains(" [com.example.a] The plugin's.\n"), "{text}");
        let printed = String::from_utf8(printed.0.lock().unwrap().clone()).unwrap();
        assert!(printed.contains("The core's.\n") && !printed.contains("plugin"), "{printed}");
        assert_eq!(logs.folder(), Some(folder.as_path()));
        fs::remove_dir_all(folder).unwrap();

        let nowhere = Logs::default();
        nowhere.say("Nobody keeps this.");
        assert!(nowhere.flush(Duration::ZERO) && nowhere.folder().is_none());
    }

    #[test]
    fn what_was_typed_in_is_hidden() {
        let logs = Logs::default();
        logs.hide(&plugin("a"), " correct horse ");
        logs.hide(&plugin("a"), "horse");
        logs.hide(&plugin("b"), "abc");
        assert_eq!(logs.clean("É: CORRECT Horse, a horse, abc"), "É: [hidden], a [hidden], abc");
        for i in 0..MOST_HIDDEN {
            logs.hide(&plugin("a"), &format!("secret number {i}"));
        }
        logs.hide(&plugin("b"), "kept of another");
        assert_eq!(logs.clean("horse, kept of another"), "horse, [hidden]", "only that plugin's oldest made way");
    }

    #[test]
    fn what_looks_like_an_address_a_key_or_an_id_is_hidden() {
        let logs = Logs::default();
        for telling in [
            "192.0.2.17",
            "192.0.2.17:55443",
            "address:192.0.2.17",
            "http://192.0.2.17/state",
            "https://router.example/",
            "fe80::1c2d:3e4f",
            "fe80::1%12",
            "2001:db8:1:2:3:4:5:6",
            "00:00:5E:00:53:01",
            "00-00-5e-00-53-01",
            "mac:00:00:5e:00:53:01",
            "00005e005301",
            "00005E005301.example",
            "0000.5e00.5301",
            "somebody@example.org",
            "printer.local",
            "kitchen.home.arpa:80",
            "com.example.lamp:0x01",
            "0x000000000015243f",
            "0123456789abcdef0123456789abcdef",
            "MadeUpToken0123456789",
            "bWFkZSB1cCBrZXkgMTIzNA+/",
        ] {
            assert_eq!(logs.clean(&format!("Found ({telling}).")), "Found ([hidden]).", "{telling}");
            assert!(!logs.clean(&format!("at={telling}: no")).contains(telling), "{telling}");
        }
        for harmless in [
            "The core 2.0.0 started. Times are UTC.",
            "It ended (code 0xc0000005) at 12:30:45.",
            "thread 'main' panicked at src/main.rs:12:5",
            "a deadbeefcafe of 12 letters, build 20261231, 1024.2048.512",
            "std::io::Error: it didn't answer within 10 s",
            "com.example.lamp couldn't start: error -32602",
        ] {
            assert_eq!(logs.clean(harmless), harmless);
        }
        assert_eq!(logs.clean("plug_00005e005301 went"), "[hidden] went");
        let printed = format!("open {:?}", Path::new(r"C:\Users\Jane\a.exe"));
        assert_eq!(logs.clean(&printed), r#"open "C:\\Users\\...\\a.exe""#);
        assert_eq!(logs.clean("open C:/Users/Jane/a.exe"), "open C:/Users/.../a.exe");
        assert_eq!(logs.clean("It isn't at C:\\Users\\Somebody Made Up\\a.exe\r\n"), "It isn't at C:\\Users\\...\\a.exe  ");
    }

    #[test]
    fn a_panic_still_says_where() {
        let logs = Logs::default();
        let own = "thread 'main' panicked at src/made_up/version2/main.rs:12:5:";
        assert_eq!(logs.clean(own), own);
        // A crate from the registry: only the folder that looks like a key goes, and the user's name.
        let theirs =
            r"panicked at C:\Users\somebody\.cargo\registry\src\index.crates.io-0123456789abcdef\demo-1.2.3\src\lib.rs:7:9:";
        let kept = r"panicked at C:\Users\...\.cargo\registry\src\[hidden]\demo-1.2.3\src\lib.rs:7:9:";
        assert_eq!(logs.clean(theirs), kept);
        // Looking like code hides nothing else.
        assert_eq!(logs.clean("at http://router.example/a.rs:1:2"), "at [hidden]");
        assert_eq!(logs.clean("at 192.0.2.17/a.rs:1:2"), "at [hidden]/a.rs:1:2");
        logs.hide(&plugin("a"), "made_up_word");
        assert_eq!(logs.clean("at src/made_up_word.rs:1:2"), "at src/[hidden].rs:1:2");
    }
}
