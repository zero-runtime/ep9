//! The direct call and return between 2 form T texts (T1 S6 head 3): the pads that the text of
//! another function jumps to are at the same distance in every function.
//!
//! ```text
//! entry:  pad, record, stack check, the info  from T0 (the stub 0xFD)
//! DE:     pad, data register, body            entry + direct_entry_off(limit)
//!
//! R:      marker 0xFB                         the return pc of a call
//! P:      pad, jump to entry 27               from T0 (the stub 0xFB)
//! DP:     pad, data register, next            R + resume_direct_off(), from a return exit
//! ```
//!
//! The call site of a `Call*` opcode: the arguments above the frame, entry 26, the jump to the address
//! that it gives (`the_call_of_a_site`).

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
    usize::from(access_tail(t) != 0 || t.calls.iter().any(|c| c.entry == entry))
}

/// 1 if `t` has the shared way of its named accesses to a getter or a setter: the 1 call of
/// `access_frame`.
fn access_tail(t: &Translation) -> usize {
    let entry = layout().rt.access_frame;
    let calls = t.calls.iter().filter(|c| c.entry == entry).count();
    assert!(calls <= 1, "{calls} calls of access_frame");
    calls
}

/// The number of table calls of `t` to `entry`.
fn count(t: &Translation, entry: u32) -> usize {
    t.calls.iter().filter(|c| c.entry == entry).count()
}

/// Every resume marker R of every function has the pad P after it and the direct pad DP at
/// `resume_direct_off`, and a function has 1 marker for each call site of form T, 1 for its
/// accessors ([`push_tail`]), and 1 for the entry of each loop.
#[test]
fn the_direct_pad_is_at_one_distance() {
    for arch in [Arch::A64, Arch::X64] {
        let c = ep9_baseline::ops::new(arch).resume_direct_off() as usize;
        let marker: &[u8] = match arch {
            Arch::A64 => &[0xfb, 0, 0, 0],
            Arch::X64 => &[0xfb],
        };
        let r = [marker, &pad(arch)].concat();
        let rt = layout().rt;
        let mut sites = 0;
        each_text(arch, |what, _, t, text| {
            let at: Vec<usize> = (0..text.len() - r.len())
                .filter(|&i| text[i..].starts_with(&r))
                .collect();
            let calls = count(t, rt.call_site) + count(t, rt.call_push);
            let want = calls + push_tail(t) + t.loops.len();
            assert_eq!(at.len(), want, "{what}: the markers");
            for i in at {
                assert_eq!(text[i + c..i + c + 4], pad(arch), "{what}: DP of R at {i}");
            }
            sites += calls;
        });
        assert!(sites > 40, "{arch:?}: {sites} call sites");
    }
}

/// JIT text of form T has an entry for the target of each `JumpLoop`, in bytecode order, and each one is a
/// marker R whose way ends in a jump to the text of the header. Unit text and form N have none.
#[test]
fn each_loop_header_has_an_entry() {
    use std::collections::BTreeSet;
    for arch in [Arch::A64, Arch::X64] {
        let mut n = 0;
        let mut check = |what: &str, code: &[u8], t: &Translation, text: &[u8], jit: bool| {
            let insns = Instructions::new(code).map(|i| i.expect("an instruction"));
            let heads = insns.filter(|i| i.opcode == Opcode::JumpLoop);
            let heads: BTreeSet<u32> = heads.map(|i| i.jump_target().expect("a target")).collect();
            let want: Vec<u32> = heads.into_iter().filter(|_| jit).collect();
            let got: Vec<u32> = t.loops.iter().map(|l| l.off).collect();
            assert_eq!(got, want, "{what}");
            for l in &t.loops {
                let r = l.at as usize;
                assert_eq!(text[r], 0xfb, "{what}: R of the loop at {}", l.off);
                let dp = r + ep9_baseline::ops::new(arch).resume_direct_off() as usize;
                assert_eq!(text[dp..dp + 4], pad(arch), "{what}: DP");
                n += 1;
            }
        };
        each_text(arch, |what, code, t, text| {
            check(what, code, t, text, !what.contains("UnitRw"));
        });
        for src in CORPUS {
            for f in &unit(src).functions {
                let t = translate(&request(f, arch, DataReg::Vector)).expect("a translation");
                assert_eq!(t.loops, [], "form N");
            }
        }
        assert!(n > 20, "{arch:?}: {n} loops");
    }
}

