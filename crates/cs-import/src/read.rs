//! Walks through the parsed text, keeps what is good and writes down what isn't.

use std::cell::RefCell;
use std::fmt;
use std::net::IpAddr;

use cs_model::Rgb;
use thiserror::Error;

use crate::json::{self, BadText, Node, Number};

/// A file with more problems than this is only counted from there on.
const MAX_NOTES: usize = 500;
/// The longest name of a device or a part that C# accepts.
pub const MAX_ID: usize = 256;

/// What one file gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Import<T> {
    /// `None` when the text as a whole was no use. The one note says why.
    pub value: Option<T>,
    pub notes: Vec<Note>,
    /// Problems beyond the ones in `notes`.
    pub more_notes: usize,
}

/// Something that wasn't taken over. It never quotes the file, because a password can sit in the wrong place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// Where, such as `lamps[0].brightness`. Entries with a name of their own are counted from 0 too, because such a name
    /// can be a device's address. Empty for the whole file.
    pub at: String,
    pub why: Why,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", if self.at.is_empty() { "the file" } else { &self.at }, self.why)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Error)]
pub enum Why {
    #[error("this isn't a readable settings file")]
    NotReadable,
    #[error("the file is too big")]
    TooBig,
    #[error("a newer version of Control Spawn wrote this")]
    NewerVersion,
    #[error("this should be another kind of value")]
    WrongType,
    #[error("a value is missing")]
    Missing,
    #[error("the number is outside the allowed range")]
    OutOfRange,
    #[error("this version doesn't know this choice")]
    UnknownChoice,
    #[error("the text can't be used here")]
    BadText,
    #[error("this isn't a colour like #RRGGBB")]
    BadColor,
    #[error("this isn't a date and time")]
    BadTime,
    #[error("a palette needs 2 to 6 colours in order")]
    BadPalette,
    #[error("a fan curve needs exactly 8 good points, each warmer than the one before")]
    BadCurve,
    #[error("this isn't allowed here")]
    NotAllowed,
    #[error("this doesn't match the rest of the entry")]
    Mismatch,
    #[error("this is in the file twice")]
    Duplicate,
    #[error("there are too many entries, so the last ones were left out")]
    TooMany,
    #[error("there is a setting here that this version doesn't know")]
    UnknownSetting,
    #[error("this looks like a password or a key, so it was left out unread")]
    Secret,
    /// Nothing went wrong. The new app dropped this setting on purpose.
    #[error("the new version doesn't use this any more")]
    NoLongerUsed,
}

pub type Read<T> = Result<T, Why>;

#[derive(Default)]
struct Notes {
    list: Vec<Note>,
    more: usize,
}

pub fn import<T>(text: &str, read: impl FnOnce(&Node, &At) -> Option<T>) -> Import<T> {
    let notes = RefCell::default();
    let at = At { notes: &notes, path: String::new() };
    let value = match json::parse(text) {
        Ok(node) => read(&node, &at),
        Err(why) => {
            at.note(match why {
                BadText::NotJson => Why::NotReadable,
                BadText::TooBig => Why::TooBig,
            });
            None
        }
    };
    let Notes { list, more } = notes.into_inner();
    Import { value, notes: list, more_notes: more }
}

/// A place in the file.
#[derive(Clone)]
pub struct At<'c> {
    notes: &'c RefCell<Notes>,
    path: String,
}

impl At<'_> {
    pub fn note(&self, why: Why) {
        let mut notes = self.notes.borrow_mut();
        if notes.list.len() < MAX_NOTES {
            notes.list.push(Note { at: self.path.clone(), why });
        } else {
            notes.more += 1;
        }
    }

    /// How many notes there are. More after reading than before means that something was left out.
    pub fn count(&self) -> usize {
        let notes = self.notes.borrow();
        notes.list.len() + notes.more
    }

    fn field(&self, name: &str) -> Self {
        let path = if self.path.is_empty() { name.to_owned() } else { format!("{}.{name}", self.path) };
        Self { notes: self.notes, path }
    }

    fn item(&self, index: usize) -> Self {
        Self { notes: self.notes, path: format!("{}[{index}]", self.path) }
    }

    pub fn keep<T>(&self, read: Read<T>) -> Option<T> {
        read.map_err(|why| self.note(why)).ok()
    }
}

