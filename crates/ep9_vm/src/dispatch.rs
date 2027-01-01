//! Dispatch slots and the pc→code registry (H14).
//!
//! ```text
//! call f --> FunctionInfo(f).slot = { kind, entry }     kind: interp | baseline | opt | aot-baseline | aot-opt
//!            tier-up, unit load, deopt-all, PIN ==> write one slot. Never patch a call site (H14, H16).
//!
//! pc --> CodeRegistry::lookup(pc) --> CodeEntry { kind, range, function }
//!        users: unwinding, Error.stack, profiler, debugger, deopt (04 §9)
//! ```
//!
//! v0 uses only [`DispatchKind::Interp`]: the slot entry is the bytecode start. The other kinds
//! exist so that tiers and the unit loader write the same slot later.

use core::cell::{Cell, RefCell};
use core::ops::Range;
use std::collections::BTreeMap;

/// What a dispatch slot runs (H14). The byte values are part of the AOT unit contract (H35).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DispatchKind {
    /// T0 interpreter; entry = bytecode start.
    Interp = 0,
    /// T1 baseline JIT code.
    Baseline = 1,
    /// T2/T3 optimized JIT code.
    Opt = 2,
    /// Baseline-AOT code from a loaded unit (A3).
    AotBaseline = 3,
    /// Optimized-AOT code from a loaded unit (A4).
    AotOpt = 4,
}

impl DispatchKind {
    pub const ALL: [DispatchKind; 5] = [
        DispatchKind::Interp,
        DispatchKind::Baseline,
        DispatchKind::Opt,
        DispatchKind::AotBaseline,
        DispatchKind::AotOpt,
    ];

    pub const fn from_u8(b: u8) -> Option<DispatchKind> {
        match b {
            0 => Some(DispatchKind::Interp),
            1 => Some(DispatchKind::Baseline),
            2 => Some(DispatchKind::Opt),
            3 => Some(DispatchKind::AotBaseline),
            4 => Some(DispatchKind::AotOpt),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            DispatchKind::Interp => "interp",
            DispatchKind::Baseline => "baseline",
            DispatchKind::Opt => "opt",
            DispatchKind::AotBaseline => "aot-baseline",
            DispatchKind::AotOpt => "aot-opt",
        }
    }

    /// True for code that a unit loader installs (H35).
    pub const fn is_aot(self) -> bool {
        matches!(self, DispatchKind::AotBaseline | DispatchKind::AotOpt)
    }
}

/// Kind byte of a slot that has no code (host functions, VM stubs). Calls take the slow path.
pub const NO_CODE: u8 = 0xFF;

/// One dispatch slot: `{ kind, entry }`. A call reads it; a tier change writes it. `repr(C)`:
/// the call path reads `kind` at offset 0, the code form at 1 (`FORM_OFFSET`), `entry` at 8.
#[derive(Debug)]
#[repr(C)]
pub struct DispatchSlot {
    kind: [Cell<u8>; 2],
    /// T0 or Rust code went into native code of this slot ([`DispatchSlot::ran`]). In a byte that was padding.
    ran: Cell<bool>,
    /// The call word ([`call_word`]), in bytes that were padding.
    call: Cell<u32>,
    entry: Cell<usize>,
}

impl DispatchSlot {
    pub const KIND_OFFSET: usize = 0;
    pub const ENTRY_OFFSET: usize = 8;

    pub const fn new(kind: DispatchKind, entry: usize) -> DispatchSlot {
        DispatchSlot {
            kind: [Cell::new(kind as u8), Cell::new(FORM_NESTED)],
            ran: Cell::new(false),
            call: Cell::new(call_word::NEVER),
            entry: Cell::new(entry),
        }
    }

    /// A slot with no code ([`NO_CODE`]).
    pub const fn empty() -> DispatchSlot {
        DispatchSlot {
            kind: [Cell::new(NO_CODE), Cell::new(FORM_NESTED)],
            ran: Cell::new(false),
            call: Cell::new(call_word::NEVER),
            entry: Cell::new(0),
        }
    }

    pub fn kind(&self) -> Option<DispatchKind> {
        DispatchKind::from_u8(self.kind[0].get())
    }

    #[inline(always)]
    pub fn kind_byte(&self) -> u8 {
        self.kind[0].get()
    }

