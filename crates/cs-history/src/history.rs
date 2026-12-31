//! Which blocks exist, when they get coarser, and when they go.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::block::{Block, BlockId, CLOCK_ID, Damage, LONGEST_NAME, Level, VERSION, decode_clock, encode_clock};
use crate::bucket::Bucket;
use crate::clock::{Clock, DAY, HOUR};
use crate::{LATEST, Seconds};

/// Far more than a PC has. It keeps one runaway sensor list from filling the memory.
const MOST_SERIES: usize = 512;

/// How much is kept. It can be less than 90 days and 50 MB, never more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    age: Seconds,
    bytes: u64,
}

impl Limits {
    pub const MAX_AGE: Seconds = 90 * DAY;
    /// 50 MB with a million bytes each. It counts whole blocks with their frames, not what a database adds around them.
    pub const MAX_BYTES: u64 = 50_000_000;

    /// Anything above the maximum becomes the maximum. An hour is the least, because the newest hour is always shown.
    pub fn new(age: Seconds, bytes: u64) -> Self {
        Self { age: age.clamp(HOUR, Self::MAX_AGE), bytes: bytes.min(Self::MAX_BYTES) }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(Self::MAX_AGE, Self::MAX_BYTES)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AddError {
    #[error("a series needs a name of 1 to {LONGEST_NAME} bytes")]
    Name,
    #[error("more than {MOST_SERIES} series at once")]
    TooMany,
    #[error("the time is after the year 9999")]
    Time,
}

/// What to do to the stored blocks. Do all of it in one transaction. If that fails, call [`History::load`] again.
/// Without transactions, write first and delete last: a block that was already merged is recognised.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Each one replaces the stored block with the same key, if there is one.
    pub write: Vec<(BlockId, Vec<u8>)>,
    pub delete: Vec<BlockId>,
    /// Blocks that turned out to be damaged on the way.
    pub dropped: Vec<Dropped>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    pub id: BlockId,
    pub why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Why {
    /// The next [`Changes`] delete it.
    #[error("damaged: {0}")]
    Damaged(Damage),
    /// Not shown, but not thrown away either: after an update it can be read again.
    #[error("written by a newer version")]
    Newer,
    #[error("a later copy of the same block was used")]
    Duplicate,
}

pub(crate) struct Open {
    pub block: Block,
    /// False while a stored block with the same key still has to be merged in, such as after a restart.
    pub whole: bool,
    dirty: bool,
}

/// The history. It holds a list of the stored blocks and the newest readings, not the stored blocks themselves.
///
/// `fetch` gives the stored bytes of a block. `None` means "can't read it now": it is left alone and tried again later.
pub struct History {
    limits: Limits,
    clock: Option<Clock>,
    /// The clock block as it is stored.
    clock_bytes: Vec<u8>,
    /// Every stored block except the clock, with its size.
    stored: BTreeMap<BlockId, u64>,
    /// The series in each stored block, so that listing them reads no block.
    names: BTreeMap<BlockId, Vec<String>>,
    pub(crate) open: BTreeMap<BlockId, Open>,
    /// Damaged blocks, deleted at the next save.
    broken: BTreeSet<BlockId>,
    newest: Option<BlockId>,
}

impl History {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            clock: None,
            clock_bytes: Vec::new(),
            stored: BTreeMap::new(),
            names: BTreeMap::new(),
            open: BTreeMap::new(),
            broken: BTreeSet::new(),
            newest: None,
        }
    }

