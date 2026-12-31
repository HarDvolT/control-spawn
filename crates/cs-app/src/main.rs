//! The window. Started without arguments it shows this PC. `--pretend` shows a pretend one, `--picture <file.png>`
//! saves what the window shows and stops, `--scene`, `--page`, `--desk`, `--form`, `--rules <count>`, `--plug`,
//! `--reading`, `--range`, `--history` and `--size` choose what that is, and `--check` says in words if today's service
//! answers, and if the plugins beside this program run. `--plug` goes with `--pretend` and opens the panel of its plug.
//! `--state` goes with `--pretend` too and makes one thing go wrong: `loading`, `empty`, `old`, `no-service`,
//! `no-core`, `core-waits`, `setup-cut-off`, `no-guardian`, `bios-lost`, `limit`, `sensor-lost`, `read-only`, `versions`,
//! `service-version`, `plugin-stopped` or `damaged-files`.
//! `--page 6` is "Your PC": `--reading` is `cpu-temp`, `gpu-temp`, `fan-2` and so on, `--range` is `30m`, `24h` or `7d`,
//! and `--history hour` or `--history none` gives the pretend PC only what today's service would have.
//! `--page 8` is the bell's page. With `--pretend`, `--past` gives it a made-up past, and `--state` also takes
//! `fan-stopped`, `device-silent` and `trouble`. `--mute fans,heat` shows those Windows notices switched off, for this
//! run only.
//! `--search <words>` opens the search with that typed. `--undo` goes with `--pretend` and makes one change that can be
//! taken back: `scene`, `look`, `follow` or `lamp`. `--rule` goes with `--pretend` too and opens the form for the rule in
//! that row of the Rules page, or with `-1` for a new one. `--page 7` is "Your scenes", and `--edit-scene` opens its form in
//! the same way. `--scenes <count>` adds that many to those of the pretend core.
//! `--page 9` is the settings. `--degrees celsius` or `fahrenheit` and `--motion less` or `full` choose for this run only,
//! and nothing is saved then. `--about` opens About, and `--licence 0` or `1` one of its texts. With `--pretend`,
//! `--settings-state` takes `damaged`, `unsaved`, `tray`, `start-on`, `start-refused`, `no-start` or `windows-still`,
//! several with commas between them.
//! `--core-answers` only says, by its exit code, whether the core lets this window in: setup asks that, because the core
//! answers nobody else.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::process::{Child, Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cs_app::alerts::{self, KINDS, Severity};
use cs_app::cooling::{self, Cooling};
use cs_app::core;
use cs_app::demo;
use cs_app::devices::{self, Device, LampChange, Which};
use cs_app::health::{self, Action, CoreLink, DEVICES, LIGHTING, Service, YOUR_PC};
use cs_app::history::{self, History, RANGES, Range, Reading};
use cs_app::lighting::{self, Change, EFFECTS, Effect, PART_NAMES, PARTS};
use cs_app::notices::{self, Muted, Notifier};
use cs_app::plugins;
use cs_app::room::{self, Place, Thing};
use cs_app::rule_form::{ACTS, DOES, Draft, ENDS, TRIGGERS};
use cs_app::rules;
use cs_app::scale::Scale;
use cs_app::scene::{LIGHTS, Light, Picture, Rgb, Scene};
use cs_app::scene_form::{self, Takes};
use cs_app::scenes;
use cs_app::search::{self, Go};
use cs_app::service::{self, News};
use cs_app::settings::{self, Autostart, Facts, PretendAutostart, SETTINGS, Settings};
use cs_app::start;
use cs_app::state::{Clock, State};
use cs_app::undo::{self, Undo};
use cs_app::view::{self, Home, Icon, Mood};
use cs_ipc::core::{Ask, ClosedNote, Filled, Plug, PluginState, RuleName, RuleSave, SceneName, Snapshot, UndoStep};
use cs_model::DeviceId;
use cs_rules::{Rule, RuleId};
#[cfg(windows)]
use cs_win::motion::less_motion as windows_less;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};
use tokio::sync::mpsc::UnboundedReceiver;

/// What Slint makes of the files in `ui/`. Our own rules don't fit written-out code.
mod ui {
    #![allow(clippy::all, clippy::unwrap_used)]
    slint::include_modules!();
}
use ui::{
    AlertRow, BannerRow, CardRow, ChartRow, ConnectorRow, DeviceRow, EffectRow, EmptyRow, FanRow, FieldRow, FoundRow, KindRow,
    LineRow, Link, Look, LookRow, MainWindow, PanelRow, PluginRow, ReadingRow, RoomRow, RuleFormRow, RuleRow, SceneFormRow,
    SceneRow, SearchRow, SettingsRow, Stage, TempRow,
};

/// How long the lights take to change colour.
const FADE: Duration = Duration::from_millis(600);
/// The service takes speeds from 0 to 2.
const FASTEST: f64 = 2.0;

type Failed = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    // First, before anything talks to the core: a core that is a service has to see which program we are.
    #[cfg(windows)]
    if let Err(error) = cs_win::let_service_see_us(core::SERVICE) {
        eprintln!("the core won't let this window in: {error}");
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| arguments.iter().any(|a| a == name);
    let after = |name: &str| arguments.iter().position(|a| a == name).and_then(|i| arguments.get(i + 1)).cloned();
    let done = if has("--core-answers") {
        core_answers()
    } else if has("--check") {
        check()
    } else {
        let pretend = has("--pretend").then(|| Pretend {
            form: after("--form").and_then(|p| p.parse().ok()),
            rules: after("--rules").and_then(|p| p.parse().ok()),
            rule: after("--rule").and_then(|p| p.parse().ok()),
            scenes: after("--scenes").and_then(|p| p.parse().ok()).unwrap_or(0),
            edit_scene: after("--edit-scene").and_then(|p| p.parse().ok()),
            plug: has("--plug"),
            history: after("--history"),
            state: after("--state"),
            undo: after("--undo"),
            past: has("--past"),
        });
        let chosen = Chosen {
            mute: after("--mute"),
            degrees: after("--degrees"),
            motion: after("--motion"),
            about: has("--about"),
            licence: after("--licence").and_then(|p| p.parse().ok()),
            state: after("--settings-state"),
        };
        // Without words after it, the search opens empty.
        let search = has("--search").then(|| after("--search").filter(|w| !w.starts_with("--")).unwrap_or_default());
        let reading = after("--reading").and_then(|r| Reading::parse(&r)).unwrap_or_default();
        let range = after("--range").and_then(|r| Range::parse(&r)).unwrap_or_default();
        open(
            pretend,
            (reading, range),
            (after("--picture"), after("--size")),
            (after("--page").and_then(|p| p.parse().ok()).unwrap_or(0), has("--desk")),
            after("--scene"),
            search,
            chosen,
        )
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Fine when the core sends this window its first news. It asks for nothing.
fn core_answers() -> Result<(), Failed> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let (_asks, asked) = tokio::sync::mpsc::unbounded_channel();
    let follow = core::follow(asked, |news| !matches!(news, core::News::Snapshot(_)));
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), follow).await })
        .map_err(|_| "the core doesn't answer")?;
    Ok(())
}

/// One state from the real service, in words. For CI and for looking into trouble.
fn check() -> Result<(), Failed> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut seen = None;
    let follow = service::follow(|news| match news {
        News::State(state) => {
            seen = Some(state);
            false
        }
        News::Gone => true,
        News::Differs => false,
    });
    // Its first start on a busy CI machine can take long.
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(60), follow).await })
        .map_err(|_| "no service in 60 seconds")?;
    println!("{:#?}", view::home(&*seen.ok_or("the service speaks another version")?));
    // Ours, when the core is no service. Kept until the end: it ends with us.
    let started = start_core();
    if started.is_none() && !core::is_a_service() {
        return Ok(());
    }
    // Kept open until the end: without anybody to ask, there is nobody to listen for.
    let (_asks, asked) = tokio::sync::mpsc::unbounded_channel();
    let mut last = None;
    let follow = core::follow(asked, |news| {
        let core::News::Snapshot(snapshot) = news else { return true };
        let run = !snapshot.plugins.is_empty() && snapshot.plugins.iter().all(|p| p.state == PluginState::Running);
        last = Some(snapshot);
        !run
    });
    let done = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(30), follow).await });
    println!("{last:#?}");
    done.map_err(|_| "the plugins don't run after 30 seconds")?;
    Ok(())
}

/// What only the pretend PC can be asked to show.
struct Pretend {
    form: Option<i32>,
    rules: Option<usize>,
    rule: Option<i32>,
    scenes: u8,
    edit_scene: Option<i32>,
    plug: bool,
    /// `hour` or `none`. Without it there is a made-up week.
    history: Option<String>,
    /// What goes wrong, by one of [`demo::STATES`].
    state: Option<String>,
    /// A change to show the line of the undo for.
    undo: Option<String>,
    /// Made-up troubles that have passed, for the bell.
    past: bool,
}

/// What the command line asks of the settings.
struct Chosen {
    /// The notices switched off for this run.
    mute: Option<String>,
    degrees: Option<String>,
    motion: Option<String>,
    about: bool,
    licence: Option<i32>,
    /// What only the pretend PC can be asked to show.
    state: Option<String>,
}

/// The settings as the window has them now.
#[derive(Default)]
struct Own {
    /// The `still` of the facts is what the window and the lights go by.
    facts: Facts,
    /// Where they are saved, when they are.
    file: Option<std::path::PathBuf>,
    autostart: Option<Box<dyn Autostart>>,
}

/// Only Windows can be asked.
#[cfg(not(windows))]
fn windows_less() -> Option<bool> {
    None
}

/// Reads the settings and takes what the command line chose over them.
fn own_settings(pretend: bool, chosen: &Chosen) -> Result<Own, Failed> {
    let mut own = Own::default();
    own.facts.pretend = pretend;
    // The pretend PC has its own Windows.
    own.facts.windows_less = if pretend { Some(false) } else { windows_less() };
    if let Some(file) = settings::file().filter(|_| !pretend) {
        (own.facts.settings, own.facts.unreadable) = settings::load(&file);
        // What holds for one run only is never written down.
        own.file = (chosen.degrees.is_none() && chosen.motion.is_none()).then_some(file);
    }
    if let Some(degrees) = &chosen.degrees {
        own.facts.settings.scale = Scale::parse(degrees).ok_or("--degrees takes celsius or fahrenheit")?;
    }
    own.facts.settings.less_motion = match chosen.motion.as_deref() {
        None => own.facts.settings.less_motion,
        Some("less") => Some(true),
        Some("full") => Some(false),
        Some(_) => return Err("--motion takes less or full".into()),
    };
    if pretend {
        let (mut on, mut refuses, mut none) = (false, false, false);
        for name in chosen.state.iter().flat_map(|names| names.split(',')) {
            match name {
                "damaged" => own.facts.unreadable = true,
                "unsaved" => own.facts.unsaved = true,
                "tray" => own.facts.tray = true,
                "start-on" => on = true,
                "start-refused" => (refuses, own.facts.start_refused) = (true, true),
                "no-start" => none = true,
                "windows-still" => own.facts.windows_less = Some(true),
                _ => {
                    let all = "damaged, unsaved, tray, start-on, start-refused, no-start, windows-still";
                    return Err(format!("--settings-state takes: {all}").into());
                }
            }
        }
        if !none {
            own.autostart = Some(Box::new(PretendAutostart::new(on, refuses)));
        }
    }
    Ok(own)
}

