//! Shared parts of the `ep9_tier` tests (H38 I2, I4): the hand-written stubs (written with
//! `ep9_masm::enc`, emitted by the `Assembler`), their unwind info, the stub ABI, a `JitEnv`,
//! and the path through the code space. All stub code lives in the tests: the library holds no
//! stub. Its one slot write is the slot step of `VmSink` (`Registered::commit`), and no
//! workspace member depends on the crate (dep-guards check 29), so no binary installs a
//! Baseline slot (H38 R7).
//!
//! Stub rules (the (c) list of the T1-INFRA round 1 review): SP stays a multiple of 16 at
//! each call; each frame is far below 4 KiB (no stack probe); no X18 (Darwin reserves it); the
//! CFI uses DWARF register numbers, never the ModRM number of `enc::x64::Reg::code`; the
//! aarch64 call is a `blr` (a `bti c` entry takes it from any register).
#![allow(dead_code)]

use std::io;
use std::ops::Range;

use ep9_masm::{Arch, Assembler, CodeDesc, Form, JitEnv, Target, finalize_jit};
use ep9_platform::{CodeChunk, CodeRange, page_size};
use ep9_tier::{CodeSpace, PublishSink, Published, UnwindSpec};

/// The runtime function that the call stubs reach through the isolate register.
pub const RUNTIME: u32 = 4;

/// Its slot: the byte offset from the isolate register (x28 / r15) of the word of the test
/// block that holds the callee address. The 1-load form that `tests/enc_fin.rs` of
/// `ep9_masm` takes through both finalizers (the 2-load form of the real `Cx` is the product
/// call S5, before S4b).
pub const SLOT: i64 = 40;

/// The stub of the negative control (never called).
pub const STUB: u32 = 1;

/// The stub ABI, the form of `ep9_vm` `NativeEntry`: `extern "C"` on aarch64, `extern
/// "sysv64"` on x86-64 on every OS. Arguments: the isolate register value (the test block),
/// and one word.
#[cfg(target_arch = "aarch64")]
pub type StubFn = unsafe extern "C" fn(*const u64, u64) -> u64;
/// The stub ABI (see the aarch64 form).
#[cfg(target_arch = "x86_64")]
pub type StubFn = unsafe extern "sysv64" fn(*const u64, u64) -> u64;

/// The callee of the call stub: `v + 1`.
#[cfg(target_arch = "aarch64")]
pub extern "C" fn plus_one(v: u64) -> u64 {
    v + 1
}
/// The callee of the call stub: `v + 1`.
#[cfg(target_arch = "x86_64")]
pub extern "sysv64" fn plus_one(v: u64) -> u64 {
    v + 1
}

/// A chunk of one page of the process code range.
pub fn chunk() -> CodeChunk<'static> {
    CodeRange::process()
        .expect("the process code range")
        .alloc(page_size())
        .expect("a code chunk")
}

/// The test block that the isolate register points at: the word at [`SLOT`] holds `callee`.
pub fn block(callee: usize) -> Vec<u64> {
    let mut b = vec![0u64; 8];
    b[SLOT as usize / 8] = callee as u64;
    b
}

/// Calls a published stub.
///
/// # Safety
/// `entry` is a published stub of the [`StubFn`] form; `cx` is what that stub reads.
pub unsafe fn call(entry: usize, cx: *const u64, v: u64) -> u64 {
    // SAFETY: the caller's contract.
    let f: StubFn = unsafe { std::mem::transmute::<usize, StubFn>(entry) };
    // SAFETY: the caller's contract.
    std::hint::black_box(unsafe { f(cx, v) })
}

/// A `JitEnv` for code placed at `at`: Runtime [`RUNTIME`] is [`SLOT`] from the isolate
/// register; Stub [`STUB`] is at `stub`; nothing else resolves.
pub struct Env {
    pub at: u64,
    pub stub: u64,
}

