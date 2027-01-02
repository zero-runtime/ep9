//! Native code of a unit that a function gets with its feedback vector (05-aot.md stage A3).
//!
//! ```text
//!  ep9_unit::bunit (the H35 S4 checks gave Load)
//!    Offer::new(source, content hash, text, unwind, rows)      any thread; dropped if the unit does not run
//!    Offer::wait --> OFFERS (this thread)
//!  LoadedUnit::load of a unit with that source
//!    attach: the policy of the isolate takes AotBaseline? --> LoadedUnit::native
//!            a function with a loop: its first call makes its vector
//!  feedback::make (the vector of a function exists now)
//!    vector_made: the rows of the function --> its digest --> select() --> the piece of the text
//!                 (mapped at its first use) --> the dispatch slot --> fill_hints
//!  a check fails in optimized code (kind 4) --> native::rt_deopt_code: the frame is right, T0 goes on
//!    exited: counts; after FAILED_MAX exits the function has its second code for good (PIN): the baseline
//!            code of the unit, or its bytecode
//!    look_soon: T0 polls at each of its next units, so a loop does not wait for the end of the budget
//!  a loop of a T0 frame of a function with unit code, after a poll
//!    loop_entry: the optimized code for this loop, if the function has some and is not pinned; else the
//!                loops of the baseline row --> the frame shows what the code needs --> the code goes on
//!  the call that made the vector enters the native code: its frame starts at the ENTER stub
//!  (`call::start_pc`); so does an entry from Rust (interp::run). In form N, which no writer makes now, a
//!  call from JS and a construct run the bytecode once more
//! ```
//!
//! | Rule | Where |
//! |---|---|
//! | The text is the text of T1 (`ep9_baseline`, H38) with the FEEDBACK cell of the function in the data register. So T0 and native code have one set of inline caches, the text names no unit-data slot, and one text serves every isolate of the process | [`HotCode::install`] installs only a function with a vector (H38 R10) |
//! | A function that is not hot never touches the text: no map, no digest, no code set | [`vector_made`] |
//! | The text goes to the code range in pieces of 64 KiB, each one at the first use of a function in it. The code that the functions of a piece share is at its start. The writer lets no function cross the end of a piece, but one that is larger than a piece, which has its piece alone | [`pieces`], [`HotCode::map`] |
//! | A piece is in the process text map of the loader (H35 S2: text is per process), keyed by the content hash of its unit and its place. Code belongs to one function of an isolate, so a second unit with equal bytes in one isolate has a map of its own | [`piece_key`], [`HotCode::copy`] |
//! | The bytecode of a function decides: another digest, a CPU bit that the host lacks, an isolate that takes no unit code, a text that does not map or an unwind section that does not fit, and the function runs its bytecode. Each outcome is a [`Reason`] | [`HotCode::install`] |
//! | An `ics_only` isolate writes no record into a vector, and T1 text asks the hint bits of a site before it tries doubles, strings or objects. So the install sets them. An `ics_only` export keeps no such slot (`facts_export::keep`), and T0 reads none in this mode | [`fill_hints`] |
//! | A function has a row for its optimized code, one for each loop of it, and one for its baseline code, and `select()` picks optimized code first. All have the kind `AotBaseline` in the slot and in the registry: the call paths enter both by the form byte, since the entry contract is one. The rows know which is which. No slot has the code of a loop | [`HotCode::take`], [`HotCode::loop_at`] |
//! | No code comes into a slot while a debugger is connected; the functions wait for the end of the session | [`HotCode::install`], [`session_ended`] |
//! | The deopt records of optimized code are in the side table of the isolate before the slot has the code | [`HotCode::make_live`] |
//! | The shapes and the cells that optimized code counts on are links behind the slots of the vector. An exit looks for them (`unit_links.rs`). An exit that finds one, or that is at a link which has no value yet, is no wrong guess, and counts as the one of the next row. All codes of a function, also those of its loops, read one list of links: it is at the row of the whole function | [`HotCode::exited`] |
//! | An exit whose record names an inline cache that T0 has not filled yet is no wrong guess. It has a bound of its own, for a site that T0 never fills; each major collection starts that count again. The exits of the code of a loop count for its function | [`HotCode::exited`] |
//! | A run with no unit pays one load per loaded unit and one test per vector | [`attach`], [`vector_made`] |
//!
//! With a JIT in the isolate (the hybrid preset):
//!
//! ```text
//!  unit code comes with the vector ──> the tier word says Installed: nobody makes T1 code for the function
//!    optimized code ──> no sample reaches the tier manager ([`optimized`]): it stays as long as it holds
//!        PIN, or STUCK_MAX polls of a loop in T0 that no code of the unit takes, or a hot caller whose T2 code
//!        takes the body of the function ([`leave`]) ──> the second code, or the bytecode and Idle: T1 and T2
//!        take the function with what this run records
//!    baseline code ───> counts and records as T1 code, which it is ──> T2 takes its slot, and gives it back
//!                       when its checks fail (`tier/opt.rs`), or when a round ends its code ([`again`])
//! ```

use core::cell::{Cell, OnceCell, RefCell};
use core::ops::Range;
use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_bytecode::FeedbackSlotKind;
use ep9_bytecode::sha256::Sha256;

use crate::deopt::CodeMeta;
use crate::dispatch::{CodeEntry, CodeRegistry as _, DispatchKind, FORM_NESTED, FORM_THREADED};
use crate::interp::Cx;
use crate::layout;
use crate::runtime::Runtime;
use crate::select::{CodeObject, CodeSet, ObjectState, Pick, Policy, Session, select};
use crate::unit::{FunctionInfo, LoadedUnit};
use crate::unit_loader::{self, Reason, Report, SharedText};

/// The bits of a row's tag byte (`ep9_unit::functions::tag`, the writer's names).
mod tag {
    /// The code is form T (the T0 handler ABI); else form N (`NativeEntry`).
    pub(super) const THREADED: u8 = 1;
    /// The function has a loop: 1 call can be all of its work.
    pub(super) const LOOP: u8 = 2;
    /// The code starts at the header of a loop, for a frame that is in it: no slot has this code.
    pub(super) const IN_LOOP: u8 = 4;
}

