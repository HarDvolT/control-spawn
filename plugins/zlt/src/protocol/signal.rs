//! Signal readings turned into ratings, a 0 to 100 score, bars and plain words.

use super::value::{Reply, integer, number, text};

/// Best first, so the larger one is the worse one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rating {
    Excellent,
    Good,
    Fair,
    Poor,
}

impl Rating {
    pub fn name(self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Fair => "Fair",
            Self::Poor => "Poor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// Signal strength, in dBm.
    Rsrp,
    /// Signal quality, in dB.
    Rsrq,
    /// Signal against noise, in dB.
    Sinr,
}

impl Metric {
    pub fn rate(self, value: Option<f64>) -> Option<Rating> {
        let value = value?;
        let (excellent, good, fair) = match self {
            Self::Rsrp => (-80.0, -90.0, -100.0),
            Self::Sinr => (20.0, 13.0, 0.0),
            Self::Rsrq => (-10.0, -15.0, -20.0),
        };
        Some(match value {
            v if v >= excellent => Rating::Excellent,
            v if v >= good => Rating::Good,
            v if v >= fair => Rating::Fair,
            _ => Rating::Poor,
        })
    }

    /// 0 to 100. The rating limits land on 40, 60 and 80. RSRQ has no score.
    pub fn score(self, value: Option<f64>) -> Option<f64> {
        let value = value?;
        let points: [(f64, f64); 5] = match self {
            Self::Rsrp => [(-120.0, 0.0), (-100.0, 40.0), (-90.0, 60.0), (-80.0, 80.0), (-70.0, 100.0)],
            Self::Sinr => [(-5.0, 0.0), (0.0, 40.0), (13.0, 60.0), (20.0, 80.0), (30.0, 100.0)],
            Self::Rsrq => return None,
        };
        if value <= points[0].0 {
            return Some(0.0);
        }
        for pair in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            if value <= x1 {
                return Some(y0 + (value - x0) / (x1 - x0) * (y1 - y0));
            }
        }
        Some(100.0)
    }
}

pub fn score_rating(score: f64) -> Rating {
    match score {
        s if s >= 80.0 => Rating::Excellent,
        s if s >= 60.0 => Rating::Good,
        s if s >= 40.0 => Rating::Fair,
        _ => Rating::Poor,
    }
}

/// The readings of one connection, 4G or 5G.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Link {
    pub rsrp: Option<f64>,
    pub rsrq: Option<f64>,
    pub sinr: Option<f64>,
}

impl Link {
    pub fn lte(data: &Reply) -> Self {
        Self { rsrp: number(data, "RSRP"), rsrq: number(data, "RSRQ"), sinr: number(data, "SINR") }
    }

    pub fn nr(data: &Reply) -> Self {
        Self { rsrp: number(data, "RSRP_5G"), rsrq: number(data, "RSRQ_5G"), sinr: number(data, "SINR_5G") }
    }

    pub fn present(&self) -> bool {
        self.rsrp.is_some() || self.sinr.is_some()
    }

    /// The worse of strength and noise.
    pub fn rating(&self) -> Option<Rating> {
        Metric::Rsrp.rate(self.rsrp).max(Metric::Sinr.rate(self.sinr))
    }

    /// The weaker of strength and noise, as a whole number.
    pub fn score(&self) -> Option<u8> {
        let scores = [Metric::Rsrp.score(self.rsrp), Metric::Sinr.score(self.sinr)];
        let exact = scores.into_iter().flatten().reduce(f64::min)?;
        let rounded = exact.round_ties_even();
        // Rounding up must not lift 59.6 into "Good" while the rating in words says "Fair".
        let shown = if score_rating(rounded) == score_rating(exact) { rounded } else { exact.floor() };
        Some(shown as u8)
    }
}

/// What the app shows from one signal reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// "5G NSA", "4G" or "No service".
    pub network: String,
    pub operator: String,
    /// "n78" or "B1+B3".
    pub band: String,
    pub bars: u8,
    pub rating: Option<Rating>,
    pub score: Option<u8>,
    /// 5G is the main connection whenever the router reports it.
    pub main_is_5g: bool,
    pub lte: Link,
    pub nr: Link,
}

pub fn summarize(data: &Reply) -> Summary {
    let (lte, nr) = (Link::lte(data), Link::nr(data));
    let main_is_5g = nr.present();
    let main = if main_is_5g { nr } else { lte };
    let band_5g = band_5g(data);
    Summary {
        network: network_label(&text(data, "network_type_str")),
        operator: text(data, "network_operator"),
        band: if main_is_5g && !band_5g.is_empty() { band_5g } else { band_4g(data) },
        bars: integer(data, "signal_lvl").unwrap_or(0).clamp(0, 5) as u8,
        rating: main.rating(),
        score: main.score(),
        main_is_5g,
        lte,
        nr,
    }
}

