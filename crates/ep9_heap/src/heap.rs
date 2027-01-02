//! The heap of one isolate (D14: isolate per thread): allocation, stop-the-world non-moving
//! mark-sweep (S0), and the root API.
//!
//! ```text
//! alloc(kind, size)
//!   size <= 8 KiB:  TLAB {cursor, limit} bump (inline) --miss--> alloc_slow
//!   size >  8 KiB:  alloc_slow --> LOS: own chunk run, commit to the OS page after the cell
//! alloc_slow: GC-stress count / budget --> collect(); then
//!   small (<= 256 B):  next hole: current page -> recyclable pages -> lazy sweep -> fresh page
//!   medium (> 256 B):  current hole, else overflow TLAB: a run of 16 KiB in a page with old cells,
//!                      else a fresh page (GC-stress: a run that fits the cell first)
//! alloc_shape(kind, size)  (Space::Shape kinds only; never inline)
//!   GC-stress count / budget --> collect(); then the shape hole if it fits, else the next
//!   hole that fits: current shape page -> recyclable shape pages -> lazy sweep of shape
//!   pages -> fresh page from the shape region (chunks [0, N))
//! no memory (both entries): collect once, retry; still none: sweep both lazy sweep queues
//!   (the spaces share max_heap_bytes), retry once with no second GC; still none: the
//!   near_limit callback (H23), and if it raised the limit, retry once; then OutOfMemory
//! every new cell: word0 = {shape 0, WHITE, kind, flags 0}; every other word = undefined;
//!                 VO bit set (small pages). A main-TLAB cell writes only word0 and the VO
//!                 bit: the TLAB fills its hole with undefined ahead of the cursor, 4 KiB
//!                 at a time, and its limit is the end of the filled part (GCPAR3)
//!
//! collect(): spill registers (ep9_platform) -> retire TLABs and the shape hole -> finish the
//!   last lazy or concurrent sweep (the sweeper thread never runs during a GC)
//!   -> mark: CSS [sp, stack high) + handles + scratch roots + root ranges + root sources
//!   -> drain (trace by kind; with a shape space, also mark the shape that word0 names)
//!   -> clear dead weak slots -> free dead LOS cells now
//!   -> queue every small page for lazy sweep, shape pages in their own queue (mark bits stay
//!      until the page is swept), or give them to the sweeper thread (parallel.rs part 2)
//! a callback (root source, trace, size, weak source) panics while marking: every mark bit
//!   is cleared and nothing is freed; while sweeping a page: that page's mark bits are cleared
//!   (generational: set to the VO bits instead, so every cell counts as old, and the logs stay;
//!   after a mark panic a WHITE cell also becomes BLACK, so a store into it is still logged)
//!
//! generational (HeapConfig::generational, S1): threshold GEN; marks are sticky (marked = old)
//!   major GC (collect(), the policy, every 64th GC-stress GC): ... finish the last lazy
//!     sweep -> clear every mark bit -> full mark -> empty every remembered list and card
//!     table (remembered.rs) -> ...
//!   minor GC (the policy, GC-stress): ... finish the last lazy sweep -> (V1, with
//!     verify_after_gc or GC-stress: the generational invariant, verify.rs; an error panics
//!     "heap verifier failed before a minor GC (V1)") -> mark from the roots; an old cell
//!     stops the mark (its bit is set) -> trace the S1 logs: every remembered (GREY) small
//!     host again, set BLACK, and the dirty cards of each old large object -> the ephemeron
//!     fixpoint (an old key counts as marked, a young key waits) -> clear weak slots and run
//!     the weak sources (a young cell left unmarked is dead; an old one is live) -> empty the
//!     logs -> sweep: frees the unmarked (dead young) cells, keeps every mark (survivors
//!     become old)
//!   sweep: frees the unmarked cells and keeps the mark bits of the others (old = marked)
//!   policy: a minor GC when the allocation budget is spent (budget = s1_budget: LEVER-7 and
//!     GC-BUDGET, see there); a major GC once the old bytes pass twice the last
//!     major GC's live bytes (est.), after a minor GC with high survival (after_gc), when the pages
//!     hold few old cells each (sparse), or no memory
//!   polls: a budget GC waits for the next poll of the owner (Heap::set_gc_at_polls), up to 1/16
//!     of the budget, but not for a cell of more than a page; every other GC runs in place
//!   job loops: a GC between two jobs (Heap::quiet_point) before the budget is spent, and a
//!     larger budget when the budget GCs come in the middle of a turn (quiet.rs)
//!   event loops: the budget GC between two turns (Heap::end_turn), and a full GC when the loop waits
//!     (Heap::idle_trim_due)
//!
//! verify_after_gc (GC-stress turns it on): the verify costs no second trace of the heap
//!   mark:  a checked mark (trace.rs) checks every edge, weak slot, word0 shape, kind, size
//!          and space it visits (strong roots too, weak ranges in the weak pass), so every
//!          slot of every live cell is checked once
//!   then:  sweep every page with checks (cell order: no overlap, inside the page, small
//!          size; no mark bit left, generational: none outside a kept cell; a dead cell is
//!          zapped only if it ends before the next cell and inside the page), the cells
//!          kept = the cells the mark pushed (a mark bit set before the GC hides a cell from
//!          the mark), then page and LOS headers, the S1 logs (empty after a GC) and weak
//!          handles (verify.rs)
//!   any error: panic "heap verifier failed after GC" with the error list
//! ```
//!
//! [`Heap`] keeps the fields that JIT and AOT code read at fixed offsets first
//! ([`Heap::BARRIER_THRESHOLD_OFFSET`], [`Heap::TLAB_CURSOR_OFFSET`],
//! [`Heap::TLAB_LIMIT_OFFSET`], [`Heap::CAGE_BASE_OFFSET`]). An isolate embeds the heap and
//! adds its own offset.
//!
//! Shape region (H08-Q1): `ShapeId = (shape address - cage base) as u32`, and the shape is
//! `cage base + id` ([`Heap::shape_id_of`], [`Heap::shape_cell`]). Outside Miri a shape space
//! needs a 4 GiB-aligned cage, so the id is also the low 32 bits of the address.

use core::cell::{Cell, RefCell};
use core::marker::PhantomData;
use core::ptr::NonNull;
use core::sync::atomic::Ordering::Relaxed;

use ep9_platform::CageConfig;
use ep9_value::encoding::VALUE_UNDEFINED;
use ep9_value::{ShapeId, Value, Word0};

use crate::barrier::{BarrierState, Slot, gc_state, threshold};
use crate::cell::{CellKind, CellPtr, CellSize, KindError, KindId, KindTable, Space};
use crate::image::{CellImage, FIRST_BITMAP_WORD, ImagePage};
use crate::layout::{
    BITMAP_WORDS, FIRST_CELL_OFFSET, FIRST_LINE, GRANULE, LARGE_CELL_OFFSET, LINE_SIZE,
    LINES_PER_PAGE, Large, MARK_BITS_OFFSET, MAX_LINE_CELL, MAX_SMALL_SIZE, PAGE_CELL_BYTES,
    PAGE_MASK, PAGE_SIZE, Page, VO_BITS_OFFSET, ZAP_WORD, cell_size_for,
};
use crate::memory::{Chunk, HeapError, IDLE_CACHED_HEADROOM_PAGES, IDLE_CACHED_PAGES, Memory};
use crate::quiet::{Now, QuietPolicy, Ran};
use crate::remembered::GenerationalCage;
use crate::roots::{GlobalHandle, Handles, RootId, RootStrength, Roots, ScratchRoots, WeakHandle};
use crate::trace::{Mode, Tracer, WeakVisitor, find_cell};

/// Heap settings. `Default` gives the plan values: a 64 GiB cage (H7), no limit below the
/// cage, an 8 MiB first budget, S1 (generational), no GC-stress, zapping in debug builds.
#[derive(Clone, Debug)]
pub struct HeapConfig {
    /// The cage reservation (H7). Its alignment is raised to 256 KiB if lower.
    pub cage: CageConfig,
    /// Most bytes committed at one time, shape region included. Allocation fails with
    /// [`AllocError::OutOfMemory`] beyond it (after one collection, a full sweep and the
    /// [`HeapConfig::near_limit`] callback).
    pub max_heap_bytes: usize,
    /// The near-limit callback (H23): an allocation that still finds no memory after its
    /// collection and the full sweep calls `near_limit(committed bytes, limit)` once, before it
    /// gives [`AllocError::OutOfMemory`]. A return value above `limit` becomes the new limit
    /// ([`Heap::max_heap_bytes`]) and the allocation retries once; any other value keeps the
    /// limit. The callback gets no heap: it must not call into the heap or the isolate. It
    /// also runs when the cage is full, where a higher limit does not help. `None` (the
    /// default): no callback.
    pub near_limit: Option<fn(committed: usize, limit: usize) -> usize>,
    /// Bytes allocated before the first GC. Later budgets are `max(this, live bytes)` (S0) or
    /// at least `max(this, min(old bytes, 72 MiB), old bytes / 2)` (S1, `s1_budget`). A job loop
    /// that keeps much alive gets at least 64 MiB ([`Heap::quiet_point`]).
    pub initial_budget: usize,
    /// GC-stress: collect before every Nth allocation. 0 = off, 1 = every allocation. A
    /// value above 0 also turns on the process-wide E2 check
    /// ([`crate::E2_CHECK_UNDER_GC_STRESS`], [`crate::e2_check_init`]). With
    /// [`HeapConfig::generational`] it also runs V1, the remembered-set verifier, before
    /// every minor GC (as `verify_after_gc` does; verify.rs).
    pub gc_stress: u32,
    /// Run the heap verifier after every collection and panic on an error.
    pub verify_after_gc: bool,
    /// Which collections run the verifier when `verify_after_gc` is on. Today the only mode is
    /// [`VerifyMode::EveryGc`] (the default): every collection verifies.
    pub verify: VerifyMode,
    /// The S1 generational mode (03-gc §3-§4, H09/H11). `true` (the default since M5-P2,
    /// V10-D17; `false` is S0): the barrier threshold is GEN, so a store of a cell into an old
    /// (BLACK) host takes the slow path, which logs the host in its page's remembered list
    /// (GREY) or, for a large object, dirties the 512-byte card of the slot (step 1, M4-P2);
    /// marks are sticky (the sweep keeps the mark bits of the cells it keeps: marked = old).
    /// Step 2 (M4-P3): most collections are minor GCs, which trace from the roots and the logs
    /// and stop at old cells; a major GC clears the marks first and traces everything (module
    /// doc: the policy). [`Heap::collect`] is always a major GC.
    pub generational: bool,
    /// Generational GC-stress ([`HeapConfig::gc_stress`] with [`HeapConfig::generational`]):
    /// every Nth GC-stress collection is a major GC, the others are minor (V9-D27). 0 and 1:
    /// every one is major. Default 64. Without the flag every collection is a full GC.
    pub stress_major_every: u32,
    /// Fill freed cells with [`ZAP_WORD`].
    pub zap: bool,
    /// Keep the cells that the last conservative scan found ([`Heap::last_conservative_roots`]).
    pub record_conservative_roots: bool,
    /// Bytes at the start of the cage that form the shape region (H08-Q1): only
    /// [`Space::Shape`] cells, from [`Heap::alloc_shape`]. 0 (the default) means no shape
    /// space. Otherwise a power of two from 1 MiB to 4 GiB, at most the cage size (and, under
    /// Miri, the 8 MiB stand-in reservation); outside Miri `cage.align` must be at least
    /// 4 GiB. [`HeapError::Config`] otherwise.
    pub shape_space_bytes: usize,
    /// Ask the OS for huge pages (HUGE-GROUP, EARLY-GROUPS, LARGE-HUGE: memory/group.rs). The default is on
    /// for Linux, the one system where it helps.
    pub huge_pages: bool,
}

impl Default for HeapConfig {
    fn default() -> Self {
        HeapConfig {
            cage: CageConfig::default(),
            max_heap_bytes: usize::MAX,
            near_limit: None,
            initial_budget: 8 << 20,
            gc_stress: 0,
            verify_after_gc: false,
            verify: VerifyMode::EveryGc,
            generational: true,
            stress_major_every: 64,
            zap: cfg!(debug_assertions),
            record_conservative_roots: false,
            shape_space_bytes: 0,
            huge_pages: cfg!(target_os = "linux"),
        }
    }
}

/// Which collections run the heap verifier ([`HeapConfig::verify`]).
///
/// The verify after a GC is a checked mark plus a checked sweep (see the module doc): it
/// covers what [`Heap::verify`] covers without a second trace of the heap (V9-D22 step 1). A
/// cadence (a full verify every Nth GC) is step 2 and is not built: it is needed only if the
/// x86-64 GC-stress run stays above its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VerifyMode {
    /// Every collection.
    #[default]
    EveryGc,
}

/// Why an allocation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    /// No memory left after a full collection (cage or `max_heap_bytes`).
    OutOfMemory,
    /// The kind byte has no registration.
    UnknownKind(KindId),
    /// The size overflows the address space.
    TooLarge,
    /// The kind has a fixed size and the size, rounded by `cell_size_for`, is not it. The
    /// sweep and the verifier use the kind's size, so such a cell would overlap its neighbour.
    WrongSize(KindId),
    /// [`Heap::alloc_shape`] with a kind registered in [`Space::Normal`]. ([`Heap::alloc`]
    /// gives [`AllocError::UnknownKind`] for a `Shape` kind.)
    WrongSpace(KindId),
}

impl std::fmt::Display for AllocError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AllocError::OutOfMemory => f.write_str("out of GC heap memory"),
            AllocError::UnknownKind(k) => write!(f, "cell kind {} is not registered", k.get()),
            AllocError::TooLarge => f.write_str("allocation size overflows"),
            AllocError::WrongSize(k) => {
                write!(
                    f,
                    "size does not match the fixed size of cell kind {}",
                    k.get()
                )
            }
            AllocError::WrongSpace(k) => {
                write!(f, "cell kind {} is not a shape-space kind", k.get())
            }
        }
    }
}

impl std::error::Error for AllocError {}

/// Counters. "last" values describe the most recent collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcStats {
    /// Every collection, minor and major.
    pub collections: u64,
    /// S1 minor collections (included in `collections`).
    pub minor_collections: u64,
    /// Collections that ran at a quiet point ([`Heap::quiet_point`]; included in `collections`).
    pub quiet_collections: u64,
    /// The last collection was a minor GC.
    pub last_minor: bool,
    /// Cells the last collection traced (a minor GC: the young cells it reached and the hosts
    /// of the S1 logs), and their bytes.
    pub last_marked_cells: usize,
    pub last_marked_bytes: usize,
    pub last_conservative_roots: usize,
    pub last_stack_words: usize,
    pub last_weak_cleared: usize,
    /// Cells freed by sweeps so far (small pages and LOS).
    pub freed_cells: u64,
    /// Their bytes with [`HeapConfig::zap`] (the default in debug builds). Without it a sweep does
    /// not read the size of a dead small cell: only the large objects count here.
    pub freed_bytes: u64,
    /// Bytes handed to allocation buffers and LOS cells so far.
    pub allocated_bytes: u64,
    pub committed_bytes: usize,
    /// Small pages, shape pages included.
    pub small_pages: usize,
    /// Small pages in the shape region.
    pub shape_pages: usize,
    pub large_cells: usize,
}

#[repr(C)]
struct Hot {
    barrier: BarrierState,
    _pad: [u8; 7],
    /// TLAB bump pointer (an address; 0 when there is no TLAB).
    cursor: Cell<usize>,
    /// TLAB end. 0 when there is no TLAB, and always 0 in GC-stress mode, so every
    /// allocation takes the slow path.
    limit: Cell<usize>,
    /// Base of the cage = base of the shape region. Never changes. `shape = base + ShapeId`.
    cage_base: usize,
}

/// The GC heap of one isolate.
///
/// `Heap` is neither `Send` nor `Sync`: one thread creates it, allocates from it and collects
/// it, and the conservative scan reads that thread's stack. Methods take `&self`; a call from
/// inside a trace function, root source or weak source panics, except `remove_external_bytes`.
#[repr(C)]
pub struct Heap {
    hot: Hot,
    /// The cage base, with provenance over the whole reservation.
    base: NonNull<u8>,
    /// Bytes of the shape region (0: none). Never changes.
    shape_bytes: usize,
    /// Per kind byte, for `alloc` without a borrow of `inner`: [`NOT_REGISTERED`],
    /// [`DYNAMIC_SIZE`], or the fixed size rounded by `cell_size_for`.
    kind_sizes: [Cell<usize>; 256],
    /// The cage's entry in the thread's list of generational cages (remembered.rs); `None` in
    /// S0. Declared before `inner`, so the entry goes before the cage is unmapped.
    _generational: Option<GenerationalCage>,
    pub(crate) inner: RefCell<Inner>,
    pub(crate) roots: RefCell<Roots>,
    pub(crate) handles: RefCell<Handles>,
    pub(crate) scratch: RefCell<Vec<u64>>,
    pub(crate) scratch_depth: Cell<u32>,
    /// 0: no GC waits for a poll. Else 1 plus the polls since then that could run none
    /// ([`Heap::gc_asked`]).
    gc_asked: Cell<u32>,
    _not_send: PhantomData<*mut ()>,
    external: ExternalBytes,
    /// The kinds whose cells hold raw text from [`Heap::RAW_TEXT_OFFSET`] on ([`Heap::set_raw_text`]),
    /// one bit per kind byte.
    raw_text: Cell<[u64; 4]>,
}

const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(Heap, hot) == 0);
    assert!(offset_of!(Hot, barrier) + BarrierState::THRESHOLD_OFFSET == 0);
    assert!(offset_of!(Hot, cursor) == 8);
    assert!(offset_of!(Hot, limit) == 16);
    assert!(offset_of!(Hot, cage_base) == Heap::CAGE_BASE_OFFSET);
    // Offset 0 of the region (and of every page) is a page header, never a cell, so ShapeId
    // 0 never names a shape.
    assert!(FIRST_CELL_OFFSET > 0);
};

/// The nursery policy's back-off (`Inner::after_gc`, GCPAR3): at most this many probe minor
/// GCs are skipped in a row, so at most this many + 1 major GCs run with no probe between
/// them. It bounds the cost of a program whose young cells start to die: a probe reads the
/// survival again after at most 4 major GCs. (est. 3: measured on splay, which skips 1.)
const MAX_PROBE_SKIPS: u32 = 3;

/// The main TLAB fills its hole with `undefined` in steps ahead of the cursor
/// (`Inner::fill_tlab`, GCPAR3). The first step in a hole has this many bytes: 16 lines, about
/// 100 cells of 40 B. Each step is twice as long as the one before it, up to [`TLAB_FILL_MAX`].
pub(crate) const TLAB_FILL_STEP: usize = 4096;

/// The longest step (LONG-FILL). A hole of a page that no cell uses is 256 KiB, and a program with
/// a few 10 MB of cells fills lines that left the caches long ago: one long run of stores writes
/// them faster than 16 short ones, and the slow path runs less often. (est.: a round of
/// doxbee-promise takes 2% to 6% less time with it on AMD Zen 4 and Zen 5, 0% to 3% less on Zen 3
/// and arm64 servers, and the same time on Intel.) The short first steps are for GC-stress, which
/// takes a new hole for each cell, and for a small heap, which touches no page long before its
/// need.
pub(crate) const TLAB_FILL_MAX: usize = 64 << 10;

/// From this many words on, x86-64 fills with `rep stosq` ([`fill_undefined`]). (est.: its start
/// costs some 10 cycles. With a loop of stores the long steps cost a round of doxbee 1% to 4% on
/// Intel; with this under 1%, and AMD keeps the whole gain.)
#[cfg(all(target_arch = "x86_64", not(miri)))]
const REP_STOS_WORDS: usize = 128;

/// Writes `undefined` to the `words` words at `p`.
///
/// # Safety
///
/// `p` is aligned to 8 and valid for writes of `words` words, and nothing else reads or writes
/// them during the call.
#[inline]
pub(crate) unsafe fn fill_undefined(p: *mut u64, words: usize) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if words >= REP_STOS_WORDS {
        // SAFETY: it writes rcx words at rdi, which the caller vouches for, and changes no other
        // register, no flag and no stack. The direction flag is clear at each `asm!` block.
        unsafe {
            core::arch::asm!(
                "rep stosq",
                inout("rcx") words => _,
                inout("rdi") p => _,
                in("rax") VALUE_UNDEFINED,
                options(nostack, preserves_flags),
            );
        }
        return;
    }
    // SAFETY: the caller vouches for the words; a u64 has no invalid bits.
    unsafe { core::slice::from_raw_parts_mut(p, words) }.fill(VALUE_UNDEFINED);
}

/// Pages swept at most in one [`Heap::trim_idle`] pass so an idle trim with a large unswept queue
/// never delays timers or I/O past `TRIM_ROOM_MS` (50 ms). If more remain and can still push cached
/// pages above the idle threshold, the owner polls between passes and calls `trim_idle` again.
const IDLE_SWEEP_BATCH: usize = 256;

/// The shortest run of free lines that the overflow TLAB takes in a page with old cells (SPARSE-PAGES).
/// Measured against 4 KiB: less page faults with many arrays of doubles, the same pages in a server.
const MEDIUM_RUN: usize = 16 << 10;
/// The pages that one search for such a run sweeps at most: the bound of its time, about 0.2 ms (est.).
/// Each page is swept once per GC cycle anyway, and the search looks at each page once. Measured
/// against 4 in a server: the pages grow 6 to 10 times slower.
const MEDIUM_SWEEPS: u32 = 32;

/// The pages of a heap that never ran a collection, and where its next cells go ([`Heap::alloc_state`]):
/// each space filled its pages one after the other. A cursor is the offset in the last page of its space.
/// The budget counts a page as a whole when the heap takes it, so the page counts give those bytes too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocState {
    pub shape_pages: usize,
    pub shape_cursor: usize,
    pub pages: usize,
    pub cursor: usize,
}

/// Where [`Inner::alloc_in`] placed a cell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// The main TLAB: the cell's words already hold `undefined` (`Inner::fill_tlab`).
    Tlab,
    /// The overflow TLAB of a small page (a cell larger than one line).
    Overflow,
    /// A new large object. `zero`: its pages come from the OS, so every byte is 0.
    Large { zero: bool },
}

/// What the words after word0 of a new cell hold (a cell of the main TLAB: always `undefined`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fill {
    /// `undefined` ([`Heap::alloc`]), but see [`Heap::set_raw_text`].
    Undefined,
    /// Old bytes: the caller writes them ([`Heap::alloc_unfilled`]).
    Caller,
    /// 0 ([`Heap::alloc_zeroed`]).
    Zero,
}

/// `kind_sizes` entry of a kind byte with no registration.
const NOT_REGISTERED: usize = 0;
/// `kind_sizes` entry of a kind with a dynamic size. Not a multiple of 8, so no rounded size
/// equals it.
const DYNAMIC_SIZE: usize = usize::MAX;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    pub(crate) initial_budget: usize,
    pub(crate) gc_stress: u32,
    pub(crate) verify_after_gc: bool,
    pub(crate) zap: bool,
    pub(crate) record_css: bool,
    pub(crate) near_limit: Option<fn(usize, usize) -> usize>,
    /// S1: sticky marks, the barrier logs and minor GCs ([`HeapConfig::generational`]).
    pub(crate) generational: bool,
    pub(crate) stress_major_every: u32,
    /// HUGE-GROUP ([`HeapConfig::huge_pages`]).
    pub(crate) huge_pages: bool,
}

/// Which collection runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GcKind {
    /// S1: mark from the roots and the S1 logs; old cells stay (module doc).
    Minor,
    /// A full GC (S0: every GC).
    Major,
}

