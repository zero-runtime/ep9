//! The queue of the immediates (the CHECK phase): a list with links in both directions, as in node
//! (`ImmediateList`), so a clear takes its immediate out at once.
//!
//! ```text
//!  setImmediate ─► waiting: a ⇄ b ⇄ c      CHECK begins ─► phase: a ⇄ b ⇄ c, waiting: empty
//!                                          each pop takes the head of `phase`
//! ```

use super::slots::Slots;

/// No immediate (`Loop::next_id` begins with 1, and a place has the bit `SLOT`).
const NONE: u32 = 0;

struct Immediate {
    /// The one before and the one behind it, or [`NONE`].
    prev: u32,
    next: u32,
    /// `Immediate.unref()` clears it: the immediate does not keep the loop alive.
    refed: bool,
}

/// The ends of a list.
#[derive(Default)]
struct List {
    head: u32,
    tail: u32,
}

/// The immediates that wait. `len` and `is_empty` count those that keep the loop alive.
#[derive(Default)]
pub(crate) struct Immediates {
    all: Slots<Immediate>,
    refed: usize,
    /// Those for the next phase, and those of the phase that runs.
    waiting: List,
    phase: List,
}

impl Immediates {
    /// The immediates that keep the loop alive.
    pub(super) fn len(&self) -> usize {
        self.refed
    }

    /// True if no immediate keeps the loop alive.
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True while `id` waits, also if it does not keep the loop alive.
    pub(super) fn contains(&self, id: u32) -> bool {
        self.all.contains(id)
    }

    /// [`Slots::drop_list`].
    pub(super) fn drop_list(&mut self) {
        self.all.drop_list();
    }

    /// Queues `id` for the next phase (if it waits, it goes to the end).
    pub(super) fn push(&mut self, id: u32) {
        self.remove(id);
        let prev = std::mem::replace(&mut self.waiting.tail, id);
        match self.all.get_mut(prev) {
            Some(i) => i.next = id,
            None => self.waiting.head = id,
        }
        let i = Immediate {
            prev,
            next: NONE,
            refed: true,
        };
        self.all.insert(id, i);
        self.refed += 1;
    }

    /// Takes `id` out; false if it does not wait.
    pub(super) fn remove(&mut self, id: u32) -> bool {
        let Some(i) = self.all.remove(id) else {
            return false;
        };
        self.refed -= usize::from(i.refed);
        // (the head of one of the 2 lists has none before it, the tail none behind it)
        match self.all.get_mut(i.prev) {
            Some(prev) => prev.next = i.next,
            None if self.phase.head == id => self.phase.head = i.next,
            None => self.waiting.head = i.next,
        }
        match self.all.get_mut(i.next) {
            Some(next) => next.prev = i.prev,
            None if self.phase.tail == id => self.phase.tail = i.prev,
            None => self.waiting.tail = i.prev,
        }
        true
    }

    /// Sets whether `id` keeps the loop alive; nothing if it does not wait.
    pub(super) fn set_ref(&mut self, id: u32, refed: bool) {
        if let Some(i) = self.all.get_mut(id)
            && std::mem::replace(&mut i.refed, refed) != refed
        {
            match refed {
                true => self.refed += 1,
                false => self.refed -= 1,
            }
        }
    }

    /// The phase begins: it runs those that wait now (behind those that a phase that a stop ended
    /// left).
    pub(super) fn begin_phase(&mut self) {
        let new = std::mem::take(&mut self.waiting);
        if new.head == NONE {
            return;
        }
        let last = std::mem::replace(&mut self.phase.tail, new.tail);
        match self.all.get_mut(last) {
            Some(i) => i.next = new.head,
            None => self.phase.head = new.head,
        }
        if let Some(i) = self.all.get_mut(new.head) {
            i.prev = last;
        }
    }

