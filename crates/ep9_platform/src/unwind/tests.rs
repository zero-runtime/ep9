//! Encoder tests (every host). The registration and walk tests that need generated code are in
//! `jit::tests`.

use super::cfi::{self, CfiProgram, Cie, EhFrameBuilder, EhFrameSection, reg};
use super::win64::{self, RuntimeFunction, UnwindInfoBuilder, reg as wreg};

#[test]
fn leb128() {
    assert_eq!(cfi::uleb_for_test(2), [2]);
    assert_eq!(cfi::uleb_for_test(127), [0x7f]);
    assert_eq!(cfi::uleb_for_test(128), [0x80, 0x01]);
    assert_eq!(cfi::uleb_for_test(624_485), [0xe5, 0x8e, 0x26]);
    assert_eq!(cfi::sleb_for_test(2), [2]);
    assert_eq!(cfi::sleb_for_test(-1), [0x7f]);
    assert_eq!(cfi::sleb_for_test(-8), [0x78]);
    assert_eq!(cfi::sleb_for_test(63), [0x3f]);
    assert_eq!(cfi::sleb_for_test(64), [0xc0, 0x00]);
    assert_eq!(cfi::sleb_for_test(-64), [0x40]);
    assert_eq!(cfi::sleb_for_test(-65), [0xbf, 0x7f]);
    assert_eq!(cfi::sleb_for_test(-123_456), [0xc0, 0xbb, 0x78]);
}

#[test]
fn cfi_instructions() {
    let mut p = CfiProgram::new();
    p.advance_loc(1)
        .def_cfa_offset(32)
        .offset(reg::aarch64::FP, 4)
        .offset(reg::aarch64::LR, 3)
        .advance_loc(1)
        .def_cfa_register(reg::aarch64::FP)
        .restore(reg::aarch64::X19)
        .def_cfa(reg::aarch64::SP, 0)
        .advance_loc(0x40)
        .advance_loc(0x100)
        .advance_loc(0x1_0000)
        .offset(70, 1)
        .restore(70)
        .remember_state()
        .restore_state();
    let want: &[u8] = &[
        0x41, 0x0e, 32, 0x9d, 4, 0x9e, 3, // loc+1; cfa off 32; x29@-32; x30@-24
        0x41, 0x0d, 29,   // loc+1; cfa reg x29
        0xd3, // restore x19
        0x0c, 31, 0, // cfa = sp + 0
        0x02, 0x40, // advance_loc1
        0x03, 0x00, 0x01, // advance_loc2
        0x04, 0x00, 0x00, 0x01, 0x00, // advance_loc4
        0x05, 70, 1, // offset_extended
        0x06, 70, // restore_extended
        0x0a, 0x0b,
    ];
    assert_eq!(p.bytes(), want);
}

#[test]
fn eh_frame_layout_aarch64() {
    let mut p = CfiProgram::new();
    p.advance_loc(1).def_cfa_offset(16);
    let mut b = EhFrameBuilder::new(&Cie::aarch64());
    b.add_fde(0x1122_3344_5566_7788, 0x28, &p);
    let s = b.finish();
    let bytes = s.bytes();
    #[rustfmt::skip]
    let cie: &[u8] = &[
        20, 0, 0, 0,  0, 0, 0, 0,  1, b'z', b'R', 0,  4, 0x78, 30, 1, 0,  0x0c, 31, 0,  0, 0, 0, 0,
    ];
    assert_eq!(&bytes[..24], cie);
    // FDE at 24: length, CIE pointer = 28 (back to offset 0), pc_begin, pc_range, aug 0.
    assert_eq!(&bytes[24..28], &28u32.to_le_bytes()); // 4+4+8+8+1+3 = 28 -> 32; len = 28
    assert_eq!(&bytes[28..32], &28u32.to_le_bytes());
    assert_eq!(&bytes[32..40], &0x1122_3344_5566_7788u64.to_le_bytes());
    assert_eq!(&bytes[40..48], &0x28u64.to_le_bytes());
    assert_eq!(&bytes[48..52], &[0, 0x41, 0x0e, 16]);
    assert_eq!(&bytes[52..56], &[0, 0, 0, 0]); // nop padding
    assert_eq!(&bytes[56..], &[0, 0, 0, 0]); // terminator
    assert_eq!(s.records().unwrap(), [(0, true), (24, false)]);
    assert_eq!(
        s.bytes().as_ptr() as usize % 8,
        0,
        "section storage is 8-byte aligned"
    );
}

