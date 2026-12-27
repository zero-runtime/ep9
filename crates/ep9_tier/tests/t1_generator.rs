//! Generator functions in T1 code (`ep9_baseline` `templates/generator.rs`), against T0: the saved
//! registers, the 3 ways to resume, and each way out of the inline steps to `step1`. Form N under the
//! match loop and form T, with and without a collection before each allocation.
//!
//! A frame changes its tier at each instruction here (`Plan::leave_at`): it starts in T1 code, T0 runs
//! it from there to its next suspend or its end, and the next resume starts in T1 code again. So T0
//! resumes what T1 code saved, and the other way round.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::{CompileRequest, Control, DataReg, TestControls, translate};
use ep9_bytecode::{
    CodeKind, FeedbackSlotKind, FunctionBuilder, FunctionFlags, FunctionId, FunctionKind,
    FunctionMeta, HandlerKind, Instructions, Opcode, RuntimeId, UnitBuilder, UnitOptions,
    VerifiedUnit,
};
use ep9_vm::{Dispatch, Feedback, Isolate};
use t1::{HOST, Plan, isolate_of, layout, plan, seen, t0_isolate};

/// The forms of this host: the dispatch and the code.
fn forms() -> Vec<(Dispatch, Control)> {
    let mut all = vec![(Dispatch::Match, Control::Nested)];
    if cfg!(unix) {
        all.push((Dispatch::Sibling, Control::Threaded));
    }
    all
}

fn compile(src: &str) -> VerifiedUnit {
    ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles")
}

/// The text of the completion value of the last unit, or the message of the uncaught exception.
fn run(iso: &mut Isolate, units: &[&VerifiedUnit]) -> Result<String, String> {
    iso.with_cx(|cx| {
        let mut out = String::new();
        for u in units {
            let v = cx.run_script((*u).clone(), "g.js")?;
            out = cx.display(v);
        }
        Ok(out)
    })
    .map_err(|e| e.message)
}

/// What each program starts with: `log` and `take` (the text of an iterator result).
const PRELUDE: &str = "
    var out = '';
    function log(x) { out += x + ','; }
    function take(r) { log((r.done ? 'end ' : '') + r.value); return r.value; }
    function trap(f) { try { return take(f()); } catch (e) { log('threw ' + (e && e.message || e)); } }
";

