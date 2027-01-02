//! The seams against those of T1, byte for byte (rule N1 of `lower::seams`, rule M7 of `mach`), and the
//! text of some whole functions.
//!
//! This crate does not depend on `ep9_baseline`. But the bytes of each op of T1 are in the golden files
//! of that crate, made by `llvm-mc`, and the test reads them: `ep9_baseline/tests/golden/ops-<arch>.s`
//! and `.txt`, with the operands of `ep9_baseline/tests/ops_golden.rs`. A change of an op of T1 fails
//! here.

mod common;

use std::fmt::Write as _;

use common::*;
use ep9_masm::{Arch, Label};
use ep9_opt::ir::*;
use ep9_opt::lower::seams::{Seams, Way};
use ep9_opt::mach::a64::A64;
use ep9_opt::mach::x64::X64;
use ep9_opt::mach::{Gp, Mach, MachResult, Machine, Place, RtArg, Src64, machine};
use ep9_opt::product::{UnwindReg, UnwindRow};
use ep9_opt::regalloc::MAX_SPILLS;
use ep9_opt::request::*;
use ep9_opt::{CompileRequest, Product, compile_graph};

const ARCHS: [Arch; 2] = [Arch::A64, Arch::X64];

const A64_S: &str = include_str!("../../ep9_baseline/tests/golden/ops-a64.s");
const A64_TXT: &str = include_str!("../../ep9_baseline/tests/golden/ops-a64.txt");
const X64_S: &str = include_str!("../../ep9_baseline/tests/golden/ops-x64.s");
const X64_TXT: &str = include_str!("../../ep9_baseline/tests/golden/ops-x64.txt");

