//! The readings of the PC over time, and what the Your PC page says about them.
//!
//! Today's service sends one hour. Where nothing was read there is no point, and never a line.
//!
//! The core keeps up to 90 days of what devices say, see [`Kept`]. The window asks it for one series and range at a
//! time, and gets no more points than the chart can draw.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use cs_ipc::core::{Ask, Health};
use cs_ipc::history::{DeviceReading, HistoryList, HistoryRange, Nothing, RangeAsk, Series};
use serde::Deserialize;

use crate::health;
use crate::state::State;
use crate::view::{NO_READING, rpm};

pub const HOUR: i64 = 3600;
pub const DAY: i64 = 24 * HOUR;
pub const WEEK: i64 = 7 * DAY;
/// The service reads once a second. A longer silence than this is a gap.
const QUIET: i64 = 5;
/// The chart is never wider than this many places, so a long range stays cheap to draw.
const COLUMNS: i64 = 250;
/// The view box of the line, the same as in `yourpc.slint`.
const WIDTH: f64 = 1000.0;
const HEIGHT: f64 = 200.0;

/// One second of today's `history`, as `TelemetrySample` in `PipeContract.cs` has it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sample {
    pub timestamp: String,
    pub cpu_load: Option<f64>,
    pub cpu_temp: Option<f64>,
    pub gpu_load: Option<f64>,
    pub gpu_temp: Option<f64>,
    pub net_down_mbps: Option<f64>,
    pub net_up_mbps: Option<f64>,
    /// By the number of the header.
    pub fan_rpms: Option<BTreeMap<String, Option<f64>>>,
}

/// In the order of the list on the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reading {
    #[default]
    CpuTemp,
    GpuTemp,
    CpuLoad,
    GpuLoad,
    Hotspot,
    GpuMemory,
    Board,
    Stick(usize),
    Disk(usize),
    Fan(i32),
    Download,
    Upload,
    /// One the core keeps, by its place in [`Kept::seen`].
    Kept(usize, Unit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    Degrees,
    Percent,
    Rpm,
    Rate,
    Watts,
    /// Degrees of a thing that may stand in the cold, so 0 and below are readings.
    Warmth,
    /// Without a unit.
    Number,
}

/// What the core said about its history.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    /// It records.
    pub on: bool,
    /// Every series heard of, so that a picked one keeps its number.
    pub seen: Vec<Series>,
    /// Those it has something of now.
    pub listed: Vec<Series>,
    /// The newest answer to a question for a range. Shared, because every new state takes a copy.
    pub range: Option<Arc<HistoryRange>>,
}

impl Kept {
    pub fn listed(&mut self, list: HistoryList) {
        for series in &list.series {
            if !self.seen.contains(series) {
                self.seen.push(series.clone());
            }
        }
        (self.on, self.listed) = (list.on, list.series);
        // Deleted, or past its age.
        self.range = self.range.take().filter(|range| self.listed.contains(&range.series));
    }
}

/// As many as the chart has places for.
const POINTS: u16 = COLUMNS as u16;

/// Asks the core what it keeps, and for the picked line if that is one of its. `now` is in seconds since 1970.
pub fn asks(state: &State, reading: Reading, range: Range, now: u64) -> Vec<Ask> {
    let mut asks = vec![Ask::HistoryList(Nothing {})];
    if let Reading::Kept(at, _) = reading
        && let Some(series) = state.kept.as_ref().and_then(|kept| kept.seen.get(at))
        && let Ok(ask) = RangeAsk::new(series.clone(), now.saturating_sub(range.seconds() as u64), now, POINTS)
    {
        asks.push(Ask::HistoryRange(ask));
    }
    asks
}

impl Unit {
    /// A value that can't be right counts as not read. A failed temperature can come as 0.
    fn clean(self, value: Option<f64>) -> Option<f64> {
        value.filter(|v| match self {
            Unit::Degrees => v.is_finite() && *v > 0.0,
            Unit::Percent => (0.0..=100.0).contains(v),
            Unit::Rpm | Unit::Rate | Unit::Watts | Unit::Number => v.is_finite() && *v >= 0.0,
            Unit::Warmth => v.is_finite(),
        })
    }

    fn words(self, value: f64) -> String {
        match self {
            Unit::Degrees => format!("{value:.0} °C"),
            Unit::Percent => format!("{value:.0}%"),
            Unit::Rpm => rpm(value),
            // A quiet network still shows that something moves.
            Unit::Rate if value < 10.0 => format!("{value:.1} Mb/s"),
            Unit::Rate => format!("{value:.0} Mb/s"),
            Unit::Watts => format!("{value:.0} W"),
            Unit::Warmth => format!("{value:.0} °C"),
            Unit::Number => format!("{value:.0}"),
        }
    }

    /// The least the chart spans from bottom to top, so that a flicker doesn't look like a storm.
    fn span(self) -> f64 {
        match self {
            Unit::Degrees => 10.0,
            Unit::Percent => 20.0,
            Unit::Rpm => 200.0,
            Unit::Rate | Unit::Watts | Unit::Warmth | Unit::Number => 10.0,
        }
    }
}

