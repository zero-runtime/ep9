//! The T0 interpreter (H15): one DSL over `ep9_bytecode::for_each_opcode!`, three expansions.
//!
//! ```text
//! ep9_bytecode::for_each_opcode!  (names, bytes, operand kinds)          ops.rs: one body per opcode
//!        │                                                                   fast: Flow {Next, Jump, Cold}
//!        ├── expand_threaded![return, "sib"|"ics", full|ics_only] (b) sibling   cold: Done {Next, Jump}
//!        ├── expand_threaded![become, "become"|"bics", ..]         (c) nightly `become`
//!        ├── expand_match![]                    (a) loop { match }
//!        └── expand_scaled![]                   Wide / ExtraWide instructions (out of line)
//! ```
//!
//! | Rule (H15) | Where |
//! |---|---|
//! | Handler = `unsafe fn(&mut Cx, pc, fp, acc) -> u64`, ≤ 4 register-wide args; x86-64: `extern "sysv64-unwind"` on every OS (`extern "sysv64"` under `panic = "abort"`) | [`Handler`], `dsl::AtMostFourRegArgs`, `dsl::handler!` |
//! | `Cx` holds the 256-entry dispatch table at offset 0 | [`Cx`] const assert |
//! | Every runtime call is in a cold block; the fast handler reaches it by a tail jump | `ops.rs` `cold` bodies, `<op>_cold` handlers |
//! | Symbols `ep9h__<exp>__<tail\|exit>__<Op>`, match loop `ep9loop__match__run` | `dsl.rs` (read by `cargo xtask disasm-check`) |
//! | Debug builds use the match loop; release builds use sibling calls on every target | [`Dispatch::DEFAULT`] |
//!
//! Handlers return the accumulator bits to the host only through the VM-internal `Exit`
//! opcode (byte 0xFF, never in verified bytecode). 0 means "exception pending".

pub(crate) mod access_short;
pub(crate) mod call_short;
pub(crate) mod dsl;
pub(crate) mod load_short;
#[cfg(target_arch = "x86_64")]
mod num;
pub(crate) mod ops;
pub(crate) mod slow;
pub(crate) mod tag;

use core::sync::atomic::AtomicU32;

use ep9_bytecode::Opcode;

use crate::frame::{HOLE, UNDEFINED, native_ptr, slot};
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

/// A handler: `(cx, pc, fp, acc) -> result` (H15). The result is the accumulator bits the run
/// returns (0 = exception pending). x86-64 handlers use the SysV ABI on every OS (see
/// `dsl::handler!`); other targets use the Rust ABI.
#[cfg(all(target_arch = "x86_64", panic = "unwind"))]
pub(crate) type Handler =
    unsafe extern "sysv64-unwind" fn(&mut Cx, *const u8, *mut u64, u64) -> u64;
/// A handler: `(cx, pc, fp, acc) -> result` (H15), x86-64 with `panic = "abort"`: plain
/// `sysv64`, because a call to an `-unwind` function from abort code needs an abort landing
/// pad, and that pad stops the sibling call (see `dsl::handler!`).
#[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
pub(crate) type Handler = unsafe extern "sysv64" fn(&mut Cx, *const u8, *mut u64, u64) -> u64;
/// A handler: `(cx, pc, fp, acc) -> result` (H15). The result is the accumulator bits the run
/// returns (0 = exception pending).
#[cfg(not(target_arch = "x86_64"))]
pub(crate) type Handler = unsafe fn(&mut Cx, *const u8, *mut u64, u64) -> u64;

/// VM-internal opcode: leave the dispatch and return the accumulator to Rust.
pub(crate) const OP_EXIT: u8 = 0xFF;
/// Spike B placement (b), feature `spike-native` only (P4-PLACEMENT-B): the VM stub byte whose
/// handler tail-enters the (b) code of the top frame's function (`native::ENTER_B_STUB`).
#[cfg(feature = "spike-native")]
pub(crate) const OP_ENTER_B: u8 = 0xFD;
/// VM-internal opcode: the `[[Construct]]` result check of a construct stub frame.
pub(crate) const OP_CONSTRUCT_RETURN: u8 = 0xFE;

/// The return pc of every frame entered from Rust.
pub(crate) static EXIT_STUB: [u8; 1] = [OP_EXIT];
/// The return pc of a constructor frame called from JS.
pub(crate) static CONSTRUCT_RETURN_STUB: [u8; 1] = [OP_CONSTRUCT_RETURN];

const _: () = {
    assert!(Opcode::from_u8(OP_EXIT).is_none());
    assert!(Opcode::from_u8(OP_CONSTRUCT_RETURN).is_none());
};
/// Interrupt budget: one unit per loop back edge and per function entry (04 §2).
#[cfg(not(feature = "tier-stress"))]
pub(crate) const BUDGET: i64 = 10_000;