    #[inline(always)]
    pub fn entry(&self) -> usize {
        self.entry.get()
    }

    /// Installs new code: one slot write, no call-site patch (H14). The code form is N. (For the slot of a
    /// FunctionInfo: `FunctionInfo::install`.)
    pub fn install(&self, kind: DispatchKind, entry: usize) {
        self.entry.set(entry);
        self.set_kind_form(kind as u8, FORM_NESTED);
    }
}

const _: () = {
    assert!(core::mem::offset_of!(DispatchSlot, kind) == DispatchSlot::KIND_OFFSET);
    assert!(core::mem::offset_of!(DispatchSlot, entry) == DispatchSlot::ENTRY_OFFSET);
};

/// What the registry knows about one code range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeEntry {
    /// The code kind of the range.
    pub kind: DispatchKind,
    /// First byte.
    pub start: usize,
    /// Length in bytes (at least 1).
    pub len: usize,
    /// Address of the owning `FunctionInfo` (an opaque id outside `ep9_vm`).
    pub function: usize,
}

impl CodeEntry {
    pub fn range(&self) -> Range<usize> {
        self.start..self.start + self.len
    }

    pub fn contains(&self, pc: usize) -> bool {
        self.range().contains(&pc)
    }
}

/// Why a registration failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryError {
    /// The range is empty.
    Empty,
    /// The range overlaps an entry that starts here.
    Overlap(usize),
}

/// The pc→code registry (H14): maps a pc to the code range that holds it. JIT code and unit
/// ranges register here; bytecode ranges do too (T0 frames). Users: the unwinder, Error.stack,
/// the profiler, the debugger and the deoptimizer.
pub trait CodeRegistry {
    /// Adds `entry`. Ranges never overlap.
    fn register(&mut self, entry: CodeEntry) -> Result<(), RegistryError>;
    /// Removes the entry that starts at `start`.
    fn unregister(&mut self, start: usize) -> Option<CodeEntry>;
    /// The entry whose range holds `pc`.
    fn lookup(&self, pc: usize) -> Option<CodeEntry>;
    /// Number of entries.
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A [`CodeRegistry`] over a sorted map (O(log n) lookup). Enough for v0 and tests; a lock-free
/// reader for the sampling profiler is H24 work.
///
/// ```text
/// unit load --register_unit--> later (a list) --the next other call--> by_start
/// ```
///
/// A load registers each function of its unit, and most units are never asked for: `later` has
/// their ranges until somebody asks.
#[derive(Debug, Default)]
pub struct RangeRegistry {
    by_start: RefCell<BTreeMap<usize, CodeEntry>>,
    later: RefCell<Vec<CodeEntry>>,
    /// Holds each range of `later`: its start and its end. (It can be larger than they are.) New code outside
    /// it goes to `by_start` alone: the first T1 code of a large unit does not wait for the ranges of all its
    /// functions.
    span: Cell<(usize, usize)>,
}

impl RangeRegistry {
    pub fn new() -> RangeRegistry {
        RangeRegistry::default()
    }

    /// [`CodeRegistry::register`] for the bytecode ranges of one unit. A range that is there already is
    /// not added again, and nobody hears of it: the clones of a unit share its code, and an isolate can load
    /// more than one (a hit of the eval cache, a module that a second realm loads too). So for such code the
    /// registry names the function that was loaded first. A T0 frame names its own one in its header.
    pub(crate) fn register_unit(&mut self, entries: impl Iterator<Item = CodeEntry>) {
        let later = self.later.get_mut();
        let none = (usize::MAX, 0);
        let (mut start, mut end) = if later.is_empty() {
            none
        } else {
            self.span.get()
        };
        later.extend(entries.inspect(|e| {
            start = start.min(e.start);
            end = end.max(e.start + e.len);
        }));
        self.span.set((start, end));
    }

    /// The ranges that wait in `later`.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.later.borrow().len()
    }

    /// The map with every entry of `later`.
    fn settle(&self) -> core::cell::RefMut<'_, BTreeMap<usize, CodeEntry>> {
        let mut map = self.by_start.borrow_mut();
        for entry in self.later.borrow_mut().drain(..) {
            let _ = insert(&mut map, entry);
        }
        map
    }
}

