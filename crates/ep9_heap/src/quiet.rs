//! The GC policy of a job loop (QUIET-GC, YOUNG-GROW): a GC between two jobs marks almost
//! nothing, a GC in the middle of a job loop marks everything that the loop has open.
//!
//! ```text
//!   one turn of a loop:  [ make 10,000 promises ][ their jobs ........... ] Q  [ make ..
//!   live bytes:            0 ............ 20 MB     20 MB ........... 1 MB  0
//!   the budget alone:             ^ GC       ^ GC          ^ GC
//!   with this policy:                                                       ^ one GC
//!   Q: a quiet point: the caller (the microtask checkpoint) says that one job is queued
//! ```
//!
//! | Part | Rule |
//! |---|---|
//! | quiet GC ([`QuietPolicy::due`]) | at a quiet point, when a quarter of the budget is spent, but at least the first budget and half of the old bytes. So a program whose budget is the first budget gets no GC that the budget would not run at the next allocation |
//! | its kind | major when the next budget GC is major, or when the old bytes are few ([`QUIET_MAJOR_OLD`], and no more than the bytes allocated since the last GC) and grew by half and 1 MiB since the last major GC: the cells that a GC inside a turn made old die here. Else minor |
//! | wait for the whole budget | a major GC of a larger heap, and the GC after a quiet GC that kept more than a quarter (`backoff`) |
//! | growth ([`QuietPolicy::floor`]) | a budget GC that kept half of the young bytes, with a quiet point since the GC before it, came in the middle of a turn: the budget is at least [`YOUNG_GROWN`] from then on, so the next turn may fit between two GCs |
//! | end of the growth | a budget GC with no quiet point since the GC before it (the program is in one long job), 4 budget GCs in a row that kept less than 1/8, an explicit GC |
//! | GC between two turns of an event loop ([`crate::Heap::end_turn`]) | a quiet GC that never starts a growth. 4 of them in a row that kept less than 1/8, each after a turn of less than the first budget, end it |
//! | not part of the growth | the cap of the page cache: it follows the budget without the floor. A loop whose turns become small gets only quiet GCs, so its floor stays; its free pages go back to the OS in steps (`memory.rs`) |
//!
//! A program that reaches no quiet point has the floor `initial_budget`, which every budget rule
//! of `Inner::after_gc` keeps already: its GCs do not change. The policy is S1 only
//! ([`crate::HeapConfig::generational`]) and off under GC-stress. It reads and writes no cell.

use crate::heap::GcKind;

/// A quiet GC runs when this part of the budget is spent (est.).
const QUIET_DIV: usize = 4;
/// The most old bytes of a quiet GC that this policy makes major, and of a major GC that comes
/// before the whole budget is spent (est.).
pub(crate) const QUIET_MAJOR_OLD: usize = 16 << 20;
/// The young budget of a job loop that keeps much alive (est.: the new space of V8 13.6 without
/// pointer compression; one turn of doxbee-promise allocates 47 MiB). At most a quarter of the
/// commit limit.
pub(crate) const YOUNG_GROWN: usize = 64 << 20;
/// Budget GCs in a row that kept less than 1/8 of the young bytes, then the growth ends (est.).
const LOW_KEEPS: u32 = 4;

/// What the policy reads of the heap at a quiet point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    pub(crate) initial: usize,
    pub(crate) budget: usize,
    /// Bytes handed out to allocation since the last GC.
    pub(crate) young: usize,
    pub(crate) old: usize,
    /// The next budget GC is major.
    pub(crate) next_major: bool,
}

/// What the policy reads of a GC that ran (not a GC of an explicit call: [`QuietPolicy::trim`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ran {
    pub(crate) initial: usize,
    /// The commit limit of the heap.
    pub(crate) max_committed: usize,
    pub(crate) kind: GcKind,
    /// It ran at a quiet point.
    pub(crate) quiet: bool,
    /// Bytes handed out to allocation since the GC before it.
    pub(crate) young: usize,
    /// The old bytes before it.
    pub(crate) old_before: usize,
    /// Bytes it marked, and of a minor GC the young bytes it kept.
    pub(crate) marked: usize,
    pub(crate) promoted: usize,
    /// It ran between two turns of an event loop ([`crate::Heap::end_turn`]): the bytes that the last
    /// turn allocated. Such a GC is quiet too.
    pub(crate) turn: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QuietPolicy {
    /// A quiet point was reached since the last GC.
    offered: bool,
    /// The last GC was quiet and kept much: the next quiet GC waits for the whole budget.
    backoff: bool,
    /// The bytes that the last major GC marked.
    old_at_major: usize,
    /// The least budget. `initial_budget` when there is no growth.
    floor: usize,
    low_keeps: u32,
}