/// The dispatch expansion an isolate runs (H15). All of them are built; the choice is a
/// runtime value so tests can compare them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dispatch {
    /// (a) `loop { match }`.
    Match,
    /// (b) one handler per opcode, each ends in `return table[op](..)`.
    Sibling,
    /// (c) the same with `become` (nightly, feature `become`).
    #[cfg(feature = "become")]
    Become,
}

impl Dispatch {
    /// The release expansion (H15 ADR, T0 result of 2026-10-21): sibling calls on every target.
    /// On x86-64 the T0 match loop has one dispatch jump (LLVM does not copy it into the
    /// arms), and sibling was faster on every sampled CPU model
    /// (docs/measurements/2026-10-21-t0-dispatch-x64.md).
    pub const RELEASE: Dispatch = Dispatch::Sibling;

    /// Debug builds use the match loop on every target (debug sibling calls are real calls).
    pub const DEFAULT: Dispatch = if cfg!(debug_assertions) {
        Dispatch::Match
    } else {
        Dispatch::RELEASE
    };

    /// Every expansion this build has.
    pub const ALL: &'static [Dispatch] = &[
        Dispatch::Match,
        Dispatch::Sibling,
        #[cfg(feature = "become")]
        Dispatch::Become,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Dispatch::Match => "match",
            Dispatch::Sibling => "sibling",
            #[cfg(feature = "become")]
            Dispatch::Become => "become",
        }
    }

    pub(crate) fn table(self, feedback: crate::exec::Feedback) -> &'static [Handler; 256] {
        match self {
            Dispatch::Match | Dispatch::Sibling => pick(&sibling::TABLE, &sib_ics::TABLE, feedback),
            #[cfg(feature = "become")]
            Dispatch::Become => pick(&tail::TABLE, &tail_ics::TABLE, feedback),
        }
    }
}

/// Interpreter context (H15): the dispatch table at offset 0, then the fields handlers read.
/// It holds no GC-visible state (see `runtime.rs`).
///
/// The field list is a native-code contract: `crate::layout` exports the offsets native code
/// reads (`CX_*`). M5-P0 (C-18) removed the prototype epoch copy (V9-D7; the IC hit paths
/// read validity cells) and made the three native fields unconditional, so the layout is the
/// same in every build; the list is frozen for month 5.
#[repr(C)]
pub(crate) struct Cx {
    pub table: [Handler; 256],
    pub rt: *const Runtime,
    /// Frames must end at or below this slot (VM stack cap).
    pub stack_limit: *mut u64,
    /// Interrupt budget; a poll runs when it reaches 0.
    pub budget: i64,
    /// The global object (a copy of a realm root; cells never move).
    pub global_this: u64,
    /// Results of runtime calls that switch frames: the next fp and pc.
    pub out_fp: *mut u64,
    pub out_pc: *const u8,
    pub dispatch: Dispatch,
    /// Calls of a function before T0 makes its feedback vector (H16; 0 = at once, `u32::MAX`
    /// = never). From `IsolateConfig::feedback_threshold`; see `feedback.rs`.
    pub feedback_threshold: u32,
    // ---- appended in M2-P0 (no field above moves; the poll fields are fixed for month 2) ----
    /// The isolate's interrupt word (`Runtime::terminate`, bits in [`interrupt`]), read at
    /// the interrupt poll (`slow::interrupt`). Other threads set bits (`TerminateHandle`).
    pub interrupt: *const AtomicU32,
    /// The lowest native stack address native code may reach (`Runtime::native_limit`,
    /// copied so a JIT prologue compares one `Cx` field). Unconditional since M5-P0 (C-18):
    /// before, it existed with feature `spike-native` only, so the `Cx` layout depended on
    /// the features.
    pub native_limit: usize,
    /// The runtime functions native code calls (`native::RUNTIME_TABLE` with feature
    /// `spike-native`; null in a build without it). Unconditional since M5-P0 (C-18).
    pub runtime_table: *const crate::layout::RuntimeTable,
    // ---- appended in M3-P0 (no field above moves; the list is frozen for month 3) ----
    /// The current realm: a REALM cell (a copy of the `Root::Realm` root, like
    /// `global_this`; OBJECT_LAYOUT 3). M3-P1 REALMS switches it on a cross-realm call.
    pub realm: u64,
    /// The isolate's unit-data directory (SP-UNIT, H35-Q9, the unit-data register); 0 =
    /// none. Unconditional since M5-P0 (C-18); only spike-native code sets it today.
    pub unit_data: usize,
    pub tier: crate::tier::CxWords, // appended in T1 S4a (VM_LAYOUT 2): the T1 words, last
}