/// The wrong guesses of the optimized code of one function before its second code has the slot for good (the
/// PIN rule of H32).
const FAILED_MAX: u32 = 16;
/// The same for exits at inline caches that are not filled yet, from one major collection to the next: a
/// collection empties the cache of a shape whose last object is gone, and the guess is still right.
const UNFILLED_MAX: u32 = 64;
/// The polls of a function with optimized code in loops of T0 that no code of the unit takes, before the JIT
/// gets the function. A poll comes each 10,000 units (`interp::BUDGET`).
const STUCK_MAX: u32 = 3;

/// The exits of the optimized code of one function.
#[derive(Clone, Copy, Debug, Default)]
struct Exits {
    failed: u32,
    /// All exits at an empty cache, and the ones after the collection number `collection`.
    unfilled: u32,
    since: u32,
    collection: u64,
    /// [`STUCK_MAX`].
    stuck: u32,
    /// The function lost its optimized code for good.
    pinned: bool,
}

/// The counts of the optimized code of units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OptCounts {
    /// The functions that got such code.
    pub functions: u64,
    /// The loops that a frame went on in.
    pub loops: u64,
    /// The exits by a wrong guess.
    pub failed: u64,
    /// The exits at an inline cache that was not filled yet.
    pub unfilled: u64,
    /// The functions that lost the code.
    pub pinned: u64,
}

impl OptCounts {
    pub(crate) fn add(&mut self, o: &OptCounts) {
        self.functions += o.functions;
        self.loops += o.loops;
        self.failed += o.failed;
        self.unfilled += o.unfilled;
        self.pinned += o.pinned;
    }
}

/// The size of a piece of text, and the alignment of its start in the text.
const PIECE: usize = 1 << 16;

/// One native variant of a function: the plain form of a row of the H35 function table.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    /// The function's index in its unit. The rows are in this order.
    pub function: u32,
    /// The digest of the bytecode that the code was made from.
    pub digest: [u8; 16],
    /// The dispatch kind byte (3 AotBaseline, 4 AotOpt).
    pub kind: u8,
    /// The lowering class byte (`select::lowering`).
    pub lowering: u8,
    /// [`tag`].
    pub tag: u8,
    /// The offset of the code in the text.
    pub entry: u32,
    /// The length of the code.
    pub len: u32,
    /// The CPU bits that the code needs (H35-Q5).
    pub cpu: u64,
    /// Where a loop of T0 comes in: for each loop header, in ascending order, its bytecode offset, the offset
    /// of a resume marker in the code, the needs (bit 31: the receiver is a cell; bits 0 to 15: a count of
    /// contexts), and for each context a register operand (`i32::MIN`: the current context), the hops, the slots.
    pub loops: Box<[u32]>,
    /// The deopt table of optimized code (the H29 bytes); empty for baseline code.
    pub deopt: Box<[u8]>,
    /// The links that optimized code reads (`unit_links.rs`); empty for a function with none, and for the code of
    /// a loop, which reads the ones of its function.
    pub links: Box<[u32]>,
}

impl Row {
    fn is_opt(&self) -> bool {
        self.kind == DispatchKind::AotOpt as u8
    }

    /// The code starts at the first instruction of the function.
    fn whole(&self) -> bool {
        self.tag & tag::IN_LOOP == 0
    }
}

/// A piece of the text and, after its first use, where it is mapped.
struct Piece {
    text: Range<usize>,
    mapped: OnceCell<Result<Arc<SharedText>, Reason>>,
}

/// The native part of one loaded unit.
pub(crate) struct HotCode {
    /// The text, then the unwind section.
    bytes: Box<[u8]>,
    text_len: usize,
    /// The content hash of the unit.
    unit: [u8; 32],
    /// How many units with this hash the isolate had before: two files with one text.
    copy: Cell<u32>,
    /// The unit has landing pads at every place that an indirect branch goes to.
    pads: bool,
    cpu: u64,
    /// By function.
    rows: Box<[Row]>,
    /// For each row: its function got this code once, so the bytecode, the CPU and the text of it passed all
    /// checks, and the vector has its hints.
    live: Box<[Cell<bool>]>,
    /// For each row: a frame that was in a loop went on in this code.
    entered: Box<[Cell<bool>]>,
    /// By function, for the ones that left their optimized code.
    exits: RefCell<BTreeMap<u32, Exits>>,
    /// By place.
    pieces: Box<[Piece]>,
    /// The digest of the string table of the unit, made at the first install.
    strings: OnceCell<[u8; 32]>,
    unwind: OnceCell<Option<Unwind>>,
    policy: Cell<Option<Policy>>,
    report: RefCell<Report>,
    /// The functions whose vector came while a debugger was connected ([`session_ended`]).
    later: RefCell<Vec<u32>>,
}

thread_local! {
    /// The native parts that wait for the load of their unit. A unit is opened on the thread that
    /// runs it.
    static OFFERS: RefCell<Vec<(TextKey, HotCode)>> = const { RefCell::new(Vec::new()) };
    /// The length of `OFFERS`: all that a load of a unit with no native part reads.
    static OFFERED: Cell<usize> = const { Cell::new(0) };
}

/// The source text of a unit: its length and its SHA-256.
type TextKey = (u32, [u8; 32]);

/// The most native parts that wait on a thread: more were offered for units that nobody loaded.
const OFFERS_MAX: usize = 1024;

/// The native part of a unit, with the source of that unit.
pub(crate) struct Offer {
    source: TextKey,
    hot: HotCode,
}