fn open(
    pretend: Option<Pretend>,
    chart: (Reading, Range),
    (picture, size): (Option<String>, Option<String>),
    (page, desk): (i32, bool),
    scene: Option<String>,
    search: Option<String>,
    chosen: Chosen,
) -> Result<(), Failed> {
    let window = MainWindow::new()?;
    // Only the real PC, and not while a picture is taken, reads the switches' file and sends notices.
    let real = pretend.is_none() && picture.is_none();
    let mutes = notices::file().filter(|_| pretend.is_none() && chosen.mute.is_none());
    let muted = match &chosen.mute {
        Some(names) => Muted::parse(names),
        None => mutes.as_deref().map(Muted::load).unwrap_or_default(),
    };
    let own = own_settings(pretend.is_some(), &chosen)?;
    // The plug is in the room, whatever else was asked for. Set before anything is drawn, so the picture waits for it.
    let plug = pretend.as_ref().is_some_and(|p| p.plug);
    let about = chosen.about || chosen.licence.is_some();
    window.set_page(if plug {
        DEVICES
    } else if about {
        SETTINGS
    } else {
        page
    });
    window.set_settings_view(i32::from(about));
    window.set_desk(desk && !plug);
    if let Some((width, height)) = size.as_deref().and_then(|s| s.split_once('x')) {
        window.window().set_size(slint::LogicalSize::new(width.parse()?, height.parse()?));
    }
    let (asks, asked) = tokio::sync::mpsc::unbounded_channel();
    let still = Arc::new(AtomicBool::default());
    let shown = Arc::new(Shown {
        state: Mutex::new(State { service: Service::Loading, ..State::default() }),
        core: Mutex::default(),
        core_link: Mutex::default(),
        asks,
        pretends: AtomicBool::default(),
        asking: Mutex::default(),
        chart: Mutex::new(chart),
        lights: lights(window.as_weak(), still.clone())?,
        still,
        own: Mutex::new(own),
        hits: Mutex::default(),
        undo: Mutex::default(),
        // A picture can take a while on a busy machine, and its line should still be there.
        holds_undo: picture.is_some(),
        bell: Mutex::new(Bell { log: alerts::Log::default(), muted, failed: false }),
        notifier: notices::windows().filter(|_| real),
        mutes,
        opened: Instant::now(),
        draft: Mutex::default(),
        scene_draft: Mutex::default(),
        asking_rule: Mutex::default(),
    });
    let effects: Vec<EffectRow> = EFFECTS.iter().map(effect_row).collect();
    window.set_effects(ModelRc::new(VecModel::from(effects)));
    let names: Vec<slint::SharedString> = PART_NAMES.into_iter().map(Into::into).collect();
    window.set_part_names(ModelRc::new(VecModel::from(names)));
    on_window(&window, MainWindow::on_choose_scene, &shown, |window, shown, chosen: i32| {
        // On a line of its own: choosing it needs the state again.
        let scene = usize::try_from(chosen).ok().and_then(|i| view::home(&shown.state()).scenes.into_iter().nth(i));
        if let Some(scene) = scene {
            choose_scene(window, shown, &scene);
        }
    });
    listen_to_search(&window, &shown);
    listen_to_undo(&window, &shown);
    listen_to_lighting(&window, &shown);
    listen_to_devices(&window, &shown);
    listen_to_plugins(&window, &shown);
    listen_to_rules(&window, &shown);
    listen_to_scenes(&window, &shown);
    listen_to_notes(&window, &shown);
    listen_to_your_pc(&window, &shown);
    listen_to_alerts(&window, &shown);
    listen_to_settings(&window, &shown);
    listen_to_front(&window, &shown);
    // Before the first picture, and before anybody answers: the settings need nobody.
    shown.apply_motion(&window);
    shown.put_settings(&window, &shown.state());
    if let Some(licence) = chosen.licence {
        window.invoke_read_licence(licence);
    }
    // Ends the core when the window ends, whichever way that is.
    let core: Rc<RefCell<Option<Child>>> = Rc::default();
    if let Some(Pretend {
        form,
        rules: count,
        rule,
        scenes: more,
        edit_scene,
        history: kept,
        state: wrong,
        undo: change,
        past,
        ..
    }) = pretend
    {
        let chosen = demo::SCENES.into_iter().find(|name| scene.as_deref() == Some(name));
        let chosen = chosen.unwrap_or(demo::SCENES[0]);
        shown.pretend(&window, chosen);
        if let Some(wrong) = wrong {
            let state =
                demo::in_state(&wrong, chosen).ok_or_else(|| format!("--state takes one of: {}", demo::STATES.join(", ")))?;
            shown.show(&window, state);
        }
        if past {
            let now = shown.clock();
            shown.bell().log.pretend(now);
            shown.put_alerts(&window, &shown.state());
        }
        if let Some(kept) = kept {
            let mut state = shown.state().clone();
            state.history = Arc::new(match kept.as_str() {
                "hour" => demo::readings(&state, history::HOUR),
                _ => History::default(),
            });
            shown.show(&window, state);
        }
        if let Some(plugin) = form {
            window.invoke_set_up_plugin(plugin);
        }
        if let Some(count) = count {
            let mut state = shown.state().clone();
            state.rules = Some(demo::rules(count));
            shown.show(&window, state);
        }
        if let Some(row) = rule {
            window.invoke_change_rule(row);
        }
        for number in 1..=more {
            window.invoke_change_scene(-1);
            window.invoke_scene_named(format!("Scene {number}").into());
            window.invoke_save_scene();
        }
        if let Some(row) = edit_scene {
            window.invoke_change_scene(row);
        }
        if plug {
            let at = devices::all(&shown.state()).iter().position(|d| d.row.icon == Icon::Plug);
            if let Some(at) = at.and_then(|at| i32::try_from(at).ok()) {
                window.invoke_pick_device(at);
            }
        }
        if let Some(change) = change {
            make_a_change(&window, &shown, &change)?;
        }
    } else {
        *core.borrow_mut() = start_core();
        follow(window.as_weak(), shown.clone(), asked)?;
    }
    listen_to_trouble(&window, &shown, &core);
    window.on_pretend({
        let (window, shown) = (window.as_weak(), shown.clone());
        move || {
            if let Some(window) = window.upgrade() {
                shown.undo().clear();
                window.set_undo("".into());
                shown.pretend(&window, demo::SCENES[0]);
            }
        }
    });
    if let Some(words) = search {
        open_search(&window, &shown, &words);
    }
    let photographer = slint::Timer::default();
    if let Some(file) = picture {
        let weak = window.as_weak();
        let since = Instant::now();
        let has_core = core.borrow().is_some() || (!shown.pretends() && core::is_a_service());
        photographer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
            if let Some(window) = weak.upgrade() {
                // Without a service there are no colours to wait for, only the dark picture itself.
                let drawn = window.get_scene().size().width > 0;
                let ready = match window.get_link() {
                    Link::Live | Link::Old | Link::Core => window.get_settled() && (window.get_core() || !has_core),
                    Link::Gone | Link::Differs => drawn,
                    // Once the grey shapes show.
                    Link::Connecting => drawn && window.get_slow(),
                };
                if !ready && since.elapsed() < Duration::from_secs(30) {
                    return;
                }
                if let Err(error) = photograph(&window, &file) {
                    eprintln!("no picture: {error}");
                }
            }
            // Fails only when there is no loop to stop.
            let _ = slint::quit_event_loop();
        });
    }
    window.run()?;
    drop(core);
    Ok(())
}

fn photograph(window: &MainWindow, file: &str) -> Result<(), Failed> {
    let shot = window.window().take_snapshot()?;
    image::save_buffer(file, shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8)?;
    Ok(())
}

/// What the window shows now.
struct Shown {
    state: Mutex<State>,
    /// What the core said last. It has a pipe of its own, so it comes at other times than the rest.
    core: Mutex<Option<Snapshot>>,
    core_link: Mutex<CoreLink>,
    asks: tokio::sync::mpsc::UnboundedSender<Ask>,
    /// The made-up PC of this window, and nothing real. Today's service can pretend too, but then it is asked and heard.
    pretends: AtomicBool,
    /// The plug that "Turn it off?" is asked about. By its id: the list can change while the question is open.
    asking: Mutex<Option<DeviceId>>,
    /// What the chart on "Your PC" is about, and how far back it goes.
    chart: Mutex<(Reading, Range)>,
    lights: mpsc::Sender<Wish>,
    /// Less motion: the lights jump to their colours. The thread that draws them reads it.
    still: Arc<AtomicBool>,
    own: Mutex<Own>,
    /// The rows of the open search.
    hits: Mutex<Vec<search::Entry>>,
    undo: Mutex<Undo>,
    holds_undo: bool,
    bell: Mutex<Bell>,
    /// Who sends the Windows notices. None for a pretend PC and for a picture.
    notifier: Option<Box<dyn Notifier>>,
    /// Where the notices' switches are kept, when they are.
    mutes: Option<std::path::PathBuf>,
    opened: Instant,
    /// The rule that is being made or changed.
    draft: Mutex<Option<Draft>>,
    /// The scene that is being made or changed.
    scene_draft: Mutex<Option<scene_form::Draft>>,
    /// The rule in the list that "Delete this rule?" is asked about. By its id: the list can change meanwhile.
    asking_rule: Mutex<Option<RuleId>>,
}

/// What the bell remembers while the window is open.
struct Bell {
    log: alerts::Log,
    muted: Muted,
    /// Windows didn't take the last notice.
    failed: bool,
}

/// A picture and the colours of its lights.
#[derive(Clone, PartialEq)]
struct Wish {
    /// What stands in the room.
    things: Vec<Thing>,
    /// The room, or the PC alone.
    room: bool,
    colours: Vec<Rgb>,
}

impl Shown {
    fn show(&self, window: &MainWindow, mut state: State) {
        // The pretend PC brings its own.
        if !self.pretends() {
            state.core = self.core().clone();
            state.core_link = *self.core_link();
            state.clock = Some(Clock::now());
            lighting::use_core(&mut state);
        }
        state.scale = self.scale();
        put_plugins(window, &state);
        put(window, view::home(&state));
        window.set_link(match health::link(&state) {
            health::Link::Connecting => Link::Connecting,
            health::Link::Live => Link::Live,
            health::Link::Old => Link::Old,
            health::Link::Core => Link::Core,
            health::Link::Gone => Link::Gone,
            health::Link::Differs => Link::Differs,
        });
        put_cooling(window, cooling::cooling(&state));
        self.put_rules(window, &state);
        self.put_rule_form(window, &state);
        self.put_scenes(window, &state);
        let notes = state.core.iter().flat_map(|core| &core.notes).map(Into::into).collect();
        if let Some(list) = refill(&window.get_notes(), notes) {
            window.set_notes(list);
        }
        put_look(window, &state);
        self.ring(&state);
        self.draw(window, &state);
        *self.state() = state;
        if window.get_searching() {
            self.refresh_search(window);
        }
    }