impl JitEnv for Env {
    fn code_address(&self) -> u64 {
        self.at
    }
    fn stub(&self, id: u32) -> Option<u64> {
        (id == STUB).then_some(self.stub)
    }
    fn runtime(&self, _id: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        (id == RUNTIME).then_some(SLOT)
    }
    fn link(&self, _index: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _index: u32) -> Option<u64> {
        None
    }
    fn root_slot(&self, _index: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, _index: u32) -> Option<u64> {
        None
    }
}

/// A stub: its stream, its unwind info, and the offset of the return address of its call out
/// (`None` for a leaf).
#[derive(Clone, Debug)]
pub struct Stub {
    pub desc: CodeDesc,
    pub unwind: UnwindSpec,
    pub ret_off: Option<u32>,
}

/// A sink that publishes nowhere.
pub struct NullSink;

impl PublishSink for NullSink {
    fn registry(&mut self, _code: Range<usize>, _kind: u8) -> io::Result<()> {
        Ok(())
    }
    fn slot(&mut self, _entry: usize) {}
}

/// Finalizes `stub` at a reserved place of `space` (Stub [`STUB`] at `stub_addr`), writes,
/// registers and publishes it. Returns the handle and the text.
pub fn install(
    space: &mut CodeSpace,
    stub: &Stub,
    stub_addr: u64,
    sink: &mut dyn PublishSink,
    name: &str,
) -> (Published, Vec<u8>) {
    let r = space
        .reserve(stub.desc.text.len(), stub.unwind.clone())
        .expect("reserve");
    let code = finalize_jit(
        &stub.desc,
        &Env {
            at: r.addr() as u64,
            stub: stub_addr,
        },
    )
    .expect("finalize_jit");
    let p = r
        .write(&code.text)
        .expect("write and close")
        .register_unwind()
        .expect("register the unwind info")
        .publish(sink, name)
        .expect("publish");
    (p, code.text)
}

/// The unwind info of a leaf with no frame: the CIE rules hold at each instruction.
fn leaf_unwind() -> UnwindSpec {
    #[cfg(unix)]
    {
        // SAFETY: a leaf that moves neither SP nor the return address: the CIE rules of the
        // host describe each instruction.
        unsafe { UnwindSpec::cfi(ep9_platform::unwind::cfi::CfiProgram::new()) }
    }
    #[cfg(windows)]
    {
        // SAFETY: no prolog: an UNWIND_INFO with no codes.
        unsafe { UnwindSpec::win64(ep9_platform::unwind::win64::UnwindInfoBuilder::new().encode()) }
    }
}

/// Stub 1: returns `v`.
pub fn const_stub(v: u16) -> Stub {
    #[cfg(target_arch = "aarch64")]
    let desc = {
        use ep9_masm::enc::a64::*;
        let mut a = Assembler::new(Arch::A64);
        a.put32(bti_c());
        a.put32(movz(X0, v, 0).expect("movz"));
        a.put32(ret());
        a.finish().expect("finish")
    };
    #[cfg(target_arch = "x86_64")]
    let desc = {
        use ep9_masm::enc::x64::*;
        let mut a = Assembler::new(Arch::X64);
        a.put(mov_ri(RAX, i32::from(v)).as_bytes());
        a.put(ret().as_bytes());
        a.finish().expect("finish")
    };
    Stub {
        desc,
        unwind: leaf_unwind(),
        ret_off: None,
    }
}

