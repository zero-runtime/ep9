//! The direct call and return between 2 form T texts (T1 S6 head 3): the pads that the text of
//! another function jumps to are at the same distance in every function.
//!
//! ```text
//! entry:  pad, record, stack check            from T0 (the stub 0xFD)
//! DE:     pad, data register, body            entry + direct_entry_off(limit)
//!
//! R:      marker 0xFB                         the return pc of a call
//! P:      pad, record                         from T0 (the stub 0xFB)
//! DP:     pad, data register, next            R + resume_direct_off(), from a return exit
//! ```
//!
//! The call site of a `Call*` opcode: entry 23 with the site word, the arguments and R in the
//! new frame, the jump to DE (`the_direct_call`).

mod common;

use common::{CORPUS, Unit, layout, request, unit};
use ep9_baseline::ops::{Arg, Base, Cc, OpResult, Ops, R};
use ep9_baseline::{Arch, CompileRequest, Control, DataReg, Translation, translate};
use ep9_bytecode::{Instructions, Opcode};
use ep9_masm::finalize_unit;
use ep9_unit::sites::SiteTable;

/// The landing pad of an indirect jump: `bti jc` or `endbr64`.
fn pad(arch: Arch) -> [u8; 4] {
    match arch {
        Arch::A64 => 0xd503_24dfu32.to_le_bytes(),
        Arch::X64 => [0xf3, 0x0f, 0x1e, 0xfa],
    }
}

/// Calls `each` with the bytecode, the form T translation and the text of every function of the
/// corpus.
fn each_text(arch: Arch, mut each: impl FnMut(&str, &[u8], &Translation, &[u8])) {
    let mut n = 0;
    for (i, src) in CORPUS.iter().enumerate() {
        let u = unit(src);
        for (k, f) in u.functions.iter().enumerate() {
            for data in [DataReg::Vector, DataReg::UnitRw { slot: 3 }] {
                let what = format!("{arch:?} corpus {i} function {k} {data:?}");
                let r = CompileRequest {
                    control: Control::Threaded,
                    ..request(f, arch, data)
                };
                let t = translate(&r).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let code =
                    finalize_unit(&t.desc, &Unit).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                each(&what, &f.bytecode, &t, code.text());
                n += 1;
            }
        }
    }
    assert!(n > 60, "{n} texts");
}

/// The direct entry DE of every function is the pad at `direct_entry_off`.
#[test]
fn the_direct_entry_is_at_one_distance() {
    for arch in [Arch::A64, Arch::X64] {
        let k = ep9_baseline::ops::new(arch).direct_entry_off(layout().cx_native_limit) as usize;
        each_text(arch, |what, _, _, text| {
            assert_eq!(text[..4], pad(arch), "{what}: the entry");
            assert_eq!(text[k..k + 4], pad(arch), "{what}: DE at {k}");
        });
    }
}

/// 1 if a site of `t` can push the frame of an accessor: the function has 1 shared way back for all
/// of them (`templates/tail.rs`).
fn push_tail(t: &Translation) -> usize {
    let entry = layout().rt.access_push;
    usize::from(t.calls.iter().any(|c| c.entry == entry))
}

/// Every resume marker R of every function has the pad P after it and the direct pad DP at
/// `resume_direct_off`, and a function has 1 marker for each call site of form T, and 1 for its
/// accessors ([`push_tail`]).
#[test]
fn the_direct_pad_is_at_one_distance() {
    for arch in [Arch::A64, Arch::X64] {
        let c = ep9_baseline::ops::new(arch).resume_direct_off() as usize;
        let marker: &[u8] = match arch {
            Arch::A64 => &[0xfb, 0, 0, 0],
            Arch::X64 => &[0xfb],
        };
        let r = [marker, &pad(arch)].concat();
        let call_push = layout().rt.call_push;
        let mut sites = 0;
        each_text(arch, |what, _, t, text| {
            let at: Vec<usize> = (0..text.len() - r.len())
                .filter(|&i| text[i..].starts_with(&r))
                .collect();
            let calls = t.calls.iter().filter(|c| c.entry == call_push).count();
            assert_eq!(at.len(), calls + push_tail(t), "{what}: the markers");
            for i in at {
                assert_eq!(text[i + c..i + c + 4], pad(arch), "{what}: DP of R at {i}");
            }
            sites += calls;
        });
        assert!(sites > 40, "{arch:?}: {sites} call sites");
    }
}