/// Bits of `Cx::interrupt`: bit 0 keeps its meaning, new bits are appended; read at each poll.
pub(crate) mod interrupt {
    /// Terminate the running script (`TerminateHandle::terminate`); the poll clears it.
    pub const TERMINATE: u32 = 1;
    /// Run the queued embedder callbacks (`InterruptHandle::request`,
    /// `Runtime::interrupt_requests`); the poll clears it, then runs them (M2-P3).
    pub const REQUEST: u32 = 2;
    /// A debugger has requests for the isolate (`debug::DebugHandle::request`). Only the 2 polls of
    /// bytecode and the start of a function that Rust code calls serve and clear it (`debug::at_poll`,
    /// `debug::to_serve`): the poll of a builtin runs no JS, and asks for the next one of these. A new
    /// request sets `REQUEST` too, which a match of a regular expression looks for.
    pub const DEBUG: u32 = 4;
    /// Only with `TERMINATE` ([`STOP`]): the end of a host call uses up the budget (`call::host_return`).
    pub const PROMPT: u32 = 8;
    /// `TerminateHandle::terminate_promptly`; the poll clears both.
    pub const STOP: u32 = TERMINATE | PROMPT;
    const _: () = assert!(
        (TERMINATE | REQUEST | DEBUG | PROMPT).count_ones() == 4,
        "each request has a bit of its own"
    );
}

const _: () = assert!(core::mem::offset_of!(Cx, table) == 0);

impl Cx {
    /// The runtime of this isolate. The `Runtime` box outlives the `Cx` box (Isolate drop
    /// order) and is only ever shared, so any lifetime the caller picks is fine while the
    /// isolate lives.
    #[inline(always)]
    pub fn rt<'r>(&self) -> &'r Runtime {
        // SAFETY: see above; `rt` was set from the live Box<Runtime> at isolate creation.
        unsafe { &*self.rt }
    }
}

/// Runs the dispatch from `pc` in frame `fp` until an `Exit`. Returns the accumulator bits, or 0 if an
/// exception is pending. An entry at the first instruction counts as a call of the function for its
/// feedback vector (`feedback.rs`), as the `Call*` paths do for calls from JS.
///
/// # Safety
/// `fp` is the live top frame for the function whose verified code holds `pc`, and every
/// Value the caller needs after this call is in a frame, a root or a Rust local.
pub(crate) unsafe fn run(cx: &mut Cx, pc: *const u8, fp: *mut u64) -> u64 {
    entry_check::run();

    // SAFETY: header slot 4 of the live frame `fp` holds its FunctionInfo native word.
    let fi = unsafe { &*native_ptr::<FunctionInfo>(*fp.offset(slot::FUNCTION_INFO)) };
    if fi.feedback.get().is_null() && pc == fi.code {
        // Its own way out: a `pc` from two places costs the way below 4 saved registers on arm64.
        // SAFETY: caller contract.
        return unsafe { first_run(cx, fi, fp) };
    }
    // SAFETY: caller contract; each expansion takes this state.
    unsafe {
        match cx.dispatch {
            Dispatch::Match => match_loop::run(cx, pc, fp, UNDEFINED),
            _ => {
                let h = cx.table[*pc as usize];
                h(cx, pc, fp, UNDEFINED)
            }
        }
    }
}

/// The `[[Construct]]` result check of a construct stub frame `fp` (§10.2.2 steps 10-12),
/// after the callee frame returned `acc` (step 9: the callee's context is gone): an object
/// result stays, and for a base constructor anything else becomes the receiver the stub holds.
/// A derived constructor (the stub holds the hole) with a result that is not an object throws
/// in the caller's realm, at the caller's construct instruction ([`derived_result_error`]).
/// Returns the caller's (pc, fp, accumulator), or after a throw the handler's (or the `Exit`
/// stub's, with accumulator 0).
///
/// # Safety
/// `fp` is a live construct stub frame.
#[inline(always)]
pub(crate) unsafe fn construct_return(
    cx: &mut Cx,
    fp: *mut u64,
    acc: u64,
) -> (*const u8, *mut u64, u64) {
    // SAFETY: header and receiver slots of the live stub frame (caller contract).
    let (this, ret, caller) = unsafe {
        (
            *fp.offset(slot::RECEIVER),
            *fp.offset(slot::RETURN_PC),
            *fp.offset(slot::CALLER_FP),
        )
    };
    let (ret, caller) = (native_ptr::<u8>(ret), native_ptr::<u64>(caller));
    if crate::object::is_object(acc) {
        (ret, caller, acc)
    } else if this != HOLE {
        (ret, caller, this)
    } else {
        derived_construct_error(cx, fp, caller, ret, acc)
    }
}

/// True if [`construct_return`] throws for the result `acc` of the construct stub frame `fp`:
/// a derived constructor (the stub holds the hole) with a result that is not an object. The
/// `ConstructReturn` handler tests this first and reaches the throw by a tail jump, so its fast
/// path has no call and no frame (H15 "Cold blocks").
///
/// # Safety
/// `fp` is a live construct stub frame.
#[inline(always)]
pub(crate) unsafe fn construct_throws(fp: *mut u64, acc: u64) -> bool {
    // SAFETY: the receiver slot of the live stub frame (caller contract).
    !crate::object::is_object(acc) && unsafe { *fp.offset(slot::RECEIVER) } == HOLE
}

