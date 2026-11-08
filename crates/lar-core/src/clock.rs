//! Wall clock plus monotonic sleep, replaceable in tests.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

/// Source of wall-clock time and monotonic sleeping.
pub trait Clock: Send + Sync + 'static {
    /// The current wall-clock time.
    fn now(&self) -> Timestamp;
    /// Monotonic sleep. Wall time can jump meanwhile (Mac sleep, NTP), so callers re-read now().
    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        Box::pin(tokio::time::sleep(d))
    }
}

/// Test clock: now() = base + (paused tokio time elapsed since creation) + total jumps.
/// sleep() is tokio::time::sleep, so start_paused tests run instantly.
pub struct FakeClock {
    base: Timestamp,
    start: tokio::time::Instant,
    jump: Mutex<SignedDuration>,
}

impl FakeClock {
    /// A clock that reads `base` right now.
    pub fn new(base: Timestamp) -> Arc<Self> {
        Arc::new(Self {
            base,
            start: tokio::time::Instant::now(),
            jump: Mutex::new(SignedDuration::ZERO),
        })
    }

    /// Moves the wall clock without moving monotonic time, like a Mac waking up.
    pub fn jump(&self, by: SignedDuration) {
        let mut jump = self.jump.lock().unwrap_or_else(PoisonError::into_inner);
        *jump = jump.saturating_add(by);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        let jump = *self.jump.lock().unwrap_or_else(PoisonError::into_inner);
        let elapsed = SignedDuration::try_from(self.start.elapsed()).unwrap_or(SignedDuration::MAX);
        // Saturating at the ends of jiff's range is fine for a test clock.
        self.base
            .checked_add(elapsed.saturating_add(jump))
            .unwrap_or(self.base)
    }

    fn sleep(&self, d: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>> {
        Box::pin(tokio::time::sleep(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Timestamp {
        "2026-11-07T20:00:00Z".parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn advancing_time_moves_now() {
        let clock = FakeClock::new(base());
        assert_eq!(clock.now(), base());
        clock.sleep(Duration::from_secs(10)).await;
        assert_eq!(clock.now(), base() + SignedDuration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn jump_moves_wall_time_without_sleeping() {
        let clock = FakeClock::new(base());
        let before = tokio::time::Instant::now();
        clock.jump(SignedDuration::from_hours(3));
        assert_eq!(clock.now(), base() + SignedDuration::from_hours(3));
        assert_eq!(tokio::time::Instant::now(), before);
        clock.jump(SignedDuration::from_hours(-1));
        assert_eq!(clock.now(), base() + SignedDuration::from_hours(2));
    }

    #[test]
    fn system_clock_is_recent() {
        assert!(SystemClock.now() > base());
    }
}