/// The text of the ops of `emit`.
fn text_of(arch: Arch, emit: impl FnOnce(&mut dyn Ops) -> OpResult) -> Vec<u8> {
    let mut o = ep9_baseline::ops::new(arch);
    emit(&mut *o).expect("the ops");
    let desc = o.into_asm().finish().expect("finish");
    finalize_unit(&desc, &Unit)
        .expect("finalize")
        .text()
        .to_vec()
}

/// The text of a jump to `r + disp`.
fn jump_at(arch: Arch, r: R, disp: u32) -> Vec<u8> {
    text_of(arch, |o| o.jmp_at(r, disp))
}

/// The number of places of `what` in `text`.
fn places(text: &[u8], what: &[u8]) -> usize {
    text.windows(what.len()).filter(|w| *w == what).count()
}

/// Each call site has 1 jump to the direct entry of a callee that `call_push` pushed, and 1 to
/// that of a callee that `call_frame` or `construct_frame` pushed. The shared way of the accessors has 1 as the first one.
#[test]
fn a_pushed_callee_is_entered_directly() {
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(layout().cx_native_limit);
        let rt = layout().rt;
        // A site with a direct way has 1 call of its entry.
        let direct = [rt.call_frame, rt.construct_frame];
        for (entries, at) in [(&[rt.call_push][..], R::T0), (&direct[..], R::Acc)] {
            let jump = jump_at(arch, at, de);
            let mut sites = 0;
            each_text(arch, |what, _, t, text| {
                let calls = t.calls.iter().filter(|c| entries.contains(&c.entry));
                let calls = calls.count();
                let shared = if entries == [rt.call_push] {
                    push_tail(t)
                } else {
                    0
                };
                assert_eq!(
                    places(text, &jump),
                    calls + shared,
                    "{what}: the jumps to DE"
                );
                sites += calls;
            });
            assert!(sites > 40, "{arch:?} {entries:?}: {sites} call sites");
        }
    }
}

