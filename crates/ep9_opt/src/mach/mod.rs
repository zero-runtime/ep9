//! The machine layer: one trait over any register, and two forms of it. `lower` is written once on
//! top of [`Mach`]; no other file knows an instruction.
//!
//! ```text
//!  lower ──> trait Mach ──┬── a64.rs ──┬──> ep9_masm::enc (the forms that exist)
//!            (this file)  └── x64.rs ──┼──> enc_a64.rs, enc_x64.rs (the forms that it lacks)
//!                                      └──> ep9_masm::Assembler (labels, relocations) ──> CodeDesc
//!  regalloc ──> Machine { gp, fp, needs(op) }     the registers as data; no Mach there
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | M1 | No method has a default body: a CPU with no form for one does not build |
//! | M2 | No flag lives between two methods. A compare that branches or gives a boolean is one method |
//! | M3 | A method may use the scratch registers of its CPU, and changes no register that it does not name. `dst` may be equal to any input. A value never lives in a scratch register between two methods |
//! | M4 | An int32 or a boolean input has junk in its high half; a method that needs 64 bits extends it. A method that gives an int32 may leave junk there |
//! | M5 | `leave: Label` is the exit stub of the guard. The method may change `dst` and the temps before it jumps there: the allocator keeps each value of the frame state out of them (rule K6 of `regalloc`). It changes no other register |
//! | M6 | A method gives [`MachError`] for an operand that has no encoding. `lower` makes it `Refusal::Emit` |
//! | M7 | The seam methods are byte-equal twins of the ops of `ep9_baseline` with the same names. A test in `ep9_tier` compares the bytes |

pub mod a64;
pub mod enc_a64;
pub mod enc_x64;
pub mod x64;

use ep9_masm::{Arch, Assembler, CodeDesc, EmitError, Label};

use crate::ir::{Cond, FloatFn, FloatOp, Int32Op, Op, Repr, ViewType};
use crate::product::UnwindRow;

/// A general register, by its number in the instruction set. The number is also its word in the dump
/// of an exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Gp(pub u8);

/// A double register, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fp(pub u8);

/// Where the result of an op must go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Out {
    /// Any register of its class.
    Any,
    /// This register.
    Fixed(Gp),
}

/// What an op needs of the allocator, next to a register for each input and for the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needs {
    /// General registers for the time of the op. They differ from every input, from the result and
    /// from every register of the frame state.
    pub gp_temps: u8,
    /// Double registers for the time of the op, by the same rule.
    pub fp_temps: u8,
    /// Input `.0` must be in this register.
    pub fixed: Option<(u8, Gp)>,
    /// Registers that the op changes. No live value and no value of the frame state is in one; a fixed
    /// input may be.
    pub clobbers: &'static [Gp],
    /// Where the result is.
    pub out: Out,
}

impl Needs {
    /// A register for each input and for the result, and nothing else.
    pub const NONE: Needs = Needs {
        gp_temps: 0,
        fp_temps: 0,
        fixed: None,
        clobbers: &[],
        out: Out::Any,
    };
}

/// The registers of a CPU, as data.
#[derive(Debug)]
pub struct Machine {
    /// The general registers that a value may be in. All are caller-saved.
    pub gp: &'static [Gp],
    /// The double registers that a value may be in. All are caller-saved. The place in this list is
    /// the word of the double dump.
    pub fp: &'static [Fp],
    /// A compare of a register with a word of the memory takes a general register ([`Mach::br_index_at`]).
    pub loads_bound: bool,
    /// The accumulator at the seams and the result of a table call.
    pub acc: Gp,
    /// The two registers that T1 has for the bytecode address and the frame of a leave (its `T0` and
    /// `T1`). Allocatable, and free at each seam.
    pub seam: [Gp; 2],
    /// The register that has the FunctionInfo of the frame at the direct entry (`T2` of T1).
    pub info: Gp,
    /// The register that has it at a site, where a call comes back.
    pub back: Gp,
    /// The VM frame pointer. Never allocated; only the return to a site writes it; a compare may read it.
    pub vm_fp: Gp,
    /// A direct call: the function, the new frame, its FunctionInfo, a free one, the entry of the code.
    pub call: [Gp; 5],
    /// The byte offset of spill slot 0 from the double dump of an exit.
    pub spill_bias: u32,
    /// What an op needs.
    pub needs: fn(&Op) -> Needs,
}

impl Machine {
    /// The word of a double register in the double dump.
    pub fn dump_word(&self, r: Fp) -> Option<u32> {
        self.fp.iter().position(|&f| f == r).map(|i| i as u32)
    }
}

/// The registers of `arch`.
pub fn machine(arch: Arch) -> &'static Machine {
    match arch {
        Arch::A64 => &a64::MACHINE,
        Arch::X64 => &x64::MACHINE,
    }
}

