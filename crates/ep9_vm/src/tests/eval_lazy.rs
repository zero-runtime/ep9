//! (A1 EVAL-LAZY) Tests of lazy eval units in the VM (`lazy_eval.rs`), with
//! hand-built units and fake hooks (no front end): a lazy unit U whose function 1 is a stub,
//! and the eager unit E of the same text. Each case runs under every dispatch expansion, with
//! and without GC stress, and counts the eager compiles on its thread.
//!
//! | Case | Checks |
//! |---|---|
//! | call from bytecode, from Rust, `new` | the stub never runs; E's function runs; the argument object lives through the resolve (GC stress) |
//! | a call from Rust with arguments that only a Rust `Vec` holds | they live through the first resolve of their U (its GC points, GC stress): the scratch copy of `call_lazy_from_rust` |
//! | two calls, two evals of one text | one eager compile (Z3; the second eval is an eval-cache hit on U, its resolve a hit on E) |
//! | a failing eager compile | each call throws the same error; one eager compile (Z4) |
//! | another meta in E | the internal error (Z2) |
//! | `Function()` with a lazy `compile_function` | the closure runs E's function |
//! | the slot kind | LAZY before the first call, Interp after |

use std::cell::Cell;

use ep9_bytecode::{
    CodeKind, EvalContext, FunctionBuilder, FunctionCtorKind, FunctionId, FunctionMeta,
    HandlerKind, UnitBuilder, UnitOptions, VerifiedUnit,
};

use super::{Asm, Run, config, isolate, meta, on_big_stack, opts, take_output, unit};
use crate::abi::Local;
use crate::frame::UNDEFINED;
use crate::{
    CompileFailure, CompileResult, CompilerHooks, Dispatch, IsolateConfig, LazyCompileResult,
    LazyEvalHooks, LazyUnit,
};

std::thread_local! {
    /// The eager compiles (`compile_eval`, `compile_function`) on this thread.
    static EAGER: Cell<u32> = const { Cell::new(0) };
    /// The lazy compiles on this thread.
    static LAZY: Cell<u32> = const { Cell::new(0) };
    /// The calls of [`LAZY_HOOKS`]'s `release` on this thread.
    static RELEASED: Cell<u32> = const { Cell::new(0) };
}

/// The meta of function 1 of the units of `src`, with `params` parameters.
fn meta_f(src: &str, params: u32) -> FunctionMeta {
    meta("f", params, 0, 0, src.len() as u32)
}

/// An eval unit of `src`: function 0 returns a closure of function 1, which is `f1`.
fn eval_unit_of(src: &str, f1: ep9_bytecode::FunctionCode) -> VerifiedUnit {
    let mut u = UnitBuilder::new(
        src,
        UnitOptions {
            code_kind: CodeKind::Eval,
            ..opts()
        },
    );
    let mut s = Asm::new(FunctionMeta::entry(CodeKind::Eval, false, src.len() as u32));
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.return_();
    u.set_function(FunctionId(0), s.finish());
    u.set_function(FunctionId(1), f1);
    u.finish().unwrap()
}

/// The lazy unit U of `src`: function 1 a stub with `m`.
fn lazy_unit(src: &str, m: FunctionMeta) -> VerifiedUnit {
    let mut b = FunctionBuilder::new(m);
    b.lda_undefined();
    b.throw();
    eval_unit_of(src, b.finish().unwrap())
}

/// The eager unit E of `src`: function 1 (meta `m`) returns its first argument.
fn eager_unit(src: &str, m: FunctionMeta) -> VerifiedUnit {
    let mut f = Asm::new(m);
    let a = f.b.parameter(0);
    f.b.ldar(a).return_();
    eval_unit_of(src, f.finish())
}

/// [`eager_unit`] whose function 1 first loads the string `extra`, a unit string that U does
/// not have: E's load interns it (a heap allocation), so GC stress collects inside the resolve.
/// (E's other strings are U's, which U's load interned already: no allocation.)
fn eager_unit_with_string(src: &str, m: FunctionMeta, extra: &str) -> VerifiedUnit {
    let mut f = Asm::new(m);
    f.lda_str(extra);
    let a = f.b.parameter(0);
    f.b.ldar(a).return_();
    eval_unit_of(src, f.finish())
}

