//! Draws the picture of a PC with its lights: a drawn case, or the user's photo with marks on it.
//!
//! It takes what `cs-scene-file` checked and gives pixels. No window, no files, no network. Everything is mixed on the
//! processor ("tinted layers", docs/rust/app.md section 2), so no graphics card is needed.
//!
//! **LED maps.** The `leds` picture of a drawn layer is an 8-bit grey PNG. A pixel's value (red) is the number of its light,
//! counted from 1. 0 means no single light: such a pixel gets the part's average colour. A JPEG would smear the numbers.
//!
//! **Marks.** `at` is the middle of a mark, `size` its whole width and height, `turn` goes clockwise. Light 0 of a ring
//! is at its top and the next ones follow clockwise. On a strip they follow the longer side from the top or left.

mod paint;
mod stencil;

use std::collections::BTreeMap;

pub use cs_model::Rgb;
pub use cs_scene_file::Role;
use cs_scene_file::{Kind, Loaded, Look};
use image::imageops::{FilterType, resize};
use image::{DynamicImage, RgbImage};

pub use paint::Frame;
use paint::{Light, paint};
use stencil::{Stencil, decode, from_layers, from_marks};

/// The longest side of a finished picture. The renders are 2160 by 1560.
pub const MAX_OUT: u32 = 2560;
/// More lights than any mark can name: its `first` and `leds` together.
const MAX_COLOURS: usize = 4608;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("there is nothing to draw: a size is zero")]
    Empty,
    #[error("the case has no picture for what was picked")]
    NoLook,
    #[error("the picture {0:?} can't be drawn")]
    Picture(String),
    #[error("the lights of this picture cover too much to draw")]
    TooMuch,
}

/// One picture of a PC and the colours it shows. All lights start off.
pub struct View {
    base: RgbImage,
    stencils: Vec<Stencil>,
    lights: BTreeMap<Role, Light>,
    changed: bool,
}

/// The scene's own shape, fitted into `most` and never larger than the scene itself.
fn fit(scene: [u32; 2], most: [u32; 2]) -> Result<[u32; 2], Error> {
    if scene.contains(&0) || most.contains(&0) {
        return Err(Error::Empty);
    }
    let room = |i: usize| f64::from(most[i].min(MAX_OUT)) / f64::from(scene[i]);
    let scale = room(0).min(room(1)).min(1.0);
    Ok(scene.map(|side| ((f64::from(side) * scale).round() as u32).max(1)))
}

impl View {
    /// `picked` chooses the look of a drawn case, such as colour = black. A choice it leaves out may be anything, and
    /// the first look that fits is taken. The picture fits into `most`, in pixels.
    pub fn new(case: &Loaded, picked: &BTreeMap<String, String>, most: [u32; 2]) -> Result<View, Error> {
        let size = fit(case.scene.size, most)?;
        let open = |name: &str| -> Result<DynamicImage, Error> {
            let found = case.pictures.get(name).and_then(decode);
            found.ok_or_else(|| Error::Picture(name.chars().take(60).collect()))
        };
        let base = |name: &str| -> Result<RgbImage, Error> {
            let picture = open(name)?.into_rgb8();
            Ok(if picture.dimensions() == (size[0], size[1]) {
                picture
            } else {
                resize(&picture, size[0], size[1], FilterType::Triangle)
            })
        };
        let (base, stencils) = match &case.scene.kind {
            Kind::Drawn { looks, .. } => {
                let fits = |look: &&Look| look.when.iter().all(|(name, value)| picked.get(name).is_none_or(|p| p == value));
                let look = looks.iter().find(fits).ok_or(Error::NoLook)?;
                (base(&look.base)?, from_layers(&look.layers, size, open)?)
            }
            Kind::Photo { base: name, darken, marks } => {
                let mut photo = base(name)?;
                // So the lights show up on a bright photo.
                let keep = if darken.is_finite() { 1.0 - darken.clamp(0.0, 1.0) } else { 1.0 };
                photo.iter_mut().for_each(|value| *value = (f32::from(*value) * keep).round() as u8);
                (photo, from_marks(marks, size)?)
            }
        };
        Ok(View { base, stencils, lights: BTreeMap::new(), changed: true })
    }

