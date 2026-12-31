//! The lights of the PC: which colours each device gets, and when. No I/O and no clock.
//!
//! The plugins only pass colours on, so switching plugins keeps every look. A device has one frame on its way at most,
//! and the next one is drawn when it is needed: a slow device gets fewer frames, never old ones.
//!
//! The whole PC has a look, and a part of it may have one of its own. A device that holds two parts, as the board does,
//! still gets all its lights in one frame.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::time::Duration;

use cs_ipc::core::{Device, Health, LightPart, LightsLook};
use cs_lighting::{BadSetting, Effect, Inputs, Look, Part, PhaseClock, Point, Tuning, pace, render_at};
use cs_model::control::{Follows, Moment};
use cs_model::{DeviceId, PartKind, Rgb, Zones};

use crate::places::{pieces, places};

/// As often as the fastest device takes colours.
pub const FRAME: Duration = Duration::from_micros(16_667);
/// Frames don't start at the exact time. Without this, one that is a little early would be left out.
const SLACK: Duration = Duration::from_millis(4);
/// How long a device that couldn't take its colours is left alone. Twice as long after each further time, because a try
/// that goes wrong can make some lights flash.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(60);
/// Under this, on average, the PC's lights are as good as off, and their colour is mostly rounding.
const TOO_DARK: f64 = 16.0;