/// Each program gives a text; `g` is the generator function that has code at its second call.
const PROGRAMS: &[(&str, &str)] = &[
    (
        "next, return and throw at each suspend, with a finally",
        "function* g(a, b) {
             let s = a, i = 0;
             try { for (; i < 4; i++) { const v = yield s + i; s += v === undefined ? 1 : v; } return s; }
             catch (e) { log('caught ' + e); yield -1; return b; }
             finally { log('finally ' + s + ',' + i); if (b === 'over') return 'over'; }
         }
         for (const b of [1, 'over'])
             for (let stop = 0; stop < 6; stop++)
                 for (const how of ['return', 'throw']) {
                     const it = g(stop, b);
                     for (let k = 0; k < stop; k++) trap(() => it.next(k));
                     trap(() => it[how](how + stop)); trap(() => it.next()); trap(() => it.next());
                 }
         out;",
    ),
    (
        "yield*: inner results, return and throw go to the inner one",
        "function* h(n) { try { const v = yield n; log('h got ' + v); yield n + 1; return 'r' + n; }
                          finally { log('h ends'); } }
         function* g(n) { const r = yield* h(n); log('r ' + r); yield* [7, 8]; return r; }
         for (const how of ['next', 'return', 'throw'])
             for (let stop = 0; stop < 5; stop++) {
                 const it = g(stop);
                 for (let k = 0; k < stop; k++) trap(() => it.next(k));
                 trap(() => it[how](how)); trap(() => it.next());
             }
         out;",
    ),
    (
        "for-of, break, spread and destructuring",
        "function* g(n) { let i = 0; try { while (i < n) yield i++; } finally { log('closed at ' + i); } }
         let s = 0;
         for (let k = 0; k < 3; k++) {
             for (const x of g(5)) s += x;
             for (const x of g(5)) { if (x === 3) break; s += x; }
             const [p, q, ...r] = g(6); const [x] = g(3);
             s += p + q + r.length + x + [...g(4)].length + ((a, b, c) => c)(...g(5));
         }
         log(s); out;",
    ),
    (
        "a context that changes, arguments, this and a closure of the frame",
        "const o = { base: 10, *g(a, b = a + 1, ...c) {
             const fs = [];
             for (let i = 0; i < 3; i++) { let x = i * a; fs.push(() => x += b); yield this.base + arguments.length + c.length + x; }
             { let y = 5; yield '' + fs[0]() + fs[1]() + fs[2]() + y; y++; yield y; }
             return '' + fs[0]() + fs[1]() + fs[2]();
         } };
         for (let k = 0; k < 3; k++) { const it = o.g(k, undefined, 1, 2); for (let i = 0; i < 7; i++) take(it.next()); }
         out;",
    ),
    (
        "a throw out of the body, a generator that runs, a generator that ended",
        "function* g(n) { yield 1; if (n) throw 'out ' + n; it.next(); }
         var it;
         for (let k = 0; k < 3; k++) { it = g(k); for (let i = 0; i < 4; i++) trap(() => it.next()); }
         trap(() => g.prototype.next()); trap(() => it.next.call({}));
         out;",
    ),
    (
        "objects that live in the saved registers only",
        "function* g(n) {
             let a = { v: n }, b = '' + n, c = 'c' + n, d = () => a.v;
             for (let i = 0; i < 20; i++) {
                 const t = { i, a }; a = { v: a.v + 1 }; b += i;
                 const got = yield { t, l: b.length, c, d };
                 if (got.x !== i || t.i !== i || d() !== a.v) throw 'lost at ' + i;
             }
             return b;
         }
         let s = 0, last;
         for (let k = 0; k < 2; k++) {
             const its = [g(k), g(k + 1), g(k + 2)];
             for (let i = 0; i <= 20; i++) for (let j = 0; j < 3; j++) {
                 const r = its[j].next({ x: i - 1, pad: [i, j] });
                 if (r.done) last = r.value; else s += r.value.l + r.value.t.a.v + r.value.d();
             }
         }
         log(s); log(last); out;",
    ),
];

/// Runs `src` with each form of T1 code, and the 2 of them again under GC stress. Each function got
/// code but the script.
fn assert_same(name: &str, src: &str, gc: bool, change: impl Fn(&mut Plan)) {
    let unit = compile(src);
    plan(None);
    let want = run(&mut t0_isolate(), &[&unit]);
    for (dispatch, control) in forms() {
        for gc_stress in [false, true] {
            if gc_stress && !gc {
                continue;
            }
            let mut p = Plan {
                control,
                count: false,
                ..Plan::default()
            };
            change(&mut p);
            plan(Some(p));
            let got = run(
                &mut isolate_of(dispatch, Feedback::FULL, gc_stress),
                &[&unit],
            );
            let offers = seen();
            plan(None);
            assert_eq!(got, want, "{name}: {control:?}, GC stress {gc_stress}");
            let bad: Vec<_> = offers.iter().filter(|s| s.result.is_err()).collect();
            assert!(bad.iter().all(|s| s.function_id == 0), "{name}: {bad:?}");
            assert!(offers.len() > 1, "{name}: {offers:?}");
        }
    }
    assert!(want.is_ok(), "{name}: {want:?}");
}

/// `f` on a thread with a large native stack: with no optimization a handler of the sibling dispatch is a
/// real call, and the frames of a nested resume are large.
fn on_a_large_stack(f: fn()) {
    let thread = std::thread::Builder::new().stack_size(256 << 20);
    if let Err(p) = thread.spawn(f).expect("a thread").join() {
        std::panic::resume_unwind(p);
    }
}

fn source(program: &str) -> String {
    format!("{PRELUDE}{program}")
}

#[test]
fn generators_match_t0() {
    on_a_large_stack(|| {
        for (name, program) in PROGRAMS {
            assert_same(name, &source(program), true, |_| {});
        }
    });
}

