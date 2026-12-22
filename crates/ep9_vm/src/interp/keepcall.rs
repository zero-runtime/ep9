//! Form D keep-calls: the barrier slow call of T0 code on x86-64 (plan v14 V14-D7; DL M8-P3-D3,
//! M9-PRE-FORMD-KIND; route X86-STORE-ALLOC-SAVES; plan rule 81).
//!
//! An x86-64 handler gets `cx`, `pc`, `fp` and `acc` in rdi, rsi, rdx and rcx (H15). These
//! registers are caller-saved. When a handler body makes a plain call that returns (a barrier
//! slow path) and then dispatches, LLVM keeps the values that live across the call in
//! callee-saved registers. So the handler saves those registers on entry, on every run, also
//! when the slow path does not run. A keep-call changes only the slow call:
//!
//! ```text
//!  handler (sysv64)                   ep9_keep_barrier_slow (naked)      barrier_slow (C ABI)
//!  values in rdi, rsi, rdx, rcx, ...
//!  r8, r9, r10 = host, slot, v
//!  asm!("call wrapper") ────────────► push rcx, rdx, rsi, rdi, r8-r11
//!    changes only: rax, xmm0-15,      (Win64: + 32 B shadow space)
//!    st(0)-st(7), mm0-7, flags        C argument registers <- r8, r9, r10
//!                                     call ───────────────────────────► store, then log
//!                                     pop r11-r8, rdi, rsi, rdx, rcx ◄─
//!  values still in place ◄─────────── ret
//! ```
//!
//! | Build | The barrier slow call of `object::wr_keep` (`slot_set`) |
//! |---|---|
//! | x86-64, `panic = "abort"` (the release profile and its artifacts, H23) | the keep-call (`slot_set_keep`) |
//! | x86-64, `panic = "unwind"` (the dev profile, test harnesses) | a plain call (`Slot::set`): `asm!` with `may_unwind` is not stable, and a panic must not unwind through an `asm!` block. The unit tests call `wr_keep` directly |
//! | other targets | a plain call (`Slot::set`; aarch64 has 18 free caller-saved registers) |
//!
//! The context stores and the one-byte named stores make no barrier call in their fast bodies:
//! a store that takes the slow path goes cold (`context_set_quiet`, `ic::store_logged`).
//!
//! - **Clobbers.** The `asm!` call names rax, xmm0-xmm15, st(0)-st(7), mm0-mm7 and the flags
//!   (no `preserves_flags`). That is the whole caller-saved set of the SysV and Win64 ABIs on
//!   the baseline x86-64 target, less the 8 GPRs that the wrapper saves. With `avx512f`,
//!   zmm16-zmm31 and k0-k7 are caller-saved too, so such a build stops at a `compile_error!`
//!   (X2 of DL M8-P3-D3).
//!   The guard is crate-wide: it does not see a function-level `#[target_feature]`. Never call
//!   a keep path from such a function: an `avx512f` one may keep values in zmm16-zmm31 or
//!   k0-k7 across the call. Today: `ep9_math/src/exact.rs` (fma) and the SIMD bodies of `string/search.rs`
//!   and `string/json_quote.rs` (sse2, avx2, neon); each is a leaf that calls no keep path.
//! - **Stack.** No `nostack` option: the `asm!` block starts with rsp 16-byte aligned and with
//!   nothing live below rsp. The wrapper keeps that alignment for its own call (SysV: 8 pushes
//!   and 8 bytes; Win64: 8 pushes, 32 bytes of shadow space and 8 bytes).
//! - **GC.** The barrier slow path never allocates and never reaches a safepoint (H11). The
//!   wrapper pushes the caller-saved registers onto the native stack, which the conservative
//!   scan reads (H10), as it reads the callee-saved spills of a plain call.
//! - **Barrier contract (H11).** `slot_set_keep` is `Slot::set` with the same check (the
//!   new-value filter, then `gc_state <= threshold`), the same Relaxed store on the fast path
//!   (`Slot::init` is the store of the `else` arm of `Slot::set`) and the same slow-path entry
//!   (`barrier_slow`, which does the store). Only the call instruction differs. A const check
//!   ties this copy and `set_shape_keep` (a copy of `ep9_heap::set_shape`) to `BARRIER_VERSION` 2.
//! - **Unwind info.** DWARF CFI on ELF and Mach-O, SEH on Windows (the form of
//!   `ep9_platform::spill`): rustc adds none to a naked function.
//! - **Not handlers.** The wrapper is an `ep9_keep_*` symbol, not an `ep9h__` one, so
//!   `cargo xtask disasm-check` counts the same handlers.

