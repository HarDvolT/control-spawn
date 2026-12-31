//! One block: all series for one stretch of time at one level, as bytes that stand on their own.
//!
//! ```text
//! mark 4 | version 1 | level 1 | start 8 | length 4 | checksum of these 4 | payload | checksum of the payload 4
//! ```
//! Numbers are little endian. **Every later version must keep this frame**, so an older app can tell a newer block
//! from a damaged one. The payload is a list of series: name length 1, name, one bit for each bucket that exists, then
//! those buckets.

use std::collections::BTreeMap;
use std::ops::Range;

use thiserror::Error;

use crate::bucket::{Bucket, Values};
use crate::clock::{Clock, DAY, HOUR, NewTime};
use crate::{LATEST, Seconds};

pub(crate) const VERSION: u8 = 1;
const MARK: [u8; 4] = [0xC5, b'H', b'i', 0x9A];
const HEAD: usize = 22;
const FRAME: usize = HEAD + 4;
/// The level byte of the one block that isn't about readings: what we know about the clock.
const CLOCK: u8 = 255;
pub(crate) const CLOCK_ID: BlockId = BlockId { version: VERSION, level: CLOCK, start: 0 };
/// The name's length is one byte.
pub(crate) const LONGEST_NAME: usize = 255;

const HAS_VALUES: u8 = 1;
/// One reading: lowest, highest and average are the same number, stored once.
const SINGLE: u8 = 2;
const HAS_MISSED: u8 = 4;

/// How fine readings are kept. Each level hands its blocks to the next one when they get older.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Every second, for the last hour.
    Second,
    /// Every 10 seconds, for a day.
    TenSeconds,
    /// Every minute, for a week.
    Minute,
    /// Every quarter of an hour, for the rest.
    Quarter,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Second, Level::TenSeconds, Level::Minute, Level::Quarter];

    /// The length of one bucket.
    pub fn step(self) -> Seconds {
        [1, 10, 60, 900][self as usize]
    }

    /// The time in one block. Each fits a whole number of times in the next, so a block moves up in one piece.
    pub fn span(self) -> Seconds {
        [600, HOUR, 6 * HOUR, DAY][self as usize]
    }

    /// The age at which a block moves to the next level. The last level has none: the limits end it.
    pub(crate) fn keep(self) -> Option<Seconds> {
        [Some(HOUR), Some(DAY), Some(7 * DAY), None][self as usize]
    }

    pub(crate) fn next(self) -> Option<Level> {
        Self::ALL.get(self as usize + 1).copied()
    }

    pub(crate) fn slots(self) -> u64 {
        self.span() / self.step()
    }
}

/// The block's key. Store it beside the bytes, for example as three columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId {
    /// Part of the key, so an older app never writes over a newer app's block.
    pub version: u8,
    pub level: u8,
    pub start: Seconds,
}

impl BlockId {
    pub(crate) fn holding(level: Level, time: Seconds) -> Self {
        Self { version: VERSION, level: level as u8, start: time - time % level.span() }
    }

    /// `None` for the clock block, and for levels a newer version may have.
    pub(crate) fn level(self) -> Option<Level> {
        Level::ALL.get(usize::from(self.level)).copied()
    }

    /// The end of its time, not included. A newer block's length isn't known, so it counts from its start.
    pub(crate) fn end(self) -> Seconds {
        self.start.saturating_add(self.level().filter(|_| self.version == VERSION).map_or(0, Level::span))
    }
}

/// What is wrong with a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Damage {
    #[error("the block isn't complete")]
    Short,
    #[error("the checksum doesn't match")]
    Checksum,
    #[error("the block holds something it can't")]
    Content,
    #[error("the block is stored under another block's key")]
    Misplaced,
}

type Slots = BTreeMap<u16, Bucket>;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub level: Level,
    pub start: Seconds,
    pub series: BTreeMap<String, Slots>,
}

impl Block {
    pub fn holding(level: Level, time: Seconds) -> Self {
        Self { level, start: time - time % level.span(), series: BTreeMap::new() }
    }

    pub fn id(&self) -> BlockId {
        BlockId::holding(self.level, self.start)
    }

    fn slot(&self, time: Seconds) -> u16 {
        ((time - self.start) / self.level.step()) as u16
    }

