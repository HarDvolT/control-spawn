//! Fan settings, carried over as plain data.
//!
//! **Nothing here has been checked for safety, and nothing here can set a fan.** Only the guardian may use these values, after
//! its own checks (`cs-fan-logic`). A curve is taken over whole or not at all: no point is moved, clamped or made up. Where a
//! value is missing the guardian picks its own default. It must never read "missing" as "slow".

use crate::json::Node;
use crate::read::*;
use crate::time::{Timestamp, timestamp};

choices! {
    FanMode { Silent = "Silent", Standard = "Standard", Turbo = "Turbo", Full = "Full", Custom = "Custom" }
}
choices! {
    FanResponse { Fast = "Fast", Normal = "Normal", Calm = "Calm", Slow = "Slow" }
}
choices! {
    TemperatureSource { Cpu = "Cpu", Motherboard = "Motherboard", Gpu = "Gpu", Maximum = "Maximum" }
}

/// The two groups that today's app knows.
const GROUPS: [&str; 2] = ["Radiator", "Case fans"];
/// Header 7 is the pump, which always runs at full speed and has no settings.
const HEADERS: i64 = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanPoint {
    /// °C, 0 to 120.
    pub temperature: f64,
    /// 0 to 100.
    pub percent: f64,
}

/// What one fan, or one group, was set to. Not checked and not applied.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedFan {
    pub mode: Option<FanMode>,
    pub source: Option<TemperatureSource>,
    /// The fan's own curve, for [`FanMode::Custom`].
    pub curve: Option<[FanPoint; 8]>,
    pub response: Option<FanResponse>,
    /// Degrees the temperature has to move before the speed changes, 0 to 10.
    pub hold: Option<f64>,
    /// Silent, Standard and Turbo as reshaped for this fan.
    pub profiles: Vec<(FanMode, [FanPoint; 8])>,
    /// Something in this entry couldn't be read, so it isn't all of what the user had.
    pub damaged: bool,
}

/// All fan settings of the service. Not checked and not applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedFans {
    /// "Radiator" and "Case fans".
    pub groups: Option<Vec<(String, SavedFan)>>,
    /// By number on the board, 1 to 6.
    pub headers: Option<Vec<(u8, SavedFan)>>,
    /// Silent, Standard and Turbo as reshaped for every fan.
    pub profiles: Option<Vec<(FanMode, [FanPoint; 8])>>,
    /// Something in one of the three couldn't be read.
    pub damaged: bool,
}

pub fn saved_fans(r: &mut Record) -> SavedFans {
    let before = r.notes();
    let group = |name: &str| if GROUPS.contains(&name) { Ok(name.to_owned()) } else { Err(Why::NotAllowed) };
    let mut fans = SavedFans {
        groups: r.field("fans").with(|n, at| pairs(n, at, 16, group, fan)),
        headers: r.field("headerFans").with(|n, at| pairs(n, at, 16, whole_key(1, HEADERS), fan)),
        profiles: r.field("fanProfiles").with(profiles),
        damaged: false,
    };
    fans.damaged = r.notes() > before;
    fans
}

fn fan(node: &Node, at: &At) -> Option<SavedFan> {
    let before = at.count();
    let mut fan = record(node, at, |r| SavedFan {
        mode: r.field("mode").read(choice(FanMode::NAMES)),
        source: r.field("source").read(choice(TemperatureSource::NAMES)),
        curve: r.field("points").nullable().with(curve),
        response: r.field("response").read(choice(FanResponse::NAMES)),
        hold: r.field("hold").read(within(0.0, 10.0)),
        profiles: r.field("profiles").nullable().with(profiles).unwrap_or_default(),
        damaged: false,
    })?;
    if fan.mode == Some(FanMode::Custom) && fan.curve.is_none() && at.count() == before {
        at.note(Why::Missing);
    }
    fan.damaged = at.count() > before;
    Some(fan)
}

fn profiles(node: &Node, at: &At) -> Option<Vec<(FanMode, [FanPoint; 8])>> {
    // Full is flat by definition, and Custom belongs to one fan.
    let editable = |name: &str| match choice_key(FanMode::NAMES)(name)? {
        FanMode::Full | FanMode::Custom => Err(Why::NotAllowed),
        mode => Ok(mode),
    };
    pairs(node, at, 16, editable, curve)
}

fn curve(node: &Node, at: &At) -> Option<[FanPoint; 8]> {
    let before = at.count();
    let points = list(node, at, 64, |node, at| {
        record(node, at, |r| {
            Some(FanPoint {
                temperature: r.field("temperature").required().read(within(0.0, 120.0))?,
                percent: r.field("percent").required().read(within(0.0, 100.0))?,
            })
        })?
    })?;
    // One bad point spoils the curve. Leaving only that point out would draw a different line, perhaps a slower one.
    let warmer = points.windows(2).all(|pair| pair[0].temperature < pair[1].temperature);
    match <[FanPoint; 8]>::try_from(points) {
        Ok(points) if warmer && at.count() == before => Some(points),
        _ => {
            at.note(Why::BadCurve);
            None
        }
    }
}

/// What "Measure" found out about one fan. Not checked and not applied.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredFan {
    pub points: Vec<RpmPoint>,
    /// The lowest percentage at which the fan still turned. Today's app keeps every curve a little above it. When it is `None`
    /// the fan's limit isn't known, which is no reason to go lower.
    pub stops_below: Option<f64>,
    pub measured: Option<Timestamp>,
    /// Something in this entry couldn't be read. Measure again.
    pub damaged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RpmPoint {
    pub percent: f64,
    /// 0 is a real answer here: the fan stood still.
    pub rpm: f64,
}

