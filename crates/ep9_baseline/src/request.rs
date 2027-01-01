//! The compile request and the refusal causes (the T1 S4 design, section 12, seam S-1).
//!
//! A [`CompileRequest`] is plain data. The caller fills it: `ep9_tier` for JIT code (from the
//! `ep9_vm` tier view of the function and from `ep9_vm::layout`), a build tool for unit text.
//! The translator reads no VM type and no mode name (H38 R5): every VM fact that the text
//! bakes in comes in [`VmLayout`].
//!
//! | Field | What it is |
//! |---|---|
//! | `bytecode`, `handlers`, `register_count`, `parameter_count`, `flags` | the function |
//! | `has_vector`, `debug` | the facts behind the function-level refusals (section 4) |
//! | `arch`, `control`, `data` | the target, the control form (H38 D2, Q1) and the data register form |
//! | `count` | add to `Cx.tier_ops` per instruction (the share report, section 10) |
//! | `layout` | the VM facts (`ep9_vm::layout`, VM_LAYOUT 2, FRAME 2, the Value encoding, the IC facts) |
//! | `tests` | test controls (rule R1, the IC bias) |

pub use ep9_bytecode::{Constant, Handler};
pub use ep9_masm::Arch;

use crate::ops::{LastField, PolyFacts, SmiField, StubCase};

/// The FunctionInfo flag bits that the translator reads (H14 header; `ep9_vm`
/// `function_info::fi_flags`).
pub mod flags {
    /// Strict code: its receiver can be a number, a boolean, undefined or null.
    pub const STRICT: u32 = 1;
    /// A class constructor (compiled since route T1-CLASS-CTOR; kept for flag reporting).
    pub const CLASS_CONSTRUCTOR: u32 = 64;
    /// A derived class constructor.
    pub const DERIVED: u32 = 128;
    /// A generator function.
    pub const GENERATOR: u32 = 256;
    /// An async function.
    pub const ASYNC: u32 = 512;
    /// An async generator function.
    pub const ASYNC_GENERATOR: u32 = 1024;
}

/// The native control form of the 6 seams (H38 D2 and Q1; the S4 design, section 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    /// Form N (S4b): the slot entry `NativeEntry (cx, fp) -> acc`, calls through
    /// `RuntimeTable::call_any` (`Construct` through `construct`), the leave seam through
    /// `run_t0`.
    Nested,
    /// Form T (the CALL car): the T0 handler ABI `(cx, pc, fp, acc) -> u64`, entered by a jump
    /// from the handler of byte 0xFD. It never nests: a call goes through
    /// `RuntimeTable::call_push` (a frame push, then a jump), and the leave, the return and the
    /// throw leave by a jump to `Cx.table[*pc]`. A callee returns to the resume marker R after
    /// the call (first byte 0xFB); the handler of 0xFB jumps to the pad P after it.
    Threaded,
}

/// How the enter seam loads the data register x27 / r14 (H38 D3, the S4 design section 7).
/// S4b templates read nothing through it; S6 inline ICs will.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DataReg {
    /// JIT text (`finalize_jit`): the vector word of the function (`FunctionInfo.vector`,
    /// through the FunctionInfo word of the frame: 2 loads, the NL-2 KILL form).
    Vector,
    /// Unit text (`finalize_unit`): the unit RW base of the unit in directory slot `slot`
    /// (the H35-Q9 entry: `[Cx.unit_data]`, then word `slot` of it).
    UnitRw {
        /// The unit-data directory slot.
        slot: u32,
    },
}

