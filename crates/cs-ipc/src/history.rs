//! What the window asks about the readings over time, and what the core answers. Every question has limits, and an
//! answer that breaks them is refused too.

use cs_model::DeviceId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// More than a chart has places for.
pub const MOST_POINTS: u16 = 1000;
/// In seconds. Nothing older is kept.
pub const LONGEST_RANGE: u64 = 90 * 24 * 60 * 60;
/// The end of the year 9999.
pub const LATEST_TIME: u64 = 253_402_300_799;
/// In one [`HistoryList`].
pub const MOST_SERIES: usize = 512;
/// In bytes.
pub const LONGEST_SENSOR_NAME: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadHistory {
    #[error("a reading's name is 1 to 64 letters, numbers and signs, without spaces")]
    Name,
    #[error("a range ends after it starts, and is 90 days long at most")]
    Range,
    #[error("a chart has 1 to 1000 points")]
    Points,
    #[error("that isn't a chart")]
    Answer,
    #[error("too many readings")]
    TooMany,
}

/// The name of a reading of the PC itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SensorName(String);

impl SensorName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SensorName {
    type Error = BadHistory;
    fn try_from(name: String) -> Result<Self, BadHistory> {
        let fits = (1..=LONGEST_SENSOR_NAME).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_graphic());
        if fits { Ok(Self(name)) } else { Err(BadHistory::Name) }
    }
}

impl From<SensorName> for String {
    fn from(name: SensorName) -> Self {
        name.0
    }
}

/// What a device says about itself that is worth a line over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceReading {
    /// In percent.
    Battery,
    /// What a plug draws.
    Watts,
    /// How warm a plug is.
    PlugCelsius,
    /// A router's signal, 0 to 100.
    Signal,
    /// How many are connected to a router.
    Clients,
}

/// One line over time.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "camelCase", deny_unknown_fields)]
pub enum Series {
    Device { device: DeviceId, reading: DeviceReading },
    Pc { name: SensorName },
}

/// A question that says nothing but what it is. Anything in it is refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nothing {}

/// Whether readings are recorded from now on. What is there stays. Anything more is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keep {
    pub on: bool,
}