/// T0 goes on from each instruction of the generator function: it suspends for T1 code, and it reads
/// what T1 code saved.
#[test]
fn a_frame_changes_its_tier_at_each_instruction() {
    on_a_large_stack(tier_changes);
}

fn tier_changes() {
    for (name, program) in &PROGRAMS[..5] {
        let src = source(program);
        let unit = compile(&src);
        for (id, f) in unit.functions.iter().enumerate() {
            if !f.flags.contains(FunctionFlags::GENERATOR) {
                continue;
            }
            for insn in Instructions::new(&f.bytecode) {
                let off = insn.expect("decodes").offset;
                assert_same(&format!("{name}, {id} at {off}"), &src, false, |p| {
                    (p.leave_at, p.leave_in) = (Some(off), Some(id as u32));
                });
            }
        }
    }
}

/// The class of the 3 steps in the text of `src`'s function 1: `[inline, step]`.
fn classes(src: &str, control: Control) -> [u32; 2] {
    let unit = compile(src);
    let f = &unit.functions[1];
    let t = translate(&CompileRequest {
        bytecode: &f.bytecode,
        handlers: &f.handlers,
        constants: &f.constants,
        register_count: f.register_count,
        parameter_count: f.parameter_count,
        flags: ep9_baseline::request::flags::GENERATOR,
        has_vector: true,
        debug: false,
        arch: HOST,
        control,
        data: DataReg::Vector,
        count: false,
        layout: layout(),
        tests: TestControls::default(),
    })
    .expect("translates");
    [t.share.inline, t.share.step]
}

/// A register list of more than 64 registers keeps the 2 table calls, and gives the same values.
#[test]
fn a_long_register_list_is_a_step() {
    let program = |n: u32| {
        let all: Vec<String> = (0..n).map(|k| format!("r{k}")).collect();
        let sum = all.join(" + ");
        let lets: Vec<String> = all
            .iter()
            .map(|r| format!("{r} = a + {}", &r[1..]))
            .collect();
        format!(
            "function* g(a) {{ let {}; for (let i = 0; i < 4; i++) {{ r{} += yield {sum}; r0 = {{ valueOf: () => i }}; }} return {sum}; }}
             for (let k = 0; k < 3; k++) {{ const it = g(k); for (let i = 0; i < 6; i++) take(it.next(i)); }}
             out;",
            lets.join(", "),
            n - 1,
        )
    };
    for n in [40, 63, 64, 65, 90, 300] {
        assert_same(
            &format!("{n} registers"),
            &source(&program(n)),
            n < 70,
            |_| {},
        );
    }
    let g = |n: u32| {
        let all: Vec<String> = (0..n).map(|k| format!("r{k} = a")).collect();
        format!("function* g(a) {{ let {}; yield 1; }}", all.join(", "))
    };
    for (_, control) in forms() {
        let (short, long) = (classes(&g(20), control), classes(&g(80), control));
        // `yield` has 2 suspends (the start and the `yield`) with their resumes.
        assert_eq!(long[1], short[1] + 4, "{control:?}: {short:?} {long:?}");
    }
}

fn script_options() -> UnitOptions {
    UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: false,
    }
}

/// `function probe(g)`: suspends (or resumes, or reads the resume mode) with the generator `g`, which it did
/// not make. With `next_handler` the handler of the step is the instruction after it.
fn probe_unit(op: Opcode, next_handler: bool) -> VerifiedUnit {
    let mut ub = UnitBuilder::new("", script_options());
    ub.reserve(0, 2);
    let mut f = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS | FunctionFlags::ASYNC,
        name: Some("probe".into()),
        parent: Some(FunctionId(0)),
        parameter_count: 1,
        length: 1,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    let g = f.parameter(0);
    let (context, regs, mode) = (
        f.new_register(),
        f.new_register_list(3),
        f.new_register_list(1),
    );
    f.ldar(g).star(mode.get(0));
    let [start, end, target] = [0; 3].map(|_| f.new_label());
    f.lda_current_context().star(context);
    f.lda_smi(5)
        .star(regs.get(0))
        .star(regs.get(1))
        .star(regs.get(2));
    f.add_handler(start, end, target, context, HandlerKind::Caught);
    f.bind(start);
    match op {
        Opcode::SuspendGenerator => f.suspend_generator(g, regs, 3, 0),
        Opcode::ResumeGenerator => f.resume_generator(g, regs, 3),
        _ => f.call_runtime(RuntimeId::GeneratorGetResumeMode, mode, 1),
    };
    f.bind(end);
    if !next_handler {
        f.lda_smi(1).return_();
    }
    f.bind(target);
    f.star(regs.get(0));
    f.lda_smi(7).star(regs.get(1));
    f.ldar(regs.get(0)).return_();

    script_of(ub, f, "probe")
}