/// A leaf stub that returns the 64-bit word `bits` (for the isolate tests: the bits of an int32
/// `Value`, which the native entry gives back as the call's result). aarch64: `bti c`; `movz`
/// and 3 `movk` into x0; `ret`. x86-64: `mov eax, hi`; `shl rax, 32`; `mov ecx, lo`; `or rax,
/// rcx`; `ret` (rcx is caller-saved in the sysv64 entry ABI).
pub fn word_stub(bits: u64) -> Stub {
    let half = |shift: u32| (bits >> shift) as u16;
    #[cfg(target_arch = "aarch64")]
    let desc = {
        use ep9_masm::enc::a64::*;
        let mut a = Assembler::new(Arch::A64);
        a.put32(bti_c());
        a.put32(movz(X0, half(48), 48).expect("movz"));
        for shift in [32, 16, 0] {
            a.put32(movk(X0, half(shift), shift).expect("movk"));
        }
        a.put32(ret());
        a.finish().expect("finish")
    };
    #[cfg(target_arch = "x86_64")]
    let desc = {
        use ep9_masm::enc::x64::*;
        let _ = half;
        let mut a = Assembler::new(Arch::X64);
        a.put(mov_r32_imm(RAX, (bits >> 32) as u32).as_bytes());
        a.put(shl_ri(RAX, 32).expect("shl").as_bytes());
        a.put(mov_r32_imm(RCX, bits as u32).as_bytes());
        a.put(or(RAX, RCX).as_bytes());
        a.put(ret().as_bytes());
        a.finish().expect("finish")
    };
    Stub {
        desc,
        unwind: leaf_unwind(),
        ret_off: None,
    }
}