#[test]
fn eh_frame_layout_x86_64() {
    let mut b = EhFrameBuilder::new(&Cie::x86_64());
    b.add_fde(0x1000, 16, &CfiProgram::new());
    b.add_fde(0x2000, 16, &CfiProgram::new());
    let s = b.finish();
    let bytes = s.bytes();
    #[rustfmt::skip]
    let cie: &[u8] = &[
        20, 0, 0, 0,  0, 0, 0, 0,  1, b'z', b'R', 0,  1, 0x78, 16, 1, 0,  0x0c, 7, 8,  0x90, 1, 0, 0,
    ];
    assert_eq!(&bytes[..24], cie);
    // Each FDE: 4 + 4 + 8 + 8 + 1 = 25 -> 32 bytes. The second points 4 + 56 bytes back.
    assert_eq!(s.records().unwrap(), [(0, true), (24, false), (56, false)]);
    assert_eq!(&bytes[60..64], &60u32.to_le_bytes());
    assert_eq!(bytes.len(), 24 + 32 + 32 + 4);
}

#[test]
fn eh_frame_rejects_bad_sections() {
    // No terminator.
    assert!(EhFrameSection::from_bytes(&[8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]).is_err());
    // Record longer than the section.
    assert!(EhFrameSection::from_bytes(&[64, 0, 0, 0, 0, 0, 0, 0]).is_err());
    // FDE whose CIE pointer does not hit a CIE.
    let mut b = EhFrameBuilder::new(&Cie::x86_64());
    b.add_fde(0x1000, 16, &CfiProgram::new());
    let mut bytes = b.finish().bytes().to_vec();
    bytes[28] = 12;
    assert!(EhFrameSection::from_bytes(&bytes).is_err());
    // 64-bit length form.
    assert!(EhFrameSection::from_bytes(&[0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).is_err());
    // Empty section (terminator only) is fine.
    assert_eq!(
        EhFrameSection::from_bytes(&[0, 0, 0, 0])
            .unwrap()
            .records()
            .unwrap(),
        []
    );
}

#[test]
fn win64_unwind_info() {
    // push rbx (ends at 1); sub rsp, 32 (ends at 5). Same bytes as llvm-mc gives for
    // .seh_pushreg rbx / .seh_stackalloc 32 (checked 2026-10-21).
    let mut b = UnwindInfoBuilder::new();
    b.push_nonvol(1, wreg::RBX).alloc(5, 32);
    assert_eq!(b.encode(), [1, 5, 2, 0, 0x05, 0x32, 0x01, 0x30]);

    // push rbp; lea rbp, [rsp+32]; sub rsp, 0x200; mov [rsp+8], rsi: odd count gets padding.
    let mut b = UnwindInfoBuilder::new();
    b.push_nonvol(1, wreg::RBP)
        .set_fpreg(6, wreg::RBP, 32)
        .alloc(13, 0x200)
        .save_nonvol(18, wreg::RSI, 8);
    #[rustfmt::skip]
    let want = [
        1, 18, 6, 0x25,
        18, 0x64, 1, 0,       // SAVE_NONVOL rsi, slot = 8 / 8
        13, 0x01, 0x40, 0,    // ALLOC_LARGE info 0, slot = 0x200 / 8
        6, 0x03,              // SET_FPREG
        1, 0x50,              // PUSH_NONVOL rbp
    ];
    assert_eq!(b.encode(), want);

    // Large allocation with a 32-bit size.
    let mut b = UnwindInfoBuilder::new();
    b.alloc(7, 0x8_0008);
    assert_eq!(
        b.encode(),
        [1, 7, 3, 0, 7, 0x11, 0x08, 0x00, 0x08, 0x00, 0, 0]
    );
}

/// The function table of a text with no pad, with 2 pads, with a pad that is shorter than the prologue,
/// and with one that ends at the next one or at the end of the text; and the pads that it refuses.
#[test]
fn win64_function_table() {
    let mut b = UnwindInfoBuilder::new();
    b.push_nonvol(1, wreg::RBP).set_fpreg(4, wreg::RBP, 0);
    let info = b.encode();
    let entry = |begin, end, unwind_info| RuntimeFunction {
        begin,
        end,
        unwind_info,
    };
    let table = |text_len, pads: &[(u32, u32)], leaves: &[(u32, u32)]| {
        let pads: Vec<_> = pads.iter().map(|&(from, to)| from..to).collect();
        let leaves: Vec<_> = leaves.iter().map(|&(from, to)| from..to).collect();
        let t = win64::function_table(0, text_len, &info, &pads, &leaves)?;
        // The same table at another place of its range: each offset moves.
        let (entries, data) = win64::function_table(0x40, text_len, &info, &pads, &leaves)?;
        for (e, at0) in entries.iter().zip(&t.0) {
            let moved = entry(at0.begin + 0x40, at0.end + 0x40, at0.unwind_info + 0x40);
            assert_eq!(*e, moved);
        }
        if !pads.is_empty() || !leaves.is_empty() {
            let first = [entries[0].begin, entries[0].end, entries[0].unwind_info];
            let words = first.iter().flat_map(|w| w.to_le_bytes());
            assert!(data[info.len() + 4..].iter().copied().eq(words));
        }
        assert_eq!(t.1.len(), win64::data_len(&info, &pads, &leaves));
        Some(t)
    };
    // 1 prologue: 1 entry, and the data is the info alone.
    assert_eq!(
        table(61, &[], &[]),
        Some((vec![entry(0, 61, 64)], info.to_vec()))
    );

    let (entries, data) = table(100, &[(40, 44), (60, 64)], &[]).expect("a table");
    assert_eq!(info.len(), 8);
    assert_eq!(
        entries,
        [
            entry(0, 40, 100),
            entry(40, 44, 100),
            entry(44, 60, 108),
            entry(60, 64, 100),
            entry(64, 100, 108),
        ]
    );
    assert_eq!(data[..8], info);
    // Version 1 with the chain flag, no prologue, no code, rbp; then the first entry.
    #[rustfmt::skip]
    let chained = [0x21, 0, 0, 5,  0, 0, 0, 0,  40, 0, 0, 0,  100, 0, 0, 0];
    assert_eq!(data[8..], chained);

    // A leaf range alone, with cold blocks behind it, and at the end of the text.
    assert_eq!(
        table(100, &[], &[(40, 60)]).expect("leaf with tail").0,
        [entry(0, 40, 100), entry(60, 100, 108)]
    );
    assert_eq!(
        table(100, &[], &[(40, 100)]).expect("leaf at end").0,
        [entry(0, 40, 100)]
    );
    // Pads and a leaf range together (including adjacent pad and leaf, and pads on both sides).
    assert_eq!(
        table(100, &[(20, 24)], &[(40, 60)]).expect("pad + leaf").0,
        [
            entry(0, 20, 100),
            entry(20, 24, 100),
            entry(24, 40, 108),
            entry(60, 100, 108),
        ]
    );
    assert_eq!(
        table(100, &[(20, 24), (70, 74)], &[(40, 60)])
            .expect("pad + leaf + pad")
            .0,
        [
            entry(0, 20, 100),
            entry(20, 24, 100),
            entry(24, 40, 108),
            entry(60, 70, 108),
            entry(70, 74, 100),
            entry(74, 100, 108),
        ]
    );
    assert_eq!(
        table(100, &[(20, 24)], &[(24, 60)]).expect("adjacent").0,
        [entry(0, 20, 100), entry(20, 24, 100), entry(60, 100, 108)]
    );

    // A pad with the first instruction of the prologue only.
    assert_eq!(
        table(48, &[(40, 41)], &[]).expect("a table").0,
        [entry(0, 40, 48), entry(40, 41, 48), entry(41, 48, 56)]
    );

    // No empty entry.
    assert_eq!(
        table(48, &[(40, 44), (44, 48)], &[]).expect("a table").0,
        [entry(0, 40, 48), entry(40, 44, 48), entry(44, 48, 48)]
    );

    // A pad at the entry, an empty one, one longer than the prologue, one that ends before its start, 2
    // that overlap, a wrong order, one that leaves the text.
    for pads in [
        &[(0, 4)][..],
        &[(8, 8)],
        &[(8, 13)],
        &[(12, 8)],
        &[(8, 12), (10, 14)],
        &[(20, 24), (8, 12)],
        &[(62, 66)],
    ] {
        assert_eq!(table(64, pads, &[]), None, "{pads:?}");
    }
    // Bad leaf ranges: inside prologue, empty, reversed, overlapping, out of order, leaving text,
    // or overlapping a pad.
    for (pads, leaves) in [
        (&[][..], &[(0, 8)][..]),
        (&[], &[(2, 8)]),
        (&[], &[(8, 8)]),
        (&[], &[(12, 8)]),
        (&[], &[(8, 16), (12, 20)]),
        (&[], &[(20, 28), (8, 16)]),
        (&[], &[(60, 68)]),
        (&[(20, 24)], &[(22, 30)]),
        (&[(20, 24)], &[(16, 22)]),
    ] {
        assert_eq!(table(64, pads, leaves), None, "{pads:?} {leaves:?}");
    }
    let big = usize::try_from(u32::MAX).expect("64 bits");
    for text_len in [big - 1, big, big + 1] {
        assert_eq!(table(text_len, &[], &[]), None, "{text_len:#x}");
    }
}

/// 1 step of the unwinder: from an address with no entry by the leaf rule, and from a text that is
/// only registered, never run, whose frame register gives the record wherever rsp is.
#[cfg(windows)]
#[test]
fn win64_unwind_step() {
    use super::{FrameRegisters, FunctionTableRegistration, unwind_step};
    let mut stack = [0usize; 32];
    let at = |i: usize| stack.as_ptr() as usize + 8 * i;
    let (leaf, frame) = (at(4), at(20));
    // The caller's rbp and the return address of the frame; the return address of the leaf.
    stack[4] = 0x1111;
    stack[20] = 0x2222;
    stack[21] = 0x3333;
    let from = FrameRegisters {
        rip: 0x10,
        rsp: leaf,
        rbp: frame,
        r13: 13,
        r14: 14,
        r15: 15,
    };
    let want = FrameRegisters {
        rip: 0x1111,
        rsp: leaf + 8,
        ..from
    };
    // SAFETY: no function table holds address 0x10, so the step reads the word at `leaf`.
    assert_eq!(unsafe { unwind_step(from) }, want);

    // push rbp (ends at 1); mov rbp, rsp (4); then nops, and the unwind info at 32.
    let mut b = UnwindInfoBuilder::new();
    b.push_nonvol(1, wreg::RBP).set_fpreg(4, wreg::RBP, 0);
    let info = b.encode();
    #[repr(align(16))]
    struct Text([u8; 64]);
    let mut text = Box::new(Text([0x90; 64]));
    text.0[..4].copy_from_slice(&[0x55, 0x48, 0x89, 0xe5]);
    text.0[32..32 + info.len()].copy_from_slice(&info);
    let base = text.0.as_ptr() as usize;
    let entry = RuntimeFunction {
        begin: 0,
        end: 32,
        unwind_info: 32,
    };
    // SAFETY: the codes are those of the text, `text` outlives the registration, and no other table
    // covers memory of the Rust heap.
    let table = unsafe { FunctionTableRegistration::register(base..base + 64, Box::new([entry])) }
        .expect("the function table");
    for below in [0, 8, 64] {
        let from = FrameRegisters {
            rip: base + 8,
            rsp: frame - below,
            ..from
        };
        let want = FrameRegisters {
            rip: 0x3333,
            rsp: frame + 16,
            rbp: 0x2222,
            ..from
        };
        // SAFETY: the codes read the 2 words at `frame`.
        assert_eq!(unsafe { unwind_step(from) }, want, "{below}");
    }
    drop(table);
    assert_eq!(stack[4], 0x1111);
}

#[test]
fn win64_runtime_function_layout() {
    assert_eq!(std::mem::size_of::<RuntimeFunction>(), 12);
    assert_eq!(std::mem::align_of::<RuntimeFunction>(), 4);
}

#[test]
fn native_walk_sees_this_function() {
    #[inline(never)]
    fn inner() -> Vec<usize> {
        std::hint::black_box(super::native_return_addresses(64))
    }
    let ips = inner();
    assert!(
        ips.len() >= 3,
        "the walk found only {} frames: {ips:x?}",
        ips.len()
    );
    // A return address into this test function lies within a few KiB after its start.
    let me = native_walk_sees_this_function as fn() as usize;
    assert!(
        ips.iter().any(|&ip| ip > me && ip - me < 16 << 10),
        "no frame returns into the test function {me:#x}: {ips:x?}"
    );
}

#[test]
fn native_return_addresses_honors_max() {
    assert_eq!(super::native_return_addresses(0), []);
    assert_eq!(super::native_return_addresses(1).len(), 1);
    assert_eq!(super::native_return_addresses(2).len(), 2);
}

// ---------------------------------------------------------------------------------------------
// Registration mode self-test (unix).

/// The process's mode. Prints it for CI logs. `EP9_EXPECT_UNWIND_MODE=whole-section|per-fde`
/// makes the test fail on any other mode (the x86 libgcc and zig builds set it).
#[cfg(unix)]
#[test]
fn selected_registration_mode() {
    let mode = super::registration_mode().expect("a registration mode passes the self-test");
    eprintln!(
        "unwind registration mode: {mode} (dlsym guess: {})",
        super::dlsym_guess()
    );
    if let Ok(want) = std::env::var("EP9_EXPECT_UNWIND_MODE") {
        assert_eq!(mode.name(), want, "EP9_EXPECT_UNWIND_MODE");
    }
    // Apple libunwind (libSystem) takes one FDE per call.
    #[cfg(target_vendor = "apple")]
    assert_eq!(mode, super::RegistrationMode::PerFde);
    // The choice is made once.
    assert_eq!(super::registration_mode().unwrap(), mode);
}

/// Route A2-UNIT-SHARE O3 (M7-P5 A2-RW): the built-in probe copied into a page of unit text
/// (the form a jitless loader has, `choose_mode`) finds the process mode.
#[cfg(unix)]
#[test]
fn the_probe_in_unit_text_finds_the_process_mode() {
    let mode = super::choose_mode().unwrap();
    assert_eq!(super::registration_mode().unwrap(), mode);
    assert_eq!(super::mode::select_in_unit_text(), Ok(mode));
}

/// The built-in probe passes again with the chosen mode, and a registration uses that mode.
#[cfg(unix)]
#[test]
fn built_in_probe_and_register_use_the_mode() {
    let mode = super::registration_mode().unwrap();
    // SAFETY: `with_probe` maps the probe while the closure runs; the section describes it.
    let again = super::mode::with_probe(super::mode::probe_section, |p| unsafe {
        super::mode::select(p)
    })
    .unwrap();
    assert_eq!(again, Ok(mode));
    let r = super::mode::with_probe(super::mode::probe_section, |p| {
        // SAFETY: as above; the registration drops inside the closure, before the page.
        let reg = unsafe { super::EhFrameRegistration::register(p.section.clone()) }.unwrap();
        reg.mode()
    })
    .unwrap();
    assert_eq!(r, mode);
}

/// `self_test` on a caller's probe: the mode is chosen already, so it checks the probe in it.
#[cfg(unix)]
#[test]
fn self_test_checks_a_probe() {
    let mode = super::registration_mode().unwrap();
    let r = super::mode::with_probe(super::mode::probe_section, |p| {
        let probe = super::SelfTestProbe {
            entry: p.entry,
            code: p.code.clone(),
            section: p.section.clone(),
        };
        // SAFETY: the probe is mapped while the closure runs; the section describes it.
        unsafe { super::self_test(probe) }
    })
    .unwrap();
    assert_eq!(r.unwrap(), mode);
}

/// A section without the probe's FDE: both modes miss, and the error names both.
#[cfg(unix)]
#[test]
fn missing_fde_fails_both_modes() {
    use super::cfi::{CfiProgram, Cie, EhFrameBuilder};
    let no_probe_fde = |base: usize, _len: usize| {
        let mut b = EhFrameBuilder::new(&Cie::host());
        b.add_fde(base + super::mode::OTHER_OFF, 1, &CfiProgram::new());
        b.finish()
    };
    // SAFETY: the probe is mapped while the closure runs; the one FDE describes the `other`
    // function (a bare return: the CIE rules hold at its only instruction).
    let r = super::mode::with_probe(no_probe_fde, |p| unsafe { super::mode::select(p) }).unwrap();
    let e = r.expect_err("no mode can walk through a frame without an FDE");
    // libgcc reports the probe frame and stops there; Apple libunwind stops before it.
    let miss = |mode: &str| {
        e.contains(&format!("{mode}: the walk stops at the probe frame"))
            || e.contains(&format!("{mode}: no frame returns into the probe"))
    };
    assert!(
        miss("whole-section") && miss("per-fde") && e.contains("Native code cannot run"),
        "{e}"
    );
    // A failed check never sets the process mode (a test above may have set it already).
    assert!(super::registration_mode().is_ok());
}

/// The walk check on made-up walks.
#[cfg(unix)]
#[test]
fn walk_check_cases() {
    use super::mode::{MAX_FRAMES, check};
    let code = 0x1000..0x1028;
    let base = [0x50, 0x60, 0x7000, 0x8000, 0x9000];
    // callback frames, the probe return address, the return into `run`, then the caller's.
    let good = [0x10, 0x20, 0x1018, 0x7100, 0x8000, 0x9000];
    assert_eq!(check(&code, &base, Some(&good)), Ok(()));
    // A return address at the probe's end still counts (a call as the last instruction).
    let at_end = [0x10, 0x1028, 0x7100, 0x8000, 0x9000];
    assert_eq!(check(&code, &base, Some(&at_end)), Ok(()));
    let err = |w: &[usize]| check(&code, &base, Some(w)).unwrap_err();
    assert!(
        check(&code, &base, None)
            .unwrap_err()
            .contains("did not call")
    );
    assert!(err(&[0x10, 0x20, 0x7100]).contains("no frame returns into the probe"));
    // The probe start is not a return address into it.
    assert!(err(&[0x10, 0x1000, 0x7100, 0x8000]).contains("no frame returns"));
    assert!(err(&[0x10, 0x1018]).contains("stops at the probe frame"));
    assert!(err(&[0x10, 0x1018, 0x7100]).contains("stops at the probe frame"));
    assert!(err(&[0x10, 0x1018, 0x7100, 0x8888, 0x9000]).contains("does not reach"));
    // The tail must be a proper suffix: the baseline also has the frame into `run`.
    assert!(
        check(&code, &[0x8000, 0x9000], Some(&good))
            .unwrap_err()
            .contains("does not reach")
    );
    let long = vec![0x1018; MAX_FRAMES];
    assert!(err(&long).contains("did not end"));
}

/// Each mode on this host, printed for CI logs. The chosen mode passes, and every mode tried
/// before it misses.
#[cfg(unix)]
#[test]
fn each_mode_on_this_host() {
    use super::RegistrationMode;
    let chosen = super::registration_mode().unwrap();
    let results = super::mode::with_probe(super::mode::probe_section, |p| {
        RegistrationMode::ORDER.map(|m| {
            // SAFETY: the probe is mapped while the closure runs; the section describes it.
            (m, unsafe { super::mode::try_mode(p, m) })
        })
    })
    .unwrap();
    for (m, r) in &results {
        eprintln!(
            "unwind mode {m}: {}",
            r.as_ref().map_or_else(|e| e.as_str(), |()| "pass")
        );
    }
    let at = RegistrationMode::ORDER
        .iter()
        .position(|&m| m == chosen)
        .unwrap();
    assert!(results[at].1.is_ok(), "{results:?}");
    assert!(results[..at].iter().all(|(_, r)| r.is_err()), "{results:?}");
}

/// The name of [`mode_child_case`] for `--exact` (module path from the crate root).
#[cfg(unix)]
const MODE_CHILD_TEST: &str = "unwind::tests::mode_child_case";

/// Runs [`mode_child_case`] in a child process (this test binary again, the `time.rs` form)
/// with `EP9_PLATFORM_UNWIND_MODE_CHILD=<case>`: a new process, so no mode is chosen yet and
/// the process code range is free. A child that does not end before the deadline (a hang
/// guard, not a time bound) is killed and the test fails. Returns the child's stdout.
#[cfg(unix)]
fn run_mode_child(case: &str) -> String {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            MODE_CHILD_TEST,
            "--nocapture",
            "--test-threads=1",
        ])
        .env("EP9_PLATFORM_UNWIND_MODE_CHILD", case)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let read = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = r.read_to_string(&mut s);
            s
        })
    };
    let out = read(Box::new(child.stdout.take().unwrap()));
    let err = read(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child case {case}: no exit before the deadline; killed");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let (out, err) = (out.join().unwrap(), err.join().unwrap());
    assert!(
        status.success() && out.contains(&format!("CHILD-OK {case}")),
        "child case {case}: {status}\n{out}\n{err}"
    );
    out
}