    /// Checks every stored block. A bad one is left out and listed, and never takes another one with it.
    pub fn load<B: AsRef<[u8]>>(limits: Limits, blocks: impl IntoIterator<Item = (BlockId, B)>) -> (Self, Vec<Dropped>) {
        let mut history = Self::new(limits);
        let mut dropped = Vec::new();
        for (id, bytes) in blocks {
            let bytes = bytes.as_ref();
            let why = if id.version > VERSION {
                history.stored.insert(id, bytes.len() as u64).map_or(Why::Newer, |_| Why::Duplicate)
            } else {
                match history.check(id, bytes) {
                    Ok(false) => continue,
                    Ok(true) => Why::Duplicate,
                    Err(damage) => {
                        history.broken.insert(id);
                        Why::Damaged(damage)
                    }
                }
            };
            dropped.push(Dropped { id, why });
        }
        // An earlier or later good copy under the same key wins over a damaged one.
        history.broken.retain(|id| !history.stored.contains_key(id) && (*id != CLOCK_ID || history.clock_bytes.is_empty()));
        if history.clock.is_none() {
            // Without the clock block, the newest reading is the best guess. A guess that is wrong is replaced after a day.
            history.clock = history.stored.keys().filter(|id| id.version == VERSION).map(|id| id.end()).max().map(Clock::at);
        }
        (history, dropped)
    }

    /// Notes one good block. True when it takes the place of an earlier copy.
    fn check(&mut self, id: BlockId, bytes: &[u8]) -> Result<bool, Damage> {
        if id == CLOCK_ID {
            self.clock = Some(decode_clock(bytes)?);
            return Ok(!std::mem::replace(&mut self.clock_bytes, bytes.to_vec()).is_empty());
        }
        let block = Block::decode(id, bytes, |_| true)?;
        self.names.insert(id, block.series.into_keys().collect());
        Ok(self.stored.insert(id, bytes.len() as u64).is_some())
    }

    /// Adds one reading. `None`, NaN and infinity are kept as missing, never as 0.
    /// Two readings in the same second are both counted, so a timer that is a little early loses nothing.
    pub fn add(&mut self, now: Seconds, series: &str, value: Option<f64>) -> Result<(), AddError> {
        if now > LATEST {
            return Err(AddError::Time);
        }
        if series.is_empty() || series.len() > LONGEST_NAME {
            return Err(AddError::Name);
        }
        let id = BlockId::holding(Level::Second, now);
        let whole = !self.stored.contains_key(&id);
        let open = self.open.entry(id).or_insert_with(|| Open { block: Block::holding(Level::Second, now), whole, dirty: false });
        if open.block.series.len() >= MOST_SERIES && !open.block.series.contains_key(series) {
            return Err(AddError::TooMany);
        }
        open.block.add(now, series, &Bucket::reading(value));
        open.dirty = true;
        self.newest = Some(id);
        self.clock.get_or_insert(Clock::at(now)).tick(now);
        Ok(())
    }

    /// The time, when there is no reading to bring it. Without this, nothing would age while nothing is recorded.
    pub fn tick(&mut self, now: Seconds) {
        if let Some(clock) = self.clock.as_mut().filter(|_| now <= LATEST) {
            clock.tick(now);
        }
    }

    /// Every series there is something of. A newer version's blocks can't be read, so theirs aren't known.
    pub fn series(&self) -> BTreeSet<&str> {
        let stored = self.names.iter().filter(|(id, _)| self.stored.contains_key(id)).flat_map(|(_, names)| names);
        let open = self.open.values().flat_map(|open| open.block.series.keys());
        stored.chain(open).map(String::as_str).collect()
    }

    /// Everything that must change in the store: new readings, blocks that get coarser, and blocks past a limit.
    /// Call it about once a minute and before stopping. How often doesn't change the result, only what a crash can cost.
    pub fn save(&mut self, mut fetch: impl FnMut(BlockId) -> Option<Vec<u8>>) -> Changes {
        let mut changes = Changes::default();
        let before: BTreeSet<BlockId> = self.stored.keys().copied().chain(std::mem::take(&mut self.broken)).collect();
        if let Some(clock) = self.clock {
            self.complete(&mut fetch, &mut changes);
            for level in Level::ALL {
                self.thin(level, &clock, &mut fetch, &mut changes);
            }
            let mut fresh = self.encode();
            self.enforce(&clock);
            fresh.retain(|id, _| self.stored.contains_key(id));
            changes.write.extend(fresh);
            let bytes = encode_clock(&clock);
            if bytes != self.clock_bytes && bytes.len() as u64 <= self.limits.bytes {
                changes.write.push((CLOCK_ID, bytes.clone()));
                self.clock_bytes = bytes;
            }
        }
        let written: BTreeSet<BlockId> = changes.write.iter().map(|(id, _)| *id).collect();
        changes.delete = before.into_iter().filter(|id| !self.stored.contains_key(id) && !written.contains(id)).collect();
        // Older blocks can be fetched again when they are needed. Ones that couldn't be completed must wait here.
        let newest = self.newest;
        self.open.retain(|id, open| Some(*id) == newest || !open.whole);
        self.names.retain(|id, _| self.stored.contains_key(id));
        changes
    }

