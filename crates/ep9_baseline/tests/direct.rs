//! The direct call and return between 2 form T texts (T1 S6 head 3): the pads that the text of
//! another function jumps to are at the same distance in every function.
//!
//! ```text
//! entry:  pad, record, stack check, the info  from T0 (the stub 0xFD)
//! DE:     pad, registers, data register, body  entry + direct_entry_off(limit)
//!
//! R:      the marker 0xFB                      the return pc of a call
//!         R + site_mark(): the data register, the next instruction
//! ```
//!
//! The call site of a `Call*` opcode: the arguments above the frame, and the call of the routine for their
//! count, whose return address is R + site_mark() (`the_call_of_a_site`).

mod common;

use common::{CORPUS, Unit, layout, request, unit};
use ep9_baseline::ops::{Base, Cc, Native, OpResult, Ops, R};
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

/// The number of table calls of `t` to `entry`.
fn count(t: &Translation, entry: u32) -> usize {
    t.calls.iter().filter(|c| c.entry == entry).count()
}

/// The bytes of a way back from its marker on (`Ops::resume_point`), for a call that comes there and for one
/// that does not. On x86-64 the call has 5 bytes.
fn back(arch: Arch, data: DataReg) -> Vec<u8> {
    let vector = match data {
        DataReg::Vector => Some(layout().fi_vector),
        DataReg::UnitRw { .. } => None,
    };
    text_of(arch, |o| {
        let pad = o.asm().new_label();
        o.resume_point(pad, vector)
    })
}

/// The number of sites of `t` that a callee can return to, but those of entry 22: calls, accessors, constructs.
fn sites(t: &Translation) -> usize {
    let rt = layout().rt;
    let entries = [rt.call_site, rt.access_site, rt.construct_site];
    entries.into_iter().map(|e| count(t, e)).sum()
}

/// A function has 1 way back for each site of form T (a call, a construct, an access) and 1 for the entry of
/// each loop. The first byte of each one is the stub 0xFB, and the FunctionInfo of the frame gives the data
/// register.
#[test]
fn a_function_has_one_way_back_for_each_site() {
    for arch in [Arch::A64, Arch::X64] {
        let rt = layout().rt;
        let of_site = [rt.call_site, rt.access_site, rt.construct_site];
        let mut all = 0;
        each_text(arch, |what, _, t, text| {
            let markers = markers(arch, text);
            let calls = sites(t) + count(t, rt.call_push) + t.loops.len();
            assert_eq!(markers.len(), calls, "{what}: the markers");
            for c in t.calls.iter().filter(|c| of_site.contains(&c.entry)) {
                let r = c.ret as usize - ep9_baseline::ops::new(arch).site_mark() as usize;
                assert_eq!(text[r], 0xfb, "{what}: R of the call at {}", c.off);
                assert!(markers.contains(&r), "{what}");
            }
            all += calls;
        });
        assert!(all > 40, "{arch:?}: {all} sites");
    }
}

