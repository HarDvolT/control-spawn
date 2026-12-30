//! The picture of the PC: a dark photo, and one grey layer for each group of lights that takes any colour.
//!
//! `out = 1 - (1 - base) * (1 - layer * colour)`, on the stored values, as in the approved mockups.

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const DARK: Rgb = Rgb(0, 0, 0);
    pub const WARM: Rgb = Rgb(255, 217, 160);

    /// `#RRGGBB`.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        Some(Self(r, g, b))
    }

    pub fn dimmed(self, brightness: f64) -> Self {
        let dim = |c: u8| (f64::from(c) * brightness.clamp(0.0, 1.0)).round() as u8;
        Self(dim(self.0), dim(self.1), dim(self.2))
    }

    /// `part` goes from 0, this colour, to 1, the other.
    pub fn towards(self, other: Self, part: f32) -> Self {
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part.clamp(0.0, 1.0)).round() as u8;
        Self(mix(self.0, other.0), mix(self.1, other.1), mix(self.2, other.2))
    }

    fn channels(self) -> [u8; 3] {
        [self.0, self.1, self.2]
    }
}

/// The lights of the picture, in the order of its layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    CaseFans,
    Radiator,
    Pump,
    Memory,
    Card,
    Board,
}

pub const LIGHTS: usize = 6;
/// One colour for each [`Light`].
pub type Colours = [Rgb; LIGHTS];

pub struct Scene {
    pub width: u32,
    pub height: u32,
    base: Vec<u8>,
    layers: [Vec<u8>; LIGHTS],
}

/// RGBA, ready for the window.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Breaks up the steps a dark gradient would show, without a visible pattern.
const DITHER: [[u32; 4]; 4] = [[8, 136, 40, 168], [200, 72, 232, 104], [56, 184, 24, 152], [248, 120, 216, 88]];

impl Scene {
    pub fn night() -> io::Result<Self> {
        let open = |bytes: &[u8]| image::load_from_memory(bytes).map_err(io::Error::other);
        let base = open(include_bytes!("../assets/night-base.jpg"))?.into_rgb8();
        let (width, height) = base.dimensions();
        let layer = |bytes: &[u8]| {
            let layer = open(bytes)?.into_luma8();
            if layer.dimensions() == (width, height) {
                Ok(layer.into_raw())
            } else {
                Err(io::Error::other("a layer has another size"))
            }
        };
        let layers = [
            layer(include_bytes!("../assets/night-case.jpg"))?,
            layer(include_bytes!("../assets/night-rad.jpg"))?,
            layer(include_bytes!("../assets/night-pump.jpg"))?,
            layer(include_bytes!("../assets/night-ram.jpg"))?,
            layer(include_bytes!("../assets/night-gpu.jpg"))?,
            layer(include_bytes!("../assets/night-board.jpg"))?,
        ];
        Ok(Self { width, height, base: base.into_raw(), layers })
    }

    pub fn draw(&self, colours: Colours) -> Picture {
        // How much darkness each light leaves, for every brightness of the layer: 256 is all of it.
        let left = colours.map(|c| {
            c.channels().map(|c| std::array::from_fn::<u32, 256, _>(|l| 256 - (l as u32 * u32::from(c) * 256 + 32_512) / 65_025))
        });
        let width = self.width as usize;
        let mut pixels = vec![255_u8; width * self.height as usize * 4];
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let rows = (self.height as usize).div_ceil(threads);
        std::thread::scope(|scope| {
            for (part, out) in pixels.chunks_mut(rows * width * 4).enumerate() {
                let left = &left;
                scope.spawn(move || {
                    for (i, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let i = part * rows * width + i;
                        let lights = std::array::from_fn::<_, LIGHTS, _>(|light| usize::from(self.layers[light][i]));
                        let step = DITHER[(i / width) % 4][(i % width) % 4];
                        for channel in 0..3 {
                            // 8 more bits, so the roundings don't add up.
                            let mut dark = (255 - u32::from(self.base[i * 3 + channel])) << 8;
                            for light in 0..LIGHTS {
                                dark = (dark * left[light][channel][lights[light]]) >> 8;
                            }
                            out[channel] = (((255 << 8) + step).saturating_sub(dark) >> 8).min(255) as u8;
                        }
                    }
                });
            }
        });
        Picture { width: self.width, height: self.height, pixels }
    }
}