/// [`construct_return`] when [`construct_throws`] is false: the caller's (pc, fp, accumulator),
/// with no throw path.
///
/// # Safety
/// `fp` is a live construct stub frame and `construct_throws(fp, acc)` is false.
#[inline(always)]
pub(crate) unsafe fn construct_result(fp: *mut u64, acc: u64) -> (*const u8, *mut u64, u64) {
    // SAFETY: header and receiver slots of the live stub frame (caller contract).
    let (this, ret, caller) = unsafe {
        (
            *fp.offset(slot::RECEIVER),
            *fp.offset(slot::RETURN_PC),
            *fp.offset(slot::CALLER_FP),
        )
    };
    let acc = if crate::object::is_object(acc) {
        acc
    } else {
        this
    };
    (native_ptr::<u8>(ret), native_ptr::<u64>(caller), acc)
}

/// The throw of [`construct_return`] for a derived constructor's result `acc` that is not an
/// object. The stub frame is popped: `caller` is the top frame, and the throw is at its
/// construct instruction ([`construct_throw_pc`]: the return pc `ret` minus one, or for a
/// resume marker the caller's offset slot). Returns the state of the handler that catches it.
///
/// The stub frame `stub`, which nothing overwrote yet, is on top while the error is made: it has the line
/// of a default constructor (`FrameRef::line_info`).
#[cold]
#[inline(never)]
fn derived_construct_error(
    cx: &mut Cx,
    stub: *mut u64,
    caller: *mut u64,
    ret: *const u8,
    acc: u64,
) -> (*const u8, *mut u64, u64) {
    let pc = construct_throw_pc(caller, ret);
    let (kind, msg) = derived_result_error(acc);
    cx.rt().enter(caller, pc);
    cx.rt().stack().set_fp(stub);
    // The stub frame has no bytecode, so its own offset slot stays.
    slow::throw_msg(cx, stub, pc, kind, msg);
    cx.rt().stack().set_fp(caller);
    let acc = crate::error::unwind(cx, caller, pc);
    (cx.out_pc, cx.out_fp, acc)
}

/// The error of `[[Construct]]` (§10.2.2) for a result `r` of a derived constructor that is not
/// an object: a TypeError for a value that is not undefined (step 10.c), else the
/// ReferenceError of GetThisBinding (step 12; BytecodeGen returns the `this` binding for
/// undefined, so `r` is the hole while `super()` has not run). The caller throws it after the
/// callee's context is gone, so in the caller's realm: [`construct_return`] for a JS caller,
/// `call::construct_function_object` for a caller in Rust or of another realm.
pub(crate) fn derived_result_error(r: u64) -> (crate::runtime::ErrorKind, &'static str) {
    use crate::runtime::ErrorKind;
    if r == UNDEFINED || r == HOLE {
        (
            ErrorKind::ReferenceError,
            "Must call super constructor in derived class before accessing 'this' or returning from derived constructor",
        )
    } else {
        (
            ErrorKind::TypeError,
            "Derived constructors may only return object or undefined",
        )
    }
}

/// What a fast body does next.
pub(crate) enum Flow {
    Next,
    Jump(*const u8),
    /// Continue in this opcode's cold block (its own handler in (b) and (c)).
    Cold,
    /// As `Next`, after a feedback record (`profile::Rec`; T0 profile, H16-Q2). In (b) the
    /// handler tail-calls `dsl::record_next` (records, dispatches) only if `profile::adds_bit`
    /// finds a new bit, else `dsl::skip_next` (M8-P1; `Div`, `DivSmi`, `ForInPrepare` always call
    /// `record_next`), so the record code is not in the handler: an inline record on x86-64 saves
    /// registers on entry (M4-P1 PROFILE-X64). (a), (c) and the prefixed step record inline.
    Record(crate::profile::Rec),
    /// As `Record`, for a comparison whose record needs the operand pair (`profile::Pair`); (b)
    /// tail-calls `dsl::record_pair_next` (M8-P5: `TestEqual` first tests its pair, as `Record`).
    RecordPair(crate::profile::Pair),
    /// As `Jump(t)` after `call_fast` pushed a callee frame (`fp` is the new frame), for a
    /// call in the sampled window: `profile::record_call_pushed` with the caller's Call slot.
    /// (b) tail-calls `dsl::record_call_next`.
    JumpRecordCall(*const u8, crate::interp::dsl::FSlot),
}

impl Flow {
    /// Runs the record of `Record` and `RecordPair` inline and gives `Next` for them; other
    /// values pass through. For the match loop (a), the debug expansion, and the prefixed
    /// steps (`step::<S>`): out of line in debug builds, so the ~150 arms that call it add no
    /// record locals to the one frame of the loop or of a step (their sizes bound the native
    /// stack a JS call chain or a host re-entry needs, `tests::interp`).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn recorded(self, st: &St<'_>) -> Flow {
        match self {
            Flow::Record(r) => {
                crate::profile::record(st, r);
                Flow::Next
            }
            Flow::RecordPair(p) => {
                crate::profile::record_pair(st, p);
                Flow::Next
            }
            Flow::JumpRecordCall(t, s) => {
                crate::profile::record_call_pushed(st, s);
                Flow::Jump(t)
            }
            f => f,
        }
    }
}