fn insert(map: &mut BTreeMap<usize, CodeEntry>, entry: CodeEntry) -> Result<(), RegistryError> {
    if entry.len == 0 {
        return Err(RegistryError::Empty);
    }
    let end = entry.start + entry.len;
    if let Some((&s, e)) = map.range(..end).next_back()
        && s + e.len > entry.start
    {
        return Err(RegistryError::Overlap(s));
    }
    map.insert(entry.start, entry);
    Ok(())
}

impl CodeRegistry for RangeRegistry {
    fn register(&mut self, entry: CodeEntry) -> Result<(), RegistryError> {
        let (start, end) = self.span.get();
        if entry.start >= end || entry.start + entry.len <= start {
            return insert(self.by_start.get_mut(), entry);
        }
        insert(&mut self.settle(), entry)
    }

    fn unregister(&mut self, start: usize) -> Option<CodeEntry> {
        // Ranges never overlap, so an entry of the map with this start is the one. The end of T1 code does
        // not wait for the bytecode ranges of all units.
        if let Some(entry) = self.by_start.get_mut().remove(&start) {
            return Some(entry);
        }
        self.settle().remove(&start)
    }

    fn lookup(&self, pc: usize) -> Option<CodeEntry> {
        let map = self.settle();
        let (_, e) = map.range(..=pc).next_back()?;
        e.contains(pc).then_some(*e)
    }

    fn len(&self) -> usize {
        self.settle().len()
    }
}

// ---- the code form byte (the T1 CALL car, plan D-1; the S4 design section 5) ----------------
//
// At the end of the file, so no cited line above moves. Byte 1 of the slot was Rust padding
// (`kind` then `entry`); `kind[1]` is now the code form of native code: 0 = form N (nested:
// the `NativeEntry` ABI, entered by a Rust call), 1 = form T (threaded: the T0 handler ABI,
// entered by a jump from the T0 handler of byte 0xFD). T0 reads it only when the kind byte
// says Baseline or AotBaseline (`call::start_pc`); for every other kind it is 0. Form T code
// also reads it (`layout::FI_SLOT_FORM`) before jumping to a callee's direct entry DE.

/// The form byte of form N code (and of every slot that holds no native code).
pub(crate) const FORM_NESTED: u8 = 0;
/// The form byte of form T code.
pub(crate) const FORM_THREADED: u8 = 1;

impl DispatchSlot {
    /// The byte offset of the code form in the slot.
    pub(crate) const FORM_OFFSET: usize = 1;

    /// The code form byte ([`FORM_NESTED`] or [`FORM_THREADED`]).
    #[inline(always)]
    pub(crate) fn form(&self) -> u8 {
        self.kind[1].get()
    }

    /// Installs new code of the form `form` ([`FORM_NESTED`] or [`FORM_THREADED`]): as
    /// [`DispatchSlot::install`], with the form byte.
    pub(crate) fn install_form(&self, kind: DispatchKind, entry: usize, form: u8) {
        debug_assert!(form == FORM_NESTED || form == FORM_THREADED);
        self.entry.set(entry);
        self.set_kind_form(kind as u8, form);
    }

    /// T0 or Rust code goes into the native code of this slot now. A direct call from native code notes nothing:
    /// it is in assembly that T1 shares. So no slot has the note only if no native code ran.
    #[inline(always)]
    pub(crate) fn note_ran(&self) {
        self.ran.set(true);
    }

    /// True if T0 or Rust code ever went into native code of this slot. Only a count reads it (`unit_hot.rs`).
    pub(crate) fn ran(&self) -> bool {
        self.ran.get()
    }

    /// The form byte, then the kind byte (the kind byte is the one a call tests first).
    fn set_kind_form(&self, kind: u8, form: u8) {
        self.kind[1].set(form);
        self.kind[0].set(kind);
        let call = self.call.get() & !call_word::NATIVE;
        self.call.set(if kind == DispatchKind::Interp as u8 {
            call
        } else {
            call | call_word::NATIVE
        });
    }
}

const _: () = {
    assert!(DispatchSlot::FORM_OFFSET == DispatchSlot::KIND_OFFSET + 1);
    assert!(DispatchSlot::FORM_OFFSET < DispatchSlot::ENTRY_OFFSET);
    assert!(core::mem::size_of::<DispatchSlot>() == 16);
};

