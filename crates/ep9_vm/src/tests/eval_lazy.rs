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
//! | U lacks functions and scopes of E | the closure runs its own function of E; a missing function, another source range or another outer scope is the internal error (Z7) |
//! | many functions of U under many captured names | their first calls compare each scope once (Z7) |
//! | `Function()` with a lazy `compile_function` | the closure runs E's function |
//! | the slot kind | LAZY before the first call, Interp after |

use std::cell::Cell;

use ep9_bytecode::{
    CodeKind, EvalContext, FragmentUnit, FunctionBuilder, FunctionCtorKind, FunctionId,
    FunctionMeta, FunctionRequest, HandlerKind, ScopeFlags, ScopeId, ScopeKind, UnitBuilder,
    UnitOptions, VariableMode, VerifiedUnit,
};

use super::{Asm, Run, config, isolate, meta, on_big_stack, opts, take_output, unit};
use crate::abi::Local;
use crate::frame::UNDEFINED;
use crate::lazy_eval::{Fit, SCOPES_COMPARED};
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

/// The text of the skeleton units: `f` at 0..7, `g` at 8..15, by their numbers in U.
const SKELETON: &str = "f{(h)} g{ x + } ";

/// How E differs from the unit that fits the skeleton unit U.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Forged {
    No,
    /// E has no `g`: its function 0 returns `f`.
    LacksG,
    /// `g` has another source range.
    OtherRange,
    /// The slot of the block around `g` has another name.
    OtherSlot,
    /// `g` stands outside the block.
    OtherChain,
}

/// The two units of [`SKELETON`]: function 0 makes a block context with `x = 40`, then `f` and
/// `g` in it, and returns `g`, or `f` for the source with a `!` at the end.
///
/// ```text
/// U (eager false)   0 eval   1 f stub              2 g stub      scopes: 0 the block (x)
/// E                 0 eval   1 f   2 h, inside f   3 g: x + a    scopes: 0 of f (y), 1 the block
/// ```
fn skeleton_unit(src: &str, eager: bool, forged: Forged) -> VerifiedUnit {
    let mut u = UnitBuilder::new(
        src,
        UnitOptions {
            code_kind: CodeKind::Eval,
            ..opts()
        },
    );
    let flags = ScopeFlags::NEEDS_CONTEXT;
    if eager {
        let y = vec![("y".into(), VariableMode::Let)];
        u.add_scope(ScopeKind::Function, flags, None, y);
    }
    let x = if forged == Forged::OtherSlot {
        "z"
    } else {
        "x"
    };
    let x = vec![(x.into(), VariableMode::Let)];
    let block = u.add_scope(ScopeKind::Block, flags, None, x);
    let ids = if eager { [1, 3] } else { [1, 2] };
    let outer = |scope| FunctionMeta {
        outer_scope: scope,
        ..meta("f", 0, 0, 0, 7)
    };
    let g_meta = FunctionMeta {
        outer_scope: (forged != Forged::OtherChain).then_some(block),
        ..meta("g", 1, 0, 8, 15)
    };

    let mut s = Asm::new(FunctionMeta::entry(CodeKind::Eval, false, src.len() as u32));
    let (save, g) = (s.b.new_register(), s.b.new_register());
    let kb = s.b.scope_constant(block);
    s.b.create_block_context(kb).push_context(save);
    s.b.lda_smi(40).sta_current_context_slot(0);
    let lacks_g = forged == Forged::LacksG;
    let made = usize::from(!src.ends_with('!') && !lacks_g);
    let k = s.b.function_constant(FunctionId(ids[made]));
    s.b.create_closure(k, s.closure, 0).star(g);
    s.b.pop_context(save);
    s.b.ldar(g).return_();
    u.set_function(FunctionId(0), s.finish());

    if !eager {
        for (id, m) in ids.into_iter().zip([outer(Some(block)), g_meta]) {
            let mut b = FunctionBuilder::new(m);
            b.lda_undefined();
            b.throw();
            u.set_function(FunctionId(id), b.finish().unwrap());
        }
        return u.finish().unwrap();
    }
    let mut f = Asm::new(outer(Some(block)));
    f.b.lda_smi(7).return_();
    u.set_function(FunctionId(1), f.finish());
    let mut h = Asm::new(FunctionMeta {
        outer_scope: Some(ScopeId(0)),
        ..meta("h", 0, 1, 2, 5)
    });
    h.b.lda_smi(-1).return_();
    u.set_function(FunctionId(2), h.finish());
    if lacks_g {
        return u.finish().unwrap();
    }
    let mut g = Asm::new(match forged {
        Forged::OtherRange => FunctionMeta {
            source_end: 14,
            ..g_meta
        },
        _ => g_meta,
    });
    if forged == Forged::OtherChain {
        g.b.lda_smi(0).return_();
    } else {
        let (a, bin) = (g.b.parameter(0), g.bin);
        g.b.lda_current_context_slot(0).add(a, bin).return_();
    }
    u.set_function(FunctionId(3), g.finish());
    u.finish().unwrap()
}

