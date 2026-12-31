//! The bell: what is wrong now, worst first, and what was wrong lately.
//!
//! Only what the service and the core say. While one of them is quiet, what it said before stays and is marked: nobody
//! can tell whether it still holds, or has passed.
//!
//! Times here are on the window's own clock, so tests and the pretend PC can say what time it is.

use std::collections::HashMap;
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
    pub title: String,
    /// What to do about it.
    pub words: String,
    /// The page that shows more.
    pub page: Option<i32>,
    /// The temperature its title names, in Celsius.
    pub reading: Option<f64>,
}

impl Trouble {
    /// Its title and words in the user's scale. Kept in Celsius, so what has passed follows a change of scale too.
    fn said(&self, scale: Scale) -> (String, String) {
        let title = match self.reading {
            Some(t) => self.title.replace(&Scale::Celsius.short(t), &scale.short(t)),
            None => scale.rewrite(&self.title),
        };
        (title, scale.rewrite(&self.words))
    }
}

struct Say {
    kind: Kind,
    severity: Severity,
    source: Source,
    page: Option<i32>,
}

impl Say {
    fn trouble(self, key: impl Into<String>, title: impl Into<String>, words: impl Into<String>) -> Trouble {
        let Say { kind, severity, source, page } = self;
        let (title, words) = (title.into(), words.into());
        Trouble { key: key.into(), kind, severity, source, title, words, page, reading: None }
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
        all.extend(safety(state));
        all.extend(heat(state));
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
        let why = health.last_failsafe_reason.as_deref().filter(|why| !why.is_empty());
        let title = why.map_or("Fans run at full speed".into(), |why| format!("Fans run at full speed: {why}"));
        let words = "They stay there until it is safe again. Close what is heavy and check that air can get through.";
        all.push(full().trouble("failsafe", title, words));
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
        Some(Trouble { reading: Some(t), ..trouble.trouble(format!("hot:{key}"), title, words) })
    });
    hot.collect()
}

