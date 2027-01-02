//! GC phase stats (R35 F5): the time and the bytes of each GC phase, per GC kind, behind a
//! per-thread switch that is OFF by default. They size the young-GC work (R35 F6, F9).
//!
//! ```text
//!   set_gc_phase_stats(true)       this thread: switch on, record set to zero
//!   ... every GC of every heap of this thread adds to the record ...
//!   gc_phase_stats()               a copy of the record
//!   GcPhaseStats::lines()          the 3 print lines (below)
//! ```
//!
//! The switch and the record are per thread: a heap is used by one thread only. While the
//! switch is on, every heap of this thread adds to the record. `set_gc_phase_stats(false)`
//! stops the adds and keeps the numbers.
//!
//! The 5 phases of a GC, in run order (`Heap::collect_scanning`):
//!
//! | Phase | Holds |
//! |---|---|
//! | `pre` | retire the TLABs; finish the sweep of the last GC (the sweep debt, the wait for the sweeper thread); the V1 check; clear the marks (a major S1 GC) |
//! | `roots` | the conservative stack scan, the handles, the scratch roots, the root sources, the S1 logs (a minor GC) |
//! | `mark` | the drain to the fixpoint (the parallel helpers, the ephemerons) |
//! | `weak` | the weak slots, the weak sources, the reset of the S1 logs |
//! | `sweep` | the LOS sweep, the queue of the small pages or the start of the concurrent sweep, the GC policy, the counters, the verify after the GC (if on) |
//!
//! The lazy sweep is not in a GC pause: the allocation slow path sweeps a queued page, or a
//! page of a concurrent sweep job, when it needs one. The record counts those pages and their
//! time apart (`lazy`). The sweeper thread's own time is not counted; the wait for it is in
//! `pre`. The lazy sweep of the shape-region queue is not counted.
//!
//! Also not counted (not in a GC pause and not in `lazy`): the sweep of every queued page
//! before an allocation gives up (`Inner::sweep_before_out_of_memory`, near `max_heap_bytes`),
//! and the sweep that `Heap::finish_sweeping`, `Heap::is_cell` and `Heap::find_cell` finish
//! for their caller (ep9_vm `string_view` calls `is_cell`). So the GC share that a read takes
//! from the record, (pauses + `lazy`) / wall, is a low bound when these paths run.
//!
//! The print form (`ep9 --gc-stats=phases`; the counts line of `--gc-stats` comes first):
//!
//! ```text
//! ep9: gc-phase v=1 kind=minor gcs=<u64> pause_ns=<u64> max_pause_ns=<u64> pre_ns=<u64> roots_ns=<u64> mark_ns=<u64> weak_ns=<u64> sweep_ns=<u64> young_bytes=<u64> marked_bytes=<u64> promoted_bytes=<u64>
//! ep9: gc-phase v=1 kind=major (the same fields)
//! ep9: gc-phase v=1 kind=lazy sweep_ns=<u64> pages=<u64>
//! ```
//!
//! The rules of the form: 3 lines in the order minor, major, lazy; `key=value` fields, one
//! space apart, in the order above; every value a decimal u64. For each kind the sum of the 5
//! phase times is at most `pause_ns`, and `max_pause_ns` is at most `pause_ns` (one clock).
//! `promoted_bytes` of `kind=major` is 0. Units: ns and bytes. `young_bytes`: the bytes handed
//! out to allocation since the last GC (the hole bytes, as the GC policy counts them);
//! `marked_bytes`: the bytes the GC traced; `promoted_bytes`: the young bytes a minor GC kept
//! (they become old).
//!
//! `young_bytes` counts a whole hole (or a whole fresh page for the overflow TLAB) when a TLAB
//! takes it, and the unused tail of a TLAB at the GC still counts. So the survival
//! `promoted_bytes / young_bytes` is a low bound: each GC can count up to about 3 holes (the
//! main, overflow and shape TLABs) that no cell used.
//!
//! The log ([`set_gc_log`], [`take_gc_log`]) has a switch of its own: one [`GcRecord`] for each GC, for a host that
//! reports each one (the `gc` entries of node's `PerformanceObserver`, `v8.GCProfiler`).
//!
//! OFF cost: one thread-local read per GC and one per lazily swept page. The checks sit in
//! code under `#[inline(never)]` functions (`Heap::collect_at`, `Heap::alloc_slow`,
//! `Inner::sweep_from_job`), and no struct of the heap changes. ON cost: 6 `Instant::now` per
//! GC and 2 per lazily swept page.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// A phase of a GC (module doc), in run order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GcPhase {
    Pre,
    Roots,
    Mark,
    Weak,
    Sweep,
}

