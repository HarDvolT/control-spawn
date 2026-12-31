//! A steady beat for the lights. Tokio's own clock is only good for about 16 ms on Windows, and an effect that moves
//! at 60 frames a second shows every late one. A thread that sleeps is exact there since Rust 1.75.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, Thread};
use std::time::Instant;

use tokio::sync::mpsc;

use crate::lights::FRAME;

pub struct Ticker {
    runs: Arc<AtomicBool>,
    thread: Option<Thread>,
    ticks: mpsc::Receiver<()>,
}

impl Ticker {
    pub fn start() -> Self {
        let (tick, ticks) = mpsc::channel(1);
        let runs = Arc::new(AtomicBool::new(false));
        let wanted = runs.clone();
        // Without a thread the lights still change, but they don't move.
        let thread = thread::Builder::new().name("lights".into()).spawn(move || beat(&wanted, &tick)).ok();
        Self { runs, thread: thread.map(|t| t.thread().clone()), ticks }
    }

    pub fn run(&self, runs: bool) {
        if self.runs.swap(runs, Ordering::Relaxed) != runs {
            self.wake();
        }
    }

    pub async fn tick(&mut self) {
        if self.ticks.recv().await.is_none() {
            std::future::pending().await
        }
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.ticks.close();
        self.wake();
    }
}

fn beat(wanted: &AtomicBool, tick: &mpsc::Sender<()>) {
    let mut next = Instant::now();
    while !tick.is_closed() {
        if !wanted.load(Ordering::Relaxed) {
            thread::park();
            next = Instant::now();
            continue;
        }
        next += FRAME;
        match next.checked_duration_since(Instant::now()) {
            Some(wait) => thread::sleep(wait),
            // The PC slept, or was very busy. Those frames are gone.
            None => next = Instant::now(),
        }
        // Full means that the last one hasn't been used yet.
        let _ = tick.try_send(());
    }
}
