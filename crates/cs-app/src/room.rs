//! The room of the Devices page. Every thing was drawn alone in the same empty room, so any of them can stand beside
//! each other in any order. `art/pc.py` draws them.

use std::io;

use crate::scene::{Layer, SCALE, SIZE, Scene, open};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thing {
    Pc,
    /// A big ball on the floor.
    Globe,
    /// A smaller ball on a stem.
    Stem,
    Router,
    Fryer,
    Mouse,
    /// Anything without a shape of its own.
    Box,
}

/// Where a thing is in its own pictures, in 1440 by 1040: left, top, right, bottom.
type Edges = [i32; 4];

struct Art {
    body: Edges,
    /// The part of the room its picture covers, and the bigger part its light reaches.
    cut: Edges,
    reach: Edges,
    base: &'static [u8],
    lights: &'static [&'static [u8]],
}

/// Where a thing ended up, in 1440 by 1040.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The room between the left edge and the panel.
const LEFT: i32 = 34;
const RIGHT: i32 = 1066;
const WIDEST_GAP: i32 = 64;
const NARROWEST_GAP: i32 = 18;

impl Thing {
    pub fn lights(self) -> usize {
        self.art().lights.len()
    }

    fn art(self) -> Art {
        macro_rules! picture {
            ($name:literal) => {
                include_bytes!(concat!("../assets/room-", $name, ".jpg"))
            };
        }
        match self {
            //ART<
            Thing::Pc => Art {
                body: [548, 333, 893, 683],
                cut: [516, 302, 922, 880],
                reach: [316, 102, 1122, 1040],
                base: picture!("pc"),
                lights: &[
                    picture!("pc-case"),
                    picture!("pc-rad"),
                    picture!("pc-pump"),
                    picture!("pc-ram"),
                    picture!("pc-gpu"),
                    picture!("pc-board"),
                ],
            },
            Thing::Globe => Art {
                body: [632, 489, 808, 678],
                cut: [602, 458, 836, 880],
                reach: [402, 258, 1036, 1040],
                base: picture!("globe"),
                lights: &[picture!("globe-glow"), picture!("globe-core")],
            },
            Thing::Stem => Art {
                body: [665, 363, 775, 675],
                cut: [634, 332, 804, 880],
                reach: [434, 132, 1004, 1040],
                base: picture!("stem"),
                lights: &[picture!("stem-glow"), picture!("stem-core")],
            },
            Thing::Router => Art {
                body: [673, 489, 767, 675],
                cut: [642, 458, 796, 880],
                reach: [442, 258, 996, 1040],
                base: picture!("router"),
                lights: &[picture!("router-glow")],
            },
            Thing::Fryer => Art {
                body: [626, 442, 814, 677],
                cut: [594, 410, 844, 880],
                reach: [394, 210, 1044, 1040],
                base: picture!("fryer"),
                lights: &[picture!("fryer-glow")],
            },
            Thing::Box => Art {
                body: [660, 547, 780, 675],
                cut: [630, 516, 808, 880],
                reach: [430, 316, 1008, 1040],
                base: picture!("box"),
                lights: &[picture!("box-glow")],
            },
            // Its sides are read off the picture: the numbers of the script are for a box around the tilted mouse.
            Thing::Mouse => Art {
                body: [623, 435, 809, 677],
                cut: [570, 348, 864, 880],
                reach: [370, 148, 1064, 1040],
                base: picture!("mouse"),
                lights: &[],
            },
            //>ART
        }
    }
}

/// Puts the things in a row. What doesn't fit has no place.
pub fn places(things: &[Thing]) -> Vec<Option<Place>> {
    let widths: Vec<i32> = things.iter().map(|t| t.art()).map(|a| a.body[2] - a.body[0]).collect();
    let mut fit = things.len();
    let taken = |fit: usize| widths[..fit].iter().sum::<i32>();
    let gaps = |fit: usize| (fit as i32 - 1).max(0);
    while taken(fit) + gaps(fit) * NARROWEST_GAP > RIGHT - LEFT {
        fit -= 1;
    }
    let gap = ((RIGHT - LEFT - taken(fit)) / gaps(fit).max(1)).min(WIDEST_GAP);
    let mut x = LEFT + (RIGHT - LEFT - taken(fit) - gaps(fit) * gap) / 2;
    let place = |(i, thing): (usize, &Thing)| {
        (i < fit).then(|| {
            let [_, top, _, bottom] = thing.art().body;
            let place = Place { x, y: top, width: widths[i], height: bottom - top };
            x += widths[i] + gap;
            place
        })
    };
    things.iter().enumerate().map(place).collect()
}