impl Offer {
    /// The native part of the unit with the source `source`. `None` if the rows do not lie in the text
    /// in pieces.
    ///
    /// # Safety
    /// The H35 S4 checks (steps 1-4) gave `Load` for the unit with the content hash `unit` on this
    /// host, and `text`, `unwind` and `rows` are its text section, its unwind section and its function
    /// table: so this engine build wrote the code, each row's code runs the bytecode with the row's
    /// digest and has the ABI that its tag names, and the unwind section describes the text. `cpu` has
    /// no bit that this CPU lacks.
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn new(
        source: TextKey,
        unit: [u8; 32],
        text: &[u8],
        unwind: &[u8],
        pads: bool,
        cpu: u64,
        rows: Vec<Row>,
    ) -> Option<Offer> {
        let pieces = pieces(&rows, text.len())?;
        let mut bytes = Vec::with_capacity(text.len() + unwind.len());
        bytes.extend_from_slice(text);
        bytes.extend_from_slice(unwind);
        let hot = HotCode {
            bytes: bytes.into_boxed_slice(),
            text_len: text.len(),
            unit,
            copy: Cell::new(0),
            pads,
            cpu,
            live: rows.iter().map(|_| Cell::new(false)).collect(),
            entered: rows.iter().map(|_| Cell::new(false)).collect(),
            rows: rows.into_boxed_slice(),
            exits: RefCell::new(BTreeMap::new()),
            pieces,
            strings: OnceCell::new(),
            unwind: OnceCell::new(),
            policy: Cell::new(None),
            report: RefCell::new(Report::default()),
            later: RefCell::new(Vec::new()),
        };
        Some(Offer { source, hot })
    }

    /// The functions with code and the length of the text.
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.hot.rows.len(), self.hot.text_len)
    }

    /// Waits for the next load, on this thread, of a unit with the source of this part.
    pub(crate) fn wait(self) {
        OFFERS.with_borrow_mut(|o| {
            if o.len() == OFFERS_MAX {
                o.remove(0);
            }
            o.push((self.source, self.hot));
            OFFERED.set(o.len());
        });
    }
}