    /// The keys of our own stored blocks that touch this time, for [`History::points`].
    pub(crate) fn stored_between(&self, from: Seconds, to: Seconds) -> impl Iterator<Item = BlockId> {
        self.stored.keys().copied().filter(move |id| id.version == VERSION && id.start < to && id.end() > from)
    }

    /// Reads a stored block. `Ok(None)`: it can't be read now. A damaged one is taken off the list.
    fn read(
        &mut self,
        id: BlockId,
        fetch: &mut impl FnMut(BlockId) -> Option<Vec<u8>>,
        changes: &mut Changes,
    ) -> Result<Option<Block>, Damage> {
        let Some(bytes) = fetch(id) else { return Ok(None) };
        Block::decode(id, &bytes, |_| true).map(Some).inspect_err(|damage| {
            self.stored.remove(&id);
            changes.dropped.push(Dropped { id, why: Why::Damaged(*damage) });
        })
    }

    /// Merges in what was stored under the same keys before a restart.
    fn complete(&mut self, fetch: &mut impl FnMut(BlockId) -> Option<Vec<u8>>, changes: &mut Changes) {
        let halves: Vec<BlockId> = self.open.iter().filter(|(_, o)| !o.whole).map(|(id, _)| *id).collect();
        for id in halves {
            let old = match self.read(id, fetch, changes) {
                Ok(None) => continue,
                Ok(old) => old,
                Err(_) => None,
            };
            if let Some(open) = self.open.get_mut(&id) {
                if let Some(old) = old {
                    open.block.merge(&old);
                }
                open.whole = true;
            }
        }
    }

    /// Hands the blocks of one level that are old enough to the next level.
    fn thin(&mut self, level: Level, clock: &Clock, fetch: &mut impl FnMut(BlockId) -> Option<Vec<u8>>, changes: &mut Changes) {
        let (Some(keep), Some(next)) = (level.keep(), level.next()) else { return };
        let ids: BTreeSet<BlockId> = self.stored.keys().chain(self.open.keys()).copied().collect();
        for id in ids {
            let ours = id.version == VERSION && id.level() == Some(level);
            if !ours || clock.nearest(id.start, id.end()) <= keep || self.is_expired(id, clock) {
                continue;
            }
            let target = BlockId::holding(next, id.start);
            if !self.make_whole(id, fetch, changes) {
                continue;
            }
            if !self.make_whole(target, fetch, changes) {
                // It was there and can't be read now: writing a new one would lose it. A key that isn't stored is new.
                if self.stored.contains_key(&target) {
                    continue;
                }
                self.open.insert(target, Open { block: Block::holding(next, id.start), whole: true, dirty: true });
            }
            self.stored.remove(&id);
            if let (Some(fine), Some(coarse)) = (self.open.remove(&id), self.open.get_mut(&target))
                && !coarse.block.contains(&fine.block)
            {
                coarse.block.merge(&fine.block);
                coarse.dirty = true;
            }
        }
    }