/// An object with fixed field names.
pub struct Record<'n, 'c> {
    at: At<'c>,
    fields: &'n [(String, Node)],
    known: Vec<&'static str>,
    given_up: bool,
}

/// Reads an object. Whatever `read` didn't ask for is noted, but never looked at.
pub fn record<T>(node: &Node, at: &At, read: impl FnOnce(&mut Record) -> T) -> Option<T> {
    let Node::Map(fields) = node else {
        at.note(Why::WrongType);
        return None;
    };
    let mut record = Record { at: at.clone(), fields, known: Vec::new(), given_up: false };
    let value = read(&mut record);
    if record.given_up {
        return Some(value);
    }
    let unknown = || fields.iter().map(|(n, _)| n).filter(|n| !record.known.iter().any(|k| k.eq_ignore_ascii_case(n)));
    // One note of each kind is enough, and the name itself stays out of it.
    if unknown().any(|n| is_secret(n)) {
        at.note(Why::Secret);
    }
    if unknown().any(|n| !is_secret(n)) {
        at.note(Why::UnknownSetting);
    }
    Some(value)
}

fn is_secret(name: &str) -> bool {
    let name: String = name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    ["token", "passw", "secret", "session", "credential", "cookie", "apikey", "privatekey", "psk"]
        .iter()
        .any(|word| name.contains(word))
}

impl<'n, 'c> Record<'n, 'c> {
    /// C# ignores upper and lower case in names, and takes the last one when a name is there twice.
    pub fn field(&mut self, name: &'static str) -> Field<'n, 'c> {
        self.known.push(name);
        let at = self.at.field(name);
        let mut found = self.fields.iter().rev().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, node)| node);
        let node = found.next();
        if found.next().is_some() {
            at.note(Why::Duplicate);
        }
        Field { node, at }
    }

    /// Values that C# writes but works out again by itself.
    pub fn ignore(&mut self, names: &[&'static str]) {
        self.known.extend(names);
    }

    /// The object isn't ours to read, so its other fields say nothing.
    pub fn ignore_rest(&mut self) {
        self.given_up = true;
    }

    /// Settings that the new version dropped on purpose.
    pub fn dropped(&mut self, names: &[&'static str]) {
        for name in names {
            let field = self.field(name);
            if field.node.is_some() {
                field.at.note(Why::NoLongerUsed);
            }
        }
    }

    /// As [`At::count`].
    pub fn notes(&self) -> usize {
        self.at.count()
    }

    pub fn note_at(&self, name: &str, why: Why) {
        self.at.field(name).note(why);
    }
}

pub struct Field<'n, 'c> {
    node: Option<&'n Node>,
    at: At<'c>,
}

impl<'n> Field<'n, '_> {
    /// `null` is a normal way to say "nothing" here.
    pub fn nullable(mut self) -> Self {
        self.node = self.node.filter(|n| !matches!(n, Node::Null));
        self
    }

    /// The entry makes little sense without it.
    pub fn required(self) -> Self {
        if self.node.is_none() {
            self.at.note(Why::Missing);
        }
        self
    }

    pub fn is_there(&self) -> bool {
        self.node.is_some()
    }

    /// One value.
    pub fn read<T>(self, read: impl FnOnce(&'n Node) -> Read<T>) -> Option<T> {
        self.at.keep(read(self.node?))
    }

    /// Something with parts, which writes its own notes.
    pub fn with<T>(self, read: impl FnOnce(&'n Node, &At) -> Option<T>) -> Option<T> {
        read(self.node?, &self.at)
    }
}

/// A list. Entries that are no good are left out.
pub fn list<T>(node: &Node, at: &At, max: usize, read: impl Fn(&Node, &At) -> Option<T>) -> Option<Vec<T>> {
    Some(places(node, at, max, read)?.into_iter().flatten().collect())
}

/// A list in which the place of each entry counts. One that is no good leaves a gap.
pub fn places<T>(node: &Node, at: &At, max: usize, read: impl Fn(&Node, &At) -> Option<T>) -> Option<Vec<Option<T>>> {
    let Node::List(items) = node else {
        at.note(Why::WrongType);
        return None;
    };
    if items.len() > max {
        at.note(Why::TooMany);
    }
    Some(items.iter().take(max).enumerate().map(|(i, item)| read(item, &at.item(i))).collect())
}

/// An object whose names are the user's or a device's. Keeps the order of the file.
pub fn pairs<K: PartialEq, V>(
    node: &Node,
    at: &At,
    max: usize,
    key: impl Fn(&str) -> Read<K>,
    read: impl Fn(&Node, &At) -> Option<V>,
) -> Option<Vec<(K, V)>> {
    let Node::Map(fields) = node else {
        at.note(Why::WrongType);
        return None;
    };
    if fields.len() > max {
        at.note(Why::TooMany);
    }
    let mut found: Vec<(K, V)> = Vec::new();
    for (i, (name, node)) in fields.iter().take(max).enumerate() {
        let at = at.item(i);
        let Some(name) = at.keep(key(name)) else { continue };
        let Some(value) = read(node, &at) else { continue };
        // The last one wins, as in C#.
        if let Some(old) = found.iter_mut().find(|(k, _)| *k == name) {
            at.note(Why::Duplicate);
            old.1 = value;
        } else {
            found.push((name, value));
        }
    }
    Some(found)
}

pub fn flag(node: &Node) -> Read<bool> {
    if let Node::Bool(b) = node { Ok(*b) } else { Err(Why::WrongType) }
}

fn number(node: &Node) -> Read<Number> {
    match node {
        Node::Number(n) => Ok(*n),
        Node::Text(t) => json::number(t).ok_or(Why::WrongType),
        _ => Err(Why::WrongType),
    }
}

/// A number from `min` to `max`, both included.
pub fn within(min: f64, max: f64) -> impl Fn(&Node) -> Read<f64> {
    move |node| {
        let value = number(node)?.value;
        // `1e999` becomes infinite, and stays out even where the range has no end.
        if value.is_finite() && value >= min && value <= max { Ok(value) } else { Err(Why::OutOfRange) }
    }
}

pub fn any_number(node: &Node) -> Read<f64> {
    within(f64::MIN, f64::MAX)(node)
}

/// A whole number from `min` to `max`, both included.
pub fn whole<T: TryFrom<i64>>(min: i64, max: i64) -> impl Fn(&Node) -> Read<T> {
    move |node| in_range(number(node)?.whole, min, max)
}

/// The same for a name such as `"3"`.
pub fn whole_key<T: TryFrom<i64>>(min: i64, max: i64) -> impl Fn(&str) -> Read<T> {
    move |text| in_range(json::number(text).ok_or(Why::WrongType)?.whole, min, max)
}

fn in_range<T: TryFrom<i64>>(value: Option<i64>, min: i64, max: i64) -> Read<T> {
    value.filter(|v| (min..=max).contains(v)).and_then(|v| v.try_into().ok()).ok_or(Why::OutOfRange)
}

/// A choice from a fixed list. C# writes the name, and also reads the number of its place in the list.
pub fn choice<T: Copy>(names: &'static [(&'static str, T)]) -> impl Fn(&Node) -> Read<T> {
    move |node| match node {
        Node::Text(t) => choice_key(names)(t),
        Node::Number(n) => {
            let place = n.whole.and_then(|n| usize::try_from(n).ok());
            place.and_then(|n| names.get(n)).map(|(_, value)| *value).ok_or(Why::UnknownChoice)
        }
        _ => Err(Why::WrongType),
    }
}

