//! Reads JSON from a stranger. Each field is looked at on its own: a wrong one is `None`, the rest still counts.
//!
//! Nothing here returns a serde_json error, because those can quote the text they choked on.

use std::fmt;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::value::RawValue;

pub type Raw<'a> = Option<&'a RawValue>;

/// Room for a large home: we guess 2 to 3 KB for a lamp ([21] on the README's check list).
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most entries we keep from one list.
pub const MAX_ITEMS: usize = 1024;
const MAX_NAME: usize = 64;

pub fn text(body: &[u8]) -> Option<&str> {
    // Some programs put a newline or a space around their JSON.
    std::str::from_utf8(body).ok().map(|t| t.trim_matches([' ', '\t', '\r', '\n']))
}

/// serde would also read a struct from a list, or complain about a string by quoting it. So look at the first sign.
pub fn object<'a, T: Deserialize<'a>>(text: &'a str) -> Option<T> {
    if text.starts_with('{') { serde_json::from_str(text).ok() } else { None }
}

pub fn part<'a, T: Deserialize<'a>>(raw: Raw<'a>) -> Option<T> {
    object(raw?.get())
}

pub fn flag(raw: Raw) -> Option<bool> {
    serde_json::from_str(raw?.get()).ok()
}

/// Always a real number: serde_json refuses anything too big for an f64, and JSON has no NaN.
pub fn number(raw: Raw) -> Option<f64> {
    serde_json::from_str(raw?.get()).ok().filter(|n: &f64| n.is_finite())
}

pub fn whole(raw: Raw) -> Option<u64> {
    serde_json::from_str(raw?.get()).ok()
}

pub fn string(raw: Raw) -> Option<String> {
    serde_json::from_str(raw?.get()).ok()
}

/// A name for on screen: one line, no invisible signs that could turn the text around, and not too long.
pub fn name(raw: Raw) -> Option<String> {
    let text = string(raw)?;
    let seen: String = text.chars().filter(|c| !c.is_control() && !invisible(*c)).collect();
    let short: String = seen.trim().chars().take(MAX_NAME).collect();
    let short = short.trim_end();
    if short.is_empty() { None } else { Some(short.to_owned()) }
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// A list, cut off at `MAX_ITEMS`.
pub struct Items<'a> {
    pub kept: Vec<&'a RawValue>,
    pub more: bool,
}

pub fn items(raw: Raw<'_>) -> Option<Items<'_>> {
    list(raw?.get())
}

pub fn list(text: &str) -> Option<Items<'_>> {
    if text.starts_with('[') { serde_json::from_str(text).ok() } else { None }
}

impl<'de: 'a, 'a> Deserialize<'de> for Items<'a> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Items<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Items<'de>, A::Error> {
                let mut kept = Vec::new();
                while kept.len() < MAX_ITEMS {
                    match seq.next_element()? {
                        Some(item) => kept.push(item),
                        None => return Ok(Items { kept, more: false }),
                    }
                }
                let mut more = false;
                while seq.next_element::<IgnoredAny>()?.is_some() {
                    more = true;
                }
                Ok(Items { kept, more })
            }
        }
        from.deserialize_seq(Reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_short_visible_line() {
        let read = |json: &str| name(Some(&RawValue::from_string(json.to_owned()).unwrap()));
        assert_eq!(read(r#""  Fake\u0000 \u202Elamp\n ""#).as_deref(), Some("Fake lamp"));
        assert_eq!(read(&format!("{:?}", "é".repeat(5000))).unwrap(), "é".repeat(64));
        for bad in [r#""""#, r#"" \u200b ""#, "7", "null", "{}", r#""\ud800""#] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_list_is_cut_off_and_says_so() {
        let ones = |n: usize| format!("[{}]", vec!["1"; n].join(","));
        let (fits, long) = (ones(MAX_ITEMS), ones(MAX_ITEMS + 1));
        assert!(!list(&fits).unwrap().more);
        let cut = list(&long).unwrap();
        assert!(cut.more && cut.kept.len() == MAX_ITEMS);
        assert!(list("{}").is_none() && list("[1,").is_none());
    }
}
