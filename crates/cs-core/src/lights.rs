//! The lights of the PC: which colours each device gets, and when. No I/O and no clock.
//!
//! The plugins only pass colours on, so switching plugins keeps every look. A device has one frame on its way at most,
//! and the next one is drawn when it is needed: a slow device gets fewer frames, never old ones.

use std::collections::BTreeMap;
use std::time::Duration;

use cs_ipc::core::{Device, Health, LightsLook};
use cs_lighting::{BadSetting, Effect, Inputs, Look, Part, PhaseClock, Point, Tuning, pace, render_at};
use cs_model::control::Moment;
use cs_model::{DeviceId, PartKind, Rgb, Zones};

use crate::places::places;

/// As often as the fastest device takes colours.
pub const FRAME: Duration = Duration::from_micros(16_667);
/// Frames don't start at the exact time. Without this, one that is a little early would be left out.
const SLACK: Duration = Duration::from_millis(4);
/// How long a device that couldn't take its colours is left alone. Twice as long after each further time, because a try
/// that goes wrong can make some lights flash.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
pub struct Lights {
    look: Option<Drawn>,
    clock: PhaseClock,
    parts: BTreeMap<DeviceId, Lit>,
}

/// A look that was checked.
#[derive(Debug)]
struct Drawn {
    look: Look,
    tuning: Tuning,
}

#[derive(Debug)]
struct Lit {
    zones: Zones,
    points: Vec<Point>,
    here: bool,
    busy: bool,
    not_before: Moment,
    /// How often in a row it couldn't.
    refused: u32,
    sent: Option<(Moment, Vec<Rgb>)>,
    /// New colours that have to stay the same for a moment first.
    settling: Option<(Moment, Vec<Rgb>)>,
}

/// How a kind of device takes colours. All numbers come from tests of today's app on a real PC (2026-10-29 to 2026-11-02).
struct Manners {
    every: Duration,
    /// Colours that stay are sent again after this, for a device that missed them.
    repeats: Duration,
    /// Its lights sit on a line that others use too, so a change nobody can see isn't sent.
    shares: bool,
    steps: Option<Steps>,
}

/// Every write can make a graphics card's lights flash. So it moves in few, large steps, and a colour is only written once
/// it has stayed for a moment: dragging a slider costs it one write and not dozens.
struct Steps {
    each: Duration,
    settles: Duration,
}

fn manners(part: PartKind) -> Manners {
    let repeats = Duration::from_secs(2);
    match part {
        PartKind::GraphicsCard => Manners {
            every: Duration::from_millis(167),
            repeats: Duration::from_secs(10),
            shares: true,
            steps: Some(Steps { each: Duration::from_millis(400), settles: Duration::from_millis(120) }),
        },
        PartKind::Memory => Manners { every: FRAME * 2, repeats, shares: true, steps: None },
        _ => Manners { every: FRAME, repeats, shares: false, steps: None },
    }
}

/// Why a look can't be shown, for the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadLook {
    #[error("This version doesn't know that effect.")]
    Unknown,
    #[error("This effect follows something the new app can't read yet.")]
    NeedsReadings,
    #[error("That can't be used: {0}.")]
    Setting(#[from] BadSetting),
}

fn drawn(look: &LightsLook) -> Result<Drawn, BadLook> {
    let effect: Effect = look.effect.parse().map_err(|_| BadLook::Unknown)?;
    if matches!(effect, Effect::Custom | Effect::Smart | Effect::LoadMeters | Effect::Music | Effect::Adaptive) {
        return Err(BadLook::NeedsReadings);
    }
    let drawn = Drawn {
        look: Look { effect, color: look.color, speed: look.speed, brightness: look.brightness },
        tuning: Tuning::for_effect(effect),
    };
    // With no lights it only checks the settings.
    render_at(&drawn.look, &drawn.tuning, 0.0, &Part { device: None, kind: PartKind::Other, leds: &[] }, &Inputs::default())?;
    Ok(drawn)
}

impl Lights {
    pub fn check(look: &LightsLook) -> Result<(), BadLook> {
        drawn(look).map(drop)
    }