/// The RuntimeTable entry indices that T1 code calls (H13; `ep9_vm::layout::RT_*` / 8).
/// A table call is 1 load through the isolate register from the inline copy in `Cx`
/// (K4): the finalizer resolves `Runtime(index)` to `CX_RT_INLINE + 8 * index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RtEntries {
    /// 0, `poll`.
    pub poll: u32,
    /// 1, `call_any`.
    pub call_any: u32,
    /// 5, `stack_overflow`.
    pub stack_overflow: u32,
    /// 6, `throw`.
    pub throw: u32,
    /// 7, `unwind` (the throw seam of form T: the full walk; form N calls `unwind_frame`).
    pub unwind: u32,
    /// 14, `step1` (class S).
    pub step1: u32,
    /// 15, `run_t0` (the leave seam of form N).
    pub run_t0: u32,
    /// 16, `record_call`.
    pub record_call: u32,
    /// 17, `poll_loop`.
    pub poll_loop: u32,
    /// 18, `family_number` (class F).
    pub family_number: u32,
    /// 19, `family_access` (class F).
    pub family_access: u32,
    /// 20, `construct` (the construct seam).
    pub construct: u32,
    /// 21, `unwind_frame` (the throw seam of form N: the walk stops at the frame).
    pub unwind_frame: u32,
    /// 22, `call_push` (the call and construct seams of form T).
    pub call_push: u32,
    /// 24, `access_push` (the access entry of form T).
    pub access_push: u32,
    /// 25, `construct_frame` (the direct construct of form T).
    pub construct_frame: u32,
    /// 26, `call_site` (the call of form T).
    pub call_site: u32,
    /// 27, `resume_site` (the code after a pad P of form T).
    pub resume_site: u32,
    /// 28, `access_frame` (the getter or the setter of a case that form T text found).
    pub access_frame: u32,
}

/// The Value bits that T1 code compares with or makes (`ep9_value::encoding`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ValueBits {
    /// `undefined`.
    pub undefined: u64,
    /// `null`.
    pub null: u64,
    /// `true`.
    pub true_: u64,
    /// `false`.
    pub false_: u64,
    /// The hole (`LdaTheHole`).
    pub hole: u64,
    /// The int32 tag: an int32 Value is `tag | n as u32`, and a Value is an int32 when its bits
    /// are at or above the tag (unsigned).
    pub int32_tag: u64,
    /// The bits that a cell Value has not: a Value is a cell when `bits & mask == 0`.
    pub not_cell_mask: u64,
}

/// The `length` loads of a named load site, and the kinds of a string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LengthFacts {
    /// The smi handler of the length of an Array (`HeapFacts::array_length`).
    pub array: u32,
    /// The smi handler of the length of a string.
    pub string: u32,
    /// String cell: the length (a u32, below 2^31).
    pub string_length: u32,
    /// The last kind id of a string; the first is 1.
    pub kind_last: u8,
    /// BigInt cell: a u32 that is 0 for `0n` only (the count of its digits, and the sign).
    pub bigint_length: u32,
}

/// The facts of a prototype load: the handler cell (`IC_HANDLER_*`) and the validity cell that
/// it names (`VALIDITY_*` in `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProtoFacts {
    /// Handler cell: the handler kind, an int32 Value.
    pub kind: u32,
    /// Handler cell: the validity cell.
    pub cell: u32,
    /// Handler cell: the holder (weak).
    pub holder: u32,
    /// Handler cell: the field of the holder, a smi field handler.
    pub location: u32,
    /// The handler kind of a prototype load.
    pub proto_load: u32,
    /// Validity cell: the state word.
    pub state: u32,
    /// The state word of a valid cell.
    pub valid: u64,
}

/// The IC facts of the inline named load (T1 S6; IC_LAYOUT and OBJECT_LAYOUT in
/// `ep9_vm::layout`), and its 2 limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IcFacts {
    /// The byte offset in an object cell of the word whose low 32 bits are its ShapeId.
    pub shape_id_off: u32,
    /// The encoding of a smi field handler (the value half of a slot).
    pub field: SmiField,
    /// The byte offset in an object cell of its out-of-line field store.
    pub object_slots: u32,
    /// The facts of a prototype load; `None` = a site with a handler cell misses.
    pub proto: Option<ProtoFacts>,
    /// The last IC word that a load through the data register reaches (word `2 * slot` is the
    /// key of a slot, `2 * slot + 1` its value). A site past it keeps the call form.
    pub cell_max: u32,
    /// The most sites of one function that get the inline form, in bytecode order: the named and
    /// global loads, the keyed accesses and the double paths of a site's own, 1 count for all of
    /// them (a limit of the text size). A named access, a global load, a keyed load and a division
    /// past it are a call of the shared routine (`templates/shared.rs`), another number site past it has
    /// the shared double path; the others keep the call form. 0: no site has an inline path or a shared
    /// one (a test control).
    pub sites_max: u32,
    /// The case cell of a site with 2 to 4 shapes.
    pub poly: PolyFacts,
}

