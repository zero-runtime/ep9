//! The layout facts native code bakes in (C-18, doc 13 C-18; M5-P0 P0-VM5): byte offsets of
//! the interpreter `Cx`, FunctionInfo, VM frames, cells and IC data, kind ids, and the
//! RuntimeTable that native code calls. Not a stable API (`#[doc(hidden)]`): JIT code, AOT
//! unit text and Spike C read these values, so each value is part of one contract version
//! (`versions.rs`).
//!
//! Until M5-P0 this was `native::layout`, behind the `spike-native` feature. C-18 (doc 13:694)
//! moved it out of the gate, with the three native `Cx` fields (`native_limit`,
//! `runtime_table`, `unit_data`) and the [`RuntimeTable`] type, so every build has one `Cx`
//! layout. The process table (`native::RUNTIME_TABLE`) and its functions are in every build
//! since M7-P3 A2-ENTRY (MC-w30-8); before, they were behind `spike-native` (null otherwise).
//!
//! Each export names the one version that owns it (MC-w15-5; doc 13 C-18 and §7.3): VM_LAYOUT
//! (`Cx`, FunctionInfo and RuntimeTable offsets, not the table length: C-18), FRAME (frame
//! offsets from fp, MC-w16-18), OBJECT_LAYOUT (cells, fields and kind ids), IC_LAYOUT (feedback
//! and IC data), DEOPT_META (the deopt exit) or the Value encoding. Numbers: `versions.rs`; a
//! change of any value moves its owner's version (a RuntimeTable append moves none, H13-Q3).
//!
//! No item here is read by T0 code; the module adds no instruction to a handler.

use core::mem::offset_of;

use crate::dispatch::DispatchSlot;
use crate::elements::kind as ek;
use crate::feedback::fv;
use crate::frame::{HEADER, slot};
use crate::ic::smi;
use crate::interp::Cx;
use crate::object::{arr, ctxf, delems, elems, fun, obj};
use crate::props_index::pif;
use crate::unit::FunctionInfo;

/// The `Cx` that native code gets and passes back to the table functions. Opaque: native code
/// reads its fields at the offsets of this module only.
#[repr(C)]
pub struct NativeCx {
    _opaque: [u8; 0],
}

