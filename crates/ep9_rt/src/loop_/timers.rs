//! The timer store: node's lists (`lib/internal/timers.js`). Timers with the same delay are in one list, in
//! the order in which they started; a binary heap has the lists by `(expiry, seq)`. The first due list runs
//! until one of its timers is not due: then it gets a new expiry and waits behind the others.
//!
//! ```text
//!  lists: 1 ms ─► a ⇄ d ⇄ e       heap: (expiry, seq, delay) of each list
//!         5 ms ─► b ⇄ c           due at once: a d e b c, not by their due times
//! ```
//!
//! A clear or a start takes a timer out of its list at once. A list that goes or gets a new expiry leaves
//! its heap entry behind: a pop skips an entry that is not the one of its list, and when the stale entries
//! outgrow the lists (more than `2 * lists + 64` entries), they go all at once.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

use super::slots::{SLOT, Slots};

/// No timer (`Loop::next_id` begins with 1, and a place has the bit [`SLOT`]).
const NONE: u32 = 0;

struct Timer {
    /// Its delay, the key of its list.
    ms: u64,
    start: u64,
    /// The one before and the one behind it in the list, or [`NONE`].
    prev: u32,
    next: u32,
    /// It is in its list: not so for an interval in its callback.
    waits: bool,
    repeats: bool,
    /// A ref'd timer keeps the loop alive (`alive()`); an unref'd one does not.
    refed: bool,
}

struct List {
    head: u32,
    tail: u32,
    /// The number of its heap entry, which has its expiry (node: `list.id`, `list.expiry`).
    seq: u64,
}

/// The hash of a delay: each start and each clear of a timer asks for its list.
#[derive(Default)]
struct OfDelay(u64);

impl Hasher for OfDelay {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0 ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

#[derive(Default)]
pub(crate) struct Timers {
    live: Slots<Timer>,
    lists: HashMap<u64, List, BuildHasherDefault<OfDelay>>,
    heap: BinaryHeap<Reverse<(u64, u64, u64)>>,
    seq: u64,
    refed: usize,
}

impl Timers {
    /// Starts the timer `id` at the time `start`: it is due `ms` later, and behind each timer with the same
    /// delay that started before. One that is live starts again, and stays ref'd or unref'd.
    pub(crate) fn insert(&mut self, id: u32, start: u64, ms: u64, repeats: bool) {
        self.unlink(id);
        let old = self.live.get(id).map(|t| t.refed);
        let refed = old.unwrap_or(true);
        self.refed += usize::from(old.is_none());
        let list = self.lists.entry(ms).or_insert_with(|| {
            self.seq += 1;
            self.heap
                .push(Reverse((start.saturating_add(ms), self.seq, ms)));
            List {
                head: NONE,
                tail: NONE,
                seq: self.seq,
            }
        });
        let prev = std::mem::replace(&mut list.tail, id);
        match self.live.get_mut(prev) {
            Some(t) => t.next = id,
            None => list.head = id,
        }
        let t = Timer {
            ms,
            start,
            prev,
            next: NONE,
            waits: true,
            repeats,
            refed,
        };
        self.live.insert(id, t);
        self.compact();
    }

    /// Takes the timer `id` out of its list, if it waits; the list stays.
    fn unlink(&mut self, id: u32) {
        let Some(t) = self.live.get_mut(id).filter(|t| t.waits) else {
            return;
        };
        t.waits = false;
        let (ms, prev, next) = (t.ms, t.prev, t.next);
        let list = self.lists.get_mut(&ms);
        if let Some(list) = list {
            match self.live.get_mut(prev) {
                Some(t) => t.next = next,
                None => list.head = next,
            }
            match self.live.get_mut(next) {
                Some(t) => t.prev = prev,
                None => list.tail = prev,
            }
        }
    }

