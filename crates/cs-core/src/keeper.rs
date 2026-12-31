//! Writes a file that changes often, such as `control.json` while a slider moves: on a thread of its own, so that
//! nobody waits for the disk, at most once in a while, and once more at the end.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

pub(crate) struct Keeper {
    /// What the thread was given last.
    last: Value,
    /// Only None while this is dropped: that tells the thread to write what is left and end.
    newer: Option<Sender<Value>>,
    thread: Option<JoinHandle<()>>,
}

impl Keeper {
    /// `last` is what the file holds now. `write` says whether it could. None without a thread.
    pub(crate) fn start(last: Value, every: Duration, write: impl FnMut(&Value) -> bool + Send + 'static) -> Option<Self> {
        let (newer, values) = mpsc::channel();
        let thread = std::thread::Builder::new().name("keeper".into()).spawn(move || run(&values, every, write)).ok()?;
        Some(Self { last, newer: Some(newer), thread: Some(thread) })
    }

    pub(crate) fn keep(&mut self, value: Value) {
        if value != self.last && self.newer.as_ref().is_some_and(|newer| newer.send(value.clone()).is_ok()) {
            self.last = value;
        }
    }
}

impl Drop for Keeper {
    /// Waits, so that what was kept last is on disk when the core is gone.
    fn drop(&mut self) {
        self.newer = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(values: &Receiver<Value>, every: Duration, mut write: impl FnMut(&Value) -> bool) {
    let mut waiting: Option<Value> = None;
    let mut next = Instant::now();
    loop {
        let got = if waiting.is_some() {
            values.recv_timeout(next.saturating_duration_since(Instant::now()))
        } else {
            values.recv().map_err(RecvTimeoutError::from)
        };
        match got {
            Ok(value) => waiting = Some(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if Instant::now() >= next
            && let Some(value) = &waiting
        {
            // What can't be written now is tried again.
            if write(value) {
                waiting = None;
            }
            next = Instant::now() + every;
        }
    }
    if let Some(value) = waiting {
        write(&value);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A keeper that says what it writes. The first `fails` writes don't work.
    fn keeper(every: Duration, mut fails: u32) -> (Keeper, Receiver<Value>) {
        let (wrote, written) = mpsc::channel();
        let keeper = Keeper::start(json!(0), every, move |value| {
            let _ = wrote.send(value.clone());
            let failed = fails > 0;
            fails = fails.saturating_sub(1);
            !failed
        });
        (keeper.unwrap(), written)
    }

    #[test]
    fn a_slider_is_not_written_step_by_step_and_the_last_one_is_written_at_the_end() {
        let (mut keeper, written) = keeper(Duration::from_secs(3600), 0);
        keeper.keep(json!(0));
        keeper.keep(json!(1));
        assert_eq!(written.recv(), Ok(json!(1)), "the first at once, and what the file holds already not at all");
        for step in 2..100 {
            keeper.keep(json!(step));
        }
        drop(keeper);
        assert_eq!(written.iter().collect::<Vec<_>>(), [json!(99)]);
    }

    #[test]
    fn what_could_not_be_written_is_tried_again() {
        let (mut keeper, written) = keeper(Duration::ZERO, 1);
        keeper.keep(json!(1));
        assert_eq!((written.recv(), written.recv()), (Ok(json!(1)), Ok(json!(1))));
        drop(keeper);
        assert_eq!(written.iter().count(), 0);
    }
}
