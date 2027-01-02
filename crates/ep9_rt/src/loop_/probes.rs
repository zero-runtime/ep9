//! What measures the loop: the probes of `monitorEventLoopDelay`, and the counts of libuv's `uv_metrics_info`.
//!
//! ```text
//!  a probe with a time   TIMERS: each `every` ms                    (libuv: a timer that is not ref'd)
//!  a probe without       POLL: the time from the end of the last wait to the start of this one,
//!                              and what this wait took too long     (libuv: a prepare and a check handle)
//! ```

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

struct Probe {
    id: u32,
    every: Option<u64>,
    due: u64,
    /// The end of the last wait for this per-iteration probe.
    last: Option<Instant>,
    f: Box<dyn Fn(u64)>,
}

#[derive(Default)]
pub(super) struct Probes {
    all: RefCell<Vec<Probe>>,
    counts: Cell<[u64; 3]>,
}

/// The start of a wait, and its limit.
pub(super) struct Wait {
    start: Option<Instant>,
    limit: Option<Duration>,
}

impl Probes {
    pub(super) fn add(&self, id: u32, every: Option<u64>, now: u64, f: Box<dyn Fn(u64)>) {
        let due = now.saturating_add(every.unwrap_or(0));
        let last = every.is_none().then(Instant::now);
        self.all.borrow_mut().push(Probe {
            id,
            every,
            due,
            last,
            f,
        });
    }

    pub(super) fn remove(&self, id: u32) {
        self.all.borrow_mut().retain(|p| p.id != id);
    }

    pub(super) fn tick(&self, now: u64) {
        for p in self.all.borrow_mut().iter_mut() {
            if let Some(every) = p.every
                && p.due <= now
            {
                (p.f)(0);
                p.due = now.saturating_add(every);
            }
        }
    }

    pub(super) fn next_due(&self) -> Option<u64> {
        let all = self.all.borrow();
        all.iter()
            .filter(|p| p.every.is_some())
            .map(|p| p.due)
            .min()
    }

    pub(super) fn begin_poll(&self, limit: Option<Duration>) -> Wait {
        let [loops, events, waiting] = self.counts.get();
        self.counts.set([loops + 1, events, waiting]);
        let has_iter = self.all.borrow().iter().any(|p| p.every.is_none());
        let start = has_iter.then(Instant::now);
        Wait { start, limit }
    }

    pub(super) fn end_poll(&self, wait: Wait, events: u64) {
        if events > 0 {
            let [loops, all, waiting] = self.counts.get();
            let new = if wait.limit == Some(Duration::ZERO) {
                events
            } else {
                0
            };
            self.counts.set([loops, all + events, waiting + new]);
        }
        let Some(start) = wait.start else {
            return;
        };
        let end = Instant::now();
        let extra = wait
            .limit
            .map_or(Duration::ZERO, |limit| (end - start).saturating_sub(limit));
        for p in self
            .all
            .borrow_mut()
            .iter_mut()
            .filter(|p| p.every.is_none())
        {
            if let Some(last) = p.last.replace(end) {
                let took = start.saturating_duration_since(last) + extra;
                let ns = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
                (p.f)(ns);
            }
        }
    }

    pub(super) fn counts(&self) -> [u64; 3] {
        self.counts.get()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn per_probe_last_timestamp() {
        let probes = Probes::default();
        let s1 = Rc::new(Cell::new(0u64));
        let s2 = Rc::new(Cell::new(0u64));
        let c1 = Rc::clone(&s1);
        probes.add(1, None, 0, Box::new(move |ns| c1.set(ns)));
        std::thread::sleep(Duration::from_millis(25));
        let c2 = Rc::clone(&s2);
        probes.add(2, None, 0, Box::new(move |ns| c2.set(ns)));
        let wait = probes.begin_poll(Some(Duration::ZERO));
        probes.end_poll(wait, 0);
        assert!(s1.get() >= 20_000_000, "probe 1 saw {}", s1.get());
        assert!(s2.get() < 15_000_000, "probe 2 saw {}", s2.get());
    }
}
