//! What the Win64 unwinder needs from x86-64 text, on every host: the text of a function is the
//! same on every OS, but for 1 bit of the leave of form T. `t1_win_unwind.rs` of `ep9_tier` asks the
//! unwinder of Windows itself.
//!
//! | Test | Rule |
//! |---|---|
//! | `the_codes_are_the_record_of_the_entry` | the codes of form T: rbp is the frame register from the end of `mov rbp, rsp` on; those of form N: no frame register. Both name each push and the allocation, in text order |
//! | `each_pad_has_the_state_of_the_entry` | a pad P of form T is 1 jump that starts before the place of the first code of the entry, so it can have the codes of the entry; form N has none |
//! | `each_leave_is_an_epilogue` | each leave of form T is `add rsp, 8`, 4 pops and `jmp r11`; on Windows the jump has REX.W, and no other jump of the text has it |
//! | `no_return_address_looks_like_an_epilogue` | the unwinder reads the bytes at a return address before it reads the codes, so behind no table call is something that it takes for the end of a function; no table call is the last instruction, and none returns to a pad P |

mod common;

use std::ops::Range;

use common::{CORPUS, Jit, request, unit};
use ep9_baseline::ops::{STUB_RESUME, UnwindReg, UnwindRow};
use ep9_baseline::{Arch, CompileRequest, Control, DataReg, Translation, translate};
use ep9_masm::finalize_jit;

/// The x86-64 translation and the text of each function of the corpus.
fn each_text(control: Control, mut f: impl FnMut(&str, &Translation, &[u8])) {
    let mut n = 0;
    for src in CORPUS {
        for (i, function) in unit(src).functions.iter().enumerate() {
            let what = format!("function {i} of {:.60}", src.replace('\n', " "));
            let r = CompileRequest {
                control,
                ..request(function, Arch::X64, DataReg::Vector)
            };
            let t = translate(&r).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let text = finalize_jit(&t.desc, &Jit { at: 0x10_0000 })
                .expect("jit")
                .text;
            f(&what, &t, &text);
            n += 1;
        }
    }
    assert!(n > 100, "{n} functions");
}

/// The pads P of the text.
fn pads(t: &Translation) -> Vec<Range<usize>> {
    let row = |r: &UnwindRow| match *r {
        UnwindRow::Pad { at, end } => Some(at as usize..end as usize),
        _ => None,
    };
    t.unwind.iter().filter_map(row).collect()
}

/// The leaf routine ranges of the text.
fn leaves(t: &Translation) -> Vec<Range<usize>> {
    let row = |r: &UnwindRow| match *r {
        UnwindRow::Leaf { at, end } => Some(at as usize..end as usize),
        _ => None,
    };
    t.unwind.iter().filter_map(row).collect()
}

/// All ranges excluded from the enclosing function's primary/chained entries (pads and leaves).
fn excluded(t: &Translation) -> Vec<Range<usize>> {
    let mut out = pads(t);
    out.extend(leaves(t));
    out.sort_by_key(|r| r.start);
    out
}

/// endbr64 (form T); push rbp; mov rbp, rsp; push r13, r14, r15; sub rsp, 8.
const RECORD: [u8; 18] = [
    0xf3, 0x0f, 0x1e, 0xfa, 0x55, 0x48, 0x89, 0xe5, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x83,
    0xec, 0x08,
];

/// The start of a pad P: `endbr64`, and the opcode of `jmp qword ptr [rdi + disp32]`.
const PAD: [u8; 6] = [0xf3, 0x0f, 0x1e, 0xfa, 0xff, 0xa7];

#[test]
fn the_codes_are_the_record_of_the_entry() {
    use UnwindReg::*;
    // The entry pad of form T is `endbr64`; form N has none on x86-64.
    let codes = |pad: u32, frame: bool| -> Vec<UnwindRow> {
        let push = |at, reg| UnwindRow::Push { at: pad + at, reg };
        let base = UnwindRow::Frame {
            at: pad + 4,
            reg: Rbp,
            off: 0,
        };
        [push(1, Rbp)]
            .into_iter()
            .chain(frame.then_some(base))
            .chain([push(6, R13), push(8, R14), push(10, R15)])
            .chain([UnwindRow::Alloc {
                at: pad + 14,
                size: 8,
            }])
            .collect()
    };
    for (control, want) in [
        (Control::Nested, codes(0, false)),
        (Control::Threaded, codes(4, true)),
    ] {
        each_text(control, |what, t, text| {
            let got: Vec<UnwindRow> = t
                .unwind
                .iter()
                .filter(|r| {
                    matches!(
                        r,
                        UnwindRow::Push { .. } | UnwindRow::Alloc { .. } | UnwindRow::Frame { .. }
                    )
                })
                .copied()
                .collect();
            assert_eq!(got, want, "{what}");
            let from = if control == Control::Threaded { 0 } else { 4 };
            assert_eq!(text[..18 - from], RECORD[from..], "{what}");
        });
    }
}