/// Declares function pointer types with the native-code ABI: `extern "sysv64"` on x86-64 (every
/// OS), `extern "C"` elsewhere (aarch64). Both are non-unwinding ABIs.
macro_rules! native_fn_types {
    ($($(#[$m:meta])* $name:ident = fn($($t:ty),*);)*) => {$(
        $(#[$m])*
        #[cfg(target_arch = "x86_64")]
        pub type $name = unsafe extern "sysv64" fn($($t),*) -> u64;
        $(#[$m])*
        #[cfg(not(target_arch = "x86_64"))]
        pub type $name = unsafe extern "C" fn($($t),*) -> u64;
    )*};
}

native_fn_types! {
    /// A native slot entry: `(cx, fp) -> acc`. `fp` is the function's own frame, pushed and
    /// published by the caller. The result is the accumulator bits, or 0 if an exception is
    /// pending.
    NativeEntry = fn(*mut NativeCx, *mut u64);
    /// A table function with no value operand: `(cx, fp, bytecode offset) -> acc or 0`.
    RtFn0 = fn(*mut NativeCx, *mut u64, u32);
    /// A table function with one value operand: `(cx, fp, bytecode offset, v) -> acc or 0`.
    RtFn1 = fn(*mut NativeCx, *mut u64, u32, u64);
    /// A table function with two value operands: `(cx, fp, bytecode offset, l, r) -> acc or 0`.
    RtFn2 = fn(*mut NativeCx, *mut u64, u32, u64, u64);
    /// The compare function: `(cx, fp, bytecode offset, op, l, r) -> true/false bits or 0`
    /// (`op` from `native::cmp`, feature `spike-native`).
    RtCompareFn = fn(*mut NativeCx, *mut u64, u32, u32, u64, u64);
    /// A table function with three value operands: `(cx, fp, bytecode offset, a, b, c) -> acc
    /// or 0` (M4-P3 KEYED: [`RuntimeTable::set_keyed`]).
    RtFn3 = fn(*mut NativeCx, *mut u64, u32, u64, u64, u64);
}

/// The runtime functions native code calls, at fixed offsets (`#[repr(C)]`, the `RT_*`
/// constants below), reached through `Cx::runtime_table` (the process table in every build
/// since M7-P3; null before). Every function takes `(cx, fp, off, ..)`:
/// `cx` is the [`NativeCx`] native code got, `fp` its own frame, `off` the bytecode offset of
/// the instruction it runs. Each one first publishes `fp` and saves `off` in the frame's offset
/// slot (`Runtime::enter`), then returns the accumulator bits, or 0 if an exception is
/// pending. None of them unwinds: a panic inside one aborts the process at its non-unwinding
/// ABI boundary.
#[repr(C)]
#[derive(Debug)]
pub struct RuntimeTable {
    /// The interrupt poll (budget exhausted, for example at a `JumpLoop`): resets
    /// `Cx::budget` and handles termination (`slow::interrupt`). True bits, or 0 when the
    /// isolate terminates.
    pub poll: RtFn0,
    /// Runs the call or construct instruction at `off` (any `Call*` but `CallWithSpread`, and
    /// `Construct`) to its end and returns the result: a native callee is entered at once
    /// (nested), any other callee goes through `call::call_with` / `construct_with` (T0 code
    /// runs a nested dispatch). Operand: the accumulator (new.target for `Construct`).
    pub call_any: RtFn1,
    /// `l + r` (the `Add` cold path, `conv::binary`).
    pub add: RtFn2,
    /// `v + 1` after ToNumeric (the `Inc` cold path).
    pub inc: RtFn1,
    /// `l OP r` for `op` in `native::cmp` (the `Test*` cold paths, `conv::compare`).
    pub compare: RtCompareFn,
    /// Throws the catchable RangeError "Maximum call stack size exceeded" (a failed native
    /// stack compare in a prologue). Always 0.
    pub stack_overflow: RtFn0,
    /// `throw v` (the `Throw` cold path: records the throw site). Always 0.
    pub throw: RtFn1,
    /// Placement (b) (P4-PLACEMENT-B): unwinds the pending exception from the instruction at
    /// `off` of the (b) frame `fp` (`error::unwind`). It sets `Cx::out_fp`/`Cx::out_pc` to the
    /// frame and pc where the run goes on (a handler, or the EXIT stub) and returns the
    /// accumulator there: the exception, or 0 when no handler of this run catches it (unlike
    /// the other entries, 0 is a normal result here). (b) code then pops its native frame
    /// record and tail-jumps to `cx.table[*out_pc]` with `(cx, out_pc, out_fp, result)`.
    pub unwind: RtFn0,
    /// `o[k]` (M4-P3 KEYED, P2-ORCH-6): the generic keyed load of the `GetKeyedProperty` at
    /// `off` (`slow::prop`, `property::get_keyed`; a private name takes the private path).
    /// Operands: the receiver and the key. The loaded value, or 0. It records no feedback
    /// here; T1 code does not call it (its keyed loads run in `step1`, entry 14, which records).
    pub get_keyed: RtFn2,
    /// `o[k] = v` (M4-P3 KEYED, P2-ORCH-6): the generic keyed store of the `SetKeyedProperty`
    /// at `off`, strict when the frame's function is strict (a failed store throws a
    /// TypeError there). Operands: the receiver, the key and the value. `v`, or 0. No
    /// feedback.
    pub set_keyed: RtFn3,
    /// The eager deopt entry (M5-P0, V10-D39; H29, SC WI-SC0): native code's shared exit calls
    /// it for a failed guard. Operands: the address of the register dump and the native frame
    /// pointer (x29) of the exit. It decodes the exit's record (`deopt.rs`), rebuilds the VM
    /// frame, sets `Cx::out_fp`/`Cx::out_pc` as [`RuntimeTable::unwind`] does and returns the
    /// accumulator there. It calls no recording function (MC-w15-6). M5-P0: a stub that
    /// throws "deopt not built" and returns 0; M5-P1 SPIKEC-5 builds it.
    pub deopt: RtFn2,
    /// The global load (M6-P0 VM6, V11-D43; SC D4): the value of the global binding that the
    /// `LdaGlobal` or `LdaGlobalInsideTypeof` at `off` names (its name constant comes from the
    /// bytecode, so native code bakes no heap constant). It runs T0's GetBindingValue of the
    /// global environment (the script lexical record, then the global object) and records no
    /// feedback (MC-w15-6). The value, or 0 with a pending exception: the ReferenceError of a
    /// TDZ binding or of a missing name outside `typeof`, or the throw of a getter or a trap.
    pub load_global: RtFn0,
    /// The allocation-site entry of an array literal that native code made (M8-P2 A2-CUT,
    /// MC-w20-4 (3); a recording entry, doc 13:349): the object-model part of T0's literal
    /// cold path (`literal_site::array_site`: the site's ALLOC_SITE handler, its birth kind
    /// and count, the array's back pointer). Operands: the feedback slot of the site and the
    /// new array; the site is (the FunctionInfo of `fp`, the slot), passed in, never found
    /// from the top frame. The `CreateArrayLiteral` or `CreateEmptyArrayLiteral` at `off`
    /// must name that slot. The array, or 0.
    pub alloc_site: RtFn2,
    /// The clone entry of a `CloneObject` that native code ran (M8-P2 A2-CUT, MC-w20-4 (3);
    /// a recording entry): the object-model part of T0's clone cold path
    /// (`literal_site::miss_clone`: the result shape's fields widened to any value, under the
    /// same conditions). Operands: the feedback slot of the site, the source and the result;
    /// the `CloneObject` at `off` must name that slot. The result, or 0.
    pub clone_widen: RtFn3,
    pub tail: RuntimeTableTail,
}
// ---- Cx (the isolate register points at it): VM_LAYOUT ----
/// VM_LAYOUT. `Cx::stack_limit`: VM frames must end at or below this slot (a `*mut u64`).
pub const CX_STACK_LIMIT: usize = offset_of!(Cx, stack_limit);
/// VM_LAYOUT. `Cx::budget` (i64): one unit per loop back edge and per function entry; call
/// [`RuntimeTable::poll`] when it reaches 0.
pub const CX_BUDGET: usize = offset_of!(Cx, budget);
/// VM_LAYOUT. `Cx::global_this` (Value bits): the receiver a sloppy callee gets for
/// undefined/null.
pub const CX_GLOBAL_THIS: usize = offset_of!(Cx, global_this);
/// VM_LAYOUT. `Cx::interrupt` (`*const AtomicU32`): the interrupt word.
pub const CX_INTERRUPT: usize = offset_of!(Cx, interrupt);
/// VM_LAYOUT. `Cx::native_limit` (usize): the lowest native stack address native code may
/// reach; the prologue's one compare.
pub const CX_NATIVE_LIMIT: usize = offset_of!(Cx, native_limit);
/// VM_LAYOUT. `Cx::runtime_table` (`*const RuntimeTable`; in every build since M7-P3).
pub const CX_RUNTIME_TABLE: usize = offset_of!(Cx, runtime_table);
/// VM_LAYOUT. `Cx::unit_data` (usize; M3-P1 SP-UNIT, H35-Q9): the isolate's unit-data
/// directory, one word per unit slot, each the base of the isolate's RW copy of the unit in
/// that slot (0: none). Unit code loads its unit-data register (x27 / r14) from it on entry.
/// 0 = no directory.
pub const CX_UNIT_DATA: usize = offset_of!(Cx, unit_data);
/// VM_LAYOUT. `Cx::table`: the 256 handler addresses of the dispatch (H15: at offset 0).
/// Placement (b) code (P4-PLACEMENT-B) leaves with a tail jump to `table[*pc]`.
pub const CX_TABLE: usize = offset_of!(Cx, table);
/// VM_LAYOUT. `Cx::out_fp` (`*mut u64`): the frame [`RuntimeTable::unwind`] continues in.
pub const CX_OUT_FP: usize = offset_of!(Cx, out_fp);
/// VM_LAYOUT. `Cx::out_pc` (`*const u8`): the pc [`RuntimeTable::unwind`] continues at.
pub const CX_OUT_PC: usize = offset_of!(Cx, out_pc);

// ---- RuntimeTable: VM_LAYOUT (an H13 index list, append-only) ----
/// VM_LAYOUT. Entry 0.
pub const RT_POLL: usize = offset_of!(RuntimeTable, poll);
/// VM_LAYOUT. Entry 1.
pub const RT_CALL_ANY: usize = offset_of!(RuntimeTable, call_any);
/// VM_LAYOUT. Entry 2.
pub const RT_ADD: usize = offset_of!(RuntimeTable, add);
/// VM_LAYOUT. Entry 3.
pub const RT_INC: usize = offset_of!(RuntimeTable, inc);
/// VM_LAYOUT. Entry 4.
pub const RT_COMPARE: usize = offset_of!(RuntimeTable, compare);
/// VM_LAYOUT. Entry 5.
pub const RT_STACK_OVERFLOW: usize = offset_of!(RuntimeTable, stack_overflow);
/// VM_LAYOUT. Entry 6.
pub const RT_THROW: usize = offset_of!(RuntimeTable, throw);
/// VM_LAYOUT. Entry 7 (P4-PLACEMENT-B).
pub const RT_UNWIND: usize = offset_of!(RuntimeTable, unwind);
/// VM_LAYOUT. Entry 8 (M4-P3 KEYED, P2-ORCH-6): the generic keyed load.
pub const RT_GET_KEYED: usize = offset_of!(RuntimeTable, get_keyed);
/// VM_LAYOUT. Entry 9 (M4-P3 KEYED): the generic keyed store.
pub const RT_SET_KEYED: usize = offset_of!(RuntimeTable, set_keyed);
/// VM_LAYOUT. Entry 10 (M5-P0, V10-D39): the eager deopt entry.
pub const RT_DEOPT: usize = offset_of!(RuntimeTable, deopt);
/// VM_LAYOUT. Entry 11 (M6-P0 VM6, V11-D43): the global load.
pub const RT_LOAD_GLOBAL: usize = offset_of!(RuntimeTable, load_global);
/// VM_LAYOUT. Entry 12 (M8-P2 A2-CUT, MC-w20-4 (3)): the array-literal allocation site.
pub const RT_ALLOC_SITE: usize = offset_of!(RuntimeTable, alloc_site);
/// VM_LAYOUT. Entry 13 (M8-P2 A2-CUT, MC-w20-4 (3)): the clone widening.
pub const RT_CLONE_WIDEN: usize = offset_of!(RuntimeTable, clone_widen);

// ---- FunctionInfo: VM_LAYOUT ----
/// VM_LAYOUT. FunctionInfo: the start of its bytecode (`*const u8`).
pub const FI_CODE: usize = offset_of!(FunctionInfo, code);
/// VM_LAYOUT. FunctionInfo: the dispatch slot kind byte (`DispatchKind`).
pub const FI_SLOT_KIND: usize = offset_of!(FunctionInfo, slot) + DispatchSlot::KIND_OFFSET;
/// VM_LAYOUT. FunctionInfo: the dispatch slot entry (usize).
pub const FI_SLOT_ENTRY: usize = offset_of!(FunctionInfo, slot) + DispatchSlot::ENTRY_OFFSET;
/// VM_LAYOUT. FunctionInfo: register count (u32).
pub const FI_REGISTER_COUNT: usize = offset_of!(FunctionInfo, register_count);
/// VM_LAYOUT. FunctionInfo: parameter count (u32).
pub const FI_PARAMETER_COUNT: usize = offset_of!(FunctionInfo, parameter_count);
/// VM_LAYOUT (MC-w13-14). FunctionInfo: `feedback`, a pointer to the unit slot that holds the
/// function's FEEDBACK cell (null: no vector yet).
pub const FI_FEEDBACK: usize = offset_of!(FunctionInfo, feedback);

/// VM_LAYOUT. The low byte of the upper half of the push word of a FunctionInfo, with the bit [`PUSH_T0`].
pub const FI_PUSH_BITS: usize = offset_of!(FunctionInfo, push) + 4;
/// VM_LAYOUT. Set in that byte: the function has no code of form T.
pub const PUSH_T0: u8 = crate::function_info::push_word::T0 as u8;
/// VM_LAYOUT. The words that the frames of bodies in optimized text (`crate::deopt`, inline frames) may have above
/// the registers of their function: that text tests no limit for them, so they lie past `CX_STACK_LIMIT` in the
/// worst case, and the site room of the VM stack comes after them.
pub const INLINE_ROOM: u32 = 256;
/// VM_LAYOUT. The bytes of a FunctionInfo. Those of a unit are 1 array, in the order of the function ids.
pub const FI_SIZE: usize = size_of::<FunctionInfo>();

// ---- VM frames (frame.rs, H14): byte offsets from fp; FRAME (MC-w16-18) ----
/// FRAME. Header words between the receiver and `r0`.
pub const FRAME_HEADER_WORDS: usize = HEADER;
/// FRAME. Caller fp (native word).
pub const FP_CALLER_FP: isize = slot::CALLER_FP * 8;
/// FRAME. Return pc (native word): the bytecode pc after the call instruction.
pub const FP_RETURN_PC: isize = slot::RETURN_PC * 8;
/// FRAME. The function object (Value).
pub const FP_CALLEE: isize = slot::CALLEE * 8;
/// FRAME. Argument count (int32), plus the construct bit.
pub const FP_ARGC: isize = slot::ARGC * 8;
/// FRAME. FunctionInfo (native word).
pub const FP_FUNCTION_INFO: isize = slot::FUNCTION_INFO * 8;
/// FRAME. new.target (Value; undefined for a native call), or the generator object in a
/// resumed frame.
pub const FP_NEW_TARGET: isize = slot::NEW_TARGET * 8;
/// FRAME. Current context (Value).
pub const FP_CONTEXT: isize = slot::CONTEXT * 8;
/// FRAME. Bytecode offset of the current instruction (int32); the table functions write it.
pub const FP_BYTECODE_OFFSET: isize = slot::BYTECODE_OFFSET * 8;
/// FRAME. The receiver.
pub const FP_RECEIVER: isize = slot::RECEIVER * 8;

/// FRAME. Byte offset from fp of parameter `a<i>` (`i < max(argc, parameter_count)`).
pub const fn fp_param(i: u32) -> isize {
    (slot::PARAM0 - i as isize) * 8
}

/// FRAME. Byte offset from fp of register `r<i>`.
pub const fn fp_register(i: u32) -> isize {
    i as isize * 8
}

// ---- Value encoding ----
/// Value encoding (`ep9_value::encoding::VERSION`). A frame's caller fp and return pc words,
/// and every native word in a cell, are `address + NATIVE_WORD_OFFSET` (frame.rs `native`;
/// one bit, 2^49, so an `eor` decodes them).
pub const NATIVE_WORD_OFFSET: u64 = ep9_value::encoding::DOUBLE_ENCODE_OFFSET;
/// Value encoding. The hole (`frame::HOLE`, `Value::EMPTY`): an empty element; in a feedback
/// key half, the polymorphic or megamorphic marker (an empty key half is undefined).
pub const HOLE: u64 = crate::frame::HOLE;

// ---- cells and kind ids: OBJECT_LAYOUT ----
//
// The constants below are what `spikes/spike-c/src/vm_layout.rs` kept by hand until M4-P4
// (same names there), taken from the VM's own definitions, so a layout change moves them. A
// change of any value is a layout change for native code and unit text.

/// OBJECT_LAYOUT. Word0 bytes 0-3: the ShapeId that an IC guard compares (`ep9_value`
/// `Word0::SHAPE_ID_OFFSET`; an `ldr w` at +0).
pub const SHAPE_ID_BYTE: u32 = ep9_value::Word0::SHAPE_ID_OFFSET as u32;
/// OBJECT_LAYOUT. The kind byte of a cell: byte 5 of word0 (`ep9_value` `Word0::KIND_OFFSET`;
/// an `ldrb` at +5).
pub const KIND_BYTE: u32 = ep9_value::Word0::KIND_OFFSET as u32;
/// OBJECT_LAYOUT. Kind id of an ordinary object (`kinds::OBJECT`).
pub const KIND_OBJECT: u8 = crate::kinds::OBJECT.get();
/// OBJECT_LAYOUT. Kind id of an Array (`kinds::ARRAY`).
pub const KIND_ARRAY: u8 = crate::kinds::ARRAY.get();
/// OBJECT_LAYOUT. The first in-object field of an OBJECT (no fixed fields): field `f` is at
/// `OBJECT_FIELDS + 8f` (`object::obj::FIXED`).
pub const OBJECT_FIELDS: u32 = obj::FIXED as u32;
/// OBJECT_LAYOUT. A JS object's elements store (every JS kind from M5-P1, H18-Q3; arrays
/// before): an elements cell, or undefined (`object::obj::ELEMENTS`).
pub const ARRAY_ELEMENTS: u32 = obj::ELEMENTS as u32;
/// OBJECT_LAYOUT. ARRAY: the length, an int32 Value below 2^31, a double Value from 2^31 on (M5-P2
/// ELEM2; `object::arr::LENGTH`). The double form is declared, no reader yet (V11-D39).
pub const ARRAY_LENGTH: u32 = arr::LENGTH as u32;
/// OBJECT_LAYOUT. ELEMENTS: the capacity, an int32 Value (`object::elems::CAPACITY`).
pub const ELEMENTS_CAPACITY: u32 = elems::CAPACITY as u32;
/// OBJECT_LAYOUT. ELEMENTS: the first value; value `i` is at `ELEMENTS_DATA + 8i`
/// (`object::elems::DATA`).
pub const ELEMENTS_DATA: u32 = elems::DATA as u32;
/// OBJECT_LAYOUT. FUNCTION cell field: its FunctionInfo (native word; `object::fun::INFO`).
pub const FUNCTION_INFO: usize = fun::INFO;
/// OBJECT_LAYOUT. FUNCTION cell field: its context (Value; `object::fun::CONTEXT`).
pub const FUNCTION_CONTEXT: usize = fun::CONTEXT;
/// The kind byte of an ITERATOR cell.
pub const KIND_ITERATOR: u8 = crate::kinds::ITERATOR.get();
/// The byte offset of the iterated value of an ITERATOR cell.
pub const ITERATOR_OBJECT: usize = crate::object::iter::ITERATED;
/// The byte offset of its next index (an int32 Value).
pub const ITERATOR_NEXT: usize = crate::object::iter::NEXT;
/// The byte offset of its kind (an int32 Value); 0: it gives the values.
pub const ITERATOR_GIVES: usize = crate::object::iter::KIND;
const _: () = assert!(crate::object::iter_kind::VALUES == 0);
/// OBJECT_LAYOUT (MC-w16-16). CONTEXT cell: the enclosing context (Value; `object::ctxf`).
pub const CONTEXT_PREVIOUS: u32 = ctxf::PREVIOUS as u32;
/// OBJECT_LAYOUT. CONTEXT cell: the scope word (a native word to the context's
/// `ContextScope`).
pub const CONTEXT_SCOPE: u32 = ctxf::SCOPE as u32;
/// OBJECT_LAYOUT. CONTEXT cell: the slot count (an int32 Value).
pub const CONTEXT_LENGTH: u32 = ctxf::LENGTH as u32;
/// OBJECT_LAYOUT. CONTEXT cell: slot 0; slot `i` is at `CONTEXT_SLOTS + 8i`.
pub const CONTEXT_SLOTS: u32 = ctxf::SLOTS as u32;
/// OBJECT_LAYOUT. Kind id of an ELEMENTS cell (65): Values (`kinds::ELEMENTS`). The only
/// elements cell native code may read as Values (V10-D9b).
pub const KIND_ELEMENTS: u8 = crate::kinds::ELEMENTS.get();
/// OBJECT_LAYOUT (5). Kind id of an ELEMENTS_DOUBLE cell (81): raw f64 data
/// (`kinds::ELEMENTS_DOUBLE`).
pub const KIND_ELEMENTS_DOUBLE: u8 = crate::kinds::ELEMENTS_DOUBLE.get();
/// OBJECT_LAYOUT (5). Kind id of an ELEMENTS_DICT cell (82): dictionary elements
/// (`kinds::ELEMENTS_DICT`).
pub const KIND_ELEMENTS_DICT: u8 = crate::kinds::ELEMENTS_DICT.get();
/// OBJECT_LAYOUT (5). ELEMENTS_DOUBLE: the capacity, an int32 Value (`object::delems`).
pub const ELEMENTS_DOUBLE_CAPACITY: u32 = delems::CAPACITY as u32;
/// OBJECT_LAYOUT (5). ELEMENTS_DOUBLE: raw f64 `i` is at `ELEMENTS_DOUBLE_DATA + 8i`.
pub const ELEMENTS_DOUBLE_DATA: u32 = delems::DATA as u32;
/// OBJECT_LAYOUT (5). ELEMENTS_DOUBLE: the hole, a NaN no store writes (`object::delems`).
pub const ELEMENTS_DOUBLE_HOLE: u64 = delems::HOLE;
/// OBJECT_LAYOUT (5). The bits of a shape's `counts` word (+48) that hold its elements kind
/// (`shape::ELEMENTS_KIND_SHIFT`, 4 bits).
pub const SHAPE_ELEMENTS_KIND_SHIFT: u32 = crate::shape::ELEMENTS_KIND_SHIFT;
/// OBJECT_LAYOUT (5). Elements kinds (`elements::kind`; 0-5: bit 0 = holey; 7, 8 views; 9-15 free).
pub const ELEMENTS_KIND_PACKED_INT32: u8 = ek::PACKED_INT32;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_HOLEY_INT32: u8 = ek::HOLEY_INT32;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_PACKED_DOUBLE: u8 = ek::PACKED_DOUBLE;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_HOLEY_DOUBLE: u8 = ek::HOLEY_DOUBLE;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_PACKED_ELEMENTS: u8 = ek::PACKED_ELEMENTS;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_HOLEY_ELEMENTS: u8 = ek::HOLEY_ELEMENTS;
/// OBJECT_LAYOUT (5).
pub const ELEMENTS_KIND_DICTIONARY: u8 = ek::DICTIONARY;
// The 4 OBJECT_LAYOUT facts below were Spike C hand facts until M6-P0 (`HAND_FACTS`,
// MC-w20-7, MC-w23-9; plan v11 §2.4 step 3, v11in #2): the M5-P2 guards read them.
/// OBJECT_LAYOUT. The cage alignment of the shape rule: an ep9_vm cage is aligned to this and
/// no larger, so the shape of a cell is the cell at `(address & !(SHAPE_CAGE_ALIGN - 1)) |
/// ShapeId` (`shape::CAGE_ALIGN`, `shape::shape_of`).
pub const SHAPE_CAGE_ALIGN: u64 = crate::shape::CAGE_ALIGN as u64;
/// OBJECT_LAYOUT. A shape's `counts` word, an int32 Value whose bits 28-31
/// ([`SHAPE_ELEMENTS_KIND_SHIFT`]) are the elements kind of its objects (`shape.rs`
/// `shf::COUNTS`, a private module: `tests::layout6` proves the value on live shapes).
pub const SHAPE_COUNTS: u32 = 48;
/// OBJECT_LAYOUT (8). A shape's `flags` word, an int32 Value (`shape.rs` `shf::FLAGS`): bits 0-3
/// as built (EXTENSIBLE 1, DICTIONARY 2, PROTOTYPE 4, UNIQUE 8) and the level bits below.
pub const SHAPE_FLAGS: u32 = 56;
/// OBJECT_LAYOUT (8). Shape flag bit 4: every element of the Array is not configurable
/// (`shape::level::SEALED`; H18 "extra element kinds").
pub const SHAPE_FLAG_SEALED: i32 = crate::shape::level::SEALED;
/// OBJECT_LAYOUT (8). Shape flag bit 5, always with [`SHAPE_FLAG_SEALED`]: every element is
/// also not writable, and `length` is not writable (`shape::level::FROZEN`).
pub const SHAPE_FLAG_FROZEN: i32 = crate::shape::level::FROZEN;
/// OBJECT_LAYOUT. Kind id of a shape cell (`kinds::SHAPE`).
pub const KIND_SHAPE: u8 = crate::kinds::SHAPE.get();
/// OBJECT_LAYOUT. Kind id of a CONTEXT cell (`kinds::CONTEXT`; the `LoadContextSlot` guard).
pub const KIND_CONTEXT: u8 = crate::kinds::CONTEXT.get();
// OBJECT_LAYOUT 6 (M6-P0, plan v11 §2.3): the PROPS_INDEXED cell (built by M6-P1 DICT1) and the
// FUSE cell (built by M6-P2 FUSE-PI). Declared, no reader yet: no native code reads them.
/// OBJECT_LAYOUT (6). Kind id of a PROPS_INDEXED cell (84; `kinds::PROPS_INDEXED`): the
/// property table of a dictionary-mode object with more than 8 entries.
pub const KIND_PROPS_INDEXED: u8 = crate::kinds::PROPS_INDEXED.get();
/// OBJECT_LAYOUT (6). PROPS_INDEXED: the entry capacity, an int32 Value (`props_index::pif`).
pub const PROPS_INDEXED_CAPACITY: u32 = pif::CAPACITY as u32;
/// OBJECT_LAYOUT (6). PROPS_INDEXED: the live entries (not the deleted ones), an int32 Value.
pub const PROPS_INDEXED_COUNT: u32 = pif::COUNT as u32;
/// OBJECT_LAYOUT (6). PROPS_INDEXED: the hash index, an ELEMENTS 65 cell (+16 `used`, int32
/// buckets from +24), or undefined when 8 or fewer entries are live.
pub const PROPS_INDEXED_INDEX: u32 = pif::INDEX as u32;
/// OBJECT_LAYOUT (6). PROPS_INDEXED: entry `i` (key, value, int32 attributes) is at
/// `PROPS_INDEXED_ENTRIES + PROPS_INDEXED_ENTRY_SIZE * i`, as in a PROPS cell.
pub const PROPS_INDEXED_ENTRIES: u32 = pif::ENTRIES as u32;
/// OBJECT_LAYOUT (6). PROPS_INDEXED: bytes per entry.
pub const PROPS_INDEXED_ENTRY_SIZE: u32 = pif::ENTRY as u32;
/// OBJECT_LAYOUT (6). Kind id of a FUSE cell (83; `kinds::FUSE`): a realm's static fuse block,
/// held as the intrinsic `IntrinsicId::RealmFuses` and mirrored by `Root::RealmFuses`.
pub const KIND_FUSE: u8 = crate::kinds::FUSE.get();
/// OBJECT_LAYOUT (6). FUSE: static fuse `i` (`fuse::STATIC` index) is the u32 at
/// `FUSE_ENTRIES + FUSE_ENTRY_SIZE * i` (raw words, no Value; the GC traces none).
pub const FUSE_ENTRIES: u32 = 8;
/// OBJECT_LAYOUT (6). FUSE: bytes per entry (an `ldr w`).
pub const FUSE_ENTRY_SIZE: u32 = 4;
/// OBJECT_LAYOUT (6). FUSE: the entry value of an intact fuse; a popped one is 0.
pub const FUSE_INTACT: u32 = 1;
/// OBJECT_LAYOUT (6). FUSE: the cell size, one entry per static fuse, rounded up to 8.
pub const FUSE_SIZE: u32 =
    (FUSE_ENTRIES + FUSE_ENTRY_SIZE * crate::fuse::STATIC.len() as u32).next_multiple_of(8);

// ---- feedback and IC data: IC_LAYOUT ----
/// IC_LAYOUT. FEEDBACK cell: the FunctionInfo of its function, a native word
/// (`feedback::fv::INFO`).
pub const FEEDBACK_INFO: u32 = fv::INFO as u32;
/// IC_LAYOUT. FEEDBACK cell: the first slot (`feedback::fv::SLOTS`).
pub const FEEDBACK_SLOTS: u32 = fv::SLOTS as u32;
/// IC_LAYOUT. FEEDBACK cell: bytes per slot, the key (weak) then the value
/// (`feedback::fv::SLOT_SIZE`, `KEY`, `VALUE`).
pub const FEEDBACK_SLOT_SIZE: u32 = fv::SLOT_SIZE as u32;
/// IC_LAYOUT. A feedback slot: the key half (weak).
pub const FEEDBACK_KEY: u32 = fv::KEY as u32;
/// IC_LAYOUT. A feedback slot: the value half (strong).
pub const FEEDBACK_VALUE: u32 = fv::VALUE as u32;
/// IC_LAYOUT. POLY_IC cell: the first case, a key (weak) then a handler (`ic::pc::CASES`;
/// also proved on a live POLY_IC cell by `tests::native` and `tests::layout5`).
pub const POLY_CASES: u32 = crate::ic::pc::CASES as u32;
/// IC_LAYOUT. POLY_IC cell: bytes per case (`ic::pc::CASE`).
pub const POLY_CASE_SIZE: u32 = crate::ic::pc::CASE as u32;
/// IC_LAYOUT (MC-w16-4). POLY_IC case: the handler half, after the key; case `i`'s handler is
/// at `POLY_CASES + POLY_CASE_SIZE * i + POLY_HANDLER` (`ic::pc::HANDLER`).
pub const POLY_HANDLER: u32 = crate::ic::pc::HANDLER as u32;
/// IC_LAYOUT. POLY_IC cell: cases per cell (`ic::POLY_CASES`).
pub const POLY_COUNT: u32 = crate::ic::POLY_CASES as u32;
/// IC_LAYOUT. Smi handler: the kind is in bits 0-3 (`ic::smi::KIND_MASK`).
pub const SMI_KIND_MASK: i32 = smi::KIND_MASK;
/// IC_LAYOUT. Smi handler: the byte offset starts at this bit (`ic::smi::SHIFT`).
pub const SMI_SHIFT: u32 = smi::SHIFT;
/// IC_LAYOUT. Smi handler kind: the field at the byte offset of the object cell
/// (`ic::smi::FIELD_IN_OBJECT`).
pub const SMI_FIELD_IN_OBJECT: i32 = smi::FIELD_IN_OBJECT;
/// IC_LAYOUT. Smi handler kind: an Array's `length`, the Value at [`ARRAY_LENGTH`] (an int32,
/// or a double from 2^31 on: declared, no reader yet in native code; `ic::smi::ARRAY_LENGTH`).
pub const SMI_ARRAY_LENGTH: i32 = smi::ARRAY_LENGTH;
/// IC_LAYOUT (4; 3 for values 0-6). A keyed slot's value half: bit `KEYED_KINDS_SET_SHIFT + k`
/// is set once the site saw elements kind `k` (0-15, bits 10-25; `elements::KINDS_SET_SHIFT`).
pub const KEYED_KINDS_SET_SHIFT: u32 = crate::elements::KINDS_SET_SHIFT;
/// IC_LAYOUT. The key half of a feedback slot, or of a POLY_IC case, that no site filled:
/// `undefined` (`ic::state` reads the slot as Uninitialized; a new FEEDBACK or POLY_IC cell
/// keeps the allocator's `undefined` fill). A shape guard compares a key with it for its
/// "unfilled" exit. Was a Spike C hand fact until M6-P0 (v11in #2, MC-w23-9).
pub const VALUE_UNDEFINED: u64 = crate::frame::UNDEFINED;

// ---- the deopt exit: DEOPT_META ----
/// DEOPT_META. Bytes of the shared exit's register dump below sp: word `n` is `xn` for
/// x0-x30 (`deopt::DUMP_REGS` words, which `RuntimeTable::deopt` reads), rounded up to 16 so sp
/// stays 16-aligned (M5-P5-ORCH-8, MODES-CHECK-w22 MC-w22-6). Was a Spike C hand fact until
/// M6-P0 (v11in #2, MC-w23-9).
pub const DUMP_BYTES: u32 = (crate::deopt::DUMP_REGS * 8).next_multiple_of(16) as u32;

// ---- out-of-line named fields (M7-P0 AOT0, MC-P1-LAYOUTX) ----
// Spike C hand facts (`HAND_FACTS_M6`, SPIKEC-9, M6-P1) until M7-P0: `layout.rs` was frozen
// from M6-P0 to the m6-p5 tag (plan v11 rule 2). Appended at the end, so no line above moves.
/// OBJECT_LAYOUT. A JS object's out-of-line field store: a SLOTS cell in fast mode, a PROPS cell
/// in dictionary mode, or undefined (`object::obj::SLOTS`).
pub const OBJECT_SLOTS: u32 = obj::SLOTS as u32;
/// OBJECT_LAYOUT. SLOTS cell: out-of-line field `k` (the shape's field number minus its
/// in-object capacity) is at `SLOTS_DATA + 8k` (`shape::slf::DATA`).
pub const SLOTS_DATA: u32 = crate::shape::slf::DATA as u32;
/// IC_LAYOUT. Smi handler kind: an own data field out of line; its byte offset (from bit
/// [`SMI_SHIFT`]) is into the SLOTS cell at [`OBJECT_SLOTS`] (`ic::smi::FIELD_OUT_OF_LINE`).
pub const SMI_FIELD_OUT_OF_LINE: i32 = smi::FIELD_OUT_OF_LINE;

// ---- the TypedArray views and BYTES (OBJECT_LAYOUT 9; TypedArray TA-0 TA-DECL) ----
// Design `docs/plan/notes/typedarray-design.md` §2.2 (plan rule 71: a layout fact native code
// will bake goes here with its owning version). Appended at the end, so no line above moves.
// Declared, no reader yet: no native code reads a view in month 8, and no cell of these kinds
// exists until TA-1 TA-VM builds them; `tests::layout9` pins the values.
/// OBJECT_LAYOUT (9). Kind id of the first view kind, an Int8Array (`kinds::INT8_VIEW`, 29).
/// The 12 view kinds are adjacent, in spec Table 71 order, so a view's element type is its
/// kind minus this id, and "a view" is one range compare with [`KIND_LAST_VIEW`].
pub const KIND_FIRST_VIEW: u8 = crate::kinds::INT8_VIEW.get();
/// OBJECT_LAYOUT (9). Kind id of the last view kind, a Float64Array (`kinds::FLOAT64_VIEW`, 40).
pub const KIND_LAST_VIEW: u8 = crate::kinds::FLOAT64_VIEW.get();
/// OBJECT_LAYOUT (9). The element size in bytes of view kind `KIND_FIRST_VIEW + t`, in spec
/// Table 71 order: Int8, Uint8, Uint8Clamped 1; Int16, Uint16 2; Int32, Uint32 4; BigInt64,
/// BigUint64 8; Float16 2; Float32 4; Float64 8.
pub const VIEW_ELEMENT_SIZES: [u8; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];
const _: () = assert!(VIEW_ELEMENT_SIZES.len() == (KIND_LAST_VIEW - KIND_FIRST_VIEW + 1) as usize);
/// OBJECT_LAYOUT (9). A view's buffer (fixed field 0, at `object::obj::FIXED`): its
/// ArrayBuffer or SharedArrayBuffer, a strong Value.
pub const VIEW_BUFFER: u32 = obj::FIXED as u32;
/// OBJECT_LAYOUT (9). A view's data address (fixed field 1): an `ExternalRef<u8>` native word
/// (the H25 inventory), the store base plus the byteOffset; null when the buffer is detached
/// or the view has no bytes. The GC never follows it.
pub const VIEW_DATA: u32 = obj::FIXED as u32 + 8;
/// OBJECT_LAYOUT (9). A view's length (fixed field 2), as ARRAY's [`ARRAY_LENGTH`]: an int32
/// Value below 2^31, a double Value from 2^31 on; 0 once detached. A TYPED_VARIABLE view holds
/// its fixed length or [`VIEW_LENGTH_AUTO`].
pub const VIEW_LENGTH: u32 = obj::FIXED as u32 + 16;
/// OBJECT_LAYOUT (9). The int32 in [`VIEW_LENGTH`] of a view that tracks its buffer's length
/// (`[[ArrayLength]]` auto): the bound comes from the buffer.
pub const VIEW_LENGTH_AUTO: i32 = -1;
/// OBJECT_LAYOUT (9). A view's byteOffset (fixed field 3): a number Value.
pub const VIEW_BYTE_OFFSET: u32 = obj::FIXED as u32 + 24;
/// OBJECT_LAYOUT (9). A view's first in-object slot, after its 4 fixed fields: field `f` is at
/// `VIEW_FIELDS + 8f`.
pub const VIEW_FIELDS: u32 = obj::FIXED as u32 + 32;
/// OBJECT_LAYOUT (9). Kind id of a BYTES cell (`kinds::BYTES`, 85): the bytes of a
/// fixed-length, non-shared ArrayBuffer.
pub const KIND_BYTES: u8 = crate::kinds::BYTES.get();
/// OBJECT_LAYOUT (9). BYTES: the byte length, a number Value.
pub const BYTES_LENGTH: u32 = 8;
/// OBJECT_LAYOUT (9). BYTES: byte `i` is at `BYTES_DATA + i` (8-aligned raw bytes; no Value,
/// the GC traces none).
pub const BYTES_DATA: u32 = 16;
/// OBJECT_LAYOUT (9). Elements kind value 7 (`elements::kind::TYPED_FIXED`): a view of fixed
/// length; its bound is [`VIEW_LENGTH`].
pub const ELEMENTS_KIND_TYPED_FIXED: u8 = ek::TYPED_FIXED;
/// OBJECT_LAYOUT (9). Elements kind value 8 (`elements::kind::TYPED_VARIABLE`): a view whose
/// bound comes from its buffer.
pub const ELEMENTS_KIND_TYPED_VARIABLE: u8 = ek::TYPED_VARIABLE;

// ---- T1 stage S4a: VM_LAYOUT 2 (the S4 design §11 rows 1 and 3) ----
// Appended at the end, so no line above moves. The `Cx` words of T1 code (`tier::CxWords`, the
// last `Cx` field), two more FunctionInfo fields, and the heap hot block offsets that T1 code
// adds to [`CX_HEAP`]'s word. No offset of VM_LAYOUT 1 moves; `tests::tier` pins the values.
/// VM_LAYOUT (2). `Cx` word: the accumulator (Value bits) of the next T0 state, next to
/// [`CX_OUT_FP`] and [`CX_OUT_PC`] (stage S4b writes it).
pub const CX_OUT_ACC: usize = offset_of!(Cx, tier.out_acc);
/// VM_LAYOUT (2). `Cx` word: the address of the isolate heap's hot block (`ep9_heap::Heap` at
/// offset 0). [`HEAP_BARRIER_THRESHOLD`], [`HEAP_TLAB_CURSOR`] and [`HEAP_TLAB_LIMIT`] are
/// offsets from it.
pub const CX_HEAP: usize = offset_of!(Cx, tier.heap);
/// VM_LAYOUT (2). `Cx` words: 4 u64 counters that T1 code adds to (S4 design §10).
pub const CX_TIER_OPS: usize = offset_of!(Cx, tier.tier_ops);
/// VM_LAYOUT (2). `Cx` words: the inline copy of the [`RuntimeTable`], entry `i` at
/// `CX_RT_INLINE + 8i` (1 load from the isolate register, K4). [`RT_INLINE_CAP`] words; the last
/// `Cx` field.
pub const CX_RT_INLINE: usize = offset_of!(Cx, tier.rt_inline);
/// VM_LAYOUT (2). Words of the inline table at [`CX_RT_INLINE`] (at least the table length).
pub const RT_INLINE_CAP: usize = crate::tier::RT_INLINE_CAP;
/// VM_LAYOUT (2). `FunctionInfo::vector` (u64): the vector word, the FEEDBACK cell bits or
/// UNDEFINED (car 3 NL-1). T1 loads its data register from it.
pub const FI_VECTOR: usize = offset_of!(FunctionInfo, vector);
/// VM_LAYOUT (2). `FunctionInfo::consts` (`*const Slot`): the function's constant pool.
pub const FI_CONSTS: usize = offset_of!(FunctionInfo, consts);
/// VM_LAYOUT (2) export of a heap value (`ep9_heap::Heap::BARRIER_THRESHOLD_OFFSET`, owned by
/// BARRIER_VERSION): the barrier threshold byte, from the [`CX_HEAP`] word.
pub const HEAP_BARRIER_THRESHOLD: usize = ep9_heap::Heap::BARRIER_THRESHOLD_OFFSET;
/// VM_LAYOUT (2) export of a heap value (`ep9_heap::Heap::TLAB_CURSOR_OFFSET`, owned by
/// BARRIER_VERSION): the TLAB cursor (a usize), from the [`CX_HEAP`] word.
pub const HEAP_TLAB_CURSOR: usize = ep9_heap::Heap::TLAB_CURSOR_OFFSET;
/// VM_LAYOUT (2) export of a heap value (`ep9_heap::Heap::TLAB_LIMIT_OFFSET`, owned by
/// BARRIER_VERSION): the TLAB limit (a usize), from the [`CX_HEAP`] word.
pub const HEAP_TLAB_LIMIT: usize = ep9_heap::Heap::TLAB_LIMIT_OFFSET;

// ---- T1 stage S4b PR 4a: RuntimeTable entries 14-19 (the S4 design §11 row 5) ----
// Appended at the end, so no line above moves. The entries from 14 on are the fields of
// [`RuntimeTableTail`], the last field of [`RuntimeTable`]: both are `repr(C)` with one word per
// entry, so entry `i` is at `8i` as before. Each append is an H13 index (H13-Q3) and moves no
// version (C-18: the table length is no VM_LAYOUT fact). The next free entry is 24 (offset 192).

/// The [`RuntimeTable`] entries from 14 on (T1 stage S4b, the S4 design §4, §5, §9 and §11 row
/// 5). They take `(cx, fp, off, ..)` and run `Runtime::enter` first, as entries 0-13 do; 14, 18, 19
/// and 22 do it only on a cold path, as T0, and 23 only for a host callee. The step entries have their own result rule (§4):
///
/// | Result | The next state |
/// |---|---|
/// | not 0 | frame `fp` at the next instruction; the result is the accumulator |
/// | 0 | in `Cx::out_fp`, `Cx::out_pc` and the accumulator word [`CX_OUT_ACC`]: a jump, a frame push, a handler that `error::unwind` found in frame `fp` (form T: or below it), or the `Exit` stub after a return (the accumulator is the result) or after an exception that left frame `fp` (the accumulator is 0 and the exception is pending) |
///
/// While a step can leave `fp`, the return pc of a form N frame `fp` is the `Exit` stub (the
/// entry-frame form), so no step goes below `fp`; form T keeps it (the CALL car). `run_t0`,
/// `record_call` and `poll_loop` keep the old rule: 0 only with a pending exception.
///
/// The family entries (18, 19) take the `step1` form `(cx, fp, off, acc)`: the entry reads the
/// instruction at `off`, as `call_any` and `load_global` do, and T1 code passes no instruction
/// operand (its registers are in the frame, the S4 design §4 as built). The fixed facts of an entry
/// are its index, offset and type (H13). The member list of a family (`tier::family_of`) is not
/// one: it can grow. The body behind an entry can change, for example to the arms of its family.
#[repr(C)]
#[derive(Debug)]
pub struct RuntimeTableTail {
    /// Entry 14, class S: runs the instruction at `off` (a `Wide` or `ExtraWide` prefix with
    /// the instruction after it) with its T0 code: the fast body, its record and its cold body,
    /// as one arm of the match loop. Operand: the accumulator. The step result rule.
    pub step1: RtFn1,
    /// Entry 15, the leave seam of form N (`acc = rt.run_t0(cx, fp, off, acc); ret`, the S4
    /// design §5): T0 runs from the state in `Cx::out_fp` and `Cx::out_pc` with the accumulator
    /// `acc` until frame `fp` returns, with the `Exit` stub as the return pc of frame `fp`, and
    /// gives the result. A state at the `Exit` stub gives `acc`. A state in a frame below `fp`
    /// (`unwind` found a handler there) pends the exception `acc` again and gives 0, so the
    /// native caller unwinds to the same handler. Operand: the accumulator.
    pub run_t0: RtFn1,
    /// Entry 16, a recording entry (form N: before `call_any`; the S4 design §9): the record of
    /// a T0 call that goes cold (`profile::record_call`: the call window test, the count and the
    /// target) for the `Call*` instruction at `off`, with the callee in its callee register.
    /// Operand: the feedback slot of the site; the instruction must name it. True bits, or 0.
    pub record_call: RtFn1,
    /// Entry 17, the poll of a `JumpLoop` back edge that used up the budget (T1 takes the budget
    /// unit inline): the back-edge record (`profile::record_jump_loop`), then
    /// `slow::interrupt_at` (the poll, the vector, the `LoopPoll` tier sample). Operand: the
    /// feedback slot of the `JumpLoop` at `off`; the instruction must name it. True bits, or 0
    /// when the isolate terminates.
    pub poll_loop: RtFn1,
    /// Entry 18, class F: `step1` for the number family only (`tier::Family::Number`); debug
    /// builds refuse any other opcode (an internal error: 0, the `Exit` stub). The step result rule.
    pub family_number: RtFn1,
    /// Entry 19, class F: `step1` for the access family only (`tier::Family::Access`); debug
    /// builds refuse any other opcode, as entry 18. The step result rule.
    pub family_access: RtFn1,
    /// Entry 20, the construct seam of form N (route T1-CONSTRUCT-RECORD): runs the
    /// `Construct` instruction at `off` to its end with its T0 code: the T0 arm (the construct
    /// IC fast body, else the cold path, which records the site through `construct_ic::miss`),
    /// then, when the arm pushed frames, their code in T0 with the `Exit` stub as the return pc of
    /// the lowest new frame and of `fp`. These are the construct stub frame and the callee frame;
    /// a class with fields and no constructor of its own has the 2 frames of each parent that runs
    /// above its own 2 (`slow::call`, `default_fields`). So the site holds what T0 writes.
    /// Operand: the accumulator (new.target). The step result rule; never a frame push. Another
    /// opcode at `off` is an internal error.
    pub construct: RtFn1,
    /// Entry 21, the throw seam of form N (route T1-UNWIND-AT-FP): `error::unwind` from the
    /// instruction at `off` of frame `fp`, with the `Exit` stub as the return pc of `fp`, so the
    /// walk stops at `fp`. The exception, with `Cx::out_fp` = `fp` and `Cx::out_pc` = the
    /// handler; or 0, with `Cx::out_fp` = the caller of `fp`, `Cx::out_pc` = the `Exit` stub and
    /// the exception still pending. Entry 7 walks on below `fp`. With nothing pending it throws
    /// an internal error first, as entry 7 does.
    pub unwind_frame: RtFn0,
    /// Entry 22, the call seam of form T (the T1 CALL car, the S4 design §5): runs the call
    /// instruction at `off` (`Call*`, `Construct`, `ConstructWithSpread`) as one arm of the
    /// match loop runs it (the T0 call path: its fast body, record and cold body), and the
    /// return pc of frame `fp` stays (a throw walks on below `fp`, as entry 7). When the arm
    /// pushed frames above `fp`, the lowest one (its caller is `fp`) gets the resume marker
    /// R = `resume` - marker length as return pc, so its return jumps through the 0xFB stub to
    /// `resume`. Operand: `resume`, the pad P right after R in the text of the code of `fp`
    /// (not 0). A construct reads new.target from the accumulator word [`CX_OUT_ACC`]. The
    /// step result rule: the result of a call that ran to its end (a host function, form N
    /// code, a function of another realm), or 0 with the callee's first state (accumulator
    /// undefined), a handler or the `Exit` stub. An internal error (another opcode) walks on too.
    pub call_push: RtFn1,
    /// Entry 23, the direct call of form T (T1 S6 head 3): pushes the frame of the `Call*`
    /// instruction at `off` when T0 would push it with no record and no poll (no GC point, no
    /// throw). For a host callee it may run the whole call: a GC point that can run JS and throw.
    /// Operand: the site word ([`CALL_FRAME_CALLEE`] and the 4 names after it). The result: the start
    /// of the callee's form T code, or [`CALL_FRAME_T0`] for a callee that runs in T0 (its first pc in
    /// `Cx::out_pc`), the new frame in `Cx::out_fp`, the budget unit taken, `off` in the offset slot
    /// of `fp`. The text then writes the arguments and the return pc (the resume marker R), and
    /// nothing may walk the frame before. 0: the text must call entry 22 next, for the same call and
    /// with no GC point between: it makes the call, or gives the result of the host call that ran, or
    /// the state of the callee whose frame entry 23 made (a bound function with bound arguments).
    pub call_frame: RtFn1,
    /// Entry 24, the access entry of form T: `step1` for `GetNamedProperty`,
    /// `GetNamedPropertyStar`, `SetNamedProperty` and `CallRuntime`, but a call that is all the
    /// instruction has left to do (the getter or the setter of the case of the site, or the class
    /// field initializer of `RunClassFieldsInitializer`) gets its frame, when T0 would make it with
    /// no record and no poll. Operand: the accumulator. The step result rule; and for a pushed frame
    /// 0 with [`ACCESS_PUSHED`] in `Cx::out_acc`, the frame in `Cx::out_fp`, its start (as entry 22)
    /// in `Cx::out_pc`, the budget unit taken and `off` in the offset slot of `fp`. The frame has no
    /// return pc yet: the caller writes one (a resume marker R) before anything can walk it. It
    /// starts right above the registers of `fp`, and for a store above the [`ACCESS_SLOTS`] with its
    /// value.
    pub access_push: RtFn1,
    /// Entry 25, the direct construct of form T: pushes the 2 frames of the `Construct` at `off`
    /// (the stub frame with the receiver, then the frame of the constructor, H14) when T0 would push
    /// them with no record and no poll. The accumulator word [`CX_OUT_ACC`] is new.target, and it
    /// stays. Operand: the site word of entry 23, with the Call slot of the site in the field of the
    /// receiver ([`CONSTRUCT_FRAME_SLOT`]). The result is the one of entry 23, with the frame of the
    /// constructor in `Cx::out_fp`; the text then writes the arguments and the return pc of the
    /// **stub frame** (the resume marker R), which starts [`CONSTRUCT_FRAME_STUB`] slots above the
    /// registers of `fp`. 0: nothing that JS or a later step sees changed, and the text makes the
    /// construct through entry 22. GC point (the receiver), before the first write to a frame.
    /// No text calls it any more: entry 30 is in its place.
    pub construct_frame: RtFn1,
    /// Entry 26, the call of a `Call*` site of form T with no spread (`t1_call.rs` has its registers and
    /// its rules). It makes the call as entries 23 and 22 do, with the arguments and the return pc in the
    /// new frame, and goes on in the code of the callee, in the leave to T0, or with the result at the
    /// return address. No C function: a site in form T text calls it, or a text of [`site_text`] jumps to it.
    pub call_site: RtSite,
    /// Entry 27, the way back from T0 into form T text: the native record, then the place after the marker
    /// where the text goes on (`t1_call.rs`). A jump reaches it, with the handler arguments.
    /// No text jumps to it any more: a site has no pad P, and the handler of stub 0xFB is the same function.
    pub resume_site: RtSite,
    /// Entry 28, a named access of form T that is no field of its receiver: `(cx, fp, off, v, h, o)`
    /// for the `GetNamedProperty`, `GetNamedPropertyStar` or `SetNamedProperty` at `off`, with the
    /// receiver `o`, the case `h` that the site has for its shape (a handler cell; undefined: none) and
    /// the accumulator `v`. It does what entry 24 does, and gives its results. One is new, for a getter or a
    /// setter with form T code whose call T0 makes with no poll and no sample: [`ACCESS_ENTERED`], with the
    /// frame in `Cx::out_fp` and the start of the code in `Cx::out_pc`; the text writes the return pc before
    /// a GC point can come. The text writes the 2 slots above the registers of `fp` before it asks: a native
    /// word, and `v` (the value of a store). After a value the first one has that word and the last one the
    /// value; after a 0 the offset slot of `fp` has `off`. Above a frame that ends at the end of the VM stack
    /// they lie in its `SITE_ROOM` slots.
    /// No text calls it any more: entry 32 is in its place.
    pub access_frame: RtFn3,
    /// Entry 29, no function: the table of the steps by the first byte of an instruction
    /// (`interp::step_op::TABLE`). Step `b` is entry 14 `step1` for an instruction that starts with the
    /// byte `b`, with no test of `off` in a release build. T1 text calls it through the stub of `b` in its
    /// shared slab, so each opcode has an indirect branch of its own.
    pub steps: &'static [RtFn1; 256],
    /// Entry 30, the `Construct` of a site of form T (`t1_call.rs` has its registers): T3 is the callee, the
    /// accumulator new.target, T0 the word index of the Call slot of the site in its vector, the limit the argument
    /// count, and the arguments lie below T1, the place of the frame of a constructor with no missing argument,
    /// above the construct stub frame, which starts [`CONSTRUCT_FRAME_STUB`] slots above the registers of `fp`.
    /// It pushes the 2 frames when T0 would push them with no record and no poll, and makes every other
    /// construct as entry 22 does; it goes on in the constructor, in T0, or with the result at the return
    /// address, as entry 26. No C function: a site in form T text calls it, or the text of [`construct_text`]
    /// jumps to it.
    pub construct_site: RtSite,
    /// Entry 31, the part of entry 26 for a FUNCTION with no push word (a host function, `f.call`, a class;
    /// `t1_call.rs`): the texts of [`site_text`] jump to it. It tests the realm of the callee itself, so a
    /// second realm does not change its word.
    pub placed_site: RtSite,
    /// Entry 32, a named access of form T that is no field of its receiver, for a `GetNamedProperty`,
    /// `GetNamedPropertyStar` or `SetNamedProperty`, and the class field initializer of a `CallRuntime`
    /// (`t1_call.rs` has its registers): T1 is the case that the site has for the shape of the receiver T2 (a
    /// handler cell), or 0 for none, and the accumulator is the one of the instruction. It does what entry 24
    /// does, writes the return pc of a pushed frame, and goes on in the callee, in T0, or with the value at
    /// the return address, as entry 26. The value of a store is in the [`ACCESS_SLOTS`] too, where
    /// the site loads it again. No C function: a site in form T text calls it, or a text of [`access_text`]
    /// jumps to it.
    pub access_site: RtSite,
    /// Entry 33, the exit of T2 code (H29, H43): a check failed, or the code gives the rest to T0.
    /// `(cx, fp, pc offset, dump, native fp)`: as entry 10 `deopt`, but the code is the one that the dump
    /// names, not the one in the slot of the function: a frame can run code that lost its slot. The dump is 32
    /// words: the general registers by their number (x0 to x30; on x86-64 rax to r15 are the words 0 to 15), and
    /// word 31 is the address of the first byte of the code. The native fp is a place in the native frame: a
    /// value of a record that is no register is a word above it. The accumulator is the result, and `Cx::out_fp`
    /// and `Cx::out_pc` the frame and the bytecode where T0 goes on. Then the tier manager hears of the exit
    /// (`TierHooks::on_invalidate`). It never gives 0: an exit that makes no frame ends the process.
    pub deopt_code: RtFn2,
    /// Entry 34, a new object for optimized code (H41): `(cx, fp, off, ShapeId)`, the ShapeId of a fast shape of
    /// the kind OBJECT in the low half of the last word. The result is the object, with `undefined` in each
    /// field; it is never 0. It can run a GC and runs no JS.
    pub new_object: RtFn1,
    /// Entry 35, the functions of numbers for optimized code (H41): `(cx, fp, f, x, y)`, `f` the number of the
    /// function in the builtin module `math` or [`MATH_MOD`], `x` and `y` the bits of two doubles. The result is
    /// the bits of a double, with one form of a NaN. It touches neither the heap nor the frame.
    pub math: RtFn2,
    /// Entry 36, a code unit of a string for optimized code (H41): `(cx, fp, off, text, index)`, `text` a string and
    /// `index` an int32 inside it. It makes a rope flat. A GC point that runs no JS.
    pub code_unit: RtFn2,
}

/// VM_LAYOUT. Entry 14 (T1 S4b): the step entry `step1` (class S).
pub const RT_STEP1: usize = offset_of!(RuntimeTable, tail.step1);
/// VM_LAYOUT. Entry 15 (T1 S4b): the leave seam `run_t0`.
pub const RT_RUN_T0: usize = offset_of!(RuntimeTable, tail.run_t0);
/// VM_LAYOUT. Entry 16 (T1 S4b): the call record `record_call`.
pub const RT_RECORD_CALL: usize = offset_of!(RuntimeTable, tail.record_call);
/// VM_LAYOUT. Entry 17 (T1 S4b): the loop poll `poll_loop`.
pub const RT_POLL_LOOP: usize = offset_of!(RuntimeTable, tail.poll_loop);
/// VM_LAYOUT. Entry 18 (T1 S4b): the family entry of the number family (class F).
pub const RT_FAMILY_NUMBER: usize = offset_of!(RuntimeTable, tail.family_number);
/// VM_LAYOUT. Entry 19 (T1 S4b): the family entry of the access family (class F).
pub const RT_FAMILY_ACCESS: usize = offset_of!(RuntimeTable, tail.family_access);

// ---- T1 entries 20 and 21 (routes T1-CONSTRUCT-RECORD, T1-UNWIND-AT-FP) ----
// Appended at the end, so no line above moves: 2 more fields at the end of
// [`RuntimeTableTail`], each an H13 index (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 20: the construct seam `construct`.
pub const RT_CONSTRUCT: usize = offset_of!(RuntimeTable, tail.construct);
/// VM_LAYOUT. Entry 21: the throw seam `unwind_frame`.
pub const RT_UNWIND_FRAME: usize = offset_of!(RuntimeTable, tail.unwind_frame);

// ---- T1 entry 22 (the T1 CALL car) ----
// Appended at the end, so no line above moves: 1 more field at the end of
// [`RuntimeTableTail`], an H13 index (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 22: the call seam of form T `call_push`.
pub const RT_CALL_PUSH: usize = offset_of!(RuntimeTable, tail.call_push);

// ---- the prototype load of the inline caches (T1 S6) ----
// Appended at the end, so no line above moves. Facts that exist since IC_LAYOUT 2 and
// OBJECT_LAYOUT 4: no version moves. `tests::layout5` proves them on live cells.
/// IC_LAYOUT. IC_HANDLER cell: the handler kind, an int32 (`ic::hc::KIND`).
pub const IC_HANDLER_KIND: u32 = crate::ic::hc::KIND as u32;
/// IC_LAYOUT. IC_HANDLER cell: the validity cell of a prototype load (`ic::hc::CELL`).
pub const IC_HANDLER_CELL: u32 = crate::ic::hc::CELL as u32;
/// IC_LAYOUT. IC_HANDLER cell: the holder of a prototype load; weak, `undefined` when it died
/// (`ic::hc::REF`).
pub const IC_HANDLER_REF: u32 = crate::ic::hc::REF as u32;
/// IC_LAYOUT. IC_HANDLER cell: the field of the holder, as a smi field handler
/// (`ic::hc::LOCATION`).
pub const IC_HANDLER_LOCATION: u32 = crate::ic::hc::LOCATION as u32;
/// IC_LAYOUT. The handler kind of a data property of a prototype on the chain
/// (`ic::hk::PROTO_LOAD`).
pub const IC_HANDLER_PROTO_LOAD: i32 = crate::ic::hk::PROTO_LOAD;
/// OBJECT_LAYOUT. VALIDITY_CELL cell: the state word (`validity::vf::STATE`).
pub const VALIDITY_STATE: u32 = crate::validity::vf::STATE as u32;
/// OBJECT_LAYOUT. The whole state word of a valid cell (`validity::VALID`); every other word is
/// not valid.
pub const VALIDITY_VALID: u64 = crate::validity::VALID;

// ---- the inline paths of T1 S6 head 2 ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
// `tests::layout5` proves them on the VM's own definitions and on live cells.
/// VM_LAYOUT. The floor of the record window of a keyed hit (H16-Q2, `profile::keyed_hit_kind`):
/// a `GetKeyedProperty` hit on an Array records nothing while `Cx::budget` ([`CX_BUDGET`]) is at
/// or below it.
pub const PROFILE_WINDOW_FLOOR: i64 = crate::interp::BUDGET - crate::profile::CALL_WINDOW;
/// FACT_SCHEMA. The bit of the value half of a BinaryOp slot for a number pair that is not 2
/// int32 (`profile::NUMBER_PAIR`).
pub const BINARY_HINT_NUMBER: u32 = crate::profile::NUMBER_PAIR;
/// FACT_SCHEMA. The bit of the value half of a BinaryOp slot for 2 int32 whose result is no int32
/// (`profile::INT32_OVERFLOW`).
pub const BINARY_HINT_INT32_OVERFLOW: u32 = crate::profile::INT32_OVERFLOW;
/// FACT_SCHEMA. The bit of the value half of a CompareOp slot for a number pair that is not 2
/// int32 (`profile::NUMBER_COMPARE`).
pub const COMPARE_HINT_NUMBER: u32 = crate::profile::NUMBER_COMPARE;
/// FACT_SCHEMA. CompareOp slot: 2 operands that are null or undefined
/// (`profile::nullish_pair_bits`).
pub const COMPARE_HINT_NULLISH: u32 = ep9_facts::CompareHint::NULLISH.bits() as u32;
/// FACT_SCHEMA. CompareOp slot: an object operand; with [`COMPARE_HINT_NULLISH`]: an object
/// and null or undefined.
pub const COMPARE_HINT_RECEIVER: u32 = ep9_facts::CompareHint::RECEIVER.bits() as u32;
/// VM_LAYOUT. `Cx::realm`: the current realm (a Value).
pub const CX_REALM: usize = offset_of!(Cx, realm);
/// OBJECT_LAYOUT. REALM cell: the global lexical record (`object::realmf::GLOBAL_LEXICAL`).
pub const REALM_GLOBAL_LEXICAL: u32 = crate::object::realmf::GLOBAL_LEXICAL as u32;
/// IC_LAYOUT. The handler kind of a data property of the global object (`ic::hk::GLOBAL`); its
/// [`IC_HANDLER_REF`] is the shape of the lexical record it was made under.
pub const IC_HANDLER_GLOBAL: i32 = crate::ic::hk::GLOBAL;

// ---- the named store and the length loads of T1 S6 head 3b ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
// `tests::layout5` proves them on `field_rep::handler_fits` and on live cells.
/// IC_LAYOUT. Smi handler kind of a store site: a field in the object that holds int32 values
/// only (`ic::smi::FIELD_INT32_IN_OBJECT`). This kind and the 2 below plus 1: the same field out
/// of line. A value that does not fit the field is a miss.
pub const SMI_FIELD_INT32_IN_OBJECT: i32 = smi::FIELD_INT32_IN_OBJECT;
/// IC_LAYOUT. The same for a field that holds numbers only (`ic::smi::FIELD_NUMBER_IN_OBJECT`).
pub const SMI_FIELD_NUMBER_IN_OBJECT: i32 = smi::FIELD_NUMBER_IN_OBJECT;
/// IC_LAYOUT. The same for a field that holds no number (`ic::smi::FIELD_HEAP_IN_OBJECT`).
pub const SMI_FIELD_HEAP_IN_OBJECT: i32 = smi::FIELD_HEAP_IN_OBJECT;
/// BARRIER_VERSION. The byte of a cell header that the barrier compares with the threshold
/// ([`HEAP_BARRIER_THRESHOLD`]).
pub const GC_STATE_BYTE: u32 = ep9_value::Word0::GC_STATE_OFFSET as u32;
/// IC_LAYOUT. Smi handler kind: the `length` of a string receiver (`ic::smi::STRING_LENGTH`).
pub const SMI_STRING_LENGTH: i32 = smi::STRING_LENGTH;
/// OBJECT_LAYOUT. A string cell: its length in code units (a u32), for every string kind.
pub const STRING_CELL_LENGTH: u32 = crate::string::strf::LENGTH as u32;
/// OBJECT_LAYOUT. The last string kind; the string kinds are 1 to this one.
pub const KIND_STRING_LAST: u8 = crate::kinds::EXT_UTF16.get();
// A field offset is a multiple of 8, so bits 4 to 6 of a smi field handler are 0: native code
// tests the kind with the low 5 bits as a shift count.
const _: () = assert!(obj::FIXED.is_multiple_of(8) && crate::shape::slf::DATA.is_multiple_of(8));

// ---- the direct call of T1 S6 head 3 ----
// Appended at the end, so no line above moves: 1 more field at the end of
// [`RuntimeTableTail`], an H13 index (H13-Q3), the operand of it, and the 3 stub bytes that T1
// text compares with; no version moves (C-18).
/// VM_LAYOUT. Entry 23: the direct call of form T `call_frame`.
pub const RT_CALL_FRAME: usize = offset_of!(RuntimeTable, tail.call_frame);
/// The site word of entry 23: the first bit of the frame slot of the callee register (an i16:
/// a word offset from fp).
pub const CALL_FRAME_CALLEE: u32 = 0;
/// The site word of entry 23: the first bit of the frame slot of the receiver plus
/// [`CALL_FRAME_RECEIVER_BIAS`] (an i16); 0 says that the receiver is undefined.
pub const CALL_FRAME_RECEIVER: u32 = 16;
/// The site word of entry 23: the first bit of the argument count (8 bits).
pub const CALL_FRAME_ARGC: u32 = 32;
/// The site word of entry 23: the first bit of the register count of the caller (16 bits).
pub const CALL_FRAME_REGISTERS: u32 = 40;
/// What the receiver field of a site word adds to the frame slot, so that no receiver has the
/// field 0: the slot -1 is a header word, no register.
pub const CALL_FRAME_RECEIVER_BIAS: i16 = 1;
/// The result of entry 23 for a callee that runs in T0 (no code starts at this address).
pub const CALL_FRAME_T0: u64 = 1;
/// The stub byte at the start of a resume marker R (`interp::OP_RESUME_NATIVE`).
pub const STUB_RESUME_NATIVE: u8 = crate::interp::OP_RESUME_NATIVE;
/// The byte of the ENTER stub (`interp::OP_ENTER_NATIVE`): the pc after a push of a frame for
/// form T code.
pub const STUB_ENTER_NATIVE: u8 = crate::interp::OP_ENTER_NATIVE;
/// The byte of the construct stub (`interp::OP_CONSTRUCT_RETURN`): the return pc of a
/// constructor's frame.
pub const STUB_CONSTRUCT_RETURN: u8 = crate::interp::OP_CONSTRUCT_RETURN;
/// VM_LAYOUT. FunctionInfo: the code form byte of its dispatch slot (`DispatchSlot::FORM_OFFSET`,
/// 0 = form N, 1 = form T). Form T code checks it before jumping to a callee's direct entry DE
/// after `call_push` sets the ENTER stub.
pub const FI_SLOT_FORM: usize =
    offset_of!(FunctionInfo, slot) + crate::dispatch::DispatchSlot::FORM_OFFSET;
/// VM_LAYOUT. Dispatch slot code form byte for form T (`dispatch::FORM_THREADED`, 1).
pub const SLOT_FORM_THREADED: u8 = crate::dispatch::FORM_THREADED;
/// OBJECT_LAYOUT. The last JS object kind id (63); JS object kinds are [`KIND_OBJECT`] to this
/// one (`kinds::is_object`, 16..=63). Internal cells start at 64 (`kinds::PROPS`).
pub const KIND_OBJECT_LAST: u8 = crate::kinds::PROPS.get() - 1;
const _: () = assert!(KIND_OBJECT == 16 && KIND_OBJECT_LAST == 63);

// ---- T1 async functions and inline switches ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
// `tests::layout5` proves them on live cells.
/// OBJECT_LAYOUT. Kind id of a GENERATOR cell (`kinds::GENERATOR`, 23; also async function
/// objects and async generators).
pub const KIND_GENERATOR: u8 = crate::kinds::GENERATOR.get();
/// OBJECT_LAYOUT. GENERATOR cell: the suspend point id, or [`GEN_STATE_EXECUTING`] / closed
/// (`object::genf::STATE`, an int32 Value).
pub const GEN_STATE: u32 = crate::object::genf::STATE as u32;
/// OBJECT_LAYOUT. GENERATOR cell [`GEN_STATE`] while the body runs
/// (`object::genf::STATE_EXECUTING`, -2).
pub const GEN_STATE_EXECUTING: i32 = crate::object::genf::STATE_EXECUTING;

// ---- T1 Core Unblock: CompareHint, TypeOf kind ids, and module variable layout facts ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
// `tests::layout5` proves them on live cells and `profile::compare_bits`.
/// FACT_SCHEMA. CompareOp slot: boolean operands (`CompareHint::BOOLEAN`).
pub const COMPARE_HINT_BOOLEAN: u32 = ep9_facts::CompareHint::BOOLEAN.bits() as u32;
/// FACT_SCHEMA. CompareOp slot: symbol operands (`CompareHint::SYMBOL`).
pub const COMPARE_HINT_SYMBOL: u32 = ep9_facts::CompareHint::SYMBOL.bits() as u32;
/// FACT_SCHEMA. CompareOp slot: mixed or other operands (`CompareHint::OTHER`).
pub const COMPARE_HINT_OTHER: u32 = ep9_facts::CompareHint::OTHER.bits() as u32;
/// OBJECT_LAYOUT. Kind id of a Symbol cell (`kinds::SYMBOL`, 8).
pub const KIND_SYMBOL: u8 = crate::kinds::SYMBOL.get();
/// OBJECT_LAYOUT. Kind id of a BigInt cell (`kinds::BIGINT`, 9).
pub const KIND_BIGINT: u8 = crate::kinds::BIGINT.get();
/// OBJECT_LAYOUT. A BigInt cell: a u32 with the count of its digits and its sign, 0 for `0n` only.
pub const BIGINT_CELL_LENGTH: u32 = crate::bigint::bf::LEN as u32;
/// OBJECT_LAYOUT. Kind id of a Function cell (`kinds::FUNCTION`, 17).
pub const KIND_FUNCTION: u8 = crate::kinds::FUNCTION.get();
/// OBJECT_LAYOUT. Kind id of a BoundFunction cell (`kinds::BOUND_FUNCTION`, 22).
pub const KIND_BOUND_FUNCTION: u8 = crate::kinds::BOUND_FUNCTION.get();
/// OBJECT_LAYOUT. Kind id of a callable Proxy cell (`kinds::PROXY_CALLABLE`, 28).
pub const KIND_PROXY_CALLABLE: u8 = crate::kinds::PROXY_CALLABLE.get();
/// OBJECT_LAYOUT. Kind id of a MODULE cell (`kinds::MODULE`, 76).
pub const KIND_MODULE: u8 = crate::kinds::MODULE.get();
/// OBJECT_LAYOUT. MODULE cell: its environment CONTEXT cell (`object::modf::ENVIRONMENT`, 16).
pub const MODULE_ENVIRONMENT: u32 = crate::object::modf::ENVIRONMENT as u32;
/// OBJECT_LAYOUT. Module environment CONTEXT: the first module-cell box slot
/// (`module::env::CELLS`, 3).
pub const MODULE_ENV_CELLS: u32 = crate::module::env::CELLS;
const _: () = assert!(
    ELEMENTS_KIND_PACKED_INT32 & 4 == 0
        && ELEMENTS_KIND_HOLEY_INT32 & 4 == 0
        && ELEMENTS_KIND_PACKED_ELEMENTS & 4 != 0
        && ELEMENTS_KIND_HOLEY_ELEMENTS & 4 != 0
        && SHAPE_ELEMENTS_KIND_SHIFT + 2 <= 30
);

// ---- T1 shared routines: the add of a field, `instanceof`, 2 strings ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
// `tests::layout_shared` proves them on live cells.
/// IC_LAYOUT. Kind id of a POLY_IC cell (`kinds::POLY_IC`).
pub const KIND_POLY_IC: u8 = crate::kinds::POLY_IC.get();
/// IC_LAYOUT. IC_HANDLER cell [`IC_HANDLER_KIND`]: no object on the chain has the property, so the
/// load gives undefined while the validity cell is valid (`ic::hk::MISSING`).
pub const IC_HANDLER_MISSING: i32 = crate::ic::hk::MISSING;
// No kind is 0 or below, so a kind up to this one is a prototype load or a missing property.
const _: () = assert!(crate::ic::hk::PROTO_LOAD == 1 && IC_HANDLER_MISSING == 2);
/// IC_LAYOUT. IC_HANDLER cell [`IC_HANDLER_KIND`]: a store adds the field at
/// [`IC_HANDLER_LOCATION`] and gives the object the shape at [`IC_HANDLER_REF`] (weak); the
/// validity cell is undefined at a site that defines (`ic::hk::ADD`, `ic::Handler::Add`).
pub const IC_HANDLER_ADD: i32 = crate::ic::hk::ADD;
/// OBJECT_LAYOUT. SLOTS cell: the capacity, an int32 Value (`shape::slf::CAPACITY`).
pub const SLOTS_CAPACITY: u32 = crate::shape::slf::CAPACITY as u32;
/// OBJECT_LAYOUT. The bits of [`SHAPE_COUNTS`] with the field count of a fast shape
/// (`shape.rs` `COUNT_MASK`, a private constant).
pub const SHAPE_COUNT_MASK: u32 = 0xfff;
/// OBJECT_LAYOUT. The first bit of [`SHAPE_COUNTS`] with the in-object capacity (`shape.rs`
/// `CAPACITY_SHIFT`, a private constant).
pub const SHAPE_CAPACITY_SHIFT: u32 = 12;
/// OBJECT_LAYOUT. The bits of the in-object capacity at [`SHAPE_CAPACITY_SHIFT`].
pub const SHAPE_CAPACITY_BITS: u32 = 8;
/// OBJECT_LAYOUT. Shape cell: the prototype of its objects (`shape.rs` `shf::PROTO`, a private
/// module).
pub const SHAPE_PROTO: u32 = 8;
/// OBJECT_LAYOUT. Fast shape cell: its DESCRIPTORS cell (`shape.rs` `shf::DESCRIPTORS`, a private
/// module).
pub const SHAPE_DESCRIPTORS: u32 = 24;
/// OBJECT_LAYOUT. DESCRIPTORS cell: the details word (an int32 Value) of descriptor 0.
pub const DESCRIPTORS_DETAILS: u32 = 40;
/// OBJECT_LAYOUT. The bytes of 1 descriptor, as a shift.
pub const DESCRIPTOR_SIZE_LOG2: u32 = 4;
/// OBJECT_LAYOUT. The first of the 3 bits of a details word with the representation of the field
/// (`shape::rep`).
pub const DETAILS_REP_SHIFT: u32 = crate::shape::rep::SHIFT;
/// OBJECT_LAYOUT. The set of representations (bit `r` for `shape::rep` `r`) that hold an int32.
pub const REPS_INT32: u32 =
    1 << crate::shape::rep::INT32 | 1 << crate::shape::rep::DOUBLE | 1 << crate::shape::rep::ANY;
/// OBJECT_LAYOUT. The set of representations that hold a double.
pub const REPS_NUMBER: u32 = 1 << crate::shape::rep::DOUBLE | 1 << crate::shape::rep::ANY;
/// OBJECT_LAYOUT. The set of representations that hold a value that is no number.
pub const REPS_HEAP: u32 = 1 << crate::shape::rep::HEAP | 1 << crate::shape::rep::ANY;
/// IC_LAYOUT. INSTANCEOF handler cell: the validity cell (`instance_ic::io::CELL`).
pub const INSTANCEOF_CELL: u32 = crate::instance_ic::io::CELL as u32;
/// IC_LAYOUT. INSTANCEOF handler cell: the shape of the function, weak (`instance_ic::io::SHAPE`).
pub const INSTANCEOF_SHAPE: u32 = crate::instance_ic::io::SHAPE as u32;
/// IC_LAYOUT. INSTANCEOF handler cell: the field index of the `prototype` of the function, an int32
/// Value (`instance_ic::io::FIELD`).
pub const INSTANCEOF_FIELD: u32 = crate::instance_ic::io::FIELD as u32;
/// OBJECT_LAYOUT. FUNCTION cell: its in-object field 0.
pub const FUNCTION_FIELDS: u32 = (obj::FIXED + 8 * fun::FIXED) as u32;
/// OBJECT_LAYOUT. Kind id of a proxy that is no function (`kinds::PROXY`);
/// [`KIND_PROXY_CALLABLE`] is the next one.
pub const KIND_PROXY: u8 = crate::kinds::PROXY.get();
const _: () = assert!(KIND_PROXY + 1 == KIND_PROXY_CALLABLE);
/// OBJECT_LAYOUT. The byte offset in a cell of its 16 flag bits (`Word0::FLAGS_OFFSET`).
pub const FLAGS_BYTE: u32 = ep9_value::Word0::FLAGS_OFFSET as u32;
/// OBJECT_LAYOUT. The flag bit of a string that is an atom (`kinds::FLAG_ATOM`).
pub const FLAG_ATOM_BIT: u32 = crate::kinds::FLAG_ATOM.trailing_zeros();
/// FACT_SCHEMA. CompareOp slot: 2 atoms (`CompareHint::ATOM`).
pub const COMPARE_HINT_ATOM: u32 = ep9_facts::CompareHint::ATOM.bits() as u32;
/// FACT_SCHEMA. CompareOp slot: 2 strings that are not 2 atoms (`CompareHint::STRING`).
pub const COMPARE_HINT_STRING: u32 = ep9_facts::CompareHint::STRING.bits() as u32;

// ---- T1-STUB: the stub cache as the shared routines of T1 text read it ----
// Appended at the end, so no line above moves. Facts of the tables that exist already
// (`stub_cache.rs`): no version moves. The 2 addresses are in the last words of the inline table
// copy, which held 0. `tests::layout_stub` proves them on a live isolate.
/// VM_LAYOUT. `Cx` word: the address of the primary stub cache entries of the loads.
pub const CX_STUB_LOADS: usize = CX_RT_INLINE + 8 * (RT_INLINE_CAP - 2);
/// VM_LAYOUT. `Cx` word: the address of the primary stub cache entries of the stores and defines.
pub const CX_STUB_STORES: usize = CX_STUB_LOADS + 8;
/// IC_LAYOUT. log2 of the entries at each of the 2 addresses.
pub const STUB_ENTRIES_LOG2: u32 = crate::stub_cache::ENTRIES_LOG2;
/// IC_LAYOUT. log2 of the size of an entry. Its key is at 0 (the ShapeId, and the operation in the
/// high half), its name at 8 and its handler at 16.
pub const STUB_ENTRY_LOG2: u32 = crate::stub_cache::ENTRY_LOG2;
/// IC_LAYOUT. The byte offset of the second entries of the loads from the address at
/// [`CX_STUB_LOADS`]: the cases that another one pushed out of its entry.
pub const STUB_VICTIM_LOADS: usize = crate::stub_cache::VICTIM_AT[0];
/// IC_LAYOUT. The same for the stores and defines, from the address at [`CX_STUB_STORES`].
pub const STUB_VICTIM_STORES: usize = crate::stub_cache::VICTIM_AT[1];
/// IC_LAYOUT. log2 of the second entries of a region.
pub const STUB_VICTIM_LOG2: u32 = crate::stub_cache::VICTIM_LOG2;
/// IC_LAYOUT. The operation of a named load.
pub const STUB_OP_LOAD: u32 = crate::stub_cache::Op::Load as u32;
/// IC_LAYOUT. The operation of a named store.
pub const STUB_OP_STORE: u32 = crate::stub_cache::Op::Store as u32;
/// IC_LAYOUT. The operation of `DefineNamedOwnProperty`.
pub const STUB_OP_DEFINE: u32 = crate::stub_cache::Op::Define as u32;
/// IC_LAYOUT. The operation of a load of a private name or of an own public symbol.
pub const STUB_OP_SYMBOL_LOAD: u32 = crate::stub_cache::PrivateOp::Load as u32;
/// IC_LAYOUT. The operation of a store to a private name.
pub const STUB_OP_SYMBOL_STORE: u32 = crate::stub_cache::PrivateOp::Store as u32;
/// IC_LAYOUT. The operation of the add of a private name.
pub const STUB_OP_SYMBOL_DEFINE: u32 = crate::stub_cache::PrivateOp::Define as u32;
/// IC_LAYOUT. The value half of a megamorphic named site (`ic::MEGA`).
pub const IC_MEGA: u64 = crate::ic::MEGA;
/// FACT_SCHEMA. Keyed slot, value half: the bit of a symbol key (`profile::keyed::SYMBOL`).
pub const KEYED_SYMBOL_BIT: u32 = crate::profile::keyed::SYMBOL.trailing_zeros();
/// FACT_SCHEMA. Keyed slot, value half: the bit of a receiver that is an object but no Array
/// (`profile::keyed::OBJECT`).
pub const KEYED_OBJECT_BIT: u32 = crate::profile::keyed::OBJECT.trailing_zeros();
/// BYTECODE_ABI. The flags operand of a `DefineKeyedOwnProperty` that adds a private name
/// (`ic::private::ADD_FLAGS`).
pub const DEFINE_PRIVATE_FLAGS: u8 = crate::ic::private::ADD_FLAGS;

// ---- T1-ACCESS: entry 24, the access entry of form T ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an
// H13 index (H13-Q3), and the 2 facts of its result; no version moves (C-18).
/// VM_LAYOUT. Entry 24: the access entry of form T `access_push`.
pub const RT_ACCESS_PUSH: usize = offset_of!(RuntimeTable, tail.access_push);
/// `Cx::out_acc` after a result 0 of entry 24 that pushed a frame: the hole, which is no
/// accumulator at a boundary.
pub const ACCESS_PUSHED: u64 = crate::frame::HOLE;
/// The slots between the registers of the caller and the frame of a setter that entry 24 or 32 pushes: the value
/// of the store. The frame of a getter, or of the initializer of the fields of a class, has none below it: a GC
/// reads each slot there.
pub const ACCESS_SLOTS: usize = 1;

// ---- the direct construct of T1 text: entry 25 ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an
// H13 index (H13-Q3), and the 2 facts of it; no version moves (C-18).
/// VM_LAYOUT. Entry 25: the direct construct of form T `construct_frame`.
pub const RT_CONSTRUCT_FRAME: usize = offset_of!(RuntimeTable, tail.construct_frame);
/// The site word of entry 25: the first bit of the Call slot of the site (16 bits). The other fields
/// are those of entry 23.
pub const CONSTRUCT_FRAME_SLOT: u32 = CALL_FRAME_RECEIVER;
/// The slots from the registers of the caller to the `fp` of the construct stub frame
/// (`construct_ic::STUB_SLOTS`).
pub const CONSTRUCT_FRAME_STUB: usize = crate::construct_ic::STUB_SLOTS;

// ---- the call of a site of T1 text: entries 26 and 27 (`t1_call.rs`) ----
// Appended at the end, so no line above moves: 2 more fields at the end of [`RuntimeTableTail`], H13
// indices (H13-Q3), and the distances in the text that the entries jump over; no version moves (C-18).
/// A table entry with a convention of its own (`t1_call.rs`): only T1 text calls it or jumps to it.
#[cfg(target_arch = "x86_64")]
pub type RtSite = unsafe extern "sysv64" fn();
/// A table entry with a convention of its own (`t1_call.rs`): only T1 text calls it or jumps to it.
#[cfg(not(target_arch = "x86_64"))]
pub type RtSite = unsafe extern "C" fn();
/// VM_LAYOUT. Entry 26: the call of a site of form T `call_site`.
pub const RT_CALL_SITE: usize = offset_of!(RuntimeTable, tail.call_site);
/// VM_LAYOUT. Entry 27: the way back from T0 into form T text `resume_site`.
pub const RT_RESUME_SITE: usize = offset_of!(RuntimeTable, tail.resume_site);
/// Form T text: the distance from a resume marker R to the instruction where a return to it goes on. The
/// return address of the call of a site lies there. On aarch64 that instruction is the marker
/// (`ldr x27, [x15, ..]`); on x86-64 the last byte before the call is it (`mov edx, imm32`).
pub const SITE_MARK: u32 = if cfg!(target_arch = "x86_64") { 6 } else { 0 };
/// Form T text: the distance from the entry of a function to its direct entry DE. The text of every
/// function has its pad there (`ep9_baseline` refuses a function that has not).
pub const DIRECT_ENTRY: u32 = if cfg!(target_arch = "x86_64") { 59 } else { 60 };
/// The limit operand of entry 26 (`function_info::push_word::limit`): the first bit of the argument
/// count.
pub const CALL_SITE_ARGC_SHIFT: u32 = 2;
/// The limit operand of entry 26: the bits below the argument count, set in every limit.
pub const CALL_SITE_LOW_BITS: u32 = crate::function_info::push_word::limit(0);
const _: () = {
    let limit = crate::function_info::push_word::limit(5);
    assert!(limit == 5 << CALL_SITE_ARGC_SHIFT | CALL_SITE_LOW_BITS);
};

// ---- the direct call of a getter or a setter from T1 text: entry 28 ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an
// H13 index (H13-Q3), and 1 result of it; no version moves (C-18).
/// VM_LAYOUT. Entry 28: the direct accessor call of form T `access_frame`.
pub const RT_ACCESS_FRAME: usize = offset_of!(RuntimeTable, tail.access_frame);
/// The result of `native::rt_access_frame` for a pushed frame whose callee has form T code: no Value has these
/// bits.
pub const ACCESS_ENTERED: u64 = 3;
/// IC_LAYOUT. IC_HANDLER cell [`IC_HANDLER_KIND`]: a load whose property is in the table of a prototype in
/// dictionary mode (`ic::hk::PROTO_DICT_LOAD`), so no field and no accessor. A fact that exists already.
pub const IC_HANDLER_PROTO_DICT_LOAD: i32 = crate::ic::hk::PROTO_DICT_LOAD;

// ---- the generator steps in T1 text ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
/// OBJECT_LAYOUT. GENERATOR cell: its mode (`object::genf::MODE`, an int32 Value).
pub const GEN_MODE: u32 = crate::object::genf::MODE as u32;
/// OBJECT_LAYOUT. [`GEN_MODE`] of an async function (`object::genf::MODE_ASYNC_FUNCTION`).
pub const GEN_MODE_ASYNC_FUNCTION: i32 = crate::object::genf::MODE_ASYNC_FUNCTION;
/// OBJECT_LAYOUT. GENERATOR cell: its function (`object::genf::FUNCTION`).
pub const GEN_FUNCTION: u32 = crate::object::genf::FUNCTION as u32;
/// OBJECT_LAYOUT. GENERATOR cell: the context of the suspended frame (`object::genf::CONTEXT`).
pub const GEN_CONTEXT: u32 = crate::object::genf::CONTEXT as u32;
/// OBJECT_LAYOUT. GENERATOR cell: its REGS cell, or undefined (`object::genf::REGS`): an ELEMENTS cell
/// with the input at [`ELEMENTS_DATA`], then the parameters, then the registers.
pub const GEN_REGS: u32 = crate::object::genf::REGS as u32;
/// OBJECT_LAYOUT. GENERATOR cell: how it was resumed (`genf::RESUME_MODE`; an int32 Value while its frame runs).
pub const GEN_RESUME_MODE: u32 = crate::object::genf::RESUME_MODE as u32;
/// OBJECT_LAYOUT. GENERATOR cell: the promise of an async function (`object::genf::ASYNC`).
pub const GEN_ASYNC: u32 = crate::object::genf::ASYNC as u32;
const _: () = assert!(crate::object::genf::REGS_INPUT == 0);

// ---- the jumps out of the code range (`tier::FarJumps`) ----
// Appended at the end, so no line above moves. The 3 words held 0 before, so no version moves.
/// VM_LAYOUT. `Cx` word: where an exit of T1 text goes with the address of the T0 handler in x17; 0 in an
/// isolate with no `tier::FarJumps`.
pub const CX_FAR_EXIT: usize = CX_STUB_LOADS - 8;
/// VM_LAYOUT. `Cx` word: where a site of T1 text goes to leave to T0 (`t1_call.rs`).
pub const CX_LEAVE_SITE: usize = CX_STUB_LOADS - 16;
/// VM_LAYOUT. `Cx` word: the entry of a site in an isolate with more than 1 realm (`t1_call.rs`).
pub const CX_SITE_REALMS: usize = CX_STUB_LOADS - 24;

// ---- the steps of T1 text by opcode: entry 29 ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an
// H13 index (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 29: the address of the table of the steps ([`RuntimeTableTail::steps`]).
pub const RT_STEPS: usize = offset_of!(RuntimeTable, tail.steps);
// What the paths in place of a step read: facts that exist already, but for 2 words of `Cx` that held 0
// before. No version moves.
/// VM_LAYOUT. `Cx` word: the address of the root table of the isolate.
pub const CX_ROOTS: usize = CX_RT_INLINE + 8 * crate::tier::ROOTS_WORD;
/// VM_LAYOUT. `Cx` word: the address of the word that `SetPendingMessage` swaps with the accumulator. The
/// GC reads it as a root, so a store there needs no barrier.
pub const CX_PENDING_MESSAGE: usize = CX_RT_INLINE + 8 * crate::tier::MESSAGE_WORD;
/// VM_LAYOUT. Root table: the byte offset of the 256 strings of 1 Latin-1 character (undefined until the
/// first use of one).
pub const ROOTS_CHARS: u32 = crate::runtime::SINGLE_CHARS_OFFSET;
/// VM_LAYOUT. Root table: the byte offset of the string that `typeof` gives for a value of each type, by the
/// bit number of the type in the value half of a TypeOf slot (`ep9_facts::TypeSet`, FACT_SCHEMA).
pub const ROOTS_TYPEOF: [u32; 12] = {
    use crate::runtime::{Atom, atom_offset};
    use ep9_facts::TypeSet as T;
    let names = [
        (T::INT32, Atom::Number),
        (T::DOUBLE, Atom::Number),
        (T::UNDEFINED, Atom::Undefined),
        (T::NULL, Atom::Object),
        (T::BOOLEAN, Atom::Boolean),
        (T::STRING, Atom::String),
        (T::SYMBOL, Atom::Symbol),
        (T::BIGINT, Atom::Bigint),
        (T::PLAIN_OBJECT, Atom::Object),
        (T::ARRAY, Atom::Object),
        (T::FUNCTION, Atom::Function),
        (T::OTHER_OBJECT, Atom::Object),
    ];
    let mut out = [0; 12];
    let mut i = 0;
    while i < names.len() {
        assert!(names[i].0.bits() == 1 << i);
        out[i] = atom_offset(names[i].1);
        i += 1;
    }
    out
};
/// FACT_SCHEMA. Keyed slot, value half: the bit of an array index key (`profile::keyed::INDEX`).
pub const KEYED_INDEX_BIT: u32 = crate::profile::keyed::INDEX.trailing_zeros();
/// FACT_SCHEMA. Keyed slot, value half: the bit of a string receiver (`profile::keyed::STRING`).
pub const KEYED_STRING_BIT: u32 = crate::profile::keyed::STRING.trailing_zeros();
/// FACT_SCHEMA. ForIn slot, value half: the bit that each `ForInPrepare` records (`profile::for_in_bits`).
pub const FOR_IN_BIT: u32 = ep9_facts::ForInHint::ANY.bits().trailing_zeros();
/// OBJECT_LAYOUT. Kind id of a validity cell (`kinds::VALIDITY_CELL`).
pub const KIND_VALIDITY_CELL: u8 = crate::kinds::VALIDITY_CELL.get();
/// OBJECT_LAYOUT. CONS string cell: its 2 parts (`string::strf::FIRST`, `SECOND`), each a string.
pub const CONS_PARTS: [u32; 2] = [
    crate::string::strf::FIRST as u32,
    crate::string::strf::SECOND as u32,
];
/// OBJECT_LAYOUT. SEQ string cell: the first code unit (`string::strf::DATA`).
pub const STRING_DATA: u32 = crate::string::strf::DATA as u32;
/// FACT_SCHEMA. Keyed slot, value half: the bit of an Array receiver (`profile::keyed::ARRAY`).
pub const KEYED_ARRAY_BIT: u32 = crate::profile::keyed::ARRAY.trailing_zeros();
/// FACT_SCHEMA. Keyed slot, value half: the bit of a hole (`profile::keyed::HOLE`).
pub const KEYED_HOLE_BIT: u32 = crate::profile::keyed::HOLE.trailing_zeros();
/// FACT_SCHEMA. Keyed slot, value half: the bit of the elements kind 0 (`elements::KINDS_SET_SHIFT`).
pub const KEYED_KINDS_SHIFT: u32 = crate::elements::KINDS_SET_SHIFT;

/// FACT_SCHEMA. Keyed slot, value half: the bit of an index at or past `length` (`profile::keyed`).
pub const KEYED_OUT_OF_BOUNDS_BIT: u32 = crate::profile::keyed::OUT_OF_BOUNDS.trailing_zeros();

/// OBJECT_LAYOUT. The bit of [`SHAPE_FLAGS`] that an extensible object has.
pub const SHAPE_EXTENSIBLE_BIT: u32 = crate::shape::flag::EXTENSIBLE.trailing_zeros();

/// OBJECT_LAYOUT. The byte of a cell header with the flag of an object that is the prototype of another one,
/// and the bit in it.
pub const HEADER_PROTOTYPE: (u32, u32) = {
    let bit = crate::kinds::FLAG_IS_PROTOTYPE.trailing_zeros();
    (HEADER_FLAGS + bit / 8, bit % 8)
};
/// The header word: the ShapeId (4 bytes), the gc state, the kind, and the flags (2 bytes).
const HEADER_FLAGS: u32 = 6;

/// VM_LAYOUT. Root table: the FUSE cell of the current realm (`Root::RealmFuses`).
pub const ROOTS_FUSES: u32 = 8 * crate::runtime::Root::RealmFuses as u32;

/// OBJECT_LAYOUT. FUSE cell: the word of "no prototype has an index key" (`shape::proto_index_keys`), [`FUSE_INTACT`] while it
/// holds. A load of 8 bytes here stays in the cell, with the entry in its low half.
pub const FUSE_NO_ELEMENTS: u32 =
    FUSE_ENTRIES + FUSE_ENTRY_SIZE * crate::fuse::NO_ELEMENTS_PROTOTYPES;
const _: () = assert!(FUSE_NO_ELEMENTS % 8 == 0 && FUSE_NO_ELEMENTS + 8 <= FUSE_SIZE);
/// OBJECT_LAYOUT. FUSE cell: the word of "the initial prototypes have no index key" (`fuse::initial_intact`), as
/// [`FUSE_NO_ELEMENTS`]. Its low byte tells it: a word is [`FUSE_INTACT`] or 0.
pub const FUSE_NO_ELEMENTS_INITIAL: u32 = crate::fuse::INITIAL_ENTRY;
const _: () = assert!(FUSE_INTACT < 256 && cfg!(target_endian = "little"));
/// VM_LAYOUT. Root table: the %Array.prototype% of the current realm (`Root::ArrayPrototype`).
pub const ROOTS_ARRAY_PROTOTYPE: u32 = 8 * crate::runtime::Root::ArrayPrototype as u32;

// ---- the texts of the call of a site ----
// Appended at the end, so no line above moves; no version moves.
/// The text of the call of a site with `argc` arguments (at most [`SITE_TEXTS`]; `None`: the limit of entry 26
/// is in its operand register) and with a receiver in the accumulator or with none (undefined). It has no
/// address, so a copy of it runs anywhere. It does what entry 26 does, with the same operands. Empty: the site
/// calls entry 26 (`t1_call.rs`).
pub fn site_text(argc: Option<usize>, receiver: bool) -> &'static [u8] {
    crate::t1_call::site_text(argc, receiver)
}
/// The argument counts below this one have a text of their own ([`site_text`]).
pub const SITE_TEXTS: usize = 4;

// ---- the texts of a getter and a setter ----
// Appended at the end, so no line above moves; no version moves.
/// The text of a named access that found a getter (or with `set` a setter) case, with the operands of entry 32
/// and T0 = the place of the new frame, `fp + 8 * (registers + set * ACCESS_SLOTS + argc + 1 + HEADER)`: the
/// frame of the usual one, else the way to entry 32. As [`site_text`], a copy of it runs anywhere. Empty: the site
/// calls entry 32.
pub fn access_text(set: bool) -> &'static [u8] {
    crate::t1_call::access_text(set)
}

/// VM_LAYOUT. The text of the direct construct of a `Construct` in form T, else the way to entry 30. As
/// [`site_text`], a copy of it runs anywhere. Empty: the site goes to entry 30.
pub fn construct_text() -> &'static [u8] {
    crate::t1_call::construct_text()
}