/// What a cold body (or a fast body without a cold block) does next.
pub(crate) enum Done {
    Next,
    Jump(*const u8),
}

/// Handler state as one struct for the bodies. LLVM keeps it in registers: bodies are
/// `inline(always)` and never pass `&mut St` to an out-of-line function (that would make it
/// escape and break the sibling call, H15).
pub(crate) struct St<'a> {
    pub cx: &'a mut Cx,
    /// Start of the current instruction (its prefix, if any).
    pub pc: *const u8,
    pub fp: *mut u64,
    pub acc: u64,
    /// Start of the next instruction.
    pub next: *const u8,
}

impl<'a> St<'a> {
    /// # Safety
    /// `fp` is the live top frame of the function whose verified code holds `pc`, and `next`
    /// is the start of the instruction after `pc`.
    #[inline(always)]
    pub unsafe fn new(
        cx: &'a mut Cx,
        pc: *const u8,
        fp: *mut u64,
        acc: u64,
        next: *const u8,
    ) -> St<'a> {
        St {
            cx,
            pc,
            fp,
            acc,
            next,
        }
    }

    /// Register `r`.
    #[inline(always)]
    pub fn reg(&self, r: dsl::R) -> u64 {
        // SAFETY: `R` comes only from the operand decoder of the current verified
        // instruction, so it names a slot of the live frame `fp` (St contract).
        unsafe { *self.fp.offset(r.0) }
    }

    #[inline(always)]
    pub fn set_reg(&mut self, r: dsl::R, v: u64) {
        // SAFETY: as for `reg`.
        unsafe { *self.fp.offset(r.0) = v };
    }

    /// Register `i` of a register list (`i` below the list's count).
    #[inline(always)]
    pub fn list(&self, l: dsl::RList, i: u32) -> u64 {
        // SAFETY: the verifier checked that the whole list lies in the frame; callers pass
        // `i` below the count operand of the same instruction.
        unsafe { *self.fp.offset(l.0 + i as isize) }
    }

    /// Header slot `s` of the current frame.
    #[inline(always)]
    pub fn hdr(&self, s: isize) -> u64 {
        // SAFETY: header slots lie below `fp` of the live frame.
        unsafe { *self.fp.offset(s) }
    }

    #[inline(always)]
    pub fn set_hdr(&mut self, s: isize, v: u64) {
        // SAFETY: as for `hdr`.
        unsafe { *self.fp.offset(s) = v };
    }

    /// The FunctionInfo of the current frame.
    #[inline(always)]
    pub fn info(&self) -> &'a FunctionInfo {
        // SAFETY: header slot 4 of a live frame holds a FunctionInfo native word.
        unsafe { &*native_ptr::<FunctionInfo>(self.hdr(slot::FUNCTION_INFO)) }
    }

    #[inline(always)]
    pub fn rt(&self) -> &'a Runtime {
        self.cx.rt()
    }

    #[inline(always)]
    pub fn constant(&self, k: dsl::K) -> u64 {
        self.info().constant(k.0)
    }

    #[inline(always)]
    pub fn fwd(&self, off: dsl::Fwd) -> *const u8 {
        self.pc.wrapping_add(off.0 as usize)
    }

    #[inline(always)]
    pub fn back(&self, off: dsl::Back) -> *const u8 {
        self.pc.wrapping_sub(off.0 as usize)
    }

    /// Unwinds the pending exception (out of line) and continues at the handler, or at the EXIT
    /// stub with accumulator 0 when no handler of this run catches it.
    #[inline(always)]
    pub fn unwind(&mut self) -> Done {
        self.acc = slow::unwind(self.cx, self.fp, self.pc);
        self.fp = self.cx.out_fp;
        Done::Jump(self.cx.out_pc)
    }

    /// The result `r` of a runtime call that stays in this frame: the new accumulator, or 0
    /// for "exception pending" (then unwind).
    #[inline(always)]
    pub fn result(&mut self, r: u64) -> Done {
        if r == 0 {
            return self.unwind();
        }
        self.acc = r;
        Done::Next
    }

    /// Adopts the state of a runtime call that switched frames (`slow::call`): accumulator
    /// `acc`, frame `cx.out_fp`, pc `cx.out_pc`. Such calls set both even when they unwind.
    #[inline(always)]
    pub fn switch(&mut self, acc: u64) -> Done {
        self.acc = acc;
        self.fp = self.cx.out_fp;
        Done::Jump(self.cx.out_pc)
    }

    /// Runs one `Wide`/`ExtraWide` instruction out of line.
    #[inline(always)]
    pub fn scaled<S: dsl::Scale>(&mut self) -> Done {
        // SAFETY: `pc` points at a prefix of verified code in the live frame `fp`.
        let acc = unsafe { scaled::step::<S>(self.cx, self.pc, self.fp, self.acc) };
        self.acc = acc;
        self.fp = self.cx.out_fp;
        Done::Jump(self.cx.out_pc)
    }

    /// Runs the cold body of one `Wide`/`ExtraWide` instruction out of line, after its fast
    /// body ran at scale `S` and returned `Flow::Cold`: in the prefix handler on aarch64
    /// (`ops.rs` `prefix_runs_fast`; M7-P4 TSPASS2), in its cold block on x86-64 (`tails::wide`).
    #[inline(always)]
    pub fn scaled_cold<S: dsl::Scale>(&mut self) -> Done {
        // SAFETY: as in `scaled`; the opcode after the prefix has a cold body (its fast body
        // returned `Flow::Cold`).
        let acc = unsafe { scaled::step_cold::<S>(self.cx, self.pc, self.fp, self.acc) };
        self.acc = acc;
        self.fp = self.cx.out_fp;
        Done::Jump(self.cx.out_pc)
    }
}

