//! `cs migrate`: says what the new version would take over from today's settings files, and what not and why.
//!
//! It only reads, and only the files that `cs-import` knows, with their `.bak` copies. It never opens the secrets folder.
//! It prints counts, fixed words and `cs-import`'s notes, never a name or other text from a file: any of those could be
//! an address or a key that was typed into the wrong box.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cs_import::{
    AppSettings, Cook, Import, LedPreset, LeftLamp, MAX_FILE_BYTES, MeasuredFan, Note, SavedRules, ServiceSettings, Why, Widget,
    app_settings, cooks, fan_rpm, lamps_left, led_presets, service_settings, widgets,
};

/// Enough to see what is wrong.
const MOST_SHOWN: usize = 50;
/// The name of the data folder, under `%ProgramData%` for the service and `%APPDATA%` for the app.
const DATA_FOLDER: &str = "Control Spawn";

pub fn command(args: &[OsString]) -> ExitCode {
    let (mut service, mut app) = (None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let slot = match arg.to_str() {
            Some("--service") => &mut service,
            Some("--app") => &mut app,
            _ => return crate::wrong_use(),
        };
        match args.next() {
            Some(folder) if slot.is_none() => *slot = Some(PathBuf::from(folder)),
            _ => return crate::wrong_use(),
        }
    }
    // With a folder given, today's own are left alone: a copy of one mustn't be mixed with the live other.
    let today = service.is_none() && app.is_none();
    let places =
        [Place::new(service, today, "service", "--service", "ProgramData"), Place::new(app, today, "app", "--app", "APPDATA")];
    // A folder that was asked for and can't be used stops it all, before anything is said.
    for place in &places {
        if place.given
            && let Folder::Unusable(why) = &place.folder
        {
            eprintln!("{}: {why}.", place.shown);
            return ExitCode::from(crate::UNABLE);
        }
    }

    println!("What the new version would take over from today's settings.");
    println!("This only reads and reports. Nothing is changed or moved.");
    println!("What a file doesn't say isn't listed: the new version uses its own choice there.");
    let mut report = Report::default();
    let [service, app] = &places;
    if let Some(folder) = report.folder(service) {
        report.file(folder, "settings.json", "Settings of the service", service_settings, of_service);
        report.file(folder, "cooks.json", "What the air fryer made", cooks, of_cooks);
        report.file(folder, "lamps-left.json", "How the lamps were left", lamps_left, of_lamps_left);
        report.file(folder, "fan-rpm.json", "Measured fan speeds", fan_rpm, of_fan_rpm);
    }
    if let Some(folder) = report.folder(app) {
        report.file(folder, "settings.json", "Settings of the app", app_settings, of_app);
        report.file(folder, "widgets.json", "Desktop widgets", widgets, of_widgets);
        report.file(folder, "led-presets.json", "Saved light layouts", led_presets, of_led_presets);
    }
    report.end()
}

/// One of the two data folders.
struct Place {
    whose: &'static str,
    option: &'static str,
    folder: Folder,
    /// As it is said. Never today's full path, which has the user's name in it.
    shown: String,
    given: bool,
}

enum Folder {
    Open(PathBuf),
    /// Another folder was given, so this one isn't ours to look at.
    NotAsked,
    Missing,
    Unusable(String),
}

impl Place {
    fn new(given: Option<PathBuf>, today: bool, whose: &'static str, option: &'static str, variable: &str) -> Self {
        let (folder, shown, given) = match given {
            Some(path) => (usable(&path), path.display().to_string(), true),
            None => {
                let shown = format!("%{variable}%\\{DATA_FOLDER}");
                let folder = match std::env::var_os(variable).filter(|v| !v.is_empty()) {
                    _ if !today => Folder::NotAsked,
                    Some(base) => usable(&Path::new(&base).join(DATA_FOLDER)),
                    None => Folder::Missing,
                };
                (folder, shown, false)
            }
        };
        let folder = match folder {
            Folder::Missing if given => Folder::Unusable("there's no such folder".into()),
            folder => folder,
        };
        Self { whose, option, folder, shown, given }
    }
}

/// Whether we may look for files in this folder.
fn usable(path: &Path) -> Folder {
    // Put together again from its parts, because a link with a `\` behind it would pass for a folder.
    let path: PathBuf = match std::path::absolute(path) {
        Ok(path) => path.components().collect(),
        Err(error) => return Folder::Unusable(format!("it can't be used: {error}")),
    };
    if path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("secrets")) {
        return Folder::Unusable("the secrets folder is never opened".into());
    }
    match fs::symlink_metadata(&path) {
        // It could lead to the secrets folder.
        Ok(found) if found.is_symlink() => Folder::Unusable("it's a link to another place, so it isn't opened".into()),
        Ok(found) if found.is_dir() => Folder::Open(path),
        Ok(_) => Folder::Unusable("it isn't a folder".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Folder::Missing,
        Err(error) => Folder::Unusable(format!("it can't be opened: {error}")),
    }
}