/// Where the conservative scan reads.
#[derive(Clone, Copy, Debug)]
enum Scan {
    /// [sp, stack high) of the heap's thread, after the register spill.
    Stack(usize),
    /// Nowhere ([`Heap::collect_roots_only`]).
    Nothing,
    /// A word range given by a test.
    #[cfg(test)]
    Words(usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Swept {
    Free,
    Recyclable,
    Full,
}

/// Clears the mark bits of every small page and large object when dropped. `collect` holds
/// one while it marks and forgets it when marking is done. If a callback panics, the unwind
/// drops it: a cell left marked would not be traced by the next GC, so its children would be
/// freed. (Cells marked so far keep gc_state BLACK, as survivors do.)
///
/// Why a reset and not a poisoned heap: before the guard is forgotten nothing is freed, the
/// work lists are only dropped, and the weak entries cleared so far (only after a full mark)
/// held cells that are unreachable. So clean marks are the whole state to restore. The heap
/// stays usable after a caught panic, and the cost is on the panic path only.
///
/// Generational (sticky marks): the guard sets every mark bit to its VO bit and every large
/// object's mark instead, so every cell counts as old (marked) and none is freed before the
/// next full GC; the remembered lists and cards are emptied only after a mark completes, so
/// they still hold every logged host, and the guard sets those hosts GREY again. A young cell
/// (WHITE) that the mark had not reached becomes BLACK: a marked cell is BLACK, or GREY and
/// listed, so a later store of a new cell into it takes the slow path and is logged (the
/// verifier checks this).
struct UnmarkOnUnwind<'a> {
    mem: &'a Memory,
    sticky: bool,
}

impl Drop for UnmarkOnUnwind<'_> {
    fn drop(&mut self) {
        let mem = self.mem;
        for idx in mem.small_pages() {
            let page = mem.page(idx);
            reset_page_marks(page, self.sticky);
            if self.sticky {
                // Old now: a WHITE cell would take the barrier's fast path (no log).
                for w in 0..BITMAP_WORDS {
                    let mut vo = page.vo_word(w).load(Relaxed);
                    while vo != 0 {
                        let bit = vo.trailing_zeros() as usize;
                        vo &= vo - 1;
                        // SAFETY: a VO bit marks a live cell start of this committed page (no
                        // cell was freed: the unwind happens before the sweep).
                        let c = unsafe {
                            CellPtr::from_raw(mem.ptr(page.addr() + (w * 64 + bit) * 8).cast())
                        };
                        blacken_white(c);
                    }
                }
                // The mark set some listed (GREY) hosts BLACK; the lists stay, so they must
                // be GREY again, or a later store into one would not be logged.
                // SAFETY: no push runs during the unwind of a GC.
                for &off in unsafe { page.header().remembered.offsets() } {
                    // SAFETY: a listed offset is the start of a live cell of this page (no
                    // cell was freed: the unwind happens before the sweep).
                    let c =
                        unsafe { CellPtr::from_raw(mem.ptr(page.addr() + off as usize).cast()) };
                    // SAFETY: as above.
                    unsafe { c.header() }.set_gc_state(gc_state::GREY);
                }
            }
        }
        for idx in mem.large_heads() {
            // SAFETY: chunk `idx` is the committed head of a large object.
            let large = unsafe { Large::from_base(mem.chunk_base(idx)) };
            large.header().mark.store(u8::from(self.sticky), Relaxed);
            if self.sticky {
                // SAFETY: the LOS cell starts there and is live.
                blacken_white(unsafe { CellPtr::from_raw(large.cell_ptr().cast()) });
            }
        }
    }
}

/// Sets a WHITE (young) cell BLACK; a BLACK or GREY cell keeps its state.
fn blacken_white(c: CellPtr) {
    // SAFETY: callers pass a live cell start of this heap.
    let h = unsafe { c.header() };
    if h.gc_state() == gc_state::WHITE {
        h.set_gc_state(gc_state::BLACK);
    }
}

/// Resets the mark bits of one small page when dropped (`sweep_page` holds one), as
/// [`UnmarkOnUnwind`] does, and marks every line used: the sweep had cleared the line marks
/// and set only some again, and an S1 sweep keeps the line marks of a page with no dead cell
/// (`sweep_page_with`), so they must cover every cell until the page's next full sweep.
struct UnmarkPageOnUnwind {
    page: Page,
    sticky: bool,
}

impl Drop for UnmarkPageOnUnwind {
    fn drop(&mut self) {
        reset_page_marks(self.page, self.sticky);
        // SAFETY: the line-mark array lies in the page's committed metadata area.
        unsafe { self.page.line_marks().write_bytes(1, LINES_PER_PAGE) };
    }
}

/// Clears the mark bits of `page`, or (`sticky`) sets them to its VO bits.
fn reset_page_marks(page: Page, sticky: bool) {
    for w in 0..BITMAP_WORDS {
        let m = page.vo_word(w).load(Relaxed) & u64::from(sticky).wrapping_neg();
        page.mark_word(w).store(m, Relaxed);
    }
}

pub(crate) struct Inner {
    /// The concurrent sweep of the last GC, if one runs (S2a part 2). The first field: its
    /// drop ends the job before `mem` unmaps the cage.
    concurrent: ConcurrentSweep,
    pub(crate) mem: Memory,
    pub(crate) kinds: KindTable,
    pub(crate) s: Settings,
    #[cfg(not(miri))]
    stack: ep9_platform::StackBounds,
    /// End of the main TLAB's hole.
    pub(crate) tlab_end: usize,
    /// End of the part of the main TLAB's hole that holds `undefined` (GCPAR3; at most
    /// `tlab_end`). `Hot::limit` mirrors it unless GC-stress is on.
    pub(crate) tlab_filled: usize,
    /// The length of the next fill step in this hole ([`TLAB_FILL_STEP`] to [`TLAB_FILL_MAX`]).
    tlab_step: usize,
    cur_page: Option<usize>,
    cur_line: usize,
    recyclable: Vec<usize>,
    /// SPARSE-PAGES: the first pages of `recyclable` have no run for the overflow TLAB
    /// ([`Inner::medium_run`]).
    medium_seen: usize,
    sweep_queue: Vec<usize>,
    ov_cursor: usize,
    ov_end: usize,
    allocated_since_gc: usize,
    budget: usize,
    stress_count: u32,
    /// The shape hole: bump pointer and end (0 when there is none). Shape cells never use the
    /// main TLAB.
    shape_cursor: usize,
    shape_end: usize,
    shape_page: Option<usize>,
    shape_line: usize,
    shape_recyclable: Vec<usize>,
    shape_sweep_queue: Vec<usize>,
    mark_stack: Vec<CellPtr>,
    weak_slots: Vec<NonNull<Slot>>,
    css_log: Vec<CellPtr>,
    /// The ephemeron fixpoint of the last GC: rounds, and whether it went linear (tests).
    pub(crate) last_ephemeron: (u32, bool),
    pub(crate) stats: GcStats,
    /// S1 policy: the next budget GC is major.
    next_major: bool,
    /// S1 policy: bytes of old cells (the live bytes of the last major GC plus what each
    /// minor GC since then kept of the young cells), and the bound that makes the next
    /// budget GC major.
    old_bytes: usize,
    major_limit: usize,
    /// The bytes of the cells that the policy does not count ([`Heap::never_dies`]) and that no GC has
    /// marked yet. ([`Memory::lasting_bytes`]: of all of them.)
    lasting_young: usize,
    /// S1 policy, SPARSE-MAJOR: the bytes in use at the first minor GC after the last major GC (0: no
    /// minor GC since then).
    used_after_major: usize,
    /// S1 GC-stress: collections so far (every `stress_major_every`th is major).
    stress_gcs: u32,
    /// The nursery policy (`after_gc`): the last minor GC kept at least 3/4 of the young bytes.
    high_survival: bool,
    /// The nursery policy's back-off (GCPAR3): how many probe minor GCs are skipped after a
    /// high-survival probe (0 to [`MAX_PROBE_SKIPS`]; that many + 1 major GCs then run back
    /// to back); and how many skips are left now.
    probe_skips: u32,
    skips_left: u32,
    /// The policy of a job loop (quiet.rs): the GCs of the quiet points and the least budget.
    quiet: QuietPolicy,
    /// GC-stress collections since the last one that used the parallel paths (`u32::MAX`:
    /// none yet; [`crate::parallel::STRESS_PARALLEL_EVERY`]).
    stress_parallel: u32,
    /// Tests: pages the sweeper thread swept for this heap so far, and concurrent sweeps started.
    #[cfg(test)]
    sweeper_pages: u64,
    #[cfg(test)]
    jobs: u64,
    /// V1 runs so far (one before each minor GC with `verify_after_gc` or GC-stress).
    pub(crate) v1_runs: u64,
    /// When a budget GC runs: at a poll of the owner, or at the allocation ([`PollGc`]).
    poll_gc: PollGc,
    /// TURN-GC ([`Heap::end_turn`]): `allocated_since_gc` at the end of the last turn (0 after a GC),
    /// and the bytes of that turn.
    turn_start: usize,
    turn_bytes: usize,
    /// IDLE-TRIM ([`Heap::idle_trim_due`]): `stats.allocated_bytes` at the last GC that trimmed.
    trimmed_at: u64,
    /// IDLE-TRIM: the last `idle_trim_due` returned true. `trim_idle` uses this to avoid falling
    /// back to a full GC when a concurrent sweep settled in the meantime and cleared every trim
    /// reason, while direct callers of `trim_idle` (which never scheduled via `idle_trim_due`)
    /// still force a collection.
    idle_due_seen: bool,
}

/// A part of the TLAB that gets a few cells ([`Heap::room_in_tlab`]). The part with no cell goes back
/// when it is dropped.
pub struct TlabRoom<'h> {
    hot: &'h Hot,
    /// The place of the next cell.
    next: NonNull<u8>,
    page: Page,
    #[cfg(debug_assertions)]
    end: usize,
}

impl TlabRoom<'_> {
    /// The next cell, as [`Heap::alloc_in_tlab`] makes it: every word after word0 holds `undefined`.
    ///
    /// # Safety
    /// As [`Heap::alloc_in_tlab`]; and the cells of this room so far and this one have together at
    /// most the size that the room was asked for.
    #[inline(always)]
    pub unsafe fn cell(&mut self, size: usize, word0: u64) -> CellPtr {
        debug_assert_eq!(cell_size_for(size), Some(size));
        debug_assert_eq!((word0 >> 32) as u8, gc_state::WHITE);
        let p = self.next;
        #[cfg(debug_assertions)]
        debug_assert!(p.addr().get() + size <= self.end, "a cell past its room");
        // SAFETY: `[p, p + size)` lies in the filled part of the current TLAB hole, past each cell
        // (the caller's sizes fit the room), and `page` is the page of the hole.
        unsafe {
            p.cast::<u64>().write(word0);
            self.page.set_vo(p.addr().get());
            self.next = p.add(size);
            CellPtr::from_raw(p.cast())
        }
    }
}

impl Drop for TlabRoom<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        self.hot.cursor.set(self.next.addr().get());
    }
}

impl Heap {
    /// Offset of the barrier threshold byte from the start of the heap (H11 "fixed isolate
    /// offset", plus the heap's offset in the isolate).
    pub const BARRIER_THRESHOLD_OFFSET: usize = 0;
    /// Offset of the TLAB cursor (S1 inline allocation in JIT and AOT code).
    pub const TLAB_CURSOR_OFFSET: usize = 8;
    /// Offset of the TLAB limit.
    pub const TLAB_LIMIT_OFFSET: usize = 16;
    /// Offset of the cage base (a `usize`), which is also the shape-region base: JIT and AOT
    /// slow paths decode a ShapeId as `[heap + CAGE_BASE_OFFSET] + id`.
    pub const CAGE_BASE_OFFSET: usize = 24;
    /// Where the text of a cell of a raw text kind starts ([`Heap::set_raw_text`]).
    pub const RAW_TEXT_OFFSET: usize = 16;

    /// Reserves the cage and creates an empty heap for the current thread.
    pub fn new(config: HeapConfig) -> Result<Heap, HeapError> {
        let mem = Memory::with_shape_space(
            &config.cage,
            config.max_heap_bytes,
            config.shape_space_bytes,
        )?;
        #[cfg(not(miri))]
        let stack = ep9_platform::current_thread_stack_bounds().map_err(HeapError::Stack)?;
        let base = mem.base();
        let base_addr = mem.base_addr();
        let shape_bytes = mem.shape_bytes();
        if config.gc_stress > 0 {
            crate::verify::e2_check_for_gc_stress();
        }
        let s = Settings {
            initial_budget: config.initial_budget.max(PAGE_SIZE),
            gc_stress: config.gc_stress,
            verify_after_gc: config.verify_after_gc,
            zap: config.zap,
            record_css: config.record_conservative_roots,
            near_limit: config.near_limit,
            generational: config.generational,
            huge_pages: config.huge_pages,
            stress_major_every: config.stress_major_every,
        };
        let generational = config
            .generational
            .then(|| GenerationalCage::register(base, mem.size()));
        Ok(Heap {
            hot: Hot {
                barrier: BarrierState::new(if config.generational {
                    threshold::GEN
                } else {
                    threshold::OFF
                }),
                _pad: [0; 7],
                cursor: Cell::new(0),
                limit: Cell::new(0),
                cage_base: base_addr,
            },
            base,
            shape_bytes,
            kind_sizes: [const { Cell::new(NOT_REGISTERED) }; 256],
            _generational: generational,
            inner: RefCell::new(Inner {
                concurrent: ConcurrentSweep(None),
                mem,
                kinds: KindTable::new(),
                s,
                #[cfg(not(miri))]
                stack,
                tlab_end: 0,
                tlab_filled: 0,
                tlab_step: TLAB_FILL_STEP,
                cur_page: None,
                cur_line: FIRST_LINE,
                recyclable: Vec::new(),
                medium_seen: 0,
                sweep_queue: Vec::new(),
                ov_cursor: 0,
                ov_end: 0,
                allocated_since_gc: 0,
                budget: s.initial_budget,
                stress_count: 0,
                shape_cursor: 0,
                shape_end: 0,
                shape_page: None,
                shape_line: FIRST_LINE,
                shape_recyclable: Vec::new(),
                shape_sweep_queue: Vec::new(),
                mark_stack: Vec::new(),
                weak_slots: Vec::new(),
                css_log: Vec::new(),
                last_ephemeron: (0, false),
                stats: GcStats::default(),
                next_major: false,
                old_bytes: 0,
                lasting_young: 0,
                major_limit: s.initial_budget.saturating_mul(2),
                used_after_major: 0,
                stress_gcs: 0,
                high_survival: false,
                probe_skips: 0,
                skips_left: 0,
                quiet: QuietPolicy::new(s.initial_budget),
                stress_parallel: u32::MAX,
                #[cfg(test)]
                sweeper_pages: 0,
                #[cfg(test)]
                jobs: 0,
                v1_runs: 0,
                poll_gc: PollGc::default(),
                turn_start: 0,
                turn_bytes: 0,
                trimmed_at: 0,
                idle_due_seen: false,
            }),
            roots: RefCell::new(Roots::default()),
            handles: RefCell::new(Handles::default()),
            scratch: RefCell::new(Vec::new()),
            scratch_depth: Cell::new(0),
            gc_asked: Cell::new(0),
            _not_send: PhantomData,
            external: ExternalBytes::default(),
            raw_text: Cell::new([0; 4]),
        })
    }

    /// The barrier state that [`Slot::set`] and [`crate::set_shape`] take.
    #[inline(always)]
    pub fn barrier(&self) -> &BarrierState {
        &self.hot.barrier
    }

    /// Registers the trace and size functions of a cell kind. Needed before the first
    /// allocation of that kind. Same as [`Heap::register_kind_in`] with [`Space::Normal`].
    pub fn register_kind(&self, id: KindId, kind: CellKind) -> Result<(), KindError> {
        self.register_kind_in(id, kind, Space::Normal)
    }

    /// Registers a cell kind in `space`. A [`Space::Shape`] kind needs a shape space
    /// ([`KindError::NoShapeSpace`]) and a fixed size of at most 8 KiB, if fixed
    /// ([`KindError::BadSize`]); its cells come only from [`Heap::alloc_shape`].
    pub fn register_kind_in(
        &self,
        id: KindId,
        kind: CellKind,
        space: Space,
    ) -> Result<(), KindError> {
        if space == Space::Shape && self.shape_bytes == 0 {
            return Err(KindError::NoShapeSpace(id));
        }
        self.inner.borrow_mut().kinds.register_in(id, kind, space)?;
        // `alloc` reads only `kind_sizes`. A shape kind keeps NOT_REGISTERED there, so `alloc`
        // never places one and its code stays as it was.
        if space == Space::Normal {
            let size = match kind.size {
                CellSize::Fixed(n) => cell_size_for(n).expect("register checked the fixed size"),
                CellSize::Dynamic(_) | CellSize::Field(_) => DYNAMIC_SIZE,
            };
            self.kind_sizes[id.get() as usize].set(size);
        }
        Ok(())
    }

    /// [`Heap::alloc`] with a result of one word. `None`: no cell, and [`Heap::alloc_error`] has
    /// the reason.
    ///
    /// This is a GC point: it may collect before it returns.
    ///
    /// The interpreter handlers allocate with this ([`Heap::alloc`] is only a wrapper around it). A
    /// handler must give no address of a local to a call: its frame would have to live on, and the
    /// jump to the next handler would be a call that leaves the frame on the native stack. The
    /// `Result` of [`Heap::alloc`] has 16 bytes and would go through the memory of the handler
    /// where this function is not inlined (a build without LTO).
    ///
    /// The code of each allocating handler has a copy of the first part, so look at the
    /// instructions of the handlers when you change it (+0.3% on programs that make closures came
    /// from one more compare).
    #[inline]
    fn alloc_word(&self, kind: KindId, size: usize) -> Option<CellPtr> {
        self.alloc_word_as(kind, size, Fill::Undefined)
    }

    #[inline]
    fn alloc_word_as(&self, kind: KindId, size: usize, fill: Fill) -> Option<CellPtr> {
        let kind_size = self.kind_sizes[kind.get() as usize].get();
        let size = cell_size_for(size)?;
        // Every path below (TLAB, overflow TLAB, LOS) reserves `size` bytes; the sweep uses the
        // kind's size, so they must agree. NOT_REGISTERED is 0, the size of no cell.
        if kind_size != DYNAMIC_SIZE && kind_size != size {
            return None;
        }
        if size <= MAX_SMALL_SIZE {
            let cur = self.hot.cursor.get();
            let end = cur.wrapping_add(size);
            // Without a TLAB both are 0. `cur != 0` tells the compiler that this cell is a `Some`,
            // so a caller tests only the result of `alloc_slow`.
            if cur != 0 && end <= self.hot.limit.get() {
                self.hot.cursor.set(end);
                // SAFETY: [cur, end) lies in the current TLAB hole: committed, inside a small
                // page, holding no cell, and filled with `undefined` (`Inner::alloc_in`).
                return Some(unsafe { self.init_tlab_cell(cur, kind) });
            }
        }
        self.alloc_slow(kind, size, fill)
    }

    /// [`Heap::alloc`] for a caller that writes every word after word0 itself. A cell of more than a line
    /// that does not come from the TLAB is not filled with `undefined` before that, so its bytes are
    /// written one time and not two times. (Debug builds fill it with [`ZAP_WORD`]: the verifier finds
    /// a word that the caller forgot.)
    ///
    /// This is a GC point: it may collect before it returns.
    ///
    /// # Safety
    /// The caller writes every word of the cell after word0 before the next GC point and before it
    /// unwinds, and nothing reads a word before it is written.
    #[inline]
    pub unsafe fn alloc_unfilled(&self, kind: KindId, size: usize) -> Result<CellPtr, AllocError> {
        self.alloc_with(kind, size, Fill::Caller)
    }

    /// [`Heap::alloc`], but every byte after word0 is 0. New pages of the OS are 0 already: they are not
    /// written, so a large cell that nobody uses takes no memory. The kind must hold raw bytes where a
    /// Value may not be 0 (H06).
    ///
    /// This is a GC point: it may collect before it returns.
    pub fn alloc_zeroed(&self, kind: KindId, size: usize) -> Result<CellPtr, AllocError> {
        if size > MAX_SMALL_SIZE {
            return self.alloc_with(kind, size, Fill::Zero);
        }
        let c = self.alloc_with(kind, size, Fill::Caller)?;
        let size = cell_size_for(size).expect("a small size");
        // SAFETY: the new cell has `size` bytes, and nothing else knows it.
        unsafe { c.field::<u8>(8).write_bytes(0, size - 8) };
        Ok(c)
    }

    /// [`Heap::alloc`] with another [`Fill`] for the cells that do not come from the TLAB.
    #[inline]
    fn alloc_with(&self, kind: KindId, size: usize, fill: Fill) -> Result<CellPtr, AllocError> {
        match self.alloc_word_as(kind, size, fill) {
            Some(c) => Ok(c),
            None => Err(self.alloc_error(kind, size)),
        }
    }

    /// Allocates a cell of a [`Space::Shape`] kind in the shape region, as [`Heap::alloc`]
    /// does for other kinds: WHITE, ShapeId 0, every word after word0 `undefined`. Its
    /// [`Heap::shape_id_of`] is never 0. At most 8 KiB ([`AllocError::TooLarge`] above).
    /// When the region or `max_heap_bytes` is full it collects once, sweeps every page that
    /// waits for the lazy sweep (both spaces), calls [`HeapConfig::near_limit`], and then gives
    /// [`AllocError::OutOfMemory`].
    ///
    /// This is a GC point: it may collect before it returns.
    pub fn alloc_shape(&self, kind: KindId, size: usize) -> Result<CellPtr, AllocError> {
        let size = {
            let inner = self.inner.borrow();
            let Some(k) = inner.kinds.get(kind.get()) else {
                return Err(AllocError::UnknownKind(kind));
            };
            if inner.kinds.space(kind.get()) != Space::Shape {
                return Err(AllocError::WrongSpace(kind));
            }
            let Some(size) = cell_size_for(size) else {
                return Err(AllocError::TooLarge);
            };
            if let CellSize::Fixed(n) = k.size
                && cell_size_for(n) != Some(size)
            {
                return Err(AllocError::WrongSize(kind));
            }
            if size > MAX_SMALL_SIZE {
                return Err(AllocError::TooLarge);
            }
            size
        };
        let mut collected = self.collect_if_triggered(size);
        let mut swept = false;
        let mut asked = false;
        loop {
            let placed = self.inner.borrow_mut().alloc_shape_in(size);
            match placed {
                Some(addr) => {
                    // H08-Q1: offset 0 of the region never holds a cell, so id 0 means "none".
                    assert!(addr > self.hot.cage_base, "a shape cell at the cage base");
                    debug_assert!(addr + size <= self.hot.cage_base + self.shape_bytes);
                    // SAFETY: `alloc_shape_in` returned a free, committed part of a shape hole:
                    // a small page of this heap.
                    return Ok(unsafe {
                        self.init_cell(addr, kind, size, Place::Overflow, Fill::Undefined)
                    });
                }
                None if !collected => {
                    self.collect();
                    collected = true;
                }
                None if !swept && self.inner.borrow_mut().sweep_before_out_of_memory() => {
                    swept = true;
                }
                None if !asked && self.near_limit_raised() => {
                    asked = true;
                }
                None => return Err(AllocError::OutOfMemory),
            }
        }
    }

    /// The base address of the cage, which is the base of the shape region.
    #[inline(always)]
    pub fn cage_base(&self) -> usize {
        self.hot.cage_base
    }

    /// [`Heap::cage_base`] with the provenance of the whole reservation.
    #[inline(always)]
    pub(crate) fn cage_ptr(&self) -> NonNull<u8> {
        self.base
    }

    /// The sweeper thread still has a page of this heap: it reads the bitmaps and the cells of its pages.
    #[inline]
    pub(crate) fn sweeper_works(&self) -> bool {
        let inner = self.inner.borrow();
        (inner.concurrent.0.as_ref())
            .is_some_and(|job| !(job.claims.taken() && job.claims.settled()))
    }

    /// Bytes of the shape region; 0 when the heap has no shape space.
    #[inline(always)]
    pub fn shape_space_bytes(&self) -> usize {
        self.shape_bytes
    }

    /// The ShapeId of a shape cell: its offset from the cage base. Never 0. Outside Miri it
    /// equals the low 32 bits of the address (the cage is 4 GiB-aligned).
    #[inline(always)]
    pub fn shape_id_of(&self, shape: CellPtr) -> ShapeId {
        let off = shape.addr().wrapping_sub(self.hot.cage_base);
        debug_assert!(
            off != 0 && off < self.shape_bytes,
            "{shape:?} is not in the shape region"
        );
        ShapeId::new(off as u32)
    }

    /// The shape cell that `id` names: `cage base + id`.
    ///
    /// # Safety
    /// `id` names a live shape cell of this heap: it was read from the word0 of a live cell
    /// (the GC keeps that shape alive), or it is the [`Heap::shape_id_of`] of a live shape.
    #[inline(always)]
    pub unsafe fn shape_cell(&self, id: ShapeId) -> CellPtr {
        let off = id.get() as usize;
        debug_assert!(
            off != 0 && off < self.shape_bytes,
            "ShapeId {off:#x} is outside the shape region"
        );
        // SAFETY: the region lies inside the reservation, so the offset stays in bounds of the
        // provenance of `base`; a live shape cell starts there (caller contract).
        unsafe { CellPtr::from_raw(self.base.add(off).cast()) }
    }

