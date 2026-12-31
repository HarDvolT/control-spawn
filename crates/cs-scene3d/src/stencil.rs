//! Where each light falls. A rendered mask and a mark on a photo both become a [`Stencil`], so they are lit the same way.

use std::f32::consts::TAU;
use std::io::Cursor;

use cs_scene_file::{Format, Layer, MAX_SIDE, Mark, Picture, Role, Shape};
use image::imageops::{FilterType, resize};
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader, Limits, Luma};

use crate::Error;

/// Pixels of all stencils of one picture together. A pixel costs up to 3 bytes, and each is visited on every redraw.
const MAX_LIT: u64 = 40_000_000;
/// Room for a 4096 by 4096 picture with 16 bits a channel.
const MAX_DECODE: u64 = 256 << 20;
/// How bright the glow is right beside a mark, against 1 on the mark.
const GLOW: f32 = 0.45;

pub(crate) struct Stencil {
    pub role: Role,
    /// The box that holds everything this light reaches, inside the picture.
    pub x: usize,
    pub y: usize,
    pub width: usize,
    /// How much of the light falls on each pixel of the box, row by row.
    pub cover: Vec<u8>,
    /// Empty, or for each pixel: 0 for no single light, else the light's number plus 1.
    pub leds: Vec<u16>,
}

/// Left, top, right, bottom. The last two are outside.
type Box4 = [u32; 4];

/// The limits of what the whole picture may light.
#[derive(Default)]
struct Budget(u64);

impl Budget {
    fn take(&mut self, [left, top, right, bottom]: Box4) -> Result<(), Error> {
        self.0 += u64::from(right - left) * u64::from(bottom - top);
        if self.0 > MAX_LIT { Err(Error::TooMuch) } else { Ok(()) }
    }
}

pub(crate) fn decode(picture: &Picture) -> Option<DynamicImage> {
    let format = match picture.format {
        Format::Png => ImageFormat::Png,
        Format::Jpeg => ImageFormat::Jpeg,
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE);
    let mut reader = ImageReader::with_format(Cursor::new(&picture.bytes), format);
    reader.limits(limits);
    reader.decode().ok()
}

/// The layers of a drawn case. `open` decodes one picture by its name.
pub(crate) fn from_layers(
    layers: &[Layer],
    [width, height]: [u32; 2],
    open: impl Fn(&str) -> Result<DynamicImage, Error>,
) -> Result<Vec<Stencil>, Error> {
    let mut budget = Budget::default();
    let mut out = Vec::new();
    for layer in layers {
        // A see-through pixel lets no light fall, whatever colour it hides.
        let with_alpha = open(&layer.mask)?.into_luma_alpha8();
        let mask = GrayImage::from_fn(with_alpha.width(), with_alpha.height(), |x, y| {
            let [light, alpha] = with_alpha.get_pixel(x, y).0;
            Luma([((u16::from(light) * u16::from(alpha) + 127) / 255) as u8])
        });
        let mask = fit_to(mask, width, height, FilterType::Triangle);
        let Some(area) = lit_box(&mask) else { continue };
        budget.take(area)?;
        let map = match &layer.leds {
            Some(name) => {
                // The red value as it is: turning colour into grey could round a light's number to its neighbour.
                let rgb = open(name)?.into_rgb8();
                let numbers = GrayImage::from_fn(rgb.width(), rgb.height(), |x, y| Luma([rgb.get_pixel(x, y).0[0]]));
                // Never blended: a value between two numbers would be a third light.
                Some(fit_to(numbers, width, height, FilterType::Nearest))
            }
            None => None,
        };
        out.push(Stencil::new(layer.follows, area, |x, y| {
            (mask.get_pixel(x, y).0[0], map.as_ref().map(|m| u16::from(m.get_pixel(x, y).0[0])))
        }));
    }
    Ok(out)
}

fn fit_to(picture: GrayImage, width: u32, height: u32, filter: FilterType) -> GrayImage {
    if picture.dimensions() == (width, height) { picture } else { resize(&picture, width, height, filter) }
}

fn lit_box(mask: &GrayImage) -> Option<Box4> {
    mask.enumerate_pixels().filter(|(_, _, p)| p.0[0] > 0).fold(None, |found, (x, y, _)| {
        let [left, top, right, bottom] = found.unwrap_or([x, y, x + 1, y + 1]);
        Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)])
    })
}

impl Stencil {
    /// `pixel` gives the cover and, if the stencil tells lights apart, the light of one pixel of the picture.
    fn new(role: Role, [left, top, right, bottom]: Box4, pixel: impl Fn(u32, u32) -> (u8, Option<u16>)) -> Stencil {
        let pixels = (right - left) as usize * (bottom - top) as usize;
        let (mut cover, mut leds) = (Vec::with_capacity(pixels), Vec::new());
        for y in top..bottom {
            for x in left..right {
                let (much, led) = pixel(x, y);
                cover.push(much);
                leds.extend(led);
            }
        }
        Stencil { role, x: left as usize, y: top as usize, width: (right - left) as usize, cover, leds }
    }
}

