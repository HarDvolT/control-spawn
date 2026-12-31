//! What the router's panel says about the PC's line: the live ping and the speed test of the core, in words.

use cs_internet::speed::{DATA_WARNING, ping_verdict, speed_verdict};
use cs_ipc::core::{Internet, PingTarget, Speed, SpeedPhase};

/// Who sees the address the PC has on the internet. Always shown beside the numbers.
pub const WHO_SEES: &str = "The other end sees this PC's internet address: Cloudflare (speed.cloudflare.com) in a speed test, and Cloudflare (1.1.1.1) or Google (8.8.8.8) for the ping.";
/// The second question, on a metered connection.
pub const METERED_WARNING: &str = "Windows says this connection is metered, so this data may cost you money. Use it anyway?";
/// Shown beside the button, before anybody presses it.
pub const METERED_NOTE: &str = "This connection is metered: a speed test may cost you money.";

type Lines = Vec<(&'static str, String)>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Block {
    /// In place of the numbers of the ping, or nothing.
    pub ping_words: &'static str,
    /// The ping now, shown large. Empty without numbers.
    pub ping_now: String,
    /// The rest of the ping, in short lines under it.
    pub ping_lines: Vec<String>,
    pub google: bool,
    pub keeps: bool,
    /// How the speed test is, or how the last one ended.
    pub words: String,
    pub results: Lines,
    pub running: bool,
    /// A test ran, so there is an end to show.
    pub tested: bool,
    /// Of the phase that runs, 0 to 1.
    pub fraction: f64,
    /// [`METERED_NOTE`] on a metered connection, or nothing.
    pub metered_note: &'static str,
    /// False where the window may only look.
    pub controls: bool,
}

/// What the page asks before a test: nothing, about the data, or about a metered connection too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Question {
    #[default]
    None,
    Data,
    Metered,
}

impl Question {
    pub fn words(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Data => DATA_WARNING,
            Self::Metered => METERED_WARNING,
        }
    }

    /// The user said yes. What comes next: another question, or the test, and whether they agreed to a metered line.
    pub fn yes(self, metered: bool) -> (Self, Option<bool>) {
        match self {
            Self::None => (Self::None, None),
            Self::Data if metered => (Self::Metered, None),
            Self::Data => (Self::None, Some(false)),
            Self::Metered => (Self::None, Some(true)),
        }
    }
}

fn ms(value: f64) -> String {
    format!("{value:.0} ms")
}

fn mbps(value: f64) -> String {
    if value < 10.0 { format!("{value:.1} Mb/s") } else { format!("{value:.0} Mb/s") }
}

fn data(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1e6)
}