// ---- the entries of the sites of a construct, a call and an access: 30 to 32 (`t1_call.rs`) ----
// Appended at the end, so no line above moves: 3 more fields at the end of [`RuntimeTableTail`], H13 indices
// (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 30: the construct of a site of form T `construct_site`.
pub const RT_CONSTRUCT_SITE: usize = offset_of!(RuntimeTable, tail.construct_site);
/// VM_LAYOUT. Entry 31: the call of a FUNCTION with no push word `placed_site`.
pub const RT_PLACED_SITE: usize = offset_of!(RuntimeTable, tail.placed_site);
/// VM_LAYOUT. Entry 32: the named access of a site of form T that is no field `access_site`.
pub const RT_ACCESS_SITE: usize = offset_of!(RuntimeTable, tail.access_site);

// ---- entry 33, and the facts of T2 code (H43) ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an H13 index
// (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 33: the exit of T2 code `deopt_code`.
pub const RT_DEOPT_CODE: usize = offset_of!(RuntimeTable, tail.deopt_code);
/// VM_LAYOUT. The flag of a strict function in `FunctionInfo::flags`.
pub const FI_FLAG_STRICT: u32 = crate::function_info::fi_flags::STRICT;
/// VM_LAYOUT. The flag of a class constructor: a call of it throws.
pub const FI_FLAG_CLASS_CONSTRUCTOR: u32 = crate::function_info::fi_flags::CLASS_CONSTRUCTOR;
/// VM_LAYOUT. The flag of a generator function.
pub const FI_FLAG_GENERATOR: u32 = crate::function_info::fi_flags::GENERATOR;
/// VM_LAYOUT. The flag of an async function.
pub const FI_FLAG_ASYNC: u32 = crate::function_info::fi_flags::ASYNC;
/// VM_LAYOUT. The flag of an async generator function.
pub const FI_FLAG_ASYNC_GENERATOR: u32 = crate::function_info::fi_flags::ASYNC_GENERATOR;

