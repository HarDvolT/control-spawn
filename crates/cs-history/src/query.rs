//! Points for a chart.

use crate::block::{Block, BlockId};
use crate::bucket::{Bucket, Values};
use crate::history::History;
use crate::{LATEST, Seconds};

/// Which readings to show, from `from` up to but not including `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query<'a> {
    pub series: &'a str,
    pub from: Seconds,
    pub to: Seconds,
    /// At most this many points come back. The width of the chart in pixels is plenty.
    pub max_points: usize,
    /// Silence longer than this is a gap. Use a few times the normal wait between two readings of this series.
    pub quiet: Seconds,
}

/// One stretch of time on the chart. Never draw a line through a point without values, or across `gap_before`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub start: Seconds,
    /// Not included.
    pub end: Seconds,
    /// `None`: every reading in this stretch was missing. Show nothing here, not 0.
    pub values: Option<Values>,
    /// How many readings were missing.
    pub missed: u32,
    /// Nothing was recorded between the point before and this one, such as while the PC was off.
    pub gap_before: bool,
    /// Something is missing inside this stretch too, though it may have values.
    pub gap_inside: bool,
}

impl History {
    /// The points of one series, in order. Readings that weren't saved yet are included. `fetch` works as in
    /// [`History::save`]. A block it can't give, or that is damaged, shows as a gap.
    pub fn points(&self, query: &Query, mut fetch: impl FnMut(BlockId) -> Option<Vec<u8>>) -> Vec<Point> {
        let Query { series, from, max_points, quiet, .. } = *query;
        let to = query.to.min(LATEST + 1);
        if from >= to || max_points == 0 {
            return Vec::new();
        }
        let mut found: Vec<(Seconds, Seconds, Bucket)> = Vec::new();
        let mut collect = |block: &Block| {
            let step = block.level.step();
            let inside = |(name, start, bucket): (&str, Seconds, &Bucket)| {
                (name == series && start < to && start + step > from).then_some((start, start + step, *bucket))
            };
            found.extend(block.buckets().filter_map(inside));
        };
        let whole = |id: &BlockId| self.open.get(id).is_some_and(|open| open.whole);
        for id in self.stored_between(from, to).filter(|id| !whole(id)) {
            if let Some(Ok(block)) = fetch(id).map(|bytes| Block::decode(id, &bytes, |name| name == series)) {
                collect(&block);
            }
        }
        for open in self.open.values() {
            collect(&open.block);
        }
        // Finer first. Two levels only overlap after the PC's clock was set back.
        found.sort_by_key(|(start, end, _)| (*start, *end));

        // Fixed places on the time line, so points don't dance while the chart moves on.
        let width = if max_points == 1 { to } else { (to - from).div_ceil(max_points as u64 - 1).max(1) };
        let mut points: Vec<Point> = Vec::new();
        let mut last_place = None;
        for (start, end, bucket) in found {
            let place = start.max(from) / width;
            let silent = points.last().is_some_and(|p| start.saturating_sub(p.end) > quiet);
            match points.last_mut().filter(|_| last_place == Some(place)) {
                Some(p) => {
                    let mut sum = Bucket { values: p.values, missed: p.missed };
                    sum.merge(&bucket);
                    *p = Point {
                        end: p.end.max(end),
                        values: sum.values,
                        missed: sum.missed,
                        gap_inside: p.gap_inside || silent || bucket.missed > 0,
                        ..*p
                    };
                }
                None => points.push(Point {
                    start,
                    end,
                    values: bucket.values,
                    missed: bucket.missed,
                    gap_before: silent,
                    gap_inside: bucket.missed > 0,
                }),
            }
            last_place = Some(place);
        }
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::tests::T0;
    use crate::history::Limits;
    use crate::history::tests::{Store, save};
    use proptest::prelude::*;

    fn query(from: Seconds, to: Seconds, max_points: usize) -> Query<'static> {
        Query { series: "cpu", from, to, max_points, quiet: 3 }
    }