fn hook_eval(source: &str, _ctx: &EvalContext) -> CompileResult {
    EAGER.set(EAGER.get() + 1);
    match source {
        "lazy" => Ok(eager_unit(source, meta_f(source, 1))),
        "lazy_gc" => Ok(eager_unit_with_string(
            source,
            meta_f(source, 1),
            "a string of E only",
        )),
        "lazy_meta" => Ok(eager_unit(source, meta_f(source, 2))),
        "lazy_bad" => Err(CompileFailure::Syntax("late".into())),
        _ => Err(CompileFailure::Syntax(format!("unknown {source:?}"))),
    }
}

/// `Function("a", "return a")`: the eager unit (function 1 `anonymous`, its argument back).
fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    EAGER.set(EAGER.get() + 1);
    match (kind, params, body) {
        (FunctionCtorKind::Normal, "a", "return a") => Ok(eager_unit(
            "(function anonymous(a\n) {\nreturn a\n})",
            meta("anonymous", 1, 0, 0, 0),
        )),
        _ => Err(CompileFailure::Unsupported(format!("{params:?} {body:?}"))),
    }
}

fn hook_script(_source: &str) -> CompileResult {
    Err(CompileFailure::Unsupported("scripts".into()))
}

fn lazy_eval(source: &str, _ctx: &EvalContext) -> LazyCompileResult {
    LAZY.set(LAZY.get() + 1);
    match source {
        "lazy" | "lazy_meta" | "lazy_bad" | "lazy_gc" => Ok(LazyUnit {
            unit: lazy_unit(source, meta_f(source, 1)),
            lazy: true,
        }),
        _ => Err(CompileFailure::Syntax(format!("unknown {source:?}"))),
    }
}

fn lazy_function(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult {
    LAZY.set(LAZY.get() + 1);
    match (kind, params, body) {
        (FunctionCtorKind::Normal, "a", "return a") => Ok(LazyUnit {
            unit: lazy_unit(
                "(function anonymous(a\n) {\nreturn a\n})",
                meta("anonymous", 1, 0, 0, 0),
            ),
            lazy: true,
        }),
        _ => Err(CompileFailure::Unsupported(format!("{params:?} {body:?}"))),
    }
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

static LAZY_HOOKS: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval,
    compile_function: Some(lazy_function),
    release: Some(|| RELEASED.set(RELEASED.get() + 1)),
};

/// What a run gave: the run, the Rust-side lines, the eager and the lazy compiles.
type Out = (Run, Vec<String>, u32, u32);

/// Runs the script from `make` on an isolate with the lazy hooks, then `after` from Rust
/// (its lines), under every dispatch expansion, with and without GC stress; all runs agree.
fn run_lazy(
    make: fn() -> VerifiedUnit,
    after: for<'s> fn(&mut crate::Cx<'s>) -> Vec<String>,
) -> Out {
    run_lazy_with(make, after, |_| {})
}

/// [`run_lazy`] with `tweak` applied to the config of each isolate.
fn run_lazy_with(
    make: fn() -> VerifiedUnit,
    after: for<'s> fn(&mut crate::Cx<'s>) -> Vec<String>,
    tweak: fn(&mut IsolateConfig),
) -> Out {
    let mut first: Option<(String, Out)> = None;
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let r = on_big_stack(move || {
                EAGER.set(0);
                LAZY.set(0);
                let mut c = IsolateConfig {
                    compiler: Some(&HOOKS),
                    ..config(d, stress)
                };
                tweak(&mut c);
                let mut iso = isolate(c);
                iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
                take_output();
                let result = iso.with_cx_checkpoint(|cx| {
                    cx.run_script(make(), "test.js").map(|v| cx.display(v))
                });
                let output = take_output();
                let lines = iso.with_cx_checkpoint(|cx| Ok(after(cx))).unwrap();
                iso.collect_garbage();
                iso.verify_heap().unwrap();
                (Run { result, output }, lines, EAGER.get(), LAZY.get())
            });
            let label = format!("{} stress={stress}", d.name());
            match &first {
                None => first = Some((label, r)),
                Some((l0, r0)) => assert_eq!(&r, r0, "{label} differs from {l0}"),
            }
        }
    }
    first.unwrap().1
}

/// No Rust step.
fn nothing(_cx: &mut crate::Cx<'_>) -> Vec<String> {
    Vec::new()
}

/// `globalThis[name] = eval(source)` (an indirect call of the global `eval`).
fn eval_to(s: &mut Asm, source: &str, name: &str) {
    s.lda_str(source);
    let a0 = s.a.get(0);
    s.b.star(a0);
    s.lda_global("eval");
    let f = s.f;
    s.b.star(f);
    s.b.call_undefined_receiver1(f, a0, s.call);
    s.sta_global(name);
}