/// The distances that entries 26 and 27 of `ep9_vm` jump over are those of the text of this target, and
/// so is the length of the jump between the return address of entry 26 and R.
#[test]
fn the_distances_are_those_of_the_entries() {
    use ep9_vm::layout as l;
    let arch = if cfg!(target_arch = "x86_64") {
        Arch::X64
    } else {
        Arch::A64
    };
    let mut o = ep9_baseline::ops::new(arch);
    let limit = layout().cx_native_limit;
    assert_eq!(o.direct_entry_off(limit), l::DIRECT_ENTRY);
    assert_eq!(o.resume_direct_off(), l::RESUME_DIRECT);
    let ret = o
        .call_site(layout().rt_word(layout().rt.call_site), 3)
        .expect("the call");
    assert_eq!(ret, o.asm().offset());
    o.jmp_site().expect("the jump");
    assert_eq!(o.asm().offset() - ret, l::SITE_JUMP);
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

/// A function jumps to the direct entry of a callee at 1 place for all callees that `call_push` pushed,
/// at 1 for those of `construct_frame`, and at 2 for its accessors: 1 for those of
/// `access_push`, and 1 for those of `access_frame`. The call sites have no such
/// place: entry 26 gives them the address.
#[test]
fn a_pushed_callee_is_entered_directly() {
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(layout().cx_native_limit);
        let rt = layout().rt;
        let jump = jump_at(arch, R::T0, de);
        let mut sites = 0;
        each_text(arch, |what, _, t, text| {
            let shared = [rt.call_push, rt.construct_frame].map(|e| usize::from(count(t, e) > 0));
            let want = shared[0] + shared[1] + push_tail(t) + access_tail(t);
            assert_eq!(places(text, &jump), want, "{what}: the jumps to DE");
            sites += want;
        });
        assert!(sites > 10, "{arch:?}: {sites} places");
    }
}