#[test]
fn each_pad_has_the_state_of_the_entry() {
    each_text(Control::Nested, |what, t, _| {
        assert_eq!(pads(t), [], "{what}");
    });
    let mut most = 0;
    each_text(Control::Threaded, |what, t, text| {
        let pads = pads(t);
        let mut before = RECORD.len();
        for p in &pads {
            // The marker R is right before it.
            assert!(p.start > before, "{what}: {p:?}");
            assert_eq!(text[p.start - 1], STUB_RESUME, "{what}: {p:?}");
            // `endbr64`; `jmp [rdi + disp32]` to entry 27: at 0 and at 4 no code of the entry holds
            // yet, because the first one is at 5.
            assert_eq!(text[p.start..p.start + 6], PAD, "{what}: {p:?}");
            assert_eq!(p.len(), 10, "{what}: {p:?}");
            before = p.end;
        }
        assert!(before < text.len(), "{what}");
        // Each place behind the entry where the text starts again with the state of the entry is in a pad.
        let entries = t.unwind.iter().filter_map(|r| match *r {
            UnwindRow::Cfa {
                at,
                reg: UnwindReg::Rsp,
                off: 8,
            } if t.unwind.contains(&UnwindRow::Restored {
                at,
                reg: UnwindReg::R15,
            }) =>
            {
                Some(at as usize)
            }
            _ => None,
        });
        let starts: Vec<usize> = pads.iter().map(|p| p.start).collect();
        assert_eq!(entries.collect::<Vec<_>>(), starts, "{what}");
        most = most.max(pads.len());
    });
    assert!(most > 2, "{most} pads in 1 text");
}

/// `add rsp, 8`, the pops of r15, r14, r13 and rbp, and the jump to r11.
const LEAVE: [u8; 14] = [
    0x48,
    0x83,
    0xc4,
    0x08,
    0x41,
    0x5f,
    0x41,
    0x5e,
    0x41,
    0x5d,
    0x5d,
    if cfg!(windows) { 0x49 } else { 0x41 },
    0xff,
    0xe3,
];

#[test]
fn each_leave_is_an_epilogue() {
    each_text(Control::Threaded, |what, t, text| {
        let pads = pads(t);
        let excl = excluded(t);
        let ends: Vec<usize> = t
            .unwind
            .iter()
            .filter_map(|r| match *r {
                UnwindRow::RestoreState { at } => Some(at as usize),
                _ => None,
            })
            .collect();
        assert!(!ends.is_empty(), "{what}");
        let ends = ends
            .into_iter()
            .filter(|e| !pads.iter().any(|p| p.end == *e));
        let ends: Vec<usize> = ends.collect();
        for &end in &ends {
            assert_eq!(text[end - LEAVE.len()..end], LEAVE, "{what}: {end}");
            // Each place of it, but on Linux and macOS, where the jump is no end of a function.
            for from in [0, 4, 6, 8, 10, 11] {
                let at = end - LEAVE.len() + from;
                assert_eq!(ends_here(text, &excl, at), cfg!(windows), "{what}: {at}");
            }
        }
        // No other wide jump: it would say that the record is gone.
        let wide = |w: &[u8]| w[0] & 0xf8 == 0x48 && w[1] == 0xff && w[2] & 0x38 == 0x20;
        let jumps = (0..text.len() - 2).filter(|&i| wide(&text[i..]));
        let want: Vec<usize> = ends
            .iter()
            .map(|e| e - 3)
            .filter(|_| cfg!(windows))
            .collect();
        assert_eq!(jumps.collect::<Vec<_>>(), want, "{what}");
    });
}

#[test]
fn no_return_address_looks_like_an_epilogue() {
    for control in [Control::Nested, Control::Threaded] {
        let mut calls = 0;
        each_text(control, |what, t, text| {
            let excl = excluded(t);
            for c in &t.calls {
                let ret = c.ret as usize;
                // `call r11`, or the call of entry 26: `call qword ptr [r15 + disp32]`.
                assert!(
                    text[ret - 3..ret] == [0x41, 0xff, 0xd3]
                        || text[ret - 7..ret - 4] == [0x41, 0xff, 0x97],
                    "{what}: a call"
                );
                assert!(ret < text.len(), "{what}: a call at the end of the text");
                assert!(!ends_here(text, &excl, ret), "{what} {control:?}: {ret}");
                assert!(!excl.iter().any(|p| p.contains(&ret)), "{what}: {ret}");
                calls += 1;
            }
        });
        assert!(calls > 1000, "{calls}");
    }
}

