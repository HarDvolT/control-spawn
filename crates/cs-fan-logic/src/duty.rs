//! Which headers can have a speed, and what a speed can be.

/// The six headers a curve can drive. The pump is on the seventh, which has no value here, so nothing can ask to slow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveHeader {
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
}

impl CurveHeader {
    pub const ALL: [Self; 6] = [Self::H1, Self::H2, Self::H3, Self::H4, Self::H5, Self::H6];

    /// Its place in the arrays of six.
    pub fn index(self) -> usize {
        self as usize
    }

    /// The number printed on the board, 1 to 6.
    pub fn number(self) -> u8 {
        self as u8 + 1
    }

    pub fn from_number(number: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|header| header.number() == number)
    }
}

/// A speed in percent: always a number from 15 to 100.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Duty(f64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a fan speed must be a number")]
pub struct BadDuty;

impl Duty {
    /// Lower than a curve may go: only the fan test uses it. Nothing may hold a fan stopped.
    pub const LOWEST: f64 = 15.0;
    pub const FULL: Self = Self(100.0);

    /// As today: a number outside 15 to 100 is brought inside, anything that isn't a number is refused.
    pub fn hold(percent: f64) -> Result<Self, BadDuty> {
        if percent.is_finite() { Ok(Self(percent.clamp(Self::LOWEST, 100.0))) } else { Err(BadDuty) }
    }

    /// For our own results: should one ever not be a number, the fan goes to full speed.
    pub(crate) fn of(percent: f64) -> Self {
        Self::hold(percent).unwrap_or(Self::FULL)
    }

    pub fn percent(self) -> f64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_is_fifteen_to_one_hundred() {
        for (asked, applied) in [(0.0, 15.0), (-20.0, 15.0), (15.0, 15.0), (40.0, 40.0), (150.0, 100.0)] {
            assert_eq!(Duty::hold(asked).map(Duty::percent), Ok(applied));
        }
    }

    #[test]
    fn a_hold_refuses_what_is_no_number() {
        for asked in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(Duty::hold(asked), Err(BadDuty));
            assert_eq!(Duty::of(asked), Duty::FULL);
        }
    }

    #[test]
    fn there_is_no_header_for_the_pump() {
        assert_eq!(CurveHeader::from_number(7), None);
        assert_eq!(CurveHeader::from_number(0), None);
        assert!(CurveHeader::ALL.iter().all(|h| CurveHeader::from_number(h.number()) == Some(*h)));
    }
}
