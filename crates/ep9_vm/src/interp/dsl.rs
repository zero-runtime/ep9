//! The handler DSL (H15), ported from `spikes/sp-dispatch/src/dsl.rs`.
//!
//! Input: the entries of `ep9_bytecode::for_each_opcode!` (name, byte, operand kinds).
//! Bodies: `ops.rs`, one module per opcode (`ops::<Name>::fast` and maybe `ops::<Name>::cold`).
//! `ops::if_cold!` lists the opcodes with a cold block; it picks the tokens for each case, and
//! the body types (`Flow` with a cold block, `Done` without) make a wrong list a type error.
//!
//! | Macro | Output |
//! |---|---|
//! | `expand_threaded!([return, "sib"])` | (b) `ep9h__sib__tail__<Name>` per opcode, `..._cold` per cold block, `TABLE` |
//! | `expand_threaded!([become, "become"])` | (c) the same with `become` |
//! | `expand_match!([])` | (a) `ep9loop__match__run`: one `loop { match }` |
//! | `expand_scaled!([])` | `step::<S>`: one prefixed instruction, out of line, one function per opcode; its cold block in `step_cold::<S>` |
//! | `handler!` | one handler fn with the handler ABI of the target (x86-64: `sysv64-unwind`; `sysv64` under `panic = "abort"`) |
//!
//! Handler classes (read by `cargo xtask disasm-check`): `tail` handlers leave only through
//! a tail jump to the next handler; `exit` handlers (`Exit`, `BadOpcode`) return to Rust.

use ep9_bytecode::{OperandKind, OperandScale};

use crate::frame::HEADER;

// ---- operand scales ------------------------------------------------------------------------

/// An operand scale: bytes per scalable operand and the prefix length.
pub(crate) trait Scale {
    const SCALE: OperandScale;
    /// 0 without a prefix, else 1 (the `Wide`/`ExtraWide` byte before the opcode).
    const PREFIX: usize;
}

/// No prefix.
pub(crate) struct S1;
/// `Wide` prefix.
pub(crate) struct S2;
/// `ExtraWide` prefix.
pub(crate) struct S4;

impl Scale for S1 {
    const SCALE: OperandScale = OperandScale::Single;
    const PREFIX: usize = 0;
}
impl Scale for S2 {
    const SCALE: OperandScale = OperandScale::Wide;
    const PREFIX: usize = 1;
}
impl Scale for S4 {
    const SCALE: OperandScale = OperandScale::ExtraWide;
    const PREFIX: usize = 1;
}

/// Reads an unsigned scalable operand.
///
/// # Safety
/// `p` points at `S::SCALE.bytes()` readable bytes.
#[inline(always)]
unsafe fn read_unsigned<S: Scale>(p: *const u8) -> u32 {
    // SAFETY: caller contract; byte arrays have alignment 1.
    unsafe {
        match S::SCALE {
            OperandScale::Single => u32::from(*p),
            OperandScale::Wide => u32::from(u16::from_le_bytes(p.cast::<[u8; 2]>().read())),
            OperandScale::ExtraWide => u32::from_le_bytes(p.cast::<[u8; 4]>().read()),
        }
    }
}

/// Reads a signed scalable operand (sign extended).
///
/// # Safety
/// As for [`read_unsigned`].
#[inline(always)]
unsafe fn read_signed<S: Scale>(p: *const u8) -> i32 {
    // SAFETY: caller contract; byte arrays have alignment 1.
    unsafe {
        match S::SCALE {
            OperandScale::Single => i32::from(*p as i8),
            OperandScale::Wide => i32::from(i16::from_le_bytes(p.cast::<[u8; 2]>().read())),
            OperandScale::ExtraWide => i32::from_le_bytes(p.cast::<[u8; 4]>().read()),
        }
    }
}

// ---- typed operand values ------------------------------------------------------------------

/// A register as a slot offset from `fp` (H14 frame layout): local `r<v>` is `fp + v`, the
/// receiver (`v = -1`) is `fp - 9`, parameter `a<k>` (`v = -2 - k`) is `fp - 10 - k`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct R(pub isize);

impl R {
    /// Maps an encoded register operand to its slot offset, without a branch.
    #[inline(always)]
    pub const fn from_operand(v: i32) -> R {
        let o = v as isize;
        R(o + ((o >> (isize::BITS - 1)) & -(HEADER as isize)))
    }

    /// The register `i` places after this one (register pairs and triples hold locals).
    #[inline(always)]
    pub const fn plus(self, i: isize) -> R {
        R(self.0 + i)
    }
}

/// The first register of a register list (lists hold locals only, so this is `fp + first`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RList(pub isize);

/// A register count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Count(pub u32);

/// A constant pool index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct K(pub u32);

/// A feedback slot index (v0: feedback is not collected).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FSlot(pub u32);

/// A context slot index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CSlot(pub u32);

/// A context depth (hops outward).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Depth(pub u32);

/// A forward jump offset from the instruction start (prefix included).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fwd(pub u32);

/// A backward jump offset (`JumpLoop`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Back(pub u32);

/// A runtime function id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RtId(pub u16);

/// A `TestTypeOf` literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TyLit(pub u8);

/// Decoder for one operand kind.
pub(crate) trait Operand {
    const KIND: OperandKind;
    type V: Copy;
    /// # Safety
    /// `p` points at the operand's bytes in verified code.
    unsafe fn read<S: Scale>(p: *const u8) -> Self::V;
    #[inline(always)]
    fn size<S: Scale>() -> usize {
        Self::KIND.size(S::SCALE)
    }
}

/// Operand marker types, one per [`OperandKind`] variant (same names, so the opcode list's
/// kind tokens name them directly).
pub(crate) mod kind {
    use super::*;

    macro_rules! operand {
        ($name:ident, $ty:ty, |$p:ident, $S:ident| $read:expr) => {
            pub(crate) struct $name;
            impl Operand for $name {
                const KIND: OperandKind = OperandKind::$name;
                type V = $ty;
                #[inline(always)]
                unsafe fn read<$S: Scale>($p: *const u8) -> $ty {
                    // SAFETY: caller contract (the operand's bytes are readable).
                    unsafe { $read }
                }
            }
        };
    }

    operand!(Reg, R, |p, S| R::of_operand(read_signed::<S>(p)));
    operand!(RegOut, R, |p, S| R::of_out_operand(read_signed::<S>(p)));
    operand!(RegInOut, R, |p, S| R::of_operand(read_signed::<S>(p)));
    operand!(RegPair, R, |p, S| R::of_operand(read_signed::<S>(p)));
    operand!(RegOutTriple, R, |p, S| R::of_operand(read_signed::<S>(p)));
    operand!(RegOutPair, R, |p, S| R::of_operand(read_signed::<S>(p)));
    operand!(RegList, RList, |p, S| RList(read_signed::<S>(p) as isize));
    operand!(
        RegOutList,
        RList,
        |p, S| RList(read_signed::<S>(p) as isize)
    );
    operand!(RegCount, Count, |p, S| Count(read_unsigned::<S>(p)));
    operand!(Imm, i32, |p, S| read_signed::<S>(p));
    operand!(UImm, u32, |p, S| read_unsigned::<S>(p));
    operand!(Const, K, |p, S| K(read_unsigned::<S>(p)));
    operand!(Slot, FSlot, |p, S| FSlot(read_unsigned::<S>(p)));
    operand!(CtxSlot, CSlot, |p, S| CSlot(read_unsigned::<S>(p)));
    operand!(CtxDepth, Depth, |p, S| Depth(read_unsigned::<S>(p)));
    operand!(JumpFwd, Fwd, |p, S| Fwd(read_unsigned::<S>(p)));
    operand!(JumpBack, Back, |p, S| Back(read_unsigned::<S>(p)));
    operand!(Flag8, u8, |p, S| *p);
    operand!(Flag16, u16, |p, S| u16::from_le_bytes(
        p.cast::<[u8; 2]>().read()
    ));
    operand!(Runtime, RtId, |p, S| RtId(u16::from_le_bytes(
        p.cast::<[u8; 2]>().read()
    )));
    operand!(TypeOfLiteral, TyLit, |p, S| TyLit(*p));
}

/// Decodes the operands of the instruction at `$pc` (prefix included) at scale `$S`.
/// Evaluates to `(instruction length, (operands..))`. Must run inside `unsafe`.
macro_rules! decode {
    ($S:ty, $pc:expr; $($oname:ident : $okind:ident),*) => {{
        let mut at = <$S as $crate::interp::dsl::Scale>::PREFIX + 1;
        $(
            let $oname = <$crate::interp::dsl::kind::$okind as $crate::interp::dsl::Operand>
                ::read::<$S>($pc.add(at));
            at += <$crate::interp::dsl::kind::$okind as $crate::interp::dsl::Operand>::size::<$S>();
        )*
        (at, ($($oname,)*))
    }};
}
pub(crate) use decode;

// ---- handler signature rule (H15) ----------------------------------------------------------

/// A handler argument that fits in one integer register.
pub(crate) trait RegArg {}
impl RegArg for u64 {}
impl<T> RegArg for *const T {}
impl<T> RegArg for *mut T {}

/// Implemented only for handler types with at most 4 register-wide arguments, the first being
/// the context reference. Win64 passes 4 integer arguments in registers; a 5th goes on the
/// stack and can break the sibling call (RK25).
pub(crate) trait AtMostFourRegArgs {}
#[cfg(not(target_arch = "x86_64"))]
impl<C, A: RegArg, B: RegArg, D: RegArg, Ret: RegArg> AtMostFourRegArgs
    for for<'a> unsafe fn(&'a mut C, A, B, D) -> Ret
{
}
#[cfg(all(target_arch = "x86_64", panic = "unwind"))]
impl<C, A: RegArg, B: RegArg, D: RegArg, Ret: RegArg> AtMostFourRegArgs
    for for<'a> unsafe extern "sysv64-unwind" fn(&'a mut C, A, B, D) -> Ret
{
}
#[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
impl<C, A: RegArg, B: RegArg, D: RegArg, Ret: RegArg> AtMostFourRegArgs
    for for<'a> unsafe extern "sysv64" fn(&'a mut C, A, B, D) -> Ret
{
}

