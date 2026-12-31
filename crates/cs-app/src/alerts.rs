//! The bell: what is wrong now, worst first, and what was wrong lately.
//!
//! Only what the service and the core say. While one of them is quiet, what it said before stays and is marked: nobody
//! can tell whether it still holds, or has passed.
//!
//! Times here are on the window's own clock, so tests and the pretend PC can say what time it is.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::Duration;

use cs_ipc::core::{Health as CoreHealth, PluginState};

use crate::devices::{self, Device};
use crate::health::{COOLING, CUT_OFF, CoreLink, DEVICES, PLUGINS, Service, YOUR_PC};
use crate::notices::{Muted, Notice};
use crate::scale::Scale;
use crate::state::{Fan, State};
use crate::view::Icon;

/// The page of the bell, as the window numbers it.
pub const ALERTS: i32 = 8;

/// A trouble that comes back within this is still the same one: a temperature at its limit goes up and down.
const SAME: Duration = Duration::from_secs(120);
/// A plugin that is starting or a lamp that missed one answer is no news for Windows yet.
const SETTLE: Duration = Duration::from_secs(10);
/// The same trouble is told again after this at the earliest, however often it comes and goes.
const AGAIN: Duration = Duration::from_secs(30 * 60);
/// What comes within this after a notice waits, and then goes out as one. Danger doesn't wait.
const GATHER: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// Notices in an hour, of all troubles together. What finds no room waits for it. Danger always has room: each is told
/// once in [`AGAIN`] anyway.
const MOST_NOTICES: usize = 6;
/// As much of the past as the page keeps.
const MOST_PAST: usize = 20;

/// Each can have its Windows notice switched off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Fans,
    Heat,
    Service,
    Plugins,
    Devices,
}

pub const KINDS: [Kind; 5] = [Kind::Fans, Kind::Heat, Kind::Service, Kind::Plugins, Kind::Devices];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Fans => "Fans",
            Kind::Heat => "Heat",
            Kind::Service => "Service",
            Kind::Plugins => "Plugins",
            Kind::Devices => "Devices",
        }
    }

    /// The name `--mute` takes and the settings file keeps.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Fans => "fans",
            Kind::Heat => "heat",
            Kind::Service => "service",
            Kind::Plugins => "plugins",
            Kind::Devices => "devices",
        }
    }

    pub fn parse(key: &str) -> Option<Kind> {
        KINDS.into_iter().find(|kind| kind.key() == key)
    }
}

/// Worst first, so the order of these is the order on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The PC itself may come to harm.
    Danger,
    /// Something doesn't work.
    Broken,
    /// Worth a look.
    Look,
}

impl Severity {
    /// In words, so colour isn't the only sign.
    pub fn word(self) -> &'static str {
        match self {
            Severity::Danger => "Urgent",
            Severity::Broken => "Not working",
            Severity::Look => "Worth a look",
        }
    }
}

/// Who said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Service,
    Core,
    /// This window saw it itself: the service or the core doesn't answer.
    Window,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trouble {
    /// The same trouble has the same key, whatever its numbers are now.
    pub key: String,
    pub kind: Kind,
    pub severity: Severity,
    pub source: Source,
    /// Our own words, and at most the name of a device, a fan or a plugin. It also goes into a Windows notice, which a
    /// locked screen shows.
    pub title: String,
    /// The reason, as the service or a plugin says it. Anything can be in it, such as a path or an address, so it stays
    /// on the page.
    pub said: Option<String>,
    /// What to do about it, in our own words.
    pub words: String,
    /// The page that shows more.
    pub page: Option<i32>,
    /// The temperature its title names, in Celsius.
    pub reading: Option<f64>,
}

impl Trouble {
    /// In the user's scale. Kept in Celsius, so what has passed follows a change of scale too.
    fn title_in(&self, scale: Scale) -> String {
        match self.reading {
            Some(t) => self.title.replace(&Scale::Celsius.short(t), &scale.short(t)),
            None => scale.rewrite(&self.title),
        }
    }

    fn because(self, said: Option<&str>) -> Trouble {
        Trouble { said: said.map(str::trim).filter(|said| !said.is_empty()).map(str::to_owned), ..self }
    }

    /// What the page says under the title.
    fn all_words(&self) -> String {
        match &self.said {
            Some(said) if said.ends_with(['.', '!', '?']) => format!("{said} {}", self.words),
            Some(said) => format!("{said}. {}", self.words),
            None => self.words.clone(),
        }
    }

    /// Danger to the PC is told at once. The service may just be starting, so its silence waits like the rest.
    fn urgent(&self) -> bool {
        self.severity == Severity::Danger && self.source != Source::Window
    }
}

/// How the title of a device ends that can't be reached.
const SILENT: &str = "doesn't answer";
const HOT: &str = "hot:";
const FAILSAFE: &str = "failsafe";

struct Say {
    kind: Kind,
    severity: Severity,
    source: Source,
    page: Option<i32>,
}

impl Say {
    fn trouble(self, key: impl Into<String>, title: impl Into<String>, words: impl Into<String>) -> Trouble {
        let Say { kind, severity, source, page } = self;
        let (key, title, words) = (key.into(), title.into(), words.into());
        Trouble { key, kind, severity, source, title, said: None, words, page, reading: None }
    }
}

fn say(kind: Kind, severity: Severity, source: Source, page: Option<i32>) -> Say {
    Say { kind, severity, source, page }
}

/// Whether what `source` says holds now.
fn heard(state: &State, source: Source) -> bool {
    match source {
        Source::Service => state.service == Service::Live,
        Source::Core => state.core.is_some(),
        Source::Window => state.service != Service::Loading,
    }
}