/// The pieces of a text of `len` bytes with the code of `rows`: `None` if the rows are not in
/// function order, or a function crosses the end of its piece into another one.
fn pieces(rows: &[Row], len: usize) -> Option<Box<[Piece]>> {
    if !rows.is_sorted_by_key(|r| r.function) {
        return None;
    }
    let mut spans: Vec<Range<usize>> = rows
        .iter()
        .map(|r| r.entry as usize..r.entry as usize + r.len as usize)
        .collect();
    spans.sort_unstable_by_key(|s| s.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for s in spans {
        if s.is_empty() || s.end > len {
            return None;
        }
        let start = s.start / PIECE * PIECE;
        match out.last_mut() {
            Some(p) if p.start == start => p.end = p.end.max(s.end),
            Some(p) if p.end > start => return None,
            _ => out.push(start..s.end),
        }
    }
    // Windows: the UNWIND_INFO of a function is in the text too, after the code of its piece.
    if cfg!(windows) {
        for i in 0..out.len() {
            out[i].end = out.get(i + 1).map_or(len, |next| next.start);
        }
    }
    let piece = |text| Piece {
        text,
        mapped: OnceCell::new(),
    };
    Some(out.into_iter().map(piece).collect())
}

/// The end of `LoadedUnit::load`: gives `lu` the native part that waits for its source, if the
/// isolate runs unit code. No GC point.
#[inline]
pub(crate) fn attach(rt: &Runtime, lu: &LoadedUnit) {
    if OFFERED.get() != 0 {
        attach_offer(rt, lu, unit_loader::isolate_policy(rt));
    }
}

/// [`attach`] for an isolate with the policy `policy`.
#[cold]
#[inline(never)]
pub(crate) fn attach_offer(rt: &Runtime, lu: &LoadedUnit, policy: Option<Policy>) {
    let header = &lu.unit.header;
    let found = OFFERS.with_borrow_mut(|o| {
        // The length first: a text of the engine is not hashed for the unit of another one.
        let i = o.iter().position(|((len, hash), _)| {
            *len == header.source_len && hash == header.source_hash.get()
        })?;
        let (_, hot) = o.remove(i);
        OFFERED.set(o.len());
        Some(hot)
    });
    let (Some(hot), Some(policy)) = (found, policy) else {
        return;
    };
    let unit_code = |k: &DispatchKind| matches!(k, DispatchKind::AotBaseline);
    if !policy.install.iter().any(unit_code) {
        return;
    }
    hot.policy.set(Some(policy));
    // The units before this one: `lu` is not in the list yet.
    let units = rt.units.borrow();
    let before = units.iter().filter_map(|u| u.native.get());
    hot.copy
        .set(before.filter(|h| h.unit == hot.unit).count() as u32);
    for r in hot.rows.iter().filter(|r| r.tag & tag::LOOP != 0) {
        if let Some(fi) = lu.infos.get(r.function as usize) {
            // The next call reaches every threshold but `u32::MAX`, which makes no vector
            // (`feedback::count_call`).
            fi.invocations.set(u32::MAX - 1);
        }
    }
    let _ = lu.native.set(Box::new(hot));
}

/// The end of `feedback::make`: `fi` has its vector now. Installs the native code of `fi`, if its
/// unit has some. No GC point.
#[inline]
pub(crate) fn vector_made(rt: &Runtime, fi: &FunctionInfo) {
    if let Some(lu) = fi.loaded_unit()
        && let Some(hot) = lu.native.get()
    {
        hot.install(rt, lu, fi);
    }
}

/// The end of a debugger session: the functions whose vector came in it get their code. No machine code of a
/// program's function starts while a debugger is connected (`debug/park.rs`).
pub(crate) fn session_ended(rt: &Runtime) {
    for lu in &*rt.units.borrow() {
        let Some(hot) = lu.native.get() else { continue };
        for id in hot.later.take() {
            hot.install(rt, lu, &lu.infos[id as usize]);
        }
    }
}

/// True if `fi`, which ran its bytecode before this call made its vector, has unit code now: the
/// call goes on in it (`interp::run`), and its loops do (`tier::loop_entry`).
#[inline]
pub(crate) fn came_with_the_vector(fi: &FunctionInfo) -> bool {
    fi.slot.kind_byte() == DispatchKind::AotBaseline as u8
}

/// Where the loop of the T0 frame at the top, whose header is at the bytecode offset `header`, goes on in the
/// code of a unit for the function `fi`: the address of a resume marker, in optimized code for this loop or in
/// baseline code. `None`: there is no such code or no entry for this header, or the frame does not show what the
/// code takes for true.
///
/// The state is that of a `JumpLoop` in the code (`tier.rs`, `loop_entry`): each register is in the frame, and
/// the accumulator holds nothing that an instruction reads. The slot of `fi` does not count: a frame whose
/// optimized code left by a check goes on in code of the same unit this way.
pub(crate) fn loop_entry(rt: &Runtime, fi: &FunctionInfo, header: u32) -> Option<usize> {
    let hot = fi.loaded_unit()?.native.get()?;
    let to = hot.loop_at(rt, fi, header, true);
    if to.is_none() {
        hot.stuck(rt, fi);
        return None;
    }
    rt.look_soon.set(0);
    to
}

/// [`loop_entry`] in baseline code only, for a frame that left code of the JIT: what this run recorded wins over
/// the guesses of the unit.
pub(crate) fn baseline_loop(rt: &Runtime, fi: &FunctionInfo, header: u32) -> Option<usize> {
    let hot = fi.loaded_unit()?.native.get()?;
    hot.loop_at(rt, fi, header, false)
}

/// True if `fi` runs optimized code of its unit: a tier manager has nothing to make for it (rule AOT-UP).
pub(crate) fn optimized(fi: &FunctionInfo) -> bool {
    came_with_the_vector(fi)
        && (fi.loaded_unit().and_then(|lu| lu.native.get())).is_some_and(|hot| hot.in_optimized(fi))
}

/// The code of the JIT that `fi` had is gone, and `fi` runs its bytecode: gives it the baseline code of its
/// unit again, if it had code of the unit before. (A function whose bytecode is not the one of its row never
/// had some: it is the JIT's.) No GC point.
pub(crate) fn again(rt: &Runtime, fi: &FunctionInfo) -> bool {
    (fi.loaded_unit().and_then(|lu| lu.native.get()))
        .is_some_and(|hot| hot.passed(&hot.rows_of(fi.function_id)) && hot.second(rt, fi))
}

/// Takes `fi` out of the optimized code of its unit for good (PIN), for a tier manager that needs its records.
/// False: it runs other code. No GC point.
pub(crate) fn leave(rt: &Runtime, fi: &FunctionInfo) -> bool {
    let hot = fi.loaded_unit().and_then(|lu| lu.native.get());
    let Some(hot) = hot.filter(|h| came_with_the_vector(fi) && h.in_optimized(fi)) else {
        return false;
    };
    (hot.exits.borrow_mut().entry(fi.function_id).or_default()).pinned = true;
    hot.give_second(rt, fi);
    true
}

/// The units of T0 after an exit that each poll: the frame that left can be in a loop, and the code for it is
/// there. Most loops come to their end before that; a call in the loop, or a loop of a callee, uses some up.
const LOOKS: u32 = 64;
/// The state after the last one of [`LOOKS`], until the next poll.
const LOOKED: u32 = u32::MAX;

/// True if the budget after this poll is one unit ([`LOOKS`]).
pub(crate) fn polls_soon(rt: &Runtime) -> bool {
    let (next, soon) = match rt.look_soon.get() {
        0 | LOOKED => (0, false),
        1 => (LOOKED, false),
        n => (n - 1, true),
    };
    rt.look_soon.set(next);
    soon
}

/// True if this poll came after one of [`LOOKS`]: it says nothing about how hot a function is.
pub(crate) fn looks(rt: &Runtime) -> bool {
    rt.look_soon.get() != 0
}

/// Optimized code of `fi` left by the check at the feedback slot `slot`, and its frame is right again. GC point, as
/// [`feedback::count_call`](crate::feedback::count_call): a small function that runs only as a part of the code of
/// its caller has no vector yet, and with none T0 records nothing that a link can be found by.
#[cold]
#[inline(never)]
pub(crate) fn exited(cx: &mut Cx, fi: &FunctionInfo, slot: Option<u32>, fp: *mut u64) {
    let rt = cx.rt();
    if let Some(lu) = fi.loaded_unit()
        && let Some(hot) = lu.native.get()
    {
        if let Some(words) = hot.links(fi.function_id) {
            for id in crate::unit_links::functions(words) {
                if let Some(of) = lu.infos.get(id as usize).filter(|of| !of.code.is_null()) {
                    crate::feedback::ensure(rt, cx.feedback_threshold, of);
                }
            }
        }
        hot.exited(rt, lu, fi, slot, fp);
        rt.look_soon.set(LOOKS);
        cx.budget = cx.budget.min(1);
    }
}

/// The links that the optimized code of `fi` reads, if its unit has some (`unit_links.rs`).
pub(crate) fn links(fi: &FunctionInfo) -> Option<&[u32]> {
    fi.loaded_unit()?.native.get()?.links(fi.function_id)
}

/// True if the slot `slot` of `fi` is an inline cache with no entry yet.
fn not_filled(fi: &FunctionInfo, slot: u32) -> bool {
    use FeedbackSlotKind as K;
    let unit = fi.loaded_unit();
    let function = unit.and_then(|lu| lu.unit.functions.get(fi.function_id as usize));
    let kind = function.and_then(|f| f.feedback_slots.get(slot as usize));
    let cache = matches!(
        kind,
        Some(
            K::LoadNamed
                | K::StoreNamed
                | K::DefineNamedOwn
                | K::LoadGlobal
                | K::LoadGlobalInsideTypeof
                | K::StoreGlobal
        )
    );
    cache
        && crate::feedback::vector(fi)
            .is_some_and(|v| crate::ic::state(v, slot) == crate::ic::State::Uninitialized)
}

impl HotCode {
    /// [`exited`] in this unit.
    fn exited(
        &self,
        rt: &Runtime,
        lu: &LoadedUnit,
        fi: &FunctionInfo,
        slot: Option<u32>,
        fp: *mut u64,
    ) {
        let slots = &lu.unit.functions[fi.function_id as usize].feedback_slots;
        let found = self
            .links(fi.function_id)
            .map_or_else(Default::default, |words| {
                crate::unit_links::link(rt, lu, fi, words, slots.len(), slot, fp)
            });
        let mut all = self.exits.borrow_mut();
        let e = all.entry(fi.function_id).or_default();
        if found.changed || found.waits || slot.is_some_and(|s| not_filled(fi, s)) {
            e.unfilled = e.unfilled.saturating_add(1);
            let now = rt.heap.major_collections();
            if e.collection != now {
                (e.collection, e.since) = (now, 0);
            }
            e.since += 1;
        } else {
            e.failed = e.failed.saturating_add(1);
        }
        // (Or a debugger had the code aside when the bound was reached.)
        if !e.pinned && e.failed < FAILED_MAX && e.since < UNFILLED_MAX {
            return;
        }
        e.pinned = true;
        drop(all);
        let places = self.rows_of(fi.function_id);
        let mut first = places
            .clone()
            .filter(|&i| self.rows[i].is_opt() && self.rows[i].whole());
        // Not in the slot: the function lost this code before, or a debugger took the slot. The code of a loop has
        // no slot: it goes with the one that has.
        if !first.any(|i| self.address(i) == Some(fi.slot.entry())) {
            return;
        }
        self.give_second(rt, fi);
    }

    /// Gives `fi` its second code, if it has some: the baseline code.
    fn second(&self, rt: &Runtime, fi: &FunctionInfo) -> bool {
        let second = self.pick(rt, self.rows_of(fi.function_id), true, Row::whole);
        second.is_some_and(|i| self.take(rt, fi, i).is_ok())
    }

    /// `fi` leaves the optimized code of this unit for its second code, or for its bytecode if it has none.
    fn give_second(&self, rt: &Runtime, fi: &FunctionInfo) {
        if !self.second(rt, fi) {
            fi.install_bytecode();
            crate::tier::lost_unit_code(rt, fi);
        }
    }

    /// [`links`] of the function `id`.
    fn links(&self, id: u32) -> Option<&[u32]> {
        let whole = |r: &&Row| r.is_opt() && r.whole();
        let opt = self.rows[self.rows_of(id)].iter().find(whole)?;
        (!opt.links.is_empty()).then_some(&opt.links)
    }

    /// Some code of the function with the rows `places` was installed: so its bytecode passed the check, and its
    /// hints are in the vector.
    fn passed(&self, places: &Range<usize>) -> bool {
        places.clone().any(|i| self.live[i].get())
    }

    /// The slot of `fi` has the optimized code of this unit.
    fn in_optimized(&self, fi: &FunctionInfo) -> bool {
        let mut opt = (self.rows_of(fi.function_id))
            .filter(|&i| self.rows[i].is_opt() && self.rows[i].whole());
        opt.any(|i| self.address(i) == Some(fi.slot.entry()))
    }

    /// A loop of `fi` polled in T0, and no code of the unit takes it. With a JIT the function does not stay there:
    /// T1 has a way in for each loop.
    fn stuck(&self, rt: &Runtime, fi: &FunctionInfo) {
        if rt.exec.get().tier_table().is_none() || looks(rt) || !self.in_optimized(fi) {
            return;
        }
        let mut all = self.exits.borrow_mut();
        let e = all.entry(fi.function_id).or_default();
        e.stuck += 1;
        if e.stuck < STUCK_MAX {
            return;
        }
        e.pinned = true;
        drop(all);
        self.give_second(rt, fi);
    }

    /// The counts of the optimized code.
    pub(crate) fn opt_counts(&self) -> OptCounts {
        let mut out = OptCounts::default();
        for (r, _) in
            (self.rows.iter().zip(&self.live)).filter(|(r, live)| r.is_opt() && live.get())
        {
            let n = if r.whole() {
                &mut out.functions
            } else {
                &mut out.loops
            };
            *n += 1;
        }
        for e in self.exits.borrow().values() {
            out.failed += u64::from(e.failed);
            out.unfilled += u64::from(e.unfilled);
            out.pinned += u64::from(e.pinned);
        }
        out
    }

    /// [`loop_entry`] in this unit; `opt`: optimized code too.
    fn loop_at(&self, rt: &Runtime, fi: &FunctionInfo, header: u32, opt: bool) -> Option<usize> {
        let places = self.rows_of(fi.function_id);
        if !self.passed(&places) {
            return None;
        }
        let pinned = (self.exits.borrow().get(&fi.function_id)).is_some_and(|e| e.pinned);
        let starts_here = |r: &Row| !r.whole() && r.loops.first() == Some(&header);
        if opt
            && !pinned
            && let Some(i) = self.pick(rt, places.clone(), false, starts_here)
            && let Ok(start) = self.make_live(rt, fi, i)
        {
            self.entered[i].set(true);
            return self.rows[i].loops.get(1).map(|&at| start + at as usize);
        }
        let i = self.live_baseline(rt, fi, places)?;
        let row = &self.rows[i];
        let mut words = &row.loops[..];
        while let [off, at, needs, rest @ ..] = words {
            let (contexts, next) = rest.split_at_checked(3 * (needs & 0xFFFF) as usize)?;
            if *off == header {
                let context = |&[from, depth, slots]: &[u32; 3]| {
                    let from = Some(from as i32).filter(|&r| r != i32::MIN);
                    crate::tier::frame_has_context(rt, from, depth, slots)
                };
                let shows = (needs >> 31 == 0 || crate::tier::frame_receiver_is_cell(rt))
                    && contexts.as_chunks::<3>().0.iter().all(context);
                let (text, start) = self.piece_of(row.entry).ok()?;
                self.entered[i].set(self.entered[i].get() || shows);
                return shows.then(|| text.base() + (row.entry + at) as usize - start);
            }
            words = next;
        }
        None
    }

    /// The place of the row of the baseline code of `fi` in form T, one of `places`. The baseline code behind optimized code
    /// comes into the registry here, at the first loop that needs it.
    fn live_baseline(
        &self,
        rt: &Runtime,
        fi: &FunctionInfo,
        places: Range<usize>,
    ) -> Option<usize> {
        let i = self.pick(rt, places, true, Row::whole)?;
        let row = &self.rows[i];
        if row.is_opt() || row.tag & tag::THREADED == 0 {
            return None;
        }
        self.make_live(rt, fi, i).ok().map(|_| i)
    }

    /// The row among `places`, the ones of 1 function, whose code the policy of the isolate picks, of those
    /// that `fits` takes; `pinned`: not an optimized one.
    fn pick(
        &self,
        rt: &Runtime,
        places: Range<usize>,
        pinned: bool,
        fits: impl Fn(&Row) -> bool,
    ) -> Option<usize> {
        let places: Vec<usize> = places.filter(|&i| fits(&self.rows[i])).collect();
        let objects = places.iter().map(|&i| &self.rows[i]).map(|r| CodeObject {
            kind: r.kind,
            lowering: r.lowering,
            state: ObjectState::Active,
            cpu: r.cpu,
            deps: Vec::new(),
        });
        let set = CodeSet {
            objects: objects.collect(),
            pinned,
            ..CodeSet::default()
        };
        let session = Session {
            connected: crate::debug::connected(rt),
            cpu: self.cpu,
        };
        match select(&set, &self.policy.get()?, &session) {
            Pick::Code(i) => places.get(i).copied(),
            _ => None,
        }
    }

    /// The places of the rows of the function `id`.
    fn rows_of(&self, id: u32) -> Range<usize> {
        let first = self.rows.partition_point(|r| r.function < id);
        first..first + self.rows[first..].partition_point(|r| r.function == id)
    }

    /// The counts of the installs, by reason. A function with no row is not counted.
    pub(crate) fn report(&self) -> Report {
        self.report.borrow().clone()
    }

    /// The functions of the unit `lu` whose code a call of T0 or of Rust code, or a loop, went into: 0 if none of
    /// its native code ran (`DispatchSlot::note_ran`). An install says only that a function could run there.
    pub(crate) fn entered(&self, lu: &LoadedUnit) -> u64 {
        let (mut n, mut first) = (0, 0);
        for rows in self.rows.chunk_by(|a, b| a.function == b.function) {
            let mut places = first..first + rows.len();
            first = places.end;
            let called = lu.infos[rows[0].function as usize].slot.ran();
            let ran = |i: usize| self.entered[i].get() || (called && self.live[i].get());
            n += u64::from(places.any(ran));
        }
        n
    }

    /// The bytes of the text that are mapped for this isolate.
    pub(crate) fn mapped(&self) -> usize {
        let mapped = |p: &&Piece| matches!(p.mapped.get(), Some(Ok(_)));
        self.pieces
            .iter()
            .filter(mapped)
            .map(|p| p.text.len())
            .sum()
    }

    #[cold]
    #[inline(never)]
    fn install(&self, rt: &Runtime, lu: &LoadedUnit, fi: &FunctionInfo) {
        let rows = self.rows_of(fi.function_id);
        if rows.is_empty() {
            return;
        }
        if crate::debug::connected(rt) {
            self.later.borrow_mut().push(fi.function_id);
            return;
        }
        let r = self.install_one(rt, lu, fi, rows);
        self.report.borrow_mut().add(r, 1);
    }

    /// Steps 5 to 8 of H35 S4 for one function.
    fn install_one(
        &self,
        rt: &Runtime,
        lu: &LoadedUnit,
        fi: &FunctionInfo,
        places: Range<usize>,
    ) -> Reason {
        let rows = &self.rows[places.clone()];
        let strings = self
            .strings
            .get_or_init(|| unit_loader::strings_digest(&lu.unit));
        let function = &lu.unit.functions[fi.function_id as usize];
        let digest = unit_loader::function_digest(function, strings);
        if rows.iter().any(|r| r.digest != digest) {
            return Reason::Digest;
        }
        let mut reason = Reason::Bytecode;
        // The optimized code first; if it does not install, the second one.
        for pinned in [false, true] {
            let Some(i) = self.pick(rt, places.clone(), pinned, Row::whole) else {
                break;
            };
            match self.take(rt, fi, i) {
                Ok(()) => {
                    fill_hints(rt, lu, fi);
                    crate::tier::got_unit_code(rt, fi);
                    return Reason::Installed;
                }
                Err(why) => reason = why,
            }
            if !self.rows[i].is_opt() {
                break;
            }
            let mut all = self.exits.borrow_mut();
            all.entry(fi.function_id).or_default().pinned = true;
        }
        reason
    }

    /// Gives `fi` the code of the row `i`.
    fn take(&self, rt: &Runtime, fi: &FunctionInfo, i: usize) -> Result<(), Reason> {
        let start = self.make_live(rt, fi, i)?;
        let threaded = self.rows[i].tag & tag::THREADED != 0;
        let form = if threaded { FORM_THREADED } else { FORM_NESTED };
        fi.install(DispatchKind::AotBaseline, start, form);
        Ok(())
    }

    /// The address of the code of the row `i`, if a frame or a slot has it.
    fn address(&self, i: usize) -> Option<usize> {
        let row = &self.rows[i];
        let (text, at) = self.live[i]
            .get()
            .then(|| self.piece_of(row.entry).ok())??;
        Some(text.base() + (row.entry as usize - at))
    }

    /// The address of the code of the row `i`, which is a row of `fi` with the digest of its bytecode: mapped,
    /// in the registry of the isolate, and with its deopt records in the side table.
    fn make_live(&self, rt: &Runtime, fi: &FunctionInfo, i: usize) -> Result<usize, Reason> {
        let row = &self.rows[i];
        let (text, at) = self.piece_of(row.entry)?;
        let start = text.base() + (row.entry as usize - at);
        if self.live[i].get() {
            return Ok(start);
        }
        let len = row.len as usize;
        let function = core::ptr::from_ref(fi).addr();
        let meta = if row.is_opt() {
            let starts: Vec<u32> = (crate::tier::FunctionRef::of(fi).instructions())
                .map(|i| i.offset)
                .collect();
            let known = |o| starts.binary_search(&o).is_ok();
            let meta = CodeMeta::read(len, function, &row.deopt, known);
            Some(meta.map_err(|_| Reason::NotInstallable)?)
        } else {
            None
        };
        let code = start..start + len;
        let entry = if fi.slot.kind_byte() == DispatchKind::Interp as u8 {
            // SAFETY: the contract of `Offer::new`: the code of the row has the ABI of its form and runs the
            // bytecode with the digest that `fi` has; it follows the RuntimeTable rules (`ep9_baseline` or
            // `ep9_opt` wrote it). It lies in the piece (`pieces`), which is mapped, with its unwind data
            // registered, until the unit drops: with the isolate, when no frame is left.
            unsafe { crate::native::register_code(rt, fi, DispatchKind::AotBaseline, code) }.is_ok()
        } else {
            // The second code of `fi`: the first one passed the checks of `register_code`.
            let entry = CodeEntry {
                kind: DispatchKind::AotBaseline,
                start,
                len,
                function,
            };
            rt.registry.borrow_mut().register(entry).is_ok()
        };
        if !entry {
            return Err(Reason::NotInstallable);
        }
        if let Some(meta) = meta {
            rt.deopt.insert(start, meta);
        }
        self.live[i].set(true);
        Ok(start)
    }

    /// The mapped piece that holds the text offset `at`, and the offset of its start.
    fn piece_of(&self, at: u32) -> Result<(&SharedText, usize), Reason> {
        let at = at as usize;
        let i = self.pieces.partition_point(|p| p.text.end <= at);
        let p = &self.pieces[i];
        match p.mapped.get_or_init(|| self.map(p)) {
            Ok(t) => Ok((t, p.text.start)),
            Err(reason) => Err(*reason),
        }
    }

    /// Steps 5 and 7 for the piece `p`: the live text of the process, or mapped and registered now.
    fn map(&self, p: &Piece) -> Result<Arc<SharedText>, Reason> {
        let key = piece_key(&self.unit, self.copy.get(), p.text.start, self.pads);
        let text = &self.bytes[p.text.clone()];
        unit_loader::shared_text_with(key, text, || self.unwind_of(&p.text), self.pads)
    }

    /// The unwind section of the piece `p`, in the form of a whole section (`unit_loader`): empty if
    /// the unit's section is not one that the writer makes.
    fn unwind_of(&self, p: &Range<usize>) -> Vec<u8> {
        let section = &self.bytes[self.text_len..];
        let index = self.unwind.get_or_init(|| Unwind::new(section));
        index.as_ref().map_or(Vec::new(), |u| u.piece(section, p))
    }
}

/// The key of a piece in the process text map: the content hash of the unit covers the text and the
/// unwind section, so equal keys have equal bytes.
fn piece_key(unit: &[u8; 32], copy: u32, start: usize, pads: bool) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"ep9 unit piece key v1\0");
    h.update(unit);
    h.update(&copy.to_le_bytes());
    h.update(&(start as u64).to_le_bytes());
    h.update(&[u8::from(pads)]);
    h.finish()
}