    /// From now on, every device shows this. With None they are left alone, and keep the colours they have.
    pub fn show(&mut self, look: Option<&LightsLook>) -> Result<(), BadLook> {
        self.look = look.map(drawn).transpose()?;
        if self.look.is_none() {
            // Somebody else may set them in the meantime.
            self.forget();
        }
        Ok(())
    }

    fn forget(&mut self) {
        for lit in self.parts.values_mut() {
            (lit.sent, lit.settling) = (None, None);
        }
    }

    /// The devices, whenever something about them changed.
    pub fn are(&mut self, devices: &[Device]) {
        let lit: Vec<_> = devices.iter().filter_map(|d| Some((d, d.zones.as_ref()?))).collect();
        self.parts.retain(|id, _| lit.iter().any(|(device, _)| device.id == *id));
        let zones: Vec<&Zones> = lit.iter().map(|(_, zones)| *zones).collect();
        for ((device, zones), points) in lit.iter().zip(places(&zones)) {
            let here = matches!(device.health, Health::Online | Health::Slow);
            let lit = self.parts.entry(device.id.clone()).or_insert_with(|| Lit {
                zones: (*zones).clone(),
                points: Vec::new(),
                here: false,
                busy: false,
                not_before: Moment::ZERO,
                refused: 0,
                sent: None,
                settling: None,
            });
            if lit.zones != **zones || !here {
                // It lost its colours, or it has other lights now.
                (lit.sent, lit.settling) = (None, None);
                lit.zones = (*zones).clone();
            }
            (lit.points, lit.here) = (points, here);
        }
    }

    /// The colours that have to go out now. Call it until it returns None, and tell [`Lights::done`] about each.
    pub fn next(&mut self, now: Moment) -> Option<(DeviceId, Vec<Rgb>)> {
        let Drawn { look, tuning } = self.look.as_ref()?;
        let inputs = Inputs::default();
        for (id, lit) in &mut self.parts {
            if !lit.here || lit.busy || lit.points.is_empty() || now < lit.not_before {
                continue;
            }
            let manners = manners(lit.zones.part);
            if lit.sent.as_ref().is_some_and(|(at, _)| now.saturating_sub(*at) + SLACK < manners.every) {
                continue;
            }
            let time = manners.steps.as_ref().map_or(now, |steps| steps.time(now)).as_secs_f64();
            let time = self.clock.time(&id.to_string(), time, pace(look, tuning, &inputs));
            let part = Part { device: Some(id), kind: lit.zones.part, leds: &lit.points };
            // The settings were checked, and the time is a number.
            let Ok(colors) = render_at(look, tuning, time, &part, &inputs) else { continue };
            if let Some((at, shown)) = &lit.sent {
                let new = if manners.shares { !look_alike(shown, &colors) } else { *shown != colors };
                if !new {
                    lit.settling = None;
                    if now.saturating_sub(*at) < manners.repeats {
                        continue;
                    }
                } else if let Some(steps) = &manners.steps {
                    match &lit.settling {
                        Some((since, next)) if look_alike(next, &colors) => {
                            if now.saturating_sub(*since) < steps.settles {
                                continue;
                            }
                        }
                        _ => {
                            lit.settling = Some((now, colors));
                            continue;
                        }
                    }
                }
            }
            (lit.busy, lit.settling) = (true, None);
            lit.sent = Some((now, colors.clone()));
            return Some((id.clone(), colors));
        }
        None
    }

    pub fn done(&mut self, device: &DeviceId, well: bool, now: Moment) {
        let Some(lit) = self.parts.get_mut(device) else { return };
        lit.busy = false;
        if well {
            lit.refused = 0;
        } else {
            lit.sent = None;
            lit.not_before = now + (TRY_AGAIN_AFTER * (1 << lit.refused.min(6))).min(LONGEST_REST);
            lit.refused += 1;
        }
    }

    /// Something changes by itself, so [`Lights::next`] has to be asked once every [`FRAME`].
    pub fn moves(&self) -> bool {
        let still = |look: &Look| matches!(look.effect, Effect::Off | Effect::Static) || look.speed == 0.0;
        self.look.as_ref().is_some_and(|l| !still(&l.look)) && self.parts.values().any(|lit| lit.here)
    }

