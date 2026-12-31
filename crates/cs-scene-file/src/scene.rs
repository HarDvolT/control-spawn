//! `scene.json`. Unknown fields are ignored. Everything known is checked.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, MapAccess, Visitor};

use crate::files::{check_path, is_device};
use crate::picture::Format;
use crate::{Error, MAX_JSON, MAX_SIDE, SCHEMA};

/// The deepest real scene has 5 levels.
const MAX_NESTING: usize = 8;
const MAX_CHOICES: usize = 8;
const MAX_VALUES: usize = 8;
const MAX_LOOKS: usize = 32;
const MAX_LAYERS: usize = 32;
const MAX_MARKS: usize = 64;
const MAX_LABELS: usize = 32;
const MAX_WORD: usize = 64;
const MAX_TITLE: usize = 80;
const MAX_STRIP: u8 = 16;
const MAX_LEDS: u16 = 512;
const MAX_FIRST: u16 = 4095;

/// What a part of the picture follows. The link to a real light group is in the user's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Role {
    FansFront,
    FansBack,
    FansTop,
    FansBottom,
    Cooler,
    Memory,
    Gpu,
    Board,
    /// `strip.1` and up.
    Strip(u8),
}

impl TryFrom<String> for Role {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        const UNKNOWN: &str = "unknown part of a PC";
        Ok(match text.as_str() {
            "fans.front" => Role::FansFront,
            "fans.back" => Role::FansBack,
            "fans.top" => Role::FansTop,
            "fans.bottom" => Role::FansBottom,
            "cooler" => Role::Cooler,
            "memory" => Role::Memory,
            "gpu" => Role::Gpu,
            "board" => Role::Board,
            other => {
                let number = other.strip_prefix("strip.").ok_or(UNKNOWN)?;
                let n: u8 = number.parse().map_err(|_| UNKNOWN)?;
                // Only one way to write each, so `strip.01` isn't a second strip 1.
                if n == 0 || n > MAX_STRIP || n.to_string() != number {
                    return Err(UNKNOWN);
                }
                Role::Strip(n)
            }
        })
    }
}

/// A scene that passed every check.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub licence: Option<String>,
    /// Width and height of the finished picture.
    pub size: [u32; 2],
    pub kind: Kind,
    pub labels: Vec<Label>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Rendered layers, one look for each choice of colour, cooler and so on.
    Drawn { choices: BTreeMap<String, Vec<String>>, looks: Vec<Look> },
    /// The user's photo with marks on it.
    Photo { base: String, darken: f32, marks: Vec<Mark> },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Look {
    /// One value for every choice.
    #[serde(default, deserialize_with = "unique")]
    pub when: BTreeMap<String, String>,
    pub base: String,
    #[serde(default)]
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Layer {
    pub follows: Role,
    pub mask: String,
    /// Which light each pixel belongs to.
    #[serde(default)]
    pub leds: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Ring,
    Strip,
}

/// Places and sizes are parts of the picture, 0 to 1.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Mark {
    pub shape: Shape,
    pub at: [f32; 2],
    pub size: [f32; 2],
    /// Degrees.
    #[serde(default)]
    pub turn: f32,
    pub follows: Role,
    /// Without it the whole mark has one colour.
    #[serde(default)]
    pub leds: Option<u16>,
    #[serde(default)]
    pub first: u16,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Label {
    pub part: Role,
    pub at: [f32; 2],
}

#[derive(Deserialize)]
struct Version {
    schema: u64,
}

#[derive(Deserialize)]
struct Which {
    kind: WhichKind,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum WhichKind {
    Drawn,
    Photo,
}

#[derive(Deserialize)]
struct Common {
    id: String,
    name: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    licence: Option<String>,
    size: [u32; 2],
    #[serde(default)]
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Drawn {
    #[serde(default, deserialize_with = "unique")]
    choices: BTreeMap<String, Vec<String>>,
    looks: Vec<Look>,
}

#[derive(Deserialize)]
struct Photo {
    base: String,
    #[serde(default)]
    darken: f32,
    #[serde(default)]
    marks: Vec<Mark>,
}

/// JSON objects where a name may come only once. A plain map would keep the last and say nothing.
fn unique<'de, D, V>(deserializer: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = map.next_entry::<String, V>()? {
                if out.insert(key, value).is_some() {
                    return Err(de::Error::custom("the same name twice"));
                }
            }
            Ok(out)
        }
    }

    deserializer.deserialize_map(Unique(PhantomData))
}

