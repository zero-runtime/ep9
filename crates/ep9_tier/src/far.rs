//! 1 jump out of the code range for all T1 text, on a processor that needs it.
//!
//! The code range stands in a random place, so each table call and each exit of T1 text is an indirect
//! branch into another 4 GiB window. An Apple M1 predicts such a branch only while at most 2 of them are in
//! use ([`ep9_platform::cpu::few_far_branches`]); how many targets they have does not matter, and a `ret` does
//! not count. Every other one waits 4 to 5 ns, so T1 code was often slower than T0 there. With this text all of
//! them go through 1 branch. The way in is the second one: with this text the 2 handlers of T0 that go into T1
//! text share their jump too (`ep9_vm` `t1_call.rs`).
//!
//! ```text
//!  a table call   ldr x16, [x28 + CX_RT_INLINE + 8 i]; blr x16 ──> STUB i   x17 = entry i of the table ─┐
//!  the exit       x17 = the T0 handler; ldr x16, [CX_FAR_EXIT]; br x16 ──> EXIT <───────────────────────┤
//!  a site to T0   x16 = [CX_LEAVE_SITE]; br x16 ──> LEAVE   x17 = the T0 handler ───────────────────────┘
//!                                                           EXIT: br x17 ──> the program text
//!  a pad P        x16 = entry 27; br x16 ──> RESUME ──> DP, next to it
//! ```
//!
//! The text of a function does not change but for its exit. A stub changes x17 only, which any call
//! may change, and builds no frame. LEAVE and RESUME are copies of the 2 routines of `ep9_vm` that such a jump
//! goes to: LEAVE takes the native record of T1 text away, RESUME makes it, and the text has unwind data for
//! both. The text holds no address of the program.
//!
//! Every other processor keeps the direct way: the 2 steps more cost an M5 more than they save. If the code
//! range stands in the window of the program text, no branch is far, and there is no such text either.

use ep9_vm::tier::FarJumps;

/// The table for `ExecOptions::far_jumps`: `None` where it does not pay, and with no room for its page. One for
/// the process, made at the first call.
pub(crate) fn jumps() -> Option<&'static FarJumps> {
    #[cfg(target_arch = "aarch64")]
    {
        static JUMPS: std::sync::OnceLock<Option<FarJumps>> = std::sync::OnceLock::new();
        JUMPS
            .get_or_init(|| {
                if ep9_platform::cpu::few_far_branches() && a64::far()? {
                    a64::build()
                } else {
                    None
                }
            })
            .as_ref()
    }
    #[cfg(not(target_arch = "aarch64"))]
    None
}

#[cfg(target_arch = "aarch64")]
mod a64 {
    use ep9_masm::enc::a64::{X16, X17, X28, b, br, bti_jc, ldr, mov};
    use ep9_platform::CodeRange;
    use ep9_platform::jit::{OwnedCodeMemory, WxMode};
    use ep9_platform::unwind::ChunkUnwind;
    use ep9_platform::unwind::cfi::{CfiProgram, reg::aarch64 as dwarf};
    use ep9_vm::layout;
    use ep9_vm::tier::FarJumps;

    /// True if the code range and the program text have other upper 32 address bits.
    pub(super) fn far() -> Option<bool> {
        let range = CodeRange::process().ok()?.base();
        Some((range ^ far as fn() -> Option<bool> as usize) >> 32 != 0)
    }

    /// The text, as [`FarJumps`] lays it out.
    pub(super) fn text() -> Option<Vec<u32>> {
        let mut text = vec![0; FarJumps::LEN / 4];
        let mut put =
            |at: usize, words: &[u32]| text[at / 4..][..words.len()].copy_from_slice(words);
        // To the `br` of the exit, behind its pad.
        let exit = |at: usize| b(4 - at as i64).ok();
        put(0, &[bti_jc(), br(X17).ok()?]);
        for i in 0..FarJumps::ENTRIES {
            let at = FarJumps::STUB_LEN * (1 + i);
            let table = ldr(X17, X28, layout::CX_RUNTIME_TABLE as i64).ok()?;
            let entry = ldr(X17, X17, 8 * i as i64).ok()?;
            put(at, &[bti_jc(), table, entry, exit(at + 12)?]);
        }
        let at = FarJumps::REALMS;
        let word = ldr(X17, X28, layout::CX_SITE_REALMS as i64).ok()?;
        put(at, &[bti_jc(), word, exit(at + 8)?]);
        let [leave, resume] = FarJumps::site_text();
        // Their places have 16 words, and `leave` gets 3 more.
        if leave.len().max(resume.len()) > 13 {
            return None;
        }
        let end = 4 * (1 + leave.len());
        let to = [mov(X17, X16).ok()?, exit(FarJumps::LEAVE + end + 4)?];
        put(FarJumps::LEAVE, &[&[bti_jc()], leave, &to].concat());
        put(
            FarJumps::RESUME,
            &[&[bti_jc()], resume, &[br(X16).ok()?]].concat(),
        );
        Some(text)
    }