/// Each function has 1 return exit, and a `Return` at the end of the function runs into it with
/// no jump. It is the text of this list of ops, with 2 jumps to a direct pad: from the return pc
/// of the frame, and from that of a construct stub frame.
#[test]
fn the_return_exit() {
    let l = layout();
    let (ret, caller) = (i64::from(l.fp_return_pc), i64::from(l.fp_caller_fp));
    for (arch, calls) in [
        (Arch::A64, false),
        (Arch::A64, true),
        (Arch::X64, false),
        (Arch::X64, true),
    ] {
        let mut o = ep9_baseline::ops::new(arch);
        let dp = o.resume_direct_off();
        let [other, take, object, exit] = [(); 4].map(|()| o.asm().new_label());
        let mut emit = || -> ep9_baseline::ops::OpResult {
            for (frame, miss) in [(Base::Fp, other), (Base::R(R::T1), exit)] {
                o.ld(R::T0, frame, ret)?;
                o.untag_native(R::T0, l.native_word_offset)?;
                o.ld(R::T1, frame, caller)?;
                o.untag_native(R::T1, l.native_word_offset)?;
                o.is_kind(R::T0, 0, 0xfb, miss)?;
                o.set_fp(R::T1)?;
                o.jmp_at(R::T0, dp)?;
                if miss == other {
                    // The result of a construct: an object, else the receiver of the stub
                    // frame T1; the hole goes to T0 with the state as it is.
                    o.bind(other)?;
                    o.is_kind(R::T0, 0, 0xfe, exit)?;
                    o.is_cell(R::Acc, l.values.not_cell_mask, take)?;
                    o.kind_outside(
                        R::Acc,
                        l.heap.kind_off,
                        l.heap.kind_object,
                        l.heap.kind_object_last,
                        take,
                    )?;
                    o.jmp(object)?;
                    o.bind(take)?;
                    o.ld(R::T2, Base::R(R::T1), i64::from(l.fp_receiver))?;
                    o.cmp_imm(R::T2, l.values.hole)?;
                    o.jcc(Cc::Eq, exit)?;
                    o.mov(R::Acc, R::T2)?;
                    o.bind(object)?;
                }
            }
            if calls {
                // The leave to a callee in T0, when the function has a direct call.
                o.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
                o.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
                o.mov_imm(R::Acc, l.values.undefined)?;
            }
            o.bind(exit)?;
            o.pad_jc() // the shared exit comes here
        };
        emit().expect("the ops");
        let desc = o.into_asm().finish().expect("finish");
        let code = finalize_unit(&desc, &Unit).expect("finalize");
        let exit = &code.text()[..code.text().len() - 4];
        let jump = jump_at(arch, R::T0, dp);
        let mut returns = 0;
        each_text(arch, |what, bytecode, t, text| {
            let direct = [l.rt.call_frame, l.rt.construct_frame];
            if t.calls.iter().any(|c| direct.contains(&c.entry)) != calls {
                return;
            }
            let at = place(text, exit, what);
            let last = Instructions::new(bytecode)
                .last()
                .expect("an instruction")
                .expect("decodes");
            if last.opcode == Opcode::Return {
                let sites = SiteTable::parse(&t.sites).expect("sites");
                let pc = sites.pc_of(last.offset).expect("a site") as usize;
                assert_eq!(pc, at, "{what}: the last Return is the exit");
                returns += 1;
            }
            assert_eq!(places(text, &jump), 2, "{what}: the jumps to DP");
        });
        assert!(
            returns > 10,
            "{arch:?} {calls}: {returns} functions end with a Return"
        );
    }
}

/// A call: the opcode, its register operands and count, the register count of the caller, and
/// the frame slots of the callee, the receiver and the arguments (FRAME 2: parameter register
/// `-2 - i` is the slot `-10 - i`, the receiver register -1 the slot -9).
type Call = (
    Opcode,
    &'static [i32],
    u32,
    i64,
    Option<i64>,
    &'static [i64],
);

const CALLS: &[Call] = &[
    (Opcode::CallUndefinedReceiver0, &[4], 9, 4, None, &[]),
    (Opcode::CallUndefinedReceiver1, &[0, 7], 9, 0, None, &[7]),
    (
        Opcode::CallUndefinedReceiver2,
        &[-2, 7, -3],
        9,
        -10,
        None,
        &[7, -11],
    ),
    (
        Opcode::CallUndefinedReceiver,
        &[4, 5, 3],
        300,
        4,
        None,
        &[5, 6, 7],
    ),
    (Opcode::CallUndefinedReceiver, &[4, 0, 0], 9, 4, None, &[]),
    (Opcode::CallProperty0, &[4, 0], 9, 4, Some(0), &[]),
    (Opcode::CallProperty1, &[4, -1, 6], 9, 4, Some(-9), &[6]),
    (
        Opcode::CallProperty2,
        &[4, -2, 6, 5],
        9,
        4,
        Some(-10),
        &[6, 5],
    ),
    (Opcode::CallProperty, &[4, 5, 4], 9, 4, Some(5), &[6, 7, 8]),
    (Opcode::CallAnyReceiver, &[4, 5, 1], 9, 4, Some(5), &[]),
    // The last values that the fields of the word hold.
    (
        Opcode::CallProperty1,
        &[-32760, 32766, 32767],
        65535,
        -32768,
        Some(32766),
        &[32767],
    ),
    (
        Opcode::CallProperty0,
        &[32767, -32760],
        9,
        32767,
        Some(-32768),
        &[],
    ),
];