    #[cold]
    #[inline(never)]
    fn alloc_slow(&self, kind: KindId, size: usize, fill: Fill) -> Option<CellPtr> {
        // A small cell that fits the TLAB hole past its filled part needs only the next fill
        // step (GCPAR3), and no GC trigger: the budget counted the whole hole when the TLAB
        // took it, so the GCs run where they ran before the step fill. GC stress counts every
        // allocation, so it skips this.
        if size <= MAX_SMALL_SIZE {
            let mut inner = self.inner.borrow_mut();
            if inner.s.gc_stress == 0
                && let Some(addr) = inner.alloc_in_tlab(&self.hot, size)
            {
                drop(inner);
                // SAFETY: `alloc_in_tlab` returned free, committed memory of the main TLAB
                // for a cell of `size`, already filled with `undefined`.
                return Some(unsafe { self.init_tlab_cell(addr, kind) });
            }
        }
        let mut collected = self.collect_if_triggered(size);
        let mut swept = false;
        let mut asked = false;
        loop {
            let placed = self.inner.borrow_mut().alloc_in(&self.hot, size, fill);
            match placed {
                Some((addr, Place::Tlab)) => {
                    // SAFETY: `alloc_in` returned free, committed memory of the main TLAB for
                    // a cell of `size`, already filled with `undefined`.
                    return Some(unsafe { self.init_tlab_cell(addr, kind) });
                }
                Some((addr, place)) => {
                    // SAFETY: `alloc_in` returned free, committed memory of this heap for a
                    // cell of `size`: the overflow TLAB of a small page, or a new LOS cell area.
                    return Some(unsafe { self.init_cell(addr, kind, size, place, fill) });
                }
                None if !collected => {
                    self.collect();
                    collected = true;
                }
                None if !swept && self.inner.borrow_mut().sweep_before_out_of_memory() => {
                    swept = true;
                }
                None if !asked && self.near_limit_raised() => {
                    asked = true;
                }
                None => return None,
            }
        }
    }

    /// The GC that an allocation of `size` bytes triggers (GC-stress, the budget), if any.
    /// True if it was a full (major) GC: the out-of-memory path then needs no second one.
    /// With polls ([`Heap::set_gc_at_polls`]) most budget GCs do not run here: they wait for the
    /// next poll ([`Inner::waits_for_poll`]).
    fn collect_if_triggered(&self, size: usize) -> bool {
        let trigger = {
            let mut inner = self.inner.borrow_mut();
            let trigger = inner.gc_trigger(size);
            if trigger.is_some() && inner.waits_for_poll(size) {
                self.gc_asked.set(self.gc_asked.get().max(1));
                return false;
            }
            trigger
        };
        match trigger {
            Some(kind) => {
                self.collect_kind(GcReq::auto(kind));
                kind == GcKind::Major
            }
            None => false,
        }
    }

    /// The last step before an allocation gives [`AllocError::OutOfMemory`]: calls
    /// [`HeapConfig::near_limit`] (if set) with the committed bytes and the limit, and raises
    /// the limit to its result if that is higher. True if it raised the limit (the caller then
    /// retries once). No borrow of the heap is held during the call.
    #[cold]
    #[inline(never)]
    fn near_limit_raised(&self) -> bool {
        let (callback, committed, limit) = {
            let inner = self.inner.borrow();
            (
                inner.s.near_limit,
                inner.mem.committed_bytes(),
                inner.mem.max_committed(),
            )
        };
        let Some(callback) = callback else {
            return false;
        };
        let new_limit = callback(committed, limit);
        if new_limit <= limit {
            return false;
        }
        self.inner.borrow_mut().mem.set_max_committed(new_limit);
        true
    }

    /// The commit limit: [`HeapConfig::max_heap_bytes`], or the value a
    /// [`HeapConfig::near_limit`] callback raised it to.
    pub fn max_heap_bytes(&self) -> usize {
        self.inner.borrow().mem.max_committed()
    }

    /// Writes word0 and sets the VO bit of a cell in the main TLAB. The other words already
    /// hold `undefined`: `Inner::alloc_in` fills the TLAB hole ahead of the cursor (GCPAR3).
    ///
    /// # Safety
    /// `addr` is the start of a cell in the main TLAB hole: committed memory of a small page
    /// that holds no cell, and every word of the cell holds `undefined`.
    #[inline(always)]
    unsafe fn init_tlab_cell(&self, addr: usize, kind: KindId) -> CellPtr {
        // SAFETY: `addr` is inside the reservation (caller contract), so the offset is in
        // bounds of the provenance of `base`.
        let p = unsafe { self.base.add(addr - self.hot.cage_base) };
        // SAFETY: the caller guarantees an unused, committed, 8-aligned cell. No reference to
        // it exists yet; the GC reads it only after the VO bit is set below.
        unsafe {
            p.cast::<Word0>()
                .write(Word0::new(ShapeId::new(0), gc_state::WHITE, kind.get(), 0));
        }
        // SAFETY: a TLAB cell lies in a committed small page; its base is the address masked
        // to 256 KiB, inside the reservation.
        let page =
            unsafe { Page::from_base(self.base.add((addr & PAGE_MASK) - self.hot.cage_base)) };
        page.set_vo(addr);
        // SAFETY: a new cell of this heap starts at `p`.
        unsafe { CellPtr::from_raw(p.cast()) }
    }

    /// [`Heap::alloc`] of a small cell whose whole word0 the caller knows, from the TLAB only: no
    /// GC, no call. `None` when the TLAB has no room for `size` bytes (nothing changed); then
    /// [`Heap::alloc`] is the way. Every word after word0 holds `undefined`.
    ///
    /// # Safety
    /// `size` is a cell size (a multiple of the granule, not below the smallest cell) and `word0` is
    /// the [`Word0::pack`] of a registered kind of the normal space, whose size function gives `size`
    /// for a cell with these flags and `undefined` in every other word; the gc_state is WHITE; the
    /// ShapeId names a live shape of that kind.
    #[inline(always)]
    pub unsafe fn alloc_in_tlab(&self, size: usize, word0: u64) -> Option<CellPtr> {
        debug_assert_eq!(cell_size_for(size), Some(size));
        debug_assert_eq!((word0 >> 32) as u8, gc_state::WHITE);
        let cur = self.hot.cursor.get();
        let end = cur.wrapping_add(size);
        if end > self.hot.limit.get() {
            return None;
        }
        self.hot.cursor.set(end);
        // SAFETY: `[cur, end)` lies in the current TLAB hole, as in `alloc` (the caller's size is at
        // most a small cell, so `end` does not wrap); `init_tlab_cell` has the reasons for the rest.
        unsafe {
            let p = self.base.add(cur - self.hot.cage_base);
            p.cast::<u64>().write(word0);
            Page::from_base(self.base.add((cur & PAGE_MASK) - self.hot.cage_base)).set_vo(cur);
            Some(CellPtr::from_raw(p.cast()))
        }
    }