    /// The unwind rules of [`text`]. A stub has the ones of a leaf: the return address in x30, and nothing on
    /// the stack. LEAVE has the record of T1 text (48 bytes: x29, x30, x26, x27, x28) up to its last word, and
    /// RESUME makes it, with the stores in its words 1, 3 and 4 behind the pad.
    fn rules() -> Option<CfiProgram> {
        let words = |bytes: usize| (bytes / 4) as u32;
        let taken = 1 + FarJumps::site_text()[0].len() as u32;
        let mut p = CfiProgram::new();
        p.advance_loc(words(FarJumps::LEAVE)).remember_state();
        p.def_cfa(dwarf::FP, 48);
        p.offset(dwarf::FP, 6).offset(dwarf::LR, 5);
        p.offset(26, 4).offset(27, 3).offset(28, 2);
        p.advance_loc(taken).restore_state();
        p.advance_loc(words(FarJumps::RESUME - FarJumps::LEAVE).checked_sub(taken)? + 2);
        p.remember_state().def_cfa_offset(48);
        p.offset(dwarf::FP, 6).offset(dwarf::LR, 5);
        p.advance_loc(2).offset(26, 4).offset(27, 3);
        p.advance_loc(1).offset(28, 2);
        // The last word of the place, behind the text.
        p.advance_loc(words(FarJumps::LEN - FarJumps::RESUME) - 6);
        p.restore_state();
        Some(p)
    }

    /// The address of [`text`] in a page of the code range that nothing gives back.
    pub(super) fn write() -> Option<usize> {
        let bytes: Vec<u8> = text()?.into_iter().flat_map(u32::to_le_bytes).collect();
        let range = CodeRange::process().ok()?;
        let mut mem =
            OwnedCodeMemory::commit(range.alloc(bytes.len()).ok()?, WxMode::DEFAULT).ok()?;
        let mut w = mem.open_write(0, bytes.len()).ok()?;
        w.bytes().copy_from_slice(&bytes);
        w.close().ok()?;
        let at = mem.memory().exec_base();
        // SAFETY: the text is written and closed, the rules describe each word of it, and nothing runs it yet.
        // It stays mapped and unchanged for ever, and so does the registration: nothing drops them.
        unsafe {
            let mut unwind = ChunkUnwind::register(at..at + bytes.len()).ok()?;
            let added = unwind.add(at, bytes.len(), &rules()?);
            core::mem::forget(unwind);
            // The text of every isolate goes through it until the process ends.
            core::mem::forget(mem);
            added.ok()?;
        }
        Some(at)
    }

    pub(super) fn build() -> Option<FarJumps> {
        // SAFETY: `text` has each piece at its place, and each one does what the contract says; it is written,
        // closed and mapped for ever.
        Some(unsafe { FarJumps::new(write()?) })
    }
}