pub fn choice_key<T: Copy>(names: &'static [(&'static str, T)]) -> impl Fn(&str) -> Read<T> {
    move |text| {
        let place = text.trim().parse::<usize>().ok().and_then(|n| names.get(n));
        let found = names.iter().find(|(name, _)| name.eq_ignore_ascii_case(text.trim())).or(place);
        found.map(|(_, value)| *value).ok_or(Why::UnknownChoice)
    }
}

pub fn color(node: &Node) -> Read<Rgb> {
    raw_text(node)?.parse().map_err(|_| Why::BadColor)
}

pub fn raw_text(node: &Node) -> Read<&str> {
    if let Node::Text(t) = node { Ok(t) } else { Err(Why::WrongType) }
}

/// Text for people to read, up to `max` letters.
pub fn text(max: usize) -> impl Fn(&Node) -> Read<String> {
    move |node| text_key(max)(raw_text(node)?)
}

pub fn text_key(max: usize) -> impl Fn(&str) -> Read<String> {
    move |text| {
        if looks_like_token(text) {
            return Err(Why::Secret);
        }
        id_key(max)(text)
    }
}

/// For places where an empty text is how C# says "not set".
pub fn maybe_empty(max: usize) -> impl Fn(&Node) -> Read<Option<String>> {
    move |node| if raw_text(node)?.is_empty() { Ok(None) } else { text(max)(node).map(Some) }
}