    /// The whole part in one colour. Black is off.
    pub fn set_colour(&mut self, role: Role, colour: Rgb) {
        self.set(role, Light::One(colour));
    }

    /// One colour for each light of the part. A light past the end is off. Where the picture doesn't tell the lights
    /// apart, it shows their average.
    pub fn set_leds(&mut self, role: Role, colours: &[Rgb]) {
        self.set(role, Light::Each(colours[..colours.len().min(MAX_COLOURS)].to_vec()));
    }

    fn set(&mut self, role: Role, light: Light) {
        // A part the picture doesn't show changes nothing.
        if self.stencils.iter().any(|s| s.role == role) && self.lights.get(&role) != Some(&light) {
            self.lights.insert(role, light);
            self.changed = true;
        }
    }

    /// None when nothing changed since the last call, so the window doesn't redraw.
    pub fn render(&mut self) -> Option<Frame> {
        std::mem::take(&mut self.changed).then(|| paint(&self.base, &self.stencils, &self.lights))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use cs_scene_file::{Format, Mark, Picture, Scene, Shape};
    use image::{ImageFormat, Rgba, RgbaImage};
    use proptest::prelude::*;

    use super::*;

    const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };
    const GREEN: Rgb = Rgb { r: 0, g: 255, b: 0 };
    const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
    const ROLE: Role = Role::FansFront;