/// The bit of the slot argument of `poll_loop` ([`RT_POLL_LOOP`]) that optimized text (T2) sets: the sample is
/// not one of text that waits for it.
pub const POLL_OPTIMIZED: u64 = 1 << 32;

// ---- the builtins that a unit names (`ep9c`, `ep9_opt`) ----
/// The builtins that optimized code of a unit has an operation for: the encoding of the `BuiltinId` (the module
/// in the bits from 9 on, the function below), the module, the function. The ids never change (the append-only
/// goldens `ids-<module>.txt` of `ep9_builtins`, whose table test reads this list too).
pub const OPERATIONS: &[(u16, &str, &str)] = &[
    (8 << 9, "math", "abs"),
    (8 << 9 | 1, "math", "ceil"),
    (8 << 9 | 2, "math", "floor"),
    (8 << 9 | 3, "math", "fround"),
    (8 << 9 | 4, "math", "max"),
    (8 << 9 | 5, "math", "min"),
    (8 << 9 | 6, "math", "pow"),
    (8 << 9 | 7, "math", "round"),
    (8 << 9 | 8, "math", "sign"),
    (8 << 9 | 9, "math", "sqrt"),
    (8 << 9 | 10, "math", "trunc"),
    (8 << 9 | 11, "math", "clz32"),
    (8 << 9 | 12, "math", "exp"),
    (8 << 9 | 13, "math", "imul"),
    (8 << 9 | 14, "math", "log"),
    (8 << 9 | 16, "math", "acos"),
    (8 << 9 | 17, "math", "acosh"),
    (8 << 9 | 18, "math", "asin"),
    (8 << 9 | 19, "math", "asinh"),
    (8 << 9 | 20, "math", "atan"),
    (8 << 9 | 21, "math", "atanh"),
    (8 << 9 | 22, "math", "atan2"),
    (8 << 9 | 23, "math", "cbrt"),
    (8 << 9 | 24, "math", "cos"),
    (8 << 9 | 25, "math", "cosh"),
    (8 << 9 | 26, "math", "expm1"),
    (8 << 9 | 27, "math", "hypot"),
    (8 << 9 | 28, "math", "log1p"),
    (8 << 9 | 29, "math", "log10"),
    (8 << 9 | 30, "math", "log2"),
    (8 << 9 | 31, "math", "sin"),
    (8 << 9 | 32, "math", "sinh"),
    (8 << 9 | 33, "math", "tan"),
    (8 << 9 | 34, "math", "tanh"),
    (8 << 9 | 35, "math", "f16round"),
    (4 << 9 | 8, "number", "parseInt"),
    (6 << 9 | 2, "string", "charCodeAt"),
];
/// The same for `%ArrayIteratorPrototype%.next`, a function of the table of this crate.
pub const ARRAY_ITERATOR_NEXT: u16 = {
    use crate::natives::{VM_MODULE, vm};
    VM_MODULE.id(vm::ITERATOR_NEXT).bits()
};

