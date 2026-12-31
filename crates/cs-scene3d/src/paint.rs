//! Mixes the lights into the base: `out = 1 - (1 - base) * (1 - cover * colour)`, on the stored values, as in the
//! approved mockups.

use std::collections::BTreeMap;

use cs_model::Rgb;
use cs_scene_file::Role;
use image::RgbImage;

use crate::stencil::Stencil;

/// What one part of the PC is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Light {
    One(Rgb),
    Each(Vec<Rgb>),
}

/// A finished picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// One stencil with its colours, ready to mix.
struct Lit<'a> {
    stencil: &'a Stencil,
    /// For pixels that belong to no single light.
    all: [u8; 3],
    /// Empty when the whole part has one colour.
    each: &'a [Rgb],
}

const fn channels(colour: Rgb) -> [u8; 3] {
    [colour.r, colour.g, colour.b]
}

fn average(colours: &[Rgb]) -> [u8; 3] {
    let count = colours.len().max(1) as u64;
    let sum = colours.iter().fold([0_u64; 3], |sum, c| std::array::from_fn(|i| sum[i] + u64::from(channels(*c)[i])));
    sum.map(|s| ((s + count / 2) / count) as u8)
}

/// Breaks up the steps a dark gradient would show, without a visible pattern.
const DITHER: [[u32; 4]; 4] = [[8, 136, 40, 168], [200, 72, 232, 104], [56, 184, 24, 152], [248, 120, 216, 88]];

pub(crate) fn paint(base: &RgbImage, stencils: &[Stencil], lights: &BTreeMap<Role, Light>) -> Frame {
    let lit: Vec<Lit> = stencils
        .iter()
        .filter_map(|stencil| {
            let (all, each): ([u8; 3], &[Rgb]) = match lights.get(&stencil.role)? {
                Light::One(colour) => (channels(*colour), &[]),
                Light::Each(colours) => (average(colours), if stencil.leds.is_empty() { &[] } else { colours }),
            };
            // A dark part costs nothing.
            let dark = all == [0; 3] && each.iter().all(|c| channels(*c) == [0; 3]);
            (!dark).then_some(Lit { stencil, all, each })
        })
        .collect();

    let width = base.width() as usize;
    let mut pixels = vec![255_u8; width * base.height() as usize * 4];
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let rows = (base.height() as usize).div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (part, out) in pixels.chunks_mut((rows * width * 4).max(4)).enumerate() {
            let lit = &lit;
            scope.spawn(move || {
                let mut dark = vec![[0_u32; 3]; width];
                for (row, out) in out.chunks_mut(width * 4).enumerate() {
                    let y = part * rows + row;
                    let from = &base.as_raw()[y * width * 3..(y + 1) * width * 3];
                    for (dark, from) in dark.iter_mut().zip(from.as_chunks::<3>().0) {
                        // 8 more bits, so the roundings don't add up.
                        *dark = from.map(|b| (255 - u32::from(b)) << 8);
                    }
                    for light in lit {
                        light.row(y, &mut dark);
                    }
                    for (x, (out, dark)) in out.as_chunks_mut::<4>().0.iter_mut().zip(&dark).enumerate() {
                        let step = DITHER[y % 4][x % 4];
                        for (out, dark) in out.iter_mut().zip(dark) {
                            *out = (((255 << 8) + step).saturating_sub(*dark) >> 8).min(255) as u8;
                        }
                    }
                }
            });
        }
    });
    Frame { width: base.width(), height: base.height(), pixels }
}

impl Lit<'_> {
    /// Takes away darkness in one row of the picture.
    fn row(&self, y: usize, dark: &mut [[u32; 3]]) {
        let stencil = self.stencil;
        let Some(row) = y.checked_sub(stencil.y) else { return };
        let start = row * stencil.width;
        let Some(cover) = stencil.cover.get(start..start + stencil.width) else { return };
        for (at, (dark, cover)) in dark.iter_mut().skip(stencil.x).zip(cover).enumerate() {
            if *cover == 0 {
                continue;
            }
            let colour = match stencil.leds.get(start + at) {
                Some(&led) if led > 0 && !self.each.is_empty() => {
                    // A light nobody gave a colour is off.
                    self.each.get(usize::from(led) - 1).map_or([0; 3], |c| channels(*c))
                }
                _ => self.all,
            };
            for (dark, colour) in dark.iter_mut().zip(colour) {
                // 256 is all the darkness left.
                let left = 256 - (u32::from(*cover) * u32::from(colour) * 256 + 32_512) / 65_025;
                *dark = (*dark * left) >> 8;
            }
        }
    }
}

impl Frame {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// RGBA, row by row, not see-through.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// A small blurred copy, for behind the glass panels. Stretched over the window it looks like frosted glass.
    pub fn frosted(&self) -> Frame {
        const SMALLER: usize = 12;
        let (wide, high) = (self.width as usize, self.height as usize);
        let (width, height) = (wide.div_ceil(SMALLER), high.div_ceil(SMALLER));
        let mut small = vec![[0_u32; 3]; width * height];
        for (at, out) in small.iter_mut().enumerate() {
            let (x, y) = (at % width, at / width);
            let (mut sum, mut count) = ([0_u32; 3], 0_u32);
            for py in (y * SMALLER..((y + 1) * SMALLER).min(high)).step_by(2) {
                for px in (x * SMALLER..((x + 1) * SMALLER).min(wide)).step_by(2) {
                    let pixel = &self.pixels[(py * wide + px) * 4..];
                    sum = std::array::from_fn(|i| sum[i] + u32::from(pixel[i]));
                    count += 1;
                }
            }
            *out = sum.map(|s| s / count.max(1));
        }
        for _ in 0..2 {
            small = blur(&small, width, height, true);
            small = blur(&small, width, height, false);
        }
        let pixels = small.iter().flat_map(|c| [c[0] as u8, c[1] as u8, c[2] as u8, 255]).collect();
        Frame { width: width as u32, height: height as u32, pixels }
    }
}

/// The average of five neighbours in one direction.
fn blur(from: &[[u32; 3]], width: usize, height: usize, sideways: bool) -> Vec<[u32; 3]> {
    (0..from.len())
        .map(|at| {
            let (x, y) = (at % width, at / width);
            let sum = (0..5_usize).fold([0_u32; 3], |sum, step| {
                let near = |at: usize, end: usize| (at + step).saturating_sub(2).min(end - 1);
                let (x, y) = if sideways { (near(x, width), y) } else { (x, near(y, height)) };
                std::array::from_fn(|i| sum[i] + from[y * width + x][i])
            });
            sum.map(|s| (s + 2) / 5)
        })
        .collect()
}