/// Everything that is wrong now, as far as anybody who answers can say. Worst first.
pub fn troubles(state: &State) -> Vec<Trouble> {
    if state.service == Service::Loading {
        return Vec::new();
    }
    let mut all = connection(state);
    if heard(state, Source::Service) {
        all.extend(state.fans.iter().filter(|fan| fan.stalled).map(stuck));
        // Before what comes of it: every fan at full speed.
        all.extend(heat(state));
        all.extend(safety(state));
        all.extend(warnings(state));
    }
    all.extend(plugins(state));
    all.extend(silent(state));
    // Stable: among equals the order above stays.
    all.sort_by_key(|trouble| (trouble.severity, trouble.kind));
    all
}

/// The service or the core itself.
fn connection(state: &State) -> Vec<Trouble> {
    let service = match state.service {
        Service::Old => {
            Some(("Control Spawn's service stopped answering", "We can't check your fans from here. Start the service again."))
        }
        Service::Absent => {
            Some(("Control Spawn's service isn't running", "We can't check your fans from here. Start the service."))
        }
        Service::Differs => Some((
            "The window and the service don't match",
            "We can't check your fans from here. Install the same version of both.",
        )),
        Service::Live | Service::Loading => None,
    };
    let gone = "The part that runs plugins isn't running";
    let core = match state.core_link {
        CoreLink::Gone => Some((gone, "What plugins bring can't be reached. Start Control Spawn again.")),
        CoreLink::Waits => Some((gone, "Restart the PC, or start the preview's service in Windows' Services.")),
        // Starting it by hand doesn't help: only setup switches it on again.
        CoreLink::Disabled => Some(("The part that runs plugins is switched off", CUT_OFF)),
        CoreLink::Differs => {
            Some(("The window and the plugin part don't match", "Controls of plugins are off. Install the same version of both."))
        }
        CoreLink::Fine => None,
    };
    let service =
        service.map(|(title, words)| say(Kind::Service, Severity::Danger, Source::Window, None).trouble("service", title, words));
    let core =
        core.map(|(title, words)| say(Kind::Service, Severity::Broken, Source::Window, None).trouble("core", title, words));
    service.into_iter().chain(core).collect()
}

fn fan_name(fan: &Fan) -> String {
    match fan.name.trim() {
        "" if fan.header > 0 => format!("The fan on header {}", fan.header),
        "" => "A fan".into(),
        name => name.into(),
    }
}

fn stuck(fan: &Fan) -> Trouble {
    let trouble = say(Kind::Fans, Severity::Danger, Source::Service, Some(COOLING));
    let key = format!("fan:{}", fan.header);
    if fan.is_pump {
        let words = "Check the pump's cable and power now. Without it the processor overheats.";
        return trouble.trouble(key, "The pump is too slow or stands still", words);
    }
    let title = format!("{} is not turning", fan_name(fan));
    trouble.trouble(key, title, "Check its cable, and that nothing blocks the blades.")
}

/// What the service says about its own safety.
fn safety(state: &State) -> Vec<Trouble> {
    let health = &state.health;
    let mut all = Vec::new();
    let full = || say(Kind::Heat, Severity::Danger, Source::Service, Some(COOLING));
    if health.bios_lost {
        let words = "The saved BIOS fan settings were lost. Restart your PC.";
        all.push(full().trouble("bios-lost", "Fans run at full speed until a restart", words));
    } else if health.fan_failsafe_active {
        let words = "They stay there until it is safe again. Close what is heavy and check that air can get through.";
        let trouble = full().trouble(FAILSAFE, "Fans run at full speed", words);
        all.push(trouble.because(health.last_failsafe_reason.as_deref()));
    }
    if health.handback.as_deref() == Some("NotRunning") {
        let trouble = say(Kind::Fans, Severity::Broken, Source::Service, Some(COOLING));
        let words = "The BIOS has the fans meanwhile. If this stays, restart the PC.";
        all.push(trouble.trouble("guard", "The fan guard isn't running", words));
    }
    all
}

/// At the same temperatures at which every fan goes to 100%.
fn heat(state: &State) -> Vec<Trouble> {
    let system = &state.system;
    let parts = [
        ("cpu", "processor", system.cpu_temp, 90.0),
        ("gpu", "graphics card", system.gpu_temp, 90.0),
        ("hotspot", "graphics hotspot", system.gpu_hotspot, 105.0),
        ("gpu-memory", "graphics memory", system.gpu_memory_junction, 105.0),
    ];
    let hot = parts.into_iter().filter_map(|(key, name, t, limit)| {
        let t = t.filter(|t| t.is_finite() && *t >= limit)?;
        let trouble = say(Kind::Heat, Severity::Danger, Source::Service, Some(YOUR_PC));
        let words = "Close what is heavy, and check that the fans turn and air can get through.";
        let title = format!("The {name} is at {}", Scale::Celsius.short(t));
        Some(Trouble { reading: Some(t), ..trouble.trouble(format!("{HOT}{key}"), title, words) })
    });
    hot.collect()
}