impl Picture {
    /// A small blurred copy, for behind the glass panels. Stretched over the window it looks like frosted glass, and
    /// it costs nothing while the picture stands still.
    pub fn frosted(&self) -> Picture {
        const SMALLER: u32 = 12;
        let (width, height) = (self.width.div_ceil(SMALLER), self.height.div_ceil(SMALLER));
        let mut small = vec![0_f32; (width * height * 3) as usize];
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut count) = ([0_u32; 3], 0);
                for py in (y * SMALLER..((y + 1) * SMALLER).min(self.height)).step_by(2) {
                    for px in (x * SMALLER..((x + 1) * SMALLER).min(self.width)).step_by(2) {
                        let at = ((py * self.width + px) * 4) as usize;
                        for (sum, value) in sum.iter_mut().zip(&self.pixels[at..at + 3]) {
                            *sum += u32::from(*value);
                        }
                        count += 1;
                    }
                }
                for (channel, sum) in sum.iter().enumerate() {
                    small[((y * width + x) * 3) as usize + channel] = *sum as f32 / count.max(1) as f32;
                }
            }
        }
        for _ in 0..2 {
            small = blur(&small, width as usize, height as usize, true);
            small = blur(&small, width as usize, height as usize, false);
        }
        let pixels = small
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0].round() as u8, c[1].round() as u8, c[2].round() as u8, 255])
            .collect();
        Picture { width, height, pixels }
    }
}

/// The average of five neighbours in one direction.
fn blur(from: &[f32], width: usize, height: usize, sideways: bool) -> Vec<f32> {
    let mut to = vec![0.0; from.len()];
    for y in 0..height {
        for x in 0..width {
            for channel in 0..3 {
                let near = |step: usize| {
                    let (x, y) = if sideways {
                        ((x + step).saturating_sub(2).min(width - 1), y)
                    } else {
                        (x, (y + step).saturating_sub(2).min(height - 1))
                    };
                    from[(y * width + x) * 3 + channel]
                };
                to[(y * width + x) * 3 + channel] = (0..5).map(near).sum::<f32>() / 5.0;
            }
        }
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Scene {
        let mut layers = [const { Vec::new() }; LIGHTS].map(|_: Vec<u8>| vec![0; 4]);
        layers[0] = vec![0, 255, 128, 0];
        layers[1] = vec![0, 0, 128, 0];
        Scene { width: 4, height: 1, base: vec![0, 0, 0, 0, 0, 0, 100, 100, 100, 255, 255, 255], layers }
    }

    #[test]
    fn mixes_as_the_mockups_do() {
        let (a, b) = (Rgb(255, 90, 31), Rgb(255, 138, 43));
        let picture = small().draw([a, b, Rgb::DARK, Rgb::DARK, Rgb::DARK, Rgb::DARK]);
        let screen = |base: f64, lights: &[(f64, u8)]| {
            255.0 * (1.0 - lights.iter().fold(1.0 - base / 255.0, |d, (l, c)| d * (1.0 - l / 255.0 * f64::from(*c) / 255.0)))
        };
        let wanted = [
            [0.0; 3],
            a.channels().map(|c| screen(0.0, &[(255.0, c)])),
            [0, 1, 2].map(|i| screen(100.0, &[(128.0, a.channels()[i]), (128.0, b.channels()[i])])),
            [255.0; 3],
        ];
        for (pixel, wanted) in picture.pixels.as_chunks::<4>().0.iter().zip(wanted) {
            for (got, wanted) in pixel.iter().zip(wanted) {
                assert!((f64::from(*got) - wanted).abs() <= 1.6, "{:?}", picture.pixels);
            }
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn lights_off_leaves_the_photo() {
        let scene = Scene::night().unwrap();
        let dark = scene.draw([Rgb::DARK; LIGHTS]);
        let worst = dark
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(scene.base.as_chunks::<3>().0.iter())
            .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max());
        assert!(worst.max().flatten() <= Some(1));
        let glass = dark.frosted();
        assert_eq!(glass.pixels.len() as u32, glass.width * glass.height * 4);
    }

    #[test]
    fn colours_are_read_and_mixed() {
        assert_eq!(Rgb::parse("#FF5A1F"), Some(Rgb(255, 90, 31)));
        for bad in ["", "FF5A1F", "#FF5A1", "#GG0000", "#+FF5A1", "#ééé"] {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
        assert_eq!(Rgb(0, 100, 200).towards(Rgb(100, 100, 0), 0.5), Rgb(50, 100, 100));
    }
}
