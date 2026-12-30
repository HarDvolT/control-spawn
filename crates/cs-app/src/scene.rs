//! The picture of the PC: a dark photo, and one grey layer for each group of lights that takes any colour.
//!
//! `out = 1 - (1 - base) * (1 - layer * colour)`, on the stored values, as in the approved mockups.

use std::io;

use image::{GrayImage, RgbImage};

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

    /// A clear colour from the wheel, 0 to 1.
    pub fn from_hue(hue: f64) -> Self {
        let wheel = |shift: f64| {
            let k = (shift + hue.rem_euclid(1.0) * 6.0) % 6.0;
            (255.0 * (1.0 - 0.9 * k.min(4.0 - k).clamp(0.0, 1.0))).round() as u8
        };
        Self(wheel(5.0), wheel(3.0), wheel(1.0))
    }

    /// Its place on the wheel. Greys have none and get 0.
    pub fn hue(self) -> f64 {
        let [r, g, b] = self.channels().map(f64::from);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        if most == least {
            return 0.0;
        }
        let sixth = match most {
            m if m == r => (g - b) / (most - least),
            m if m == g => (b - r) / (most - least) + 2.0,
            _ => (r - g) / (most - least) + 4.0,
        };
        (sixth / 6.0).rem_euclid(1.0)
    }

    /// `#RRGGBB`, as the service writes it.
    pub fn code(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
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

/// The pictures have 1440 by 1040 points and three pixels for every two of them.
pub const SIZE: [i32; 2] = [1440, 1040];
pub const SCALE: (i32, i32) = (3, 2);

pub struct Scene {
    pub width: u32,
    pub height: u32,
    base: Vec<u8>,
    layers: Vec<Layer>,
}

/// Where one light falls. It covers only a part of the picture.
pub struct Layer {
    /// Its place in the list of colours.
    light: usize,
    x: i32,
    y: i32,
    width: usize,
    grey: Vec<u8>,
}

impl Layer {
    pub fn new(light: usize, x: i32, y: i32, picture: &GrayImage) -> Self {
        Self { light, x, y, width: picture.width() as usize, grey: picture.as_raw().clone() }
    }

    /// Its values in one row of a picture `wide` pixels wide, and where they start.
    fn row(&self, y: usize, wide: usize) -> Option<(usize, &[u8])> {
        let y = usize::try_from(y as i32 - self.y).ok()?;
        let row = self.grey.get(y * self.width..(y + 1) * self.width)?;
        let (skip, start) = (usize::try_from(-self.x).unwrap_or(0), usize::try_from(self.x).unwrap_or(0));
        let row = row.get(skip..)?;
        Some((start, &row[..row.len().min(wide.checked_sub(start)?)]))
    }
}

/// Opens a picture that is part of the program.
pub fn open(bytes: &[u8]) -> io::Result<image::DynamicImage> {
    image::load_from_memory(bytes).map_err(io::Error::other)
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
    /// The PC alone, for Home and Lighting. Its lights are [`Light`]s.
    pub fn night() -> io::Result<Self> {
        let base = open(include_bytes!("../assets/night-base.jpg"))?.into_rgb8();
        let pictures: [&[u8]; LIGHTS] = [
            include_bytes!("../assets/night-case.jpg"),
            include_bytes!("../assets/night-rad.jpg"),
            include_bytes!("../assets/night-pump.jpg"),
            include_bytes!("../assets/night-ram.jpg"),
            include_bytes!("../assets/night-gpu.jpg"),
            include_bytes!("../assets/night-board.jpg"),
        ];
        let layer = |(light, bytes)| {
            let picture = open(bytes)?.into_luma8();
            if picture.dimensions() == base.dimensions() {
                Ok(Layer::new(light, 0, 0, &picture))
            } else {
                Err(io::Error::other("a layer has another size"))
            }
        };
        let layers = pictures.into_iter().enumerate().map(layer).collect::<io::Result<_>>()?;
        Ok(Self::new(base, layers))
    }

    pub fn new(base: RgbImage, layers: Vec<Layer>) -> Self {
        Self { width: base.width(), height: base.height(), base: base.into_raw(), layers }
    }

    /// A light without a colour stays off.
    pub fn draw(&self, colours: &[Rgb]) -> Picture {
        // How much darkness each light leaves, for every brightness of the layer: 256 is all of it.
        let lit: Vec<(&Layer, [[u32; 3]; 256])> = self
            .layers
            .iter()
            .filter_map(|layer| Some((layer, *colours.get(layer.light).filter(|c| **c != Rgb::DARK)?)))
            .map(|(layer, colour)| {
                let left = |l: u32, c: u8| 256 - (l * u32::from(c) * 256 + 32_512) / 65_025;
                (layer, std::array::from_fn(|l| colour.channels().map(|c| left(l as u32, c))))
            })
            .collect();
        let width = self.width as usize;
        let mut pixels = vec![255_u8; width * self.height as usize * 4];
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let rows = (self.height as usize).div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (part, out) in pixels.chunks_mut(rows * width * 4).enumerate() {
                let lit = &lit;
                scope.spawn(move || {
                    let mut dark = vec![[0_u32; 3]; width];
                    for (row, out) in out.chunks_mut(width * 4).enumerate() {
                        let y = part * rows + row;
                        let base = &self.base[y * width * 3..(y + 1) * width * 3];
                        for (dark, base) in dark.iter_mut().zip(base.as_chunks::<3>().0) {
                            // 8 more bits, so the roundings don't add up.
                            *dark = base.map(|b| (255 - u32::from(b)) << 8);
                        }
                        for (layer, left) in lit {
                            let Some((start, grey)) = layer.row(y, width) else { continue };
                            for (dark, grey) in dark[start..].iter_mut().zip(grey) {
                                let left = &left[usize::from(*grey)];
                                for (dark, left) in dark.iter_mut().zip(left) {
                                    *dark = (*dark * left) >> 8;
                                }
                            }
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

    /// Four pixels. The second light starts one to the left of the picture.
    fn small() -> Scene {
        let layer = |light, x, grey: &[u8]| Layer { light, x, y: 0, width: grey.len(), grey: grey.to_vec() };
        let base = vec![0, 0, 0, 0, 0, 0, 100, 100, 100, 255, 255, 255];
        let layers = vec![layer(0, 0, &[0, 255, 128, 0, 9]), layer(1, -1, &[255, 0, 0, 128]), layer(2, 5, &[255])];
        Scene { width: 4, height: 1, base, layers }
    }

    #[test]
    fn mixes_as_the_mockups_do() {
        let (a, b) = (Rgb(255, 90, 31), Rgb(255, 138, 43));
        let picture = small().draw(&[a, b, a]);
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
        let dark = scene.draw(&[]);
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
    fn the_wheel_goes_round() {
        assert_eq!([0.0, 1.0 / 3.0, 2.0 / 3.0].map(Rgb::from_hue), [Rgb(255, 25, 25), Rgb(25, 255, 25), Rgb(25, 25, 255)]);
        for step in 0..50 {
            let hue = f64::from(step) / 50.0;
            assert!((Rgb::from_hue(hue).hue() - hue).abs() < 0.01, "{hue}");
        }
        assert_eq!((Rgb(9, 9, 9).hue(), Rgb(255, 90, 31).code().as_str()), (0.0, "#FF5A1F"));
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