/// Where the unwind data of each function is in the unwind section, by the start of its code.
struct Unwind {
    /// The length of the CIE at the start of the section (unix), or 0.
    shared: usize,
    functions: Vec<Function>,
}

/// The record of one function: the start of its code in the text, and the record's bytes.
struct Function {
    code: usize,
    at: usize,
    len: usize,
}

impl Unwind {
    /// Reads an `.eh_frame` section with one CIE at its start, then the FDEs in the order of their
    /// code. `register_unwind` checks what the records say.
    #[cfg(unix)]
    fn new(section: &[u8]) -> Option<Unwind> {
        let u32_at = |at: usize| -> Option<usize> {
            Some(u32::from_le_bytes(section.get(at..at + 4)?.try_into().ok()?) as usize)
        };
        let shared = 4 + u32_at(0)?;
        if shared == 4 || u32_at(4)? != 0 {
            return None;
        }
        let mut functions = Vec::new();
        let mut at = shared;
        loop {
            let len = u32_at(at)?;
            if len == 0 {
                break;
            }
            // The CIE pointer counts back from its own field.
            if len < 20 || u32_at(at + 4)? != at + 4 {
                return None;
            }
            let code = u64::from_le_bytes(section.get(at + 8..at + 16)?.try_into().ok()?);
            functions.push(Function {
                code: usize::try_from(code).ok()?,
                at,
                len: 4 + len,
            });
            at += 4 + len;
            if at > section.len() {
                return None;
            }
        }
        let sorted = functions.is_sorted_by_key(|f| f.code);
        sorted.then_some(Unwind { shared, functions })
    }