/// The facts of the inline named store (T1 S6 head 3b): the checked field kinds of a store
/// handler (each one is the field in the object; plus 1: out of line), and the barrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoreFacts {
    /// A field that holds int32 values only.
    pub int32: u32,
    /// A field that holds numbers only.
    pub number: u32,
    /// A field that holds no number.
    pub heap: u32,
    /// `Cx.tier.heap`: the address of the heap block whose first byte is the barrier threshold.
    pub heap_word: u32,
    /// The gc_state byte of a cell. The barrier fires when it is at or below the threshold.
    pub gc_state: u32,
}

/// The VM facts that T1 text bakes in. Each one has its owner version in `ep9_vm`
/// (`layout.rs`): VM_LAYOUT (the `Cx` and FunctionInfo offsets), FRAME (the frame offsets),
/// the Value encoding. A change of any of them makes a new request; the translator holds no
/// copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VmLayout {
    /// `Cx::budget` (i64).
    pub cx_budget: u32,
    /// `Cx::native_limit` (usize).
    pub cx_native_limit: u32,
    /// `Cx::out_fp`.
    pub cx_out_fp: u32,
    /// `Cx::out_pc`.
    pub cx_out_pc: u32,
    /// `Cx.tier.out_acc`.
    pub cx_out_acc: u32,
    /// `Cx::unit_data`.
    pub cx_unit_data: u32,
    /// `Cx::table`: the 256 handler addresses of the dispatch (form T leaves through it).
    pub cx_table: u32,
    /// `Cx.tier.rt_inline`: the inline copy of the RuntimeTable ([`VmLayout::rt_word`]).
    pub cx_rt_inline: u32,
    /// The `Cx` word with the shared jump to the T0 handler in x17 (`ep9_vm` `layout::CX_FAR_EXIT`), which
    /// the exit of form T takes on aarch64; 0: the exit jumps there itself.
    pub cx_far_exit: u32,
    /// `Cx.tier.tier_ops` (4 u64 counters: class I, F, S, T0).
    pub cx_tier_ops: u32,
    /// The byte offset from fp of the FunctionInfo native word (header slot -4).
    pub fp_function_info: i32,
    /// The byte offset from fp of the callee (header slot -6).
    pub fp_callee: i32,
    /// The byte offset from fp of new.target (header slot -3).
    pub fp_new_target: i32,
    /// The byte offset from fp of the caller fp (header slot -8, a native word; the return
    /// seam of form T).
    pub fp_caller_fp: i32,
    /// The byte offset from fp of the return pc (header slot -7, a native word; the return
    /// seam of form T).
    pub fp_return_pc: i32,
    /// The byte offset from fp of the receiver (the construct return of form T).
    pub fp_receiver: i32,
    /// The header words between the receiver and `r0` (8): a register operand `o < 0` is the
    /// frame slot `o - header_words`.
    pub header_words: u32,
    /// `FunctionInfo::vector` (u64).
    pub fi_vector: u32,
    /// `FunctionInfo::code` (`*const u8`).
    pub fi_code: u32,
    /// FunctionInfo: the code form byte of its dispatch slot (u8; 0 = form N, 1 = form T).
    pub fi_slot_form: u32,
    /// Dispatch slot code form byte for form T (`1`).
    pub slot_form_threaded: u8,
    /// FunctionInfo: the entry of its dispatch slot (usize; form T code: the code start).
    pub fi_slot_entry: u32,
    /// The offset of a native word (`address + offset`; 2^49).
    pub native_word_offset: u64,
    /// The table entries.
    pub rt: RtEntries,
    /// The Value bits.
    pub values: ValueBits,
    /// The IC facts of the inline named load.
    pub ic: IcFacts,
    /// The cell facts of the inline paths of T1 S6 head 2.
    pub heap: HeapFacts,
    /// The facts of the inline number paths of T1 S6 head 2.
    pub number: NumberFacts,
    /// The `length` loads.
    pub length: LengthFacts,
    /// The facts of the inline named store of T1 S6 head 3b.
    pub store: StoreFacts,
    /// The site word of `RtEntries::construct_frame`.
    pub call_frame: CallFrameFacts,
    /// The operand of `RtEntries::call_site`.
    pub call_site: CallSiteFacts,
    /// The cell facts of `SwitchOnGeneratorState`.
    pub generator: GeneratorFacts,
    /// The cell facts of `LdaModuleVariable`.
    pub module: ModuleFacts,
    /// The facts of the shared routines.
    pub shared: SharedFacts,
    /// The result of `RtEntries::access_push`.
    pub access: AccessFacts,
    /// What the direct construct needs besides [`CallFrameFacts`].
    pub construct: ConstructFacts,
    /// The facts of the steps of T1 text and of the paths that take their place.
    pub steps: StepFacts,
}