/// `fan-rpm.json`: how fast each fan turned, by header number.
pub fn fan_rpm(text: &str) -> Import<Vec<(u8, MeasuredFan)>> {
    import(text, |node, at| pairs(node, at, 16, whole_key(1, 7), measured))
}

fn measured(node: &Node, at: &At) -> Option<MeasuredFan> {
    let before = at.count();
    let point = |node: &Node, at: &At| {
        record(node, at, |r| {
            Some(RpmPoint {
                percent: r.field("percent").required().read(within(0.0, 100.0))?,
                rpm: r.field("rpm").required().read(within(0.0, 100_000.0))?,
            })
        })?
    };
    let mut fan = record(node, at, |r| MeasuredFan {
        points: r.field("points").required().with(|n, at| list(n, at, 64, point)).unwrap_or_default(),
        stops_below: r.field("stopsBelow").nullable().read(within(0.0, 100.0)),
        measured: r.field("measured").read(timestamp),
        damaged: false,
    })?;
    fan.damaged = at.count() > before;
    Some(fan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(change: impl Fn(usize) -> Option<&'static str>) -> String {
        let point = |i: usize| {
            change(i).map_or_else(|| format!(r#"{{"temperature":{},"percent":{}}}"#, 30 + i * 8, 20 + i * 10), str::to_owned)
        };
        format!("[{}]", (0..8).map(point).collect::<Vec<_>>().join(","))
    }
    fn read(text: &str) -> Import<SavedFans> {
        import(text, |n, at| record(n, at, saved_fans))
    }

    #[test]
    fn a_curve_comes_over_whole_or_not_at_all() {
        let got = read(&format!(r#"{{"fans":{{"Radiator":{{"mode":"Custom","points":{}}}}}}}"#, points(|_| None)));
        assert!(got.notes.is_empty(), "{:?}", got.notes);
        let fan = &got.value.unwrap().groups.unwrap()[0].1;
        assert_eq!(fan.curve.unwrap()[7], FanPoint { temperature: 86.0, percent: 90.0 });
        assert!(!fan.damaged);

        for bad in [
            r#"{"temperature":54}"#,
            r#"{"temperature":54,"percent":101}"#,
            r#"{"temperature":54,"percent":-1}"#,
            r#"{"temperature":46,"percent":50}"#,
            r#"{"temperature":54,"percent":null}"#,
            r#"{"temperature":54,"percent":50},{"temperature":55,"percent":50}"#,
            "null",
        ] {
            let text = points(|i| (i == 3).then_some(bad));
            let got = read(&format!(r#"{{"fans":{{"Radiator":{{"mode":"Custom","points":{text},"hold":3}}}}}}"#));
            assert!(got.notes.iter().any(|n| n.why == Why::BadCurve && n.at == "fans[0].points"), "{bad}: {:?}", got.notes);
            let fans = got.value.unwrap();
            let fan = &fans.groups.as_ref().unwrap()[0].1;
            assert_eq!((fan.curve, fan.hold, fan.damaged, fans.damaged), (None, Some(3.0), true, true), "{bad}");
        }
    }

    #[test]
    fn a_bad_fan_leaves_the_others_and_is_marked() {
        let got = read(
            r#"{"fans":{"Radiator":{"mode":"Quietest","source":"Gpu"},"Case fans":{"mode":"Turbo"},"Pump":{"mode":"Silent"}},
                "headerFans":{"2":{"mode":"Full"},"7":{"mode":"Silent"},"x":{},"3":5},"fanProfiles":{"Full":[],"Silent":[]}}"#,
        );
        let fans = got.value.unwrap();
        let groups = fans.groups.unwrap();
        assert_eq!((groups[0].1.mode, groups[0].1.source, groups[0].1.damaged), (None, Some(TemperatureSource::Gpu), true));
        assert_eq!((groups[1].1.mode, groups[1].1.damaged, groups.len()), (Some(FanMode::Turbo), false, 2));
        assert_eq!(fans.headers.unwrap().iter().map(|(n, _)| *n).collect::<Vec<_>>(), [2]);
        assert_eq!(fans.profiles, Some(vec![]));
        let notes: Vec<_> = got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect();
        assert_eq!(
            notes,
            [
                ("fans[0].mode", Why::UnknownChoice),
                ("fans[2]", Why::NotAllowed),
                ("headerFans[1]", Why::OutOfRange),
                ("headerFans[2]", Why::WrongType),
                ("headerFans[3]", Why::WrongType),
                ("fanProfiles[0]", Why::NotAllowed),
                ("fanProfiles[1]", Why::BadCurve),
            ]
        );
    }

    #[test]
    fn custom_without_a_curve_is_said_out_loud() {
        let got = read(r#"{"fans":{"Radiator":{"mode":"Custom"}}}"#);
        assert_eq!(got.notes, [Note { at: "fans[0]".into(), why: Why::Missing }]);
    }

    #[test]
    fn reads_measured_speeds() {
        let got = fan_rpm(
            r#"{"1":{"points":[{"percent":100,"rpm":1810},{"percent":15,"rpm":0}],"stopsBelow":20,"measured":"2026-05-01T10:00:00+02:00"},
                "2":{"points":[{"percent":100}],"stopsBelow":"low"}}"#,
        );
        let fans = got.value.unwrap();
        assert_eq!((fans[0].1.points.len(), fans[0].1.stops_below, fans[0].1.damaged), (2, Some(20.0), false));
        assert_eq!((fans[1].1.points.len(), fans[1].1.stops_below, fans[1].1.damaged), (0, None, true));
    }
}
