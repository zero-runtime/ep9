//! Function infos: the v0 SharedFunctionInfo (H14 "SFI").
//!
//! ```text
//! frame header slot 4 ──native word──> FunctionInfo
//! function cell +32   ──native word──> FunctionInfo
//! FunctionInfo.feedback ──> the function's slot in its unit's UnitFeedback (null: none yet)
//! ```
//!
//! Three constructors: [`FunctionInfo::bytecode`] (unit functions, unit.rs),
//! [`FunctionInfo::host`] (host functions, realm.rs) and [`FunctionInfo::stub`] (VM stub
//! frames).

use core::cell::{Cell, OnceCell};

use ep9_bytecode::{Constant, FunctionFlags, FunctionKind, PositionEntry, UnitString, position_at};
use ep9_heap::Slot;

use crate::dispatch::{DispatchKind, DispatchSlot};
use crate::feedback;
use crate::host::HostFn;
use crate::unit::LoadedUnit;
use kept::{Kept, KeptSlot};

/// FunctionInfo flag bits.
pub(crate) mod fi_flags {
    pub const STRICT: u32 = 1;
    /// Has `[[Construct]]`.
    pub const CONSTRUCTOR: u32 = 2;
    /// Runs bytecode (dispatch slot kind Interp).
    pub const BYTECODE: u32 = 4;
    /// A host (Rust) function.
    pub const HOST: u32 = 8;
    /// A VM stub frame (`[[Construct]]` result check).
    pub const STUB: u32 = 16;
    /// An arrow function (lexical `this`).
    pub const ARROW: u32 = 32;
    /// A class constructor: `[[Call]]` throws a TypeError (§10.2.1 step 2).
    pub const CLASS_CONSTRUCTOR: u32 = 64;
    /// A derived class constructor: `[[Construct]]` binds no `this` (§10.2.2 step 5).
    pub const DERIVED: u32 = 128;
    /// A generator function (`function*`, a generator method): its calls make a generator
    /// object, its function object inherits from %GeneratorFunction.prototype% and its lazy
    /// `prototype` from %GeneratorPrototype% (M2-P1-GEN-FLAG). Not set for async generators
    /// ([`ASYNC_GENERATOR`]).
    pub const GENERATOR: u32 = 256;
    /// An async function (not an async generator): its function object inherits from
    /// %AsyncFunction.prototype% (§15.8.3, §27.7.3).
    pub const ASYNC: u32 = 512;
    /// An async generator function (`async function*`, an async generator method): its
    /// function object inherits from %AsyncGeneratorFunction.prototype% and its lazy
    /// `prototype` from %AsyncGeneratorPrototype% (§15.6.3, §15.6.4; M3-P2 ASYNCGEN).
    pub const ASYNC_GENERATOR: u32 = 1024;
    /// The default constructor of a derived class without instance fields: its code is
    /// `construct_ic::DEFAULT_DERIVED_CODE`, so it only passes its arguments on
    /// (`construct_ic.rs`, PAST-DEFAULTS).
    pub const DEFAULT_DERIVED: u32 = 2048;
    /// The default constructor of a derived class with instance fields: its code is
    /// `construct_ic::DEFAULT_FIELDS_CODE` (`slow::call`, `default_fields`).
    pub const DEFAULT_FIELDS: u32 = 4096;
    /// The debug copy of a function (`debug/twin.rs`): it runs its own bytes and has no feedback
    /// vector. Only the FunctionInfo of a frame has it: a closure keeps the info of the function.
    pub const DEBUG_TWIN: u32 = 8192;
    /// A function of a builtin table (`builtins::function_infos`): a stack trace shows its frame. A host
    /// function that an embedder made has none.
    pub const BUILTIN: u32 = 16384;
}

/// The bit of [`FunctionInfo::function_id`] of a function of a builtin table; the low bits are its `BuiltinId`. A
/// unit has no function with such a number, and a host function that an embedder made has `u32::MAX`.
pub(crate) const BUILTIN_ID: u32 = 1 << 31;

