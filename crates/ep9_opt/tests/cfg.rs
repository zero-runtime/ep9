//! The blocks and the liveness of real functions.

mod common;

use common::*;
use ep9_bytecode::{Function, Opcode, Register};
use ep9_opt::cfg::{self, Cfg};
use ep9_opt::effects::{self, Fallback};
use ep9_opt::request::TestControls;
use ep9_opt::{CompileRequest, Refusal};

const PROGRAMS: &[&str] = &[
    "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }",
    "function f(a, b) { return a && b || !a; }",
    "function f(a) { for (;;) { if (a--) continue; break; } return a; }",
    "function f(a) { do { a = a * 2; } while (a < 100); return a; }",
    "function f(x) { switch (x) { case 1: return 1; case 2: x++; case 3: x++; break; default: x = 9; } return x; }",
    "function f(x) { switch (x) { case 0: case 1: case 2: case 3: case 4: case 5: case 6: case 7: case 8: x++; } return x; }",
    "function f(g, x) { var y = 1; try { y = 2; g(x); y = 3; } catch (e) { return y + x; } return y; }",
    "function f(g, x) { var y = 1; try { g(x); y = 3; } finally { y = y + 1; g(y); } return y; }",
    "function f(g) { for (var i = 0; i < 3; i++) { try { if (g(i)) continue; g(1); } catch (e) { break; } finally { g(2); } } return i; }",
    "function f(o) { var s = ''; for (var k in o) { s += k; if (s.length > 9) break; } return s; }",
    "function f(o) { var s = 0; for (var v of o) s += v; return s; }",
    "function f(a) { a: for (var i = 0; i < a; i++) for (var j = 0; j < a; j++) if (j > i) continue a; else if (j === 7) break a; return i; }",
    "function f() { var x = arguments.length; return arguments[x - 1]; }",
    "'use strict'; function f(a, b) { a = 2; return arguments[0] + b; }",
    "function f(...r) { return r.length; }",
    "function f(a, { b, c = 2 }, [d]) { return a + b + c + d; }",
    "function f(x) { throw x; }",
    "function f(n) { let g = []; for (let i = 0; i < n; i++) g.push(() => i); return g; }",
    "function f(x) { return new x(...[1, 2]) }",
    "function f(x) { var o = { a: 1, [x]: 2, get z() { return 1 } }; delete o.a; return typeof o; }",
    "class A { #p = 1; m() { return this.#p; } static s = 2; } class B extends A { constructor() { super(); } m() { return super.m(); } }",
];

/// Each function of a program.
fn each(src: &str, mut f: impl FnMut(u32, &Function)) {
    let unit = unit(src);
    for (i, function) in unit.unit().functions.iter().enumerate() {
        f(i as u32, function);
    }
}