/// `ub` with the script that makes the global `name` from its function 1, `f`.
fn script_of(mut ub: UnitBuilder, f: FunctionBuilder, name: &str) -> VerifiedUnit {
    let mut entry = FunctionBuilder::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    let k_fn = entry.function_constant(FunctionId(1));
    let k_name = entry.string_constant(name);
    let closure_slot = entry.feedback_slot(FeedbackSlotKind::CreateClosure);
    let store_slot = entry.feedback_slot(FeedbackSlotKind::StoreGlobal);
    entry
        .create_closure(k_fn, closure_slot, 0)
        .sta_global(k_name, store_slot)
        .lda_undefined()
        .return_();
    ub.set_function(FunctionId(0), entry.finish().expect("entry"));
    ub.set_function(FunctionId(1), f.finish().expect("the function"));
    ub.finish().expect("verified unit")
}

/// The misses that no JS program has: the register holds no generator, or one of another function. The
/// step gives the error of T0, and a handler gets it, also one at the next instruction.
#[test]
fn a_step_with_another_generator_misses() {
    on_a_large_stack(other_generators);
}

fn other_generators() {
    let driver = compile(
        "function* mk(a) { yield a; }
         const open = mk(1), closed = mk(2); open.next(); closed.return();
         const says = g => { try { const e = probe(g); return '' + (e && e.message); } catch (e) { return 'threw ' + e.message; } };
         // An object whose fields hold the function: one of them lies where a generator has its function.
         const fields = {}; for (const k of 'abcdefghijkl') fields[k] = probe;
         const full = { a: probe, b: probe, c: probe, d: probe, e: probe, f: probe, g: probe, h: probe };
         says(undefined) + '|' + says(42) + '|' + says({}) + '|' + says(fields) + '|' + says(full) + '|' + says('text')
             + '|' + says(open) + '|' + says(closed) + '|' + open.next().done;",
    );
    for op in [
        Opcode::SuspendGenerator,
        Opcode::ResumeGenerator,
        Opcode::CallRuntime,
    ] {
        for next_handler in [false, true] {
            let unit = probe_unit(op, next_handler);
            plan(None);
            let want = run(&mut t0_isolate(), &[&unit, &driver]);
            let text = want.clone().expect("T0 has a handler");
            let parts: &[_] = match op {
                Opcode::CallRuntime => &["of a non-generator", "|true"],
                _ => &["holds no generator", "belongs to another function", "|true"],
            };
            for &part in parts {
                assert!(text.contains(part), "{op:?}: {text}");
            }
            compare_probe(&unit, &driver, &want, &format!("{op:?}, {next_handler}"));
        }
    }
}

/// `unit` and then `driver` in each form, with code for the function 1 of `unit`, give `want`.
fn compare_probe(
    unit: &VerifiedUnit,
    driver: &VerifiedUnit,
    want: &Result<String, String>,
    name: &str,
) {
    for (dispatch, control) in forms() {
        plan(Some(Plan {
            only: Some(1),
            control,
            ..Plan::default()
        }));
        let got = run(
            &mut isolate_of(dispatch, Feedback::FULL, false),
            &[unit, driver],
        );
        let offers = seen();
        plan(None);
        assert!(offers.iter().any(|s| s.result.is_ok()), "{offers:?}");
        assert_eq!(&got, want, "{name}, {control:?}");
    }
}