/// The bytes of the op `name` of T1.
fn of_t1(arch: Arch, name: &str) -> Vec<u8> {
    let (source, bytes) = match arch {
        Arch::A64 => (A64_S, A64_TXT),
        Arch::X64 => (X64_S, X64_TXT),
    };
    // Instruction line i of the source has data line i of the bytes.
    let mut encodings = bytes
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split(" ; ").next().expect("an encoding"));
    let mut out = None;
    let mut here = false;
    for line in source.lines().map(str::trim) {
        let title = line.strip_prefix("// op ").or(line.strip_prefix("# op "));
        if let Some(t) = title {
            here = t == name;
            if here {
                out = Some(Vec::new());
            }
        } else if !line.is_empty() && !["//", "#", "."].iter().any(|p| line.starts_with(p)) {
            let e = encodings.next().expect("a data line");
            if here && let Some(out) = &mut out {
                match arch {
                    Arch::A64 => {
                        let word = u32::from_str_radix(e, 16).expect("a word");
                        out.extend(word.to_le_bytes());
                    }
                    Arch::X64 => {
                        let bytes = e.split(' ').map(|b| u8::from_str_radix(b, 16));
                        out.extend(bytes.map(|b| b.expect("a byte")));
                    }
                }
            }
        }
    }
    out.unwrap_or_else(|| panic!("no op {name}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of a leave as the golden files have them. On Windows its last jump has REX.W (`mach/x64.rs`, `leave_t`;
/// T1 has the same, `ep9_baseline/tests/ops_golden.rs`): 49 for 41, and nothing else.
fn as_golden(arch: Arch, mut bytes: Vec<u8>) -> Vec<u8> {
    if cfg!(windows) && arch == Arch::X64 && bytes.ends_with(&[0x49, 0xff, 0xe3]) {
        let rex = bytes.len() - 3;
        bytes[rex] &= !8;
    }
    bytes
}

type Case = (
    &'static str,
    fn(&mut dyn Mach, &Machine, Label) -> MachResult,
);

/// The methods that are twins of an op of T1, with the operands of the golden case. Two cases are not here,
/// because T1 takes a second scratch register for them that may hold a value of T2 (x12, rcx): `barrier`,
/// which is no seam, and `budget_dec_far`, for an offset above 32760. The budget of the isolate is near.
const TWINS: [Case; 35] = [
    ("pad", |m, _, _| m.pad()),
    ("pad_jc", |m, _, _| m.pad_jc()),
    ("enter_record", |m, _, _| m.enter_record().map(drop)),
    ("leave_record", |m, _, _| m.leave_record().map(drop)),
    ("enter_record_t", |m, _, _| {
        m.enter_record_t(false).map(drop)
    }),
    ("leave_t", |m, r, _| {
        m.leave_t(r.seam[0], r.seam[1], 0).map(drop)
    }),
    ("native_stack_check", |m, _, l| m.native_stack_check(40, l)),
    ("call_rt_acc", |m, r, _| {
        m.call_rt(14, 40, RtArg::Reg(r.acc)).map(drop)
    }),
    ("call_rt_imm", |m, _, _| {
        m.call_rt(17, 70000, RtArg::Imm(5)).map(drop)
    }),
    ("call_rt_none", |m, _, _| {
        m.call_rt(7, 0, RtArg::None).map(drop)
    }),
    ("call_rt_unwind_frame", |m, _, _| {
        m.call_rt(21, 0, RtArg::None).map(drop)
    }),
    ("call_rt_call_push", |m, r, _| {
        m.call_rt(22, 40, RtArg::Reg(r.seam[0])).map(drop)
    }),
    ("budget_dec", |m, _, l| m.budget_dec(64, l)),
    ("untag_native", |m, r, _| {
        m.untag_native(r.seam[0], NATIVE_WORD)
    }),
    ("add_imm_small", |m, r, _| m.add_imm(r.seam[1], 7)),
    ("add_imm_big", |m, r, _| m.add_imm(r.seam[1], 70000)),
    ("mov", |m, r, _| m.mov(r.seam[0], r.acc)),
    ("mov_fp", |m, r, _| m.mov(r.seam[1], r.vm_fp)),
    ("jmp", |m, _, l| m.jmp(l)),
    ("jnz", |m, r, l| m.br_eq64(r.acc, Src64::Imm(0), false, l)),
    ("ld_cx", |m, r, _| m.load64(r.acc, Place::Cx(2144))),
    ("ld_fp", |m, r, _| m.load64(r.seam[0], Place::Frame(-32))),
    ("ld_reg", |m, r, _| {
        m.load64(r.seam[1], Place::At(r.seam[1], 8))
    }),
    ("st_cx", |m, r, _| m.store64(r.seam[0], Place::Cx(160))),
    ("ld_data_reg", |m, r, _| {
        m.load_data(Place::At(r.seam[0], 168))
    }),
    ("ld_ic", |m, r, _| m.load_ic(r.seam[1], 3)),
    // The golden case has the FunctionInfo of the caller in front of the return.
    ("to_site", |m, r, _| {
        m.load64(r.back, Place::Frame(-32))?;
        m.untag_native(r.back, NATIVE_WORD)?;
        m.to_site(r.seam[0], 24)
    }),
    ("fill_0", |m, _, _| m.fill(0)),
    ("fill_1", |m, _, _| m.fill(1)),
    ("fill_2", |m, _, _| m.fill(2)),
    ("fill_3", |m, _, _| m.fill(3)),
    ("fill_4", |m, _, _| m.fill(4)),
    ("fill_6", |m, _, _| m.fill(6)),
    ("fill_11", |m, _, _| m.fill(11)),
    ("fill_97", |m, _, _| m.fill(97)),
];

fn emit<M: Mach + 'static>(arch: Arch, case: &Case) -> Vec<u8> {
    let mut m = M::new(V);
    let l = m.new_label();
    (case.1)(&mut m, machine(arch), l).expect(case.0);
    // The label of a case is just after it.
    m.bind(l).expect("the label");
    text(&m.finish().expect("a stream"))
}

#[test]
fn the_twins_of_t1() {
    for case in &TWINS {
        let ours = emit::<A64>(Arch::A64, case);
        assert_eq!(hex(&ours), hex(&of_t1(Arch::A64, case.0)), "a64 {}", case.0);
        let ours = as_golden(Arch::X64, emit::<X64>(Arch::X64, case));
        assert_eq!(hex(&ours), hex(&of_t1(Arch::X64, case.0)), "x64 {}", case.0);
    }
}

/// The distance to the direct entry is the length of the seam before it, for a near and a far limit.
#[test]
fn the_direct_entry() {
    fn one<M: Mach>(arch: Arch) {
        for limit in [40, 48, 4096] {
            let mut m = M::new(V);
            let l = m.new_label();
            m.pad_jc().expect("pad");
            m.enter_record_t(false).expect("record");
            m.native_stack_check(limit, l).expect("test");
            let r = machine(arch);
            m.load64(r.info, Place::Frame(-32)).expect("ld");
            m.untag_native(r.info, NATIVE_WORD).expect("untag");
            m.imm64(r.acc, V.undefined).expect("undefined");
            assert_eq!(m.offset(), m.direct_entry_off(limit), "{arch:?} {limit}");
        }
    }
    one::<A64>(Arch::A64);
    one::<X64>(Arch::X64);
}

/// The sample layout, with the numbers of the golden cases of T1 where a seam has one.
const SEAM: OptLayout = OptLayout {
    cx: CxFacts {
        native_limit: 40,
        out_acc: 2144,
        table: 0,
        ..LAYOUT.cx
    },
    ..LAYOUT
};

fn no_code(control: Control, arch: Arch, facts: &ep9_facts::FactSnapshot) -> CompileRequest<'_> {
    CompileRequest {
        register_count: 2,
        parameter_count: 1,
        arch,
        control,
        ..by_hand(&Graph::new(0, 1, 2, V), facts, &SEAM)
    }
}