/// The accumulator at a site.
#[derive(Clone, Copy, Debug)]
pub enum This {
    /// The receiver of a call.
    At(i32),
    /// These bits: `undefined`.
    Bits(u64),
    /// The new.target of a construct, and the word index of its slot in the vector.
    New(Gp, u32),
}

/// The operands of [`Mach::site_call`], as byte offsets from the VM frame pointer.
#[derive(Clone, Copy, Debug)]
pub struct Site<'a> {
    /// The place of the frame of a callee with no missing argument.
    pub place: i32,
    /// The distance from that frame to its argument 0. The next ones are below it.
    pub first: i32,
    /// The function.
    pub callee: i32,
    /// What the accumulator gets.
    pub this: This,
    /// The arguments.
    pub args: &'a [i32],
    /// The limit operand: the argument count and the bits below it; of a construct the argument count.
    pub limit: u32,
    /// The bytecode offset of the call.
    pub off: u32,
    /// The code reads the data register, which gets the word at this offset of the FunctionInfo.
    pub vector: Option<u32>,
}

/// Why a method gave no code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachError {
    /// An operand does not fit its encoding.
    Range,
    /// The stream refused the bytes, a label or a relocation.
    Stream,
}

impl From<EmitError> for MachError {
    fn from(_: EmitError) -> MachError {
        MachError::Stream
    }
}

impl From<enc_a64::Range> for MachError {
    fn from(_: enc_a64::Range) -> MachError {
        MachError::Range
    }
}

impl From<enc_x64::Range> for MachError {
    fn from(_: enc_x64::Range) -> MachError {
        MachError::Range
    }
}

impl From<MachError> for crate::Refusal {
    fn from(_: MachError) -> crate::Refusal {
        crate::Refusal::Emit
    }
}

/// Vectorized elementwise `f64` loop shape for `dst[i] = ...`, `i = iv .. end`.
#[derive(Clone, Copy, Debug)]
pub enum SimdF64 {
    /// `dst[i] = dst[i] * scale + src[i]` (or `-` when `sub`; reversed when `sub && !dst_first`).
    MulDstAddSrc {
        dst: Gp,
        src: Gp,
        scale: Fp,
        sub: bool,
        dst_first: bool,
    },
    /// `dst[i] = dst[i] + src[i] * scale` (or `-` when `sub`; reversed when `sub && !dst_first`).
    AddDstMulSrc {
        dst: Gp,
        src: Gp,
        scale: Fp,
        sub: bool,
        dst_first: bool,
    },
    /// `dst[i] = a[i] (op) b[i]` (`op` in `Add | Sub | Mul`).
    Binary { dst: Gp, a: Gp, b: Gp, op: FloatOp },
    /// `dst[i] = src[i] (op) scale` (`op` in `Add | Sub | Mul`, reversed when `Sub && !src_first`).
    Scale {
        dst: Gp,
        src: Gp,
        scale: Fp,
        op: FloatOp,
        src_first: bool,
    },
}

/// Vectorized `Uint8Array` reduction kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum U8Reduce {
    /// `acc ^= data[i]` (`acc` is `Bits::Gp`).
    Xor,
    /// `acc += data[i]` (`acc` is `Bits::Gp` Int32 or `Bits::Fp` Float64).
    /// When `checked` is true on `Bits::Gp`, guard `acc <= i32::MAX - 4096 * 255` before vectorizing.
    Sum { checked: bool },
}

/// Place of a value read by a cold chunk-budget exit stub (preserves all allocatable registers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitLoc {
    /// A general register.
    Reg(Gp),
    /// Native spill slot `k`.
    Spill(u32),
    /// Frame slot byte offset from `vm_fp` (low 32 bits are the int32 payload of a Value).
    Frame(i32),
}

/// The result of a method.
pub type MachResult<T = ()> = Result<T, MachError>;

/// An int32 in a register, as the index of an element. It is not negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Index {
    /// The register.
    pub reg: Gp,
    /// The high half of the register is 0 (`lower/clean.rs`): x86-64 takes it as it is.
    pub clean: bool,
}

/// A memory place. All offsets are in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// `[r + disp]`.
    At(Gp, i32),
    /// `[base + 8 * index + disp]`: the index is an int32 that is not negative (rule M4).
    Item {
        /// The address.
        base: Gp,
        /// The int32 index.
        index: Index,
        /// The offset.
        disp: i32,
    },
    /// A word of the isolate.
    Cx(u32),
    /// A slot of the VM frame.
    Frame(i32),
    /// Native spill slot `k`: `[sp + 8 k]` in the body.
    Spill(u32),
}