    /// News can come while the search is open. The picked row stays picked, by its name.
    fn refresh_search(&self, window: &MainWindow) {
        let at = usize::try_from(window.get_search_at()).unwrap_or(0);
        let picked = self.hits().get(at).map(|hit| hit.title.clone());
        self.find(window, &window.get_search_text());
        let at = picked.and_then(|title| self.hits().iter().position(|hit| hit.title == title));
        window.set_search_at(at.and_then(|at| i32::try_from(at).ok()).unwrap_or(0));
    }

    /// Fills the search's rows, with the first one picked.
    fn find(&self, window: &MainWindow, words: &str) {
        let state = self.state();
        let hits = search::find(search::entries(&state, self.pretends()), words);
        let rows = hits.iter().map(|hit| SearchRow {
            title: (&hit.title).into(),
            note: hit.note.into(),
            kind: hit.kind.into(),
            spoken: hit.spoken().into(),
        });
        window.set_search_nothing(search::nothing(&state).into());
        window.set_search_at(0);
        // The same list is filled again where it can be.
        if let Some(list) = refill(&window.get_hits(), rows.collect()) {
            window.set_hits(list);
        }
        *self.hits() = hits;
    }

    /// Offers to take a change back. None when there is nothing to take back.
    fn offer(&self, window: &MainWindow, step: Option<undo::Step>) {
        if let Some(step) = step {
            self.undo().offer(step, Instant::now());
            self.put_undo(window);
        }
    }

    /// The question under a rule stays only while that rule is in the list.
    fn put_rules(&self, window: &MainWindow, state: &State) {
        let page = rules::page(state);
        let asked = {
            let mut asking = self.asking_rule();
            if !page.rows.iter().any(|row| Some(&row.id) == asking.as_ref()) {
                *asking = None;
            }
            asking.clone()
        };
        put_rules(window, page, asked.as_ref(), state.scale);
    }

    /// Nothing while no rule is being made. Without the core it stays, with the last list there was.
    fn put_rule_form(&self, window: &MainWindow, state: &State) {
        let mut draft = self.draft();
        let Some(draft) = draft.as_mut() else { return window.set_rule_editing(false) };
        if let Some(list) = rules::list(state) {
            draft.seen = list.into_owned();
        }
        let list = &draft.seen;
        let at = |found: Option<usize>| found.and_then(|at| i32::try_from(at).ok()).unwrap_or(-1);
        let (whole, says) = match (&draft.said, draft.rule()) {
            (Some(why), _) => (false, why.clone()),
            (None, Ok(rule)) => (true, rules::sentence(list, &rule)),
            (None, Err(missing)) => (false, missing),
        };
        window.set_rule_form(RuleFormRow {
            known: draft.id.is_some(),
            says: says.into(),
            whole,
            pressed: draft.pressed,
            when: at(TRIGGERS.iter().position(|when| *when == draft.when)),
            time: (&draft.time).into(),
            program: (&draft.program).into(),
            act: at(ACTS.iter().position(|act| *act == draft.act)),
            scene: at(draft.scene_in(list)),
            lamp: at(draft.lamp_in(list)),
            does: at(DOES.iter().position(|does| *does == draft.does)),
            brightness: f32::from(draft.brightness) / 100.0,
            then: at(ENDS.iter().position(|end| *end == draft.then)),
            ends: at(Some(draft.ends())),
            minutes: (&draft.minutes).into(),
            asks: draft.asks,
            waiting: draft.waiting,
        });
        if let Some(scenes) = refill(&window.get_rule_scenes(), list.scenes.iter().map(Into::into).collect()) {
            window.set_rule_scenes(scenes);
        }
        if let Some(lamps) = refill(&window.get_rule_lamps(), list.lamps.iter().map(|(_, name)| name.into()).collect()) {
            window.set_rule_lamps(lamps);
        }
        window.set_rule_editing(true);
    }

    /// The page "Your scenes", and its form while one is open.
    fn put_scenes(&self, window: &MainWindow, state: &State) {
        window.set_can_edit_scenes(scene_form::can_edit(state));
        let rows = scene_form::rows(state).into_iter().map(|row| SceneRow {
            name: row.name.into(),
            words: row.words.into(),
            on: row.on,
            lit: row.colour.is_some(),
            colour: row.colour.map(colour).unwrap_or_default(),
        });
        // The same lists are filled again, so the keyboard keeps its place in them.
        if let Some(list) = refill(&window.get_scene_rows(), rows.collect()) {
            window.set_scene_rows(list);
        }
        let draft = self.scene_draft();
        window.set_scene_editing(draft.is_some());
        let Some(draft) = draft.as_ref() else { return };
        let (lights, lamps) = (draft.lights(state), draft.lamps(state));
        let at = |half: &scene_form::Half| half.picked.and_then(|at| i32::try_from(at).ok()).unwrap_or(-1);
        let words = |half: &scene_form::Half| half.choices.iter().map(|takes| takes.words().into()).collect();
        if let Some(list) = refill(&window.get_scene_lights(), words(&lights)) {
            window.set_scene_lights(list);
        }
        if let Some(list) = refill(&window.get_scene_lamps(), words(&lamps)) {
            window.set_scene_lamps(list);
        }
        window.set_scene_form(SceneFormRow {
            known: draft.is_known(),
            name: (&draft.name).into(),
            light: at(&lights),
            lights_words: lights.words.into(),
            lamp: at(&lamps),
            lamps_words: lamps.words.into(),
            said: draft.said.clone().unwrap_or_default().into(),
            waiting: draft.waiting,
            asks: draft.asks,
            delete_words: draft.delete_words(state).into(),
        });
    }

    fn put_undo(&self, window: &MainWindow) {
        let line = if self.pretends() { self.undo().line().into() } else { undo::of_core(self.core().as_ref()).into() };
        window.set_undo(line);
    }

    /// The picture for the page that is open, and what the Devices page says.
    fn draw(&self, window: &MainWindow, state: &State) {
        let devices = half(window, state);
        self.put_devices(window, &devices);
        let things = devices.iter().map(|d| d.thing).collect();
        let room = window.get_page() == DEVICES;
        let colours =
            if room { devices.into_iter().flat_map(|d| d.colours).collect() } else { lighting::colours(state).to_vec() };
        // The lights' thread ends with the window.
        let _ = self.lights.send(Wish { things, room, colours });
        put_health(window, state);
        self.put_your_pc(window, state);
        self.put_alerts(window, state);
        if window.get_page() == SETTINGS {
            self.put_settings(window, state);
        }
    }

    fn put_settings(&self, window: &MainWindow, state: &State) {
        let page = settings::page(&self.own().facts, state);
        window.set_settings(SettingsRow {
            fahrenheit: page.fahrenheit,
            celsius_says: page.celsius_says.into(),
            fahrenheit_says: page.fahrenheit_says.into(),
            sample: page.sample.into(),
            motion: page.motion,
            motion_words: page.motion_words.into(),
            tray_on: page.tray_on,
            tray_can: page.tray_can,
            tray_words: page.tray_words.into(),
            start_on: page.start_on,
            start_can: page.start_can,
            start_words: page.start_words.into(),
            file: page.file.into(),
        });
    }

    /// Tells the window and the lights whether to hold still.
    fn apply_motion(&self, window: &MainWindow) {
        let still = self.own().facts.still();
        self.still.store(still, Ordering::Relaxed);
        window.global::<Look>().set_still(still);
    }

    /// Windows' wish can change while the window is open. The pretend PC's stays as it was made.
    fn ask_windows(&self, window: &MainWindow) {
        {
            let mut own = self.own();
            let now = windows_less();
            if own.facts.pretend || own.facts.windows_less == now {
                return;
            }
            own.facts.windows_less = now;
        }
        self.apply_motion(window);
        self.put_settings(window, &self.state());
    }

    /// Changes a setting, saves it at once and shows what follows from it.
    fn change_settings(&self, window: &MainWindow, change: impl FnOnce(&mut Settings)) {
        {
            let mut own = self.own();
            let Own { facts, file, .. } = &mut *own;
            change(&mut facts.settings);
            if let Some(file) = file {
                facts.unsaved = facts.settings.save(file).is_err();
                facts.unreadable &= facts.unsaved;
            }
        }
        self.apply_motion(window);
        let state = self.state().clone();
        // Before the service's first word there is only the page itself to draw.
        if state.service == Service::Loading && !self.pretends() {
            self.put_settings(window, &state);
        } else {
            self.show(window, state);
        }
    }

    fn scale(&self) -> Scale {
        self.own().facts.settings.scale
    }

    fn own(&self) -> MutexGuard<'_, Own> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The window's own clock for the bell. A day ahead, so that the pretend past fits before it.
    fn clock(&self) -> Duration {
        Duration::from_secs(24 * 60 * 60) + self.opened.elapsed()
    }

    /// Writes down what is wrong now, and sends the Windows notices that are due.
    fn ring(&self, state: &State) {
        let now = self.clock();
        let due = {
            let mut bell = self.bell();
            let Bell { log, muted, .. } = &mut *bell;
            log.update(state, now, muted)
        };
        // Not under the lock: Windows may run the window's own events while it sends.
        if let Some(notifier) = self.notifier.as_ref().filter(|_| !self.pretends()) {
            for notice in due {
                let failed = notifier.show(&notice).is_err();
                self.bell().failed = failed;
            }
        }
    }

    /// The bell's count is on every page. The lists are filled in place, so the keyboard keeps its place in them.
    fn put_alerts(&self, window: &MainWindow, state: &State) {
        let bell = self.bell();
        let page = alerts::page(state, &bell.log, self.clock());
        window.set_wrong(i32::try_from(page.count).unwrap_or(i32::MAX));
        window.set_danger(page.danger);
        window.set_bell_name(page.bell.into());
        window.set_calm(page.calm.into());
        window.set_memory(page.memory.into());
        if let Some(list) = refill(&window.get_alerts(), page.now.into_iter().map(alert_row).collect()) {
            window.set_alerts(list);
        }
        if let Some(list) = refill(&window.get_lately(), page.lately.into_iter().map(alert_row).collect()) {
            window.set_lately(list);
        }
        let kinds = KINDS.map(|kind| KindRow { name: kind.name().into(), on: !bell.muted.has(kind) });
        if let Some(list) = refill(&window.get_kinds(), kinds.into()) {
            window.set_kinds(list);
        }
        let words = notices::words(self.pretends(), self.notifier.is_some(), bell.failed);
        window.set_notice_words(words.into());
    }

    /// Worked out only while the page is open: a week of readings is a lot to go through every second.
    fn put_your_pc(&self, window: &MainWindow, state: &State) {
        if window.get_page() != YOUR_PC {
            return;
        }
        let (reading, range) = *self.chart();
        let page = history::page(state, reading, range);
        let rows = page.choices.into_iter().map(|c| ReadingRow { name: c.name.into(), value: c.value.into() });
        // The same list is filled again, so the keyboard keeps its place in it.
        if let Some(list) = refill(&window.get_readings(), rows.collect()) {
            window.set_readings(list);
        }
        window.set_reading(i32::try_from(page.picked).unwrap_or(0));
        window.set_range(RANGES.iter().position(|r| *r == range).and_then(|i| i32::try_from(i).ok()).unwrap_or(0));
        let chart = page.chart;
        window.set_chart(ChartRow {
            name: chart.name.into(),
            now: chart.now.into(),
            highest: chart.highest.into(),
            lowest: chart.lowest.into(),
            high_mark: chart.high_mark.into(),
            low_mark: chart.low_mark.into(),
            high_at: chart.high_at as f32,
            low_at: chart.low_at as f32,
            path: chart.path.into(),
            empty: chart.empty.into(),
            note: chart.note.into(),
            from: chart.from.into(),
            middle: chart.middle.into(),
            until: chart.until.into(),
            spoken: chart.spoken.into(),
        });
    }