/// The parts of the seams that need no native word, one after the other, as hex: `(name, bytes)`.
fn parts<M: Mach>(req: &CompileRequest<'_>, slots: u32) -> Vec<(&'static str, Vec<u8>)> {
    let mut m = M::new(V);
    let mut s = Seams::new(req, machine(req.arch), slots);
    let mut ends = Vec::new();
    s.enter(&mut m, false).expect("enter");
    ends.push(("enter", m.offset()));
    for (name, way) in [
        ("step result 0", Way::Published(40)),
        ("throw", Way::Throw(0)),
        ("exit", Way::Rebuilt),
    ] {
        s.out(&mut m, way).expect(name);
        ends.push((name, m.offset()));
    }
    if req.control == Control::Nested {
        s.out(&mut m, Way::Return).expect("return");
        ends.push(("return", m.offset()));
    }
    s.full(&mut m).expect("overflow");
    ends.push(("overflow", m.offset()));
    let all = text(&m.finish().expect("a stream"));
    let mut from = 0;
    ends.into_iter()
        .map(|(name, to)| {
            let part = all[from as usize..to as usize].to_vec();
            from = to;
            (name, part)
        })
        .collect()
}

/// The text of the entry, of one way out, and of the cold block of the stack test.
fn ours<M: Mach>(req: &CompileRequest<'_>, slots: u32, data: bool, way: Way) -> Vec<u8> {
    let mut m = M::new(V);
    let mut s = Seams::new(req, machine(req.arch), slots);
    s.enter(&mut m, data).expect("enter");
    s.out(&mut m, way).expect("a way out");
    s.full(&mut m).expect("overflow");
    text(&m.finish().expect("a stream"))
}

/// The same text in the words of T1: the ops of `ep9_baseline/src/templates/mod.rs`, in their order. Each
/// method here is a twin of an op (`the_twins_of_t1`), but `spill_alloc` and `spill_free`, which are nothing
/// for 0 slots. The jump to the shared exit is the exit itself the first time.
fn of_templates<M: Mach>(req: &CompileRequest<'_>, slots: u32, data: bool, way: Way) -> Vec<u8> {
    fn native<M: Mach>(m: &mut M, dst: Gp, at: i32) {
        m.load64(dst, Place::Frame(at)).expect("ld");
        m.untag_native(dst, NATIVE_WORD).expect("untag_native");
    }
    let (l, r) = (req.layout, machine(req.arch));
    let (acc, [t0, t1]) = (r.acc, r.seam);
    let threaded = req.control == Control::Threaded;
    let mut m = M::new(V);
    let (overflow, exit) = (m.new_label(), m.new_label());

    // `enter_seam`, `direct_pad`, `data_reg`. T1 also gives the accumulator a value in form N (rule N1).
    if threaded {
        m.pad_jc().expect("pad_jc");
        m.enter_record_t(false).expect("enter_record_t");
    } else {
        m.pad().expect("pad");
        m.enter_record().expect("enter_record");
    }
    m.native_stack_check(l.cx.native_limit, overflow)
        .expect("native_stack_check");
    if threaded || data {
        native(&mut m, r.info, l.frame.function_info);
    }
    if threaded {
        m.imm64(acc, l.values.undefined).expect("mov_imm");
        m.pad_jc().expect("pad_jc");
        m.fill(req.register_count).expect("fill");
    }
    if data {
        m.load_data(Place::At(r.info, l.function.vector as i32))
            .expect("ld_data");
    }
    m.spill_alloc(slots).expect("spill_alloc");

    // `leave`: up to the jump to the shared exit.
    let leave = |m: &mut M, off: u32| {
        if threaded {
            m.load64(t0, Place::Cx(l.cx.out_pc)).expect("ld");
            m.load64(t1, Place::Cx(l.cx.out_fp)).expect("ld");
        } else {
            m.call_rt(l.rt.run_t0, off, RtArg::Reg(acc)).expect("call");
        }
    };
    // The shared exit.
    let end = |m: &mut M| {
        m.spill_free(slots).expect("spill_free");
        if threaded {
            m.leave_t(t0, t1, l.cx.table).expect("leave_t");
        } else {
            m.leave_record().expect("leave_record");
        }
    };
    let unwind = if threaded {
        l.rt.unwind
    } else {
        l.rt.unwind_frame
    };
    // Form T has one text for all leaves: from the loads of `leave` on.
    let bind = |m: &mut M| m.bind(exit).expect("the exit");
    let leave_and_end = |m: &mut M, off: u32| {
        if threaded {
            bind(m);
            leave(m, off);
        } else {
            leave(m, off);
            bind(m);
        }
        end(m);
    };
    match way {
        Way::Return if threaded => {
            // `return_exit`: `return_state`, `return_direct`, then its last way.
            native(&mut m, t0, l.frame.return_pc);
            native(&mut m, t1, l.frame.caller_fp);
            m.spill_free(slots).expect("spill_free");
            let other = m.new_label();
            m.br_byte(Place::At(t0, 0), 0xFB, false, other)
                .expect("is_kind");
            m.mov(r.vm_fp, t1).expect("set_fp");
            native(&mut m, r.back, l.frame.function_info);
            m.to_site(t0, l.function.vector).expect("to_site");
            m.bind(other).expect("other");
            m.leave_t(t0, t1, l.cx.table).expect("leave_t");
        }
        Way::Return => {
            bind(&mut m);
            end(&mut m);
        }
        Way::At(off) => {
            // `leave_here`.
            m.mov(t0, r.vm_fp).expect("mov_fp");
            m.store64(t0, Place::Cx(l.cx.out_fp)).expect("st");
            native(&mut m, t0, l.frame.function_info);
            m.load64(t0, Place::At(t0, l.function.code as i32))
                .expect("ld");
            m.add_imm(t0, off).expect("add_imm");
            m.store64(t0, Place::Cx(l.cx.out_pc)).expect("st");
            leave_and_end(&mut m, off);
        }
        // T1 has no exit call: the leave seam alone.
        Way::Rebuilt => leave_and_end(&mut m, 0),
        Way::Published(off) => {
            // The step result 0.
            m.load64(acc, Place::Cx(l.cx.out_acc)).expect("ld");
            if threaded {
                let state = m.new_label();
                m.br_eq64(acc, Src64::Imm(0), false, state).expect("jnz");
                m.call_rt(unwind, off, RtArg::None).expect("call");
                m.bind(state).expect("the state");
            }
            leave_and_end(&mut m, off);
        }
        Way::Throw(off) => {
            // `throw_seam`.
            m.call_rt(unwind, off, RtArg::None).expect("call");
            leave_and_end(&mut m, off);
        }
    }

    // The cold block of the stack test.
    m.bind(overflow).expect("overflow");
    m.spill_alloc(slots).expect("spill_alloc");
    m.call_rt(l.rt.stack_overflow, 0, RtArg::None)
        .expect("call");
    if threaded {
        m.call_rt(unwind, 0, RtArg::None).expect("call");
    }
    if threaded && way == Way::Return {
        // No leave is there yet.
        leave_and_end(&mut m, 0);
    } else {
        m.jmp(exit).expect("jmp");
    }
    text(&m.finish().expect("a stream"))
}

