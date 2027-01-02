//! `compile`: each reason to say no, and the way of a graph made by hand. And the deopt bytes.

mod common;

use common::*;
use ep9_masm::Arch;
use ep9_opt::ir::*;
use ep9_opt::lower::deopt_meta::{At, ExitObject, ExitRecord, ExitValue, record, write};
use ep9_opt::mach::{Fp, Gp, machine};
use ep9_opt::pass::prepare;
use ep9_opt::regalloc::{Allocation, Loc, NodeAlloc};
use ep9_opt::request::*;
use ep9_opt::{CompileRequest, compile, compile_graph};

fn with<T>(src: &str, f: impl FnOnce(&CompileRequest<'_>) -> T) -> T {
    let unit = unit(src);
    let facts = no_facts();
    f(&request(1, &unit.unit().functions[1], &facts))
}

const SUM: &str = "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }";

#[test]
fn every_refusal() {
    with(SUM, |req| {
        let no = |change: &dyn Fn(&mut CompileRequest<'_>)| {
            let mut req = *req;
            change(&mut req);
            compile(&req).map(|_| ()).expect_err("a refusal")
        };
        assert_eq!(no(&|r| r.flags = 256), Refusal::Generator);
        assert_eq!(no(&|r| r.flags = 1024), Refusal::Generator);
        assert_eq!(no(&|r| r.flags = 512), Refusal::Async);
        assert_eq!(no(&|r| r.debug = true), Refusal::Debug);
        assert_eq!(no(&|r| r.has_vector = false), Refusal::NoVector);
        assert_eq!(no(&|r| r.register_count = 5000), Refusal::TooLarge);
        let long = vec![0u8; MAX_BYTECODE + 1];
        assert_eq!(
            compile(&CompileRequest {
                bytecode: &long,
                ..*req
            })
            .err(),
            Some(Refusal::TooLarge)
        );
        assert_eq!(no(&|r| r.bytecode = &[]), Refusal::Bytecode(0));
        assert_eq!(no(&|r| r.lowering = Lowering::Jitless), Refusal::Mode);
        assert_eq!(no(&|r| r.lowering = Lowering::Hybrid), Refusal::Mode);
        assert_eq!(no(&|r| r.target = Target::Unit { slot: 0 }), Refusal::Mode);
        // The live ids of a unit are links.
        let live = LiveIds::default();
        let unit = CompileRequest {
            target: Target::Unit { slot: 0 },
            lowering: Lowering::Jitless,
            guards: GuardTable::AOT,
            live: Some(&live),
            ..*req
        };
        assert_ne!(compile(&unit).err(), Some(Refusal::Mode));
        let slow = CompileRequest {
            guards: GuardTable::JITLESS,
            live: None,
            ..unit
        };
        assert_eq!(compile(&slow).err(), Some(Refusal::Mode));
        assert_eq!(no(&|r| r.guards = GuardTable::JITLESS), Refusal::Mode);
        // With no fact the loop is all steps.
        assert_eq!(no(&|_| ()), Refusal::NotWorth);
        // A forced tier takes it. Form T needs the offset of a native word.
        let force = CompileRequest {
            force: true,
            ..*req
        };
        let feed = (!native_feed()).then_some(Refusal::Missing(Part::NativeFeed));
        assert_eq!(compile(&force).err(), feed);
    });
    let mapped = "function f(a) { return arguments; }";
    with(mapped, |req| {
        assert_eq!(compile(req).err(), Some(Refusal::MappedArguments));
    });
}

#[test]
fn the_causes_are_dense() {
    let all = [
        Refusal::Generator,
        Refusal::Async,
        Refusal::MappedArguments,
        Refusal::Debug,
        Refusal::TooLarge,
        Refusal::NotWorth,
        Refusal::Bytecode(3),
        Refusal::Emit,
        Refusal::Verify(Rule::Phi),
        Refusal::NoVector,
        Refusal::Mode,
        Refusal::Missing(Part::NativeFeed),
    ];
    let causes: Vec<u8> = all.iter().map(|r| r.cause()).collect();
    let dense: Vec<u8> = (1..=Refusal::LAST_CAUSE).collect();
    assert_eq!(causes, dense);
}

/// The way of the back half into the pipeline: a good graph gives code, a bad one is a refusal.
#[test]
fn a_graph_made_by_hand() {
    with(SUM, |req| {
        for arch in [Arch::A64, Arch::X64] {
            let control = Control::Nested;
            let req = CompileRequest {
                arch,
                control,
                ..*req
            };
            let g = sum_loop();
            let p = compile_graph(&req, &g).expect("code");
            assert_eq!((p.exits, p.stats.guards, p.stats.loops), (3, 3, 1));
            assert_eq!(p.stats.text as usize, p.desc.text.len());
            assert!(p.osr.is_empty());
            let mut g = sum_loop();
            g.blocks[1].preds.pop();
            let end = compile_graph(&req, &g).err();
            assert_eq!(end, Some(Refusal::Verify(Rule::Shape)));
        }
    });
}

/// What reads a native word of the frame has no code while the request has no offset for it.
#[test]
fn the_native_word() {
    let leave = |m: &mut Make| {
        let f = m.state(None, &[]);
        m.safe(Op::LeaveT0, &[], f);
    };
    let constant = |m: &mut Make| {
        let v = m.op(Op::UnitConst(1), &[]);
        m.op(Op::Return, &[v]);
    };
    let branch = |m: &mut Make| {
        let f = m.state(None, &[]);
        let entry = StepEntry::Step1;
        m.safe(Op::StepBranch { entry }, &[], f);
        let (next, target) = (m.g.add_block(4), m.g.add_block(8));
        for (b, bc) in [(next, 4), (target, 8)] {
            m.g.add_edge(BlockId(0), b);
            m.b = b;
            let v = m.at(bc).op(Op::Const(V.null), &[]);
            m.op(Op::Return, &[v]);
        }
    };
    let plain = |m: &mut Make| {
        let v = m.op(Op::Const(V.null), &[]);
        m.op(Op::Return, &[v]);
    };
    type Case<'a> = (&'a dyn Fn(&mut Make), Control, bool);
    let cases: [Case<'_>; 5] = [
        (&plain, Control::Nested, false),
        (&plain, Control::Threaded, true),
        (&leave, Control::Nested, true),
        (&constant, Control::Nested, true),
        (&branch, Control::Nested, true),
    ];
    let facts = no_facts();
    let feed = native_feed();
    for arch in [Arch::A64, Arch::X64] {
        for (i, (make, control, native)) in cases.into_iter().enumerate() {
            let mut m = Make::new(0, 0);
            make(&mut m);
            let req = CompileRequest {
                arch,
                control,
                ..by_hand(&m.g, &facts, &LAYOUT)
            };
            let end = compile_graph(&req, &m.g).err();
            let want = (native && !feed).then_some(Refusal::Missing(Part::NativeFeed));
            assert_eq!(end, want, "{arch:?}, case {i}");
        }
    }
}