/// Per-function data the VM needs at run time. `repr(C)`: the call path reads the dispatch
/// slot, counts and flags at fixed offsets. New fields go at the end.
#[repr(C)]
pub(crate) struct FunctionInfo {
    pub slot: KeptSlot,
    pub register_count: u32,
    pub parameter_count: u32,
    pub flags: u32,
    pub function_id: u32,
    pub code: *const u8,
    /// The push word ([`push_word`]): what a push of a frame by T1 code asks of this function, in 1 load, next to
    /// the entry of the slot. Each write of the slot and of the vector writes it again, and nothing else ([`kept`]).
    pub push: Kept<u64>,
    /// Constant pool (Values, see unit.rs). Null for host functions and stubs.
    pub consts: *const Slot,
    /// Owning unit. Null for host functions and stubs.
    pub unit: *const LoadedUnit,
    pub host: Option<HostFn>,
    pub name: FnName,
    pub kind: Option<FunctionKind>,
    /// This function's slot in its unit's feedback (H16 lazy FeedbackVector): null until the
    /// vector is made, then the unit slot that holds the FEEDBACK cell (`feedback.rs`). T0
    /// reads it through the frame's FunctionInfo word (fp-4).
    pub feedback: Kept<*const feedback::Slot>,
    /// Calls counted while the function has no feedback vector (`feedback::count_call`):
    /// below the threshold until the call that makes the vector, then fixed.
    pub invocations: Cell<u32>,
    /// The feedback slots that more than one instruction names (`literal_site::shared_slot`) and
    /// the nested-literal plans (`literal_site::NestedPlan`, M7-P1 OBJ1): made at the first miss.
    pub shared_slots: OnceCell<crate::literal_site::SharedSlots>,
    /// The in-object capacity of `new F` (`slack::instance_capacity`), chosen at the first
    /// construct: 0 not chosen yet, `slack::NO_COUNT` the generous capacity, else capacity + 1. For
    /// a class field initializer, which is no constructor: whether its fields are constants
    /// (`construct_ic::constant_initializer`).
    pub slack_capacity: Cell<u8>,
    /// The key of the leaf form of a host function (`leaf::key`): 0 for a function with none, and
    /// `leaf::FORWARD` for `apply` and `call`.
    /// It lies in the padding after `slack_capacity`, so no field above or below moves.
    pub leaf_key: u8,
    /// Whether a stack trace has a name for this function, which was compiled with none
    /// (`stack_frames::has_name`, which reads the source text): 0 nobody asked yet, 1 yes, 2 no. In the padding too.
    pub inferred: Cell<u8>,
    /// Its cold bodies, the steps of its T1 code and its prefixed instructions leave type records if it has
    /// the bit `tier::RECORDS` (`profile::records_at`): at all times under the feedback mode `full`, never under
    /// `ics_only` (the byte is 0), and under `window` as the tier says (`tier::set_word`). In the padding too.
    pub records: Cell<u8>,
    /// The unit code of this function (doc 13 §3.1, 13:263; M7-P4 A2-LOADER): its code set,
    /// the code ranges and the `select()` pick, set once by the unit loader
    /// (`unit_loader::load`). Empty while the function has only bytecode; no T0 path reads it,
    /// so a run with no unit pays one word per function info (MC-w22-O5).
    pub code_set: OnceCell<Box<crate::unit_loader::UnitCode>>,
    /// The vector word (car 3 NL-1 stage 1, its design 4.2): a copy of the value of the unit
    /// slot that `feedback` points at, the FEEDBACK cell bits, or UNDEFINED while the function
    /// has no vector (never 0: a later copy into a frame slot stays a Value). The 3
    /// constructors set UNDEFINED; `feedback::make` sets the cell bits with `feedback`, and
    /// nothing else writes it. Readers: the K side bodies with NL-1 (`ic::entry_fi`), 3
    /// dependent loads from fp-4 to a key in place of 4. An end field, so no offset of a field
    /// above moves (`layout::FI_*`); exported since VM_LAYOUT 2 (`layout::FI_VECTOR`, T1 S4a).
    pub vector: Kept<u64>,
    /// The tier word (T1 stage S4a, `tier::TierWord`): hotness, tier state and refusal cause.
    /// 0 from the 3 constructors; only `tier.rs` reads it, and only `tier::set_word` writes it.
    pub tier: Cell<u32>,
    /// The body of the leaf form of a host function (`leaf.rs`), which the call instructions run
    /// when `leaf_key` fits the call. The builtin tables set both
    /// (`builtins::function_infos`).
    pub leaf: Option<crate::leaf::LeafFn>,
    /// The bytes of `code`.
    pub code_len: u32,
    /// The JS `length` property.
    pub length: u32,
}