/// Calls with no room in the site word, or with no receiver in the list.
const SLOW_CALLS: &[(Opcode, &[i32], u32)] = &[
    (Opcode::CallProperty, &[4, 5, 0], 9),
    (Opcode::CallAnyReceiver, &[4, 5, 0], 9),
    (Opcode::CallProperty0, &[32768, 5], 9),
    (Opcode::CallProperty0, &[-32761, 5], 9),
    (Opcode::CallProperty0, &[4, 32767], 9),
    (Opcode::CallProperty0, &[4, -32762], 9),
    (Opcode::CallUndefinedReceiver, &[4, 5, 256], 9),
    (Opcode::CallUndefinedReceiver0, &[4], 65536),
];

/// The form T translation and text of `op` with `operands` and slot 0 (an `ExtraWide`
/// instruction at offset 0), then a `Return`.
fn call_text(
    arch: Arch,
    op: Opcode,
    operands: &[i32],
    register_count: u32,
) -> (Translation, Vec<u8>) {
    let u = unit("function f(a) { return a; }");
    let mut bytecode = vec![Opcode::ExtraWide as u8, op as u8];
    // (A `Construct` names its slot itself.)
    let slot: &[i32] = if op == Opcode::Construct { &[] } else { &[0] };
    for v in operands.iter().chain(slot) {
        bytecode.extend(v.to_le_bytes());
    }
    bytecode.push(Opcode::Return as u8);
    let r = CompileRequest {
        control: Control::Threaded,
        bytecode: &bytecode,
        register_count,
        ..request(&u.functions[1], arch, DataReg::Vector)
    };
    let t = translate(&r).unwrap_or_else(|e| panic!("{arch:?} {op:?} {operands:?}: {e:?}"));
    let code = finalize_unit(&t.desc, &Unit).expect("finalize");
    (t, code.text().to_vec())
}

/// The place of `what` in `text`, which holds it 1 time.
fn place(text: &[u8], what: &[u8], name: &str) -> usize {
    assert_eq!(places(text, what), 1, "{name}");
    text.windows(what.len()).position(|w| w == what).unwrap()
}