    /// Reads a list of 12-byte RUNTIME_FUNCTION entries in the order of their code.
    #[cfg(windows)]
    fn new(section: &[u8]) -> Option<Unwind> {
        if !section.len().is_multiple_of(12) {
            return None;
        }
        let functions: Vec<Function> = (section.as_chunks::<12>().0.iter().enumerate())
            .map(|(i, e)| Function {
                code: u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize,
                at: 12 * i,
                len: 12,
            })
            .collect();
        let sorted = functions.is_sorted_by_key(|f| f.code);
        let shared = 0;
        sorted.then_some(Unwind { shared, functions })
    }

    /// The records of the functions in `p`, as a section whose offsets count from the start of `p`.
    fn piece(&self, section: &[u8], p: &Range<usize>) -> Vec<u8> {
        let a = self.functions.partition_point(|f| f.code < p.start);
        let b = self.functions.partition_point(|f| f.code < p.end);
        let mut out = section[..self.shared].to_vec();
        for f in &self.functions[a..b] {
            let at = out.len();
            out.extend_from_slice(&section[f.at..f.at + f.len]);
            if cfg!(windows) {
                for word in out[at..].as_chunks_mut::<4>().0 {
                    let v = u32::from_le_bytes(*word).wrapping_sub(p.start as u32);
                    *word = v.to_le_bytes();
                }
            } else {
                out[at + 4..at + 8].copy_from_slice(&(at as u32 + 4).to_le_bytes());
                let code = (f.code - p.start) as u64;
                out[at + 8..at + 16].copy_from_slice(&code.to_le_bytes());
            }
        }
        if cfg!(unix) {
            out.extend_from_slice(&[0; 4]);
        }
        out
    }
}