/// The text of a file. `None` when there is no such file.
fn text(path: &Path) -> Result<Option<String>, String> {
    let cant = |error: io::Error| format!("it can't be read: {error}");
    let found = match fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(cant(error)),
    };
    if found.is_symlink() {
        return Err("it's a link to another place, so it wasn't opened".into());
    }
    if !found.is_file() {
        return Err("it isn't a file".into());
    }
    let mut bytes = Vec::new();
    // One byte more than `cs-import` takes, so that it is the one to say "too big".
    File::open(path).and_then(|file| file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)).map_err(cant)?;
    // Today's app reads a stray byte the same way, and damage still shows as damage.
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

#[derive(Default)]
struct Report {
    /// Files that are there, readable or not.
    found: usize,
    /// Things that should come over and don't.
    left: usize,
}

impl Report {
    fn left(&mut self, what: impl AsRef<str>) {
        println!("left  {}", what.as_ref());
        self.left += 1;
    }

    fn folder<'p>(&mut self, place: &'p Place) -> Option<&'p Path> {
        let Place { whose, option, folder, shown, .. } = place;
        match folder {
            Folder::Open(path) => {
                println!("\n== The {whose}'s folder: {shown}");
                return Some(path);
            }
            Folder::NotAsked => println!("\n== The {whose}'s folder wasn't looked at. Name it with {option}."),
            Folder::Missing => println!("\n== There is no {whose}'s folder: {shown}"),
            Folder::Unusable(why) => {
                println!("\n== The {whose}'s folder: {shown}");
                self.left(format!("the folder: {why}"));
            }
        }
        None
    }

    fn file<T>(&mut self, folder: &Path, name: &str, about: &str, read: fn(&str) -> Import<T>, say: fn(&T) -> Vec<String>) {
        println!("\n{about} ({name})");
        let got = match text(&folder.join(name)) {
            Ok(None) => return println!("      There is no such file."),
            Ok(Some(text)) => read(&text),
            Err(why) => {
                self.found += 1;
                return self.left(format!("the file: {why}"));
            }
        };
        self.found += 1;
        if let Some(value) = &got.value {
            taken(say(value));
            return self.notes(&got);
        }
        self.notes(&got);
        // Today's app would rather not touch a newer file, and an older copy of it would be out of date.
        if got.notes.iter().any(|n| n.why == Why::NewerVersion) {
            return println!("      The whole file is left as it is.");
        }
        let copy = format!("{name}.bak");
        match text(&folder.join(&copy)) {
            Ok(None) => println!("      There is no copy of it to use instead."),
            Ok(Some(text)) => {
                let got = read(&text);
                if let Some(value) = &got.value {
                    println!("      The copy from before the last save ({copy}) can be read, so that is used:");
                    taken(say(value));
                } else {
                    println!("      Its copy ({copy}) can't be used either:");
                }
                self.notes(&got);
            }
            Err(why) => self.left(format!("{copy}: {why}")),
        }
    }

    fn notes<T>(&mut self, got: &Import<T>) {
        let (dropped, left): (Vec<&Note>, Vec<&Note>) = got.notes.iter().partition(|n| n.why == Why::NoLongerUsed);
        for note in dropped {
            println!("drop  {note}");
        }
        for note in left.iter().take(MOST_SHOWN) {
            println!("left  {note}");
        }
        let more = left.len().saturating_sub(MOST_SHOWN) + got.more_notes;
        if more > 0 {
            println!("left  and {more} more");
        }
        self.left += left.len() + got.more_notes;
    }

    fn end(self) -> ExitCode {
        println!("\nKeys and passwords (for lamps, the air fryer and the router) are kept apart, in a folder that this");
        println!("never opens. They aren't part of this report: a later step moves them, or you type them in again.");
        if self.found == 0 {
            println!("\nNo settings file was found, so there is nothing to report.");
            ExitCode::from(crate::UNABLE)
        } else if self.left == 0 {
            println!("\nAll that was read would be taken over, apart from any \"drop\" lines.");
            ExitCode::SUCCESS
        } else {
            println!("\nNot all of it would be taken over. The lines that start with \"left\" say what and why.");
            ExitCode::FAILURE
        }
    }
}

fn taken(lines: Vec<String>) {
    if lines.is_empty() {
        println!("      There is nothing in it to take over.");
    }
    for line in lines {
        println!("{line}");
    }
}

/// What one file would give, one line each.
#[derive(Default)]
struct Lines(Vec<String>);

impl Lines {
    fn take(&mut self, what: impl AsRef<str>) {
        self.0.push(format!("take  {}", what.as_ref()));
    }

    /// A line only when there is something to count.
    fn count(&mut self, n: usize, one: &str, more: &str) {
        if n > 0 {
            self.take(many(n, one, more));
        }
    }
}