impl VmLayout {
    /// The `Cx` word with the address of the RuntimeTable entry `entry`.
    pub const fn rt_word(&self, entry: u32) -> u32 {
        self.cx_rt_inline + 8 * entry
    }
}

/// The test controls of a request (none in production code).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TestControls {
    /// Rule R1 (the boundary rule, H38 D1): the code leaves for T0 at the start of the
    /// instruction at this bytecode offset, with the state of that boundary (frame `fp`, the
    /// pc of the offset, the accumulator). Only here does T1 code make a pc: from
    /// `FunctionInfo.code` at run time (no absolute address in the text, R3).
    pub leave_at: Option<u32>,
    /// A negative control of the inline named load: bytes added to the field offset of the
    /// handler, so the inline path gives the value of another field and a result shows which
    /// path gave it. 0 in the library: then no code.
    pub ic_bias: u32,
    /// The same control for the inline paths of T1 S6 head 2: bytes added to the offset of a
    /// context slot, an element or a constant; a double result is doubled. 0 in the library.
    pub slot_bias: u32,
    /// A negative control of the barrier of the inline named store (the T1 x S2b contract, C-9
    /// item 2): the barrier test is left out, so the heap verifier must find the store.
    pub drop_barrier: bool,
    /// A context access whose test fails stops the process (it reads the address 0) and does not leave
    /// for T0. The results would be right without it, but the function would end in T0 at each call
    /// (`templates/block.rs`, the guess of the slots). On in the builds with debug assertions.
    pub context_trap: bool,
}

/// What the translator compiles (the S4 design, section 12). Plain data; the caller fills it.
#[derive(Clone, Copy, Debug)]
pub struct CompileRequest<'a> {
    /// The verified bytecode of the function.
    pub bytecode: &'a [u8],
    /// Its handler table (try, catch and finally ranges).
    pub handlers: &'a [Handler],
    /// Its constant pool (for compile-time jump tables of `SwitchOnSmi` and
    /// `SwitchOnGeneratorState`).
    pub constants: &'a [Constant],
    /// Its local registers.
    pub register_count: u32,
    /// Its declared parameters.
    pub parameter_count: u32,
    /// Its FunctionInfo flag bits ([`flags`]).
    pub flags: u32,
    /// True if it has a feedback vector (H38 R10: T1 compiles only such a function).
    pub has_vector: bool,
    /// True if a breakpoint or a debug session needs T0 for it.
    pub debug: bool,
    /// The target.
    pub arch: Arch,
    /// The control form.
    pub control: Control,
    /// The data register form.
    pub data: DataReg,
    /// Add 1 to `Cx.tier_ops[class]` per instruction (data, not a mode; section 10).
    pub count: bool,
    /// The VM facts.
    pub layout: VmLayout,
    /// The test controls.
    pub tests: TestControls,
}

/// Why the translator refused a function: always a function cause, never an opcode (the S4
/// design, section 4: every opcode has a class).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The function has no feedback vector (H38 R10).
    NoVector,
    /// A sync or async generator function in unit text (`ep9_vm` `InstallError::Generator`).
    Generator,
    /// A class constructor (no longer refused since route T1-CLASS-CTOR; kept so cause numbers
    /// stay stable).
    ClassConstructor,
    /// A breakpoint or a debug session needs T0.
    Debug,
    /// The control form is not built (no form is refused now: forms N and T are built; the
    /// cause stays for a later form).
    ControlForm(Control),
    /// The bytecode does not decode at this offset (verified bytecode always decodes).
    Bytecode(u32),
    /// The emitter could not encode the code (an operand out of an encoder's range, or a
    /// stream error); the function stays on T0.
    Emit,
}

impl Refusal {
    /// The cause number for `ep9_vm` `TierCx::refuse` (1 to 7; 0 is no refusal). The tier
    /// manager adds its own causes after these.
    pub const fn cause(self) -> u8 {
        match self {
            Refusal::NoVector => 1,
            Refusal::Generator => 2,
            Refusal::ClassConstructor => 3,
            Refusal::Debug => 4,
            Refusal::ControlForm(_) => 5,
            Refusal::Bytecode(_) => 6,
            Refusal::Emit => 7,
        }
    }