/// `print(globalThis[name](arg).x)`, `arg` a register that holds an object with `x`.
fn print_call_x(s: &mut Asm, name: &str, arg: ep9_bytecode::Register) {
    s.lda_global(name);
    let f = s.f;
    s.b.star(f);
    s.b.call_undefined_receiver1(f, arg, s.call);
    let r = s.a.get(1);
    s.b.star(r);
    s.get_named(r, "x");
    s.print_acc();
}

/// `o = {}; o.x = v` into the register `o`.
fn object_with_x(s: &mut Asm, o: ep9_bytecode::Register, v: i32) {
    s.b.create_empty_object_literal().star(o);
    s.b.lda_smi(v);
    s.set_named(o, "x");
}

/// Wraps `body` in `try { body } catch (e) { print(e) }`.
fn try_print(s: &mut Asm, body: impl FnOnce(&mut Asm)) {
    let (start, end, handler, done) = (
        s.b.new_label(),
        s.b.new_label(),
        s.b.new_label(),
        s.b.new_label(),
    );
    let ctx = s.b.new_register();
    s.b.lda_current_context().star(ctx);
    s.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
    s.b.bind(start);
    body(s);
    s.b.bind(end);
    s.b.jump(done);
    s.b.bind(handler);
    s.print_acc();
    s.b.bind(done);
}

/// The value of `r` as text, or `threw <ToString of the error>` (the exception is taken).
fn shown<'s>(cx: &mut crate::Cx<'s>, r: crate::JsResult<Local<'s>>) -> String {
    match r {
        Ok(v) => cx.display(v),
        Err(t) => {
            let e = cx.catch_exception(t).expect("a catchable throw");
            format!("threw {}", cx.to_rust_string(e).unwrap_or_default())
        }
    }
}

/// The slot kind byte of the global function `name`.
fn kind_of(cx: &mut crate::Cx<'_>, name: &str) -> u8 {
    let f = cx.global_binding(name).unwrap().expect("a global function");
    crate::object::function_info(f.bits()).slot.kind_byte()
}

/// A call from bytecode resolves the stub: E's function runs and gets the argument object,
/// made fresh before the call (GC stress: the resolve collects before the frame push). A
/// second call runs E's function with no compile. The slot kinds: LAZY before, Interp after.
#[test]
fn a_call_from_bytecode_runs_the_eager_function() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let o = s.b.new_register();
        eval_to(&mut s, "lazy", "f");
        eval_to(&mut s, "lazy", "g");
        object_with_x(&mut s, o, 7);
        print_call_x(&mut s, "f", o);
        object_with_x(&mut s, o, 8);
        print_call_x(&mut s, "f", o);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        // `g` (a second U, an eval-cache hit) is still a stub; `f` is a closure of E.
        vec![kind_of(cx, "g").to_string(), kind_of(cx, "f").to_string()]
    }
    let (run, lines, eager, lazy) = run_lazy(make, after);
    assert_eq!(run.output, ["7", "8"]);
    assert_eq!(
        lines,
        [
            crate::dispatch::LAZY.to_string(),
            (crate::DispatchKind::Interp as u8).to_string()
        ]
    );
    assert_eq!((eager, lazy), (1, 1), "one eager and one lazy compile");
}

/// Calls from Rust (`Cx::call`, the `call_bytecode` path: `call_lazy_from_rust`) and a
/// construct from Rust; then a second U of the same text resolves to the kept E (no compile).
#[test]
fn calls_from_rust_run_the_eager_function() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        eval_to(&mut s, "lazy", "f");
        eval_to(&mut s, "lazy", "g");
        eval_to(&mut s, "lazy", "h");
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        let mut out = Vec::new();
        for name in ["f", "g"] {
            let before = kind_of(cx, name);
            let f = cx.global_binding(name).unwrap().unwrap();
            let r = cx.call(f, Local::undefined(), &[Local::int32(5)]);
            let r = shown(cx, r);
            out.push(format!("{name} {r} {before}->{}", kind_of(cx, name)));
        }
        // A construct from Rust of a third U (`construct_function_object`, then the
        // `call_bytecode` path with the receiver among the copies).
        let before = kind_of(cx, "h");
        let h = cx.global_binding("h").unwrap().unwrap();
        let o = match cx.construct(h, &[Local::int32(6)], h) {
            Ok(_) => "object".to_string(),
            Err(t) => shown(cx, Err(t)),
        };
        out.push(format!("h {o} {before}->{}", kind_of(cx, "h")));
        out
    }
    let (run, lines, eager, lazy) = run_lazy(make, after);
    assert_eq!(run.result, Ok("undefined".into()));
    let (l, i) = (crate::dispatch::LAZY, crate::DispatchKind::Interp as u8);
    assert_eq!(
        lines,
        [
            format!("f 5 {l}->{i}"),
            format!("g 5 {l}->{i}"),
            format!("h object {l}->{i}"),
        ]
    );
    assert_eq!((eager, lazy), (1, 1));
}