    #[test]
    fn missing_readings_and_silence_look_different_from_zero() {
        let mut h = History::new(Limits::default());
        for (second, value) in [(0, Some(0.0)), (1, None), (2, Some(5.0)), (60, Some(6.0))] {
            h.add(T0 + second, "cpu", value).unwrap();
            h.add(T0 + second, "gpu", Some(99.0)).unwrap();
        }
        let points = h.points(&query(T0, T0 + 100, 1000), |_| None);
        let short: Vec<_> = points.iter().map(|p| (p.start - T0, p.values.map(|v| v.mean), p.gap_before)).collect();
        assert_eq!(short, [(0, Some(0.0), false), (1, None, false), (2, Some(5.0), false), (60, Some(6.0), true)]);
        let one = h.points(&query(T0, T0 + 100, 1), |_| None);
        assert_eq!(one.len(), 1);
        assert!(one[0].gap_inside && one[0].missed == 1);
        assert_eq!(one[0].values.map(|v| (v.min, v.max, v.count)), Some((0.0, 6.0, 3)));
    }

    #[test]
    fn a_long_range_reads_every_level_and_the_unsaved_rest() {
        let (mut h, mut store) = (History::new(Limits::default()), Store::new());
        let minutes = 10 * 24 * 60;
        for minute in 0..minutes {
            h.add(T0 + minute * 60, "cpu", Some(if minute == 7 { 95.0 } else { 40.0 })).unwrap();
        }
        save(&mut h, &mut store);
        h.add(T0 + minutes * 60, "cpu", Some(41.0)).unwrap();
        let ask = Query { quiet: 300, ..query(T0, T0 + minutes * 60 + 1, 200) };
        let points = h.points(&ask, |id| store.get(&id).cloned());
        assert!(points.len() > 150 && points.len() <= 200, "{}", points.len());
        assert!(points.iter().all(|p| !p.gap_before && !p.gap_inside));
        assert_eq!(points[0].values.map(|v| v.max), Some(95.0), "the short spike is still there ten days later");
        assert_eq!(points.iter().filter_map(|p| p.values).map(|v| u64::from(v.count)).sum::<u64>(), minutes + 1);
        let holes = h.points(&ask, |id| store.get(&id).filter(|_| id.level != 1).cloned());
        assert_eq!(holes.iter().filter(|p| p.gap_before || p.gap_inside).count(), 1, "what can't be read is a gap");
    }

    #[test]
    fn odd_questions_get_an_empty_answer() {
        let mut h = History::new(Limits::default());
        h.add(T0, "cpu", Some(1.0)).unwrap();
        assert!(h.points(&query(T0 + 1, T0, 10), |_| None).is_empty());
        assert!(h.points(&query(T0, T0 + 1, 0), |_| None).is_empty());
        assert!(h.points(&query(T0 + 1, u64::MAX, usize::MAX), |_| None).is_empty());
        assert_eq!(h.points(&query(0, u64::MAX, usize::MAX), |_| None).len(), 1);
        assert_eq!(h.points(&query(0, u64::MAX, 1), |_| None).len(), 1);
    }

    proptest! {
        #[test]
        fn never_more_points_than_asked(
            readings in prop::collection::vec((0..100_000u64, prop::option::of(1.0..90.0f64)), 1..100),
            from in 0..100_000u64, len in 1..100_000u64, max in 1..50usize,
        ) {
            let (mut h, mut store) = (History::new(Limits::default()), Store::new());
            for (time, value) in &readings {
                h.add(T0 + time, "cpu", *value).unwrap();
            }
            save(&mut h, &mut store);
            let points = h.points(&query(T0 + from, T0 + from + len, max), |id| store.get(&id).cloned());
            prop_assert!(points.len() <= max);
            prop_assert!(points.windows(2).all(|p| p[0].start < p[1].start));
            prop_assert!(points.iter().all(|p| p.values.is_some() || p.missed > 0));
            // Kept in half as many bytes, a value just below 90 becomes 90.
            prop_assert!(points.iter().filter_map(|p| p.values).all(|v| v.min >= 1.0 && v.max <= 90.0));
        }
    }
}