/// The function `f` of a program.
fn of<T>(src: &str, f: impl FnOnce(&CompileRequest<'_>) -> T) -> T {
    let unit = unit(src);
    let facts = no_facts();
    f(&request(1, &unit.unit().functions[1], &facts))
}

/// The rules of a good [`Cfg`], for every function of every program: the edges agree, a leave ends its
/// block, only a `JumpLoop` goes back, and the liveness is a solution of its equations.
#[test]
fn the_rules_of_the_blocks() {
    let mut compiled = 0;
    for src in PROGRAMS {
        each(src, |i, f| {
            let facts = no_facts();
            let req = request(i, f, &facts);
            let c = match cfg::build(&req) {
                Ok(c) => c,
                Err(e) => {
                    assert_eq!(e, Refusal::MappedArguments, "{src}");
                    let maps = c_has(f, Opcode::CreateMappedArguments);
                    assert!(maps, "{src}");
                    return;
                }
            };
            compiled += 1;
            check(&req, &c);
        });
    }
    assert!(compiled > 2 * PROGRAMS.len() - 4, "{compiled} functions");
}

fn c_has(f: &Function, op: Opcode) -> bool {
    ep9_bytecode::Instructions::new(&f.bytecode).any(|i| i.is_ok_and(|i| i.opcode == op))
}

fn check(req: &CompileRequest<'_>, c: &Cfg) {
    let regs = 1 + req.parameter_count + req.register_count;
    assert_eq!(c.acc() as u32, regs);
    for x in 0..=c.acc() {
        assert_eq!(
            c.register(x).and_then(|r| c.index(r)),
            (x < c.acc()).then_some(x)
        );
    }
    assert!(c.blocks[0].compiled && c.blocks[0].start == 0);
    for (b, block) in c.blocks.iter().enumerate() {
        assert_eq!(c.block_at(block.start), Some(b));
        assert!(!block.insns.is_empty());
        for &s in &block.succs {
            assert!(block.compiled && c.blocks[s].compiled);
            assert!(c.blocks[s].preds.contains(&b));
            let last = &c.insns[block.insns.end - 1];
            assert_eq!(s <= b, last.opcode == Opcode::JumpLoop);
            assert!(s > b || c.blocks[s].loop_header);
        }
        for i in block.insns.clone() {
            let x = &c.insns[i];
            assert_eq!(c.insn_at(x.offset), Some(i));
            let last = i + 1 == block.insns.end;
            if x.fallback == Fallback::Leave {
                assert!(last && block.succs.is_empty());
            }
            // The liveness: reads are live before; what is live after and not written is live
            // before.
            let insn = cfg::decode(req, x.offset).unwrap();
            effects::for_each_read(&insn, |r| assert!(c.is_live(i, r), "{r} at {}", x.offset));
            if effects::reads_acc(x.opcode) {
                assert!(c.acc_is_live(i));
            }
            if !last {
                let writes = effects::writes(&insn);
                for r in c.live_before(i + 1) {
                    assert!(c.is_live(i, r) || writes.contains(r), "{r} at {}", x.offset);
                }
            }
            let handler = req
                .handlers
                .iter()
                .rev()
                .find(|h| h.start <= x.offset && x.offset < h.end);
            if let Some(h) = handler {
                let to = c.insn_at(h.target).unwrap();
                assert!(c.is_live(i, h.context));
                for r in c.live_before(to) {
                    assert!(c.is_live(i, r), "{r} of the handler at {}", x.offset);
                }
            }
        }
    }
    // Only parameters, the receiver and locals that hold the first `undefined` are live at the entry.
    assert!(!c.acc_is_live(0));
}

#[test]
fn a_loop() {
    of(PROGRAMS[0], |req| {
        let c = cfg::build(req).unwrap();
        let headers: Vec<usize> = (0..c.blocks.len())
            .filter(|&b| c.blocks[b].loop_header)
            .collect();
        let [h] = headers[..] else {
            panic!("{headers:?}");
        };
        assert_eq!(c.blocks[h].preds.len(), 2);
        // The limit, the sum and the counter: not one of the temporaries.
        let live: Vec<Register> = c.live_before(c.blocks[h].insns.start).collect();
        assert_eq!(live.len(), 3, "{live:?}");
        assert_eq!(live[0], a(0));
        assert!(!c.acc_is_live(c.blocks[h].insns.start));
        assert_eq!(c.live_before(0).collect::<Vec<_>>(), [a(0)]);
    });
}

/// The handler reads `y` and `x`: both are live at the call and at the instructions around it, also at
/// the store that makes the old `y` look dead. The handler block is not compiled.
#[test]
fn a_handler_keeps_its_registers_alive() {
    of(PROGRAMS[6], |req| {
        let c = cfg::build(req).unwrap();
        let h = req.handlers[0];
        assert!(!c.blocks[c.block_at(h.target).unwrap()].compiled);
        let to = c.insn_at(h.target).unwrap();
        let wants: Vec<Register> = c.live_before(to).collect();
        assert!(wants.contains(&a(1)));
        for (i, x) in c.insns.iter().enumerate() {
            if h.start <= x.offset && x.offset < h.end {
                assert!(wants.iter().all(|&r| c.is_live(i, r)));
            }
        }
    });
}

/// `leave_at` makes a leave of any instruction, and its registers stay those that T0 needs.
#[test]
fn a_leave_at_each_instruction() {
    of(PROGRAMS[0], |req| {
        let all = cfg::build(req).unwrap();
        for x in &all.insns {
            let tests = TestControls {
                leave_at: Some(x.offset),
                ..TestControls::OFF
            };
            let c = cfg::build(&CompileRequest { tests, ..*req }).unwrap();
            check(req, &c);
            let i = c.insn_at(x.offset).unwrap();
            assert_eq!(c.insns[i].fallback, Fallback::Leave);
            let (now, old): (Vec<_>, Vec<_>) =
                (c.live_before(i).collect(), all.live_before(i).collect());
            assert_eq!(now, old);
        }
    });
}

#[test]
fn arguments_and_bad_bytecode() {
    // A sloppy function with parameters has a mapped object.
    let src = "function f(a) { a = 2; return arguments[0]; }";
    of(src, |req| {
        assert_eq!(cfg::build(req).err(), Some(Refusal::MappedArguments));
    });
    // An unmapped one reads the parameters from their slots.
    of(
        "'use strict'; function f(a, b) { a = 2; return arguments; }",
        |req| {
            let c = cfg::build(req).unwrap();
            let i = c
                .insns
                .iter()
                .position(|x| x.opcode == Opcode::CreateUnmappedArguments)
                .unwrap();
            assert!(c.is_live(i, a(0)) && c.is_live(i, a(1)));
        },
    );
    of(PROGRAMS[0], |req| {
        let bad = |bytecode: &[u8], registers: u32| {
            let req = CompileRequest {
                bytecode,
                register_count: registers,
                ..*req
            };
            cfg::build(&req).err()
        };
        assert_eq!(bad(&[], 9), Some(Refusal::Bytecode(0)));
        assert_eq!(bad(&[0xff], 9), Some(Refusal::Bytecode(0)));
        // The code stops before its end; a register that the function does not have.
        let cut = &req.bytecode[..req.bytecode.len() - 1];
        assert!(matches!(
            bad(cut, req.register_count),
            Some(Refusal::Bytecode(_))
        ));
        assert!(matches!(bad(req.bytecode, 0), Some(Refusal::Bytecode(_))));
    });
}

/// Same function, same blocks and liveness.
#[test]
fn the_same_every_time() {
    for src in PROGRAMS {
        each(src, |i, f| {
            let facts = no_facts();
            let req = request(i, f, &facts);
            let text = || format!("{:?}", cfg::build(&req));
            assert_eq!(text(), text());
        });
    }
}