/// The service's own sentences, with what to do about the ones we know. Left out: the pump's while the pump has an entry
/// of its own, and what only says that the service is starting or only looking.
fn warnings(state: &State) -> Vec<Trouble> {
    const PUMP: &str = "The AIO pump";
    // How the service's sentence goes, and what we say instead.
    const KNOWN: [(&str, &str, &str); 6] = [
        ("PawnIO is missing", "A driver for fans and sensors is missing", "Run Control Spawn's installer again."),
        ("AsusFanControlService", "Another program also sets the fans", "Stop ASUS's fan service or remove Armoury Crate."),
        ("OpenRGB connection lost", "OpenRGB doesn't answer", "Start OpenRGB. The service tries again by itself."),
        ("GPU sensors stopped", "The graphics card's sensors stopped", "The fans run at full speed until they come back."),
        ("The fan guard stopped", "The fan guard stopped", "The BIOS has the fans until it is back."),
        (PUMP, "The pump stopped spinning", "Check the pump's cable and power now. Without it the processor overheats."),
    ];
    let pump = state.fans.iter().any(|fan| fan.is_pump && fan.stalled);
    let shown = state.health.warnings.iter().filter(|warning| {
        let quiet = *warning == "Sensors are starting." || warning.starts_with("Observe mode");
        !quiet && !(pump && warning.starts_with(PUMP))
    });
    let all = shown.map(|warning| {
        let trouble = if warning.contains(PUMP) {
            say(Kind::Fans, Severity::Danger, Source::Service, Some(COOLING))
        } else {
            say(Kind::Service, Severity::Look, Source::Service, None)
        };
        match KNOWN.iter().find(|(part, ..)| warning.contains(part)) {
            Some((part, title, words)) => trouble.trouble(format!("warning:{part}"), *title, *words),
            None => {
                // In brackets stands what changes from try to try.
                let key = warning.split('(').next().unwrap_or_default();
                let words = "Today's app has the details.";
                trouble.trouble(format!("warning:{key}"), "The service reports a problem", words).because(Some(warning))
            }
        }
    });
    all.collect()
}

fn plugins(state: &State) -> Vec<Trouble> {
    let all = state.core.iter().flat_map(|core| &core.plugins);
    let stopped = all.filter_map(|plugin| {
        let (severity, title, words) = match plugin.state {
            PluginState::GaveUp => (
                Severity::Broken,
                format!("The {} plugin stopped", plugin.name),
                "It failed too often, so it was turned off. Press Retry on the Plugins page.",
            ),
            PluginState::Restarting => (
                Severity::Look,
                format!("The {} plugin is starting again", plugin.name),
                "It failed and is being started again. Nothing to do yet.",
            ),
            PluginState::Starting | PluginState::Running | PluginState::Off => return None,
        };
        let trouble = say(Kind::Plugins, severity, Source::Core, Some(PLUGINS));
        Some(trouble.trouble(format!("plugin:{}", plugin.id.as_str()), title, words).because(plugin.why.as_deref()))
    });
    stopped.collect()
}

/// Devices that don't answer, as the Devices page has them. One whose plugin stopped is dimmed there, and the plugin
/// has the entry. A mouse that sleeps doesn't answer either, and that is no trouble.
fn silent(state: &State) -> Vec<Trouble> {
    let shown = devices::in_the_room(state).into_iter().chain(devices::on_the_desk(state));
    // Two lamps can have one name, so the second of a name is counted apart.
    let mut names: HashMap<String, usize> = HashMap::new();
    let all = shown.filter_map(|device| {
        let nth = names.entry(device.row.name.clone()).or_default();
        *nth += 1;
        let quiet = device.row.trouble && !device.row.dim && device.row.icon != Icon::Mouse;
        if quiet { device_trouble(state, &device, *nth) } else { None }
    });
    all.collect()
}

fn device_trouble(state: &State, device: &Device, nth: usize) -> Option<Trouble> {
    // The panel names who reads it.
    let source = if device.panel.source == "Through a plugin" { Source::Core } else { Source::Service };
    if !heard(state, source) {
        return None;
    }
    let name = &device.row.name;
    let mut known = state.core.iter().flat_map(|core| &core.devices);
    let known = known.find(|d| source == Source::Core && d.name == *name);
    let setup = known.is_some_and(|d| d.health == CoreHealth::NeedsSetup);
    let title = if setup { format!("{name} needs setting up") } else { format!("{name} {SILENT}") };
    let advice = match device.row.icon {
        _ if setup => "Press Set up on the Plugins page.",
        Icon::Lamp => "Check that it has power. It comes back by itself.",
        Icon::Router => "Check that it has power and that this PC is on its network.",
        _ => "Check that it has power and is on your network.",
    };
    let page = if setup { PLUGINS } else { DEVICES };
    let trouble = say(Kind::Devices, Severity::Broken, source, Some(page));
    let trouble = trouble.trouble(format!("device:{name}:{nth}"), title, advice);
    Some(trouble.because(known.and_then(|d| d.reason.as_deref())))
}

#[derive(Debug, Clone)]
struct Entry {
    trouble: Trouble,
    since: Duration,
    /// When it stopped being true. None while it is.
    over: Option<Duration>,
    /// Whoever said it is quiet now.
    unheard: bool,
}

/// What Windows was told of the trouble with one key. It outlives the entry on the page.
#[derive(Debug)]
struct Event {
    on: bool,
    /// When it came the last time. A trouble that was gone in between has to last anew.
    since: Duration,
    /// When it was last there.
    seen: Duration,
    /// Not told yet.
    news: bool,
    told: Option<Duration>,
    /// As bad as it was told.
    worst: Option<Severity>,
}

impl Event {
    fn told_lately(&self, now: Duration) -> bool {
        self.told.is_some_and(|at| now.saturating_sub(at) < AGAIN)
    }
}

/// What was seen since the window opened.
#[derive(Debug, Default)]
pub struct Log {
    entries: Vec<Entry>,
    events: BTreeMap<String, Event>,
    /// When a notice went out, within the last hour.
    sent: VecDeque<Duration>,
}