    /// Room for a few cells of together at most `size` bytes (a small cell size), next to each other in
    /// the TLAB: one test of the limit and one page for all of them. No GC. `None` when the hole of
    /// the TLAB has no such room, and always under GC stress; then [`Heap::alloc`] is the way.
    ///
    /// # Safety
    /// This heap makes no other cell and runs no GC until the room is dropped.
    #[inline(always)]
    pub unsafe fn room_in_tlab(&self, size: usize) -> Option<TlabRoom<'_>> {
        debug_assert!(size <= MAX_SMALL_SIZE);
        let cur = self.hot.cursor.get();
        if cur.wrapping_add(size) > self.hot.limit.get() && !self.fill_room(size) {
            return None;
        }
        // SAFETY: `cur` is an address in the current TLAB hole, in a committed small page of the
        // reservation; the base of that page is the address masked to 256 KiB.
        let (next, page) = unsafe {
            (
                self.base.add(cur - self.hot.cage_base),
                Page::from_base(self.base.add((cur & PAGE_MASK) - self.hot.cage_base)),
            )
        };
        Some(TlabRoom {
            hot: &self.hot,
            next,
            page,
            #[cfg(debug_assertions)]
            end: cur + size,
        })
    }

    /// Fills the next step of the TLAB's hole, if the hole has `size` more bytes. As the first part of
    /// [`Heap::alloc_slow`]: the budget counted the whole hole, so there is no GC trigger here.
    #[cold]
    #[inline(never)]
    fn fill_room(&self, size: usize) -> bool {
        let mut inner = self.inner.borrow_mut();
        let cur = self.hot.cursor.get();
        if inner.s.gc_stress > 0 || cur == 0 || cur + size > inner.tlab_end {
            return false;
        }
        inner.fill_tlab(cur + size);
        inner.sync_limit(&self.hot);
        true
    }

    /// Says that the cells of `kind` hold raw text (or other raw words) from [`Heap::RAW_TEXT_OFFSET`] on,
    /// and that its trace function visits nothing. A new cell of the kind that does not come from the TLAB
    /// then has a text that is not written (STR-FILL): the words between the first 16 bytes and the last
    /// word hold 0 or what a freed cell left there. The last word holds `undefined`, so the bytes after the
    /// text are defined. The TLAB stays filled.
    ///
    /// Nobody sees the unwritten text if the caller of [`Heap::alloc`] writes all of it before
    /// the next GC point and before it hands out the cell. The GC never reads it: the kind traces
    /// nothing, its size comes from the first 16 bytes, and a sweep only frees it.
    pub fn set_raw_text(&self, kind: KindId) {
        let mut bits = self.raw_text.get();
        bits[usize::from(kind.get() / 64)] |= 1 << (kind.get() % 64);
        self.raw_text.set(bits);
    }

    /// Writes word0, fills the other words as `fill` says ([`Fill::Undefined`]: but not the text of a
    /// cell of a raw text kind, [`Heap::set_raw_text`]), and sets the VO bit.
    ///
    /// # Safety
    /// `[addr, addr + size)` is committed memory of this heap that holds no cell: a hole of a small page,
    /// or the cell area of a new large object, as `place` says.
    #[inline(always)]
    unsafe fn init_cell(
        &self,
        addr: usize,
        kind: KindId,
        size: usize,
        place: Place,
        fill: Fill,
    ) -> CellPtr {
        // SAFETY: `addr` is inside the reservation (caller contract), so the offset is in
        // bounds of the provenance of `base`.
        let p = unsafe { self.base.add(addr - self.hot.cage_base) };
        let w = p.cast::<u64>();
        let words = size / 8;
        // SAFETY: the caller guarantees `size` bytes of unused, committed, 8-aligned memory.
        // No reference to it exists yet; the GC reads it only after the VO bit is set below.
        unsafe {
            w.cast::<Word0>()
                .write(Word0::new(ShapeId::new(0), gc_state::WHITE, kind.get(), 0));
            match fill {
                Fill::Undefined => {
                    let raw = words > 3
                        && self.raw_text.get()[usize::from(kind.get() / 64)] >> (kind.get() % 64)
                            & 1
                            != 0;
                    if raw {
                        w.add(1).write(VALUE_UNDEFINED);
                        w.add(words - 1).write(VALUE_UNDEFINED);
                    } else {
                        for i in 1..words {
                            w.add(i).write(VALUE_UNDEFINED);
                        }
                    }
                }
                Fill::Caller => {
                    if cfg!(debug_assertions) {
                        for i in 1..words {
                            w.add(i).write(ZAP_WORD);
                        }
                    }
                }
                Fill::Zero => {
                    if place != (Place::Large { zero: true }) {
                        w.add(1).write_bytes(0, words - 1);
                    }
                }
            }
        }
        if place == Place::Overflow {
            // SAFETY: a small cell lies in a committed small page; its base is the address
            // masked to 256 KiB, inside the reservation.
            let page =
                unsafe { Page::from_base(self.base.add((addr & PAGE_MASK) - self.hot.cage_base)) };
            page.set_vo(addr);
        }
        // SAFETY: a new cell of this heap starts at `p`.
        unsafe { CellPtr::from_raw(p.cast()) }
    }

    /// A full stop-the-world collection (a major GC of a generational heap). It spills the
    /// callee-saved registers and scans this thread's stack conservatively, so every cell
    /// that a Rust local holds stays alive.
    pub fn collect(&self) {
        self.collect_kind(GcReq::TRIM_MAJOR);
    }

    /// [`Heap::collect`] with no scan of the stack: only the precise roots keep a cell alive, so the
    /// same heap gives the same live cells in each process. For the writer of an image (image.rs): an
    /// old word on the stack must not bring a dead cell into it.
    ///
    /// # Safety
    /// No frame of this thread uses a cell of this heap after the call that no precise root reaches.
    pub unsafe fn collect_roots_only(&self) {
        self.gc_asked.set(0);
        self.collect_phased(Scan::Nothing, GcReq::TRIM_MAJOR);
    }

    /// A minor GC of a generational heap ([`HeapConfig::generational`]; module doc): it frees
    /// only young cells that nothing reaches, and the young cells it keeps become old. A
    /// heap that is not generational runs a full collection instead.
    pub fn collect_minor(&self) {
        self.collect_kind(GcReq::TRIM_MINOR);
    }

    /// A quiet point (QUIET-GC, quiet.rs): the caller is between two jobs and says that little
    /// is alive now (the VM: one job is queued). Runs the GC that the budget would run soon, here,
    /// where it marks the least. Most calls find no GC due and cost a few loads. A heap that is not
    /// generational, or under GC-stress, does nothing.
    ///
    /// This is a GC point: it may collect before it returns.
    pub fn quiet_point(&self) {
        let due = self.inner.borrow_mut().quiet_due();
        if let Some(kind) = due {
            self.collect_kind(GcReq::quiet(kind));
        }
    }

    fn collect_kind(&self, req: GcReq) {
        // Every GC answers a request that waits for a poll.
        self.gc_asked.set(0);
        #[cfg(not(miri))]
        ep9_platform::with_spilled_registers(|regs| self.collect_at(regs.sp(), req));
        #[cfg(miri)]
        self.collect_phased(Scan::Stack(0), req);
        // The free blocks that no job of the process took since the GC before go back to the system. So they
        // are not there beside a heap that grows.
        ep9_mem::trim_unused();
    }

    #[cfg_attr(miri, allow(dead_code))]
    #[inline(never)]
    fn collect_at(&self, sp: usize, req: GcReq) {
        self.collect_phased(Scan::Stack(sp), req);
    }

    /// A collection whose conservative scan reads `words` instead of the stack (tests only:
    /// deterministic CSS cases).
    #[cfg(test)]
    pub(crate) fn collect_with_words(&self, words: &[usize]) {
        let lo = words.as_ptr().addr();
        self.collect_phased(Scan::Words(lo, lo + words.len() * 8), GcReq::TRIM_MAJOR);
    }

    /// [`Heap::collect_with_words`] as the budget runs a GC: it trims nothing (tests only).
    #[cfg(test)]
    pub(crate) fn collect_auto_with_words(&self, minor: bool, words: &[usize]) {
        let lo = words.as_ptr().addr();
        let kind = if minor { GcKind::Minor } else { GcKind::Major };
        self.collect_phased(Scan::Words(lo, lo + words.len() * 8), GcReq::auto(kind));
    }

    /// [`Heap::collect_with_words`] as a minor GC (tests only).
    #[cfg(test)]
    pub(crate) fn collect_minor_with_words(&self, words: &[usize]) {
        let lo = words.as_ptr().addr();
        self.collect_phased(Scan::Words(lo, lo + words.len() * 8), GcReq::TRIM_MINOR);
    }

    fn collect_scanning(&self, scan: Scan, req: GcReq, clock: &mut crate::phase::Clock) {
        let (verify, mark_errors, pushed, large_kept, old_before) = {
            let mut inner_ref = self.inner.borrow_mut();
            let inner = &mut *inner_ref;
            let mut roots = self.roots.borrow_mut();
            let mut handles = self.handles.borrow_mut();
            let scratch = self.scratch.borrow();

            // Retire the TLABs: the VO bits already cover every bump-allocated cell. Their
            // unused tails go back to free lines (an S1 sweep may keep the line marks).
            inner.unmark_tail(self.hot.cursor.get(), inner.tlab_end);
            inner.unmark_tail(inner.ov_cursor, inner.ov_end);
            inner.unmark_tail(inner.shape_cursor, inner.shape_end);
            self.hot.cursor.set(0);
            self.hot.limit.set(0);
            inner.tlab_end = 0;
            inner.tlab_filled = 0;
            inner.cur_page = None;
            inner.ov_cursor = 0;
            inner.ov_end = 0;
            inner.shape_cursor = 0;
            inner.shape_end = 0;
            inner.shape_page = None;
            // Mark bits and VO bits must be exact before marking.
            inner.finish_sweeping();

            // With `verify_after_gc`, the mark checks what it visits (the verify then needs no
            // second trace; verify.rs).
            let verify = inner.s.verify_after_gc;
            let sticky = inner.s.generational;
            let minor = sticky && req.kind == GcKind::Minor;
            // GC-stress: the first GC, then a major GC at most every STRESS_PARALLEL_EVERY GCs,
            // use the parallel mark and the concurrent sweep with low thresholds (parallel.rs;
            // route GCPAR-STRESS), so GC-stress runs reach them.
            let stress_parallel = inner.s.gc_stress > 0 && {
                let since = inner.stress_parallel.saturating_add(1);
                let pick = since == u32::MAX
                    || (!minor && since >= crate::parallel::STRESS_PARALLEL_EVERY - 1);
                inner.stress_parallel = if pick { 0 } else { since };
                pick
            };
            let _stress = crate::parallel::StressParallel::new(stress_parallel);
            // V1 (H11, 03-gc §7): a minor GC keeps the old cells' marks, so its mark does not
            // trace them. Before the mark, V1 checks them (no old cell outside the S1 logs
            // holds a young cell) and counts them (the sweeps then keep the old cells and the
            // cells pushed). It runs with the verify, and under GC-stress without it. An
            // error panics here, before anything changes: the minor GC would free the young
            // cell that the unlogged old host still holds.
            let old_before = if minor && (verify || inner.s.gc_stress > 0) {
                let mut v1_errors = Vec::new();
                let old = crate::verify::check_old_cells(inner, &mut v1_errors);
                inner.v1_runs += 1;
                if !v1_errors.is_empty() {
                    let e = crate::verify::VerifyError { errors: v1_errors };
                    panic!("heap verifier failed before a minor GC (V1): {e}");
                }
                verify.then_some(old)
            } else {
                None
            };
            inner.recyclable.clear();
            inner.medium_seen = 0;
            inner.shape_recyclable.clear();

            // From here until the weak sources are done, a root source, trace, size or weak
            // function may panic. The unwind then drops this guard, which clears every mark
            // bit, so the next GC starts from clean marks. Nothing is freed before the guard
            // is forgotten.
            if sticky && !minor {
                // A full GC: the sticky marks of the last one must not hide a cell from
                // this mark (verify.rs counts pushed against kept).
                inner.clear_marks();
            }
            let unmark = UnmarkOnUnwind {
                mem: &inner.mem,
                sticky,
            };
            let mut log = core::mem::take(&mut inner.css_log);
            log.clear();
            let record = inner.s.record_css;
            let stack = core::mem::take(&mut inner.mark_stack);
            let weak = core::mem::take(&mut inner.weak_slots);
            let mut t = if verify {
                Tracer::new_checked(&inner.mem, &inner.kinds, stack, weak)
            } else {
                Tracer::new(&inner.mem, &inner.kinds, Mode::Mark, stack, weak)
            };
            t.minor_gc = minor;
            clock.enter(crate::phase::GcPhase::Roots);
            let stack_words = match scan {
                #[cfg(not(miri))]
                Scan::Stack(sp) => {
                    assert!(
                        inner.stack.contains(sp),
                        "collect() on a thread other than the heap's"
                    );
                    // SAFETY: `sp` comes from the spill trampoline on this thread, so
                    // [sp, stack high) is the live, readable part of this thread's stack.
                    unsafe {
                        crate::css::scan_range(
                            &mut t,
                            sp,
                            inner.stack.high,
                            record.then_some(&mut log),
                        )
                    }
                }
                #[cfg(miri)]
                Scan::Stack(_) => {
                    let _ = record;
                    0
                }
                Scan::Nothing => 0,
                #[cfg(all(test, not(miri)))]
                Scan::Words(lo, hi) => {
                    // SAFETY: [lo, hi) is the test's word slice: aligned and readable.
                    unsafe { crate::css::scan_range(&mut t, lo, hi, record.then_some(&mut log)) }
                }
                #[cfg(all(test, miri))]
                Scan::Words(..) => 0,
            };
            let css_roots = t.pending();

            handles.visit_strong(&mut t);
            t.context = crate::trace::Context::Root("scratch roots");
            for &b in scratch.iter() {
                t.visit_bits(b);
            }
            roots.visit_strong(&mut t, false);
            if minor {
                // The S1 logs, before they are emptied: the old hosts that may hold young cells.
                trace_s1_logs(&inner.mem, &mut t);
            }
            clock.enter(crate::phase::GcPhase::Mark);
            t.drain_to_fixpoint();
            clock.enter(crate::phase::GcPhase::Weak);
            let mut weak_cleared = t.clear_weak_slots();
            let marked_cells = t.marked_cells;
            let marked_bytes = t.marked_bytes;
            let promoted_bytes = marked_bytes - t.retraced_bytes;
            let pushed = t.pushed_cells;
            inner.last_ephemeron = (t.ephemeron_rounds, t.ephemeron_linear);
            let mark_errors = core::mem::take(&mut t.errors);
            let (stack, weak) = t.into_lists();
            inner.mark_stack = stack;
            inner.weak_slots = weak;
            inner.css_log = log;

            let mut w = if verify {
                WeakVisitor::new_checked(&inner.mem, mark_errors)
            } else {
                WeakVisitor::new(&inner.mem)
            };
            handles.clear_dead(&mut w);
            roots.visit_weak(&mut w);
            weak_cleared += w.cleared;
            let mark_errors = w.errors;
            core::mem::forget(unmark);
            if sticky {
                // Every host the logs name was traced by this mark: a full mark traces every
                // live cell, a minor one traced the logs (trace_s1_logs). A dead host is
                // dead (a full mark only: old cells never die in a minor GC).
                inner.empty_s1_logs();
            }
            clock.enter(crate::phase::GcPhase::Sweep);
            let large_kept = inner.sweep_large();
            let (mut shape_pages, mut pages): (Vec<usize>, Vec<usize>) = inner
                .mem
                .small_pages()
                .partition(|&i| inner.mem.is_shape_chunk(i));
            // The sweeper thread sweeps them while the mutator runs (S2a part 2), or the
            // allocations sweep them lazily.
            if !inner.start_concurrent_sweep(&pages, &shape_pages, verify, stress_parallel) {
                pages.reverse(); // pop() takes low pages first
                shape_pages.reverse();
                inner.sweep_queue = pages;
                inner.shape_sweep_queue = shape_pages;
            }
            let cache_budget = inner.after_gc(&req, minor, marked_bytes, promoted_bytes);
            inner.update_page_cache(req.trim, cache_budget);
            inner.allocated_since_gc = 0;
            inner.turn_start = 0;
            inner.idle_due_seen = false;
            if req.trim {
                inner.trimmed_at = inner.stats.allocated_bytes;
            }
            let st = &mut inner.stats;
            st.collections += 1;
            st.minor_collections += u64::from(minor);
            st.quiet_collections += u64::from(req.quiet);
            st.last_minor = minor;
            st.last_marked_cells = marked_cells;
            st.last_marked_bytes = marked_bytes;
            st.last_conservative_roots = css_roots;
            st.last_stack_words = stack_words;
            st.last_weak_cleared = weak_cleared;
            (verify, mark_errors, pushed, large_kept, old_before)
        };
        if verify
            && let Err(e) = self.verify_after_collect(mark_errors, pushed, large_kept, old_before)
        {
            panic!("heap verifier failed after GC: {e}");
        }
    }

    /// The pages of this heap and the places of its next cells, for an image of it (image.rs). `None` if
    /// they are not so simple: after a collection, or with a large object, a cell in the overflow TLAB, or
    /// no cell in one of the spaces.
    pub fn alloc_state(&self) -> Option<AllocState> {
        let inner = self.inner.borrow();
        let first = inner.mem.shape_bytes() / PAGE_SIZE;
        let (shape_page, page) = (inner.shape_page?, inner.cur_page?);
        let (shape_pages, pages) = (shape_page + 1, page + 1 - first);
        let simple = inner.stats.collections == 0
            && inner.ov_cursor == 0
            && inner.mem.large_heads().next().is_none()
            && inner.allocated_since_gc == (shape_pages + pages) * PAGE_CELL_BYTES
            && inner.shape_cursor != 0
            && self.hot.cursor.get() != 0;
        simple.then(|| AllocState {
            shape_pages,
            shape_cursor: inner.shape_cursor - inner.mem.chunk_base(shape_page).addr().get(),
            pages,
            cursor: self.hot.cursor.get() - inner.mem.chunk_base(page).addr().get(),
        })
    }

    /// Takes the pages of `image` in this new heap (image.rs, which checked it) and puts the next cells
    /// behind them. `fill` writes the cells of a page at its base and returns the words of the VO bitmap
    /// from [`FIRST_BITMAP_WORD`] on.
    pub(crate) fn with_new_pages<'a, B: Iterator<Item = u64>>(
        &self,
        image: &CellImage<'a>,
        mut fill: impl FnMut(&ImagePage<'a>, NonNull<u8>) -> B,
    ) -> Result<(), &'static str> {
        const NO_MEMORY: &str = "no memory for a page";
        let mut inner = self.inner.borrow_mut();
        let state = &image.state;
        let mut adopt = |inner: &mut Inner, idx: usize, from: &ImagePage<'a>| {
            let page = inner.mem.page(idx);
            for (w, starts) in fill(from, inner.mem.chunk_base(idx)).enumerate() {
                page.vo_word(FIRST_BITMAP_WORD + w).store(starts, Relaxed);
            }
            // The page is one run, as for a program that filled it.
            let mut line = FIRST_LINE;
            let run = next_free_run(page, &mut line).expect("a new page has free lines");
            inner.note_allocated(run.1 - run.0);
            (line, page.addr(), run.1)
        };
        // The bytes of a page that are written now come from the OS in one call, not by a fault for each
        // 4 KiB (half of the time of an adoption on Linux).
        let written = |p: &ImagePage<'_>| FIRST_CELL_OFFSET + p.cells.len();
        for (i, from) in image.shape_pages.iter().enumerate() {
            let idx = inner.mem.alloc_shape_page().ok_or(NO_MEMORY)?;
            assert_eq!(idx, i, "the shape pages of a new heap come in order");
            inner.mem.populate(idx, written(from));
            inner.mem.page(idx).init(idx as u32);
            let (line, base, end) = adopt(&mut inner, idx, from);
            inner.shape_page = Some(idx);
            inner.shape_line = line;
            inner.shape_cursor = base + state.shape_cursor;
            inner.shape_end = end;
        }
        let first = inner.mem.shape_bytes() / PAGE_SIZE;
        for (i, from) in image.pages.iter().enumerate() {
            let idx = inner.fresh_page().ok_or(NO_MEMORY)?;
            assert_eq!(idx, first + i, "the pages of a new heap come in order");
            inner.mem.populate(idx, written(from));
            let (line, base, end) = adopt(&mut inner, idx, from);
            inner.cur_page = Some(idx);
            inner.cur_line = line;
            // Nothing behind the cursor is filled yet: the next cell fills the first step.
            inner.tlab_filled = base + state.cursor;
            inner.tlab_end = end;
            inner.tlab_step = TLAB_FILL_STEP;
            self.hot.cursor.set(base + state.cursor);
        }
        inner.sync_limit(&self.hot);
        Ok(())
    }

    /// Sweeps every page that the lazy sweep has not reached yet. After this, VO bits match
    /// the live cells exactly.
    pub fn finish_sweeping(&self) {
        self.inner.borrow_mut().finish_sweeping();
    }

    /// Turns GC-stress on (`n` > 0: collect before every nth allocation) or off (0). Turning
    /// it on also turns on the process-wide E2 check ([`crate::E2_CHECK_UNDER_GC_STRESS`]).
    pub fn set_gc_stress(&self, n: u32) {
        if n > 0 {
            crate::verify::e2_check_for_gc_stress();
        }
        let mut inner = self.inner.borrow_mut();
        inner.s.gc_stress = n;
        inner.stress_count = 0;
        inner.sync_limit(&self.hot);
    }

    pub fn set_verify_after_gc(&self, on: bool) {
        self.inner.borrow_mut().s.verify_after_gc = on;
    }
    /// A copy. Its padding is not zeroed: held across a GC, it may keep a dead cell one GC longer (css.rs).
    pub fn stats(&self) -> GcStats {
        let inner = self.inner.borrow();
        let mut s = inner.stats.clone();
        if let Some(job) = &inner.concurrent.0 {
            let (cells, bytes) = job.freed_so_far();
            s.freed_cells += cells;
            s.freed_bytes += bytes;
        }
        s.committed_bytes = inner.mem.committed_bytes();
        s.small_pages = inner.mem.small_pages().count();
        s.shape_pages = inner
            .mem
            .small_pages()
            .filter(|&i| inner.mem.is_shape_chunk(i))
            .count();
        s.large_cells = inner.mem.large_heads().count();
        s
    }

    /// The most bytes the heap can have: its commit limit, or its part of the cage if that is smaller.
    pub fn most_bytes(&self) -> usize {
        let inner = self.inner.borrow();
        inner.mem.max_committed().min(inner.mem.size())
    }

    /// The bytes of the cells that the last GC left and of what was handed out since then: an upper bound of the
    /// live bytes.
    pub fn used_bytes(&self) -> usize {
        let inner = self.inner.borrow();
        let used = inner.old_bytes.saturating_add(inner.allocated_since_gc);
        used.min(inner.mem.committed_bytes())
    }

    /// The committed bytes, and those of them in small pages: [`Heap::stats`] without its walk over the pages.
    pub fn committed_and_small_bytes(&self) -> (usize, usize) {
        let inner = self.inner.borrow();
        (inner.mem.committed_bytes(), inner.mem.small_bytes())
    }

    /// [`GcStats::allocated_bytes`] alone: a load, where [`Heap::stats`] walks the pages.
    pub fn allocated_bytes(&self) -> u64 {
        self.inner.borrow().stats.allocated_bytes
    }

    /// The major collections so far ([`GcStats`]): 2 loads. Only these end a weak reference.
    pub fn major_collections(&self) -> u64 {
        let s = &self.inner.borrow().stats;
        s.collections - s.minor_collections
    }

    /// Cells that the last conservative scan marked first (only with
    /// [`HeapConfig::record_conservative_roots`]).
    pub fn last_conservative_roots(&self) -> Vec<CellPtr> {
        self.inner.borrow().css_log.clone()
    }

    /// True if a live cell starts exactly at `addr`. Finishes the lazy sweep first.
    pub fn is_cell(&self, addr: usize) -> bool {
        let mut inner = self.inner.borrow_mut();
        inner.finish_sweeping();
        crate::trace::cell_start(&inner.mem, addr).is_some()
    }

    /// The live cell that contains `addr` (interior pointers too), as the conservative scan
    /// finds it. Finishes the lazy sweep first.
    pub fn find_cell(&self, addr: usize) -> Option<CellPtr> {
        let mut inner = self.inner.borrow_mut();
        inner.finish_sweeping();
        find_cell(&inner.mem, &inner.kinds, addr)
    }

    /// Allocated size of a cell.
    ///
    /// # Safety
    /// `cell` is a live cell of this heap.
    pub unsafe fn cell_size(&self, cell: CellPtr) -> usize {
        self.inner
            .borrow()
            .kinds
            .cell_size(cell)
            .expect("cell has an unregistered kind")
    }

    /// True if `addr` is inside this heap's reservation (the in-cage test).
    pub fn contains(&self, addr: usize) -> bool {
        self.inner.borrow().mem.contains(addr)
    }

    // ---- roots ----

    /// A strong handle (`Global<T>` storage).
    pub fn new_global(&self, v: Value) -> GlobalHandle {
        self.handles.borrow_mut().new_global(v)
    }

    pub fn global(&self, h: GlobalHandle) -> Value {
        self.handles.borrow().global(h)
    }

    /// Stores into a handle. No barrier: handles are roots (E3).
    pub fn set_global(&self, h: GlobalHandle, v: Value) {
        self.handles.borrow_mut().set_global(h, v);
    }

    pub fn drop_global(&self, h: GlobalHandle) {
        self.handles.borrow_mut().release(h.0, false);
    }

    /// A weak handle. It reads `None` after a GC in which its cell died.
    pub fn new_weak(&self, v: Value) -> WeakHandle {
        self.handles.borrow_mut().new_weak(v)
    }

    pub fn weak(&self, h: WeakHandle) -> Option<Value> {
        self.handles.borrow().weak(h)
    }

    pub fn drop_weak(&self, h: WeakHandle) {
        self.handles.borrow_mut().release(h.0, true);
    }

    /// Live handles (strong and weak).
    pub fn handle_count(&self) -> usize {
        self.handles.borrow().len()
    }

    /// Opens a scope of precise roots for Rust temporaries.
    pub fn scratch_roots(&self) -> ScratchRoots<'_> {
        let depth = self.scratch_depth.get() + 1;
        self.scratch_depth.set(depth);
        ScratchRoots {
            heap: self,
            base: self.scratch.borrow().len(),
            depth,
        }
    }

    /// Registers a precise root source (for example the VM register stack). Every collection
    /// calls it; the S2 fixpoint may call it more than once per collection.
    pub fn add_root_source(&self, f: impl FnMut(&mut Tracer<'_>) + 'static) -> RootId {
        self.roots.borrow_mut().add_source(Box::new(f))
    }

    /// Registers a weak source. It runs after marking; it clears dead entries through the
    /// [`WeakVisitor`].
    pub fn add_weak_source(&self, f: impl FnMut(&mut WeakVisitor<'_>) + 'static) -> RootId {
        self.roots.borrow_mut().add_weak_source(Box::new(f))
    }

    /// The root-range hook for unit RW data (03-gc §5): the slots of `slots`, visited strongly
    /// (link cells) or weakly (IC cells). Take the pointer from the whole slice
    /// (`NonNull::from(&cells[..])`), not from its first element.
    ///
    /// # Safety
    /// `slots` stays valid for reads and holds initialized `Slot`s until [`Heap::remove_root`]
    /// removes this range. No slot holds the bits 0.
    pub unsafe fn add_root_range(&self, slots: NonNull<[Slot]>, strength: RootStrength) -> RootId {
        self.roots.borrow_mut().add_range(slots, strength)
    }

    /// The owner of the strong range `id` ([`Heap::add_root_range`]) has filled it. The next GC
    /// visits it once more; from then on a minor GC skips it, because a cell that lived through a
    /// GC is old. A major GC visits it each time. For a range that is written once, as the names
    /// and constants of a loaded unit: a program that loads many units would else pay for all of
    /// them at each minor GC. False if `id` is no strong range.
    ///
    /// # Safety
    /// No slot of the range gets another value after this call, until the range is removed: a
    /// young cell stored there would be freed. (GCs that verify check it.)
    pub unsafe fn fix_root_range(&self, id: RootId) -> bool {
        self.roots.borrow_mut().fix(id)
    }

    /// The owner of `cell` keeps it alive as long as this heap, in a strong root. A large cell counts no
    /// more for the budgets of the GC, as if its bytes were outside the heap: no GC can free it, and a
    /// budget that grows with it only lets more garbage wait. Nor does it count for the free pages that the
    /// heap keeps (WARM-PAGES) and for the GC of an idle owner. It still counts for `max_heap_bytes`.
    /// Nothing happens for a small cell, or if the cell is known already. No GC point.
    pub fn never_dies(&self, cell: CellPtr) {
        let mut inner = self.inner.borrow_mut();
        let idx = inner
            .mem
            .chunk_index(cell.addr())
            .expect("a cell of this heap");
        let Chunk::LargeHead { .. } = inner.mem.chunk(idx) else {
            return;
        };
        // SAFETY: chunk `idx` is the committed head of a large object.
        let large = unsafe { Large::from_base(inner.mem.chunk_base(idx)) };
        let h = large.header();
        if h.lasting.swap(1, Relaxed) != 0 {
            return;
        }
        inner.mem.outlast(h.size);
        // SAFETY: a rooted cell of this heap.
        if unsafe { cell.header() }.gc_state() == gc_state::WHITE {
            inner.lasting_young += h.size;
        } else {
            inner.old_bytes = inner.old_bytes.saturating_sub(h.size);
        }
    }

    /// Removes a root source, weak source or range. False if the id is unknown.
    pub fn remove_root(&self, id: RootId) -> bool {
        self.roots.borrow_mut().remove(id)
    }
}

/// S1 minor GC: traces the hosts the S1 logs name (they are old, so the mark stops at them):
/// every remembered small host again, and each old large object with a dirty card through its
/// dirty cards. The logs are emptied after the mark (`Inner::empty_s1_logs`).
fn trace_s1_logs(mem: &Memory, t: &mut Tracer<'_>) {
    #[cfg(test)]
    let (skip_hosts, skip_cards) = (
        minor_controls::SKIP_REMEMBERED.get(),
        minor_controls::SKIP_CARDS.get(),
    );
    #[cfg(not(test))]
    let (skip_hosts, skip_cards) = (false, false);
    t.context = crate::trace::Context::Root("remembered list");
    for idx in mem.small_pages().filter(|_| !skip_hosts) {
        let page = mem.page(idx);
        // SAFETY: no store (push) runs during a GC.
        for &off in unsafe { page.header().remembered.offsets() } {
            let addr = page.addr() + off as usize;
            // A listed host is an old cell (only a BLACK, marked host is logged); one that is
            // not marked is young, and the mark traces it if it is reached.
            if crate::trace::cell_start(mem, addr).is_some() && page.is_marked(addr) {
                // SAFETY: a live cell of this heap starts at `addr` (checked above).
                t.retrace(unsafe { CellPtr::from_raw(mem.ptr(addr).cast()) });
            }
        }
    }
    t.context = crate::trace::Context::Root("large object cards");
    for idx in mem.large_heads().filter(|_| !skip_cards) {
        // SAFETY: chunk `idx` is the committed head of a large object.
        let large = unsafe { Large::from_base(mem.chunk_base(idx)) };
        let h = large.header();
        if h.dirty.load(Relaxed) == 0 || h.mark.load(Relaxed) == 0 {
            continue;
        }
        if let Some(cards) = crate::trace::CardView::of(large) {
            // SAFETY: the LOS cell starts there and is live.
            t.trace_by_cards(unsafe { CellPtr::from_raw(large.cell_ptr().cast()) }, cards);
        }
    }
}

/// Tests only: collector-side negative controls (tests/v1.rs), the S1 forms of 03-gc §7 "no
/// root rescan" and "no card rescan": the minor GC skips the remembered hosts, or the dirty
/// cards, of the S1 logs.
#[cfg(test)]
pub(crate) mod minor_controls {
    use core::cell::Cell;

    std::thread_local! {
        pub(crate) static SKIP_REMEMBERED: Cell<bool> = const { Cell::new(false) };
        pub(crate) static SKIP_CARDS: Cell<bool> = const { Cell::new(false) };
    }
}

impl Inner {
    /// Called on every slow-path allocation: the GC that must run first, if any.
    fn gc_trigger(&mut self, size: usize) -> Option<GcKind> {
        if self.s.gc_stress > 0 {
            self.stress_count += 1;
            if self.stress_count >= self.s.gc_stress {
                self.stress_count = 0;
                return Some(self.stress_kind());
            }
            return None;
        }
        if self.allocated_since_gc + size <= self.budget {
            return None;
        }
        Some(self.budget_kind())
    }

    /// The kind of the next budget GC.
    fn budget_kind(&self) -> GcKind {
        if self.s.generational && !self.next_major {
            GcKind::Minor
        } else {
            GcKind::Major
        }
    }

    /// The GC that [`Inner::gc_trigger`] gave for `size` bytes may wait for the next poll. Not for
    /// a cell of more than a page: it is a large part of the bound, and a program that doubles a
    /// table keeps its GCs right before the new one. (JetStream hash-map: GCs some 100 KB later
    /// than that make its peak 60% larger.)
    fn waits_for_poll(&self, size: usize) -> bool {
        self.poll_gc.on
            && size <= PAGE_SIZE
            && self.s.gc_stress == 0
            && self.allocated_since_gc + size
                <= self.budget.saturating_add(self.budget / POLL_SLACK_DIV)
    }

    /// GC-stress: a full GC without the flag; with it, every `stress_major_every`th GC is
    /// major and the others are minor (V9-D27).
    fn stress_kind(&mut self) -> GcKind {
        if !self.s.generational {
            return GcKind::Major;
        }
        self.stress_gcs = self.stress_gcs.wrapping_add(1);
        let n = self.s.stress_major_every;
        if n <= 1 || self.stress_gcs.is_multiple_of(n) {
            GcKind::Major
        } else {
            GcKind::Minor
        }
    }

    /// The GC that a quiet point runs, if any ([`Heap::quiet_point`]).
    fn quiet_due(&mut self) -> Option<GcKind> {
        if !self.s.generational || self.s.gc_stress > 0 {
            return None;
        }
        self.quiet.due(Now {
            initial: self.s.initial_budget,
            budget: self.budget,
            young: self.allocated_since_gc,
            old: self.old_bytes,
            next_major: self.next_major,
        })
    }

    /// [`Heap::end_turn`] without the GC that an allocation asked for.
    fn turn_ends(&mut self) -> bool {
        let young = self.allocated_since_gc;
        self.turn_bytes = young - self.turn_start;
        self.turn_start = young;
        self.turn_bytes >= PAGE_SIZE
            && young >= self.budget / 4 * 3
            && young.saturating_add(self.turn_bytes) > self.budget
            && self.s.gc_stress == 0
    }

    /// The budget of the next GC and the S1 policy (module doc). `marked_bytes`: the bytes
    /// this GC traced; `promoted_bytes`: of those, the young cells it kept (a minor GC).
    ///
    /// Returns the budget without the floor of a job loop, for [`Inner::update_page_cache`].
    fn after_gc(
        &mut self,
        req: &GcReq,
        minor: bool,
        marked_bytes: usize,
        promoted_bytes: usize,
    ) -> usize {
        let initial = self.s.initial_budget;
        self.poll_gc.young = None;
        // This GC marked them all, a minor one those that were young.
        let young_lasting = core::mem::take(&mut self.lasting_young);
        let promoted_bytes = promoted_bytes.saturating_sub(young_lasting);
        let marked_bytes = marked_bytes.saturating_sub(if minor {
            young_lasting
        } else {
            self.mem.lasting_bytes()
        });
        if !self.s.generational {
            // S0: the heap may double between collections.
            self.budget = initial.max(marked_bytes);
            return self.budget;
        }
        let kind = if minor { GcKind::Minor } else { GcKind::Major };
        if req.trim {
            self.quiet.trim(initial, kind, marked_bytes);
        } else {
            self.quiet.after_gc(Ran {
                initial,
                max_committed: self.mem.max_committed(),
                kind,
                quiet: req.quiet,
                young: self.allocated_since_gc,
                old_before: self.old_bytes,
                marked: marked_bytes,
                promoted: promoted_bytes,
                turn: req.turn.then_some(self.turn_bytes),
            });
        }
        if minor {
            self.old_bytes = self.old_bytes.saturating_add(promoted_bytes);
        } else {
            self.old_bytes = marked_bytes;
            self.major_limit = initial.max(marked_bytes).saturating_mul(2);
            self.used_after_major = 0;
        }
        // A minor GC sweeps every page and traces logged old hosts again: about the old bytes.
        self.budget = s1_budget(initial, self.old_bytes);
        self.next_major = self.old_bytes > self.major_limit || (minor && self.sparse());
        // The nursery policy (S2a part 2). A minor GC that kept most young bytes
        // freed little: its trace mostly promoted cells that the next major GC traces again.
        // So the GCs skip the minor GCs: the next budget GC is major, once the heap holds 5/2
        // of the live bytes of the last major GC. After that major GC, a small minor GC (the
        // initial budget) reads the survival again. (est. 3/4 and 5/2: measured on splay.)
        //
        // The back-off (GCPAR3): each probe that finds high survival again lets one more
        // major GC run with no probe before it (up to MAX_PROBE_SKIPS), and a probe that
        // finds low survival ends the back-off. A probe marks the young cells that the next
        // major GC marks again, so on splay 3 of its 4 minor GCs were pure cost. A skipped
        // probe moves no major GC: the budget after a major GC is the probe's budget plus the
        // budget after the probe (both end at 5/2 of the live bytes).
        let mut major_next = false;
        if minor {
            let young = self.allocated_since_gc;
            self.high_survival = young > 0 && promoted_bytes >= young / 4 * 3;
            if self.high_survival {
                self.probe_skips = (self.probe_skips + 1).min(MAX_PROBE_SKIPS);
                self.skips_left = self.probe_skips;
                major_next = true;
            } else {
                self.probe_skips = 0;
                self.skips_left = 0;
            }
        } else if self.high_survival {
            if self.skips_left > 0 {
                self.skips_left -= 1;
                major_next = true;
            } else {
                self.budget = initial;
            }
        }
        if major_next {
            let peak = (self.major_limit / 4).saturating_mul(5);
            self.next_major = true;
            self.budget = initial.max(peak.saturating_sub(self.old_bytes));
        }
        // YOUNG-GROW (quiet.rs). The floor is `initial` when the program has no job loop, and
        // every rule above gives at least that.
        let cache_budget = self.budget;
        self.budget = self.budget.max(self.quiet.floor());
        cache_budget
    }

    /// SPARSE-MAJOR, at a minor GC: the pages in use hold more than four times the bytes of the old cells
    /// and of the young ones that a budget allows. So most of them hold a few old cells each, and the
    /// old bytes alone would let that go on for thousands of GCs. The next GC is major: the old cells
    /// that died give their pages back.
    ///
    /// The old cells may all be alive, and then no GC gives a page back. So the bytes in use must also
    /// have grown by half since the first minor GC after the last major GC: a heap that cannot shrink
    /// gets one major GC for each such step, not one after the other.
    fn sparse(&mut self) -> bool {
        let used = self
            .mem
            .used_bytes()
            .saturating_sub(self.mem.lasting_bytes());
        if self.used_after_major == 0 {
            self.used_after_major = used;
        }
        used / 4 > self.old_bytes.saturating_add(self.budget)
            && used / 3 * 2 > self.used_after_major
    }

    fn sync_limit(&self, hot: &Hot) {
        hot.limit.set(if self.s.gc_stress > 0 {
            0
        } else {
            self.tlab_filled
        });
    }

    /// Fills the main TLAB's hole with `undefined` from `tlab_filled` to at least `need`: one
    /// step of `tlab_step` bytes, or more if `need` asks, and at most to `tlab_end`.
    fn fill_tlab(&mut self, need: usize) {
        debug_assert!(self.tlab_filled < need && need <= self.tlab_end);
        let to = need
            .max(self.tlab_filled + self.tlab_step)
            .min(self.tlab_end);
        self.tlab_step = (self.tlab_step * 2).min(TLAB_FILL_MAX);
        // SAFETY: [tlab_filled, to) lies in the main TLAB's hole, a free-line run of a
        // committed small page of this heap (`next_free_run`), past the cursor: it holds no
        // cell, and nothing reads it until a cell is placed there.
        unsafe {
            fill_undefined(
                self.mem.ptr(self.tlab_filled).cast::<u64>().as_ptr(),
                (to - self.tlab_filled) / 8,
            );
        }
        self.tlab_filled = to;
    }

    /// A cell of `size` (already rounded, small) in the main TLAB's current hole, if it fits;
    /// fills the next step of the hole first if the cell passes the filled part.
    fn alloc_in_tlab(&mut self, hot: &Hot, size: usize) -> Option<usize> {
        let cur = hot.cursor.get();
        if cur == 0 || cur + size > self.tlab_end {
            return None;
        }
        if cur + size > self.tlab_filled {
            self.fill_tlab(cur + size);
            self.sync_limit(hot);
        }
        hot.cursor.set(cur + size);
        Some(cur)
    }

    /// Finds memory for a cell of `size` (already rounded), which will be filled by `fill`. Returns its
    /// address and place.
    fn alloc_in(&mut self, hot: &Hot, size: usize, fill: Fill) -> Option<(usize, Place)> {
        if size > MAX_SMALL_SIZE {
            return self
                .alloc_large(size, fill)
                .map(|(a, zero)| (a, Place::Large { zero }));
        }
        if let Some(a) = self.alloc_in_tlab(hot, size) {
            return Some((a, Place::Tlab));
        }
        if size > MAX_LINE_CELL {
            if self.ov_cursor == 0 || self.ov_cursor + size > self.ov_end {
                self.unmark_tail(self.ov_cursor, self.ov_end);
                // GC-stress retires the overflow TLAB at every collection. With a fresh page
                // for each medium cell, each old medium cell kept a page of its own, and each
                // stress GC walks every page (V1, the checked sweep): GCZIP. So under GC-stress
                // the overflow TLAB is a free-line run of a swept page first.
                let run = if self.s.gc_stress > 0 {
                    self.stress_medium_run(size)
                } else {
                    self.medium_run(size)
                };
                if let Some((start, end)) = run {
                    self.ov_cursor = start;
                    self.ov_end = end;
                    self.note_allocated(end - start);
                } else {
                    let idx = self.fresh_page()?;
                    let page = self.mem.page(idx);
                    // The whole page is the overflow TLAB: every line counts as used, as a run
                    // that `next_free_run` hands out does (the S1 sweep may keep line marks).
                    // SAFETY: the line-mark array lies in the fresh page's committed metadata.
                    unsafe { page.line_marks().write_bytes(1, LINES_PER_PAGE) };
                    let base = page.addr();
                    self.ov_cursor = base + FIRST_CELL_OFFSET;
                    self.ov_end = base + PAGE_SIZE;
                    self.note_allocated(PAGE_CELL_BYTES);
                }
            }
            let a = self.ov_cursor;
            self.ov_cursor += size;
            return Some((a, Place::Overflow));
        }
        let (start, end) = self.next_hole()?;
        self.note_allocated(end - start);
        debug_assert!(end - start >= LINE_SIZE && size <= LINE_SIZE);
        // The allocation fast path (GCPAR3): the TLAB fills its hole with `undefined` ahead
        // of the cursor, one step at a time (`fill_tlab`), so a TLAB cell needs only its word0
        // and VO bit. One long fill is cheaper than one short fill per cell (on macOS each
        // short fill was a `memset_pattern16` call). The limit is the end of the filled part,
        // so a cell that passes it takes this slow path, which fills the next step. The hole
        // holds no cell until the GC retires the TLAB, and only TLAB cells use it. (The step,
        // not the whole hole: a GC-stress allocation takes a new hole each time.)
        self.tlab_end = end;
        self.tlab_filled = start;
        self.tlab_step = TLAB_FILL_STEP;
        self.fill_tlab(start + size);
        hot.cursor.set(start + size);
        self.sync_limit(hot);
        Some((start, Place::Tlab))
    }

    fn note_allocated(&mut self, bytes: usize) {
        self.allocated_since_gc += bytes;
        self.stats.allocated_bytes += bytes as u64;
    }

    /// A new large object for a cell of `size`: the address of the cell, and true if its pages are new
    /// ones of the OS (every byte of them is 0).
    fn alloc_large(&mut self, size: usize, fill: Fill) -> Option<(usize, bool)> {
        let total = LARGE_CELL_OFFSET.checked_add(size)?;
        let chunks = total.div_ceil(PAGE_SIZE);
        let committed = total.next_multiple_of(self.mem.os_page());
        // A range that a GC freed, if one fits (LARGE-KEEP): its pages are there already.
        let (idx, committed, zero) = match self.mem.take_kept_large(chunks, committed) {
            Some((idx, committed)) => (idx, committed, false),
            None => {
                let idx = if fill != Fill::Zero && self.s.huge_pages {
                    self.mem.alloc_large_written(chunks, committed)?
                } else {
                    self.mem.alloc_large(chunks, committed)?
                };
                (idx, committed, self.mem.new_pages_hold_zeros())
            }
        };
        if zero && fill != Fill::Zero {
            // Every byte of the cell is written now, here or by the caller.
            self.mem.populate(idx, committed);
        }
        let base = self.mem.chunk_base(idx);
        // SAFETY: the chunk run was just committed for this object and nothing else uses it.
        let large = unsafe { Large::init(base, idx as u32, chunks as u32, size, committed) };
        self.note_allocated(size);
        Some((large.cell_addr(), zero))
    }

    /// A new small page from the chunk pool, with fresh metadata.
    fn fresh_page(&mut self) -> Option<usize> {
        // While a sweep is open, the program may soon get its old pages back: then one page is enough.
        let swept = self.sweep_queue.is_empty() && self.concurrent.0.is_none();
        if self.s.huge_pages && swept && self.recyclable.is_empty() {
            let room = self.budget.saturating_sub(self.allocated_since_gc);
            self.mem.commit_group(room);
        }
        let idx = self.mem.alloc_small_page()?;
        self.mem.page(idx).init(idx as u32);
        Some(idx)
    }

    /// GC-stress only (`alloc_in`, GCZIP): a run of free lines of at least `size` bytes for
    /// the overflow TLAB, in a recyclable page (a page that a sweep left with free lines; the
    /// newest first, as `next_hole` takes them), marked used as [`next_free_run`] marks a run
    /// it hands out. `None` if no recyclable page has such a run. With `verify_after_gc` (the
    /// CLI, the test262 runner and REPRL turn it on with GC-stress) the verify sweeps every
    /// page after each GC, so the list holds every page with free lines; without it the pages
    /// wait for the lazy sweep and a medium cell may still take a fresh page. The main TLAB's
    /// current page is not in the list, and the lines of its run are marked used, so the two
    /// runs never overlap.
    fn stress_medium_run(&mut self, size: usize) -> Option<(usize, usize)> {
        let pages = self.recyclable.iter().rev();
        pages
            .filter_map(|&idx| long_free_run(self.mem.page(idx), size))
            .next()
    }

    /// SPARSE-PAGES: a run of free lines for the overflow TLAB in a page that holds old cells, before
    /// it takes a fresh page.
    ///
    /// ```text
    ///   GC 1   page 7: [medium cells of this cycle, all dead but one]   the live one becomes old
    ///   GC 2   a fresh page for the overflow TLAB, one more old cell in it
    ///   GC n   n pages of 256 KiB with one cell each, until a major GC: and that one comes by the
    ///          old bytes, which are few
    ///   now    the overflow TLAB goes on in page 7: the old cells of many GCs share a page
    /// ```
    ///
    /// The first pages of the sweep queue are the lowest ones, and new cells go to low pages first, so
    /// the search finds the pages with old cells soon. It stays short: it sweeps at most
    /// [`MEDIUM_SWEEPS`] pages, it looks at each page once per GC cycle, and a page with no run of
    /// [`MEDIUM_RUN`] bytes stays for the small cells. A page that the sweep finds empty ends it: that
    /// page is the next fresh one.
    fn medium_run(&mut self, size: usize) -> Option<(usize, usize)> {
        for _ in 0..=MEDIUM_SWEEPS {
            // The main TLAB takes pages from the end of the list.
            self.medium_seen = self.medium_seen.min(self.recyclable.len());
            while let Some(&idx) = self.recyclable.get(self.medium_seen) {
                let run = long_free_run(self.mem.page(idx), size.max(MEDIUM_RUN));
                if run.is_some() {
                    return run;
                }
                self.medium_seen += 1;
            }
            if matches!(self.sweep_one(), None | Some(Swept::Free)) {
                return None;
            }
        }
        None
    }

    /// Sweeps one page that waits for the lazy sweep, or files the pages that the sweeper thread has
    /// swept. `None`: no page waits. The wait for the sweeper's last page is for a later step.
    fn sweep_one(&mut self) -> Option<Swept> {
        let idx = if let Some(idx) = self.sweep_queue.pop() {
            idx
        } else {
            let job = self.concurrent.0.clone()?;
            if self.file_done(&job, false) {
                return Some(Swept::Recyclable);
            }
            job.pages[job.claims.claim()?] as usize
        };
        let t = crate::phase::lazy_start();
        let swept = self.sweep_page(idx);
        crate::phase::lazy_end(t);
        if swept == Swept::Recyclable {
            self.file_recyclable(idx);
        }
        Some(swept)
    }

    /// The next free-line run for the main TLAB.
    fn next_hole(&mut self) -> Option<(usize, usize)> {
        loop {
            if let Some(idx) = self.cur_page {
                if let Some(h) = self.find_hole(idx) {
                    return Some(h);
                }
                self.cur_page = None;
            }
            if let Some(idx) = self.recyclable.pop() {
                self.cur_page = Some(idx);
                self.cur_line = FIRST_LINE;
                continue;
            }
            if let Some(idx) = self.sweep_queue.pop() {
                let t = crate::phase::lazy_start();
                let swept = self.sweep_page(idx);
                crate::phase::lazy_end(t);
                if swept == Swept::Recyclable {
                    self.cur_page = Some(idx);
                    self.cur_line = FIRST_LINE;
                }
                continue;
            }
            if self.concurrent.0.is_some() && self.sweep_from_job(false) {
                continue;
            }
            let idx = self.fresh_page()?;
            self.cur_page = Some(idx);
            self.cur_line = FIRST_LINE;
        }
    }

    /// Gives back the unused tail [`from`, `to`) of a run that [`next_free_run`] marked used
    /// (a retired TLAB, a too-short shape hole): its whole lines hold no cell, so they are free
    /// lines again. Without this an S1 sweep that keeps the page's line marks (no dead cell)
    /// would keep them used. `from` 0 (no run) does nothing; `to` is at most the page end.
    fn unmark_tail(&self, from: usize, to: usize) {
        if from == 0 || from >= to {
            return;
        }
        let idx = self.mem.chunk_index(from).expect("a run lies in the heap");
        let page = self.mem.page(idx);
        let first = (from - page.addr()).div_ceil(LINE_SIZE);
        let end = (to - page.addr()) / LINE_SIZE;
        debug_assert!(end <= LINES_PER_PAGE, "a run ends in its page");
        if first < end {
            // SAFETY: lines first..end lie inside the line-mark array of this committed page.
            unsafe { page.line_marks().add(first).write_bytes(0, end - first) };
        }
    }

    fn find_hole(&mut self, idx: usize) -> Option<(usize, usize)> {
        next_free_run(self.mem.page(idx), &mut self.cur_line)
    }

    /// Finds memory for a shape cell of `size` (already rounded, at most 8 KiB) in the shape
    /// region. Holes shorter than `size` are skipped until the next GC.
    fn alloc_shape_in(&mut self, size: usize) -> Option<usize> {
        debug_assert!(size <= MAX_SMALL_SIZE);
        loop {
            let cur = self.shape_cursor;
            if cur != 0 && cur + size <= self.shape_end {
                self.shape_cursor = cur + size;
                return Some(cur);
            }
            if let Some(idx) = self.shape_page {
                // The hole left is shorter than `size`: its whole lines are free again.
                self.unmark_tail(cur, self.shape_end);
                self.shape_cursor = 0;
                self.shape_end = 0;
                if let Some((start, end)) = next_free_run(self.mem.page(idx), &mut self.shape_line)
                {
                    if end - start >= size {
                        self.note_allocated(end - start);
                        self.shape_cursor = start;
                        self.shape_end = end;
                    } else {
                        self.unmark_tail(start, end);
                    }
                    continue;
                }
                self.shape_page = None;
            }
            if let Some(idx) = self.shape_recyclable.pop() {
                self.shape_page = Some(idx);
                self.shape_line = FIRST_LINE;
                continue;
            }
            if let Some(idx) = self.shape_sweep_queue.pop() {
                if self.sweep_page(idx) == Swept::Recyclable {
                    self.shape_page = Some(idx);
                    self.shape_line = FIRST_LINE;
                }
                continue;
            }
            if self.concurrent.0.is_some() && self.sweep_from_job(true) {
                continue;
            }
            // A fresh page is one hole of PAGE_CELL_BYTES >= MAX_SMALL_SIZE, so the next turn
            // places the cell.
            let idx = self.mem.alloc_shape_page()?;
            self.mem.page(idx).init(idx as u32);
            self.shape_page = Some(idx);
            self.shape_line = FIRST_LINE;
        }
    }

    /// Called when an allocation still finds no memory after its GC, before it gives
    /// OutOfMemory. That GC queued every page it found dead for the lazy sweep, but an
    /// allocation sweeps only its own queue on its way (and LOS and medium cells none), while
    /// all pages share `max_heap_bytes`. So this sweeps both queues: an empty ordinary page
    /// goes to the page cache, which `alloc_shape_page` and `alloc_large` evict under the
    /// limit; an empty shape page is decommitted. True if a page was queued, so one retry
    /// (with no second GC) may fit.
    #[cold]
    #[inline(never)]
    fn sweep_before_out_of_memory(&mut self) -> bool {
        let cached_before = self.mem.cached_bytes();
        self.mem.trim_cache();
        let trimmed = self.mem.release_kept_large() || self.mem.cached_bytes() < cached_before;
        let queued = !self.sweep_queue.is_empty()
            || !self.shape_sweep_queue.is_empty()
            || self.concurrent.0.is_some();
        self.finish_sweeping();
        trimmed || queued
    }

    /// IDLE-TRIM ([`Heap::idle_trim_due`]): a full GC would give pages back, and not mark much for it:
    ///
    /// - the heap holds more than twice what the last major GC found alive, and more than two first
    ///   budgets (16 MiB): less is what a loop needs to run fast. Both without the cells of
    ///   [`Heap::never_dies`];
    /// - that GC found at most two first budgets alive: about what this GC will mark;
    /// - the old bytes are at most four first budgets (32 MiB): the most that it can mark, but for the young
    ///   cells that live, which the next budget GC marks in any case. The old cells that minor GCs added since
    ///   the last major GC may all be alive, or there was no major GC yet;
    /// - a first budget was allocated since the last explicit GC. So a heap that stays large gets one
    ///   GC for each time that it works and stops, not one for each wait.
    ///
    /// Measured on two server cores: 8 to 12 ms with 15 MB alive, 15 to 20 ms with 25 MB.
    fn idle_gc_due(&self) -> bool {
        let first = self.s.initial_budget;
        // `major_limit` is twice the live bytes of the last major GC, at least two first budgets.
        // Cached free pages above 64 MiB can go back with no GC (PAGE-BUDGET), so they must not
        // tip an idle heap into a full collection.
        let committed = self
            .mem
            .committed_bytes()
            .saturating_sub(self.mem.lasting_bytes())
            .saturating_sub(self.idle_releasable_cached());
        self.s.generational
            && self.s.gc_stress == 0
            && committed > self.major_limit
            && self.major_limit <= first.saturating_mul(4)
            && self.old_bytes <= first.saturating_mul(4)
            && self.stats.allocated_bytes - self.trimmed_at >= first as u64
    }

    /// Excess cached free pages above [`IDLE_CACHED_PAGES`] (64 MiB) that an idle release
    /// ([`Inner::idle_ranges_due`]) will return to the OS with no GC.
    fn idle_releasable_cached(&self) -> usize {
        let cached = self.mem.cached_bytes();
        if cached > Self::idle_cached_limit() {
            cached - IDLE_CACHED_PAGES * PAGE_SIZE
        } else {
            0
        }
    }

    /// IDLE-TRIM: the ranges of LARGE-KEEP are more than a first budget above the ones that stay
    /// ([`Inner::idle_keep`]), or the cached free pages are more than [`IDLE_CACHED_HEADROOM_PAGES`]
    /// (8 MiB, independent of `initial_budget`) above [`IDLE_CACHED_PAGES`] (64 MiB). So this is
    /// true once for each time that the owner works.
    fn idle_ranges_due(&self) -> bool {
        let first = self.s.initial_budget;
        self.s.gc_stress == 0
            && (self.mem.kept_large_bytes() > self.idle_keep() + first
                || self.mem.cached_bytes() > Self::idle_cached_limit())
    }

    const fn idle_cached_limit() -> usize {
        (IDLE_CACHED_PAGES + IDLE_CACHED_HEADROOM_PAGES) * PAGE_SIZE
    }

    /// Files the pages that the sweeper thread has swept so far, and retires the job once the
    /// sweeper has claimed and finished every page.
    fn poll_concurrent_sweep(&mut self) {
        let Some(job) = self.concurrent.0.clone() else {
            return;
        };
        let finished = job.claims.taken() && job.claims.settled();
        if finished {
            self.concurrent.0 = None;
            self.take_job_counts(&job, &mut Vec::new());
        }
        self.file_done(&job, false);
    }

    /// IDLE-TRIM: an unfinished sweep (concurrent sweeper or lazy `sweep_queue`) could still free
    /// enough small pages into the cache (within `Memory::max_cacheable_bytes`) to pass
    /// [`Inner::idle_cached_limit`].
    fn idle_sweep_pending(&self) -> bool {
        if self.s.gc_stress != 0 {
            return false;
        }
        let unswept = if let Some(job) = &self.concurrent.0 {
            job.unfiled_pages().min(self.mem.small_pages_count()) * PAGE_SIZE
        } else {
            self.sweep_queue.len() * PAGE_SIZE
        };
        let reachable = self
            .mem
            .cached_bytes()
            .saturating_add(unswept)
            .min(self.mem.max_cacheable_bytes());
        unswept > 0 && reachable > Self::idle_cached_limit()
    }

    /// Sweeps at most [`IDLE_SWEEP_BATCH`] pages from an unfinished concurrent or lazy sweep so one
    /// idle trim pass stays bounded (respecting the event loop's timer headroom), then files any
    /// completed sweeper results.
    fn sweep_idle_batch(&mut self) {
        if let Some(job) = self.concurrent.0.clone() {
            let mut left = IDLE_SWEEP_BATCH;
            while left > 0 {
                let Some(i) = job.claims.claim() else {
                    break;
                };
                left -= 1;
                let idx = job.pages[i] as usize;
                if self.sweep_page_with::<false>(idx, &mut Vec::new(), &mut 0) == Swept::Recyclable
                {
                    self.file_recyclable(idx);
                }
            }
            self.poll_concurrent_sweep();
            return;
        }
        let mut left = IDLE_SWEEP_BATCH;
        while left > 0 {
            let Some(idx) = self.sweep_queue.pop() else {
                break;
            };
            left -= 1;
            if self.sweep_page_with::<false>(idx, &mut Vec::new(), &mut 0) == Swept::Recyclable {
                self.recyclable.push(idx);
            }
        }
    }

    /// The bytes of ranges that stay in a wait: two first budgets (16 MiB). An owner that works a little
    /// every other second takes them again and need not fault them in.
    fn idle_keep(&self) -> usize {
        2 * self.s.initial_budget
    }

    /// Updates the small-page free cache cap from the new GC budget and the keep peak from the
    /// bytes in use (automatic GCs), or trims the cache to its floor of 4 MiB (explicit and
    /// limit/OOM recovery GCs). Runs before this GC's lazy or concurrent sweep frees empty pages
    /// so both cached and incoming pages obey the cap.
    ///
    /// `budget` is the one without the floor of a job loop (YOUNG-GROW). The keep peak holds the
    /// pages that a large turn uses. A cap from the floor (256 pages) would hold them for good,
    /// also when only small turns come after it.
    fn update_page_cache(&mut self, trim: bool, budget: usize) {
        if trim {
            self.mem.trim_cache();
            self.mem.release_kept_large();
            return;
        }
        self.mem.update_keep_peak();
        self.mem.set_max_cached_pages(budget / PAGE_SIZE);
    }

    pub(crate) fn finish_sweeping(&mut self) {
        self.finish_sweeping_with::<false>(&mut Vec::new());
    }

    /// [`Inner::finish_sweeping`] with the verifier's cell checks on every live cell (errors
    /// to `errors`; verify.rs). Returns the number of cells it kept (marked cells).
    pub(crate) fn finish_sweeping_checked(&mut self, errors: &mut Vec<String>) -> usize {
        self.finish_sweeping_with::<true>(errors)
    }

    /// Returns the number of cells kept.
    fn finish_sweeping_with<const CHECK: bool>(&mut self, errors: &mut Vec<String>) -> usize {
        let mut kept = 0;
        if let Some(job) = self.concurrent.0.clone() {
            kept += self.join_job::<CHECK>(&job, errors);
        }
        while let Some(idx) = self.sweep_queue.pop() {
            if self.sweep_page_with::<CHECK>(idx, errors, &mut kept) == Swept::Recyclable {
                self.recyclable.push(idx);
            }
        }
        while let Some(idx) = self.shape_sweep_queue.pop() {
            if self.sweep_page_with::<CHECK>(idx, errors, &mut kept) == Swept::Recyclable {
                self.shape_recyclable.push(idx);
            }
        }
        kept
    }

    /// Lazy sweep of one small page: frees unmarked cells (VO bit cleared, zapped), clears the
    /// mark bits and recomputes the line marks from the live cells.
    ///
    /// The caller has taken the page off the sweep queue, so no allocation list holds it. If
    /// a size function panics, the unwind clears the page's mark bits; its dead cells that
    /// still have a VO bit are not zapped yet, and the next GC frees them.
    fn sweep_page(&mut self, idx: usize) -> Swept {
        self.sweep_page_with::<false>(idx, &mut Vec::new(), &mut 0)
    }

    /// [`Sweeper::sweep_page_with`] with the heap's own kinds and settings (the lazy sweep, the
    /// sweep before out of memory and the heap's share of a concurrent sweep): the counts go to
    /// the stats, and a page with no cell goes back to the chunk pool.
    fn sweep_page_with<const CHECK: bool>(
        &mut self,
        idx: usize,
        errors: &mut Vec<String>,
        kept: &mut usize,
    ) -> Swept {
        let mut sw = Sweeper::new(
            self.mem.base(),
            &self.kinds,
            self.s.generational,
            self.s.zap,
        );
        let swept = sw.sweep_page_with::<CHECK>(idx, errors, kept);
        self.stats.freed_cells += sw.freed_cells;
        self.stats.freed_bytes += sw.freed_bytes;
        if swept == Swept::Free {
            self.mem.free_small_page(idx);
        }
        swept
    }
}

/// What the sweep of a small page reads and counts: the cage, the kinds and two settings. The
/// heap's thread uses one over its own kind table ([`Inner::sweep_page_with`]); the sweeper
/// thread of a concurrent sweep uses one over the job's copy of the table (parallel.rs). It
/// reaches nothing else of the heap, so the mutator may run while the sweeper thread uses one.
pub(crate) struct Sweeper<'a> {
    /// The cage base, with the provenance of the whole reservation.
    base: NonNull<u8>,
    base_addr: usize,
    kinds: &'a KindTable,
    /// S1: a kept cell keeps its mark bit ([`HeapConfig::generational`]).
    sticky: bool,
    zap: bool,
    /// Cells and bytes this sweeper freed so far (the bytes: only with `zap` or the checks).
    pub(crate) freed_cells: u64,
    pub(crate) freed_bytes: u64,
}

