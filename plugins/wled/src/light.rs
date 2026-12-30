use std::collections::BTreeSet;

use serde_json::Value;

use crate::text::clean;
use crate::{Brightness, Colour, ReplyError};

/// The docs name 16 to 64 segments, depending on the chip. We keep no more than that.
pub const MAX_SEGMENTS: usize = 64;
/// `fxcount` is a byte in the docs, so an effect's number is one too.
const MAX_EFFECTS: usize = 256;
const LONGEST_NAME: usize = 64;
const LONGEST_VERSION: usize = 32;

/// One WLED controller, as it described itself. A `None` anywhere means unknown: missing, or a value that makes no sense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Light {
    info: Info,
    state: State,
    effects: Option<Effects>,
}

impl Light {
    pub(crate) fn from_json(reply: &Value) -> Result<Self, ReplyError> {
        let part = |name| reply.get(name).ok_or(ReplyError::NotWled);
        Ok(Self { info: Info::from_json(part("info")?)?, state: State::from_json(part("state")?)?, effects: None })
    }

    /// Adds the effect names. They must come from the same controller: numbers differ between firmware versions.
    pub fn with_effects(mut self, mut effects: Effects) -> Self {
        if let Some(count) = self.info.effect_count {
            effects.0.retain(|e| e.id < count);
        }
        self.effects = Some(effects);
        self
    }

    /// Takes over a newer state of the same controller. If the owner moved segments around, use
    /// [`read_light`](crate::read_light) instead: it also tells which colours a segment can show.
    pub fn update(&mut self, state: State) {
        self.state = state;
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// `None` until [`Light::with_effects`] was called.
    pub fn effects(&self) -> Option<&Effects> {
        self.effects.as_ref()
    }
}

/// What the controller is. Its answer also holds the network address, hardware address and Wi-Fi details. Those identify
/// the owner's home, and nothing here needs them, so they are never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    name: Option<String>,
    version: Option<String>,
    led_count: Option<u16>,
    effect_count: Option<u8>,
    live: Option<bool>,
    /// `leds.rgbw`: every LED has a separate white light. Outdated in the docs, but older firmware has nothing else.
    rgbw: Option<bool>,
    /// `leds.seglc`: what each segment can show, by segment number.
    abilities: Vec<Option<u8>>,
}

impl Info {
    fn from_json(info: &Value) -> Result<Self, ReplyError> {
        // Every version in the docs has these two. The brand can't be used: only standard builds say "WLED" there.
        let (Some(version), Some(leds)) = (info.get("ver"), info.get("leds")) else { return Err(ReplyError::NotWled) };
        let abilities = leds.get("seglc").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        Ok(Self {
            name: info.get("name").and_then(Value::as_str).and_then(|n| clean(n, LONGEST_NAME)),
            version: version.as_str().and_then(|v| clean(v, LONGEST_VERSION)),
            // The docs say 1 to 1200 in one place and speak of 4000 in another, so only the absurd is dropped.
            led_count: number(leds, "count").and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0),
            effect_count: byte(info, "fxcount").filter(|n| *n > 0),
            live: flag(info, "live"),
            rgbw: flag(leds, "rgbw"),
            abilities: abilities.iter().take(MAX_SEGMENTS).map(as_byte).collect(),
        })
    }

    /// The name the owner gave it, cleaned for display. Anyone can choose any name, so never treat it as proof.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn led_count(&self) -> Option<u16> {
        self.led_count
    }

    /// Another program is sending it live pictures, so a change may not be visible.
    pub fn is_live(&self) -> Option<bool> {
        self.live
    }

    /// Whether this segment can show colours.
    pub fn has_colour(&self, segment: u8) -> Option<bool> {
        self.ability(segment).map(|bits| bits & 0b01 != 0)
    }

    /// Whether this segment's LEDs have a separate white light.
    pub fn has_white(&self, segment: u8) -> Option<bool> {
        self.ability(segment).map(|bits| bits & 0b10 != 0).or(self.rgbw)
    }

    fn ability(&self, segment: u8) -> Option<u8> {
        self.abilities.get(usize::from(segment)).copied().flatten()
    }
}

/// What the light shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    on: Option<bool>,
    brightness: Option<Brightness>,
    main: Option<u8>,
    segments: Vec<Segment>,
    complete: bool,
}

impl State {
    pub(crate) fn from_json(state: &Value) -> Result<Self, ReplyError> {
        // Two of the three main fields. One alone, such as "on", is common in other devices' answers.
        if ["on", "bri", "seg"].iter().filter(|key| state.get(key).is_some()).count() < 2 {
            return Err(ReplyError::NotWled);
        }
        let (segments, complete) = segments(state);
        Ok(Self {
            on: flag(state, "on"),
            brightness: brightness(state),
            main: byte(state, "mainseg"),
            segments,
            complete,
        })
    }

    pub fn on(&self) -> Option<bool> {
        self.on
    }

    /// While the light is off, this is the brightness it will have when it goes on.
    pub fn brightness(&self) -> Option<Brightness> {
        self.brightness
    }

    /// The parts of the strip, lowest number first. Each has its own colour and effect.
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn segment(&self, id: u8) -> Option<&Segment> {
        self.segments.iter().find(|s| s.id == id)
    }