/// The second input of an int32 operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Src {
    /// A register.
    Reg(Gp),
    /// A constant.
    Imm(i32),
}

/// The second input of a 64-bit compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Src64 {
    /// A register.
    Reg(Gp),
    /// A constant.
    Imm(u64),
}

/// The 4th argument of a table call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RtArg {
    /// None: the entry has 3 parameters.
    None,
    /// A register.
    Reg(Gp),
    /// A number.
    Imm(u64),
    /// Two registers, the second one as the 5th argument.
    Pair(Gp, Gp),
    /// The bits of a double, and those of another one as the 5th argument.
    Doubles(Fp, Option<Fp>),
}

/// The machine form of a value, for the methods that box and unbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bits {
    /// In a general register.
    Gp(Gp),
    /// In a double register.
    Fp(Fp),
    /// In memory, 8 bytes.
    At(Place),
}

/// The Value bits that the check and box methods have in them (`ValueBits` of the request).
pub use crate::request::ValueBits;

/// The byte of the T0 handler that goes back into form T code: the first byte of [`Mach::marker`].
pub const RESUME: u8 = 0xFB;

/// The 16-bit parts of `v`, the lowest first.
fn halves(v: u64) -> [u16; 4] {
    [0, 16, 32, 48].map(|s| (v >> s) as u16)
}

/// The bytes of the spill area: a multiple of 16.
const fn area(slots: u32) -> u32 {
    8 * (slots + slots % 2)
}

/// The Value of `false`, when that of `true` is the next number: a boolean is then `Value - base`.
fn bool_base(v: &ValueBits) -> MachResult<u32> {
    match u32::try_from(v.false_) {
        Ok(low) if low <= 0xfff && v.true_ == v.false_ + 1 => Ok(low),
        _ => Err(MachError::Range),
    }
}

/// Where the room for new cells is ([`Mach::alloc_cell`]).
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// The offset of the heap word in the isolate.
    pub heap: u32,
    /// From there, the address of the next cell.
    pub cursor: u32,
    /// From there, the end of the room.
    pub limit: u32,
    /// The binary logarithm of the size of a page.
    pub page: u32,
    /// The offset in a page of the bits of its cells.
    pub bits: u32,
    /// The bytes of the new cell.
    pub size: u32,
}

/// The operations that `lower` needs. Every method emits at the end of the stream.
///
/// | Group | Methods |
/// |---|---|
/// | stream | `new` `asm` `finish` `offset` `new_label` `bind` `jmp` `brk` |
/// | moves | `mov` `fmov` `swap` `fswap` `imm64` `imm32` `fimm` `bits_to_f64` `f64_to_bits` |
/// | memory | `load64` `store64` `load32` `load8` `load_unit` `fload` `fstore` `store_imm` `store32_imm` `store32` `copy` `load_ic` `untag_native` `load_data` `heap_const` |
/// | int32 | `int32` `clz32` |
/// | double | `float64` `fneg` `float_fn` `int32_to_f64` `truncate_f64` `f64_to_int32` |
/// | typed arrays | `uint32_to_f64` `clamp_to_uint8` `view_load` `view_store` `view_store_nan` |
/// | checks | `check_int32` `check_number` `check_bool` `check_cell` `truncate_number` |
/// | compare | `br_int32` `set_int32` `br_f64` `br_nan` `set_f64` `br_eq64` `set_eq64` `br_bool` `not_bool` `set_truthy_f64` `br_is_int32` `br_index` `br_byte` `br_byte_above` `br_not_in_mask` `br_none32` `br_number` |
/// | box | `box_int32` `box_f64` `box_bool` `store_boxed` `load_unboxed` |
/// | address | `add_imm` `shape` `field32` |
/// | table | `call_rt` `budget_dec` `count_down` `barrier` |
/// | seams | `enter_record` `leave_record` `enter_record_t` `leave_t` `native_stack_check` `pad` `pad_jc` `marker` `direct_entry_off` `fill` `to_site` `spill_alloc` `spill_free` |
/// | exits | `exit_stub` `dump` `deopt_call` |
pub trait Mach {
    // ---- the stream ----

    /// An empty stream for this CPU.
    fn new(values: ValueBits) -> Self
    where
        Self: Sized;
    /// The stream, for a relocation that no method has.
    fn asm(&mut self) -> &mut Assembler;
    /// The code.
    fn finish(self) -> MachResult<CodeDesc>
    where
        Self: Sized;
    /// The text offset of the next instruction.
    fn offset(&self) -> u32;
    /// A label with no place yet.
    fn new_label(&mut self) -> Label;
    /// The place of `l` is here.
    fn bind(&mut self, l: Label) -> MachResult;
    /// A jump.
    fn jmp(&mut self, l: Label) -> MachResult;
    /// A trap: code that must not run.
    fn brk(&mut self) -> MachResult;

