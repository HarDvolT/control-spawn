//! What more than one fuzz target needs.

use std::borrow::Cow;

use serde_json::Value;

/// Our readers don't build serde_json to read fractions exactly, so one may come back a step off from what was written.
/// Equality is only checked without them.
pub fn has_fraction(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.is_f64(),
        Value::Array(items) => items.iter().any(has_fraction),
        Value::Object(map) => map.values().any(has_fraction),
        _ => false,
    }
}

/// For text from outside that a reader promises to make short and safe to show.
pub fn assert_shown(text: &str, longest: usize) {
    assert!(text.chars().count() <= longest, "text of {} characters, at most {longest}", text.chars().count());
    assert!(!text.chars().any(char::is_control), "a control character got through: {text:?}");
}

/// Seeds of binary protocols are kept as `hex:` text, so that a person can check what is in them.
pub fn unhex(data: &[u8]) -> Cow<'_, [u8]> {
    let Some(hex) = data.strip_prefix(b"hex:") else { return data.into() };
    let digits: Vec<u8> = hex.iter().filter_map(|b| char::from(*b).to_digit(16)).map(|d| d as u8).collect();
    digits.as_chunks::<2>().0.iter().map(|[high, low]| high << 4 | low).collect::<Vec<_>>().into()
}