/// `n` fresh objects `{ x: 100 + i }` that only the returned `Vec` holds (Rust heap memory,
/// which the GC does not scan). The 1 MiB pad puts the frame that makes them far below the
/// frames of the later call, so no stale slot of it lies in a frame that the conservative scan
/// reads at that call's GC points.
#[inline(never)]
fn objects_only_rust_memory_holds(cx: &mut crate::Cx<'_>, n: i32) -> Vec<u64> {
    let pad = [0u8; 1 << 20];
    std::hint::black_box(&pad);
    make_objects(cx, n)
}

/// [`objects_only_rust_memory_holds`]: `holder` (a Rust local, so the conservative scan sees
/// it) keeps each object while the next one is made under GC stress, and dies with this frame.
#[inline(never)]
fn make_objects(cx: &mut crate::Cx<'_>, n: i32) -> Vec<u64> {
    let holder = cx.new_object();
    let mut out = Vec::new();
    for i in 0..n {
        let o = cx.new_object();
        cx.set(o, "x", Local::int32(100 + i), true).unwrap();
        cx.set(holder, format!("k{i}").as_str(), o, true).unwrap();
        out.push(o.bits());
    }
    out
}

/// A call from Rust whose arguments only Rust memory holds: a `Vec`, read through the closure
/// of `call::call_with` (its contract, as `Isolate::call_raw` says: the arguments are copied
/// into the callee frame before its first GC point). It is the first call of its U, so the
/// resolve compiles and loads E; E has a string that U has not (`lazy_gc`), so the load
/// allocates and GC stress collects inside the resolve. Every stress GC is major here
/// (`stress_major_every` 1): the objects lived through the stress GCs of their making, so
/// they are old, and a minor GC would not free them. `call_lazy_from_rust` copies the
/// arguments to the scanned scratch area first; without that copy the objects die in that GC
/// (debug builds zap them) and E's function gets dead cells (review F2; a mutation run without
/// the copy fails here).
#[test]
fn calls_from_rust_keep_arguments_that_only_rust_memory_holds() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        eval_to(&mut s, "lazy_gc", "f");
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        let before = kind_of(cx, "f");
        let f = cx.global_binding("f").unwrap().unwrap().bits();
        let args = objects_only_rust_memory_holds(cx, 6);
        // E's function returns its first argument.
        let r =
            crate::call::call_with(cx.inner(), f, UNDEFINED, 6, |i| args[i as usize], UNDEFINED);
        drop(args);
        let x = match r {
            Ok(b) => {
                let v: Local<'_> = Local::from_bits(b);
                let x = cx.get_v(v, "x");
                shown(cx, x)
            }
            Err(t) => shown(cx, Err(t)),
        };
        vec![format!("f {x} {before}->{}", kind_of(cx, "f"))]
    }
    let (run, lines, eager, lazy) = run_lazy_with(make, after, |c| c.heap.stress_major_every = 1);
    assert_eq!(run.result, Ok("undefined".into()));
    let (l, i) = (crate::dispatch::LAZY, crate::DispatchKind::Interp as u8);
    assert_eq!(lines, [format!("f 100 {l}->{i}")]);
    assert_eq!((eager, lazy), (1, 1));
}

/// `new f(o)` from bytecode (the construct path of `slow::call`): the receiver is an object.
#[test]
fn a_construct_from_bytecode_resolves_first() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        eval_to(&mut s, "lazy", "f");
        let args = s.b.new_register_list(1);
        s.b.lda_smi(3).star(args.get(0));
        s.construct_global("f", args);
        let r = s.a.get(1);
        s.b.star(r);
        s.b.lda_smi(1);
        s.set_named(r, "y");
        s.get_named(r, "y");
        s.print_acc();
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let (run, _, eager, _) = run_lazy(make, nothing);
    assert_eq!(run.output, ["1"]);
    assert_eq!(eager, 1);
}