/// Each seam is the ops of the templates of T1 in their order, with the spill area of T2 inside. The seams
/// that read a native word need its offset ([`native_feed`]).
#[test]
fn the_seams_are_those_of_t1() {
    let facts = no_facts();
    let feed = native_feed();
    let mut seen = 0;
    for arch in ARCHS {
        for control in [Control::Nested, Control::Threaded] {
            let req = no_code(control, arch, &facts);
            for way in [
                Way::Return,
                Way::At(8),
                Way::At(70000),
                Way::Rebuilt,
                Way::Published(40),
                Way::Throw(0),
                Way::Throw(70000),
            ] {
                for data in [false, true] {
                    let reads = data
                        || matches!(way, Way::At(_))
                        || (way == Way::Return && control == Control::Threaded);
                    if reads && !feed {
                        continue;
                    }
                    for slots in [0, 1, 2, 7, MAX_SPILLS] {
                        let (a, b) = match arch {
                            Arch::A64 => (
                                ours::<A64>(&req, slots, data, way),
                                of_templates::<A64>(&req, slots, data, way),
                            ),
                            Arch::X64 => (
                                ours::<X64>(&req, slots, data, way),
                                of_templates::<X64>(&req, slots, data, way),
                            ),
                        };
                        let what = format!("{arch:?} {control:?} {way:?} {data} {slots}");
                        assert_eq!(hex(&a), hex(&b), "{what}");
                        seen += 1;
                    }
                }
            }
        }
    }
    // 2 CPUs, 5 areas, and 9 or 28 seams.
    assert_eq!(seen, 10 * if feed { 28 } else { 9 });
}

/// The bytes of the seams, one after the other in one text, with no spill area and with one.
#[test]
fn seam_bytes() {
    let facts = no_facts();
    for arch in ARCHS {
        let mut out = format!("# The seams of T2 (tests/seams.rs, EP9_BLESS=1): {arch:?}\n");
        for (control, slots) in [
            (Control::Nested, 0),
            (Control::Nested, 3),
            (Control::Threaded, 0),
            (Control::Threaded, 3),
        ] {
            let req = no_code(control, arch, &facts);
            let _ = writeln!(out, "## {control:?}, {slots} slots");
            let parts = match arch {
                Arch::A64 => parts::<A64>(&req, slots),
                Arch::X64 => parts::<X64>(&req, slots),
            };
            for (name, bytes) in parts {
                let _ = writeln!(out, "{name}: {}", hex(&as_golden(arch, bytes)));
            }
        }
        golden(&format!("seams-{}.txt", name(arch)), &out);
    }
}

