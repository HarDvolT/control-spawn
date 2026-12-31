//! Writes PNG files of a made-up case and a made-up photo with marks, to look at. Nothing here is a real PC.
//!
//! `cargo run -p cs-scene3d --example pictures -- <folder>`. Without a folder they go to `target/scene3d`.

use std::collections::BTreeMap;
use std::error::Error;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

use cs_scene_file::{Entry, EntryKind, Files, Loaded, load};
use cs_scene3d::{Frame, Rgb, Role, View};
use image::{ImageFormat, Rgb as Pixel, RgbImage, RgbaImage};

const WIDTH: u32 = 1080;
const HEIGHT: u32 = 780;
/// Middles of the three front fans, the fan at the back and the pump.
const FRONT: [(f32, f32); 3] = [(810.0, 200.0), (810.0, 390.0), (810.0, 580.0)];
const BACK: (f32, f32) = (300.0, 250.0);
const PUMP: (f32, f32) = (500.0, 270.0);
/// Left, top, right, bottom.
const STICKS: [[u32; 4]; 2] = [[600, 180, 614, 360], [630, 180, 644, 360]];
const CARD: [u32; 4] = [290, 462, 640, 476];

/// A case folder in memory.
struct Memory(Vec<(&'static str, Vec<u8>)>);

impl Files for Memory {
    fn entries(&mut self) -> io::Result<Vec<Entry>> {
        let entry =
            |(path, data): &(&str, Vec<u8>)| Entry { path: (*path).to_owned(), kind: EntryKind::File, size: data.len() as u64 };
        Ok(self.0.iter().map(entry).collect())
    }

    fn read(&mut self, path: &str, _limit: u64) -> io::Result<Vec<u8>> {
        let found = self.0.iter().find(|(name, _)| *name == path);
        found.map(|(_, data)| data.clone()).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

fn png(pixel: impl Fn(u32, u32) -> [u8; 3]) -> Result<Vec<u8>, image::ImageError> {
    let mut bytes = Cursor::new(Vec::new());
    RgbImage::from_fn(WIDTH, HEIGHT, |x, y| Pixel(pixel(x, y))).write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn inside(x: u32, y: u32, [left, top, right, bottom]: [u32; 4]) -> bool {
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

/// How far a pixel is from a middle, and how far round, from the top and clockwise, 0 to 1.
fn polar(x: u32, y: u32, (cx, cy): (f32, f32)) -> (f32, f32) {
    let (dx, dy) = (x as f32 - cx, y as f32 - cy);
    (dx.hypot(dy), (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0))
}

/// Brightness of a soft ring: 1 on the line, fading to nothing `glow` pixels from it.
fn ring(distance: f32, radius: f32, glow: f32) -> f32 {
    let off = ((distance - radius).abs() - 5.0).max(0.0);
    let near = (1.0 - off / glow).max(0.0);
    if off == 0.0 { 1.0 } else { 0.5 * near * near }
}

fn grey(share: f32) -> [u8; 3] {
    [(share * 255.0).round() as u8; 3]
}

/// The case with its lights off: walls, board, fans, memory, card. `light` lifts every tone for the "photo".
fn pc(x: u32, y: u32, light: u8) -> [u8; 3] {
    let fan = FRONT.iter().chain([&BACK]).map(|at| polar(x, y, *at)).find(|(d, _)| *d < 85.0);
    let tone: u8 = if let Some((distance, round)) = fan {
        // Seven blades and a hub.
        if distance < 22.0 {
            40
        } else if (round * 7.0).fract() < 0.55 && distance < 70.0 {
            30
        } else {
            16
        }
    } else if polar(x, y, PUMP).0 < 62.0 {
        34
    } else if STICKS.iter().any(|s| inside(x, y, *s)) {
        44
    } else if inside(x, y, [270, 450, 660, 540]) {
        38
    } else if inside(x, y, [240, 140, 690, 640]) {
        24
    } else if inside(x, y, [180, 80, 920, 700]) {
        13
    } else {
        // The room: a little lighter towards the floor.
        6 + (y / 120) as u8
    };
    let tone = tone.saturating_add(light);
    [tone, tone, tone.saturating_add(4)]
}

/// Which fan of the three a pixel is nearest to, and how brightly its ring and its LED number are there.
fn front_fans(x: u32, y: u32) -> (f32, u8) {
    let near = FRONT.iter().enumerate().map(|(fan, at)| (fan, polar(x, y, *at)));
    let Some((fan, (distance, round))) = near.min_by(|a, b| a.1.0.total_cmp(&b.1.0)) else { return (0.0, 0) };
    // 12 LEDs a fan, numbered from 1.
    let led = fan as u8 * 12 + (round * 12.0) as u8 % 12 + 1;
    (ring(distance, 72.0, 46.0), led)
}

fn drawn_case() -> Result<Loaded, Box<dyn Error>> {
    let json = format!(
        r#"{{ "schema": 1, "id": "made-up", "name": "Made-up case", "kind": "drawn", "size": [{WIDTH}, {HEIGHT}],
          "looks": [ {{ "base": "base.png", "layers": [
            {{ "follows": "fans.front", "mask": "front.png", "leds": "front-leds.png" }},
            {{ "follows": "fans.back", "mask": "back.png" }},
            {{ "follows": "cooler", "mask": "pump.png" }},
            {{ "follows": "memory", "mask": "memory.png" }},
            {{ "follows": "gpu", "mask": "card.png" }} ] }} ] }}"#
    );
    let bar = |x: u32, y: u32, [left, top, right, bottom]: [u32; 4]| {
        let dx = left.saturating_sub(x).max(x.saturating_sub(right - 1)) as f32;
        let dy = top.saturating_sub(y).max(y.saturating_sub(bottom - 1)) as f32;
        let off = dx.hypot(dy);
        let near = (1.0 - off / 24.0).max(0.0);
        if off == 0.0 { 1.0 } else { 0.5 * near * near }
    };
    let mut files = Memory(vec![
        ("scene.json", json.into_bytes()),
        ("base.png", png(|x, y| pc(x, y, 0))?),
        ("front.png", png(|x, y| grey(front_fans(x, y).0))?),
        ("front-leds.png", png(|x, y| [front_fans(x, y).1; 3])?),
        ("back.png", png(|x, y| grey(ring(polar(x, y, BACK).0, 72.0, 46.0)))?),
        ("pump.png", png(|x, y| grey(ring(polar(x, y, PUMP).0, 46.0, 40.0)))?),
        ("memory.png", png(|x, y| grey(STICKS.iter().map(|s| bar(x, y, *s)).fold(0.0, f32::max)))?),
        ("card.png", png(|x, y| grey(bar(x, y, CARD)))?),
    ]);
    Ok(load(&mut files)?)
}

fn photo_with_marks() -> Result<Loaded, Box<dyn Error>> {
    let (width, height) = (WIDTH as f32, HEIGHT as f32);
    let mark = |shape: &str, (x, y): (f32, f32), [w, h]: [f32; 2], follows: &str, more: &str| {
        let (at, size) = ([x / width, y / height], [w / width, h / height]);
        format!(r#"{{ "shape": "{shape}", "at": {at:?}, "size": {size:?}, "follows": "{follows}"{more} }}"#)
    };
    let mut marks: Vec<String> = (0..)
        .zip(FRONT)
        .map(|(fan, at)| mark("ring", at, [154.0, 154.0], "fans.front", &format!(r#", "leds": 12, "first": {}"#, fan * 12)))
        .collect();
    marks.push(mark("ring", BACK, [154.0, 154.0], "fans.back", ""));
    marks.push(mark("ring", PUMP, [100.0, 100.0], "cooler", ""));
    marks.push(mark("strip", (607.0, 270.0), [14.0, 180.0], "memory", r#", "leds": 8"#));
    marks.push(mark("strip", (637.0, 270.0), [14.0, 180.0], "memory", r#", "leds": 8"#));
    marks.push(mark("strip", (465.0, 469.0), [350.0, 12.0], "gpu", ""));
    let json = format!(
        r#"{{ "schema": 1, "id": "made-up-photo", "name": "Made-up photo", "kind": "photo", "size": [{WIDTH}, {HEIGHT}],
          "base": "photo.png", "darken": 0.66, "marks": [ {} ] }}"#,
        marks.join(",")
    );
    // A bright "photo" of the same made-up PC, so the darkening shows.
    let mut files = Memory(vec![("scene.json", json.into_bytes()), ("photo.png", png(|x, y| pc(x, y, 90))?)]);
    Ok(load(&mut files)?)
}

fn save(folder: &Path, name: &str, frame: &Frame) -> Result<(), Box<dyn Error>> {
    let picture =
        RgbaImage::from_raw(frame.width(), frame.height(), frame.pixels().to_vec()).ok_or("a frame of the wrong size")?;
    let path = folder.join(name);
    picture.save(&path)?;
    println!("{}", path.display());
    Ok(())
}

/// Once round the colour wheel.
fn rainbow(count: u16) -> Vec<Rgb> {
    let wheel = |at: f32, shift: f32| {
        let k = (shift + at * 6.0) % 6.0;
        (255.0 * (1.0 - k.min(4.0 - k).clamp(0.0, 1.0))).round() as u8
    };
    (0..count)
        .map(|i| f32::from(i) / f32::from(count))
        .map(|at| Rgb { r: wheel(at, 5.0), g: wheel(at, 3.0), b: wheel(at, 1.0) })
        .collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let folder = std::env::args_os().nth(1).map_or_else(|| PathBuf::from("target/scene3d"), PathBuf::from);
    std::fs::create_dir_all(&folder)?;
    let orange = Rgb { r: 255, g: 77, b: 26 };
    let blue = Rgb { r: 40, g: 120, b: 255 };
    let violet = Rgb { r: 150, g: 70, b: 255 };

    for (name, case) in [("case", drawn_case()?), ("photo", photo_with_marks()?)] {
        let mut view = View::new(&case, &BTreeMap::new(), [WIDTH, HEIGHT])?;
        save(&folder, &format!("{name}-off.png"), &view.render().ok_or("nothing to draw")?)?;

        view.set_colour(Role::FansFront, orange);
        view.set_colour(Role::FansBack, orange);
        view.set_colour(Role::Cooler, blue);
        view.set_colour(Role::Memory, violet);
        view.set_colour(Role::Gpu, blue);
        let frame = view.render().ok_or("nothing to draw")?;
        save(&folder, &format!("{name}-lit.png"), &frame)?;
        save(&folder, &format!("{name}-frosted.png"), &frame.frosted())?;

        view.set_leds(Role::FansFront, &rainbow(36));
        view.set_leds(Role::Memory, &rainbow(8));
        save(&folder, &format!("{name}-rainbow.png"), &view.render().ok_or("nothing to draw")?)?;

        // The lights may change 60 times a second, so one redraw has about 16 ms. Only a --release build tells the truth.
        let mut view = View::new(&case, &BTreeMap::new(), [2 * WIDTH, 2 * HEIGHT])?;
        let (front, memory) = (rainbow(36), rainbow(8));
        let mut times = Vec::new();
        for turn in 0..60_u8 {
            let mut turned = front.clone();
            turned.rotate_left(usize::from(turn) % front.len());
            let mut sticks = memory.clone();
            sticks.rotate_left(usize::from(turn) % memory.len());
            let colour = Rgb { r: 255, g: turn, b: 26 };
            let start = std::time::Instant::now();
            view.set_leds(Role::FansFront, &turned);
            view.set_leds(Role::Memory, &sticks);
            for role in [Role::FansBack, Role::Cooler, Role::Gpu] {
                view.set_colour(role, colour);
            }
            let frame = view.render().ok_or("nothing to draw")?;
            times.push(start.elapsed());
            std::hint::black_box(frame);
        }
        times.sort();
        println!(
            "{name}, 2160 x 1560, all lights changed: middle {:?}, slowest {:?}",
            times[times.len() / 2],
            times[times.len() - 1]
        );
    }
    Ok(())
}