/// A failing eager compile: each call throws the same error, and the hook runs once (Z4).
#[test]
fn a_failing_eager_compile_throws_at_each_call() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let o = s.b.new_register();
        eval_to(&mut s, "lazy_bad", "f");
        object_with_x(&mut s, o, 1);
        try_print(&mut s, |s| print_call_x(s, "f", o));
        try_print(&mut s, |s| print_call_x(s, "f", o));
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        let f = cx.global_binding("f").unwrap().unwrap();
        let r = cx.call(f, Local::undefined(), &[]);
        let r = shown(cx, r);
        vec![format!("{r} {}", kind_of(cx, "f"))]
    }
    let (run, lines, eager, lazy) = run_lazy(make, after);
    assert_eq!(run.output, ["SyntaxError: late", "SyntaxError: late"]);
    assert_eq!(
        lines,
        [format!("threw SyntaxError: late {}", crate::dispatch::LAZY)]
    );
    assert_eq!((eager, lazy), (1, 1));
}

/// E's function has another meta than U's stub: the internal error, kept (Z2).
#[test]
fn another_meta_is_an_internal_error() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let o = s.b.new_register();
        eval_to(&mut s, "lazy_meta", "f");
        object_with_x(&mut s, o, 1);
        try_print(&mut s, |s| print_call_x(s, "f", o));
        try_print(&mut s, |s| print_call_x(s, "f", o));
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let (run, _, eager, _) = run_lazy(make, nothing);
    let e = "Error: ep9 internal error: lazy eval: function 1 has another meta in the eager unit";
    assert_eq!(run.output, [e, e]);
    assert_eq!(eager, 1);
}

/// `Function("a", "return a")` with a lazy `compile_function`: the closure runs E's function
/// (from bytecode, then from Rust).
#[test]
fn function_ctor_with_a_lazy_hook() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let args = s.b.new_register_list(2);
        s.lda_str("a");
        s.b.star(args.get(0));
        s.lda_str("return a");
        s.b.star(args.get(1));
        s.lda_global("Function");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver(f, args, 2, s.call);
        s.sta_global("f");
        let o = s.b.new_register();
        object_with_x(&mut s, o, 4);
        print_call_x(&mut s, "f", o);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        let f = cx.global_binding("f").unwrap().unwrap();
        let r = cx.call(f, Local::undefined(), &[Local::int32(9)]);
        vec![shown(cx, r)]
    }
    let (run, lines, eager, lazy) = run_lazy(make, after);
    assert_eq!(run.output, ["4"]);
    assert_eq!(lines, ["9"]);
    assert_eq!((eager, lazy), (1, 1));
}

/// `LazyEvalHooks::release` (A2 PREPARSE): once per collection, minor and major; once more when
/// the hooks end (other hooks, none, the isolate ends); never for hooks that are not set.
#[test]
fn release_runs_at_each_collection_and_when_the_hooks_end() {
    static KEEPS_NOTHING: LazyEvalHooks = LazyEvalHooks {
        release: None,
        ..LAZY_HOOKS
    };
    on_big_stack(|| {
        RELEASED.set(0);
        let mut iso = isolate(config(Dispatch::ALL[0], false));
        let mut other = isolate(config(Dispatch::ALL[0], false));
        iso.collect_garbage();
        assert_eq!(RELEASED.take(), 0, "no hooks");
        iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
        assert_eq!(RELEASED.take(), 0, "a set alone releases nothing");
        let before = iso.heap().stats().collections;
        iso.collect_garbage();
        iso.heap().collect_minor();
        iso.collect_garbage();
        let collections = iso.heap().stats().collections - before;
        assert_eq!(
            u64::from(RELEASED.take()),
            collections,
            "one per collection"
        );
        assert!(collections >= 3);
        // The collections of another isolate do not call it.
        other.collect_garbage();
        assert_eq!(RELEASED.take(), 0, "another isolate");
        // The same hooks again: the old source goes, so still one call per collection.
        iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
        assert_eq!(RELEASED.take(), 1, "replaced");
        iso.heap().collect_minor();
        assert_eq!(RELEASED.take(), 1, "one source");
        iso.set_lazy_eval_hooks(Some(&KEEPS_NOTHING));
        assert_eq!(RELEASED.take(), 1, "replaced by hooks with no release");
        iso.collect_garbage();
        assert_eq!(RELEASED.take(), 0, "no release");
        iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
        iso.set_lazy_eval_hooks(None);
        assert_eq!(RELEASED.take(), 1, "none");
        iso.collect_garbage();
        assert_eq!(RELEASED.take(), 0, "no hooks again");
        iso.set_lazy_eval_hooks(Some(&LAZY_HOOKS));
        drop(iso);
        assert_eq!(RELEASED.take(), 1, "the isolate ended");
    });
}
