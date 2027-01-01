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
//!  a loop of a T0 frame of a function with unit code, after a poll
//!    loop_entry: the loops of the row --> the frame shows what the code needs --> the code goes on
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
//! | A run with no unit pays one load per loaded unit and one test per vector | [`attach`], [`vector_made`] |

use core::cell::{Cell, OnceCell, RefCell};
use core::ops::Range;
use std::sync::Arc;

use ep9_bytecode::FeedbackSlotKind;
use ep9_bytecode::sha256::Sha256;

use crate::dispatch::{DispatchKind, FORM_NESTED, FORM_THREADED};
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
    /// By place.
    pieces: Box<[Piece]>,
    /// The digest of the string table of the unit, made at the first install.
    strings: OnceCell<[u8; 32]>,
    unwind: OnceCell<Option<Unwind>>,
    policy: Cell<Option<Policy>>,
    report: RefCell<Report>,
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
            pieces,
            strings: OnceCell::new(),
            unwind: OnceCell::new(),
            policy: Cell::new(None),
            report: RefCell::new(Report::default()),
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

/// True if `fi`, which ran its bytecode before this call made its vector, has unit code now: the
/// call goes on in it (`interp::run`), and its loops do (`tier::loop_entry`).
#[inline]
pub(crate) fn came_with_the_vector(fi: &FunctionInfo) -> bool {
    fi.slot.kind_byte() == DispatchKind::AotBaseline as u8
}

/// Where the loop of the T0 frame at the top, whose header is at the bytecode offset `header`, goes on in the
/// baseline code of a unit for the function `fi`: the address of a resume marker. `None`: there is no such code
/// or no entry for this header, or the frame does not show what the code takes for true.
///
/// The state is that of a `JumpLoop` in the code (`tier.rs`, `loop_entry`): each register is in the frame, and
/// the accumulator holds nothing that an instruction reads. The slot of `fi` does not count: optimized code of
/// a unit whose check failed goes on in the baseline code of the same unit this way.
pub(crate) fn loop_entry(rt: &Runtime, fi: &FunctionInfo, header: u32) -> Option<usize> {
    let hot = fi.loaded_unit()?.native.get()?;
    hot.loop_at(rt, fi, header)
}

impl HotCode {
    /// [`loop_entry`] in this unit.
    fn loop_at(&self, rt: &Runtime, fi: &FunctionInfo, header: u32) -> Option<usize> {
        let i = self.live_baseline(fi)?;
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

    /// The place of the row of the baseline code of `fi` in form T, if that code was installed: so its bytecode, its CPU
    /// bits and its text passed all checks, and its hints are in the vector.
    fn live_baseline(&self, fi: &FunctionInfo) -> Option<usize> {
        let kind = DispatchKind::AotBaseline as u8;
        self.rows_of(fi.function_id)
            .find(|&i| self.live[i].get() && self.rows[i].kind == kind)
            .filter(|&i| self.rows[i].tag & tag::THREADED != 0)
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
        if !rows.is_empty() {
            let r = self.install_one(rt, lu, fi, rows);
            self.report.borrow_mut().add(r, 1);
        }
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
        let objects = rows.iter().map(|r| CodeObject {
            kind: r.kind,
            lowering: r.lowering,
            state: ObjectState::Active,
            cpu: r.cpu,
            deps: Vec::new(),
        });
        let set = CodeSet {
            objects: objects.collect(),
            ..CodeSet::default()
        };
        let session = Session {
            connected: crate::debug::connected(rt),
            cpu: self.cpu,
        };
        let policy = self.policy.get();
        let Some(Pick::Code(i)) = policy.map(|p| select(&set, &p, &session)) else {
            return Reason::Bytecode;
        };
        let row = &rows[i];
        let threaded = row.tag & tag::THREADED != 0;
        // An AotOpt variant has no entry yet.
        if row.kind != DispatchKind::AotBaseline as u8 {
            return Reason::NotInstallable;
        }
        let (text, at) = match self.piece_of(row.entry) {
            Ok(x) => x,
            Err(reason) => return reason,
        };
        let start = text.base() + (row.entry as usize - at);
        let code = start..start + row.len as usize;
        // SAFETY: the contract of `Offer::new`: the code of the row has the ABI of its form and runs the
        // bytecode with the digest that `fi` has; it follows the RuntimeTable rules (`ep9_baseline`
        // wrote it). It lies in the piece (`pieces`), which is mapped, with its unwind data
        // registered, until the unit drops: with the isolate, when no frame is left.
        let entry =
            unsafe { crate::native::register_code(rt, fi, DispatchKind::AotBaseline, code) };
        let Ok(entry) = entry else {
            return Reason::NotInstallable;
        };
        let form = if threaded { FORM_THREADED } else { FORM_NESTED };
        fi.install(DispatchKind::AotBaseline, entry.start, form);
        self.live[places.start + i].set(true);
        fill_hints(rt, lu, fi);
        Reason::Installed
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
