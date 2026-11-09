use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syno_drive::Clock;

/// Virtual time shared by the client and the mock. `sleep` advances time at once.
pub struct TestClock {
    origin: Instant,
    offset: Mutex<Duration>,
    sleeps: AtomicUsize,
    paused: AtomicBool,
    resume: tokio::sync::Notify,
}

impl TestClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            offset: Mutex::new(Duration::ZERO),
            sleeps: AtomicUsize::new(0),
            paused: AtomicBool::new(false),
            resume: tokio::sync::Notify::new(),
        }
    }

    pub fn advance(&self, d: Duration) {
        *self.offset.lock().unwrap() += d;
    }

    /// Seconds since the clock was created.
    pub fn elapsed(&self) -> Duration {
        *self.offset.lock().unwrap()
    }

    pub fn sleep_count(&self) -> usize {
        self.sleeps.load(Ordering::SeqCst)
    }

    /// Makes the next `sleep` calls block until `resume_sleeps`.
    pub fn pause_sleeps(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume_sleeps(&self) {
        self.paused.store(false, Ordering::SeqCst);
        self.resume.notify_waiters();
    }
}

#[async_trait]
impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.origin + self.elapsed()
    }

    async fn sleep(&self, d: Duration) {
        self.advance(d);
        self.sleeps.fetch_add(1, Ordering::SeqCst);
        while self.paused.load(Ordering::SeqCst) {
            let resumed = self.resume.notified();
            if !self.paused.load(Ordering::SeqCst) {
                break;
            }
            resumed.await;
        }
        tokio::task::yield_now().await;
    }
}