// ---- entry 34, and the room for the new objects of T2 code (H41) ----
// Appended at the end, so no line above moves: 1 more field at the end of [`RuntimeTableTail`], an H13 index
// (H13-Q3); no version moves (C-18).
/// VM_LAYOUT. Entry 34: a new object for optimized code `new_object`.
pub const RT_NEW_OBJECT: usize = offset_of!(RuntimeTable, tail.new_object);
/// VM_LAYOUT. Entry 35: a function of numbers for optimized code `math`.
pub const RT_MATH: usize = offset_of!(RuntimeTable, tail.math);
/// VM_LAYOUT. Entry 36: a code unit of a string for optimized code `code_unit`.
pub const RT_CODE_UNIT: usize = offset_of!(RuntimeTable, tail.code_unit);
/// OBJECT_LAYOUT. The kind of a flat string of 16-bit units (`kinds::SEQ_UTF16`). That of 8-bit units is 1 lower.
pub const KIND_SEQ_UTF16: u8 = crate::kinds::SEQ_UTF16.get();
/// OBJECT_LAYOUT. The kind of a slice (`kinds::SLICED`).
pub const KIND_SLICED: u8 = crate::kinds::SLICED.get();
/// OBJECT_LAYOUT. The kind of a thin string (`kinds::THIN`), the last one with other strings in it.
pub const KIND_THIN: u8 = crate::kinds::THIN.get();
/// OBJECT_LAYOUT. The first part of a rope, and the string of a thin string.
pub const STRING_FIRST: u32 = crate::string::strf::FIRST as u32;
const _: () = {
    use crate::{kinds, string::strf};
    assert!(strf::ACTUAL == strf::FIRST && kinds::SEQ_LATIN1.get() == 1 && KIND_SEQ_UTF16 == 2);
    assert!(kinds::CONS.get() == 3 && KIND_SLICED == 4 && KIND_THIN == 5);
};
/// The number of `%` for [`RuntimeTableTail::math`].
pub const MATH_MOD: u32 = 0x1ff;
/// VM_LAYOUT export of a heap value: the binary logarithm of the size of a page, which is at a multiple of it.
pub const HEAP_PAGE_LOG2: u32 = ep9_heap::layout::PAGE_SIZE.trailing_zeros();
/// VM_LAYOUT export of a heap value: the offset in a page of the bits of its cells, 1 bit for 8 bytes.
pub const HEAP_VO_BITS: usize = ep9_heap::layout::VO_BITS_OFFSET;
/// OBJECT_LAYOUT. The high half of word 0 of a new ordinary object with no field inside. Their number is in its
/// top 16 bits.
pub const NEW_OBJECT_HEADER: u32 = (ep9_value::Word0::pack(
    ep9_value::ShapeId::new(0),
    ep9_heap::gc_state::WHITE,
    crate::kinds::OBJECT.get(),
    0,
) >> 32) as u32;