impl<'a> Sweeper<'a> {
    pub(crate) fn new(base: NonNull<u8>, kinds: &'a KindTable, sticky: bool, zap: bool) -> Self {
        Sweeper {
            base,
            base_addr: base.addr().get(),
            kinds,
            sticky,
            zap,
            freed_cells: 0,
            freed_bytes: 0,
        }
    }

    /// The address `addr` of the cage, with the cage's provenance.
    #[inline(always)]
    fn ptr(&self, addr: usize) -> NonNull<u8> {
        // SAFETY: every caller derives `addr` from a page or cell of this cage, so the offset
        // stays inside the reservation and is not null.
        unsafe { self.base.add(addr - self.base_addr) }
    }

    /// Small page `idx` (a committed small page that this sweep holds).
    #[inline(always)]
    fn page(&self, idx: usize) -> Page {
        // SAFETY: callers pass a committed small page of this cage (one from a sweep queue).
        unsafe { Page::from_base(self.ptr(self.base_addr + idx * PAGE_SIZE)) }
    }

    /// [`Inner::sweep_page`] of chunk `idx`. S1 (sticky marks), not `CHECK`: a page with cells but no dead
    /// cell (every VO bit has its mark bit) is not walked. The walk would free nothing, keep
    /// every mark bit and only recompute the line marks, and those already cover every live
    /// cell: the last walk set them from the live cells, and every run handed out since was
    /// marked used ([`next_free_run`], the overflow page or GC-stress run) up to its unused tail
    /// ([`Inner::unmark_tail`]). Such a page keeps its line marks and only the free-line test
    /// runs (H09-Q6; before M5-P2 a minor GC's sweep walked every cell of every page: on the
    /// splay kernel the sweeps were about 93% of the extra instructions of S1 over S0, M5-P2
    /// measure). `CHECK` walks every page and checks that rule: no live cell lies in a line
    /// marked free before the walk.
    ///
    /// The walk sets the line marks line by line from the bitmaps ([`Sweeper::mark_live_lines`]:
    /// a size call only for a live cell that may reach into the next line); `CHECK` sets them
    /// cell by cell from each live cell's size. Both give the same marks (debug builds other
    /// than Miri check it after each walk).
    ///
    /// `CHECK` (the verify after a GC): also checks the live cells in
    /// address order (none overlaps the previous one or crosses the page end; each has a
    /// small-page size) and that no mark bit lies outside a VO bit; and, before it zaps a dead
    /// cell, that the dead cell ends before the next cell starts and inside the page (a wrong
    /// size would zap a live cell after its checks). Errors go to `errors`; a live cell whose
    /// size cannot be known counts as one granule, a dead cell with a bad extent is not
    /// zapped. Adds the number of live cells to `kept`.
    ///
    /// [`Swept::Free`]: the page holds no cell; the caller gives it back to the chunk pool
    /// (`Memory::free_small_page`, on the heap's thread only).
    pub(crate) fn sweep_page_with<const CHECK: bool>(
        &mut self,
        idx: usize,
        errors: &mut Vec<String>,
        kept: &mut usize,
    ) -> Swept {
        let page = self.page(idx);
        let sticky = self.sticky;
        if sticky && !CHECK && !self.needs_walk(page) {
            #[cfg(test)]
            sweep_counter::bump();
            return if (FIRST_LINE..LINES_PER_PAGE).any(|l| !page.line_used(l)) {
                Swept::Recyclable
            } else {
                Swept::Full
            };
        }
        // CHECK: the line marks before the walk (they must cover every live cell).
        let mut lines_before = [0u8; LINES_PER_PAGE];
        if CHECK {
            // SAFETY: the line-mark array (LINES_PER_PAGE bytes) lies in the page's committed
            // metadata area; the copy goes to a local array of the same size.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    page.line_marks(),
                    lines_before.as_mut_ptr(),
                    LINES_PER_PAGE,
                )
            };
        }
        let unmark = UnmarkPageOnUnwind { page, sticky };
        // Sticky marks: a kept cell keeps its mark bit (old); without them every bit goes.
        let keep_marks = if sticky { u64::MAX } else { 0 };
        // SAFETY: the line-mark array lies in the page's committed metadata area.
        unsafe { page.line_marks().write_bytes(0, LINES_PER_PAGE) };
        let mut live = 0usize;
        // CHECK: the end of the previous live cell.
        let mut prev_end = page.addr() + FIRST_CELL_OFFSET;
        let vo_bits = self
            .ptr(page.addr() + VO_BITS_OFFSET)
            .cast::<u64>()
            .as_ptr();
        // Blocks of SKIP_WORDS VO words: an empty block costs one test (under GC-stress most
        // pages hold few cells, and this loop runs for every page at every GC).
        for b in (0..BITMAP_WORDS).step_by(SKIP_WORDS) {
            if block_is_empty(vo_bits, b) {
                continue;
            }
            for w in b..b + SKIP_WORDS {
                let vo = page.vo_word(w).load(Relaxed);
                if vo == 0 {
                    continue;
                }
                let mk = page.mark_word(w).load(Relaxed);
                if CHECK && mk & !vo != 0 {
                    sweep_error(errors, idx, format_args!("mark bit without a VO bit"));
                }
                debug_assert!(CHECK || mk & !vo == 0, "mark bit without a VO bit");
                let alive = vo & mk;
                if !CHECK {
                    live += alive.count_ones() as usize;
                    self.mark_live_lines(page, w, vo, alive);
                }
                // CHECK: every live cell, with its checks and its own line marks.
                let mut rest = if CHECK { alive } else { 0 };
                while rest != 0 {
                    let bit = rest.trailing_zeros() as usize;
                    rest &= rest - 1;
                    let addr = page.addr() + (w * 64 + bit) * 8;
                    let size = self.check_live_cell(addr, &mut prev_end, errors);
                    let first = (addr - page.addr()) / LINE_SIZE;
                    let last = (addr + size - 1 - page.addr()) / LINE_SIZE;
                    if lines_before[first..=last].contains(&0) {
                        sweep_error(
                            errors,
                            idx,
                            format_args!(
                                "live cell {addr:#x} in a line marked free before the sweep (the \
                                 S1 sweep keeps the line marks of a page with no dead cell)"
                            ),
                        );
                    }
                    // SAFETY: lines first..=last are inside the line-mark array (a cell never
                    // crosses the page end).
                    unsafe {
                        page.line_marks()
                            .add(first)
                            .write_bytes(1, last - first + 1)
                    };
                    live += 1;
                }
                // Free the dead cells before zapping them: no VO bit is left on a zapped cell.
                page.vo_word(w).store(vo & mk, Relaxed);
                let mut dead = vo & !mk;
                if !CHECK && !self.zap {
                    // SWEEP-NO-DEAD-READ: only the zap, the checks and `freed_bytes` need the size
                    // of a dead cell, and its word0 is most often not in a cache any more.
                    self.freed_cells += u64::from(dead.count_ones());
                    dead = 0;
                }
                while dead != 0 {
                    let bit = dead.trailing_zeros() as usize;
                    dead &= dead - 1;
                    let addr = page.addr() + (w * 64 + bit) * 8;
                    let size = if CHECK {
                        match self.check_dead_cell(page, w, vo, addr, errors) {
                            Some(size) => size,
                            None => continue,
                        }
                    } else {
                        self.size_at(addr)
                    };
                    if self.zap {
                        let p = self.ptr(addr).cast::<u64>();
                        for i in 0..size / 8 {
                            // SAFETY: the dead cell [addr, addr + size) is committed memory that no
                            // live cell or root reaches; nothing reads it after this sweep.
                            unsafe { p.add(i).write(ZAP_WORD) };
                        }
                    }
                    self.freed_cells += 1;
                    self.freed_bytes += size as u64;
                }
                page.mark_word(w).store(vo & mk & keep_marks, Relaxed);
            }
        }
        // The loop reset the mark words that have a VO bit and left the others: any mark
        // bit now outside a kept cell (sticky) or at all (S0) is one outside a cell, which the
        // verifier reports.
        if CHECK && self.any_mark_bit(page, sticky) {
            sweep_error(errors, idx, format_args!("mark bit set outside a GC"));
        }
        // Not under Miri: there it would double the cost of every walk, and the line-mark test
        // (tests/gc.rs) compares the marks itself.
        #[cfg(all(debug_assertions, not(miri)))]
        if !CHECK {
            self.debug_check_line_marks(page);
        }
        core::mem::forget(unmark);
        *kept += live;
        if live == 0 {
            return Swept::Free;
        }
        if (FIRST_LINE..LINES_PER_PAGE).any(|l| !page.line_used(l)) {
            Swept::Recyclable
        } else {
            Swept::Full
        }
    }

    /// The line marks of the live cells that start in VO word `w` of `page` (the walk of a
    /// sweep that is not `CHECK`). `vo`: the word's VO bits before the sweep; `alive`: the
    /// bits of its live cells. A line is used if a live cell starts in it, or if a live cell
    /// that starts in an earlier line reaches into it. Cells never overlap, so only the last
    /// live cell of a line can reach the next line, and only when no other cell (live or
    /// dead) starts after it in its line. Even then it reaches no line after the next one if a
    /// live cell starts in the next line, and that line is used anyway. So a size call is
    /// needed only for such a last cell when no live cell starts in the next line, and each
    /// line costs one line-mark write, not each cell. (Before
    /// M6-P2 the walk took the size of every live cell and wrote its lines: on the splay
    /// kernel the walks were about 10% of all instructions, the largest sweep cost; M6-P2
    /// GCSPEED measure.)
    #[inline(always)]
    fn mark_live_lines(&self, page: Page, w: usize, vo: u64, alive: u64) {
        for h in 0..LINES_PER_WORD {
            let in_line = LINE_BITS << (h * GRANULES_PER_LINE);
            let here = alive & in_line;
            if here == 0 {
                continue;
            }
            let line = w * LINES_PER_WORD + h;
            // SAFETY: `w` < BITMAP_WORDS, so `line` < LINES_PER_PAGE: inside the line-mark
            // array of this committed page.
            unsafe { page.line_marks().add(line).write(1) };
            let bit = 63 - here.leading_zeros() as usize;
            // A cell starts after the last live one in this line: the live one ends before it.
            if vo & in_line & (u64::MAX << bit << 1) != 0 {
                continue;
            }
            let next = line + 1;
            if next == LINES_PER_PAGE {
                continue; // a cell never crosses the page end
            }
            let nw = next / LINES_PER_WORD;
            // Word `nw` > `w` is not swept yet: its VO and mark bits are the ones of this GC.
            let next_alive = if nw == w {
                alive
            } else {
                page.vo_word(nw).load(Relaxed) & page.mark_word(nw).load(Relaxed)
            };
            if next_alive & (LINE_BITS << (next % LINES_PER_WORD * GRANULES_PER_LINE)) != 0 {
                continue;
            }
            let addr = page.addr() + (w * 64 + bit) * GRANULE;
            let last = (addr + self.size_at(addr) - 1 - page.addr()) / LINE_SIZE;
            debug_assert!(last < LINES_PER_PAGE, "cell {addr:#x} crosses the page end");
            if last > line {
                // SAFETY: lines next..=last lie inside the line-mark array (a cell never
                // crosses the page end).
                unsafe { page.line_marks().add(next).write_bytes(1, last - line) };
            }
        }
    }

    /// Debug builds (not Miri): after a walk that is not `CHECK`, the line marks equal the
    /// lines of the live cells, computed cell by cell from their sizes (the form `CHECK` uses).
    #[cfg(all(debug_assertions, not(miri)))]
    fn debug_check_line_marks(&self, page: Page) {
        let mut want = [0u8; LINES_PER_PAGE];
        for w in 0..BITMAP_WORDS {
            let mut v = page.vo_word(w).load(Relaxed);
            while v != 0 {
                let bit = v.trailing_zeros() as usize;
                v &= v - 1;
                let addr = page.addr() + (w * 64 + bit) * GRANULE;
                let first = (addr - page.addr()) / LINE_SIZE;
                let last = (addr + self.size_at(addr) - 1 - page.addr()) / LINE_SIZE;
                want[first..=last].fill(1);
            }
        }
        for (l, &want) in want.iter().enumerate() {
            assert_eq!(
                u8::from(page.line_used(l)),
                want,
                "page {:#x}: the sweep's line mark of line {l} is not the live cells' one",
                page.addr()
            );
        }
    }

    /// True if any mark bit of `page` is set, or (`sticky`) any mark bit without a VO bit.
    /// One pass over the 4 KiB mark bitmap with plain loads, so that it vectorizes (most pages
    /// under GC-stress hold few cells, so this pass is most of the checked sweep's extra cost).
    fn any_mark_bit(&self, page: Page, sticky: bool) -> bool {
        let mk = self.ptr(page.addr() + MARK_BITS_OFFSET).cast::<u64>();
        let vo = self.ptr(page.addr() + VO_BITS_OFFSET).cast::<u64>();
        let mut any = 0u64;
        for w in 0..BITMAP_WORDS {
            let outside = if sticky {
                // SAFETY: both bitmaps lie in the page's committed metadata area, 8-aligned,
                // with the provenance of the reservation. Only the thread that sweeps the page
                // touches them (the GC is stop-the-world; a concurrent sweep gives each page
                // to one thread, parallel.rs), and no atomic access runs during this loop.
                unsafe { !vo.add(w).read() }
            } else {
                u64::MAX
            };
            // SAFETY: as above.
            any |= unsafe { mk.add(w).read() } & outside;
        }
        any != 0
    }

    /// True if the sweep must walk `page`: it holds a dead cell (a VO bit without its mark
    /// bit: a cell the last mark did not reach), or no cell at all (the walk frees the page).
    /// One pass over both bitmaps with plain loads, as in `any_mark_bit`.
    fn needs_walk(&self, page: Page) -> bool {
        let mk = self.ptr(page.addr() + MARK_BITS_OFFSET).cast::<u64>();
        let vo = self.ptr(page.addr() + VO_BITS_OFFSET).cast::<u64>();
        let (mut dead, mut any) = (0u64, 0u64);
        for w in 0..BITMAP_WORDS {
            // SAFETY: both bitmaps lie in the page's committed metadata area, 8-aligned, with
            // the provenance of the reservation. Only the thread that sweeps the page touches
            // them (the GC is stop-the-world; a concurrent sweep gives each page to one
            // thread, parallel.rs), and no atomic access runs during this loop.
            let v = unsafe { vo.add(w).read() };
            // SAFETY: as above.
            dead |= v & !unsafe { mk.add(w).read() };
            any |= v;
        }
        dead != 0 || any == 0
    }

    /// The checked sweep's checks of the live cell at `addr` (a VO start): it starts after
    /// the previous cell ends, its size is a small-page size, it ends inside the page. (The
    /// checked mark checked its kind, space and slots.) Returns its size, cut at the page end;
    /// one granule when the size cannot be known (the mark reported that).
    #[inline]
    fn check_live_cell(
        &self,
        addr: usize,
        prev_end: &mut usize,
        errors: &mut Vec<String>,
    ) -> usize {
        // SAFETY: a VO bit marks a cell start whose word0 the allocator wrote.
        let c = unsafe { CellPtr::from_raw(self.ptr(addr).cast()) };
        let page_end = (addr & PAGE_MASK) + PAGE_SIZE;
        let size = self.kinds.cell_size(c).unwrap_or(GRANULE);
        if addr < *prev_end || size > MAX_SMALL_SIZE || addr + size > page_end {
            self.cell_order_error(addr, size, *prev_end, errors);
        }
        *prev_end = addr + size;
        size.min(page_end - addr)
    }

    /// The checked sweep's checks of the dead cell at `addr` (a VO start in word `w`, whose
    /// bits before this sweep were `vo`): a registered kind, a small-page size, and its extent
    /// ends inside the page and holds no other VO start (live or dead). Returns its size, or
    /// `None` after an error: the caller does not zap it.
    #[inline]
    fn check_dead_cell(
        &self,
        page: Page,
        w: usize,
        vo: u64,
        addr: usize,
        errors: &mut Vec<String>,
    ) -> Option<usize> {
        // SAFETY: a VO bit marks a cell start whose word0 the allocator wrote.
        let c = unsafe { CellPtr::from_raw(self.ptr(addr).cast()) };
        let idx = (addr - self.base_addr) / PAGE_SIZE;
        let Some(size) = self.kinds.cell_size(c) else {
            // SAFETY: as above: `c` is a cell start with a word0.
            let kind = unsafe { c.header() }.kind();
            let msg = format_args!("dead cell {addr:#x} (kind {kind}) has no size");
            sweep_error(errors, idx, msg);
            return None;
        };
        if size > MAX_SMALL_SIZE || addr + size > page.addr() + PAGE_SIZE {
            let msg = format_args!("dead cell {addr:#x} of {size} B crosses the page end");
            sweep_error(errors, idx, msg);
            return None;
        }
        // Granules (addr, addr + size) must hold no VO bit. Words after `w` are not swept yet,
        // so their VO bits are the ones from before this sweep.
        let first = (addr - page.addr()) / GRANULE + 1;
        let end = (addr + size - page.addr()) / GRANULE;
        let mut g = first;
        while g < end {
            let wi = g / 64;
            let bits = if wi == w {
                vo
            } else {
                page.vo_word(wi).load(Relaxed)
            };
            let hi = end.min((wi + 1) * 64);
            let span = hi - g;
            let mask = if span == 64 {
                u64::MAX
            } else {
                ((1u64 << span) - 1) << (g % 64)
            };
            if bits & mask != 0 {
                let next = page.addr() + (wi * 64 + (bits & mask).trailing_zeros() as usize) * 8;
                let msg = format_args!(
                    "dead cell {addr:#x} of {size} B overlaps the next cell {next:#x}"
                );
                sweep_error(errors, idx, msg);
                return None;
            }
            g = hi;
        }
        Some(size)
    }

    #[cold]
    fn cell_order_error(
        &self,
        addr: usize,
        size: usize,
        prev_end: usize,
        errors: &mut Vec<String>,
    ) {
        let idx = (addr - self.base_addr) / PAGE_SIZE;
        if addr < prev_end {
            let msg = format_args!(
                "cell {addr:#x} overlaps the previous cell or the metadata (ends {prev_end:#x})"
            );
            sweep_error(errors, idx, msg);
        }
        if size > MAX_SMALL_SIZE {
            sweep_error(
                errors,
                idx,
                format_args!("small cell {addr:#x} has size {size}"),
            );
        }
        if addr + size > (addr & PAGE_MASK) + PAGE_SIZE {
            let msg = format_args!("cell {addr:#x} of {size} B crosses the page end");
            sweep_error(errors, idx, msg);
        }
    }

    /// Size of the cell at `addr` (a VO start). A cell with no registered kind is a heap
    /// corruption.
    fn size_at(&self, addr: usize) -> usize {
        // SAFETY: a VO bit marks a cell start whose word0 the allocator wrote.
        let c = unsafe { CellPtr::from_raw(self.ptr(addr).cast()) };
        self.kinds
            .cell_size(c)
            .unwrap_or_else(|| panic!("heap corrupt: cell {c:?} has an unregistered kind"))
    }
}