    /// Gets all of a block into memory. False when there is none, or it can't be read now.
    fn make_whole(&mut self, id: BlockId, fetch: &mut impl FnMut(BlockId) -> Option<Vec<u8>>, changes: &mut Changes) -> bool {
        if let Some(open) = self.open.get(&id) {
            return open.whole;
        }
        if !self.stored.contains_key(&id) {
            return false;
        }
        let Ok(Some(block)) = self.read(id, fetch, changes) else { return false };
        self.open.insert(id, Open { block, whole: true, dirty: false });
        true
    }

    /// Turns changed blocks into bytes and notes their size.
    fn encode(&mut self) -> BTreeMap<BlockId, Vec<u8>> {
        let mut fresh = BTreeMap::new();
        for (id, open) in self.open.iter_mut().filter(|(_, o)| o.dirty && o.whole) {
            let bytes = open.block.encode();
            self.stored.insert(*id, bytes.len() as u64);
            self.names.insert(*id, open.block.series.keys().cloned().collect());
            open.dirty = false;
            fresh.insert(*id, bytes);
        }
        fresh
    }

    fn is_expired(&self, id: BlockId, clock: &Clock) -> bool {
        clock.farthest(id.start, id.end()) > self.limits.age
    }

    /// Age first, then size. A newer version's blocks count too, or the limits would mean nothing after Go back.
    fn enforce(&mut self, clock: &Clock) {
        let expired: Vec<BlockId> =
            self.stored.keys().chain(self.open.keys()).copied().filter(|id| self.is_expired(*id, clock)).collect();
        for id in expired {
            self.forget(id);
        }
        let mut total = self.bytes_with(encode_clock(clock).len() as u64);
        if total <= self.limits.bytes {
            return;
        }
        let mut oldest: Vec<BlockId> = self.stored.keys().copied().collect();
        oldest.sort_by_key(|id| std::cmp::Reverse((clock.farthest(id.start, id.end()), *id)));
        for id in oldest {
            if total <= self.limits.bytes {
                break;
            }
            total -= self.stored.get(&id).copied().unwrap_or(0);
            self.forget(id);
        }
    }

    fn forget(&mut self, id: BlockId) {
        self.stored.remove(&id);
        self.open.remove(&id);
    }

    fn bytes_with(&self, clock: u64) -> u64 {
        self.stored.values().fold(clock, |sum, len| sum.saturating_add(*len))
    }