    /// The question stays only while the picked thing is still that plug, and can still be turned off.
    fn put_devices(&self, window: &MainWindow, all: &[Device]) {
        let picked = usize::try_from(window.get_device()).ok().and_then(|i| all.get(i));
        let asks = {
            let mut asking = self.asking();
            if asking.as_ref() != picked.and_then(|device| device.panel.plug.as_ref()) {
                *asking = None;
            }
            asking.is_some()
        };
        put_devices(window, all, asks);
    }

    fn pretend(&self, window: &MainWindow, scene: &str) {
        // What was seen of the real PC has no place beside made-up numbers.
        if !self.pretends.swap(true, Ordering::Relaxed) {
            self.bell().log = alerts::Log::default();
        }
        self.show(window, demo::state(scene));
    }

    fn pretends(&self) -> bool {
        self.pretends.load(Ordering::Relaxed)
    }

    /// The core has its own news. The rest stays as it is.
    fn heard_core(&self, window: &MainWindow, core: Option<Snapshot>, link: CoreLink) {
        *self.core() = core;
        *self.core_link() = link;
        self.put_undo(window);
        if self.pretends() {
            return;
        }
        if link != CoreLink::Fine {
            if let Some(draft) = self.draft().as_mut() {
                draft.lost();
            }
            if let Some(draft) = self.scene_draft().as_mut() {
                draft.lost();
            }
        }
        let state = self.state().clone();
        // Before the service's first word there is nothing to draw it on.
        if state.service != Service::Loading {
            self.show(window, state);
        }
    }

    /// Today's service doesn't answer, or speaks another version. The new core may still know its own devices.
    fn no_service(&self, window: &MainWindow, differs: bool) {
        let state = health::lost(&self.state(), differs);
        self.show(window, state);
    }

    fn ask(&self, ask: Ask) {
        // Its thread ends with the window.
        let _ = self.asks.send(ask);
    }

    // Whoever panicked left a whole value behind: these are only ever replaced or changed in one step.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn core(&self) -> MutexGuard<'_, Option<Snapshot>> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn core_link(&self) -> MutexGuard<'_, CoreLink> {
        self.core_link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asking(&self) -> MutexGuard<'_, Option<DeviceId>> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn chart(&self) -> MutexGuard<'_, (Reading, Range)> {
        self.chart.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hits(&self) -> MutexGuard<'_, Vec<search::Entry>> {
        self.hits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The core's word on a rule it was sent: for the form that waits for it, else a line like any other no.
    fn heard_saved(&self, window: &MainWindow, rule: &Rule, refused: Option<String>) {
        let ours = self.draft().as_mut().and_then(|draft| draft.answered(rule, refused.as_deref()));
        match ours {
            Some(true) => {
                *self.draft() = None;
                window.set_rule_editing(false);
                window.invoke_rest_keys();
            }
            Some(false) => self.put_rule_form(window, &self.state()),
            None => {
                if let Some(why) = refused {
                    window.set_hint(why.into());
                }
            }
        }
    }

    /// The same for a scene.
    fn heard_saved_scene(&self, window: &MainWindow, scene: &cs_ipc::core::Scene, refused: Option<String>) {
        let ours = self.scene_draft().as_mut().and_then(|draft| draft.answered(scene, refused.as_deref()));
        match (ours, refused) {
            (Some(done), _) => {
                if done {
                    *self.scene_draft() = None;
                    window.invoke_rest_keys();
                }
                self.put_scenes(window, &self.state());
            }
            (None, Some(why)) => window.set_hint(why.into()),
            (None, None) => {}
        }
    }

    fn draft(&self) -> MutexGuard<'_, Option<Draft>> {
        self.draft.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn scene_draft(&self) -> MutexGuard<'_, Option<scene_form::Draft>> {
        self.scene_draft.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asking_rule(&self) -> MutexGuard<'_, Option<RuleId>> {
        self.asking_rule.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn undo(&self) -> MutexGuard<'_, Undo> {
        self.undo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bell(&self) -> MutexGuard<'_, Bell> {
        self.bell.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn alert_row(item: alerts::Item) -> AlertRow {
    AlertRow {
        level: item.level.into(),
        title: item.title.into(),
        words: item.words.into(),
        when: item.when.into(),
        tone: match item.severity {
            Severity::Danger => 0,
            Severity::Broken => 1,
            Severity::Look => 2,
        },
        page: item.page.unwrap_or(-1),
        spoken: item.spoken.into(),
    }
}

/// The switches of the bell, and its clock.
fn listen_to_alerts(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, for_mute) = (window.as_weak(), shown.clone());
    window.on_mute(move |kind, off| {
        let Some(window) = weak.upgrade() else { return };
        let Some(kind) = usize::try_from(kind).ok().and_then(|i| KINDS.get(i)).copied() else { return };
        let saved = {
            let mut bell = for_mute.bell();
            bell.muted.set(kind, off);
            for_mute.mutes.as_ref().map(|file| bell.muted.save(file))
        };
        if matches!(saved, Some(Err(_))) {
            window.set_hint("That couldn't be saved. It holds until the window closes.".into());
        }
        for_mute.put_alerts(&window, &for_mute.state());
    });
    on_window(
        window,
        |window, tick| window.on_tick(move || tick(())),
        shown,
        |window, shown, ()| {
            let state = shown.state().clone();
            shown.ring(&state);
            shown.put_alerts(window, &state);
        },
    );
}

/// Asks Windows about motion when the window comes to the front, and not on a timer.
fn listen_to_front(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.window().on_winit_window_event(move |_, event| {
        if matches!(event, winit::event::WindowEvent::Focused(true))
            && let Some(window) = weak.upgrade()
        {
            shown.ask_windows(&window);
        }
        EventResult::Propagate
    });
}

/// The settings page and About.
fn listen_to_settings(window: &MainWindow, shown: &Arc<Shown>) {
    let names: Vec<slint::SharedString> = settings::LICENCES.iter().map(|(name, _)| (*name).into()).collect();
    window.set_licences(ModelRc::new(VecModel::from(names)));
    window.set_version(settings::version().into());
    window.set_about_words(settings::ABOUT.into());
    window.set_not_inside(settings::NOT_INSIDE.into());
    on_window(window, MainWindow::on_set_fahrenheit, shown, |window, shown, on: bool| {
        let scale = if on { Scale::Fahrenheit } else { Scale::Celsius };
        shown.change_settings(window, |settings| settings.scale = scale);
    });
    on_window(window, MainWindow::on_set_motion, shown, |window, shown, chosen: i32| {
        let less = match chosen {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        };
        shown.change_settings(window, |settings| settings.less_motion = less);
    });
    on_window(window, MainWindow::on_set_tray, shown, |window, shown, on: bool| {
        shown.change_settings(window, |settings| settings.close_to_tray = on);
    });
    // Not a setting of ours: it is Windows' to keep, and only the pretend one exists.
    on_window(window, MainWindow::on_set_start, shown, |window, shown, on: bool| {
        {
            let mut own = shown.own();
            let Own { facts, autostart, .. } = &mut *own;
            if let Some(autostart) = autostart {
                facts.start_refused = autostart.turn(on).is_err();
            }
        }
        shown.put_settings(window, &shown.state());
    });
    on_window(
        window,
        |window, open| window.on_open_data(move || open(())),
        shown,
        |window, shown, ()| {
            window.set_hint(settings::open_data(shown.pretends(), settings::folder().as_deref()).into());
        },
    );
    on_window(window, MainWindow::on_read_licence, shown, |window, _, which: i32| {
        let found = usize::try_from(which).ok().and_then(|i| settings::LICENCES.get(i));
        let paragraphs = found.map(|(_, text)| settings::paragraphs(text)).unwrap_or_default();
        let paragraphs: Vec<slint::SharedString> = paragraphs.into_iter().map(Into::into).collect();
        window.set_paragraphs(ModelRc::new(VecModel::from(paragraphs)));
        window.set_licence(if found.is_some() { which } else { -1 });
    });
}

fn open_search(window: &MainWindow, shown: &Shown, words: &str) {
    window.set_search_text(words.into());
    shown.find(window, words);
    window.set_searching(true);
}

fn close_search(window: &MainWindow) {
    window.set_searching(false);
    window.invoke_rest_keys();
}

/// To a page, as the tabs do it.
fn go_to(window: &MainWindow, page: i32) {
    window.set_hint("".into());
    window.set_form(-1);
    window.set_form_fields(ModelRc::default());
    window.set_settings_view(0);
    window.set_licence(-1);
    window.set_page(page);
}

/// Does what a row of the search says. Everything goes the same way as from the page's own controls.
fn run_hit(window: &MainWindow, shown: &Shown, go: Go) {
    match go {
        Go::Page(page) => go_to(window, page),
        Go::About => {
            go_to(window, SETTINGS);
            window.set_settings_view(1);
        }
        Go::Half { desk } => {
            go_to(window, DEVICES);
            window.set_desk(desk);
            window.set_device(0);
            shown.draw(window, &shown.state());
        }
        Go::Device { desk, at, name } => {
            go_to(window, DEVICES);
            window.set_desk(desk);
            let found = search::position(&half(window, &shown.state()), at, &name);
            window.set_device(found.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1));
            shown.draw(window, &shown.state());
        }
        Go::Part(part) => {
            go_to(window, LIGHTING);
            let at = PARTS.iter().position(|p| *p == part).and_then(|i| i32::try_from(i).ok());
            window.set_part(at.unwrap_or(-1));
            put_look(window, &shown.state());
        }
        Go::Scene(name) => choose_scene(window, shown, &name),
        Go::Lamp { at, name, on } => {
            let mut room = devices::all(&shown.state());
            if let Some(at) = search::position(&room, at, &name) {
                change_lamp(window, shown, &room.swap_remove(at), LampChange { on: Some(on), ..LampChange::default() });
            }
        }
        Go::Effect(id) => {
            edit_look(window, shown, None, Some(Change { effect: Some(id.into()), ..Change::default() }));
        }
        Go::FindDevices => window.invoke_find_devices(),
        Go::StartService => window.invoke_start_service(),
    }
}

fn listen_to_search(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, for_open) = (window.as_weak(), shown.clone());
    window.on_open_search(move || {
        if let Some(window) = weak.upgrade() {
            open_search(&window, &for_open, "");
        }
    });
    let weak = window.as_weak();
    window.on_close_search(move || {
        if let Some(window) = weak.upgrade() {
            close_search(&window);
        }
    });
    on_window(window, MainWindow::on_search_typed, shown, |window, shown, words: slint::SharedString| {
        shown.find(window, &words);
    });
    on_window(window, MainWindow::on_search_step, shown, |window, shown, by: i32| {
        let at = usize::try_from(window.get_search_at()).unwrap_or(0);
        let next = search::step(at, by, shown.hits().len());
        window.set_search_at(i32::try_from(next).unwrap_or(0));
    });
    on_window(window, MainWindow::on_search_run, shown, |window, shown, at: i32| {
        let go = usize::try_from(at).ok().and_then(|at| shown.hits().get(at).map(|hit| hit.go.clone()));
        if let Some(go) = go {
            close_search(window);
            run_hit(window, shown, go);
        }
    });
}

