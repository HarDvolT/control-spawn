//! Readings, and which of them can be believed.

use std::time::Duration;

/// A reading this old is no longer used. Its age counts from the start of its read, so a slow read can't hide an old value.
pub const MAX_AGE: Duration = Duration::from_secs(2);
/// A failed driver call reads as 0 °C or below, and a CPU at "0 °C" would slow the fans. Nothing real is hotter than this.
const HIGHEST_SENSIBLE: f64 = 150.0;

/// A value, or why there is none. A failure can't turn into 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading<T> {
    Fresh(T),
    Stale,
    Failed,
}

impl<T: Copy> Reading<T> {
    /// `read_started` and `now` are on the same clock. A read that "starts later than now" counts as stale.
    /// So does an old failure: a reader that hung after one must not keep FanGuard's beat going.
    pub fn aged(value: Option<T>, read_started: Duration, now: Duration) -> Self {
        let recent = now.checked_sub(read_started).is_some_and(|age| age < MAX_AGE);
        match value {
            _ if !recent => Self::Stale,
            Some(value) => Self::Fresh(value),
            None => Self::Failed,
        }
    }

    pub fn fresh(self) -> Option<T> {
        match self {
            Self::Fresh(value) => Some(value),
            Self::Stale | Self::Failed => None,
        }
    }
}

/// The reader's own number for a sensor. It must stay the same while the logic runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorId(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorKind {
    Cpu,
    GpuCore,
    GpuHotspot,
    GpuMemoryJunction,
    /// Any other GPU temperature. It gets the lower limit.
    GpuOther,
    Board,
}

impl SensorKind {
    /// At this temperature every fan goes to 100%. Hotspot and memory junction run past 90 °C in games.
    pub fn limit(self) -> Option<f64> {
        match self {
            Self::Cpu | Self::GpuCore | Self::GpuOther => Some(90.0),
            Self::GpuHotspot | Self::GpuMemoryJunction => Some(105.0),
            Self::Board => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempReading {
    pub id: SensorId,
    pub kind: SensorKind,
    pub value: Reading<f64>,
}

impl TempReading {
    /// The temperature, if it is fresh and makes sense.
    pub fn celsius(&self) -> Option<f64> {
        self.value.fresh().filter(|c| *c > 0.0 && *c <= HIGHEST_SENSIBLE)
    }
}

/// What a curve follows: the hottest sensor of its kind, so "GPU" follows the hotspot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Cpu,
    Board,
    Gpu,
    Maximum,
}

impl Source {
    fn follows(self, kind: SensorKind) -> bool {
        match self {
            Self::Cpu => kind == SensorKind::Cpu,
            Self::Board => kind == SensorKind::Board,
            Self::Gpu => !matches!(kind, SensorKind::Cpu | SensorKind::Board),
            Self::Maximum => true,
        }
    }

    /// The kinds that must have been read before a curve may follow this.
    pub(crate) fn needs(self) -> &'static [SensorKind] {
        match self {
            Self::Cpu => &[SensorKind::Cpu],
            Self::Board => &[SensorKind::Board],
            Self::Gpu => &[SensorKind::GpuCore],
            Self::Maximum => &[SensorKind::Cpu, SensorKind::GpuCore, SensorKind::Board],
        }
    }

    pub fn temperature(self, temps: &[TempReading]) -> Option<f64> {
        temps.iter().filter(|t| self.follows(t.kind)).filter_map(TempReading::celsius).reduce(f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_two_seconds_old_is_stale() {
        let at = Duration::from_millis;
        assert_eq!(Reading::aged(Some(40.0), at(1000), at(2999)), Reading::Fresh(40.0));
        assert_eq!(Reading::aged(Some(40.0), at(1000), at(3000)), Reading::Stale);
        assert_eq!(Reading::aged(Some(40.0), at(1000), at(999)), Reading::Stale);
        assert_eq!(Reading::<f64>::aged(None, at(0), at(0)), Reading::Failed);
    }

    #[test]
    fn an_old_failure_is_stale() {
        let at = Duration::from_secs;
        assert_eq!(Reading::<f64>::aged(None, at(1), at(60)), Reading::Stale);
    }

    #[test]
    fn senseless_temperatures_are_no_temperatures() {
        let read = |c| TempReading { id: SensorId(1), kind: SensorKind::Cpu, value: Reading::Fresh(c) }.celsius();
        for senseless in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -49.0, 151.0, 255.0] {
            assert_eq!(read(senseless), None, "{senseless}");
        }
        assert_eq!(read(45.0), Some(45.0));
    }
}