    /// When [`Lights::next`] may have something although nothing changes.
    pub fn wake_at(&self, now: Moment) -> Option<Moment> {
        self.look.as_ref()?;
        let waiting = self.parts.values().filter(|lit| lit.here && !lit.busy && !lit.points.is_empty());
        let times = waiting.flat_map(|lit| {
            let manners = manners(lit.zones.part);
            let settled = lit.settling.as_ref().zip(manners.steps).map(|((since, _), steps)| *since + steps.settles);
            let sent = lit.sent.as_ref().map(|(at, _)| *at);
            [Some(lit.not_before), settled, sent.map(|at| at + manners.every), sent.map(|at| at + manners.repeats)]
        });
        times.flatten().filter(|at| *at > now).min()
    }
}

impl Steps {
    /// The step that shows when this one has settled, so the card keeps up with the rest of the PC and doesn't trail it.
    fn time(&self, now: Moment) -> Moment {
        let step = (now + self.settles).as_nanos().div_ceil(self.each.as_nanos());
        self.each * u32::try_from(step).unwrap_or(u32::MAX)
    }
}

/// Nobody sees the difference. Near black every step shows, so those have to be the same.
fn look_alike(a: &[Rgb], b: &[Rgb]) -> bool {
    let close = |a: u8, b: u8| if a < 24 || b < 24 { a == b } else { a.abs_diff(b) <= 2 };
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| close(a.r, b.r) && close(a.g, b.g) && close(a.b, b.b))
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::Health;
    use cs_model::{CapabilityKind, LightState, Zone};

    use super::*;

    fn device(name: &str, part: PartKind, lights: u16) -> Device {
        Device {
            id: format!("com.example.lights:{name}").parse().unwrap(),
            name: name.into(),
            model: None,
            capabilities: vec![CapabilityKind::Zones],
            health: Health::Online,
            reason: None,
            light: LightState::default(),
            wanted: LightState::default(),
            by: None,
            by_hand: false,
            battery: None,
            pointer: None,
            network: None,
            appliance: None,
            switch: None,
            zones: Some(Zones::new(part, vec![Zone { name: "All".into(), lights, most: None }]).unwrap()),
        }
    }

    fn look(effect: &str) -> LightsLook {
        LightsLook { effect: effect.into(), color: Rgb { r: 200, g: 100, b: 50 }, speed: 1.0, brightness: 1.0 }
    }

    /// Asks once every frame for this long, and says how often each device got colours.
    fn run(lights: &mut Lights, from: Moment, long: Duration) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for frame in 0..(long.as_micros() / FRAME.as_micros()) as u32 {
            let now = from + FRAME * frame;
            while let Some((id, _)) = lights.next(now) {
                *counts.entry(id.local().to_owned()).or_default() += 1;
                lights.done(&id, true, now);
            }
        }
        counts
    }

    const START: Moment = Duration::from_secs(100);

    #[test]
    fn each_device_gets_as_many_frames_as_it_can_take() {
        let mut lights = Lights::default();
        lights.are(&[
            device("board", PartKind::Board, 48),
            device("card", PartKind::GraphicsCard, 20),
            device("memory", PartKind::Memory, 10),
        ]);
        assert_eq!((lights.next(START), lights.moves(), lights.wake_at(START)), (None, false, None), "nobody asked for colours");
        lights.show(Some(&look("RainbowWave"))).unwrap();
        assert!(lights.moves());
        let counts = run(&mut lights, START, Duration::from_secs(10));
        assert!((595..=600).contains(&counts["board"]), "{counts:?}");
        assert!((290..=300).contains(&counts["memory"]), "{counts:?}");
        assert!((20..=26).contains(&counts["card"]), "one for each step: {counts:?}");
    }

    #[test]
    fn colours_that_stay_are_only_repeated() {
        let mut lights = Lights::default();
        lights.are(&[device("board", PartKind::Board, 48), device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&look("Static"))).unwrap();
        assert!(!lights.moves());
        let counts = run(&mut lights, START, Duration::from_secs(21));
        assert_eq!((counts["board"], counts["card"]), (11, 3));
    }

    #[test]
    fn dragging_a_slider_costs_the_card_one_write() {
        let mut lights = Lights::default();
        lights.are(&[device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&look("Static"))).unwrap();
        assert_eq!(run(&mut lights, START, FRAME)["card"], 1);
        let mut now = START + Duration::from_secs(1);
        for step in 1..=60 {
            lights.show(Some(&LightsLook { brightness: f64::from(step) / 60.0 * 0.5, ..look("Static") })).unwrap();
            assert_eq!(run(&mut lights, now, FRAME), BTreeMap::new());
            now += FRAME;
        }
        let settles = lights.wake_at(now).unwrap();
        assert!(settles - now <= Duration::from_millis(120));
        let (_, colors) = lights.next(settles).expect("it stayed long enough");
        assert_eq!(colors[0], Rgb { r: 100, g: 50, b: 25 });
    }

    #[test]
    fn a_slow_device_gets_the_newest_colours_and_no_queue() {
        let mut lights = Lights::default();
        lights.are(&[device("board", PartKind::Board, 1)]);
        lights.show(Some(&look("Static"))).unwrap();
        let (board, _) = lights.next(START).unwrap();
        for step in 1..=9 {
            lights.show(Some(&LightsLook { brightness: f64::from(step) / 10.0, ..look("Static") })).unwrap();
            assert_eq!(lights.next(START + FRAME * step), None, "one is still on its way");
        }
        lights.done(&board, true, START + FRAME * 10);
        assert_eq!(lights.next(START + FRAME * 10).unwrap().1, [Rgb { r: 180, g: 90, b: 45 }]);
    }

    #[test]
    fn whoever_was_away_or_said_no_is_told_again() {
        let mut lights = Lights::default();
        let board = device("board", PartKind::Board, 1);
        lights.are(std::slice::from_ref(&board));
        lights.show(Some(&look("Static"))).unwrap();
        let (id, _) = lights.next(START).unwrap();
        lights.done(&id, false, START);
        assert_eq!(lights.next(START + FRAME), None);
        assert_eq!(lights.wake_at(START), Some(START + TRY_AGAIN_AFTER));
        assert!(lights.next(START + TRY_AGAIN_AFTER).is_some());
        lights.done(&id, true, START + TRY_AGAIN_AFTER);

        lights.are(&[Device { health: Health::Offline, ..board.clone() }]);
        let later = START + Duration::from_secs(5);
        assert_eq!(lights.next(later), None);
        lights.are(&[board]);
        assert!(lights.next(later).is_some());
        lights.are(&[]);
        lights.done(&id, true, later);
        assert_eq!(lights.next(later + Duration::from_secs(5)), None);
    }

    #[test]
    fn who_keeps_saying_no_is_asked_less_and_less() {
        let mut lights = Lights::default();
        lights.are(&[device("card", PartKind::GraphicsCard, 1)]);
        lights.show(Some(&look("Static"))).unwrap();
        let mut now = START;
        let mut rests = Vec::new();
        for _ in 0..9 {
            let (id, _) = lights.next(now).unwrap();
            lights.done(&id, false, now);
            let next = lights.wake_at(now).unwrap();
            rests.push((next - now).as_secs());
            now = next;
        }
        assert_eq!(rests, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        let (id, _) = lights.next(now).unwrap();
        lights.done(&id, true, now);
        now += Duration::from_secs(20);
        lights.next(now).unwrap();
        lights.done(&id, false, now);
        assert_eq!(lights.wake_at(now), Some(now + TRY_AGAIN_AFTER));
    }

    #[test]
    fn a_look_is_checked_before_it_is_used() {
        let bad = |look: LightsLook| Lights::check(&look).unwrap_err();
        assert_eq!(bad(look("Disco")), BadLook::Unknown);
        assert_eq!(bad(look("Music")), BadLook::NeedsReadings);
        assert_eq!(bad(LightsLook { speed: f64::NAN, ..look("Fire") }), BadLook::Setting(BadSetting::Speed));
        assert_eq!(bad(LightsLook { brightness: 1.5, ..look("Fire") }), BadLook::Setting(BadSetting::Brightness));
        let mut lights = Lights::default();
        lights.show(Some(&look("Fire"))).unwrap();
        lights.show(Some(&look("Disco"))).unwrap_err();
        assert!(lights.look.is_some(), "the old look stays");
    }
}
