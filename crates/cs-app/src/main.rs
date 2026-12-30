//! The window. Started without arguments it shows this PC. `--pretend` shows a pretend one, `--picture <file.png>`
//! saves what the window shows and stops, `--scene`, `--page` and `--size` choose what that is, and `--check` says in
//! words if today's service answers.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cs_app::demo;
use cs_app::scene::{Colours, LIGHTS, Picture, Rgb, Scene};
use cs_app::service::{self, News};
use cs_app::view::{self, Home, Icon, Mood};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};

/// What Slint makes of the files in `ui/`. Our own rules don't fit written-out code.
mod ui {
    #![allow(clippy::all, clippy::unwrap_used)]
    slint::include_modules!();
}
use ui::{Link, MainWindow, RoomRow};

/// How long the lights take to change colour.
const FADE: Duration = Duration::from_millis(600);

type Failed = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| arguments.iter().any(|a| a == name);
    let after = |name: &str| arguments.iter().position(|a| a == name).and_then(|i| arguments.get(i + 1)).cloned();
    let done = if has("--check") {
        check()
    } else {
        open(
            has("--pretend"),
            after("--picture"),
            after("--size"),
            after("--page").and_then(|p| p.parse().ok()).unwrap_or(0),
            after("--scene"),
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
    });
    runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(20), follow).await })
        .map_err(|_| "no service in 20 seconds")?;
    println!("{:#?}", view::home(&*seen.ok_or("no state")?));
    Ok(())
}

fn open(pretend: bool, picture: Option<String>, size: Option<String>, page: i32, scene: Option<String>) -> Result<(), Failed> {
    let window = MainWindow::new()?;
    window.set_page(page);
    if let Some((width, height)) = size.as_deref().and_then(|s| s.split_once('x')) {
        window.window().set_size(slint::LogicalSize::new(width.parse()?, height.parse()?));
    }
    let lights = lights(window.as_weak())?;
    let show = {
        let lights = lights.clone();
        move |window: &MainWindow, home: Home| {
            // The lights' thread ends with the window.
            let _ = lights.send(home.colours);
            put(window, home);
        }
    };

    window.on_choose_scene({
        let window = window.as_weak();
        move |_| {
            if let Some(window) = window.upgrade() {
                window.set_hint("This preview only looks. Change scenes in today's app.".into());
            }
        }
    });
    if pretend {
        start_pretending(&window, show.clone());
        if let Some(chosen) = scene.and_then(|name| demo::SCENES.iter().position(|s| *s == name)) {
            window.invoke_choose_scene(chosen as i32);
        }
    } else {
        follow(window.as_weak(), show.clone())?;
    }
    window.on_pretend({
        let (window, show) = (window.as_weak(), show.clone());
        move || {
            if let Some(window) = window.upgrade() {
                start_pretending(&window, show.clone());
            }
        }
    });
    window.on_look_again({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                window.set_link(Link::Connecting);
            }
        }
    });

    let photographer = slint::Timer::default();
    if let Some(file) = picture {
        let weak = window.as_weak();
        let since = Instant::now();
        photographer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
            if let Some(window) = weak.upgrade() {
                // Without a service there are no colours to wait for, only the dark picture itself.
                let ready = match window.get_link() {
                    Link::Live | Link::Pretend => window.get_settled(),
                    Link::Gone => window.get_scene().size().width > 0,
                    Link::Connecting => false,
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
    Ok(())
}

fn photograph(window: &MainWindow, file: &str) -> Result<(), Failed> {
    let shot = window.window().take_snapshot()?;
    image::save_buffer(file, shot.as_bytes(), shot.width(), shot.height(), image::ColorType::Rgba8)?;
    Ok(())
}

/// Listens to the service on a thread of its own. Once somebody chose the pretend numbers, real news is left out.
fn follow(window: Weak<MainWindow>, show: impl Fn(&MainWindow, Home) + Clone + Send + 'static) -> Result<(), Failed> {
    std::thread::Builder::new().name("service".into()).spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        runtime.block_on(service::follow(move |news| {
            let show = show.clone();
            window
                .upgrade_in_event_loop(move |window| {
                    if window.get_link() == Link::Pretend {
                        return;
                    }
                    match news {
                        News::State(state) => show(&window, view::home(&state)),
                        News::Gone => window.set_link(Link::Gone),
                    }
                })
                .is_ok()
        }));
    })?;
    Ok(())
}

fn start_pretending(window: &MainWindow, show: impl Fn(&MainWindow, Home) + 'static) {
    show(window, view::home(&demo::state(demo::SCENES[0])));
    window.on_choose_scene({
        let window = window.as_weak();
        move |chosen| {
            if let (Some(window), Some(scene)) =
                (window.upgrade(), usize::try_from(chosen).ok().and_then(|i| demo::SCENES.get(i)))
            {
                show(&window, view::home(&demo::state(scene)));
            }
        }
    });
}

fn put(window: &MainWindow, home: Home) {
    let room: Vec<RoomRow> = home
        .room
        .into_iter()
        .map(|row| RoomRow {
            icon: match row.icon {
                Icon::Lamp => "lamp",
                Icon::Fryer => "fryer",
                Icon::Router => "router",
            }
            .into(),
            name: row.name.into(),
            note: row.note.into(),
            value: row.value.into(),
            colour: if row.colour == Rgb::DARK { slint::Color::from_rgb_u8(58, 62, 76) } else { colour(row.colour) },
            trouble: row.trouble,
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
    window.set_link(if home.pretend { Link::Pretend } else { Link::Live });
}

fn colour(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(c.0, c.1, c.2)
}

/// Colours the picture on a thread of its own, so the window never waits for it. Nothing is drawn while the colours
/// stay the same.
fn lights(window: Weak<MainWindow>) -> Result<mpsc::Sender<Colours>, Failed> {
    let (wanted, wishes) = mpsc::channel::<Colours>();
    std::thread::Builder::new().name("lights".into()).spawn(move || {
        let scene = match Scene::night() {
            Ok(scene) => scene,
            // The pictures are inside the program, and a test opens them.
            Err(error) => return eprintln!("the picture can't be read: {error}"),
        };
        let (mut now, mut first) = ([Rgb::DARK; LIGHTS], true);
        if !hang(&window, scene.draw(now), false) {
            return;
        }
        while let Ok(mut goal) = wishes.recv() {
            let (mut from, mut start) = (now, Instant::now());
            // Once even without a change: a PC with its lights off is settled too.
            while now != goal || std::mem::take(&mut first) {
                if let Some(newer) = wishes.try_iter().last()
                    && newer != goal
                {
                    (from, goal, start) = (now, newer, Instant::now());
                }
                let part = start.elapsed().as_secs_f32() / FADE.as_secs_f32();
                // Slow at both ends.
                let eased = part.min(1.0).powi(2) * (3.0 - 2.0 * part.min(1.0));
                now = std::array::from_fn(|i| from[i].towards(goal[i], eased));
                if !hang(&window, scene.draw(now), now == goal) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(8));
            }
        }
    })?;
    Ok(wanted)
}

/// Gives the window a new picture. False when the window has gone.
fn hang(window: &Weak<MainWindow>, picture: Picture, settled: bool) -> bool {
    let frosted = picture.frosted();
    window
        .upgrade_in_event_loop(move |window| {
            window.set_scene(to_image(&picture));
            window.set_frosted(to_image(&frosted));
            window.set_settled(settled);
        })
        .is_ok()
}

fn to_image(picture: &Picture) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&picture.pixels, picture.width, picture.height))
}
