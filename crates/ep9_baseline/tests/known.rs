//! What a template leaves out because an instruction before it did the same (`templates/block.rs`):
//! the text bytes of each site of 1 opcode in a function.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_facts_and_where_they_end` | for each fact: the sites that are shorter for it, and the sites after each thing that ends it, which are as long as the first one |
//! | `no_proof_of_the_receiver_in_strict_code` | strict code can get a number, and its accesses keep the test; sloppy code and a class constructor get an object |
//! | `a_compare_writes_the_boolean_that_a_way_reads` | the compare of a jump writes the accumulator when an instruction on 1 of the 2 ways reads it |
//! | `a_loop_entry_names_what_the_text_takes_for_true` | the needs of each loop header: the receiver and the contexts that the text behind it no longer tests |
//! | `a_move_into_the_register_ends_the_fact` | the accumulator is not the value of a register that `Mov` wrote after it |

mod common;

use common::{request, unit};
use ep9_baseline::request::flags;
use ep9_baseline::{Arch, CompileRequest, ContextNeed, Control, DataReg, LoopNeeds, translate};
use ep9_bytecode::{Instructions, Opcode};
use ep9_unit::sites::SiteTable;

/// The text bytes in the body of each `ops` instruction of function 1 of `src`, whose flags are
/// `flags`.
fn sizes(src: &str, ops: &[Opcode], arch: Arch, flags: u32) -> Vec<u32> {
    let u = unit(src);
    let r = CompileRequest {
        flags,
        ..request(&u.functions[1], arch, DataReg::Vector)
    };
    sizes_of(&r, ops)
}

/// The text bytes in the body of each `ops` instruction of the function of `r`.
fn sizes_of(r: &CompileRequest<'_>, ops: &[Opcode]) -> Vec<u32> {
    let t = translate(r).expect("translates");
    let table = SiteTable::parse(&t.sites).expect("sites");
    let mut starts: Vec<u32> = table.iter().map(|s| s.0).collect();
    starts.push(t.desc.text.len() as u32);
    starts.sort_unstable();
    Instructions::new(r.bytecode)
        .map(|i| i.expect("decodes"))
        .filter(|i| ops.contains(&i.opcode))
        .map(|i| {
            let pc = table.pc_of(i.offset).expect("a site");
            let end = starts.iter().find(|&&s| s > pc).expect("an end");
            end - pc
        })
        .collect()
}

/// The named accesses with 1 shape, and the context accesses.
const NAMED: &[Opcode] = &[
    Opcode::GetNamedProperty,
    Opcode::GetNamedPropertyStar,
    Opcode::SetNamedProperty,
];
const CONTEXT: &[Opcode] = &[
    Opcode::LdaCurrentContextSlot,
    Opcode::LdaCurrentContextSlotStar,
    Opcode::LdaContextSlot,
    Opcode::LdaContextSlotStar,
    Opcode::StaCurrentContextSlot,
    Opcode::StaContextSlot,
];