/// (A1 EVAL-LAZY, `lazy_eval.rs`) The kind byte of a stub of a lazy eval unit: no code runs from
/// it. H14 "dispatch kind bytes": 5 = Lazy, the byte after the last [`DispatchKind`]. VM-private
/// like [`NO_CODE`]: no `DispatchKind` variant (`from_u8` gives `None`), so a unit file with the
/// byte is refused (H35 keeps 0-4). Every call path that tests the kind sends it cold, where
/// `lazy_eval::resolve` points the closure at the compiled function. The entry is the address of
/// the FunctionInfo of that function, 0 until the first resolve; only [`DispatchSlot::compiled`]
/// reads it.
pub(crate) const LAZY: u8 = 5;

impl DispatchSlot {
    /// Marks the slot of a stub of a lazy eval unit ([`LAZY`]; entry 0). Set once, at the
    /// unit's load, before any closure of the function exists.
    pub(crate) fn mark_lazy(&self) {
        self.entry.set(0);
        self.set_kind_form(LAZY, FORM_NESTED);
    }

    /// Whether this is the slot of a stub ([`LAZY`]).
    #[inline(always)]
    pub(crate) fn is_lazy(&self) -> bool {
        self.kind_byte() == LAZY
    }

    /// The FunctionInfo of the compiled function of a stub, once a call resolved it. Only for a
    /// slot of the [`LAZY`] kind.
    #[inline]
    pub(crate) fn compiled(&self) -> Option<core::ptr::NonNull<crate::unit::FunctionInfo>> {
        debug_assert!(self.is_lazy());
        core::ptr::NonNull::new(core::ptr::with_exposed_provenance_mut(self.entry()))
    }

    /// Sets the compiled function of a stub: every closure that is made from now on, or called
    /// for the first time, is a closure of it.
    pub(crate) fn set_compiled(&self, info: &crate::unit::FunctionInfo) {
        debug_assert!(self.is_lazy() && self.entry() == 0);
        self.entry
            .set(core::ptr::from_ref(info).expose_provenance());
    }
}

/// (`debug/`) The kind byte of a function whose calls run its debug copy while a debugger is
/// connected: a breakpoint, a `debugger` statement or a step. H24 Q3 "debug copy": the copy is an
/// Interp variant, so this is no code kind; it marks the slot as [`LAZY`] does. VM-private: no
/// `DispatchKind` variant (`from_u8` gives `None`). Every call path that tests the kind sends it
/// cold, where `debug::twin` gives the FunctionInfo of the copy. The entry is the address of that
/// FunctionInfo, 0 until the first call makes it.
pub(crate) const DEBUG_COPY: u8 = 6;

impl DispatchSlot {
    /// Sends the calls of this function to its debug copy ([`DEBUG_COPY`]) at `twin` (0: not made
    /// yet). Only `debug::reselect` calls it.
    pub(crate) fn set_debug_copy(&self, twin: usize) {
        self.entry.set(twin);
        self.set_kind_form(DEBUG_COPY, FORM_NESTED);
    }

    /// Whether the calls of this function run its debug copy.
    #[inline(always)]
    pub(crate) fn is_debug_copy(&self) -> bool {
        self.kind_byte() == DEBUG_COPY
    }
}

