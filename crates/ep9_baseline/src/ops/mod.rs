//! The portable op set of T1 (the T1 S4 design, section 8): one trait with no default method,
//! so a missing arch form does not build. Templates call the ops only and are written 1 time
//! for both targets.
//!
//! ```text
//!  slot     ld_slot  st_slot                 frame slot through x26 / r13
//!  mem      ld  st  ld_data  ld_at           base + displacement (base Cx, fp, data or a temp); base + register
//!  ic       ld_ic(c)  is_cell  smi_field     word c of the FEEDBACK cell (reloc IcCell(c) through x27 / r14)
//!  value    mov  mov_fp  mov_imm  untag_native  add_imm
//!  int32    is_int32  add32_ovf  add32_imm_ovf  sub32_ovf  cmp32
//!           bit32  bit32_imm  shl32_imm  sar32_imm  shr32_imm
//!  compare  cmp  cmp_imm  set_bool  mov_keep
//!  flow     jmp  jcc  bind  pad
//!  table    call_rt(i)                       load [x28 + CX_RT_INLINE + 8i] (reloc Runtime(i)), then call
//!  budget   budget_dec  add_counter  native_stack_check
//!  record   enter_record  leave_record       the native frame record pair
//!  form T   resume_point  addr  pad_jc       resume marker R (first byte 0xFB), address of a label, jump pad
//!           enter_record_t  leave_t          the record with the handler arguments; leave by a jump
//!                                            to cx.table[*pc] (byte load, table load, record, `br`/`jmp`)
//!           set_fp  jmp_at                   a jump to other T1 text with the record as it is, to
//!           direct_entry_off                 the pad DE after the enter seam's record, or
//!           to_site  site_mark               the place behind a marker
//!           call_site                        the call that goes on in the frame of a callee
//!           tail_site                        its routine, where that is an entry
//!           fill                             the registers of a new frame
//!  shared   near_call  near_pad  near_ret    a leaf routine of this text; its result is a flag
//!           st32  shape_of  rep_in  has_room the parts of an add of a field and of a chain walk
//!           bits32  shift32  f_to_int32      a bit field; a shift by a register; ToInt32
//!  number   int_to_f  pair_to_f              int32, u32 and 2 numbers to doubles
//!           box_wide  box_num                the Value of a double
//!  loop     budget_loop                      budget_dec and the jump to the loop head
//!  known    [`known::Known`]                 leaves out a load or a test that the block did already
//! ```
//!
//! | Register | aarch64 | x86-64 |
//! |---|---|---|
//! | the accumulator (D1) | x0 | rax |
//! | the isolate register (`Cx`) | x28 | r15 |
//! | the VM frame pointer | x26 | r13 |
//! | the data register (D3) | x27 | r14 |
//! | temps `T0`, `T1`, `T2`, `T3` | x9, x10, x11, x13 | r10, r8, r9, rsi |
//! | op scratch (never a template value) | x12, x17 | r11, rcx |
//! | call target | x16 | r11 |
//! | table arguments `(cx, fp, off, v)` | x0, x1, w2, x3 | rdi, rsi, edx, rcx |
//! | handler arguments `(cx, pc, fp, acc)` (form T) | x0, x1, x2, x3 | rdi, rsi, rdx, rcx |
//! | the jump target of `leave_t` | x16 (the T0 handler: x16, or x17 for the shared jump) | r11 |
//!
//! The byte load, the table jump and the register jump of the S4 design section 8 (`ld8`,
//! `jump_table`, `br_reg`) are parts of `leave_t` (the CALL car): the table load must come before
//! the record restore, which gives the isolate register back to the caller.
//!
//! No op stores through the data register (H38 R15: T1 code stores nothing into the FEEDBACK
//! cell): [`Ops::st`] with [`Base::Data`] is [`OpError::StoreToData`] and emits nothing, and
//! every other store op has a fixed base (`Cx`, fp, the native stack).

use ep9_masm::{Arch, Assembler, EmitError, Label};

pub mod a64;
pub mod known;
pub mod x64;

/// High-bit tag marking a [`Label`] as an external [`ep9_masm::Target::Stub`] id for
/// [`Ops::near_call`] (used by [`crate::translate_shared`]; normal local labels never reach this
/// range).
pub(crate) const STUB_LABEL_BIT: u32 = 1 << 31;

/// Extracts the external stub id from a tagged stub [`Label`], or `None` for a local label.
#[inline]
pub(crate) const fn stub_label_id(l: Label) -> Option<u32> {
    if l.0 & STUB_LABEL_BIT != 0 {
        Some(l.0 & !STUB_LABEL_BIT)
    } else {
        None
    }
}

/// A template register (the temps and the accumulator; the fixed registers have their own
/// ops).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum R {
    /// The accumulator: x0 / rax.
    Acc,
    /// Temp 0: x9 / r10.
    T0,
    /// Temp 1: x10 / r8.
    T1,
    /// Temp 2: x11 / r9.
    T2,
    /// Temp 3: x13 / rsi (also a table argument, so it lives only between 2 table calls).
    T3,
}