/// [`construct_return`] for the cold block of the `ConstructReturn` handler: returns the
/// accumulator, and leaves the pc and the frame in `cx.out_pc` and `cx.out_fp`. A result of 3
/// words would go through the memory of the handler. In a build without LTO its frame would then
/// have to live on, and the jump to the next handler would be a call. Not `#[cold]`: its caller
/// calls it on every path, so the caller would be cold too (its doc says why that must not be).
///
/// # Safety
/// `fp` is a live construct stub frame.
#[inline(never)]
pub(crate) unsafe fn construct_throw(cx: &mut Cx, fp: *mut u64, acc: u64) -> u64 {
    // SAFETY: the same contract.
    let (pc, fp, acc) = unsafe { construct_return(cx, fp, acc) };
    (cx.out_pc, cx.out_fp) = (pc, fp);
    acc
}

/// (a) The match loop.
pub(crate) mod match_loop {
    use super::*;
    use crate::interp::dsl::expand_match;
    ep9_bytecode::for_each_opcode!(expand_match[]);
}

/// (b) Sibling calls.
pub(crate) mod sibling {
    use super::*;
    use crate::interp::dsl::expand_threaded;
    ep9_bytecode::for_each_opcode!(expand_threaded[return, "sib", full]);
}

/// (b) Sibling calls with the type feedback `ics_only` (MODES-D11; M5-P3 PROFILE6): no record
/// code in the fast handlers; the cold handlers tail-jump to those of [`sibling`] ([`pick`]).
pub(crate) mod sib_ics {
    use super::*;
    use crate::interp::dsl::expand_threaded;
    ep9_bytecode::for_each_opcode!(expand_threaded[return, "ics", ics_only]);
}

/// (c) `become` (nightly).
#[cfg(feature = "become")]
pub(crate) mod tail {
    use super::*;
    use crate::interp::dsl::expand_threaded;
    ep9_bytecode::for_each_opcode!(expand_threaded[become, "become", full]);
}

/// (c) `become` with the type feedback `ics_only`: as [`sib_ics`] for [`tail`].
#[cfg(feature = "become")]
pub(crate) mod tail_ics {
    use super::*;
    use crate::interp::dsl::expand_threaded;
    ep9_bytecode::for_each_opcode!(expand_threaded[become, "bics", ics_only]);
}

/// The handler table of an expansion for the type-feedback mode `f` ([`Dispatch::table`];
/// MODES-D11, D11 of M5-P3, orchestrator M5-P3-ORCH-4): `ics_only` and `window` give the expansion's
/// second table, `ics` (its fast handlers have no `profile.rs` record code, `dsl::record_exit`), and
/// `full` gives the `full` one. The choice is made once per `Cx` (`Isolate::new_with` copies the
/// table into `Cx::table`), so it costs no instruction in either table. The `ics` table
/// shares the cold handlers of the `full` one, whose record hooks ask the function
/// (`profile::records_at`, on cold paths only); the match loop (a) and the prefixed step read the
/// mode at run time (once per loop entry; on the rare prefixed path), and a `Cx` of the match
/// loop holds the sibling table of its mode (native code and stubs dispatch through it).
fn pick(
    full: &'static [Handler; 256],
    ics: &'static [Handler; 256],
    f: crate::exec::Feedback,
) -> &'static [Handler; 256] {
    if f == crate::exec::Feedback::FULL {
        full
    } else {
        ics
    }
}

/// Prefixed (`Wide`, `ExtraWide`) instructions: one out-of-line step per scale, shared by all
/// expansions. Prefixes are rare (more than 256 registers or constants, large immediates).
pub(crate) mod scaled {
    use super::*;
    use crate::interp::dsl::expand_scaled;
    ep9_bytecode::for_each_opcode!(expand_scaled[]);
}

