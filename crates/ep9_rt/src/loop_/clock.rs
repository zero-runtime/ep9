//! The clocks of the loop (lane L5 design 5.1): one read per iteration, one before and one
//! after POLL, one in each `add_timer` and one before each interval callback (node reads the
//! clock at these points, or more often).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

/// A millisecond clock. The loop keeps its own cached `now` and never goes back in time.
pub(crate) trait Clock {
    /// Milliseconds since the clock started.
    fn now_ms(&self) -> u64;

    /// Reads both the loop's millisecond timestamp and a monotonic [`Instant`] (in a single
    /// clock read for [`MonotonicClock`]).
    fn now(&self) -> (u64, Instant) {
        (self.now_ms(), Instant::now())
    }

    /// A virtual clock moves `ms` forward and gives true; then the loop does not wait in
    /// POLL. A real clock gives false and the loop waits.
    fn advance(&self, ms: u64) -> bool {
        let _ = ms;
        false
    }
}

/// Real time (`ClockKind::Monotonic`).
pub(crate) struct MonotonicClock {
    start: Instant,
}

impl MonotonicClock {
    pub(crate) fn new() -> MonotonicClock {
        MonotonicClock {
            start: Instant::now(),
        }
    }
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn now(&self) -> (u64, Instant) {
        let inst = Instant::now();
        let ms = u64::try_from(inst.saturating_duration_since(self.start).as_millis())
            .unwrap_or(u64::MAX);
        (ms, inst)
    }
}

/// Virtual time (`ClockKind::Test`): it starts at 0 and moves only in [`Clock::advance`], so
/// POLL moves it to the next due time at once. Clones share the time.
#[derive(Clone, Default)]
pub(crate) struct TestClock {
    now: Rc<Cell<u64>>,
}

impl TestClock {
    pub(crate) fn new() -> TestClock {
        TestClock::default()
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.now.get()
    }

    fn advance(&self, ms: u64) -> bool {
        self.now.set(self.now.get().saturating_add(ms));
        true
    }
}