/// The base of a memory op.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base {
    /// The isolate register (`Cx`).
    Cx,
    /// The VM frame pointer.
    Fp,
    /// The data register.
    Data,
    /// A template register.
    R(R),
}

/// The native word that [`Ops::untag_native`] decodes, and where its address goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Native {
    /// The word and then the address are in the register.
    At(R),
    /// The word in the register, which stays; the address goes to the VM frame pointer.
    ToFp(R),
    /// The word so many bytes from the VM frame pointer, its FunctionInfo; the address goes to the register of a
    /// way back ([`Ops::to_site`]).
    Info(i32),
}

impl From<R> for Native {
    fn from(r: R) -> Native {
        Native::At(r)
    }
}

/// The value operand of a table call (`(cx, fp, off, v)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Arg {
    /// No operand (an `RtFn0` entry).
    None,
    /// A register.
    R(R),
    /// An immediate (a slot number, a Value).
    Imm(u64),
}

/// A portable condition, after [`Ops::cmp`], [`Ops::cmp_imm`] or [`Ops::cmp32`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cc {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Signed less.
    Lt,
    /// Signed greater or equal.
    Ge,
    /// Signed less or equal.
    Le,
    /// Signed greater.
    Gt,
    /// Unsigned below.
    Lo,
    /// Unsigned above or equal.
    Hs,
}

impl Cc {
    /// The opposite condition.
    pub const fn not(self) -> Cc {
        match self {
            Cc::Eq => Cc::Ne,
            Cc::Ne => Cc::Eq,
            Cc::Lt => Cc::Ge,
            Cc::Ge => Cc::Lt,
            Cc::Le => Cc::Gt,
            Cc::Gt => Cc::Le,
            Cc::Lo => Cc::Hs,
            Cc::Hs => Cc::Lo,
        }
    }
}

/// An operation on the bits of 2 int32 Values ([`Ops::bit32`], [`Ops::bit32_imm`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bit {
    /// `a & b`.
    And,
    /// `a | b`.
    Or,
    /// `a ^ b`.
    Xor,
}

/// The POLY_IC cell of a named access with 2 to 4 shapes: `count` cases of `size` bytes from
/// `cases` on, each with its key first and its handler at `handler`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PolyFacts {
    /// The byte offset of case 0.
    pub cases: u32,
    /// The bytes of 1 case.
    pub size: u32,
    /// The byte offset of the handler in a case.
    pub handler: u32,
    /// The number of cases.
    pub count: u32,
}

/// The encoding of a smi field handler ([`Ops::smi_field`]): the kind in the low bits, the
/// byte offset above them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SmiField {
    /// The mask of the kind bits.
    pub kind_mask: u32,
    /// The bit where the byte offset starts.
    pub shift: u32,
    /// The kind of a field in the object cell.
    pub in_object: u32,
    /// The kind of a field in the out-of-line store of the object.
    pub out_of_line: u32,
}

/// Why an op gives no code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpError {
    /// An operand out of an encoder's range.
    Range,
    /// A store through the data register (H38 R15).
    StoreToData,
    /// A stream error.
    Emit(EmitError),
}

impl From<EmitError> for OpError {
    fn from(e: EmitError) -> OpError {
        OpError::Emit(e)
    }
}

/// The result of an op.
pub type OpResult<T = ()> = Result<T, OpError>;

/// A register named by the unwind rows of the native frame record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnwindReg {
    /// aarch64 x26 (the VM frame pointer).
    X26,
    /// aarch64 x27 (the data register).
    X27,
    /// aarch64 x28 (the isolate register).
    X28,
    /// aarch64 x29 (the native frame pointer).
    X29,
    /// aarch64 x30 (the link register).
    X30,
    /// aarch64 sp.
    Sp,
    /// x86-64 rbp.
    Rbp,
    /// x86-64 r13.
    R13,
    /// x86-64 r14.
    R14,
    /// x86-64 r15.
    R15,
    /// x86-64 rsp.
    Rsp,
}

/// The entries of the stub cache of 1 operation (`ep9_vm::stub_cache`), for [`Ops::stub_case`]. An
/// entry is 32 bytes: the key (the ShapeId, and the operation in the high half), the name, the
/// handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StubCase {
    /// The byte offset from the isolate register of the address of entry 0.
    pub table: u32,
    /// log2 of the number of entries.
    pub entries_log2: u32,
    /// log2 of the size of an entry.
    pub entry_log2: u32,
    /// The operation.
    pub op: u32,
    /// The byte offset from entry 0 of the second entries, which hold what another case pushed out.
    pub victim: u32,
    /// log2 of the number of second entries.
    pub victim_log2: u32,
}

