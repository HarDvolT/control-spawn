//! `cooks.json`: what the air fryer made. Only a list to look at. Nothing here can start it.

use crate::read::*;
use crate::time::{Timestamp, timestamp};

choices! {
    CookEnd {
        Finished = "Finished",
        /// Stopped before the time was up.
        Ended = "Ended",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cook {
    /// When the app first saw it cooking. It may have started earlier.
    pub since: Timestamp,
    pub ended: Timestamp,
    /// °C.
    pub temperature: Option<f64>,
    pub minutes: Option<f64>,
    pub end: Option<CookEnd>,
}

/// By the fryer's id, newest first. Today's app keeps 20 for each.
pub fn cooks(text: &str) -> Import<Vec<(String, Vec<Cook>)>> {
    import(text, |node, at| {
        pairs(node, at, 256, id_key(MAX_ID), |node, at| {
            list(node, at, 100, |node, at| {
                record(node, at, |r| {
                    let since = r.field("observedSince").required().read(timestamp);
                    let ended = r.field("endedAt").required().read(timestamp);
                    let temperature = r.field("targetTemperature").nullable().read(within(0.0, 1000.0));
                    let minutes = r.field("targetMinutes").nullable().read(within(0.0, 100_000.0));
                    let end = r.field("outcome").read(choice(CookEnd::NAMES));
                    Some(Cook { since: since?, ended: ended?, temperature, minutes, end })
                })?
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_cook_leaves_the_rest() {
        let got = cooks(
            r#"{"appliance:9001":[
                {"observedSince":"2026-05-01T18:00:00+02:00","endedAt":"2026-05-01T18:15:00+02:00","targetTemperature":200,"targetMinutes":15,"outcome":"Finished"},
                {"observedSince":"yesterday","endedAt":"2026-05-01T18:15:00+02:00","outcome":"Ended"},
                {"observedSince":"2026-04-01T18:00:00+02:00","endedAt":"2026-04-01T18:05:00+02:00","outcome":"Burnt"}]}"#,
        );
        let all = &got.value.unwrap()[0].1;
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].temperature, all[0].end), (Some(200.0), Some(CookEnd::Finished)));
        assert_eq!((all[1].temperature, all[1].end), (None, None));
        let notes: Vec<_> = got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect();
        assert_eq!(notes, [("[0][1].observedSince", Why::BadTime), ("[0][2].outcome", Why::UnknownChoice)]);
    }
}