/// The FunctionInfo flags of a unit function.
pub(crate) fn bytecode_flags(f: &ep9_bytecode::Function) -> u32 {
    let strict = f.flags.contains(FunctionFlags::STRICT);
    let constructor = matches!(
        f.kind,
        FunctionKind::Normal | FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor
    ) && !f.flags.contains(FunctionFlags::GENERATOR)
        && !f.flags.contains(FunctionFlags::ASYNC);
    let mut flags = fi_flags::BYTECODE;
    if strict {
        flags |= fi_flags::STRICT;
    }
    if constructor {
        flags |= fi_flags::CONSTRUCTOR;
    }
    if f.kind == FunctionKind::Arrow {
        flags |= fi_flags::ARROW;
    }
    if matches!(
        f.kind,
        FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor
    ) {
        flags |= fi_flags::CLASS_CONSTRUCTOR;
    }
    if f.kind == FunctionKind::DerivedConstructor {
        flags |= fi_flags::DERIVED;
        if !f.handlers.is_empty() {
            // (The frontend makes none for a default constructor.)
        } else if *f.bytecode == crate::construct_ic::DEFAULT_DERIVED_CODE {
            flags |= fi_flags::DEFAULT_DERIVED;
        } else if *f.bytecode == crate::construct_ic::DEFAULT_FIELDS_CODE {
            flags |= fi_flags::DEFAULT_FIELDS;
        }
    }
    if f.flags.contains(FunctionFlags::GENERATOR) && !f.flags.contains(FunctionFlags::ASYNC) {
        flags |= fi_flags::GENERATOR;
    }
    if f.flags.contains(FunctionFlags::ASYNC) && !f.flags.contains(FunctionFlags::GENERATOR) {
        flags |= fi_flags::ASYNC;
    }
    if f.flags.contains(FunctionFlags::ASYNC) && f.flags.contains(FunctionFlags::GENERATOR) {
        flags |= fi_flags::ASYNC_GENERATOR;
    }
    flags
}

impl FunctionInfo {
    /// The info of unit function `function_id` (`f`), whose constant pool is `consts` and
    /// whose unit is `unit`. `f.bytecode` must stay at its address while the info lives (the
    /// unit owns both).
    pub fn bytecode(
        f: &ep9_bytecode::Function,
        function_id: u32,
        consts: *const Slot,
        unit: *const LoadedUnit,
        name: FnName,
        records: u8,
    ) -> FunctionInfo {
        let flags = bytecode_flags(f);
        let slot = DispatchSlot::new(
            DispatchKind::Interp,
            f.bytecode.as_ptr().expose_provenance(),
        );
        slot.set_bytecode_call(
            f.parameter_count,
            flags & fi_flags::STRICT != 0,
            flags & fi_flags::CLASS_CONSTRUCTOR != 0,
        );
        FunctionInfo {
            slot: KeptSlot::new(slot),
            register_count: f.register_count,
            parameter_count: f.parameter_count,
            flags,
            function_id,
            code: f.bytecode.as_ptr(),
            code_len: f.bytecode.len() as u32,
            length: f.length,
            consts,
            unit,
            host: None,
            name,
            kind: Some(f.kind),
            feedback: Kept::new(core::ptr::null()),
            invocations: Cell::new(0),
            shared_slots: OnceCell::new(),
            slack_capacity: Cell::new(0),
            leaf_key: 0,
            inferred: Cell::new(0),
            records: Cell::new(records),
            code_set: OnceCell::new(),
            vector: Kept::new(crate::frame::UNDEFINED),
            tier: Cell::new(0),
            leaf: None,
            push: Kept::new(push_word::NEVER),
        }
    }

