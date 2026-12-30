//! The effects themselves. Each light's colour depends on where it sits in the case, not on its number, so a wave travels
//! from the graphics card through the RAM to the fans.

use std::collections::BTreeSet;
use std::f64::consts::PI;

use cs_model::{DeviceId, PartKind, Rgb};

use crate::BadSetting;
use crate::effect::Effect;
use crate::math::{BLACK, Noise, WHITE, bump, dim, frac, mix, unit, within};
use crate::palette::{BuiltIn, Palette};

/// Where a light sits: 0,0 is the top left of the case and 1,1 the bottom right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub(crate) fn middle_distance(self) -> f64 {
        ((self.x - 0.5).powi(2) + (self.y - 0.5).powi(2)).sqrt()
    }
}

/// What the user picks: an effect, a colour, how fast and how bright.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub effect: Effect,
    /// Used by the effects with one colour. The others take theirs from the palette.
    pub color: Rgb,
    /// 0 stands still, 1 is normal, 2 is twice as fast.
    pub speed: f64,
    /// 0 to 1.
    pub brightness: f64,
}

impl Look {
    pub fn new(effect: Effect, color: Rgb) -> Self {
        Self { effect, color, speed: 1.0, brightness: 1.0 }
    }
}

/// The finer settings of an effect.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    pub palette: Palette,
    /// Which way it travels, in degrees: 0 is left to right, 90 is top to bottom.
    pub angle: f64,
    /// 0.1 to 8. A higher number makes the pattern smaller.
    pub scale: f64,
    /// 0 to 1, on top of the brightness.
    pub intensity: f64,
    pub comets: u8,
    /// 0.02 to 1.
    pub tail: f64,
    /// The heartbeat goes faster when the processor is busy.
    pub beat_with_cpu: bool,
    /// Another number gives other flames, drops and stars. 0 gives the ones of the C# app.
    pub seed: u32,
    /// Devices that stay dark.
    pub off: BTreeSet<DeviceId>,
}

impl Tuning {
    pub fn new(palette: impl Into<Palette>) -> Self {
        Self {
            palette: palette.into(),
            angle: 90.0,
            scale: 1.0,
            intensity: 1.0,
            comets: 1,
            tail: 0.25,
            beat_with_cpu: false,
            seed: 0,
            off: BTreeSet::new(),
        }
    }

    /// What an effect uses until the user changes something.
    pub fn for_effect(effect: Effect) -> Self {
        Self::new(BuiltIn::for_effect(effect))
    }

    pub fn check(&self) -> Result<(), BadSetting> {
        if !within(self.angle, 0.0, 360.0) {
            return Err(BadSetting::Angle);
        }
        if !within(self.scale, 0.1, 8.0) {
            return Err(BadSetting::Scale);
        }
        if !within(self.intensity, 0.0, 1.0) {
            return Err(BadSetting::Intensity);
        }
        if !(1..=8).contains(&self.comets) {
            return Err(BadSetting::Comets);
        }
        if !within(self.tail, 0.02, 1.0) {
            return Err(BadSetting::Tail);
        }
        Ok(())
    }
}

/// The lights to colour.
#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    /// Only compared with [`Tuning::off`].
    pub device: Option<&'a DeviceId>,
    /// Decides which load or temperature it shows: memory shows the processor, a graphics card shows itself.
    pub kind: PartKind,
    pub leds: &'a [Point],
}

/// What the PC is doing, for the effects that follow it.
#[derive(Debug, Clone, PartialEq)]
pub struct Inputs {
    /// Percent.
    pub cpu_load: f64,
    pub gpu_load: f64,
    pub ram_use: f64,
    /// °C. Use `f64::NAN` for a missing reading: it shows as hot, never as cool.
    pub cpu_temp: f64,
    pub gpu_temp: f64,
    /// How loud each tone is, low to high, 0 to 1. Empty is silence.
    pub audio: Vec<f64>,
    pub beat: f64,
    /// `None` takes the colour of the part to its left.
    pub screen_left: Option<Rgb>,
    pub screen_middle: Option<Rgb>,
    pub screen_right: Option<Rgb>,
}