/// The record of the add in the loop, with one value in each kind of place, and its bytes.
#[test]
fn the_bytes_of_a_deopt_table() {
    // Two registers, a constant accumulator and a parameter in its home.
    let mut m = Make::new(1, 3);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let i = m.guard(Op::CheckInt32, &[p], f);
    let d = m.guard(Op::CheckNumber, &[p], f);
    let x = m.op(Op::Float64(FloatOp::Mul), &[d, d]);
    let y = m.op(Op::Int32(Int32Op::Or), &[i, i]);
    let k = m.op(Op::Const(V.true_), &[]);
    m.at(300);
    let f = m.state(Some(k), &[(a(0), p), (r(0), x), (r(1), y), (r(2), i)]);
    let add = m.guard(Op::Int32(Int32Op::Add), &[y, y], f);
    let v = m.op(Op::BoxInt32, &[add]);
    m.op(Op::Return, &[v]);
    let g = m.g;
    let passed = prepare(&g).expect("a good graph");
    for (arch, spill, word) in [(Arch::A64, 384, 8), (Arch::X64, 400, 8)] {
        let machine = machine(arch);
        let double = machine.fp[word];
        let mut alloc = Allocation {
            nodes: vec![NodeAlloc::default(); g.nodes.len()],
            ..Allocation::default()
        };
        alloc.nodes[add.index()].state = vec![
            Loc::Home(a(0)),
            Loc::Fp(double),
            Loc::Gp(Gp(2)),
            Loc::Spill(1),
            Loc::Const,
        ];
        let rec = record(&g, &passed, &alloc, machine, &LAYOUT, add, 0x140).expect("a record");
        let value = |target, repr, at| ExitValue { target, repr, at };
        assert_eq!(
            rec,
            ExitRecord {
                pc: 0x140,
                bytecode: 300,
                slot: Some(0),
                reason: 0,
                inline: vec![],
                values: vec![
                    value(Some(r(0)), Repr::Float64, At::Stack(64)),
                    value(Some(r(1)), Repr::Int32, At::Dump(2)),
                    value(Some(r(2)), Repr::Int32, At::Stack(spill + 8)),
                    value(None, Repr::Tagged, At::Const(V.true_)),
                ],
                objects: vec![],
            }
        );
        let bytes = write(&[rec], None).expect("bytes");
        let mut want = vec![1, 1];
        want.extend(V.true_.to_le_bytes());
        // Header, pc 0x140, bytecode 300, counter 0, slot 0 + 1, reason, inline, 4 values.
        want.extend([0, 0xc0, 0x02, 0xac, 0x02, 0, 1, 0, 0, 4]);
        want.extend([0x31, 0, 64]);
        want.extend([0x10, 2, 2]);
        let far = spill + 8;
        want.extend([0x11, 4, (far & 0x7f) as u8 | 0x80, (far >> 7) as u8]);
        want.extend([0x82, 0]);
        assert_eq!(bytes, want, "{arch:?}");
    }
}