/// A mark in pixels.
struct Drawing {
    shape: Shape,
    centre: [f32; 2],
    /// Half the width and half the height, before turning.
    half: [f32; 2],
    /// Cosine and sine of the turn, clockwise as seen.
    turn: [f32; 2],
    /// Half the thickness of a ring's line.
    line: f32,
    /// How far the glow goes.
    reach: f32,
    leds: Option<u16>,
    first: u16,
}

impl Drawing {
    /// None for numbers that give no place. A checked scene has none of those.
    fn new(mark: &Mark, [width, height]: [u32; 2]) -> Option<Drawing> {
        let numbers = [mark.at[0], mark.at[1], mark.size[0], mark.size[1]];
        if !numbers.iter().all(|n| n.is_finite()) || mark.size.iter().any(|s| *s <= 0.0) {
            return None;
        }
        let (width, height) = (width as f32, height as f32);
        let half = |share: f32, side: f32| (share.min(1.0) * side / 2.0).max(0.5);
        let half = [half(mark.size[0], width), half(mark.size[1], height)];
        let narrow = half[0].min(half[1]);
        let line = (narrow * 0.12).max(0.75);
        let glow = match mark.shape {
            Shape::Ring => line * 3.0,
            Shape::Strip => narrow * 1.5,
        };
        let degrees = if mark.turn.is_finite() { mark.turn % 360.0 } else { 0.0 };
        let (sin, cos) = degrees.to_radians().sin_cos();
        Some(Drawing {
            shape: mark.shape,
            centre: [mark.at[0].clamp(0.0, 1.0) * width, mark.at[1].clamp(0.0, 1.0) * height],
            half,
            turn: [cos, sin],
            line,
            // A large mark doesn't light up the whole picture.
            reach: glow.min(width.max(height) * 0.03).max(1.0),
            leds: mark.leds.filter(|n| *n > 0),
            first: mark.first,
        })
    }

    fn area(&self, size: [u32; 2]) -> Box4 {
        let ([a, b], [cos, sin]) = (self.half, self.turn);
        let extent = [a * cos.abs() + b * sin.abs(), a * sin.abs() + b * cos.abs()];
        let ends = |axis: usize| {
            let far = extent[axis] + self.reach + 1.0;
            let side = size[axis] as f32;
            let from = (self.centre[axis] - far).floor().clamp(0.0, side) as u32;
            (from, (self.centre[axis] + far).ceil().clamp(0.0, side) as u32)
        };
        let ((left, right), (top, bottom)) = (ends(0), ends(1));
        [left, top, right.max(left), bottom.max(top)]
    }

    /// The cover and the light at the middle of one pixel.
    fn pixel(&self, x: u32, y: u32) -> (u8, Option<u16>) {
        let (dx, dy) = (x as f32 + 0.5 - self.centre[0], y as f32 + 0.5 - self.centre[1]);
        let [cos, sin] = self.turn;
        // The same point as the mark sees it before it was turned.
        let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
        let [a, b] = self.half;
        // How far outside the mark the point is. Below 0 is on it.
        let outside = match self.shape {
            Shape::Ring => {
                // The middle of the line. The mark's size is the ring's outer edge.
                let (a, b) = ((a - self.line).max(0.25), (b - self.line).max(0.25));
                let radius = (u / a).hypot(v / b);
                let slope = (u / (a * a)).hypot(v / (b * b));
                // Near enough for an ellipse, and exact for a circle.
                let away = if slope > 1e-6 { (radius - 1.0).abs() * radius / slope } else { a.min(b) };
                away - self.line
            }
            Shape::Strip => {
                let (qu, qv) = (u.abs() - a, v.abs() - b);
                qu.max(0.0).hypot(qv.max(0.0)) + qu.max(qv).min(0.0)
            }
        };
        let solid = (0.5 - outside).clamp(0.0, 1.0);
        let near = (1.0 - outside.max(0.0) / self.reach).max(0.0);
        let cover = solid + (1.0 - solid) * GLOW * near * near;
        let led = self.leds.map(|count| {
            // 0 to 1 round a ring from the top, clockwise, or along a strip's longer side from the top or left.
            let along = match self.shape {
                Shape::Ring => ((u / a).atan2(-v / b) / TAU).rem_euclid(1.0),
                Shape::Strip if b >= a => (v + b) / (2.0 * b),
                Shape::Strip => (u + a) / (2.0 * a),
            };
            // A float that is below 0 or not a number becomes 0.
            let step = ((along * f32::from(count)) as u16).min(count - 1);
            self.first.saturating_add(step).saturating_add(1)
        });
        ((cover * 255.0).round() as u8, led)
    }
}

/// The marks of a photo, drawn for a picture of this size.
pub(crate) fn from_marks(marks: &[Mark], size: [u32; 2]) -> Result<Vec<Stencil>, Error> {
    let mut budget = Budget::default();
    let mut drawings = Vec::new();
    // Every box is counted before any is filled, so too much is refused at once.
    for mark in marks {
        let Some(drawing) = Drawing::new(mark, size) else { continue };
        let area = drawing.area(size);
        budget.take(area)?;
        drawings.push((mark.follows, area, drawing));
    }
    Ok(drawings.into_iter().map(|(role, area, drawing)| Stencil::new(role, area, |x, y| drawing.pixel(x, y))).collect())
}