impl Inner {
    /// Frees every unmarked large object and clears the marks of the others (generational:
    /// keeps them). Returns the number of large objects kept.
    fn sweep_large(&mut self) -> usize {
        let heads: Vec<usize> = self.mem.large_heads().collect();
        // LARGE-KEEP: a range that no allocation took for some GC cycles goes to the OS.
        self.mem.age_kept_large();
        let mut kept = 0;
        // Sticky marks: a kept large object stays marked (old).
        let keep = u8::from(self.s.generational);
        for idx in heads {
            // SAFETY: chunk `idx` is the committed head of a large object.
            let large = unsafe { Large::from_base(self.mem.chunk_base(idx)) };
            let h = large.header();
            if h.mark.swap(keep, Relaxed) != 0 {
                kept += 1;
                continue;
            }
            let (size, committed) = (h.size, h.committed);
            self.stats.freed_cells += 1;
            self.stats.freed_bytes += size as u64;
            if self.s.zap {
                // SAFETY: the object is unmarked (below), and its area is `size` committed bytes,
                // a multiple of 8. A kept range must not show its old cells to a stale access.
                unsafe {
                    core::slice::from_raw_parts_mut(
                        large.area_ptr().cast::<u64>().as_ptr(),
                        size / 8,
                    )
                    .fill(ZAP_WORD);
                }
            }
            // SAFETY: the object is unmarked: no root and no live cell reaches it. Its memory
            // is decommitted, so a stale access faults instead of reading old data; or it is kept
            // for the next large object (a stale access reads old bytes, and zapped ones in the
            // builds that zap).
            unsafe { self.mem.keep_or_free_large(idx, committed) };
        }
        kept
    }
}

impl Inner {
    /// Generational, at the start of a full GC (every lazy sweep finished): clears the mark
    /// bit of every small-page cell and every large object.
    fn clear_marks(&mut self) {
        for idx in self.mem.small_pages() {
            reset_page_marks(self.mem.page(idx), false);
        }
        for idx in self.mem.large_heads() {
            // SAFETY: chunk `idx` is the committed head of a large object.
            let large = unsafe { Large::from_base(self.mem.chunk_base(idx)) };
            large.header().mark.store(0, Relaxed);
        }
    }

    /// Generational, after a mark: empties every page's remembered list and cleans every
    /// large object's cards (each logged host was traced, and a small one set BLACK, by the
    /// mark, or is dead). The memory stays for the next cycle.
    fn empty_s1_logs(&mut self) {
        for idx in self.mem.small_pages() {
            self.mem.page(idx).header().remembered.clear();
        }
        for idx in self.mem.large_heads() {
            // SAFETY: chunk `idx` is the committed head of a large object.
            let large = unsafe { Large::from_base(self.mem.chunk_base(idx)) };
            crate::remembered::clear_cards(large.header());
        }
    }
}

/// The concurrent sweep of the last GC (S2a part 2; `crate::parallel` part 2), if one runs.
/// Dropped with the heap: the drop takes every page left and waits until the sweeper thread
/// is done with its page, so the sweeper never touches the cage after the heap is gone.
struct ConcurrentSweep(Option<std::sync::Arc<crate::parallel::Job>>);

impl Drop for ConcurrentSweep {
    fn drop(&mut self) {
        if let Some(job) = self.0.take() {
            job.claims.close();
            job.claims.wait_settled();
        }
    }
}

impl Inner {
    /// Gives the pages that this GC queued to the sweeper thread, if the concurrent sweep is
    /// on ([`crate::parallel::sweeper_on`]) and the GC queued at least
    /// [`crate::parallel::SWEEP_START_PAGES`] pages (one under a GC-stress GC that uses the
    /// parallel paths; never under another GC-stress GC). `check`: the job sweeps with the
    /// verifier's checks (the verify after this GC joins it at once). False: the caller queues
    /// the pages for the lazy sweep.
    fn start_concurrent_sweep(
        &mut self,
        pages: &[usize],
        shape_pages: &[usize],
        check: bool,
        stress: bool,
    ) -> bool {
        debug_assert!(self.concurrent.0.is_none(), "the GC joined the last sweep");
        let n = pages.len() + shape_pages.len();
        // The other GC-stress GCs sweep lazily: the verify joins a job at once, so a job
        // gains nothing there and costs a wake per allocation (measured: a GC-stress test262
        // subset took 59 s of system time with these jobs, 16 s without).
        let least = if stress {
            1
        } else if self.s.gc_stress > 0 {
            return false;
        } else {
            crate::parallel::sweep_start_pages()
        };
        if n < least || !crate::parallel::sweeper_on() {
            return false;
        }
        let list = pages.iter().chain(shape_pages).map(|&i| i as u32).collect();
        let job = std::sync::Arc::new(crate::parallel::Job::new(
            self.mem.base(),
            &self.kinds,
            self.s.generational,
            self.s.zap,
            check,
            list,
        ));
        if !crate::parallel::publish(&job) {
            return false;
        }
        self.concurrent.0 = Some(job);
        #[cfg(test)]
        {
            self.jobs += 1;
        }
        true
    }

    /// The lazy sweep's step when a concurrent sweep runs: files the pages that the sweeper
    /// thread has swept, then sweeps pages of the job here until one of the wanted space
    /// (`shape`: the shape region) is recyclable. True if such a page is now in its
    /// recyclable list. Ends the job once every page is taken and the sweeper thread is done.
    #[cold]
    #[inline(never)]
    fn sweep_from_job(&mut self, shape: bool) -> bool {
        let Some(job) = self.concurrent.0.clone() else {
            return false;
        };
        if self.file_done(&job, shape) {
            return true;
        }
        while let Some(i) = job.claims.claim() {
            let idx = job.pages[i] as usize;
            let t = crate::phase::lazy_start();
            let swept = self.sweep_page(idx);
            crate::phase::lazy_end(t);
            if swept == Swept::Recyclable && self.file_recyclable(idx) == shape {
                return true;
            }
        }
        if !job.claims.settled() {
            return false;
        }
        let got = self.file_done(&job, shape);
        self.concurrent.0 = None;
        self.take_job_counts(&job, &mut Vec::new());
        got
    }

    /// Puts recyclable page `idx` in the recyclable list of its space; true for the shape
    /// region.
    fn file_recyclable(&mut self, idx: usize) -> bool {
        let shape = self.mem.is_shape_chunk(idx);
        if shape {
            self.shape_recyclable.push(idx);
        } else {
            self.recyclable.push(idx);
        }
        shape
    }

    /// Files the results of the pages that the sweeper thread swept: a recyclable page goes
    /// to its recyclable list, a free page back to the chunk pool (only the heap's thread
    /// changes `Memory`). True if a page of the wanted space was filed. Raises a panic of the
    /// sweeper thread again here.
    fn file_done(&mut self, job: &crate::parallel::Job, shape: bool) -> bool {
        let mut done = Vec::new();
        job.take_done(&mut done);
        #[cfg(test)]
        {
            self.sweeper_pages += done.len() as u64;
        }
        let mut got = false;
        for (idx, swept) in done {
            let idx = idx as usize;
            match swept {
                Swept::Free => self.mem.free_small_page(idx),
                Swept::Recyclable => got |= self.file_recyclable(idx) == shape,
                Swept::Full => {}
            }
        }
        if let Some(p) = job.take_panic() {
            std::panic::resume_unwind(p);
        }
        got
    }

    /// Adds the sweeper thread's counts of `job` to the stats; returns its kept cells (the
    /// checked sweep) and appends its errors.
    fn take_job_counts(&mut self, job: &crate::parallel::Job, errors: &mut Vec<String>) -> usize {
        let (cells, bytes, kept) = job.take_counts(errors);
        self.stats.freed_cells += cells;
        self.stats.freed_bytes += bytes;
        kept
    }

    /// Ends the concurrent sweep `job` (a copy of `concurrent`): sweeps every page left here
    /// (`CHECK`: with the verifier's checks), waits until the sweeper thread is done with its
    /// page, takes the job off `concurrent`, then files the sweeper's pages. Returns the cells
    /// kept (both threads; `CHECK`). The job stays registered until the wait: if a size
    /// function panics here, the next join and the heap's drop still wait for the sweeper.
    fn join_job<const CHECK: bool>(
        &mut self,
        job: &crate::parallel::Job,
        errors: &mut Vec<String>,
    ) -> usize {
        debug_assert!(!CHECK || job.check(), "a checked sweep joins a checked job");
        #[cfg(test)]
        if crate::parallel::test_controls::SWEEPER_FIRST.get() {
            let t0 = std::time::Instant::now();
            let ten = std::time::Duration::from_secs(10);
            while !job.claims.taken() && !job.panicked() && t0.elapsed() < ten {
                std::thread::yield_now();
            }
        }
        let mut kept = 0;
        while let Some(i) = job.claims.claim() {
            let idx = job.pages[i] as usize;
            if self.sweep_page_with::<CHECK>(idx, errors, &mut kept) == Swept::Recyclable {
                self.file_recyclable(idx);
            }
        }
        job.claims.wait_settled();
        self.concurrent.0 = None;
        // The counts first: `file_done` raises a panic of the sweeper thread.
        let mut sweeper_errors = Vec::new();
        kept += self.take_job_counts(job, &mut sweeper_errors);
        if CHECK {
            errors.append(&mut sweeper_errors);
        }
        self.file_done(job, false);
        kept
    }
}

/// VO words per block in the sweep's empty-block test.
const SKIP_WORDS: usize = 8;
const _: () = assert!(BITMAP_WORDS.is_multiple_of(SKIP_WORDS));

/// Bitmap bits per line, lines per bitmap word, and the bits of line 0 of a word
/// (`Inner::mark_live_lines`).
const GRANULES_PER_LINE: usize = LINE_SIZE / GRANULE;
const LINES_PER_WORD: usize = 64 / GRANULES_PER_LINE;
const LINE_BITS: u64 = u64::MAX >> (64 - GRANULES_PER_LINE);
const _: () =
    assert!(64 % GRANULES_PER_LINE == 0 && BITMAP_WORDS * LINES_PER_WORD == LINES_PER_PAGE);

/// True if the VO words `[w, w + SKIP_WORDS)` at `vo` are all 0. Plain loads, so the test
/// vectorizes.
#[inline(always)]
fn block_is_empty(vo: *const u64, w: usize) -> bool {
    let mut any = 0u64;
    for i in w..w + SKIP_WORDS {
        // SAFETY: `vo` is the VO bitmap of a committed page (BITMAP_WORDS words, 8-aligned,
        // with the reservation's provenance) and `i < BITMAP_WORDS`. Only the thread that
        // sweeps the page writes it, and no write runs during this read.
        any |= unsafe { vo.add(i).read() };
    }
    any == 0
}