    fn picture(format: Format, width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Picture {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, y| Rgba(pixel(x, y))));
        let mut bytes = Cursor::new(Vec::new());
        match format {
            Format::Png => image.write_to(&mut bytes, ImageFormat::Png).unwrap(),
            Format::Jpeg => DynamicImage::ImageRgb8(image.into_rgb8()).write_to(&mut bytes, ImageFormat::Jpeg).unwrap(),
        }
        Picture { format, width, height, bytes: bytes.into_inner() }
    }

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Picture {
        picture(Format::Png, width, height, pixel)
    }

    fn grey(value: u8) -> [u8; 4] {
        [value, value, value, 255]
    }

    fn loaded(size: [u32; 2], kind: Kind, pictures: Vec<(&str, Picture)>) -> Loaded {
        let scene =
            Scene { id: "made-up".into(), name: "Made up".into(), author: None, licence: None, size, kind, labels: vec![] };
        Loaded { scene, pictures: pictures.into_iter().map(|(name, p)| (name.to_owned(), p)).collect() }
    }

    fn photo(marks: Vec<Mark>, darken: f32) -> Loaded {
        let kind = Kind::Photo { base: "photo.png".into(), darken, marks };
        loaded([200, 200], kind, vec![("photo.png", png(200, 200, |_, _| grey(40)))])
    }

    fn mark(shape: Shape, size: [f32; 2], leds: Option<u16>) -> Mark {
        Mark { shape, at: [0.5, 0.5], size, turn: 0.0, follows: ROLE, leds, first: 0 }
    }

    fn view(case: &Loaded) -> View {
        View::new(case, &BTreeMap::new(), [4096, 4096]).unwrap()
    }

    fn at(frame: &Frame, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * frame.width() + x) * 4) as usize;
        [frame.pixels()[i], frame.pixels()[i + 1], frame.pixels()[i + 2]]
    }

    const BASE: [u8; 3] = [40, 40, 40];
    /// Full red over the photo, and full green.
    const LIT_RED: [u8; 3] = [255, 40, 40];
    const LIT_GREEN: [u8; 3] = [40, 255, 40];

    #[test]
    fn a_ring_lights_its_line_and_nothing_else() {
        let mut view = view(&photo(vec![mark(Shape::Ring, [0.4, 0.4], None)], 0.0));
        let dark = view.render().unwrap();
        assert!(dark.pixels().as_chunks::<4>().0.iter().all(|p| *p == [40, 40, 40, 255]));

        view.set_colour(ROLE, RED);
        let lit = view.render().unwrap();
        for (x, y) in [(100, 64), (100, 135), (64, 100), (135, 100)] {
            assert_eq!(at(&lit, x, y), LIT_RED, "{x} {y}");
        }
        // The middle of the ring, well outside it and a corner.
        for (x, y) in [(100, 100), (100, 45), (155, 100), (0, 0), (199, 199)] {
            assert_eq!(at(&lit, x, y), BASE, "{x} {y}");
        }
        // Just outside, the glow: more than nothing, less than the line.
        let glow = at(&lit, 100, 57);
        assert!(glow[0] > 45 && glow[0] < 200 && glow[1] == 40, "{glow:?}");

        view.set_colour(ROLE, BLACK);
        assert_eq!(view.render().unwrap(), dark);
    }

    #[test]
    fn the_lights_of_a_ring_go_clockwise_from_the_top() {
        let mut ring = mark(Shape::Ring, [0.4, 0.4], Some(4));
        let spots = [(125, 75), (125, 125), (75, 125), (75, 75)];
        for (turn, first, lit_spot) in [(0.0, 0, 0), (90.0, 0, 1), (-90.0, 0, 3), (0.0, 1, 3)] {
            (ring.turn, ring.first) = (turn, first);
            let mut view = view(&photo(vec![ring.clone()], 0.0));
            // The mark's lights start at `first` in the part's list. Only light 0 of that list is on.
            view.set_leds(ROLE, &[RED, BLACK, BLACK, BLACK]);
            let frame = view.render().unwrap();
            for (i, (x, y)) in spots.into_iter().enumerate() {
                // With `first` 1 the mark shows lights 1 to 4, so light 0 isn't on it at all.
                let wanted = if i == lit_spot && first == 0 { LIT_RED } else { BASE };
                assert_eq!(at(&frame, x, y), wanted, "turn {turn} first {first} spot {i}");
            }
        }
        ring.first = 1;
        ring.turn = 0.0;
        let mut view = view(&photo(vec![ring], 0.0));
        view.set_leds(ROLE, &[BLACK, BLACK, GREEN]);
        let frame = view.render().unwrap();
        assert_eq!(spots.map(|(x, y)| at(&frame, x, y)), [BASE, LIT_GREEN, BASE, BASE]);
    }

    #[test]
    fn a_strip_runs_along_its_long_side_and_turns() {
        let mut strip = mark(Shape::Strip, [0.05, 0.5], Some(2));
        for (turn, first_led, second_led, dark) in
            [(0.0, (100, 75), (100, 125), (125, 100)), (90.0, (125, 100), (75, 100), (100, 75))]
        {
            strip.turn = turn;
            let mut view = view(&photo(vec![strip.clone()], 0.0));
            view.set_leds(ROLE, &[RED, GREEN]);
            let frame = view.render().unwrap();
            assert_eq!(at(&frame, first_led.0, first_led.1), LIT_RED, "{turn}");
            assert_eq!(at(&frame, second_led.0, second_led.1), LIT_GREEN, "{turn}");
            assert_eq!(at(&frame, dark.0, dark.1), BASE, "{turn}");
        }
    }

    #[test]
    fn a_colour_stays_with_its_part() {
        let mut memory = mark(Shape::Strip, [0.05, 0.2], None);
        (memory.at, memory.follows) = ([0.1, 0.5], Role::Memory);
        let mut view = view(&photo(vec![mark(Shape::Ring, [0.4, 0.4], None), memory], 0.0));
        view.render().unwrap();
        view.set_colour(Role::Memory, GREEN);
        let frame = view.render().unwrap();
        assert_eq!(at(&frame, 20, 100), LIT_GREEN);
        assert_eq!(at(&frame, 100, 64), BASE);
    }

    #[test]
    fn nothing_is_drawn_again_without_a_change() {
        let mut view = view(&photo(vec![mark(Shape::Ring, [0.4, 0.4], None)], 0.0));
        assert!(view.render().is_some());
        assert!(view.render().is_none());
        view.set_colour(Role::Gpu, RED);
        assert!(view.render().is_none(), "no such part in this picture");
        view.set_colour(ROLE, RED);
        let first = view.render().unwrap();
        view.set_colour(ROLE, RED);
        assert!(view.render().is_none());
        view.set_colour(ROLE, GREEN);
        view.set_colour(ROLE, RED);
        assert_eq!(view.render(), Some(first), "same colours, same picture");
    }

    #[test]
    fn a_photo_is_darkened() {
        for (darken, value) in [(0.0, 40), (0.5, 20), (1.0, 0), (7.0, 0), (-1.0, 40), (f32::NAN, 40), (f32::INFINITY, 40)] {
            let frame = view(&photo(vec![], darken)).render().unwrap();
            assert_eq!(at(&frame, 3, 3), [value; 3], "{darken}");
        }
    }

    fn drawn() -> Loaded {
        let layer = |follows, mask: &str, leds: Option<&str>| cs_scene_file::Layer {
            follows,
            mask: mask.into(),
            leds: leds.map(Into::into),
        };
        let look = |colour: &str, base: &str, layers| Look {
            when: BTreeMap::from([("colour".to_owned(), colour.to_owned())]),
            base: base.into(),
            layers,
        };
        let layers = vec![
            layer(Role::FansFront, "front.png", Some("leds.png")),
            layer(Role::Cooler, "pump.png", None),
            layer(Role::Gpu, "clear.png", None),
        ];
        let looks = vec![look("black", "black.png", layers), look("white", "white.jpg", vec![])];
        let choices = BTreeMap::from([("colour".to_owned(), vec!["black".to_owned(), "white".to_owned()])]);
        // 8 by 8: the fans are the top left quarter, two lights side by side. The cooler is the bottom left.
        let pictures = vec![
            ("black.png", png(8, 8, |_, _| grey(20))),
            ("white.jpg", picture(Format::Jpeg, 8, 8, |_, _| grey(200))),
            ("front.png", png(8, 8, |x, y| grey(if x < 4 && y < 4 { 255 } else { 0 }))),
            ("leds.png", png(8, 8, |x, _| grey(if x < 2 { 1 } else { 2 }))),
            ("pump.png", png(8, 8, |x, y| grey(if x < 4 && y >= 4 { 255 } else { 0 }))),
            // White but see-through.
            ("clear.png", png(8, 8, |_, _| [255, 255, 255, 0])),
        ];
        loaded([8, 8], Kind::Drawn { choices, looks }, pictures)
    }

    #[test]
    fn a_drawn_case_lights_its_masks_light_by_light() {
        let mut view = view(&drawn());
        view.set_leds(Role::FansFront, &[RED, GREEN]);
        let frame = view.render().unwrap();
        assert_eq!(at(&frame, 0, 0), [255, 20, 20]);
        assert_eq!(at(&frame, 3, 3), [20, 255, 20]);
        for (x, y) in [(4, 0), (0, 4), (7, 7)] {
            assert_eq!(at(&frame, x, y), [20; 3], "{x} {y}");
        }
        // One colour for the whole part, whatever the map says.
        view.set_colour(Role::FansFront, RED);
        let frame = view.render().unwrap();
        assert_eq!((at(&frame, 0, 0), at(&frame, 3, 3)), ([255, 20, 20], [255, 20, 20]));
    }

    #[test]
    fn a_layer_without_a_map_shows_the_average_and_a_clear_mask_nothing() {
        let mut view = view(&drawn());
        view.set_leds(Role::Cooler, &[RED, BLACK]);
        view.set_colour(Role::Gpu, RED);
        let frame = view.render().unwrap();
        // Half red over 20: 255 - 235 * (1 - 128 / 255) is about 138.
        let [r, g, b] = at(&frame, 0, 7);
        assert!((136..=139).contains(&r) && g == 20 && b == 20, "{r} {g} {b}");
        assert_eq!(at(&frame, 6, 1), [20; 3]);
    }

    #[test]
    fn the_picked_look_is_drawn() {
        let case = drawn();
        let pick = |name: &str, value: &str| BTreeMap::from([(name.to_owned(), value.to_owned())]);
        let base = |picked| View::new(&case, &picked, [8, 8]).map(|mut v| at(&v.render().unwrap(), 0, 0)[0]);
        assert_eq!(base(BTreeMap::new()), Ok(20));
        assert_eq!(base(pick("cooler", "air")), Ok(20), "a choice this case doesn't have");
        assert!(base(pick("colour", "white")).unwrap().abs_diff(200) <= 2);
        assert_eq!(base(pick("colour", "red")), Err(Error::NoLook));
    }

    #[test]
    fn the_size_is_limited_and_keeps_its_shape() {
        assert_eq!(fit([2160, 1560], [4096, 4096]), Ok([2160, 1560]));
        assert_eq!(fit([2160, 1560], [1080, 1080]), Ok([1080, 780]));
        assert_eq!(fit([4096, 4096], [u32::MAX, u32::MAX]), Ok([MAX_OUT, MAX_OUT]));
        assert_eq!(fit([u32::MAX, 1], [100, 100]), Ok([100, 1]));
        for (scene, most) in [([0, 5], [9, 9]), ([5, 0], [9, 9]), ([5, 5], [0, 9]), ([5, 5], [9, 0])] {
            assert_eq!(fit(scene, most), Err(Error::Empty));
        }
        let mut view = View::new(&photo(vec![mark(Shape::Ring, [0.4, 0.4], None)], 0.0), &BTreeMap::new(), [100, 300]).unwrap();
        view.set_colour(ROLE, RED);
        let frame = view.render().unwrap();
        assert_eq!((frame.width(), frame.height(), frame.pixels().len()), (100, 100, 40_000));
        assert_eq!((at(&frame, 50, 32), at(&frame, 50, 50)), (LIT_RED, BASE));
        let small = frame.frosted();
        assert_eq!((small.width(), small.height(), small.pixels().len()), (9, 9, 324));
    }

    #[test]
    fn too_much_light_and_broken_pictures_are_refused() {
        let marks = vec![mark(Shape::Ring, [1.0, 1.0], None); 64];
        let mut case = photo(marks, 0.0);
        case.scene.size = [1024, 1024];
        assert_eq!(View::new(&case, &BTreeMap::new(), [1024, 1024]).err(), Some(Error::TooMuch));

        let mut case = photo(vec![], 0.0);
        case.pictures.get_mut("photo.png").unwrap().bytes.truncate(20);
        let broken = Some(Error::Picture("photo.png".into()));
        assert_eq!(View::new(&case, &BTreeMap::new(), [9, 9]).err(), broken);
        case.pictures.clear();
        assert_eq!(View::new(&case, &BTreeMap::new(), [9, 9]).err(), broken);
    }

    proptest! {
        #[test]
        fn odd_marks_are_survived(
            numbers in prop::array::uniform5(prop::num::f32::ANY),
            strip in any::<bool>(),
            leds in prop::option::of(any::<u16>()),
            first in any::<u16>(),
            colours in 0..5usize,
        ) {
            let [x, y, width, height, turn] = numbers;
            let shape = if strip { Shape::Strip } else { Shape::Ring };
            let odd = Mark { shape, at: [x, y], size: [width, height], turn, follows: ROLE, leds, first };
            let mut case = photo(vec![odd], turn);
            case.scene.size = [16, 16];
            let mut view = view(&case);
            view.set_leds(ROLE, &vec![RED; colours]);
            prop_assert_eq!(view.render().unwrap().pixels().len(), 16 * 16 * 4);
        }
    }
}