    /// The size of everything that is stored after the last [`Changes`].
    pub fn stored_bytes(&self) -> u64 {
        self.bytes_with(self.clock_bytes.len() as u64)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::block::tests::{T0, newer};
    use crate::bucket::Values;
    use proptest::prelude::*;

    pub(crate) type Store = BTreeMap<BlockId, Vec<u8>>;
    const YEAR_2099: Seconds = 4_070_908_800;

    pub(crate) fn save(h: &mut History, store: &mut Store) -> Changes {
        let changes = h.save(|id| store.get(&id).cloned());
        for (id, bytes) in &changes.write {
            store.insert(*id, bytes.clone());
        }
        for id in &changes.delete {
            assert!(store.remove(id).is_some(), "only stored blocks are deleted: {id:?}");
        }
        assert_eq!(h.stored_bytes(), store.values().map(|b| b.len() as u64).sum::<u64>());
        changes
    }
    fn load(limits: Limits, store: &Store) -> (History, Vec<Dropped>) {
        History::load(limits, store.iter().map(|(id, b)| (*id, b)))
    }
    fn history() -> History {
        History::new(Limits::default())
    }
    /// Everything stored, thrown together.
    fn all(store: &Store, series: &str) -> Bucket {
        let mut sum = Bucket::default();
        for (id, bytes) in store.iter().filter(|(id, _)| id.level().is_some() && id.version == VERSION) {
            for (_, _, bucket) in Block::decode(*id, bytes, |n| n == series).unwrap().buckets() {
                sum.merge(bucket);
            }
        }
        sum
    }
    fn levels(store: &Store) -> BTreeSet<Level> {
        store.keys().filter_map(|id| id.level()).collect()
    }

    #[test]
    fn limits_can_only_shrink() {
        assert_eq!(Limits::new(u64::MAX, u64::MAX), Limits::default());
        assert_eq!(Limits::new(0, 10), Limits { age: HOUR, bytes: 10 });
    }

    #[test]
    fn a_reading_moves_through_every_level_and_then_goes() {
        let (mut h, mut store) = (history(), Store::new());
        h.add(T0, "cpu", Some(91.0)).unwrap();
        h.add(T0 + 1, "cpu", None).unwrap();
        h.add(T0 + 2, "cpu", Some(31.0)).unwrap();
        for (later, level) in [(0, 0), (2 * HOUR, 1), (2 * DAY, 2), (9 * DAY, 3), (89 * DAY, 3)] {
            // Weekly steps, so the clock is believed.
            for week in 0..=later / (6 * DAY) {
                h.add(T0 + (week * 6 * DAY).min(later), "tick", Some(1.0)).unwrap();
            }
            h.add(T0 + later, "tick", Some(1.0)).unwrap();
            save(&mut h, &mut store);
            let holds = |id: &&BlockId| {
                id.level().is_some() && Block::decode(**id, &store[*id], |n| n == "cpu").is_ok_and(|b| !b.series.is_empty())
            };
            assert_eq!(store.keys().filter(holds).map(|id| id.level).collect::<Vec<_>>(), [level], "after {later} s");
            let sum = all(&store, "cpu");
            assert_eq!(sum.values, Some(Values { min: 31.0, max: 91.0, mean: 61.0, count: 2 }));
            assert_eq!(sum.missed, 1);
        }
        h.add(T0 + 91 * DAY, "tick", Some(1.0)).unwrap();
        save(&mut h, &mut store);
        assert_eq!(all(&store, "cpu"), Bucket::default());
    }

    #[test]
    fn saving_often_or_once_gives_the_same_blocks() {
        let run = |every: u64| {
            let (mut h, mut store) = (history(), Store::new());
            for n in 0..9 * 24 * 60 {
                h.add(T0 + n * 60, "cpu", (n % 7 != 0).then_some((n % 91) as f64 / 3.0)).unwrap();
                if n % every == 0 {
                    save(&mut h, &mut store);
                }
            }
            save(&mut h, &mut store);
            assert!(save(&mut h, &mut store).is_empty(), "nothing left to do");
            store
        };
        let often = run(5);
        assert_eq!(levels(&often), Level::ALL.into());
        assert!(often == run(700) && often == run(u64::MAX));
    }

    #[test]
    fn the_series_are_known_after_a_restart_and_age_without_new_readings() {
        let (mut h, mut store) = (history(), Store::new());
        h.tick(T0);
        assert!(save(&mut h, &mut store).is_empty(), "the time alone writes nothing");
        h.add(T0, "cpu", Some(1.0)).unwrap();
        h.add(T0 + 600, "gpu", Some(2.0)).unwrap();
        assert_eq!(h.series(), ["cpu", "gpu"].into());
        save(&mut h, &mut store);
        let (mut h, _) = load(Limits::default(), &store);
        assert_eq!(h.series(), ["cpu", "gpu"].into());
        // Weekly steps, so the clock is believed.
        for week in 1..=14 {
            h.tick(T0 + week * 7 * DAY);
            save(&mut h, &mut store);
        }
        assert!(h.series().is_empty());
        assert!(store.keys().all(|id| *id == CLOCK_ID));
    }

    #[test]
    fn a_restart_goes_on_in_the_same_block() {
        let (mut h, mut store) = (history(), Store::new());
        h.add(T0, "cpu", Some(40.0)).unwrap();
        save(&mut h, &mut store);
        let (mut h, dropped) = load(Limits::default(), &store);
        assert!(dropped.is_empty());
        h.add(T0 + 5, "cpu", Some(50.0)).unwrap();
        // The disk is busy: the old half must not be written over.
        assert!(h.save(|_| None).write.iter().all(|(id, _)| *id == CLOCK_ID));
        save(&mut h, &mut store);
        assert_eq!(all(&store, "cpu").values.map(|v| (v.min, v.max, v.count)), Some((40.0, 50.0, 2)));
    }

    #[test]
    fn a_clock_that_jumps_to_2099_and_back_loses_nothing() {
        let (mut h, mut store) = (history(), Store::new());
        for minute in 0..10 * 24 * 60 {
            h.add(T0 + minute * 60, "cpu", Some(40.0)).unwrap();
        }
        save(&mut h, &mut store);
        let (before, now) = (store.clone(), T0 + 10 * DAY);
        for second in 0..2 * HOUR {
            h.add(YEAR_2099 + second, "cpu", Some(99.0)).unwrap();
        }
        save(&mut h, &mut store);
        assert!(before.iter().all(|(id, bytes)| *id == CLOCK_ID || store.get(id) == Some(bytes)), "untouched, not even thinned");
        // A restart in between must not make the wrong time true.
        let (mut h, _) = load(Limits::default(), &store);
        h.add(YEAR_2099 + 2 * HOUR, "cpu", Some(99.0)).unwrap();
        save(&mut h, &mut store);
        h.add(now, "cpu", Some(40.0)).unwrap();
        save(&mut h, &mut store);
        let sum = all(&store, "cpu");
        assert_eq!(sum.values.map(|v| (v.max, v.count)), Some((40.0, 10 * 24 * 60 + 1)), "2099 is gone, the rest is there");
    }

    #[test]
    fn a_clock_that_falls_back_years_loses_nothing_either() {
        let (mut h, mut store) = (history(), Store::new());
        h.add(T0, "cpu", Some(40.0)).unwrap();
        save(&mut h, &mut store);
        store.remove(&CLOCK_ID);
        let (mut h, _) = load(Limits::default(), &store);
        h.add(1000, "cpu", Some(41.0)).unwrap();
        save(&mut h, &mut store);
        h.add(T0 + 60, "cpu", Some(42.0)).unwrap();
        save(&mut h, &mut store);
        assert_eq!(all(&store, "cpu").values.map(|v| (v.min, v.max, v.count)), Some((40.0, 42.0, 2)));
    }

    #[test]
    fn the_oldest_goes_first_when_space_runs_out() {
        let (mut h, mut store) = (History::new(Limits::new(Limits::MAX_AGE, 3000)), Store::new());
        for minute in 0..3 * 24 * 60 {
            h.add(T0 + minute * 60, "cpu", Some(minute as f64)).unwrap();
            if minute % 30 == 0 {
                save(&mut h, &mut store);
                assert!(h.stored_bytes() <= 3000);
            }
        }
        save(&mut h, &mut store);
        let sum = all(&store, "cpu").values.unwrap();
        assert_eq!(sum.max, 3.0 * 24.0 * 60.0 - 1.0);
        assert!(sum.min > 0.0);
        assert_eq!(sum.count as f32, sum.max - sum.min + 1.0, "no hole in what is left");
    }

    #[test]
    fn only_the_damaged_block_is_lost() {
        let (mut h, mut store) = (history(), Store::new());
        for n in 0..5 {
            h.add(T0 + n * 600, "cpu", Some(n as f64)).unwrap();
        }
        save(&mut h, &mut store);
        let hurt = BlockId::holding(Level::Second, T0 + 1200);
        store.get_mut(&hurt).unwrap()[30] ^= 1;
        let swapped = BlockId::holding(Level::Second, T0 + 600);
        store.insert(swapped, store[&BlockId::holding(Level::Second, T0)].clone());
        let (mut h, dropped) = load(Limits::default(), &store);
        assert_eq!(
            dropped,
            [
                Dropped { id: swapped, why: Why::Damaged(Damage::Misplaced) },
                Dropped { id: hurt, why: Why::Damaged(Damage::Checksum) }
            ]
        );
        assert_eq!(save(&mut h, &mut store).delete, [swapped, hurt]);
        assert_eq!(all(&store, "cpu").values.map(|v| (v.min, v.max, v.count)), Some((0.0, 4.0, 3)));
    }

    #[test]
    fn damage_after_loading_is_found_and_the_rest_moves_on() {
        let (mut h, mut store) = (history(), Store::new());
        h.add(T0, "cpu", Some(1.0)).unwrap();
        h.add(T0 + 600, "cpu", Some(2.0)).unwrap();
        save(&mut h, &mut store);
        store.get_mut(&BlockId::holding(Level::Second, T0)).unwrap().truncate(9);
        h.add(T0 + 5 * HOUR, "cpu", Some(3.0)).unwrap();
        let changes = save(&mut h, &mut store);
        assert_eq!(changes.dropped.len(), 1);
        assert_eq!(all(&store, "cpu").values.map(|v| (v.min, v.count)), Some((2.0, 2)));
    }

    #[test]
    fn a_newer_block_is_left_alone_until_a_limit_ends_it() {
        let (mut h, mut store) = (history(), Store::new());
        h.add(T0, "cpu", Some(1.0)).unwrap();
        save(&mut h, &mut store);
        let (id, bytes) = newer(0, T0, b"unknown");
        store.insert(id, bytes);
        let (mut h, dropped) = load(Limits::default(), &store);
        assert_eq!(dropped, [Dropped { id, why: Why::Newer }]);
        for days in (0..=90).step_by(5) {
            h.add(T0 + days * DAY + 1, "cpu", Some(1.0)).unwrap();
            save(&mut h, &mut store);
            assert_eq!(store.contains_key(&id), days < 90);
        }
    }

    #[test]
    fn a_crash_between_write_and_delete_counts_nothing_twice() {
        let (mut h, mut store) = (history(), Store::new());
        for n in 0..600 {
            h.add(T0 + n, "cpu", Some(n as f64)).unwrap();
        }
        save(&mut h, &mut store);
        for later in [2 * HOUR, 2 * DAY] {
            let old = store.clone();
            h.add(T0 + later, "tick", None).unwrap();
            save(&mut h, &mut store);
            for (id, bytes) in old {
                store.entry(id).or_insert(bytes);
            }
            h = load(Limits::default(), &store).0;
            save(&mut h, &mut store);
            assert_eq!(all(&store, "cpu").values.unwrap().count, 600);
        }
    }

    #[test]
    fn the_last_good_copy_in_a_file_counts() {
        let (mut h, mut store, mut file) = (history(), Store::new(), Vec::new());
        for n in 0..3 {
            h.add(T0 + n, "cpu", Some(n as f64)).unwrap();
            file.extend(save(&mut h, &mut store).write.into_iter().filter(|(id, _)| *id != CLOCK_ID).flat_map(|(_, b)| b));
        }
        let end = file.len() - 2;
        file[end] ^= 1;
        let scan = crate::scan(&file);
        assert_eq!((scan.blocks.len(), scan.damaged.len()), (2, 1));
        let (_, dropped) = History::load(Limits::default(), scan.blocks.iter().copied());
        assert_eq!(dropped, [Dropped { id: scan.blocks[0].0, why: Why::Duplicate }]);
    }

    #[test]
    fn bad_input_is_refused_and_changes_nothing() {
        let (mut h, mut store) = (history(), Store::new());
        assert_eq!(h.add(T0, "", Some(1.0)), Err(AddError::Name));
        assert_eq!(h.add(T0, &"x".repeat(256), Some(1.0)), Err(AddError::Name));
        assert_eq!(h.add(LATEST + 1, "cpu", Some(1.0)), Err(AddError::Time));
        assert!(save(&mut h, &mut store).is_empty());
        for n in 0..MOST_SERIES {
            h.add(T0, &format!("s{n}"), Some(1.0)).unwrap();
        }
        assert_eq!(h.add(T0, "one more", Some(1.0)), Err(AddError::TooMany));
        h.add(LATEST, "s1", Some(1.0)).unwrap();
        save(&mut h, &mut store);
    }

    /// 40 sensors, read every second, for 90 days.
    #[test]
    fn forty_sensors_fit() {
        let mut total = 0;
        for (level, blocks) in Level::ALL.into_iter().zip([7u64, 25, 29, 90]) {
            let mut block = Block::holding(level, T0);
            for sensor in 0..40 {
                for slot in 0..level.slots() {
                    let mut bucket = Bucket::default();
                    for value in [40.5, 61.25] {
                        bucket.merge(&Bucket::reading(Some(value)));
                    }
                    if let Some(v) = &mut bucket.values {
                        v.count = level.step() as u32;
                        if v.count == 1 {
                            bucket = Bucket::reading(Some(40.5));
                        }
                    }
                    block.add(T0 + slot * level.step(), &format!("a sensor's long name {sensor:02}"), &bucket);
                }
            }
            total += block.encode().len() as u64 * blocks;
        }
        println!("40 sensors: {total} bytes");
        assert!(total < Limits::MAX_BYTES / 2, "{total}");
    }

    #[derive(Debug, Clone)]
    enum Step {
        /// Seconds forward, or back, and then this many readings.
        Go(i64, u8, Option<f64>),
        Save,
        Busy,
        Restart,
        Hurt(prop::sample::Index, prop::sample::Index),
    }
    fn step() -> impl Strategy<Value = Step> {
        let jump =
            prop_oneof![5 => 0..4000i64, 3 => 0..10 * DAY as i64, 1 => -100_000..0i64, 1 => -4_000_000_000..4_000_000_000i64];
        prop_oneof![
            6 => (jump, 1..40u8, prop::option::weighted(0.8, 1.0..100.0f64)).prop_map(|(j, n, v)| Step::Go(j, n, v)),
            3 => Just(Step::Save),
            1 => Just(Step::Busy),
            1 => Just(Step::Restart),
            1 => (any::<prop::sample::Index>(), any::<prop::sample::Index>()).prop_map(|(a, b)| Step::Hurt(a, b)),
        ]
    }

    proptest! {
        #[test]
        fn the_limits_hold_and_no_zero_appears(steps in prop::collection::vec(step(), 1..60), bytes in 0..4000u64, days in 1..90u64) {
            let limits = Limits::new(days * DAY, bytes);
            let (mut h, mut store, mut now) = (History::new(limits), Store::new(), T0);
            for step in steps {
                match step {
                    Step::Go(jump, count, value) => {
                        now = now.saturating_add_signed(jump).min(LATEST - 100);
                        for n in 0..u64::from(count) {
                            h.add(now + n, "cpu", value).unwrap();
                        }
                        now += u64::from(count);
                    }
                    Step::Save => drop(save(&mut h, &mut store)),
                    Step::Busy => {
                        for (id, bytes) in h.save(|_| None).write {
                            store.insert(id, bytes);
                        }
                        // The deletes were lost, as in a crash.
                        h = load(limits, &store).0;
                    }
                    Step::Restart => h = load(limits, &store).0,
                    Step::Hurt(which, byte) => {
                        if !store.is_empty() {
                            let which = which.index(store.len());
                            let bytes = store.values_mut().nth(which).unwrap();
                            let at = byte.index(bytes.len());
                            bytes[at] ^= 0x10;
                        }
                        h = load(limits, &store).0;
                    }
                }
            }
            save(&mut h, &mut store);
            prop_assert!(h.stored_bytes() <= limits.bytes);
            prop_assert!(save(&mut h, &mut store).is_empty());
            let clock = h.clock;
            for (id, bytes) in store.iter().filter(|(id, _)| **id != CLOCK_ID) {
                prop_assert!(clock.unwrap().farthest(id.start, id.end()) <= limits.age);
                for (_, _, bucket) in Block::decode(*id, bytes, |_| true).unwrap().buckets() {
                    prop_assert!(bucket.values.is_none_or(|v| v.min >= 1.0 && v.max <= 100.0));
                }
            }
        }
    }
}