/// `function* again(g, how)`: with a false `how` it makes its generator, suspends and gives it to the
/// caller. Else it suspends (or resumes) with `g`, a generator of its own that does not run or is closed.
fn again_unit(op: Opcode) -> VerifiedUnit {
    let mut ub = UnitBuilder::new("", script_options());
    ub.reserve(0, 2);
    let mut f = FunctionBuilder::new(FunctionMeta {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::SIMPLE_PARAMETERS | FunctionFlags::GENERATOR,
        name: Some("again".into()),
        parent: Some(FunctionId(0)),
        parameter_count: 2,
        length: 2,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
    });
    let (g, how) = (f.parameter(0), f.parameter(1));
    let (context, own) = (f.new_register(), f.new_register());
    let (regs, make_args) = (f.new_register_list(3), f.new_register_list(2));
    let [start, end, target, make] = [0; 4].map(|_| f.new_label());
    f.lda_current_context().star(context);
    f.lda_smi(5)
        .star(regs.get(0))
        .star(regs.get(1))
        .star(regs.get(2));
    f.ldar(how).jump_if_false(make);
    f.add_handler(start, end, target, context, HandlerKind::Caught);
    f.bind(start);
    match op {
        Opcode::SuspendGenerator => f.suspend_generator(g, regs, 3, 0),
        _ => f.resume_generator(g, regs, 3),
    };
    f.bind(end);
    f.lda_smi(1).return_();
    f.bind(target);
    f.return_();
    f.bind(make);
    f.lda_current_function().star(make_args.get(0));
    f.lda_undefined().star(make_args.get(1));
    f.call_runtime(RuntimeId::CreateGeneratorObject, make_args, 2)
        .star(own);
    f.suspend_generator(own, regs, 3, 0);
    f.lda_smi(2).return_();
    script_of(ub, f, "again")
}

/// A generator of the function itself that does not run (a suspend) or that has no saved registers any more.
#[test]
fn a_step_with_its_own_generator_in_a_wrong_state_misses() {
    on_a_large_stack(own_generators);
}

fn own_generators() {
    let driver = compile(
        "const open = again(undefined, false), closed = again(undefined, false); closed.return(9);
         const says = g => { try { const e = again(g, true); return '' + (e && e.message || e); } catch (e) { return 'threw ' + e.message; } };
         let out = ''; for (let i = 0; i < 3; i++) out += says(open) + '|' + says(closed) + '|';
         out + open.return(3).value + closed.next().done;",
    );
    for op in [Opcode::SuspendGenerator, Opcode::ResumeGenerator] {
        let unit = again_unit(op);
        plan(None);
        let want = run(&mut t0_isolate(), &[&unit, &driver]);
        let text = want.clone().expect("T0 has a handler");
        assert!(text.contains("has no saved registers"), "{op:?}: {text}");
        if op == Opcode::SuspendGenerator {
            assert!(text.contains("that is not running"), "{text}");
        }
        compare_probe(&unit, &driver, &want, &format!("{op:?}"));
    }
}

/// The negative control: with another int32 tag the text of a suspend writes an id that no resume
/// knows (`t1_run::the_code_that_runs_is_t1`).
#[test]
fn the_steps_run_in_t1_code() {
    let unit = compile(
        "function* g() { let s = 1; for (;;) s += yield s; }
         g(); const it = g(); it.next(); it.next(8).value;",
    );
    for (dispatch, control) in forms() {
        for tag_bits in [0, 2] {
            plan(Some(Plan {
                tag_bits,
                control,
                ..Plan::default()
            }));
            let got = run(&mut isolate_of(dispatch, Feedback::FULL, false), &[&unit]);
            plan(None);
            match got {
                Ok(v) => assert!(tag_bits == 0 && v == "9", "{control:?}: {v}"),
                Err(e) => {
                    let known = e.contains("a generator resumed in a state with no entry");
                    assert!(tag_bits == 2 && known, "{control:?}: {e}");
                }
            }
        }
    }
}
