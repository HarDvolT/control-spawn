//! Short alerts over whatever the lights are doing.
//!
//! They are extra. A fan alert never depends on a light: the app and the fans at 100% do that job.

use std::collections::{BTreeSet, HashMap};

use cs_model::Rgb;

use crate::math::{WHITE, bump, mix};
use crate::render::Point;

const SECONDS: f64 = 3.0;
const FADE: f64 = 0.8;
const RED: Rgb = Rgb { r: 255, g: 20, b: 10 };
const AMBER: Rgb = Rgb { r: 255, g: 160, b: 10 };

/// In order of importance: when two run at once, the later one in this list is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FlashKind {
    SceneChange,
    Notification,
    PingSpike,
    PoorSignal,
    FanFailsafe,
}

/// Which ones the user wants to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashSettings {
    pub scene_change: bool,
    pub notification: bool,
    pub ping_spike: bool,
    pub poor_signal: bool,
    pub fan_failsafe: bool,
}

impl Default for FlashSettings {
    fn default() -> Self {
        Self { scene_change: true, notification: true, ping_spike: true, poor_signal: true, fan_failsafe: true }
    }
}

impl FlashSettings {
    pub fn shows(&self, kind: FlashKind) -> bool {
        match kind {
            FlashKind::SceneChange => self.scene_change,
            FlashKind::Notification => self.notification,
            FlashKind::PingSpike => self.ping_spike,
            FlashKind::PoorSignal => self.poor_signal,
            FlashKind::FanFailsafe => self.fan_failsafe,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Flashes(HashMap<FlashKind, f64>);

impl Flashes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts one, or starts it again.
    pub fn trigger(&mut self, kind: FlashKind, time: f64) {
        self.0.insert(kind, time);
    }

    /// Puts the most important flash over `colors`. `leds` says where each light is. Lights in `alerts` already show a
    /// sensor's own alert, so only the fan alert may cover them.
    pub fn draw(
        &mut self,
        colors: &[Rgb],
        leds: &[Point],
        time: f64,
        settings: &FlashSettings,
        alerts: &BTreeSet<usize>,
    ) -> Vec<Rgb> {
        self.0.retain(|_, started| time - *started < SECONDS);
        let mut result = colors.to_vec();
        let running = self.0.iter().filter(|(kind, started)| settings.shows(**kind) && time >= **started);
        let Some((&kind, &started)) = running.max_by_key(|(kind, _)| **kind) else { return result };

        let age = time - started;
        let fade = ((SECONDS - age) / FADE).clamp(0.0, 1.0);
        let color = match kind {
            FlashKind::FanFailsafe | FlashKind::PoorSignal => RED,
            FlashKind::PingSpike => AMBER,
            FlashKind::SceneChange | FlashKind::Notification => WHITE,
        };
        for (i, (light, at)) in result.iter_mut().zip(leds).enumerate() {
            if kind != FlashKind::FanFailsafe && alerts.contains(&i) {
                continue;
            }
            let amount = match kind {
                FlashKind::FanFailsafe if (age * 10.0) as u32 % 2 == 0 => 1.0,
                FlashKind::FanFailsafe => 0.1,
                // A bar that sweeps down the case.
                FlashKind::SceneChange => bump((at.y - age / 2.0) * 8.0),
                // A ring that grows from the middle.
                _ => bump((at.middle_distance() - age * 0.4) * 10.0),
            };
            *light = mix(*light, color, amount * fade);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: [Rgb; 1] = [Rgb { r: 10, g: 30, b: 50 }];
    const MIDDLE: [Point; 1] = [Point { x: 0.5, y: 0.5 }];

    fn draw(flashes: &mut Flashes, time: f64, settings: FlashSettings) -> Rgb {
        flashes.draw(&SOURCE, &MIDDLE, time, &settings, &BTreeSet::new())[0]
    }

    #[test]
    fn the_important_one_wins_and_the_lights_come_back_exactly() {
        let mut flashes = Flashes::new();
        let no_fans = FlashSettings { fan_failsafe: false, ..Default::default() };
        flashes.trigger(FlashKind::Notification, 0.0);
        flashes.trigger(FlashKind::FanFailsafe, 0.0);
        assert_eq!(draw(&mut flashes, 0.0, Default::default()), RED);
        assert_eq!(draw(&mut flashes, 0.0, no_fans), WHITE);
        let faded = draw(&mut flashes, 2.8, Default::default());
        assert!((11..=254).contains(&faded.r));
        assert_eq!(draw(&mut flashes, 3.0, Default::default()), SOURCE[0]);
        flashes.trigger(FlashKind::FanFailsafe, 4.0);
        assert_eq!(draw(&mut flashes, 4.0, no_fans), SOURCE[0]);
    }

    #[test]
    fn only_the_fan_alert_covers_a_sensor_alert() {
        let mut flashes = Flashes::new();
        let alerts = BTreeSet::from([0]);
        flashes.trigger(FlashKind::Notification, 0.0);
        assert_eq!(flashes.draw(&SOURCE, &MIDDLE, 0.0, &Default::default(), &alerts), SOURCE);
        flashes.trigger(FlashKind::FanFailsafe, 0.0);
        assert_eq!(flashes.draw(&SOURCE, &MIDDLE, 0.0, &Default::default(), &alerts), [RED]);
    }
}