/// The call site of each `Call*` opcode: entry 23 gets the site word, the text stores the
/// arguments at the parameter registers of the new frame and the resume marker R at its return
/// pc, then jumps to the direct entry of the callee, or for a callee in T0 (the result 1) to the
/// leave. A call that the word has no room for has only the entry 22.
#[test]
fn the_direct_call() {
    let l = layout();
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(l.cx_native_limit);
        for &(op, operands, registers, callee, receiver, args) in CALLS {
            let what = format!("{arch:?} {op:?} {operands:?}");
            let (t, text) = call_text(arch, op, operands, registers);
            // The instruction is at offset 0, as the overflow block and its throw.
            let calls: Vec<_> = t.calls.iter().map(|c| (c.off, c.entry)).collect();
            let want = [l.rt.call_frame, l.rt.stack_overflow, l.rt.unwind];
            let want = [&want[..], &[l.rt.call_push]].concat();
            let want: Vec<_> = want.into_iter().map(|e| (0, e)).collect();
            assert_eq!(calls, want, "{what}");
            let receiver = receiver.map_or(0, |r| (r + 1) as u16);
            let word = u64::from(callee as u16)
                | u64::from(receiver) << 16
                | (args.len() as u64) << 32
                | u64::from(registers) << 40;
            let call = text_of(arch, |o| {
                o.call_rt(l.rt.call_frame, 0, Arg::Imm(word)).map(|_| ())
            });
            let copies = text_of(arch, |o| {
                o.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
                for (i, &a) in (0..).zip(args) {
                    o.ld(R::T0, Base::Fp, 8 * a)?;
                    o.st(R::T0, Base::R(R::T1), -80 - 8 * i)?;
                }
                Ok(())
            });
            let jump = text_of(arch, |o| {
                o.untag_native(R::T0, l.native_word_offset)?;
                o.st(R::T0, Base::R(R::T1), i64::from(l.fp_return_pc))?;
                o.cmp_imm(R::Acc, 1)
            });
            let enter = text_of(arch, |o| {
                o.set_fp(R::T1)?;
                o.jmp_at(R::Acc, de)
            });
            // The bytes between the pieces: the branch of a result 0, the address of R, and the
            // branch to the leave for a callee in T0.
            let (slow, adr, to_t0) = match arch {
                Arch::A64 => (4, 4, 4),
                Arch::X64 => (9, 7, 6),
            };
            let copies_at = place(&text, &call, &what) + call.len() + slow;
            let jump_at = copies_at + copies.len() + adr;
            let enter_at = jump_at + jump.len() + to_t0;
            let enter_len = enter.len();
            for (at, piece) in [(copies_at, copies), (jump_at, jump), (enter_at, enter)] {
                assert!(text[at..].starts_with(&piece), "{what}: the piece at {at}");
            }
            let w = u32::from_le_bytes(text[jump_at - 4..jump_at].try_into().unwrap());
            let r = match arch {
                // adr x9, r
                Arch::A64 => {
                    assert_eq!(w & 0x9f00_001f, 0x1000_0009, "{what}: adr");
                    let disp = (w >> 5 & 0x7_ffff) << 2 | w >> 29 & 3;
                    jump_at - 4 + disp as usize
                }
                // lea r10, [rip + disp32]
                Arch::X64 => jump_at + w as usize,
            };
            let marker = text_of(arch, |o| {
                o.marker()?;
                o.pad_jc()
            });
            assert_eq!(r, place(&text, &marker, &what), "{what}: R is the marker");
            assert_eq!(r, enter_at + enter_len, "{what}: R is after the jump");
        }
        for &(op, operands, registers) in SLOW_CALLS {
            let what = format!("{arch:?} {op:?} {operands:?} {registers}");
            let (t, _) = call_text(arch, op, operands, registers);
            let count = |entry| t.calls.iter().filter(|c| c.entry == entry).count();
            assert_eq!(
                (count(l.rt.call_frame), count(l.rt.call_push)),
                (0, 1),
                "{what}"
            );
        }
    }
}