/// The name that a device or a part goes by inside the app.
pub fn id(node: &Node) -> Read<String> {
    id_key(MAX_ID)(raw_text(node)?)
}

pub fn id_key(max: usize) -> impl Fn(&str) -> Read<String> {
    move |text| {
        let good = !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control);
        if good { Ok(text.to_owned()) } else { Err(Why::BadText) }
    }
}

/// Mi Home tokens are 32 hex digits. One of those in a name or an address was pasted into the wrong box.
fn looks_like_token(text: &str) -> bool {
    let text = text.trim();
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A name or an address on the network, without a port, a user name or a path.
pub fn host(node: &Node) -> Read<String> {
    let host = text(253)(node)?;
    let label = |l: &str| {
        (1..=63).contains(&l.len()) && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') && !l.starts_with('-')
    };
    let name = || host.strip_suffix('.').unwrap_or(&host).split('.').all(label);
    if host.parse::<IpAddr>().is_ok() || name() { Ok(host) } else { Err(Why::BadText) }
}

/// Makes an enum together with the names C# writes, in C#'s order.
macro_rules! choices {
    ($(#[$about:meta])* $name:ident { $($(#[$note:meta])* $value:ident = $text:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($(#[$note])* $value),+ }
        impl $name {
            pub(crate) const NAMES: &[(&str, Self)] = &[$(($text, Self::$value)),+];
        }
    };
}
pub(crate) use choices;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_there_twice_gives_the_last_one_and_a_note() {
        let got = import(r#"{"On":true,"on":false}"#, |n, at| record(n, at, |r| r.field("on").read(flag)));
        assert_eq!(got.value, Some(Some(false)));
        assert_eq!(got.notes, [Note { at: "on".into(), why: Why::Duplicate }]);
        let got = import(r#"{"a":1,"b":2,"a":3}"#, |n, at| pairs(n, at, 9, id_key(9), |n, at| at.keep(whole::<u8>(0, 9)(n))));
        assert_eq!(got.value, Some(vec![("a".into(), 3), ("b".into(), 2)]));
        assert_eq!(got.notes, [Note { at: "[2]".into(), why: Why::Duplicate }]);
    }

    #[test]
    fn notes_stop_at_a_limit_but_keep_counting() {
        let text = format!("[{}0]", "null,".repeat(MAX_NOTES + 20));
        let got = import(&text, |n, at| list(n, at, 9999, |n, at| at.keep(any_number(n))));
        assert_eq!((got.value.unwrap().len(), got.notes.len(), got.more_notes), (1, MAX_NOTES, 20));
    }

    #[test]
    fn numbers_and_choices_read_as_in_csharp() {
        let n = |text: &str| json::parse(text).ok().unwrap();
        assert_eq!(whole::<u8>(0, 100)(&n("\"60\"")), Ok(60));
        assert_eq!(whole::<u8>(0, 100)(&n("60.0")), Err(Why::OutOfRange));
        assert_eq!(any_number(&n("1e999")), Err(Why::OutOfRange));
        assert_eq!(any_number(&n("\"NaN\"")), Err(Why::WrongType));
        assert_eq!(flag(&n("1")), Err(Why::WrongType));
        const ABC: &[(&str, char)] = &[("Aa", 'a'), ("Bb", 'b')];
        for (text, want) in [("\"bb\"", Ok('b')), ("1", Ok('b')), ("\"0\"", Ok('a')), ("2", Err(Why::UnknownChoice))] {
            assert_eq!(choice(ABC)(&n(text)), want, "{text}");
        }
        assert_eq!(choice(ABC)(&n("-1")), Err(Why::UnknownChoice));
    }

    #[test]
    fn hosts_are_plain_names_or_addresses() {
        let read = |text: &str| host(&Node::Text(text.into()));
        for good in ["192.0.2.7", "2001:db8::1", "router.example", "lamp_1"] {
            assert_eq!(read(good).as_deref(), Ok(good));
        }
        for bad in ["", " ", "a b", "user:pass@router.example", "http://router.example", "192.0.2.7:80", "a..b", "-x"] {
            assert_eq!(read(bad), Err(Why::BadText), "{bad}");
        }
        assert_eq!(read("00112233445566778899aabbccddeeff"), Err(Why::Secret));
    }
}