    /// Removes the timer `id`; false if it is not live (it ran once, or it was cleared).
    pub(crate) fn remove(&mut self, id: u32) -> bool {
        self.unlink(id);
        let Some(t) = self.live.remove(id) else {
            return false;
        };
        if t.refed {
            self.refed -= 1;
            // (node: the empty list of an unref'd timer stays, as the next one comes soon)
            if self.lists.get(&t.ms).is_some_and(|l| l.head == NONE) {
                self.lists.remove(&t.ms);
                self.compact();
            }
        }
        true
    }

    /// Drops every stale heap entry once they outgrow the lists.
    fn compact(&mut self) {
        if self.heap.len() > 2 * self.lists.len() + 64 {
            let lists = &self.lists;
            self.heap
                .retain(|Reverse((_, seq, ms))| lists.get(ms).is_some_and(|l| l.seq == *seq));
        }
    }

    /// [`Slots::drop_list`].
    pub(crate) fn drop_list(&mut self) {
        self.live.drop_list();
    }

    pub(crate) fn contains(&self, id: u32) -> bool {
        self.live.contains(id)
    }

    /// True if the timer `id` waits for its due time: not in the callback of an interval that did not
    /// start it again.
    pub(crate) fn waits(&self, id: u32) -> bool {
        self.live.get(id).is_some_and(|t| t.waits)
    }

