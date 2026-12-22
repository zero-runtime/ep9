//! The Win64 unwind codes of form N, read by the unwinder of the system: a walk of the native stack from each
//! table call goes through the code into its caller.
//!
//! ```text
//!  run ──> code ──> table call ──> walk: .. , code, run, the callers of run
//!   └──> walk: run, the callers of run
//! ```
//!
//! The exit call is the one with rsp below the two dumps. `seams.rs` has the same with a model of the
//! unwinder, on every host.

#![cfg(all(windows, target_arch = "x86_64"))]

mod common;
mod native;

use common::random::Plan;
use common::reader::read;
use common::*;
use ep9_opt::CompileRequest;
use ep9_opt::compile_graph;
use ep9_opt::ir::*;
use ep9_opt::product::{UnwindReg, UnwindRow};
use ep9_opt::request::*;
use ep9_platform::unwind::FunctionTableRegistration;
use ep9_platform::unwind::win64::{RuntimeFunction, UnwindInfoBuilder, reg};
use native::world::{LAYOUT, World};
use native::{Code, HOST, run};

/// The rows as UNWIND_INFO.
fn info(rows: &[UnwindRow]) -> Vec<u8> {
    let end = |at: u32| u8::try_from(at).expect("a prolog below 256 bytes");
    let number = |r| match r {
        UnwindReg::Rbp => reg::RBP,
        UnwindReg::R13 => reg::R13,
        UnwindReg::R14 => reg::R14,
        UnwindReg::R15 => reg::R15,
        r => panic!("{r:?} is in no Win64 row"),
    };
    let mut b = UnwindInfoBuilder::new();
    for row in rows {
        match *row {
            UnwindRow::Push { at, reg } => b.push_nonvol(end(at), number(reg)),
            UnwindRow::Alloc { at, size } => b.alloc(end(at), size),
            UnwindRow::Frame { at, reg, off } => b.set_fpreg(end(at), number(reg), end(off)),
            _ => &mut b,
        };
    }
    b.encode()
}

/// A step, then a guard. `spill`: a double lives over the step, so it gets a native slot.
fn graph(spill: bool) -> Graph {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let half = m.op(Op::ConstFloat64(0.5f64.to_bits()), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let d = spill.then(|| {
        let i = m.guard(Op::CheckInt32, &[p], f);
        let d = m.op(Op::Int32ToFloat64, &[i]);
        m.op(Op::Float64(FloatOp::Mul), &[d, half])
    });
    let f = m.at(4).state(None, &[(a(0), p)]);
    let (entry, writes) = (StepEntry::Step1, RegRange::NONE);
    m.safe(Op::Step { entry, writes }, &[], f);
    let f = m.at(8).state(None, &[(a(0), p)]);
    let x = m.guard(Op::CheckNumber, &[p], f);
    let x = m.op(Op::Float64(FloatOp::Add), &[x, d.unwrap_or(half)]);
    let v = m.op(Op::BoxFloat64, &[x]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    m.g
}

#[test]
fn a_walk_from_each_call() {
    let facts = no_facts();
    for spill in [false, true] {
        let plan = Plan {
            g: graph(spill),
            stores: Default::default(),
        };
        let last = plan.g.guards().len() as u32 - 1;
        let req = CompileRequest {
            arch: HOST,
            tests: TestControls {
                fail_guard: Some(last),
                ..TestControls::OFF
            },
            ..by_hand(&plan.g, &facts, &LAYOUT)
        };
        let p = compile_graph(&req, &plan.g).expect("code");
        assert_eq!(p.spills > 0, spill);
        let code = Code::with_tail(&p.desc, &info(&p.unwind));
        let (base, len) = (code.base() as usize, code.bytes().len());
        let end = len.next_multiple_of(4) + info(&p.unwind).len();
        let entry = RuntimeFunction {
            begin: 0,
            end: len as u32,
            unwind_info: len.next_multiple_of(4) as u32,
        };
        // SAFETY: the codes are the rows of this text, and what they say is what this test asks: a wrong one
        // gives a wrong walk of at most 256 frames, and no code unwinds through the text. `code` outlives the
        // registration, and no other table covers its chunk.
        let table =
            unsafe { FunctionTableRegistration::register(base..base + end, Box::new([entry])) }
                .expect("the function table");

        let mut w = World::new(&plan, Control::Nested);
        w.records = read(&p.deopt).expect("a good table");
        let (mut exits, mut full) = (0, 0);
        for seed in 0..40 {
            // Also the cold block of the stack test.
            w.stack_limit = if seed < 4 { u64::MAX } else { 0 };
            w.reset(seed);
            w.walks = Some(Vec::new());
            run(&code, &mut w);
            let walks = w.walks.take().expect("the walks");
            let (outside, calls) = walks.split_first().expect("the walk of run");
            assert!(!calls.is_empty());
            for (k, walk) in calls.iter().enumerate() {
                let at = walk.iter().position(|ip| (base..base + len).contains(ip));
                // After the code: `run`, then its callers.
                let callers = at.and_then(|at| walk.get(at + 2..)).unwrap_or(&[]);
                assert!(
                    callers.len() >= 3 && outside.ends_with(callers),
                    "spill {spill}, seed {seed}, call {k}, exit {:?}: text {base:x}\n{walk:x?}\n{outside:x?}",
                    w.exit
                );
            }
            exits += u32::from(w.exit.is_some_and(|(k, _)| k == last));
            full += w.overflows;
            w.overflows = 0;
        }
        assert!(exits > 4 && full == 4, "{exits} exits, {full}");
        drop(table);
    }
}