/// Sets every hint bit that T1 text tests in the operator sites of the vector of `fi`, in an
/// isolate that records none (the module docs). A bit only says which inline path a site may try:
/// the path still tests its operands.
fn fill_hints(rt: &Runtime, lu: &LoadedUnit, fi: &FunctionInfo) {
    const COMPARE: u32 = layout::COMPARE_HINT_NUMBER
        | layout::COMPARE_HINT_NULLISH
        | layout::COMPARE_HINT_RECEIVER
        | layout::COMPARE_HINT_BOOLEAN
        | layout::COMPARE_HINT_SYMBOL
        | layout::COMPARE_HINT_OTHER
        | layout::COMPARE_HINT_ATOM
        | layout::COMPARE_HINT_STRING;
    let Some(v) = crate::feedback::vector(fi) else {
        return;
    };
    if crate::exec::records(rt) {
        return;
    }
    let slots = &lu.unit.functions[fi.function_id as usize].feedback_slots;
    for (i, k) in slots.iter().enumerate() {
        let bits = match k {
            FeedbackSlotKind::BinaryOp => layout::BINARY_HINT_NUMBER,
            FeedbackSlotKind::CompareOp => COMPARE,
            _ => continue,
        };
        let (i, bits) = (i as u32, crate::frame::int32_bits(bits as i32));
        crate::feedback::set_slot(rt, v, i, crate::feedback::key(v, i), bits);
    }
}