fn name(arch: Arch) -> &'static str {
    match arch {
        Arch::A64 => "a64",
        Arch::X64 => "x64",
    }
}

/// `function f(a) { return a }`.
fn identity() -> Graph {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    m.op(Op::Return, &[p]);
    m.g
}

/// `(a, b) => a / b + 0.5`, with two exits.
fn divide() -> Graph {
    let mut m = Make::new(2, 0);
    let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
    let f = m.state(None, &[(a(0), p), (a(1), q)]);
    let x = m.guard(Op::CheckNumber, &[p], f);
    let y = m.guard(Op::CheckNumber, &[q], f);
    let z = m.op(Op::Float64(FloatOp::Div), &[x, y]);
    let half = m.op(Op::ConstFloat64(0.5f64.to_bits()), &[]);
    let z = m.op(Op::Float64(FloatOp::Add), &[z, half]);
    let v = m.op(Op::BoxFloat64, &[z]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    m.g
}

/// A step, a call and a poll with what lives over them.
fn safepoints() -> Graph {
    let mut m = Make::new(2, 2);
    let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
    let f = m.state(None, &[(a(0), p), (a(1), q)]);
    let i = m.guard(Op::CheckInt32, &[p], f);
    m.at(4);
    let v = m.op(Op::BoxInt32, &[i]);
    // No register has this one, so it gets a native slot over the step.
    let d = m.op(Op::Int32ToFloat64, &[i]);
    let d = m.op(Op::Float64(FloatOp::Mul), &[d, d]);
    let f = m.state(Some(v), &[(a(0), p), (a(1), q), (r(0), i)]);
    let (entry, writes) = (StepEntry::Step1, RegRange::one(r(1)));
    m.safe(Op::Step { entry, writes }, &[v], f);
    let w = m.op(Op::SlotLoad(r(1)), &[]);
    m.at(8);
    let f = m.state(None, &[(a(0), p), (a(1), d), (r(0), i), (r(1), w)]);
    m.safe(Op::CallAny, &[], f);
    m.at(12);
    let one = m.op(Op::ConstInt32(1), &[]);
    let f = m.state(None, &[(a(0), p), (r(0), i), (r(1), w)]);
    let j = m.guard(Op::Int32(Int32Op::Add), &[i, one], f);
    m.at(16);
    let f = m.state(None, &[(a(0), p), (r(0), j), (r(1), w)]);
    m.safe(Op::Poll { slot: 3 }, &[], f);
    let same = m.op(Op::RefEqual, &[w, p]);
    let same = m.op(Op::BoxBool, &[same]);
    m.op(Op::Return, &[same]);
    m.g.settle();
    m.g
}

/// Named properties: each load, check and store of [`ep9_opt::lower`]'s `prop.rs`, in the object and out
/// of line, with and without the barrier.
fn properties() -> Graph {
    let mut m = Make::new(4, 0);
    let p = [0, 1, 2, 3].map(|i| m.op(Op::Param(a(i)), &[]));
    let [o, x, s, v] = p;
    // Each store is an instruction.
    let next = |m: &mut Make| {
        m.at(m.bc + 4);
        m.state(None, &[(a(0), o), (a(1), x), (a(2), s), (a(3), v)])
    };
    let (one, two) = (m.g.add_ids(&[0x80]), m.g.add_ids(&[0x100, 0x180]));
    m.g.add_loose(&[0x80]);
    let (inside, outside) = (FieldAt::Inside(24), FieldAt::Outside(16));
    let f = next(&mut m);
    let i = m.guard(Op::CheckInt32, &[v], f);
    let n = m.guard(Op::CheckTag(false), &[x], f);
    let t = m.guard(Op::CheckString, &[s], f);
    let len = m.op(Op::StringLength, &[t]);
    let g = m.op(Op::Realm(RealmCell::Global), &[]);
    let g = m.guard(Op::CheckShapes(two), &[g], f);
    let h = m.guard(Op::CheckValid { cell: 1, holder: 0 }, &[], f);
    let far = m.op(outside.load(), &[h]);
    m.op(store(inside, false), &[g, len]);
    let f = next(&mut m);
    let c = m.guard(Op::CheckShapes(one), &[o], f);
    m.op(store(outside, false), &[c, i]);
    let f = next(&mut m);
    m.safe(store(inside, true), &[c, n], f);
    let own = |ids, at| ep9_opt::ir::Case {
        ids,
        get: Get::Own(at),
    };
    let stores = m.g.add_cases(vec![own(one, inside), own(two, outside)]);
    let op = Op::StoreCases {
        cases: stores,
        barrier: true,
    };
    let f = next(&mut m);
    m.guard(op, &[x, far], f);
    let holder = Get::Holder {
        holder: 0,
        cell: 1,
        at: outside,
    };
    let last = ep9_opt::ir::Case {
        ids: two,
        get: holder,
    };
    let loads = m.g.add_cases(vec![own(one, inside), last]);
    let f = next(&mut m);
    let w = m.guard(Op::LoadCases(loads), &[x], f);
    let to = m.g.add_ids(&[0x200]);
    for (at, value) in [(FieldAt::Outside(24), w), (inside, i)] {
        let f = next(&mut m);
        let c = m.guard(Op::CheckShapes(one), &[o], f);
        let op = Op::AddField {
            from: one,
            to,
            at,
            next: m.bc + 4,
        };
        m.safe(op, &[c, value], f);
    }
    next(&mut m);
    m.op(Op::Return, &[w]);
    m.g.settle();
    m.g
}

/// The nodes of a call that has the body of its callee: which function it is, the receiver, a test of any
/// Value, the context of a function, and a path that always leaves.
fn callees() -> Graph {
    let mut m = Make::new(3, 0);
    let p = [0, 1, 2].map(|i| m.op(Op::Param(a(i)), &[]));
    let f = m.state(None, &[(a(0), p[0]), (a(1), p[1]), (a(2), p[2])]);
    let o = m.guard(Op::CheckObject, &[p[1]], f);
    let second = m.op(Op::Is(0), &[p[2]]);
    let first = m.op(Op::Is(1), &[p[0]]);
    let (yes, no) = (m.g.add_block(0), m.g.add_block(0));
    m.branch(first, yes, no);
    m.b = yes;
    let c = m.op(Op::ContextOf(1), &[]);
    let v = m.guard(Op::LoadContextSlot { depth: 0, index: 1 }, &[c], f);
    let t = m.op(Op::Truthy, &[v]);
    let same = m.op(Op::RefEqual, &[v, o]);
    let (more, last) = (m.g.add_block(0), m.g.add_block(0));
    m.branch(t, more, last);
    m.b = more;
    let same = m.op(Op::BoxBool, &[same]);
    m.op(Op::Return, &[same]);
    m.b = last;
    let u = m.op(Op::Truthy, &[p[2]]);
    let u = m.op(Op::BoxBool, &[u]);
    m.op(Op::Return, &[u]);
    m.b = no;
    let (a, b) = (m.g.add_block(0), m.g.add_block(0));
    m.branch(second, a, b);
    m.b = a;
    m.op(Op::Return, &[o]);
    m.b = b;
    m.guard(Op::Exit, &[], f);
    m.g.settle();
    m.g
}

fn store(at: FieldAt, barrier: bool) -> Op {
    Op::StoreField { at, barrier }
}

fn compiled(g: &Graph, arch: Arch) -> Product {
    let facts = no_facts();
    let req = CompileRequest {
        register_count: g.register_count,
        parameter_count: g.parameter_count,
        layout: &LAYOUT,
        ..no_code(Control::Nested, arch, &facts)
    };
    match compile_graph(&req, g) {
        Ok(p) => p,
        Err(e) => panic!("{e:?}\n{g}"),
    }
}

/// Form T: a call and a construct of `Graph::sites` have the marker of T1 where a return looks for it, and the
/// native slots are gone for the time of the call.
#[test]
fn a_site_has_the_marker_of_t1() {
    let layout = OptLayout {
        rt: RtFacts {
            call_site: 26,
            construct_site: 30,
            ..LAYOUT.rt
        },
        ..LAYOUT
    };
    for (arch, new) in ARCHS.into_iter().flat_map(|a| [(a, false), (a, true)]) {
        let mut m = Make::new(2, 3);
        let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
        let f = m.state(None, &[(a(0), p), (a(1), q)]);
        let i = m.guard(Op::CheckNumber, &[p], f);
        // It lives over the call, and the slot of the frame has it as a Value.
        let d = m.op(Op::Float64(FloatOp::Mul), &[i, i]);
        m.at(4);
        let f = m.state(
            new.then_some(q),
            &[(a(1), q), (r(0), d), (r(1), p), (r(2), q)],
        );
        let ins: &[NodeId] = if new { &[q] } else { &[] };
        let call = m.safe(Op::CallAny, ins, f);
        m.g.sites.push((
            call,
            Site {
                callee: a(1),
                this: None,
                args: vec![r(1), r(2), r(0)],
                new: new.then_some(2),
                direct: None,
            },
        ));
        m.at(8);
        let f = m.state(Some(call), &[(r(0), d)]);
        let x = m.guard(Op::CheckNumber, &[call], f);
        let x = m.op(Op::Float64(FloatOp::Add), &[x, d]);
        let x = m.op(Op::BoxFloat64, &[x]);
        m.op(Op::Return, &[x]);
        m.g.settle();
        let facts = no_facts();
        let req = CompileRequest {
            register_count: 3,
            parameter_count: 2,
            layout: &layout,
            ..no_code(Control::Threaded, arch, &facts)
        };
        let p = compile_graph(&req, &m.g).unwrap_or_else(|e| panic!("{e:?}\n{}", m.g));
        let text = &p.desc.text;
        let found = match arch {
            // `mov edx, 0xfb000004` ; `call rel32`: the marker is 6 bytes before the return address.
            Arch::X64 => text.windows(6).any(|w| w == [0xba, 4, 0, 0, 0xfb, 0xe8]),
            // `bl` ; the marker, an instruction with this first byte.
            Arch::A64 => {
                let words: Vec<u32> = (text.as_chunks::<4>().0.iter())
                    .map(|c| u32::from_le_bytes(*c))
                    .collect();
                words
                    .windows(2)
                    .any(|w| w[0] >> 26 == 0b10_0101 && w[1] & 0xff == 0xfb)
            }
        };
        assert!(found, "{arch:?}, new {new}: {}", hex(text));
    }
}

/// The text, the exits and the rows of whole functions of form N. The code of the host CPU is run in
/// `run.rs`; this file holds the bytes of both.
#[test]
fn whole_functions() {
    for arch in ARCHS {
        let mut out = format!("# Functions of form N (tests/seams.rs, EP9_BLESS=1): {arch:?}\n");
        for (what, g) in [
            ("identity", identity()),
            ("divide", divide()),
            ("sum loop", sum_loop()),
            ("safepoints", safepoints()),
            ("properties", properties()),
            ("callees", callees()),
        ] {
            let p = compiled(&g, arch);
            let _ = writeln!(out, "## {what}: {} exits, {} slots", p.exits, p.spills);
            let bytes = text(&p.desc);
            let width = if arch == Arch::A64 { 4 } else { 16 };
            for line in bytes.chunks(4 * width) {
                let words: Vec<String> = line.chunks(width).map(hex).collect();
                let _ = writeln!(out, "{}", words.join(" "));
            }
            let _ = writeln!(out, "deopt {}", hex(&p.deopt));
            assert_eq!(p.stats.text as usize, bytes.len());
            // The same request, the same bytes.
            let again = compiled(&g, arch);
            assert_eq!(text(&again.desc), bytes);
            assert_eq!((again.deopt, again.unwind), (p.deopt, p.unwind));
        }
        golden(&format!("lower-{}.txt", name(arch)), &out);
    }
}

/// The unwind rows: those of the record of T1 (`Ops::enter_record`, `Ops::leave_record`), and the spill
/// area for Win64.
#[test]
fn unwind_rows() {
    use UnwindReg::*;
    let rows = |arch, g: &Graph| compiled(g, arch).unwind;
    let len = |arch| text(&compiled(&identity(), arch).desc).len() as u32;

    let a = rows(Arch::A64, &identity());
    assert!(
        matches!(
            a[0],
            UnwindRow::Cfa {
                at: 8,
                reg: X29,
                ..
            } | UnwindRow::Cfa { at: 8, reg: Sp, .. }
        ),
        "{a:?}"
    );
    let saved: Vec<UnwindReg> = a
        .iter()
        .filter_map(|r| match r {
            UnwindRow::Saved { reg, .. } => Some(*reg),
            _ => None,
        })
        .collect();
    assert_eq!(saved, [X29, X30, X26, X27, X28]);
    // One epilogue, and then the rows of the body again for what comes after it.
    let remember = a.iter().filter(|r| matches!(r, UnwindRow::Remember { .. }));
    assert_eq!(remember.count(), 1);
    assert!(a.iter().all(|r| !matches!(r, UnwindRow::Alloc { .. })));

    let x = rows(Arch::X64, &identity());
    let pushed: Vec<UnwindReg> = x
        .iter()
        .filter_map(|r| match r {
            UnwindRow::Push { reg, .. } => Some(*reg),
            _ => None,
        })
        .collect();
    assert_eq!(pushed, [Rbp, R13, R14, R15]);
    let allocs = |rows: &[UnwindRow]| -> Vec<u32> {
        rows.iter()
            .filter_map(|r| match r {
                UnwindRow::Alloc { size, .. } => Some(*size),
                _ => None,
            })
            .collect()
    };
    assert_eq!(allocs(&x), [8], "the padding of the record");
    let g = safepoints();
    let p = compiled(&g, Arch::X64);
    assert!(p.spills > 0);
    assert_eq!(allocs(&p.unwind), [8, 8 * p.spills.next_multiple_of(2)]);

    // In text order, and inside the text.
    for arch in ARCHS {
        let ats: Vec<u32> = rows(arch, &identity())
            .iter()
            .map(|r| match *r {
                UnwindRow::Cfa { at, .. }
                | UnwindRow::Saved { at, .. }
                | UnwindRow::Restored { at, .. }
                | UnwindRow::Remember { at }
                | UnwindRow::RestoreState { at }
                | UnwindRow::Push { at, .. }
                | UnwindRow::Alloc { at, .. }
                | UnwindRow::Frame { at, .. } => at,
            })
            .collect();
        assert!(ats.windows(2).all(|w| w[0] <= w[1]), "{ats:?}");
        assert!(ats.last().is_some_and(|&at| at <= len(arch)));
    }
}

/// The Win64 unwinder at `pc` of a function with the codes of `rows`: the place of each saved register and
/// that of the return address.
fn win64(rows: &[UnwindRow], pc: u32, mut rsp: u64, rbp: u64) -> (Vec<(UnwindReg, u64)>, u64) {
    let mut saved = Vec::new();
    for row in rows.iter().rev() {
        match *row {
            UnwindRow::Push { at, reg } if at <= pc => {
                saved.push((reg, rsp));
                rsp += 8;
            }
            UnwindRow::Alloc { at, size } if at <= pc => rsp += u64::from(size),
            UnwindRow::Frame { at, reg, off } if at <= pc => {
                assert_eq!(reg, UnwindReg::Rbp);
                rsp = rbp - u64::from(off);
            }
            _ => {}
        }
    }
    (saved, rsp)
}

/// On Win64 a walk finds the record and the return address from the body and from the exit call, where rsp is
/// below the two dumps. `win64.rs` asks the unwinder of the system.
#[test]
fn a_win64_walk_from_each_call() {
    use UnwindReg::*;
    let facts = no_facts();
    let req = no_code(Control::Nested, Arch::X64, &facts);
    for slots in [0, 1, 3, MAX_SPILLS] {
        let mut m = X64::new(V);
        let mut s = Seams::new(&req, machine(Arch::X64), slots);
        let (start, shared) = (m.new_label(), m.new_label());
        m.bind(start).expect("the text");
        s.enter(&mut m, false).expect("enter");
        let body = m.offset();
        m.exit_stub(shared).expect("a stub");
        m.bind(shared).expect("the exit");
        let exit = m.offset();
        m.dump(start).expect("the dumps");
        m.deopt_call(24).expect("the exit call");
        let end = m.offset();
        s.out(&mut m, Way::Rebuilt).expect("a way out");
        s.full(&mut m).expect("overflow");
        let bytes = text(&m.finish().expect("a stream"));

        // The stub pushes 8 bytes, the exit takes 392, and it gives all back after its call.
        let dumps = machine(Arch::X64).spill_bias;
        let by = |at: u32, op: [u8; 3]| {
            let i = &bytes[at as usize..at as usize + 7];
            assert_eq!(i[..3], op);
            u32::from_le_bytes([i[3], i[4], i[5], i[6]])
        };
        assert_eq!(by(exit, [0x48, 0x81, 0xec]) + 8, dumps);
        assert_eq!(by(end - 7, [0x48, 0x81, 0xc4]), dumps);

        // The return address is at `ret`; the record is below it, then the spill area.
        let ret = 0x1_0000;
        let rbp = ret - 8;
        let rsp = ret - 40 - 8 * u64::from(slots.next_multiple_of(2));
        let record = vec![
            (R15, ret - 32),
            (R14, ret - 24),
            (R13, ret - 16),
            (Rbp, rbp),
        ];
        for (what, pc, rsp) in [
            ("body", body, rsp),
            ("exit call", end - 7, rsp - u64::from(dumps)),
        ] {
            let found = win64(&s.rows, pc, rsp, rbp);
            assert_eq!(found, (record.clone(), ret), "{what}, {slots} slots");
        }
    }
}

/// The registers of the seams: T1's `T0` and `T1`, the accumulator and the frame pointer.
#[test]
fn seam_registers() {
    let of = |arch| {
        let m = machine(arch);
        (m.acc, m.seam, m.vm_fp)
    };
    // `ep9_baseline/src/ops/a64.rs`: Acc x0, T0 x9, T1 x10, the frame x26.
    assert_eq!(of(Arch::A64), (Gp(0), [Gp(9), Gp(10)], Gp(26)));
    // `ep9_baseline/src/ops/x64.rs`: Acc rax, T0 r10, T1 r8, the frame r13.
    assert_eq!(of(Arch::X64), (Gp(0), [Gp(10), Gp(8)], Gp(13)));
}
