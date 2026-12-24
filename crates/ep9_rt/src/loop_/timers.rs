//! The timer store (lane L5 design 5.2): a binary heap keyed by `(due_ms, seq)` and a map of the
//! live timers. A cleared timer leaves its heap entry behind; a pop skips an entry whose id is
//! not live or whose `seq` is not the timer's `seq` any more. When the stale entries outgrow
//! the live timers (more than `2 * live + 64` entries), a clear or a set drops them all at once
//! (amortized O(1) per clear), so a live timer at the top cannot hold them back.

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
        self.compact();
    }

    /// Removes the timer `id`; false if it is not live (it ran once, or it was cleared).
    pub(crate) fn remove(&mut self, id: u32) -> bool {
        match self.live.remove(&id) {
            Some(t) => {
                if t.refed {
                    self.refed -= 1;
                }
                self.compact();
                true
            }
            None => false,
        }
    }

    /// Drops every stale heap entry once they outgrow the live timers. The keys do not change,
    /// so the `(due, seq)` order stays.
    fn compact(&mut self) {
        if self.heap.len() <= 2 * self.live.len() + 64 {
            return;
        }
        let live = &self.live;
        self.heap
            .retain(|Reverse((_, seq, id))| live.get(id).is_some_and(|t| t.seq == *seq));
    }

    pub(crate) fn contains(&self, id: u32) -> bool {
        self.live.contains_key(&id)
    }

    /// Sets whether the timer `id` keeps the loop alive; false if it is not live.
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

    /// True if the timer `id` is a live interval that does not keep the loop alive.
    pub(crate) fn in_background(&self, id: u32) -> bool {
        let t = self.live.get(&id);
        t.is_some_and(|t| t.repeat.is_some() && !t.refed)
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

#[cfg(test)]
mod tests {
    use super::Timers;

    /// Codex r1 F5: a live 1 ms interval keeps the top of the heap, and each iteration sets and
    /// clears a long timer. The cleared entries do not pile up behind the interval.
    #[test]
    fn cleared_timers_behind_a_live_one_do_not_grow_the_heap() {
        let mut t = Timers::default();
        t.insert(1, 1, Some(1));
        let mut now = 0;
        for _ in 0..10_000 {
            now += 1;
            assert_eq!(t.pop_due(now), Some(1));
            t.rearm(1, now);
            t.insert(2, now + 1_000_000_000, None);
            assert!(t.remove(2));
            assert_eq!(t.next_due(), Some(now + 1));
        }
        assert!(
            t.heap.len() <= 2 * t.live.len() + 64,
            "heap {} entries for {} live timers",
            t.heap.len(),
            t.live.len()
        );
        assert_eq!(t.pop_due(now + 1), Some(1));
    }

    /// A compaction keeps the `(due, seq)` order: timers with the same due time run in the
    /// order they were set.
    #[test]
    fn a_compaction_keeps_the_due_and_seq_order() {
        let mut t = Timers::default();
        let dues = [30, 10, 20, 10, 30, 10, 20];
        for (i, due) in (1..).zip(dues) {
            t.insert(i, due, None);
        }
        // Enough clears to force at least one compaction.
        for id in 100..300 {
            t.insert(id, 5, None);
            assert!(t.remove(id));
        }
        assert!(t.heap.len() <= 2 * t.live.len() + 64);
        let mut order = Vec::new();
        while let Some(id) = t.pop_due(u64::MAX) {
            order.push(id);
        }
        assert_eq!(order, [2, 4, 6, 3, 7, 1, 5]);
    }
}