/// Defines a handler (`fn name(cx, pc, fp, acc) { body }`, an `unsafe fn` of type
/// [`crate::interp::Handler`]) with the handler ABI of the target. x86-64: `extern
/// "sysv64-unwind"` on every OS, so Win64 handlers get the SysV register set (rsi, rdi and
/// xmm6-xmm15 are not callee-saved there) and save fewer registers on entry. Other targets: the
/// Rust ABI. `-unwind` keeps a panic (a VM bug) unwinding as with the Rust ABI. With `panic =
/// "abort"` (the release profile, H23) the ABI is plain `sysv64`: nothing unwinds there, and a
/// call to an `-unwind` function from abort code gets an abort landing pad, which turns every
/// sibling call into a call + return (disasm-check: 50 of 282 tail jumps).
macro_rules! handler {
    ( $(#[$($m:tt)*])* $vis:vis fn $name:ident($cx:ident, $pc:ident, $fp:ident, $acc:ident)
      $body:block ) => {
        #[cfg(all(target_arch = "x86_64", panic = "unwind"))]
        $(#[$($m)*])*
        $vis unsafe extern "sysv64-unwind" fn $name(
            $cx: &mut $crate::interp::Cx,
            $pc: *const u8,
            $fp: *mut u64,
            $acc: u64,
        ) -> u64 $body

        #[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
        $(#[$($m)*])*
        $vis unsafe extern "sysv64" fn $name(
            $cx: &mut $crate::interp::Cx,
            $pc: *const u8,
            $fp: *mut u64,
            $acc: u64,
        ) -> u64 $body

        #[cfg(not(target_arch = "x86_64"))]
        $(#[$($m)*])*
        $vis unsafe fn $name(
            $cx: &mut $crate::interp::Cx,
            $pc: *const u8,
            $fp: *mut u64,
            $acc: u64,
        ) -> u64 $body
    };
}
pub(crate) use handler;

const fn assert_handler_sig<T: AtMostFourRegArgs>() {}
const _: () = assert_handler_sig::<crate::interp::Handler>();

/// Debug builds have no tail-call optimization, so sibling dispatch grows the native stack by
/// one frame per instruction. Stop with a clear panic before the guard page.
///
/// The floor is `DEBUG_SLACK` below `native_limit`: a host call or JS entry that fails the
/// `native_limit` check throws a RangeError, and the handlers that unwind it need some stack
/// below that limit. `native_margin` is at least 128 KiB, so the floor stays at least
/// 64 KiB above the low end of the stack (room for the panic itself).
#[cfg(debug_assertions)]
#[inline(always)]
pub(crate) fn debug_native_stack_check(cx: &crate::interp::Cx) {
    const DEBUG_SLACK: usize = 64 << 10;
    assert!(
        ep9_platform::stack_pointer() > cx.rt().native_limit - DEBUG_SLACK,
        "ep9: the {:?} dispatch ran out of native stack (debug builds have no tail calls; \
         use Dispatch::Match)",
        cx.dispatch
    );
}

// ---- (b) and (c): threaded handlers --------------------------------------------------------

/// The `Flow::Record` arm of a threaded fast handler. (b) (`return`): a tail call of
/// [`record_next`] with the handler's state (the instruction's own pc) and the record's bits;
/// its const parameter is the instruction's [`slot_place`] (the slot operand's offset and the
/// instruction length), so the handler holds no value for the slot: `record_next` reads the
/// slot operand at its constant offset and finds the next pc. (c) (`become` needs the same
/// signature): records
/// inline and continues at the next pc. The `ics_only` expansions (MODES-D11, MODES-D19; M5-P3
/// PROFILE6) drop the record: (b) tail-calls [`skip_next`] (no record, the next pc), (c)
/// continues at the next pc. Their fast handlers have no record code; the bits are dead there.
///
/// **The no-change test (M8-P1 RECCOST2).** In a `full` (b) handler the arm first runs
/// `profile::adds_bit` (the test of `profile::record`: the vector through the frame's
/// FunctionInfo, then the slot's value half; no store). Only a record that adds a bit tail-calls
/// [`record_next`], which tests again and stores it, so every slot gets the same bits (FACT_SCHEMA
/// 2). A record with no new bit tail-calls [`skip_next`], as the `ics_only` arm does: no call of
/// `record_next`, and the handler's own dispatch stays apart from this arm (an inline dispatch
/// here made LLVM merge it with the int32 dispatch: one more `jmp` on the int32 path of `Add`
/// on x86-64). x86-64: the test is about 11 instructions and `skip_next` 3, where the call took
/// 18 (`record_next` 16 and the jump); no fast handler saves a register on entry for it (the
/// slot operand is a volatile read, so LLVM does not load it at the handler entry). Three
/// opcodes keep the plain tail call: with the test, x86-64 `Div` and `DivSmi` got 2 more
/// instructions on their int32 path (LLVM merged two dispatch tails), and aarch64
/// `ForInPrepare` built a frame on entry. Of the `Flow::RecordPair` arms only `TestEqual` has a
/// test (a pair form, M8-P5 LEVER-8): the whole `profile::compare_bits` of a pair is too much
/// code for a fast handler ([`record_pair_exit`]).
macro_rules! record_exit {
    (return, ics_only, $name:ident, $st:ident, $r:ident) => {{
        let _ = $r;
        $crate::interp::dsl::skip_exit!($name, $st)
    }};
    (become, ics_only, $name:ident, $st:ident, $r:ident) => {{
        let _ = $r;
        $st.next
    }};
    (return, full, Div, $st:ident, $r:ident) => {{
        $crate::interp::dsl::record_exit!(@call Div, $st, $r)
    }};
    (return, full, DivSmi, $st:ident, $r:ident) => {{
        $crate::interp::dsl::record_exit!(@call DivSmi, $st, $r)
    }};
    (return, full, ForInPrepare, $st:ident, $r:ident) => {{
        $crate::interp::dsl::record_exit!(@call ForInPrepare, $st, $r)
    }};
    (return, full, $name:ident, $st:ident, $r:ident) => {{
        const PLACE: u64 = $crate::interp::dsl::slot_place(ep9_bytecode::Opcode::$name);
        // SAFETY: `pc` is this one-byte-scale instruction of verified code; its one-byte slot
        // operand is at `PLACE & 0xFF` (`slot_place`). A volatile read, so LLVM does not move
        // it to the handler entry, where it would hold a register on every path.
        let slot = unsafe { core::ptr::read_volatile($st.pc.add((PLACE & 0xFF) as usize)) };
        // The no-change test (M8-P1 RECCOST2): no bit is new, so no record; the tail call of
        // `skip_next` (as `ics_only`), not the handler's own dispatch, so LLVM does not merge
        // this arm into the dispatch of the int32 paths.
        if !$crate::profile::adds_bit(
            &$st,
            $crate::interp::dsl::FSlot(u32::from(slot)),
            $r.bits() as u32,
        ) {
            $crate::interp::dsl::skip_exit!($name, $st)
        }
        $crate::interp::dsl::record_exit!(@call $name, $st, $r)
    }};
    (become, full, $name:ident, $st:ident, $r:ident) => {{
        $crate::profile::record(&$st, $r);
        $st.next
    }};
    (@call $name:ident, $st:ident, $r:ident) => {{
        let St {
            cx, pc, fp, acc, ..
        } = $st;
        // SAFETY: `pc` is this one-byte-scale instruction of verified code in the live frame
        // `fp`; `slot_place` gives its slot operand and its length.
        unsafe {
            return $crate::interp::dsl::record_next::<
                { $crate::interp::dsl::slot_place(ep9_bytecode::Opcode::$name) },
            >(cx, pc, fp, acc, $r.bits());
        }
    }};
}
pub(crate) use record_exit;

/// The record arms of an `ics_only` sibling handler: a tail call of [`skip_next`] with the
/// handler's state and the opcode (one copy per opcode, M8-P5 LEVER-8), no record.
macro_rules! skip_exit {
    ($name:ident, $st:ident) => {{
        let St {
            cx, pc, fp, acc, ..
        } = $st;
        // SAFETY: `pc` is this one-byte-scale instruction of verified code in the live frame
        // `fp`; its opcode is `$name`, so `skip_next` finds its length.
        unsafe {
            return $crate::interp::dsl::skip_next::<{ ep9_bytecode::Opcode::$name as u8 }>(
                cx, pc, fp, acc,
            );
        }
    }};
}
pub(crate) use skip_exit;

/// The `Flow::RecordPair` arm of a threaded fast handler: as [`record_exit`], with the operand
/// pair as the last two arguments of [`record_pair_next`] and the opcode as its const
/// parameter. `ics_only`: no record, as in [`record_exit`].
///
/// **The pair no-change test (M8-P5 LEVER-8).** `TestEqual` gives a pair only with null or
/// undefined on a side (`interp/ops.rs`). The bits of such a pair need one kind read at most
/// (`profile::nullish_pair_bits`), so its `full` (b) arm finds them and runs the test of
/// `profile::adds_bit` (no store): with no new bit it tail-calls [`skip_next`], as
/// [`record_exit`] does; with a new bit it tail-calls [`record_next`] with those bits, which
/// tests again and stores them (`profile::record`), so every slot gets the same bits as
/// `profile::record_pair` gives (FACT_SCHEMA 2). A pair with no nullish side (none from
/// `TestEqual` today) takes [`record_pair_next`]. The other opcodes keep the plain tail call:
/// `TestEqualStrict` gives pairs of 2 classes (`ops::cell_pair_flow` has the others): too much code.
macro_rules! record_pair_exit {
    (return, ics_only, $name:ident, $st:ident, $p:ident) => {{
        let _ = $p;
        $crate::interp::dsl::skip_exit!($name, $st)
    }};
    (become, ics_only, $name:ident, $st:ident, $p:ident) => {{
        let _ = $p;
        $st.next
    }};
    (return, full, TestEqual, $st:ident, $p:ident) => {{
        const PLACE: u64 = $crate::interp::dsl::slot_place(ep9_bytecode::Opcode::TestEqual);
        let (l, r) = $p.operands();
        if let Some(bits) = $crate::profile::nullish_pair_bits(l, r) {
            // SAFETY: as in `record_exit`: the one-byte slot operand is at `PLACE & 0xFF`. A
            // volatile read, so LLVM does not move it to the handler entry.
            let slot = unsafe { core::ptr::read_volatile($st.pc.add((PLACE & 0xFF) as usize)) };
            // The pair no-change test: no new bit, so no record; the tail call of `skip_next`.
            if !$crate::profile::adds_bit(
                &$st,
                $crate::interp::dsl::FSlot(u32::from(slot)),
                bits,
            ) {
                $crate::interp::dsl::skip_exit!(TestEqual, $st)
            }
            // A new bit: the record of these bits (`record_next`, as for a `Flow::Record`), so
            // the pair is dead here and the handler needs no more registers.
            let rec = $crate::profile::Rec::new($crate::interp::dsl::FSlot(u32::from(slot)), bits);
            $crate::interp::dsl::record_exit!(@call TestEqual, $st, rec)
        }
        $crate::interp::dsl::record_pair_exit!(@call TestEqual, $st, l, r)
    }};
    (return, full, $name:ident, $st:ident, $p:ident) => {{
        let (l, r) = $p.operands();
        $crate::interp::dsl::record_pair_exit!(@call $name, $st, l, r)
    }};
    (become, full, $name:ident, $st:ident, $p:ident) => {{
        $crate::profile::record_pair(&$st, $p);
        $st.next
    }};
    (@call $name:ident, $st:ident, $l:ident, $r:ident) => {{
        let St {
            cx, pc, fp, acc, ..
        } = $st;
        // SAFETY: as in `record_exit`: `pc` is this one-byte-scale instruction of verified
        // code in the live frame `fp`, and its opcode is `$name`.
        unsafe {
            return $crate::interp::dsl::record_pair_next::<
                { ep9_bytecode::Opcode::$name as u8 },
            >(cx, pc, fp, acc, $l, $r);
        }
    }};
}
pub(crate) use record_pair_exit;

/// The `Flow::JumpRecordCall` arm of a threaded fast handler: (b) tail-calls
/// [`record_call_next`] with the callee's state (the handler signature: the target pc, the new
/// frame) and the slot place of the caller's instruction as its const parameter; (c) records
/// inline and jumps. `ics_only`: no record, the jump to the callee.
macro_rules! record_call_exit {
    ($tail:tt, ics_only, $name:ident, $st:ident, $t:ident, $s:ident) => {{
        let _ = $s;
        $t
    }};
    (return, full, $name:ident, $st:ident, $t:ident, $s:ident) => {{
        let St { cx, fp, acc, .. } = $st;
        // SAFETY: `fp` is the frame `call_fast` pushed and `$t` its first pc (or a VM stub);
        // its return pc is the next instruction of the caller.
        unsafe {
            return $crate::interp::dsl::record_call_next::<
                { $crate::interp::dsl::slot_back(ep9_bytecode::Opcode::$name) as usize },
            >(cx, $t, fp, acc);
        }
    }};
    (become, full, $name:ident, $st:ident, $t:ident, $s:ident) => {{
        $crate::profile::record_call_pushed(&$st, $s);
        $t
    }};
}
pub(crate) use record_call_exit;

/// Defines [`record_call_next`] with the handler ABI (`handler!`) and a const parameter.
macro_rules! record_call_next_fn {
    ($($abi:literal => $cfg:meta;)*) => {$(
        /// The record of a `Flow::JumpRecordCall` (sibling expansion): reads the caller's
        /// Call slot operand `BACK` bytes before the return pc of the new frame `fp`, runs
        /// `profile::record_call_pushed`, then dispatches `pc` in the new frame. It has the
        /// handler signature (it gets the callee's state) but is not in the table;
        /// `cargo xtask disasm-check` follows the jump to it as part of the handler.
        ///
        /// # Safety
        /// `fp` is the frame `call_fast` just pushed, `pc` the instruction (or VM stub) the
        /// dispatch runs next in it, and the caller's instruction ends at the frame's return
        /// pc with a one-byte slot operand `BACK` bytes before it.
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn record_call_next<const BACK: usize>(
            cx: &mut $crate::interp::Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            #[cfg(debug_assertions)]
            debug_native_stack_check(cx);
            debug_assert!(BACK != 0, "Flow::JumpRecordCall from an opcode without a slot operand");
            // SAFETY: caller contract: the return pc slot of the new frame holds the caller's
            // next instruction as a native word.
            let ret = crate::frame::native_ptr::<u8>(unsafe {
                *fp.offset(crate::frame::slot::RETURN_PC)
            });
            // SAFETY: caller contract.
            let slot = FSlot(u32::from(unsafe { *ret.sub(BACK) }));
            // SAFETY: caller contract (`St::new`: `pc` is an instruction start of `fp`).
            let st = unsafe { crate::interp::St::new(cx, pc, fp, acc, pc) };
            $crate::profile::record_call_pushed(&st, slot);
            let crate::interp::St { cx, fp, acc, .. } = st;
            // SAFETY: `pc` is an instruction start of verified code or a VM stub.
            let h = cx.table[unsafe { *pc } as usize];
            // SAFETY: the table holds handlers of the sibling expansion; the state is valid.
            unsafe { h(cx, pc, fp, acc) }
        }
    )*};
}

record_call_next_fn! {
    "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
    "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
    "Rust" => not(target_arch = "x86_64");
}

/// For an opcode with a feedback slot operand, at one-byte scale (no prefix): the operand's
/// offset from the opcode byte (bits 0-7) and the instruction length (bits 8-15), for
/// [`record_next`] and [`record_pair_next`]. 0 for an opcode without one (it never returns a
/// record flow).
pub(crate) const fn slot_place(op: ep9_bytecode::Opcode) -> u64 {
    let info = op.info();
    let mut i = 0;
    while i < info.operands.len() {
        if matches!(info.operands[i].kind, OperandKind::Slot) {
            assert!(info.operands[i].kind.size(OperandScale::Single) == 1);
            let off = info.operand_offset(i, OperandScale::Single);
            let len = info.size(OperandScale::Single);
            assert!(off < 256 && len < 256);
            return (off | (len << 8)) as u64;
        }
        i += 1;
    }
    0
}

/// For an opcode with a feedback slot operand: the distance in bytes from the operand to the
/// end of the instruction at one-byte scale (no prefix), so [`record_call_next`] finds it from
/// the return pc. 0 for an opcode without one.
pub(crate) const fn slot_back(op: ep9_bytecode::Opcode) -> u64 {
    let info = op.info();
    let mut i = 0;
    while i < info.operands.len() {
        if matches!(info.operands[i].kind, OperandKind::Slot) {
            assert!(info.operands[i].kind.size(OperandScale::Single) == 1);
            let back =
                info.size(OperandScale::Single) - info.operand_offset(i, OperandScale::Single);
            return back as u64;
        }
        i += 1;
    }
    0
}

/// Defines [`record_next`] with the ABI of the handlers (`handler!`) plus a 5th integer
/// argument, which every handler ABI passes in a register (SysV: r8; AArch64: x4), so the
/// handler's tail call to it stays a sibling call.
macro_rules! record_next_fn {
    ($($abi:literal => $cfg:meta;)*) => {$(
        /// The record of a `Flow::Record` (sibling expansion): runs `profile::record` for the
        /// frame `fp`, then dispatches the next instruction as the handler would have.
        /// Out of line (a fast handler reaches it by a tail call), so on x86-64 the record's
        /// registers are saved here, not on entry to every handler that may record
        /// (M4-P1 PROFILE-X64). One copy per `PLACE` (M7-P2 RECCOST): the slot operand's
        /// offset and the instruction length are constants, so it decodes no word (x86-64: 16
        /// instructions on the path that adds no bit, 22 before). Since M8-P1 RECCOST2 a
        /// handler tail-calls it only for a record that adds a bit, except `Div`, `DivSmi` and
        /// `ForInPrepare` ([`record_exit`]). `cargo xtask disasm-check` follows the jump to it
        /// as part of the handler.
        ///
        /// # Safety
        /// `pc` is an instruction of verified code at one-byte scale in the live top frame
        /// `fp`, `PLACE` is its `slot_place`, and `bits` is a `profile::Rec::bits`.
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn record_next<const PLACE: u64>(
            cx: &mut $crate::interp::Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
            bits: u64,
        ) -> u64 {
            #[cfg(debug_assertions)]
            debug_native_stack_check(cx);
            let (off, len) = ((PLACE & 0xFF) as usize, ((PLACE >> 8) & 0xFF) as usize);
            debug_assert!(off != 0, "Flow::Record from an opcode without a slot operand");
            #[cfg(test)]
            exit_count::RECORD.with(|n| n.set(n.get() + 1));
            // SAFETY: caller contract: the one-byte slot operand is at `pc + off` and the
            // instruction is `len` bytes long, in verified code.
            let (slot, next) = unsafe { (u32::from(*pc.add(off)), pc.add(len)) };
            let slot = $crate::interp::dsl::FSlot(slot);
            // SAFETY: caller contract (`St::new`: `next` is an instruction start of `fp`).
            let st = unsafe { crate::interp::St::new(cx, next, fp, acc, next) };
            $crate::profile::record(&st, $crate::profile::Rec::new(slot, bits as u32));
            let crate::interp::St { cx, fp, acc, .. } = st;
            // SAFETY: `next` is an instruction start of verified code.
            let h = cx.table[unsafe { *next } as usize];
            // SAFETY: the table holds handlers of the sibling expansion; the state is valid.
            unsafe { h(cx, next, fp, acc) }
        }
    )*};
}

/// Defines [`record_pair_next`] as [`record_next_fn`] does `record_next`, with 6 integer
/// arguments (SysV: rdi, rsi, rdx, rcx, r8, r9; AArch64: x0-x5), all in registers.
macro_rules! record_pair_next_fn {
    ($($abi:literal => $cfg:meta;)*) => {$(
        /// The record of a `Flow::RecordPair` (sibling expansion): `profile::record_compare`
        /// of the pair `l`, `r` for the slot operand of the instruction at `pc` (its opcode
        /// byte is `OP`; the slot place is the opcode's `slot_place`), then the dispatch of the
        /// next instruction. Out of line for the reason of `record_next`. One copy per opcode
        /// (M8-P5 LEVER-8), as [`skip_next`]: its dispatch jump is a jump site of its own.
        ///
        /// # Safety
        /// `pc` is an instruction of verified code at one-byte scale in the live top frame
        /// `fp`, and `OP` is its opcode byte.
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn record_pair_next<const OP: u8>(
            cx: &mut $crate::interp::Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
            l: u64,
            r: u64,
        ) -> u64 {
            #[cfg(debug_assertions)]
            debug_native_stack_check(cx);
            distinct_copy::<OP>();
            let place = const { slot_place(opcode_of(OP)) };
            let (off, len) = ((place & 0xFF) as usize, ((place >> 8) & 0xFF) as usize);
            debug_assert!(off != 0, "Flow::RecordPair from an opcode without a slot operand");
            #[cfg(test)]
            exit_count::RECORD_PAIR.with(|n| n.set(n.get() + 1));
            // SAFETY: caller contract.
            let (slot, next) = unsafe { (u32::from(*pc.add(off)), pc.add(len)) };
            let slot = $crate::interp::dsl::FSlot(slot);
            // SAFETY: caller contract (`St::new`: `next` is an instruction start of `fp`).
            let st = unsafe { crate::interp::St::new(cx, next, fp, acc, next) };
            $crate::profile::record_pair(&st, $crate::profile::Pair::new(slot, l, r));
            let crate::interp::St { cx, fp, acc, .. } = st;
            if const { looks_ahead(opcode_of(OP)) } {
                // `next` follows the test `OP`, whose boolean is `acc`.
                branch_ahead!(return, cx, next, fp, acc);
            }
            // SAFETY: `next` is an instruction start of verified code.
            let h = cx.table[unsafe { *next } as usize];
            // SAFETY: the table holds handlers of the sibling expansion; the state is valid.
            unsafe { h(cx, next, fp, acc) }
        }
    )*};
}

record_pair_next_fn! {
    "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
    "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
    "Rust" => not(target_arch = "x86_64");
}

record_next_fn! {
    "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
    "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
    "Rust" => not(target_arch = "x86_64");
}

/// Defines [`skip_next`] with the handler ABI (`handler!`) and a const parameter.
macro_rules! skip_next_fn {
    ($($abi:literal => $cfg:meta;)*) => {$(
        /// The `Flow::Record` and `Flow::RecordPair` arms of an `ics_only` sibling expansion
        /// (MODES-D11), and of a `full` one with no new bit (M8-P1 RECCOST2, M8-P5 LEVER-8):
        /// no record, the dispatch of the next instruction (the opcode `OP` at `pc` gives its
        /// length). Out of line, as [`record_next`] is for the `full` table, so a fast handler
        /// keeps the shape of its `full` twin: LLVM does not merge a rare record path (a double
        /// result, a compare of two non-int32 values) into the int32 path with selects, which
        /// cost the int32 path a few instructions (t0-loop +1.9% on M5-P3 a64 before this
        /// helper). `cargo xtask disasm-check` follows the jump to it as part of the handler.
        ///
        /// **One copy per opcode (M8-P5 LEVER-8, S0 C5).** Up to M8-P4 there was one copy per
        /// length: every opcode of one length shared its dispatch jump, which a branch
        /// predictor keys by its address, so the next handlers of all those opcodes mixed at
        /// one jump (x86-64 cachegrind, 51e20683: `skip_next::<3>` 11.8% of the indirect
        /// mispredicts of navier-stokes, 5.9% of raytrace). With `OP` each opcode has its own copy,
        /// so its own jump where the linker keeps the copies (an ELF link; the win64 release link
        /// folds them: [`distinct_copy`]). The instructions stay the same (3 on x86-64).
        ///
        /// # Safety
        /// `pc` is an instruction of verified code at one-byte scale in the live top frame
        /// `fp`, and `OP` is its opcode byte.
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn skip_next<const OP: u8>(
            cx: &mut $crate::interp::Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            #[cfg(debug_assertions)]
            debug_native_stack_check(cx);
            distinct_copy::<OP>();
            // SAFETY: caller contract: the next instruction starts `one_byte_len` of the
            // opcode `OP` bytes after `pc`.
            let next = unsafe { pc.add(const { one_byte_len(opcode_of(OP)) }) };
            if const { looks_ahead(opcode_of(OP)) } {
                // `next` follows the test `OP`, whose boolean is `acc`.
                branch_ahead!(return, cx, next, fp, acc);
            }
            // SAFETY: `next` is an instruction start of verified code.
            let h = cx.table[unsafe { *next } as usize];
            // SAFETY: the table holds handlers of the sibling expansion; the state is valid.
            unsafe { h(cx, next, fp, acc) }
        }
    )*};
}

skip_next_fn! {
    "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
    "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
    "Rust" => not(target_arch = "x86_64");
}

/// The instruction length of `op` at one-byte scale, for [`skip_next`].
pub(crate) const fn one_byte_len(op: ep9_bytecode::Opcode) -> usize {
    op.info().size(OperandScale::Single)
}

/// The opcode of the byte `op`, for the const parameters of [`skip_next`] and
/// [`record_pair_next`] (an opcode byte: `Opcode::$name as u8`). Const evaluation fails for a
/// byte that is no opcode.
pub(crate) const fn opcode_of(op: u8) -> ep9_bytecode::Opcode {
    match ep9_bytecode::Opcode::from_u8(op) {
        Some(o) => o,
        None => panic!("not an opcode byte"),
    }
}

/// Keeps the copies of a helper that differ only in the const parameter `OP` apart (the
/// copies of one length of [`skip_next`], of one slot place of [`record_pair_next`]): the same
/// code in two functions makes LLVM merge them (MergeFunctions, on in optimized builds: the
/// x86-64 cross build without this gave `TestEqualStrict` the `record_pair_next` copy of
/// `TestEqual`), and then the opcodes would share one dispatch jump again. An `asm!` block
/// whose text is an assembler comment that names `OP` (no instruction; no register, memory,
/// stack or flag), so the copies differ in LLVM IR only: win64 link /OPT:ICF folds them again.
#[inline(always)]
pub(crate) fn distinct_copy<const OP: u8>() {
    // SAFETY: the template is a comment only: no instruction, no operand.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!(
            "# ep9 copy {op}",
            op = const OP,
            options(nomem, nostack, preserves_flags)
        );
    }
    // SAFETY: as above.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        core::arch::asm!(
            "// ep9 copy {op}",
            op = const OP,
            options(nomem, nostack, preserves_flags)
        );
    }
}