    /// The highest cause number of this list.
    pub const LAST_CAUSE: u8 = 7;
}

/// The function-level refusals of a request, in the order of the S4 design section 4, before
/// any code is made.
pub(crate) fn check(req: &CompileRequest<'_>) -> Result<(), Refusal> {
    if !req.has_vector {
        return Err(Refusal::NoVector);
    }
    if matches!(req.data, DataReg::UnitRw { .. })
        && req.flags & (flags::GENERATOR | flags::ASYNC_GENERATOR) != 0
    {
        return Err(Refusal::Generator);
    }
    if req.debug {
        return Err(Refusal::Debug);
    }
    // Both control forms are built (form T: the CALL car).
    match req.control {
        Control::Nested | Control::Threaded => Ok(()),
    }
}

/// The cell facts of the inline paths of T1 S6 head 2 (OBJECT_LAYOUT, VM_LAYOUT and FRAME in
/// `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HeapFacts {
    /// `FunctionInfo::consts`, the constant pool (`*const` Value).
    pub fi_consts: u32,
    /// The byte offset from fp of the current context (a Value).
    pub fp_context: i32,
    /// The byte offset in a cell of its kind id (1 byte).
    pub kind_off: u32,
    /// The kind id of a context.
    pub kind_context: u8,
    /// Context cell: the enclosing context (a Value).
    pub context_previous: u32,
    /// Context cell: the slot count (an int32 Value).
    pub context_length: u32,
    /// Context cell: slot 0.
    pub context_slots: u32,
    /// The kind id of an Array.
    pub kind_array: u8,
    /// Array cell: the length (an int32 Value, or a double Value that is below every int32).
    pub array_length: u32,
    /// Array cell: its elements cell, or undefined.
    pub array_elements: u32,
    /// The kind id of an elements cell of Values.
    pub kind_elements: u8,
    /// Elements cell (each kind): the capacity (an int32 Value).
    pub elements_capacity: u32,
    /// Elements cell (each kind): element 0.
    pub elements_data: u32,
    /// `Cx`: the global object.
    pub cx_global: u32,
    /// `Cx`: the current realm.
    pub cx_realm: u32,
    /// REALM cell: the lexical record.
    pub realm_lexical: u32,
    /// The handler kind of a property of the global object.
    pub global_handler: u32,
    /// The kind id of a plain object (first JS object kind, 16).
    pub kind_object: u8,
    /// The last JS object kind id (63; JS objects are `kind_object..=kind_object_last`).
    pub kind_object_last: u8,
    /// The kind id of an elements cell of raw f64.
    pub kind_elements_double: u8,
    /// The hole of raw f64 elements.
    pub double_hole: u64,
    /// The window floor of the keyed record: at or below it in `Cx::budget` a load hit of an
    /// Array records nothing.
    pub window_floor: u64,
    /// Shape cell: the `counts` word (an int32 Value whose bits `shape_elements_kind_shift..+4`
    /// hold the elements kind).
    pub shape_counts: u32,
    /// The bit shift of the elements kind inside `shape_counts` (28).
    pub shape_elements_kind_shift: u32,
    /// The kind id of a Symbol cell (8).
    pub kind_symbol: u8,
    /// The kind id of a BigInt cell (9).
    pub kind_bigint: u8,
    /// The kind id of a Function cell (17).
    pub kind_function: u8,
    /// The kind id of a BoundFunction cell (22).
    pub kind_bound_function: u8,
    /// The kind id of a callable Proxy cell (28).
    pub kind_proxy_callable: u8,
}

/// The facts of the inline number paths of T1 S6 head 2 (the Value encoding, and the hint bits of
/// FACT_SCHEMA in `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumberFacts {
    /// A double Value is the bits of the double plus this, and the int32 tag is its negation.
    pub double_offset: u64,
    /// The Value of NaN.
    pub nan: u64,
    /// The bit of the value half of a BinaryOp slot for 2 numbers that are not 2 int32.
    pub binary_hint: u32,
    /// The bit of the value half of a CompareOp slot for such a pair.
    pub compare_hint: u32,
    /// CompareOp slot: null or undefined on the 2 sides.
    pub nullish_hint: u32,
    /// CompareOp slot: an object on a side (with `nullish_hint`: null or undefined on the other).
    pub receiver_hint: u32,
    /// CompareOp slot: boolean operands.
    pub boolean_hint: u32,
    /// CompareOp slot: symbol operands.
    pub symbol_hint: u32,
    /// CompareOp slot: mixed or other operands.
    pub other_hint: u32,
    /// The bit of the value half of a BinaryOp slot for 2 int32 whose result is no int32.
    pub overflow_hint: u32,
}