#[cfg(all(target_arch = "x86_64", any(test, panic = "abort")))]
use ep9_heap::{BarrierState, Slot};
#[cfg(all(target_arch = "x86_64", test))]
use ep9_heap::{CellPtr, Heap};
#[cfg(all(target_arch = "x86_64", any(test, panic = "abort")))]
use ep9_value::{Value, Word0};

use crate::object;
#[cfg(all(target_arch = "x86_64", test))]
use crate::object::ctxf;
use crate::runtime::Runtime;
#[cfg(all(target_arch = "x86_64", test))]
use crate::runtime::val;

#[cfg(all(target_arch = "x86_64", target_feature = "avx512f"))]
compile_error!(
    "ep9: the x86-64 keep-call (interp/keepcall.rs) names only rax, xmm0-xmm15, x87 and mm0-mm7 \
     as changed; with avx512f, zmm16-zmm31 and k0-k7 are caller-saved too (DL M8-P3-D3 X2)"
);

// The fast paths of this file copy `Slot::set` (`slot_set_keep`) and `ep9_heap::set_shape`
// (`set_shape_keep`, :433) of barrier version 2. A new version may change them, so a bump stops the build here.
const _: () = assert!(ep9_heap::BARRIER_VERSION == 2);

// Unwind directives: DWARF CFI everywhere except Windows, SEH on Windows. Each expands to one
// template string, or to an empty string where it does not apply.
#[cfg(all(target_arch = "x86_64", not(windows)))]
macro_rules! cfi {
    ($($s:literal),+ $(,)?) => { concat!($($s, "\n"),+) };
}
#[cfg(all(target_arch = "x86_64", windows))]
macro_rules! cfi {
    ($($s:literal),+ $(,)?) => {
        ""
    };
}
#[cfg(all(target_arch = "x86_64", windows))]
macro_rules! seh {
    ($($s:literal),+ $(,)?) => { concat!($($s, "\n"),+) };
}
#[cfg(all(target_arch = "x86_64", not(windows)))]
macro_rules! seh {
    ($($s:literal),+ $(,)?) => {
        ""
    };
}
// `.seh_proc <symbol>`: SEH needs the symbol name.
#[cfg(all(target_arch = "x86_64", windows))]
macro_rules! seh_proc {
    ($name:ident) => {
        concat!(".seh_proc ", stringify!($name), "\n")
    };
}
#[cfg(all(target_arch = "x86_64", not(windows)))]
macro_rules! seh_proc {
    ($name:ident) => {
        ""
    };
}