impl Default for Inputs {
    fn default() -> Self {
        Self {
            cpu_load: 0.0,
            gpu_load: 0.0,
            ram_use: 0.0,
            cpu_temp: 40.0,
            gpu_temp: 40.0,
            audio: vec![],
            beat: 0.0,
            screen_left: None,
            screen_middle: None,
            screen_right: None,
        }
    }
}

/// How fast a look moves right now: its own speed, and for a heartbeat that follows the processor also the load.
/// Give this to a [`PhaseClock`](crate::PhaseClock).
pub fn pace(look: &Look, tuning: &Tuning, inputs: &Inputs) -> f64 {
    if look.effect == Effect::Heartbeat && tuning.beat_with_cpu {
        look.speed * (0.8 + unit(inputs.cpu_load / 100.0) * 1.6)
    } else {
        look.speed
    }
}

/// One frame, `seconds` after the start, as if the speed had always been what it is now.
///
/// Fine for a picture or a preview. For lights that keep running use [`render_at`] with a
/// [`PhaseClock`](crate::PhaseClock), or every change of speed makes the effect jump.
pub fn render(look: &Look, tuning: &Tuning, seconds: f64, part: &Part, inputs: &Inputs) -> Result<Vec<Rgb>, BadSetting> {
    render_at(look, tuning, seconds * pace(look, tuning, inputs), part, inputs)
}

/// One frame, with the time already counted at the look's own speed.
pub fn render_at(look: &Look, tuning: &Tuning, time: f64, part: &Part, inputs: &Inputs) -> Result<Vec<Rgb>, BadSetting> {
    tuning.check()?;
    if !within(look.speed, 0.0, 2.0) {
        return Err(BadSetting::Speed);
    }
    if !within(look.brightness, 0.0, 1.0) {
        return Err(BadSetting::Brightness);
    }
    if !time.is_finite() {
        return Err(BadSetting::Time);
    }
    if part.device.is_some_and(|d| tuning.off.contains(d)) {
        return Ok(vec![BLACK; part.leds.len()]);
    }
    let frame = Frame::new(look, tuning, time, part, inputs);
    let brightness = look.brightness * tuning.intensity;
    Ok(part.leds.iter().map(|led| dim(frame.color(*led), brightness)).collect())
}

struct Frame<'a> {
    look: &'a Look,
    tuning: &'a Tuning,
    time: f64,
    kind: PartKind,
    inputs: &'a Inputs,
    noise: Noise,
    /// How far a light is along the effect's direction, for one step right and one step down.
    direction: (f64, f64),
    /// Where a load meter starts and ends.
    meter: (f64, f64),
}