    /// False when the controller listed no segments, or one we couldn't read or keep. "The whole light" is then unknown.
    pub fn all_segments_known(&self) -> bool {
        self.complete
    }

    /// The segment whose colour stands for the whole light where only one can be shown. WLED does the same: the first
    /// selected one, or else the main one.
    pub fn shown(&self) -> Option<&Segment> {
        // One we couldn't read may be selected too, so there is no telling which is first.
        if !self.complete || self.segments.iter().any(|s| s.selected.is_none()) {
            return None;
        }
        self.segments.iter().find(|s| s.selected == Some(true)).or_else(|| self.segment(self.main?))
    }
}

/// One part of the strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    id: u8,
    on: Option<bool>,
    brightness: Option<Brightness>,
    colour: Option<Colour>,
    effect: Option<u8>,
    selected: Option<bool>,
}

impl Segment {
    fn from_json(id: u8, segment: &Value) -> Self {
        Self {
            id,
            on: flag(segment, "on"),
            brightness: brightness(segment),
            colour: segment.get("col").and_then(|c| c.get(0)).and_then(colour),
            effect: byte(segment, "fx"),
            selected: flag(segment, "sel"),
        }
    }

    pub fn id(&self) -> u8 {
        self.id
    }

    /// The segment's own switch. It is dark anyway while the whole light is off.
    pub fn on(&self) -> Option<bool> {
        self.on
    }

    /// The segment's own brightness, on top of the light's. `None` also for 0, which is no brightness we can name.
    pub fn brightness(&self) -> Option<Brightness> {
        self.brightness
    }

    /// Its first colour. What the LEDs really show depends on the effect: "Rainbow" ignores it.
    pub fn colour(&self) -> Option<Colour> {
        self.colour
    }

    /// The number of its effect. [`Effects::get`] has the name.
    pub fn effect(&self) -> Option<u8> {
        self.effect
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    id: u8,
    name: String,
}

impl Effect {
    pub fn id(&self) -> u8 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The effects this controller really has. Numbers can be missing in between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effects(Vec<Effect>);

impl Effects {
    pub(crate) fn from_json(reply: &Value) -> Result<Self, ReplyError> {
        let names = reply.as_array().ok_or(ReplyError::NotWled)?.iter().take(MAX_EFFECTS);
        let effects: Vec<_> = (0..=u8::MAX)
            .zip(names)
            .filter_map(|(id, name)| Some(Effect { id, name: clean(name.as_str()?, LONGEST_NAME)? }))
            // Reserved: this build doesn't have the effect and would show "Solid" instead.
            .filter(|effect| !matches!(effect.name.as_str(), "RSVD" | "-"))
            .collect();
        if effects.is_empty() { Err(ReplyError::NotWled) } else { Ok(Self(effects)) }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.0.iter()
    }

    pub fn get(&self, id: u8) -> Option<&Effect> {
        self.0.iter().find(|e| e.id == id)
    }
}

/// The segments we can use, and whether that is all of them.
fn segments(state: &Value) -> (Vec<Segment>, bool) {
    let Some(list) = state.get("seg").and_then(Value::as_array).filter(|list| !list.is_empty()) else {
        return (vec![], false);
    };
    // Unconfirmed: the docs' own sample answer has no numbers. We then count them, as the docs do for messages to WLED.
    let counted = list.iter().all(|s| s.is_object() && s.get("id").is_none());
    let (mut found, mut complete) = (Vec::new(), list.len() <= MAX_SEGMENTS);
    for (place, segment) in (0u8..).zip(list.iter().take(MAX_SEGMENTS)) {
        // An empty stretch is a deleted segment.
        if let (Some(start), Some(stop)) = (number(segment, "start"), number(segment, "stop"))
            && stop <= start
        {
            continue;
        }
        let id = if counted { Some(place) } else { byte(segment, "id") };
        match id.filter(|id| usize::from(*id) < MAX_SEGMENTS) {
            Some(id) => found.push(Segment::from_json(id, segment)),
            None => complete = false,
        }
    }
    // Two with the same number: we can't tell which one is real, so neither is used.
    let (mut seen, mut twice) = (BTreeSet::new(), BTreeSet::new());
    twice.extend(found.iter().map(|s| s.id).filter(|id| !seen.insert(*id)));
    found.retain(|s| !twice.contains(&s.id));
    found.sort_by_key(|s| s.id);
    complete &= twice.is_empty() && !found.is_empty();
    (found, complete)
}

fn number(from: &Value, key: &str) -> Option<u64> {
    from.get(key)?.as_u64()
}

fn as_byte(value: &Value) -> Option<u8> {
    value.as_u64()?.try_into().ok()
}

fn byte(from: &Value, key: &str) -> Option<u8> {
    as_byte(from.get(key)?)
}

fn flag(from: &Value, key: &str) -> Option<bool> {
    from.get(key)?.as_bool()
}

fn brightness(from: &Value) -> Option<Brightness> {
    byte(from, "bri").and_then(Brightness::new)
}

fn colour(value: &Value) -> Option<Colour> {
    let part = |i: usize| as_byte(value.get(i)?);
    match value.as_array()?.len() {
        3 => Some(Colour::rgb(part(0)?, part(1)?, part(2)?)),
        4 => Some(Colour::rgbw(part(0)?, part(1)?, part(2)?, part(3)?)),
        _ => None,
    }
}
