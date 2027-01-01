//! T1 S6, static: the inline int32 paths and the inline named load in the text.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_run_programs_hold_each_inline_opcode` | each class I opcode is in a program that the run tests compare with T0 |
//! | `a_fused_compare_keeps_the_plain_jump` | a compare with a `JumpIf` after it ends with its own jump (rule CB-1), and the `JumpIf` keeps its site and its plain template (CB-2) |
//! | `no_fusion_under_count` | a counted translation, and one with the test leave at the jump, has the 2 plain templates (CB-3) |
//! | `r15_no_store_through_the_data_register` | H38 R15: no aarch64 load or store of the corpus text but a 64-bit `ldr` has the data register as its base (the op of a store with that base is an error: `ops_golden.rs`) |
//! | `the_site_sizes` | the text bytes of 1 site of each inline form and of the call form: a change of the size shows |
//! | `the_size_of_the_prototype_part` | the same for the part of the shared load routine for a prototype field and a missing property; with no `ProtoFacts` there is none |
//! | `the_site_sizes_with_their_blocks` | the text bytes of 1 site of each kind of head 2 with all its cold blocks, without the shared routines that it calls (`shared.rs`) |
//! | `a_far_cell_takes_the_family_entry` | a slot past the reach of the data register keeps the call form, and the last slot in reach finalizes (rule I-4): a named load, a global load, a keyed store, the double path of a sum |
//! | `the_site_cap` | the sites past `IcFacts::sites_max` keep the call form (rule I-5): the same 4 kinds, with a keyed load |
//! | `a_sub_smi_of_the_least_int32_is_class_f` | `SubSmi` adds the negated value, so a value with no negation keeps the call form |

mod common;

use common::{
    ASYNC_SWITCH, BIT_OPERANDS, CONSTRUCT_WAYS, CONTEXT_LOADS, CORPUS, GLOBAL_LOADS, IC_CELL_MAX,
    IC_SITES_MAX, IC_STATES, IC_STORES, INSTANCE_OF, INT32, INT32_DIVIDE, Jit, KEYED_ELEMENTS,
    NUMBER_EDGES, T1_UNBLOCK, Unit, request, unit,
};
use ep9_baseline::ops::{self, R};
use ep9_baseline::{
    Arch, Class, Control, DataReg, OFF_IN_REGISTER, TextClass, Translation, class_of, translate,
};
use ep9_bytecode::{Instructions, Opcode};
use ep9_masm::{finalize_jit, finalize_unit};
use ep9_unit::sites::SiteTable;

/// Each opcode with an inline path is in a program that runs against T0 in `t1_ic.rs` (the
/// head 2 programs, or the 2 of head 1) or in `t1_shared.rs` of `ep9_cli`, but 5 of T1 S4 that the front end makes in few
/// places (generators, lookup slots, optional calls).
#[test]
fn the_run_programs_hold_each_inline_opcode() {
    let mut used = std::collections::HashSet::new();
    for src in [
        INT32,
        IC_STATES,
        IC_STORES,
        CONTEXT_LOADS,
        KEYED_ELEMENTS,
        NUMBER_EDGES,
        GLOBAL_LOADS,
        ASYNC_SWITCH,
        T1_UNBLOCK,
        BIT_OPERANDS,
        INT32_DIVIDE,
        INSTANCE_OF,
        CONSTRUCT_WAYS,
    ] {
        for f in &unit(src).functions {
            used.extend(Instructions::new(&f.bytecode).map(|i| i.expect("decodes").opcode as u8));
        }
    }
    // ES module opcodes (e.g. `LdaModuleVariable`, exercised in `ep9_cli/tests/t1_unblock.rs`).
    let module_unit =
        ep9_frontend::compile_module("export let x = 1; export function get() { return x; }")
            .expect("module compiles");
    for f in &module_unit.functions {
        used.extend(Instructions::new(&f.bytecode).map(|i| i.expect("decodes").opcode as u8));
    }
    let rare = [
        Opcode::LdaCurrentFunction,
        Opcode::LdaNewTarget,
        Opcode::JumpIfNull,
        Opcode::JumpIfNotNull,
        Opcode::JumpIfNotUndefined,
    ];
    let absent: Vec<Opcode> = (0..=u8::MAX)
        .filter_map(Opcode::from_u8)
        .filter(|&op| matches!(class_of(op), Class::Inline(_)) && !used.contains(&(op as u8)))
        .filter(|op| !rare.contains(op))
        .collect();
    assert!(absent.is_empty(), "no run program has {absent:?}");
}