/// The fields inside the `prototype` of a class when the class is made; `derived`: the class has an `extends`.
pub fn class_prototype_capacity(derived: bool) -> u16 {
    match derived {
        false => crate::object::PLAIN,
        true => u16::from(crate::slack::GENEROUS),
    }
}

/// The bytes of the cell of an ordinary object with `capacity` fields inside; `None` for more than such an object
/// can have.
pub fn new_object_size(capacity: u16) -> Option<u16> {
    let size = crate::object::obj::FIXED + 8 * usize::from(capacity);
    let fits = usize::from(capacity) <= crate::object::obj::MAX_INOBJECT;
    let size = ep9_heap::layout::cell_size_for(size).filter(|_| fits)?;
    u16::try_from(size).ok()
}
/// OBJECT_LAYOUT. The kind byte of a SLOTS cell. An object in dictionary mode has a property table in its place.
pub const KIND_SLOTS: u8 = crate::kinds::SLOTS.get();
/// OBJECT_LAYOUT. The offset of the value of `prototype` in the SLOTS cell of a constructor that is no class: its
/// third property, after `length` and `name`, which are in the FUNCTION cell. It is not configurable, so it stays
/// there while the function has a SLOTS cell.
pub const FUNCTION_PROTOTYPE: u32 = crate::shape::slf::DATA as u32;