/// One unwind row of the native frame record, in text order. `at` is the text offset from
/// which the row holds (the end of the instruction that makes it true). The caller maps the
/// rows to its unwind format (DWARF CFI on unix, Win64 unwind codes on Windows x64).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnwindRow {
    /// The CFA is `reg + off`.
    Cfa {
        /// The text offset.
        at: u32,
        /// The base register (the stack pointer or the native frame pointer).
        reg: UnwindReg,
        /// The offset.
        off: u32,
    },
    /// The caller's value of `reg` is saved at `CFA - off`.
    Saved {
        /// The text offset.
        at: u32,
        /// The saved register.
        reg: UnwindReg,
        /// The distance below the CFA.
        off: u32,
    },
    /// `reg` holds the caller's value again.
    Restored {
        /// The text offset.
        at: u32,
        /// The register.
        reg: UnwindReg,
    },
    /// Remember the rows (the start of an epilogue).
    Remember {
        /// The text offset.
        at: u32,
    },
    /// Go back to the remembered rows (the code after an epilogue).
    RestoreState {
        /// The text offset.
        at: u32,
    },
    /// Win64 only: a push of a nonvolatile register, ending at `at` (a prologue code).
    Push {
        /// The end offset of the push.
        at: u32,
        /// The register.
        reg: UnwindReg,
    },
    /// Win64 only: a fixed stack allocation, ending at `at` (a prologue code).
    Alloc {
        /// The end offset of the allocation.
        at: u32,
        /// The bytes.
        size: u32,
    },
    /// Win64 only: `reg` is the frame register from `at` on, and `reg - off` is the stack pointer
    /// of this place (a prologue code). Form T only ([`Ops::enter_record_t`]).
    Frame {
        /// The end offset of the instruction that sets the register.
        at: u32,
        /// The frame register.
        reg: UnwindReg,
        /// The distance: a multiple of 16, at most 240.
        off: u32,
    },
    /// Win64 only: a pad P. The text from `at` to `end` runs with the state of the entry and changes
    /// nothing that the codes above name. Its last instruction starts before the place of the first
    /// code, so they hold for it from `at` on. Behind `end` the whole record holds. Form T only
    /// (No op makes one now.)
    Pad {
        /// The offset of P.
        at: u32,
        /// The end offset of its last instruction.
        end: u32,
    },
    /// Win64 only: leaf routines from `at` to `end`, entered by [`Ops::near_call`] with a return
    /// address on the native stack and exiting by [`Ops::near_ret`] with no frame of their own.
    /// Excluded from the enclosing function's `RUNTIME_FUNCTION` table so the Win64 leaf rule pops
    /// the return address back into the enclosing function before unwinding its frame.
    Leaf {
        /// The start offset of the leaf routines.
        at: u32,
        /// The end offset of the leaf routines.
        end: u32,
    },
}

/// The portable op set. One implementation per arch ([`a64::A64`], [`x64::X64`]).
pub trait Ops {
    /// The stream.
    fn asm(&mut self) -> &mut Assembler;
    /// The stream, finished.
    fn into_asm(self: Box<Self>) -> Assembler;
    /// The arch.
    fn arch(&self) -> Arch;

    /// `dst = [fp + 8 * slot]`.
    fn ld_slot(&mut self, dst: R, slot: i64) -> OpResult;
    /// `[fp + 8 * slot] = src`.
    fn st_slot(&mut self, src: R, slot: i64) -> OpResult;
    /// `dst = [base + disp]` (64 bits).
    fn ld(&mut self, dst: R, base: Base, disp: i64) -> OpResult;
    /// `[base + disp] = src` (64 bits). [`OpError::StoreToData`] for [`Base::Data`].
    fn st(&mut self, src: R, base: Base, disp: i64) -> OpResult;

    /// `data = [base + disp]`: the load of the data register (H38 D3).
    fn ld_data(&mut self, base: Base, disp: i64) -> OpResult;

    /// `dst = [base + off]` (64 bits), both registers.
    fn ld_at(&mut self, dst: R, base: R, off: R) -> OpResult;

    /// `dst = ` word `cell` of the IC cells: a load through the data register with an
    /// `IcCell(cell)` relocation (the finalizer writes the offset).
    fn ld_ic(&mut self, dst: R, cell: u32) -> OpResult;
    /// Branches to `miss` unless `r` is a cell Value (`r & not_cell == 0`).
    fn is_cell(&mut self, r: R, not_cell: u64, miss: Label) -> OpResult;
    /// Branches to `l` if the low 32 bits of `r` are 0.
    fn jz32(&mut self, r: R, l: Label) -> OpResult;
    /// Reads the smi field handler `h` (an int32 Value): `off` = its byte offset; jumps to
    /// `in_object` for a field in the object, goes on for an out-of-line field, and jumps to
    /// `other` for every other kind. `h` stays; `off` is another register.
    fn smi_field(&mut self, off: R, h: R, f: SmiField, in_object: Label, other: Label) -> OpResult;

    /// `dst = src`.
    fn mov(&mut self, dst: R, src: R) -> OpResult;
    /// `dst = fp` (the VM frame pointer).
    fn mov_fp(&mut self, dst: R) -> OpResult;
    /// `dst = imm`.
    fn mov_imm(&mut self, dst: R, imm: u64) -> OpResult;
    /// The word `^ offset`: the address of a native word (`address + offset` with
    /// `address < offset`). No other op decodes one (H25).
    fn untag_native(&mut self, word: Native, offset: u64) -> OpResult;
    /// `r = r + imm`.
    fn add_imm(&mut self, r: R, imm: u32) -> OpResult;