impl RangeRegistry {
    /// Calls `f` for each entry that starts in `range`, by address. (No entry of `later` lies outside `span`.)
    pub(crate) fn each_in(&self, range: &Range<usize>, f: impl FnMut(CodeEntry)) {
        let (start, end) = self.span.get();
        let map = if range.start >= end || range.end <= start {
            self.by_start.borrow_mut()
        } else {
            self.settle()
        };
        map.range(range.clone()).map(|(_, e)| *e).for_each(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(start: usize, len: usize, f: usize) -> CodeEntry {
        CodeEntry {
            kind: DispatchKind::Interp,
            start,
            len,
            function: f,
        }
    }

    #[test]
    fn kinds_round_trip() {
        for k in DispatchKind::ALL {
            assert_eq!(DispatchKind::from_u8(k as u8), Some(k));
        }
        assert_eq!(DispatchKind::from_u8(NO_CODE), None);
        // LAZY (VM-private): the byte after the last variant, and no variant itself.
        assert_eq!(DispatchKind::from_u8(LAZY), None);
        assert_eq!(LAZY as usize, DispatchKind::ALL.len());
        // DEBUG_COPY (VM-private): the byte after it.
        assert_eq!(DispatchKind::from_u8(DEBUG_COPY), None);
        assert_eq!(DEBUG_COPY, LAZY + 1);
        assert!(DispatchKind::AotOpt.is_aot() && !DispatchKind::Opt.is_aot());
        assert_eq!(DispatchKind::AotBaseline.name(), "aot-baseline");
    }

    #[test]
    fn slot_install_writes_one_slot() {
        let s = DispatchSlot::new(DispatchKind::Interp, 0x1000);
        assert_eq!(s.kind(), Some(DispatchKind::Interp));
        s.install(DispatchKind::Baseline, 0x2000);
        assert_eq!(
            (s.kind(), s.entry()),
            (Some(DispatchKind::Baseline), 0x2000)
        );
        assert_eq!(DispatchSlot::empty().kind(), None);
    }

    #[test]
    fn registry_lookup_and_overlap() {
        let mut r = RangeRegistry::new();
        assert!(r.is_empty());
        r.register(e(100, 10, 1)).unwrap();
        r.register(e(110, 5, 2)).unwrap();
        r.register(e(200, 1, 3)).unwrap();
        assert_eq!(r.register(e(105, 2, 4)), Err(RegistryError::Overlap(100)));
        assert_eq!(r.register(e(90, 11, 4)), Err(RegistryError::Overlap(100)));
        assert_eq!(r.register(e(300, 0, 4)), Err(RegistryError::Empty));
        assert_eq!(r.lookup(99), None);
        assert_eq!(r.lookup(100).map(|e| e.function), Some(1));
        assert_eq!(r.lookup(109).map(|e| e.function), Some(1));
        assert_eq!(r.lookup(110).map(|e| e.function), Some(2));
        assert_eq!(r.lookup(115), None);
        assert_eq!(r.lookup(200).map(|e| e.function), Some(3));
        assert_eq!(r.len(), 3);
        assert_eq!(r.unregister(110).map(|e| e.function), Some(2));
        assert_eq!(r.lookup(112), None);
    }

    /// The ranges of a unit are there for every call, in the order of the registrations: an
    /// empty range and one that overlaps an earlier range are not added.
    #[test]
    fn registry_adds_the_ranges_of_a_unit_when_asked() {
        let unit = || [e(100, 10, 1), e(50, 5, 2), e(105, 9, 3), e(70, 0, 4)];
        let mut r = RangeRegistry::new();
        r.register(e(200, 1, 9)).unwrap();
        r.register_unit(unit().into_iter());
        assert_eq!(r.lookup(109).map(|e| e.function), Some(1));
        assert_eq!(r.lookup(112), None);
        assert_eq!(r.lookup(200).map(|e| e.function), Some(9));
        assert_eq!(r.len(), 3);

        let mut r = RangeRegistry::new();
        r.register_unit(unit().into_iter());
        assert_eq!(r.register(e(52, 1, 5)), Err(RegistryError::Overlap(50)));
        assert_eq!(r.register(e(60, 1, 5)), Ok(()));
        assert_eq!(r.len(), 3);

        let mut r = RangeRegistry::new();
        r.register_unit(unit().into_iter());
        assert_eq!(r.unregister(50).map(|e| e.function), Some(2));
        r.register_unit([e(50, 1, 6)].into_iter());
        assert_eq!(r.len(), 2);
        assert_eq!(r.lookup(50).map(|e| e.function), Some(6));
    }

    /// The entries in a range, and the ranges of a unit wait when it is another place.
    #[test]
    fn registry_gives_the_entries_in_a_range() {
        let mut reg = RangeRegistry::new();
        reg.register_unit([e(0x3000, 0x100, 1), e(0x2000, 0x100, 2)].into_iter());
        for at in [0x1000, 0x1100, 0x8000] {
            reg.register(e(at, 0x100, at)).unwrap();
        }
        let starts = |range: Range<usize>| {
            let mut all = Vec::new();
            reg.each_in(&range, |e| all.push(e.start));
            all
        };
        assert_eq!(starts(0x1000..0x2000), [0x1000, 0x1100]);
        assert_eq!(starts(0x3100..0x8000), []);
        assert_eq!(starts(0x3100..0x8001), [0x8000]);
        assert_eq!(reg.waiting(), 2);
        assert_eq!(starts(0x1100..0x3001), [0x1100, 0x2000, 0x3000]);
        assert_eq!(reg.waiting(), 0);
        // New code that ends leaves the ranges of a unit where they wait; one of them comes out too.
        reg.register_unit([e(0x4000, 0x100, 4), e(0x7000, 0x100, 5)].into_iter());
        for at in [0x8000, 0x1000] {
            assert_eq!(reg.unregister(at).map(|e| e.start), Some(at));
        }
        assert_eq!(reg.waiting(), 2);
        assert_eq!(reg.unregister(0x4000).map(|e| e.function), Some(4));
        assert_eq!(reg.unregister(0x8000).map(|e| e.start), None);
        assert_eq!(reg.waiting(), 0);
    }
}

/// The call word of a slot (bytes 4 to 7; the lane t0-steps): what the short call path of T0
/// (`interp::call_short`) asks about a callee, as one number that it compares once.
///
/// ```text
/// bit  31      30     29      28 ........ 1      0
///      NATIVE  NEVER  COUNTS  parameter count    SLOPPY
///
/// word <= limit(argc)  <=>  no bit of the top 3 is set, and argc covers the parameters
/// ```
///
/// | Bit | Meaning | Who changes it |
/// |---|---|---|
/// | `NATIVE` | the kind byte is not `Interp` | each write of the kind byte (`set_kind_form`) |
/// | `NEVER` | no call pushes a frame here: a host function, a VM stub, a class constructor, a function with 2^28 parameters or more | nobody (set where the slot is made) |
/// | `COUNTS` | the function has no feedback vector: a call counts | `feedback::link`, once |
/// | `SLOPPY` | not strict: undefined as the receiver is the global object | nobody |
///
/// It repeats what the kind byte, the flags, the parameter count and the vector word say, so no
/// other code needs it.
pub(crate) mod call_word {
    pub(crate) const SLOPPY: u32 = 1;
    pub(crate) const COUNTS: u32 = 1 << 29;
    pub(crate) const NEVER: u32 = 1 << 30;
    pub(crate) const NATIVE: u32 = 1 << 31;
    /// Parameter counts are below this. An argument count is too: the arguments lie in registers of
    /// a live frame, and the VM stack is far smaller.
    pub(crate) const COUNT_END: u32 = 1 << 28;

    /// The largest call word that a call with `argc` arguments takes at once.
    #[inline(always)]
    pub(crate) const fn limit(argc: u32) -> u32 {
        debug_assert!(argc < COUNT_END);
        argc * 2 + 1
    }
}

impl DispatchSlot {
    /// The call word ([`call_word`]).
    #[inline(always)]
    pub(crate) fn call_word(&self) -> u32 {
        self.call.get()
    }

    /// [`DispatchSlot::call_word`] with a read of its own, at the place of the call of this function.
    #[inline(always)]
    pub(crate) fn call_word_again(&self) -> u32 {
        // SAFETY: a live field, and no other thread writes it (the slot is not `Sync`).
        unsafe { self.call.as_ptr().read_volatile() }
    }

    /// The call word of a new function with bytecode and no vector.
    pub(crate) fn set_bytecode_call(&self, parameters: u32, strict: bool, class_constructor: bool) {
        debug_assert!(self.kind_byte() == DispatchKind::Interp as u8);
        self.call
            .set(if class_constructor || parameters >= call_word::COUNT_END {
                call_word::NEVER
            } else {
                call_word::COUNTS | (parameters << 1) | u32::from(!strict)
            });
    }

    /// The function has its vector now.
    #[inline(always)]
    pub(crate) fn vector_made(&self) {
        self.call.set(self.call.get() & !call_word::COUNTS);
    }
}

const _: () = {
    assert!(core::mem::offset_of!(DispatchSlot, call) == 4);
    assert!(call_word::limit(call_word::COUNT_END - 1) < call_word::COUNTS);
};
