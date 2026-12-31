//! How good the internet is right now: a live [`ping`] and a [`speed`] test.
//!
//! Nothing here opens a socket or reads the PC's clock. The caller brings both, so every test runs on a pretend network
//! and a pretend clock. The README beside this crate says what a real network has to hold to.

pub mod ping;
pub mod speed;

use std::time::Duration;

/// Time since any fixed start. It never goes back: an `Instant` does, the time of day doesn't.
pub trait Clock {
    fn now(&self) -> Duration;
}

/// Mean change from one value to the next. `None` with fewer than two.
fn jitter(values: &[f64]) -> Option<f64> {
    (values.len() > 1).then(|| values.windows(2).map(|pair| (pair[1] - pair[0]).abs()).sum::<f64>() / (values.len() - 1) as f64)
}

/// The pretend clock of the tests. Its copies show the same time.
#[cfg(test)]
#[derive(Debug, Clone, Default)]
struct Pretend(std::rc::Rc<std::cell::Cell<Duration>>);

#[cfg(test)]
impl Pretend {
    fn pass(&self, time: Duration) {
        self.0.set(self.0.get() + time);
    }
}

#[cfg(test)]
impl Clock for Pretend {
    fn now(&self) -> Duration {
        self.0.get()
    }
}