/// Out-of-line finishes of hot handlers on x86-64 (M8-P1 X86-SHAPE2): `tails.rs`.
pub(crate) mod tails;

/// Form D keep-calls of the barrier slow path on x86-64 (M9-P1 X86-KEEPCALL): `keepcall.rs`.
pub(crate) mod keepcall;

// ---- T1 stage S4b PR 4a (the S4 design §4, §5): at the file end, so no cited line moves ----

/// The step entry of T1 class S (`native::rt_step1` and the family entries): one instruction
/// as one arm of the match loop runs it (`dsl::expand_step`). Not an `ep9h__` handler.
pub(crate) mod step_one {
    use super::*;
    use crate::interp::dsl::expand_step;
    ep9_bytecode::for_each_opcode!(expand_step[]);
}

/// Runs the T0 dispatch of `cx` from the state `(pc, fp, acc)` until a frame returns to the `Exit` stub, and gives
/// the accumulator there (0: an exception is pending). [`run`] with an accumulator and without the entry count: the
/// leave seam `native::rt_run_t0` resumes a function that runs already.
///
/// # Safety
/// `pc` is an instruction start of verified code (or a VM stub) in the live frame `fp`, and the
/// frames from `fp` down to an entry frame (return pc = the `Exit` stub) are live.
pub(crate) unsafe fn run_from(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
    entry_check::run();
    // SAFETY: caller contract; each expansion takes this state.
    unsafe {
        match cx.dispatch {
            Dispatch::Match => match_loop::run(cx, pc, fp, acc),
            _ => {
                let h = cx.table[*pc as usize];
                h(cx, pc, fp, acc)
            }
        }
    }
}

// ---- the T1 CALL car: the stub bytes 0xFD and 0xFB (the S4 design section 5) ---------------
//
// At the file end, so no cited line moves. A return pc or a pc whose byte is >= 0xFB is a VM
// stub (`OP_RESUME_NATIVE`, `native::OP_ENTER_A_HOT`, `OP_ENTER_NATIVE`, `OP_CONSTRUCT_RETURN`,
// `OP_EXIT`); the opcodes end below 0xFB (the asserts below). A walker that meets a stub as a
// return pc reads the offset of the caller from the caller's own offset slot (H14:73).

/// VM-internal opcode ENTER: the pc a call continues at after the frame push of a callee with
/// form T code (`call::start_pc`). Its handler tail-jumps to the code with `(cx, pc, fp, acc)`.
/// The match loop runs the bytecode instead (D4). In a `spike-native` build the same byte is
/// `OP_ENTER_B`; its handler also enters a (b) slot.
pub(crate) const OP_ENTER_NATIVE: u8 = 0xFD;
/// VM-internal opcode RESUME: the first byte of the resume marker R at each call of form T code
/// (a return pc in its text). Its handler `t1_call::resume_site` goes to the return address of
/// that call (`layout::SITE_MARK`). The match loop resumes the caller in T0 instead (plan D-6).
pub(crate) const OP_RESUME_NATIVE: u8 = 0xFB;

/// The pc that a call continues at after the frame push of a form T callee.
pub(crate) static ENTER_NATIVE_STUB: [u8; 1] = [OP_ENTER_NATIVE];

/// The length of the resume marker: 1 byte of an instruction on x86-64, 1 instruction on aarch64.
pub(crate) const MARKER_LEN: usize = if cfg!(target_arch = "x86_64") { 1 } else { 4 };

/// The smallest VM stub byte: a byte >= this is a stub, not an opcode.
pub(crate) const FIRST_STUB: u8 = OP_RESUME_NATIVE;

const _: () = {
    assert!(Opcode::from_u8(OP_ENTER_NATIVE).is_none());
    assert!(Opcode::from_u8(OP_RESUME_NATIVE).is_none());
    assert!((ep9_bytecode::OPCODE_COUNT as u32) < FIRST_STUB as u32);
    assert!(OP_ENTER_NATIVE != OP_EXIT && OP_ENTER_NATIVE != OP_CONSTRUCT_RETURN);
    assert!(OP_RESUME_NATIVE != crate::native::OP_ENTER_A_HOT);
    assert!(OP_RESUME_NATIVE < crate::native::OP_ENTER_A_HOT);
    assert!(OP_ENTER_NATIVE > crate::native::OP_ENTER_A_HOT);
    #[cfg(feature = "spike-native")]
    assert!(OP_ENTER_B == OP_ENTER_NATIVE);
};

/// True if the byte at a return pc names a VM stub, not an instruction (the walk rule).
#[inline(always)]
pub(crate) fn is_stub_byte(b: u8) -> bool {
    b >= FIRST_STUB
}