fn from_text<T: DeserializeOwned>(text: &str) -> Result<T, Error> {
    serde_json::from_str(text).map_err(|e| Error::Json {
        line: e.line(),
        column: e.column(),
        // The message may quote the file, so it is cut and stripped of hidden characters.
        message: e.to_string().chars().take(160).map(|c| if hidden(c) { ' ' } else { c }).collect(),
    })
}

/// How deep objects and lists go, counted before the JSON is read.
fn too_deep(text: &str) -> bool {
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for byte in text.bytes() {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_NESTING {
                    return true;
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

fn need(good: bool, field: &'static str, why: &'static str) -> Result<(), Error> {
    if good { Ok(()) } else { Err(Error::Field { field, why }) }
}

/// Characters that turn the writing around, break the line or can't be seen. The two joiners (U+200C and U+200D) stay:
/// some languages and emoji need them.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{FEFF}')
        || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}')
        || matches!(c, '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// Allowed in a name, but a name of nothing else looks empty.
fn blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{200C}' | '\u{200D}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}')
        || matches!(c, '\u{FE00}'..='\u{FE0F}')
}

/// Text that is shown to a person: something to see, not long, and nothing hidden.
fn title(text: &str, field: &'static str) -> Result<(), Error> {
    need(!text.chars().all(blank) && text.chars().count() <= MAX_TITLE, field, "is empty or too long")?;
    need(!text.chars().any(hidden), field, "has hidden characters")
}

/// Ids and choices. The app may make a folder of an id, so it is a safe name everywhere.
fn word(text: &str, field: &'static str) -> Result<(), Error> {
    let plain = text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    need(!text.is_empty() && text.len() <= MAX_WORD && plain, field, "may hold only a to z, digits and -")?;
    need(!is_device(text), field, "is a name Windows keeps for a device")
}

fn picture(path: &str, field: &'static str) -> Result<(), Error> {
    check_path(path)?;
    need(Format::of_name(path).is_some(), field, "must name a PNG or a JPEG")
}

/// Also refuses numbers that aren't finite.
fn share(value: f32) -> bool {
    (0.0..=1.0).contains(&value)
}

impl Scene {
    pub fn parse(bytes: &[u8]) -> Result<Scene, Error> {
        if !u64::try_from(bytes.len()).is_ok_and(|len| len <= MAX_JSON) {
            return Err(Error::TooBig { what: "scene.json", limit: MAX_JSON });
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Damaged("scene.json isn't UTF-8 text"))?;
        // Windows editors like to put this mark in front.
        let text = text.trim_start_matches('\u{feff}');
        need(text.trim_start().starts_with('{'), "the file", "must be one object")?;
        need(!too_deep(text), "the file", "is nested too deeply")?;
        // The schema comes first: what a newer app means by the rest is not for us to guess.
        let schema = from_text::<Version>(text)?.schema;
        if schema > SCHEMA {
            return Err(Error::Newer(schema));
        }
        need(schema == SCHEMA, "schema", "must be 1")?;
        let which = from_text::<Which>(text)?.kind;
        let common: Common = from_text(text)?;
        let kind = match which {
            WhichKind::Drawn => {
                let drawn: Drawn = from_text(text)?;
                Kind::Drawn { choices: drawn.choices, looks: drawn.looks }
            }
            WhichKind::Photo => {
                let photo: Photo = from_text(text)?;
                Kind::Photo { base: photo.base, darken: photo.darken, marks: photo.marks }
            }
        };
        let Common { id, name, author, licence, size, labels } = common;
        let scene = Scene { id, name, author, licence, size, kind, labels };
        scene.check()?;
        Ok(scene)
    }

    /// Every picture the scene names.
    pub fn pictures(&self) -> BTreeSet<&str> {
        match &self.kind {
            Kind::Drawn { looks, .. } => looks
                .iter()
                .flat_map(|look| {
                    let layers = look.layers.iter().flat_map(|l| [Some(&l.mask), l.leds.as_ref()]);
                    [Some(&look.base)].into_iter().chain(layers).flatten()
                })
                .map(String::as_str)
                .collect(),
            Kind::Photo { base, .. } => BTreeSet::from([base.as_str()]),
        }
    }

    /// The pictures whose pixel values number the lights.
    pub(crate) fn led_maps(&self) -> BTreeSet<&str> {
        match &self.kind {
            Kind::Drawn { looks, .. } => looks.iter().flat_map(|look| &look.layers).filter_map(|l| l.leds.as_deref()).collect(),
            Kind::Photo { .. } => BTreeSet::new(),
        }
    }

    fn check(&self) -> Result<(), Error> {
        word(&self.id, "id")?;
        title(&self.name, "name")?;
        for (text, field) in [(&self.author, "author"), (&self.licence, "licence")] {
            if let Some(text) = text {
                title(text, field)?;
            }
        }
        need(self.size.iter().all(|s| (1..=MAX_SIDE).contains(s)), "size", "must be 1 to 4096 on each side")?;
        need(self.labels.len() <= MAX_LABELS, "labels", "are too many")?;
        need(self.labels.iter().all(|l| l.at.into_iter().all(share)), "labels.at", "must be 0 to 1")?;
        match &self.kind {
            Kind::Drawn { choices, looks } => check_drawn(choices, looks),
            Kind::Photo { base, darken, marks } => {
                picture(base, "base")?;
                need(share(*darken), "darken", "must be 0 to 1")?;
                need(marks.len() <= MAX_MARKS, "marks", "are too many")?;
                marks.iter().try_for_each(check_mark)
            }
        }
    }
}

fn check_drawn(choices: &BTreeMap<String, Vec<String>>, looks: &[Look]) -> Result<(), Error> {
    need(choices.len() <= MAX_CHOICES, "choices", "are too many")?;
    for (name, values) in choices {
        word(name, "choices")?;
        need((1..=MAX_VALUES).contains(&values.len()), "choices", "need 1 to 8 values each")?;
        let mut seen = BTreeSet::new();
        for value in values {
            word(value, "choices")?;
            need(seen.insert(value), "choices", "have a value twice")?;
        }
    }
    need((1..=MAX_LOOKS).contains(&looks.len()), "looks", "must be 1 to 32")?;
    let mut seen = BTreeSet::new();
    for look in looks {
        let known = look.when.iter().all(|(name, value)| choices.get(name).is_some_and(|v| v.contains(value)));
        need(known && look.when.len() == choices.len(), "looks.when", "must pick one value of every choice")?;
        need(seen.insert(&look.when), "looks.when", "is the same for two looks")?;
        picture(&look.base, "looks.base")?;
        need(look.layers.len() <= MAX_LAYERS, "looks.layers", "are too many")?;
        for layer in &look.layers {
            picture(&layer.mask, "looks.layers.mask")?;
            if let Some(leds) = &layer.leds {
                picture(leds, "looks.layers.leds")?;
                let png = Format::of_name(leds) == Some(Format::Png);
                need(png, "looks.layers.leds", "must name a PNG, as a JPEG changes the numbers")?;
            }
        }
    }
    Ok(())
}

fn check_mark(mark: &Mark) -> Result<(), Error> {
    need(mark.at.into_iter().all(share), "marks.at", "must be 0 to 1")?;
    need(mark.size.into_iter().all(|s| share(s) && s > 0.0), "marks.size", "must be more than 0, up to 1")?;
    need((-360.0..=360.0).contains(&mark.turn), "marks.turn", "must be -360 to 360")?;
    need(mark.leds.is_none_or(|n| (1..=MAX_LEDS).contains(&n)), "marks.leds", "must be 1 to 512")?;
    need(mark.first <= MAX_FIRST, "marks.first", "is too large")?;
    need(mark.leds.is_some() || mark.first == 0, "marks.first", "needs leds")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{DRAWN, PHOTO};
    use proptest::prelude::*;

    fn parse(text: &str) -> Result<Scene, Error> {
        Scene::parse(text.as_bytes())
    }

    fn refused(good: &str, from: &str, to: &str) -> Error {
        assert!(good.contains(from), "{from}");
        parse(&good.replacen(from, to, 1)).unwrap_err()
    }

    #[test]
    fn both_examples_of_the_spec_are_read() {
        let drawn = parse(DRAWN).unwrap();
        assert_eq!(drawn.pictures().len(), 4);
        let Kind::Photo { marks, darken, .. } = parse(PHOTO).unwrap().kind else { panic!("not a photo") };
        assert_eq!((marks.len(), marks[0].leds, marks[1].leds), (2, Some(12), None));
        assert!((darken - 0.66).abs() < 0.001);
        assert!(parse(&format!("\u{feff}{PHOTO}")).is_ok());
        assert!(parse(&PHOTO.replacen('{', r#"{"new":{"field":1},"#, 1)).is_ok());
    }

    /// People copy it, so it has to be right.
    #[test]
    fn the_example_of_the_guide_is_read() {
        let guide = include_str!("../../../docs/rust/make-a-case.md");
        let example = guide.split("```json").nth(1).and_then(|rest| rest.split("```").next()).unwrap();
        assert_eq!(parse(example).unwrap().pictures().len(), 3);
    }

    #[test]
    fn a_newer_schema_is_refused_with_a_sentence() {
        let newer = refused(PHOTO, r#""schema": 1"#, r#""schema": 2"#);
        assert_eq!(newer, Error::Newer(2));
        assert!(newer.to_string().contains("Update Control Spawn"));
        // Even when the rest is nothing we know.
        assert_eq!(parse(r#"{"schema":7,"kind":"hologram"}"#), Err(Error::Newer(7)));
        for bad in [r#""schema": 0"#, r#""schema": -1"#, r#""schema": 1.5"#, r#""schema": "1""#, r#""x": 1"#] {
            refused(PHOTO, r#""schema": 1"#, bad);
        }
    }

    #[test]
    fn broken_text_is_refused() {
        for bad in ["", "{", "[1]", "null", "{}", &PHOTO[..PHOTO.len() - 2]] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(Scene::parse(&[0xFF, 0xFE, b'{']).is_err());
        let huge = format!("{}{PHOTO}", " ".repeat(MAX_JSON as usize));
        assert!(matches!(parse(&huge), Err(Error::TooBig { .. })));
        let deep = format!(r#""x":{}{},"#, "[".repeat(100_000), "]".repeat(100_000));
        let nested = PHOTO.replacen('{', &format!("{{{deep}"), 1);
        assert!(parse(&nested).is_err());
        assert!(too_deep("[[[[[[[[["));
        assert!(!too_deep(r#"{"a":"[[[[[[[[[[","b":"\"{{{{{{{{{"}"#));
    }

    #[test]
    fn every_field_of_a_photo_is_checked() {
        for (from, to) in [
            (r#""id": "my-photo""#, r#""id": "My Photo""#),
            (r#""id": "my-photo""#, r#""id": "../up""#),
            (r#""id": "my-photo""#, r#""id": "nul""#),
            (r#""name": "My PC""#, r#""name": "  ""#),
            (r#""name": "My PC""#, r#""name": "a\u202eb""#),
            (r#""name": "My PC""#, r#""name": "a\nb""#),
            (r#""name": "My PC""#, r#""name": "a\u061cb""#),
            (r#""name": "My PC""#, r#""name": "a\u2028b""#),
            (r#""name": "My PC""#, r#""name": "a\u200bb""#),
            (r#""name": "My PC""#, r#""name": "\u200d\u3164""#),
            (r#""kind": "photo""#, r#""kind": "video""#),
            (r#"[2160, 1560]"#, r#"[0, 1560]"#),
            (r#"[2160, 1560]"#, r#"[4097, 1560]"#),
            (r#"[2160, 1560]"#, r#"[2160, 1560, 1]"#),
            (r#""base": "photo.png""#, r#""base": "../photo.png""#),
            (r#""base": "photo.png""#, r#""base": "C:\\photo.png""#),
            (r#""base": "photo.png""#, r#""base": "photo.exe""#),
            (r#""darken": 0.66"#, r#""darken": 1.1"#),
            (r#""darken": 0.66"#, r#""darken": 1e999"#),
            (r#""darken": 0.66"#, r#""darken": NaN"#),
            (r#""shape": "ring""#, r#""shape": "star""#),
            (r#"[0.77, 0.17]"#, r#"[1.5, 0.17]"#),
            (r#"[0.77, 0.17]"#, r#"[-0.1, 0.17]"#),
            (r#"[0.021, 0.058]"#, r#"[0, 0.058]"#),
            (r#"[0.021, 0.058]"#, r#"[1e300, 0.058]"#),
            (r#""turn": 0"#, r#""turn": 361"#),
            (r#""follows": "fans.front""#, r#""follows": "fans.side""#),
            (r#""follows": "fans.front""#, r#""follows": "strip.0""#),
            (r#""follows": "fans.front""#, r#""follows": "strip.01""#),
            (r#""follows": "fans.front""#, r#""follows": "strip.17""#),
            (r#""leds": 12"#, r#""leds": 0"#),
            (r#""leds": 12"#, r#""leds": 513"#),
            (r#""leds": 12"#, r#""leds": -1"#),
            (r#""first": 0"#, r#""first": 4096"#),
            (r#""follows": "memory""#, r#""follows": "memory", "first": 3"#),
            (r#""id": "my-photo""#, r#""id": "my-photo", "id": "other""#),
        ] {
            refused(PHOTO, from, to);
        }
        assert!(parse(&PHOTO.replacen("fans.front", "strip.16", 1)).is_ok());
        assert!(parse(&PHOTO.replacen("My PC", r"a\u200cb", 1)).is_ok());
    }

    #[test]
    fn an_error_quotes_nothing_hidden() {
        // serde names an unknown kind as it stands in the file.
        let error = refused(PHOTO, r#""kind": "photo""#, r#""kind": "a\u202eb""#);
        let Error::Json { message, .. } = error else { panic!("{error:?}") };
        assert!(message.contains("unknown variant") && !message.contains('\u{202e}'), "{message:?}");
    }

    #[test]
    fn every_field_of_a_drawn_case_is_checked() {
        for (from, to) in [
            (r#""colour": "black", "cooler""#, r#""colour": "red", "cooler""#),
            (r#""colour": "black", "cooler""#, r#""cooler""#),
            (r#""colour": "black", "cooler""#, r#""size": "black", "cooler""#),
            (r#""colour": "black", "cooler""#, r#""colour": "black", "colour": "white", "cooler""#),
            (r#"["black", "white"]"#, r#"["black", "black"]"#),
            (r#"["black", "white"]"#, r#"[]"#),
            (r#""cooler": ["water", "air"] }"#, r#""cooler": ["water", "air"], "cooler": ["air"] }"#),
            (r#""base": "black-water/base.png""#, r#""base": "/base.png""#),
            (r#""mask": "black-water/front.png""#, r#""mask": "black-water\\front.png""#),
            (r#""leds": "black-water/front-leds.png""#, r#""leds": "con.png""#),
            (r#""leds": "black-water/front-leds.png""#, r#""leds": "black-water/front-leds.jpg""#),
            (r#"[0.58, 0.61]"#, r#"[0.58, 2]"#),
            (r#""part": "gpu""#, r#""part": "cpu""#),
        ] {
            refused(DRAWN, from, to);
        }
    }

    #[test]
    fn lists_are_limited() {
        let mark = r#"{"shape":"ring","at":[0,0],"size":[1,1],"follows":"gpu"}"#;
        let photo = |n: usize| {
            let marks = vec![mark; n].join(",");
            parse(&format!(r#"{{"schema":1,"id":"a","name":"a","kind":"photo","size":[1,1],"base":"a.png","marks":[{marks}]}}"#))
        };
        assert!(photo(MAX_MARKS).is_ok());
        assert!(photo(MAX_MARKS + 1).is_err());
        let drawn = |n: usize| {
            let looks = vec![r#"{"base":"a.png"}"#; n].join(",");
            parse(&format!(r#"{{"schema":1,"id":"a","name":"a","kind":"drawn","size":[1,1],"looks":[{looks}]}}"#))
        };
        assert!(drawn(1).is_ok());
        assert!(drawn(0).is_err());
        assert!(drawn(2).is_err(), "two looks for the same choice");
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
            let _ = Scene::parse(&bytes);
            let _ = Scene::parse(&[&b"{\"schema\":1,"[..], &bytes].concat());
        }

        #[test]
        fn a_damaged_good_scene_is_survived(
            photo in any::<bool>(), at in any::<prop::sample::Index>(), removed in 0..30usize, added in ".{0,8}",
        ) {
            let mut bytes = if photo { PHOTO } else { DRAWN }.as_bytes().to_vec();
            let at = at.index(bytes.len());
            let end = (at + removed).min(bytes.len());
            bytes.splice(at..end, added.bytes());
            let _ = Scene::parse(&bytes);
        }
    }
}