    /// Branches to `miss` unless `r` is an int32 Value (`r >= tag`, unsigned).
    fn is_int32(&mut self, r: R, tag: u64, miss: Label) -> OpResult;
    /// `dst = int32(a + b)` for 2 int32 Values; branches to `miss` on overflow with `dst`,
    /// `a` and `b` unchanged.
    fn add32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult;
    /// `dst = int32(a + imm)` for an int32 Value; branches to `miss` on overflow with `dst`
    /// and `a` unchanged.
    fn add32_imm_ovf(&mut self, dst: R, a: R, imm: i32, tag: u64, miss: Label) -> OpResult;
    /// `dst = int32(a - b)` for 2 int32 Values; branches to `miss` on overflow with `dst`,
    /// `a` and `b` unchanged.
    fn sub32_ovf(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult;
    /// `dst = int32(a op b)` for 2 int32 Values.
    fn bit32(&mut self, op: Bit, dst: R, a: R, b: R, tag: u64) -> OpResult;
    /// `dst = int32(a op imm)` for an int32 Value. `x | 0` and `x ^ 0` are a move (no code for
    /// `dst = a`).
    fn bit32_imm(&mut self, op: Bit, dst: R, a: R, imm: i32, tag: u64) -> OpResult;
    /// `dst = int32(a << n)` for an int32 Value and `n` in 0..=31.
    fn shl32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult;
    /// `dst = int32(a >> n)` (signed) for an int32 Value and `n` in 0..=31.
    fn sar32_imm(&mut self, dst: R, a: R, n: u32, tag: u64) -> OpResult;
    /// `dst = int32(a >>> n)` (unsigned) for an int32 Value and `n` in 0..=31. The result is
    /// above `i32::MAX` only for `n = 0` and a negative `a`: then it branches to `miss` with
    /// `dst` and `a` unchanged.
    fn shr32_imm(&mut self, dst: R, a: R, n: u32, tag: u64, miss: Label) -> OpResult;
    /// The flags of the signed compare of the int32 payloads of `a` and `b`.
    fn cmp32(&mut self, a: R, b: R) -> OpResult;
    /// The flags of the 64-bit compare of `a` and `b`.
    fn cmp(&mut self, a: R, b: R) -> OpResult;
    /// The flags of the 64-bit compare of `a` and `imm`.
    fn cmp_imm(&mut self, a: R, imm: u64) -> OpResult;
    /// `dst = cc ? t : f` after a compare (the flags stay).
    fn set_bool(&mut self, dst: R, cc: Cc, t: u64, f: u64) -> OpResult;
    /// `dst = imm`, and the flags stay (an immediate of 31 bits at most).
    fn mov_keep(&mut self, dst: R, imm: u64) -> OpResult;

    /// Jumps to `l`.
    fn jmp(&mut self, l: Label) -> OpResult;
    /// Jumps to `l` if `cc`.
    fn jcc(&mut self, cc: Cc, l: Label) -> OpResult;
    /// Binds `l` here.
    fn bind(&mut self, l: Label) -> OpResult;
    /// The landing pad of an indirect entry (`bti c`; nothing on x86-64).
    fn pad(&mut self) -> OpResult;

    /// Calls RuntimeTable entry `entry` with `(cx, fp, off, arg)`; the result is in the
    /// accumulator. Gives the text offset of the return address.
    fn call_rt(&mut self, entry: u32, off: u32, arg: Arg) -> OpResult<u32>;

    /// Takes 1 unit of the i64 budget at `[cx + budget]`; branches to `poll` at 0 or below.
    fn budget_dec(&mut self, budget: u32, poll: Label) -> OpResult;
    /// Adds 1 to the u64 counter at `[cx + off]`.
    fn add_counter(&mut self, off: u32) -> OpResult;
    /// Branches to `overflow` if the native stack pointer is at or below the usize at
    /// `[cx + limit]`.
    fn native_stack_check(&mut self, limit: u32, overflow: Label) -> OpResult;

    /// The enter seam's record: saves the native frame record and the 3 fixed registers,
    /// then takes `(cx, fp)` from the entry arguments. Gives the unwind rows.
    fn enter_record(&mut self) -> OpResult<Vec<UnwindRow>>;
    /// The return seam: restores the record and returns the accumulator. Gives the unwind
    /// rows (an epilogue between a remember and a restore).
    fn leave_record(&mut self) -> OpResult<Vec<UnwindRow>>;

    /// Form T, at a place that no call reaches: the resume marker R (its first byte is 0xFB, the stub byte of
    /// the resume handler), then the place where a return to it goes on ([`Ops::site_mark`] bytes behind R).
    /// `pad` is 1 marker length behind R: entry `call_push` takes its address. A `vector` is the offset in the
    /// FunctionInfo of the word for the data register, which has it then.
    fn resume_point(&mut self, pad: Label, vector: Option<u32>) -> OpResult;
    /// Form T: `dst = the address of l` (`adr` / `lea [rip + rel32]`; a Local relocation).
    fn addr(&mut self, dst: R, l: Label) -> OpResult;
    /// Form T: the landing pad of a target of an indirect jump through any register
    /// (`bti jc` / `endbr64`): the entry and each resume pad P.
    fn pad_jc(&mut self) -> OpResult;
    /// Form T: the record with the handler arguments `(cx, pc, fp, acc)`: saves the native
    /// frame record and the 3 fixed registers (as [`Ops::enter_record`]), then takes cx, fp and
    /// the accumulator. The pad ([`Ops::pad_jc`]) is right before it. Gives the unwind rows.
    fn enter_record_t(&mut self) -> OpResult<Vec<UnwindRow>>;
    /// Form T: leaves by a jump. The handler arguments are (cx, `pc`, `fp`, the accumulator);
    /// the target is the handler address at `[cx + table + 8 * byte at pc]`; then the record
    /// is restored (as [`Ops::leave_record`]) and the code jumps to the target. If `far` is not 0,
    /// aarch64 code jumps to the address in `[cx + far]`, with the target in x17. `pc` and `fp` are
    /// temps (not the accumulator). Gives the unwind rows (between a remember and a restore).
    fn leave_t(&mut self, pc: R, fp: R, table: u32, far: u32) -> OpResult<Vec<UnwindRow>>;
    /// Jumps to `miss` unless the cell in `r` has the kind id `kind` (the byte at `off`).
    fn is_kind(&mut self, r: R, off: u32, kind: u8, miss: Label) -> OpResult;
    /// `dst = [base + at + 8 * i]`, `i` the int32 in `key` (not negative).
    fn ld_elem(&mut self, dst: R, base: R, key: R, at: u32) -> OpResult;
    /// `[base + at + 8 * i] = src`, `i` the int32 in `key` (not negative).
    fn st_elem(&mut self, src: R, base: R, key: R, at: u32) -> OpResult;
    /// Jumps to `l` when bit `bit` (0 to 30) of `r` is 0.
    fn jz_bit(&mut self, r: R, bit: u32, l: Label) -> OpResult;
    /// `dst` = the number in `r` as a double; jumps to `miss` when `r` is no number. A double
    /// Value is its bits plus `offset`, and an int32 Value is at or above `-offset`.
    fn num_to_f(&mut self, dst: F, r: R, offset: u64, miss: Label) -> OpResult;
    /// `dst` = the double with the bits of `r`.
    fn raw_to_f(&mut self, dst: F, r: R) -> OpResult;
    /// `dst` = the bits of `f`; a NaN gives `nan`.
    fn f_to_raw(&mut self, dst: R, f: F, nan: u64) -> OpResult;
    /// `a = a op b`.
    fn f_op(&mut self, op: FOp, a: F, b: F) -> OpResult;
    /// `dst` = the Value of the double `f` as `Value::number` makes it (an int32 when `f` has the
    /// bits of one, so not for -0), then the jump to `done`. Changes the op's own FP scratch.
    fn box_f(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult;
    /// Jumps to `yes` when `a cc b`, for `cc` one of `Lt`, `Le`, `Gt`, `Ge`, `Eq`; with a NaN
    /// it does not jump.
    fn f_jcc(&mut self, cc: Cc, a: F, b: F, yes: Label) -> OpResult;
    /// `dst` = the int32 product of `a` and `b` as a Value; jumps to `miss` when it is no int32
    /// (an overflow, or the -0 of a 0 and a negative factor).
    fn mul32(&mut self, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult;
    /// `dst` = the int32 remainder `a % b` as a Value, for 2 int32 with `a >= 0` and `b != 0`: it is
    /// never -0 and never overflows. `dst` is the accumulator.
    fn rem32(&mut self, dst: R, a: R, b: R, tag: u64) -> OpResult;
    /// F0 = the quotient `a / b` of 2 int32 as a double, and `dst` = its Value when that is an int32.
    /// Another quotient (a fraction, -0, an overflow, a zero `b`) goes to `over` with `dst`, `a` and
    /// `b` unchanged. Changes F1.
    fn div32(&mut self, dst: R, a: R, b: R, tag: u64, over: Label) -> OpResult;
    /// `dst` = the int32 in `r` as a double; with `unsigned` its 32 bits as a u32.
    fn int_to_f(&mut self, dst: F, r: R, unsigned: bool) -> OpResult;
    /// Takes 1 unit of the i64 budget at `[cx + budget]`: jumps to `head`, or to `poll` at 0 or below
    /// ([`Ops::budget_dec`], then [`Ops::jmp`]).
    fn budget_loop(&mut self, budget: u32, head: Label, poll: Label) -> OpResult;
    /// F0 and F1 = the numbers in `a` and `b` as doubles; jumps to `miss` when one is no number
    /// (2 times [`Ops::num_to_f`]).
    fn pair_to_f(&mut self, a: R, b: R, offset: u64, miss: Label) -> OpResult;
    /// `dst` = the Value of the double `f`, which is no NaN and no value of an int32 (-0 is none).
    fn box_wide(&mut self, dst: R, f: F, offset: u64) -> OpResult;
    /// [`Ops::box_f`] for the result of an operation on 2 numbers, in fewer instructions.
    fn box_num(&mut self, dst: R, f: F, n: NumberBits, done: Label) -> OpResult;
    // T1 S6 head 3b.

    /// Branches to `miss` unless `a` and `b` are int32 Values.
    fn is_int32_pair(&mut self, a: R, b: R, tag: u64, miss: Label) -> OpResult;
    /// Jumps to `other` unless `h` is an int32 Value whose kind bits (`f.kind_mask`) are `kind`.
    /// `off` (not `h`) = its byte offset in the form that [`Ops::ld_off`] of this op set reads.
    fn smi_off(&mut self, off: R, h: R, kind: u32, f: SmiField, tag: u64, other: Label)
    -> OpResult;
    /// `dst = [base + off + at]`, `off` from [`Ops::smi_off`].
    fn ld_off(&mut self, dst: R, base: R, off: R, f: SmiField, at: u32) -> OpResult;
    /// The flags of the compare of the low 32 bits of `a` and `imm`.
    fn cmp32_imm(&mut self, a: R, imm: u32) -> OpResult;
    /// Jumps to `l` if the 64 bits of `r` are 0.
    fn jz(&mut self, r: R, l: Label) -> OpResult;
    /// Jumps to `l` unless the 64 bits of `r` are 0.
    fn jnz(&mut self, r: R, l: Label) -> OpResult;
    /// The bytecode offset argument of [`Ops::call_rt_off`] = `off`; only jumps and loads of the accumulator come between.
    fn set_off(&mut self, off: u32) -> OpResult;
    /// [`Ops::call_rt`] with the offset that [`Ops::set_off`] left in its argument register.
    fn call_rt_off(&mut self, entry: u32, arg: Arg) -> OpResult<u32>;
    /// `r` is no number, else `l`. A number (an int32 or a double) is at or above `offset`, the
    /// offset of a double (a power of 2).
    fn is_no_number(&mut self, r: R, offset: u64, l: Label) -> OpResult;
    /// Jumps to `miss` unless `set` has the bit of the low 5 bits of `h` (the kind of a smi
    /// field handler: the bit above the 4 kind bits is 0 in each handler).
    fn kind_in(&mut self, h: R, set: R, miss: Label) -> OpResult;
    /// The write barrier test of a store of a cell into the cell `host`: jumps to `miss` if the
    /// gc_state byte of `host` is at or below the threshold, the byte at the address in the word
    /// `heap` of `Cx`.
    fn barrier(&mut self, host: R, heap: u32, gc_state: u32, miss: Label) -> OpResult;
    /// Stores `src` at the byte offset of the smi field handler `h`, plus `at`, in the cell
    /// `base`.
    fn st_field(&mut self, src: R, base: R, h: R, f: SmiField, at: u32) -> OpResult;
    /// `cell` (a POLY_IC cell) = the handler of its case whose key has the low 32 bits of `id`,
    /// else `miss`. A loop over the cases.
    fn poly_case(&mut self, cell: R, id: R, p: PolyFacts, miss: Label) -> OpResult;
    /// Goes on if the kind byte at `off` of the cell `r` is 1 to `last` (a string), else `miss`.
    fn is_string(&mut self, r: R, off: u32, last: u8, miss: Label) -> OpResult;
    /// `dst` = the int32 Value of the u32 (below 2^31) at `off` in the cell `base`.
    fn ld_len(&mut self, dst: R, base: R, off: u32, tag: u64) -> OpResult;

    // T1 S6 head 3.

    /// Jumps to `l` when the cell in `r` has a kind id outside `first..=last` (the byte at `off`).
    /// Refuses `first > last` with [`OpError::Range`].
    fn kind_outside(&mut self, r: R, off: u32, first: u8, last: u8, l: Label) -> OpResult;
    /// Form T: the VM frame pointer = `src`. Only before a [`Ops::jmp_at`]: the frame slots of
    /// this function are not in reach after it.
    fn set_fp(&mut self, src: R) -> OpResult;
    /// Form T: jumps to `r + disp`, a [`Ops::pad_jc`] in the text of form T code (`disp` is at
    /// most 4095). The native record stays: the target runs in the same span.
    fn jmp_at(&mut self, r: R, disp: u32) -> OpResult;
    /// Form T: the distance from the entry to the direct entry DE, the second pad, which comes
    /// after the entry pad, [`Ops::enter_record_t`], [`Ops::native_stack_check`] of `limit`, the
    /// FunctionInfo of the frame and the accumulator of a new one.
    /// It has no operand of the function: 1 value for each target and layout.
    fn direct_entry_off(&self, limit: u32) -> u32;
    /// Form T: the distance from a resume marker R to the place where a return to it goes on: 0 on aarch64,
    /// where the load of the data register is the marker, and 1 marker and 1 call on x86-64, where the last
    /// byte before the call is it.
    fn site_mark(&self) -> u32;

    // The shared routines (`templates/shared.rs`).

    /// Calls the routine at `l` of this text, which starts with [`Ops::near_pad`]. It changes no
    /// template register: the call target and the link register (`adr x16, l; blr x16`) or 1
    /// native stack word (`call rel32`).
    fn near_call(&mut self, l: Label) -> OpResult;
    /// The start of a routine that [`Ops::near_call`] calls (`bti c`; nothing on x86-64).
    fn near_pad(&mut self) -> OpResult;
    /// Returns from a routine with its result in the flags: `Eq` for a hit, `Ne` for a miss.
    fn near_ret(&mut self, hit: bool) -> OpResult;
    /// Stores the low 32 bits of `src` at `[base]`: the ShapeId half of the header of a cell. The
    /// other half has the gc_state byte, which another thread can write.
    fn st32(&mut self, src: R, base: R) -> OpResult;
    /// `dst` = the shape cell of the object `object` (not `dst`): its ShapeId from the start of the
    /// cage of the object. `cage` is the alignment of a cage, a power of 2 from 4 GiB on.
    fn shape_of(&mut self, dst: R, object: R, cage: u64) -> OpResult;
    /// Goes on if `set` has the bit `d.set_shift + r`, `r` the representation of the last field
    /// of the shape cell `shape`; else `miss`.
    fn rep_in(&mut self, shape: R, set: R, d: LastField, miss: Label) -> OpResult;
    /// Goes on if the byte offset of the smi field handler `h` is below `data + 8 * capacity` of
    /// the field store `slots` (its capacity is the int32 at `capacity`); else `miss`.
    fn has_room(
        &mut self,
        slots: R,
        h: R,
        f: SmiField,
        capacity: u32,
        data: u32,
        miss: Label,
    ) -> OpResult;
    /// `dst` = the `width` bits of `src` from bit `from` on (all of them below bit 32).
    fn bits32(&mut self, dst: R, src: R, from: u32, width: u32) -> OpResult;
    /// `dst = int32(a op b)` for 2 int32 Values, the count modulo 32. An unsigned shift whose
    /// result is no int32 goes to `miss` with `dst`, `a` and `b` unchanged.
    fn shift32(&mut self, op: ShiftOp, dst: R, a: R, b: R, tag: u64, miss: Label) -> OpResult;
    /// `dst` = the int32 Value of ToInt32 of the double `f`; `miss` for a double outside int64 and,
    /// on x86-64, for NaN.
    fn f_to_int32(&mut self, dst: R, f: F, tag: u64, miss: Label) -> OpResult;
    /// `h` = the handler of the stub cache entry of the ShapeId in the low half of `id` and the
    /// name `name` (2 other registers, which it does not change); `miss` when the entry is not
    /// theirs. Any bits may be in the high half of `id`.
    fn stub_case(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult;
    /// [`Ops::stub_case`] with the second entry of the ShapeId and the name, for the operation in
    /// `h`. It changes the high half of `id`.
    fn stub_victim(&mut self, h: R, id: R, name: R, s: StubCase, miss: Label) -> OpResult;

    // T1-TEXT.

    /// The flags of `a & imm` over the low 32 bits: [`Cc::Eq`] when the result is 0.
    fn tst32_imm(&mut self, a: R, imm: i32) -> OpResult;
    /// Jumps to `l` when the cell in `r` has a kind id below `first` (the byte at `off`).
    fn kind_below(&mut self, r: R, off: u32, first: u8, l: Label) -> OpResult;
    /// `r += off`, the offset that [`Ops::set_off`] left in its argument register.
    fn add_off(&mut self, r: R) -> OpResult;

    // The call of a site (`templates/seam.rs`; the entry `call_site`).

    /// `dst = fp + 8 * slots`.
    fn lea_slot(&mut self, dst: R, slots: i64) -> OpResult;
    /// `lo = [base + disp]` and `hi = [base + disp + 8]`; one of them can be `base`.
    fn ld_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult;
    /// `[base + disp] = lo` and `[base + disp + 8] = hi`.
    fn st_pair(&mut self, lo: R, hi: R, base: Base, disp: i64) -> OpResult;
    /// Form T, the call of a site: `off` in the offset register and `limit` in the operand register of
    /// [`Ops::call_rt`], then the call of the routine at `to`. The other operands are in the template registers.
    /// The marker R lies [`Ops::site_mark`] bytes before the return address, whose offset this gives, and
    /// `vector` is as in [`Ops::resume_point`]. Refuses an offset from 2^24 on.
    fn call_site(
        &mut self,
        to: Label,
        off: u32,
        limit: Option<u32>,
        vector: Option<u32>,
    ) -> OpResult<u32>;
    /// The whole routine of a site that goes to the entry whose address is in the `Cx` word `word`, with `limit`
    /// in its operand register.
    fn tail_site(&mut self, word: u32, limit: Option<u32>) -> OpResult;
    /// Form T, after [`Native::Info`]: goes on at the site of the frame `fp`, whose marker is at `r`. On x86-64
    /// the data register has the word `vector` of the FunctionInfo then; on aarch64 the site loads it. It is a
    /// return: a call of the site came before the callee, so the CPU knows the target. (With no such call the
    /// result is the same.)
    fn to_site(&mut self, r: R, vector: u32) -> OpResult;
    /// The first `n` registers of the frame = the accumulator, in straight code; up to 3 slots past them too.
    fn fill(&mut self, n: u32) -> OpResult;
    /// The stub of the step of an instruction with the first byte `byte`: the operands of a table call
    /// ([`Ops::call_rt`]) but for the offset, which the site has set ([`Ops::set_off`]), then the jump to
    /// that step (the address of the steps is in the `Cx` word `word`). A site calls it with
    /// [`Ops::near_call`], so the step returns to the site.
    fn step_stub(&mut self, word: u32, byte: u8) -> OpResult;

    // The characters of a string, `typeof` and for-in (`templates/{typed,for_in}.rs`).

    /// `dst` = the byte at `off` of the cell `r` minus `first`, as 32 bits: a kind below `first` is above
    /// each kind from `first` on.
    fn ld_kind(&mut self, dst: R, r: R, off: u32, first: u8) -> OpResult;
    /// `dst` = the int32 Value of code unit number `key` (an int32 Value, 0 or more) of the size `t` in the
    /// bytes at `base + at`.
    fn view_ld(&mut self, t: Raw, dst: R, base: R, key: R, at: u32, tag: u64) -> OpResult;
    /// Adds 1 to the word in the frame slot `slot`, an int32 Value of 0 or more. On aarch64 it changes T0.
    fn inc_slot(&mut self, slot: i64) -> OpResult;
}

/// The size of 1 code unit of a string ([`Ops::view_ld`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Raw {
    /// 1 byte.
    U8,
    /// 2 bytes.
    U16,
}

impl Raw {
    /// The size, as a shift.
    pub(crate) const fn log2(self) -> u8 {
        match self {
            Raw::U8 => 0,
            Raw::U16 => 1,
        }
    }
}

/// The stub byte at the start of a resume marker ([`Ops::resume_point`], [`Ops::call_site`]): a return pc with this byte
/// is in the text of form T code.
pub const STUB_RESUME: u8 = 0xfb;

/// The byte of the ENTER stub: the pc at which a call goes on after the push of a frame whose
/// function has form T code.
pub const STUB_ENTER: u8 = 0xfd;

/// The byte of the construct stub: the return pc of a constructor's frame. The caller frame is
/// then the construct stub frame, which holds the receiver.
pub const STUB_CONSTRUCT: u8 = 0xfe;

/// The op set of `arch` over a new stream.
pub fn new(arch: Arch) -> Box<dyn Ops> {
    match arch {
        Arch::A64 => Box::new(a64::A64::new()),
        Arch::X64 => Box::new(x64::X64::new()),
    }
}

/// The immediate of [`Ops::mov_keep`].
pub(crate) fn small(imm: u64) -> Result<i32, OpError> {
    i32::try_from(imm).map_err(|_| OpError::Range)
}

/// The shift count of an int32 shift op.
pub(crate) fn count32(n: u32) -> Result<u32, OpError> {
    if n < 32 { Ok(n) } else { Err(OpError::Range) }
}

/// The ones at the top of `tag` when it has no other bit: then a Value is at or above it
/// exactly when the Value has these ones.
pub(crate) fn top_run(tag: u64) -> Option<u8> {
    let n = tag.leading_ones();
    ((1..64).contains(&n) && tag << n == 0).then_some(n as u8)
}

/// The halfwords of `imm`, low first.
pub(crate) fn halves(imm: u64) -> [u16; 4] {
    [
        imm as u16,
        (imm >> 16) as u16,
        (imm >> 32) as u16,
        (imm >> 48) as u16,
    ]
}

// ---- the number ops of T1 S6 head 2 ----

/// A double register of a template: d0, d1 / xmm0, xmm1 (caller-saved; d2 / xmm2 is the scratch
/// of the ops). A double lives in it only inside 1 template.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum F {
    /// Double temp 0.
    F0,
    /// Double temp 1.
    F1,
}

/// A double operation ([`Ops::f_op`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FOp {
    /// `a + b`.
    Add,
    /// `a - b`.
    Sub,
    /// `a * b`.
    Mul,
    /// `a / b`.
    Div,
}

/// The Value bits that [`Ops::box_f`] makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NumberBits {
    /// The int32 tag.
    pub tag: u64,
    /// A double Value is the bits of the double plus this.
    pub offset: u64,
    /// The Value of NaN.
    pub nan: u64,
}

// ---- the ops of the shared routines ----

/// Where the details word of the last field of a shape is ([`Ops::rep_in`]): the shape cell has
/// its field count `n` in the low bits of the word at `counts` and its descriptors at
/// `descriptors`; the details of field `n - 1` are `last` bytes into the descriptors plus
/// `n << entry_shift`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LastField {
    /// Shape cell: the word with the field count.
    pub counts: u32,
    /// The bits of the field count.
    pub count_mask: u32,
    /// Shape cell: the descriptors cell.
    pub descriptors: u32,
    /// The bytes of 1 descriptor, as a shift.
    pub entry_shift: u32,
    /// The details of descriptor `n - 1`, from the descriptors cell plus `n << entry_shift`.
    pub last: u32,
    /// The first bit of the representation (3 bits) in a details word.
    pub rep_shift: u32,
    /// The bit of representation 0 in a set of representations (a power of 2, 8 or 16).
    pub set_shift: u32,
}

/// A shift by a register ([`Ops::shift32`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShiftOp {
    /// `a << b`.
    Left,
    /// `a >> b`.
    Right,
    /// `a >>> b`.
    RightLogical,
}