/// Test builds only: the runs of [`record_next`] and [`record_pair_next`] on this thread, for
/// the tests of the no-change exits (M8-P5 LEVER-8: a `TestEqual` pair with no new bit runs
/// neither).
#[cfg(test)]
pub(crate) mod exit_count {
    use core::cell::Cell;
    thread_local! {
        /// The runs of `record_next`.
        pub(crate) static RECORD: Cell<u32> = const { Cell::new(0) };
        /// The runs of `record_pair_next`.
        pub(crate) static RECORD_PAIR: Cell<u32> = const { Cell::new(0) };
    }
}

/// The cold handler of opcode `$name` in an [`expand_threaded`] expansion. `full`: the cold
/// body (`ops::<Name>::cold`), then the dispatch. `ics_only`: a tail jump to the cold handler
/// of the `full` table of the same `$tail` (`interp::sibling` or `interp::tail`): the cold
/// bodies are the same code in both modes (their record hooks ask the function,
/// `profile::records_at`), so the `ics_only` table adds no copy of them.
macro_rules! cold_handler {
    ([$tail:tt, $exp:literal, full] $name:ident ($($oname:ident : $okind:ident),*)) => {
        $crate::interp::dsl::handler! {
            /// Cold path of the opcode with the same name.
            ///
            /// # Safety
            /// As for the fast handler, which is the only caller.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__", stringify!($name), "_cold"))]
            #[cold]
            #[inline(never)]
            #[allow(non_snake_case, unused_mut, unused_variables, unused_unsafe)]
            pub(crate) fn $name(cx, pc, fp, acc) {
                // SAFETY: as in the fast handler.
                let (len, ($($oname,)*)) = unsafe {
                    $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                };
                // SAFETY: as in the fast handler.
                let mut st = unsafe { St::new(cx, pc, fp, acc, pc.add(len)) };
                let next = match $crate::interp::ops::cold_of_t0!($name, st; $($oname),*) {
                    Done::Next => st.next,
                    Done::Jump(t) => t,
                };
                let St { cx, fp, acc, .. } = st;
                // SAFETY: as in the fast handler.
                let h = cx.table[unsafe { *next } as usize];
                // SAFETY: as in the fast handler.
                unsafe { $tail h(cx, next, fp, acc) }
            }
        }
    };
    ([return, $exp:literal, ics_only] $name:ident ($($oname:ident : $okind:ident),*)) => {
        $crate::interp::dsl::cold_handler!(@forward [return, $exp] $name, $crate::interp::sibling::cold::$name);
    };
    ([become, $exp:literal, ics_only] $name:ident ($($oname:ident : $okind:ident),*)) => {
        $crate::interp::dsl::cold_handler!(@forward [become, $exp] $name, $crate::interp::tail::cold::$name);
    };
    (@forward [$tail:tt, $exp:literal] $name:ident, $full:path) => {
        $crate::interp::dsl::handler! {
            /// Cold path of the opcode with the same name: the cold handler of the `full`
            /// table (the same state; it dispatches through `cx.table`, so it continues in
            /// this table).
            ///
            /// # Safety
            /// As for the fast handler, which is the only caller.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__", stringify!($name), "_cold"))]
            #[cold]
            #[inline(never)]
            #[allow(non_snake_case)]
            pub(crate) fn $name(cx, pc, fp, acc) {
                // SAFETY: the same handler contract.
                unsafe { $tail $full(cx, pc, fp, acc) }
            }
        }
    };
}
pub(crate) use cold_handler;

/// One handler per opcode, one cold handler per cold block, the `Exit`, `BadOpcode` and
/// `ConstructReturn` handlers, and the dispatch `TABLE`. `$tail` is `return` (sibling call,
/// checked by `cargo xtask disasm-check`) or `become` (guaranteed, nightly).
///
/// `$mode` is the type-feedback mode of the table (MODES-D11; M5-P3 PROFILE6):
///
/// | `$mode` | Fast handlers | Cold handlers |
/// |---|---|---|
/// | `full` | `Flow::Record`, `RecordPair`, `JumpRecordCall` run the profile record ([`record_exit`]) | the cold bodies ([`cold_handler`]) |
/// | `ics_only` | the same arms continue with no record (sibling: a tail call of [`skip_next`]): no `profile.rs` record code in a fast handler; `GetKeyedProperty` runs its fast body with the per-table const `RECORDS` false ([`fast_body`]), so its Array hit runs no window test | one tail jump to the cold handler of the `full` table of the same `$tail` ([`cold_handler`]) |
///
/// The record hooks of the cold bodies are `ops.rs` code that both tables share, so they ask
/// the function themselves (`profile::records_at`, on the cold path only). Every expansion
/// has the same handler count (`ep9_vm::internals::THREADED_HANDLERS`, the
/// `cargo xtask disasm-check --expect` value).
macro_rules! expand_threaded {
    ( [$tail:tt, $exp:literal, $mode:ident]
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        $( $crate::interp::dsl::handler! {
            $(#[$doc])*
            ///
            /// # Safety
            /// Only the dispatch table calls this, with the state `interp::run` set up: `pc`
            /// is this opcode in verified code of the live top frame `fp`.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__", stringify!($name)))]
            #[allow(non_snake_case, unused_mut, unused_variables, unused_unsafe, unreachable_code)]
            pub(crate) fn $name(cx, pc, fp, acc) {
                // The arm head: the debug stack check, and the `tier-stats` count (T1 S4b).
                $crate::interp::dsl::arm_head(cx);
                // SAFETY: the verifier checked every operand of this instruction (registers in
                // the frame, indexes in their tables, jump targets on instruction starts).
                let (len, ($($oname,)*)) = unsafe {
                    $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                };
                // SAFETY: as above; a verified function never falls off its end.
                let mut st = unsafe { St::new(cx, pc, fp, acc, pc.add(len)) };
                let next: *const u8 = $crate::interp::ops::if_cold!($name {
                    match $crate::interp::dsl::fast_body!($tail, $mode, $name, st; $($oname),*) {
                        Flow::Next => st.next,
                        Flow::Jump(t) => t,
                        Flow::Cold => {
                            let St { cx, pc, fp, acc, .. } = st;
                            // SAFETY: the cold handler takes the same state as this one.
                            unsafe { $tail cold::$name(cx, pc, fp, acc) }
                        }
                        Flow::Record(r) => $crate::interp::dsl::record_exit!($tail, $mode, $name, st, r),
                        Flow::RecordPair(p) => {
                            $crate::interp::dsl::record_pair_exit!($tail, $mode, $name, st, p)
                        }
                        Flow::JumpRecordCall(t, s) => {
                            $crate::interp::dsl::record_call_exit!($tail, $mode, $name, st, t, s)
                        }
                    }
                } else {
                    match $crate::interp::ops::$name::fast(&mut st, $($oname),*) {
                        Done::Next => st.next,
                        Done::Jump(t) => t,
                    }
                });
                let St { cx, fp, acc, .. } = st;
                $crate::interp::dsl::branch_ahead_of!($tail, $name, cx, next, fp, acc);
                let to = $crate::interp::dsl::dispatch_pc_of!($name, next);
                // SAFETY: `to` is an instruction start of verified code or a VM stub.
                let h = cx.table[unsafe { *to } as usize];
                // SAFETY: the table holds handlers of this expansion; the state is valid.
                unsafe { $tail h(cx, to, fp, acc) }
            }
        } )*

        /// Cold handlers: one per opcode with a cold block (runtime calls live here).
        pub(crate) mod cold {
            #[allow(unused_imports)]
            use super::*;
            $(
                $crate::interp::ops::if_cold!($name {
                    $crate::interp::dsl::cold_handler!(
                        [$tail, $exp, $mode] $name ($($oname: $okind),*)
                    );
                } else {});
            )*
        }

        $crate::interp::dsl::handler! {
            /// Leaves the dispatch: returns the accumulator (0 = exception pending) to Rust.
            ///
            /// # Safety
            /// Only the dispatch table calls this.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__exit__Exit"))]
            #[allow(unused_variables)]
            fn exit(cx, pc, fp, acc) {
                acc
            }
        }

        $crate::interp::dsl::handler! {
            /// A byte that is no opcode (a VM bug: the verifier accepts defined opcodes only).
            ///
            /// # Safety
            /// Only the dispatch table calls this.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__exit__BadOpcode"))]
            #[allow(unused_variables)]
            fn bad_opcode(cx, pc, fp, acc) {
                $crate::interp::slow::bad_opcode(cx, fp, pc)
            }
        }

        $crate::interp::dsl::handler! {
            /// The `[[Construct]]` result check of a construct stub frame (H14).
            ///
            /// # Safety
            /// Only the dispatch table calls this, with `fp` a construct stub frame.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__ConstructReturn"))]
            #[allow(unused_variables)]
            fn construct_return(cx, pc, fp, acc) {
                // SAFETY: caller contract.
                if unsafe { $crate::interp::construct_throws(fp, acc) } {
                    // SAFETY: the same handler contract.
                    unsafe { $tail construct_return_throw(cx, pc, fp, acc) }
                }
                // SAFETY: caller contract; `construct_throws` is false, so no throw.
                let (next, fp, acc) = unsafe { $crate::interp::construct_result(fp, acc) };
                // SAFETY: `next` is the caller's next instruction.
                let h = cx.table[unsafe { *next } as usize];
                // SAFETY: as in the opcode handlers.
                unsafe { $tail h(cx, next, fp, acc) }
            }
        }

        $crate::interp::dsl::handler! {
            /// The cold block of `ConstructReturn` (H15 "Cold blocks"): the throw of a derived
            /// constructor's result that is not an object. No `ep9h__` symbol, and not in the table;
            /// `cargo xtask disasm-check` follows the tail jump to it. Not `#[cold]`: on x86-64 ELF
            /// that puts it in `.text.unlikely`, where `disasm-check` does not follow the jump.
            ///
            /// # Safety
            /// Only `construct_return` calls this, with its arguments.
            #[inline(never)]
            #[allow(unused_variables)]
            fn construct_return_throw(cx, pc, fp, acc) {
                // SAFETY: caller contract.
                let acc = unsafe { $crate::interp::construct_throw(cx, fp, acc) };
                let (next, fp) = (cx.out_pc, cx.out_fp);
                // SAFETY: `next` is the catching handler's pc or the `Exit` stub.
                let h = cx.table[unsafe { *next } as usize];
                // SAFETY: as in the opcode handlers.
                unsafe { $tail h(cx, next, fp, acc) }
            }
        }

        // The stub handlers of the T1 CALL car (the S4 design section 5): `enter_native` and
        // `resume_native`, made by `expand_native_stubs` at the end of this file (so no cited
        // line moves). The VM stub bytes of a threaded expansion, each with its handler:
        //
        //   0xFF  OP_EXIT              exit              leave the dispatch (above)
        //   0xFE  OP_CONSTRUCT_RETURN  construct_return  the [[Construct]] result check
        //   0xFD  OP_ENTER_NATIVE      enter_native      enter the form T code of a pushed
        //                                                callee (spike-native: also a (b)
        //                                                callee; this was `enter_b`)
        //   0xFC  OP_ENTER_A_HOT       enter_a_hot       spike-native only (below)
        //   0xFB  OP_RESUME_NATIVE     resume_native     a return to a form T caller: each `Cx`
        //                                                has `t1_call::resume_site` here instead
        //
        // A return pc whose byte is 0xFB or more is a stub, not an instruction: a walker reads
        // the caller's offset from its own offset slot (`interp::is_stub_byte`). The match
        // loop has no stub handler: its arms for these bytes are in `expand_match`.
        $crate::interp::dsl::expand_native_stubs!($tail, $exp);

        $crate::interp::dsl::handler! {
            /// Spike B report M2-P4-B-AB (feature `spike-native`): the stub byte
            /// `native::OP_ENTER_A_HOT`. `fp` is the frame of a placement (a) callee (an
            /// AotBaseline slot) that `call_fast` just pushed; this runs its native code
            /// (`native::a_hot_call`) and continues at the caller's next instruction.
            ///
            /// # Safety
            /// Only the dispatch table calls this, with `fp` the new frame of such a callee.
            #[cfg(feature = "spike-native")]
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__EnterAHot"))]
            #[allow(unused_variables)]
            fn enter_a_hot(cx, pc, fp, acc) {
                #[cfg(debug_assertions)]
                $crate::interp::dsl::debug_native_stack_check(cx);
                // SAFETY: caller contract.
                let acc = unsafe { $crate::native::a_hot_call(cx, fp) };
                let (next, fp) = (cx.out_pc, cx.out_fp);
                // SAFETY: `next` is the caller's next instruction or a handler's pc.
                let h = cx.table[unsafe { *next } as usize];
                // SAFETY: as in the opcode handlers.
                unsafe { $tail h(cx, next, fp, acc) }
            }
        }

        $crate::interp::dsl::handler! {
            /// The byte of an armed break location in the bytes of a debug copy (`debug/`): cold
            /// code decides, runs the instruction and gives the next state. No `ep9h__` symbol, as
            /// `construct_return_throw`: no program reaches it with no debugger.
            ///
            /// # Safety
            /// Only the dispatch table calls this, with the state of the instruction at `pc`.
            #[cold]
            #[inline(never)]
            fn debug_trap(cx, pc, fp, acc) {
                // SAFETY: caller contract.
                let acc = unsafe { $crate::debug::trap(cx, pc, fp, acc) };
                let (next, fp) = (cx.out_pc, cx.out_fp);
                // SAFETY: `next` is an instruction start or a VM stub.
                let h = cx.table[unsafe { *next } as usize];
                // SAFETY: as in the opcode handlers.
                unsafe { $tail h(cx, next, fp, acc) }
            }
        }

        /// The dispatch table of this expansion.
        pub(crate) static TABLE: [Handler; 256] = {
            let mut t = [bad_opcode as Handler; 256];
            $( t[$code] = $name as Handler; )*
            t[OP_EXIT as usize] = exit as Handler;
            t[OP_CONSTRUCT_RETURN as usize] = construct_return as Handler;
            t[$crate::interp::OP_ENTER_NATIVE as usize] = enter_native as Handler;
            t[$crate::interp::OP_RESUME_NATIVE as usize] = resume_native as Handler;
            #[cfg(feature = "spike-native")]
            { t[$crate::native::OP_ENTER_A_HOT as usize] = enter_a_hot as Handler; }
            t[$crate::interp::OP_DEBUG_TRAP as usize] = debug_trap as Handler;
            t
        };
    };
}
pub(crate) use expand_threaded;

/// A fast body's flow after its record, for the expansions that record inline (the match
/// loop (a) and the prefixed step): `records` (the isolate's feedback mode is `full`,
/// `profile::records`) runs the record (`Flow::recorded`); else (`ics_only`, MODES-D11) the
/// record is dropped: `Record` and `RecordPair` give `Next`, `JumpRecordCall` gives its `Jump`.
/// Other flows pass through. Out of line in debug builds, as `Flow::recorded`.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn settle(
    f: crate::interp::Flow,
    st: &crate::interp::St<'_>,
    records: bool,
) -> crate::interp::Flow {
    use crate::interp::Flow;
    if records {
        return f.recorded(st);
    }
    match f {
        Flow::Record(_) | Flow::RecordPair(_) => Flow::Next,
        Flow::JumpRecordCall(t, _) => Flow::Jump(t),
        f => f,
    }
}