/// Stub 2: `callee(v)`, where the callee address is the word at [`SLOT`] of the isolate
/// register (x28 / r15 = the first argument). With `stub_call`, also a direct call to Stub
/// [`STUB`] after it (the negative control of R3: finalize only, never run).
///
/// aarch64: `bti c`; `stp fp, lr, [sp, #-32]!`; `mov fp, sp`; `stp x27, x28, [sp, #16]`;
/// `mov x28, x0`; `mov x0, x1`; `ldr x16, [x28, #slot]` (A64Ldst64Imm12, Runtime); `blr
/// x16`; then the epilogue. x86-64: `push rbp`; `push r15`; `sub rsp, 8` (rsp is a multiple of
/// 16 at the call); `mov r15, rdi`; `mov rdi, rsi`; `mov r11, [r15 + disp32]` (X64Disp32,
/// Runtime); `call r11`; then the epilogue in the Win64 form (`add rsp`, pops, `ret`).
pub fn call_stub(stub_call: bool) -> Stub {
    #[cfg(target_arch = "aarch64")]
    {
        use ep9_masm::enc::a64::*;
        let w = |r: Result<u32, EncError>| r.expect("encodes");
        let mut a = Assembler::new(Arch::A64);
        a.put32(bti_c());
        a.put32(w(stp(FP, LR, SP, -32, PairMode::Pre)));
        let o1 = a.offset();
        a.put32(w(mov(FP, SP)));
        let o2 = a.offset();
        a.put32(w(stp(X27, X28, SP, 16, PairMode::Offset)));
        let o3 = a.offset();
        a.put32(w(mov(X28, X0)));
        a.put32(w(mov(X0, X1)));
        a.a64(
            w(ldr(X16, X28, 0)),
            Form::A64Ldst64Imm12,
            Target::Runtime(RUNTIME),
        )
        .expect("ldr field");
        a.put32(w(blr(X16)));
        let ret_off = a.offset();
        if stub_call {
            a.a64(w(bl(0)), Form::A64Branch26, Target::Stub(STUB))
                .expect("bl field");
        }
        a.put32(w(ldp(X27, X28, SP, 16, PairMode::Offset)));
        let e1 = a.offset();
        a.put32(w(ldp(FP, LR, SP, 32, PairMode::Post)));
        let e2 = a.offset();
        a.put32(ret());
        let desc = a.finish().expect("finish");

        #[cfg(unix)]
        let unwind = {
            use ep9_platform::unwind::cfi::{CfiProgram, reg::aarch64::*};
            const X27_DW: u16 = 27;
            const X28_DW: u16 = 28;
            let mut p = CfiProgram::new();
            p.advance_loc(o1 / 4)
                .def_cfa_offset(32)
                .offset(FP, 4)
                .offset(LR, 3)
                .advance_loc((o2 - o1) / 4)
                .def_cfa_register(FP)
                .advance_loc((o3 - o2) / 4)
                .offset(X27_DW, 2)
                .offset(X28_DW, 1)
                .advance_loc((e1 - o3) / 4)
                .restore(X27_DW)
                .restore(X28_DW)
                .advance_loc((e2 - e1) / 4)
                .def_cfa(SP, 0)
                .restore(FP)
                .restore(LR);
            // SAFETY: the program follows the prologue and epilogue above, at each
            // instruction boundary: CFA = sp + 32 after the first stp, fp + 32 after `mov fp,
            // sp`; fp and lr at CFA-32, CFA-24; x27 and x28 at CFA-16, CFA-8.
            unsafe { UnwindSpec::cfi(p) }
        };
        Stub {
            desc,
            unwind,
            ret_off: Some(ret_off),
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        use ep9_masm::enc::x64::*;
        let mut a = Assembler::new(Arch::X64);
        a.put(push(RBP).as_bytes());
        let o1 = a.offset();
        a.put(push(R15).as_bytes());
        let o2 = a.offset();
        a.put(sub_ri(RSP, 8).as_bytes());
        let o3 = a.offset();
        a.put(mov_rr(R15, RDI).as_bytes());
        a.put(mov_rr(RDI, RSI).as_bytes());
        let ld = load_disp32(R11, Mem::new(R15, 0));
        a.x64(
            ld.as_bytes(),
            ld.field().expect("a field form"),
            Form::X64Disp32,
            Target::Runtime(RUNTIME),
        )
        .expect("disp32 field");
        a.put(call_r(R11).as_bytes());
        let ret_off = a.offset();
        if stub_call {
            let c = call_rel32(0).expect("call rel32");
            a.x64(
                c.as_bytes(),
                c.field().expect("a field form"),
                Form::X64Rel32,
                Target::Stub(STUB),
            )
            .expect("rel32 field");
        }
        a.put(add_ri(RSP, 8).as_bytes());
        let e1 = a.offset();
        a.put(pop(R15).as_bytes());
        let e2 = a.offset();
        a.put(pop(RBP).as_bytes());
        let e3 = a.offset();
        a.put(ret().as_bytes());
        let desc = a.finish().expect("finish");

        #[cfg(unix)]
        let unwind = {
            use ep9_platform::unwind::cfi::{CfiProgram, reg::x86_64::*};
            const R15_DW: u16 = 15;
            let mut p = CfiProgram::new();
            p.advance_loc(o1)
                .def_cfa_offset(16)
                .offset(RBP, 2)
                .advance_loc(o2 - o1)
                .def_cfa_offset(24)
                .offset(R15_DW, 3)
                .advance_loc(o3 - o2)
                .def_cfa_offset(32)
                .advance_loc(e1 - o3)
                .def_cfa_offset(24)
                .advance_loc(e2 - e1)
                .def_cfa_offset(16)
                .restore(R15_DW)
                .advance_loc(e3 - e2)
                .def_cfa_offset(8)
                .restore(RBP);
            // SAFETY: the program follows the prologue and epilogue above, at each
            // instruction boundary: CFA = rsp + 16, 24, 32 after the 2 pushes and the sub,
            // and back; rbp at CFA-16, r15 at CFA-24.
            unsafe { UnwindSpec::cfi(p) }
        };
        #[cfg(windows)]
        let unwind = {
            use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
            let end = |o: u32| u8::try_from(o).expect("a short prolog");
            let info = UnwindInfoBuilder::new()
                .push_nonvol(end(o1), reg::RBP)
                .push_nonvol(end(o2), reg::R15)
                .alloc(end(o3), 8)
                .encode();
            let _ = (e1, e2, e3);
            // SAFETY: the codes follow the prolog above (push rbp, push r15, sub rsp 8); the
            // epilogue has the form the Win64 unwinder reads from the bytes.
            unsafe { UnwindSpec::win64(info) }
        };
        Stub {
            desc,
            unwind,
            ret_off: Some(ret_off),
        }
    }
}

/// The tier hook of the isolate tests (`tests/isolate.rs`, `tests/pages_back.rs`).
pub mod hook;