/// A checked sweep's error about small page `idx`.
#[cold]
fn sweep_error(errors: &mut Vec<String>, idx: usize, msg: core::fmt::Arguments<'_>) {
    crate::trace::record_error(
        errors,
        crate::trace::Context::Root("page"),
        format_args!("small page {idx}: {msg}"),
    );
}

/// The next run of free lines in `page`, from line `*line` on, marked used. Leaves `*line` after
/// the run (at `LINES_PER_PAGE` when there is none). Returns the run's (start, end) addresses.
fn next_free_run(page: Page, line: &mut usize) -> Option<(usize, usize)> {
    let mut l = *line;
    while l < LINES_PER_PAGE && page.line_used(l) {
        l += 1;
    }
    if l >= LINES_PER_PAGE {
        *line = LINES_PER_PAGE;
        return None;
    }
    let start = l;
    while l < LINES_PER_PAGE && !page.line_used(l) {
        l += 1;
    }
    *line = l;
    // The run is handed out: its lines count as used from now on, so the line marks cover
    // every cell placed in it until the next walk of the page sets them from the live cells
    // (an S1 sweep keeps the line marks of a page with no dead cell, `sweep_page_with`).
    // SAFETY: lines start..l lie inside the line-mark array of this committed page.
    unsafe { page.line_marks().add(start).write_bytes(1, l - start) };
    Some((page.addr() + start * LINE_SIZE, page.addr() + l * LINE_SIZE))
}

/// A run of free lines of at least `size` bytes in `page`, marked used as [`next_free_run`] marks it:
/// its (start, end) addresses. Such a run holds a line whose number is a multiple of its length in
/// lines, so the search reads one line mark in that many.
fn long_free_run(page: Page, size: usize) -> Option<(usize, usize)> {
    let lines = size.div_ceil(LINE_SIZE);
    // The lines before `from` are in no run that is long enough.
    let mut from = FIRST_LINE;
    for probe in (0..LINES_PER_PAGE).step_by(lines) {
        if probe < from || page.line_used(probe) {
            continue;
        }
        let used = |l: &usize| page.line_used(*l);
        let start = (from..probe).rev().find(used).map_or(from, |l| l + 1);
        let end = (probe..LINES_PER_PAGE).find(used).unwrap_or(LINES_PER_PAGE);
        if end - start >= lines {
            // SAFETY: lines start..end lie inside the line-mark array of this committed page.
            unsafe { page.line_marks().add(start).write_bytes(1, end - start) };
            return Some((
                page.addr() + start * LINE_SIZE,
                page.addr() + end * LINE_SIZE,
            ));
        }
        from = end;
    }
    None
}

/// The cap of the S1 budget where it is more than half the old bytes (`s1_budget`; LEVER-7,
/// M8-P4, Codex r1). Before a minor GC the heap holds the old bytes plus the budget, and the
/// dead young bytes count until the sweep. A budget of all the old bytes (LEVER-7 alone) makes
/// that peak twice the old bytes, not 3/2 of them (the rule before LEVER-7), with no bound:
/// with `max_heap_bytes` unset (the default) only the OS stops it, and a Linux commit with
/// MAP_NORESERVE does not fail. With the cap the peak is at most 36 MiB above the old rule
/// (at 72 MiB of old bytes), and from 144 MiB of old bytes on the budget is half the old bytes
/// again. 72 MiB is the largest young generation of V8's non-moving minor GC (MinorMS). Every
/// budget GC of octane-typescript asks for less (65 MiB at most), so it keeps the LEVER-7 gain.
/// This cap bounds the base term only: above [`S1_KNEE`] the GC-BUDGET term of [`s1_budget`]
/// can be larger, up to [`S1_GROW_CAP`].
pub(crate) const MAX_S1_BUDGET: usize = 72 << 20;

/// The old bytes above which the S1 budget grows 5 times as fast as the old bytes
/// ([`s1_budget`]; GC-BUDGET, M13-P1).
pub(crate) const S1_KNEE: usize = 12 << 20;
/// The cap of the faster S1 growth above [`S1_KNEE`] ([`s1_budget`]; GC-BUDGET, M13-P1).
pub(crate) const S1_GROW_CAP: usize = 144 << 20;

/// The S1 budget after a GC (`Inner::after_gc`). The base is `max(initial, min(old bytes,
/// MAX_S1_BUDGET), old bytes / 2)` (LEVER-7). Up to [`S1_KNEE`] (12 MiB) of old bytes the
/// budget is the base. Above it the budget is `max(base, min(12 MiB + 5 x (old bytes - 12
/// MiB), 144 MiB))` (GC-BUDGET, M13-P1: arm B1 of the A/B read, decisions-log row
/// M13-P1-GC-VERDICT). A minor GC sweeps every page and traces the logged old hosts again, so
/// a larger budget runs fewer of them: octane-typescript runs 6 GCs, not 12, on x86-64.
///
/// The bound: from 38.4 MiB to 288 MiB of old bytes the budget is 144 MiB, so below 288 MiB of
/// old bytes (base alone: below 144 MiB) the heap holds at most the old bytes + 144 MiB before a
/// minor GC (72 MiB with the base alone), and a major GC that a low-survival minor GC set pending
/// (`next_major`) waits for at most 144 MiB more (72 MiB); above that the budget is old bytes / 2.
pub(crate) fn s1_budget(initial: usize, old_bytes: usize) -> usize {
    let base = old_bytes.min(MAX_S1_BUDGET).max(old_bytes / 2).max(initial);
    if old_bytes <= S1_KNEE {
        return base;
    }
    // Above the knee the budget grows 5 times as fast as the old bytes, up to the cap.
    let grow = (old_bytes - S1_KNEE)
        .saturating_mul(5)
        .saturating_add(S1_KNEE)
        .min(S1_GROW_CAP);
    base.max(grow)
}

/// Request passed to [`Heap::collect_kind`] / [`Heap::collect_phased`].
#[derive(Clone, Copy, Debug)]
struct GcReq {
    kind: GcKind,
    /// Trim the free small-page cache to its floor of 4 MiB instead of adapting to `budget`.
    trim: bool,
    /// It runs at a quiet point ([`Heap::quiet_point`]).
    quiet: bool,
    /// It runs between two turns of an event loop ([`Heap::end_turn`]).
    turn: bool,
}

impl GcReq {
    const TRIM_MAJOR: Self = Self {
        kind: GcKind::Major,
        trim: true,
        quiet: false,
        turn: false,
    };
    const TRIM_MINOR: Self = Self {
        kind: GcKind::Minor,
        trim: true,
        quiet: false,
        turn: false,
    };

    const fn auto(kind: GcKind) -> Self {
        Self {
            kind,
            trim: false,
            quiet: false,
            turn: false,
        }
    }

    const fn quiet(kind: GcKind) -> Self {
        Self {
            kind,
            trim: false,
            quiet: true,
            turn: false,
        }
    }

    const fn turn(kind: GcKind) -> Self {
        Self {
            kind,
            trim: false,
            quiet: true,
            turn: true,
        }
    }
}

impl Heap {
    /// Every GC runs here: [`Heap::collect_scanning`] with the clock of the GC phase stats
    /// (phase.rs, R35 F5). With the switch off (the default) it reads one thread-local flag and
    /// nothing else. With it on, it reads the young bytes and the old bytes before the GC, and
    /// adds the GC to this thread's record after it. In a minor GC the old bytes grow by the
    /// promoted bytes and by nothing else (`Inner::after_gc`), so their growth is the promoted
    /// bytes, without the cells of [`Heap::never_dies`]. No borrow of the heap is held across the GC.
    fn collect_phased(&self, scan: Scan, req: GcReq) {
        let mut clock = crate::phase::Clock::start();
        let before = clock.on().then(|| {
            let inner = self.inner.borrow();
            (inner.allocated_since_gc, inner.old_bytes)
        });
        self.collect_scanning(scan, req, &mut clock);
        if let Some((young, old_before)) = before {
            let inner = self.inner.borrow();
            let minor = inner.stats.last_minor;
            let promoted = if minor {
                inner.old_bytes.saturating_sub(old_before)
            } else {
                0
            };
            clock.finish(minor, young, inner.stats.last_marked_bytes, promoted);
            let committed = inner.mem.committed_bytes();
            crate::phase::log_sizes(old_before + young, inner.old_bytes, committed);
        }
    }
}

/// Per-thread count of pages that an S1 sweep did not walk (no dead cell), for the tests only.
#[cfg(test)]
pub(crate) mod sweep_counter {
    use std::cell::Cell;

    std::thread_local! {
        static SKIPPED: Cell<u64> = const { Cell::new(0) };
    }

    pub(crate) fn bump() {
        SKIPPED.with(|c| c.set(c.get() + 1));
    }

    /// Pages skipped on this thread so far.
    pub(crate) fn skipped() -> u64 {
        SKIPPED.with(Cell::get)
    }
}

#[cfg(test)]
impl Heap {
    /// True if a cell starting at `addr` survived the last GC, without sweeping: on a page that
    /// waits for its lazy sweep, the mark bit decides. A concurrent sweep is ended first (its
    /// pages are being swept on another thread).
    pub(crate) fn live_after_gc(&self, addr: usize) -> bool {
        use crate::memory::Chunk;
        self.end_concurrent_sweep();
        let inner = self.inner.borrow();
        let Some(idx) = inner.mem.chunk_index(addr) else {
            return false;
        };
        match inner.mem.chunk(idx) {
            Chunk::Small => {
                let page = inner.mem.page(idx);
                if addr - page.addr() < FIRST_CELL_OFFSET || !page.vo(addr) {
                    return false;
                }
                let queued =
                    inner.sweep_queue.contains(&idx) || inner.shape_sweep_queue.contains(&idx);
                !queued || page.is_marked(addr)
            }
            Chunk::LargeHead { .. } => crate::trace::cell_start(&inner.mem, addr).is_some(),
            _ => false,
        }
    }

    /// Live cells in the shape region (VO bits after a full sweep).
    pub(crate) fn shape_region_cells(&self) -> usize {
        let mut inner = self.inner.borrow_mut();
        inner.finish_sweeping();
        let mem = &inner.mem;
        mem.small_pages()
            .filter(|&i| mem.is_shape_chunk(i))
            .map(|i| {
                let page = mem.page(i);
                (0..BITMAP_WORDS)
                    .map(|w| page.vo_word(w).load(Relaxed).count_ones() as usize)
                    .sum::<usize>()
            })
            .sum()
    }

    /// Small pages still waiting for the lazy sweep.
    pub(crate) fn unswept_pages(&self) -> usize {
        let inner = self.inner.borrow();
        inner.sweep_queue.len() + inner.shape_sweep_queue.len()
    }

    /// Ends the concurrent sweep of the last GC, if one runs (every page of it swept); the
    /// lazy sweep queues stay.
    pub(crate) fn end_concurrent_sweep(&self) {
        let mut inner = self.inner.borrow_mut();
        if let Some(job) = inner.concurrent.0.clone() {
            inner.join_job::<false>(&job, &mut Vec::new());
        }
    }

    /// A concurrent sweep runs (the last GC gave its pages to the sweeper thread).
    pub(crate) fn sweeping_concurrently(&self) -> bool {
        self.inner.borrow().concurrent.0.is_some()
    }

    /// The pages that the lazy sweep has queued, and the swept pages with free lines.
    pub(crate) fn queued_and_recyclable(&self) -> (usize, usize) {
        let inner = self.inner.borrow();
        (inner.sweep_queue.len(), inner.recyclable.len())
    }

    /// Waits (at most 10 s) until the sweeper thread has taken and swept every page of the
    /// concurrent sweep; false if none runs or the time ran out.
    pub(crate) fn wait_for_sweeper(&self) -> bool {
        let Some(job) = self.inner.borrow().concurrent.0.clone() else {
            return false;
        };
        let t0 = std::time::Instant::now();
        while !(job.claims.taken() && job.claims.settled()) {
            if t0.elapsed() > std::time::Duration::from_secs(10) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        true
    }

    /// Pages the sweeper thread swept for this heap so far (filed by the heap's thread).
    pub(crate) fn sweeper_pages(&self) -> u64 {
        self.inner.borrow().sweeper_pages
    }

    /// Concurrent sweeps this heap started so far.
    pub(crate) fn concurrent_jobs(&self) -> u64 {
        self.inner.borrow().jobs
    }

    /// The GC policy's state now (`Inner::after_gc`; tests: the GC phase stats change none
    /// of it).
    pub(crate) fn policy_state(&self) -> PolicyState {
        let inner = self.inner.borrow();
        PolicyState {
            budget: inner.budget,
            allocated_since_gc: inner.allocated_since_gc,
            old_bytes: inner.old_bytes,
            major_limit: inner.major_limit,
            next_major: inner.next_major,
            high_survival: inner.high_survival,
            probe_skips: inner.probe_skips,
            skips_left: inner.skips_left,
            quiet: inner.quiet,
        }
    }
}

/// The GC policy's fields of a heap (tests only, [`Heap::policy_state`]).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PolicyState {
    pub(crate) budget: usize,
    pub(crate) allocated_since_gc: usize,
    pub(crate) old_bytes: usize,
    pub(crate) major_limit: usize,
    pub(crate) next_major: bool,
    pub(crate) high_survival: bool,
    pub(crate) probe_skips: u32,
    pub(crate) skips_left: u32,
    pub(crate) quiet: QuietPolicy,
}

/// `HeapConfig::near_limit` (H23): both allocation entries call it once before they give
/// OutOfMemory; a higher result raises the limit and the allocation retries once.
#[cfg(test)]
mod near_limit_tests {
    use core::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use super::*;
    use crate::layout::PAGE_SIZE;
    use crate::tests::{LEAF, NODE, NODE_HEADER, test_heap};

    /// A large NODE (LOS) of more than one page.
    const BIG_SLOTS: usize = 40_000;

    fn big_node(heap: &Heap) -> Result<CellPtr, AllocError> {
        let c = heap.alloc(NODE, NODE_HEADER + 8 * BIG_SLOTS)?;
        // SAFETY: a new NODE cell; its meta word is written before the next GC point.
        unsafe { c.field::<u64>(8).write(BIG_SLOTS as u64) };
        Ok(c)
    }

    static RAISED: AtomicUsize = AtomicUsize::new(0);

    fn raise_to_four_pages(committed: usize, limit: usize) -> usize {
        RAISED.fetch_add(1, SeqCst);
        assert_eq!(limit, PAGE_SIZE);
        assert!(committed <= limit);
        4 * PAGE_SIZE
    }

    #[test]
    fn a_raised_limit_lets_the_allocation_retry() {
        let heap = test_heap(|c| {
            c.max_heap_bytes = PAGE_SIZE;
            c.near_limit = Some(raise_to_four_pages);
        });
        let big = big_node(&heap).expect("the callback raised the limit");
        assert_eq!(RAISED.load(SeqCst), 1, "called once");
        assert_eq!(heap.max_heap_bytes(), 4 * PAGE_SIZE);
        assert!(heap.stats().committed_bytes > PAGE_SIZE);
        assert!(heap.is_cell(big.addr()));
        // Room is left under the new limit: no second call.
        heap.alloc(LEAF, 24).expect("a leaf fits");
        assert_eq!(RAISED.load(SeqCst), 1);
    }

    static KEPT: AtomicUsize = AtomicUsize::new(0);

    fn keep_the_limit(_committed: usize, limit: usize) -> usize {
        KEPT.fetch_add(1, SeqCst);
        limit
    }

    #[test]
    fn a_kept_limit_gives_out_of_memory_after_one_call() {
        let heap = test_heap(|c| {
            c.max_heap_bytes = PAGE_SIZE;
            c.near_limit = Some(keep_the_limit);
        });
        assert_eq!(big_node(&heap).err(), Some(AllocError::OutOfMemory));
        assert_eq!(KEPT.load(SeqCst), 1, "once per failed allocation");
        assert_eq!(big_node(&heap).err(), Some(AllocError::OutOfMemory));
        assert_eq!(KEPT.load(SeqCst), 2);
        assert_eq!(heap.max_heap_bytes(), PAGE_SIZE);
        // An allocation that fits never calls it.
        heap.alloc(LEAF, 24).expect("a leaf fits");
        assert_eq!(KEPT.load(SeqCst), 2);
    }

    static SHAPE_RAISED: AtomicUsize = AtomicUsize::new(0);

    fn raise_by_one_page(_committed: usize, limit: usize) -> usize {
        SHAPE_RAISED.fetch_add(1, SeqCst);
        limit + PAGE_SIZE
    }

    fn no_trace(_: CellPtr, _: &mut Tracer<'_>) {}

    /// The shape entry: an ordinary rooted page fills the limit, so the first shape page
    /// needs the callback.
    #[test]
    fn alloc_shape_calls_it_too() {
        const SHAPE: KindId = KindId::new(20).unwrap();
        let heap = test_heap(|c| {
            c.shape_space_bytes = 1 << 20;
            c.max_heap_bytes = PAGE_SIZE;
            c.near_limit = Some(raise_by_one_page);
        });
        heap.register_kind_in(
            SHAPE,
            CellKind {
                name: "test-shape",
                size: CellSize::Fixed(24),
                trace: no_trace,
            },
            Space::Shape,
        )
        .unwrap();
        let leaf = heap.alloc(LEAF, 24).expect("the first page");
        let root = heap.new_global(leaf.to_value());
        assert_eq!(heap.stats().committed_bytes, PAGE_SIZE);
        let s = heap
            .alloc_shape(SHAPE, 24)
            .expect("the callback raised the limit");
        assert_eq!(SHAPE_RAISED.load(SeqCst), 1);
        assert_eq!(heap.max_heap_bytes(), 2 * PAGE_SIZE);
        assert_eq!(heap.stats().shape_pages, 1);
        assert!(heap.is_cell(s.addr()));
        heap.drop_global(root);
    }
}

// ---- outside bytes: memory of the owner that counts as heap memory ----

impl Heap {
    /// Counts bytes that the owner of the heap is about to take outside of it as committed bytes of
    /// the heap: `want` bytes, or `least` if the limit has no room for `want`. Gives the bytes that
    /// it counted; 0: no room for `least` either.
    ///
    /// For memory that a script fills as it fills the heap (the VM's job queue), so
    /// [`Heap::max_heap_bytes`] bounds both together. With no room it takes the steps of an
    /// allocation (H23): a full collection, the full sweep, then one call of
    /// [`HeapConfig::near_limit`], which hears both kinds of bytes in one sum. (External bytes,
    /// [`Heap::add_external_bytes`], are bytes that cells keep alive. They never fail.)
    ///
    /// ```text
    ///   committed  |--- pages and large objects ---|-- outside --|      limit
    /// ```
    ///
    /// This is a GC point: it may collect before it returns. It must not run inside a GC.
    pub fn commit_outside(&self, want: usize, least: usize) -> usize {
        debug_assert!(0 < least && least <= want);
        // GC-stress: it counts as one allocation, so stress runs reach a GC here.
        let stress = {
            let mut inner = self.inner.borrow_mut();
            (inner.s.gc_stress > 0)
                .then(|| inner.gc_trigger(0))
                .flatten()
        };
        if let Some(kind) = stress {
            self.collect_kind(GcReq::auto(kind));
        }
        let mut collected = stress == Some(GcKind::Major);
        let (mut swept, mut asked) = (false, false);
        loop {
            for n in [want, least] {
                if self.inner.borrow_mut().mem.commit_outside(n) {
                    return n;
                }
            }
            if !collected {
                self.collect();
                collected = true;
            } else if !swept && self.inner.borrow_mut().sweep_before_out_of_memory() {
                swept = true;
            } else if !asked && self.near_limit_raised() {
                asked = true;
            } else {
                return 0;
            }
        }
    }

    /// The owner gave `n` bytes of [`Heap::commit_outside`] back. No GC.
    pub fn release_outside(&self, n: usize) {
        self.inner.borrow_mut().mem.release_outside(n);
    }

    /// Allocates a cell of `kind` with `size` bytes (word0 included). The cell is WHITE, its
    /// ShapeId is 0, and every word after word0 holds `undefined`. The caller sets the
    /// ShapeId and the fields that the kind's size and trace functions read before the next
    /// GC point (no barrier needed: elision E2).
    ///
    /// For a kind with a fixed size, `size` must round to that size
    /// ([`AllocError::WrongSize`] otherwise). A [`Space::Shape`] kind is not in this entry's
    /// table, so it gives [`AllocError::UnknownKind`]: use [`Heap::alloc_shape`].
    ///
    /// This is a GC point: it may collect before it returns.
    #[inline(always)]
    pub fn alloc(&self, kind: KindId, size: usize) -> Result<CellPtr, AllocError> {
        match self.alloc_word(kind, size) {
            Some(c) => Ok(c),
            None => Err(self.alloc_error(kind, size)),
        }
    }

    /// Why [`Heap::alloc_word`] gave no cell of `kind` with `size` bytes.
    #[cold]
    #[inline(never)]
    fn alloc_error(&self, kind: KindId, size: usize) -> AllocError {
        let kind_size = self.kind_sizes[kind.get() as usize].get();
        match cell_size_for(size) {
            _ if kind_size == NOT_REGISTERED => AllocError::UnknownKind(kind),
            None => AllocError::TooLarge,
            Some(size) if kind_size != DYNAMIC_SIZE && kind_size != size => {
                AllocError::WrongSize(kind)
            }
            Some(_) => AllocError::OutOfMemory,
        }
    }
}

/// [`Heap::commit_outside`]: the limit bounds the heap and the outside bytes together, and the steps
/// of an allocation come before a "no room".
#[cfg(test)]
mod outside_bytes_tests {
    use core::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use super::*;
    use crate::layout::PAGE_SIZE;
    use crate::tests::{LEAF, NODE, NODE_HEADER, clear_stack, test_heap};

    /// A dead large NODE of a bit less than `pages` pages. Out of line, so no register and no slot of
    /// the test keeps its address (the scan of the stack is conservative).
    #[inline(never)]
    fn large(heap: &Heap, pages: usize) -> Result<(), AllocError> {
        let slots = (pages * PAGE_SIZE - 8192) / 8;
        let c = heap.alloc(NODE, NODE_HEADER + 8 * slots)?;
        // SAFETY: a new NODE cell; its meta word is written before the next GC point.
        unsafe { c.field::<u64>(8).write(slots as u64) };
        Ok(())
    }

    #[test]
    fn they_count_against_the_limit() {
        let heap = test_heap(|c| c.max_heap_bytes = 4 * PAGE_SIZE);
        let leaf = heap.alloc(LEAF, 24).expect("the first page");
        let root = heap.new_global(leaf.to_value());
        assert_eq!(heap.commit_outside(2 * PAGE_SIZE, 1), 2 * PAGE_SIZE);
        assert_eq!(heap.stats().committed_bytes, 3 * PAGE_SIZE);
        // No room for the wish: the least part.
        assert_eq!(heap.commit_outside(2 * PAGE_SIZE, PAGE_SIZE), PAGE_SIZE);
        assert_eq!(heap.stats().collections, 0, "there was room for it");
        // The limit is full: nothing is counted, and the heap gets no page either.
        assert_eq!(heap.commit_outside(usize::MAX, 1), 0);
        assert_eq!(heap.stats().committed_bytes, 4 * PAGE_SIZE);
        assert_eq!(heap.stats().collections, 1, "it collects first");
        assert_eq!(large(&heap, 1), Err(AllocError::OutOfMemory));
        heap.release_outside(3 * PAGE_SIZE);
        large(&heap, 1).expect("room again");
        heap.drop_global(root);
    }

    /// Dead cells and cached pages make room before the callback is asked.
    #[test]
    fn a_collection_makes_room() {
        // Miri writes a cell word by word: with 4 pages in each cell the test takes 20 minutes.
        let pages = if cfg!(miri) { 1 } else { 4 };
        let heap = test_heap(|c| c.max_heap_bytes = 4 * pages * PAGE_SIZE);
        for _ in 0..3 {
            large(&heap, pages).expect("a large node");
        }
        assert!(heap.stats().committed_bytes > 2 * pages * PAGE_SIZE);
        assert_eq!(heap.stats().collections, 0);
        clear_stack();
        let n = 3 * pages * PAGE_SIZE;
        assert_eq!(heap.commit_outside(n, n), n);
        assert_eq!(heap.stats().collections, 1);
        heap.verify().expect("a sound heap");
    }