#[test]
fn the_facts_and_where_they_end() {
    // The function, the opcodes, the bytes on aarch64 and on x86-64.
    type Row = (
        &'static str,
        &'static [Opcode],
        &'static [u32],
        &'static [u32],
    );
    let rows: &[Row] = &[
        // The receiver: 1 test on each way to an access.
        (
            "a) { this.a; this.b; this.c;",
            NAMED,
            &[52, 44, 44],
            &[84, 65, 65],
        ),
        (
            "a) { this.a = 1; this.b = 2;",
            NAMED,
            &[88, 80],
            &[122, 103],
        ),
        ("a) { this.a;", NAMED, &[52], &[84]),
        (
            "a) { if (a) this.a; this.b; this.c;",
            NAMED,
            &[52, 52, 44],
            &[84, 84, 65],
        ),
        (
            "a) { if (a) this.a; else this.b; this.c;",
            NAMED,
            &[52, 52, 44],
            &[84, 84, 65],
        ),
        (
            "a) { while (a) a = this.a; this.b; this.c;",
            NAMED,
            &[56, 52, 44],
            &[88, 84, 65],
        ),
        (
            "a) { try { this.a; } catch { this.b; } this.c;",
            NAMED,
            &[52, 52, 44],
            &[83, 84, 65],
        ),
        // 2 jumps to 1 place: the proof of the second one is not there for the first one.
        (
            "a) { switch (a) { case 0: break; case 1: this.a; break; default: this.b; } this.c; this.d;",
            NAMED,
            &[52, 52, 52, 44],
            &[84, 84, 84, 65],
        ),
        // The accumulator is a register: no load. A write of the register, and a way from elsewhere.
        ("a) { const b = a.b; b.c;", NAMED, &[56, 52], &[88, 83]),
        (
            "a) { let b = a.b; a = b.c; b.d; a.d;",
            NAMED,
            &[56, 56, 52, 52],
            &[88, 87, 84, 84],
        ),
        ("a, b) { if (a) b = a.b; b.c;", NAMED, &[56, 52], &[87, 84]),
        // A loop head: only the way from before the loop has the value.
        (
            "a) { let t = 0, x = a.b; while (x.c) { a.d = t; }",
            NAMED,
            &[56, 52, 88],
            &[88, 84, 122],
        ),
        // A context: PushContext and PopContext, another context, a slot past the known ones (the first
        // access proves the highest slot of the scope).
        (
            "a) { let c = 1; a = () => c; c + c;",
            CONTEXT,
            &[68, 12, 8],
            &[100, 12, 8],
        ),
        (
            "a) { let c = 1, d = 2; a = () => c + d; c; d; c;",
            CONTEXT,
            &[68, 36, 8, 8, 8],
            &[100, 52, 8, 8, 8],
        ),
        (
            "a) { let c = 1; a = () => c; { let d = c; a = () => d; c; c; d; } c; c;",
            CONTEXT,
            &[68, 40, 68, 8, 8, 8, 40, 8],
            &[100, 56, 100, 8, 8, 8, 56, 8],
        ),
        (
            "a) { let c = 1; a = () => c; if (a) c; c; while (a) { a = c; } c;",
            CONTEXT,
            &[68, 8, 8, 12, 8],
            &[100, 8, 8, 12, 8],
        ),
        (
            "a) { let c = 1; a = () => c; c; while (a) { let d = c; a = () => d; } c;",
            CONTEXT,
            &[68, 8, 40, 68, 40],
            &[100, 8, 56, 100, 56],
        ),
        (
            "a) { let c = 1, d = 2; { let e = 3; a = () => c + d + e; } if (a) d; d; c;",
            CONTEXT,
            &[68, 36, 68, 40, 40, 8],
            &[100, 52, 100, 56, 56, 8],
        ),
        (
            "a) { let c = 1; a = () => c; try { a(); } catch { c; } c;",
            CONTEXT,
            &[68, 40, 8],
            &[100, 56, 8],
        ),
        // The first context access of a way proves the slot of the other ways too; a loop head has only
        // what the way before it has.
        (
            "a) { let c = 1, d = 2; a = () => c + d; while (a) { let e = 3; a = () => e; if (e) c; else d; }",
            CONTEXT,
            &[68, 36, 68, 8, 40, 40],
            &[100, 52, 100, 8, 56, 56],
        ),
        // `x & n` before a ToBoolean jump, and its result where something reads it. A result of a bit
        // operator is an int32: 1 test less for the next one, and for the jump.
        (
            "a) { if (a & 4) return 1; return 2;",
            &[Opcode::BitwiseAndSmi, Opcode::JumpIfToBooleanFalse],
            &[20, 8],
            &[27, 13],
        ),
        (
            "a) { return a & 4 || a;",
            &[Opcode::BitwiseAndSmi, Opcode::JumpIfToBooleanTrue],
            &[24, 8],
            &[26, 9],
        ),
        (
            "a) { return (a | 0) >> 1 & 3 | 0;",
            &[
                Opcode::BitwiseOrSmi,
                Opcode::ShiftRightSmi,
                Opcode::BitwiseAndSmi,
            ],
            &[12, 8, 4, 12],
            &[16, 20, 10, 16],
        ),
        // A ToBoolean jump on another value: to the target for true, and for false.
        (
            "a) { if (a) return 1; return 2;",
            &[Opcode::JumpIfToBooleanFalse],
            &[36],
            &[54],
        ),
        (
            "a, b) { if (a || b) return 1; return 2;",
            &[Opcode::JumpIfToBooleanTrue],
            &[40],
            &[59],
        ),
        // A constant before a compare that jumps is an immediate, and the load of the left operand is the
        // text of its instruction; not for a result that is read.
        (
            "a) { if (a === 5) return 1; return 2;",
            &[Opcode::LdaSmi, Opcode::TestEqualStrict],
            &[4, 20, 8, 8],
            &[4, 26, 9, 9],
        ),
        (
            "a) { return a === 5;",
            &[Opcode::LdaSmi, Opcode::TestEqualStrict],
            &[8, 32],
            &[9, 43],
        ),
        // A compare with no jump after it, with a jump, and before a jump that is not its own.
        (
            "a, b) { return a < b;",
            &[Opcode::TestLessThan],
            &[36],
            &[46],
        ),
        (
            "a, b) { if (a < b) return 1; return 2;",
            &[Opcode::TestLessThan],
            &[28],
            &[32],
        ),
        (
            "a, b) { return a < b && b;",
            &[Opcode::TestLessThan],
            &[36],
            &[46],
        ),
        (
            "a, b) { return a < b || a;",
            &[Opcode::TestLessThan],
            &[36],
            &[46],
        ),
        // A constant is an int32: 1 test less.
        (
            "a, b) { return a < 1;",
            &[Opcode::TestLessThan],
            &[32],
            &[43],
        ),
        (
            "a, b) { return a < (b ? 1 : a);",
            &[Opcode::TestLessThan],
            &[36],
            &[46],
        ),
    ];
    let mut got = Vec::new();
    for &(src, ops, ..) in rows {
        let src = format!("function f({src} }}");
        got.push([Arch::A64, Arch::X64].map(|arch| sizes(&src, ops, arch, 0)));
    }
    let want: Vec<_> = rows.iter().map(|r| [r.2.to_vec(), r.3.to_vec()]).collect();
    for (row, (got, want)) in rows.iter().zip(got.iter().zip(&want)) {
        assert_eq!(got, want, "{} (aarch64, x86-64)", row.0);
    }
}