impl GcPhase {
    /// The number of phases: the length of [`GcKindStats::phase_ns`].
    pub const COUNT: usize = 5;
    /// Every phase, in run order (index = `phase as usize`).
    pub const ALL: [GcPhase; GcPhase::COUNT] = [
        GcPhase::Pre,
        GcPhase::Roots,
        GcPhase::Mark,
        GcPhase::Weak,
        GcPhase::Sweep,
    ];

    /// The name in the print form (`<name>_ns`).
    pub fn name(self) -> &'static str {
        match self {
            GcPhase::Pre => "pre",
            GcPhase::Roots => "roots",
            GcPhase::Mark => "mark",
            GcPhase::Weak => "weak",
            GcPhase::Sweep => "sweep",
        }
    }
}

/// The sums of one GC kind (minor or major) while the switch was on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcKindStats {
    /// GCs of this kind.
    pub gcs: u64,
    /// The sum of their pauses, and the longest one (ns).
    pub pause_ns: u64,
    pub max_pause_ns: u64,
    /// The time of each phase (ns); index = [`GcPhase`] as `usize`.
    pub phase_ns: [u64; GcPhase::COUNT],
    /// Bytes handed out to allocation since the GC before each one (`young_bytes`).
    pub young_bytes: u64,
    /// Bytes the GCs traced.
    pub marked_bytes: u64,
    /// Young bytes that the GCs kept and made old (a minor GC; 0 for a major GC).
    pub promoted_bytes: u64,
}

/// This thread's GC phase record (module doc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcPhaseStats {
    /// The switch was on when the record was read.
    pub on: bool,
    pub minor: GcKindStats,
    pub major: GcKindStats,
    /// The lazy sweep on the allocation path: its time (ns) and its pages.
    pub lazy_sweep_ns: u64,
    pub lazy_sweep_pages: u64,
}

impl GcPhaseStats {
    /// The record of a thread that never turned the switch on.
    pub const ZERO: GcPhaseStats = GcPhaseStats {
        on: false,
        minor: GcKindStats {
            gcs: 0,
            pause_ns: 0,
            max_pause_ns: 0,
            phase_ns: [0; GcPhase::COUNT],
            young_bytes: 0,
            marked_bytes: 0,
            promoted_bytes: 0,
        },
        major: GcKindStats {
            gcs: 0,
            pause_ns: 0,
            max_pause_ns: 0,
            phase_ns: [0; GcPhase::COUNT],
            young_bytes: 0,
            marked_bytes: 0,
            promoted_bytes: 0,
        },
        lazy_sweep_ns: 0,
        lazy_sweep_pages: 0,
    };

    /// The 3 `ep9: gc-phase v=1` lines of the print form (module doc), each with its `\n`.
    pub fn lines(&self) -> String {
        let mut s = String::new();
        for (name, k) in [("minor", &self.minor), ("major", &self.major)] {
            let _ = write!(
                s,
                "ep9: gc-phase v=1 kind={name} gcs={} pause_ns={} max_pause_ns={}",
                k.gcs, k.pause_ns, k.max_pause_ns
            );
            for p in GcPhase::ALL {
                let _ = write!(s, " {}_ns={}", p.name(), k.phase_ns[p as usize]);
            }
            let _ = writeln!(
                s,
                " young_bytes={} marked_bytes={} promoted_bytes={}",
                k.young_bytes, k.marked_bytes, k.promoted_bytes
            );
        }
        let _ = writeln!(
            s,
            "ep9: gc-phase v=1 kind=lazy sweep_ns={} pages={}",
            self.lazy_sweep_ns, self.lazy_sweep_pages
        );
        s
    }
}