/// [`SKELETON`] with a mark at its end that names the case.
fn forged_of(source: &str) -> Option<Forged> {
    Some(match source.strip_prefix(SKELETON)? {
        "" | "!" => Forged::No,
        "1" => Forged::LacksG,
        "2" => Forged::OtherSlot,
        "3" => Forged::OtherChain,
        "4" => Forged::OtherRange,
        _ => return None,
    })
}

fn hook_eval(source: &str, _ctx: &EvalContext) -> CompileResult {
    EAGER.set(EAGER.get() + 1);
    if let Some(forged) = forged_of(source) {
        return Ok(skeleton_unit(source, true, forged));
    }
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
    if forged_of(source).is_some() {
        return Ok(LazyUnit {
            unit: skeleton_unit(source, false, Forged::No),
            lazy: true,
        });
    }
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

/// Never an answer (the tests of the fragments: `eval_fragments.rs`), and never a question about a
/// `Function()` unit: it has the text of an eval, but not its bindings.
fn not_for_function(request: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let text = request.unit.source.as_deref().unwrap();
    assert!(!text.starts_with("(function anonymous("));
    None
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

static LAZY_HOOKS: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval,
    compile_function: Some(lazy_function),
    compile_one: Some(not_for_function),
    release: Some(|| RELEASED.set(RELEASED.get() + 1)),
    thread_stack: None,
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
pub(super) fn shown<'s>(cx: &mut crate::Cx<'s>, r: crate::JsResult<Local<'s>>) -> String {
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
pub(super) fn objects_only_rust_memory_holds(cx: &mut crate::Cx<'_>, n: i32) -> Vec<u64> {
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

/// U lacks functions and scopes of E (Z7): a closure of U runs the function of E with its source
/// range, in the context that U's function 0 made. `f` is function 1 in both, `g` is 2 and 3.
#[test]
fn a_skeleton_unit_finds_its_functions_in_the_eager_unit() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        eval_to(&mut s, SKELETON, "g");
        eval_to(&mut s, &format!("{SKELETON}!"), "f");
        for name in ["g", "g", "f"] {
            s.lda_global(name);
            let (f, a) = (s.f, s.a.get(0));
            s.b.star(f).lda_smi(2).star(a);
            s.b.call_undefined_receiver1(f, a, s.call);
            s.print_acc();
        }
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    fn after(cx: &mut crate::Cx<'_>) -> Vec<String> {
        vec![kind_of(cx, "f").to_string(), kind_of(cx, "g").to_string()]
    }
    let (run, lines, eager, lazy) = run_lazy(make, after);
    assert_eq!(run.output, ["42", "42", "7"]);
    assert!(!lines.contains(&crate::dispatch::LAZY.to_string()));
    assert_eq!((eager, lazy), (2, 2));
}

/// A function of U that E does not have, and one whose outer scopes or source range differ in E:
/// the internal error, kept (Z7).
#[test]
fn a_skeleton_unit_that_does_not_fit_is_an_internal_error() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let o = s.b.new_register();
        for case in ["1", "2", "3", "4"] {
            eval_to(&mut s, &format!("{SKELETON}{case}"), "g");
            object_with_x(&mut s, o, 1);
            try_print(&mut s, |s| print_call_x(s, "g", o));
            try_print(&mut s, |s| print_call_x(s, "g", o));
        }
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let (run, _, eager, _) = run_lazy(make, nothing);
    let e = |m| format!("Error: ep9 internal error: lazy eval: {m}");
    let lacks = e("the eager unit lacks a function of the lazy unit");
    let meta = e("function 2 has another meta in the eager unit");
    let (lacks, meta) = (lacks.as_str(), meta.as_str());
    assert_eq!(
        run.output,
        [lacks, lacks, meta, meta, meta, meta, meta, meta]
    );
    assert_eq!(eager, 4);
}

/// The first calls of the functions of one unit compare each scope of it once, not once per call
/// (Z7): N functions in blocks of their own under N captured names cost N, not N x N. A wrong
/// scope is still seen at the first walk that meets it.
#[test]
fn each_scope_is_compared_once_for_a_unit() {
    const N: u32 = 300;
    // Scopes: 0 of `top` and in E one more, then the root with N names, then N blocks in it.
    let unit_of = |eager: bool, last: &str| {
        let mut u = UnitBuilder::new("", opts());
        let flags = ScopeFlags::NEEDS_CONTEXT;
        let name = |n: String| (n.as_str().into(), VariableMode::Let);
        if eager {
            u.add_scope(ScopeKind::Function, flags, None, vec![name("in_f".into())]);
        }
        let names = (0..N).map(|i| name(format!("c{i}"))).collect();
        let root = u.add_scope(ScopeKind::Block, flags, None, names);
        for i in 0..N {
            let own = if i + 1 == N { last } else { "own" };
            let own = vec![name(own.into())];
            u.add_scope(ScopeKind::Block, flags, Some(root), own);
        }
        let mut s = Asm::script(0);
        s.b.lda_undefined().return_();
        u.set_function(FunctionId(0), s.finish());
        u.finish().unwrap()
    };
    let (u, e) = (unit_of(false, "own"), unit_of(true, "own"));
    let walk = |fit: &Fit, e: &VerifiedUnit, i: u32| {
        fit.same_chain(&u, Some(ScopeId(1 + i)), e, Some(ScopeId(2 + i)))
    };
    let compared = |fit: &Fit| {
        SCOPES_COMPARED.set(0);
        for i in 0..N {
            assert!(walk(fit, &e, i));
        }
        SCOPES_COMPARED.get()
    };
    let fit = Fit::new(&u, &e).unwrap();
    assert_eq!(compared(&fit), N as usize + 1);
    assert_eq!(compared(&fit), 0, "all were compared");
    let other = unit_of(true, "other");
    let fit = Fit::new(&u, &other).unwrap();
    assert!((0..N - 1).all(|i| walk(&fit, &other, i)));
    assert!(!walk(&fit, &other, N - 1));
    // A shorter chain, and a pair of scopes that do not belong together.
    let fit = Fit::new(&u, &e).unwrap();
    assert!(!fit.same_chain(&u, Some(ScopeId(1)), &e, Some(ScopeId(1))));
    assert!(!fit.same_chain(&u, Some(ScopeId(0)), &e, None));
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

/// `LazyEvalHooks::thread_stack`: the low end of the stack of this thread, at each set.
#[test]
fn a_set_tells_the_low_end_of_the_stack() {
    std::thread_local! {
        static LOW: Cell<usize> = const { Cell::new(0) };
    }
    static TOLD: LazyEvalHooks = LazyEvalHooks {
        thread_stack: Some(|low| LOW.set(low)),
        ..LAZY_HOOKS
    };
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::ALL[0], false));
        assert_eq!(LOW.get(), 0);
        for _ in 0..2 {
            iso.set_lazy_eval_hooks(Some(&TOLD));
            let bounds = ep9_platform::current_thread_stack_bounds().unwrap();
            assert_eq!(LOW.take(), bounds.low);
        }
        iso.set_lazy_eval_hooks(None);
        assert_eq!(LOW.get(), 0);
    });
}

/// `LazyEvalHooks::release` (A2 PREPARSE): once per collection, minor and major; once more when
/// the hooks end (other hooks, none, the isolate ends); never for hooks that are not set.
#[test]
fn release_runs_at_each_collection_and_when_the_hooks_end() {
    static KEEPS_NOTHING: LazyEvalHooks = LazyEvalHooks {
        release: None,
        thread_stack: None,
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
