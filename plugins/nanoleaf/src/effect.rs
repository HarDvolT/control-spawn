/// The most effects we keep from a list. Our own limit, like [`LONGEST_NAME`].
pub const MAX_EFFECTS: usize = 256;
/// In characters.
pub const LONGEST_NAME: usize = 64;

/// The name of a saved effect, as the panels listed it. Only reading [`read_effects`](crate::read_effects) makes one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EffectName(String);

impl EffectName {
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// The saved effects, in the panels' order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effects(Vec<EffectName>);

impl Effects {
    /// A name has to go back to the panels letter for letter, so one we wouldn't show is left out, not cleaned.
    pub(crate) fn from_names<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let saved = names.filter(|name| matches!(Shown::from_name(name), Some(Shown::Saved(_))));
        Self(saved.take(MAX_EFFECTS).map(|name| EffectName(name.to_owned())).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = &EffectName> {
        self.0.iter()
    }

    pub fn find(&self, name: &str) -> Option<&EffectName> {
        self.0.iter().find(|effect| effect.0 == name)
    }
}

/// What the panels say they are showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// A saved effect. [`Effects::find`] has the one to select it again.
    Saved(String),
    /// The three reserved names. They aren't saved effects and can't be selected.
    Static,
    Dynamic,
    Solid,
}

impl Shown {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "*Static*" => Some(Self::Static),
            "*Dynamic*" => Some(Self::Dynamic),
            "*Solid*" => Some(Self::Solid),
            _ => readable(name).then(|| Self::Saved(name.to_owned())),
        }
    }
}

/// Names end up on screen and in logs: no control characters, nothing that turns the reading direction around or can't
/// be seen, and no novels.
fn readable(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= LONGEST_NAME
        && !name.chars().any(|c| c.is_control() || unseen(c))
}

fn unseen(c: char) -> bool {
    matches!(c,
        '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}