#[test]
fn each_shared_routine_range_is_a_leaf_row() {
    for control in [Control::Nested, Control::Threaded] {
        let mut with_leaf = 0;
        let prolog = if control == Control::Threaded { 18 } else { 14 };
        each_text(control, |what, t, text| {
            let start = t.share.routines[0] as usize;
            let end = t.share.generator_routines[1] as usize;
            assert_eq!(t.share.routines[1], t.share.generator_routines[0], "{what}");
            let ls = leaves(t);
            if start == end {
                assert!(ls.is_empty(), "{what}: {ls:?}");
                return;
            }
            assert_eq!(ls.len(), 1, "{what}: {ls:?}");
            assert_eq!(ls[0], start..end, "{what}");
            assert!(start >= prolog && end <= text.len(), "{what}: {ls:?}");
            assert!(
                pads(t).iter().all(|p| p.end <= start || p.start >= end),
                "{what}: pad overlaps leaf"
            );
            assert!(
                !t.calls
                    .iter()
                    .any(|c| (start..end).contains(&(c.ret as usize))),
                "{what}: table call inside leaf"
            );
            assert_eq!(text[end - 1], 0xc3, "{what}: leaf ends in ret");
            with_leaf += 1;
        });
        assert!(with_leaf > 5, "{control:?}: {with_leaf}");
    }
}

/// The epilogue test of the Win64 unwinder (`RtlVirtualUnwind`, unwind info of version 1) for a
/// function that is all of `text` but `pads`, which are functions of their own for it: an optional
/// `add rsp`, any number of pops, then a return, a relative jump out of the function or to its start,
/// `jmp [rip + d]`, or an indirect jump with REX.W. The `lea rsp` form is left out: no text has it.
fn ends_here(text: &[u8], pads: &[Range<usize>], at: usize) -> bool {
    let b = |i: usize| text.get(i).copied().unwrap_or(0);
    let mut i = at;
    match [b(i), b(i + 1), b(i + 2)] {
        [0x48, 0x83, 0xc4] => i += 4,
        [0x48, 0x81, 0xc4] => i += 7,
        _ => {}
    }
    loop {
        if b(i) & 0xf8 == 0x58 {
            i += 1;
        } else if b(i) & 0xf0 == 0x40 && b(i + 1) & 0xf8 == 0x58 {
            i += 2;
        } else {
            break;
        }
    }
    if b(i) == 0xf2 {
        i += 1;
    }
    let out = |target: i64| {
        !usize::try_from(target)
            .is_ok_and(|t| t != 0 && t < text.len() && !pads.iter().any(|p| p.contains(&t)))
    };
    match b(i) {
        0xc3 | 0xc2 => true,
        0xf3 => b(i + 1) == 0xc3,
        0xeb => out(i as i64 + 2 + i64::from(b(i + 1) as i8)),
        0xe9 => {
            let d = i32::from_le_bytes([b(i + 1), b(i + 2), b(i + 3), b(i + 4)]);
            out(i as i64 + 5 + i64::from(d))
        }
        0xff => b(i + 1) == 0x25,
        rex => rex & 0xf8 == 0x48 && b(i + 1) == 0xff && b(i + 2) & 0x38 == 0x20,
    }
}

/// [`ends_here`] finds each end, and not the jumps inside a function.
#[test]
fn the_epilogue_test_finds_each_form() {
    let text = |code: &[u8]| {
        let mut t = vec![0x90; 16];
        t.extend_from_slice(code);
        t.extend_from_slice(&[0x90; 16]);
        ends_here(&t, &[], 16)
    };
    for end in [
        &[0xc3][..],
        &[0x48, 0x83, 0xc4, 0x20, 0x41, 0x5f, 0x5d, 0xc3],
        &[0x48, 0x81, 0xc4, 0, 1, 0, 0, 0xc3],
        &[0xf3, 0xc3],
        &[0xf2, 0xc3],
        &[0xe9, 0, 1, 0, 0],
        &[0xeb, 0xee],
        &[0xff, 0x25, 0, 0, 0, 0],
        &[0x5d, 0x49, 0xff, 0xe3],
        &[0x48, 0xff, 0x24, 0xc7],
    ] {
        assert!(text(end), "{end:x?}");
    }
    for body in [
        &[0x90][..],
        &[0xe9, 2, 0, 0, 0],
        &[0xeb, 0xf0],
        &[0x41, 0xff, 0xe3],
        &[0xff, 0xe0],
        &[0x5d, 0x41, 0xff, 0xe3],
        &[0x49, 0xff, 0xd3],
    ] {
        assert!(!text(body), "{body:x?}");
    }
    // A jump into a pad is one out of the function.
    let mut t = [0x90; 40];
    t[8..10].copy_from_slice(&[0xeb, 10]);
    assert!(!ends_here(&t, &[], 8));
    assert!(ends_here(&t, &[Range { start: 20, end: 38 }], 8));
}