/// One GC of this thread (module doc, the log).
#[derive(Clone, Copy, Debug)]
pub struct GcRecord {
    pub minor: bool,
    pub start: Instant,
    pub pause: Duration,
    /// Bytes handed out to allocation since the GC before.
    pub young_bytes: u64,
    /// Bytes the GC traced.
    pub marked_bytes: u64,
    /// The bytes in use before it and after it, and what the heap has from the system.
    pub used_before: u64,
    pub used_after: u64,
    pub committed: u64,
}

/// The most records that the log keeps for a host that does not take them.
const MOST_RECORDS: usize = 4096;

std::thread_local! {
    /// The switch of this thread (off by default). Read once per GC and once per lazily swept
    /// page.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The switch of the log and its records.
    static LOG_ON: Cell<bool> = const { Cell::new(false) };
    static LOG: RefCell<Vec<GcRecord>> = const { RefCell::new(Vec::new()) };
    /// The record of this thread.
    static STATS: RefCell<GcPhaseStats> = const { RefCell::new(GcPhaseStats::ZERO) };
}

/// Turns this thread's GC phase stats on or off. On: the record starts again from zero.
/// Off: the GCs stop adding to it, and it keeps its numbers. Every heap of this thread adds
/// to the record while the switch is on.
pub fn set_gc_phase_stats(on: bool) {
    ON.set(on);
    STATS.with_borrow_mut(|s| {
        if on {
            *s = GcPhaseStats::ZERO;
        }
        s.on = on;
    });
}

/// Turns this thread's GC log on or off. Off: its records go.
pub fn set_gc_log(on: bool) {
    LOG_ON.set(on);
    if !on {
        LOG.take();
    }
}

/// The records of the GCs since the last call, the oldest first.
pub fn take_gc_log() -> Vec<GcRecord> {
    LOG.take()
}