/// The room with these things in it. Its lights are theirs, one after the other, also of a thing without a place.
pub fn scene(things: &[Thing]) -> io::Result<Scene> {
    let mut base = open(include_bytes!("../assets/room-none.jpg"))?.into_rgb8();
    let (width, height) = (base.width() as i32, base.height() as i32);
    if [width, height] != SIZE.map(|s| s * SCALE.0 / SCALE.1) {
        return Err(io::Error::other("the room has another size"));
    }
    let places = places(things);
    let mut layers = Vec::new();
    let mut light = 0;
    for (i, (thing, place)) in things.iter().zip(&places).enumerate() {
        let art = thing.art();
        let first = light;
        light += art.lights.len();
        let Some(place) = place else { continue };
        let moved = pixels(place.x - art.body[0]);
        // The soft edge may reach the neighbour, but not cover it.
        let next =
            |other: Option<&Option<Place>>, gap: &dyn Fn(&Place) -> i32| other.and_then(|o| o.as_ref()).map_or(i32::MAX, gap);
        let left = next(i.checked_sub(1).and_then(|i| places.get(i)), &|p| place.x - p.x - p.width);
        let right = next(places.get(i + 1), &|p| p.x - place.x - place.width);
        let cut = art.cut.map(pixels);
        let edge = |space: i32, room: i32| pixels(space).min(room);
        let (soft_left, soft_right) =
            (edge(left.min(1000), pixels(art.body[0]) - cut[0]), edge(right.min(1000), cut[2] - pixels(art.body[2])));
        let picture = open(art.base)?.into_rgb8();
        for (x, y, from) in picture.enumerate_pixels() {
            let (at_x, at_y) = (cut[0] + x as i32, cut[1] + y as i32);
            let to_x = at_x + moved;
            if !(0..width).contains(&to_x) || !(0..height).contains(&at_y) {
                continue;
            }
            let there = fade(at_x - (pixels(art.body[0]) - soft_left), soft_left)
                * fade(pixels(art.body[2]) + soft_right - at_x, soft_right)
                * fade(at_y - cut[1], pixels(art.body[1]) - cut[1])
                * fade(cut[3] - at_y, pixels(60));
            let to = base.get_pixel_mut(to_x as u32, at_y as u32);
            for (to, from) in to.0.iter_mut().zip(from.0) {
                *to = (f32::from(*to) + (f32::from(from) - f32::from(*to)) * there).round() as u8;
            }
        }
        let reach = art.reach.map(pixels);
        for (n, bytes) in art.lights.iter().enumerate() {
            let mut picture = open(bytes)?.into_luma8();
            let wide = picture.width() as i32;
            for (x, y, value) in picture.enumerate_pixels_mut() {
                let (x, y) = (x as i32, y as i32);
                let there = fade(x, pixels(140)) * fade(wide - 1 - x, pixels(140)) * fade(y, pixels(90));
                value.0[0] = (f32::from(value.0[0]) * there).round() as u8;
            }
            layers.push(Layer::new(first + n, reach[0] + moved, reach[1], &picture));
        }
    }
    // Darker towards the sides and the front, like the light of one lamp above the middle.
    for (x, y, pixel) in base.enumerate_pixels_mut() {
        let across = (x as f32 / width as f32 - 0.42).abs() / 0.58;
        let down = (y as f32 / height as f32 - 0.55).max(0.0) / 0.45;
        let left = (1.0 - 0.62 * across.powi(2)) * (1.0 - 0.7 * down.powi(2));
        pixel.0 = pixel.0.map(|c| (f32::from(c) * left).round() as u8);
    }
    Ok(Scene::new(base, layers))
}

/// From 1440 by 1040 to the size the pictures have.
fn pixels(points: i32) -> i32 {
    points * SCALE.0 / SCALE.1
}

/// 0 at an edge and 1 from `over` pixels on, slow at both ends.
fn fade(inside: i32, over: i32) -> f32 {
    let part = if over <= 0 { f32::from(u8::from(inside >= 0)) } else { (inside as f32 / over as f32).clamp(0.0, 1.0) };
    part * part * (3.0 - 2.0 * part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{LIGHTS, Rgb};

    const OWNERS: [Thing; 5] = [Thing::Globe, Thing::Pc, Thing::Stem, Thing::Fryer, Thing::Router];

    #[test]
    fn things_stand_beside_each_other() {
        for things in [&OWNERS[..], &OWNERS[..1], &[Thing::Pc, Thing::Box], &[Thing::Globe; 9]] {
            let places: Vec<_> = places(things).into_iter().flatten().collect();
            assert!(!places.is_empty());
            assert!(places[0].x >= LEFT && places.last().is_some_and(|p| p.x + p.width <= RIGHT));
            for pair in places.windows(2) {
                assert!(pair[1].x - pair[0].x - pair[0].width >= NARROWEST_GAP);
            }
        }
        assert!(places(&OWNERS).iter().all(Option::is_some));
        assert_eq!(places(&[Thing::Globe; 9]).last(), Some(&None));
        assert!(places(&[]).is_empty());
    }

    #[test]
    fn every_picture_opens_and_has_its_size() {
        for thing in [Thing::Pc, Thing::Globe, Thing::Stem, Thing::Router, Thing::Fryer, Thing::Mouse, Thing::Box] {
            let art = thing.art();
            let size = |e: Edges| (pixels(e[2]) - pixels(e[0]), pixels(e[3]) - pixels(e[1]));
            let real = |bytes| open(bytes).map(|p| (p.width() as i32, p.height() as i32)).unwrap();
            assert_eq!(real(art.base), size(art.cut), "{thing:?}");
            assert!(art.lights.iter().all(|l| real(l) == size(art.reach)), "{thing:?}");
        }
        assert_eq!(Thing::Pc.lights(), LIGHTS);
    }

    #[test]
    fn a_light_shines_where_its_thing_stands() {
        let room = scene(&[Thing::Globe, Thing::Stem]).unwrap();
        let places = places(&[Thing::Globe, Thing::Stem]);
        let picture = room.draw(&[Rgb(255, 0, 0), Rgb::DARK, Rgb(0, 0, 255), Rgb::DARK]);
        for (place, bright, dark) in [(places[0], 0, 2), (places[1], 2, 0)] {
            let place = place.unwrap();
            let (x, y) = (pixels(place.x + place.width / 2), pixels(place.y + 40));
            let at = ((y * picture.width as i32 + x) * 4) as usize;
            // The ball is grey, so the other colours aren't zero.
            assert!(picture.pixels[at + bright] > picture.pixels[at + dark] + 60, "{:?}", &picture.pixels[at..at + 3]);
        }
    }
}