// ---- the elements of a typed array and its `length` in T2 code ----
// Appended at the end, so no line above moves. Facts that exist already: no version moves.
/// OBJECT_LAYOUT. SLOT_OBJECT: the `ObjectClass` id (an int32 Value). The buffer of a view is one.
pub const SLOT_OBJECT_CLASS: u32 = crate::object::slot_obj::CLASS as u32;
/// OBJECT_LAYOUT. The class of a SharedArrayBuffer: another thread can write its bytes.
pub const CLASS_SHARED_BUFFER: i32 = crate::abi::ObjectClass::SharedArrayBuffer.id() as i32;
/// OBJECT_LAYOUT. Kind id of an IC_HANDLER cell.
pub const KIND_IC_HANDLER: u8 = crate::kinds::IC_HANDLER.get();
/// IC_LAYOUT. The handler kind of a getter (`ic::hk::GETTER`): [`IC_HANDLER_LOCATION`] is the place of the
/// ACCESSOR_PAIR in the holder.
pub const IC_HANDLER_GETTER: i32 = crate::ic::hk::GETTER;
/// OBJECT_LAYOUT. ACCESSOR_PAIR cell: the getter, or undefined.
pub const ACCESSOR_PAIR_GETTER: u32 = crate::accessor::pairf::GET as u32;
/// VM_LAYOUT. `FunctionInfo::function_id` (u32). A builtin function has [`FUNCTION_ID_BUILTIN`] and its id there.
pub const FI_FUNCTION_ID: usize = offset_of!(FunctionInfo, function_id);
/// VM_LAYOUT. The bit of the function id of a builtin; the low bits are its `BuiltinId`.
pub const FUNCTION_ID_BUILTIN: u32 = crate::function_info::BUILTIN_ID;
/// The `BuiltinId` of the getter of `%TypedArray%.prototype.length`. `ep9_builtins` has the function and proves
/// the number (`typed_array/mod.rs`).
pub const BUILTIN_TYPED_ARRAY_LENGTH: u32 = crate::builtins::BuiltinId::new(41, 7).bits() as u32;
