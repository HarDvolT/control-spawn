//! Which Windows boot a file is from, and the dates C# writes: `2026-12-30T08:09:00.1234567+00:00`.

/// Milliseconds since 1 January 1970, UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixMillis(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootIdentity {
    /// Windows' `BootId` counter, when it could be read.
    pub id: Option<i64>,
    pub started_at: UnixMillis,
}

/// The boot times of two runs of one boot differ a little, because each is worked out from the clock.
const TOLERANCE_MS: u64 = 120_000;
/// The years 1 to 9999, which is all C# can read.
const FIRST_MS: i64 = -62_135_596_800_000;
const LAST_MS: i64 = 253_402_300_799_999;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    ThisBoot,
    OtherBoot,
    Future,
    CantTell,
}

/// Where a saved boot stands next to the running one. The counter decides. Without it the time can only say "this boot":
/// a clock can be moved, so times that don't match never prove another one.
pub(crate) fn place(saved: BootIdentity, now_boot: BootIdentity, now: UnixMillis) -> When {
    match (saved.id, now_boot.id) {
        // The counter only goes up, so a higher one can't be from this PC's past.
        (Some(a), Some(b)) if a > b => When::Future,
        (Some(a), Some(b)) if a < b => When::OtherBoot,
        (Some(_), Some(_)) if saved.started_at.0 > now.0.saturating_add(TOLERANCE_MS as i64) => When::Future,
        (Some(_), Some(_)) => When::ThisBoot,
        _ if saved.started_at.0.abs_diff(now_boot.started_at.0) < TOLERANCE_MS => When::ThisBoot,
        _ => When::CantTell,
    }
}

/// Only with an offset: a time without one could be in any zone. C# always writes one.
pub(crate) fn parse_time(text: &str) -> Option<UnixMillis> {
    let digits = |t: &str| (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<i64>().ok()).flatten();
    let fixed = |t: &str, len: usize, max: i64| if t.len() == len { digits(t).filter(|n| *n <= max) } else { None };
    let (date, rest) = text.split_once('T')?;
    let (clock, zone) = rest.split_at(rest.find(['Z', '+', '-'])?);
    let offset = if zone == "Z" {
        0
    } else {
        let (hours, minutes) = zone.get(1..)?.split_once(':')?;
        let minutes = fixed(hours, 2, 14)? * 60 + fixed(minutes, 2, 59)?;
        if zone.starts_with('-') { -minutes } else { minutes }
    };

    let mut parts = date.split('-');
    let year = fixed(parts.next()?, 4, 9999).filter(|y| *y > 0)?;
    let month = fixed(parts.next()?, 2, 12)?;
    let day = fixed(parts.next()?, 2, 31)?;
    let days = days_from_date(year, month, day);
    // A day that doesn't exist, such as 30 February, comes back as another one.
    if parts.next().is_some() || date_from_days(days) != (year, month, day) {
        return None;
    }

    let (clock, fraction) = clock.split_once('.').map_or((clock, None), |(c, f)| (c, Some(f)));
    let millis = match fraction {
        None => 0,
        Some(f) if f.len() <= 16 => digits(f).and_then(|_| digits(&format!("{f:0<3}")[..3]))?,
        Some(_) => return None,
    };
    let mut parts = clock.split(':');
    let hour = fixed(parts.next()?, 2, 23)?;
    let minute = fixed(parts.next()?, 2, 59)?;
    let second = fixed(parts.next()?, 2, 59)?;
    if parts.next().is_some() {
        return None;
    }
    let minutes = (days * 24 + hour) * 60 + minute - offset;
    Some(UnixMillis((minutes * 60 + second) * 1000 + millis))
}

/// The UTC form C# reads back. A time outside its years is moved to the nearest one it can read.
pub(crate) fn format_time(time: UnixMillis) -> String {
    let time = time.0.clamp(FIRST_MS, LAST_MS);
    let (year, month, day) = date_from_days(time.div_euclid(DAY_MS));
    let ms = time.rem_euclid(DAY_MS);
    let fraction = match ms % 1000 {
        0 => String::new(),
        part => format!(".{part:03}"),
    };
    let (hour, minute, second) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}+00:00")
}