    pub fn host(f: HostFn, name: &str, length: u32, constructor: bool) -> FunctionInfo {
        let (leaf, leaf_key) = crate::leaf::of_host_function(f);
        FunctionInfo {
            slot: KeptSlot::new(DispatchSlot::empty()),
            register_count: 0,
            parameter_count: 0,
            flags: fi_flags::HOST
                | fi_flags::STRICT
                | if constructor {
                    fi_flags::CONSTRUCTOR
                } else {
                    0
                },
            function_id: u32::MAX,
            code: core::ptr::null(),
            code_len: 0,
            length,
            consts: core::ptr::null(),
            unit: core::ptr::null(),
            host: Some(f),
            name: FnName::Own(name.into()),
            kind: None,
            feedback: Kept::new(core::ptr::null()),
            invocations: Cell::new(0),
            shared_slots: OnceCell::new(),
            slack_capacity: Cell::new(0),
            leaf_key,
            inferred: Cell::new(0),
            records: Cell::new(0),
            code_set: OnceCell::new(),
            vector: Kept::new(crate::frame::UNDEFINED),
            tier: Cell::new(0),
            leaf,
            push: Kept::new(push_word::NEVER),
        }
    }

    /// The info of the debug copy of this unit function, whose bytes are at `code` (`debug/twin.rs`,
    /// which keeps them): the same function with no feedback, no tier code and a set breakpoint bit,
    /// so that no tier takes it.
    pub fn debug_twin(&self, code: *const u8) -> FunctionInfo {
        use crate::select::{CodeSet, Pick};
        debug_assert!(self.is_bytecode() && self.host.is_none());
        let code_set = OnceCell::new();
        let _ = code_set.set(Box::new(crate::unit_loader::UnitCode {
            set: CodeSet {
                breakpoint: true,
                debug_copy: true,
                ..CodeSet::default()
            },
            code: Box::new([]),
            pick: Pick::InterpDebug,
            text: None,
            rw: None,
        }));
        FunctionInfo {
            slot: KeptSlot::new(DispatchSlot::new(
                DispatchKind::Interp,
                code.expose_provenance(),
            )),
            register_count: self.register_count,
            parameter_count: self.parameter_count,
            flags: self.flags | fi_flags::DEBUG_TWIN,
            function_id: self.function_id,
            code,
            code_len: self.code_len,
            length: self.length,
            consts: self.consts,
            unit: self.unit,
            host: None,
            name: match &self.name {
                FnName::Own(name) => FnName::Own(name.clone()),
                FnName::InUnit(name) => FnName::InUnit(name),
            },
            kind: self.kind,
            feedback: Kept::new(core::ptr::null()),
            invocations: Cell::new(0),
            shared_slots: OnceCell::new(),
            slack_capacity: Cell::new(0),
            leaf_key: 0,
            inferred: Cell::new(0),
            records: Cell::new(crate::tier::copy_mark(self.records.get())),
            code_set,
            vector: Kept::new(crate::frame::UNDEFINED),
            tier: Cell::new(0),
            leaf: None,
            push: Kept::new(push_word::NEVER),
        }
    }

    /// A function of a builtin table ([`fi_flags::BUILTIN`]).
    #[inline(always)]
    pub fn is_builtin(&self) -> bool {
        self.flags & fi_flags::BUILTIN != 0
    }

    /// The debug copy of a function ([`fi_flags::DEBUG_TWIN`]).
    #[inline(always)]
    pub fn is_debug_twin(&self) -> bool {
        self.flags & fi_flags::DEBUG_TWIN != 0
    }

    /// The frame info of a VM stub whose code is `code` (one internal opcode).
    pub fn stub(code: *const u8) -> FunctionInfo {
        FunctionInfo {
            slot: KeptSlot::new(DispatchSlot::empty()),
            register_count: 0,
            parameter_count: 0,
            flags: fi_flags::STUB,
            function_id: u32::MAX,
            code,
            code_len: 1,
            length: 0,
            consts: core::ptr::null(),
            unit: core::ptr::null(),
            host: None,
            name: FnName::InUnit(""),
            kind: None,
            feedback: Kept::new(core::ptr::null()),
            invocations: Cell::new(0),
            shared_slots: OnceCell::new(),
            slack_capacity: Cell::new(0),
            leaf_key: 0,
            inferred: Cell::new(0),
            records: Cell::new(0),
            code_set: OnceCell::new(),
            vector: Kept::new(crate::frame::UNDEFINED),
            tier: Cell::new(0),
            leaf: None,
            push: Kept::new(push_word::NEVER),
        }
    }