    pub fn add(&mut self, time: Seconds, name: &str, bucket: &Bucket) {
        let slot = self.slot(time);
        if !self.series.contains_key(name) {
            self.series.insert(name.to_owned(), Slots::new());
        }
        if let Some(slots) = self.series.get_mut(name) {
            slots.entry(slot).or_default().merge(bucket);
        }
    }

    pub fn buckets(&self) -> impl Iterator<Item = (&str, Seconds, &Bucket)> {
        self.series.iter().flat_map(move |(name, slots)| {
            slots.iter().map(move |(slot, bucket)| (name.as_str(), self.start + u64::from(*slot) * self.level.step(), bucket))
        })
    }

    /// Adds a block of the same level, or a finer one that lies inside this one.
    pub fn merge(&mut self, other: &Block) {
        for (name, time, bucket) in other.buckets() {
            self.add(time, name, bucket);
        }
    }

    /// True when all of a finer block is already in here. That happens when the caller wrote this block but stopped
    /// before it deleted the finer one. Adding it again would count its readings twice.
    pub fn contains(&self, finer: &Block) -> bool {
        let mut same = Block::holding(self.level, self.start);
        same.merge(finer);
        same.series.iter().all(|(name, slots)| {
            let ours = self.series.get(name);
            slots.iter().all(|(slot, bucket)| ours.and_then(|o| o.get(slot)).is_some_and(|b| b.contains(bucket)))
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, slots) in &self.series {
            out.push(name.len() as u8);
            out.extend_from_slice(name.as_bytes());
            let map = out.len();
            out.resize(map + self.level.slots().div_ceil(8) as usize, 0);
            for (slot, bucket) in slots {
                out[map + usize::from(slot / 8)] |= 1 << (slot % 8);
                write_bucket(&mut out, bucket);
            }
        }
        frame(self.id(), &out)
    }

    /// Reads the series that `wanted` picks. The whole block is checked either way.
    pub fn decode(id: BlockId, bytes: &[u8], wanted: impl Fn(&str) -> bool) -> Result<Self, Damage> {
        let payload = open(id, bytes)?;
        let level = id.level().ok_or(Damage::Content)?;
        if id != BlockId::holding(level, id.start) || id.start > LATEST {
            return Err(Damage::Content);
        }
        let mut block = Block::holding(level, id.start);
        read_series(payload, &mut block, wanted).ok_or(Damage::Content)?;
        Ok(block)
    }
}

fn write_bucket(out: &mut Vec<u8>, bucket: &Bucket) {
    let single = |v: &Values| v.count == 1 && v.min.to_bits() == v.max.to_bits() && v.min.to_bits() == v.mean.to_bits();
    let missed = if bucket.missed > 0 { HAS_MISSED } else { 0 };
    match &bucket.values {
        None => out.push(missed),
        Some(v) if single(v) => {
            out.push(missed | HAS_VALUES | SINGLE);
            out.extend_from_slice(&v.min.to_le_bytes());
        }
        Some(v) => {
            out.push(missed | HAS_VALUES);
            for number in [v.min, v.max, v.mean] {
                out.extend_from_slice(&number.to_le_bytes());
            }
            write_count(out, v.count);
        }
    }
    if bucket.missed > 0 {
        write_count(out, bucket.missed);
    }
}

/// Seven bits a byte, so the usual small counts take one byte.
fn write_count(out: &mut Vec<u8>, mut count: u32) {
    while count >= 0x80 {
        out.push(count as u8 | 0x80);
        count >>= 7;
    }
    out.push(count as u8);
}

/// Every read checks what is left, so a made-up size can't reach outside the block or reserve memory.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn byte(&mut self) -> Option<u8> {
        self.array::<1>().map(|[b]| b)
    }
    fn number(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes)
    }
    fn long(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    fn count(&mut self) -> Option<u32> {
        let mut count = 0u64;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.byte()?;
            count |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return u32::try_from(count).ok().filter(|c| *c > 0);
            }
        }
        None
    }
}

fn read_series(payload: &[u8], block: &mut Block, wanted: impl Fn(&str) -> bool) -> Option<()> {
    let slots = block.level.slots() as u16;
    let mut r = Reader(payload);
    let mut last: Option<&str> = None;
    while !r.0.is_empty() {
        let len = usize::from(r.byte()?);
        let name = std::str::from_utf8(r.take(len)?).ok().filter(|n| !n.is_empty())?;
        // Names are written in order, so this also refuses the same name twice.
        if last.is_some_and(|l| l >= name) {
            return None;
        }
        last = Some(name);
        let map = r.take(usize::from(slots.div_ceil(8)))?;
        let mut found = Slots::new();
        let keep = wanted(name);
        for slot in (0..slots).filter(|s| map[usize::from(s / 8)] & (1 << (s % 8)) != 0) {
            let bucket = read_bucket(&mut r)?;
            if keep {
                found.insert(slot, bucket);
            }
        }
        if keep {
            block.series.insert(name.to_owned(), found);
        }
    }
    Some(())
}