pub fn block(internet: &Internet) -> Block {
    let ping = &internet.ping;
    let mut block = Block {
        google: ping.target == PingTarget::Google,
        keeps: ping.keeps,
        metered_note: if internet.metered { METERED_NOTE } else { "" },
        tested: internet.speed != Speed::Never,
        controls: true,
        ..Block::default()
    };
    match &ping.pings {
        _ if !ping.running => block.ping_words = "Not measuring",
        None => block.ping_words = "Measuring…",
        Some(pings) => {
            let or_dash = |value: Option<f64>| value.map_or("–".into(), ms);
            block.ping_now = pings.last_ms.map_or("No answer".into(), ms);
            block.ping_lines = vec![
                format!("Average {} · Jitter {}", or_dash(pings.average_ms), or_dash(pings.jitter_ms)),
                format!("Lost {} of {} · Spikes {}", pings.lost, pings.sent, pings.spikes),
            ];
        }
    }
    match &internet.speed {
        Speed::Never => block.words = "Not measured yet".into(),
        Speed::Running { phase, value, fraction } => {
            let (doing, now) = match phase {
                SpeedPhase::Ping => ("Testing the ping", ms(*value)),
                SpeedPhase::Download => ("Downloading", mbps(*value)),
                SpeedPhase::Upload => ("Uploading", mbps(*value)),
            };
            block.words = format!("{doing}…");
            block.results = vec![("Now", now)];
            (block.running, block.fraction) = (true, fraction.clamp(0.0, 1.0));
        }
        Speed::Done { ping_ms, jitter_ms, down_mbps, up_mbps, used_bytes, at } => {
            block.words = format!("{}. Ping: {}.", speed_verdict(*down_mbps), ping_verdict(*ping_ms));
            block.results = vec![
                ("Download", mbps(*down_mbps)),
                ("Upload", mbps(*up_mbps)),
                ("Ping", ms(*ping_ms)),
                ("Jitter", ms(*jitter_ms)),
                ("Data used", data(*used_bytes)),
                ("Measured at", at.clone()),
            ];
        }
        Speed::Failed { words, used_bytes } => {
            block.words.clone_from(words);
            if *used_bytes > 0 {
                block.results = vec![("Data used", data(*used_bytes))];
            }
        }
    }
    block
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::{LivePing, Pings};

    use super::*;

    fn line<'a>(line: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
        line.iter().map(|(name, value)| (*name, value.as_str())).collect()
    }

    #[test]
    fn a_ping_without_an_answer_says_so() {
        let mut internet = Internet::default();
        assert_eq!(block(&internet).ping_words, "Not measuring");
        internet.ping.running = true;
        assert_eq!(block(&internet).ping_words, "Measuring…");
        let pings = Some(Pings { sent: 4, lost: 4, ..Pings::default() });
        internet.ping = LivePing { pings, ..internet.ping };
        let shown = block(&internet);
        assert_eq!(shown.ping_words, "");
        assert_eq!(shown.ping_now, "No answer");
        assert_eq!(shown.ping_lines, ["Average – · Jitter –", "Lost 4 of 4 · Spikes 0"]);
    }

    #[test]
    fn the_ping_now_stands_alone_and_the_rest_in_two_lines() {
        let pings = Pings { last_ms: Some(21.4), average_ms: Some(24.0), jitter_ms: Some(3.0), sent: 60, lost: 1, spikes: 2 };
        let ping = LivePing { running: true, pings: Some(pings), ..LivePing::default() };
        let shown = block(&Internet { ping, ..Internet::default() });
        assert_eq!(shown.ping_now, "21 ms");
        assert_eq!(shown.ping_lines, ["Average 24 ms · Jitter 3 ms", "Lost 1 of 60 · Spikes 2"]);
    }

    #[test]
    fn a_metered_line_is_told_before_a_test() {
        assert_eq!(block(&Internet::default()).metered_note, "");
        let shown = block(&Internet { metered: true, ..Internet::default() });
        assert_eq!((shown.metered_note, shown.tested), (METERED_NOTE, false));
    }

    #[test]
    fn a_result_and_a_test_without_one() {
        let speed = Speed::Done {
            ping_ms: 24.4,
            jitter_ms: 3.0,
            down_mbps: 212.4,
            up_mbps: 8.26,
            used_bytes: 183_400_000,
            at: "14:05".into(),
        };
        let shown = block(&Internet { speed, ..Internet::default() });
        assert_eq!(shown.words, "Great: 4K on several screens and fast downloads. Ping: great for gaming.");
        assert_eq!(
            line(&shown.results),
            [
                ("Download", "212 Mb/s"),
                ("Upload", "8.3 Mb/s"),
                ("Ping", "24 ms"),
                ("Jitter", "3 ms"),
                ("Data used", "183 MB"),
                ("Measured at", "14:05")
            ]
        );
        for (words, used, results) in [("Stopped.", 12_000_000, 1), ("No connection.", 0, 0)] {
            let speed = Speed::Failed { words: words.into(), used_bytes: used };
            let shown = block(&Internet { speed, ..Internet::default() });
            assert_eq!((shown.words.as_str(), shown.results.len(), shown.running), (words, results, false));
        }
    }

    #[test]
    fn the_data_is_asked_about_first_and_a_metered_line_too() {
        assert_eq!(Question::Data.yes(false), (Question::None, Some(false)));
        assert_eq!(Question::Data.yes(true), (Question::Metered, None));
        assert_eq!(Question::Metered.yes(true), (Question::None, Some(true)));
        assert_eq!(Question::None.yes(false), (Question::None, None), "a yes to nothing starts nothing");
        assert_eq!(Question::Data.words(), DATA_WARNING);
    }
}