/// The pc of the construct instruction in `caller` whose construct stub frame returned to
/// `ret`, for the throw of a derived constructor's result ([`derived_construct_error`]): the
/// instruction that ends at `ret` (`ret - 1`, the H14 offset of a frame below a stub). When
/// `ret` is the resume marker R of form T code (its byte is [`OP_RESUME_NATIVE`]; entry 22
/// `call_push` made it the stub's return pc), the instruction at the caller's own offset slot,
/// which entry 22 wrote (H14:73, `error::caller_offset`). Not for the `Exit` stub: form N
/// `native::construct_run` gives it to the stub so that the walk stops at `caller`, then throws
/// again at the `Construct` itself.
fn construct_throw_pc(caller: *mut u64, ret: *const u8) -> *const u8 {
    let f = crate::error::FrameRef(caller);
    let fi = f.info();
    if fi.offset_of(ret.wrapping_sub(1)).is_none()
        && fi.is_bytecode()
        // SAFETY: a return pc is the address of a VM stub, of bytecode or of a resume marker in
        // the text of form T code: each is a readable byte.
        && (unsafe { *ret } == OP_RESUME_NATIVE || crate::debug::is_back(ret))
    {
        fi.code.wrapping_add(f.saved_offset() as usize)
    } else {
        ret.wrapping_sub(1)
    }
}

// ---- T1 S6 head 2: the lean steps, at the file end, so no cited line moves -------------------

/// One step function per hot opcode, and the table that the step entries of T1 code jump
/// through (`dsl::expand_step_op`, `native::step_lean`). Not `ep9h__` handlers.
pub(crate) mod step_op {
    use super::*;
    use crate::interp::dsl::expand_step_op;
    use crate::layout::RtFn1;
    ep9_bytecode::for_each_opcode!(expand_step_op[]);
}

/// One function per call opcode of entry 22 `call_push`, and its table
/// (`dsl::expand_step_call`, `native::rt_call_lean`). Not `ep9h__` handlers.
pub(crate) mod step_call {
    use super::*;
    use crate::interp::dsl::expand_step_call;
    ep9_bytecode::for_each_opcode!(expand_step_call[]);
}

/// The budget GC at an interrupt poll, over a clear native stack (H10); at the file end, so no
/// cited line moves.
pub(crate) mod stack_clear;

/// The budget of a `tier-stress` build ([`crate::tier::STRESS`]).
#[cfg(feature = "tier-stress")]
pub(crate) const BUDGET: i64 = 300;

// ---- the debugger (`debug/`): at the file end, so no cited line moves ------------------------

/// VM-internal opcode of the bytes of a debug copy (`debug/twin.rs`): the instruction here is a
/// break location that is armed. Its handler and the arm of the match loop call `debug::trap`,
/// which pauses if it must and runs the instruction. Not a stub in the sense of [`is_stub_byte`]:
/// a return pc can point at it, and its offset is that of the instruction.
pub(crate) const OP_DEBUG_TRAP: u8 = 0xFA;

const _: () = {
    assert!(Opcode::from_u8(OP_DEBUG_TRAP).is_none());
    assert!(OP_DEBUG_TRAP < FIRST_STUB);
};

/// The test of the embedder at each start of bytecode or of T1 code from Rust ([`run`], [`run_from`],
/// `native::run_entry`): `internals::set_entry_check`.
pub(crate) mod entry_check {
    #[cfg(debug_assertions)]
    thread_local! {
        static CHECK: core::cell::Cell<Option<fn()>> = const { core::cell::Cell::new(None) };
    }

    /// Sets the test of this thread. A build with no debug assertions has none.
    pub(crate) fn set(check: Option<fn()>) {
        #[cfg(debug_assertions)]
        CHECK.set(check);
        #[cfg(not(debug_assertions))]
        let _ = check;
    }

    #[inline(always)]
    pub(crate) fn run() {
        #[cfg(debug_assertions)]
        if let Some(check) = CHECK.get() {
            check();
        }
    }
}

// ---- the first runs of a function from Rust (at the file end, so no cited line moves) --------

/// [`run`] at the first instruction of `fi`, which has no vector: counts the entry
/// (`slow::count_entry`), then runs the bytecode, or the unit code that came with the vector
/// (`unit_hot.rs`). So the one run of an entry code, or of a long loop that Rust calls once, is in
/// native code.
///
/// # Safety
/// As [`run`]; `fi` is the function of the frame `fp`, which returns to the `Exit` stub.
#[cold]
#[inline(never)]
unsafe fn first_run(cx: &mut Cx, fi: &FunctionInfo, fp: *mut u64) -> u64 {
    slow::count_entry(cx, fp, fi.code);
    if crate::unit_hot::came_with_the_vector(fi) {
        // SAFETY: the caller contract; `fp` is published (`count_entry`), and the slot of `fi` holds
        // unit code that `unit_hot.rs` installed.
        unsafe { crate::native::run_resumed_native(cx, fi, fp) }
    } else {
        // SAFETY: the caller contract.
        unsafe { run_from(cx, fi.code, fp, UNDEFINED) }
    }
}