    /// Sets whether the timer `id` keeps the loop alive; false if it is not live.
    pub(crate) fn set_ref(&mut self, id: u32, refed: bool) -> bool {
        let Some(t) = self.live.get_mut(id) else {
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

    /// The delay and the expiry of the first list.
    fn first(&mut self) -> Option<(u64, u64)> {
        while let Some(&Reverse((expiry, seq, ms))) = self.heap.peek() {
            if self.lists.get(&ms).is_some_and(|l| l.seq == seq) {
                return Some((ms, expiry));
            }
            self.heap.pop();
        }
        None
    }

    /// When the first list runs: no timer is due before it, ref'd or not.
    pub(crate) fn next_due(&mut self) -> Option<u64> {
        self.first().map(|(_, expiry)| expiry)
    }

    /// The next timer that is due at `now`: the first one of the first list. A timer that runs once
    /// is not live after this; an interval stays live until [`Timers::rearm`].
    pub(crate) fn pop_due(&mut self, now: u64) -> Option<u32> {
        loop {
            let (ms, _) = self.first().filter(|&(_, expiry)| expiry <= now)?;
            let list = self.lists.get_mut(&ms)?;
            let id = list.head;
            let Some(t) = self.live.get(id) else {
                self.lists.remove(&ms);
                continue;
            };
            let due = t.start.saturating_add(ms);
            if due > now {
                self.seq += 1;
                list.seq = self.seq;
                self.heap.push(Reverse((due, self.seq, ms)));
                continue;
            }
            let (repeats, refed) = (t.repeats, t.refed);
            self.unlink(id);
            if !repeats {
                self.live.remove(id);
                self.refed -= usize::from(refed);
            }
            return Some(id);
        }
    }

    /// True if the timer `id` is a live interval (after [`Timers::pop_due`]: it runs again).
    pub(crate) fn repeats(&self, id: u32) -> bool {
        self.live.get(id).is_some_and(|t| t.repeats)
    }

    /// True if the timer `id` is a live interval that does not keep the loop alive.
    pub(crate) fn in_background(&self, id: u32) -> bool {
        self.live.get(id).is_some_and(|t| t.repeats && !t.refed)
    }

    /// After the callback of the interval `id`: if it is still live (no clear in the callback), it starts
    /// again at `start` (the clock read just before its callback), behind the timers that the callback
    /// set. A JS interval ([`SLOT`]) waits again already: its host function did it, before the ticks and
    /// jobs of the turn (`node/timers.rs`). If a step of that function threw, the interval is over.
    pub(crate) fn rearm(&mut self, id: u32, start: u64) {
        match self.live.get(id) {
            Some(t) if !t.waits && id & SLOT != 0 => _ = self.remove(id),
            Some(t) if t.repeats && id & SLOT == 0 => self.insert(id, start, t.ms, true),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Timers;

    /// Codex r1 F5: a live 1 ms interval keeps the top of the heap, and each iteration sets and
    /// clears a long timer of another delay. The entries of the lists that went do not pile up behind it.
    #[test]
    fn cleared_timers_behind_a_live_one_do_not_grow_the_heap() {
        let mut t = Timers::default();
        t.insert(1, 0, 1, true);
        let mut now = 0;
        for _ in 0..10_000 {
            now += 1;
            assert_eq!(t.pop_due(now), Some(1));
            t.rearm(1, now);
            assert_eq!(t.pop_due(now), None);
            t.insert(2, now, 1_000_000_000 + now, false);
            assert!(t.remove(2));
            assert_eq!(t.next_due(), Some(now + 1));
        }
        assert!(t.heap.len() <= 2 * t.lists.len() + 64);
        assert_eq!((t.lists.len(), t.live.len()), (1, 1));
        assert_eq!(t.pop_due(now + 1), Some(1));
    }

    fn all_due(t: &mut Timers, now: u64) -> Vec<u32> {
        std::iter::from_fn(|| t.pop_due(now)).collect()
    }

    /// A compaction keeps the order: list by list, and in a list as they were set.
    #[test]
    fn a_compaction_keeps_the_order() {
        let mut t = Timers::default();
        for (i, ms) in (1..).zip([30, 10, 20, 10, 30, 10, 20]) {
            t.insert(i, 0, ms, false);
        }
        // Enough clears to force at least one compaction.
        for id in 100..300 {
            t.insert(id, 0, u64::from(id), false);
            assert!(t.remove(id));
        }
        assert!(t.heap.len() <= 2 * t.lists.len() + 64);
        assert_eq!(all_due(&mut t, 1_000), [2, 4, 6, 3, 7, 1, 5]);
        assert!(t.lists.is_empty() && t.heap.is_empty() && t.refed() == 0);
    }

    /// Two delays that are due at once: node runs the whole first list, then the other one. A list whose
    /// first timer is not due any more goes behind a list with the same expiry.
    #[test]
    fn a_due_list_runs_to_its_first_timer_that_is_not_due() {
        let mut t = Timers::default();
        t.insert(1, 0, 10, false);
        t.insert(2, 1, 5, false);
        t.insert(3, 2, 10, false);
        t.insert(4, 3, 5, false);
        assert_eq!(t.next_due(), Some(6));
        assert_eq!(t.pop_due(5), None);
        // (the list of 5 ms: 6 and 8; the one of 10 ms: 10 and 12)
        assert_eq!(all_due(&mut t, 11), [2, 4, 1]);
        assert_eq!((t.next_due(), all_due(&mut t, 12)), (Some(12), vec![3]));

        // A clear takes the first one: the list runs at its old expiry, finds nothing and waits again.
        t.insert(1, 20, 10, false);
        t.insert(2, 23, 10, false);
        assert!(t.remove(1) && !t.remove(1));
        assert_eq!((t.next_due(), t.pop_due(30)), (Some(30), None));
        assert_eq!((t.next_due(), t.pop_due(33)), (Some(33), Some(2)));
        // One that starts again goes to the end, also in the middle of its list.
        for id in 1..4 {
            t.insert(id, 40, 7, false);
        }
        t.insert(2, 41, 7, false);
        t.insert(1, 41, 8, false);
        assert_eq!(all_due(&mut t, 100), [3, 2, 1]);
        // The empty list of an unref'd timer stays until its expiry.
        t.insert(1, 200, 9, false);
        assert!(t.set_ref(1, false) && t.remove(1));
        t.insert(2, 203, 9, false);
        assert_eq!((t.next_due(), t.pop_due(209)), (Some(209), None));
        assert_eq!((t.next_due(), t.pop_due(212)), (Some(212), Some(2)));
    }
}