    #[inline(always)]
    pub fn is_strict(&self) -> bool {
        self.flags & fi_flags::STRICT != 0
    }

    #[inline(always)]
    pub fn is_constructor(&self) -> bool {
        self.flags & fi_flags::CONSTRUCTOR != 0
    }

    #[inline(always)]
    pub fn is_bytecode(&self) -> bool {
        self.flags & fi_flags::BYTECODE != 0
    }

    #[inline(always)]
    pub fn is_class_constructor(&self) -> bool {
        self.flags & fi_flags::CLASS_CONSTRUCTOR != 0
    }

    #[inline(always)]
    pub fn is_derived(&self) -> bool {
        self.flags & fi_flags::DERIVED != 0
    }

    /// The default constructor of a derived class without instance fields
    /// ([`fi_flags::DEFAULT_DERIVED`]).
    #[inline(always)]
    pub fn is_default_derived(&self) -> bool {
        self.flags & fi_flags::DEFAULT_DERIVED != 0
    }

    /// The default constructor of a derived class with instance fields
    /// ([`fi_flags::DEFAULT_FIELDS`]).
    #[inline(always)]
    pub fn is_default_fields(&self) -> bool {
        self.flags & fi_flags::DEFAULT_FIELDS != 0
    }

    /// A (sync) generator function ([`fi_flags::GENERATOR`]).
    #[inline(always)]
    pub fn is_generator(&self) -> bool {
        self.flags & fi_flags::GENERATOR != 0
    }

    /// An async function, not an async generator ([`fi_flags::ASYNC`]).
    #[inline(always)]
    pub fn is_async_function(&self) -> bool {
        self.flags & fi_flags::ASYNC != 0
    }

    /// An async generator function ([`fi_flags::ASYNC_GENERATOR`]).
    #[inline(always)]
    pub fn is_async_generator(&self) -> bool {
        self.flags & fi_flags::ASYNC_GENERATOR != 0
    }

    /// Bytecode offset of `pc`, if `pc` is inside this function's code.
    pub fn offset_of(&self, pc: *const u8) -> Option<u32> {
        if !self.is_bytecode() {
            return None;
        }
        let off = pc.addr().wrapping_sub(self.code.addr());
        (off < self.code_len as usize).then_some(off as u32)
    }

    /// Constant `k` as Value bits (see unit.rs for the non-Value kinds).
    #[inline(always)]
    pub fn constant(&self, k: u32) -> u64 {
        // SAFETY: `consts` points at the pool of this function, and the verifier checked
        // every constant index against the pool length.
        unsafe { (*self.consts.add(k as usize)).bits() }
    }

    pub fn loaded_unit(&self) -> Option<&LoadedUnit> {
        // SAFETY: a non-null `unit` points at a LoadedUnit that the isolate keeps until it
        // drops.
        (!self.unit.is_null()).then(|| unsafe { &*self.unit })
    }

    /// The `Constant` entry `k` of this bytecode function.
    pub fn constant_entry(&self, k: u32) -> &Constant {
        let u = self.loaded_unit().expect("a bytecode function");
        &u.unit.functions[self.function_id as usize].constants[k as usize]
    }

    /// Source position (UTF-8 offset) of the instruction at bytecode `offset`.
    pub fn source_offset(&self, offset: u32) -> Option<u32> {
        let u = self.loaded_unit()?;
        let f = &u.unit.functions[self.function_id as usize];
        position_at(&f.positions, offset)
            .map(|p: PositionEntry| p.source_offset)
            .or(Some(f.source_start))
    }

