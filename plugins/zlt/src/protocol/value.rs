//! Helpers for the router's loosely typed JSON: numbers often arrive as text, and "no value" is
//! often an empty string.

use serde_json::{Map, Value};

pub type Reply = Map<String, Value>;

/// The value as trimmed text. Missing values, lists and objects give an empty string.
pub fn text(data: &Reply, key: &str) -> String {
    data.get(key).map(scalar_text).unwrap_or_default().trim().to_owned()
}

/// The first of several possible names that holds some text.
pub fn first_text(data: &Reply, keys: &[&str]) -> Option<String> {
    keys.iter().map(|key| text(data, key)).find(|value| !value.is_empty())
}

pub fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => String::new(),
    }
}

/// A real number, or `None`. "NaN" and "Infinity" are not readings.
pub fn number(data: &Reply, key: &str) -> Option<f64> {
    match data.get(key)? {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) => parse_number(text),
        _ => None,
    }
}

pub fn first_number(data: &Reply, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| number(data, key))
}

pub fn parse_number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|value| value.is_finite())
}

/// Whole numbers only: "3" parses, "3.0" doesn't.
pub fn integer(data: &Reply, key: &str) -> Option<i64> {
    match data.get(key)? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// True only for the JSON literal `false`. A missing value is not false.
pub fn is_false(data: &Reply, key: &str) -> bool {
    data.get(key) == Some(&Value::Bool(false))
}

/// Text from the router that is safe to show: no control characters, and never very long.
pub fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply(value: Value) -> Reply {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn numbers_arrive_as_text_or_as_numbers() {
        let data = reply(json!({"a": " -14.0 ", "b": -92, "c": "", "d": null, "e": true, "f": "x"}));
        assert_eq!(number(&data, "a"), Some(-14.0));
        assert_eq!(number(&data, "b"), Some(-92.0));
        for key in ["c", "d", "e", "f", "missing"] {
            assert_eq!(number(&data, key), None, "{key}");
        }
    }

    #[test]
    fn nan_and_infinity_are_not_readings() {
        for text in ["NaN", "Infinity", "-inf", "1e999"] {
            assert_eq!(parse_number(text), None, "{text}");
        }
    }

    #[test]
    fn integers_must_be_whole() {
        let data = reply(json!({"a": "3", "b": 4, "c": "3.0", "d": 3.5}));
        assert_eq!(integer(&data, "a"), Some(3));
        assert_eq!(integer(&data, "b"), Some(4));
        assert_eq!(integer(&data, "c"), None);
        assert_eq!(integer(&data, "d"), None);
    }

    #[test]
    fn shown_text_has_no_control_characters() {
        assert_eq!(printable("ok\u{1b}[2J\r\n"), "ok[2J");
        assert_eq!(printable(&"x".repeat(500)).len(), 120);
    }
}