impl Log {
    /// Takes what is wrong now. Returns the Windows notice that is due, one for everything there is to tell.
    pub fn update(&mut self, state: &State, now: Duration, muted: &Muted) -> Option<Notice> {
        if state.service == Service::Loading {
            return None;
        }
        let current = troubles(state);
        for entry in &mut self.entries {
            if entry.over.is_some() || current.iter().any(|t| t.key == entry.trouble.key) {
                continue;
            }
            entry.unheard = !heard(state, entry.trouble.source);
            if !entry.unheard {
                entry.over = Some(now);
            }
        }
        for trouble in current.iter().cloned() {
            match self.entries.iter_mut().find(|e| e.trouble.key == trouble.key) {
                Some(entry) => {
                    // Long gone, so this is a new one.
                    if entry.over.is_some_and(|over| now.saturating_sub(over) > SAME) {
                        entry.since = now;
                    }
                    (entry.trouble, entry.over, entry.unheard) = (trouble, None, false);
                }
                None => self.entries.push(Entry { trouble, since: now, over: None, unheard: false }),
            }
        }
        self.forget();
        self.follow(&current, now);
        self.tell(&current, now, muted, state.scale)
    }

    /// Which are there now.
    fn follow(&mut self, current: &[Trouble], now: Duration) {
        // While nobody can tell, it is as it was.
        let unheard = self.entries.iter().filter(|e| e.unheard).map(|e| e.trouble.key.as_str());
        let here: BTreeSet<&str> = current.iter().map(|t| t.key.as_str()).chain(unheard).collect();
        for (name, event) in &mut self.events {
            event.on &= here.contains(name.as_str());
        }
        for name in here {
            let new = || Event { on: true, since: now, seen: now, news: true, told: None, worst: None };
            let event = self.events.entry(name.to_owned()).or_insert_with(new);
            if !event.on {
                // Long gone, so this is a new one.
                event.news |= now.saturating_sub(event.seen) > SAME;
                (event.on, event.since) = (true, now);
            }
            event.seen = now;
        }
        self.events.retain(|_, event| event.on || now.saturating_sub(event.seen) < AGAIN);
    }

    fn tell(&mut self, current: &[Trouble], now: Duration, muted: &Muted, scale: Scale) -> Option<Notice> {
        // Heat is why the fans run at full speed, also a little after it.
        let hot = |(key, event): (&String, &Event)| key.starts_with(HOT) && now.saturating_sub(event.seen) <= SAME;
        let hot = self.events.iter().any(hot);
        let mut due: Vec<&Trouble> = Vec::new();
        for trouble in current {
            let Some(event) = self.events.get_mut(&trouble.key) else { continue };
            // Switching a kind on later shouldn't bring up old news.
            if muted.has(trouble.kind) {
                event.news = false;
                event.worst = Some(event.worst.map_or(trouble.severity, |worst| worst.min(trouble.severity)));
                continue;
            }
            // Only held back: when the heat has passed and the fans don't slow down, there is another reason.
            if hot && trouble.key == FAILSAFE {
                continue;
            }
            // Such as a plugin that was starting again and has given up.
            let worse = event.worst.is_some_and(|worst| trouble.severity < worst);
            let lasts = trouble.urgent() || now.saturating_sub(event.since) >= SETTLE;
            let news = event.news && !event.told_lately(now);
            if lasts && (news || worse) {
                due.push(trouble);
            }
        }
        while self.sent.front().is_some_and(|at| now.saturating_sub(*at) >= HOUR) {
            self.sent.pop_front();
        }
        // Also when the service is gone: nobody can check the fans then.
        let danger = due.iter().any(|trouble| trouble.severity == Severity::Danger);
        let gathers = self.sent.back().is_some_and(|at| now.saturating_sub(*at) < GATHER);
        if !danger && (gathers || self.sent.len() >= MOST_NOTICES) {
            return None;
        }
        let notice = notice(&due, scale)?;
        for trouble in due {
            if let Some(event) = self.events.get_mut(&trouble.key) {
                (event.news, event.told, event.worst) = (false, Some(now), Some(trouble.severity));
            }
        }
        self.sent.push_back(now);
        Some(notice)
    }

    /// The oldest of the past go first.
    fn forget(&mut self) {
        let mut past: Vec<Duration> = self.entries.iter().filter_map(|e| e.over).collect();
        if past.len() > MOST_PAST {
            past.sort_unstable_by(|a, b| b.cmp(a));
            let oldest = past[MOST_PAST - 1];
            self.entries.retain(|e| e.over.is_none_or(|over| over >= oldest));
        }
    }

    /// A made-up past, for the pretend PC only.
    pub fn pretend(&mut self, now: Duration) {
        let mut add = |ago: u64, lasted: u64, trouble: Trouble| {
            let over = now.saturating_sub(Duration::from_secs(ago));
            let since = over.saturating_sub(Duration::from_secs(lasted));
            self.entries.push(Entry { trouble, since, over: Some(over), unheard: false });
        };
        add(240, 60, stuck(&Fan { header: 2, name: "Radiator".into(), ..Fan::default() }));
        let lamp = say(Kind::Devices, Severity::Broken, Source::Service, Some(DEVICES));
        let words = "Check that it has power. It comes back by itself.";
        add(2 * 3600, 300, lamp.trouble("device:Desk lamp:1", "Desk lamp doesn't answer", words));
    }
}