    /// The source text of this unit function: the bytes `source_start..source_end` of its
    /// unit's decoded source (`ep9_bytecode::Function`; H20 part 2, FN-SMALL). `None` for a
    /// unit that does not embed its source, a host function, a stub, and a range that does
    /// not fall on UTF-8 character boundaries (the verifier checks only `start <= end <=
    /// source_len`). No FunctionInfo field: the range is read from the unit, which lives as
    /// long as the isolate.
    pub fn source_text(&self) -> Option<&str> {
        let u = self.loaded_unit()?;
        let f = &u.unit.functions[self.function_id as usize];
        u.unit
            .source
            .as_deref()?
            .get(f.source_start as usize..f.source_end as usize)
    }

    /// The length in bytes of the wrapper text at the start of `text`, the source text of this function, if it is the
    /// function that a host put around the text of a file (`LoadedUnit::head`, in UTF-16 units of line 1).
    pub fn wrapper_len(&self, text: &str) -> Option<usize> {
        let u = self.loaded_unit()?;
        let f = &u.unit.functions[self.function_id as usize];
        let (head, start) = (u.head.get() as usize, f.source_start as usize);
        if head == 0 || start >= head {
            return None;
        }
        // (the text of the wrapper in front of this function is ASCII)
        let mut units = start;
        let at = text.char_indices().find(|(_, c)| {
            let is_end = units >= head;
            units += c.len_utf16();
            is_end
        });
        at.map(|(at, _)| at)
    }

    /// [`Self::source_text`], with the byte offset of its start in the unit source and the
    /// lone surrogates in its range (`LoadedUnit::lone`, SHIM-TOSTRING; H05-Q3): the text has
    /// U+FFFD at each, where the JS string of eval or `Function()` code, or of a Script unit of
    /// `Cx::run_script_from_code_units`, had that code unit. It is empty for every other unit.
    pub fn source_text_lone(&self) -> Option<(&str, u32, &[crate::unit::LoneUnit])> {
        let text = self.source_text()?;
        let u = self.loaded_unit()?;
        let f = &u.unit.functions[self.function_id as usize];
        let lone = u.lone_within(f.source_start, f.source_end);
        Some((text, f.source_start, lone))
    }
}

/// The name of a function, a `str` for its users. A unit function has the bytes of its unit string:
/// a big unit has 20,000 functions, and nobody reads the names but a stack text.
pub(crate) enum FnName {
    Own(String),
    /// A text of the unit of the function ([`FnName::in_unit`]).
    InUnit(&'static str),
}

impl FnName {
    /// The name of a function of `unit`.
    ///
    /// # Safety
    /// The name is dropped, and no `str` of it is in use, before the unit that owns `s` is dropped
    /// or moves its strings.
    pub unsafe fn in_unit(s: &UnitString) -> FnName {
        match s {
            UnitString::Latin1(b) => match core::str::from_utf8(b) {
                Ok(text) if text.is_ascii() => {
                    let text: *const str = text;
                    // SAFETY: the text stays where it is as long as the name is used (the caller),
                    // and a string of a unit never changes.
                    FnName::InUnit(unsafe { &*text })
                }
                _ => FnName::Own(b.iter().map(|&c| char::from(c)).collect()),
            },
            UnitString::Utf16(u) => FnName::Own(String::from_utf16_lossy(u)),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            FnName::Own(name) => name,
            FnName::InUnit(name) => name,
        }
    }

    /// A copy that needs no unit.
    #[cfg_attr(not(feature = "ic-stats"), allow(dead_code))]
    pub fn clone(&self) -> String {
        self.as_str().to_owned()
    }
}

impl core::ops::Deref for FnName {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq<&str> for FnName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl core::fmt::Display for FnName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl core::fmt::Debug for FnName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::FnName;
    use ep9_bytecode::UnitString;