// ---- (a) the match loop --------------------------------------------------------------------

/// One `loop { match }` function. Cold blocks run in out-of-line functions (`cold::*`), so
/// each arm stays small. LLVM does not copy the dispatch into the arms here (one dispatch jump
/// on every target, H15 2026-10-21): the reachable `_` arm keeps a jump-table range check that
/// splits the dispatch block, and the dispatch block has too many predecessors and successors
/// for early tail duplication.
macro_rules! expand_match {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        /// Runs from `pc` until an `Exit`. Exported as `ep9loop__match__run`, so
        /// `cargo xtask disasm-check --match-loop` can print its shape. It is the debug
        /// expansion; release builds use sibling calls on every target (H15, 2026-10-21).
        ///
        /// # Safety
        /// `pc` and `fp` come from `interp::run`: `pc` is an instruction of verified code in
        /// the live top frame `fp`.
        #[inline(never)]
        #[unsafe(export_name = "ep9loop__match__run")]
        #[allow(unused_mut, unused_variables, unused_unsafe, unreachable_code)]
        pub(crate) unsafe fn run(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
            let mut pc = pc;
            let mut fp = fp;
            let mut acc = acc;
            // The type-feedback mode (MODES-D11): one read per entry; the isolate's mode never
            // changes. The `ics_only` loop drops the records of the fast bodies (`settle`), and the one
            // of `window` does.
            let records = $crate::profile::records(cx);
            loop {
                // SAFETY: `pc` is an instruction start of verified code or a VM stub.
                let op = unsafe { $crate::interp::dsl::op_at(cx, pc) };
                match op {
                    $( $code => {
                        // SAFETY: as in the threaded handlers.
                        let (len, ($($oname,)*)) = unsafe {
                            $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                        };
                        // SAFETY: as in the threaded handlers.
                        let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                        $crate::interp::ops::if_cold!($name {
                            let flow = $crate::interp::ops::$name::fast(&mut st, $($oname),*);
                            match $crate::interp::dsl::settle(flow, &st, records) {
                                Flow::Next => {
                                    pc = st.next;
                                    fp = st.fp;
                                    acc = st.acc;
                                }
                                Flow::Jump(t) => {
                                    pc = t;
                                    fp = st.fp;
                                    acc = st.acc;
                                }
                                // `settle` (above) turned these into `Next` or `Jump`.
                                Flow::Record(_) | Flow::RecordPair(_) | Flow::JumpRecordCall(..) => {
                                    unreachable!()
                                }
                                Flow::Cold => {
                                    let (f, a) = (st.fp, st.acc);
                                    // SAFETY: the cold function takes the same state as this arm.
                                    acc = unsafe {
                                        $crate::interp::ops::if_access!($name { cold_t0::$name } else { cold::$name })
                                            (&mut *cx, pc, f, a)
                                    };
                                    fp = cx.out_fp;
                                    pc = cx.out_pc;
                                }
                            }
                        } else {
                            pc = match $crate::interp::ops::$name::fast(&mut st, $($oname),*) {
                                Done::Next => st.next,
                                Done::Jump(t) => t,
                            };
                            fp = st.fp;
                            acc = st.acc;
                        });
                    } )*
                    OP_EXIT => return acc,
                    OP_CONSTRUCT_RETURN => {
                        // SAFETY: only a construct stub frame returns to this stub.
                        let (next, f, a) = unsafe { $crate::interp::construct_return(&mut *cx, fp, acc) };
                        pc = next;
                        fp = f;
                        acc = a;
                    }
                    // D4: the match loop never enters native code. A callee whose frame a call
                    // just pushed with a stub (0xFD: form T code, the T1 CALL car; in a
                    // `spike-native` build also a (b) callee; 0xFC: an A-hot callee of spike B)
                    // runs its bytecode instead (the fallback).
                    $crate::interp::OP_ENTER_NATIVE => pc = $crate::native::bytecode_of(fp),
                    #[cfg(feature = "spike-native")]
                    $crate::native::OP_ENTER_A_HOT => pc = $crate::native::bytecode_of(fp),
                    // A return to the resume marker of form T code (plan D-6): the caller frame
                    // `fp` goes on in T0 at the instruction after its call.
                    $crate::interp::OP_RESUME_NATIVE => pc = $crate::native::resume_pc(fp),
                    // An armed break location of a debug copy (`debug/`).
                    $crate::interp::OP_DEBUG_TRAP => {
                        // SAFETY: `pc` is an instruction of the live top frame `fp`.
                        acc = unsafe { $crate::debug::trap(&mut *cx, pc, fp, acc) };
                        fp = cx.out_fp;
                        pc = cx.out_pc;
                    }
                    _ => return $crate::interp::slow::bad_opcode(cx, fp, pc),
                }
            }
        }

        /// Cold blocks of the match loop: one function per opcode with a cold block. Each
        /// returns the accumulator and sets `cx.out_fp`/`cx.out_pc` (the next state).
        pub(crate) mod cold {
            #[allow(unused_imports)]
            use super::*;
            $(
                $crate::interp::ops::if_cold!($name {
                    /// # Safety
                    /// As for the arm of `run` with the same opcode (`step_one::step` too).
                    #[cold]
                    #[inline(never)]
                    #[allow(non_snake_case, unused_mut, unused_variables, unused_unsafe)]
                    pub(crate) unsafe fn $name(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
                        // SAFETY: as in the arm.
                        let (len, ($($oname,)*)) = unsafe {
                            $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                        };
                        // SAFETY: as in the arm.
                        let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                        let next = match $crate::interp::ops::$name::cold(&mut st, $($oname),*) {
                            Done::Next => st.next,
                            Done::Jump(t) => t,
                        };
                        let (f, a) = (st.fp, st.acc);
                        cx.out_fp = f;
                        cx.out_pc = next;
                        a
                    }
                } else {});
            )*
        }

        /// The cold functions of the loop itself where they are not those of a step
        /// (`ops::cold_of_t0`): they may leave the frame of an accessor.
        pub(crate) mod cold_t0 {
            #[allow(unused_imports)]
            use super::*;
            $(
                $crate::interp::ops::if_access!($name {
                    /// # Safety
                    /// As for the arm of `run` with the same opcode.
                    #[cold]
                    #[inline(never)]
                    #[allow(non_snake_case)]
                    pub(crate) unsafe fn $name(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
                        // SAFETY: as in the arm.
                        let (len, ($($oname,)*)) = unsafe {
                            $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                        };
                        // SAFETY: as in the arm.
                        let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                        let next = match $crate::interp::ops::cold_of_t0!($name, st; $($oname),*) {
                            Done::Next => st.next,
                            Done::Jump(t) => t,
                        };
                        let (f, a) = (st.fp, st.acc);
                        cx.out_fp = f;
                        cx.out_pc = next;
                        a
                    }
                } else {});
            )*
        }
    };
}
pub(crate) use expand_match;

// ---- prefixed instructions -----------------------------------------------------------------

/// `step::<S>`: runs the one instruction at `pc` (a `Wide`/`ExtraWide` prefix) with operands
/// at scale `S`. Returns the accumulator and sets `cx.out_fp`/`cx.out_pc` (the next state).
macro_rules! expand_scaled {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        /// A prefixed instruction out of line: `(cx, pc, fp, acc)`, `pc` at the prefix. Gives
        /// the new accumulator, and the next state in `cx.out_fp` and `cx.out_pc`.
        type Step = unsafe fn(&mut Cx, *const u8, *mut u64, u64) -> u64;

        /// The step of each opcode with a scalable operand, one function per opcode, so that
        /// each one saves only the registers that its own body needs.
        #[allow(non_snake_case)]
        mod whole {
            use super::*;
            $(
                /// # Safety
                /// As for [`super::step`], and the opcode after the prefix is this one.
                #[inline(never)]
                #[allow(unused_mut, unused_variables, unused_unsafe, unreachable_code)]
                pub(super) unsafe fn $name<S: $crate::interp::dsl::Scale>(
                    cx: &mut Cx,
                    pc: *const u8,
                    fp: *mut u64,
                    acc: u64,
                ) -> u64 {
                    // SAFETY: as in the threaded handlers, at scale `S`.
                    let (len, ($($oname,)*)) = unsafe {
                        $crate::interp::dsl::decode!(S, pc; $($oname: $okind),*)
                    };
                    // SAFETY: as in the threaded handlers.
                    let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                    let done: Done = $crate::interp::ops::if_cold!($name {
                        match $crate::interp::ops::$name::fast(&mut st, $($oname),*) {
                            Flow::Next => Done::Next,
                            Flow::Jump(t) => Done::Jump(t),
                            // Out of line in debug builds, as in the match loop. The
                            // feedback mode is read here, on this rare path (prefixed
                            // instructions), so every table shares this step.
                            f @ (Flow::Record(_)
                            | Flow::RecordPair(_)
                            | Flow::JumpRecordCall(..)) => {
                                match $crate::interp::dsl::settle_at(f, &st, fp) {
                                    Flow::Jump(t) => Done::Jump(t),
                                    _ => Done::Next,
                                }
                            }
                            Flow::Cold => {
                                #[cfg(test)]
                                $crate::interp::dsl::count_scaled(1);
                                let St { cx, fp, acc, .. } = st;
                                // SAFETY: the cold step takes the same state as this one.
                                return unsafe { cold::$name::<S>(cx, pc, fp, acc) };
                            }
                        }
                    } else {
                        $crate::interp::ops::$name::fast(&mut st, $($oname),*)
                    });
                    let next = match done {
                        Done::Next => st.next,
                        Done::Jump(t) => t,
                    };
                    let (f, a) = (st.fp, st.acc);
                    cx.out_fp = f;
                    cx.out_pc = next;
                    a
                }
            )*
        }

        /// The cold bodies of the opcodes with a scalable operand, out of line, so that the
        /// rare cold paths (runtime calls, lookups, IC misses) do not shape the register use
        /// of the fast bodies in [`whole`].
        #[allow(non_snake_case)]
        mod cold {
            use super::*;
            $( $crate::interp::ops::if_cold!($name {
                /// # Safety
                /// As for [`super::step_cold`], and the opcode after the prefix is this one.
                #[inline(never)]
                #[allow(unused_mut, unused_variables, unused_unsafe, unreachable_code)]
                pub(super) unsafe fn $name<S: $crate::interp::dsl::Scale>(
                    cx: &mut Cx,
                    pc: *const u8,
                    fp: *mut u64,
                    acc: u64,
                ) -> u64 {
                    // SAFETY: as in `whole`.
                    let (len, ($($oname,)*)) = unsafe {
                        $crate::interp::dsl::decode!(S, pc; $($oname: $okind),*)
                    };
                    // SAFETY: as in `whole`.
                    let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                    let next = match $crate::interp::dsl::scaled_cold_body!($name, st $(, $oname)*) {
                        Done::Next => st.next,
                        Done::Jump(t) => t,
                    };
                    let (f, a) = (st.fp, st.acc);
                    cx.out_fp = f;
                    cx.out_pc = next;
                    a
                }
            } else {}); )*
        }

        /// No opcode with a scalable operand after the prefix (or no cold body): a VM bug.
        ///
        /// # Safety
        /// As for [`step`].
        #[cold]
        #[inline(never)]
        unsafe fn bad(cx: &mut Cx, pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
            let r = $crate::interp::slow::bad_opcode(cx, fp, pc);
            cx.out_fp = fp;
            cx.out_pc = $crate::interp::EXIT_STUB.as_ptr();
            r
        }

        /// The functions of scale `S` by the opcode byte after the prefix.
        struct Tables<S>(core::marker::PhantomData<S>);

        impl<S: $crate::interp::dsl::Scale> Tables<S> {
            const WHOLE: &'static [Step; 256] = &{
                let mut t = [bad as Step; 256];
                $( if ep9_bytecode::Opcode::$name.info().has_scalable_operands() {
                    t[$code] = whole::$name::<S> as Step;
                } )*
                t
            };
            const COLD: &'static [Step; 256] = &{
                let mut t = [bad as Step; 256];
                $( $crate::interp::ops::if_cold!($name {
                    if ep9_bytecode::Opcode::$name.info().has_scalable_operands() {
                        t[$code] = cold::$name::<S> as Step;
                    }
                } else {}); )*
                t
            };
        }

        /// One prefixed instruction, out of line (its function in [`whole`]). Not inline: the
        /// handler makes one direct call, and the jump through the table is the last step here
        /// (`cargo xtask disasm-check` allows no indirect call in a tail handler).
        ///
        /// # Safety
        /// `pc` points at a prefix byte of verified code in the live top frame `fp`.
        #[inline(never)]
        pub(crate) unsafe fn step<S: $crate::interp::dsl::Scale>(
            cx: &mut Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            #[cfg(test)]
            $crate::interp::dsl::count_scaled(0);
            // SAFETY: a verified prefix is followed by an opcode byte, whose function takes this
            // state.
            unsafe { Tables::<S>::WHOLE[*pc.add(1) as usize](cx, pc, fp, acc) }
        }

        /// Only the cold body of a prefixed instruction ([`cold`]), after the opcode's fast body
        /// returned `Flow::Cold`: for `ops::prefix_set` in the `Wide`/`ExtraWide` fast body on
        /// aarch64 or its cold block on x86-64 (`tails::wide`) (`St::scaled_cold`, M7-P4
        /// TSPASS2). [`whole`] calls [`cold`] itself.
        ///
        /// # Safety
        /// As for [`step`].
        #[inline(never)]
        pub(crate) unsafe fn step_cold<S: $crate::interp::dsl::Scale>(
            cx: &mut Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            #[cfg(test)]
            $crate::interp::dsl::count_scaled(1);
            // SAFETY: as in `step`.
            unsafe { Tables::<S>::COLD[*pc.add(1) as usize](cx, pc, fp, acc) }
        }
    };
}
pub(crate) use expand_scaled;

#[cfg(test)]
thread_local! {
    /// Tests (M7-P4 TSPASS2): the runs of `interp::scaled::step` (index 0, a whole prefixed
    /// instruction) and of `interp::scaled::step_cold` (index 1, only its cold body) on this
    /// thread.
    pub(crate) static SCALED_RUNS: core::cell::Cell<[u64; 2]> = const { core::cell::Cell::new([0; 2]) };
}

/// Counts one run of `step` (0) or `step_cold` (1) in [`SCALED_RUNS`] (tests).
#[cfg(test)]
pub(crate) fn count_scaled(i: usize) {
    SCALED_RUNS.with(|c| {
        let mut n = c.get();
        n[i] += 1;
        c.set(n);
    });
}

// ---- the x86-64 register operand decode ------------------------------------------------------

impl R {
    /// [`R::from_operand`] for the register operand decoders of the handlers (`kind::Reg` and
    /// the other register kinds). x86-64: the same map as a select, which LLVM keeps as `lea`,
    /// `test`, `cmov` and puts the slot offset into the load or store address (3 instructions;
    /// the shift form of `from_operand` gave 4-5 there: `xor`, `test`, `setns`, `shl`, `add`
    /// or `mov`, `sar`, `and`, `add`). Other targets: `from_operand` (their code does not
    /// change).
    ///
    /// aarch64 (M7-P4 TSPASS2): the sign bit, through an empty `asm!` block, times `HEADER`,
    /// subtracted (`R::from_operand_sign`): `lsr` and `sub` with a shifted register (2
    /// instructions before the load). Without the block LLVM turned the shift form of
    /// `from_operand` into `cmp`, `mov`, `csel`, `add` (4) in each register operand decode of
    /// each handler. Other targets: `from_operand`.
    #[inline(always)]
    pub fn of_operand(v: i32) -> R {
        #[cfg(target_arch = "x86_64")]
        {
            R::from_operand_select(v)
        }
        #[cfg(target_arch = "aarch64")]
        {
            R::from_operand_sign(v)
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            R::from_operand(v)
        }
    }