/// The service's own sentences, with what to do about the ones we know. Left out: the pump's while the pump has an entry
/// of its own, and what only says that the service is starting or only looking.
fn warnings(state: &State) -> Vec<Trouble> {
    // How the service's sentence goes, and what we say instead.
    const KNOWN: [(&str, &str, &str); 6] = [
        ("PawnIO is missing", "A driver for fans and sensors is missing", "Run Control Spawn's installer again."),
        ("AsusFanControlService", "Another program also sets the fans", "Stop ASUS's fan service or remove Armoury Crate."),
        ("OpenRGB connection lost", "OpenRGB doesn't answer", "Start OpenRGB. The service tries again by itself."),
        ("GPU sensors stopped", "The graphics card's sensors stopped", "The fans run at full speed until they come back."),
        ("The fan guard stopped", "The fan guard stopped", "The BIOS has the fans until it is back."),
        ("The AIO pump", "The pump stopped spinning", "Check the pump's cable and power now."),
    ];
    let pump = state.fans.iter().any(|fan| fan.is_pump && fan.stalled);
    let shown = state.health.warnings.iter().filter(|warning| {
        let quiet = *warning == "Sensors are starting." || warning.starts_with("Observe mode");
        !quiet && !(pump && warning.starts_with("The AIO pump"))
    });
    let all = shown.map(|warning| {
        let trouble = say(Kind::Service, Severity::Look, Source::Service, None);
        match KNOWN.iter().find(|(part, ..)| warning.contains(part)) {
            Some((part, title, words)) => trouble.trouble(format!("warning:{part}"), *title, *words),
            None => {
                // In brackets stands what changes from try to try.
                let key = warning.split('(').next().unwrap_or_default();
                let words = format!("{warning} Today's app has the details.");
                trouble.trouble(format!("warning:{key}"), "The service reports a problem", words)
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
        let words = match &plugin.why {
            Some(why) => format!("{why} {words}"),
            None => words.into(),
        };
        let trouble = say(Kind::Plugins, severity, Source::Core, Some(PLUGINS));
        Some(trouble.trouble(format!("plugin:{}", plugin.id.as_str()), title, words))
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
    let title = if setup { format!("{name} needs setting up") } else { format!("{name} doesn't answer") };
    let advice = match device.row.icon {
        _ if setup => "Press Set up on the Plugins page.",
        Icon::Lamp => "Check that it has power. It comes back by itself.",
        Icon::Router => "Check that it has power and that this PC is on its network.",
        _ => "Check that it has power and is on your network.",
    };
    let words = match known.and_then(|d| d.reason.as_deref()) {
        Some(why) => format!("{why} {advice}"),
        None => advice.into(),
    };
    let page = if setup { PLUGINS } else { DEVICES };
    let trouble = say(Kind::Devices, Severity::Broken, source, Some(page));
    Some(trouble.trouble(format!("device:{name}:{nth}"), title, words))
}

#[derive(Debug, Clone)]
struct Entry {
    trouble: Trouble,
    since: Duration,
    /// When it stopped being true. None while it is.
    over: Option<Duration>,
    /// Whoever said it is quiet now.
    unheard: bool,
    told: bool,
}

/// What was seen since the window opened.
#[derive(Debug, Default)]
pub struct Log {
    entries: Vec<Entry>,
}

impl Log {
    /// Takes what is wrong now. Returns the Windows notices that are due: each trouble gets one at most.
    pub fn update(&mut self, state: &State, now: Duration, muted: &Muted) -> Vec<Notice> {
        if state.service == Service::Loading {
            return Vec::new();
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
        for trouble in current {
            match self.entries.iter_mut().find(|e| e.trouble.key == trouble.key) {
                Some(entry) => {
                    // Long gone, so this is a new one.
                    if entry.over.is_some_and(|over| now.saturating_sub(over) > SAME) {
                        (entry.since, entry.told) = (now, false);
                    }
                    // Got worse, which is news: a plugin that was starting again has given up.
                    if trouble.severity < entry.trouble.severity {
                        entry.told = false;
                    }
                    (entry.trouble, entry.over, entry.unheard) = (trouble, None, false);
                }
                None => self.entries.push(Entry { trouble, since: now, over: None, unheard: false, told: false }),
            }
        }
        self.forget();
        let mut notices = Vec::new();
        for entry in &mut self.entries {
            // Danger to the PC is told at once. The service may just be starting, so its silence waits like the rest.
            let urgent = entry.trouble.severity == Severity::Danger && entry.trouble.source != Source::Window;
            let waited = urgent || now.saturating_sub(entry.since) >= SETTLE;
            if entry.told || entry.over.is_some() || entry.unheard || !waited {
                continue;
            }
            // Also when its kind is off: switching it on later shouldn't bring up old news.
            entry.told = true;
            if !muted.has(entry.trouble.kind) {
                let (title, words) = entry.trouble.said(state.scale);
                notices.push(Notice { kind: entry.trouble.kind, title, words });
            }
        }
        notices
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
            self.entries.push(Entry { trouble, since, over: Some(over), unheard: false, told: true });
        };
        add(240, 60, stuck(&Fan { header: 2, name: "Radiator".into(), ..Fan::default() }));
        let lamp = say(Kind::Devices, Severity::Broken, Source::Service, Some(DEVICES));
        let words = "Check that it has power. It comes back by itself.";
        add(2 * 3600, 300, lamp.trouble("device:Desk lamp:1", "Desk lamp doesn't answer", words));
    }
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
    let (title, words) = entry.trouble.said(scale);
    Item::new(entry.trouble.severity, title, words, when, entry.trouble.page)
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
        assert_eq!(log.update(&stuck, START, &muted).len(), 1, "danger is told at once");
        for second in 1..30 {
            assert!(log.update(&stuck, after(second), &muted).is_empty());
        }
        // Gone and back soon: still the same one.
        log.update(&fine, after(31), &muted);
        assert_eq!(page(&fine, &log, after(31)).count, 0);
        assert!(log.update(&stuck, after(60), &muted).is_empty());
        let shown = page(&stuck, &log, after(120));
        assert_eq!((shown.count, shown.now[0].when.as_str()), (1, "Since 2 minutes ago"));
        log.update(&fine, after(130), &muted);
        let past = page(&fine, &log, after(190));
        assert_eq!((past.now.len(), past.lately[0].when.as_str()), (0, "Passed 1 minute ago"));
        // Long after, it is a new one.
        assert_eq!(log.update(&stuck, after(400), &muted).len(), 1);
        let new = page(&stuck, &log, after(400)).now.remove(0);
        assert_eq!(new.when, "Just now");
        // The screen reader hears the same.
        assert!(new.spoken.ends_with(" Just now."), "{}", new.spoken);
    }

    #[test]
    fn a_small_trouble_has_to_last_before_windows_hears_of_it() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let silent = pretend("device-silent");
        assert!(log.update(&silent, START, &muted).is_empty());
        assert_eq!(page(&silent, &log, START).count, 1, "the page has it at once");
        assert!(log.update(&silent, after(9), &muted).is_empty());
        let told = log.update(&silent, after(10), &muted);
        assert_eq!((told.len(), told[0].kind), (1, Kind::Devices));
    }

    #[test]
    fn a_trouble_that_gets_worse_is_told_again() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let stopped = pretend("plugin-stopped");
        let mut starting = stopped.clone();
        starting.core.as_mut().unwrap().plugins.last_mut().unwrap().state = PluginState::Restarting;
        assert!(log.update(&starting, START, &muted).is_empty());
        assert_eq!(log.update(&starting, after(10), &muted).len(), 1);
        let told = log.update(&stopped, after(20), &muted);
        assert_eq!((told.len(), told[0].title.as_str()), (1, "The Pretend plug plugin stopped"));
        assert!(log.update(&stopped, after(21), &muted).is_empty());
    }

    #[test]
    fn a_kind_that_is_off_stays_on_the_page() {
        let mut log = Log::default();
        let mut muted = Muted::default();
        muted.set(Kind::Fans, true);
        let stuck = pretend("fan-stopped");
        assert!(log.update(&stuck, START, &muted).is_empty());
        assert_eq!(page(&stuck, &log, START).count, 1);
        muted.set(Kind::Fans, false);
        assert!(log.update(&stuck, after(60), &muted).is_empty(), "no old news");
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
        assert!(log.update(&stuck, after(90), &muted).is_empty());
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
        assert!(troubles(&state)[1].words.starts_with("Something new happened."));
        state.health.warnings = vec!["The AIO pump has stopped spinning. Check it.".into()];
        state.fans[2].stalled = true;
        assert_eq!(titles(&state), ["The pump is too slow or stands still"]);
    }

    #[test]
    fn temperatures_follow_the_scale_also_once_they_have_passed() {
        let (mut log, muted) = (Log::default(), Muted::default());
        let mut hot = pretend("limit");
        hot.scale = Scale::Fahrenheit;
        let told = log.update(&hot, START, &muted);
        assert!(told.iter().any(|n| n.title == "The processor is at 196°"), "{told:?}");
        assert!(told.iter().any(|n| n.title.ends_with("196 °F")), "the service's own reason: {told:?}");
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
        assert!(all[0].words.starts_with("Type in its key."), "{}", all[0].words);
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
