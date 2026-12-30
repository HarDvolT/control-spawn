//! Where each light sits in the case, until the user says so. An effect needs it to travel from one part to the next.
//!
//! The places are the ones today's app starts with (`CaseMap` in `SpatialEffects.cs`): memory beside the processor, the
//! graphics card below it, the first connector for the cooler at the top and the second for the case fans on the right.

use std::f64::consts::{FRAC_PI_2, TAU};

use cs_lighting::Point;
use cs_model::{PartKind, Zones};

/// Lights in a row, or fans in a row with their lights in rings.
#[derive(Clone, Copy)]
struct Line {
    middle: Point,
    length: f64,
    /// From top to bottom, and not from left to right.
    down: bool,
    fans: usize,
    /// The first fan sits here and not on the line: the pump of a water cooler.
    first: Option<Point>,
}

/// The lights that a normal fan has.
const FAN: usize = 12;

const fn at(x: f64, y: f64) -> Point {
    Point { x, y }
}

const fn line(x: f64, y: f64, length: f64, down: bool) -> Line {
    Line { middle: at(x, y), length, down, fans: 0, first: None }
}

/// For each device one point per light, zone after zone.
pub fn places(devices: &[&Zones]) -> Vec<Vec<Point>> {
    let (mut sticks, mut others) = (0, 0);
    let next = |count: &mut u8| f64::from(std::mem::replace(count, (*count + 1) % 4));
    let own = |zones: &&Zones| match zones.part {
        PartKind::Memory => line(0.426 + 0.06 * next(&mut sticks), 0.478, 0.35, true),
        PartKind::GraphicsCard => line(0.36, 0.80, 0.56, false),
        PartKind::Strip => line(0.5, 0.12, 0.66, false),
        _ => line(0.62 - 0.05 * next(&mut others), 0.47, 0.05, true),
    };
    let own: Vec<Line> = devices.iter().map(own).collect();
    let device = |(zones, own): (&&Zones, Line)| {
        let mut connectors = 0;
        let zone = |zone: &cs_model::Zone| {
            let lights = usize::from(zone.lights);
            let line = if zone.most.is_some() && lights > 0 {
                connectors += 1;
                connector(connectors, lights)
            } else {
                own
            };
            (0..lights).map(move |light| line.place(light, lights))
        };
        zones.zones().iter().flat_map(zone).collect()
    };
    devices.iter().zip(own).map(device).collect()
}

/// What hangs on the board's connectors, counted from 1. Those without lights don't count.
fn connector(number: usize, lights: usize) -> Line {
    let pump = at(0.22, 0.47);
    match number {
        1 if lights > FAN => Line { fans: (lights / FAN).clamp(2, 8), first: Some(pump), ..line(0.32, 0.11, 0.48, false) },
        1 => Line { fans: 1, ..line(pump.x, pump.y, 0.16, false) },
        2 => Line { fans: 3, ..line(0.86, 0.48, 0.84, true) },
        3 => line(0.40, 0.92, 0.62, false),
        _ => line(0.5, 0.06, 0.66, false),
    }
}

impl Line {
    fn place(&self, light: usize, lights: usize) -> Point {
        let point = if self.fans == 0 {
            self.along(if lights <= 1 { 0.5 } else { light as f64 / (lights - 1) as f64 })
        } else {
            self.ring(light, lights)
        };
        at(point.x.clamp(0.0, 1.0), point.y.clamp(0.0, 1.0))
    }

    /// 0 is one end of the line and 1 the other.
    fn along(&self, part: f64) -> Point {
        let way = self.length * (part - 0.5);
        if self.down { at(self.middle.x, self.middle.y + way) } else { at(self.middle.x + way, self.middle.y) }
    }

    /// Clockwise from the top, like on the real fan.
    fn ring(&self, light: usize, lights: usize) -> Point {
        let each = (lights / self.fans).max(1);
        let fan = (light / each).min(self.fans - 1);
        let ahead = usize::from(self.first.is_some());
        let on_line = (self.fans - ahead).max(1);
        let middle = match self.first {
            Some(first) if fan == 0 => first,
            _ => self.along(((fan - ahead) as f64 + 0.5) / on_line as f64),
        };
        let turn = (light - fan * each) as f64 * TAU / each as f64 - FRAC_PI_2;
        let radius = self.length / on_line as f64 * 0.4;
        at(middle.x + radius * turn.cos(), middle.y + radius * turn.sin())
    }
}

#[cfg(test)]
mod tests {
    use cs_model::Zone;

    use super::*;

    fn zones(part: PartKind, zones: &[(u16, bool)]) -> Zones {
        let zone = |&(lights, connector): &(u16, bool)| Zone { name: "Z".into(), lights, most: connector.then_some(120) };
        Zones::new(part, zones.iter().map(zone).collect()).unwrap()
    }

    fn near(point: Point, x: f64, y: f64) -> bool {
        (point.x - x).abs() < 1e-9 && (point.y - y).abs() < 1e-9
    }

    /// The numbers come from today's app, for a board with a sign, a cooler with a pump and three fans, and case fans.
    #[test]
    fn every_part_is_where_today_s_app_puts_it() {
        let board = zones(PartKind::Board, &[(2, false), (48, true), (0, true), (36, true)]);
        let (memory, card) = (zones(PartKind::Memory, &[(10, false)]), zones(PartKind::GraphicsCard, &[(3, false)]));
        let found = places(&[&board, &memory, &card, &memory]);
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [86, 10, 3, 10]);
        let board = &found[0];
        assert!(near(board[0], 0.62, 0.445) && near(board[1], 0.62, 0.495), "the sign");
        assert!(near(board[2], 0.22, 0.47 - 0.064), "the top of the pump");
        assert!(near(board[14], 0.16, 0.11 - 0.064), "the top of the first fan on the radiator");
        assert!(near(board[41], 0.48 + 0.064, 0.11), "the right of the last one");
        assert!(near(board[50], 0.86, 0.2 - 0.112), "the top of the first case fan");
        assert!(near(found[1][0], 0.426, 0.303) && near(found[3][9], 0.486, 0.653), "two sticks of memory");
        assert!(near(found[2][1], 0.36, 0.80), "the middle of the card");
    }

    #[test]
    fn odd_numbers_of_lights_still_fit() {
        for lights in [1, 5, 13, 37, 120, 1000] {
            let odd = zones(PartKind::Board, &[(lights, true), (lights % 7, true), (1, true), (1, true)]);
            let found = places(&[&odd]);
            assert_eq!(found[0].len(), odd.lights());
            assert!(found[0].iter().all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)));
        }
    }
}