/// The site of `Construct`: new.target goes to `Cx.out_acc`, entry 25 gets the site word with the
/// Call slot in the field of the receiver, the arguments go to the new frame, and the resume marker R
/// is the return pc of the **stub frame**, right above the registers of the caller. The rest is that
/// of a call. A site that the word has no room for has only the entry 22.
#[test]
fn the_direct_construct() {
    let l = layout();
    // (the constructor, the list, its count, the Call slot), the registers of the caller
    let sites: &[([i32; 4], u32)] = &[
        ([4, 5, 0, 3], 9),
        ([0, 5, 2, 65535], 9),
        ([-2, 1, 3, 0], 300),
        ([32767, 0, 1, 7], 65535),
    ];
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(l.cx_native_limit);
        for &(operands, registers) in sites {
            let what = format!("{arch:?} {operands:?} {registers}");
            let (t, text) = call_text(arch, Opcode::Construct, &operands, registers);
            let calls: Vec<_> = t.calls.iter().map(|c| (c.off, c.entry)).collect();
            let want = [
                l.rt.construct_frame,
                l.rt.stack_overflow,
                l.rt.unwind,
                l.rt.call_push,
            ];
            assert_eq!(calls, want.map(|e| (0, e)), "{what}");
            let [callee, first, argc, slot] = operands;
            let callee = if callee < 0 { callee - 8 } else { callee };
            let word = u64::from(callee as i16 as u16)
                | u64::from(slot as u16) << 16
                | (argc as u64) << 32
                | u64::from(registers) << 40;
            let call = text_of(arch, |o| {
                o.st(R::Acc, Base::Cx, i64::from(l.cx_out_acc))?;
                o.call_rt(l.rt.construct_frame, 0, Arg::Imm(word))
                    .map(|_| ())
            });
            let copies = text_of(arch, |o| {
                o.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
                for i in 0..i64::from(argc) {
                    o.ld(R::T0, Base::Fp, 8 * (i64::from(first) + i))?;
                    o.st(R::T0, Base::R(R::T1), -80 - 8 * i)?;
                }
                Ok(())
            });
            // The stub frame has a receiver and the 8 header words below its fp.
            let stub = 8 * (i64::from(registers) + 9);
            let ret = text_of(arch, |o| {
                o.untag_native(R::T0, l.native_word_offset)?;
                o.st(R::T0, Base::Fp, stub + i64::from(l.fp_return_pc))?;
                o.cmp_imm(R::Acc, 1)
            });
            let enter = text_of(arch, |o| {
                o.set_fp(R::T1)?;
                o.jmp_at(R::Acc, de)?;
                o.marker()?;
                o.pad_jc()
            });
            let (slow, adr, to_t0) = match arch {
                Arch::A64 => (4, 4, 4),
                Arch::X64 => (9, 7, 6),
            };
            let copies_at = place(&text, &call, &what) + call.len() + slow;
            let ret_at = copies_at + copies.len() + adr;
            let enter_at = ret_at + ret.len() + to_t0;
            for (at, piece) in [(copies_at, copies), (ret_at, ret), (enter_at, enter)] {
                assert!(text[at..].starts_with(&piece), "{what}: the piece at {at}");
            }
        }
        // No room: the register, the count (also one that no list can have), the slot, the registers.
        for (operands, registers) in [
            ([32768, 5, 0, 3], 9),
            ([4, 5, 256, 3], 9),
            ([4, 0, 1 << 24, 3], 9),
            ([4, 0, -1, 3], 9),
            ([4, 5, 0, 65536], 9),
            ([4, 5, 0, 3], 65536),
        ] {
            let (t, _) = call_text(arch, Opcode::Construct, &operands, registers);
            let count = |entry| t.calls.iter().filter(|c| c.entry == entry).count();
            assert_eq!(
                (count(l.rt.construct_frame), count(l.rt.call_push)),
                (0, 1),
                "{arch:?} {operands:?} {registers}"
            );
        }
    }
}

/// Oversized register-list calls (including the verifier's 2^24 local bound and u32::MAX in
/// ExtraWide) must fall back to entry 22 before collecting the list, avoiding multi-GiB
/// allocations proportional to the list length.
#[test]
fn oversized_register_list_falls_back_to_entry_22() {
    let l = layout();
    // `-1i32` encodes `u32::MAX` (4,294,967,295) as an ExtraWide `UImm` list count: collecting
    // it into a `Vec<i64>` would request ~34 GiB and fail/abort immediately.
    let cases = [
        (Opcode::CallUndefinedReceiver, &[4, 0, 1 << 24][..], 9),
        (Opcode::CallUndefinedReceiver, &[4, 0, -1][..], 9),
        (Opcode::CallUndefinedReceiver, &[4, 0, -1][..], 65536),
        (Opcode::CallProperty, &[4, 0, 1 << 24][..], 9),
        (Opcode::CallProperty, &[4, 0, -1][..], 9),
        (Opcode::CallAnyReceiver, &[4, 0, 1 << 24][..], 9),
        (Opcode::CallAnyReceiver, &[4, 0, -1][..], 65536),
    ];
    for arch in [Arch::A64, Arch::X64] {
        for &(op, operands, registers) in &cases {
            let what = format!("{arch:?} {op:?} {operands:?} {registers}");
            let (t, _) = call_text(arch, op, operands, registers);
            let count = |entry| t.calls.iter().filter(|c| c.entry == entry).count();
            assert_eq!(
                (count(l.rt.call_frame), count(l.rt.call_push)),
                (0, 1),
                "{what}"
            );
        }
    }
}