    /// [`R::of_operand`] for an output register (`kind::RegOut`: `Star`, the `Mov` target,
    /// `PushContext`, `ToObject`): a branch on the sign (`R::from_operand_branch`). aarch64
    /// (M7-P5 Q6 DISPATCH): `tbnz`, and `sub` on the negative arm only: 1 instruction before the
    /// store of a local, not 2. x86-64 (2026-12-23): `test`, `js`, not `lea`, `test`, `cmov`, and
    /// the store address waits for no select. Other targets: [`R::of_operand`].
    ///
    /// Only the outputs take the branch: a handler writes a parameter rarely, so the branch is
    /// well predicted. Inputs read parameters and the receiver often (`Ldar a0`, a load from
    /// `this`): the branch of every register kind made richards 7% slower in wall time on a64
    /// (2026-11-10, mac M5 Max, a report) with 1.7% fewer instructions, and 2% to 14% on x86-64
    /// (2026-12-23, 3 AMD and 3 Intel models).
    #[inline(always)]
    pub fn of_out_operand(v: i32) -> R {
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        {
            R::from_operand_branch(v)
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        {
            R::of_operand(v)
        }
    }

    /// The aarch64 form of [`R::of_operand`]: `v - HEADER` for a negative `v`, else `v`, as
    /// `v - sign(v) * HEADER`. It builds on every target for the test; only aarch64 has the
    /// `asm!` block.
    #[cfg(any(target_arch = "aarch64", test))]
    #[inline(always)]
    fn from_operand_sign(v: i32) -> R {
        let o = v as isize;
        // 1 for a negative operand (the receiver or a parameter), else 0.
        #[allow(unused_mut)]
        let mut neg = (o as usize) >> (usize::BITS - 1);
        #[cfg(target_arch = "aarch64")]
        // SAFETY: an empty block (a comment): no instruction, no memory access, no flag
        // change. `neg` comes back as it went in.
        unsafe {
            core::arch::asm!(
                "/* {n} */",
                n = inout(reg) neg,
                options(pure, nomem, nostack, preserves_flags)
            );
        }
        R(o - (neg * HEADER) as isize)
    }

    /// The aarch64 and x86-64 form of [`R::of_out_operand`]: `v - HEADER` for a negative `v`,
    /// else `v`, with the subtraction on its own (cold) arm. It builds on every target for the
    /// test; only these two have the `asm!` block, which keeps the arm a branch (LLVM does not
    /// speculate an `asm!` block into a select).
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64", test))]
    #[inline(always)]
    fn from_operand_branch(v: i32) -> R {
        let o = v as isize;
        if o < 0 {
            core::hint::cold_path();
            #[allow(unused_mut)]
            let mut n = o;
            #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
            // SAFETY: an empty block (a comment): no instruction, no memory access, no flag
            // change. `n` comes back as it went in.
            unsafe {
                core::arch::asm!(
                    "/* {n} */",
                    n = inout(reg) n,
                    options(pure, nomem, nostack, preserves_flags)
                );
            }
            R(n - HEADER as isize)
        } else {
            R(o)
        }
    }

    /// The x86-64 form of [`R::of_operand`]. It builds on every target for the test.
    #[cfg(any(target_arch = "x86_64", test))]
    #[inline(always)]
    fn from_operand_select(v: i32) -> R {
        let o = v as isize;
        R(core::hint::select_unpredictable(
            o < 0,
            o - HEADER as isize,
            o,
        ))
    }
}

/// The `pc` that a threaded handler passes on, as the handler computed it. x86-64: through an
/// empty `asm!` block, so LLVM keeps the new `pc` in one register and reads the next opcode
/// at `[pc]`. Without it LLVM read the opcode at `[old pc + len]` and kept the old and the
/// new `pc` live, so it gave `lea` and `mov rsi` (2 instructions) where `add rsi` (1) does
/// (`Jump`, the `Test*` compares, `JumpIfJSReceiver`, `Wide`, `ExtraWide`). Other targets:
/// the same value (their code does not change). The handler arguments, the table read and
/// the tail call are as before.
#[inline(always)]
pub(crate) fn dispatch_pc(next: *const u8) -> *const u8 {
    #[cfg(target_arch = "x86_64")]
    {
        let mut a = next.expose_provenance();
        // SAFETY: an empty block (a comment): no instruction, no memory access, no flag
        // change. `a` comes back as it went in.
        unsafe {
            core::arch::asm!(
                "/* {a} */",
                a = inout(reg) a,
                options(pure, nomem, nostack, preserves_flags)
            );
        }
        core::ptr::with_exposed_provenance(a)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        next
    }
}

/// `p`, through an empty `asm!` block on x86-64: LLVM keeps the sum in one register and does not fold
/// its parts into each address that comes from it. Other targets: `p`.
#[inline(always)]
pub(crate) fn one_register(p: *mut u64) -> *mut u64 {
    dispatch_pc(p.cast_const().cast()).cast_mut().cast()
}

/// [`dispatch_pc`] of the threaded handler `$name`. `GetNamedProperty` and `TestTypeOf` take
/// `next` as it is: with the `asm!` block LLVM merged their dispatch tails (3 into 1), so the
/// hit paths of their jump tables ran one more `jmp` (x86-64 asm, X86SHAPE try 3).
macro_rules! dispatch_pc_of {
    (GetNamedProperty, $next:expr) => {
        $next
    };
    (GetNamedPropertyStar, $next:expr) => {
        $next
    };
    (TestTypeOf, $next:expr) => {
        $next
    };
    ($other:ident, $next:expr) => {
        $crate::interp::dsl::dispatch_pc($next)
    };
}
pub(crate) use dispatch_pc_of;

/// The fast body that a threaded handler runs ([`expand_threaded`], the opcodes with a cold
/// body): `interp::ops::$name::fast`, except `GetKeyedProperty` in an `ics_only` table (M9-P4
/// LEVER-11, V10 KEYED-NAVIER; DL M9-P4-WPRE-1, -2). Its fast body `interp::ops::get_keyed`
/// takes the per-table const `RECORDS`: true for `full` (`fast`, the match loop and the
/// prefixed step too), false here. The only record of that body is the sampled kinds-set bit of
/// an Array hit (`profile::keyed_hit_kind`), and an `ics_only` table drops every record
/// ([`record_exit`]), so with `RECORDS` false the hit runs no window test (a load of
/// `Cx::budget`, a compare and a branch; x86-64: 3 instructions per hit) and goes to the next
/// instruction as `Flow::Next`. A record arm that ignores the bit is not enough: the kind read
/// (a `Relaxed` atomic load of the header's shape id) stays, and with it the test. The handler
/// type, its arguments, the pinned registers, the expansion count and the handler count do not
/// change; the `full` tables run the same code as before.
///
/// Three more groups have a first step here (`$tail`: `return` in a sibling expansion): the four
/// relational tests ([`int_branch`]), the `Call*` opcodes ([`short_call`]) and, in the body of
/// `GetKeyedProperty` with `RECORDS` false, an element of an Array (`interp::load_short`). A build
/// with no optimization leaves them out (`no_tail_calls`, build.rs).
macro_rules! fast_body {
    ($tail:tt, ics_only, GetKeyedProperty, $st:ident; $object:ident, $s:ident) => {
        $crate::interp::ops::get_keyed::<false>(&mut $st, $object, $s)
    };
    ($tail:tt, $mode:ident, TestLessThan, $st:ident; $lhs:ident, $s:ident) => {{
        $crate::interp::dsl::int_branch!($tail, $st, $lhs, Lt);
        $crate::interp::ops::TestLessThan::fast(&mut $st, $lhs, $s)
    }};
    ($tail:tt, $mode:ident, TestGreaterThan, $st:ident; $lhs:ident, $s:ident) => {{
        $crate::interp::dsl::int_branch!($tail, $st, $lhs, Gt);
        $crate::interp::ops::TestGreaterThan::fast(&mut $st, $lhs, $s)
    }};
    ($tail:tt, $mode:ident, TestLessThanOrEqual, $st:ident; $lhs:ident, $s:ident) => {{
        $crate::interp::dsl::int_branch!($tail, $st, $lhs, Le);
        $crate::interp::ops::TestLessThanOrEqual::fast(&mut $st, $lhs, $s)
    }};
    ($tail:tt, $mode:ident, TestGreaterThanOrEqual, $st:ident; $lhs:ident, $s:ident) => {{
        $crate::interp::dsl::int_branch!($tail, $st, $lhs, Ge);
        $crate::interp::ops::TestGreaterThanOrEqual::fast(&mut $st, $lhs, $s)
    }};
    (return, $mode:ident, CallAnyReceiver, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallAnyReceiver, $st; $($a),*)
    };
    (return, $mode:ident, CallProperty, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallProperty, $st; $($a),*)
    };
    (return, $mode:ident, CallProperty0, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallProperty0, $st; $($a),*)
    };
    (return, $mode:ident, CallProperty1, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallProperty1, $st; $($a),*)
    };
    (return, $mode:ident, CallProperty2, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallProperty2, $st; $($a),*)
    };
    (return, $mode:ident, CallUndefinedReceiver, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallUndefinedReceiver, $st; $($a),*)
    };
    (return, $mode:ident, CallUndefinedReceiver0, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallUndefinedReceiver0, $st; $($a),*)
    };
    (return, $mode:ident, CallUndefinedReceiver1, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallUndefinedReceiver1, $st; $($a),*)
    };
    (return, $mode:ident, CallUndefinedReceiver2, $st:ident; $($a:ident),*) => {
        $crate::interp::dsl::short_call!($mode, CallUndefinedReceiver2, $st; $($a),*)
    };
    (return, $mode:ident, GetNamedProperty, $st:ident; $object:ident, $name:ident, $s:ident) => {
        $crate::interp::dsl::access_case!(GetNamedProperty, load_case, get_named, $st, $object, $name, $s)
    };
    (return, $mode:ident, SetNamedProperty, $st:ident; $object:ident, $name:ident, $s:ident) => {
        $crate::interp::dsl::access_case!(SetNamedProperty, store_case, set_named, $st, $object, $name, $s)
    };
    ($tail:tt, $mode:ident, $name:ident, $st:ident; $($a:ident),*) => {
        $crate::interp::ops::$name::fast(&mut $st, $($a),*)
    };
}
pub(crate) use fast_body;

/// The fast body of `GetNamedProperty` or `SetNamedProperty` in a sibling expansion: a site with a case
/// that runs an accessor goes on at `interp::access_short`, with that case, by a tail jump. The `become`
/// expansion takes the cold handler (`become` needs the signature of the handlers), and so does a build
/// with no optimization (`no_tail_calls`, build.rs).
macro_rules! access_case {
    ($op:ident, $body:ident, $part:ident, $st:ident, $object:ident, $name:ident, $s:ident) => {
        if cfg!(no_tail_calls) {
            $crate::interp::ops::$op::fast(&mut $st, $object, $name, $s)
        } else {
            let o = $st.reg($object);
            let mut case = $crate::ic::NO_CASE;
            let flow = $crate::interp::ops::$body(&mut $st, o, $name, $s, &mut case);
            if case != $crate::ic::NO_CASE {
                let St {
                    cx, pc, fp, acc, ..
                } = $st;
                // SAFETY: the state of this handler, and the case of its site for the shape of the
                // object that it reads. The fast body changed nothing: it has a case only with
                // `Flow::Cold`.
                unsafe {
                    return $crate::interp::access_short::$part(cx, pc, fp, acc, case);
                }
            }
            flow
        }
    };
}
pub(crate) use access_case;

/// The first step of the four relational tests: two int32s, and a one-byte `JumpIfFalse` next (an
/// `if` or a loop). The compare of the processor is the branch, so no boolean is made for it: the
/// accumulator is the boolean of each arm. All else goes on to the fast body and [`branch_ahead`].
macro_rules! int_branch {
    ($tail:tt, $st:ident, $lhs:ident, $rel:ident) => {
        let (l, r) = ($st.reg($lhs), $st.acc);
        if !cfg!(no_tail_calls)
            && $crate::interp::ops::int32s(l, r)
            // SAFETY: the instruction after a test in verified code.
            && unsafe { *$st.next } == ep9_bytecode::Opcode::JumpIfFalse as u8
        {
            use $crate::interp::dsl::ahead;
            let St { cx, fp, next, .. } = $st;
            $crate::interp::dsl::count_t0(cx);
            #[cfg(test)]
            $crate::interp::dsl::star_count::INT_BRANCH.with(|n| n.set(n.get() + 1));
            if $crate::interp::ops::Rel::$rel.int(l as i32, r as i32) {
                let (to, acc) = (ahead::apart(next.wrapping_add(ahead::LEN)), $crate::frame::TRUE);
                $crate::interp::dsl::branch_ahead!(@go $tail, cx, to, fp, acc);
            }
            // SAFETY: a verified one-byte branch at `next`.
            let to = ahead::apart(unsafe { ahead::target::<$crate::interp::dsl::S1>(next) });
            let acc = $crate::frame::FALSE;
            $crate::interp::dsl::branch_ahead!(@go $tail, cx, to, fp, acc);
        }
    };
}
pub(crate) use int_branch;

/// The fast body of a `Call*` opcode in a sibling expansion: the short path
/// (`interp::call_short`), and a tail jump to the general path for what it leaves out. The `become`
/// expansion runs the general path (`become` needs the signature of the handlers).
macro_rules! short_call {
    (@records ics_only) => { false };
    (@records full) => { true };
    ($mode:ident, $name:ident, $st:ident; $($a:ident),*) => {{
        const RECORDS: bool = $crate::interp::dsl::short_call!(@records $mode);
        if cfg!(no_tail_calls) {
            $crate::interp::ops::$name::fast(&mut $st, $($a),*)
        } else {
            // The path reads its operands on its own, each where it uses it.
            use $crate::interp::call_short::{self, Short};
            match call_short::short::<call_short::$name, RECORDS>(&mut $st) {
                Short::Flow(flow) => flow,
                Short::More(callee, this) => {
                    let St { cx, pc, fp, .. } = $st;
                    // SAFETY: the state of this handler and the values of its short path.
                    unsafe {
                        return call_short::more::<call_short::$name, RECORDS>(
                            cx, pc, fp, callee, this,
                        );
                    }
                }
                Short::Threaded(callee, this) => {
                    let St { cx, pc, fp, .. } = $st;
                    // SAFETY: as above.
                    unsafe {
                        return call_short::threaded::<call_short::$name, RECORDS>(
                            cx, pc, fp, callee, this,
                        );
                    }
                }
                Short::Forward(callee, this) => {
                    let St { cx, pc, fp, .. } = $st;
                    // SAFETY: as above.
                    unsafe {
                        return call_short::forward::<call_short::$name, RECORDS>(
                            cx, pc, fp, callee, this,
                        );
                    }
                }
                Short::Rest(callee, this) => {
                    let St { cx, pc, fp, .. } = $st;
                    // SAFETY: as above.
                    unsafe {
                        return call_short::rest::<call_short::$name, RECORDS>(
                            cx, pc, fp, callee, this,
                        );
                    }
                }
            }
        }
    }};
}
pub(crate) use short_call;

// ---- the late `dst` read of the fused Star opcodes (the STAR-DST probe, SC b2) --------------