impl<'a> Frame<'a> {
    fn new(look: &'a Look, tuning: &'a Tuning, time: f64, part: &Part, inputs: &'a Inputs) -> Self {
        let angle = tuning.angle * PI / 180.0;
        let along = |p: &Point| if part.kind == PartKind::Memory { p.y } else { p.x };
        let meter =
            part.leds.iter().map(along).fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), v| (min.min(v), max.max(v)));
        Self {
            look,
            tuning,
            time,
            kind: part.kind,
            inputs,
            noise: Noise::new(tuning.seed),
            direction: (angle.cos(), angle.sin()),
            meter,
        }
    }

    fn path(&self, at: Point) -> f64 {
        (at.x * self.direction.0 + at.y * self.direction.1) * self.tuning.scale
    }

    /// Slowly drifting clouds, 0 to 1.
    fn clouds(&self, at: Point) -> f64 {
        let scale = self.tuning.scale;
        self.noise.smooth(at.x * scale * 3.0 + self.time * 0.25, at.y * scale * 3.0 - self.time * 0.4)
    }

    fn color(&self, at: Point) -> Rgb {
        let (t, color, palette) = (self.time, self.look.color, &self.tuning.palette);
        let (x, y) = (at.x * self.tuning.scale, at.y * self.tuning.scale);
        match self.look.effect {
            Effect::Off | Effect::Custom => BLACK,
            Effect::Static => color,
            // LEDs are linear but eyes are not: squaring the wave makes the fade look even instead of snapping near
            // black, and a faint floor keeps the case from blinking fully off between breaths.
            Effect::Breathing => dim(color, 0.04 + 0.96 * ((1.0 - (t * PI).cos()) / 2.0).powi(2)),
            Effect::Strobing => {
                if frac(t * 2.0) < 0.5 {
                    color
                } else {
                    BLACK
                }
            }
            Effect::Heartbeat => {
                let phase = frac(t);
                let beat = bump((phase - 0.12) / 0.045) + 0.65 * bump((phase - 0.32) / 0.065);
                // Below a few percent a colour loses its hue (orange becomes a dull red), so the end snaps to black.
                if beat < 0.04 { BLACK } else { dim(color, beat) }
            }
            Effect::ColorCycle => palette.sample_loop(t / 8.0),
            Effect::RainbowWave => palette.sample_loop(self.path(at) - t / 5.0),
            Effect::Comet => {
                // A white-hot head, a palette tail that fades out, and a dim trail so the case never goes black.
                let path = self.path(at);
                let behind = frac(t * 0.3 - path * f64::from(self.tuning.comets));
                let tail = (1.0 - behind / self.tuning.tail).max(0.0).powi(2);
                mix(dim(palette.sample_loop(path), 0.08 + 0.92 * tail), WHITE, (-behind * 60.0).exp() * 0.6)
            }
            Effect::Scanner => {
                // It slows down at each end like a real scanner, with a soft beam over a faint glow.
                let sweep = 1.0 - (frac(t / 3.0) * 2.0 - 1.0).abs();
                let head = sweep * sweep * (3.0 - 2.0 * sweep);
                // A light exactly on the edge would count as the start of the next round, and light up while the beam
                // is at the other end. A hair inside the case it stays on its own side.
                let hair = 1e-9;
                let inside = Point { x: at.x.clamp(hair, 1.0 - hair), y: at.y.clamp(hair, 1.0 - hair) };
                dim(palette.sample(head), 0.06 + 0.94 * bump((frac(self.path(inside)) - head) * 7.0))
            }
            Effect::Plasma => {
                let waves = (x * 8.0 + t).sin() + (y * 7.0 - t * 0.7).sin() + ((x + y) * 6.0 + t * 0.4).sin();
                palette.sample((waves + 3.0) / 6.0)
            }
            Effect::Aurora => {
                let ribbon = (y * 9.0 + self.noise.smooth(x * 2.0, t * 0.12) * 5.0 + t * 0.3).sin();
                dim(palette.sample(self.clouds(at)), 0.25 + 0.75 * ((ribbon + 1.0) / 2.0).powi(2))
            }
            Effect::Fire => {
                // Counted from the bottom of the case, so the flames are hottest there and rise.
                let height = 1.0 - at.y;
                let flame = self.clouds(Point { x: at.x, y: height });
                dim(palette.sample((1.0 - height) * 0.35 + flame * 0.75), 0.5 + flame * 0.5)
            }
            Effect::OceanRipple => {
                palette.sample(((at.middle_distance() * 22.0 * self.tuning.scale - t * 2.0).sin() + 1.0) / 2.0)
            }
            Effect::Rain => {
                let column = (at.x * 16.0).floor();
                let drop = frac(y * 1.5 - t * 0.65 + self.noise.dot(column, 3.0));
                dim(palette.sample(drop), 0.05 + 0.95 * drop.powi(6))
            }
            Effect::Candle => {
                let tone = 0.55 + 0.25 * self.noise.smooth(0.0, t * 2.0);
                dim(palette.sample(tone), 0.7 + 0.3 * self.noise.smooth(4.0, t * 5.0))
            }
            Effect::StarryNight => {
                let own_time = t * 1.7 + self.noise.dot(at.x * 97.0, at.y * 101.0) * 15.0;
                mix(dim(color, 0.08), palette.sample(self.clouds(at)), own_time.sin().max(0.0).powi(16))
            }
            Effect::Smart => {
                let temp = if self.kind == PartKind::GraphicsCard { self.inputs.gpu_temp } else { self.inputs.cpu_temp };
                let heat = if temp.is_finite() { (temp - 40.0) / 45.0 } else { 1.0 };
                let tone = mix(Rgb { r: 0, g: 128, b: 255 }, Rgb { r: 255, g: 32, b: 0 }, heat);
                dim(tone, 0.85 + 0.15 * (t + self.path(at) * 4.0).sin())
            }
            Effect::LoadMeters => self.meter(at),
            Effect::Music => {
                let bands = &self.inputs.audio;
                let band = ((unit(at.x) * bands.len() as f64) as usize).min(bands.len().saturating_sub(1));
                let loud = bands.get(band).copied().unwrap_or(0.0);
                let height = 1.0 - at.y;
                mix(dim(palette.sample(height), (loud - height) * 12.0), WHITE, unit(self.inputs.beat) * 0.4)
            }
            Effect::Adaptive => {
                let left = self.inputs.screen_left.unwrap_or(BLACK);
                let middle = self.inputs.screen_middle.unwrap_or(left);
                let right = self.inputs.screen_right.unwrap_or(middle);
                if at.x <= 0.5 { mix(left, middle, at.x * 2.0) } else { mix(middle, right, (at.x - 0.5) * 2.0) }
            }
        }
    }

    /// A bar from green to red with a bright tip. Memory sticks stand up, so theirs fills from the bottom.
    fn meter(&self, at: Point) -> Rgb {
        let load = unit(match self.kind {
            PartKind::Memory => self.inputs.cpu_load / 100.0,
            PartKind::GraphicsCard => self.inputs.gpu_load / 100.0,
            _ => self.inputs.ram_use / 100.0,
        });
        let (min, max) = self.meter;
        let level = if max - min < 0.00001 {
            0.5
        } else if self.kind == PartKind::Memory {
            (max - at.y) / (max - min)
        } else {
            (at.x - min) / (max - min)
        };
        let bar = dim(meter_color(level), (load - level) * 24.0 + 0.5);
        mix(bar, Rgb { r: 255, g: 255, b: 220 }, bump((level - load) * 45.0))
    }
}