impl QuietPolicy {
    pub(crate) fn new(initial: usize) -> Self {
        QuietPolicy {
            offered: false,
            backoff: false,
            old_at_major: 0,
            floor: initial,
            low_keeps: 0,
        }
    }

    /// The least budget after a GC.
    pub(crate) fn floor(&self) -> usize {
        self.floor
    }

    /// A quiet point: the GC that runs here, if one is due.
    pub(crate) fn due(&mut self, now: Now) -> Option<GcKind> {
        self.offered = true;
        // The least threshold below: most calls end here.
        if now.young < now.initial {
            return None;
        }
        let grown = self.old_at_major + self.old_at_major / 2 + (1 << 20);
        let few_old = now.old <= QUIET_MAJOR_OLD.min(now.young);
        let major = now.next_major || (few_old && now.old >= grown);
        let whole = self.backoff || (major && now.old > QUIET_MAJOR_OLD);
        let threshold = if whole {
            now.budget
        } else {
            // A minor GC sweeps every page, so its cost follows the old bytes.
            (now.budget / QUIET_DIV)
                .max(now.old / 2)
                .max(now.initial)
                .min(now.budget)
        };
        (now.young >= threshold).then_some(if major { GcKind::Major } else { GcKind::Minor })
    }

    /// After a GC of the budget or of a quiet point.
    pub(crate) fn after_gc(&mut self, gc: Ran) {
        let minor = gc.kind == GcKind::Minor;
        // The kept young bytes. A major GC does not count them apart: at least the marked bytes
        // that the old cells cannot be.
        let (kept, seen, kept_young) = if minor {
            (gc.promoted, gc.young, gc.promoted)
        } else {
            self.old_at_major = gc.marked;
            (
                gc.marked,
                gc.old_before.saturating_add(gc.young),
                gc.marked.saturating_sub(gc.old_before),
            )
        };
        self.backoff = gc.quiet && kept > seen / 4;
        if let Some(turn) = gc.turn {
            // All budget GCs of a server may come between its turns. Its turns are short: no growth.
            let low = turn < gc.initial && kept_young < gc.young / 8;
            self.low_keeps = if low { self.low_keeps + 1 } else { 0 };
            if self.low_keeps >= LOW_KEEPS {
                self.floor = gc.initial;
                self.low_keeps = 0;
            }
        } else if !gc.quiet {
            if !self.offered {
                self.floor = gc.initial;
                self.low_keeps = 0;
            } else if gc.young > 0 && kept_young >= gc.young / 2 {
                self.floor = self.floor.max(YOUNG_GROWN.min(gc.max_committed / 4));
                self.low_keeps = 0;
            } else if minor && kept_young < gc.young / 8 {
                self.low_keeps += 1;
                if self.low_keeps >= LOW_KEEPS {
                    self.floor = gc.initial;
                    self.low_keeps = 0;
                }
            } else {
                self.low_keeps = 0;
            }
        }
        self.offered = false;
    }