/// The limit of a call site: the operand of `RtEntries::call_site` (VM_LAYOUT in `ep9_vm::layout`,
/// `CALL_SITE_*`): the argument count above bits that are set in every limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallSiteFacts {
    /// The first bit of the argument count.
    pub argc_shift: u32,
    /// The bits below it.
    pub low_bits: u32,
}

/// The site word of a direct construct, but for its Call slot ([`ConstructFacts`]): the operand of
/// `RtEntries::construct_frame` (VM_LAYOUT in `ep9_vm::layout`, `CALL_FRAME_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallFrameFacts {
    /// The first bit of the frame slot of the callee (an i16).
    pub callee: u32,
    /// The first bit of the argument count (8 bits).
    pub argc: u32,
    /// The first bit of the register count of the caller (16 bits).
    pub registers: u32,
    /// The result of `RtEntries::construct_frame` for a constructor that runs in T0.
    pub t0: u64,
}

/// The cell facts of the inline generator steps (OBJECT_LAYOUT in `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GeneratorFacts {
    /// The kind id of a GENERATOR cell (`layout::KIND_GENERATOR`).
    pub kind: u8,
    /// GENERATOR cell: the state field (`layout::GEN_STATE`, an int32 Value).
    pub state_off: u32,
    /// The int32 Value bits for `STATE_EXECUTING` (`Value::int32(layout::GEN_STATE_EXECUTING)`).
    pub executing: u64,
    /// GENERATOR cell: its mode (`layout::GEN_MODE`, an int32 Value).
    pub mode_off: u32,
    /// The int32 Value bits of the mode of an async function (`layout::GEN_MODE_ASYNC_FUNCTION`).
    pub async_function: u64,
    /// GENERATOR cell: its function (`layout::GEN_FUNCTION`).
    pub function_off: u32,
    /// GENERATOR cell: the context of the suspended frame (`layout::GEN_CONTEXT`).
    pub context_off: u32,
    /// GENERATOR cell: its REGS cell, or undefined (`layout::GEN_REGS`).
    pub regs_off: u32,
    /// GENERATOR cell: how it was resumed (`layout::GEN_RESUME_MODE`, an int32 Value while its frame runs).
    pub resume_mode_off: u32,
    /// GENERATOR cell: the promise of an async function (`layout::GEN_ASYNC`).
    pub async_off: u32,
    /// REGS cell: the input; the parameters and the registers come after it
    /// (`layout::ELEMENTS_DATA`).
    pub regs_data: u32,
}

/// The cell facts of an inline `LdaModuleVariable` (OBJECT_LAYOUT in `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModuleFacts {
    /// The kind id of a MODULE cell (`layout::KIND_MODULE`, 76).
    pub kind: u8,
    /// MODULE cell: its environment CONTEXT cell (`layout::MODULE_ENVIRONMENT`, 16).
    pub environment: u32,
    /// Module environment CONTEXT: the first module-cell box slot (`layout::MODULE_ENV_CELLS`, 3).
    pub env_cells: u32,
}

/// The facts of the shared routines (`templates/shared.rs`) that no other struct here has
/// (OBJECT_LAYOUT, IC_LAYOUT and FACT_SCHEMA in `ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SharedFacts {
    /// The sites of 1 kind (`templates/shared.rs`, `Own`) of a function that keep the second most
    /// common case in a cold block of their own. A tuning number, no layout fact.
    pub own_sites: u32,
    /// The kind id of a POLY_IC cell.
    pub kind_poly: u8,
    /// The handler kind of a load of a missing property. It and `ProtoFacts::proto_load` are the 2
    /// least kinds.
    pub missing: u32,
    /// The handler kind of a load whose holder is a prototype in dictionary mode.
    pub dictionary_holder: u32,
    /// The handler kind of the add of a field: `ProtoFacts::holder` is its target shape and
    /// `ProtoFacts::location` the new field.
    pub add: u32,
    /// Field store cell: the capacity (an int32 Value).
    pub slots_capacity: u32,
    /// Field store cell: field 0.
    pub slots_data: u32,
    /// Where the representation of the last field of a shape is.
    pub last_field: LastField,
    /// The representations that hold each class of value.
    pub reps: RepSets,
    /// The alignment of a cage: a shape cell is in the cage of its objects, at its ShapeId.
    pub shape_cage: u64,
    /// Shape cell: its flags (an int32 Value).
    pub shape_flags: u32,
    /// The bit of the flags for a frozen Array.
    pub frozen_bit: u32,
    /// The facts of `TestInstanceOf`.
    pub instance: InstanceFacts,
    /// The facts of a string in an equality test.
    pub string: StringFacts,
    /// The facts of the stub cache.
    pub stub: StubFacts,
}