/// Defines `$name`, a naked keep-call wrapper of the C-ABI function `$target`: it takes up to 3
/// integer arguments in r8, r9 and r10, saves rcx, rdx, rsi, rdi and r8-r11, calls `$target`
/// with the arguments in the C argument registers of the target (SysV rdi, rsi, rdx; Win64 rcx,
/// rdx, r8, with 32 bytes of shadow space), and restores the 8 registers. rax holds the result
/// of `$target`. A wrapper is called only by `keep_call!`.
#[cfg(target_arch = "x86_64")]
macro_rules! keep_wrapper {
    ($(#[$m:meta])* $name:ident => $target:path) => {
        $(#[$m])*
        ///
        /// # Safety
        /// Call it only through `keep_call!`, with the arguments of its target in r8, r9 and
        /// r10, and only with a target that does not unwind.
        #[unsafe(no_mangle)]
        #[unsafe(naked)]
        pub(crate) unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                seh_proc!($name),
                cfi!(".cfi_startproc"),
                "push rcx",
                seh!(".seh_pushreg rcx"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset rcx, 0"),
                "push rdx",
                seh!(".seh_pushreg rdx"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset rdx, 0"),
                "push rsi",
                seh!(".seh_pushreg rsi"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset rsi, 0"),
                "push rdi",
                seh!(".seh_pushreg rdi"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset rdi, 0"),
                "push r8",
                seh!(".seh_pushreg r8"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset r8, 0"),
                "push r9",
                seh!(".seh_pushreg r9"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset r9, 0"),
                "push r10",
                seh!(".seh_pushreg r10"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset r10, 0"),
                "push r11",
                seh!(".seh_pushreg r11"),
                cfi!(".cfi_adjust_cfa_offset 8", ".cfi_rel_offset r11, 0"),
                // Entry rsp is 8 mod 16, and 8 pushes keep it so. SysV: 8 bytes of pad make it
                // 16-aligned for the call. Win64: 32 bytes of shadow space and 8 bytes of pad.
                seh!("sub rsp, 40", ".seh_stackalloc 40", ".seh_endprologue"),
                cfi!("sub rsp, 8", ".cfi_adjust_cfa_offset 8"),
                // The C argument registers (Win64 reads r8 first, then writes it).
                seh!("mov rcx, r8", "mov rdx, r9", "mov r8, r10"),
                cfi!("mov rdi, r8", "mov rsi, r9", "mov rdx, r10"),
                "call {target}",
                seh!("add rsp, 40"),
                cfi!("add rsp, 8", ".cfi_adjust_cfa_offset -8"),
                "pop r11",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore r11"),
                "pop r10",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore r10"),
                "pop r9",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore r9"),
                "pop r8",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore r8"),
                "pop rdi",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore rdi"),
                "pop rsi",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore rsi"),
                "pop rdx",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore rdx"),
                "pop rcx",
                cfi!(".cfi_adjust_cfa_offset -8", ".cfi_restore rcx"),
                "ret",
                cfi!(".cfi_endproc"),
                seh!(".seh_endproc"),
                target = sym $target,
            )
        }
    };
}

/// Calls the keep-call wrapper `$wrapper` (made by `keep_wrapper!`) with 3 integer arguments.
/// The `asm!` block names only rax, xmm0-xmm15, st(0)-st(7), mm0-mm7 and the flags as changed,
/// so LLVM keeps every other value in its register across the call. It expands to an `asm!`
/// statement: use it in an `unsafe` block whose safety comment names the target.
#[cfg(all(target_arch = "x86_64", any(test, panic = "abort")))]
macro_rules! keep_call {
    ($wrapper:path; $a:expr, $b:expr, $c:expr) => {
        core::arch::asm!(
            "call {w}",
            w = sym $wrapper,
            in("r8") $a,
            in("r9") $b,
            in("r10") $c,
            out("rax") _,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _,
            out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _,
            out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _,
            out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
            out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
            out("mm0") _, out("mm1") _, out("mm2") _, out("mm3") _,
            out("mm4") _, out("mm5") _, out("mm6") _, out("mm7") _,
        )
    };
}
// For the unit tests (crate::tests::keepcall).
#[cfg(all(target_arch = "x86_64", test))]
pub(crate) use keep_call;

#[cfg(target_arch = "x86_64")]
keep_wrapper! {
    /// The keep-call wrapper of `ep9_heap::barrier_slow(host, slot, v)`.
    ep9_keep_barrier_slow => ep9_heap::barrier_slow
}

/// `object::context_set` for the fast bodies of the T0 context stores (`StaContextSlot`,
/// `StaCurrentContextSlot`; `ops::ctx_store`), with no call: false, and nothing stored, also if
/// the store takes the slow path of the barrier (an old context that is not yet remembered gets
/// a cell: once after a GC; each time for a context above 8 KiB, which is never remembered as a
/// whole). The cold body then runs `object::context_set` (`ops::ctx_store_cold`). The test and the
/// store are the two halves of `Slot::set`, with no GC point between them.
#[inline(always)]
pub(crate) fn context_set_quiet(cx: &super::Cx, c: u64, i: u32, v: u64) -> bool {
    let cc = object::cell(c);
    if (i as usize) >= object::rd_i32(cc, object::ctxf::LENGTH) as usize {
        return false;
    }
    // [`put_quiet`] with the plain cell test: the test of `c` left its constant in a register.
    if ep9_heap::barrier::is_cell_bits(v) && host_fires(rt_late(cx), cc) {
        core::hint::cold_path();
        return false;
    }
    put(cc, object::ctxf::SLOTS + 8 * i as usize, v);
    true
}

/// True if a barriered store of a cell into the live cell `host` takes the slow path: the test
/// of `ep9_heap::set_shape`, and of `Slot::set` after its value filter.
#[inline(always)]
pub(crate) fn host_fires(rt: &Runtime, host: ep9_heap::CellPtr) -> bool {
    // SAFETY: `host` is live (crate invariant, object.rs).
    unsafe { host.header() }.gc_state() <= rt.heap.barrier().threshold()
}

/// The runtime of `cx`, read where it is used. x86-64 has 5 free registers beside the handler
/// arguments: a volatile read, so LLVM does not read it before the last branches and keep it
/// in one of them up to here (plan rule 81).
#[inline(always)]
pub(crate) fn rt_late(cx: &super::Cx) -> &Runtime {
    // SAFETY: `cx` is a live reference, and `Cx::rt` points to the isolate's Runtime, which
    // outlives it (`Cx::rt()`).
    unsafe { &*core::ptr::read_volatile(&raw const cx.rt) }
}

/// The store of `Slot::set` that takes no slow path: `v` into the Value slot at `off` of the
/// live cell `host`, after [`host_fires`] or for a `v` that is no cell. No GC point lies between
/// that test and this store.
#[inline(always)]
pub(crate) fn put(host: ep9_heap::CellPtr, off: usize, v: u64) {
    // SAFETY: `host` is live, and every caller passes the offset of a Value slot inside its
    // layout.
    unsafe { host.slot(off) }.init(crate::runtime::val(v));
}

/// `object::wr` if it takes no slow path: true. Else false, and nothing is stored.
#[inline(always)]
pub(crate) fn put_quiet(cx: &super::Cx, host: ep9_heap::CellPtr, off: usize, v: u64) -> bool {
    if is_cell(v) && host_fires(rt_late(cx), host) {
        core::hint::cold_path();
        return false;
    }
    put(host, off, v);
    true
}

/// `ep9_heap::barrier::is_cell_bits`. x86-64: [`tag_bits`] and a bit test.
#[inline(always)]
pub(crate) fn is_cell(v: u64) -> bool {
    #[cfg(target_arch = "x86_64")]
    let cell = tag_bits(v) == 0 && v & ep9_value::encoding::OTHER_TAG == 0;
    #[cfg(not(target_arch = "x86_64"))]
    let cell = ep9_heap::barrier::is_cell_bits(v);
    debug_assert_eq!(cell, ep9_heap::barrier::is_cell_bits(v));
    cell
}

/// The number tag of `v` at bit 0: 0 for a cell and an immediate, all ones for an int32, else a
/// double. For x86-64, where a test through `NUMBER_TAG` keeps a 64-bit constant in one of the 5
/// free registers from the first test of the handler to its last: the shift is made anew at each
/// test, and LLVM makes no compare with a 64-bit constant of it ([`opaque`] on both sides;
/// plan rule 81).
#[inline(always)]
pub(crate) fn tag_bits(v: u64) -> u64 {
    opaque(opaque(v) >> TAG_SHIFT)
}

/// The lowest bit of `NUMBER_TAG`.
pub(crate) const TAG_SHIFT: u32 = ep9_value::encoding::NUMBER_TAG.trailing_zeros();

/// `x`, through an empty `asm!` block (no instruction), so LLVM keeps the code that makes `x` and
/// the code that uses it apart: it neither joins two tests nor reads the value that `x` came from
/// again after it.
#[inline(always)]
pub(crate) fn opaque(x: u64) -> u64 {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    {
        let mut a = x;
        // SAFETY: an empty block (a comment): no instruction, no memory access, no flag
        // change. `a` comes back as it went in.
        unsafe {
            core::arch::asm!(
                "/* {a} */",
                a = inout(reg) a,
                options(nomem, nostack, preserves_flags)
            );
        }
        a
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        x
    }
}

/// The body of `object::context_set` with [`wr_keep`] for its store: the context store that the
/// tests of the keep-call run (`tests::keepcall`).
#[cfg(all(target_arch = "x86_64", test))]
pub(crate) fn context_set_keep(rt: &Runtime, c: u64, i: u32, v: u64) -> bool {
    let cc = object::cell(c);
    if (i as usize) < object::rd_i32(cc, ctxf::LENGTH) as usize {
        wr_keep(&rt.heap, cc, ctxf::SLOTS + 8 * i as usize, v);
        true
    } else {
        false
    }
}

/// `object::wr` with `slot_set_keep`: the barriered store of `v` into the Value slot at `off`
/// of the live cell `c`.
#[cfg(all(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) fn wr_keep(heap: &Heap, c: CellPtr, off: usize, v: u64) {
    // SAFETY: `c` is live (crate invariant, object.rs) and every caller passes an offset of a
    // Value slot inside the cell's layout.
    let (h, slot) = unsafe { (c.header(), c.slot(off)) };
    slot_set_keep(slot, h, val(v), heap.barrier());
}

/// `Slot::set` with the keep-call slow path: stores `v` into `slot` of the cell whose header
/// is `host`, with the check and the stores of `Slot::set`, and the slow call through
/// `ep9_keep_barrier_slow`.
#[cfg(all(target_arch = "x86_64", any(test, panic = "abort")))]
#[inline(always)]
pub(crate) fn slot_set_keep(slot: &Slot, host: &Word0, v: Value, state: &BarrierState) {
    if ep9_heap::barrier::is_cell_bits(v.to_bits()) && host.gc_state() <= state.threshold() {
        // SAFETY: the wrapper calls `barrier_slow(host, slot, v)` with the 3 arguments in the
        // C argument registers. `host` and `slot` are live references, `v` is a valid Value,
        // and `barrier_slow` does not unwind: it only stores and logs, and a panic in an
        // abort build aborts.
        unsafe {
            keep_call!(
                ep9_keep_barrier_slow;
                core::ptr::from_ref(host),
                core::ptr::from_ref(slot),
                v.to_bits()
            );
        }
    } else {
        // The `else` arm of `Slot::set`: the same Relaxed store, with no barrier.
        slot.init(v);
    }
}

/// A keep-call target and its wrapper for the GPR-fill tests (`crate::tests::keepcall`; DL
/// M8-P3-D3 X3).
#[cfg(all(target_arch = "x86_64", test))]
pub(crate) mod test_target {
    use core::sync::atomic::AtomicU64;

    /// What `clobber` saw: its 3 arguments, then rsp mod 16 at its entry.
    pub(crate) static SEEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

    /// A C-ABI target that records its 3 arguments and rsp mod 16, then writes junk into every
    /// register that the C ABI lets it change (SysV: rax, rcx, rdx, rsi, rdi, r8-r11 and
    /// xmm0-xmm15; Win64: rax, rcx, rdx, r8-r11, xmm0-xmm5 and its 32-byte shadow space).
    #[cfg(not(windows))]
    #[unsafe(naked)]
    unsafe extern "C" fn clobber() {
        core::arch::naked_asm!(
            "mov qword ptr [rip + {seen}], rdi",
            "mov qword ptr [rip + {seen} + 8], rsi",
            "mov qword ptr [rip + {seen} + 16], rdx",
            "mov rax, rsp",
            "and rax, 15",
            "mov qword ptr [rip + {seen} + 24], rax",
            "mov rax, -1",
            "mov rcx, rax",
            "mov rdx, rax",
            "mov rsi, rax",
            "mov rdi, rax",
            "mov r8, rax",
            "mov r9, rax",
            "mov r10, rax",
            "mov r11, rax",
            "pcmpeqd xmm0, xmm0",
            "pcmpeqd xmm1, xmm1",
            "pcmpeqd xmm2, xmm2",
            "pcmpeqd xmm3, xmm3",
            "pcmpeqd xmm4, xmm4",
            "pcmpeqd xmm5, xmm5",
            "pcmpeqd xmm6, xmm6",
            "pcmpeqd xmm7, xmm7",
            "pcmpeqd xmm8, xmm8",
            "pcmpeqd xmm9, xmm9",
            "pcmpeqd xmm10, xmm10",
            "pcmpeqd xmm11, xmm11",
            "pcmpeqd xmm12, xmm12",
            "pcmpeqd xmm13, xmm13",
            "pcmpeqd xmm14, xmm14",
            "pcmpeqd xmm15, xmm15",
            "ret",
            seen = sym SEEN,
        )
    }

    #[cfg(windows)]
    #[unsafe(naked)]
    unsafe extern "C" fn clobber() {
        core::arch::naked_asm!(
            "mov qword ptr [rip + {seen}], rcx",
            "mov qword ptr [rip + {seen} + 8], rdx",
            "mov qword ptr [rip + {seen} + 16], r8",
            "mov rax, rsp",
            "and rax, 15",
            "mov qword ptr [rip + {seen} + 24], rax",
            "mov rax, -1",
            // The shadow space is the callee's: [rsp + 8, rsp + 40).
            "mov qword ptr [rsp + 8], rax",
            "mov qword ptr [rsp + 16], rax",
            "mov qword ptr [rsp + 24], rax",
            "mov qword ptr [rsp + 32], rax",
            "mov rcx, rax",
            "mov rdx, rax",
            "mov r8, rax",
            "mov r9, rax",
            "mov r10, rax",
            "mov r11, rax",
            "pcmpeqd xmm0, xmm0",
            "pcmpeqd xmm1, xmm1",
            "pcmpeqd xmm2, xmm2",
            "pcmpeqd xmm3, xmm3",
            "pcmpeqd xmm4, xmm4",
            "pcmpeqd xmm5, xmm5",
            "ret",
            seen = sym SEEN,
        )
    }

    keep_wrapper! {
        /// A keep-call wrapper of `clobber`, for the tests.
        ep9_keep_test_clobber => clobber
    }
}

// ---- the T0 named store (M9-P4 X86-STORE-R1; route X86-STORE-ALLOC-SAVES R1) ----------------
//
// `ic::store` (the hit path of `SetNamedProperty` and `DefineNamedOwnProperty`) stores a field
// through `object::wr_keep` and installs the add case's shape through `shape::install_keep`.
// These are the opt-in keep forms of `object::wr` and `shape::install`: on x86-64 abort builds
// their barrier slow calls are keep-calls (`slot_set_keep`, `set_shape_keep`); elsewhere they
// are the plain stores. Every other caller keeps the plain store (`ic::store_global` too: the
// keep form gave windows-x64 `StaGlobal` a new entry save, DL M9-P1-D3).

#[cfg(target_arch = "x86_64")]
keep_wrapper! {
    /// The keep-call wrapper of `ep9_heap::barrier_slow_shape(host, id)`.
    ep9_keep_barrier_slow_shape => ep9_heap::barrier_slow_shape
}

/// `Slot::set` for `object::wr_keep`: on x86-64 abort builds `slot_set_keep`; elsewhere
/// `Slot::set`.
#[inline(always)]
pub(crate) fn slot_set(
    slot: &ep9_heap::Slot,
    host: &ep9_value::Word0,
    v: ep9_value::Value,
    state: &ep9_heap::BarrierState,
) {
    #[cfg(all(target_arch = "x86_64", panic = "abort"))]
    slot_set_keep(slot, host, v, state);
    #[cfg(not(all(target_arch = "x86_64", panic = "abort")))]
    slot.set(host, v, state);
}

/// `ep9_heap::set_shape` for `shape::install_keep`: on x86-64 abort builds `set_shape_keep`;
/// elsewhere `ep9_heap::set_shape`.
#[inline(always)]
pub(crate) fn set_shape(
    host: &ep9_value::Word0,
    id: ep9_value::ShapeId,
    state: &ep9_heap::BarrierState,
) {
    #[cfg(all(target_arch = "x86_64", panic = "abort"))]
    set_shape_keep(host, id, state);
    #[cfg(not(all(target_arch = "x86_64", panic = "abort")))]
    ep9_heap::set_shape(host, id, state);
}

/// `ep9_heap::set_shape` with the keep-call slow path: the same check (`gc_state <=
/// threshold`; a shape is a cell, so there is no new-value filter), the same store on the fast
/// path (`Word0::set_shape_id`) and the same slow-path entry (`barrier_slow_shape`, which does
/// the store). Only the call instruction differs. Built on x86-64 abort builds, and in the
/// unit tests so that `cargo test` runs it.
#[cfg(all(target_arch = "x86_64", any(test, panic = "abort")))]
#[inline(always)]
pub(crate) fn set_shape_keep(host: &Word0, id: ep9_value::ShapeId, state: &BarrierState) {
    if host.gc_state() <= state.threshold() {
        // SAFETY: the wrapper calls `barrier_slow_shape(host, id)` with the 2 arguments in the
        // C argument registers (it does not read the 3rd). `host` is a live reference, `id` is
        // a u32 (`ShapeId` is `repr(transparent)`) zero-extended to 64 bits, and
        // `barrier_slow_shape` does not unwind: it only stores and logs, and a panic in an
        // abort build aborts.
        unsafe {
            keep_call!(
                ep9_keep_barrier_slow_shape;
                core::ptr::from_ref(host),
                u64::from(id.get()),
                0u64
            );
        }
    } else {
        // The `else` arm of `ep9_heap::set_shape`: the same store, with no barrier.
        host.set_shape_id(id);
    }
}