/// The child side of [`run_mode_child`]; with no `EP9_PLATFORM_UNWIND_MODE_CHILD` it does
/// nothing. A probe that cannot run (no free page in the code range) gives no verdict, so no
/// entry keeps its error (M7-P5 fixer r5 item 1, Codex R3 finding 1).
///
/// - `full`: the code range has no free page. The first `registration_mode` (the first
///   [`super::EhFrameRegistration::register`]) and `choose_mode` fail; after the page is free
///   both pass with one mode.
/// - `race`: one free page. Thread A runs `choose_mode`, whose probe takes that page; this
///   thread calls `registration_mode` while the page is taken (it prints `OVERLAP` then).
///   Both get the mode.
#[cfg(unix)]
#[test]
fn mode_child_case() {
    use crate::va::{CodeRange, page_size};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};
    let Ok(case) = std::env::var("EP9_PLATFORM_UNWIND_MODE_CHILD") else {
        return;
    };
    let range = CodeRange::process().unwrap();
    match case.as_str() {
        "full" => {
            let fill = range.alloc(range.free_bytes()).unwrap();
            assert!(super::registration_mode().is_err(), "no free page");
            assert!(super::choose_mode().is_err(), "no free page");
            drop(fill);
            let mode = super::registration_mode();
            assert!(
                mode.is_ok(),
                "registration_mode after the page is free: {mode:?}"
            );
            assert_eq!(super::choose_mode().unwrap(), mode.unwrap());
        }
        "race" => {
            let fill = range.alloc(range.free_bytes() - page_size()).unwrap();
            let start = Arc::new(Barrier::new(2));
            let done = Arc::new(AtomicBool::new(false));
            let (s2, d2) = (start.clone(), done.clone());
            let a = std::thread::spawn(move || {
                s2.wait();
                let r = super::choose_mode().map_err(|e| e.to_string());
                d2.store(true, Ordering::Release);
                r
            });
            start.wait();
            let mut b = None;
            while !done.load(Ordering::Acquire) {
                if range.free_bytes() == 0 {
                    b = Some(super::registration_mode().map_err(|e| e.to_string()));
                    break;
                }
                std::hint::spin_loop();
            }
            let a = a.join().unwrap();
            drop(fill);
            if b.is_some() {
                println!("OVERLAP");
            }
            assert!(a.is_ok(), "choose_mode on thread A: {a:?}");
            if let Some(b) = b {
                assert_eq!(b, a, "registration_mode while A's probe runs");
            }
            let again = super::choose_mode();
            assert_eq!(again.map_err(|e| e.to_string()), a);
        }
        other => panic!("unknown child case {other}"),
    }
    println!("CHILD-OK {case}");
}

/// A first registration with no free page in the code range keeps no error: after the page
/// is free the mode is chosen (child case `full`).
#[cfg(unix)]
#[test]
fn a_full_range_at_the_first_registration_is_tried_again() {
    run_mode_child("full");
}

/// `choose_mode` on one thread and the first registration on another, with one free page:
/// the registration waits for the one probe run and gets its verdict (child case `race`, 20
/// processes; the test needs at least one run in which the calls overlap).
#[cfg(unix)]
#[test]
fn a_registration_during_the_mode_choice_gets_its_verdict() {
    let runs = 20;
    let overlaps = (0..runs)
        .filter(|_| run_mode_child("race").contains("OVERLAP"))
        .count();
    eprintln!("race: {overlaps} of {runs} runs overlap");
    assert!(overlaps > 0, "no run overlapped, so the race was not tried");
}