    /// After a GC of an explicit call ([`crate::Heap::collect`], no memory left): no growth.
    pub(crate) fn trim(&mut self, initial: usize, kind: GcKind, marked: usize) {
        let old_at_major = match kind {
            GcKind::Major => marked,
            GcKind::Minor => self.old_at_major,
        };
        *self = QuietPolicy {
            old_at_major,
            ..QuietPolicy::new(initial)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use GcKind::{Major, Minor};

    const MIB: usize = 1 << 20;
    const INITIAL: usize = 8 * MIB;

    /// A quiet point with `young`, `old` and `budget` in MiB.
    fn at(young: usize, old: usize, budget: usize, next_major: bool) -> Now {
        Now {
            initial: INITIAL,
            budget: budget * MIB,
            young: young * MIB,
            old: old * MIB,
            next_major,
        }
    }

    /// A GC after `young` MiB that kept `kept` MiB: the promoted bytes of a minor GC, the marked
    /// bytes of a major one.
    fn ran(kind: GcKind, quiet: bool, young: usize, old_before: usize, kept: usize) -> Ran {
        Ran {
            initial: INITIAL,
            max_committed: usize::MAX,
            kind,
            quiet,
            young: young * MIB,
            old_before: old_before * MIB,
            marked: kept * MIB,
            promoted: if kind == Minor { kept * MIB } else { 0 },
            turn: None,
        }
    }

    fn policy() -> QuietPolicy {
        QuietPolicy::new(INITIAL)
    }

    /// The policy of a job loop whose first turn kept much (floor 64 MiB).
    fn grown() -> QuietPolicy {
        let mut p = policy();
        assert_eq!(p.due(at(0, 0, 8, false)), None);
        p.after_gc(ran(Minor, false, 8, 0, 7));
        assert_eq!(p.floor(), YOUNG_GROWN);
        p
    }

    /// With the first budget a quiet GC comes when the budget is spent, not before.
    #[test]
    fn a_quiet_gc_waits_for_the_first_budget() {
        for young in 0..8 {
            assert_eq!(policy().due(at(young, 0, 8, false)), None);
            assert_eq!(policy().due(at(young, 7, 8, true)), None);
        }
        assert_eq!(policy().due(at(8, 0, 8, false)), Some(Minor));
    }

    /// With a larger budget: a quarter of it, at least the first budget and half the old bytes.
    #[test]
    fn a_quiet_gc_comes_at_a_quarter_of_a_larger_budget() {
        let due = |young, old, budget| policy().due(at(young, old, budget, false));
        assert_eq!(due(15, 0, 64), None);
        assert_eq!(due(16, 0, 64), Some(Minor));
        assert_eq!(due(7, 0, 20), None, "a quarter is 5, the first budget 8");
        assert_eq!(due(8, 0, 20), Some(Minor));
        assert_eq!(due(49, 100, 144), None, "a quarter is 36, half the old 50");
        assert_eq!(due(50, 100, 144), Some(Minor));
        // Never above the budget (after a minor GC with high survival it can be small).
        assert_eq!(due(10, 60, 10), Some(Minor));
    }

    /// The kind. The policy makes a GC major only for few old bytes that grew; a major GC that
    /// the budget policy wants comes early only in a small heap.
    #[test]
    fn the_kind_of_a_quiet_gc() {
        let mut p = policy();
        assert_eq!(p.due(at(16, 1, 64, false)), Some(Major), "1 MiB more");
        p.after_gc(ran(Major, true, 16, 1, 4));
        // The last major GC marked 4 MiB: the next one of this rule at 7 MiB.
        assert_eq!(p.due(at(16, 6, 64, false)), Some(Minor));
        assert_eq!(p.due(at(16, 7, 64, false)), Some(Major));
        assert_eq!(p.due(at(16, 16, 64, false)), Some(Major));
        assert_eq!(p.due(at(17, 17, 64, false)), Some(Minor), "too many old");
        assert_eq!(p.due(at(8, 10, 10, false)), Some(Minor), "more than young");
        // The budget policy's major GC.
        assert_eq!(p.due(at(16, 0, 64, true)), Some(Major));
        assert_eq!(p.due(at(63, 17, 64, true)), None, "a larger heap waits");
        assert_eq!(p.due(at(64, 17, 64, true)), Some(Major));
    }

    /// A quiet GC that kept more than a quarter: the next quiet GC waits for the budget; the GC
    /// after that one does not.
    #[test]
    fn a_quiet_gc_that_kept_much_backs_off_once() {
        for (kind, old, few, much) in [(Minor, 3, 4, 5), (Major, 8, 6, 7)] {
            let mut p = grown();
            p.after_gc(ran(kind, true, 16, old, few));
            assert_eq!(p.due(at(16, 0, 64, false)), Some(Minor), "{kind:?}");
            p.after_gc(ran(kind, true, 16, old, much));
            assert_eq!(p.due(at(63, 0, 64, false)), None, "{kind:?}");
            assert_eq!(p.due(at(64, 0, 64, false)), Some(Minor), "{kind:?}");
            p.after_gc(ran(Minor, false, 64, 0, 20));
            assert_eq!(p.due(at(16, 0, 64, false)), Some(Minor), "{kind:?}");
            assert_eq!(p.floor(), YOUNG_GROWN);
        }
    }

    /// Growth needs a quiet point since the GC before and half of the young bytes.
    #[test]
    fn the_floor_grows_only_in_a_job_loop() {
        let mut p = policy();
        for kept in [3, 4, 8] {
            p.after_gc(ran(Minor, false, 8, 0, kept));
            assert_eq!(p, policy(), "no quiet point: nothing changes");
        }
        p.due(at(1, 0, 8, false));
        p.after_gc(ran(Minor, false, 8, 0, 3));
        assert_eq!(p.floor(), INITIAL, "3 of 8");
        p.due(at(1, 0, 8, false));
        p.after_gc(ran(Minor, false, 8, 0, 4));
        assert_eq!(p.floor(), YOUNG_GROWN, "4 of 8");
        // A major GC: at least the marked bytes above the old ones are young.
        for (old, marked, floor) in [(5, 9, YOUNG_GROWN), (5, 8, INITIAL), (20, 10, INITIAL)] {
            let mut p = policy();
            p.due(at(1, 0, 8, false));
            p.after_gc(ran(Major, false, 8, old, marked));
            assert_eq!(p.floor(), floor, "{old} old, {marked} marked");
        }
        // At most a quarter of the commit limit, never below the first budget.
        for (limit, floor) in [(100 * MIB, 25 * MIB), (16 * MIB, INITIAL)] {
            let mut p = policy();
            p.due(at(1, 0, 8, false));
            p.after_gc(Ran {
                max_committed: limit,
                ..ran(Minor, false, 8, 0, 8)
            });
            assert_eq!(p.floor(), floor);
        }
    }

    /// GCs between two turns of an event loop: they start no growth, whatever they keep. 4 low ones in
    /// a row end a growth, but only after short turns: a long turn may need the larger budget.
    #[test]
    fn a_gc_between_turns_grows_nothing() {
        let after_turn = |turn: usize, kept| Ran {
            turn: Some(turn * MIB),
            ..ran(Minor, true, 8, 0, kept)
        };
        let mut p = policy();
        for kept in [8, 4, 0, 8] {
            p.due(at(1, 0, 8, false));
            p.after_gc(after_turn(1, kept));
            assert_eq!(p.floor(), INITIAL);
        }
        let floor_after = |turns: [(usize, usize); 4]| {
            let mut p = grown();
            for (turn, kept) in turns {
                assert_eq!(p.floor(), YOUNG_GROWN);
                p.after_gc(after_turn(turn, kept));
            }
            p.floor()
        };
        assert_eq!(floor_after([(1, 0); 4]), INITIAL);
        assert_eq!(floor_after([(1, 0), (1, 0), (1, 1), (1, 0)]), YOUNG_GROWN);
        assert_eq!(floor_after([(1, 0), (1, 0), (8, 0), (1, 0)]), YOUNG_GROWN);
    }

    /// The growth ends: a GC inside one long job, 4 low GCs in a row, an explicit GC. Quiet GCs
    /// do not end it.
    #[test]
    fn the_end_of_the_growth() {
        let mut p = grown();
        for _ in 0..10 {
            p.due(at(16, 0, 64, false));
            p.after_gc(ran(Minor, true, 40, 0, 0));
            assert_eq!(p.floor(), YOUNG_GROWN);
        }
        p.after_gc(ran(Minor, false, 64, 0, 60));
        assert_eq!(p.floor(), INITIAL, "no quiet point since the last GC");

        let mut p = grown();
        for (k, kept) in [7, 7, 7, 8, 7, 7, 7].into_iter().enumerate() {
            p.due(at(1, 0, 64, false));
            p.after_gc(ran(Minor, false, 64, 0, kept));
            assert_eq!(p.floor(), YOUNG_GROWN, "GC {k}");
        }
        p.due(at(1, 0, 64, false));
        p.after_gc(ran(Minor, false, 64, 0, 7));
        assert_eq!(p.floor(), INITIAL, "the 4th low GC in a row");

        let mut p = grown();
        p.trim(INITIAL, Major, 5 * MIB);
        let want = QuietPolicy {
            old_at_major: 5 * MIB,
            ..policy()
        };
        assert_eq!(p, want);
        p.trim(INITIAL, Minor, MIB);
        assert_eq!(p, want, "a minor GC keeps the last major GC's bytes");
    }
}