/// The stub bytes that the text compares with are those of `ep9_vm`.
#[test]
fn the_stub_bytes() {
    use ep9_baseline::ops::{STUB_CONSTRUCT, STUB_ENTER, STUB_RESUME};
    use ep9_vm::layout::{STUB_CONSTRUCT_RETURN, STUB_ENTER_NATIVE, STUB_RESUME_NATIVE};
    assert_eq!(
        [STUB_RESUME, STUB_ENTER, STUB_CONSTRUCT],
        [STUB_RESUME_NATIVE, STUB_ENTER_NATIVE, STUB_CONSTRUCT_RETURN]
    );
}

/// `leave_or_enter` (after `call_push` gives 0) checks `fi.slot.form() == FORM_THREADED` through
/// `R::T2` before setting `fp` or jumping to `entry + DE`, and both the stub check and the form
/// check branch to the same epilogue (so non-threaded 0xFD callees leave with `T0`/`T1`/`Acc`
/// intact).
#[test]
fn leave_or_enter_checks_slot_form() {
    let l = layout();
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(l.cx_native_limit);
        let (_, text) = call_text(arch, Opcode::CallUndefinedReceiver0, &[4], 9);
        let branch_len = match arch {
            Arch::A64 => 4,
            Arch::X64 => 6,
        };
        // Strip the trailing conditional branch from `is_kind` so we match the fixed prefix and
        // decode the actual target of both branches in `text`.
        let form_check = text_of(arch, |o| {
            let miss = o.asm().new_label();
            o.ld(R::T2, Base::R(R::T1), i64::from(l.fp_function_info))?;
            o.untag_native(R::T2, l.native_word_offset)?;
            o.is_kind(R::T2, l.fi_slot_form, l.slot_form_threaded, miss)?;
            o.bind(miss)?;
            o.pad_jc()
        });
        let form_prefix = &form_check[..form_check.len() - branch_len - 4];
        let stub_check = text_of(arch, |o| {
            let miss = o.asm().new_label();
            o.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
            o.ld(R::T1, Base::Cx, i64::from(l.cx_out_fp))?;
            o.is_kind(R::T0, 0, ep9_baseline::ops::STUB_ENTER, miss)?;
            o.bind(miss)?;
            o.pad_jc()
        });
        let stub_prefix = &stub_check[..stub_check.len() - branch_len - 4];
        let enter = text_of(arch, |o| {
            o.set_fp(R::T1)?;
            o.ld(R::T0, Base::R(R::T2), i64::from(l.fi_slot_entry))?;
            o.jmp_at(R::T0, de)
        });
        let form_at = place(&text, form_prefix, &format!("{arch:?}: form check"));
        let stub_br = form_at - branch_len;
        let stub_at = stub_br - stub_prefix.len();
        assert!(
            text[stub_at..stub_br] == *stub_prefix,
            "{arch:?}: stub check precedes form check"
        );
        let form_br = form_at + form_prefix.len();
        let enter_at = form_br + branch_len;
        assert!(
            text[enter_at..].starts_with(&enter),
            "{arch:?}: set_fp + entry load + jmp_at follow form check"
        );
        // Decode both conditional branches and assert they land on the exact same epilogue pad.
        let target = |br_at: usize| -> usize {
            match arch {
                Arch::A64 => {
                    let w = u32::from_le_bytes(text[br_at..br_at + 4].try_into().unwrap());
                    // b.ne imm19
                    assert_eq!(w & 0xff00_001f, 0x5400_0001, "b.ne at {br_at}");
                    let imm19 = (((w >> 5) & 0x7_ffff) as i32) << 13 >> 11;
                    br_at.checked_add_signed(imm19 as isize).unwrap()
                }
                Arch::X64 => {
                    // 0f 85 rel32 (jne)
                    assert_eq!(&text[br_at..br_at + 2], &[0x0f, 0x85], "jne at {br_at}");
                    let rel = i32::from_le_bytes(text[br_at + 2..br_at + 6].try_into().unwrap());
                    (br_at + 6).checked_add_signed(rel as isize).unwrap()
                }
            }
        };
        assert_eq!(
            target(stub_br),
            target(form_br),
            "{arch:?}: form check branches to the same epilogue as stub check"
        );
    }
}