/// A copy of this thread's GC phase record.
pub fn gc_phase_stats() -> GcPhaseStats {
    STATS.with_borrow(|s| *s)
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// The clock of one GC. With the switch off it reads no time and adds nothing.
pub(crate) struct Clock {
    /// The start of the GC and the start of the open phase; `None` with the switch off.
    times: Option<(Instant, Instant)>,
    /// The open phase.
    cur: GcPhase,
    ns: [u64; GcPhase::COUNT],
}

impl Clock {
    /// Starts a GC in the `pre` phase.
    pub(crate) fn start() -> Clock {
        let times = (ON.get() || LOG_ON.get()).then(|| {
            let t = Instant::now();
            (t, t)
        });
        Clock {
            times,
            cur: GcPhase::Pre,
            ns: [0; GcPhase::COUNT],
        }
    }

    /// The switch was on at the start.
    pub(crate) fn on(&self) -> bool {
        self.times.is_some()
    }

    /// Closes the open phase and opens `p`, a later phase.
    pub(crate) fn enter(&mut self, p: GcPhase) {
        debug_assert!(
            p > self.cur,
            "GC phases go forward: {p:?} after {:?}",
            self.cur
        );
        if let Some((_, last)) = &mut self.times {
            let now = Instant::now();
            let i = self.cur as usize;
            self.ns[i] = self.ns[i].saturating_add(nanos(now.saturating_duration_since(*last)));
            *last = now;
        }
        self.cur = p;
    }

    /// Closes the open phase and adds the GC to this thread's record: a minor GC or a major
    /// one, its young, marked and promoted bytes.
    pub(crate) fn finish(mut self, minor: bool, young: usize, marked: usize, promoted: usize) {
        let Some((t0, last)) = self.times else {
            return;
        };
        let now = Instant::now();
        let i = self.cur as usize;
        self.ns[i] = self.ns[i].saturating_add(nanos(now.saturating_duration_since(last)));
        let pause = now.saturating_duration_since(t0);
        if LOG_ON.get() {
            LOG.with_borrow_mut(|log| {
                if log.len() < MOST_RECORDS {
                    log.push(GcRecord {
                        minor,
                        start: t0,
                        pause,
                        young_bytes: young as u64,
                        marked_bytes: marked as u64,
                        used_before: 0,
                        used_after: 0,
                        committed: 0,
                    });
                }
            });
        }
        if !ON.get() {
            return;
        }
        let pause = nanos(pause);
        STATS.with_borrow_mut(|s| {
            let k = if minor { &mut s.minor } else { &mut s.major };
            k.gcs = k.gcs.saturating_add(1);
            k.pause_ns = k.pause_ns.saturating_add(pause);
            k.max_pause_ns = k.max_pause_ns.max(pause);
            for (sum, ns) in k.phase_ns.iter_mut().zip(self.ns) {
                *sum = sum.saturating_add(ns);
            }
            k.young_bytes = k.young_bytes.saturating_add(young as u64);
            k.marked_bytes = k.marked_bytes.saturating_add(marked as u64);
            k.promoted_bytes = k.promoted_bytes.saturating_add(promoted as u64);
        });
    }
}

/// The sizes of the heap for the last record of the log.
pub(crate) fn log_sizes(before: usize, after: usize, committed: usize) {
    if LOG_ON.get() {
        LOG.with_borrow_mut(|log| {
            if let Some(r) = log.last_mut() {
                r.used_before = before as u64;
                r.used_after = after as u64;
                r.committed = committed as u64;
            }
        });
    }
}

/// The start of a lazy page sweep: `None` with the switch off.
pub(crate) fn lazy_start() -> Option<Instant> {
    ON.get().then(Instant::now)
}

/// The end of a lazy page sweep that [`lazy_start`] started: adds its time and 1 page.
pub(crate) fn lazy_end(t: Option<Instant>) {
    let Some(t) = t else {
        return;
    };
    let ns = nanos(t.elapsed());
    STATS.with_borrow_mut(|s| {
        s.lazy_sweep_ns = s.lazy_sweep_ns.saturating_add(ns);
        s.lazy_sweep_pages = s.lazy_sweep_pages.saturating_add(1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns the switch off when the test ends (also on a panic).
    struct Off;

    impl Drop for Off {
        fn drop(&mut self) {
            set_gc_phase_stats(false);
        }
    }

    fn kind(base: u64) -> GcKindStats {
        GcKindStats {
            gcs: base,
            pause_ns: base + 1,
            max_pause_ns: base + 2,
            phase_ns: [base + 3, base + 4, base + 5, base + 6, base + 7],
            young_bytes: base + 8,
            marked_bytes: base + 9,
            promoted_bytes: base + 10,
        }
    }

    /// The log has one record for each GC while it is on, and its switch leaves the sums alone.
    #[test]
    fn log_of_collections() {
        set_gc_phase_stats(false);
        set_gc_log(true);
        for minor in [true, false] {
            let mut c = Clock::start();
            c.enter(GcPhase::Sweep);
            c.finish(minor, 10, 20, 5);
        }
        let log = take_gc_log();
        assert_eq!(
            log.iter()
                .map(|r| (r.minor, r.young_bytes, r.marked_bytes))
                .collect::<Vec<_>>(),
            [(true, 10, 20), (false, 10, 20)]
        );
        assert!(log[1].start >= log[0].start);
        assert!(take_gc_log().is_empty());
        assert!(!gc_phase_stats().on);
        set_gc_log(false);
        Clock::start().finish(true, 1, 1, 1);
        assert!(take_gc_log().is_empty());
    }

    /// T6: the exact text of the print form.
    #[test]
    fn lines_form() {
        let st = GcPhaseStats {
            on: true,
            minor: kind(10),
            major: kind(100),
            lazy_sweep_ns: 7,
            lazy_sweep_pages: 3,
        };
        let want = "\
ep9: gc-phase v=1 kind=minor gcs=10 pause_ns=11 max_pause_ns=12 pre_ns=13 roots_ns=14 mark_ns=15 weak_ns=16 sweep_ns=17 young_bytes=18 marked_bytes=19 promoted_bytes=20
ep9: gc-phase v=1 kind=major gcs=100 pause_ns=101 max_pause_ns=102 pre_ns=103 roots_ns=104 mark_ns=105 weak_ns=106 sweep_ns=107 young_bytes=108 marked_bytes=109 promoted_bytes=110
ep9: gc-phase v=1 kind=lazy sweep_ns=7 pages=3
";
        assert_eq!(st.lines(), want);
        let zero = "\
ep9: gc-phase v=1 kind=minor gcs=0 pause_ns=0 max_pause_ns=0 pre_ns=0 roots_ns=0 mark_ns=0 weak_ns=0 sweep_ns=0 young_bytes=0 marked_bytes=0 promoted_bytes=0
ep9: gc-phase v=1 kind=major gcs=0 pause_ns=0 max_pause_ns=0 pre_ns=0 roots_ns=0 mark_ns=0 weak_ns=0 sweep_ns=0 young_bytes=0 marked_bytes=0 promoted_bytes=0
ep9: gc-phase v=1 kind=lazy sweep_ns=0 pages=0
";
        assert_eq!(GcPhaseStats::ZERO.lines(), zero);
        assert_eq!(GcPhaseStats::default(), GcPhaseStats::ZERO);
        for (i, p) in GcPhase::ALL.into_iter().enumerate() {
            assert_eq!(p as usize, i);
        }
    }

    /// The clock adds one GC to its kind; with the switch off it adds nothing.
    #[test]
    fn clock_adds_one_gc_per_finish() {
        let _off = Off;
        set_gc_phase_stats(false);
        let c = Clock::start();
        assert!(!c.on());
        c.finish(true, 1, 2, 3);
        lazy_end(lazy_start());
        assert_eq!(gc_phase_stats().minor, GcKindStats::default());
        assert_eq!(gc_phase_stats().lazy_sweep_pages, 0);

        set_gc_phase_stats(true);
        assert_eq!(
            gc_phase_stats(),
            GcPhaseStats {
                on: true,
                ..GcPhaseStats::ZERO
            }
        );
        // The first GC sleeps 1 ms in its mark phase, so it is the longest minor pause. The
        // pause of each GC: the growth of its kind's `pause_ns`.
        let mut pauses = [Vec::new(), Vec::new()];
        for (i, minor) in [true, false, true].into_iter().enumerate() {
            let before = gc_phase_stats();
            let mut c = Clock::start();
            assert!(c.on());
            for p in &GcPhase::ALL[1..] {
                c.enter(*p);
                if i == 0 && *p == GcPhase::Mark {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            c.finish(minor, 100, 40, if minor { 30 } else { 0 });
            let after = gc_phase_stats();
            let (b, a) = if minor {
                (before.minor, after.minor)
            } else {
                (before.major, after.major)
            };
            pauses[usize::from(!minor)].push(a.pause_ns - b.pause_ns);
        }
        lazy_end(lazy_start());
        let st = gc_phase_stats();
        assert_eq!((st.minor.gcs, st.major.gcs), (2, 1));
        assert_eq!(
            (
                st.minor.young_bytes,
                st.minor.marked_bytes,
                st.minor.promoted_bytes
            ),
            (200, 80, 60)
        );
        assert_eq!(
            (
                st.major.young_bytes,
                st.major.marked_bytes,
                st.major.promoted_bytes
            ),
            (100, 40, 0)
        );
        // One clock: the phase times add up to the pause exactly, and the longest pause is
        // the largest of the GCs' pauses.
        for (k, p) in [(st.minor, &pauses[0]), (st.major, &pauses[1])] {
            assert_eq!(k.phase_ns.iter().sum::<u64>(), k.pause_ns, "{k:?}");
            assert_eq!(
                k.max_pause_ns,
                p.iter().copied().max().unwrap_or(0),
                "{k:?}"
            );
        }
        // Miri's clock is virtual: no wall-time check there.
        #[cfg(not(miri))]
        {
            assert!(
                pauses[0][0] >= 1_000_000,
                "the sleep is in the first pause: {pauses:?}"
            );
            assert!(
                st.minor.phase_ns[GcPhase::Mark as usize] >= 1_000_000,
                "{st:?}"
            );
        }
        assert_eq!(st.lazy_sweep_pages, 1);

        // Off keeps the numbers.
        set_gc_phase_stats(false);
        let kept = gc_phase_stats();
        assert!(!kept.on);
        assert_eq!(
            GcPhaseStats { on: true, ..kept },
            st,
            "off keeps the numbers"
        );
    }

    /// A phase may not open twice or go back.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "GC phases go forward")]
    fn clock_phases_go_forward() {
        let mut c = Clock::start();
        c.enter(GcPhase::Mark);
        c.enter(GcPhase::Roots);
    }
}