#[test]
fn no_proof_of_the_receiver_in_strict_code() {
    let rows = [
        "a) { this.a; this.b; this.c; }",
        "a) { this.a; while (a) this.b; this.c; }",
    ];
    // The accesses that have no test of the receiver, in bytecode order.
    let proven = |src: &str, flags: u32| {
        let src = format!("function f({src}");
        let [a64, x64] = [Arch::A64, Arch::X64].map(|arch| -> Vec<bool> {
            let all = sizes(&src, NAMED, arch, flags);
            let most = all.iter().max().copied().expect("an access");
            all.iter().map(|&n| n + 7 < most).collect()
        });
        assert_eq!(a64, x64, "{src} {flags}");
        a64
    };
    let object = [false, true, true];
    let strict = [false; 3];
    for (flags, want) in [
        (0, object),
        (flags::STRICT, strict),
        (flags::STRICT | flags::CLASS_CONSTRUCTOR, object),
    ] {
        for src in rows {
            assert_eq!(proven(src, flags), want, "{src} {flags}");
        }
    }
}

/// The entry of a loop names each fact that the walk has at its header: T0 tests none of them.
#[test]
fn a_loop_entry_names_what_the_text_takes_for_true() {
    let context = |from, depth, slots| ContextNeed { from, depth, slots };
    let needs = |receiver, contexts: &[ContextNeed]| LoopNeeds {
        receiver,
        contexts: contexts.to_vec(),
    };
    let none = || needs(false, &[]);
    let rows = [
        ("while (a) a--;", 0, vec![none()]),
        // The receiver: an access before the loop, one in the loop only, strict code.
        ("this.a; while (a) this.b;", 0, vec![needs(true, &[])]),
        (
            "while (a) this.b; this.c; while (a) this.d;",
            0,
            vec![none(), needs(true, &[])],
        ),
        ("this.a; while (a) this.b;", flags::STRICT, vec![none()]),
        // The current context, with the highest slot of the function; an outer one, by the register that holds it;
        // the contexts of the functions around this one, some hops out.
        (
            "let c = 1, d = 2; a = () => c + d; while (a) d;",
            0,
            vec![needs(false, &[context(None, 0, 2)])],
        ),
        (
            "let c = 1, d = 2; { let e = 3; a = () => c + d + e; c; while (a) { d; e; } }",
            0,
            vec![needs(false, &[context(None, 0, 1), context(Some(1), 0, 2)])],
        ),
        (
            "let e = 1; a = () => e; x; while (a) y;",
            0,
            vec![needs(false, &[context(None, 0, 1), context(Some(0), 0, 2)])],
        ),
        (
            "w; x; while (a) y;",
            0,
            vec![needs(false, &[context(None, 0, 1), context(Some(0), 1, 2)])],
        ),
        // A body that changes the current context, and a loop behind a handler.
        (
            "let c = 1; a = () => c; while (a) { let d = c; a = () => d; }",
            0,
            vec![none()],
        ),
        (
            "let c = 1; a = () => c; try { a(); } catch { while (a) c; }",
            0,
            vec![none()],
        ),
    ];
    for (body, flags, want) in rows {
        let u = unit(&format!(
            "function h(x, y) {{ return function g(w) {{ return function f(a) {{ {body} }}; }}; }}"
        ));
        for arch in [Arch::A64, Arch::X64] {
            let r = CompileRequest {
                flags,
                control: Control::Threaded,
                ..request(&u.functions[3], arch, DataReg::Vector)
            };
            let t = translate(&r).expect("translates");
            let got: Vec<_> = t.loops.iter().map(|l| l.needs.clone()).collect();
            assert_eq!(got, want, "{body} {flags} {arch:?}");
        }
    }
}

