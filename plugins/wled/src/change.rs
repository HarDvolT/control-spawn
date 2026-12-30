use serde_json::{Map, Value, json};

use crate::request::post_state;
use crate::{Brightness, Colour, Done, Info, Light, Request};

/// What a change is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    /// On/off and brightness go to the main switch. Colour and effect go to every segment, selected or not.
    WholeLight,
    /// One segment, by its number.
    Segment(u8),
}

/// What should be different. Everything not named here stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    on: Option<bool>,
    brightness: Option<Brightness>,
    colour: Option<Colour>,
    effect: Option<u8>,
}

/// Why no message was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ChangeError {
    #[error("nothing to change")]
    Nothing,
    #[error("the light has no segment {0}")]
    NoSegment(u8),
    #[error("it isn't known which segments the light has")]
    SegmentsUnknown,
    #[error("the light's effects weren't read yet")]
    EffectsUnknown,
    #[error("the light has no effect {0}")]
    NoEffect(u8),
    #[error("these LEDs can't show this colour, or it isn't known whether they can")]
    ColourNotPossible,
}

impl Change {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    /// Unconfirmed: a light that is off may go on by this. Add [`Change::on`] to be sure of either.
    pub fn brightness(mut self, brightness: Brightness) -> Self {
        self.brightness = Some(brightness);
        self
    }

    /// Only the first colour. The effect stays, and many effects show little of it. For a plain colour, also choose
    /// the effect "Solid".
    pub fn colour(mut self, colour: Colour) -> Self {
        self.colour = Some(colour);
        self
    }

    /// An effect's number, from [`Effects`](crate::Effects).
    pub fn effect(mut self, id: u8) -> Self {
        self.effect = Some(id);
        self
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// This change, with a newer one on top. Where both say something, the newer one wins.
    pub fn then(self, newer: Self) -> Self {
        Self {
            on: newer.on.or(self.on),
            brightness: newer.brightness.or(self.brightness),
            colour: newer.colour.or(self.colour),
            effect: newer.effect.or(self.effect),
        }
    }

    /// What is left after a newer change to the whole light. That one doesn't touch a segment's own switch or brightness.
    pub(crate) fn under_whole(mut self, newer: &Self) -> Self {
        self.colour = self.colour.filter(|_| newer.colour.is_none());
        self.effect = self.effect.filter(|_| newer.effect.is_none());
        self
    }
}

impl Light {
    /// Builds the message for a change. It only names segments and effects this controller reported, so use a fresh
    /// reading. Colour for the whole light skips segments that can't show it, and is an error when none can.
    ///
    /// By the docs, any change to a segment also ends a picture that was drawn on it LED by LED.
    pub fn set(&self, target: Target, change: &Change) -> Result<Request<Done>, ChangeError> {
        if change.is_empty() {
            return Err(ChangeError::Nothing);
        }
        if let Some(id) = change.effect {
            let known = self.effects().ok_or(ChangeError::EffectsUnknown)?;
            known.get(id).ok_or(ChangeError::NoEffect(id))?;
        }
        let mut body = Map::new();
        // Every segment is named by its number. Without one, WLED would pick by order or by what is selected.
        let segments = match target {
            Target::Segment(id) => {
                self.state().segment(id).ok_or(ChangeError::NoSegment(id))?;
                let mut segment = switch(change);
                look(&mut segment, id, change, self.info());
                if change.colour.is_some() && !segment.contains_key("col") {
                    return Err(ChangeError::ColourNotPossible);
                }
                vec![numbered(segment, id)]
            }
            Target::WholeLight => {
                body = switch(change);
                self.every_segment(change)?
            }
        };
        if !segments.is_empty() {
            body.insert("seg".into(), segments.into());
        }
        Ok(post_state(&body.into()))
    }

    fn every_segment(&self, change: &Change) -> Result<Vec<Value>, ChangeError> {
        if change.colour.is_none() && change.effect.is_none() {
            return Ok(vec![]);
        }
        if !self.state().all_segments_known() {
            return Err(ChangeError::SegmentsUnknown);
        }
        let (mut list, mut coloured) = (vec![], false);
        for id in self.state().segments().iter().map(|s| s.id()) {
            let mut segment = Map::new();
            look(&mut segment, id, change, self.info());
            coloured |= segment.contains_key("col");
            if !segment.is_empty() {
                list.push(numbered(segment, id));
            }
        }
        if change.colour.is_some() && !coloured { Err(ChangeError::ColourNotPossible) } else { Ok(list) }
    }
}

// The names below are all that is ever sent, together with "seg". tests/messages.rs has its own list and compares.

fn switch(change: &Change) -> Map<String, Value> {
    let mut to = Map::new();
    if let Some(on) = change.on {
        to.insert("on".into(), on.into());
    }
    if let Some(brightness) = change.brightness {
        to.insert("bri".into(), brightness.get().into());
    }
    to
}

/// Adds effect and colour. Leaves the colour out if the segment can't show it.
fn look(to: &mut Map<String, Value>, segment: u8, change: &Change, info: &Info) {
    if let Some(effect) = change.effect {
        to.insert("fx".into(), effect.into());
    }
    let Some(colour) = change.colour else { return };
    let ([red, green, blue, white], has_white) = (colour.channels(), info.has_white(segment));
    let channels = match white {
        0 if info.has_colour(segment) == Some(false) => return,
        // The docs don't say what three numbers do to the white light, so where there is one, it gets its own number.
        _ if has_white == Some(true) => json!([red, green, blue, white]),
        0 => json!([red, green, blue]),
        _ => return,
    };
    // Unconfirmed: a list of one leaves the second and third colour alone.
    to.insert("col".into(), json!([channels]));
}

fn numbered(mut segment: Map<String, Value>, id: u8) -> Value {
    segment.insert("id".into(), id.into());
    segment.into()
}