fn read_bucket(r: &mut Reader) -> Option<Bucket> {
    let flags = r.byte()?;
    let values = match flags & !HAS_MISSED {
        0 => None,
        f if f == HAS_VALUES | SINGLE => r.number().map(|n| Some(Values { min: n, max: n, mean: n, count: 1 }))?,
        HAS_VALUES => Some(Values { min: r.number()?, max: r.number()?, mean: r.number()?, count: r.count()? }),
        _ => return None,
    };
    let missed = if flags & HAS_MISSED != 0 { r.count()? } else { 0 };
    (values.as_ref().is_none_or(Values::is_sound) && (values.is_some() || missed > 0)).then_some(Bucket { values, missed })
}

pub(crate) fn encode_clock(clock: &Clock) -> Vec<u8> {
    let mut out = clock.trusted.to_le_bytes().to_vec();
    if let Some(new) = clock.new {
        out.extend_from_slice(&new.last.to_le_bytes());
        out.extend_from_slice(&new.used.to_le_bytes());
    }
    frame(CLOCK_ID, &out)
}

pub(crate) fn decode_clock(bytes: &[u8]) -> Result<Clock, Damage> {
    let mut r = Reader(open(CLOCK_ID, bytes)?);
    let mut read = || {
        let trusted = r.long()?;
        let new = if r.0.is_empty() { None } else { Some(NewTime { last: r.long()?, used: r.long()? }) };
        (r.0.is_empty() && trusted <= LATEST && new.is_none_or(|n| n.last <= LATEST)).then_some(Clock { trusted, new })
    };
    read().ok_or(Damage::Content)
}

fn frame(id: BlockId, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME + payload.len());
    out.extend_from_slice(&MARK);
    out.extend_from_slice(&[id.version, id.level]);
    out.extend_from_slice(&id.start.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&checksum(&out).to_le_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(&checksum(payload).to_le_bytes());
    out
}

/// The first block in these bytes, and how long it is with its frame.
fn first(bytes: &[u8]) -> Result<(BlockId, &[u8], usize), Damage> {
    let mut r = Reader(bytes);
    let mut head = || Some((r.array::<4>()?, r.byte()?, r.byte()?, r.long()?, r.array::<4>()?, r.array::<4>()?));
    let (mark, version, level, start, len, sum) = head().ok_or(Damage::Short)?;
    if mark != MARK || checksum(&bytes[..HEAD - 4]).to_le_bytes() != sum {
        return Err(Damage::Checksum);
    }
    let len = usize::try_from(u32::from_le_bytes(len)).map_err(|_| Damage::Short)?;
    let payload = r.take(len).ok_or(Damage::Short)?;
    if r.array::<4>().ok_or(Damage::Short)? != checksum(payload).to_le_bytes() {
        return Err(Damage::Checksum);
    }
    Ok((BlockId { version, level, start }, payload, FRAME + len))
}

fn open(id: BlockId, bytes: &[u8]) -> Result<&[u8], Damage> {
    let (found, payload, len) = first(bytes)?;
    match () {
        () if len != bytes.len() => Err(Damage::Content),
        () if found != id => Err(Damage::Misplaced),
        () => Ok(payload),
    }
}

/// What [`scan`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan<'a> {
    /// In the order they were written. The same key can come twice: [`crate::History::load`] keeps the last.
    pub blocks: Vec<(BlockId, &'a [u8])>,
    /// Bytes that belong to no whole block.
    pub damaged: Vec<Range<usize>>,
}

/// Splits blocks that were stored one after another, such as in one file. After a damaged piece it looks for the next
/// block's mark, so the blocks behind it are found again.
pub fn scan(bytes: &[u8]) -> Scan<'_> {
    let mut out = Scan::default();
    let (mut at, mut good_until) = (0, 0);
    while at < bytes.len() {
        if let Ok((id, _, len)) = first(&bytes[at..]) {
            if good_until < at {
                out.damaged.push(good_until..at);
            }
            out.blocks.push((id, &bytes[at..at + len]));
            at += len;
            good_until = at;
        } else {
            // Never skip by the length in a damaged block: bytes may be missing, and the next block would be lost too.
            let next = bytes[at + 1..].windows(MARK.len()).position(|w| w == MARK);
            at = next.map_or(bytes.len(), |n| at + 1 + n);
        }
    }
    if good_until < bytes.len() {
        out.damaged.push(good_until..bytes.len());
    }
    out
}