fn many(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

fn len<T>(list: &Option<Vec<T>>) -> usize {
    list.as_ref().map_or(0, Vec::len)
}

fn of_service(s: &ServiceSettings) -> Vec<String> {
    let mut lines = Lines::default();
    lines.count(len(&s.scenes), "scene", "scenes");

    let lamps = s.lamps_in_use();
    lines.count(lamps.len(), "lamp, without its key", "lamps, without their keys");
    let addresses = lamps.iter().filter(|l| l.host.is_some() || l.last_host.is_some()).count();
    if addresses > 0 {
        lines.take(format!("an address is set for {addresses} of the lamps"));
    }
    lines.count(len(&s.devices), "device that was found before", "devices that were found before");
    if s.discovery.is_some() {
        lines.take("the choices about new devices");
    }

    if let Some(effect) = s.lighting.as_ref().and_then(|l| l.effect) {
        lines.take(format!("the look of the case lights, with the effect {}", effect.as_str()));
    } else if s.lighting.is_some() {
        lines.take("the look of the case lights");
    }
    lines.count(len(&s.part_looks), "part with an effect of its own", "parts with an effect of their own");
    lines.count(len(&s.sensor_lights), "part that shows a reading", "parts that show a reading");
    lines.count(len(&s.led_layers), "part with lights painted one by one", "parts with lights painted one by one");
    lines.count(len(&s.synced_devices), "choice of what follows the effect", "choices of what follows the effect");
    lines.count(len(&s.zone_sizes), "device with its number of lights", "devices with their number of lights");
    if let Some(map) = &s.case_map {
        let lamps = map.lamps.as_ref().map_or(usize::from(map.lamp.is_some()), Vec::len);
        lines.count(map.devices.len() + lamps, "place on the case picture", "places on the case picture");
    }
    if s.event_flashes.is_some() {
        lines.take("which events flash the lights");
    }

    let fans = &s.fans;
    let (groups, headers, profiles) = (len(&fans.groups), len(&fans.headers), len(&fans.profiles));
    if groups + headers + profiles > 0 {
        lines.take(format!(
            "fan settings: {}, {} and {}. They are carried as they are, not checked here, and no fan is touched",
            many(groups, "group", "groups"),
            many(headers, "header", "headers"),
            many(profiles, "reshaped profile", "reshaped profiles"),
        ));
    }

    if let Some(rules) = &s.rules {
        let games = len(&rules.extra_games);
        if *rules != SavedRules::default() {
            lines.take("the rules for games, the night and a locked PC");
        }
        lines.count(games, "program that counts as a game", "programs that count as games");
    }
    if s.router_host.is_some() {
        lines.take("the router: an address is set");
    }
    if s.router_enabled.is_some() {
        lines.take("whether the router is used");
    }
    if s.open_rgb_path.is_some() {
        lines.take("where OpenRGB is: a path is set");
    }
    if s.launch_open_rgb.is_some() {
        lines.take("whether to start OpenRGB");
    }
    lines.0
}

fn of_app(app: &AppSettings) -> Vec<String> {
    let mut lines = Lines::default();
    let choices = [
        app.start_with_windows.is_some(),
        app.start_minimized_to_tray.is_some(),
        app.keep_running_when_closed.is_some(),
        app.show_widgets_at_startup.is_some(),
        app.reduce_animations.is_some(),
        app.check_for_updates.is_some(),
        app.temperature_unit.is_some(),
        app.accent_color.is_some(),
        app.notify_running_hot.is_some(),
        app.notify_cooking_finished.is_some(),
        app.notify_device_offline.is_some(),
    ];
    let choices = choices.into_iter().filter(|set| *set).count();
    lines.count(choices, "choice about the app itself", "choices about the app itself");
    lines.count(len(&app.fryer_presets), "air fryer preset of your own", "air fryer presets of your own");
    let copies =
        app.open_rgb_path.is_some() || app.launch_open_rgb.is_some() || app.router_host.is_some() || app.router_enabled.is_some();
    if copies {
        lines.0.push("drop  the app's copy of the OpenRGB and router settings: the service's copy counts".into());
    }
    lines.0
}

// The next ones take `&Vec`, not a slice, because that is what their readers give.
#[allow(clippy::ptr_arg)]
fn of_cooks(all: &Vec<(String, Vec<Cook>)>) -> Vec<String> {
    let mut lines = Lines::default();
    let n: usize = all.iter().map(|(_, cooks)| cooks.len()).sum();
    lines.count(n, "earlier cook, to look at", "earlier cooks, to look at");
    lines.0
}

#[allow(clippy::ptr_arg)]
fn of_lamps_left(all: &Vec<(String, LeftLamp)>) -> Vec<String> {
    let mut lines = Lines::default();
    lines.count(all.len(), "lamp's last look", "lamps' last looks");
    lines.0
}

#[allow(clippy::ptr_arg)]
fn of_fan_rpm(all: &Vec<(u8, MeasuredFan)>) -> Vec<String> {
    let mut lines = Lines::default();
    lines.count(all.len(), "fan's measured speeds", "fans' measured speeds");
    lines.0
}

#[allow(clippy::ptr_arg)]
fn of_widgets(all: &Vec<Widget>) -> Vec<String> {
    let mut lines = Lines::default();
    lines.count(all.len(), "widget", "widgets");
    lines.0
}

#[allow(clippy::ptr_arg)]
fn of_led_presets(all: &Vec<LedPreset>) -> Vec<String> {
    let mut lines = Lines::default();
    lines.count(all.len(), "saved layout of painted lights", "saved layouts of painted lights");
    lines.0
}