/// The places of the markers in a text of the corpus.
fn markers(arch: Arch, text: &[u8]) -> Vec<usize> {
    match arch {
        Arch::A64 => {
            // `ldr x27, [x15, #vector]` or `mov x27, x15`.
            let words = [DataReg::Vector, DataReg::UnitRw { slot: 3 }].map(|d| back(arch, d));
            (0..text.len())
                .step_by(4)
                .filter(|&i| words.iter().any(|w| text[i..].starts_with(w)))
                .collect()
        }
        // The last byte of `mov edx, imm32` or `test al, imm8`, then a call; or `sti` and a `nop` of the size
        // of a call.
        Arch::X64 => (5..text.len() - 6)
            .filter(|&i| {
                let call = text[i + 1] == 0xe8 && (text[i - 4] == 0xba || text[i - 1] == 0xa8);
                let nop = text[i + 1..].starts_with(&[0x0f, 0x1f, 0x44, 0, 0]);
                text[i] == 0xfb && (call || nop)
            })
            .collect(),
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
            let data = if jit {
                DataReg::Vector
            } else {
                DataReg::UnitRw { slot: 3 }
            };
            let way = back(arch, data);
            for l in &t.loops {
                let r = l.at as usize;
                assert_eq!(text[r], 0xfb, "{what}: R of the loop at {}", l.off);
                assert!(
                    text[r..].starts_with(&way),
                    "{what}: the way back of the loop at {}",
                    l.off
                );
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

/// The distances that entries 26 and 27 of `ep9_vm` use are those of the text of this target.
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
    assert_eq!(o.site_mark(), l::SITE_MARK);
    let to = o.asm().new_label();
    let ret = o
        .call_site(to, 7, None, Some(l::FI_VECTOR as u32))
        .expect("the call");
    o.bind(to).expect("the label");
    o.pad_jc().expect("a pad");
    let desc = o.into_asm().finish().expect("finish");
    let code = finalize_unit(&desc, &Unit).expect("finalize");
    assert_eq!(
        code.text()[(ret - l::SITE_MARK) as usize],
        l::STUB_RESUME_NATIVE
    );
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

/// A function jumps to the direct entry of a callee at 1 place for all callees that `call_push` pushed. The
/// other sites have no such place: their routine goes there.
#[test]
fn a_pushed_callee_is_entered_directly() {
    for arch in [Arch::A64, Arch::X64] {
        let de = ep9_baseline::ops::new(arch).direct_entry_off(layout().cx_native_limit);
        let rt = layout().rt;
        let jump = jump_at(arch, R::T0, de);
        each_text(arch, |what, _, t, text| {
            let want = usize::from(count(t, rt.call_push) > 0);
            assert_eq!(places(text, &jump), want, "{what}: the jumps to DE");
        });
        for &(op, operands, registers) in SLOW_CALLS {
            let (t, text) = call_text(arch, op, operands, registers);
            assert_eq!(count(&t, rt.call_push), 1, "{arch:?} {op:?}");
            assert_eq!(places(&text, &jump), 1, "{arch:?} {op:?}: the jumps to DE");
        }
    }
}

/// Each function has 1 return exit, and a `Return` at the end of the function runs into it with
/// no jump. It is the text of this list of ops, with 1 return to a site: from the return pc
/// of the frame, or from that of a construct stub frame.
#[test]
fn the_return_exit() {
    let l = layout();
    let caller = i64::from(l.fp_caller_fp);
    let native = l.native_word_offset;
    for arch in [Arch::A64, Arch::X64] {
        let mut o = ep9_baseline::ops::new(arch);
        let [state, other, take, object, exit] = [(); 5].map(|()| o.asm().new_label());
        let mut ends = 0;
        let mut emit = || -> OpResult {
            o.ld_pair(R::T1, R::T0, Base::Fp, caller)?;
            o.untag_native(R::T0.into(), native)?;
            o.bind(state)?;
            o.is_kind(R::T0, 0, 0xfb, other)?;
            o.untag_native(Native::ToFp(R::T1), native)?;
            o.untag_native(Native::Info(l.fp_function_info), native)?;
            o.to_site(R::T0, l.fi_vector)?;
            // The result of a construct: an object, else the receiver of the stub
            // frame T1; the hole goes to T0 with the state as it is.
            o.bind(other)?;
            o.untag_native(R::T1.into(), native)?;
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
            o.ld_pair(R::T1, R::T0, Base::R(R::T1), caller)?;
            o.untag_native(R::T0.into(), native)?;
            o.jmp(state)?;
            o.bind(exit)?;
            ends = o.asm().offset() as usize;
            o.pad_jc() // the shared exit comes here
        };
        emit().expect("the ops");
        let desc = o.into_asm().finish().expect("finish");
        let code = finalize_unit(&desc, &Unit).expect("finalize");
        let exit = &code.text()[..ends];
        let back = text_of(arch, |o| o.to_site(R::T0, l.fi_vector));
        let mut returns = 0;
        each_text(arch, |what, bytecode, t, text| {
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
            assert_eq!(places(text, &back), 1, "{what}: the returns to a site");
        });
        assert!(
            returns > 10,
            "{arch:?}: {returns} functions end with a Return"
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

/// The return address in `text` of the 1 copy of `site`, whose own one is at `ret`. The distance of the call is
/// another one there.
fn found_site(arch: Arch, text: &[u8], site: &[u8], ret: u32, what: &str) -> u32 {
    let field = match arch {
        // `adr x16`, `blr x16`: a call in the same text.
        Arch::A64 => ret as usize - 8..ret as usize - 4,
        Arch::X64 => ret as usize - 4..ret as usize,
    };
    let same =
        |w: &[u8]| w[..field.start] == site[..field.start] && w[field.end..] == site[field.end..];
    let found: Vec<usize> = (0..=text.len() - site.len())
        .filter(|&i| same(&text[i..i + site.len()]))
        .collect();
    let [at] = found[..] else {
        panic!("{what}: {found:?}")
    };
    at as u32 + ret
}

/// The call site of each `Call*` opcode: the arguments at the parameter registers of a new frame with no
/// missing argument, the callee and the receiver (if there is one) in their registers, the call of the routine
/// for their count, with the limit if that knows none, and the way back; and the site has no cold block. A call
/// that entry 26 does not take has only the entry 22.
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
            let (mut ret, mut ends) = (0, 0);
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
                if let Some(r) = receiver {
                    o.ld_slot(R::Acc, r)?;
                }
                let limit = (argc > 3).then_some(4 * argc as u32 + 3);
                let to = o.asm().new_label();
                ret = o.call_site(to, 0, limit, Some(l.fi_vector))?;
                ends = o.asm().offset() as usize;
                o.bind(to)?;
                o.pad_jc()
            });
            let site = &site[..ends];
            assert_eq!(found_site(arch, &text, site, ret, &what), t.calls[0].ret);
            if argc < 3 && registers < 20 {
                // The aim of the site: 50 bytes.
                assert!(site.len() <= 50, "{what}: {} bytes", site.len());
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

/// The site of `Construct`: that of a call, with the arguments above the construct stub frame, the word index
/// of its Call slot, new.target in the accumulator as it is, and the count for the routine. A site with more
/// arguments than lie above the top frame has only the entry 22.
#[test]
fn the_direct_construct() {
    let l = layout();
    // (the constructor, the list, its count, the Call slot), the registers of the caller
    let sites: &[([i32; 4], u32)] = &[
        ([4, 5, 0, 3], 9),
        ([0, 5, 2, 65535], 9),
        ([-2, 1, 3, 0], 300),
        ([32768, 0, 1, 65536], 65536),
        ([4, 5, 246, 3], 300),
    ];
    for arch in [Arch::A64, Arch::X64] {
        for &(operands, registers) in sites {
            let what = format!("{arch:?} {operands:?} {registers}");
            let (t, text) = call_text(arch, Opcode::Construct, &operands, registers);
            let calls: Vec<_> = t.calls.iter().map(|c| (c.off, c.entry)).collect();
            let want = [l.rt.construct_site, l.rt.stack_overflow, l.rt.unwind];
            assert_eq!(calls, want.map(|e| (0, e)), "{what}");
            let [callee, first, argc, slot] = operands.map(i64::from);
            let callee = if callee < 0 { callee - 8 } else { callee };
            let mut ret = 0;
            let mut ends = 0;
            let site = text_of(arch, |o| {
                // The stub frame has a receiver and the 8 header words, as the frame above it.
                o.lea_slot(R::T1, i64::from(registers) + 9 + argc + 9)?;
                for i in (0..argc - 1).step_by(2) {
                    o.ld_pair(R::T0, R::T2, Base::Fp, 8 * (first + i))?;
                    o.st_pair(R::T2, R::T0, Base::R(R::T1), -88 - 8 * i)?;
                }
                if argc % 2 == 1 {
                    o.ld_slot(R::T0, first + argc - 1)?;
                    o.st(R::T0, Base::R(R::T1), -80 - 8 * (argc - 1))?;
                }
                o.ld_slot(R::T3, callee)?;
                o.mov_imm(R::T0, 2 * slot as u64)?;
                let to = o.asm().new_label();
                ret = o.call_site(to, 0, Some(argc as u32), Some(l.fi_vector))?;
                ends = o.asm().offset() as usize;
                o.bind(to)?;
                o.pad_jc()
            });
            assert_eq!(
                found_site(arch, &text, &site[..ends], ret, &what),
                t.calls[0].ret
            );
            if argc == 0 {
                assert!(ends <= 40, "{what}: {ends} bytes");
            }
        }
        // Too many arguments (also a count that no list can have).
        for operands in [[4, 5, 247, 3], [4, 0, 1 << 24, 3], [4, 0, -1, 3]] {
            let (t, _) = call_text(arch, Opcode::Construct, &operands, 9);
            assert_eq!(
                (count(&t, l.rt.construct_site), count(&t, l.rt.call_push)),
                (0, 1),
                "{arch:?} {operands:?}"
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
            o.untag_native(R::T2.into(), l.native_word_offset)?;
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