fn listen_to_undo(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, for_take) = (window.as_weak(), shown.clone());
    window.on_take_back(move || {
        let Some(window) = weak.upgrade() else { return };
        if !for_take.pretends() {
            // Gone at once, so that a second press asks for nothing. The next news says what is left.
            let offer = for_take.core().as_mut().and_then(|core| core.undo.take());
            for_take.put_undo(&window);
            if let Some(offer) = offer {
                for_take.ask(Ask::Undo(UndoStep { number: offer.number }));
            }
            return;
        }
        let revert = for_take.undo().take(Instant::now());
        for_take.put_undo(&window);
        let Some(revert) = revert else { return };
        let mut state = for_take.state().clone();
        undo::apply(revert, &mut state);
        for_take.show(&window, state);
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_undo_tick(move || {
        let Some(window) = weak.upgrade() else { return };
        if !shown.holds_undo {
            shown.undo().expire(Instant::now());
            shown.put_undo(&window);
        }
    });
}

/// `--undo`: one change of the pretend PC, made the way a click makes it.
fn make_a_change(window: &MainWindow, shown: &Shown, what: &str) -> Result<(), Failed> {
    let effect = |id: &str| Some(Change { effect: Some(id.into()), ..Change::default() });
    match what {
        "scene" => choose_scene(window, shown, "Night"),
        "look" => edit_look(window, shown, None, effect("Aurora")),
        // Only "Movie" has parts with looks of their own to throw away.
        "follow" => {
            choose_scene(window, shown, "Movie");
            edit_look(window, shown, Some(Light::Pump), None);
        }
        "lamp" => {
            let room = devices::all(&shown.state());
            if let Some(lamp) = room.iter().find(|d| d.panel.lamp.is_some()) {
                change_lamp(window, shown, lamp, LampChange { brightness: Some(0.2), ..LampChange::default() });
            }
        }
        _ => return Err("--undo takes one of: scene, look, follow, lamp".into()),
    }
    Ok(())
}

fn choose_scene(window: &MainWindow, shown: &Shown, name: &str) {
    if !shown.pretends() {
        let state = shown.state();
        if !scenes::list(&state).of_core {
            return only_looks(window, "scenes");
        }
        if !health::scenes_locked(&state) {
            shown.ask(Ask::StartScene(SceneName { name: name.into() }));
        }
        return;
    }
    let before = shown.state().clone();
    let Some(scene) = scenes::list(&before).names.into_iter().find(|scene| *scene == name) else { return };
    if health::scenes_locked(&before) {
        return;
    }
    let next = demo::choose(&before, scene);
    shown.offer(window, undo::scene(&before, &next, scene));
    shown.show(window, next);
}

/// A change of one part, or with `None` of the whole PC. Without a change the part follows the whole PC again.
fn edit_look(window: &MainWindow, shown: &Shown, part: Option<Light>, change: Option<Change>) {
    let before = shown.state().clone();
    let pretend = shown.pretends();
    if !pretend {
        if lighting::of_core(&before).is_none() {
            return only_looks(window, "the lights");
        }
        if let Some(ask) = lighting::ask(&before.lighting, part, change.as_ref()) {
            shown.ask(ask);
        }
        return;
    }
    let step = undo::look(&before, part, change.as_ref());
    let mut state = before;
    match change {
        Some(change) => lighting::change(&mut state.lighting, part, &change),
        None => {
            if let Some(part) = part {
                lighting::follow(&mut state.lighting, part);
            }
        }
    }
    demo::match_lamps(&mut state);
    shown.offer(window, step);
    shown.show(window, state);
}

fn change_lamp(window: &MainWindow, shown: &Shown, device: &Device, change: LampChange) {
    let Some(which) = device.panel.lamp.as_ref().map(|lamp| lamp.which.clone()) else { return };
    let mut state = shown.state().clone();
    let step = undo::lamp(&state, device, &change);
    let index = match which {
        Which::Core(device) => return shown.ask(Ask::SetLight { device, set: devices::to_core(&change) }),
        Which::Service(index) => index,
    };
    if !shown.pretends() {
        return only_looks(window, "this lamp");
    }
    if let Some(lamp) = state.lamps.as_mut().and_then(|lamps| lamps.get_mut(index)) {
        devices::change(lamp, &change);
        demo::match_lamps(&mut state);
        shown.offer(window, step);
        shown.show(window, state);
    }
}

/// Puts new rows into the list the window has. A new list only when the number of rows changed.
fn refill<T: Clone + PartialEq + 'static>(model: &ModelRc<T>, rows: Vec<T>) -> Option<ModelRc<T>> {
    if model.row_count() != rows.len() {
        return Some(ModelRc::new(VecModel::from(rows)));
    }
    for (i, row) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
    None
}

fn listen_to_your_pc(window: &MainWindow, shown: &Arc<Shown>) {
    on_window(window, MainWindow::on_choose_reading, shown, |window, shown, chosen: i32| {
        let state = shown.state();
        let picked = usize::try_from(chosen).ok().and_then(|i| history::current(&state).into_iter().nth(i));
        if let Some((reading, ..)) = picked {
            shown.chart().0 = reading;
            shown.put_your_pc(window, &state);
        }
    });
    on_window(window, MainWindow::on_choose_range, shown, |window, shown, chosen: i32| {
        if let Some(range) = usize::try_from(chosen).ok().and_then(|i| RANGES.get(i)) {
            shown.chart().1 = *range;
            shown.put_your_pc(window, &shown.state());
        }
    });
}