/// One for all of them, worst first. Nothing of [`Trouble::said`] goes in.
fn notice(due: &[&Trouble], scale: Scale) -> Option<Notice> {
    let (first, more) = due.split_first()?;
    let count = due.len();
    let all = |kind| due.iter().all(|trouble| trouble.kind == kind);
    let see = "Control Spawn's bell shows which.";
    let (own, advice) = (first.title_in(scale), scale.rewrite(&first.words));
    let (title, words) = match more.len() {
        0 => (own, advice),
        _ if all(Kind::Devices) && due.iter().all(|trouble| trouble.title.ends_with(SILENT)) => {
            (format!("{count} devices don't answer"), see.into())
        }
        _ if all(Kind::Devices) => (format!("{count} devices need a look"), see.into()),
        _ if all(Kind::Plugins) => (format!("{count} plugins need a look"), see.into()),
        1 => (own, format!("{advice} One more thing is wrong.")),
        n => (own, format!("{advice} {n} more things are wrong.")),
    };
    Some(Notice { kind: first.kind, title, words })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub level: &'static str,
    pub title: String,
    pub words: String,
    /// Since when, or how long ago it passed.
    pub when: String,
    pub severity: Severity,
    pub page: Option<i32>,
    /// The whole entry for a screen reader.
    pub spoken: String,
}

impl Item {
    fn new(severity: Severity, title: String, words: String, when: String, page: Option<i32>) -> Item {
        let level = severity.word();
        let spoken = format!("{level}. {title}. {words} {when}.");
        Item { level, title, words, when, severity, page, spoken }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// How many are wrong now.
    pub count: usize,
    /// The bell for a screen reader.
    pub bell: String,
    /// One of them puts the PC at risk.
    pub danger: bool,
    pub now: Vec<Item>,
    /// Said when `now` is empty.
    pub calm: &'static str,
    pub lately: Vec<Item>,
    /// Said under `lately`, also when it is empty.
    pub memory: &'static str,
}

fn ago(since: Duration, now: Duration) -> String {
    let minutes = now.saturating_sub(since).as_secs() / 60;
    match minutes {
        0 => "just now".into(),
        1 => "1 minute ago".into(),
        2..60 => format!("{minutes} minutes ago"),
        60..120 => "1 hour ago".into(),
        _ => format!("{} hours ago", minutes / 60),
    }
}

fn item(entry: &Entry, when: String, scale: Scale) -> Item {
    let Trouble { severity, page, .. } = entry.trouble;
    Item::new(severity, entry.trouble.title_in(scale), scale.rewrite(&entry.trouble.all_words()), when, page)
}

/// The service's own memory of its last jump to full speed, which may be older than this window.
fn last_failsafe(state: &State, log: &Log) -> Option<Item> {
    if state.service != Service::Live || log.entries.iter().any(|e| e.trouble.key == "failsafe") {
        return None;
    }
    // `2026-12-30T22:14:05+01:00`, the PC's own time.
    let at = state.health.last_failsafe.as_deref()?;
    let (day, clock) = (at.get(..10)?, at.get(11..16)?);
    let why = state.health.last_failsafe_reason.as_deref().unwrap_or("The service gave no reason");
    let title = "All fans went to full speed".into();
    let words = format!("{}.", state.scale.rewrite(why));
    Some(Item::new(Severity::Look, title, words, format!("On {day} at {clock}"), None))
}

pub fn page(state: &State, log: &Log, now: Duration) -> Page {
    let loading = state.service == Service::Loading;
    let mut open: Vec<&Entry> = log.entries.iter().filter(|e| e.over.is_none()).collect();
    // What can't be checked comes after what is known to be wrong now.
    open.sort_by_key(|e| (e.unheard, e.trouble.severity, e.trouble.kind, e.since));
    let mut past: Vec<(&Entry, Duration)> = log.entries.iter().filter_map(|e| Some((e, e.over?))).collect();
    past.sort_by_key(|(_, over)| std::cmp::Reverse(*over));

    let count = open.len();
    let bell = match count {
        _ if loading => "Alerts, still looking".into(),
        0 => "Alerts, nothing is wrong".into(),
        1 => "Alerts, 1 thing is wrong".into(),
        n => format!("Alerts, {n} things are wrong"),
    };
    let calm = if count > 0 {
        ""
    } else if loading {
        "Still looking for your PC."
    } else {
        "Nothing is wrong that the service or a plugin knows of."
    };
    let danger = open.iter().any(|e| e.trouble.severity == Severity::Danger);
    let current = open.into_iter().map(|e| {
        let ago = ago(e.since, now);
        let when = match ago.as_str() {
            _ if e.unheard => format!("Can't be checked now. Seen {ago}"),
            // "Since just now" isn't said.
            "just now" => "Just now".into(),
            _ => format!("Since {ago}"),
        };
        item(e, when, state.scale)
    });
    let passed = |(e, over): (&Entry, Duration)| item(e, format!("Passed {}", ago(over, now)), state.scale);
    let mut lately: Vec<Item> = past.into_iter().map(passed).collect();
    lately.extend(last_failsafe(state, log));
    let memory = if !loading && state.service != Service::Live {
        "Nobody can say what happens to your fans while the service is quiet."
    } else if lately.is_empty() {
        "Nothing has passed since this window opened. It can't know what came before."
    } else {
        "This window only remembers what happened while it was open."
    };
    Page { count, bell, danger, now: current.collect(), calm, lately, memory }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{demo, health};

    const START: Duration = Duration::from_secs(86_400);

    fn pretend(name: &str) -> State {
        demo::in_state(name, "Gaming").unwrap()
    }

    fn titles(state: &State) -> Vec<String> {
        troubles(state).into_iter().map(|t| t.title).collect()
    }

    fn after(seconds: u64) -> Duration {
        START + Duration::from_secs(seconds)
    }

    #[test]
    fn a_healthy_pc_has_nothing_to_say() {
        assert_eq!(titles(&demo::state("Gaming")), Vec::<String>::new());
        assert_eq!(titles(&pretend("loading")), Vec::<String>::new());
        let page = page(&demo::state("Gaming"), &Log::default(), START);
        assert_eq!((page.count, page.bell.as_str()), (0, "Alerts, nothing is wrong"));
        assert!(page.calm.starts_with("Nothing is wrong") && page.lately.is_empty());
    }

    #[test]
    fn each_trouble_is_said_with_what_to_do() {
        for (name, wanted) in [
            ("fan-stopped", "Radiator is not turning"),
            ("device-silent", "Room lamp doesn't answer"),
            ("plugin-stopped", "The Pretend plug plugin stopped"),
            ("limit", "The processor is at 91°"),
            ("bios-lost", "Fans run at full speed until a restart"),
            ("old", "Control Spawn's service stopped answering"),
            ("no-guardian", "Control Spawn's service isn't running"),
            ("service-version", "The window and the service don't match"),
            ("no-core", "The part that runs plugins isn't running"),
            ("versions", "The window and the plugin part don't match"),
            ("setup-cut-off", "The part that runs plugins is switched off"),
        ] {
            let all = troubles(&pretend(name));
            assert!(all.iter().any(|t| t.title == wanted), "{name}: {all:?}");
            assert!(all.iter().all(|t| !t.words.is_empty()), "{name}");
        }
    }

    #[test]
    fn the_worst_comes_first_and_a_stopped_plugin_is_one_entry() {
        let all = troubles(&pretend("trouble"));
        let order: Vec<_> = all.iter().map(|t| (t.severity, t.kind)).collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted);
        assert_eq!(all[0].kind, Kind::Fans);
        assert!(all.iter().any(|t| t.kind == Kind::Devices));
        assert!(!all.iter().any(|t| t.title.starts_with("Coffee machine")), "the plugin's entry says it");
    }