/// The sets of field representations (`ep9_vm` `shape::rep`, 1 bit per number) that hold a value
/// of each class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RepSets {
    /// An int32.
    pub int32: u32,
    /// A double.
    pub number: u32,
    /// No number.
    pub heap: u32,
}

/// The facts of an inline `TestInstanceOf` (`ep9_vm::instance_ic`): the handler cell, and the
/// field of the function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceFacts {
    /// Handler cell: the validity cell.
    pub cell: u32,
    /// Handler cell: the shape of the function (weak).
    pub shape: u32,
    /// Handler cell: the field index of its `prototype` (an int32 Value).
    pub field: u32,
    /// Function cell: field 0.
    pub function_fields: u32,
    /// The first bit of the in-object capacity in the word `HeapFacts::shape_counts` of a shape.
    pub capacity_shift: u32,
    /// The bits of that capacity.
    pub capacity_bits: u32,
    /// Shape cell: the prototype of its objects.
    pub shape_proto: u32,
    /// The kind id of a proxy that is no function; the next one is
    /// `HeapFacts::kind_proxy_callable`.
    pub kind_proxy: u8,
}

/// The facts of 2 strings in an equality test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StringFacts {
    /// A cell: the 4-byte part of its header that has the flags.
    pub flags_word: u32,
    /// The bit of the atom flag in that word.
    pub atom_bit: u32,
    /// CompareOp slot: 2 atoms.
    pub atom_hint: u32,
    /// CompareOp slot: 2 strings that are not 2 atoms.
    pub string_hint: u32,
}

/// The facts of the stub cache (`ep9_vm::stub_cache`), which a routine reads for a megamorphic named
/// site and for a private name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StubFacts {
    /// `Cx`: the address of the entries of the loads.
    pub loads: u32,
    /// `Cx`: the address of the entries of the stores and defines.
    pub stores: u32,
    /// log2 of the entries at each of the 2 addresses.
    pub entries_log2: u32,
    /// log2 of the size of an entry.
    pub entry_log2: u32,
    /// The byte offset of the second entries from [`StubFacts::loads`].
    pub loads_victim: u32,
    /// The byte offset of the second entries from [`StubFacts::stores`].
    pub stores_victim: u32,
    /// log2 of the second entries at each of the 2 places.
    pub victim_log2: u32,
    /// The operation of a named load.
    pub load: u32,
    /// The operation of `SetNamedProperty`.
    pub store: u32,
    /// The operation of `DefineNamedOwnProperty`.
    pub define: u32,
    /// The operation of a load of a private name, or of an own public symbol.
    pub symbol_load: u32,
    /// The operation of a load of an own property with an atom key.
    pub name_load: u32,
    /// The operation of a store to a private name.
    pub symbol_store: u32,
    /// The operation of the add of a private name.
    pub symbol_define: u32,
    /// The low half of the value word of a megamorphic named site.
    pub mega: u32,
    /// Keyed slot, value word: the bit of a symbol key.
    pub symbol_bit: u32,
    /// Keyed slot, value word: the bit of a string key that is no array index.
    pub name_bit: u32,
    /// Keyed slot, value word: the bit of a receiver that is an object but no Array.
    pub object_bit: u32,
    /// The flags operand of a `DefineKeyedOwnProperty` that adds a private name.
    pub private_flags: u8,
}

impl StubFacts {
    /// The entries of the loads for the operation `op`.
    pub(crate) const fn load_case(&self, op: u32) -> StubCase {
        self.case(self.loads, self.loads_victim, op)
    }

    /// The entries of the stores and defines for the operation `op`.
    pub(crate) const fn store_case(&self, op: u32) -> StubCase {
        self.case(self.stores, self.stores_victim, op)
    }