/// "1+3" becomes "B1+B3".
pub fn band_4g(data: &Reply) -> String {
    let bands: Vec<_> = text(data, "currentband")
        .split('+')
        .map(str::trim)
        .filter(|band| !band.is_empty())
        .map(|band| format!("B{band}"))
        .collect();
    bands.join("+")
}

/// "78" becomes "n78".
pub fn band_5g(data: &Reply) -> String {
    let band = text(data, "currentband_5g");
    if band.is_empty() { band } else { format!("n{band}") }
}

/// "5G(NSA)" becomes "5G NSA".
fn network_label(raw: &str) -> String {
    if raw.is_empty() { "No service".to_owned() } else { raw.replace('(', " ").replace(')', "").trim().to_owned() }
}

pub fn verdict(rating: Option<Rating>) -> &'static str {
    match rating {
        Some(Rating::Excellent) => "Great signal, full speed",
        Some(Rating::Good) => "Solid signal, good speeds",
        Some(Rating::Fair) => "Usable, speed may drop",
        Some(Rating::Poor) => "Weak signal, try moving the router",
        None => "No signal data yet",
    }
}

pub fn advice(rating: Option<Rating>) -> &'static str {
    match rating {
        Some(Rating::Excellent) => "Great for 4K streaming and gaming",
        Some(Rating::Good) => "Good for HD video and video calls",
        Some(Rating::Fair) => "OK for browsing; video may buffer",
        Some(Rating::Poor) => "Slow and unstable: try moving the router",
        None => "Waiting for the router…",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trend {
    Up,
    Down,
    Steady,
}

/// Where the score is heading, from `(seconds, score)` samples in time order. Uses the last 30
/// seconds. `None` when there are under 3 readings or under 5 seconds of them.
pub fn trend(samples: &[(f64, Option<f64>)], now: f64) -> Option<Trend> {
    const WINDOW_SECONDS: f64 = 30.0;
    let points: Vec<(f64, f64)> = samples
        .iter()
        .filter(|(time, _)| now - time <= WINDOW_SECONDS)
        .filter_map(|&(time, score)| Some((time, score?)))
        .collect();
    let span = points.last()?.0 - points.first()?.0;
    if points.len() < 3 || span < 5.0 {
        return None;
    }

    // The slope of the straight line that fits the points best.
    let count = points.len() as f64;
    let mean_time = points.iter().map(|p| p.0).sum::<f64>() / count;
    let mean_score = points.iter().map(|p| p.1).sum::<f64>() / count;
    let spread: f64 = points.iter().map(|p| (p.0 - mean_time).powi(2)).sum();
    let together: f64 = points.iter().map(|p| (p.0 - mean_time) * (p.1 - mean_score)).sum();
    let change = together / spread * span;
    Some(match change {
        c if c >= 4.0 => Trend::Up,
        c if c <= -4.0 => Trend::Down,
        _ => Trend::Steady,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn reply(value: Value) -> Reply {
        value.as_object().unwrap().clone()
    }

    fn example() -> Reply {
        reply(json!({
            "network_type_str": "5G(NSA)", "network_operator": "Example Mobile", "signal_lvl": "3",
            "RSRP": "-93", "RSRQ": "-13.0", "SINR": "1.0", "currentband": "1+3",
            "RSRP_5G": "-95", "RSRQ_5G": "-12", "SINR_5G": "6", "currentband_5g": "78",
        }))
    }

    #[test]
    fn rating_boundaries() {
        use Rating::*;
        for (metric, value, rating) in [
            (Metric::Rsrp, -80.0, Excellent),
            (Metric::Rsrp, -80.5, Good),
            (Metric::Rsrp, -90.0, Good),
            (Metric::Rsrp, -100.0, Fair),
            (Metric::Rsrp, -101.0, Poor),
            (Metric::Sinr, 20.0, Excellent),
            (Metric::Sinr, 13.0, Good),
            (Metric::Sinr, 0.0, Fair),
            (Metric::Sinr, -0.5, Poor),
            (Metric::Rsrq, -10.0, Excellent),
            (Metric::Rsrq, -15.0, Good),
            (Metric::Rsrq, -20.0, Fair),
            (Metric::Rsrq, -21.0, Poor),
        ] {
            assert_eq!(metric.rate(Some(value)), Some(rating), "{metric:?} {value}");
        }
        assert_eq!(Metric::Rsrp.rate(None), None);
    }

    #[test]
    fn example_response() {
        let summary = summarize(&example());
        assert!(summary.main_is_5g);
        assert_eq!(summary.network, "5G NSA");
        assert_eq!(summary.operator, "Example Mobile");
        assert_eq!(summary.band, "n78");
        assert_eq!(summary.bars, 3);
        assert_eq!(summary.rating, Some(Rating::Fair));
        for link in [summary.lte, summary.nr] {
            assert_eq!(Metric::Rsrp.rate(link.rsrp), Some(Rating::Fair));
            assert_eq!(Metric::Rsrq.rate(link.rsrq), Some(Rating::Good));
            assert_eq!(Metric::Sinr.rate(link.sinr), Some(Rating::Fair));
        }
    }

    #[test]
    fn only_4g_and_empty_strings() {
        let mut data = example();
        for key in ["RSRP_5G", "RSRQ_5G", "SINR_5G", "currentband_5g"] {
            data.insert(key.into(), json!(""));
        }
        data.insert("network_type_str".into(), json!("4G"));
        data.insert("SINR".into(), json!("-2"));
        let summary = summarize(&data);
        assert!(!summary.main_is_5g);
        assert_eq!(summary.band, "B1+B3");
        assert_eq!(summary.rating, Some(Rating::Poor)); // strength is Fair, noise is Poor
        assert_eq!(summary.nr, Link::default());
    }

    #[test]
    fn no_data() {
        let summary = summarize(&Reply::new());
        assert_eq!((summary.rating, summary.score, summary.bars), (None, None, 0));
        assert_eq!(summary.network, "No service");
        assert_eq!(verdict(summary.rating), "No signal data yet");
    }

    #[test]
    fn bars_stay_between_0_and_5() {
        for (sent, shown) in [("9", 5), ("-1", 0), ("x", 0), ("5", 5)] {
            assert_eq!(summarize(&reply(json!({"signal_lvl": sent}))).bars, shown);
        }
    }

    #[test]
    fn score_limits_land_on_40_60_80() {
        for (value, score) in [(-100.0, 40.0), (-90.0, 60.0), (-80.0, 80.0)] {
            assert_eq!(Metric::Rsrp.score(Some(value)), Some(score));
        }
        for (value, score) in [(0.0, 40.0), (13.0, 60.0), (20.0, 80.0)] {
            assert_eq!(Metric::Sinr.score(Some(value)), Some(score));
        }
    }

    #[test]
    fn score_is_clamped() {
        assert_eq!(Metric::Rsrp.score(Some(-140.0)), Some(0.0));
        assert_eq!(Metric::Rsrp.score(Some(-50.0)), Some(100.0));
        assert_eq!(Metric::Sinr.score(Some(-20.0)), Some(0.0));
        assert_eq!(Metric::Sinr.score(Some(45.0)), Some(100.0));
        assert_eq!(Metric::Sinr.score(None), None);
    }

    #[test]
    fn word_always_matches_rating_even_after_rounding() {
        for tenth in -1300..-600 {
            let value = Some(f64::from(tenth) / 10.0);
            let link = Link { rsrp: value, ..Link::default() };
            assert_eq!(link.rating(), Metric::Rsrp.score(value).map(score_rating), "{value:?}");
            assert_eq!(link.rating(), link.score().map(|s| score_rating(s.into())), "{value:?}");
        }
        for tenth in -100..350 {
            let value = Some(f64::from(tenth) / 10.0);
            let link = Link { sinr: value, ..Link::default() };
            assert_eq!(link.rating(), Metric::Sinr.score(value).map(score_rating), "{value:?}");
            assert_eq!(link.rating(), link.score().map(|s| score_rating(s.into())), "{value:?}");
        }
    }

    #[test]
    fn score_is_the_weaker_reading_of_the_main_link() {
        let summary = summarize(&reply(json!({"RSRP_5G": "-85", "SINR_5G": "8", "RSRP": "-70", "SINR": "25"})));
        assert_eq!(summary.score, summary.nr.score());
        assert_eq!(summary.score, Some(52)); // noise 8 gives 52.3, strength -85 gives 70
        assert_eq!(summary.rating, Some(Rating::Fair));
        assert_eq!(summary.lte.rating(), Some(Rating::Excellent));
    }

    #[test]
    fn trend_directions() {
        let up = [(0.0, Some(40.0)), (5.0, Some(44.0)), (10.0, Some(48.0)), (15.0, Some(52.0))];
        let down = [(0.0, Some(60.0)), (5.0, Some(55.0)), (10.0, Some(50.0))];
        let steady = [(0.0, Some(50.0)), (5.0, Some(52.0)), (10.0, Some(49.0)), (15.0, Some(51.0))];
        assert_eq!(trend(&up, 15.0), Some(Trend::Up));
        assert_eq!(trend(&down, 10.0), Some(Trend::Down));
        assert_eq!(trend(&steady, 15.0), Some(Trend::Steady));
        assert_eq!(
            trend(&[(0.0, Some(40.0)), (5.0, None), (10.0, Some(50.0)), (15.0, Some(60.0))], 15.0),
            Some(Trend::Up)
        );
    }

    #[test]
    fn trend_needs_enough_readings() {
        assert_eq!(trend(&[], 0.0), None);
        assert_eq!(trend(&[(0.0, Some(40.0)), (9.0, Some(60.0))], 9.0), None);
        assert_eq!(trend(&[(0.0, Some(40.0)), (1.0, Some(50.0)), (2.0, Some(60.0))], 2.0), None);
        assert_eq!(trend(&[(0.0, Some(40.0)), (5.0, Some(50.0)), (10.0, Some(60.0))], 100.0), None);
    }
}