/// Each function has 1 return exit, and a `Return` at the end of the function runs into it with
/// no jump. It is the text of this list of ops, with 2 jumps to a direct pad: from the return pc
/// of the frame, and from that of a construct stub frame. A function with a direct construct has the
/// start of its callees before the last op.
#[test]
fn the_return_exit() {
    let l = layout();
    let (caller, info) = (i64::from(l.fp_caller_fp), i64::from(l.fp_function_info));
    let native = l.native_word_offset;
    for (arch, constructs) in [
        (Arch::A64, false),
        (Arch::A64, true),
        (Arch::X64, false),
        (Arch::X64, true),
    ] {
        let mut o = ep9_baseline::ops::new(arch);
        let dp = o.resume_direct_off();
        let [other, take, object, last, exit] = [(); 5].map(|()| o.asm().new_label());
        let mut ends = 0;
        let mut emit = || -> OpResult {
            for (frame, miss) in [(Base::Fp, other), (Base::R(R::T1), last)] {
                o.ld_pair(R::T1, R::T0, frame, caller)?;
                o.untag_native(R::T0, native)?;
                o.is_kind(R::T0, 0, 0xfb, miss)?;
                o.untag_native(R::T1, native)?;
                o.set_fp(R::T1)?;
                o.ld(R::T2, Base::Fp, info)?;
                o.untag_native(R::T2, native)?;
                o.jmp_at(R::T0, dp)?;
                if miss == other {
                    // The result of a construct: an object, else the receiver of the stub
                    // frame T1; the hole goes to T0 with the state as it is.
                    o.bind(other)?;
                    o.untag_native(R::T1, native)?;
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
            if constructs {
                // The start of a constructor: DE, or the leave to T0.
                let to_t0 = o.asm().new_label();
                let de = o.direct_entry_off(l.cx_native_limit);
                o.mov(R::T0, R::Acc)?;
                o.mov_imm(R::Acc, l.values.undefined)?;
                o.cmp_imm(R::T0, l.call_frame.t0)?;
                o.jcc(Cc::Eq, to_t0)?;
                o.set_fp(R::T1)?;
                o.ld(R::T2, Base::Fp, info)?;
                o.untag_native(R::T2, native)?;
                o.jmp_at(R::T0, de)?;
                o.bind(to_t0)?;
                o.ld(R::T0, Base::Cx, i64::from(l.cx_out_pc))?;
                o.jmp(exit)?;
            }
            o.bind(last)?;
            o.untag_native(R::T1, native)?;
            o.bind(exit)?;
            ends = o.asm().offset() as usize;
            o.pad_jc() // the shared exit comes here
        };
        emit().expect("the ops");
        let desc = o.into_asm().finish().expect("finish");
        let code = finalize_unit(&desc, &Unit).expect("finalize");
        let exit = &code.text()[..ends];
        let jump = jump_at(arch, R::T0, dp);
        let mut returns = 0;
        each_text(arch, |what, bytecode, t, text| {
            if (count(t, l.rt.construct_frame) > 0) != constructs {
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
            returns > if constructs { 2 } else { 10 },
            "{arch:?} {constructs}: {returns} functions end with a Return"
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
    // Far registers.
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

/// Calls with too many arguments, or with no receiver in the list.
const SLOW_CALLS: &[(Opcode, &[i32], u32)] = &[
    (Opcode::CallProperty, &[4, 5, 0], 9),
    (Opcode::CallProperty, &[4, 5, 257], 300),
    (Opcode::CallAnyReceiver, &[4, 5, 0], 9),
    (Opcode::CallAnyReceiver, &[4, 5, 257], 300),
    (Opcode::CallUndefinedReceiver, &[4, 5, 256], 300),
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

/// The call site of each `Call*` opcode: the arguments at the parameter registers of a new frame with no
/// missing argument, the callee and the receiver in their registers, entry 26 with the offset and the
/// limit, the jump, R, P and DP; and the site has no cold block. A call that entry 26 does not take has
/// only the entry 22.
#[test]
fn the_call_of_a_site() {
    let l = layout();
    for arch in [Arch::A64, Arch::X64] {
        for &(op, operands, registers, callee, receiver, args) in CALLS {
            let what = format!("{arch:?} {op:?} {operands:?}");
            let (t, text) = call_text(arch, op, operands, registers);
            // The instruction is at offset 0, as the overflow block and its throw.
            let calls: Vec<_> = t.calls.iter().map(|c| (c.off, c.entry)).collect();
            let want = [l.rt.call_site, l.rt.stack_overflow, l.rt.unwind].map(|e| (0, e));
            assert_eq!(calls, want, "{what}");
            let argc = args.len() as i64;
            let mut ret = 0;
            let site = text_of(arch, |o| {
                o.lea_slot(R::T1, i64::from(registers) + argc + 9)?;
                for (i, pair) in (0..).zip(args.chunks(2)) {
                    let low = -80 - 16 * i;
                    match *pair {
                        [a, b] if b == a + 1 => o.ld_pair(R::T0, R::T2, Base::Fp, 8 * a)?,
                        [a, b] => {
                            o.ld_slot(R::T0, a)?;
                            o.ld_slot(R::T2, b)?;
                        }
                        [a] => {
                            o.ld_slot(R::T0, a)?;
                            o.st(R::T0, Base::R(R::T1), low)?;
                            continue;
                        }
                        _ => unreachable!(),
                    }
                    o.st_pair(R::T2, R::T0, Base::R(R::T1), low - 8)?;
                }
                o.ld_slot(R::T3, callee)?;
                match receiver {
                    Some(r) => o.ld_slot(R::Acc, r)?,
                    None => o.mov_imm(R::Acc, l.values.undefined)?,
                }
                o.set_off(0)?;
                ret = o.call_site(l.rt_word(l.rt.call_site), 4 * argc as u32 + 3)?;
                o.jmp_site()?;
                o.marker()?;
                o.pad_resume(l.rt_word(l.rt.resume_site))?;
                o.pad_jc()?;
                o.ld_data(Base::R(R::T2), i64::from(l.fi_vector))
            });
            let at = place(&text, &site, &what);
            assert_eq!(
                t.calls[0].ret,
                at as u32 + ret,
                "{what}: the return address"
            );
            if argc < 3 && registers < 20 {
                // The aim of the site: 90 bytes.
                assert!(site.len() <= 90, "{what}: {} bytes", site.len());
            }
        }
        for &(op, operands, registers) in SLOW_CALLS {
            let what = format!("{arch:?} {op:?} {operands:?} {registers}");
            let (t, _) = call_text(arch, op, operands, registers);
            let counts = (count(&t, l.rt.call_site), count(&t, l.rt.call_push));
            assert_eq!(counts, (0, 1), "{what}");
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
                o.st(R::T0, Base::Fp, stub + i64::from(l.fp_return_pc))
            });
            let back = text_of(arch, |o| {
                o.marker()?;
                o.pad_resume(l.rt_word(l.rt.resume_site)).map(|_| ())
            });
            // The branch of a result 0, the address of R, and the jump to the start of the constructor.
            let (slow, adr, jump) = match arch {
                Arch::A64 => (4, 4, 4),
                Arch::X64 => (9, 7, 5),
            };
            let copies_at = place(&text, &call, &what) + call.len() + slow;
            let ret_at = copies_at + copies.len() + adr;
            let back_at = ret_at + ret.len() + jump;
            for (at, piece) in [(copies_at, copies), (ret_at, ret), (back_at, back)] {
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
            assert_eq!(
                (count(&t, l.rt.construct_frame), count(&t, l.rt.call_push)),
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
            assert_eq!(
                (count(&t, l.rt.call_site), count(&t, l.rt.call_push)),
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
        // A call with no receiver in its list goes through `call_push`.
        let (_, text) = call_text(arch, Opcode::CallProperty, &[4, 5, 0], 9);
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
