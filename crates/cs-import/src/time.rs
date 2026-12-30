//! Dates as C# writes them: `2026-12-30T09:15:00.1234567+01:00`.

use crate::json::Node;
use crate::read::{Read, Why, raw_text};

/// Milliseconds since 1 January 1970, UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

pub fn timestamp(node: &Node) -> Read<Timestamp> {
    parse(raw_text(node)?).ok_or(Why::BadTime)
}

fn parse(text: &str) -> Option<Timestamp> {
    let digits = |t: &str| (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<i64>().ok()).flatten();
    let two = |t: &str, max: i64| if t.len() == 2 { digits(t).filter(|n| *n <= max) } else { None };
    let (date, rest) = text.split_once('T')?;
    // A time without an offset could be any time zone. C# always writes one, so nothing is guessed here.
    let split = rest.find(['Z', '+', '-'])?;
    let (clock, zone) = rest.split_at(split);
    let offset = if zone == "Z" {
        0
    } else {
        let (h, m) = zone.get(1..)?.split_once(':')?;
        let minutes = two(h, 14)? * 60 + two(m, 59)?;
        if zone.starts_with('-') { -minutes } else { minutes }
    };

    let mut parts = date.split('-');
    let (year, month, day) = (parts.next()?, two(parts.next()?, 12)?, two(parts.next()?, 31)?);
    let year = digits(year).filter(|y| year.len() == 4 && *y > 0)?;
    if parts.next().is_some() || month == 0 || day == 0 || day > days_in(year, month) {
        return None;
    }
    let (clock, fraction) = clock.split_once('.').map_or((clock, None), |(c, f)| (c, Some(f)));
    let millis = match fraction {
        None => 0,
        Some(f) if f.len() <= 16 => digits(f).and_then(|_| digits(&format!("{f:0<3}")[..3]))?,
        Some(_) => return None,
    };
    let mut parts = clock.split(':');
    let (hour, minute, second) = (two(parts.next()?, 23)?, two(parts.next()?, 59)?, two(parts.next()?, 59)?);
    if parts.next().is_some() {
        return None;
    }
    let minutes = (days_since_1970(year, month, day) * 24 + hour) * 60 + minute - offset;
    Some(Timestamp((minutes * 60 + second) * 1000 + millis))
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in(year: i64, month: i64) -> i64 {
    match month {
        2 => 28 + i64::from(is_leap(year)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_since_1970(year: i64, month: i64, day: i64) -> i64 {
    let before = year - 1;
    let years = before * 365 + before / 4 - before / 100 + before / 400;
    years + (1..month).map(|m| days_in(year, m)).sum::<i64>() + day - 1 - 719_162
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_dates_csharp_writes() {
        for (text, millis) in [
            ("1970-01-01T00:00:00+00:00", 0),
            ("2000-02-29T12:00:00Z", 951_825_600_000),
            ("2026-12-30T09:15:00.1234567+01:00", 1_798_618_500_123),
            ("2026-12-30T08:15:00.1+00:00", 1_798_618_500_100),
            ("2026-12-30T02:45:00-05:30", 1_798_618_500_000),
            ("0001-01-01T00:00:00+00:00", -62_135_596_800_000),
        ] {
            assert_eq!(parse(text), Some(Timestamp(millis)), "{text}");
        }
    }

    #[test]
    fn refuses_anything_else() {
        for text in [
            "",
            "T",
            "2026-12-30",
            "2026-12-30T09:15:00",
            "2026-13-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-12-30T24:00:00Z",
            "2026-12-30T09:15Z",
            "2026-12-30T09:15:00.Z",
            "2026-12-30T09:15:00.é1Z",
            "2026-12-30T09:15:00+é",
            "2026-12-30T09:15:00+15:00",
            "2026-12-30T09:15:00Zjunk",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