/// CRC-32, the one zip files use.
fn checksum(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut n = 0;
        while n < 256 {
            let (mut crc, mut bit) = (n as u32, 0);
            while bit < 8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                bit += 1;
            }
            table[n] = crc;
            n += 1;
        }
        table
    };
    !bytes.iter().fold(!0, |crc, b| (crc >> 8) ^ TABLE[((crc ^ u32::from(*b)) & 0xFF) as usize])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(crate) const T0: Seconds = 1_800_000_000 - 1_800_000_000 % DAY;

    /// A block as a newer version of the app would write it.
    pub(crate) fn newer(level: u8, start: Seconds, payload: &[u8]) -> (BlockId, Vec<u8>) {
        let id = BlockId { version: VERSION + 1, level, start };
        (id, frame(id, payload))
    }

    fn block(level: Level, day: u64, readings: &[(u8, u16, Option<f64>)]) -> Block {
        let mut block = Block::holding(level, T0 + day * DAY);
        for (series, slot, value) in readings {
            let time = block.start + u64::from(*slot) % level.slots() * level.step();
            block.add(time, &format!("made up/{series}"), &Bucket::reading(*value));
        }
        block
    }
    fn readings() -> impl Strategy<Value = Vec<(u8, u16, Option<f64>)>> {
        prop::collection::vec((0..4u8, 0..600u16, prop::option::weighted(0.8, -50.0..5000.0f64)), 1..80)
    }
    fn level() -> impl Strategy<Value = Level> {
        prop::sample::select(Level::ALL.to_vec())
    }

    #[test]
    fn the_checksum_is_the_well_known_one() {
        assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn levels_fit_into_each_other() {
        for (fine, coarse) in Level::ALL.iter().zip(&Level::ALL[1..]) {
            assert_eq!(coarse.span() % fine.span(), 0);
            assert_eq!(coarse.step() % fine.step(), 0);
            assert_eq!(fine.span() % coarse.step(), 0, "a coarse bucket never needs two fine blocks");
            assert_eq!(fine.span() % fine.step(), 0);
        }
    }

    #[test]
    fn well_framed_nonsense_is_refused() {
        let id = BlockId::holding(Level::Quarter, T0);
        let bad = |payload: &[u8]| assert_eq!(Block::decode(id, &frame(id, payload), |_| true), Err(Damage::Content));
        let one = |bucket: &[u8]| [&[1, b'a', 1][..], &[0; 11], bucket].concat();
        bad(&[0]);
        bad(&[200, b'a']);
        bad(&[1, 0xFF]);
        bad(&one(&[0]));
        bad(&one(&[HAS_MISSED, 0]));
        bad(&one(&[HAS_MISSED, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]));
        bad(&one(&[&[HAS_VALUES | SINGLE][..], &f32::NAN.to_le_bytes()].concat()));
        bad(&one(&[&[HAS_VALUES | SINGLE][..], &f32::INFINITY.to_le_bytes()].concat()));
        bad(&[one(&[HAS_MISSED, 1]), one(&[HAS_MISSED, 1])].concat());
        assert!(Block::decode(id, &frame(id, &one(&[HAS_MISSED, 1])), |_| true).is_ok());
        let odd = BlockId { start: T0 + 1, ..id };
        assert_eq!(Block::decode(odd, &frame(odd, &[]), |_| true), Err(Damage::Content));
    }

    /// Found by chance in a random test: a block's last byte was the first byte of the mark.
    #[test]
    fn a_lost_last_byte_that_the_next_block_brings_back_costs_the_next_one() {
        let (hurt, next) = (0..u16::MAX)
            .map(|n| block(Level::Quarter, 0, &[(0, 0, Some(f64::from(n)))]))
            .find(|b| b.encode().last() == Some(&MARK[0]))
            .map(|b| (b, block(Level::Quarter, 1, &[(0, 0, None)])))
            .unwrap();
        let mut bytes = hurt.encode();
        bytes.pop();
        bytes.extend(next.encode());
        let found = scan(&bytes);
        let whole: Vec<_> = found.blocks.iter().map(|(id, b)| Block::decode(*id, b, |_| true).unwrap()).collect();
        assert_eq!(whole, [hurt]);
        assert!(!found.damaged.is_empty());
    }
    #[test]
    fn a_huge_length_reserves_nothing() {
        let mut bytes = MARK.to_vec();
        bytes.extend_from_slice(&[VERSION, 0]);
        bytes.extend_from_slice(&T0.to_le_bytes());
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        bytes.extend_from_slice(&checksum(&bytes).to_le_bytes());
        assert_eq!(open(BlockId::holding(Level::Second, T0), &bytes), Err(Damage::Short));
    }

    proptest! {
        #[test]
        fn what_goes_in_comes_out(level in level(), readings in readings()) {
            let block = block(level, 0, &readings);
            prop_assert_eq!(Block::decode(block.id(), &block.encode(), |_| true), Ok(block.clone()));
            let one = Block::decode(block.id(), &block.encode(), |n| n == "made up/1").unwrap();
            prop_assert_eq!(one.series.get("made up/1"), block.series.get("made up/1"));
            prop_assert!(one.series.len() <= 1);
        }

        #[test]
        fn thinning_keeps_the_extremes_and_the_gaps(readings in readings()) {
            let fine = block(Level::Second, 0, &readings);
            let mut coarse = fine.clone();
            for level in &Level::ALL[1..] {
                let mut next = Block::holding(*level, T0);
                next.merge(&coarse);
                prop_assert!(next.contains(&coarse));
                coarse = next;
            }
            for (name, slots) in &fine.series {
                let sum = |b: &Block| b.series[name].values().fold(Bucket::default(), |mut all, one| { all.merge(one); all });
                let (a, b) = (sum(&fine), sum(&coarse));
                prop_assert_eq!(a.missed, b.missed);
                prop_assert_eq!(a.values.map(|v| (v.min, v.max, v.count)), b.values.map(|v| (v.min, v.max, v.count)));
                if let (Some(a), Some(b)) = (a.values, b.values) {
                    prop_assert!((a.mean - b.mean).abs() <= 0.01, "{} {}", a.mean, b.mean);
                }
                prop_assert!(!slots.is_empty());
            }
        }

        #[test]
        fn damage_costs_one_block(
            parts in prop::collection::vec(readings(), 3..6), hurt in 0..3usize, at in any::<prop::sample::Index>(),
            cut in 0..40usize, flip in 1..=255u8,
        ) {
            let blocks: Vec<_> = parts.iter().enumerate().map(|(n, r)| block(Level::Quarter, n as u64, r)).collect();
            let mut bytes = Vec::new();
            for (n, block) in blocks.iter().enumerate() {
                let mut one = block.encode();
                if n == hurt {
                    let at = at.index(one.len());
                    if cut == 0 { one[at] ^= flip } else { one.drain(at..(at + cut).min(block.encode().len())); }
                }
                bytes.extend(one);
            }
            let found: Vec<_> = scan(&bytes).blocks.iter().map(|(id, b)| Block::decode(*id, b, |_| true).unwrap()).collect();
            let without = |lost: usize| -> Vec<_> {
                blocks.iter().enumerate().filter(|(n, _)| *n != lost).map(|(_, b)| b.clone()).collect()
            };
            // When a block loses its end, the start of the next one can happen to be the very same bytes. Then the hurt block
            // is whole again and the next one is short. It still costs one block.
            if found != without(hurt + 1) || hurt + 1 == blocks.len() {
                prop_assert_eq!(found, without(hurt));
            }
        }

        #[test]
        fn any_bytes_are_survived(bytes in prop::collection::vec(any::<u8>(), 0..400), level in level(), marks in 0..4usize) {
            let id = BlockId::holding(level, T0);
            let _ = Block::decode(id, &bytes, |_| true);
            // A right checksum gets the nonsense as far as the payload reader.
            let _ = Block::decode(id, &frame(id, &bytes), |_| true);
            let _ = decode_clock(&frame(CLOCK_ID, &bytes));
            let mixed = [MARK.repeat(marks), bytes].concat();
            let scan = scan(&mixed);
            let covered = scan.blocks.iter().map(|(_, b)| b.len()).chain(scan.damaged.iter().map(|r| r.len())).sum::<usize>();
            prop_assert_eq!(covered, mixed.len());
        }
    }
}
