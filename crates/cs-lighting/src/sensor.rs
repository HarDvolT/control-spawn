//! Lights that show one reading, such as the temperature of the graphics card.

use std::collections::HashMap;
use std::f64::consts::PI;

use cs_model::Rgb;

use crate::BadSetting;
use crate::clock::Phase;
use crate::math::{BLACK, WHITE, dim, within};
use crate::palette::{Palette, Stop};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SensorStyle {
    /// The whole part takes the colour of the reading.
    Gradient,
    /// The part fills up, with a white tip.
    FillBar,
    /// It breathes faster as the reading rises.
    BreathingSpeed,
    /// The last colour of the palette, brighter as the reading rises.
    Brightness,
    /// The first colour below the middle of the range, the last colour above it.
    Threshold,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorLook {
    /// The name of the reading. Another source starts afresh.
    pub source: String,
    pub min: f64,
    pub max: f64,
    pub style: SensorStyle,
    /// Has to start at 0 and end at 1.
    pub palette: Palette,
    /// Seconds, 0 to 5. 0 follows at once.
    pub smoothing: f64,
    /// From this reading on, the part pulses red.
    pub alert: Option<f64>,
    /// Uses the lowest and highest reading seen so far instead of `min` and `max`.
    pub learn_range: bool,
    /// How far a reading has to drop below the middle before [`SensorStyle::Threshold`] switches back.
    pub hysteresis: f64,
}

impl SensorLook {
    pub fn new(source: impl Into<String>, min: f64, max: f64) -> Self {
        Self {
            source: source.into(),
            min,
            max,
            style: SensorStyle::Gradient,
            palette: Self::default_palette(),
            smoothing: 0.5,
            alert: None,
            learn_range: false,
            hysteresis: 2.0,
        }
    }

    /// Blue, green, amber, red.
    pub fn default_palette() -> Palette {
        let stop = |at, r, g, b| Stop { at, color: Rgb { r, g, b } };
        let stops = vec![stop(0.0, 0, 128, 255), stop(0.33, 0, 208, 96), stop(0.67, 255, 176, 32), stop(1.0, 255, 32, 0)];
        Palette::new(stops).expect("four colours in order")
    }

    pub fn check(&self) -> Result<(), BadSetting> {
        // The difference of two huge numbers can be infinite.
        if !(self.min < self.max && (self.max - self.min).is_finite()) {
            return Err(BadSetting::Range);
        }
        if !within(self.smoothing, 0.0, 5.0) {
            return Err(BadSetting::Smoothing);
        }
        if !within(self.hysteresis, 0.0, f64::MAX) {
            return Err(BadSetting::Hysteresis);
        }
        if self.alert.is_some_and(|a| !a.is_finite()) {
            return Err(BadSetting::Alert);
        }
        if !self.palette.covers_everything() {
            return Err(BadSetting::SensorPalette);
        }
        Ok(())
    }
}

/// What the lights are showing, for the app to show as well.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SensorReading {
    /// After smoothing.
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// 0 at `min`, 1 at `max`.
    pub level: f64,
    pub alert: bool,
}

#[derive(Debug, Clone)]
struct Memory {
    source: String,
    learning: bool,
    value: Option<f64>,
    time: f64,
    seen: Option<(f64, f64)>,
    high: bool,
    breath: Option<Phase>,
}

/// Remembers each part's last reading, for smoothing, learning and breathing. Nothing is saved.
#[derive(Debug, Clone, Default)]
pub struct SensorLights(HashMap<String, Memory>);

impl SensorLights {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call this when a part no longer shows a reading, so a later one starts afresh.
    pub fn forget(&mut self, part: &str) {
        self.0.remove(part);
    }

    /// Takes a new reading. `None` when the sensor has nothing to say: the part then shows its normal effect.
    pub fn observe(
        &mut self,
        part: &str,
        look: &SensorLook,
        raw: Option<f64>,
        time: f64,
    ) -> Result<Option<SensorReading>, BadSetting> {
        look.check()?;
        if !time.is_finite() {
            return Err(BadSetting::Time);
        }
        Ok(self.update(part, look, raw, time).map(|(reading, _)| reading))
    }