    /// The name of a unit function is the text of its unit string: its own bytes only for ASCII.
    #[test]
    fn a_name_is_the_text_of_its_unit_string() {
        let long = "n".repeat(300);
        for text in [
            "",
            "f",
            "get x",
            long.as_str(),
            "\u{e9}",
            "\u{ff}a",
            "\u{100}",
            "\u{1f600}",
        ] {
            let string = UnitString::new(text);
            // SAFETY: `string` outlives `name` and does not change.
            let name = unsafe { FnName::in_unit(&string) };
            assert_eq!(name.as_str(), text);
            assert!(name == text && name != "other");
            assert_eq!(
                (format!("{name}"), format!("{name:?}")),
                (text.into(), format!("{text:?}"))
            );
            assert_eq!(name.clone(), text);
            assert_eq!(matches!(name, FnName::InUnit(_)), text.is_ascii());
        }
        // A lone surrogate is shown as U+FFFD, as before.
        let lone = UnitString::from_utf16(&[0x61, 0xd800]);
        // SAFETY: as above.
        assert_eq!(unsafe { FnName::in_unit(&lone) }.as_str(), "a\u{fffd}");
    }
}

/// The push word of a FunctionInfo ([`FunctionInfo::push`]): the 1 load and the 1 compare of a call from
/// T1 code (`t1_call::call_site`).
///
/// ```text
/// bit  63 ........ 34        33   32       31 ............. 0
///      parameter count       T0   SLOPPY   8 * register count
///
/// (word >> 32) <= limit(argc)   <=>   T1 code can push a frame of this function, and argc covers
///                                     its parameters
/// ```
///
/// | Bits | Meaning |
/// |---|---|
/// | `T0` | the function runs in T0 and has a vector (a call has nothing to count); clear: it has form T code, of the JIT or of a unit |
/// | `SLOPPY` | not strict: a receiver that is no object is bound |
/// | the upper half all set ([`push_word::NO_CALL`]) | a class constructor: no call covers it, but a construct pushes its frame (`t1_call::construct_text`) |
/// | all 64 set ([`push_word::NEVER`]) | another path makes the call and the construct: a host function, a VM stub, form N or other native code, a function with no vector, a lazy stub. (The registers have no room in any stack.) |
///
/// It repeats what the dispatch slot, the flags, the counts and `feedback` say. So a tier change
/// still writes the slot, which has the code address: this word has none.
pub(crate) mod push_word {
    pub(crate) const NEVER: u64 = u64::MAX;
    /// The upper half of a word that no call covers. The word of a class constructor has it with the bytes of
    /// the registers in its lower half, for a construct (`t1_call::construct_text`).
    pub(crate) const NO_CALL: u32 = u32::MAX;
    /// Bit 32: the callee is sloppy.
    pub(crate) const SLOPPY: u32 = 1;
    /// Bit 33: the callee runs in T0.
    pub(crate) const T0: u32 = 2;
    /// Parameter and register counts from here on have no room.
    pub(crate) const COUNT_END: u32 = 1 << 28;

    /// Whether a call from T1 code can push a frame with the push word `w`.
    #[inline(always)]
    pub(crate) const fn has_call(w: u64) -> bool {
        (w >> 32) as u32 != NO_CALL
    }

    /// The largest upper half of a push word that a call with `argc` arguments covers.
    #[inline(always)]
    pub(crate) const fn limit(argc: u32) -> u32 {
        debug_assert!(argc < COUNT_END);
        argc * 4 + 3
    }
}

/// The fields of a FunctionInfo that the push word repeats, and the push word: every module reads them, and
/// only the functions here write them, each one with the push word. So a write that leaves an old push word,
/// with which T1 code calls code that is gone, does not compile.
pub(crate) mod kept {
    use super::{FunctionInfo, feedback, push_word};
    use crate::dispatch::{DispatchKind, DispatchSlot, FORM_NESTED, FORM_THREADED};
    use core::cell::Cell;

    /// A field with no setter outside this module.
    #[repr(transparent)]
    pub(crate) struct Kept<T>(Cell<T>);

    impl<T: Copy> Kept<T> {
        pub(super) const fn new(v: T) -> Kept<T> {
            Kept(Cell::new(v))
        }

        #[inline(always)]
        pub(crate) fn get(&self) -> T {
            self.0.get()
        }
    }

    /// The dispatch slot of a FunctionInfo: the reads of [`DispatchSlot`].
    #[repr(transparent)]
    pub(crate) struct KeptSlot(DispatchSlot);

    impl KeptSlot {
        pub(super) const fn new(slot: DispatchSlot) -> KeptSlot {
            KeptSlot(slot)
        }