fn meter_color(level: f64) -> Rgb {
    const GREEN: Rgb = Rgb { r: 30, g: 220, b: 90 };
    const AMBER: Rgb = Rgb { r: 255, g: 170, b: 20 };
    const RED: Rgb = Rgb { r: 255, g: 25, b: 25 };
    if level < 0.65 { mix(GREEN, AMBER, level / 0.65) } else { mix(AMBER, RED, (level - 0.65) / 0.35) }
}

/// Load readings come once a second. This glides between them, so a load bar moves at every frame.
#[derive(Debug, Clone, Default)]
pub struct Smoother {
    loads: [f64; 3],
    last: f64,
}

impl Smoother {
    pub fn new() -> Self {
        Self::default()
    }

    /// `latest` with its three loads smoothed. Everything else passes through.
    pub fn sample(&mut self, latest: &Inputs, seconds: f64) -> Inputs {
        let blend = 1.0 - (-(seconds - self.last).max(0.0) / 0.3).exp();
        self.last = seconds;
        for (load, target) in self.loads.iter_mut().zip([latest.cpu_load, latest.gpu_load, latest.ram_use]) {
            *load += (if target.is_finite() { target } else { 0.0 } - *load) * blend;
        }
        let [cpu_load, gpu_load, ram_use] = self.loads;
        Inputs { cpu_load, gpu_load, ram_use, ..latest.clone() }
    }
}

#[cfg(test)]
mod tests;