/// One series from `from` up to but not including `to`, in seconds since 1970, as at most `points` points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawRange")]
pub struct RangeAsk {
    series: Series,
    from: u64,
    to: u64,
    points: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRange {
    series: Series,
    from: u64,
    to: u64,
    points: u16,
}

fn range_fits(from: u64, to: u64) -> bool {
    from < to && to <= LATEST_TIME && to - from <= LONGEST_RANGE
}

impl RangeAsk {
    pub fn new(series: Series, from: u64, to: u64, points: u16) -> Result<Self, BadHistory> {
        if !range_fits(from, to) {
            return Err(BadHistory::Range);
        }
        if !(1..=MOST_POINTS).contains(&points) {
            return Err(BadHistory::Points);
        }
        Ok(Self { series, from, to, points })
    }
    pub fn series(&self) -> &Series {
        &self.series
    }
    pub fn from(&self) -> u64 {
        self.from
    }
    pub fn to(&self) -> u64 {
        self.to
    }
    pub fn points(&self) -> u16 {
        self.points
    }
}

impl TryFrom<RawRange> for RangeAsk {
    type Error = BadHistory;
    fn try_from(raw: RawRange) -> Result<Self, BadHistory> {
        Self::new(raw.series, raw.from, raw.to, raw.points)
    }
}

/// Lowest, highest and average of the readings in one point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spread {
    pub min: f32,
    pub max: f32,
    pub mean: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryPoint {
    pub start: u64,
    /// Not included.
    pub end: u64,
    /// None: nothing was read. Show nothing there, not 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Spread>,
    /// Nothing was recorded between the point before and this one.
    #[serde(default)]
    pub gap_before: bool,
    /// Something is missing inside this point too.
    #[serde(default)]
    pub gap_inside: bool,
}

/// The answer to `history.range`. It repeats what was asked, so an answer that comes late can't be taken for another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawChart")]
pub struct HistoryRange {
    pub series: Series,
    pub from: u64,
    pub to: u64,
    pub points: Vec<HistoryPoint>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChart {
    series: Series,
    from: u64,
    to: u64,
    points: Vec<HistoryPoint>,
}

impl TryFrom<RawChart> for HistoryRange {
    type Error = BadHistory;
    fn try_from(raw: RawChart) -> Result<Self, BadHistory> {
        let RawChart { series, from, to, points } = raw;
        if !range_fits(from, to) {
            return Err(BadHistory::Range);
        }
        if points.len() > usize::from(MOST_POINTS) {
            return Err(BadHistory::Points);
        }
        // A point can reach a little past the range: it is as long as the buckets it was made of.
        let sound = |p: &HistoryPoint| {
            let spread = |v: Spread| v.min.is_finite() && v.max.is_finite() && v.min <= v.mean && v.mean <= v.max;
            p.start < p.end && p.start < to && p.end > from && p.end <= LATEST_TIME + LONGEST_RANGE && p.values.is_none_or(spread)
        };
        if !points.iter().all(sound) || !points.windows(2).all(|two| two[0].start <= two[1].start) {
            return Err(BadHistory::Answer);
        }
        Ok(Self { series, from, to, points })
    }
}

/// The answer to `history.list`, `history.keep` and `history.deleteAll`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawList")]
pub struct HistoryList {
    /// Readings are recorded.
    pub on: bool,
    /// What the history takes on disk.
    pub bytes: u64,
    /// What there is something of.
    pub series: Vec<Series>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawList {
    on: bool,
    bytes: u64,
    series: Vec<Series>,
}

impl TryFrom<RawList> for HistoryList {
    type Error = BadHistory;
    fn try_from(raw: RawList) -> Result<Self, BadHistory> {
        if raw.series.len() > MOST_SERIES {
            return Err(BadHistory::TooMany);
        }
        Ok(Self { on: raw.on, bytes: raw.bytes, series: raw.series })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::core::Ask;
    use crate::rpc::{Message, code};

    fn series() -> Value {
        json!({ "of": "device", "device": "com.example.plug:1", "reading": "watts" })
    }
    fn range() -> Value {
        json!({ "series": series(), "from": 1000, "to": 2000, "points": 250 })
    }

    #[test]
    fn history_requests_read_back_as_they_were_written() {
        for (method, params) in [
            ("history.list", json!({})),
            ("history.range", range()),
            ("history.range", json!({ "series": { "of": "pc", "name": "cpu" }, "from": 0, "to": LONGEST_RANGE, "points": 1 })),
            ("history.keep", json!({ "on": false })),
            ("history.deleteAll", json!({})),
        ] {
            let ask = Ask::from_request(method, params.clone()).unwrap();
            assert_eq!(ask.into_request(1), Message::Request { id: 1, method: method.into(), params });
        }
    }

    #[test]
    fn a_wrong_history_request_is_refused() {
        let refused = |method: &str, params: Value| {
            let code = Ask::from_request(method, params.clone()).map_err(|error| error.code);
            assert_eq!(code, Err(code::INVALID_PARAMS), "{method} {params}");
        };
        for method in ["history.list", "history.deleteAll"] {
            refused(method, json!({ "from": 1 }));
            refused(method, json!(7));
        }
        refused("history.keep", json!({}));
        refused("history.keep", json!({ "on": "yes" }));
        refused("history.keep", json!({ "on": true, "days": 400 }));
        for (name, wrong) in [
            ("from", json!(2000)),
            ("from", json!(-1)),
            ("to", json!(LATEST_TIME + 1)),
            ("to", json!(1001 + LONGEST_RANGE)),
            ("points", json!(0)),
            ("points", json!(MOST_POINTS + 1)),
            ("points", json!(1.5)),
            ("series", json!("cpu")),
            ("series", json!({ "of": "program", "name": "game.exe" })),
            ("series", json!({ "of": "pc", "name": "" })),
            ("series", json!({ "of": "pc", "name": "two words" })),
            ("series", json!({ "of": "pc", "name": "x".repeat(LONGEST_SENSOR_NAME + 1) })),
            ("series", json!({ "of": "pc", "name": "cpu", "more": 1 })),
            ("series", json!({ "of": "device", "device": "no colon", "reading": "watts" })),
            ("series", json!({ "of": "device", "device": "com.example.plug:1", "reading": "name" })),
            ("more", json!(1)),
        ] {
            let mut params = range();
            params[name] = wrong;
            refused("history.range", params);
        }
        for name in ["series", "from", "to", "points"] {
            let mut params = range();
            params.as_object_mut().unwrap().remove(name);
            refused("history.range", params);
        }
        assert_eq!(Ask::from_request("history.all", json!({})).unwrap_err().code, code::METHOD_NOT_FOUND);
    }

    #[test]
    fn a_wrong_chart_is_refused() {
        let line = r#"{"series":{"of":"pc","name":"cpu"},"from":10,"to":20,"points":[{"start":11,"end":12,"values":{"min":1.0,"max":3.0,"mean":2.0},"gapBefore":false,"gapInside":false},{"start":15,"end":16,"gapBefore":true,"gapInside":false}]}"#;
        let chart: HistoryRange = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&chart).unwrap(), line);
        for (right, wrong) in [
            (r#""from":10"#, r#""from":20"#),
            (r#""mean":2.0"#, r#""mean":4.0"#),
            (r#""max":3.0"#, r#""max":1e400"#),
            (r#""start":11,"end":12"#, r#""start":12,"end":12"#),
            (r#""start":15"#, r#""start":9"#),
            (r#""start":15,"end":16"#, r#""start":20,"end":21"#),
            (r#""gapBefore":true"#, r#""gapBefore":1"#),
            (r#""gapBefore":true"#, r#""program":"game.exe""#),
            (r#""from":10"#, r#""more":1,"from":10"#),
        ] {
            assert!(serde_json::from_str::<HistoryRange>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
        let point = HistoryPoint { start: 11, end: 12, values: None, gap_before: false, gap_inside: false };
        let many = HistoryRange { points: vec![point; usize::from(MOST_POINTS) + 1], ..chart };
        assert!(serde_json::from_value::<HistoryRange>(serde_json::to_value(many).unwrap()).is_err());
    }

    #[test]
    fn a_wrong_list_is_refused() {
        let line = r#"{"on":true,"bytes":12,"series":[{"of":"device","device":"com.example.mouse:1","reading":"battery"}]}"#;
        let list: HistoryList = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&list).unwrap(), line);
        for (right, wrong) in [
            (r#""on":true,"#, ""),
            (r#""bytes":12"#, r#""bytes":-1"#),
            (r#""battery""#, r#""secrets""#),
            (r#""on":true"#, r#""on":true,"more":1"#),
        ] {
            assert!(serde_json::from_str::<HistoryList>(&line.replace(right, wrong)).is_err(), "{wrong}");
        }
        let many = HistoryList { series: vec![list.series[0].clone(); MOST_SERIES + 1], ..list };
        assert!(serde_json::from_value::<HistoryList>(serde_json::to_value(many).unwrap()).is_err());
    }
}