        #[inline(always)]
        pub(crate) fn kind(&self) -> Option<DispatchKind> {
            self.0.kind()
        }

        #[inline(always)]
        pub(crate) fn kind_byte(&self) -> u8 {
            self.0.kind_byte()
        }

        #[inline(always)]
        pub(crate) fn form(&self) -> u8 {
            self.0.form()
        }

        #[inline(always)]
        pub(crate) fn entry(&self) -> usize {
            self.0.entry()
        }

        /// [`DispatchSlot::note_ran`]: the one write here. The push word and the call word say nothing of it.
        #[inline(always)]
        pub(crate) fn note_ran(&self) {
            self.0.note_ran();
        }

        pub(crate) fn ran(&self) -> bool {
            self.0.ran()
        }

        #[inline(always)]
        pub(crate) fn call_word(&self) -> u32 {
            self.0.call_word()
        }

        #[inline(always)]
        pub(crate) fn call_word_again(&self) -> u32 {
            self.0.call_word_again()
        }

        #[inline(always)]
        pub(crate) fn is_lazy(&self) -> bool {
            self.0.is_lazy()
        }

        #[inline(always)]
        pub(crate) fn is_debug_copy(&self) -> bool {
            self.0.is_debug_copy()
        }

        #[inline(always)]
        pub(crate) fn compiled(&self) -> Option<core::ptr::NonNull<FunctionInfo>> {
            self.0.compiled()
        }
    }

    impl FunctionInfo {
        /// Installs code of the form `form` in the dispatch slot.
        pub(crate) fn install(&self, kind: DispatchKind, entry: usize, form: u8) {
            self.slot.0.install_form(kind, entry, form);
            self.push_changed();
        }

        /// Puts the function back on T0.
        pub(crate) fn install_bytecode(&self) {
            self.install(
                DispatchKind::Interp,
                self.code.expose_provenance(),
                FORM_NESTED,
            );
        }

        /// Makes the function a stub of a lazy eval unit ([`DispatchSlot::mark_lazy`]).
        pub(crate) fn mark_lazy(&self) {
            self.slot.0.mark_lazy();
            self.push_changed();
        }

        /// Sets the compiled function of a stub ([`DispatchSlot::set_compiled`]).
        pub(crate) fn set_compiled(&self, info: &FunctionInfo) {
            self.slot.0.set_compiled(info);
            self.push_changed();
        }

        /// Sends the calls of the function to its debug copy ([`DispatchSlot::set_debug_copy`]). Only
        /// `debug::reselect` calls it. It has no push word then: entry 22 makes the calls from T1 code.
        pub(crate) fn set_debug_copy(&self, twin: usize) {
            self.slot.0.set_debug_copy(twin);
            self.push_changed();
        }

        /// The function has its vector `v` now, in the unit slot `slot` (`feedback::make`).
        #[inline(always)]
        pub(crate) fn link_vector(&self, slot: *const feedback::Slot, v: u64) {
            self.feedback.0.set(slot);
            self.vector.0.set(v);
            self.slot.0.vector_made();
            self.push_changed();
        }

        /// Writes the push word again, right after a write of a field that it repeats.
        fn push_changed(&self) {
            self.push.0.set(self.push_now());
        }

        /// The push word that the other fields say.
        pub(crate) fn push_now(&self) -> u64 {
            let t0 = match self.slot.kind() {
                Some(DispatchKind::Interp) if !self.feedback.get().is_null() => push_word::T0,
                Some(DispatchKind::Baseline | DispatchKind::AotBaseline)
                    if self.slot.form() == FORM_THREADED =>
                {
                    0
                }
                _ => return push_word::NEVER,
            };
            if !self.is_bytecode()
                || self.parameter_count >= push_word::COUNT_END
                || self.register_count >= push_word::COUNT_END
            {
                return push_word::NEVER;
            }
            let sloppy = if self.is_strict() {
                0
            } else {
                push_word::SLOPPY
            };
            let call = if self.is_class_constructor() {
                push_word::NO_CALL
            } else {
                self.parameter_count << 2 | t0 | sloppy
            };
            u64::from(call) << 32 | u64::from(8 * self.register_count)
        }
    }
}