#[derive(Debug, Default)]
pub struct Lights {
    look: Option<Drawn>,
    /// The parts of the PC with a look of their own.
    own: BTreeMap<LightPart, Drawn>,
    /// See [`pieces`].
    pump: Option<u16>,
    clock: PhaseClock,
    parts: BTreeMap<DeviceId, Lit>,
    /// See [`Lights::takes`]. The guard has the same switch.
    pub memory_too: bool,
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
    /// Which of its lights belong to which part of the PC.
    pieces: Vec<(Range<usize>, LightPart)>,
    here: bool,
    /// Its plugin says that it keeps its own colours. Remembered while it is away.
    kept: bool,
    busy: bool,
    not_before: Moment,
    /// How often in a row it couldn't.
    refused: u32,
    /// What went out last, and when. No colours: we don't know what it shows, so only the time counts, for the spacing.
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

/// Something in it changes by itself.
fn moving(drawn: &Drawn) -> bool {
    !matches!(drawn.look.effect, Effect::Off | Effect::Static) && drawn.look.speed != 0.0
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

    /// These parts show their own look and not the whole PC's. It counts only while that one is shown.
    pub fn own(&mut self, looks: &BTreeMap<LightPart, LightsLook>) -> Result<(), BadLook> {
        let looks = looks.iter().map(|(part, look)| drawn(look).map(|drawn| (*part, drawn)));
        self.own = looks.collect::<Result<_, _>>()?;
        Ok(())
    }

    /// How many lights the pump has, when somebody said so. See [`pieces`].
    pub fn pump(&mut self, lights: Option<u16>) {
        self.pump = lights;
        for lit in self.parts.values_mut() {
            lit.pieces = pieces(&lit.zones, lights);
        }
    }

    /// The parts of the PC that have lights, also on a device that isn't answering.
    pub fn found(&self) -> Vec<LightPart> {
        self.of_devices(|lit| self.colours(lit)).into_iter().collect()
    }

    /// The parts that have lights and get no colours from us.
    pub fn left_alone(&self) -> Vec<LightPart> {
        let alone = self.of_devices(|lit| !self.colours(lit));
        alone.difference(&self.of_devices(|lit| self.colours(lit))).copied().collect()
    }

    fn of_devices(&self, which: impl Fn(&Lit) -> bool) -> BTreeSet<LightPart> {
        let lit = self.parts.values().filter(|lit| which(lit));
        lit.flat_map(|lit| &lit.pieces).map(|(_, part)| *part).collect()
    }

    fn colours(&self, lit: &Lit) -> bool {
        self.takes(lit.zones.part) && !lit.kept
    }

    /// A mistake with a stick of memory can cost the stick, so it is left out until it had a test of its own.
    fn takes(&self, part: PartKind) -> bool {
        self.memory_too || part != PartKind::Memory
    }

    /// The parts that have lights on a device that answers now. None when no device with lights does.
    pub fn here(&self) -> Option<BTreeSet<LightPart>> {
        let here = self.parts.values().filter(|lit| lit.here && !lit.points.is_empty());
        let mut here = here.peekable();
        here.peek()?;
        Some(here.flat_map(|lit| &lit.pieces).map(|(_, part)| *part).collect())
    }

    /// The average colour of these lights, for a lamp that matches them. As bright as it can be, because the lamp's
    /// brightness is its own. None when they get no colours from us now, or are dark.
    pub fn color_of(&self, follows: Follows) -> Option<Rgb> {
        let (mut sum, mut count) = ([0.0; 3], 0.0);
        for lit in self.parts.values().filter(|lit| lit.here) {
            let Some((_, colors)) = &lit.sent else { continue };
            let mut add = |lights: &[Rgb]| {
                for light in lights {
                    for (sum, value) in sum.iter_mut().zip([light.r, light.g, light.b]) {
                        *sum += f64::from(value);
                    }
                    count += 1.0;
                }
            };
            match follows {
                Follows::Pc => add(colors),
                Follows::Part(which) => {
                    let of_part = lit.pieces.iter().filter(|(_, part)| *part == which);
                    of_part.filter_map(|(range, _)| colors.get(range.clone())).for_each(&mut add);
                }
            }
        }
        let brightest = sum.into_iter().fold(0.0, f64::max);
        if count == 0.0 || brightest / count < TOO_DARK {
            return None;
        }
        let [r, g, b] = sum.map(|sum| (sum / brightest * 255.0).round() as u8);
        Some(Rgb { r, g, b })
    }

    fn forget(&mut self) {
        for lit in self.parts.values_mut() {
            if let Some((_, colors)) = &mut lit.sent {
                colors.clear();
            }
            lit.settling = None;
        }
    }

    /// The user picked a look, or switched the lights on. A device with a light that `which` names is tried again without
    /// the rest of its wait: it may work by now. None names the lights of no part. The usual spacing stays.
    pub fn picked(&mut self, which: impl Fn(Option<LightPart>) -> bool) {
        for lit in self.parts.values_mut() {
            let in_parts: usize = lit.pieces.iter().map(|(range, _)| range.len()).sum();
            if lit.pieces.iter().any(|(_, part)| which(Some(*part))) || in_parts < lit.points.len() && which(None) {
                (lit.refused, lit.not_before) = (0, Moment::ZERO);
            }
        }
    }

    /// The devices, whenever something about them changed.
    pub fn are(&mut self, devices: &[Device]) {
        let lit: Vec<_> = devices.iter().filter_map(|d| Some((d, d.zones.as_ref()?))).collect();
        self.parts.retain(|id, _| lit.iter().any(|(device, _)| device.id == *id));
        let zones: Vec<&Zones> = lit.iter().map(|(_, zones)| *zones).collect();
        for ((device, zones), points) in lit.iter().zip(places(&zones)) {
            let here = matches!(device.health, Health::Online | Health::Slow) && self.takes(zones.part);
            let lit = self.parts.entry(device.id.clone()).or_insert_with(|| Lit {
                zones: (*zones).clone(),
                points: Vec::new(),
                pieces: Vec::new(),
                here: false,
                kept: false,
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
            if matches!(device.health, Health::Online | Health::Slow | Health::Unsupported) {
                lit.kept = device.health == Health::Unsupported;
            }
            if !here {
                // Whoever comes back may well work again.
                (lit.refused, lit.not_before) = (0, Moment::ZERO);
            }
            (lit.points, lit.pieces, lit.here) = (points, pieces(zones, self.pump), here);
        }
    }

    /// The colours that have to go out now. Call it until it returns None, and tell [`Lights::done`] about each.
    pub fn next(&mut self, now: Moment) -> Option<(DeviceId, Vec<Rgb>)> {
        let whole = self.look.as_ref()?;
        let inputs = Inputs::default();
        for (id, lit) in &mut self.parts {
            if !lit.here || lit.busy || lit.points.is_empty() || now < lit.not_before {
                continue;
            }
            let manners = manners(lit.zones.part);
            if lit.sent.as_ref().is_some_and(|(at, _)| now.saturating_sub(*at) + SLACK < manners.every) {
                continue;
            }
            let seconds = manners.steps.as_ref().map_or(now, |steps| steps.time(now)).as_secs_f64();
            // Each look keeps a clock of its own, so that the speed of one doesn't move another.
            let mut draw = |Drawn { look, tuning }: &Drawn, key: &str, leds: &[Point]| {
                let time = self.clock.time(key, seconds, pace(look, tuning, &inputs));
                render_at(look, tuning, time, &Part { device: Some(id), kind: lit.zones.part, leds }, &inputs)
            };
            // The settings were checked, and the time is a number.
            let Ok(mut colors) = draw(whole, &id.to_string(), &lit.points) else { continue };
            for (range, part) in &lit.pieces {
                let Some(own) = self.own.get(part) else { continue };
                if let Ok(theirs) = draw(own, &format!("{id} {part:?}"), &lit.points[range.clone()]) {
                    colors[range.clone()].copy_from_slice(&theirs);
                }
            }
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
            return;
        }
        if let Some((at, colors)) = &mut lit.sent {
            // The same colours have stayed since then, so a card takes them again at once, and new ones settle first.
            lit.settling = Some((*at, std::mem::take(colors)));
        }
        // One that went away in the meantime isn't made to wait when it's back.
        if lit.here {
            lit.not_before = now + (TRY_AGAIN_AFTER * (1 << lit.refused.min(6))).min(LONGEST_REST);
            lit.refused += 1;
        }
    }

    /// Something changes by itself, so [`Lights::next`] has to be asked once every [`FRAME`].
    pub fn moves(&self) -> bool {
        let Some(whole) = &self.look else { return false };
        self.parts.values().filter(|lit| lit.here).any(|lit| {
            let own = || lit.pieces.iter().filter_map(|(range, part)| Some((range.len(), self.own.get(part)?)));
            // The whole PC's look only counts where some light still follows it.
            let follows = own().map(|(lights, _)| lights).sum::<usize>() < lit.points.len();
            follows && moving(whole) || own().any(|(_, look)| moving(look))
        })
    }

    /// When [`Lights::next`] may have something although nothing changes.
    pub fn wake_at(&self, now: Moment) -> Option<Moment> {
        self.look.as_ref()?;
        let waiting = self.parts.values().filter(|lit| lit.here && !lit.busy && !lit.points.is_empty());
        let times = waiting.flat_map(|lit| {
            let manners = manners(lit.zones.part);
            let settled = lit.settling.as_ref().zip(manners.steps).map(|((since, _), steps)| *since + steps.settles);
            let sent = lit.sent.as_ref().map(|(at, _)| *at);
            let times = [Some(lit.not_before), settled, sent.map(|at| at + manners.every), sent.map(|at| at + manners.repeats)];
            // Nothing goes out before its rest is over.
            times.map(|at| at.map(|at| at.max(lit.not_before)))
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
pub(crate) mod tests {
    use cs_ipc::core::Health;
    use cs_model::{CapabilityKind, LightState, Zone};

    use super::*;

    pub(crate) fn device(name: &str, part: PartKind, lights: u16) -> Device {
        Device {
            id: format!("com.example.lights:{name}").parse().unwrap(),
            name: name.into(),
            model: None,
            capabilities: vec![CapabilityKind::Zones],
            health: Health::Online,
            reason: None,
            light: LightState::default(),
            wanted: LightState::default(),
            follows: None,
            by: None,
            by_hand: false,
            battery: None,
            pointer: None,
            network: None,
            appliance: None,
            switch: None,
            zones: Some(Zones::new(part, vec![Zone { name: "All".into(), lights, most: None, tried: None }]).unwrap()),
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

    /// Nothing takes its colours, until everything rests for a minute. Says when the last try was.
    pub(crate) fn wear_out(lights: &mut Lights) -> Moment {
        let mut now = START;
        for _ in 0..8 {
            now += LONGEST_REST;
            while let Some((id, _)) = lights.next(now) {
                lights.done(&id, false, now);
            }
        }
        now
    }

    #[test]
    fn who_was_away_is_tried_at_once_when_back() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        let board = device("board", PartKind::Board, 1);
        let away = Device { health: Health::Offline, ..board.clone() };
        lights.are(std::slice::from_ref(&board));
        lights.show(Some(&look("Static"))).unwrap();
        let soon = wear_out(&mut lights) + Duration::from_secs(1);
        assert_eq!(lights.next(soon), None);
        lights.are(std::slice::from_ref(&away));
        lights.are(std::slice::from_ref(&board));
        let (id, _) = lights.next(soon).expect("it may work again");

        // The answer to what was on its way comes only after it went away.
        lights.are(&[away]);
        lights.done(&id, false, soon);
        lights.are(&[board]);
        assert!(lights.next(soon).is_some());
    }

    #[test]
    fn a_card_that_said_no_still_waits_for_colours_to_settle() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&look("Static"))).unwrap();
        let (card, _) = lights.next(START).unwrap();
        lights.done(&card, false, START);
        assert_eq!(lights.wake_at(START), Some(START + TRY_AGAIN_AFTER), "nothing before the rest is over");
        let mut now = START;
        for step in 1..=60 {
            now += FRAME;
            lights.show(Some(&LightsLook { brightness: f64::from(step) / 60.0 * 0.5, ..look("Static") })).unwrap();
            lights.picked(|_| true);
            assert_eq!(lights.next(now), None, "the slider is still moving");
        }
        let settles = lights.wake_at(now).unwrap();
        assert!(settles - now <= Duration::from_millis(120));
        assert_eq!(lights.next(settles).unwrap().1[0], Rgb { r: 100, g: 50, b: 25 });
    }

    #[test]
    fn each_device_gets_as_many_frames_as_it_can_take() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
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
    fn the_memory_is_left_alone_until_it_had_its_test() {
        let mut lights = Lights::default();
        lights.are(&[device("memory", PartKind::Memory, 10), device("card", PartKind::GraphicsCard, 20)]);
        assert_eq!((lights.found(), lights.left_alone()), (vec![LightPart::GraphicsCard], vec![LightPart::Memory]));
        lights.show(Some(&look("RainbowWave"))).unwrap();
        lights.own(&[(LightPart::Memory, look("Static"))].into()).unwrap();
        lights.picked(|_| true);
        assert_eq!(run(&mut lights, START, Duration::from_secs(1)).keys().collect::<Vec<_>>(), ["card"]);
    }

    #[test]
    fn what_keeps_its_own_colours_gets_none_of_ours() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        let board = device("board", PartKind::Board, 1);
        let kept = Device { health: Health::Unsupported, ..board.clone() };
        let card = device("card", PartKind::GraphicsCard, 20);
        lights.are(&[kept.clone(), card.clone()]);
        assert_eq!((lights.found(), lights.left_alone()), (vec![LightPart::GraphicsCard], vec![LightPart::Board]));
        lights.show(Some(&look("RainbowWave"))).unwrap();
        assert_eq!(run(&mut lights, START, Duration::from_secs(1)).keys().collect::<Vec<_>>(), ["card"]);

        // While it is away, nothing new is known about it.
        lights.are(&[Device { health: Health::Offline, ..kept }, card.clone()]);
        assert_eq!(lights.left_alone(), [LightPart::Board]);
        // A part with one device that takes colours isn't left alone.
        let other = Device { id: "com.example.lights:other".parse().unwrap(), ..board.clone() };
        lights.are(&[Device { health: Health::Unsupported, ..board }, other, card]);
        assert_eq!((lights.found(), lights.left_alone()), (vec![LightPart::GraphicsCard, LightPart::Board], vec![]));
    }

    #[test]
    fn colours_that_stay_are_only_repeated() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[device("board", PartKind::Board, 48), device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&look("Static"))).unwrap();
        assert!(!lights.moves());
        let counts = run(&mut lights, START, Duration::from_secs(21));
        assert_eq!((counts["board"], counts["card"]), (11, 3));
    }

    #[test]
    fn dragging_a_slider_costs_the_card_one_write() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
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
        let mut lights = Lights { memory_too: true, ..Lights::default() };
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
        let mut lights = Lights { memory_too: true, ..Lights::default() };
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

    /// A board with a sign, a connector with a pump and three fans, and one with three case fans.
    fn cooled_board() -> Device {
        let zone = |lights, most| Zone { name: "Z".into(), lights, most, tried: None };
        let zones = vec![zone(2, None), zone(48, Some(120)), zone(36, Some(120))];
        Device { zones: Some(Zones::new(PartKind::Board, zones).unwrap()), ..device("board", PartKind::Board, 1) }
    }

    fn solid(r: u8, g: u8, b: u8) -> LightsLook {
        LightsLook { color: Rgb { r, g, b }, ..look("Static") }
    }

    fn own(parts: &[(LightPart, LightsLook)]) -> BTreeMap<LightPart, LightsLook> {
        parts.iter().cloned().collect()
    }

    #[test]
    fn each_part_shows_its_own_look_in_one_frame() {
        let (white, red, blue) = (Rgb { r: 9, g: 9, b: 9 }, Rgb { r: 200, g: 0, b: 0 }, Rgb { r: 0, g: 0, b: 200 });
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[cooled_board(), device("memory", PartKind::Memory, 10)]);
        lights.show(Some(&solid(9, 9, 9))).unwrap();
        lights.own(&own(&[(LightPart::Pump, solid(200, 0, 0)), (LightPart::Memory, solid(0, 0, 200))])).unwrap();
        let (id, board) = lights.next(START).unwrap();
        assert_eq!((id.local(), board.len()), ("board", 86));
        assert!(board[..2].iter().chain(&board[14..]).all(|c| *c == white), "{board:?}");
        assert!(board[2..14].iter().all(|c| *c == red), "{board:?}");
        assert_eq!(lights.next(START).unwrap().1, [blue; 10]);
        lights.done(&id, true, START);

        // It follows the whole PC again, and that is new for the board.
        lights.own(&BTreeMap::new()).unwrap();
        assert_eq!(lights.next(START + FRAME).unwrap().1, [white; 86]);
        assert_eq!(
            lights.found(),
            [LightPart::CaseFans, LightPart::Radiator, LightPart::Pump, LightPart::Memory, LightPart::Board]
        );
    }

    #[test]
    fn a_look_for_a_missing_part_waits_for_it() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&solid(9, 9, 9))).unwrap();
        lights.own(&own(&[(LightPart::Pump, solid(200, 0, 0))])).unwrap();
        assert_eq!(lights.next(START).unwrap().1, [Rgb { r: 9, g: 9, b: 9 }; 20]);
        lights.are(&[cooled_board()]);
        assert_eq!(lights.next(START).unwrap().1[2], Rgb { r: 200, g: 0, b: 0 });
    }

    #[test]
    fn saying_that_there_is_no_pump_gives_its_lights_to_the_radiator() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[cooled_board()]);
        lights.pump(Some(0));
        assert!(!lights.found().contains(&LightPart::Pump));
    }

    #[test]
    fn only_a_look_that_is_seen_makes_it_move() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.are(&[device("card", PartKind::GraphicsCard, 20)]);
        lights.show(Some(&look("Static"))).unwrap();
        lights.own(&own(&[(LightPart::Pump, look("RainbowWave"))])).unwrap();
        assert!(!lights.moves(), "this PC has no pump");
        lights.own(&own(&[(LightPart::GraphicsCard, look("RainbowWave"))])).unwrap();
        assert!(lights.moves());
        // The card keeps its own pace, whoever it follows.
        let counts = run(&mut lights, START, Duration::from_secs(10));
        assert!((20..=26).contains(&counts["card"]), "one for each step: {counts:?}");
        lights.show(Some(&look("RainbowWave"))).unwrap();
        lights.own(&own(&[(LightPart::GraphicsCard, look("Static"))])).unwrap();
        assert!(!lights.moves(), "no light follows the one that moves");
        // Nothing is sent for a part while the core leaves the lights alone.
        lights.show(None).unwrap();
        assert!(!lights.moves());
        assert_eq!(lights.next(START + Duration::from_secs(20)), None);
    }

    #[test]
    fn who_keeps_saying_no_is_asked_less_and_less() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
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
    fn a_lamp_can_follow_all_of_it_or_one_part() {
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        let (card, memory) = (Follows::Part(LightPart::GraphicsCard), Follows::Part(LightPart::Memory));
        assert_eq!(lights.color_of(Follows::Pc), None);
        lights.are(&[device("card", PartKind::GraphicsCard, 1), device("ram", PartKind::Memory, 3)]);
        let paint = |color: &str, brightness| LightsLook { color: color.parse().unwrap(), brightness, ..look("Static") };
        lights.show(Some(&paint("#0000FF", 1.0))).unwrap();
        lights.own(&[(LightPart::GraphicsCard, paint("#FF0000", 1.0))].into()).unwrap();
        run(&mut lights, START, Duration::from_secs(1));
        let shows = |lights: &Lights, follows| lights.color_of(follows).map(|color| color.to_string());
        assert_eq!(shows(&lights, card).as_deref(), Some("#FF0000"));
        assert_eq!(shows(&lights, memory).as_deref(), Some("#0000FF"));
        assert_eq!(shows(&lights, Follows::Pc).as_deref(), Some("#5500FF"), "three blue lights and a red one");
        assert_eq!(shows(&lights, Follows::Part(LightPart::Pump)), None);

        // The lamp's own brightness counts, so a dim PC is no dim colour. One that is dark has none.
        lights.show(Some(&paint("#0000FF", 0.2))).unwrap();
        run(&mut lights, START * 2, Duration::from_secs(1));
        assert_eq!(shows(&lights, memory).as_deref(), Some("#0000FF"));
        lights.show(Some(&look("Off"))).unwrap();
        run(&mut lights, START * 3, Duration::from_secs(1));
        assert_eq!(shows(&lights, memory), None);
        lights.show(None).unwrap();
        assert_eq!(shows(&lights, card), None, "somebody else may set them now");
    }

    #[test]
    fn a_look_is_checked_before_it_is_used() {
        let bad = |look: LightsLook| Lights::check(&look).unwrap_err();
        assert_eq!(bad(look("Disco")), BadLook::Unknown);
        assert_eq!(bad(look("Music")), BadLook::NeedsReadings);
        assert_eq!(bad(LightsLook { speed: f64::NAN, ..look("Fire") }), BadLook::Setting(BadSetting::Speed));
        assert_eq!(bad(LightsLook { brightness: 1.5, ..look("Fire") }), BadLook::Setting(BadSetting::Brightness));
        let mut lights = Lights { memory_too: true, ..Lights::default() };
        lights.show(Some(&look("Fire"))).unwrap();
        lights.show(Some(&look("Disco"))).unwrap_err();
        assert!(lights.look.is_some(), "the old look stays");
    }
}