    // ---- moves ----

    /// `dst = src`, 64 bits.
    fn mov(&mut self, dst: Gp, src: Gp) -> MachResult;
    /// `dst = src`, a double.
    fn fmov(&mut self, dst: Fp, src: Fp) -> MachResult;
    /// The two registers change places.
    fn swap(&mut self, a: Gp, b: Gp) -> MachResult;
    /// The two double registers change places.
    fn fswap(&mut self, a: Fp, b: Fp) -> MachResult;
    /// `dst = v`, 64 bits.
    fn imm64(&mut self, dst: Gp, v: u64) -> MachResult;
    /// The low half of `dst` = `v`.
    fn imm32(&mut self, dst: Gp, v: i32) -> MachResult;
    /// `dst` = the double with these bits.
    fn fimm(&mut self, dst: Fp, bits: u64) -> MachResult;
    /// `dst` = the double with the bits of `src`.
    fn bits_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult;
    /// `dst` = the bits of `src`.
    fn f64_to_bits(&mut self, dst: Gp, src: Fp) -> MachResult;

    // ---- memory ----

    /// `dst = [p]`, 64 bits.
    fn load64(&mut self, dst: Gp, p: Place) -> MachResult;
    /// `[p] = src`, 64 bits.
    fn store64(&mut self, src: Gp, p: Place) -> MachResult;
    /// `dst = [p]`, 32 bits; the high half gets 0.
    fn load32(&mut self, dst: Gp, p: Place) -> MachResult;
    /// `dst = [p]`, 1 byte; the rest gets 0.
    fn load8(&mut self, dst: Gp, p: Place) -> MachResult;
    /// `dst` = the unit of 1 byte, or of 2 if `wide`, with the int32 number `index` (not negative) from `p` on; the
    /// rest gets 0. `p` is a [`Place::At`].
    fn load_unit(&mut self, dst: Gp, p: Place, index: Gp, wide: bool) -> MachResult;
    /// `dst = [p]`, a double.
    fn fload(&mut self, dst: Fp, p: Place) -> MachResult;
    /// `[p] = src`, a double.
    fn fstore(&mut self, src: Fp, p: Place) -> MachResult;
    /// `[p] = v`, 64 bits.
    fn store_imm(&mut self, v: u64, p: Place) -> MachResult;
    /// `[p] = v`, 32 bits. `p` is no [`Place::Item`].
    fn store32_imm(&mut self, v: u32, p: Place) -> MachResult;
    /// `[p] = src`, the low 32 bits. `p` is no [`Place::Item`].
    fn store32(&mut self, src: Gp, p: Place) -> MachResult;
    /// `dst` = the address of the live cell `index`: 8 bytes in the text with a `HeapConst` relocation.
    /// aarch64 puts them below the code ([`Mach::finish`]).
    fn heap_const(&mut self, dst: Gp, index: u32) -> MachResult;
    /// `[to] = [from]`, 64 bits. Neither is a [`Place::Item`].
    fn copy(&mut self, to: Place, from: Place) -> MachResult;
    /// `dst` = the feedback word `word`, through the data register: a load with an `IcCell`
    /// relocation. There is no store through the data register.
    fn load_ic(&mut self, dst: Gp, word: u32) -> MachResult;
    /// The budget gets the unit back that [`Mach::budget_dec`] took.
    fn budget_inc(&mut self, budget: u32) -> MachResult;
    /// To `to` if the address `a` is above the one at `p`.
    fn br_above(&mut self, a: Gp, p: Place, to: Label) -> MachResult;
    /// A call of form T whose frame is written but for its native words ([`Mach::direct_way`]): the accumulator is
    /// `undefined`, `place` and `entry` are the registers of [`Machine::call`]. Then the marker, as in
    /// [`Mach::site_call`].
    fn direct_call(&mut self, off: u32, vector: Option<u32>, way: Label) -> MachResult;
    /// The shared end of the direct calls of a text: the caller's frame and the return address as native words of
    /// the new frame, whose bits are moved by `native`; then the jump to the entry of a call, `direct` bytes behind
    /// the entry of the code.
    fn direct_way(&mut self, native: u64, words: [i32; 2], direct: u32) -> MachResult;
    /// `r` = the address in the native word `r`: the twin of `Ops::untag_native`, and the one place
    /// that decodes one. Only for a word of the VM frame, with the offset that the caller fed in (see
    /// [`Part::NativeFeed`](crate::Part::NativeFeed)).
    fn untag_native(&mut self, r: Gp, offset: u64) -> MachResult;
    /// The data register = `[p]`: the FEEDBACK cell of the function, in the prologue.
    fn load_data(&mut self, p: Place) -> MachResult;