// Both directions count in years that start in March, so the leap day comes last.
fn days_from_date(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn date_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let (era, of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let march = (5 * of_year + 2) / 153;
    let day = of_year - (153 * march + 2) / 5 + 1;
    let month = if march < 10 { march + 3 } else { march - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const START: i64 = 1_798_618_140_000; // 2026-12-30T08:09:00Z

    fn boot(id: Option<i64>, after_ms: i64) -> BootIdentity {
        BootIdentity { id, started_at: UnixMillis(START + after_ms) }
    }

    fn placed(saved: BootIdentity, running: BootIdentity) -> When {
        place(saved, running, UnixMillis(START + 3_600_000))
    }

    #[test]
    fn the_boot_id_decides() {
        assert_eq!(placed(boot(Some(412), 1_800_000), boot(Some(412), 0)), When::ThisBoot);
        assert_eq!(placed(boot(Some(411), 0), boot(Some(412), 0)), When::OtherBoot);
        assert_eq!(placed(boot(Some(413), 0), boot(Some(412), 0)), When::Future);
        // An older boot stays older, whatever its clock said.
        assert_eq!(placed(boot(Some(411), 86_400_000), boot(Some(412), 0)), When::OtherBoot);
    }

    #[test]
    fn without_an_id_the_boot_times_must_be_within_two_minutes() {
        for (a, b) in [(None, None), (None, Some(412)), (Some(412), None)] {
            assert_eq!(placed(boot(a, 119_999), boot(b, 0)), When::ThisBoot);
            assert_eq!(placed(boot(a, -119_999), boot(b, 0)), When::ThisBoot);
            // Further apart could be another boot, or this one with its clock moved.
            for off in [120_000, -120_000, 86_400_000, -86_400_000] {
                assert_eq!(placed(boot(a, off), boot(b, 0)), When::CantTell, "{off}");
            }
        }
    }

    #[test]
    fn a_start_after_now_is_from_the_future() {
        assert_eq!(placed(boot(Some(412), 3_720_001), boot(Some(412), 0)), When::Future);
        assert_eq!(placed(boot(Some(412), 3_720_000), boot(Some(412), 0)), When::ThisBoot);
        assert_eq!(placed(boot(None, 3_720_001), boot(None, 0)), When::CantTell);
    }

    #[test]
    fn reads_the_dates_csharp_writes() {
        for (text, millis) in [
            ("1970-01-01T00:00:00+00:00", 0),
            ("2000-02-29T12:00:00Z", 951_825_600_000),
            ("2026-12-30T09:15:00.1234567+01:00", 1_798_618_500_123),
            ("2026-12-30T08:15:00.1+00:00", 1_798_618_500_100),
            ("2026-12-30T02:45:00-05:30", 1_798_618_500_000),
            ("2026-12-30T08:09:00+00:00", START),
            ("0001-01-01T00:00:00+00:00", FIRST_MS),
            ("9999-12-31T23:59:59.999+00:00", LAST_MS),
        ] {
            assert_eq!(parse_time(text), Some(UnixMillis(millis)), "{text}");
        }
    }

    #[test]
    fn refuses_other_dates() {
        for text in [
            "",
            "T",
            "2026-12-30",
            "2026-12-30T09:15:00",
            "0000-01-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-01-00T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2100-02-29T00:00:00Z",
            "2026-12-30T24:00:00Z",
            "2026-12-30T09:15Z",
            "2026-12-30T09:15:00.Z",
            "2026-12-30T09:15:00.é1Z",
            "2026-12-30T09:15:00+é",
            "2026-12-30T09:15:00+15:00",
            "2026-12-30T09:15:00Zjunk",
        ] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn writes_the_form_csharp_reads() {
        assert_eq!(format_time(UnixMillis(START)), "2026-12-30T08:09:00+00:00");
        assert_eq!(format_time(UnixMillis(START + 7)), "2026-12-30T08:09:00.007+00:00");
        assert_eq!(format_time(UnixMillis(i64::MIN)), "0001-01-01T00:00:00+00:00");
        assert_eq!(format_time(UnixMillis(i64::MAX)), "9999-12-31T23:59:59.999+00:00");
    }

    proptest! {
        #[test]
        fn a_written_time_reads_back(millis in FIRST_MS..=LAST_MS) {
            prop_assert_eq!(parse_time(&format_time(UnixMillis(millis))), Some(UnixMillis(millis)));
        }

        #[test]
        fn any_text_is_read_without_failing(text in "[0-9TZ:.+é -]{0,40}") {
            parse_time(&text);
        }
    }
}