/// A table of its own on every processor, for the tests of this crate.
#[cfg(all(test, target_arch = "aarch64"))]
pub(crate) fn made() -> &'static FarJumps {
    Box::leak(Box::new(a64::build().expect("a page of the code range")))
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::a64;
    use ep9_vm::layout;
    use ep9_vm::tier::FarJumps;

    /// The target of the calls below: the registers of the call come as arguments.
    extern "C" fn land(a: usize, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u64 {
        u64::from([b, c, d, e, f, g, h] == [1, 2, 3, 4, 5, 6, 7]) * a as u64
    }

    /// Calls `at` with `x17` in x17, `cx` in x0 and `isolate` in x28; gives the result of [`land`].
    fn call(at: usize, x17: usize, cx: usize, isolate: usize) -> u64 {
        let r;
        // SAFETY: `at` is a stub or the exit of a built table; the callers give it a table whose entry is
        // `land`, a function with the C ABI.
        unsafe {
            core::arch::asm!(
                "blr x16",
                in("x16") at, in("x17") x17, inlateout("x0") cx => r, in("x28") isolate,
                in("x1") 1, in("x2") 2, in("x3") 3, in("x4") 4, in("x5") 5, in("x6") 6, in("x7") 7,
                clobber_abi("C"),
            );
        }
        r
    }

    /// Each stub goes to its own entry with every argument as it was, the one for more realms to its word, and
    /// the exit goes to x17.
    #[test]
    fn each_stub_goes_to_its_entry() {
        let exit = a64::write().expect("a page of the code range");
        let land = land as *const () as usize;
        let mut cx = vec![0usize; layout::CX_SITE_REALMS / 8 + 1];
        for i in 0..FarJumps::ENTRIES {
            // The other entries are 0: a wrong one is a fault.
            let mut table = [0usize; FarJumps::ENTRIES];
            table[i] = land;
            cx[layout::CX_RUNTIME_TABLE / 8] = table.as_ptr().expose_provenance();
            let stub = exit + FarJumps::STUB_LEN * (1 + i);
            assert_eq!(call(stub, 0, 77, address(&cx)), 77, "entry {i}");
        }
        cx[layout::CX_RUNTIME_TABLE / 8] = 0;
        cx[layout::CX_SITE_REALMS / 8] = land;
        assert_eq!(call(exit + FarJumps::REALMS, 0, 77, address(&cx)), 77);
        assert_eq!(call(exit, land, 77, 0), 77);
    }

    fn address<T>(of: &[T]) -> usize {
        of.as_ptr().expose_provenance()
    }

    /// The T0 handler of the test below: its arguments.
    extern "C" fn handler(cx: usize, pc: usize, fp: usize, acc: usize) -> usize {
        usize::from([pc, fp, acc] == [address(&PC), 0x2000, 0x3000]) * cx
    }

    static PC: [u8; 1] = [5];

    /// The leave takes the native record away and gives the handler of the byte at the pc its arguments.
    #[test]
    fn the_leave_goes_to_the_t0_handler() {
        let exit = a64::write().expect("a page of the code range");
        let mut cx = [0usize; 256];
        cx[usize::from(PC[0])] = handler as *const () as usize;
        let r: usize;
        // SAFETY: the state of a site: its native record, the isolate, the frame and the accumulator, and the
        // pc in x9. The handler returns to the address in the record.
        unsafe {
            core::arch::asm!(
                "adr x30, 2f",
                "stp x29, x30, [sp, #-48]!",
                "mov x29, sp",
                "stp x26, x27, [sp, #16]",
                "str x28, [sp, #32]",
                "mov x28, x1",
                "mov x26, x2",
                "br x16",
                "2:",
                in("x16") exit + FarJumps::LEAVE, in("x1") address(&cx), in("x2") 0x2000,
                in("x9") address(&PC), inlateout("x0") 0x3000usize => r, clobber_abi("C"),
            );
        }
        assert_eq!(r, address(&cx));
    }

    /// The code of a pad P makes the native record and goes on behind the pad, with the registers of a site.
    #[test]
    fn a_pad_goes_on_behind_it() {
        const DISTANCE: u32 = layout::RESUME_DIRECT - 4;
        const { assert!(DISTANCE == 12, "the 3 instructions at 3: below") };
        let exit = a64::write().expect("a page of the code range");
        let frame = [0x1230u64, 0, 0, 0];
        let fp = address(&frame) + 32;
        let (acc, cx, at, info): (usize, usize, usize, u64);
        // SAFETY: the arguments of a handler at P. The code at DP takes the record away and returns.
        unsafe {
            core::arch::asm!(
                "adr x1, 3f",
                "adr x30, 2f",
                "br x16",
                "3:",
                "brk #1",
                "brk #1",
                "brk #1",
                "mov x4, x0",
                "mov x5, x28",
                "mov x6, x26",
                "ldr x28, [sp, #32]",
                "ldp x26, x27, [sp, #16]",
                "ldp x29, x30, [sp], #48",
                "ret",
                "2:",
                in("x16") exit + FarJumps::RESUME, in("x0") 0x1000, in("x2") fp, in("x3") 0x3000,
                lateout("x4") acc, lateout("x5") cx, lateout("x6") at, lateout("x11") info,
                clobber_abi("C"),
            );
        }
        assert_eq!((acc, cx, at), (0x3000, 0x1000, fp));
        // The word of the FunctionInfo, but for the bit of a native word.
        assert!((info ^ frame[0]).is_power_of_two(), "{info:#x}");
    }

    static WALK: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

    /// Walks the stack of its caller.
    extern "C" fn walk() {
        *WALK.lock().unwrap() = ep9_platform::unwind::native_return_addresses(16);
    }

    /// Walks the stack from its return address, which lies in the text, and keeps the registers that LEAVE and
    /// RESUME read.
    #[unsafe(naked)]
    extern "C" fn walk_and_go_on() {
        core::arch::naked_asm!(
            ".cfi_startproc",
            "stp x29, x30, [sp, #-64]!",
            ".cfi_def_cfa_offset 64",
            ".cfi_offset x29, -64",
            ".cfi_offset x30, -56",
            "stp x0, x1, [sp, #16]",
            "stp x2, x3, [sp, #32]",
            "str x9, [sp, #48]",
            "bl {walk}",
            "ldp x0, x1, [sp, #16]",
            "ldp x2, x3, [sp, #32]",
            "ldr x9, [sp, #48]",
            "ldp x29, x30, [sp], #64",
            ".cfi_def_cfa_offset 0",
            ".cfi_restore x29",
            ".cfi_restore x30",
            "ret",
            ".cfi_endproc",
            walk = sym walk,
        )
    }

    /// The system unwinder walks out of both texts: a function that returns into them, with the record on the
    /// stack, sees the return address in the record next, and then the callers of this test.
    #[test]
    fn the_unwinder_walks_out_of_the_leave_and_the_resume() {
        let exit = a64::write().expect("a page of the code range");
        let [leave, resume] = FarJumps::site_text();
        // The words that the rules count: the record goes with the last one, and comes with these 4.
        assert_eq!(leave.last(), Some(&0xa8c3_7bfd), "ldp x29, x30, [sp], #48");
        // stp x29, x30, [sp, #-48]!; mov x29, sp; stp x26, x27, [sp, #16]; str x28, [sp, #32]
        assert_eq!(
            resume[..4],
            [0xa9bd_7bfd, 0x9100_03fd, 0xa901_6ffa, 0xf900_13fc]
        );

        let mut cx = [0usize; 256];
        cx[usize::from(PC[0])] = handler as *const () as usize;
        let frame = [0u64; 4];
        let fp = address(&frame) + 32;
        for (at, resumes) in [
            (FarJumps::LEAVE + 4, false),
            (FarJumps::RESUME + 4 * 5, true),
        ] {
            let at = exit + at;
            let (r, back): (usize, usize);
            // SAFETY: the state of LEAVE behind its pad, or of RESUME behind its last store: the native record
            // on the stack, and the registers that the rest of the text reads. The handler returns to 2, and so
            // does the code behind the pad P at 3, which takes the record away first.
            unsafe {
                core::arch::asm!(
                    "adr x30, 2f",
                    "stp x29, x30, [sp, #-48]!",
                    "mov x29, sp",
                    "stp x26, x27, [sp, #16]",
                    "str x28, [sp, #32]",
                    "mov x30, x10",
                    "cbnz x11, 4f",
                    "mov x28, x1",
                    "mov x26, x2",
                    "br x16",
                    "4:",
                    "adr x1, 3f",
                    "br x16",
                    "3:",
                    "brk #1",
                    "brk #1",
                    "brk #1",
                    "ldr x28, [sp, #32]",
                    "ldp x26, x27, [sp, #16]",
                    "ldp x29, x30, [sp], #48",
                    "ret",
                    "2:",
                    "adr x1, 2b",
                    in("x16") walk_and_go_on as *const () as usize, in("x10") at,
                    in("x11") usize::from(resumes), inlateout("x1") address(&cx) => back,
                    inlateout("x2") if resumes { fp } else { 0x2000 } => _,
                    in("x3") 0x3000, in("x9") address(&PC), inlateout("x0") 0x3000usize => r,
                    clobber_abi("C"),
                );
            }
            assert_eq!(r, if resumes { 0x3000 } else { address(&cx) });
            let ips = core::mem::take(&mut *WALK.lock().unwrap());
            let i = ips.iter().position(|&ip| ip == at).expect("the text");
            assert_eq!(ips[i + 1], back, "{ips:x?}");
            assert!(ips.len() > i + 4, "the callers of the test: {ips:x?}");
        }
    }

    /// The text has 1 branch that leaves the code range, the `br x17` of the exit, and 1 `br x16`, which stays
    /// in it. Each other piece ends with a jump to the exit.
    #[test]
    fn the_text_has_one_far_branch() {
        let text = a64::text().unwrap();
        let count = |mask: u32, bits: u32| text.iter().filter(|&w| w & mask == bits).count();
        assert_eq!(count(!0, 0xd61f_0220), 1);
        assert_eq!(count(!0, 0xd61f_0200), 1);
        assert_eq!(count(0xfe00_0000, 0xd600_0000), 2);
        let mut jumps = 0;
        for (i, w) in text.iter().enumerate() {
            if w & 0xfc00_0000 == 0x1400_0000 {
                jumps += 1;
                let to = i as i32 + (((w << 6) as i32) >> 6);
                assert_eq!(to, 1, "word {i}");
            }
        }
        assert_eq!(jumps, FarJumps::ENTRIES + 2);
    }
}