    const fn case(&self, table: u32, victim: u32, op: u32) -> StubCase {
        StubCase {
            table,
            entries_log2: self.entries_log2,
            entry_log2: self.entry_log2,
            op,
            victim,
            victim_log2: self.victim_log2,
        }
    }
}

/// What `RtEntries::access_push` and `RtEntries::access_frame` give for a pushed frame
/// (`ep9_vm::layout::ACCESS_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccessFacts {
    /// `Cx.out_acc` for a pushed frame.
    pub pushed: u64,
    /// The result of `RtEntries::access_frame` for a pushed frame of form T code (`Cx.out_pc` is the
    /// start of the code).
    pub entered: u64,
    /// The slots between the registers of the caller and that frame: the first one is for the text,
    /// the last one holds the value of a store.
    pub slots: u32,
    /// The runtime id of `RunClassFieldsInitializer`.
    pub initializer: u32,
    /// The frame slot of the bytecode offset (an int32 Value).
    pub offset_slot: i32,
}

/// The facts of `RtEntries::construct_frame` (`ep9_vm::layout::CONSTRUCT_FRAME_*`), whose operand is the
/// site word of [`CallFrameFacts`] with the Call slot of the site, and of the
/// opcodes around a `super(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConstructFacts {
    /// The first bit of the Call slot in the site word (16 bits).
    pub slot: u32,
    /// The slots from the registers of the caller to the `fp` of the construct stub frame.
    pub stub: u32,
    /// The kind id of a FUNCTION cell.
    pub kind_function: u8,
}

/// The facts of the steps by opcode and of the paths that take their place (`ep9_vm::layout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StepFacts {
    /// 29, `steps`: the RuntimeTable entry with the address of the 256 steps by the first byte of an
    /// instruction (VM_LAYOUT, `layout::RT_STEPS`).
    pub table: u32,
    /// The `Cx` word with the address of the root table (`layout::CX_ROOTS`).
    pub roots: u32,
    /// The `Cx` word with the address of the pending message (`layout::CX_PENDING_MESSAGE`).
    pub message: u32,
    /// Root table: the 256 strings of 1 Latin-1 character, or undefined (`layout::ROOTS_CHARS`).
    pub chars: u32,
    /// Root table: the result of `typeof` by the bit number of a type in the value half of a TypeOf slot
    /// (`layout::ROOTS_TYPEOF`).
    pub type_names: [u32; 12],
    /// The bit of an index key, and of a string receiver, in the value half of a keyed slot.
    pub index_bit: u32,
    /// See `index_bit`.
    pub string_bit: u32,
    /// CONS string cell: its 2 parts.
    pub cons_parts: [u32; 2],
    /// SEQ string cell: the first code unit.
    pub string_data: u32,
    /// The kind id of a validity cell.
    pub kind_validity: u8,
    /// The kind id of a shape.
    pub kind_shape: u8,
    /// The bit in the value half of a ForIn slot that each `ForInPrepare` records.
    pub for_in_bit: u32,
    /// The elements kind of an Array with a Value at each index below its length.
    pub packed: u32,
    /// Elements cell: the first key of a key array (`layout::ELEMENTS_DATA`).
    pub keys_data: u32,
    /// The bits of an Array receiver and of a hole in the value half of a keyed slot.
    pub array_bit: u32,
    /// See `array_bit`.
    pub hole_bit: u32,
    /// The bit of an index at or past the length of an Array there.
    pub past_bit: u32,
    /// The bit of the elements kind 0 there; the other kinds are above it.
    pub kinds_shift: u32,
    /// The bit of the flags word of a shape that an extensible object has.
    pub extensible_bit: u32,
    /// The byte of a cell header with the flag of a prototype of another object, and its bit.
    pub prototype: (u32, u32),
    /// Root table: the FUSE cell of the realm.
    pub fuses: u32,
    /// FUSE cell: the word that has the value `intact` while no prototype has an index key.
    pub no_elements: u32,
    /// See `no_elements`.
    pub intact: u32,
    /// Root table: the %Array.prototype% of the realm.
    pub array_prototype: u32,
    /// FUSE cell: the low byte of the word that has the value `intact` while the initial %Array.prototype% and
    /// %Object.prototype% have no index key.
    pub no_elements_initial: u32,
}