#[test]
fn a_sub_smi_of_the_least_int32_is_class_f() {
    let u = unit("function f(a) { return a - 1; }");
    let code = |v: i32| {
        let mut b = vec![Opcode::ExtraWide as u8, Opcode::SubSmi as u8];
        b.extend(v.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.push(Opcode::Return as u8);
        b
    };
    for arch in [Arch::A64, Arch::X64] {
        for (v, inline) in [(i32::MIN, 0), (i32::MIN + 1, 1), (i32::MAX, 1), (-1, 1)] {
            let bytecode = code(v);
            let mut r = request(&u.functions[1], arch, DataReg::Vector);
            r.bytecode = &bytecode;
            let s = translate(&r).expect("translates").share;
            assert_eq!((s.inline, s.family), (inline, 1 - inline), "{arch:?} {v}");
        }
    }
}

/// The text of the function `src` (unit form, as the JIT form) and the pcs of its first compare
/// and of the `JumpIf` after it.
fn compare_and_jump(src: &str, arch: Arch, count: bool, leave_at_jump: bool) -> (Vec<u8>, usize) {
    let u = unit(src);
    let f = &u.functions[1];
    let mut insns = Instructions::new(&f.bytecode).map(|i| i.expect("decodes"));
    insns
        .find(|i| i.opcode == Opcode::TestLessThan)
        .expect("a compare");
    let jump = insns.next().expect("an instruction after it");
    assert!(
        matches!(jump.opcode, Opcode::JumpIfFalse | Opcode::JumpIfTrue),
        "{src}: {:?}",
        jump.opcode
    );
    let mut r = request(f, arch, DataReg::Vector);
    r.count = count;
    r.tests.leave_at = leave_at_jump.then_some(jump.offset);
    let t = translate(&r).expect("translates");
    let text = finalize_unit(&t.desc, &Unit).expect("finalizes");
    let sites = SiteTable::parse(&t.sites).expect("sites");
    let at = sites.pc_of(jump.offset).expect("the jump has its site");
    (text.text().to_vec(), at as usize)
}

/// True if the instruction before `at` is the direct jump (`b` / `jmp rel32`).
fn ends_with_a_jump(arch: Arch, text: &[u8], at: usize) -> bool {
    match arch {
        Arch::A64 => {
            let w = u32::from_le_bytes(text[at - 4..at].try_into().expect("a word"));
            w >> 26 == 0b00_0101
        }
        Arch::X64 => text[at - 5] == 0xe9,
    }
}

const JUMPS: [&str; 2] = [
    "function f(a, b) { if (a < b) return 1; return 2; }",
    "function f(a, b) { if (!(a < b)) return 1; return 2; }",
];

#[test]
fn a_fused_compare_keeps_the_plain_jump() {
    for arch in [Arch::A64, Arch::X64] {
        for src in JUMPS {
            let (text, at) = compare_and_jump(src, arch, false, false);
            assert!(ends_with_a_jump(arch, &text, at), "{src} {arch:?}");
            // The plain template starts with the compare of the accumulator with the boolean.
            let l = common::layout().values;
            let starts = [l.true_, l.false_].map(|v| {
                let mut o = ops::new(arch);
                o.cmp_imm(R::Acc, v).expect("cmp");
                o.into_asm().finish().expect("finish").text
            });
            assert!(
                starts.iter().any(|s| text[at..].starts_with(s)),
                "{src} {arch:?}: the JumpIf has its plain template"
            );
        }
    }
}

#[test]
fn no_fusion_under_count() {
    for arch in [Arch::A64, Arch::X64] {
        for src in JUMPS {
            for (count, leave) in [(true, false), (false, true)] {
                let (text, at) = compare_and_jump(src, arch, count, leave);
                assert!(!ends_with_a_jump(arch, &text, at), "{src} {arch:?} {count}");
            }
        }
    }
}

#[test]
fn r15_no_store_through_the_data_register() {
    let mut loads = 0;
    for src in CORPUS {
        let u = unit(src);
        for f in &u.functions {
            for control in [Control::Nested, Control::Threaded] {
                let mut r = request(f, Arch::A64, DataReg::Vector);
                r.control = control;
                let t = translate(&r).expect("translates");
                let text = finalize_unit(&t.desc, &Unit).expect("finalizes");
                for (i, w) in text.text().chunks(4).enumerate() {
                    let w = u32::from_le_bytes(w.try_into().expect("a word"));
                    // The load and store group (bit 27 set, bit 25 clear) with base x27. The
                    // text holds no data words.
                    if w & 0x0a00_0000 == 0x0800_0000 && (w >> 5) & 31 == 27 {
                        assert_eq!(w & 0xffc0_0000, 0xf940_0000, "{src}: {w:#x} at {}", 4 * i);
                        loads += 1;
                    }
                }
            }
        }
    }
    assert!(loads > 0, "the corpus has loads through the data register");
}

/// The text bytes from the first instruction `op` of the one function in `src` to the next
/// instruction (its inline path; the miss block is not in it).
fn site_size(src: &str, op: Opcode, arch: Arch, sites_max: u32) -> u32 {
    let u = unit(src);
    let f = &u.functions[1];
    let insn = Instructions::new(&f.bytecode)
        .map(|i| i.expect("decodes"))
        .find(|i| i.opcode == op)
        .unwrap_or_else(|| panic!("{src}: no {op:?}"));
    let mut r = request(f, arch, DataReg::Vector);
    r.layout.ic.sites_max = sites_max;
    let t = translate(&r).expect("translates");
    let sites = SiteTable::parse(&t.sites).expect("sites");
    let pc = sites.pc_of(insn.offset).expect("a site");
    // The next site in the text: the jump after a compare can be in a cold block.
    let next = sites.iter().map(|s| s.0).filter(|&at| at > pc).min();
    next.expect("a next site") - pc
}

#[test]
fn the_site_sizes() {
    use Opcode as O;
    let load = "function f(o) { return o.a; }";
    // The name, the source, the op, the sites limit, the bytes on aarch64 and on x86-64.
    let row = |name, src, op, max, a64, x64| (name, src, op, max, a64, x64);
    let rows = [
        row("named load", load, O::GetNamedProperty, 1, 52, 84),
        row(
            "named load, Star form",
            "function f(o) { const x = o.a; return x; }",
            O::GetNamedPropertyStar,
            1,
            56,
            88,
        ),
        row("the call form", load, O::GetNamedProperty, 0, 28, 33),
        row(
            "named store",
            "function f(o, v) { o.a = v; }",
            O::SetNamedProperty,
            1,
            88,
            122,
        ),
        row(
            "a - b",
            "function f(a, b) { return a - b; }",
            O::Sub,
            1,
            32,
            49,
        ),
        row(
            "a ^ b",
            "function f(a, b) { return a ^ b; }",
            O::BitwiseXor,
            1,
            28,
            29,
        ),
        row(
            "a >>> 1",
            "function f(a) { return a >>> 1; }",
            O::ShiftRightLogicalSmi,
            1,
            20,
            36,
        ),
        row(
            "a | 0",
            "function f(a) { return a | 0; }",
            O::BitwiseOrSmi,
            1,
            12,
            16,
        ),
        row(
            "a > b",
            "function f(a, b) { return a > b; }",
            O::TestGreaterThan,
            1,
            36,
            46,
        ),
        row(
            "a > b with the jump",
            "function f(a, b) { if (a > b) return 1; return 2; }",
            O::TestGreaterThan,
            1,
            28,
            32,
        ),
    ];
    let got: Vec<_> = rows
        .iter()
        .map(
            |&(name, src, op, max, _, _): &(&str, &str, Opcode, u32, u32, u32)| {
                let size = |arch| site_size(src, op, arch, max);
                (name, size(Arch::A64), size(Arch::X64))
            },
        )
        .collect();
    let want: Vec<_> = rows
        .iter()
        .map(|&(name, _, _, _, a, x)| (name, a, x))
        .collect();
    assert_eq!(got, want, "(name, aarch64, x86-64)");
}

#[test]
fn the_size_of_the_prototype_part() {
    let u = unit("function f(o) { return o.a; }");
    for (arch, want) in [(Arch::A64, 108), (Arch::X64, 158)] {
        let size = |on: bool| {
            let mut r = request(&u.functions[1], arch, DataReg::Vector);
            if !on {
                r.layout.ic.proto = None;
            }
            let t = translate(&r).expect("translates");
            finalize_unit(&t.desc, &Unit)
                .expect("finalizes")
                .text()
                .len()
        };
        assert_eq!(size(true) - size(false), want, "{arch:?}");
    }
}

/// The text bytes of the first `op` of the one function in `src`, with each cold block that has
/// its bytecode offset in the site table.
fn site_text(src: &str, op: Opcode, arch: Arch) -> u32 {
    let u = unit(src);
    let f = &u.functions[1];
    let insn = Instructions::new(&f.bytecode)
        .map(|i| i.expect("decodes"))
        .find(|i| i.opcode == op)
        .unwrap_or_else(|| panic!("{src}: no {op:?}"));
    let t = translate(&request(f, arch, DataReg::Vector)).expect("translates");
    let text = finalize_unit(&t.desc, &Unit).expect("finalizes");
    let sites: Vec<_> = SiteTable::parse(&t.sites).expect("sites").iter().collect();
    let ends = sites[1..].iter().map(|s| s.0);
    sites
        .iter()
        .zip(ends.chain([text.text().len() as u32]))
        .filter(|&(&(_, off), _)| off == insn.offset)
        .map(|(&(pc, _), end)| end - pc)
        .sum()
}

#[test]
fn the_site_sizes_with_their_blocks() {
    use Opcode as O;
    // The name, the source, the op, the bytes on aarch64 and on x86-64.
    let rows = [
        (
            "a context slot",
            "function f() { let c = 1; const g = () => c++; return c; }",
            O::LdaCurrentContextSlot,
            8,
            8,
        ),
        (
            "a - b",
            "function f(a, b) { return a - b; }",
            O::Sub,
            212,
            330,
        ),
        (
            "a > b",
            "function f(a, b) { return a > b; }",
            O::TestGreaterThan,
            160,
            215,
        ),
        (
            "a == null",
            "function f(a) { return a == null; }",
            O::TestEqual,
            104,
            143,
        ),
        (
            "a[i]",
            "function f(a, i) { return a[i]; }",
            O::GetKeyedProperty,
            288,
            377,
        ),
        (
            "a[i] = v",
            "function f(a, i, v) { a[i] = v; }",
            O::SetKeyedProperty,
            380,
            502,
        ),
        (
            "o.a = v",
            "function f(o, v) { o.a = v; }",
            O::SetNamedProperty,
            208,
            282,
        ),
        (
            "a global",
            "function f() { return ga; }",
            O::LdaGlobal,
            248,
            303,
        ),
        (
            "if (a)",
            "function f(a) { if (a) return 1; return 2; }",
            O::JumpIfToBooleanFalse,
            100,
            136,
        ),
        (
            "a / b",
            "function f(a, b) { return a / b; }",
            O::Div,
            236,
            377,
        ),
        (
            "a / 4",
            "function f(a) { return a / 4; }",
            O::DivSmi,
            220,
            365,
        ),
        (
            "a % b",
            "function f(a, b) { return a % b; }",
            O::Mod,
            80,
            112,
        ),
        (
            "a % 8",
            "function f(a) { return a % 8; }",
            O::ModSmi,
            60,
            78,
        ),
        (
            "a % 10",
            "function f(a) { return a % 10; }",
            O::ModSmi,
            76,
            103,
        ),
    ];
    let got = rows.map(|(name, src, op, _, _)| {
        let size = |arch| site_text(src, op, arch);
        (name, size(Arch::A64), size(Arch::X64))
    });
    let want = rows.map(|(name, _, _, a, x)| (name, a, x));
    assert_eq!(got, want, "(name, aarch64, x86-64)");
}

/// The cold blocks and instruction starts in the site table of `t`.
fn site_rows(t: &Translation) -> u32 {
    SiteTable::parse(&t.sites).expect("sites").len() as u32
}

#[test]
fn a_far_cell_takes_the_family_entry() {
    use Opcode as O;
    let u = unit("function f(o) { return o.a; }");
    let code = |op: Opcode, operands: &[i32], slot: u32| {
        let mut b = vec![O::ExtraWide as u8, op as u8];
        b.extend(operands.iter().flat_map(|v| v.to_le_bytes()));
        b.extend(slot.to_le_bytes());
        b.push(O::Return as u8);
        b
    };
    // The key word of a slot is IC word 2 * slot, its value word the next one. The site reads
    // the value word, but a keyed store: it reads the key word only. Then the class of the call
    // form. A sum keeps its int32 path (`None`): it has no double block.
    let (value, key) = ((IC_CELL_MAX - 1) / 2, IC_CELL_MAX / 2);
    let family = Some((1, 0));
    for (op, operands, last, far) in [
        (O::GetNamedProperty, &[-2, 0][..], value, family),
        (O::LdaGlobal, &[0], value, family),
        (O::SetNamedProperty, &[-2, 0], value, family),
        (O::DefineNamedOwnProperty, &[-2, 0], value, family),
        (O::SetKeyedProperty, &[-2, -2], key, Some((0, 1))),
        (O::Add, &[-2], value, None),
    ] {
        for arch in [Arch::A64, Arch::X64] {
            let blocks = [
                (0, true),
                (last, true),
                (last + 1, false),
                (u32::MAX, false),
            ]
            .map(|(slot, near)| {
                let what = format!("{op:?} {arch:?} {slot}");
                let bytecode = code(op, operands, slot);
                let mut r = request(&u.functions[1], arch, DataReg::Vector);
                r.bytecode = &bytecode;
                let t = translate(&r).expect("translates");
                let s = t.share;
                let want = match far {
                    Some((family, step)) if !near => (0, family, step),
                    _ => (1, 0, 0),
                };
                assert_eq!((s.inline, s.family, s.step), want, "{what}");
                finalize_jit(&t.desc, &Jit { at: 0x4000 })
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                site_rows(&t)
            });
            if far.is_none() {
                let [a, b, c, d] = blocks;
                // The double block, and the block of an overflow.
                assert_eq!((a, b, c, d), (a, a, a - 2, a - 2), "{op:?} {arch:?}");
            }
        }
    }
}

#[test]
fn the_site_cap() {
    use Opcode as O;
    let n = IC_SITES_MAX + 40;
    type Row = (&'static str, fn(u32) -> String, &'static [Opcode]);
    let rows: [Row; 6] = [
        (
            "o",
            |i| format!("o.p{i}"),
            &[O::GetNamedProperty, O::GetNamedPropertyStar],
        ),
        ("o", |i| format!("(o.p{i} = 1)"), &[O::SetNamedProperty]),
        ("", |_| "ga".into(), &[O::LdaGlobal]),
        ("", |_| "(ga = 1)".into(), &[O::StaGlobal]),
        ("a, i", |_| "a[i]".into(), &[O::GetKeyedProperty]),
        ("a, i", |_| "(a[i] = 1)".into(), &[O::SetKeyedProperty]),
    ];
    for (params, site, ops) in rows {
        let list: Vec<_> = (0..n).map(site).collect();
        let u = unit(&format!(
            "function f({params}) {{ return [{}]; }}",
            list.join(", ")
        ));
        let f = &u.functions[1];
        let found = Instructions::new(&f.bytecode)
            .filter(|i| ops.contains(&i.as_ref().expect("decodes").opcode))
            .count() as u32;
        assert_eq!(found, n, "{ops:?}");
        for arch in [Arch::A64, Arch::X64] {
            // A site past the cap has another class.
            let inline = |sites_max: u32| {
                let mut r = request(f, arch, DataReg::Vector);
                r.layout.ic.sites_max = sites_max;
                translate(&r).expect("translates").share.inline
            };
            // (With a cap of 0 the stores into the literal are steps too: that layout has no records.)
            let none = inline(1) - 1;
            assert_eq!(inline(7) - none, 7, "{ops:?} {arch:?}");
            assert_eq!(
                inline(IC_SITES_MAX) - none,
                IC_SITES_MAX,
                "{ops:?} {arch:?}"
            );
            assert_eq!(inline(u32::MAX) - none, n, "{ops:?} {arch:?}");
        }
    }
}

/// The text bytes by class ([`ep9_baseline::Share::text`]): 1 named load has its site, its miss
/// block and its other cold blocks in its own row.
#[test]
fn head_3b_the_text_by_class() {
    use TextClass as C;
    let src = "function f(o, a, i) { if (o.a) return a[i] - 1; return f(o.b); }";
    let u = unit(src);
    for arch in [Arch::A64, Arch::X64] {
        let t = translate(&request(&u.functions[1], arch, DataReg::Vector)).expect("translates");
        let (sites, text) = (t.share.sites, t.share.text);
        let row = |c: C| (sites[c as usize], text[c as usize].map(|n| n > 0));
        let all = [true; 3];
        assert_eq!(row(C::Load), (2, all), "{arch:?}");
        assert_eq!(row(C::Keyed), (1, all));
        // The third part: the block of an int32 and a string. There is no miss.
        assert_eq!(row(C::Truth), (1, [true, false, true]));
        // The third part: the block of an overflow and of a double.
        assert_eq!(row(C::Number), (1, all));
        assert_eq!(row(C::Call), (1, [true, false, true]));
        assert_eq!(row(C::Store), (0, [false; 3]));
        assert_eq!(row(C::Context), (0, [false; 3]));
    }
}

/// The shared tail of a step result 0: a function has 1, its 1 table call takes the offset from
/// the register, and the rows of the site table give the sizes of a class F site (the site, its
/// way to the tail), of the miss block of a named load, and of the tail (the last row). In form T that
/// block also has the way to the shared part of the accessors, which has 1 more table call of that kind.
#[test]
fn head_3b_the_shared_tail() {
    let u = unit("function f(a, b, o) { const x = a ** b; return o.x; }");
    let f = &u.functions[1];
    let off = |op: Opcode| {
        let mut all = Instructions::new(&f.bytecode).map(|i| i.expect("decodes"));
        all.find(|i| i.opcode == op).expect("the opcode").offset
    };
    let rt = common::layout().rt;
    for (arch, control, entry, want) in [
        (Arch::A64, Control::Nested, rt.run_t0, [28, 8, 36, 28]),
        (Arch::A64, Control::Threaded, rt.unwind, [28, 8, 64, 36]),
        (Arch::X64, Control::Nested, rt.run_t0, [33, 10, 43, 31]),
        (Arch::X64, Control::Threaded, rt.unwind, [33, 10, 85, 51]),
    ] {
        let mut r = request(f, arch, DataReg::Vector);
        r.control = control;
        let t = translate(&r).expect("translates");
        let calls = t.calls.iter().filter(|c| c.off == OFF_IN_REGISTER);
        let calls: Vec<_> = calls.map(|c| c.entry).collect();
        let threaded = control == Control::Threaded;
        let shared = threaded.then_some(rt.access_frame);
        let all: Vec<_> = shared.into_iter().chain([entry]).collect();
        assert_eq!(calls, all, "{arch:?}: 1 tail");
        // The load has 2 jumps in form T: a case that is no field, and a miss that `access_push` leaves at 0.
        let jumps = 2 + usize::from(threaded);
        assert_eq!(t.tail_jumps.len(), jumps, "{arch:?}: {:?}", t.tail_jumps);
        // The instruction before each jump sets the offset: `movz x2, #off`, `mov edx, off`.
        for &(at, off) in &t.tail_jumps {
            let at = at as usize;
            let word = u32::from_le_bytes(t.desc.text[at - 4..at].try_into().expect("4 bytes"));
            let set = match arch {
                Arch::A64 => word >> 5 & 0xffff,
                Arch::X64 => word,
            };
            assert!(
                off > 0 && set == off,
                "{arch:?}: the jump at {at}: {set}, not {off}"
            );
        }
        let table = SiteTable::parse(&t.sites).expect("sites");
        let rows: Vec<(u32, u32)> = table.iter().collect();
        let end = t.desc.text.len() as u32;
        let size = |i: usize| rows.get(i + 1).map_or(end, |r| r.0) - rows[i].0;
        let nth = |off: u32, n: usize| {
            let mut of = (0..rows.len()).filter(|&i| rows[i].1 == off);
            of.nth(n).expect("the row")
        };
        let (step, load) = (off(Opcode::Exp), off(Opcode::GetNamedProperty));
        // The miss block is the one with the second jump to the tail.
        let miss = rows.partition_point(|r| r.0 <= t.tail_jumps[1].0) - 1;
        assert_eq!(rows[miss].1, load);
        let got = [nth(step, 0), nth(step, 1), miss, rows.len() - 1].map(size);
        assert_eq!(got, want, "{arch:?} {control:?}");
    }
}

/// Form T: a load or a store that is no field goes to `access_frame`, with what the routine of the other
/// cases says of it, and a plain miss calls `access_push` in the site. (Each way gives the right result, so no
/// run shows a wrong one: it is only slower.) On aarch64, where a word is an instruction.
#[test]
fn a_case_that_is_no_field_goes_to_access_frame() {
    let rt = common::layout().rt;
    for src in [
        "function f(o) { return o.x; }",
        "function f(o) { o.x(); }",
        "function f(o, v) { o.x = v; }",
    ] {
        let u = unit(src);
        let mut r = request(&u.functions[1], Arch::A64, DataReg::Vector);
        r.control = Control::Threaded;
        let t = translate(&r).expect("translates");
        let code = finalize_unit(&t.desc, &Unit).expect("finalizes");
        let word = |at: u32| {
            let at = at as usize;
            u32::from_le_bytes(code.text()[at..at + 4].try_into().expect("4 bytes"))
        };
        let next_call = |at: u32| t.calls.iter().find(|c| c.ret > at).expect("a call");
        let [case, push] = [0, 1].map(|i| t.tail_jumps[i].0);
        // The block of the case is where the routine comes back: `b.eq done`, `cbz T1, miss`, `adr`,
        // `movz`, `b`. `blr x16` comes before it.
        assert_eq!(word(case - 20), 0xd63f_0200, "{src}: the call");
        assert_eq!(word(case - 16) & 0xff00_001f, 0x5400_0000, "{src}: `b.eq`");
        // `cbz`: the condition has 19 bits, in words. The miss is the next instruction after the jump.
        let mut o = ops::new(Arch::A64);
        let miss = o.asm().new_label();
        o.jz(R::T1, miss).expect("the op");
        for _ in 0..3 {
            o.pad_jc().expect("the op");
        }
        o.bind(miss).expect("the op");
        o.pad_jc().expect("the op");
        let jz = finalize_unit(&o.into_asm().finish().expect("finish"), &Unit).expect("finalizes");
        assert_eq!(
            word(case - 12).to_le_bytes(),
            jz.text()[..4],
            "{src}: `cbz`"
        );
        let call = next_call(case);
        assert_eq!(call.entry, rt.access_push, "{src}: the miss");
        // Its result 0 goes to the shared tail (`cbnz acc`, `adr`, `movz`, `b`).
        assert_eq!(push, call.ret + 12, "{src}");
        assert_eq!(word(call.ret) >> 24, 0xb5, "{src}: `cbnz`");
        // `b label`: 26 bits, in words.
        assert_eq!(word(case) >> 26, 0b00_0101, "{src}: `b`");
        let shared = case.wrapping_add_signed((word(case) << 6).cast_signed() >> 4);
        assert_eq!(next_call(shared).entry, rt.access_frame, "{src}: the case");
    }
}

/// The offset register does not live through the call of `access_frame`. After its 0 the shared tail reads
/// the offset again, or an error that leaves the function would ask for the handler of another place.
#[test]
fn a_0_of_access_frame_reads_the_offset_again() {
    let l = common::layout();
    for (arch, off_slot) in [Arch::A64, Arch::X64].map(|a| (a, i64::from(l.access.offset_slot))) {
        let u = unit("function f(o) { return o.x; }");
        let mut r = request(&u.functions[1], arch, DataReg::Vector);
        r.control = Control::Threaded;
        let t = translate(&r).expect("translates");
        let code = finalize_unit(&t.desc, &Unit).expect("finalizes");
        let mut o = ops::new(arch);
        o.set_off_slot(off_slot).expect("the op");
        let read =
            finalize_unit(&o.into_asm().finish().expect("finish"), &Unit).expect("finalizes");
        let read = read.text();
        let call = t.calls.iter().find(|c| c.entry == l.rt.access_frame);
        let after = &code.text()[call.expect("the call").ret as usize..];
        let n = after.windows(read.len()).filter(|w| *w == read).count();
        assert_eq!(n, 1, "{arch:?}");
    }
}