/// The text bytes of the `op` instruction of the bytecode `code`, which the front end does not make in
/// this form.
fn size_in(code: &[u8], op: Opcode, arch: Arch) -> u32 {
    let u = unit("function f(a, b) { return a; }");
    let mut r = request(&u.functions[1], arch, DataReg::Vector);
    r.bytecode = code;
    sizes_of(&r, &[op])[0]
}

/// The parameters of `f` in [`size_in`], as register operands.
const A: u8 = -2i8 as u8;
const B: u8 = -3i8 as u8;

#[test]
fn a_compare_writes_the_boolean_that_a_way_reads() {
    use Opcode as O;
    // The compare, `JumpIfTrue`, and the 2 ways: `Return` alone reads the boolean.
    let code = |next: &[O], target: &[O]| {
        let to = 2 + next.len() as u8;
        let mut b = vec![O::TestLessThan as u8, A, 0, O::JumpIfTrue as u8, to];
        b.extend(next.iter().chain(target).map(|&op| op as u8));
        b
    };
    let (reads, writes) = (&[O::Return][..], &[O::LdaZero, O::Return][..]);
    for arch in [Arch::A64, Arch::X64] {
        let size = |next, target| size_in(&code(next, target), O::TestLessThan, arch);
        let least = size(writes, writes);
        for (next, target) in [(reads, writes), (writes, reads), (reads, reads)] {
            assert!(size(next, target) > least, "{arch:?} {next:?} {target:?}");
        }
    }
}

#[test]
fn a_move_into_the_register_ends_the_fact() {
    use Opcode as O;
    // `b` = the accumulator, then a load from `b`: with a move into `a`, and into `b`.
    let code = |to: u8| {
        let mut code = vec![O::Star as u8, B, O::Mov as u8, A, to];
        code.extend([O::GetNamedProperty as u8, B, 0, 0, O::Return as u8]);
        code
    };
    // Only x86-64 has another size: on aarch64 the load and the move of a register have 4 bytes.
    let [kept, ended] = [A, B].map(|to| size_in(&code(to), O::GetNamedProperty, Arch::X64));
    assert!(kept < ended, "{kept} {ended}");
}
