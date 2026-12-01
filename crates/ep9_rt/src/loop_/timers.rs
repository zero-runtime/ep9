//! The timer store (lane L5 design 5.2): a binary heap keyed by `(due_ms, seq)` and a map of the
//! live timers. A cleared timer leaves its heap entry behind; a pop skips an entry whose id is
//! not live or whose `seq` is not the timer's `seq` any more.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

struct Timer {
    seq: u64,
    /// `Some(ms)` for an interval: the delay of each next run.
    repeat: Option<u64>,
    /// A ref'd timer keeps the loop alive (`alive()`); an unref'd one does not.
    refed: bool,
}

#[derive(Default)]
pub(crate) struct Timers {
    heap: BinaryHeap<Reverse<(u64, u64, u32)>>,
    live: HashMap<u32, Timer>,
    seq: u64,
    refed: usize,
}

impl Timers {
    /// Adds the timer `id`, due at `due`, after every timer that has the same due time.
    pub(crate) fn insert(&mut self, id: u32, due: u64, repeat: Option<u64>) {
        self.remove(id);
        self.seq += 1;
        self.heap.push(Reverse((due, self.seq, id)));
        self.live.insert(
            id,
            Timer {
                seq: self.seq,
                repeat,
                refed: true,
            },
        );
        self.refed += 1;
    }

    /// Removes the timer `id`; false if it is not live (it ran once, or it was cleared).
    pub(crate) fn remove(&mut self, id: u32) -> bool {
        match self.live.remove(&id) {
            Some(t) => {
                if t.refed {
                    self.refed -= 1;
                }
                true
            }
            None => false,
        }
    }

    pub(crate) fn contains(&self, id: u32) -> bool {
        self.live.contains_key(&id)
    }

    /// Sets whether the timer `id` keeps the loop alive; false if it is not live.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "stage 3: the Timeout object; test T1.1 (f) uses it now"
        )
    )]
    pub(crate) fn set_ref(&mut self, id: u32, refed: bool) -> bool {
        let Some(t) = self.live.get_mut(&id) else {
            return false;
        };
        if t.refed != refed {
            t.refed = refed;
            if refed {
                self.refed += 1;
            } else {
                self.refed -= 1;
            }
        }
        true
    }

    /// The live ref'd timers.
    pub(crate) fn refed(&self) -> usize {
        self.refed
    }

    /// Drops the heap entries at the top that are not live any more.
    fn skip_stale(&mut self) {
        while let Some(Reverse((_, seq, id))) = self.heap.peek() {
            if self.live.get(id).is_some_and(|t| t.seq == *seq) {
                return;
            }
            self.heap.pop();
        }
    }

    /// The earliest due time of the live timers, ref'd or not.
    pub(crate) fn next_due(&mut self) -> Option<u64> {
        self.skip_stale();
        self.heap.peek().map(|Reverse((due, _, _))| *due)
    }

    /// The live timer with the least `(due, seq)` if it is due at `now`. A timer that runs once
    /// is not live after this; an interval stays live until [`Timers::rearm`].
    pub(crate) fn pop_due(&mut self, now: u64) -> Option<u32> {
        self.skip_stale();
        let Reverse((due, _, id)) = *self.heap.peek()?;
        if due > now {
            return None;
        }
        self.heap.pop();
        if self.live.get(&id).is_some_and(|t| t.repeat.is_none()) {
            self.remove(id);
        }
        Some(id)
    }

    /// True if the timer `id` is a live interval (after [`Timers::pop_due`]: it runs again).
    pub(crate) fn repeats(&self, id: u32) -> bool {
        self.live.get(&id).is_some_and(|t| t.repeat.is_some())
    }

    /// After the callback of the interval `id`: if it is still live (no clear in the callback),
    /// its next run is `repeat` ms after `start` (the clock read just before its callback),
    /// after the timers that the callback set for the same time.
    pub(crate) fn rearm(&mut self, id: u32, start: u64) {
        let Some(t) = self.live.get_mut(&id) else {
            return;
        };
        let Some(repeat) = t.repeat else {
            return;
        };
        self.seq += 1;
        t.seq = self.seq;
        self.heap
            .push(Reverse((start.saturating_add(repeat), self.seq, id)));
    }
}