    /// The next immediate of the phase, out of the queue.
    pub(super) fn pop(&mut self) -> Option<u32> {
        let id = self.phase.head;
        self.remove(id).then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::super::slots::SLOT;
    use super::Immediates;

    /// The ids of a whole phase.
    fn phase(q: &mut Immediates) -> Vec<u32> {
        q.begin_phase();
        std::iter::from_fn(|| q.pop()).collect()
    }

    #[test]
    fn a_phase_runs_what_waited_when_it_began() {
        let mut q = Immediates::default();
        assert!(phase(&mut q).is_empty());
        for id in [SLOT, 7, SLOT | 1, SLOT | 2] {
            q.push(id);
        }
        q.begin_phase();
        assert_eq!((q.pop(), q.pop()), (Some(SLOT), Some(7)));
        // Made in the phase (a place comes again): the next one.
        q.push(SLOT);
        q.push(9);
        assert_eq!(
            (q.pop(), q.pop(), q.pop()),
            (Some(SLOT | 1), Some(SLOT | 2), None)
        );
        assert_eq!(phase(&mut q), [SLOT, 9]);
        assert!(q.is_empty() && !q.contains(9) && phase(&mut q).is_empty());
    }

    #[test]
    fn a_clear_at_each_place_of_each_list() {
        for gone in 0..4u32 {
            for in_phase in [false, true] {
                let mut q = Immediates::default();
                let ids = [0, 1, 2, 3].map(|i| SLOT | i);
                ids.iter().for_each(|&id| q.push(id));
                if in_phase {
                    q.begin_phase();
                    ids.iter().for_each(|&id| q.push(id + 10));
                }
                assert!(q.remove(SLOT | gone) && !q.remove(SLOT | gone));
                // (and its place again, behind the others)
                q.push(SLOT | gone);
                let mut want: Vec<u32> = ids.into_iter().filter(|&id| id != SLOT | gone).collect();
                let mut then = vec![];
                if in_phase {
                    let first: Vec<u32> = std::iter::from_fn(|| q.pop()).collect();
                    assert_eq!(first, want);
                    want = ids.map(|id| id + 10).to_vec();
                }
                then.append(&mut want);
                then.push(SLOT | gone);
                assert_eq!(phase(&mut q), then);
                assert_eq!(q.len(), 0);
            }
        }
    }

    #[test]
    fn an_id_that_waits_goes_to_the_end() {
        let mut q = Immediates::default();
        for i in [1, 2, 1, 2, 3, 2, 2] {
            q.push(i);
        }
        assert_eq!(q.len(), 3);
        assert_eq!(phase(&mut q), [1, 3, 2]);
        assert!(q.is_empty());
    }

    #[test]
    fn a_clear_of_all_leaves_empty_lists() {
        let mut q = Immediates::default();
        for i in 1..4 {
            q.push(i);
        }
        q.begin_phase();
        for i in 4..7 {
            q.push(i);
        }
        for i in [2, 5, 1, 6, 3, 4] {
            assert!(q.remove(i));
        }
        assert_eq!(q.pop(), None);
        q.push(3);
        assert_eq!(phase(&mut q), [3]);
    }

    #[test]
    fn a_phase_that_a_stop_ended_goes_on_in_the_next_one() {
        let mut q = Immediates::default();
        for i in 1..4 {
            q.push(i);
        }
        q.begin_phase();
        assert_eq!(q.pop(), Some(1));
        q.push(4);
        q.push(5);
        assert_eq!(phase(&mut q), [2, 3, 4, 5]);
    }

    #[test]
    fn an_unrefd_immediate_waits_but_does_not_count() {
        let mut q = Immediates::default();
        q.push(1);
        q.push(2);
        q.set_ref(1, false);
        q.set_ref(1, false);
        q.set_ref(3, false);
        assert!(q.len() == 1 && q.contains(1));
        q.set_ref(1, true);
        assert_eq!(q.len(), 2);
        q.set_ref(1, false);
        q.set_ref(2, false);
        assert!(q.is_empty());
        assert_eq!(phase(&mut q), [1, 2]);
        assert!(q.is_empty() && !q.contains(1));
    }
}