/// The `dst` register of a fused `*Star` opcode (0x9e-0xa0, the STAR-DST probe) at its success
/// exit. `LEN` is the one-byte length of the opcode ([`one_byte_len`]: 5, 3, 5), a constant, so
/// the test folds per handler. At one-byte scale (`next` is `pc + LEN`) a volatile read of the
/// last byte of the instruction, decoded as the one-byte `RegOut` operand (the `decode!` S1
/// form, [`R::of_out_operand`]); else (`Wide`, `ExtraWide`: the prefixed step) `decoded`. The
/// volatile read is the [`record_exit`] form: LLVM does not move it to the handler entry, where
/// the register would stay live across the load on every path (SD risk R2).
#[inline(always)]
pub(crate) fn star_dst<const LEN: usize>(pc: *const u8, next: *const u8, decoded: R) -> R {
    if next == pc.wrapping_add(LEN) {
        // SAFETY: `pc` is a one-byte-scale fused opcode of verified code (`next` is `pc + LEN`),
        // whose last byte is its one-byte `dst` operand.
        let b = unsafe { core::ptr::read_volatile(pc.add(LEN - 1)) };
        R::of_out_operand(i32::from(b as i8))
    } else {
        decoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_mapping_follows_the_frame_layout() {
        assert_eq!(R::from_operand(0).0, 0);
        assert_eq!(R::from_operand(5).0, 5);
        // The receiver is fp - 9, parameter a<k> is fp - 10 - k (H14).
        assert_eq!(R::from_operand(-1).0, crate::frame::slot::RECEIVER);
        assert_eq!(R::from_operand(-2).0, crate::frame::slot::PARAM0);
        assert_eq!(R::from_operand(-2 - 7).0, crate::frame::slot::PARAM0 - 7);
    }

    /// The decoder maps of every target (inputs and outputs), the x86-64 select form and the
    /// aarch64 sign and branch forms are `from_operand`, for every 1-byte and 2-byte operand
    /// and the 4-byte ends.
    #[test]
    fn register_operand_decoder_is_from_operand() {
        let ends = [
            i32::MIN,
            i32::MIN + 1,
            -65_536,
            65_535,
            i32::MAX - 1,
            i32::MAX,
        ];
        for v in (i32::from(i16::MIN)..=i32::from(i16::MAX)).chain(ends) {
            assert_eq!(R::of_operand(v), R::from_operand(v), "operand {v}");
            assert_eq!(R::from_operand_select(v), R::from_operand(v), "operand {v}");
            assert_eq!(R::of_out_operand(v), R::from_operand(v), "operand {v}");
            assert_eq!(R::from_operand_sign(v), R::from_operand(v), "operand {v}");
            assert_eq!(R::from_operand_branch(v), R::from_operand(v), "operand {v}");
        }
        // The receiver operand (-1) at the 3 scales: fp - 9 (H14).
        let b = [0xffu8, 0xff, 0xff, 0xff];
        // SAFETY: `b` has 4 readable bytes.
        unsafe {
            assert_eq!(<kind::Reg as Operand>::read::<S1>(b.as_ptr()).0, -9);
            assert_eq!(<kind::RegOut as Operand>::read::<S2>(b.as_ptr()).0, -9);
            assert_eq!(<kind::RegPair as Operand>::read::<S4>(b.as_ptr()).0, -9);
        }
    }

    /// `dispatch_pc` gives back the pointer it gets (on x86-64 through its `asm!` block).
    #[test]
    fn dispatch_pc_is_the_identity() {
        let code = [0u8; 16];
        for i in 0..code.len() {
            let p = code.as_ptr().wrapping_add(i);
            assert_eq!(dispatch_pc(p), p);
        }
        assert!(dispatch_pc(core::ptr::null()).is_null());
    }

    #[test]
    fn operands_decode_at_every_scale() {
        let b = [0x80u8, 0xff, 0xff, 0x7f];
        // SAFETY: `b` has 4 readable bytes.
        unsafe {
            assert_eq!(<kind::Imm as Operand>::read::<S1>(b.as_ptr()), -128);
            assert_eq!(<kind::UImm as Operand>::read::<S1>(b.as_ptr()), 0x80);
            assert_eq!(<kind::Imm as Operand>::read::<S2>(b.as_ptr()), -128);
            assert_eq!(<kind::UImm as Operand>::read::<S2>(b.as_ptr()), 0xff80);
            assert_eq!(<kind::Imm as Operand>::read::<S4>(b.as_ptr()), 0x7fff_ff80);
            assert_eq!(<kind::Flag16 as Operand>::read::<S4>(b.as_ptr()), 0xff80);
            assert_eq!(<kind::Runtime as Operand>::read::<S1>(b.as_ptr()).0, 0xff80);
        }
        assert_eq!(<kind::Flag8 as Operand>::size::<S4>(), 1);
        assert_eq!(<kind::Reg as Operand>::size::<S4>(), 4);
        assert_eq!(<kind::Runtime as Operand>::size::<S1>(), 2);
    }
}

// ---- car 3 MEGA-LEAN (merge head; car 3 design 2.1 rule S-3 place 3) ---------------------------
// At the file end: no line above moves. The `step_cold` cold call above uses this macro. It
// gives the base call for every opcode but the 4 ring opcodes (0x21 `GetNamedProperty`, 0x9e
// `GetNamedPropertyStar`, 0x24 `SetNamedProperty`, 0x25 `DefineNamedOwnProperty`).

/// The cold body of a prefixed (`Wide`, `ExtraWide`) instruction of opcode `$name` in
/// `scaled::step_cold` (`expand_scaled`). For the 4 ring opcodes: `ops::k_side::<Op>::
/// prefixed_cold`, the cold body with its probe through `ic::prefixed_mega_load` or
/// `ic::prefixed_mega_store` (`stub_cache::probe_full`, which reads the arm), in every arm.
/// `step_cold` is `#[cold] #[inline(never)]` and not an `ep9h__` handler (rule S-3 place 3).
macro_rules! scaled_cold_body {
    (GetNamedProperty, $st:ident $(, $a:ident)*) => {
        $crate::interp::ops::k_side::GetNamedProperty::prefixed_cold(&mut $st $(, $a)*)
    };
    (GetNamedPropertyStar, $st:ident $(, $a:ident)*) => {
        $crate::interp::ops::k_side::GetNamedPropertyStar::prefixed_cold(&mut $st $(, $a)*)
    };
    (SetNamedProperty, $st:ident $(, $a:ident)*) => {
        $crate::interp::ops::k_side::SetNamedProperty::prefixed_cold(&mut $st $(, $a)*)
    };
    (DefineNamedOwnProperty, $st:ident $(, $a:ident)*) => {
        $crate::interp::ops::k_side::DefineNamedOwnProperty::prefixed_cold(&mut $st $(, $a)*)
    };
    ($name:ident, $st:ident $(, $a:ident)*) => {
        $crate::interp::ops::$name::cold(&mut $st $(, $a)*)
    };
}
pub(crate) use scaled_cold_body;

// ---- T1 stage S4b PR 4a: the T0 count and the step entry (the S4 design §4, §10) ------------
// At the file end: no line above moves. With the feature `tier-stats` off, `arm_head` is the
// debug stack check that the fast handlers had, and `op_at` is the byte load of the match
// loop, so no handler changes (the R-C job of PR 4a).

/// True in a build with the feature `tier-stats` (`tier::STATS`, which names it without a build
/// test: R14 keeps `tier.rs` free of them).
pub(crate) const TIER_STATS: bool = cfg!(feature = "tier-stats");
/// True in a build with the feature `tier-stress` ([`crate::tier::STRESS`]).
pub(crate) const TIER_STRESS: bool = cfg!(feature = "tier-stress");

/// The arm head of a threaded fast handler ([`expand_threaded`]): the debug native stack check
/// ([`debug_native_stack_check`]) and the `tier-stats` count of the instruction
/// ([`count_t0`]). In a release build without `tier-stats` it is empty.
#[inline(always)]
pub(crate) fn arm_head(cx: &mut crate::interp::Cx) {
    #[cfg(debug_assertions)]
    debug_native_stack_check(cx);
    count_t0(cx);
}

/// The `tier-stats` count of one instruction that the T0 dispatch runs: 1 more in
/// `Cx.tier_ops[tier::OPS_T0]` (the S4 design §10). Nothing without the feature.
#[inline(always)]
pub(crate) fn count_t0(cx: &mut crate::interp::Cx) {
    #[cfg(feature = "tier-stats")]
    {
        let n = &mut cx.tier.tier_ops[crate::tier::OPS_T0];
        *n = n.wrapping_add(1);
    }
    #[cfg(not(feature = "tier-stats"))]
    let _ = cx;
}

/// The byte at `pc` for the dispatch of the match loop ([`expand_match`]), with the
/// `tier-stats` count ([`count_t0`]) when it is an opcode (a VM stub byte is no instruction).
///
/// # Safety
/// `pc` is an instruction start of verified code or a VM stub.
#[inline(always)]
pub(crate) unsafe fn op_at(cx: &mut crate::interp::Cx, pc: *const u8) -> u8 {
    // SAFETY: caller contract.
    let op = unsafe { *pc };
    if crate::tier::STATS && (op as usize) < ep9_bytecode::OPCODE_COUNT {
        count_t0(cx);
    }
    op
}

/// The end of the whole instruction at `pc` whose arm is `$name` in [`expand_step`]: `pc + len`
/// (the one-byte decode), or for a prefix the prefix and the instruction after it at its scale.
macro_rules! step_end {
    (Wide, $pc:ident, $len:ident) => {
        // SAFETY: a verified prefix is followed by an opcode byte.
        unsafe { $crate::interp::dsl::prefixed_end($pc, ep9_bytecode::OperandScale::Wide) }
    };
    (ExtraWide, $pc:ident, $len:ident) => {
        // SAFETY: as above.
        unsafe { $crate::interp::dsl::prefixed_end($pc, ep9_bytecode::OperandScale::ExtraWide) }
    };
    ($other:ident, $pc:ident, $len:ident) => {
        $pc.wrapping_add($len)
    };
}
pub(crate) use step_end;

/// The end of the prefixed instruction at `pc` (a `Wide` or `ExtraWide` byte) at `scale`.
///
/// # Safety
/// `pc` is a prefix of verified code: an opcode byte follows it.
#[inline(always)]
pub(crate) unsafe fn prefixed_end(pc: *const u8, scale: ep9_bytecode::OperandScale) -> *const u8 {
    // SAFETY: caller contract.
    match ep9_bytecode::Opcode::from_u8(unsafe { *pc.add(1) }) {
        Some(op) => pc.wrapping_add(op.info().size(scale)),
        None => pc.wrapping_add(1),
    }
}

/// The result of `step_one::step` for the next T0 state `(to_fp, to_pc, to_acc)` of an
/// instruction of frame `fp` that ends at `end` (the step result rule, `layout::RuntimeTableTail`):
/// the accumulator if the state is frame `fp` at `end`; else 0, with the state in
/// `Cx::out_fp`, `Cx::out_pc` and `Cx.tier.out_acc`.
#[inline(always)]
pub(crate) fn step_result(
    cx: &mut crate::interp::Cx,
    fp: *mut u64,
    end: *const u8,
    (to_fp, to_pc, to_acc): (*mut u64, *const u8, u64),
) -> u64 {
    if to_fp == fp && to_pc == end {
        debug_assert!(to_acc != 0, "a plain step with accumulator 0");
        return to_acc;
    }
    cx.out_fp = to_fp;
    cx.out_pc = to_pc;
    cx.tier.out_acc = to_acc;
    0
}

/// `step_one::step`: the one instruction at `pc` as one arm of the match loop
/// ([`expand_match`]) runs it, with no loop: decode, the fast body, its record ([`settle`],
/// with the isolate's mode read once per step), and on `Flow::Cold` the match loop's cold
/// function. A prefix runs as its arm does (`Wide`, `ExtraWide`: `scaled::step::<S>`). Then
/// [`step_result`]. It counts nothing for `tier-stats` (a step is T1 class S). The T1 entries
/// (`native::rt_step1`, the family entries) call it; it is no `ep9h__` handler.
macro_rules! expand_step {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        /// Runs the instruction at `pc` of frame `fp` with the accumulator `acc` and gives the
        /// step result ([`step_result`](crate::interp::dsl::step_result)).
        ///
        /// # Safety
        /// `pc` is an instruction start of verified code in the live top frame `fp`, which
        /// `Runtime::enter` published.
        #[inline(never)]
        #[allow(unused_mut, unused_variables, unused_unsafe, unreachable_code)]
        pub(crate) unsafe fn step(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
            // SAFETY: caller contract.
            let op = unsafe { $crate::interp::dsl::step_byte(pc) };
            match op {
                $( $code => {
                    // SAFETY: as in the threaded handlers.
                    let (len, ($($oname,)*)) = unsafe {
                        $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                    };
                    let end = $crate::interp::dsl::step_end!($name, pc, len);
                    // SAFETY: as in the threaded handlers.
                    let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, pc.add(len)) };
                    let to = $crate::interp::ops::if_cold!($name {{
                        let flow = $crate::interp::ops::$name::fast(&mut st, $($oname),*);
                        match $crate::interp::dsl::settle_at(flow, &st, fp) {
                            Flow::Next => (st.fp, st.next, st.acc),
                            Flow::Jump(t) => (st.fp, t, st.acc),
                            // `settle` (above) turned these into `Next` or `Jump`.
                            Flow::Record(_) | Flow::RecordPair(_) | Flow::JumpRecordCall(..) => {
                                unreachable!()
                            }
                            Flow::Cold => {
                                let (f, a) = (st.fp, st.acc);
                                // SAFETY: the cold function of the match loop takes the state
                                // of its arm, which is this one.
                                let a = unsafe {
                                    $crate::interp::match_loop::cold::$name(&mut *cx, pc, f, a)
                                };
                                (cx.out_fp, cx.out_pc, a)
                            }
                        }
                    }} else {{
                        let next = match $crate::interp::ops::$name::fast(&mut st, $($oname),*) {
                            Done::Next => st.next,
                            Done::Jump(t) => t,
                        };
                        (st.fp, next, st.acc)
                    }});
                    $crate::interp::dsl::step_result(cx, fp, end, to)
                } )*
                _ => {
                    let r = $crate::interp::slow::bad_opcode(cx, fp, pc);
                    let to = (fp, $crate::interp::EXIT_STUB.as_ptr(), r);
                    $crate::interp::dsl::step_result(cx, fp, pc, to)
                }
            }
        }
    };
}
pub(crate) use expand_step;

// ---- the T1 CALL car: the stub handlers of 0xFD and 0xFB (the S4 design section 5) ---------
//
// At the end of the file, so no cited line moves. `expand_threaded` calls this macro where the
// spike handler `enter_b` was: the 0xFD handler of every build does its work now.

/// The 2 stub handlers of the T1 CALL car in a threaded expansion (`expand_threaded`):
///
/// ```text
/// 0xFD ENTER    a call pushed the frame fp of a callee and continues at the ENTER stub:
///               tail-jump to the form T code of fp's function with (cx, pc, fp, acc)
///               (`native::enter_target`; a `spike-native` (b) slot: its (b) code)
/// 0xFB RESUME   a frame returned to a resume marker R in the text of a form T caller:
///               tail-jump to the pad P = R + MARKER_LEN with (cx, P, fp, acc)
/// ```
///
/// Each builds no frame in a release build (the `disasm-check --frames` goldens).
macro_rules! expand_native_stubs {
    ($tail:tt, $exp:literal) => {
        $crate::interp::dsl::handler! {
            /// The stub byte 0xFD (`interp::OP_ENTER_NATIVE`, the T1 CALL car). `fp` is the
            /// frame of a callee that a call just pushed (`call::start_pc` gave the ENTER stub:
            /// its slot holds form T code); this tail-enters the code with the 4 handler
            /// arguments. In a `spike-native` build also a (b) slot (`native::b_target`).
            ///
            /// # Safety
            /// Only the dispatch table calls this, with `pc` the ENTER stub and `fp` the new
            /// frame of a callee.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__EnterNative"))]
            #[allow(unused_variables)]
            fn enter_native(cx, pc, fp, acc) {
                #[cfg(debug_assertions)]
                $crate::interp::dsl::debug_native_stack_check(cx);
                // SAFETY: caller contract.
                let (h, pc) = unsafe { $crate::native::enter_target(cx, pc, fp) };
                // SAFETY: form T code has the handler ABI (`TierCx::register_form` contract),
                // as the (b) code (`install_native_b` contract) and the opcode handlers.
                unsafe { $tail h(cx, pc, fp, acc) }
            }
        }

        $crate::interp::dsl::handler! {
            /// The place of the stub byte 0xFB (`interp::OP_RESUME_NATIVE`) in this table. No isolate
            /// runs this body: `t1_call::way_in` puts `t1_call::resume_site` into the table of each `Cx`.
            /// It tail-jumps to a pad P = R + `MARKER_LEN` behind a resume marker R, and form T code
            /// has no such pad: a site goes on behind its call.
            ///
            /// # Safety
            /// Only the dispatch table calls this, with `pc` a resume marker of form T code and
            /// `fp` the frame of that code.
            #[unsafe(export_name = concat!("ep9h__", $exp, "__tail__ResumeNative"))]
            #[allow(unused_variables)]
            fn resume_native(cx, pc, fp, acc) {
                #[cfg(debug_assertions)]
                $crate::interp::dsl::debug_native_stack_check(cx);
                // SAFETY: caller contract.
                let (h, p) = unsafe { $crate::native::resume_target(pc) };
                // SAFETY: P is the resume pad of form T code, with the handler ABI.
                unsafe { $tail h(cx, p, fp, acc) }
            }
        }
    };
}
pub(crate) use expand_native_stubs;

// ---- T1 S6 head 2: the count of the steps that T1 code makes, by opcode --------------------
//
// At the end of the file, so no cited line moves.

/// The opcode byte at `pc` for a step of T1 code, with the `tier-stats` count of it
/// ([`count_step`]).
///
/// # Safety
/// `pc` is an instruction start of verified code.
#[inline(always)]
pub(crate) unsafe fn step_byte(pc: *const u8) -> u8 {
    // SAFETY: caller contract.
    let op = unsafe { *pc };
    count_step(op);
    op
}

/// The `tier-stats` count of one step of T1 code: 1 more at the byte `op` (the first byte of
/// the instruction: a prefixed instruction counts at its prefix). Every body behind the
/// RuntimeTable entries 14, 18, 19, 20 and 22 counts 1 time, so the table ranks the opcodes
/// that T1 text does not run inline. Nothing without the feature.
#[inline(always)]
pub(crate) fn count_step(op: u8) {
    #[cfg(feature = "tier-stats")]
    STEPS[op as usize].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "tier-stats"))]
    let _ = op;
}

/// The counts of [`count_step`]: process totals.
#[cfg(feature = "tier-stats")]
static STEPS: [core::sync::atomic::AtomicU64; 256] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 256];

/// The counts of [`count_step`] so far (`tier::step_counts`): zeros without the feature.
pub(crate) fn step_counts() -> [u64; 256] {
    #[cfg(feature = "tier-stats")]
    return core::array::from_fn(|i| STEPS[i].load(core::sync::atomic::Ordering::Relaxed));
    #[cfg(not(feature = "tier-stats"))]
    [0; 256]
}

// ---- T1 S6 head 2: one lean step per hot opcode (form 3L) ------------------------------------
//
// At the end of the file, so no cited line moves. The step entries 14, 18 and 19 tail-jump
// through `interp::step_op::TABLE` (`native::step_lean`).