    /// WARM-PAGES: a heap keeps the same free pages with and without outside bytes, also when both
    /// together pass the most bytes that it keeps.
    #[test]
    #[cfg_attr(miri, ignore = "allocates > 8 MiB")]
    fn they_do_not_change_the_pages_that_the_heap_keeps() {
        let cached = |outside: usize| {
            let heap = test_heap(|_| {});
            let mut inner = heap.inner.borrow_mut();
            let mem = &mut inner.mem;
            if outside > 0 {
                assert!(mem.commit_outside(outside));
            }
            let mut counts = Vec::new();
            for _ in 0..3 {
                let pages: Vec<usize> = (0..40).map(|_| mem.alloc_small_page().unwrap()).collect();
                mem.update_keep_peak();
                mem.set_max_cached_pages(1);
                pages.iter().for_each(|&i| mem.free_small_page(i));
                counts.push(mem.cached_pages());
            }
            if outside > 0 {
                mem.release_outside(outside);
                counts.push(mem.cached_pages());
                assert_eq!(mem.committed_bytes(), mem.cached_bytes());
            } else {
                counts.push(mem.cached_pages());
            }
            mem.trim_cache();
            counts.push(mem.cached_pages());
            counts
        };
        let without = cached(0);
        assert!(without[2] >= 40, "{without:?}");
        for outside in [
            PAGE_SIZE,
            crate::memory::MAX_KEEP_PEAK,
            4 * crate::memory::MAX_KEEP_PEAK,
        ] {
            assert_eq!(cached(outside), without, "{outside}");
        }
    }

    /// The same with large cells that never die ([`Heap::never_dies`]).
    #[test]
    #[cfg_attr(miri, ignore = "commits 257 MiB")]
    fn nor_do_cells_that_never_die() {
        let cached = |lasting: usize| {
            let heap = test_heap(|c| c.huge_pages = false);
            if lasting > 0 {
                // (its slots stay unwritten: nothing marks or reads them)
                let mut inner = heap.inner.borrow_mut();
                inner.alloc_large(lasting, Fill::Zero).expect("room");
                inner.mem.outlast(lasting);
            }
            let mut inner = heap.inner.borrow_mut();
            let mem = &mut inner.mem;
            let turn = |_| {
                let pages: Vec<usize> = (0..40).map(|_| mem.alloc_small_page().unwrap()).collect();
                mem.update_keep_peak();
                mem.set_max_cached_pages(1);
                pages.iter().for_each(|&i| mem.free_small_page(i));
                mem.cached_pages()
            };
            (0..3).map(turn).collect::<Vec<_>>()
        };
        let without = cached(0);
        assert!(without[2] >= 40, "{without:?}");
        for lasting in [PAGE_SIZE, crate::memory::MAX_KEEP_PEAK + PAGE_SIZE] {
            assert_eq!(cached(lasting), without, "{lasting}");
        }
    }

    static RAISED: AtomicUsize = AtomicUsize::new(0);

    fn raise_by_one_page(committed: usize, limit: usize) -> usize {
        RAISED.fetch_add(1, SeqCst);
        // The outside bytes are in the sum.
        assert_eq!((committed, limit), (2 * PAGE_SIZE, 2 * PAGE_SIZE));
        limit + PAGE_SIZE
    }

    #[test]
    fn the_near_limit_callback_is_asked_once() {
        let heap = test_heap(|c| {
            c.max_heap_bytes = 2 * PAGE_SIZE;
            c.near_limit = Some(raise_by_one_page);
        });
        assert_eq!(heap.commit_outside(2 * PAGE_SIZE, 1), 2 * PAGE_SIZE);
        assert_eq!(RAISED.load(SeqCst), 0);
        assert_eq!(heap.commit_outside(4 * PAGE_SIZE, PAGE_SIZE), PAGE_SIZE);
        assert_eq!(RAISED.load(SeqCst), 1);
        assert_eq!(heap.max_heap_bytes(), 3 * PAGE_SIZE);
    }
}

// ---- the external-bytes input (typedarray design §5.4) ----

/// The external-bytes input of the heap: the off-heap bytes that heap cells keep alive. Its
/// first user is the VM's BufferTable (typedarray design TA-D4, §5.1): the committed bytes of
/// the resizable ArrayBuffer and SharedArrayBuffer stores, which its weak source frees when
/// the buffer dies. A loop that makes such buffers then runs GCs, as a loop that makes cells
/// does.
///
/// ```text
/// add_external_bytes(n)       a GC point; never from a trace function, root or weak source
///   GC-stress on: counts as one allocation (the stress GC runs first)
///   bytes + n > limit         --> a major GC first (the trigger)
///   bytes += n                (never fails, except an overflow of the count: TooLarge)
/// remove_external_bytes(n)    no GC and no borrow: a weak source may call it
///   bytes -= n
/// limit, set by the first add after each major GC from the bytes b and the committed heap
///   bytes c then (I = the initial budget, M = max_heap_bytes):
///     min(2 * max(I, b), M - c)   at most the room that M leaves next to the heap ...
///     max(that, b + I)            ... but at least I bytes above b: no GC on every add
/// ```
///
/// The first term has the form of the major-GC bound of the S1 policy (`Inner::after_gc`):
/// between two major GCs the external bytes grow by at most the larger of the initial budget
/// and the external bytes left after the first. The second counts the external bytes against
/// `max_heap_bytes`: when the heap and the external bytes together reach it, a major GC
/// runs; if they stay above it, the next one runs after `I` more bytes. The heap limit
/// itself still bounds only the heap's commits (H23): an add never fails for it. The limit
/// is set at the first add after a major GC, so it reads the bytes that the GC's weak
/// sources (or the frees right after it) removed. A minor GC sets no limit: an old buffer
/// dies only in a major GC. The fields are `Cell`s outside [`Heap::inner`], so a weak source
/// can remove bytes while the GC holds `inner`.
#[derive(Debug, Default)]
struct ExternalBytes {
    /// The bytes reported now: the adds minus the removes.
    bytes: Cell<usize>,
    /// The trigger bound. 0: not set yet (no add since the heap was made).
    limit: Cell<usize>,
    /// The count of major GCs when `limit` was set.
    majors: Cell<u64>,
}

impl Heap {
    /// The external bytes reported now ([`Heap::add_external_bytes`] minus
    /// [`Heap::remove_external_bytes`]).
    pub fn external_bytes(&self) -> usize {
        self.external.bytes.get()
    }

    /// Reports `n` more off-heap bytes that heap cells keep alive (a commit of a buffer
    /// store). If the external bytes would pass the trigger bound, a major GC runs first. The
    /// bound is twice the external bytes after the last major GC (at least twice
    /// [`HeapConfig::initial_budget`]), and at most the room that
    /// [`Heap::max_heap_bytes`] leaves next to the committed heap bytes (but at least one
    /// initial budget above the external bytes, so a heap over its limit does not collect on
    /// every add). The add never fails for the heap limit, which bounds only the heap's own
    /// commits (H23); [`AllocError::TooLarge`] if the count would overflow (the count then
    /// stays as it was).
    ///
    /// Call it with the cell that will own the bytes already rooted.
    ///
    /// This is a GC point: it may collect before it returns. It must not run inside a GC.
    /// Do not hold a borrow of a weak source's state across this call (it is a GC point).
    /// Put the store in the table only after `Ok`; on `Err`, free the store.
    pub fn add_external_bytes(&self, n: usize) -> Result<(), AllocError> {
        if self.external.bytes.get().checked_add(n).is_none() {
            return Err(AllocError::TooLarge);
        }
        let mut major = false;
        // GC-stress: the report counts as one allocation, so stress runs reach this path.
        let stress = {
            let mut inner = self.inner.borrow_mut();
            if inner.s.gc_stress > 0 {
                inner.gc_trigger(0)
            } else {
                None
            }
        };
        if let Some(kind) = stress {
            self.collect_kind(GcReq::auto(kind));
            major = kind == GcKind::Major;
        }
        if !major && self.external.bytes.get() + n > self.external_limit() {
            self.collect();
        }
        // After a GC the weak sources may have removed bytes, so the count is read again.
        let bytes = self.external.bytes.get() + n;
        self.external.bytes.set(bytes);
        // The first add after a major GC sets the next bound from what is left.
        self.external_limit();
        Ok(())
    }

    /// Reports that `n` of the external bytes are gone (a buffer store was freed or
    /// decommitted). It runs no GC and takes no borrow of the heap, so the BufferTable's weak
    /// source may call it during a GC; the next bound then reads the lower count.
    ///
    /// # Panics
    /// If `n` is more than [`Heap::external_bytes`]: an add and a remove do not match.
    pub fn remove_external_bytes(&self, n: usize) {
        let bytes = self.external.bytes.get();
        assert!(
            n <= bytes,
            "remove_external_bytes({n}) with only {bytes} external bytes reported"
        );
        self.external.bytes.set(bytes - n);
    }

    /// The trigger bound of the external bytes ([`ExternalBytes`]): set again from the bytes
    /// and the committed heap bytes now if a major GC ran since it was last set. A set bound
    /// is never 0: it is at least the initial budget, which is at least a page.
    pub(crate) fn external_limit(&self) -> usize {
        let e = &self.external;
        let inner = self.inner.borrow();
        let majors = inner.stats.collections - inner.stats.minor_collections;
        if e.limit.get() == 0 || e.majors.get() != majors {
            let initial = inner.s.initial_budget;
            let b = e.bytes.get();
            let room = inner
                .mem
                .max_committed()
                .saturating_sub(inner.mem.committed_bytes());
            let limit = initial
                .max(b)
                .saturating_mul(2)
                .min(room)
                .max(b.saturating_add(initial));
            e.limit.set(limit);
            e.majors.set(majors);
        }
        e.limit.get()
    }
}

// ---- the budget GC at a poll (GC-AT-POLL) -----------------------------------------------------

/// The part of the budget that the allocations may go on past the trigger while a GC waits for a
/// poll. Then the GC runs in place, so a long loop of a builtin (`JSON.parse`, a sort) with no
/// poll keeps a bound: 17/16 of the budget. (est.: a sixteenth of the first budget is two pages.)
const POLL_SLACK_DIV: usize = 16;
/// The polls in a row that come again after one unit when a GC waits and the poll is no place for
/// one ([`Heap::poll_units`]): the next loop back edge is near in most programs (est.).
const POLL_RETRIES: u32 = 32;
/// The least part of a full period that [`Heap::poll_units`] gives.
const POLL_PART: i64 = 16;
/// The short periods in a row, then comes a full one. Only a full period measures the speed, and
/// only in its first units does the owner sample calls: without a bound, a program that stops
/// allocating near the trigger would have short periods, and no samples, until its next GC. A low
/// bound makes GCs late: the peak of JetStream hash-map, a mean over 128 starts, is 98 MB with 15,
/// 99 MB with 31 and 89 MB with 63 or no bound.
const POLL_SHORT: u32 = 63;

/// The state of a heap whose owner polls: a budget GC runs at a poll, where the owner has cleared
/// the dead stack, and not in the allocation that finds the trigger. The conservative scan then
/// reads no word that an old frame left in a hole of a newer one (css.rs).
///
/// ```text
///   alloc_slow: budget spent --> gc_asked, the allocation goes on --> ... --> poll: the GC
///                                  17/16 of the budget spent, or no memory, or a cell of more
///                                  than a page --> the GC in place
///   polls:  |------ full ------|------ full ------|- part -|GC|------ full ------|
///                                                ^ the trigger
/// ```
///
/// A poll cannot be called from here (the units belong to the owner), so each poll asks how many
/// units the next one is away ([`Heap::poll_units`]): the last period before the trigger is
/// shorter.
#[derive(Debug, Default)]
struct PollGc {
    on: bool,
    /// The bytes allocated since the last GC, at the last poll; `None` if that poll gave less than
    /// a full period, or a GC ran since.
    young: Option<usize>,
    /// The bytes allocated in the last full period that no GC divided.
    rate: usize,
    /// The short periods since the last full one, at most [`POLL_SHORT`].
    short: u32,
}

/// The units until the next poll: `full`, or less if the `left` bytes of the budget are spent
/// before that, with `rate` bytes in a full period. The poll then comes right after the trigger.
pub(crate) fn units_to_trigger(full: i64, left: usize, rate: usize) -> i64 {
    if left >= rate {
        return full;
    }
    // `left` is below `rate`, so the quotient is below `full`.
    let near = (full as u128 * left as u128 / rate as u128) as i64;
    (near + full / POLL_PART).clamp(1, full)
}

impl Heap {
    /// `on`: the owner of the heap polls, and calls [`Heap::collect_asked`] there when
    /// [`Heap::gc_asked`] is true. The budget GCs then wait for a poll. Off in a new heap. A GC
    /// for GC-stress, for external bytes, for lack of memory, or of an explicit call never waits.
    pub fn set_gc_at_polls(&self, on: bool) {
        self.inner.borrow_mut().poll_gc.on = on;
        self.gc_asked.set(0);
    }

    /// An allocation spent the budget, and the GC waits for a poll. One load.
    #[inline(always)]
    pub fn gc_asked(&self) -> bool {
        self.gc_asked.get() != 0
    }

    /// Runs the budget GC that waits ([`Heap::gc_asked`]), if any. The owner calls it at a poll
    /// that is a GC point, after it has cleared the dead stack below.
    ///
    /// This is a GC point: it may collect before it returns.
    pub fn collect_asked(&self) {
        if self.gc_asked() {
            let kind = self.inner.borrow().budget_kind();
            self.collect_kind(GcReq::auto(kind));
        }
    }

    /// TURN-GC: the owner is an event loop, a turn has ended, and the next one has not begun. True if
    /// the budget GC should run now, by [`Heap::collect_between_turns`].
    ///
    /// ```text
    ///   turns      [ request ][ request ][ requ|est ][ request ]      | the budget is spent
    ///   before                                  ^ GC in the allocation: the request is alive, and so
    ///                                             is what a word of its frames names
    ///   now                                         ^ GC: only what waits for a later turn is alive
    /// ```
    ///
    /// - A GC that an allocation asked for waits up to 1/16 of the budget ([`Heap::gc_asked`]): most
    ///   turns end before that.
    /// - A turn that allocates more than a page of 256 KiB may not. So if the budget is spent to three
    ///   quarters, and a turn as big as the last one would pass its end, the GC runs before that turn.
    ///
    /// Two loads and a few compares. No GC point.
    #[inline]
    pub fn end_turn(&self) -> bool {
        let due = self.inner.borrow_mut().turn_ends();
        due || self.gc_asked()
    }

    /// The budget GC of [`Heap::end_turn`]. The caller has no JS on the stack and no cell in its frame.
    ///
    /// This is a GC point.
    #[cold]
    #[inline(never)]
    pub fn collect_between_turns(&self) {
        let kind = self.inner.borrow().budget_kind();
        self.collect_kind(GcReq::turn(kind));
    }

    /// IDLE-TRIM: the owner waits for an event and has nothing to run. True if [`Heap::trim_idle`] would
    /// give pages back to the OS now, and not mark much for it: by a full GC (`Inner::idle_gc_due`), or
    /// with no GC, if the ranges that wait for the next large objects (LARGE-KEEP, `memory/kept.rs`) are
    /// more than a first budget too many, if the free pages that wait for the next budget (PAGE-BUDGET)
    /// are more than 8 MiB above 64 MiB, or if an unfinished sweep could still push cached free pages
    /// above that bound (so the owner schedules its idle trim instead of parking indefinitely).
    ///
    /// Completed pages of the concurrent sweeper are filed here first (and the job is retired once all
    /// pages are done), so the answer reflects everything the sweeper has finished so far.
    pub fn idle_trim_due(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        inner.poll_concurrent_sweep();
        let due = inner.idle_gc_due() || inner.idle_ranges_due() || inner.idle_sweep_pending();
        inner.idle_due_seen = due;
        due
    }

    /// Gives memory back for an idle owner ([`Heap::idle_trim_due`]): a major GC that sweeps every page at
    /// once (the lazy sweep would give no page back before the next allocation), or only the ranges of dead
    /// large objects and the free pages, if a GC would mark much or releasing the cache already clears the
    /// GC condition. Any completed or still-pending sweep pages that could exceed the cached-page bound are
    /// filed or swept in a bounded batch (`IDLE_SWEEP_BATCH`) before deciding what to release.
    /// A GC point.
    pub fn trim_idle(&self) {
        let mut inner = self.inner.borrow_mut();
        let due_seen = core::mem::take(&mut inner.idle_due_seen);
        inner.poll_concurrent_sweep();
        let mut did_sweep = false;
        if inner.idle_sweep_pending() {
            inner.sweep_idle_batch();
            did_sweep = true;
            if inner.idle_ranges_due() {
                let keep = inner.idle_keep();
                inner.mem.release_kept_down_to(keep);
                inner.mem.release_cached_down_to(IDLE_CACHED_PAGES);
            }
            if inner.idle_sweep_pending() {
                return;
            }
        }
        if !inner.idle_gc_due() {
            if inner.idle_ranges_due() {
                let keep = inner.idle_keep();
                inner.mem.release_kept_down_to(keep);
                inner.mem.release_cached_down_to(IDLE_CACHED_PAGES);
                return;
            }
            if did_sweep || due_seen {
                return;
            }
        } else if inner.mem.cached_bytes() > IDLE_CACHED_PAGES * PAGE_SIZE {
            inner.mem.release_cached_down_to(IDLE_CACHED_PAGES);
            if !inner.idle_gc_due() {
                return;
            }
        }
        drop(inner);
        self.collect();
        self.finish_sweeping();
    }

    /// The owner polls now and would poll again after `full` units: gives the units that it
    /// should take. Less than `full` when the budget will be spent before that (the allocation
    /// goes on as in the last full period), and when a GC waits: this poll was no place for it,
    /// so the next ones come soon. But after `POLL_SHORT` short periods in a row it is `full`.
    /// No GC point.
    pub fn poll_units(&self, full: i64) -> i64 {
        let asked = self.gc_asked.get();
        if asked != 0 {
            self.gc_asked.set(asked.saturating_add(1));
            if asked <= POLL_RETRIES {
                return 1;
            }
        }
        let mut inner = self.inner.borrow_mut();
        if !inner.poll_gc.on || inner.s.gc_stress > 0 {
            return full;
        }
        let (young, budget) = (inner.allocated_since_gc, inner.budget);
        let p = &mut inner.poll_gc;
        if let Some(last) = p.young {
            p.rate = young.saturating_sub(last);
        }
        let mut units = if asked != 0 {
            (full / POLL_PART).max(1)
        } else {
            units_to_trigger(full, budget.saturating_sub(young), p.rate)
        };
        if units < full && p.short < POLL_SHORT {
            p.short += 1;
        } else {
            p.short = 0;
            units = full;
        }
        p.young = (units == full).then_some(young);
        units
    }
}

/// The tests of the S1 budget of GC-BUDGET ([`s1_budget`] above [`S1_KNEE`]): the values, and
/// the first two budget GCs on a heap. `the_s1_budget_rule` and
/// `the_s1_budget_stops_at_the_cap` (tests/minor.rs) check the bands and the 144 MiB cap.
#[cfg(test)]
mod s1_budget_tests {
    use super::*;
    use crate::layout::PAGE_SIZE;
    use crate::tests::{new_node, store, test_heap};

    const MIB: usize = 1 << 20;

    /// The LEVER-7 base (the S1 budget before GC-BUDGET), as a literal expression.
    fn base_s1(initial: usize, old: usize) -> usize {
        old.min(72 * MIB).max(old / 2).max(initial)
    }

    /// The GC-BUDGET term of `old` bytes: 5 times as fast above the knee, up to the cap.
    fn grow(old: usize) -> usize {
        (S1_KNEE + 5 * (old - S1_KNEE)).min(S1_GROW_CAP)
    }

    /// The base up to 12 MiB of old bytes, then 12 MiB + 5 x (old - 12 MiB) up to the 144 MiB
    /// cap (from 38.4 MiB of old bytes on), then half the old bytes (above 288 MiB).
    #[test]
    fn s1_budget_values() {
        assert_eq!(MAX_S1_BUDGET, 72 * MIB);
        assert_eq!(S1_KNEE, 12 * MIB);
        assert_eq!(S1_GROW_CAP, 144 * MIB);
        let s = |old| s1_budget(8 * MIB, old);
        // Up to the knee: the base (the 8 MiB floor, then the old bytes).
        assert_eq!(s(0), 8 * MIB);
        assert_eq!(s(2 * MIB), 8 * MIB);
        assert_eq!(s(10 * MIB), 10 * MIB);
        assert_eq!(s(12 * MIB), 12 * MIB);
        // Above the knee: 5 times as fast.
        assert_eq!(s(12 * MIB + 1), 12 * MIB + 5);
        assert_eq!(s(20 * MIB), 52 * MIB);
        assert_eq!(s(30 * MIB), 102 * MIB);
        assert_eq!(s(38 * MIB), 142 * MIB);
        // The cap.
        assert_eq!(s(39 * MIB), 144 * MIB);
        assert_eq!(s(100 * MIB), 144 * MIB);
        assert_eq!(s(288 * MIB), 144 * MIB);
        // Half the old bytes.
        assert_eq!(s(288 * MIB + 2), 144 * MIB + 1);
        assert_eq!(s(1024 * MIB), 512 * MIB);
        // An initial budget above the rule wins.
        assert_eq!(s1_budget(100 * MIB, 20 * MIB), 100 * MIB);
        // No overflow at the top of the range.
        assert_eq!(s1_budget(8 * MIB, usize::MAX), usize::MAX / 2);
        // The sweep of old sizes (1 MiB to 1 GiB, odd steps) and two floors.
        for initial in [PAGE_SIZE, 8 * MIB] {
            for old in (MIB..=1024 * MIB).step_by(MIB + 4_099) {
                let want = if old <= S1_KNEE {
                    base_s1(initial, old)
                } else {
                    base_s1(initial, old).max(grow(old))
                };
                assert_eq!(s1_budget(initial, old), want, "{initial} {old}");
            }
        }
        // The first budget is 8 MiB.
        assert_eq!(HeapConfig::default().initial_budget, 8 * MIB);
    }

    /// The GC kinds of the budget GCs and the bytes allocated before each, while `step(i)` runs
    /// for `i` in `0..n` (the `budget_gcs` helper of tests/minor.rs).
    fn budget_gcs(heap: &Heap, n: u32, mut step: impl FnMut(u32)) -> Vec<(bool, u64)> {
        let mut seen = heap.stats().collections;
        let mut at = heap.stats().allocated_bytes;
        let mut gcs = Vec::new();
        for i in 0..n {
            let before = heap.stats().allocated_bytes;
            step(i);
            let st = heap.stats();
            if st.collections != seen {
                seen = st.collections;
                gcs.push((st.last_minor, before - at));
                at = before;
            }
        }
        gcs
    }

    /// A generational test heap of the default config (the 8 MiB first budget).
    fn default_heap() -> Heap {
        test_heap(|c| c.generational = true)
    }

    /// Asserts that `bytes` is `budget` within a page.
    fn near(bytes: u64, budget: usize, what: &str) {
        let (b, p) = (budget as u64, PAGE_SIZE as u64);
        assert!(
            bytes > b - p && bytes <= b + p,
            "{what}: {bytes} bytes, budget {budget}"
        );
    }

    /// The first budget GC of a default heap comes after the first budget (within a page):
    /// 8 MiB. Young nodes of 4,016 B that all die.
    #[test]
    #[cfg_attr(miri, ignore = "up to 12 MiB of allocations")]
    fn s1_budget_the_first_budget_gc() {
        let heap = default_heap();
        let gcs = budget_gcs(&heap, 3_000, |i| {
            new_node(&heap, i + 1, 500);
        });
        assert!(!gcs.is_empty(), "no GC");
        assert!(gcs[0].0, "the first budget GC is minor: {gcs:?}");
        near(gcs[0].1, 8 * MIB, "the first GC");
    }

    /// About 20 MiB of rooted old bytes, then young nodes that all die. The next budget GC
    /// comes after 12 MiB + 5 x (old bytes - 12 MiB) (within a page), not after the old bytes.
    #[test]
    #[cfg_attr(miri, ignore = "20 MiB of old cells and 80 MiB of young ones")]
    fn s1_budget_the_budget_gc_above_the_knee() {
        let heap = default_heap();
        // 20 rooted nodes of about 1 MiB (LOS cells). A major GC every 4 nodes (4 MiB, below
        // the 8 MiB first budget) keeps the budget GCs out.
        let root = new_node(&heap, 0, 20);
        let g = heap.new_global(root.to_value());
        for i in 0..20u32 {
            if i % 4 == 0 {
                heap.collect_with_words(&[]);
            }
            let big = new_node(&heap, i + 1, 131_000);
            store(&heap, root, i as usize, big.to_value());
        }
        heap.collect_with_words(&[]);
        assert!(!heap.stats().last_minor);
        let live = heap.stats().last_marked_bytes;
        assert!(live > 19 * MIB && live < 21 * MIB, "{live} live bytes");
        let want = s1_budget(8 * MIB, live);
        assert_eq!(want, S1_KNEE + 5 * (live - S1_KNEE));
        // 21,000 young nodes of 4,016 B (about 80 MiB): one window of the budget.
        let gcs = budget_gcs(&heap, 21_000, |i| {
            new_node(&heap, 1_000 + i, 500);
        });
        assert!(!gcs.is_empty(), "no GC");
        assert!(gcs[0].0, "{gcs:?}");
        near(gcs[0].1, want, "the S1 budget GC");
        heap.drop_global(g);
    }
}