impl Reading {
    fn unit(self) -> Unit {
        match self {
            Reading::CpuTemp
            | Reading::GpuTemp
            | Reading::Hotspot
            | Reading::GpuMemory
            | Reading::Board
            | Reading::Stick(_)
            | Reading::Disk(_) => Unit::Degrees,
            Reading::CpuLoad | Reading::GpuLoad => Unit::Percent,
            Reading::Fan(_) => Unit::Rpm,
            Reading::Download | Reading::Upload => Unit::Rate,
            Reading::Kept(_, unit) => unit,
        }
    }

    /// Whether today's history has it at all.
    pub fn in_service_history(self) -> bool {
        !matches!(self, Reading::Hotspot | Reading::GpuMemory | Reading::Board | Reading::Stick(_) | Reading::Disk(_))
    }

    /// The name `--reading` takes.
    pub fn parse(key: &str) -> Option<Reading> {
        Some(match key {
            "cpu-temp" => Reading::CpuTemp,
            "gpu-temp" => Reading::GpuTemp,
            "cpu-load" => Reading::CpuLoad,
            "gpu-load" => Reading::GpuLoad,
            "hotspot" => Reading::Hotspot,
            "gpu-memory" => Reading::GpuMemory,
            "board" => Reading::Board,
            "download" => Reading::Download,
            "upload" => Reading::Upload,
            _ => {
                let (kind, number) = key.split_once('-')?;
                match kind {
                    "fan" => Reading::Fan(number.parse().ok()?),
                    "stick" => Reading::Stick(number.parse().ok()?),
                    "disk" => Reading::Disk(number.parse().ok()?),
                    _ => return None,
                }
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Moment {
    at: i64,
    /// Only what was read. Shared, because every new state takes a copy of the list.
    values: Arc<[(Reading, f64)]>,
}

/// What was read and when, oldest first. Times are seconds since 1970.
#[derive(Debug, Clone, PartialEq)]
pub struct History {
    moments: VecDeque<Moment>,
    /// The right end of every chart.
    now: i64,
    /// How far back its source can answer.
    keeps: i64,
    /// A longer silence than this is a gap.
    quiet: i64,
}

impl Default for History {
    fn default() -> Self {
        History::new(HOUR, QUIET)
    }
}

/// Seconds since 1970 of a date as C# writes it, `2026-12-30T09:15:00.1234567+01:00`. The fraction is dropped.
fn seconds(text: &str) -> Option<i64> {
    let number = |from: usize, len: usize| -> Option<i64> {
        let part = text.get(from..from + len)?;
        part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse::<i64>().ok())?
    };
    let marks = [(4, "-"), (7, "-"), (10, "T"), (13, ":"), (16, ":")];
    if marks.iter().any(|&(at, mark)| text.get(at..at + 1) != Some(mark)) {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 2)?, number(8, 2)?);
    let (hour, minute, second) = (number(11, 2)?, number(14, 2)?, number(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut zone = text.get(19..)?;
    if let Some(fraction) = zone.strip_prefix('.') {
        zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    // In minutes east of UTC. Without one the time could be anywhere, so it isn't guessed.
    let offset = if zone == "Z" {
        0
    } else {
        let sign = match zone.get(..1)? {
            "+" => 1,
            "-" => -1,
            _ => return None,
        };
        let start = text.len() - zone.len();
        if zone.len() != 6 || zone.get(3..4) != Some(":") {
            return None;
        }
        sign * (number(start + 1, 2)? * 60 + number(start + 4, 2)?)
    };
    // Days since 1970, counting years from March so that the leap day comes last.
    let year = if month > 2 { year } else { year - 1 };
    let in_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + in_year - 719_468;
    Some((days * 24 + hour) * HOUR + (minute - offset) * 60 + second)
}

impl History {
    pub fn new(keeps: i64, quiet: i64) -> Self {
        History { moments: VecDeque::new(), now: 0, keeps, quiet }
    }

    pub fn add(&mut self, at: i64, values: impl IntoIterator<Item = (Reading, Option<f64>)>) {
        // The PC's clock was set back: what carries a later time can't be placed any more.
        while self.moments.back().is_some_and(|m| m.at >= at) {
            self.moments.pop_back();
        }
        let values = values.into_iter().filter_map(|(reading, v)| Some((reading, reading.unit().clean(v)?))).collect();
        self.moments.push_back(Moment { at, values });
        self.end_at(at);
    }

    fn end_at(&mut self, now: i64) {
        self.now = now;
        // One a second at most, so the count has the same limit as the time.
        let most = usize::try_from(self.keeps).unwrap_or(0) + 1;
        while self.moments.len() > most || self.moments.front().is_some_and(|m| m.at < now - self.keeps) {
            self.moments.pop_front();
        }
    }

    /// Takes the history of one `state` message: all of it, or with `delta` only what is new.
    pub fn take(&mut self, samples: &[Sample], delta: bool, now: &str) {
        if !delta {
            self.moments.clear();
        }
        for sample in samples {
            let Some(at) = seconds(&sample.timestamp) else { continue };
            let fans = sample.fan_rpms.iter().flatten();
            let fans = fans.filter_map(|(header, rpm)| Some((Reading::Fan(header.parse().ok()?), *rpm)));
            let rest = [
                (Reading::CpuTemp, sample.cpu_temp),
                (Reading::GpuTemp, sample.gpu_temp),
                (Reading::CpuLoad, sample.cpu_load),
                (Reading::GpuLoad, sample.gpu_load),
                (Reading::Download, sample.net_down_mbps),
                (Reading::Upload, sample.net_up_mbps),
            ];
            self.add(at, rest.into_iter().chain(fans));
        }
        // The message's own time: when the sensors stop answering, the chart moves on and leaves a gap.
        let last = self.moments.back().map_or(0, |m| m.at);
        self.end_at(seconds(now).map_or(last, |now| now.max(last)));
    }

    fn has(&self, wanted: Reading) -> bool {
        self.moments.iter().any(|m| value(m, wanted).is_some())
    }

    /// The stretches that were read without a break, within the last `range` seconds.
    fn stretches(&self, wanted: Reading, range: i64) -> Vec<Vec<(i64, f64)>> {
        let mut all: Vec<Vec<(i64, f64)>> = Vec::new();
        let mut broken = true;
        for moment in self.moments.iter().filter(|m| m.at >= self.now - range) {
            let Some(value) = value(moment, wanted) else {
                broken = true;
                continue;
            };
            match all.last_mut() {
                Some(open) if !broken && open.last().is_some_and(|&(at, _)| moment.at - at <= self.quiet) => {
                    open.push((moment.at, value));
                }
                _ => all.push(vec![(moment.at, value)]),
            }
            broken = false;
        }
        all
    }
}

fn value(moment: &Moment, wanted: Reading) -> Option<f64> {
    moment.values.iter().find(|(reading, _)| *reading == wanted).map(|(_, v)| *v)
}

/// The first, lowest, highest and last of each place on the chart, so that no short peak is lost.
fn thinned(stretch: &[(i64, f64)], width: i64) -> Vec<(i64, f64)> {
    let mut kept = Vec::new();
    // Places are fixed on the time line, so the line doesn't dance while the chart moves on.
    for place in stretch.chunk_by(|a, b| a.0 / width == b.0 / width) {
        let by_value = |a: &usize, b: &usize| place[*a].1.total_cmp(&place[*b].1);
        let low = (0..place.len()).min_by(by_value).unwrap_or(0);
        let high = (0..place.len()).max_by(by_value).unwrap_or(0);
        let mut picks = [0, low, high, place.len() - 1];
        picks.sort_unstable();
        for (i, pick) in picks.iter().enumerate() {
            if i == 0 || picks[i - 1] != *pick {
                kept.push(place[*pick]);
            }
        }
    }
    kept
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    HalfHour,
    Day,
    Week,
    /// All the core keeps.
    NinetyDays,
}

pub const RANGES: [Range; 4] = [Range::HalfHour, Range::Day, Range::Week, Range::NinetyDays];

impl Range {
    pub fn seconds(self) -> i64 {
        match self {
            Range::HalfHour => HOUR / 2,
            Range::Day => DAY,
            Range::Week => WEEK,
            Range::NinetyDays => 90 * DAY,
        }
    }

    /// The name `--range` takes.
    pub fn parse(key: &str) -> Option<Range> {
        match key {
            "30m" => Some(Range::HalfHour),
            "24h" => Some(Range::Day),
            "7d" => Some(Range::Week),
            "90d" => Some(Range::NinetyDays),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Range::HalfHour => "30 minutes",
            Range::Day => "24 hours",
            Range::Week => "7 days",
            Range::NinetyDays => "90 days",
        }
    }

    /// The same when the chart doesn't end now.
    fn marks_before(self) -> (&'static str, &'static str) {
        match self {
            Range::HalfHour => ("30 min earlier", "15 min earlier"),
            Range::Day => ("24 hours earlier", "12 hours earlier"),
            Range::Week => ("7 days earlier", "3½ days earlier"),
            Range::NinetyDays => ("90 days earlier", "45 days earlier"),
        }
    }

    /// Under the left end and the middle of the chart.
    fn marks(self) -> (&'static str, &'static str) {
        match self {
            Range::HalfHour => ("30 min ago", "15 min ago"),
            Range::Day => ("24 hours ago", "12 hours ago"),
            Range::Week => ("7 days ago", "3½ days ago"),
            Range::NinetyDays => ("90 days ago", "45 days ago"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub reading: Reading,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chart {
    pub name: String,
    pub now: String,
    /// In words, with when. Empty without a line.
    pub highest: String,
    pub lowest: String,
    /// Written on the two guide lines. `low_mark` is empty when both are the same.
    pub high_mark: String,
    pub low_mark: String,
    /// Where those lines are: 0 at the top of the chart, 1 at its bottom.
    pub high_at: f64,
    pub low_at: f64,
    /// The line, as SVG commands.
    pub path: String,
    /// Said in the chart's place when there is nothing to draw.
    pub empty: String,
    /// Says what the empty parts of the chart are, when there are any.
    pub note: &'static str,
    pub from: &'static str,
    pub middle: &'static str,
    /// Under the right end: "Now", or when the last reading came.
    pub until: String,
    /// All of it for a screen reader.
    pub spoken: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub choices: Vec<Choice>,
    /// Which of the choices the chart is about.
    pub picked: usize,
    pub chart: Chart,
}

/// Every reading of this PC, with its name and what it says now.
pub fn current(state: &State) -> Vec<(Reading, String, Option<f64>)> {
    let system = &state.system;
    let mut all: Vec<(Reading, String, Option<f64>)> = Vec::new();
    let mut add = |reading: Reading, name: &str, value: Option<f64>| {
        all.push((reading, name.to_owned(), reading.unit().clean(value)));
    };
    add(Reading::CpuTemp, "Processor temperature", system.cpu_temp);
    add(Reading::GpuTemp, "Graphics temperature", system.gpu_temp);
    add(Reading::CpuLoad, "Processor load", system.cpu_load);
    add(Reading::GpuLoad, "Graphics load", system.gpu_load);
    // Not every PC has the rest, so they only show when something was sent.
    let extra = [
        (Reading::Hotspot, "Graphics hotspot", system.gpu_hotspot),
        (Reading::GpuMemory, "Graphics memory", system.gpu_memory_junction),
        (Reading::Board, "Board temperature", system.board_temp),
    ];
    for (reading, name, value) in extra {
        if value.is_some() {
            add(reading, name, value);
        }
    }
    let sticks = system.dimm_temps.as_deref().unwrap_or_default();
    for (i, value) in sticks.iter().enumerate() {
        add(Reading::Stick(i + 1), &format!("Memory stick {}", i + 1), *value);
    }
    for (i, disk) in system.disks.iter().flatten().enumerate() {
        let name = match disk.name.trim() {
            "" => format!("Disk {}", i + 1),
            name => name.to_owned(),
        };
        add(Reading::Disk(i + 1), &format!("{name} temperature"), disk.temp_c);
    }
    for fan in &state.fans {
        let name = match fan.name.trim() {
            "" => format!("Fan header {} speed", fan.header),
            name => format!("{name} speed"),
        };
        add(Reading::Fan(fan.header), &name, fan.rpm);
    }
    for (reading, name, value) in
        [(Reading::Download, "Download", system.net_down_mbps), (Reading::Upload, "Upload", system.net_up_mbps)]
    {
        if value.is_some() || state.history.has(reading) {
            add(reading, name, value);
        }
    }
    if let Some(kept) = &state.kept {
        for (at, series) in kept.seen.iter().enumerate().filter(|(_, series)| kept.listed.contains(series)) {
            let (name, unit, value) = of_series(state, series);
            add(Reading::Kept(at, unit), &name, value);
        }
    }
    all
}

/// The name of a kept line, its unit, and what the device says now.
fn of_series(state: &State, series: &Series) -> (String, Unit, Option<f64>) {
    let (device, reading) = match series {
        Series::Device { device, reading } => (device, reading),
        // Core reads no sensors yet, so there is no better name for one and no value now.
        Series::Pc { name } => return (name.as_str().to_owned(), Unit::Number, None),
    };
    let found = state.core.iter().flat_map(|core| &core.devices).find(|d| d.id == *device);
    let name = found.map_or("A device that is gone", |d| d.name.as_str());
    let here = found.filter(|d| matches!(d.health, Health::Online | Health::Slow));
    let (what, unit, value) = match reading {
        DeviceReading::Battery => {
            let value = here.and_then(|d| d.battery?.percent()).map(f64::from);
            ("battery", Unit::Percent, value)
        }
        DeviceReading::Watts => ("power", Unit::Watts, here.and_then(|d| d.switch?.watts()).map(f64::from)),
        DeviceReading::PlugCelsius => ("temperature", Unit::Warmth, here.and_then(|d| d.switch?.celsius()).map(f64::from)),
        DeviceReading::Signal => ("signal", Unit::Number, here.and_then(|d| d.network.as_ref()?.score()).map(f64::from)),
        DeviceReading::Clients => {
            ("connected devices", Unit::Number, here.and_then(|d| d.network.as_ref()?.devices).map(f64::from))
        }
    };
    (format!("{name} {what}"), unit, value)
}

pub fn page(state: &State, wanted: Reading, range: Range) -> Page {
    let all = current(state);
    // What was picked may have gone, such as a fan that was unplugged.
    let picked = all.iter().position(|(reading, ..)| *reading == wanted).unwrap_or(0);
    let seen = health::seen_at(state);
    let old = seen.map(|at| (at, state.timestamp.as_str()));
    let chart = all.get(picked).map(|(reading, name, now)| match reading {
        // The core's news isn't old when the service's is.
        Reading::Kept(at, _) => chart(kept_line(state, *at, range), *reading, name, *now, range, None),
        _ => chart(service_line(&state.history, *reading, range), *reading, name, *now, range, old),
    });
    let choices = all.into_iter().map(|(reading, name, value)| {
        let value = value.map_or(NO_READING.into(), |v| {
            let words = reading.unit().words(v);
            let seen = seen.filter(|_| !matches!(reading, Reading::Kept(..)));
            seen.map_or_else(|| words.clone(), |at| format!("{words} at {at}"))
        });
        Choice { reading, name, value }
    });
    Page { choices: choices.collect(), picked, chart: chart.unwrap_or_default() }
}

/// The time of day so long before the one in `timestamp`, as "21:57".
fn clock_before(timestamp: &str, back: i64) -> Option<String> {
    // Checked as a whole first, then read as the clock on the wall had it.
    seconds(timestamp)?;
    let part = |from: usize| timestamp.get(from..from + 2)?.parse::<i64>().ok();
    let then = (part(11)? * HOUR + part(14)? * 60 + part(17)? - back).rem_euclid(DAY);
    Some(format!("{:02}:{:02}", then / HOUR, then / 60 % 60))
}

/// What a chart is drawn from.
struct Line {
    /// The stretches that were read without a break.
    stretches: Vec<Vec<(i64, f64)>>,
    /// The right end.
    end: i64,
    /// A longer silence than this at an end, or between stretches, counts as missing.
    quiet: i64,
    /// Something is missing inside the stretches too.
    holes: bool,
    /// There is enough to answer for the whole range.
    reaches: bool,
    /// Said when there is no line.
    empty: String,
}

fn service_line(history: &History, reading: Reading, range: Range) -> Line {
    Line {
        stretches: history.stretches(reading, range.seconds()),
        end: history.now,
        quiet: history.quiet,
        holes: false,
        // An hour drawn on a week's width would be a dot at the edge, so a range that can't be answered has no line.
        reaches: range.seconds() <= history.keeps,
        empty: nothing(history, reading, range),
    }
}

fn kept_line(state: &State, at: usize, range: Range) -> Line {
    let kept = state.kept.as_ref();
    let series = kept.and_then(|kept| kept.seen.get(at));
    // The answer to an earlier question, such as for another range, is not drawn.
    let answer = kept
        .and_then(|kept| kept.range.as_deref())
        .filter(|answer| Some(&answer.series) == series && answer.to - answer.from == range.seconds() as u64);
    let mut line = Line {
        stretches: Vec::new(),
        end: 0,
        // A point is one of 250 places of the range, so less than two of those is no silence.
        quiet: (range.seconds() / COLUMNS * 2).max(2 * QUIET),
        holes: false,
        reaches: true,
        empty: "Looking it up.".into(),
    };
    let Some(answer) = answer else { return line };
    line.empty = format!("Nothing was read in the last {}.", range.name());
    line.end = answer.to as i64;
    let mut broken = true;
    for point in &answer.points {
        line.holes |= point.gap_inside;
        let Some(values) = point.values else {
            broken = true;
            continue;
        };
        if broken || point.gap_before {
            line.stretches.push(Vec::new());
        }
        broken = false;
        let (start, end) = (point.start.max(answer.from) as i64, point.end as i64);
        let Some(stretch) = line.stretches.last_mut() else { continue };
        if values.min == values.max {
            stretch.push((start, f64::from(values.mean)));
        } else {
            // Both ends of what was read in this time, so that no short peak is lost.
            stretch.push((start, f64::from(values.min)));
            stretch.push((start + (end - start) / 2, f64::from(values.max)));
        }
    }
    line
}

/// `old` is when the last message came, as words and as the service wrote it, if that was a while ago. The chart then
/// ends there and not now.
fn chart(line: Line, reading: Reading, name: &str, now: Option<f64>, range: Range, old: Option<(&str, &str)>) -> Chart {
    let unit = reading.unit();
    let seen = old.map(|(at, _)| at);
    let (from, middle) = match seen {
        None => range.marks(),
        Some(_) => range.marks_before(),
    };
    let when = seen.map_or("Now".into(), |at| format!("At {at}"));
    let since = |seconds: i64| match seen {
        None => ago(seconds),
        Some(at) if seconds < 60 => format!("at {at}"),
        Some(at) => format!("{} before {at}", duration(seconds)),
    };
    let said = now.map_or(format!("{when}: no reading"), |v| format!("{when} {}", unit.words(v)));
    // Old news has no room for the time on the line. It is under the chart's right end, and in the banner.
    let shown = match old {
        None => said.clone(),
        Some(_) => now.map_or(NO_READING.into(), |v| unit.words(v)),
    };
    let mut chart = Chart {
        name: name.into(),
        now: shown,
        from,
        middle,
        until: seen.map_or("Now".into(), str::to_owned),
        ..Chart::default()
    };
    let length = range.seconds();
    let stretches = &line.stretches;
    let every = stretches.iter().flatten().copied();
    // Of equal values the latest one, which is the one somebody remembers.
    let high = every.clone().max_by(|a, b| a.1.total_cmp(&b.1));
    let low = every.rev().min_by(|a, b| a.1.total_cmp(&b.1));
    let title = format!("{name}, last {}. {said}.", range.name());
    let (Some((high_time, high)), Some((low_time, low)), true) = (high, low, line.reaches) else {
        chart.empty = line.empty;
        chart.spoken = format!("{title} {}", chart.empty);
        return chart;
    };

    let span = (high - low).max(unit.span());
    // Only a temperature goes below zero.
    let middle = (high + low) / 2.0 + span / 2.0;
    let top = if low < 0.0 { middle } else { middle.max(span) };
    let level = |value: f64| (top - value) / span;
    let start = line.end - length;
    let x = |at: i64| (at - start) as f64 / length as f64 * WIDTH;
    let width = (length / COLUMNS).max(1);
    for stretch in stretches {
        for (i, (at, value)) in thinned(stretch, width).into_iter().enumerate() {
            let command = if i == 0 { 'M' } else { 'L' };
            chart.path.push_str(&format!("{command} {:.1} {:.1} ", x(at), level(value) * HEIGHT));
        }
        // A single reading between two gaps would not show without a length.
        if let &[(at, value)] = stretch.as_slice() {
            chart.path.push_str(&format!("L {:.1} {:.1} ", x(at) + 2.0, level(value) * HEIGHT));
        }
    }
    chart.path.truncate(chart.path.trim_end().len());

    chart.high_at = level(high);
    chart.low_at = level(low);
    chart.high_mark = unit.words(high);
    let low_mark = unit.words(low);
    if low_mark != chart.high_mark {
        chart.low_mark = low_mark.clone();
    }
    let (high_back, low_back) = (line.end - high_time, line.end - low_time);
    let highest = format!("Highest {}, {}", chart.high_mark, since(high_back));
    let lowest = format!("Lowest {low_mark}, {}", since(low_back));
    // On the screen an old chart gives the time of day, which is shorter. A week needs the day, so it counts days.
    let short = |what: &str, value: &str, back: i64, long: &str| match old {
        None => long.to_owned(),
        Some((_, timestamp)) if range.seconds() <= DAY => match clock_before(timestamp, back) {
            Some(clock) => format!("{what} {value} at {clock}"),
            None => format!("{what} {value}"),
        },
        Some((at, _)) if back < 60 => format!("{what} {value} at {at}"),
        Some(_) => format!("{what} {value}, {}", ago(back)),
    };
    chart.highest = short("Highest", &chart.high_mark, high_back, &highest);
    chart.lowest = short("Lowest", &low_mark, low_back, &lowest);

    let missing = missing(&line, start);
    let mut spoken = format!("{title} {highest}. {lowest}.");
    if missing > 0 || stretches.len() > 1 || line.holes {
        chart.note = "Nothing was read where there is no line.";
        if missing >= 60 {
            spoken.push_str(&format!(" Nothing was read for {} of this time.", duration(missing)));
        } else {
            spoken.push_str(" The line has short breaks where nothing was read.");
        }
    }
    chart.spoken = spoken;
    chart
}

/// Why there is no line.
fn nothing(history: &History, reading: Reading, range: Range) -> String {
    if !reading.in_service_history() && !history.has(reading) {
        "Today's service keeps no history of this reading. That comes later.".into()
    } else if range.seconds() > history.keeps && history.keeps > HOUR {
        // Only the pretend PC keeps more.
        format!("The pretend PC has no readings for {}.", range.name())
    } else if range.seconds() > history.keeps {
        format!("Today's service keeps one hour, so {} can't be shown yet. That comes later.", range.name())
    } else {
        format!("Nothing was read in the last {}.", range.name())
    }
}

/// Seconds of the chart without a reading.
fn missing(line: &Line, start: i64) -> i64 {
    let mut end = start;
    let mut missing = 0;
    for (i, stretch) in line.stretches.iter().enumerate() {
        let (Some(&(first, _)), Some(&(last, _))) = (stretch.first(), stretch.last()) else { continue };
        // Between two stretches something is always missing. At the left end only a real silence counts.
        if i > 0 || first - end > line.quiet {
            missing += first - end;
        }
        end = last;
    }
    if line.end - end > line.quiet {
        missing += line.end - end;
    }
    missing
}

fn duration(seconds: i64) -> String {
    let many = |n: i64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    if seconds < HOUR {
        format!("{} min", seconds / 60)
    } else if seconds < 2 * DAY {
        many(seconds / HOUR, "hour")
    } else {
        many(seconds / DAY, "day")
    }
}

fn ago(seconds: i64) -> String {
    if seconds < 60 { "just now".into() } else { format!("{} ago", duration(seconds)) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::state::{Fan, System};

    /// Processor temperatures at these seconds, ending at `now`.
    fn pc(keeps: i64, now: i64, read: &[(i64, Option<f64>)]) -> State {
        let mut history = History::new(keeps, QUIET);
        for &(at, value) in read {
            history.add(at, [(Reading::CpuTemp, value)]);
        }
        history.end_at(now);
        State { history: Arc::new(history), ..State::default() }
    }

    fn cpu(state: &State, range: Range) -> Chart {
        page(state, Reading::CpuTemp, range).chart
    }

    #[test]
    fn a_line_never_crosses_a_gap() {
        let now = 100_000;
        // A missed reading, and then a silence.
        let read = [(-100, 40.0), (-99, 41.0), (-97, 42.0), (-96, 43.0), (-1, 44.0), (0, 45.0)];
        let mut read: Vec<_> = read.iter().map(|&(t, v)| (now + t, Some(v))).collect();
        read.insert(2, (now - 98, None));
        let chart = cpu(&pc(HOUR, now, &read), Range::HalfHour);
        assert_eq!(chart.path.matches('M').count(), 3, "{}", chart.path);
        assert_eq!(chart.note, "Nothing was read where there is no line.");
        assert!(chart.spoken.ends_with("Nothing was read for 29 min of this time."), "{}", chart.spoken);
    }

    #[test]
    fn highest_and_lowest_are_said_with_when() {
        let read: Vec<_> = (0..=1800).map(|s| (s, Some(if s == 600 { 71.0 } else { 40.0 }))).collect();
        let chart = cpu(&pc(HOUR, 1800, &read), Range::HalfHour);
        assert_eq!((chart.highest.as_str(), chart.lowest.as_str()), ("Highest 71 °C, 20 min ago", "Lowest 40 °C, just now"));
        assert_eq!((chart.high_mark.as_str(), chart.low_mark.as_str(), chart.note), ("71 °C", "40 °C", ""));
        assert_eq!((chart.high_at, chart.low_at), (0.0, 1.0));
        assert!(chart.path.matches('L').count() < 1100, "thinned");
        assert!(chart.path.contains(" 333.3 0.0"), "the short peak is still there: {}", chart.path);
    }

    #[test]
    fn a_steady_reading_is_a_line_in_the_middle_with_one_mark() {
        let chart = cpu(&pc(HOUR, 2, &[(1, Some(48.0)), (2, Some(48.0))]), Range::HalfHour);
        assert_eq!((chart.high_at, chart.low_at, chart.low_mark.as_str()), (0.5, 0.5, ""));
    }

    #[test]
    fn a_single_reading_still_shows() {
        let chart = cpu(&pc(HOUR, 1800, &[(1800, Some(48.0))]), Range::HalfHour);
        assert_eq!(chart.path, "M 1000.0 100.0 L 1002.0 100.0");
    }

    #[test]
    fn what_is_not_kept_is_said_and_not_drawn() {
        let state = pc(HOUR, 10, &[(10, Some(48.0))]);
        for (range, words) in [(Range::Day, "so 24 hours can't be shown yet"), (Range::Week, "so 7 days can't be shown yet")] {
            let chart = cpu(&state, range);
            assert!(chart.path.is_empty() && chart.highest.is_empty() && chart.empty.contains(words), "{}", chart.empty);
        }
        let board = State { system: System { board_temp: Some(36.0), ..System::default() }, ..state };
        let chart = page(&board, Reading::Board, Range::HalfHour).chart;
        assert_eq!(chart.empty, "Today's service keeps no history of this reading. That comes later.");
        assert_eq!(chart.now, "Now 36 °C");
    }

    #[test]
    fn nothing_is_made_up() {
        let page = page(&State::default(), Reading::Fan(9), Range::HalfHour);
        let shown: Vec<_> = page.choices.iter().map(|c| (c.name.as_str(), c.value.as_str())).collect();
        assert_eq!(shown.len(), 4);
        assert!(shown.iter().all(|(_, value)| *value == NO_READING));
        assert_eq!(page.picked, 0);
        assert_eq!(page.chart.empty, "Nothing was read in the last 30 minutes.");
        assert_eq!(
            page.chart.spoken,
            "Processor temperature, last 30 minutes. Now: no reading. Nothing was read in the last 30 minutes."
        );
    }

    #[test]
    fn a_reading_of_zero_degrees_is_no_reading() {
        let chart = cpu(&pc(HOUR, 2, &[(1, Some(0.0)), (2, Some(f64::NAN))]), Range::HalfHour);
        assert!(chart.path.is_empty() && !chart.empty.is_empty());
    }

    #[test]
    fn an_old_chart_never_says_now() {
        let state = crate::demo::in_state("old", "Gaming").unwrap();
        let page = page(&state, Reading::CpuTemp, Range::HalfHour);
        assert_eq!(page.choices[0].value, "48 °C at 22:14");
        let chart = page.chart;
        assert_eq!((chart.now.as_str(), chart.until.as_str()), ("48 °C", "22:14"));
        assert_eq!(chart.from, "30 min earlier");
        for words in [&chart.highest, &chart.lowest, &chart.spoken] {
            assert!(!words.contains("ago") && !words.contains("just now"), "{words}");
        }
    }

    #[test]
    fn an_old_chart_gives_short_lines_with_the_time_of_day() {
        let read: Vec<_> = (0..=1800)
            .map(|s| {
                (
                    s,
                    Some(match s {
                        180 => 46.0,
                        780 => 54.0,
                        _ => 48.0,
                    }),
                )
            })
            .collect();
        let timestamp = "2026-12-30T22:14:00+01:00".into();
        let system = System { cpu_temp: Some(48.0), ..System::default() };
        let state = State { service: crate::health::Service::Old, timestamp, system, ..pc(WEEK, 1800, &read) };
        for range in [Range::HalfHour, Range::Day] {
            let chart = cpu(&state, range);
            assert_eq!(
                (chart.now.as_str(), chart.highest.as_str(), chart.lowest.as_str()),
                ("48 °C", "Highest 54 °C at 21:57", "Lowest 46 °C at 21:47")
            );
            assert!(chart.spoken.contains("Highest 54 °C, 17 min before 22:14"), "{}", chart.spoken);
        }
        assert_eq!(cpu(&state, Range::Week).highest, "Highest 54 °C, 17 min ago");
        assert_eq!(clock_before("2026-12-30T00:05:00+01:00", 600).as_deref(), Some("23:55"));
        assert_eq!(clock_before("", 0), None);
    }

    #[test]
    fn reads_the_dates_csharp_writes() {
        for (text, at) in [
            ("1970-01-01T00:00:00+00:00", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2026-12-30T09:15:00.1234567+01:00", 1_798_618_500),
            ("2026-12-30T02:45:00-05:30", 1_798_618_500),
            ("2027-03-01T00:00:00Z", 1_803_859_200),
        ] {
            assert_eq!(seconds(text), Some(at), "{text}");
        }
        for text in ["", "2026-12-30", "2026-12-30T09:15:00", "2026-13-01T00:00:00Z", "2026-12-30T09:15:00.é+01:00"] {
            assert_eq!(seconds(text), None, "{text}");
        }
    }

    #[test]
    fn takes_what_the_service_sends() {
        let sample = |second: u32, rpm: u32| -> Sample {
            let time = format!("2026-12-30T09:00:{second:02}.5+00:00");
            serde_json::from_value(
                json!({ "timestamp": time, "cpuTemp": 50, "netDownMbps": 3, "fanRpms": { "2": rpm, "7": null } }),
            )
            .unwrap()
        };
        let mut history = History::default();
        history.take(&[sample(1, 900), sample(2, 910)], false, "2026-12-30T09:00:02.9+00:00");
        history.take(&[sample(3, 920)], true, "2026-12-30T09:00:30+00:00");
        assert_eq!(history.stretches(Reading::Fan(2), HOUR).concat().len(), 3);
        assert!(!history.has(Reading::Fan(7)) && !history.has(Reading::GpuTemp) && history.has(Reading::Download));
        let state =
            State { history: Arc::new(history.clone()), fans: vec![Fan { header: 2, ..Fan::default() }], ..State::default() };
        let page = page(&state, Reading::Fan(2), Range::HalfHour);
        assert_eq!(page.choices[page.picked].name, "Fan header 2 speed");
        assert_eq!(page.chart.highest, "Highest 920 rpm, just now", "27 s before the message's own time");

        // Without `delta` it starts over.
        history.take(&[sample(5, 1)], false, "");
        assert_eq!(history.stretches(Reading::Fan(2), HOUR).concat().len(), 1);
    }

    #[test]
    fn keeps_one_hour_and_follows_a_clock_that_was_set_back() {
        let mut history = History::default();
        for at in 0..=2 * HOUR {
            history.add(at, [(Reading::CpuTemp, Some(40.0))]);
        }
        assert_eq!((history.moments.len(), history.moments[0].at), (3601, HOUR));
        history.add(HOUR + 10, [(Reading::CpuTemp, Some(40.0))]);
        assert_eq!((history.moments.len(), history.now), (11, HOUR + 10));
    }

    #[test]
    fn the_names_for_the_command_line() {
        for (key, reading) in [("cpu-temp", Reading::CpuTemp), ("fan-2", Reading::Fan(2)), ("disk-1", Reading::Disk(1))] {
            assert_eq!(Reading::parse(key), Some(reading));
        }
        assert_eq!((Reading::parse("fan-x"), Reading::parse("nothing"), Range::parse("1h")), (None, None, None));
        assert_eq!(RANGES.map(Range::name), ["30 minutes", "24 hours", "7 days", "90 days"]);
    }

    fn watts() -> Series {
        Series::Device { device: "com.example.plug:1".parse().unwrap(), reading: DeviceReading::Watts }
    }

    fn kept_pc(answer: serde_json::Value) -> State {
        let mut kept = Kept::default();
        kept.listed(HistoryList { on: true, bytes: 1, series: vec![watts()] });
        kept.range = serde_json::from_value(answer).ok().map(Arc::new);
        assert!(kept.range.is_some());
        State { kept: Some(kept), ..State::default() }
    }

    #[test]
    fn a_kept_line_is_drawn_from_what_the_core_answered() {
        let point = |start: u64, min: f64, max: f64, gap: bool| {
            let values = json!({ "min": min, "max": max, "mean": min });
            json!({ "start": start, "end": start + 1, "values": values, "gapBefore": gap, "gapInside": false })
        };
        let series = json!({ "of": "device", "device": "com.example.plug:1", "reading": "watts" });
        let points = [point(99_000, 40.0, 40.0, false), point(99_001, 40.0, 90.0, false), point(99_900, 41.0, 41.0, true)];
        let state = kept_pc(json!({ "series": series, "from": 98_200, "to": 100_000, "points": points }));
        let reading = Reading::Kept(0, Unit::Watts);
        let shown = page(&state, reading, Range::HalfHour);
        assert_eq!(shown.choices[shown.picked].name, "A device that is gone power");
        let chart = shown.chart;
        assert_eq!((chart.high_mark.as_str(), chart.low_mark.as_str()), ("90 W", "40 W"));
        assert_eq!(chart.path.matches('M').count(), 2, "a gap: {}", chart.path);
        // The answer is for half an hour, so it isn't drawn as a day.
        assert_eq!(page(&state, reading, Range::Day).chart.empty, "Looking it up.");

        // What the core no longer has is not drawn.
        let mut kept = state.kept.clone().unwrap();
        kept.listed(HistoryList::default());
        assert!(kept.range.is_none() && kept.seen == [watts()]);
    }

    #[test]
    fn asks_only_for_the_picked_line_and_no_more_points_than_it_draws() {
        let mut kept = Kept::default();
        kept.listed(HistoryList { on: true, bytes: 1, series: vec![watts()] });
        let state = State { kept: Some(kept), ..State::default() };
        assert_eq!(asks(&state, Reading::CpuTemp, Range::Day, 1_000_000), [Ask::HistoryList(Nothing {})]);
        let asked = asks(&state, Reading::Kept(0, Unit::Watts), Range::NinetyDays, 10_000_000);
        let range = RangeAsk::new(watts(), 10_000_000 - 7_776_000, 10_000_000, 250).unwrap();
        assert_eq!(asked, [Ask::HistoryList(Nothing {}), Ask::HistoryRange(range)]);
    }
}