/// The lean step list: the opcodes with 0.5% or more of the steps of one of the 8 count
/// workloads (`tier-stats`), and their siblings with the same fast body. An opcode is here only
/// if its fast body pushes no frame and cannot throw: so a lean step needs no return pc change
/// before its cold body ([`crate::native::step_cold`]).
macro_rules! if_hot {
    (GetKeyedProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (SetKeyedProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetNamedProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetNamedPropertyStar { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (SetNamedProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DefineNamedOwnProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaGlobal { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (StaGlobal { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaConstant { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaImmutableContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaCurrentContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaImmutableCurrentContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (StaContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (StaCurrentContextSlot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaCurrentContextSlotStar { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LdaContextSlotStar { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Add { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Sub { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Mul { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Div { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (MulSmi { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (BitwiseOrSmi { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Negate { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToNumeric { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestEqual { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestEqualStrict { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestLessThan { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestGreaterThan { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestLessThanOrEqual { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestGreaterThanOrEqual { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestInstanceOf { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestNull { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestUndefined { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (LogicalNot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToBooleanLogicalNot { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (JumpIfToBooleanTrue { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (JumpIfToBooleanFalse { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TypeOf { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ThrowReferenceErrorIfHole { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateObjectLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateMappedArguments { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ModSmi { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DivSmi { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Mod { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (StaInArrayLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DefineKeyedOwnProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DefineKeyedOwnPropertyInLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetNamedPropertyFromSuper { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DeletePropertyStrict { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (DeletePropertySloppy { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (TestIn { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToName { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToObject { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToString { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallRuntime { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateRegExpLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateArrayLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateEmptyArrayLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateArrayFromIterable { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateEmptyObjectLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CloneObject { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetTemplateObject { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateClosure { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateFunctionContext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateBlockContext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateCatchContext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateUnmappedArguments { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateRestParameter { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (JumpIfForInDone { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInEnumerate { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInPrepare { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInNext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInStep { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetIterator { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (SetPendingMessage { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ThrowIfNotSuperConstructor { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    ($other:ident { $($y:tt)* } else { $($n:tt)* }) => { $($n)* };
}
pub(crate) use if_hot;

/// The body of a function of [`expand_step_op`], for the instruction `$name` at `$pc` in the live top frame `$fp`:
/// the T0 fast body and the step result. The tokens `first` run after the decode; they see the names of the second
/// line and the operands, and may return.
macro_rules! step_body {
    ( $name:ident,
      ($cx:ident, $pc:ident, $fp:ident, $acc:ident, $st:ident),
      operands: ($($oname:ident : $okind:ident),*),
      first: { $($first:tt)* } ) => {{
        // SAFETY: caller contract.
        let (len, ($($oname,)*)) = unsafe {
            $crate::interp::dsl::decode!($crate::interp::dsl::S1, $pc; $($oname: $okind),*)
        };
        let end = $pc.wrapping_add(len);
        // SAFETY: caller contract, as in the threaded handlers.
        let mut $st = unsafe { St::new(&mut *$cx, $pc, $fp, $acc, end) };
        $($first)*
        let flow = $crate::interp::ops::$name::fast(&mut $st, $($oname),*);
        debug_assert!(core::ptr::eq($st.fp, $fp), "a lean step pushes no frame");
        let $acc = $st.acc;
        $crate::interp::ops::if_cold!($name {
            match flow {
                Flow::Next => {}
                Flow::Jump(t) => {
                    return $crate::interp::dsl::step_result($cx, $fp, end, ($fp, t, $acc));
                }
                Flow::Record(r) => {
                    if $crate::profile::adds_bit(&$st, r.slot(), r.bits() as u32) {
                        // SAFETY: the state of this function.
                        return unsafe {
                            $crate::interp::dsl::step_record($cx, $pc, $fp, $acc, r)
                        };
                    }
                }
                Flow::RecordPair(p) => {
                    let (l, r) = p.operands();
                    let old = $crate::profile::nullish_pair_bits(l, r)
                        .is_some_and(|b| !$crate::profile::adds_bit(&$st, p.slot(), b));
                    if !old {
                        const PLACE: u64 =
                            $crate::interp::dsl::slot_place(ep9_bytecode::Opcode::$name);
                        // SAFETY: as above; `PLACE` is the slot operand's place.
                        return unsafe {
                            $crate::interp::dsl::step_record_pair::<PLACE>(
                                $cx, $pc, $fp, $acc, l, r,
                            )
                        };
                    }
                }
                Flow::JumpRecordCall(..) => unreachable!("a lean step pushes no frame"),
                Flow::Cold => {
                    let cold = $crate::interp::match_loop::cold::$name;
                    // SAFETY: as above; the cold body of this instruction.
                    return unsafe {
                        $crate::native::step_cold($cx, $pc, $fp, $acc, cold, len)
                    };
                }
            }
        } else {
            if let Done::Jump(t) = flow {
                return $crate::interp::dsl::step_result($cx, $fp, end, ($fp, t, $acc));
            }
        });
        debug_assert!($acc != 0, "a plain step with accumulator 0");
        $acc
    }};
}
pub(crate) use step_body;

/// `interp::step_op`: one function per hot opcode ([`if_hot`]) with the ABI of a table entry
/// ([`crate::layout::RtFn1`]: `Cx`, frame, bytecode offset, accumulator), and the table of them. A
/// function decodes the instruction at the offset (one-byte scale), runs the T0 fast body and gives the
/// step result ([`step_result`]):
///
/// ```text
/// Next          the accumulator
/// Jump          step_result
/// Record        the T0 no-change test (`profile::adds_bit`); a new bit: `step_record`
/// RecordPair    the same for a pair with null or undefined; else `step_record_pair`
/// Cold          `native::step_cold`: the cold body of the match loop
/// ```
///
/// A prefix byte is `native::step_wide` or `native::step_extra_wide`. Every other byte of the
/// table (a call, a cold opcode, no opcode) is `native::step_generic`. The functions are no
/// `ep9h__` handlers. T1 text calls them through the shared stub of the opcode
/// (`layout::RT_STEPS`), the step entries 14, 18 and 19 jump to them.
macro_rules! expand_step_op {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        $( $crate::interp::dsl::if_hot!($name {
            $crate::native::native_fns! {
                /// # Safety
                /// As [`crate::native::step_at`]; the instruction at `off` is this one at one-byte
                /// scale.
                #[inline(never)]
                #[allow(non_snake_case, unused_mut, unused_variables, unused_unsafe, unreachable_code)]
                unsafe fn $name(
                    cx: *mut $crate::layout::NativeCx,
                    fp: *mut u64,
                    off: u32,
                    acc: u64,
                ) -> u64 {
                    // SAFETY: caller contract.
                    let (cx, pc) = match unsafe { $crate::native::step_at(cx, fp, off, Some($code)) } {
                        Ok(at) => at,
                        // SAFETY: caller contract; it gives the internal error.
                        Err(cx) => return unsafe { $crate::native::step_bad(cx, fp, off, acc) },
                    };
                    // SAFETY: caller contract.
                    unsafe { $crate::interp::dsl::count_step_at($code, pc, fp) };
                    $crate::interp::dsl::step_body!($name, (cx, pc, fp, acc, st),
                        operands: ($($oname: $okind),*),
                        first: {
                            $crate::t1_step::if_split!($name {
                                if $crate::t1_step::split::$name(&st, $($oname),*) {
                                    // SAFETY: caller contract: the same instruction and the same state.
                                    return unsafe { apart::$name(cx, pc, fp, acc) };
                                }
                                const LEN: usize = $crate::interp::dsl::one_byte_len(ep9_bytecode::Opcode::$name);
                                let cold = $crate::interp::match_loop::cold::$name;
                                // SAFETY: caller contract; the cold body of this instruction.
                                return unsafe { $crate::native::step_cold(cx, pc, fp, acc, cold, LEN) };
                            } else {});
                            $crate::t1_step::if_front!($name {
                                let done = $crate::t1_step::front::$name(&mut st, $($oname),*);
                                if done != 0 {
                                    return done;
                                }
                            } else {});
                        })
                }
            }
        } else {}); )*

        /// The step for the operands that `t1_step::split` picks: the short body of `t1_step::front`, then the
        /// T0 fast body. The step goes there with a jump and gives its other operands (a typed array) to the
        /// cold body, so these pay for no register that the 2 bodies save.
        mod apart {
            use super::*;
            $( $crate::t1_step::if_split!($name {
                $crate::interp::dsl::handler! {
                    /// # Safety
                    /// `pc` is the start of this one-byte-scale instruction in the bytecode of the live top
                    /// frame `fp`.
                    #[inline(never)]
                    #[allow(non_snake_case, unused_mut, unused_variables, unused_unsafe, unreachable_code)]
                    pub(super) fn $name(cx, pc, fp, acc) {
                        $crate::interp::dsl::step_body!($name, (cx, pc, fp, acc, st),
                            operands: ($($oname: $okind),*),
                            first: {
                                let done = $crate::t1_step::front::$name(&mut st, $($oname),*);
                                if done != 0 {
                                    return done;
                                }
                            })
                    }
                }
            } else {}); )*
        }

        /// The lean step of each first byte of an instruction.
        pub(crate) static TABLE: [RtFn1; 256] = {
            let mut t = [$crate::native::step_generic as RtFn1; 256];
            $( $crate::interp::dsl::if_hot!($name { t[$code] = $name as RtFn1; } else {}); )*
            t[ep9_bytecode::Opcode::Wide as usize] = $crate::native::step_wide as RtFn1;
            t[ep9_bytecode::Opcode::ExtraWide as usize] = $crate::native::step_extra_wide as RtFn1;
            t
        };
    };
}
pub(crate) use expand_step_op;

/// The record of a lean step whose bit is new ([`crate::profile::adds_bit`]): as [`settle_at`],
/// nothing in an `ics_only` isolate. T1 text runs a case in line only when its site has the bit, so this
/// record is what ends the steps of a new case. Gives `acc`.
///
/// # Safety
/// `pc` is an instruction of verified code in the live top frame `fp`.
#[cold]
#[inline(never)]
pub(crate) unsafe fn step_record(
    cx: &mut crate::interp::Cx,
    pc: *const u8,
    fp: *mut u64,
    acc: u64,
    r: crate::profile::Rec,
) -> u64 {
    if crate::profile::records_at(fp) {
        // SAFETY: caller contract.
        let st = unsafe { crate::interp::St::new(cx, pc, fp, acc, pc) };
        crate::profile::record(&st, r);
    }
    acc
}

/// [`step_record`] for a comparison pair; the one-byte slot operand is at `PLACE & 0xFF`
/// ([`slot_place`]).
///
/// # Safety
/// As [`step_record`], and `pc` is a one-byte-scale instruction with that slot operand.
#[inline(never)]
pub(crate) unsafe fn step_record_pair<const PLACE: u64>(
    cx: &mut crate::interp::Cx,
    pc: *const u8,
    fp: *mut u64,
    acc: u64,
    l: u64,
    r: u64,
) -> u64 {
    if crate::profile::records_at(fp) {
        // SAFETY: caller contract.
        let slot = unsafe { *pc.add((PLACE & 0xFF) as usize) };
        // SAFETY: caller contract.
        let st = unsafe { crate::interp::St::new(cx, pc, fp, acc, pc) };
        crate::profile::record_pair(&st, crate::profile::Pair::new(FSlot(u32::from(slot)), l, r));
    }
    acc
}

// ---- T1 S6 head 2: the lean calls of entry 22 `call_push` -------------------------------------

/// The lean call list: the call opcodes whose fast body pushes the frame of the callee
/// (`Construct`: the construct stub frame and the callee frame).
macro_rules! if_lean_call {
    (CallAnyReceiver { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallProperty0 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallProperty1 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallProperty2 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallUndefinedReceiver { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallUndefinedReceiver0 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallUndefinedReceiver1 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CallUndefinedReceiver2 { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (Construct { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    ($other:ident { $($y:tt)* } else { $($n:tt)* }) => { $($n)* };
}
pub(crate) use if_lean_call;

/// `interp::step_call`: one function per lean call ([`if_lean_call`]) with the handler ABI, but
/// with `resume` (the pad P of entry 22) in place of the accumulator, and the table of them. It
/// runs the T0 fast body of the one-byte-scale call at `pc`. The frame that the body pushed
/// right above `fp` gets the resume marker before P as its return pc; the sampled call record
/// runs after the push, as in T0. A cold call is `native::step_call_cold`. Every other byte is
/// `native::call_generic`.
macro_rules! expand_step_call {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        $( $crate::interp::dsl::if_lean_call!($name {
            $crate::interp::dsl::handler! {
                /// # Safety
                /// `pc` is the start of this one-byte-scale call in the bytecode of the live top
                /// frame `fp`, whose offset slot names it; `resume` follows a resume marker in
                /// the text of the form T code of `fp`.
                #[inline(never)]
                #[allow(non_snake_case, unused_mut, unused_unsafe)]
                fn $name(cx, pc, fp, resume) {
                    $crate::interp::dsl::count_step($code);
                    // SAFETY: caller contract.
                    let (len, ($($oname,)*)) = unsafe {
                        $crate::interp::dsl::decode!($crate::interp::dsl::S1, pc; $($oname: $okind),*)
                    };
                    let end = pc.wrapping_add(len);
                    let acc = $crate::native::call_acc(cx, $code);
                    // SAFETY: caller contract, as in the threaded handlers.
                    let mut st = unsafe { St::new(&mut *cx, pc, fp, acc, end) };
                    let (to, sampled) =
                        match $crate::interp::ops::$name::fast(&mut st, $($oname),*) {
                            Flow::Jump(t) => (t, None),
                            Flow::JumpRecordCall(t, s) => (t, Some(s)),
                            _ => {
                                let cold = $crate::interp::match_loop::cold::$name;
                                // SAFETY: caller contract; the cold body of this call.
                                return unsafe {
                                    $crate::native::step_call_cold(cx, pc, fp, resume, cold, len)
                                };
                            }
                        };
                    let (new, acc) = (st.fp, st.acc);
                    if let Some(s) = sampled {
                        // SAFETY: the fast body just pushed the frame `new`.
                        unsafe { $crate::interp::dsl::step_call_record(cx, to, new, s) };
                    }
                    // SAFETY: the frames of the call are live, and `resume` follows a marker.
                    unsafe { $crate::native::call_resumes_at(fp, new, resume) };
                    cx.out_fp = new;
                    cx.out_pc = to;
                    cx.tier.out_acc = acc;
                    0
                }
            }
        } else {}); )*

        /// The lean call of each first byte of an instruction.
        pub(crate) static TABLE: [Handler; 256] = {
            let mut t = [$crate::native::call_generic as Handler; 256];
            $( $crate::interp::dsl::if_lean_call!($name { t[$code] = $name as Handler; } else {}); )*
            t
        };
    };
}
pub(crate) use expand_step_call;

/// The sampled record of a lean call (`Flow::JumpRecordCall`) for the Call slot `s`, after the
/// push: as [`settle_at`], nothing in an `ics_only` isolate.
///
/// # Safety
/// `fp` is the frame that the fast body of the call just pushed, and `pc` its first pc.
#[cold]
#[inline(never)]
pub(crate) unsafe fn step_call_record(
    cx: &mut crate::interp::Cx,
    pc: *const u8,
    fp: *mut u64,
    s: FSlot,
) {
    if crate::profile::records_at(crate::error::FrameRef(fp).caller().0) {
        // SAFETY: caller contract.
        let st = unsafe { crate::interp::St::new(cx, pc, fp, crate::frame::UNDEFINED, pc) };
        crate::profile::record_call_pushed(&st, s);
    }
}

// ---- T1 S6 head 3b: the named steps of T1 code by IC state -----------------------------------
//
// At the end of the file, so no cited line moves.

/// [`count_step`], and in a `tier-stats` build 1 more at the IC state that a named load, store
/// or define finds at its site (`ic::named_state`), also behind a prefix: the state
/// before the step runs.
///
/// # Safety
/// `pc` is an instruction start of verified code in the live top frame `fp`, and `op` its byte.
#[inline(always)]
pub(crate) unsafe fn count_step_at(op: u8, pc: *const u8, fp: *mut u64) {
    count_step(op);
    #[cfg(feature = "tier-stats")]
    // SAFETY: caller contract.
    if let Some((class, state)) = unsafe { named_site(pc, fp) } {
        NAMED[class][state].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(feature = "tier-stats"))]
    let _ = (pc, fp);
}

/// The class (0 a load, 1 a store, 2 a define) and the IC state of the named instruction at
/// `pc`; `None` for another instruction.
///
/// # Safety
/// As [`count_step_at`].
#[cfg(feature = "tier-stats")]
pub(crate) unsafe fn named_site(pc: *const u8, fp: *mut u64) -> Option<(usize, usize)> {
    use ep9_bytecode::Opcode as O;
    let fi = crate::error::FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode, and
    // `pc` lies in it (caller contract).
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let insn = ep9_bytecode::decode_at(code, (pc.addr() - fi.code.addr()) as u32).ok()?;
    let class = match insn.opcode {
        O::GetNamedProperty | O::GetNamedPropertyStar => 0,
        O::SetNamedProperty => 1,
        O::DefineNamedOwnProperty => 2,
        _ => return None,
    };
    // Operand 0 is the object register (FRAME 2: an input is below the header), operand 2 the
    // feedback slot.
    let r = insn.operand(0) as isize;
    let r = if r < 0 { r - HEADER as isize } else { r };
    // SAFETY: a register operand of verified code in the live frame `fp`.
    let o = unsafe { *fp.offset(r) };
    Some((class, crate::ic::named_state(fi, o, insn.operand(2) as u32)))
}

/// The IC states of `tier::named_step_counts`.
const NAMED_STATES: usize = 14;

/// The counts of [`count_step_at`] by class and state: process totals.
#[cfg(feature = "tier-stats")]
static NAMED: [[core::sync::atomic::AtomicU64; NAMED_STATES]; 3] =
    [const { [const { core::sync::atomic::AtomicU64::new(0) }; NAMED_STATES] }; 3];

/// The counts of [`count_step_at`] so far (`tier::named_step_counts`): zeros without the
/// feature.
pub(crate) fn named_step_counts() -> [[u64; NAMED_STATES]; 3] {
    #[cfg(feature = "tier-stats")]
    return core::array::from_fn(|c| {
        core::array::from_fn(|i| NAMED[c][i].load(core::sync::atomic::Ordering::Relaxed))
    });
    #[cfg(not(feature = "tier-stats"))]
    [[0; NAMED_STATES]; 3]
}

// ---- the branch after a test (BRANCH-AHEAD) ---------------------------------------------------
//
// At the end of the file, so no cited line moves.
//
// BytecodeGen puts a `JumpIfTrue` or a `JumpIfFalse` after nearly every test (`if (a < b)`,
// a `switch` case, a loop condition), and in a large function the prefixed form of it. The
// threaded handler of a test knows the boolean and has the next opcode in a register for its
// dispatch, so it takes such a branch itself and dispatches the instruction the branch goes to:
//
// ```text
// before   TestEqualStrict ──dispatch──> Wide ──(x86-64: its cold block, a jump table)──> target
//          TestEqualStrict ──dispatch──> JumpIfTrue ──dispatch──> target
// now      TestEqualStrict (reads the branch too) ──dispatch──> target
// ```
//
// Only the dispatch of the threaded expansions does this. The branch reads the accumulator and
// changes only the pc, so the state at the target is the one that the branch's own handler
// gives; a forward jump polls nothing and records nothing. The match loop, the prefixed step
// and the steps of T1 code run each instruction on its own, as before.

/// True for the tests whose dispatch looks at the branch after them ([`branch_ahead`]): their
/// result is a boolean in the accumulator, and their fast body goes on at the next instruction.
/// [`branch_ahead_of`] names the same opcodes.
pub(crate) const fn looks_ahead(op: ep9_bytecode::Opcode) -> bool {
    use ep9_bytecode::Opcode as O;
    matches!(
        op,
        O::TestEqual
            | O::TestEqualStrict
            | O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual
            | O::TestReferenceEqual
            | O::TestNull
            | O::TestUndefined
            | O::TestTypeOf
            | O::LogicalNot
            | O::ToBooleanLogicalNot
    )
}

/// The dispatch of the threaded handler `$name` looks at the branch after its test
/// ([`branch_ahead`]) if [`looks_ahead`] holds for it; else at the `Star` ([`star_ahead_of`]).
macro_rules! branch_ahead_of {
    (@ahead $name:ident, $tail:tt, $($a:ident),*) => {{
        const _: () = assert!($crate::interp::dsl::looks_ahead(ep9_bytecode::Opcode::$name));
        $crate::interp::dsl::branch_ahead!($tail, $($a),*);
    }};
    ($tail:tt, TestEqual, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestEqual, $tail, $($a),*)
    };
    ($tail:tt, TestEqualStrict, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestEqualStrict, $tail, $($a),*)
    };
    ($tail:tt, TestLessThan, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestLessThan, $tail, $($a),*)
    };
    ($tail:tt, TestGreaterThan, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestGreaterThan, $tail, $($a),*)
    };
    ($tail:tt, TestLessThanOrEqual, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestLessThanOrEqual, $tail, $($a),*)
    };
    ($tail:tt, TestGreaterThanOrEqual, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestGreaterThanOrEqual, $tail, $($a),*)
    };
    ($tail:tt, TestReferenceEqual, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestReferenceEqual, $tail, $($a),*)
    };
    ($tail:tt, TestNull, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestNull, $tail, $($a),*)
    };
    ($tail:tt, TestUndefined, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestUndefined, $tail, $($a),*)
    };
    ($tail:tt, TestTypeOf, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead TestTypeOf, $tail, $($a),*)
    };
    ($tail:tt, LogicalNot, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead LogicalNot, $tail, $($a),*)
    };
    ($tail:tt, ToBooleanLogicalNot, $($a:ident),*) => {
        $crate::interp::dsl::branch_ahead_of!(@ahead ToBooleanLogicalNot, $tail, $($a),*)
    };
    ($tail:tt, $other:ident, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead_of!($tail, $other, $($a),*)
    };
}
pub(crate) use branch_ahead_of;

/// The branch after a test whose next instruction is `$next` and whose result is the boolean
/// `$acc`: if `$next` is a `JumpIfTrue` or a `JumpIfFalse`, alone or behind a `Wide` prefix,
/// dispatches its target or the instruction after it; else goes on (the caller dispatches
/// `$next`). No other branch and no `ExtraWide` form (a jump past 64 KB): their handlers run.
///
/// Each arm is a branch of the processor with a dispatch of its own, as in the branch's own
/// handler: a select would make the next pc, and with it every operand read after it, wait for
/// the values that the test compared.
macro_rules! branch_ahead {
    ($tail:tt, $cx:ident, $next:ident, $fp:ident, $acc:ident) => {{
        use $crate::interp::dsl::ahead;
        debug_assert!($acc == $crate::frame::TRUE || $acc == $crate::frame::FALSE);
        // SAFETY: `$next` is an instruction start of verified code.
        let op = unsafe { *$next };
        if ahead::is_branch(op) {
            $crate::interp::dsl::count_t0($cx);
            if ahead::takes(op, $acc) {
                // SAFETY: a verified one-byte branch at `$next`.
                let to = ahead::apart(unsafe { ahead::target::<$crate::interp::dsl::S1>($next) });
                $crate::interp::dsl::branch_ahead!(@go $tail, $cx, to, $fp, $acc);
            }
            let to = ahead::apart($next.wrapping_add(ahead::LEN));
            $crate::interp::dsl::branch_ahead!(@go $tail, $cx, to, $fp, $acc);
        }
        if op == ep9_bytecode::Opcode::Wide as u8 {
            // SAFETY: verified code: an opcode byte follows the prefix.
            let op = unsafe { *$next.add(1) };
            if ahead::is_branch(op) {
                $crate::interp::dsl::count_t0($cx);
                if ahead::takes(op, $acc) {
                    // SAFETY: a verified branch with a `Wide` prefix at `$next`.
                    let to = ahead::apart(unsafe { ahead::target::<$crate::interp::dsl::S2>($next) });
                    $crate::interp::dsl::branch_ahead!(@go $tail, $cx, to, $fp, $acc);
                }
                let to = ahead::apart($next.wrapping_add(ahead::WIDE_LEN));
                $crate::interp::dsl::branch_ahead!(@go $tail, $cx, to, $fp, $acc);
            }
        }
    }};
    (@go $tail:tt, $cx:ident, $to:ident, $fp:ident, $acc:ident) => {{
        // SAFETY: `$to` is an instruction start of verified code: the target of a branch, or
        // the instruction after it.
        let h = $cx.table[unsafe { *$to } as usize];
        // SAFETY: the table holds handlers of this expansion; the state is valid.
        unsafe { $tail h($cx, $to, $fp, $acc) }
    }};
}
pub(crate) use branch_ahead;

/// The parts of [`branch_ahead`].
pub(crate) mod ahead {
    use super::Scale;
    use crate::frame::{FALSE, TRUE};
    use ep9_bytecode::{Opcode, OperandScale};

    // The low bit of the opcode says which boolean takes the branch, as the low bit of a
    // boolean says which one it is.
    const _: () = {
        assert!(Opcode::JumpIfTrue as u8 & 1 == 1);
        assert!(Opcode::JumpIfFalse as u8 == Opcode::JumpIfTrue as u8 + 1);
        assert!(TRUE & 1 == 1 && FALSE & 1 == 0);
    };

    /// The length of a one-byte `JumpIfTrue` or `JumpIfFalse`.
    pub(crate) const LEN: usize = Opcode::JumpIfTrue.info().size(OperandScale::Single);
    /// The length of one behind a `Wide` prefix, the prefix included.
    pub(crate) const WIDE_LEN: usize = Opcode::JumpIfTrue.info().size(OperandScale::Wide);

    /// True for `JumpIfTrue` and `JumpIfFalse`.
    #[inline(always)]
    pub(crate) fn is_branch(op: u8) -> bool {
        op.wrapping_sub(Opcode::JumpIfTrue as u8) <= 1
    }

    /// True if the branch `op` ([`is_branch`]) jumps with the boolean `acc`.
    #[inline(always)]
    pub(crate) fn takes(op: u8, acc: u64) -> bool {
        (u64::from(op) ^ acc) & 1 == 0
    }

    /// The target of the branch at `pc` (at its prefix, if it has one), as `St::fwd` finds it:
    /// the offset counts from `pc`.
    ///
    /// # Safety
    /// `pc` is a branch of verified code at scale `S`.
    #[inline(always)]
    pub(crate) unsafe fn target<S: Scale>(pc: *const u8) -> *const u8 {
        // SAFETY: caller contract: the offset follows the prefix and the opcode byte.
        let off = unsafe { super::read_unsigned::<S>(pc.add(S::PREFIX + 1)) };
        pc.wrapping_add(off as usize)
    }

    /// The register of the one-byte `Star` at `pc` (as its own handler decodes it), and the
    /// instruction after it.
    ///
    /// # Safety
    /// `pc` is a one-byte `Star` of verified code.
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", not(no_tail_calls))
    ))]
    #[inline(always)]
    pub(crate) unsafe fn star(pc: *const u8) -> (super::R, *const u8) {
        // SAFETY: caller contract: the operand byte follows the opcode.
        let (len, (dst,)) = unsafe { super::decode!(super::S1, pc; dst: RegOut) };
        (dst, pc.wrapping_add(len))
    }

    /// `pc`, through an empty `asm!` block, so the arm stays a branch: LLVM makes no select of
    /// an arm with an `asm!` block and does not merge two of them.
    #[inline(always)]
    pub(crate) fn apart(pc: *const u8) -> *const u8 {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let mut a = pc.expose_provenance();
            // SAFETY: an empty block (a comment): no instruction, no memory access, no flag
            // change. `a` comes back as it went in.
            unsafe {
                core::arch::asm!(
                    "/* {a} */",
                    a = inout(reg) a,
                    options(nomem, nostack, preserves_flags)
                );
            }
            core::ptr::with_exposed_provenance(a)
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            pc
        }
    }
}

// ---- the `Star` after a value (x86-64, aarch64) -----------------------------------------------
//
// BytecodeGen puts a `Star` after most of the opcodes that `star_ahead_of` names. Their threaded
// handlers have the next opcode in a register for the dispatch, so they run such a `Star`
// themselves:
//
// ```text
// before   Add ──dispatch──> Star ──dispatch──> next
// now      Add (stores the accumulator too) ──dispatch──> next
// ```
//
// A dispatch jump that is guessed wrong costs far more than the compare, which is one more
// instruction in each run with no `Star` after it (aarch64, 8 JetStream programs: instructions
// +0.3%, cycles -2.8%; crypto +0.7% and -16%).
//
// The `Star` cannot throw, polls nothing and records nothing, so the state after it is the one
// that its own handler gives. A break byte in its place is another opcode: its handler runs.

/// The dispatch of the threaded handler `$name` runs the `Star` after it ([`star_ahead`]) or the
/// `Return` after it ([`return_ahead`]) if `$name` is one of these; else nothing. Each of them goes on
/// at the next instruction from its fast body. A handler that always ends in its cold block gains
/// nothing here.
///
/// `GetKeyedProperty` is not in the list (2026-12-23): the geomean of 10 JetStream programs is
/// the same without it, and it cost a loop where an `Add` follows the load (`s = s + D[i & 1023]`
/// over doubles) on Zen 3: 0.76 to 0.78 of the old speed with it, 1.07 to 1.09 without it.
macro_rules! star_ahead_of {
    ($tail:tt, LdaCurrentContext, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, Return, $($a:ident),*) => {
        $crate::interp::dsl::return_ahead!($tail, $($a),*)
    };
    ($tail:tt, LdaUndefined, $($a:ident),*) => {
        $crate::interp::dsl::return_ahead!($tail, $($a),*)
    };
    ($tail:tt, Add, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, Sub, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, Mul, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, Inc, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, Dec, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, ToNumeric, $($a:ident),*) => {
        $crate::interp::dsl::star_ahead!($tail, $($a),*)
    };
    ($tail:tt, $other:ident, $($a:ident),*) => {};
}
pub(crate) use star_ahead_of;

/// x86-64 and aarch64: the whole dispatch of `$next`. If it is a one-byte `Star`, stores the
/// accumulator to its register and dispatches the instruction after it. A `Star` behind a prefix
/// runs in its own handler. Other targets, and aarch64 with no optimization (`no_tail_calls`,
/// build.rs): nothing (the caller dispatches `$next`). LLVM lets both arms end in one dispatch jump;
/// on x86-64 a copy with a jump for each arm was not faster.
macro_rules! star_ahead {
    ($tail:tt, $cx:ident, $next:ident, $fp:ident, $acc:ident) => {{
        #[cfg(any(target_arch = "x86_64", all(target_arch = "aarch64", not(no_tail_calls))))]
        {
            let to = $crate::interp::dsl::dispatch_pc($next);
            // SAFETY: `to` is an instruction start of verified code or a VM stub.
            let op = unsafe { *to };
            if op != ep9_bytecode::Opcode::Star as u8 {
                let h = $cx.table[op as usize];
                // SAFETY: the table holds handlers of this expansion; the state is valid.
                unsafe { $tail h($cx, to, $fp, $acc) }
            }
            $crate::interp::dsl::count_t0($cx);
            #[cfg(test)]
            $crate::interp::dsl::star_count::STAR_AHEAD.with(|n| n.set(n.get() + 1));
            // SAFETY: a verified one-byte `Star` at `to`.
            let (dst, after) = unsafe { $crate::interp::dsl::ahead::star(to) };
            // SAFETY: `dst` is a register of the frame `$fp`, `after` an instruction start.
            let mut st = unsafe { St::new($cx, to, $fp, $acc, after) };
            st.set_reg(dst, $acc);
            let St { cx, fp, acc, next, .. } = st;
            let to = $crate::interp::dsl::ahead::apart(next);
            // SAFETY: as above.
            let h = cx.table[unsafe { *to } as usize];
            // SAFETY: as above.
            unsafe { $tail h(cx, to, fp, acc) }
        }
    }};
}
pub(crate) use star_ahead;

// ---- the `Return` after an instruction (x86-64) -----------------------------------------------
//
// ```text
// LdaUndefined ──> Return    the end of a function with no `return x`
// Return ──> Return          `return f(x)`: the caller goes on at its own `Return`
// ```
//
// The handler on the left runs the `Return` on the right, as [`branch_ahead`] does. A `Return` pops the
// frame, polls nothing and records nothing. Measured on mobx-startup, a program of short functions:
// 1.3% to 2.4% less time on x86-64. Only x86-64, for the reason of [`star_ahead`]: on aarch64 the
// compare is one more instruction in each run with no `Return` after it (0.1% to 0.3% of the
// instructions of mobx-startup, ML and doxbee-async, and no program had a gain). The same step was
// tried for the `Return` after an `Ldar` or a `ToBoolean`, `LdaUndefined; Return` after a named store,
// the `Star` after a `Return` or a constant, and a truth jump after an `Ldar`, a `Return` or a named
// load: no gain, a loss on some processors, or one more register to save in a hot handler.

/// x86-64: the `Return` at `$next`: if there is one, the whole dispatch of it; else nothing (the
/// caller dispatches `$next`). Other targets: nothing.
macro_rules! return_ahead {
    ($tail:tt, $cx:ident, $next:ident, $fp:ident, $acc:ident) => {{
        #[cfg(target_arch = "x86_64")]
        // SAFETY: `$next` is an instruction start of verified code or a VM stub.
        if unsafe { *$next } == ep9_bytecode::Opcode::Return as u8 {
            $crate::interp::dsl::count_t0($cx);
            #[cfg(test)]
            $crate::interp::dsl::star_count::RETURN_AHEAD.with(|n| n.set(n.get() + 1));
            // SAFETY: a verified `Return` of the live top frame `$fp`.
            let mut st = unsafe { St::new($cx, $next, $fp, $acc, $next) };
            let to = match $crate::interp::ops::Return::fast(&mut st) {
                Done::Next => st.next,
                Done::Jump(t) => t,
            };
            let St { cx, fp, acc, .. } = st;
            let to = $crate::interp::dsl::ahead::apart(to);
            // SAFETY: `to` is an instruction start of the caller or a VM stub.
            let h = cx.table[unsafe { *to } as usize];
            // SAFETY: the table holds handlers of this expansion; the state is valid.
            unsafe { $tail h(cx, to, fp, acc) }
        }
    }};
}
pub(crate) use return_ahead;

/// Test builds only: the runs of some steps on this thread, first the `Star`s that the dispatch
/// before them ran.
#[cfg(test)]
pub(crate) mod star_count {
    thread_local! {
        pub(crate) static STAR_AHEAD: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
        /// The `Return`s that [`return_ahead`] ran.
        pub(crate) static RETURN_AHEAD: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
        /// The compares that [`int_branch`] ran, each with the branch after it.
        pub(crate) static INT_BRANCH: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
        /// The elements that `interp::load_short` found for `GetKeyedProperty`.
        pub(crate) static ELEMENT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
    }
}

/// [`settle`] for 1 instruction of the function of the live frame `fp` (a step of T1 code, a prefixed
/// instruction): it asks the function (`profile::records_at`), and only at a record. `fp` is the frame of the
/// instruction: `st` has the one of the callee after a call.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn settle_at(
    f: crate::interp::Flow,
    st: &crate::interp::St<'_>,
    fp: *mut u64,
) -> crate::interp::Flow {
    use crate::interp::Flow;
    match f {
        Flow::Record(_) | Flow::RecordPair(_) | Flow::JumpRecordCall(..) => {
            settle(f, st, crate::profile::records_at(fp))
        }
        f => f,
    }
}