/// The buttons of the messages: the one in a banner or a card, and "Retry" on a device.
fn listen_to_trouble(window: &MainWindow, shown: &Arc<Shown>, core: &Rc<RefCell<Option<Child>>>) {
    fn start_service(window: &MainWindow, shown: &Shown) {
        let words = if shown.pretends() {
            "This is a pretend PC: nothing was started."
        } else if start::service() {
            "Windows asks for permission to start the service."
        } else {
            "Windows couldn't be asked. Start Control Spawn in Services."
        };
        window.set_hint(words.into());
    }
    let (weak, for_start) = (window.as_weak(), shown.clone());
    window.on_start_service(move || {
        if let Some(window) = weak.upgrade() {
            start_service(&window, &for_start);
        }
    });
    let (weak, for_banner, core) = (window.as_weak(), shown.clone(), core.clone());
    window.on_banner_act(move || {
        let Some(window) = weak.upgrade() else { return };
        let action = health::banner(&for_banner.state(), window.get_page()).map(|banner| banner.action);
        match action {
            Some(Action::StartService) => start_service(&window, &for_banner),
            Some(Action::StartCore) if for_banner.pretends() => {
                window.set_hint("This is a pretend PC: nothing was started.".into());
            }
            Some(Action::StartCore) => {
                let mut core = core.borrow_mut();
                // One that still runs is left alone: a second one would only end itself.
                if core.as_mut().is_none_or(|child| !matches!(child.try_wait(), Ok(None))) {
                    *core = start_core();
                }
                let words = if core.is_some() { "Trying again." } else { "controlspawn-core isn't beside this program." };
                window.set_hint(words.into());
            }
            Some(Action::None) | None => {}
        }
    });
    let (weak, for_again) = (window.as_weak(), shown.clone());
    window.on_look_again(move || {
        let Some(window) = weak.upgrade() else { return };
        if for_again.pretends() {
            return window.set_hint("This is a pretend PC.".into());
        }
        window.set_link(Link::Connecting);
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_retry_device(move || {
        let Some(window) = weak.upgrade() else { return };
        let all = half(&window, &shown.state());
        let picked = usize::try_from(window.get_device()).ok().and_then(|i| all.get(i));
        let Some(plugin) = picked.and_then(|device| device.panel.retry.clone()) else { return };
        if shown.pretends() {
            return window.set_hint("This is a pretend plugin.".into());
        }
        shown.ask(Ask::TurnPlugin { plugin, on: true });
    });
}

fn only_looks(window: &MainWindow, what: &str) {
    window.set_hint(format!("This preview only looks. Change {what} in today's app.").into());
}

/// Connects a callback that needs the window and what it shows.
fn on_window<A>(
    window: &MainWindow,
    connect: impl Fn(&MainWindow, Box<dyn Fn(A)>),
    shown: &Arc<Shown>,
    act: impl Fn(&MainWindow, &Shown, A) + 'static,
) {
    let (weak, shown) = (window.as_weak(), shown.clone());
    connect(
        window,
        Box::new(move |argument| {
            if let Some(window) = weak.upgrade() {
                act(&window, &shown, argument);
            }
        }),
    );
}

/// The Lighting page. The core's lights change, and so does the pretend PC. Today's service takes changes from today's
/// app only.
fn listen_to_lighting(window: &MainWindow, shown: &Arc<Shown>) {
    /// Of the picked part, or of the whole PC.
    fn change(window: &MainWindow, shown: &Shown, change: Change) {
        edit_look(window, shown, part(window), Some(change));
    }
    on_window(window, MainWindow::on_pick_part, shown, |window, shown, part: i32| {
        window.set_part(part);
        put_look(window, &shown.state());
    });
    on_window(window, MainWindow::on_set_colours, shown, |window, shown, on: bool| {
        if shown.pretends() {
            return window.set_hint("These are pretend lights.".into());
        }
        let look = shown.core().as_ref().and_then(|core| core.lights.as_ref()).map(|lights| lights.look.clone());
        if let Some(look) = look {
            shown.ask(Ask::SetLights { on, look });
        }
    });
    let (weak, for_connector) = (window.as_weak(), shown.clone());
    window.on_save_connector(move |which, typed| {
        let Some(window) = weak.upgrade() else { return };
        if for_connector.pretends() {
            return window.set_hint("These are pretend lights.".into());
        }
        // Gone in the meantime, then there is nothing to save.
        let found = lighting::connectors(&for_connector.state()).into_iter().find(|free| free.key == which.as_str());
        match found.map(|free| free.ask(&typed)) {
            Some(Ok(ask)) => for_connector.ask(ask),
            Some(Err(words)) => window.set_hint(words.into()),
            None => {}
        }
    });
    on_window(window, MainWindow::on_change_effect, shown, |window, shown, chosen: i32| {
        let effect = usize::try_from(chosen).ok().and_then(|i| EFFECTS.get(i)).map(|e| e.id.to_owned());
        change(window, shown, Change { effect, ..Change::default() });
    });
    on_window(window, MainWindow::on_change_colour, shown, |window, shown, c: slint::Color| {
        let color = Some(Rgb(c.red(), c.green(), c.blue()).code());
        change(window, shown, Change { color, ..Change::default() });
    });
    on_window(window, MainWindow::on_change_hue, shown, |window, shown, hue: f32| {
        let color = Some(from_wheel(hue).code());
        change(window, shown, Change { color, ..Change::default() });
    });
    on_window(window, MainWindow::on_change_brightness, shown, |window, shown, value: f32| {
        change(window, shown, Change { brightness: Some(f64::from(value)), ..Change::default() });
    });
    on_window(window, MainWindow::on_change_speed, shown, |window, shown, value: f32| {
        change(window, shown, Change { speed: Some(f64::from(value) * FASTEST), ..Change::default() });
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_follow_whole(move || {
        if let Some(window) = weak.upgrade() {
            edit_look(&window, &shown, part(&window), None);
        }
    });
}

/// The Devices page. The lamps of a plugin change, and the others only in pretend, like the lights.
fn listen_to_devices(window: &MainWindow, shown: &Arc<Shown>) {
    /// Of the picked lamp.
    fn change(window: &MainWindow, shown: &Shown, change: LampChange) {
        let picked = usize::try_from(window.get_device()).ok().and_then(|i| half(window, &shown.state()).into_iter().nth(i));
        if let Some(device) = picked {
            change_lamp(window, shown, &device, change);
        }
    }
    window.on_turned({
        let (weak, shown) = (window.as_weak(), shown.clone());
        move || {
            if let Some(window) = weak.upgrade() {
                // A question that was left open is not asked any more.
                *shown.asking() = None;
                shown.draw(&window, &shown.state());
            }
        }
    });
    on_window(window, MainWindow::on_pick_device, shown, |window, shown, device: i32| {
        window.set_device(device);
        shown.put_devices(window, &half(window, &shown.state()));
    });
    window.on_ask_off({
        let (weak, shown) = (window.as_weak(), shown.clone());
        move || {
            let Some(window) = weak.upgrade() else { return };
            let all = half(&window, &shown.state());
            let picked = usize::try_from(window.get_device()).ok().and_then(|i| all.get(i));
            *shown.asking() = picked.and_then(|device| device.panel.plug.clone());
            shown.put_devices(&window, &all);
        }
    });
    on_window(window, MainWindow::on_turn_off, shown, |window, shown, yes: bool| {
        let asked = shown.asking().take();
        shown.put_devices(window, &half(window, &shown.state()));
        let Some(device) = asked.filter(|_| yes) else { return };
        if shown.pretends() {
            let mut state = shown.state().clone();
            demo::turn_off(&mut state, &device);
            shown.show(window, state);
            return window.set_hint("This is a pretend plug.".into());
        }
        // Sent once. If it doesn't work, the core says so, and that is shown.
        shown.ask(Ask::SwitchOff(Plug { device }));
    });
    on_window(window, MainWindow::on_choose_half, shown, |window, shown, desk: bool| {
        window.set_desk(desk);
        window.set_device(0);
        shown.draw(window, &shown.state());
    });
    on_window(window, MainWindow::on_switch_lamp, shown, |window, shown, on: bool| {
        change(window, shown, LampChange { on: Some(on), ..LampChange::default() });
    });
    on_window(window, MainWindow::on_dim_lamp, shown, |window, shown, value: f32| {
        change(window, shown, LampChange { brightness: Some(f64::from(value)), ..LampChange::default() });
    });
    on_window(window, MainWindow::on_colour_lamp, shown, |window, shown, c: slint::Color| {
        change(window, shown, LampChange { colour: Some(Rgb(c.red(), c.green(), c.blue())), ..LampChange::default() });
    });
    on_window(window, MainWindow::on_turn_lamp, shown, |window, shown, hue: f32| {
        change(window, shown, LampChange { colour: Some(from_wheel(hue)), ..LampChange::default() });
    });
    on_window(window, MainWindow::on_match_lamp, shown, |window, shown, matches: bool| {
        change(window, shown, LampChange { matches_pc: Some(matches), ..LampChange::default() });
    });
}

/// The Rules page. The core keeps the rules, and the pretend PC has its own.
fn listen_to_rules(window: &MainWindow, shown: &Arc<Shown>) {
    fn ask(window: &MainWindow, shown: &Shown, ask: Ask) {
        if !shown.pretends() {
            return shown.ask(ask);
        }
        let mut state = shown.state().clone();
        demo::change_rules(&mut state, &ask);
        shown.show(window, state);
    }
    /// Changes the form, if one is open.
    fn edit(window: &MainWindow, shown: &Shown, change: impl FnOnce(&mut Draft)) {
        if let Some(draft) = shown.draft().as_mut() {
            // What is still missing is said quietly again, until Save is pressed the next time.
            (draft.pressed, draft.said) = (false, None);
            change(draft);
        }
        shown.put_rule_form(window, &shown.state());
    }
    fn close(window: &MainWindow, shown: &Shown) {
        *shown.draft() = None;
        window.set_rule_editing(false);
    }
    /// By its id: the list can have changed since the row was drawn.
    fn rule(shown: &Shown, window: &MainWindow, row: i32) -> Option<Rule> {
        let state = shown.state();
        let at = usize::try_from(row).ok().filter(|at| *at < window.get_rules().row_count())?;
        rules::list(&state)?.rules.get(at).map(|seen| seen.rule.clone())
    }
    let (weak, for_flip) = (window.as_weak(), shown.clone());
    window.on_flip_rule(move |row, on| {
        let Some(window) = weak.upgrade() else { return };
        if let Some(rule) = rule(&for_flip, &window, row) {
            ask(&window, &for_flip, Ask::SaveRule(RuleSave { rule: Rule { enabled: on, ..rule.clone() }, was: Some(rule) }));
        }
    });
    on_window(window, MainWindow::on_change_rule, shown, |window, shown, row: i32| {
        let draft = if row < 0 { Some(Draft::default()) } else { rule(shown, window, row).as_ref().and_then(Draft::of) };
        *shown.draft() = draft;
        shown.put_rule_form(window, &shown.state());
    });
    let (weak, for_pick) = (window.as_weak(), shown.clone());
    window.on_rule_picked(move |kind, at| {
        let (Some(window), Ok(at)) = (weak.upgrade(), usize::try_from(at)) else { return };
        // The choices are counted in the list that the form shows.
        edit(&window, &for_pick, |draft| match kind {
            0 => TRIGGERS.get(at).into_iter().for_each(|when| draft.pick_when(*when)),
            1 => draft.act = ACTS.get(at).copied().unwrap_or(draft.act),
            2 => draft.scene = draft.seen.scenes.get(at).cloned(),
            3 => draft.lamp = draft.seen.lamps.get(at).map(|(id, _)| id.clone()),
            4 => draft.does = DOES.get(at).copied().unwrap_or(draft.does),
            _ => draft.then = ENDS.get(at).copied().unwrap_or(draft.then),
        });
    });
    let (weak, for_type) = (window.as_weak(), shown.clone());
    window.on_rule_typed(move |kind, text| {
        let Some(window) = weak.upgrade() else { return };
        edit(&window, &for_type, |draft| match kind {
            0 => draft.time = text.into(),
            1 => draft.program = text.into(),
            _ => draft.minutes = text.into(),
        });
    });
    on_window(window, MainWindow::on_rule_dimmed, shown, |window, shown, to: f32| {
        edit(window, shown, |draft| draft.brightness = (to * 100.0).round().clamp(1.0, 100.0) as u8);
    });
    on_window(window, MainWindow::on_delete_rule, shown, |window, shown, yes: bool| {
        let known = shown.draft().as_ref().and_then(|draft| draft.id.clone());
        match known.filter(|_| yes) {
            Some(id) => {
                close(window, shown);
                ask(window, shown, Ask::DeleteRule(RuleName { id }));
            }
            None => edit(window, shown, |draft| draft.asks = false),
        }
    });
    // From the list, for a rule that the form can't open.
    on_window(window, MainWindow::on_ask_delete_row, shown, |window, shown, row: i32| {
        let id = rule(shown, window, row).map(|rule| rule.id);
        *shown.asking_rule() = id;
        shown.put_rules(window, &shown.state());
    });
    on_window(window, MainWindow::on_delete_row, shown, |window, shown, yes: bool| {
        let asked = shown.asking_rule().take();
        shown.put_rules(window, &shown.state());
        if let Some(id) = asked.filter(|_| yes) {
            ask(window, shown, Ask::DeleteRule(RuleName { id }));
        }
    });
    let (weak, for_ask) = (window.as_weak(), shown.clone());
    window.on_ask_delete_rule(move || {
        if let Some(window) = weak.upgrade() {
            edit(&window, &for_ask, |draft| draft.asks = true);
        }
    });
    let (weak, for_cancel) = (window.as_weak(), shown.clone());
    window.on_cancel_rule(move || {
        if let Some(window) = weak.upgrade() {
            close(&window, &for_cancel);
        }
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_save_rule(move || {
        let Some(window) = weak.upgrade() else { return };
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let ready = {
            let state = shown.state();
            let list = rules::list(&state);
            let rule = shown.draft().as_mut().and_then(|draft| draft.save(list.as_deref(), since.as_millis()));
            rule.map(|rule| {
                let known = list.iter().flat_map(|list| &list.rules).map(|seen| &seen.rule);
                RuleSave { was: known.into_iter().find(|now| now.id == rule.id).cloned(), rule }
            })
        };
        match ready {
            // The pretend PC says yes at once.
            Some(save) if shown.pretends() => {
                close(&window, &shown);
                ask(&window, &shown, Ask::SaveRule(save));
            }
            Some(save) => {
                shown.ask(Ask::SaveRule(save));
                shown.put_rule_form(&window, &shown.state());
            }
            None => shown.put_rule_form(&window, &shown.state()),
        }
    });
}

fn listen_to_notes(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_close_notes(move || {
        let Some(window) = weak.upgrade() else { return };
        let mut state = shown.state().clone();
        let notes = state.core.as_mut().map(|core| std::mem::take(&mut core.notes)).unwrap_or_default();
        if shown.pretends() {
            return shown.show(&window, state);
        }
        notes.into_iter().for_each(|text| shown.ask(Ask::CloseNote(ClosedNote { text })));
    });
}

fn listen_to_scenes(window: &MainWindow, shown: &Arc<Shown>) {
    fn ask(window: &MainWindow, shown: &Shown, ask: Ask) {
        if !shown.pretends() {
            shown.ask(ask);
            return shown.put_scenes(window, &shown.state());
        }
        // The pretend PC says yes at once.
        *shown.scene_draft() = None;
        let mut state = shown.state().clone();
        demo::change_scenes(&mut state, &ask);
        shown.show(window, state);
    }
    /// Changes the form, if one is open.
    fn edit(window: &MainWindow, shown: &Shown, change: impl FnOnce(&mut scene_form::Draft)) {
        if let Some(draft) = shown.scene_draft().as_mut() {
            change(draft);
        }
        shown.put_scenes(window, &shown.state());
    }
    on_window(window, MainWindow::on_change_scene, shown, |window, shown, row: i32| {
        let state = shown.state();
        if !scene_form::can_edit(&state) {
            return;
        }
        *shown.scene_draft() = match usize::try_from(row) {
            Ok(at) => state.core.as_ref().and_then(|core| core.scenes.get(at)).map(scene_form::Draft::of),
            Err(_) => Some(scene_form::Draft::new(&state)),
        };
        shown.put_scenes(window, &state);
    });
    on_window(window, MainWindow::on_start_scene, shown, |window, shown, row: i32| {
        // By its name: Overview has fewer, in an order of its own.
        let name = usize::try_from(row).ok().and_then(|at| scene_form::rows(&shown.state()).into_iter().nth(at));
        if let Some(row) = name {
            choose_scene(window, shown, &row.name);
        }
    });
    on_window(window, MainWindow::on_scene_first, shown, |window, shown, row: i32| {
        let row = usize::try_from(row).ok().and_then(|at| scene_form::rows(&shown.state()).into_iter().nth(at));
        if let Some(row) = row {
            ask(window, shown, Ask::PutSceneFirst(SceneName { name: row.name }));
        }
    });
    on_window(window, MainWindow::on_scene_named, shown, |window, shown, name: slint::SharedString| {
        edit(window, shown, |draft| {
            draft.name = name.into();
            draft.was_changed();
        });
    });
    let (weak, for_pick) = (window.as_weak(), shown.clone());
    window.on_scene_picked(move |half, at| {
        let (Some(window), Ok(at)) = (weak.upgrade(), usize::try_from(at)) else { return };
        // Counted in the list that the form shows.
        let list = if half == 0 { window.get_scene_lights() } else { window.get_scene_lamps() };
        let takes = [Takes::Kept, Takes::Now, Takes::Nothing];
        let picked = list.row_data(at).and_then(|words| takes.into_iter().find(|takes| takes.words() == words.as_str()));
        let Some(picked) = picked else { return };
        edit(&window, &for_pick, |draft| {
            *(if half == 0 { &mut draft.lights } else { &mut draft.lamps }) = picked;
            draft.was_changed();
        });
    });
    let (weak, for_save) = (window.as_weak(), shown.clone());
    window.on_save_scene(move || {
        let Some(window) = weak.upgrade() else { return };
        let save = {
            let state = for_save.state();
            for_save.scene_draft().as_mut().and_then(|draft| draft.save(&state))
        };
        match save {
            Some(save) => ask(&window, &for_save, Ask::SaveScene(save)),
            None => for_save.put_scenes(&window, &for_save.state()),
        }
    });
    let (weak, for_cancel) = (window.as_weak(), shown.clone());
    window.on_cancel_scene(move || {
        if let Some(window) = weak.upgrade() {
            *for_cancel.scene_draft() = None;
            for_cancel.put_scenes(&window, &for_cancel.state());
        }
    });
    on_window(window, MainWindow::on_delete_scene, shown, |window, shown, yes: bool| {
        let gone = shown.scene_draft().as_ref().and_then(scene_form::Draft::delete);
        match gone.filter(|_| yes) {
            Some(gone) => {
                *shown.scene_draft() = None;
                ask(window, shown, gone);
            }
            None => edit(window, shown, |draft| draft.asks = false),
        }
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_ask_delete_scene(move || {
        if let Some(window) = weak.upgrade() {
            edit(&window, &shown, |draft| (draft.asks, draft.said) = (true, None));
        }
    });
}

fn listen_to_plugins(window: &MainWindow, shown: &Arc<Shown>) {
    let (weak, for_turn) = (window.as_weak(), shown.clone());
    window.on_turn_plugin(move |plugin, on| {
        let Some(window) = weak.upgrade() else { return };
        if for_turn.pretends() {
            return window.set_hint("This is a pretend plugin.".into());
        }
        let row = usize::try_from(plugin).ok().and_then(|i| plugins::rows(&for_turn.state()).into_iter().nth(i));
        if let Some(row) = row {
            for_turn.ask(Ask::TurnPlugin { plugin: row.id, on });
        }
    });
    on_window(window, MainWindow::on_set_up_plugin, shown, |window, shown, plugin: i32| {
        let row = usize::try_from(plugin).ok().and_then(|i| plugins::rows(&shown.state()).into_iter().nth(i));
        let Some(row) = row else { return };
        let fields = row.setup.iter().map(|field| {
            let (secret, kept, text) = match &field.filled {
                Filled::Text(text) => (false, false, text.as_str()),
                Filled::Secret(kept) => (true, *kept, ""),
            };
            let (label, hint) = (field.label.as_str().into(), field.hint.as_deref().unwrap_or_default().into());
            FieldRow { label, hint, secret, kept, text: text.into() }
        });
        window.set_form_fields(ModelRc::new(fields.collect::<VecModel<_>>()));
        window.set_form_name(row.name.into());
        window.set_form_note(plugins::note(&row.id).into());
        window.set_form(plugin);
    });
    let (weak, for_save) = (window.as_weak(), shown.clone());
    window.on_save_form(move || {
        let Some(window) = weak.upgrade() else { return };
        let row = usize::try_from(window.get_form()).ok().and_then(|i| plugins::rows(&for_save.state()).into_iter().nth(i));
        let typed: Vec<String> = window.get_form_fields().iter().map(|field| field.text.into()).collect();
        window.set_form(-1);
        // A password shouldn't stay around in the window.
        window.set_form_fields(ModelRc::default());
        let Some(row) = row else { return };
        if for_save.pretends() {
            return window.set_hint("This is a pretend plugin.".into());
        }
        // If the core says no, that takes the place of this.
        window.set_hint("Saved. The plugin tries it now.".into());
        for_save.ask(Ask::SetUpPlugin { plugin: row.id, answers: plugins::answers(&row.setup, &typed) });
    });
    let (weak, shown) = (window.as_weak(), shown.clone());
    window.on_find_devices(move || {
        let Some(window) = weak.upgrade() else { return };
        window.set_hint("Looking for devices. New ones show up by themselves.".into());
        if !shown.pretends() {
            shown.ask(Ask::FindDevices {});
        }
    });
}

fn put_plugins(window: &MainWindow, state: &State) {
    window.set_core(state.core.is_some());
    let found = lighting::found(state).into_iter();
    let found = found.map(|part| {
        let (name, words) = (part.name.into(), state.scale.rewrite(&part.words).into());
        FoundRow { name, words, trouble: part.trouble, asks: part.asks }
    });
    window.set_found(ModelRc::new(found.collect::<VecModel<_>>()));
    put_connectors(window, state);
    let setter = lighting::setter(state);
    window.set_can_colour(setter.is_some());
    if let Some(setter) = setter {
        window.set_colours(setter.core);
        window.set_colours_words(state.scale.rewrite(&setter.words).into());
        window.set_colours_trouble(setter.trouble);
    }
    let rows = plugins::rows(state).into_iter();
    let rows = rows.map(|row| PluginRow {
        name: row.name.into(),
        words: state.scale.rewrite(&row.words).into(),
        on: row.on,
        trouble: row.trouble,
        asks: !row.setup.is_empty(),
        waits: row.waits,
        retry: row.retry,
    });
    window.set_plugins(ModelRc::new(rows.collect::<VecModel<_>>()));
    window.set_plugins_intro(plugins::intro(state).into());
    window.set_plugins_hint(plugins::lighting_hint(state).into());
}

/// What is wrong, or what is missing, on the page that is open. A message that isn't there is left empty.
fn put_health(window: &MainWindow, state: &State) {
    let page = window.get_page();
    let banner = health::banner(state, page).map(|banner| BannerRow {
        title: banner.title.into(),
        words: banner.words.into(),
        details: banner.details.into(),
        action: match banner.action {
            Action::None => "",
            Action::StartService => "Start service",
            Action::StartCore => "Try again",
        }
        .into(),
        bad: banner.bad,
    });
    window.set_banner(banner.unwrap_or_default());
    let card = health::card(state).map(|card| CardRow {
        title: card.title.into(),
        words: card.words.into(),
        details: card.details.into(),
        more: card.more.into(),
        start: card.start,
        lights: card.lights,
    });
    window.set_card(card.unwrap_or_default());
    let empty = health::empty(state, page, window.get_desk()).map(|empty| EmptyRow {
        title: empty.title.into(),
        words: empty.words.into(),
        button: empty.button.into(),
        page: empty.page,
    });
    window.set_empty(empty.unwrap_or_default());
    window.set_scenes_locked(health::scenes_locked(state));
    window.set_lights_locked(health::lights_locked(state).into());
    window.set_read_only(state.read_only.is_some());
}

/// News comes while somebody types a number. So rows change in place as long as they are about the same connectors: a
/// new list would empty the fields.
fn put_connectors(window: &MainWindow, state: &State) {
    let rows = lighting::connectors(state).into_iter().map(|free| ConnectorRow {
        key: free.key.into(),
        name: free.name.into(),
        words: free.words.into(),
        limit: format!("0 to {}", free.most).into(),
        trouble: free.trouble,
    });
    let rows: Vec<_> = rows.collect();
    let shown = window.get_connectors();
    let same = shown.row_count() == rows.len() && shown.iter().zip(&rows).all(|(old, new)| old.key == new.key);
    if !same {
        return window.set_connectors(ModelRc::new(VecModel::from(rows)));
    }
    for (i, row) in rows.into_iter().enumerate() {
        if shown.row_data(i).as_ref() != Some(&row) {
            shown.set_row_data(i, row);
        }
    }
}

/// The Cooling page. It has no callbacks: nothing on it can be changed.
fn put_cooling(window: &MainWindow, cooling: Cooling) {
    let temps = cooling.temperatures.into_iter();
    let temps =
        temps.map(|temp| TempRow { name: temp.name.into(), value: temp.value.into(), note: temp.note.into(), hot: temp.hot });
    window.set_temps(ModelRc::new(temps.collect::<VecModel<_>>()));
    let fans = cooling.fans.into_iter().map(|fan| {
        let chart = fan.chart.unwrap_or_default();
        FanRow {
            name: fan.name.into(),
            value: fan.value.into(),
            words: fan.words.into(),
            trouble: fan.trouble,
            unknown: fan.unknown,
            setting: fan.setting.into(),
            power: fan.power.into(),
            curve: chart.path.into(),
            note: fan.note.into(),
            low: chart.low.into(),
            high: chart.high.into(),
            summary: chart.summary.into(),
            now: chart.now.into(),
            now_x: chart.now_x.map_or(-1.0, |x| x as f32),
            spoken: fan.spoken.into(),
        }
    });
    window.set_fans(ModelRc::new(fans.collect::<VecModel<_>>()));
    window.set_cooling_mode(cooling.mode.into());
}

/// The list of the Rules page. A rule's limits are kept in Celsius, and only its words are turned over.
fn put_rules(window: &MainWindow, page: rules::Page, asked: Option<&RuleId>, scale: Scale) {
    let rows = page.rows.into_iter().map(|row| RuleRow {
        asks: asked == Some(&row.id),
        sentence: scale.rewrite(&row.sentence).into(),
        on: row.on,
        last: scale.rewrite(&row.last).into(),
        note: row.note.into(),
        can_change: row.can_change,
        spoken: scale.rewrite(&row.spoken).into(),
    });
    // The same list is filled again, so the keyboard keeps its place in it.
    if let Some(list) = refill(&window.get_rules(), rows.collect()) {
        window.set_rules(list);
    }
    window.set_rules_words(page.words.into());
    window.set_rules_count(page.count.into());
    window.set_rules_empty(page.empty.into());
    window.set_rules_can_add(page.can_add);
}

/// The half of the Devices page that is open.
fn half(window: &MainWindow, state: &State) -> Vec<Device> {
    if window.get_desk() { devices::on_the_desk(state) } else { devices::all(state) }
}

fn put_devices(window: &MainWindow, all: &[Device], asks: bool) {
    let things: Vec<Thing> = all.iter().map(|d| d.thing).collect();
    let rows = all.iter().zip(room::places(&things)).map(|(device, place)| {
        let Place { x, y, width, height } = place.unwrap_or_default();
        DeviceRow {
            name: (&device.row.name).into(),
            value: (&device.row.value).into(),
            trouble: device.row.trouble,
            dim: device.row.dim,
            x: x as f32,
            y: y as f32,
            width: width as f32,
            height: height as f32,
        }
    });
    window.set_devices(ModelRc::new(rows.collect::<VecModel<_>>()));
    let Some(device) = usize::try_from(window.get_device()).ok().and_then(|i| all.get(i)) else {
        // What was picked has gone.
        return window.set_device(-1);
    };
    let panel = &device.panel;
    let (big, unit) = panel.big.as_ref().map_or(("", ""), |(big, unit)| (big, unit));
    let lines = panel.lines.iter().map(|(name, value)| LineRow { name: (*name).into(), value: value.into() });
    let lamp = panel.lamp.as_ref();
    let picked = lamp.map_or(Rgb::WARM, |l| l.colour);
    window.set_panel(PanelRow {
        name: (&device.row.name).into(),
        says: (&panel.says).into(),
        source: panel.source.into(),
        note: panel.note.into(),
        big: big.into(),
        unit: unit.into(),
        bars: panel.bars.unwrap_or(-1),
        lines: ModelRc::new(lines.collect::<VecModel<_>>()),
        pc: device.thing == Thing::Pc,
        lamp: lamp.is_some(),
        on: lamp.is_some_and(|l| l.on),
        brightness: lamp.map_or(0.0, |l| l.brightness as f32),
        colour: colour(picked),
        code: picked.code().into(),
        hue: picked.hue() as f32,
        matches: lamp.is_some_and(|l| l.matches_pc),
        can_match: lamp.is_some_and(|l| l.can_match),
        can_turn_off: panel.plug.is_some(),
        asks,
        dim: device.row.dim,
        can_retry: panel.retry.is_some(),
    });
}

/// The end of the wheel is its start, and the knob should stay where it is.
fn from_wheel(hue: f32) -> Rgb {
    Rgb::from_hue(f64::from(hue).min(0.995))
}

/// The picked part, or none for the whole PC.
fn part(window: &MainWindow) -> Option<Light> {
    usize::try_from(window.get_part()).ok().and_then(|i| PARTS.get(i)).copied()
}

fn put_look(window: &MainWindow, state: &State) {
    let lighting = &state.lighting;
    let own = part(window).and_then(|part| lighting::own(lighting, part));
    let look = own.cloned().unwrap_or_else(|| lighting::whole(lighting));
    let effect = lighting::effect(&look.effect);
    let picked = Rgb::parse(&look.color).unwrap_or(Rgb::WARM);
    window.set_look(LookRow {
        effect: effect.map_or(-1, |i| i as i32),
        colour: colour(picked),
        code: picked.code().into(),
        hue: picked.hue() as f32,
        picks_colour: effect.is_none_or(|i| EFFECTS[i].picks_colour),
        brightness: look.brightness as f32,
        speed: (look.speed / FASTEST) as f32,
        own: own.is_some(),
        missing: part(window).is_some_and(|part| lighting::missing(state, part)),
        left_alone: part(window).is_some_and(|part| lighting::left_alone(state, part)),
    });
}

fn effect_row(effect: &Effect) -> EffectRow {
    let [c0, c1, c2, c3, c4] = effect.colours.map(colour);
    EffectRow { name: effect.name.into(), c0, c1, c2, c3, c4 }
}

/// Starts the program that runs the plugins, when it lies beside this one and the core is no service: see
/// [`core::own_core`]. It ends when nobody holds its input any more. If one runs already, the new one sees that and ends
/// by itself.
fn start_core() -> Option<Child> {
    let program = core::own_core(core::is_a_service(), &std::env::current_exe().ok()?)?;
    let mut command = Command::new(program);
    command.arg("--while-watched").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Without it the window only looks, and the Plugins page says so.
    command.spawn().ok()
}

/// Listens to the service and to the core on a thread of its own. Once somebody chose the pretend numbers, real news is
/// left out.
fn follow(window: Weak<MainWindow>, shown: Arc<Shown>, asked: UnboundedReceiver<Ask>) -> Result<(), Failed> {
    std::thread::Builder::new().name("service".into()).spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let (for_core, its) = (window.clone(), shown.clone());
        let core = core::follow(asked, move |news| {
            let shown = its.clone();
            // Asked here, so the window's own thread never waits for Windows.
            let gone = if news == core::News::Gone { core::why_gone() } else { CoreLink::Gone };
            for_core
                .upgrade_in_event_loop(move |window| match news {
                    core::News::Snapshot(snapshot) => shown.heard_core(&window, Some(*snapshot), CoreLink::Fine),
                    core::News::Gone => shown.heard_core(&window, None, gone),
                    core::News::Differs => shown.heard_core(&window, None, CoreLink::Differs),
                    // A plugin's reason may name a temperature, here and below.
                    core::News::Refused(why) => window.set_hint(shown.scale().rewrite(&why).into()),
                    core::News::Saved { rule, refused } => shown.heard_saved(&window, &rule, refused),
                    core::News::SavedScene { scene, refused } => shown.heard_saved_scene(&window, &scene, refused),
                    core::News::Started(started) => {
                        window.set_hint(shown.scale().rewrite(&scenes::left(&started)).into());
                    }
                })
                .is_ok()
        });
        let service = service::follow(move |news| {
            let shown = shown.clone();
            window
                .upgrade_in_event_loop(move |window| {
                    if shown.pretends() {
                        return;
                    }
                    match news {
                        News::State(state) => shown.show(&window, *state),
                        News::Gone => shown.no_service(&window, false),
                        News::Differs => shown.no_service(&window, true),
                    }
                })
                .is_ok()
        });
        runtime.block_on(async { tokio::join!(core, service) });
    })?;
    Ok(())
}

fn put(window: &MainWindow, home: Home) {
    let room: Vec<RoomRow> = home
        .room
        .into_iter()
        .map(|row| RoomRow {
            icon: match row.icon {
                Icon::Pc => "pc",
                Icon::Lamp => "lamp",
                Icon::Fryer => "fryer",
                Icon::Router => "router",
                Icon::Mouse => "mouse",
                Icon::Plug => "plug",
            }
            .into(),
            name: row.name.into(),
            note: row.note.into(),
            value: row.value.into(),
            colour: if row.colour == Rgb::DARK { slint::Color::from_rgb_u8(58, 62, 76) } else { colour(row.colour) },
            trouble: row.trouble,
            dim: row.dim,
        })
        .collect();
    window.set_room(ModelRc::new(VecModel::from(room)));
    let scenes: Vec<slint::SharedString> = home.scenes.into_iter().map(Into::into).collect();
    window.set_scenes(ModelRc::new(VecModel::from(scenes)));
    window.set_current_scene(home.scene.map_or(-1, |i| i as i32));
    window.set_cpu(home.cpu.into());
    window.set_cpu_words(home.cpu_words.into());
    window.set_gpu(home.gpu.into());
    window.set_load(home.load.into());
    window.set_radiator(home.radiator.into());
    window.set_case_fans(home.case_fans.into());
    window.set_pump(home.pump.into());
    window.set_fan_mode(home.fan_mode.into());
    window.set_safety_title(home.safety.title.into());
    window.set_safety_words(home.safety.words.into());
    window.set_safety_mood(match home.safety.mood {
        Mood::Good => 0,
        Mood::Unknown => 1,
        Mood::Bad => 2,
    });
    window.set_pretending(home.pretend);
    window.set_seen(home.seen.into());
}

fn colour(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(c.0, c.1, c.2)
}

/// Colours the picture on a thread of its own, so the window never waits for it. Nothing is drawn while the colours
/// stay the same.
fn lights(window: Weak<MainWindow>, still: Arc<AtomicBool>) -> Result<mpsc::Sender<Wish>, Failed> {
    let (wanted, wishes) = mpsc::channel::<Wish>();
    std::thread::Builder::new().name("lights".into()).spawn(move || {
        // The pictures are inside the program, and tests open them.
        let sorry = |error| eprintln!("a picture can't be read: {error}");
        let night = match Scene::night() {
            Ok(scene) => scene,
            Err(error) => return sorry(error),
        };
        let (mut room, mut stands) = (None, Vec::new());
        let (mut now, mut first) = (Wish { things: Vec::new(), room: false, colours: vec![Rgb::DARK; LIGHTS] }, true);
        if !hang(&window, night.draw(&now.colours), false, false) {
            return;
        }
        while let Ok(mut goal) = wishes.recv() {
            let (mut from, mut start) = (now.colours.clone(), Instant::now());
            // Once even without a change: a PC with its lights off is settled too.
            while now != goal || std::mem::take(&mut first) {
                if let Some(newer) = wishes.try_iter().last()
                    && newer != goal
                {
                    (from, goal, start) = (now.colours.clone(), newer, Instant::now());
                }
                if goal.room && (room.is_none() || stands != goal.things) {
                    match room::scene(&goal.things) {
                        Ok(scene) => (room, stands) = (Some(scene), goal.things.clone()),
                        Err(error) => return sorry(error),
                    }
                }
                now.things.clone_from(&goal.things);
                if now.room != goal.room || (now.room && now.colours.len() != goal.colours.len()) {
                    // Another picture shows its colours at once.
                    now = goal.clone();
                } else {
                    // With less motion the colours jump.
                    let jump = still.load(Ordering::Relaxed);
                    let part = if jump { 1.0 } else { start.elapsed().as_secs_f32() / FADE.as_secs_f32() };
                    // Slow at both ends.
                    let eased = part.min(1.0).powi(2) * (3.0 - 2.0 * part.min(1.0));
                    now.colours = from.iter().zip(&goal.colours).map(|(from, goal)| from.towards(*goal, eased)).collect();
                }
                let scene = room.as_ref().filter(|_| now.room);
                let picture = scene.unwrap_or(&night).draw(&now.colours);
                if !hang(&window, picture, scene.is_some(), now == goal) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            // Built ahead, so the Devices page opens at once.
            if stands != goal.things {
                match room::scene(&goal.things) {
                    Ok(scene) => (room, stands) = (Some(scene), goal.things),
                    Err(error) => return sorry(error),
                }
            }
        }
    })?;
    Ok(wanted)
}

/// Gives the window a new picture. False when the window has gone.
fn hang(window: &Weak<MainWindow>, picture: Picture, room: bool, settled: bool) -> bool {
    let frosted = picture.frosted();
    window
        .upgrade_in_event_loop(move |window| {
            window.set_scene(to_image(&picture));
            let stage = window.global::<Stage>();
            stage.set_frosted(to_image(&frosted));
            stage.set_room(room);
            window.set_settled(settled);
        })
        .is_ok()
}

fn to_image(picture: &Picture) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&picture.pixels, picture.width, picture.height))
}