#[cfg(test)]
mod tests {
    use super::{PIECE, Row, pieces};

    fn row(function: u32, entry: usize, len: usize) -> Row {
        Row {
            function,
            digest: [0; 16],
            kind: 3,
            lowering: 2,
            tag: 0,
            entry: entry as u32,
            len: len as u32,
            cpu: 0,
            loops: Box::default(),
            deopt: Box::default(),
            links: Box::default(),
        }
    }

    fn spans(rows: &[Row], len: usize) -> Option<Vec<core::ops::Range<usize>>> {
        Some(pieces(rows, len)?.iter().map(|p| p.text.clone()).collect())
    }

    /// The pieces hold every function whole, in the order of the text; what does not fit in pieces
    /// is refused as a whole.
    #[test]
    fn unit_hot_pieces() {
        let end = |unix: usize, windows: usize| if cfg!(windows) { windows } else { unix };
        let len = 4 * PIECE;
        assert_eq!(spans(&[], len), Some(vec![]));
        // Two functions in a piece, one larger than a piece, one behind it.
        let rows = [
            row(0, 0, 100),
            row(1, 3 * PIECE + 16, 8),
            row(2, 112, 50),
            row(9, PIECE, PIECE + 4),
        ];
        let want = vec![
            0..end(162, PIECE),
            PIECE..end(2 * PIECE + 4, 3 * PIECE),
            3 * PIECE..end(3 * PIECE + 24, len),
        ];
        assert_eq!(spans(&rows, len), Some(want));
        // Out of the text, empty, over the end of a piece into the next function, not in order.
        assert_eq!(spans(&[row(0, len - 8, 9)], len), None);
        assert_eq!(spans(&[row(0, 8, 0)], len), None);
        let cross = [row(0, PIECE - 8, 16), row(1, PIECE + 16, 8)];
        assert_eq!(spans(&cross, len), None);
        assert_eq!(spans(&[row(1, 0, 8), row(0, 16, 8)], len), None);
    }

    /// The records of a piece: its functions only, with offsets from the start of the piece.
    #[cfg(unix)]
    #[test]
    fn unit_hot_unwind_of_a_piece() {
        use super::Unwind;
        use ep9_platform::unwind::cfi::{CfiProgram, Cie, EhFrameBuilder};
        let mut program = CfiProgram::new();
        program.advance_loc(4).def_cfa_offset(16);
        let section = |fdes: &[(usize, usize)]| {
            let mut b = EhFrameBuilder::new(&Cie::host());
            for &(at, len) in fdes {
                b.add_fde(at, len, &program);
            }
            b.finish().bytes().to_vec()
        };
        let whole = section(&[(0, 64), (128, 32), (PIECE, 80), (PIECE + 96, 16)]);
        let u = Unwind::new(&whole).expect("the writer's form");
        assert_eq!(u.piece(&whole, &(0..160)), section(&[(0, 64), (128, 32)]));
        let second = section(&[(0, 80), (96, 16)]);
        assert_eq!(u.piece(&whole, &(PIECE..PIECE + 112)), second);
        // Not the writer's form: no CIE, a cut record, functions out of order, no terminator.
        assert!(Unwind::new(&[]).is_none());
        assert!(Unwind::new(&whole[8..]).is_none());
        assert!(Unwind::new(&whole[..whole.len() - 12]).is_none());
        assert!(Unwind::new(&whole[..whole.len() - 4]).is_none());
        assert!(Unwind::new(&section(&[(64, 8), (0, 8)])).is_none());
    }
}