    fn update(&mut self, part: &str, look: &SensorLook, raw: Option<f64>, time: f64) -> Option<(SensorReading, &mut Memory)> {
        let fresh = || Memory {
            source: look.source.clone(),
            learning: look.learn_range,
            value: None,
            time: 0.0,
            seen: None,
            high: false,
            breath: None,
        };
        let memory = self.0.entry(part.to_owned()).or_insert_with(fresh);
        if memory.source != look.source {
            *memory = fresh();
        }
        if memory.learning != look.learn_range {
            (memory.learning, memory.seen) = (look.learn_range, None);
        }
        let Some(raw) = raw.filter(|v| v.is_finite()) else {
            memory.value = None;
            return None;
        };
        let (mut min, mut max) = (look.min, look.max);
        if look.learn_range {
            let (low, high) = memory.seen.unwrap_or((raw, raw));
            (min, max) = (low.min(raw), high.max(raw));
            memory.seen = Some((min, max));
        }
        let value = match memory.value {
            Some(before) if look.smoothing > 0.0 => {
                before + (raw - before) * (1.0 - (-(time - memory.time).max(0.0) / look.smoothing).exp())
            }
            _ => raw,
        };
        (memory.value, memory.time) = (Some(value), time);
        let middle = (look.min + look.max) / 2.0;
        memory.high = if memory.high { value >= middle - look.hysteresis } else { value >= middle };
        let reading = SensorReading {
            value,
            min,
            max,
            level: if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.5 },
            // The raw reading: smoothing must not delay an alert.
            alert: look.alert.is_some_and(|a| raw >= a),
        };
        Some((reading, memory))
    }

    /// The colours of one part. `normal` is what it shows without a sensor, and comes back unchanged when the reading is
    /// missing.
    pub fn render(
        &mut self,
        part: &str,
        look: &SensorLook,
        raw: Option<f64>,
        time: f64,
        normal: &[Rgb],
        brightness: f64,
    ) -> Result<Vec<Rgb>, BadSetting> {
        look.check()?;
        if !time.is_finite() {
            return Err(BadSetting::Time);
        }
        if !within(brightness, 0.0, 1.0) {
            return Err(BadSetting::Brightness);
        }
        let Some((reading, memory)) = self.update(part, look, raw, time) else { return Ok(normal.to_vec()) };
        let (count, level) = (normal.len(), reading.level);
        let mut colors = if reading.alert {
            let red = 255.0 * (0.3 + 0.7 * (1.0 - (time * PI * 4.0).cos()) / 2.0);
            vec![Rgb { r: red.round_ties_even() as u8, g: 0, b: 0 }; count]
        } else {
            let color = look.palette.sample(level);
            let whole = match look.style {
                SensorStyle::Gradient | SensorStyle::FillBar => color,
                SensorStyle::BreathingSpeed => {
                    // The pace changes with every reading, so the breath has to carry on from where it was.
                    let speed = 0.3 + level * 3.0;
                    let breath = memory.breath.get_or_insert_with(|| Phase::start(time, speed)).advance(time, speed);
                    dim(color, (1.0 - (breath * PI).cos()) / 2.0)
                }
                SensorStyle::Brightness => dim(look.palette.sample(1.0), 0.05 + level * 0.95),
                SensorStyle::Threshold => look.palette.sample(if memory.high { 1.0 } else { 0.0 }),
            };
            vec![whole; count]
        };
        if look.style == SensorStyle::FillBar && !reading.alert {
            let filled = (level * count as f64).ceil() as usize;
            colors.iter_mut().skip(filled).for_each(|c| *c = BLACK);
            if let Some(tip) = filled.checked_sub(1).and_then(|i| colors.get_mut(i)) {
                *tip = WHITE;
            }
        }
        Ok(colors.into_iter().map(|c| dim(c, brightness)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: [Rgb; 4] = [Rgb { r: 10, g: 20, b: 30 }; 4];
    const RED: Rgb = rgb(255, 0, 0);
    const BLUE: Rgb = rgb(0, 0, 255);

    const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }
    fn look(style: SensorStyle) -> SensorLook {
        let palette = Palette::new(vec![Stop { at: 0.0, color: BLUE }, Stop { at: 1.0, color: RED }]).unwrap();
        SensorLook { style, palette, smoothing: 0.0, ..SensorLook::new("gpu.temperature", 0.0, 100.0) }
    }
    fn show(lights: &mut SensorLights, look: &SensorLook, raw: f64, time: f64) -> Vec<Rgb> {
        lights.render("gpu", look, Some(raw), time, &NORMAL, 1.0).unwrap()
    }
    fn observe(lights: &mut SensorLights, look: &SensorLook, raw: f64, time: f64) -> SensorReading {
        lights.observe("gpu", look, Some(raw), time).unwrap().unwrap()
    }

    #[test]
    fn gradient_blends_and_stops_at_the_ends() {
        for (value, expected) in [(-20.0, BLUE), (0.0, BLUE), (50.0, rgb(128, 0, 128)), (100.0, RED), (120.0, RED)] {
            assert_eq!(show(&mut SensorLights::new(), &look(SensorStyle::Gradient), value, 0.0), [expected; 4]);
        }
    }

    #[test]
    fn fill_bar_has_a_white_tip_and_dark_lights_above_it() {
        let (mut lights, look) = (SensorLights::new(), look(SensorStyle::FillBar));
        assert_eq!(show(&mut lights, &look, 50.0, 0.0), [rgb(128, 0, 128), WHITE, BLACK, BLACK]);
        assert_eq!(show(&mut lights, &look, 0.0, 1.0), [BLACK; 4]);
        assert_eq!(show(&mut lights, &look, 100.0, 2.0)[3], WHITE);
        assert_eq!(lights.render("none", &look, Some(50.0), 0.0, &[], 1.0), Ok(vec![]));
    }

    #[test]
    fn brightness_and_breathing_have_fixed_ends() {
        let mut lights = SensorLights::new();
        assert_eq!(show(&mut lights, &look(SensorStyle::Brightness), 0.0, 0.0)[0], rgb(13, 0, 0));
        assert_eq!(show(&mut lights, &look(SensorStyle::Brightness), 100.0, 0.0)[0], RED);
        assert_eq!(show(&mut lights, &look(SensorStyle::BreathingSpeed), 100.0, 0.0)[0], BLACK);
        assert_eq!(show(&mut lights, &look(SensorStyle::BreathingSpeed), 100.0, 1.0 / 3.3)[0], RED);
    }

    #[test]
    fn breathing_does_not_jump_when_the_reading_moves_a_little() {
        let (mut lights, look) = (SensorLights::new(), look(SensorStyle::BreathingSpeed));
        let mut before = show(&mut lights, &look, 50.0, 7200.0)[0];
        for frame in 1..600 {
            let reading = if frame % 20 < 10 { 50.0 } else { 51.0 };
            let now = show(&mut lights, &look, reading, 7200.0 + f64::from(frame) / 60.0)[0];
            // An even breath changes by about 6 a frame here.
            assert!(now.r.abs_diff(before.r) < 10, "jump at frame {frame}: {before} to {now}");
            before = now;
        }
    }

    #[test]
    fn threshold_switches_back_later_than_it_switched_on() {
        let mut lights = SensorLights::new();
        let look = SensorLook { hysteresis: 5.0, ..look(SensorStyle::Threshold) };
        for (time, (value, expected)) in [(49.0, BLUE), (50.0, RED), (46.0, RED), (44.0, BLUE)].into_iter().enumerate() {
            assert_eq!(show(&mut lights, &look, value, time as f64)[0], expected, "{value}");
        }
    }

    #[test]
    fn smoothing_follows_the_time_and_zero_is_at_once() {
        let mut lights = SensorLights::new();
        let slow = SensorLook { smoothing: 2.0, ..look(SensorStyle::Gradient) };
        observe(&mut lights, &slow, 0.0, 0.0);
        assert!((observe(&mut lights, &slow, 100.0, 1.0).value - 100.0 * (1.0 - (-0.5f64).exp())).abs() < 1e-8);
        assert!((observe(&mut lights, &slow, 100.0, 2.0).value - 100.0 * (1.0 - (-1f64).exp())).abs() < 1e-8);
        assert_eq!(observe(&mut lights, &look(SensorStyle::Gradient), 100.0, 3.0).value, 100.0);
    }

    #[test]
    fn learning_keeps_the_lowest_and_highest_until_the_source_changes() {
        let mut lights = SensorLights::new();
        let mut look = SensorLook { learn_range: true, ..look(SensorStyle::Gradient) };
        assert_eq!(observe(&mut lights, &look, 50.0, 0.0).level, 0.5);
        observe(&mut lights, &look, 30.0, 1.0);
        let reading = observe(&mut lights, &look, 80.0, 2.0);
        assert_eq!((reading.min, reading.max, reading.level), (30.0, 80.0, 1.0));
        look.source = "cpu.load".into();
        let reading = observe(&mut lights, &look, 60.0, 3.0);
        assert_eq!((reading.min, reading.max), (60.0, 60.0));
        lights.forget("gpu");
        assert_eq!(observe(&mut lights, &look, 70.0, 4.0).min, 70.0);
    }

    #[test]
    fn a_missing_reading_leaves_the_normal_effect() {
        let look = SensorLook { alert: Some(10.0), ..look(SensorStyle::Gradient) };
        for missing in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            let mut lights = SensorLights::new();
            assert_eq!(lights.render("gpu", &look, missing, 0.0, &NORMAL, 0.5).unwrap(), NORMAL);
            assert_eq!(lights.observe("gpu", &look, missing, 1.0), Ok(None));
        }
    }

    #[test]
    fn an_alert_uses_the_raw_reading_and_beats_the_style() {
        let mut lights = SensorLights::new();
        let look = SensorLook { smoothing: 5.0, alert: Some(95.0), ..look(SensorStyle::FillBar) };
        observe(&mut lights, &look, 0.0, 0.0);
        for color in show(&mut lights, &look, 95.0, 0.0) {
            assert!(color.r > 0 && color.g == 0 && color.b == 0);
        }
    }

    #[test]
    fn refuses_settings_that_make_no_sense() {
        let good = || look(SensorStyle::Gradient);
        assert_eq!(good().check(), Ok(()));
        assert_eq!(SensorLook::new("cpu.load", 0.0, 100.0).check(), Ok(()));
        let late = Palette::new(vec![Stop { at: 0.5, color: BLACK }, Stop { at: 1.0, color: WHITE }]).unwrap();
        for (bad, why) in [
            (SensorLook { min: 100.0, ..good() }, BadSetting::Range),
            (SensorLook { max: f64::NAN, ..good() }, BadSetting::Range),
            (SensorLook { min: f64::MIN, max: f64::MAX, ..good() }, BadSetting::Range),
            (SensorLook { smoothing: 6.0, ..good() }, BadSetting::Smoothing),
            (SensorLook { smoothing: -1.0, ..good() }, BadSetting::Smoothing),
            (SensorLook { alert: Some(f64::NAN), ..good() }, BadSetting::Alert),
            (SensorLook { hysteresis: -1.0, ..good() }, BadSetting::Hysteresis),
            (SensorLook { palette: late, ..good() }, BadSetting::SensorPalette),
        ] {
            assert_eq!(SensorLights::new().render("gpu", &bad, Some(1.0), 0.0, &NORMAL, 1.0), Err(why));
        }
    }
}