    #[test]
    fn the_same_trouble_is_one_entry_and_one_notice() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let stuck = pretend("fan-stopped");
        let fine = demo::state("Gaming");
        assert!(log.update(&stuck, START, &muted).is_some(), "danger is told at once");
        for second in 1..30 {
            assert!(log.update(&stuck, after(second), &muted).is_none());
        }
        // Gone and back soon: still the same one.
        log.update(&fine, after(31), &muted);
        assert_eq!(page(&fine, &log, after(31)).count, 0);
        assert!(log.update(&stuck, after(60), &muted).is_none());
        let shown = page(&stuck, &log, after(120));
        assert_eq!((shown.count, shown.now[0].when.as_str()), (1, "Since 2 minutes ago"));
        log.update(&fine, after(130), &muted);
        let past = page(&fine, &log, after(190));
        assert_eq!((past.now.len(), past.lately[0].when.as_str()), (0, "Passed 1 minute ago"));
        // Long after, it is a new one.
        log.update(&stuck, after(400), &muted);
        let new = page(&stuck, &log, after(400)).now.remove(0);
        assert_eq!(new.when, "Just now");
        // The screen reader hears the same.
        assert!(new.spoken.ends_with(" Just now."), "{}", new.spoken);
        // But Windows hears of it again only after half an hour.
        log.update(&fine, after(500), &muted);
        assert!(log.update(&stuck, after(1799), &muted).is_none());
        assert!(log.update(&stuck, after(1800), &muted).is_some());
    }

    #[test]
    fn a_small_trouble_has_to_last_before_windows_hears_of_it() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let silent = pretend("device-silent");
        assert!(log.update(&silent, START, &muted).is_none());
        assert_eq!(page(&silent, &log, START).count, 1, "the page has it at once");
        assert!(log.update(&silent, after(9), &muted).is_none());
        let told = log.update(&silent, after(10), &muted).unwrap();
        assert_eq!((told.kind, told.title.as_str()), (Kind::Devices, "Room lamp doesn't answer"));
    }

    #[test]
    fn a_trouble_that_gets_worse_is_told_again() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let stopped = pretend("plugin-stopped");
        let mut starting = stopped.clone();
        starting.core.as_mut().unwrap().plugins.last_mut().unwrap().state = PluginState::Restarting;
        assert!(log.update(&starting, START, &muted).is_none());
        assert!(log.update(&starting, after(10), &muted).is_some());
        assert!(log.update(&stopped, after(20), &muted).is_none(), "it waits a minute, for others to come along");
        assert_eq!(log.update(&stopped, after(70), &muted).unwrap().title, "The Pretend plug plugin stopped");
        assert!(log.update(&stopped, after(200), &muted).is_none());
    }

    fn lamps(count: usize, reason: &str) -> State {
        let lamp = |i: usize| {
            json!({ "id": format!("com.example.lamp:{i}"), "name": format!("Lamp {i}"), "capabilities": ["light@1"],
                "health": "offline", "reason": reason })
        };
        let lamps: Vec<_> = (0..count).map(lamp).collect();
        let core = json!({ "devices": lamps, "plugins": [] });
        State { core: serde_json::from_value(core).ok(), ..demo::state("Gaming") }
    }

    #[test]
    fn many_at_once_are_one_notice_and_late_ones_come_together() {
        let (mut log, muted) = (Log::default(), Muted::default());
        assert!(log.update(&lamps(12, "No answer."), START, &muted).is_none());
        let told = log.update(&lamps(12, "No answer."), after(10), &muted).unwrap();
        assert_eq!(told.title, "12 devices don't answer");
        // One more each second.
        let notices: Vec<String> =
            (11..200).filter_map(|s| Some(log.update(&lamps(s.min(32) as usize + 1, ""), after(s), &muted)?.title)).collect();
        assert_eq!(notices, ["21 devices don't answer"]);
    }

    #[test]
    fn heat_that_comes_and_goes_is_told_twice_an_hour_and_not_twice_at_once() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let fine = demo::state("Gaming");
        let mut hot = pretend("limit");
        hot.health.fan_failsafe_active = true;
        hot.health.last_failsafe_reason = Some("Processor reached 91 °C".into());
        // The fans stay fast for a while after the heat.
        let mut cooling = hot.clone();
        cooling.system = fine.system.clone();
        let mut told = Vec::new();
        for second in 0..3600 {
            let state = match second % 135 {
                0..10 => &hot,
                10..40 => &cooling,
                _ => &fine,
            };
            told.extend(log.update(state, after(second), &muted).map(|notice| notice.title));
        }
        assert_eq!(told, ["The processor is at 91°"; 2]);
    }

    #[test]
    fn a_lamp_that_misses_one_answer_now_and_then_is_no_news() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let (silent, fine) = (pretend("device-silent"), demo::state("Gaming"));
        for second in 0..600 {
            let state = if second % 60 == 0 { &silent } else { &fine };
            assert!(log.update(state, after(second), &muted).is_none(), "{second}");
        }
        for second in 600..610 {
            assert!(log.update(&silent, after(second), &muted).is_none(), "{second}");
        }
        assert!(log.update(&silent, after(610), &muted).is_some());
    }

    #[test]
    fn there_is_a_limit_for_all_together_but_not_for_danger() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let mut state = demo::state("Gaming");
        let mut told = 0;
        for second in 0..3500 {
            // A new trouble every two minutes.
            state.health.warnings = vec![format!("Trouble {}.", second / 120)];
            told += usize::from(log.update(&state, after(second), &muted).is_some());
        }
        assert_eq!(told, MOST_NOTICES);
        state.fans = pretend("fan-stopped").fans;
        let notice = log.update(&state, after(3500), &muted).unwrap();
        assert_eq!(notice.title, "Radiator is not turning");
        assert!(notice.words.ends_with("One more thing is wrong."), "what found no room comes along: {}", notice.words);
        // Each fan at once, however many there were.
        for header in 20..28 {
            state.fans.push(Fan { header, name: format!("Fan {header}"), stalled: true, ..Fan::default() });
            let now = after(3500 + u64::try_from(header).unwrap());
            assert_eq!(log.update(&state, now, &muted).unwrap().title, format!("Fan {header} is not turning"));
        }
        // And the service, once it has been gone for 10 seconds.
        let gone = health::lost(&state, false);
        assert!(log.update(&gone, after(3540), &muted).is_none());
        let told = log.update(&gone, after(3550), &muted).unwrap();
        assert_eq!(told.title, "Control Spawn's service stopped answering");
    }

    #[test]
    fn full_speed_is_told_when_heat_is_not_the_reason() {
        let muted = Muted::default();
        let fine = demo::state("Gaming");
        let mut hot = pretend("limit");
        hot.health.fan_failsafe_active = true;
        let mut fast = fine.clone();
        fast.health.fan_failsafe_active = true;
        let full_speed = |told: Option<Notice>| told.is_some_and(|notice| notice.title == "Fans run at full speed");
        // Ten minutes after the heat, for another reason.
        let mut log = Log::default();
        assert!(log.update(&hot, START, &muted).is_some());
        log.update(&fine, after(5), &muted);
        assert!(full_speed(log.update(&fast, after(605), &muted)));
        // Or it doesn't end with the heat.
        let mut log = Log::default();
        log.update(&hot, START, &muted);
        for second in 1..=120 {
            assert!(log.update(&fast, after(second), &muted).is_none(), "{second}");
        }
        assert!(full_speed(log.update(&fast, after(121), &muted)));
    }

    #[test]
    fn a_second_part_that_gets_hot_is_told_too() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let mut hot = pretend("limit");
        assert_eq!(log.update(&hot, START, &muted).unwrap().title, "The processor is at 91°");
        assert!(log.update(&hot, after(599), &muted).is_none());
        hot.system.gpu_temp = Some(99.0);
        assert_eq!(log.update(&hot, after(600), &muted).unwrap().title, "The graphics card is at 99°");
        // Together they share one.
        let told = Log::default().update(&hot, START, &muted).unwrap();
        assert!(told.words.ends_with("One more thing is wrong."), "{told:?}");
    }

    #[test]
    fn a_notice_has_only_our_own_words_and_names() {
        let private = r"Not starting OpenRGB from C:\Users\Jane\OpenRGB.exe at 192.0.2.17";
        let mut state = lamps(1, private);
        state.health.warnings = vec![private.into()];
        state.health.fan_failsafe_active = true;
        state.health.last_failsafe_reason = Some(private.into());
        let plugin = json!({ "id": "com.example.plug", "name": "Pretend plug", "state": "gaveUp", "why": private });
        state.core.as_mut().unwrap().plugins.push(serde_json::from_value(plugin).unwrap());
        let all = troubles(&state);
        assert_eq!(all.len(), 4, "{all:?}");
        for trouble in &all {
            assert!(trouble.all_words().starts_with(private), "the page has it: {trouble:?}");
            let told = notice(&[trouble], Scale::Celsius).unwrap();
            assert!(!format!("{told:?}").contains("Jane") && !format!("{told:?}").contains("192."), "{told:?}");
        }
        let told = notice(&all.iter().collect::<Vec<_>>(), Scale::Celsius).unwrap();
        assert_eq!(told.title, "Fans run at full speed");
        assert!(told.words.ends_with("3 more things are wrong.") && !told.words.contains("Jane"), "{told:?}");
    }

    #[test]
    fn a_kind_that_is_off_stays_on_the_page() {
        let mut log = Log::default();
        let mut muted = Muted::default();
        muted.set(Kind::Fans, true);
        let stuck = pretend("fan-stopped");
        assert!(log.update(&stuck, START, &muted).is_none());
        assert_eq!(page(&stuck, &log, START).count, 1);
        muted.set(Kind::Fans, false);
        assert!(log.update(&stuck, after(60), &muted).is_none(), "no old news");
    }

    #[test]
    fn a_quiet_service_neither_ends_nor_repeats_what_it_said() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let stuck = pretend("fan-stopped");
        log.update(&stuck, START, &muted);
        let quiet = health::lost(&stuck, false);
        log.update(&quiet, after(60), &muted);
        let shown = page(&quiet, &log, after(60));
        assert_eq!(shown.now[0].title, "Control Spawn's service stopped answering");
        let fan = shown.now.iter().find(|i| i.title == "Radiator is not turning").unwrap();
        assert_eq!(fan.when, "Can't be checked now. Seen 1 minute ago");
        assert!(shown.lately.is_empty() && shown.memory.contains("quiet"));
        assert!(log.update(&stuck, after(90), &muted).is_none());
        assert_eq!(page(&stuck, &log, after(90)).lately[0].title, "Control Spawn's service stopped answering");
    }

    #[test]
    fn only_the_core_can_end_what_the_core_said() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let stopped = pretend("plugin-stopped");
        log.update(&stopped, START, &muted);
        let mut gone = stopped.clone();
        (gone.core, gone.core_link) = (None, CoreLink::Gone);
        log.update(&gone, after(5), &muted);
        let shown = page(&gone, &log, after(5));
        assert!(shown.now.iter().any(|i| i.title.contains("Pretend plug") && i.when.starts_with("Can't be checked")));
        assert!(shown.lately.is_empty());
    }

    #[test]
    fn the_services_own_words_are_passed_on() {
        let mut state = demo::state("Gaming");
        state.health.warnings = vec![
            "Sensors are starting.".into(),
            "OpenRGB connection lost (SocketException: no); reconnecting in 5 s.".into(),
            "Something new happened.".into(),
        ];
        assert_eq!(titles(&state), ["OpenRGB doesn't answer", "The service reports a problem"]);
        assert!(troubles(&state)[1].all_words().starts_with("Something new happened."));
        state.health.warnings = vec!["The AIO pump has stopped spinning. Check it.".into()];
        let pump = troubles(&state).remove(0);
        assert_eq!((pump.title.as_str(), pump.severity), ("The pump stopped spinning", Severity::Danger));
        state.fans[2].stalled = true;
        assert_eq!(titles(&state), ["The pump is too slow or stands still"]);
    }

    #[test]
    fn temperatures_follow_the_scale_also_once_they_have_passed() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let mut hot = pretend("limit");
        hot.scale = Scale::Fahrenheit;
        let told = log.update(&hot, START, &muted);
        assert!(told.is_some_and(|notice| notice.title == "The processor is at 196°"));
        let now = page(&hot, &log, START).now;
        assert!(now.iter().any(|i| i.words.contains("196 °F")), "the service's own reason: {now:?}");
        let mut fine = demo::state("Gaming");
        log.update(&fine, after(5), &muted);
        for (scale, wanted) in [(Scale::Fahrenheit, "196°"), (Scale::Celsius, "91°")] {
            fine.scale = scale;
            let lately = page(&fine, &log, after(10)).lately;
            assert!(lately.iter().any(|i| i.title.ends_with(wanted)), "{wanted}: {lately:?}");
        }
    }

    #[test]
    fn the_services_last_full_speed_is_part_of_lately() {
        let mut state = demo::state("Gaming");
        state.health.last_failsafe = Some("2026-12-30T22:14:05+01:00".into());
        state.health.last_failsafe_reason = Some("Processor reached 91 °C".into());
        let shown = page(&state, &Log::default(), START);
        assert_eq!(shown.lately[0].when, "On 2026-12-30 at 22:14");
        state.health.last_failsafe = Some("soon".into());
        assert!(page(&state, &Log::default(), START).lately.is_empty());
    }

    #[test]
    fn the_past_does_not_grow_without_end() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let mut state = demo::state("Gaming");
        for i in 0..30 {
            state.health.warnings = vec![format!("Trouble {i}.")];
            log.update(&state, after(i), &muted);
        }
        assert_eq!(log.entries.len(), MOST_PAST + 1);
        assert!(page(&state, &log, after(30)).lately[0].words.starts_with("Trouble 28."));
    }

    #[test]
    fn a_sleeping_mouse_is_no_trouble() {
        let mut state = demo::state("Gaming");
        let core = state.core.as_mut().unwrap();
        core.devices[0].health = CoreHealth::Offline;
        assert_eq!(titles(&state), Vec::<String>::new());
    }

    #[test]
    fn two_lamps_of_one_name_are_two_entries_and_setup_leads_to_plugins() {
        let lamp = |id: &str| {
            json!({ "id": id, "name": "Hall light", "capabilities": ["light@1"], "health": "needsSetup",
                "reason": "Type in its key." })
        };
        let core = json!({ "devices": [lamp("com.example.lamp:1"), lamp("com.example.lamp:2")], "plugins": [] });
        let state = State { core: serde_json::from_value(core).ok(), ..State::default() };
        let all = troubles(&state);
        assert_eq!((all.len(), all[0].page), (2, Some(PLUGINS)));
        assert_ne!(all[0].key, all[1].key);
        assert!(all[0].all_words().starts_with("Type in its key."), "{}", all[0].all_words());
    }

    #[test]
    fn a_start_with_nothing_names_nothing() {
        for state in crate::nothing::states() {
            let mut log = Log::default();
            log.update(&state, START, &Muted::default());
            let shown = page(&state, &log, START);
            // Only the service being gone, which is true.
            assert!(shown.count <= 1);
            crate::nothing::nameless(&crate::nothing::said(&shown));
        }
    }
}
