//! What is kept of the readings in one stretch of time.

/// Lowest, highest and average of the readings that did arrive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Values {
    pub min: f32,
    pub max: f32,
    pub mean: f32,
    /// How many readings the average is made of. Never 0.
    pub count: u32,
}

/// One stretch of time of one series. `values` is `None` when every reading in it was missing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Bucket {
    pub values: Option<Values>,
    pub missed: u32,
}

impl Bucket {
    /// NaN, infinity and numbers no sensor can mean count as missing, never as 0.
    pub fn reading(value: Option<f64>) -> Self {
        let Some(v) = value.filter(|v| v.is_finite() && v.abs() <= f64::from(f32::MAX)) else {
            return Self { values: None, missed: 1 };
        };
        let mut short = v as f32;
        if short == 0.0 && v != 0.0 {
            // Too small for an f32. Only a real 0 may be stored as 0.
            short = f32::MIN_POSITIVE.copysign(if v < 0.0 { -1.0 } else { 1.0 });
        }
        Self { values: Some(Values { min: short, max: short, mean: short, count: 1 }), missed: 0 }
    }

    pub fn merge(&mut self, other: &Bucket) {
        self.missed = self.missed.saturating_add(other.missed);
        self.values = match (self.values, other.values) {
            (Some(a), Some(b)) => Some(a.with(b)),
            (a, b) => a.or(b),
        };
    }

    /// True when `other` is already part of this one, as far as can be told.
    pub fn contains(&self, other: &Bucket) -> bool {
        self.missed >= other.missed
            && match (self.values, other.values) {
                (_, None) => true,
                (None, Some(_)) => false,
                (Some(a), Some(b)) => a.min <= b.min && a.max >= b.max && a.count >= b.count,
            }
    }
}

impl Values {
    fn with(self, other: Values) -> Values {
        let (min, max) = (self.min.min(other.min), self.max.max(other.max));
        // Weighted: 599 readings of 40° and one of 90° average just above 40°, not 65°.
        let (a, b) = (f64::from(self.count), f64::from(other.count));
        let mean = (f64::from(self.mean) * a + f64::from(other.mean) * b) / (a + b);
        Values { min, max, mean: (mean as f32).clamp(min, max), count: self.count.saturating_add(other.count) }
    }

    pub(crate) fn is_sound(&self) -> bool {
        // NaN fails the comparisons, so only infinity needs its own check.
        self.count > 0 && self.min.is_finite() && self.max.is_finite() && self.min <= self.mean && self.mean <= self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_reading_is_never_zero() {
        for bad in [None, Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY), Some(1e300)] {
            assert_eq!(Bucket::reading(bad), Bucket { values: None, missed: 1 }, "{bad:?}");
        }
        assert_eq!(Bucket::reading(Some(0.0)).values.unwrap().mean, 0.0);
        assert!(Bucket::reading(Some(1e-60)).values.unwrap().min > 0.0);
        assert!(Bucket::reading(Some(-1e-60)).values.unwrap().max < 0.0);
    }

    #[test]
    fn averages_are_weighted_and_the_spike_stays() {
        let mut calm = Bucket::default();
        for _ in 0..599 {
            calm.merge(&Bucket::reading(Some(40.0)));
        }
        calm.merge(&Bucket::reading(None));
        calm.merge(&Bucket::reading(Some(90.0)));
        let v = calm.values.unwrap();
        assert_eq!((v.min, v.max, v.count, calm.missed), (40.0, 90.0, 600, 1));
        assert!((v.mean - (599.0 * 40.0 + 90.0) / 600.0).abs() < 1e-3, "{}", v.mean);
    }
}