    // ---- int32 ----

    /// `dst = a op b` with the meaning of [`Int32Op::eval`]: to `leave` where that gives `None`.
    /// `leave` is `None` if and only if the op is proven. x86-64: the registers of [`Needs`].
    fn int32(&mut self, op: Int32Op, dst: Gp, a: Gp, b: Src, leave: Option<Label>) -> MachResult;
    /// `dst` = the low half of the product `a b`. To `wide` if it is no int32, and to the first label of `zero`
    /// if it is 0. The second label is the way back from there: [`Mach::br_negative`] on `a` and `b` can run in
    /// between, and no other code.
    fn mul_zero(
        &mut self,
        dst: Gp,
        a: Gp,
        b: Gp,
        wide: Option<Label>,
        zero: (Label, Label),
    ) -> MachResult;
    /// To `to` if one of the int32 `a` and `b` is negative, for the cold part of [`Mach::mul_zero`].
    fn br_negative(&mut self, a: Gp, b: Gp, to: Label) -> MachResult;
    /// `dst` = the zeros above the highest bit of the int32 `a` that is set; 32 for 0.
    fn clz32(&mut self, dst: Gp, a: Gp) -> MachResult;

    // ---- double ----

    /// `dst = a op b` with the meaning of [`FloatOp::eval`]: one IEEE operation, never a fused one.
    fn float64(&mut self, op: FloatOp, dst: Fp, a: Fp, b: Fp) -> MachResult;
    /// `dst` = `a` with the other sign, also for 0 and NaN.
    fn fneg(&mut self, dst: Fp, a: Fp) -> MachResult;
    /// `dst` = the function `f` of `a`, with the meaning of [`FloatFn::eval`]. No call (H36).
    fn float_fn(&mut self, f: FloatFn, dst: Fp, a: Fp) -> MachResult;
    /// `dst` = the double of the int32 `src`.
    fn int32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult;
    /// `dst` = ToInt32 of `src`. To `leave` for a NaN, an infinity, and an integer part that is not
    /// above -2^63 and below 2^63.
    fn truncate_f64(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult;
    /// `dst` = the int32 that is `src`. To `leave` for a fraction, for -0, for a NaN and out of the range.
    fn f64_to_int32(&mut self, dst: Gp, src: Fp, leave: Label) -> MachResult;

    // ---- typed arrays ----

    /// `dst` = the double of the uint32 in the low half of `src`.
    fn uint32_to_f64(&mut self, dst: Fp, src: Gp) -> MachResult;
    /// `dst` = [`clamp_to_uint8`](crate::ir::clamp_to_uint8) of `src`.
    fn clamp_to_uint8(&mut self, dst: Gp, src: Fp) -> MachResult;
    /// A test: a trap if the high half of a clean index is not 0. Nothing for a CPU that does not care.
    fn prove_clean(&mut self, index: Index) -> MachResult;
    /// `to` = element `index` of type `ty` at the address `data`, in the form [`ViewType::repr`]: `to` is a
    /// register of that form. The index is an int32 that is not negative (rule M4).
    fn view_load(&mut self, ty: ViewType, to: Bits, data: Gp, index: Index) -> MachResult;
    /// That element = `from`: the low bits of an int32, or a double that is no NaN.
    fn view_store(&mut self, ty: ViewType, from: Bits, data: Gp, index: Index) -> MachResult;
    /// That element = the one NaN of [`ViewType::bits_of`].
    fn view_store_nan(&mut self, ty: ViewType, data: Gp, index: Index) -> MachResult;
    /// `dst = data + ((base as i64) << shift)` for a typed array slice (`shift` in 0..=3).
    fn view_slice(&mut self, dst: Gp, data: Gp, base: Gp, shift: u8) -> MachResult;
    /// `dst = ((1u64 << 62) + (u as u64) - 1) / (u as u64)` for proven `u >= 1`.
    fn div_magic(&mut self, dst: Gp, u: Gp) -> MachResult;
    /// `dst = j % u` for proven `j >= 0`, `u >= 1`, `m = div_magic(u)`.
    fn mod_magic(&mut self, dst: Gp, j: Gp, u: Gp, m: Gp) -> MachResult;

    // ---- checks ----

    /// `dst` = the int32 of the Value `src`; to `leave` if it is none.
    fn check_int32(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult;
    /// `dst` = the number of the Value `src`; to `leave` if it is none.
    fn check_number(&mut self, dst: Fp, src: Gp, leave: Label) -> MachResult;
    /// `dst` = 1 or 0 for the Value `true` or `false`; to `leave` for another one.
    fn check_bool(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult;
    /// To `leave` if the Value `src` is no cell.
    fn check_cell(&mut self, src: Gp, leave: Label) -> MachResult;
    /// `dst` = ToInt32 of the number of the Value `src`: to `leave` if it is none, and where
    /// [`Mach::truncate_f64`] leaves.
    fn truncate_number(&mut self, dst: Gp, src: Gp, leave: Label) -> MachResult;

    // ---- compare ----

    /// To `yes` if `a cond b` on int32.
    fn br_int32(&mut self, cond: Cond, a: Gp, b: Src, yes: Label) -> MachResult;
    /// `dst` = 1 if `a cond b` on int32, else 0.
    fn set_int32(&mut self, dst: Gp, cond: Cond, a: Gp, b: Src) -> MachResult;
    /// To `to` if (`a cond b` on doubles) is `when`. With a NaN the condition is false, but
    /// [`Cond::Ne`] is true. So `when == false` is not the same as the opposite condition.
    fn br_f64(&mut self, cond: Cond, a: Fp, b: Fp, when: bool, to: Label) -> MachResult;
    /// To `to` if `a` is a NaN.
    fn br_nan(&mut self, a: Fp, to: Label) -> MachResult;
    /// `dst` = 1 if `a cond b` on doubles, else 0.
    fn set_f64(&mut self, dst: Gp, cond: Cond, a: Fp, b: Fp) -> MachResult;
    /// To `to` if (`a` and `b` have the same 64 bits) is `when`.
    fn br_eq64(&mut self, a: Gp, b: Src64, when: bool, to: Label) -> MachResult;
    /// `dst` = 1 if `a` and `b` have the same 64 bits, else 0.
    fn set_eq64(&mut self, dst: Gp, a: Gp, b: Src64) -> MachResult;
    /// To `to` if the boolean `a` is `when`.
    fn br_bool(&mut self, a: Gp, when: bool, to: Label) -> MachResult;
    /// `dst` = the other boolean.
    fn not_bool(&mut self, dst: Gp, a: Gp) -> MachResult;
    /// `dst` = 1 if ToBoolean of `a` is true: not 0, not -0 and not a NaN.
    fn set_truthy_f64(&mut self, dst: Gp, a: Fp) -> MachResult;
    /// To `to` if (the Value `v` is an int32) is `when`.
    fn br_is_int32(&mut self, v: Gp, when: bool, to: Label) -> MachResult;
    /// To `out` if the int32 `index` is negative or not below the 32 bits of `limit`: one unsigned
    /// compare.
    fn br_index(&mut self, index: Gp, limit: Gp, out: Label) -> MachResult;
    /// The same with the limit at `limit`. It may change `temp`.
    fn br_index_at(&mut self, index: Gp, limit: Place, temp: Gp, out: Label) -> MachResult {
        self.load32(temp, limit)?;
        self.br_index(index, temp, out)
    }
    /// To `to` if (the byte at `p` is `v`) is `when`.
    fn br_byte(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult;
    /// To `to` if (the byte at `p` is above `v`, both unsigned) is `when`.
    fn br_byte_above(&mut self, p: Place, v: u8, when: bool, to: Label) -> MachResult;
    /// To `out` if the 32 bits at `p` are none of `any`, which has at least one number. `p` is no
    /// [`Place::Item`].
    fn br_none32(&mut self, p: Place, any: &[u32], out: Label) -> MachResult;
    /// The same with the low 32 bits of the feedback words `any` ([`Mach::load_ic`]).
    fn br_none_ic(&mut self, p: Place, any: &[u32], out: Label) -> MachResult;
    /// To `to` if (the Value `v` is a number) is `when`.
    fn br_number(&mut self, v: Gp, when: bool, to: Label) -> MachResult;
    /// To `out` if bit `n` of `mask` is 0. `n` is a register with a number below 32.
    fn br_not_in_mask(&mut self, n: Gp, mask: u32, out: Label) -> MachResult;

    // ---- box ----

    /// `dst` = the Value of the int32 `src`.
    fn box_int32(&mut self, dst: Gp, src: Gp) -> MachResult;
    /// `dst` = the Value of the double `src`: [`ValueBits::number`].
    fn box_f64(&mut self, dst: Gp, src: Fp) -> MachResult;
    /// `dst` = the Value of the boolean `src`.
    fn box_bool(&mut self, dst: Gp, src: Gp) -> MachResult;
    /// `[to]` = the Value of what is at `from` in the form `form`, with the scratch registers only: the
    /// store of a sync. `to` is no [`Place::Item`].
    fn store_boxed(&mut self, form: Repr, from: Bits, to: Place) -> MachResult;
    /// `to` = the form `form` of the Value at `from`, with no check: the load from a home (rule K2 of
    /// `regalloc`). A double may find an int32 Value there. `from` is no [`Place::Item`].
    fn load_unboxed(&mut self, form: Repr, to: Bits, from: Place) -> MachResult;

    // ---- address ----

    /// `dst` = the address of `room.size` bytes that no cell has, with the bit of a cell that starts there; to
    /// `slow` if there is no such room, and then `dst` is as before. It writes nothing into the bytes.
    fn alloc_cell(&mut self, room: &Room, dst: Gp, temps: (Gp, Gp), slow: Label) -> MachResult;
    /// `r += by`, 64 bits.
    fn add_signed(&mut self, r: Gp, by: i32) -> MachResult;
    /// `r += imm`, 64 bits.
    fn add_imm(&mut self, r: Gp, imm: u32) -> MachResult;
    /// `dst` = the address of the shape of `cell`: its cage, with the ShapeId at `id` as the low bits.
    /// The cage is `cell & -align`.
    fn shape(&mut self, dst: Gp, cell: Gp, id: u32, align: u64) -> MachResult;
    /// `dst = a >> n & (2^bits - 1)` on the low half of `a`: a field of a shape word.
    fn field32(&mut self, dst: Gp, a: Gp, shift: u32, bits: u32) -> MachResult;

    // ---- the runtime table ----

    /// `acc = rt[entry](cx, fp, off, arg)`: a call through the copy of the table in the isolate, with
    /// a `Runtime` relocation. It gives the text offset of the return address. Every allocatable
    /// register is dead after it, but the result. `arg` may be any allocatable register.
    fn call_rt(&mut self, entry: u32, off: u32, arg: RtArg) -> MachResult<u32>;
    /// Takes 1 from the budget at `budget` in the isolate; to `poll` when it is 0 or less.
    fn budget_dec(&mut self, budget: u32, poll: Label) -> MachResult;
    /// `dst = src - 1` in 64 bits; to `poll` when it is 0 or less.
    fn count_down(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult;
    /// `dst = i + min(limit - i, max(budget, 1), 4096)` (32-bit clean result). `temp` is a free GP on x64.
    fn chunk_end(&mut self, dst: Gp, i: Gp, limit: Gp, budget: Gp, temp: Option<Gp>) -> MachResult;
    /// `dst = budget - ((end as i64) - (i as i64))`. `temp` is a free GP on x64.
    fn chunk_budget(&mut self, dst: Gp, i: Gp, end: Gp, budget: Gp, temp: Option<Gp>)
    -> MachResult;
    /// `dst = src`; to `poll` if `dst <= 0` (64 bits, signed).
    fn chunk_poll(&mut self, dst: Gp, src: Gp, poll: Label) -> MachResult;
    /// `dst = budget + (i as i64)`.
    fn chunk_base(&mut self, dst: Gp, i: Gp, budget: Gp) -> MachResult;
    /// `[Cx + budget] = base - (i as i64)`. `temp` is a free GP on x64.
    fn chunk_store(&mut self, base: Gp, i: Gp, budget: u32, temp: Option<Gp>) -> MachResult;
    /// `[Cx + budget] = base - (i as i64)` in a cold exit stub without clobbering any allocatable register.
    fn exit_chunk_store(&mut self, base: ExitLoc, iv: ExitLoc, budget: u32) -> MachResult;
    /// 4-wide (`2 x f64x2`) elementwise SIMD pre-loop before scalar tail `scalar`.
    fn simd_f64(
        &mut self,
        plan: SimdF64,
        iv: Gp,
        end: Gp,
        free_gp: &[Gp],
        free_fp: &[Fp],
        scalar: Label,
    ) -> MachResult;
    /// 16-wide (`u8x16`) byte reduction pre-loop before scalar tail `scalar`.
    #[allow(clippy::too_many_arguments)]
    fn simd_u8_reduce(
        &mut self,
        kind: U8Reduce,
        data: Gp,
        iv: Gp,
        end: Gp,
        acc: Bits,
        free_gp: &[Gp],
        free_fp: &[Fp],
        scalar: Label,
    ) -> MachResult;
    /// Safe-Int53 4x-unrolled `acc += iv` (or `acc -= iv`) pre-loop before scalar tail `scalar`.
    fn int53_iv_sum(
        &mut self,
        iv: Gp,
        end: Gp,
        acc: Fp,
        sub: bool,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult;
    /// Safe-Int53 cyclic `acc += iv % u` pre-loop before scalar tail `scalar`.
    fn int53_mod_sum(
        &mut self,
        iv: Gp,
        end: Gp,
        u: Gp,
        acc: Fp,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult;
    /// Cyclic `cell[idx] = box_int32(unbox_int32(cell[idx]) + sum_{k=iv..end-1} (k % u))` pre-loop.
    #[allow(clippy::too_many_arguments)]
    fn int32_elem_mod_sum(
        &mut self,
        cell: Gp,
        idx: Gp,
        iv: Gp,
        end: Gp,
        u: Gp,
        checked: bool,
        free_gp: &[Gp],
        scalar: Label,
    ) -> MachResult;
    /// To `slow` if a store into the cell `host` needs the barrier: its state byte (at `state`) is not
    /// above the threshold byte of the heap (the word at `heap` in the isolate, then `threshold`).
    fn barrier(
        &mut self,
        host: Gp,
        state: u32,
        heap: u32,
        threshold: u32,
        slow: Label,
    ) -> MachResult;

    // ---- the seams: twins of T1 ----

    /// Form N: the native record, then isolate and VM frame from the arguments.
    fn enter_record(&mut self) -> MachResult<Vec<UnwindRow>>;
    /// Form N: drops the record and returns; the accumulator is the result.
    fn leave_record(&mut self) -> MachResult<Vec<UnwindRow>>;
    /// Form T: the native record from the T0 handler arguments. `resume`: at a pad P, where a T0
    /// handler jumps in with no record.
    fn enter_record_t(&mut self, resume: bool) -> MachResult<Vec<UnwindRow>>;
    /// Form T: drops the record and jumps to the T0 handler of the bytecode at `pc`, in the frame
    /// `fp`; the T0 handler table is at `table` in the isolate.
    fn leave_t(&mut self, pc: Gp, fp: Gp, table: u32) -> MachResult<Vec<UnwindRow>>;
    /// To `overflow` if the native stack pointer is not above the limit at `limit` in the isolate.
    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> MachResult;
    /// The pad of an indirect call.
    fn pad(&mut self) -> MachResult;
    /// The pad of an indirect call or jump.
    fn pad_jc(&mut self) -> MachResult;
    /// The marker that says "form T code" at a place where T0 goes on in this code (T1 `Ops::resume_point`).
    /// The record is there, and the FunctionInfo of the frame is in the register of a way back. `vector`: the
    /// data register gets the word at this offset of it.
    fn marker(&mut self, vector: Option<u32>) -> MachResult;
    /// Form T: the call of a site ([`Site`]): the arguments where the frame of the callee has them, the registers
    /// that the entry `call_site` or `construct_site` takes, the call of `way`, which goes there
    /// ([`Mach::site_way`]), and the way back, as in a site of T1. No spill area is there.
    fn site_call(&mut self, s: &Site<'_>, way: Label) -> MachResult;
    /// The jump to an entry of the runtime table, with every register as it is.
    fn site_way(&mut self, entry: u32) -> MachResult;
    /// Form T: the distance from the entry to the pad of the direct entry, which the text of another
    /// function jumps to. `limit` is the offset of the native stack limit in the isolate.
    fn direct_entry_off(&self, limit: u32) -> u32;
    /// `r0` to `r<n - 1>` = the accumulator; up to 3 more slots get it too.
    fn fill(&mut self, n: u32) -> MachResult;
    /// Form T: the return to the site of form T code whose marker is at `pc`, with the native record as it
    /// is. The FunctionInfo of the caller is in [`Machine::back`], and its FEEDBACK cell is at `vector`
    /// there.
    fn to_site(&mut self, pc: Gp, vector: u32) -> MachResult;
    /// The spill area: `slots` words below the record, a multiple of 16 bytes. No code for 0. It
    /// comes after the record and after the direct entry pad. The CFA is not on the stack pointer there,
    /// so the one row is the Win64 one ([`UnwindRow::Alloc`]).
    fn spill_alloc(&mut self, slots: u32) -> MachResult<Vec<UnwindRow>>;
    /// Drops the spill area, before each way out.
    fn spill_free(&mut self, slots: u32) -> MachResult;

    // ---- the exits ----

    /// The stub of a guard: 1 call of the shared exit. The return address says which guard it is. It
    /// gives the text offset of the stub: the `pc` of the exit record.
    fn exit_stub(&mut self, shared: Label) -> MachResult<u32>;
    /// The start of the shared exit: pushes the general registers (32 words, by number, word 31 = the
    /// address of text byte 0, at the label `text`) and the double registers (16 words, by
    /// [`Machine::fp`]).
    fn dump(&mut self, text: Label) -> MachResult;
    /// `acc = rt[entry](cx, fp, pc offset, dump, native fp)`: the pc offset is that of the stub (the
    /// return address less the stub length and the start of the text), `dump` the general words,
    /// `native fp` the double words. Then it drops the dumps.
    fn deopt_call(&mut self, entry: u32) -> MachResult;
}