#[test]
fn what_the_deopt_table_refuses() {
    let one = |pc, values| ExitRecord {
        pc,
        bytecode: 0,
        slot: None,
        reason: 1,
        inline: vec![],
        values,
        objects: vec![],
    };
    assert_eq!(write(&[], None), Ok(vec![0, 0]));
    // A frame slot: zigzag of -80 is 159.
    let home = ExitValue {
        target: Some(a(0)),
        repr: Repr::Tagged,
        at: At::Frame(-80),
    };
    let bytes = write(&[one(8, vec![home]), one(12, vec![])], None);
    let want = [
        2, 0, 0, 8, 0, 0, 0, 1, 0, 1, 0x03, 3, 0x9f, 1, 0, 12, 0, 1, 0, 1, 0, 0,
    ];
    assert_eq!(bytes, Ok(want.to_vec()));
    let bad = |at, repr| {
        let v = ExitValue {
            target: None,
            repr,
            at,
        };
        write(&[one(8, vec![v])], None)
    };
    assert_eq!(bad(At::Dump(31), Repr::Tagged), Err(Refusal::Emit));
    assert_eq!(bad(At::Stack(4), Repr::Tagged), Err(Refusal::Emit));
    assert_eq!(bad(At::Frame(-4), Repr::Tagged), Err(Refusal::Emit));
    assert_eq!(bad(At::Dump(0), Repr::Raw), Err(Refusal::Emit));
    // Two stubs at one place, or out of order.
    let twice = [one(8, vec![]), one(8, vec![])];
    assert_eq!(write(&twice, None), Err(Refusal::Emit));
    // A new object that two registers hold. Its first byte is 3, its shape 7 * 2 in the JIT, and the slot of the
    // link * 2 + 1 in a unit with 5 slots.
    let object = ExitObject {
        shape: 7,
        fields: vec![
            (24, Repr::Int32, At::Dump(2)),
            (32, Repr::Float64, At::Stack(8)),
        ],
    };
    let holds = |target, i| ExitValue {
        target,
        repr: Repr::Tagged,
        at: At::Object(i),
    };
    let mut with = one(8, vec![holds(Some(r(1)), 0), holds(None, 0)]);
    with.objects.push(object);
    for (links, shape) in [(None, 14), (Some(5), 25)] {
        let want = [
            1, 0, 3, 8, 0, 0, 0, 1, 0, 2, 4, 2, 0, 0x84, 0, 1, shape, 2, 24, 0x10, 2, 32, 0x31, 8,
        ];
        assert_eq!(write(&[with.clone()], links), Ok(want.to_vec()));
    }
    assert_eq!(bad(At::Object(0), Repr::Tagged), Err(Refusal::Emit));
    with.objects[0].fields[0].2 = At::Object(0);
    assert_eq!(write(&[with], None), Err(Refusal::Emit));
    // A double register with no word in the dump.
    let m = machine(Arch::A64);
    assert_eq!(m.dump_word(Fp(9)), None);
}
