//! JS-level tests of A1 EVAL-LAZY (`--lazy-eval`, `ep9_frontend::LazyEval`):
//! eval code and `Function()` bodies whose inner functions compile at their first call. The
//! setup is the one of `tests/eval.rs` (BytecodeGen through this file's compiler hooks, the
//! table of `ep9_builtins`), plus the two lazy hook sets of the CLI:
//!
//! ```text
//! mode   lazy hooks                      eval code            Function() bodies
//! off    none                            eager                eager
//! on     LAZY_ON  (compile_eval_lazy)    Auto: lazy if its    eager (compile_function None)
//!                                        top level makes no
//!                                        call
//! force  LAZY_FORCE                      Force                Force
//! ```
//!
//! Auto takes only texts of `LazyEval::MIN_TEXT` bytes or more. The texts here are short, so the
//! hook of LAZY_ON adds spaces at their end (the unit's source is the padded text, and the
//! eager compile of the first call reads that source); `the_size_limit_of_on` uses the plain hook.
//!
//! Each case runs in the 3 modes, plain and under GC stress 1 (with the heap verifier after
//! every collection); all 6 runs must print the lines that node v24 prints for it. The hooks
//! count the eager compiles (`compile_eval` and `compile_function` of [`HOOKS`]) and record the
//! `lazy` flag of each lazy compile, so the count tests see where a unit was lazy and when its
//! eager twin was compiled. Every run has a 120 s guard: a watchdog thread terminates the
//! isolate, and a terminated run fails the test. A run that does not stop then (a compile that
//! waits for the front-end worker does not see the terminate) ends the process after 120 s more.
//! No feedback fact is compared.

mod common;

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

use ep9_bytecode::{EvalContext, FragmentUnit, FunctionCtorKind, FunctionRequest};
use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, LazyCompiled, LazyEval as Mode, LazyMode,
    SourceOpts, Strictness,
};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig, JsResult,
    LazyCompileResult, LazyEvalHooks, LazyUnit, Local,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The `lazy` flag of each lazy compile (the lazy hooks), in order.
    static LAZY_LOG: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    /// The eager compiles of eval code and `Function()` bodies (the hooks of [`HOOKS`]).
    static EAGER: Cell<u32> = const { Cell::new(0) };
    /// The functions that the VM asked to compile alone, and the ones that it got.
    static ONE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// The time guard of every run (not a time bound of the test: a run that needs it hangs).
const GUARD: Duration = Duration::from_secs(120);

/// Off, on, force. Each test runs all of them, so none depends on the default.
const MODES: [Mode; 3] = Mode::ALL;

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `gc()`: a full collection.
fn gc<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.collect_garbage();
    Ok(Local::undefined())
}

/// `createRealm()`: a new realm (its builtins only); returns its global object.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// `eagerCount()`: the eager compiles so far ([`EAGER`]).
fn eager_count<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(EAGER.with(Cell::get))))
}

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        CodegenError::Unsupported(u) => CompileFailure::Unsupported(u.feature.to_string()),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    EAGER.with(|e| e.set(e.get() + 1));
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    EAGER.with(|e| e.set(e.get() + 1));
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

fn lazy_result(r: Result<LazyCompiled, CodegenError>) -> LazyCompileResult {
    let c = r.map_err(failure)?;
    LAZY_LOG.with(|l| l.borrow_mut().push(c.lazy));
    Ok(LazyUnit {
        unit: c.unit,
        lazy: c.lazy,
    })
}

/// `compile_eval` of the CLI's hooks.
fn lazy_eval_auto(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    let o = CompileOptions::default();
    lazy_result(ep9_frontend::compile_eval_lazy(
        source,
        ctx,
        o,
        LazyMode::Auto,
    ))
}

/// [`lazy_eval_auto`] of the text with `MIN_TEXT` spaces at its end.
fn lazy_eval_auto_padded(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    let o = CompileOptions::default();
    lazy_result(ep9_frontend::compile_eval_lazy(
        &format!("{source}{}", " ".repeat(Mode::MIN_TEXT)),
        ctx,
        o,
        LazyMode::Auto,
    ))
}

fn lazy_eval_force(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    let o = CompileOptions::default();
    lazy_result(ep9_frontend::compile_eval_lazy(
        source,
        ctx,
        o,
        LazyMode::Force,
    ))
}

fn lazy_function_force(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult {
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_function_ctor_lazy(kind, params, body, o, LazyMode::Force);
    lazy_result(r)
}

/// `compile_one` of the CLI's hooks, counted in [`ONE`].
fn one_function(request: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let one = ep9_frontend::compile_one(request);
    let (asked, got) = ONE.get();
    ONE.set((asked + 1, got + u32::from(one.is_some())));
    one
}

/// `--lazy-eval on` of the CLI, with the padded texts.
static LAZY_ON: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval_auto_padded,
    compile_function: None,
    compile_one: Some(one_function),
    release: Some(ep9_frontend::release_kept),
    thread_stack: Some(ep9_frontend::run_small_jobs_here),
};

/// `--lazy-eval on` of the CLI; the stubs take the whole text.
static LAZY_ON_PLAIN: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval_auto,
    compile_function: None,
    compile_one: None,
    release: Some(ep9_frontend::release_kept),
    thread_stack: Some(ep9_frontend::run_small_jobs_here),
};

/// `--lazy-eval force` of the CLI.
static LAZY_FORCE: LazyEvalHooks = LazyEvalHooks {
    compile_eval: lazy_eval_force,
    compile_function: Some(lazy_function_force),
    compile_one: Some(one_function),
    release: Some(ep9_frontend::release_kept),
    thread_stack: Some(ep9_frontend::run_small_jobs_here),
};

/// [`LAZY_ON`] and [`LAZY_FORCE`] whose stubs all take the whole text: the tests that count the
/// eager compiles or the parse states run with them.
static WHOLE_ON: LazyEvalHooks = LazyEvalHooks {
    compile_one: None,
    ..LAZY_ON
};
static WHOLE_FORCE: LazyEvalHooks = LazyEvalHooks {
    compile_one: None,
    ..LAZY_FORCE
};

/// What one run gave.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome {
    /// The printed lines, or the uncaught exception's message.
    result: Result<Vec<String>, String>,
    /// [`LAZY_LOG`] after the run.
    lazy: Vec<bool>,
    /// [`EAGER`] after the run.
    eager: u32,
}

/// Runs the sloppy script `src` on an isolate with the table, [`HOOKS`] and the lazy hooks of
/// `mode`, under GC stress 1 if `stress` (with the heap verifier after each collection). Then
/// collects and verifies the heap. Fails the test if the [`GUARD`] ended the run.
fn run(src: &str, mode: Mode, stress: bool) -> Outcome {
    let hooks = match mode {
        Mode::Off => None,
        Mode::On => Some(&LAZY_ON),
        Mode::Force => Some(&LAZY_FORCE),
    };
    run_with(src, hooks, stress)
}

/// [`run`] whose stubs take the whole text.
fn run_whole(src: &str, mode: Mode, stress: bool) -> Outcome {
    let hooks = match mode {
        Mode::Off => None,
        Mode::On => Some(&WHOLE_ON),
        Mode::Force => Some(&WHOLE_FORCE),
    };
    run_with(src, hooks, stress)
}

/// [`run`] with the lazy hooks `hooks`.
fn run_with(src: &str, hooks: Option<&'static LazyEvalHooks>, stress: bool) -> Outcome {
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    iso.set_lazy_eval_hooks(hooks);
    iso.register_host_function("print", 1, print);
    iso.register_host_function("gc", 0, gc);
    iso.register_host_function("createRealm", 0, create_realm);
    iso.register_host_function("eagerCount", 0, eager_count);
    OUT.with(|o| o.borrow_mut().clear());
    LAZY_LOG.with(|l| l.borrow_mut().clear());
    EAGER.with(|e| e.set(0));
    ONE.set((0, 0));
    // The time guard (the tests/atomics.rs form): the watchdog ends when the run drops `done`.
    let handle = iso.terminate_handle();
    let (done, wait) = mpsc::channel::<()>();
    let text = src.to_owned();
    let watchdog = std::thread::spawn(move || {
        let late = || wait.recv_timeout(GUARD) == Err(mpsc::RecvTimeoutError::Timeout);
        if late() {
            handle.terminate();
            if late() {
                // Not `eprintln!`: the test harness would keep the text, and the abort lose it.
                let _ = writeln!(
                    std::io::stderr(),
                    "eval_lazy: the run did not stop in {GUARD:?} after the terminate: {text}"
                );
                std::process::abort();
            }
        }
    });
    let unit = ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("the test script compiles");
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
    drop(done);
    watchdog.join().expect("the watchdog ends");
    let r = r.map_err(|e| {
        assert!(!e.terminated, "the {GUARD:?} guard ended the run: {src}");
        e.message
    });
    let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
    let lazy = LAZY_LOG.with(|l| core::mem::take(&mut *l.borrow_mut()));
    let eager = EAGER.with(Cell::get);
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    Outcome {
        result: r.map(|()| out),
        lazy,
        eager,
    }
}

/// The 6 runs of `src` (each mode, plain and under GC stress), each on a big stack. The two
/// runs of a mode must agree in all of [`Outcome`].
fn run_all(src: &'static str) -> [Outcome; 3] {
    run_all_by(run, src)
}

/// [`run_all`] with the runs of `run`.
fn run_all_by(run: fn(&str, Mode, bool) -> Outcome, src: &'static str) -> [Outcome; 3] {
    MODES.map(|mode| {
        let plain = common::on_big_stack(move || run(src, mode, false));
        let stress = common::on_big_stack(move || run(src, mode, true));
        assert_eq!(
            plain, stress,
            "GC stress changed the run ({mode:?}) of {src}"
        );
        plain
    })
}

/// Each of the 6 runs of `src` prints `want` (node v24's lines).
fn check(src: &'static str, want: &[&str]) {
    let want: Vec<String> = want.iter().map(ToString::to_string).collect();
    for (mode, o) in MODES.iter().zip(run_all(src)) {
        assert_eq!(o.result, Ok(want.clone()), "{mode:?}: {src}");
    }
}

/// A case: a `#[test]` that [`check`]s a script against node v24's lines.
macro_rules! case {
    ($name:ident, $src:expr, [$($line:expr),* $(,)?]) => {
        #[test]
        fn $name() {
            check($src, &[$($line),*]);
        }
    };
}

/// [`case!`] without the runs under GC stress, for a long script.
macro_rules! plain_case {
    ($name:ident, $src:expr, [$($line:expr),* $(,)?]) => {
        #[test]
        fn $name() {
            let want: Vec<String> = [$($line),*].iter().map(ToString::to_string).collect();
            for mode in MODES {
                let o = common::on_big_stack(move || run($src, mode, false));
                assert_eq!(o.result, Ok(want.clone()), "{mode:?}");
            }
        }
    };
}

// ---- the cases: off, on and force print the same lines -------------------------------------
// Most texts only declare functions, so `on` takes them lazy too (H-CALL), and the calls come
// after the eval. A case that calls several paths gives each path its own function: a closure
// resolves at its first call only.

case!(
    direct_and_indirect_eval_define_functions_called_later,
    r#"
function outer() { eval("function d(a, b) { return a + b + x } var x = 10"); return d; }
var d = outer();
(0, eval)("function ind(s) { return s + '!' }");
print(d(1, 2), ind("hi"), typeof ind);
"#,
    ["13 hi! function"]
);

case!(
    function_declarations_hoist_from_eval,
    r#"
print(typeof h1);
eval("var before = typeof h1; function h1() { return 'h1' }");
print(before, h1());
"#,
    ["undefined", "function h1"]
);

case!(
    functions_nested_three_deep,
    r#"
(0, eval)("function a1(x) { function a2(y) { function a3(z) { return x + y + z } return a3 } return a2 }");
print(a1(1)(2)(3), a1("a")("b")("c"));
"#,
    ["6 abc"]
);

case!(
    closures_over_eval_vars,
    r#"
(0, eval)("var counter = 0; function inc() { counter += 1; return counter } let hidden = 5; function peek() { return hidden }");
inc(); inc();
print(inc(), counter, peek(), typeof hidden);
"#,
    ["3 3 5 undefined"]
);

case!(
    arguments_this_and_new_target,
    r#"
(0, eval)("function A() { return [arguments.length, typeof this, new.target === A].join() } function S() { 'use strict'; return this }");
print(A(1, 2, 3), new A() instanceof A, S() === undefined, A.call(5, 1));
"#,
    ["3,object,false true true 1,object,false"]
);

case!(
    classes_super_fields_private_names_static_blocks_accessors,
    r#"
(0, eval)(`
class Base { greet() { return "base" } }
class K extends Base {
  #p = 1; static s; f = this.#p + 1;
  static { K.s = "static" }
  greet() { return super.greet() + "+k" }
  #m() { return this.#p * 10 }
  callM() { return this.#m() }
  static has(o) { return #p in o }
  get g() { return this.#p }
  set g(v) { this.#p = v }
}
var o = { __proto__: { hi() { return "proto" } }, hi() { return super.hi() + "!" } };
var K2 = K;
`);
var k = new K2();
print(k.greet(), k.f, k.callM(), K2.has(k), K2.has({}), K2.s, o.hi());
k.g = 7;
print(k.g, k.callM());
"#,
    ["base+k 2 10 true false static proto!", "7 70"]
);

// The private names are those of the caller's class, not of the eval text: the lazy function
// finds them by name past the eval code's own contexts (`LoadedUnit::eval_private`, `same_code`).
// `ctx`, `own` and `nested`: function 0 of the lazy unit makes such a context; in `own` and
// `nested` the lazy function holds a direct eval of its own. (`import()` in lazy functions:
// `tests/module.rs`.)
case!(
    private_names_of_the_caller,
    r#"
function t(label, f) { try { print(label, String(f())); } catch (e) { print(label, e.constructor.name); } }
class C {
  #x = 12;
  #m() { return "m" + this.#x }
  arrow() { return eval("() => this.#x") }
  fn() { return eval("(function (o) { return o.#x })") }
  cls() { return eval("(class D { g(o) { return o.#x + o.#m() } })") }
  ctx() { return eval("let y = 1; (o) => o.#x + y") }
  own() { return eval("class E { #q = 5; g(o) { return [o.#x, this.#q, eval('o.#x + this.#q')].join() } } E") }
  nested() { return eval("let z = 2; (o) => eval('(p) => p.#x + z')") }
}
var c = new C();
t("arrow", () => c.arrow()());
t("fn", () => c.fn()(c));
t("fn-other", () => c.fn()({}));
t("cls", () => new (c.cls())().g(c));
t("ctx", () => c.ctx()(c));
t("ctx-other", () => c.ctx()({}));
t("own", () => new (c.own())().g(c));
t("nested", () => c.nested()()(c));
"#,
    [
        "arrow 12",
        "fn 12",
        "fn-other TypeError",
        "cls 12m12",
        "ctx 13",
        "ctx-other TypeError",
        "own 12,5,17",
        "nested 14",
    ]
);

case!(
    generators_resume_after_a_gc,
    r#"
(0, eval)("function* gen(n) { for (let i = 0; i < n; i++) { yield i * 2 } return 'done' }");
var it = gen(3);
var a = it.next().value; gc(); var b = it.next().value; gc();
print(a, b, it.next().value, JSON.stringify(it.next()));
"#,
    ["0 2 4 {\"value\":\"done\",\"done\":true}"]
);

case!(
    async_functions_and_await,
    r#"
(0, eval)("async function af(x) { var y = await x; return y + 1 } async function ag() { return (await af(1)) + (await af(Promise.resolve(10))) }");
ag().then(v => print("async", v));
print("sync first");
"#,
    ["sync first", "async 13"]
);

case!(
    async_generators,
    r#"
(0, eval)("async function* agen() { yield 1; yield await Promise.resolve(2); }");
(async () => { var out = []; for await (var v of agen()) out.push(v); print("agen", out.join()); })();
"#,
    ["agen 1,2"]
);

case!(
    default_and_destructured_parameters,
    r#"
(0, eval)("function dp(a, b = a + 1, { c = 3, d } = {}, [e, ...f] = [9, 8, 7]) { return [a, b, c, d, e, f.join('-')].join() }");
print(dp(1), dp(1, 5, { d: 4 }, [0]), dp.length);
"#,
    ["1,2,3,,9,8-7 1,5,3,4,0, 1"]
);

case!(
    to_string_name_and_length_before_and_after_the_first_call,
    r#"
(0, eval)("function ts(a, b) { return a }\nvar anon = function (x) {}; var arrow = (p, q, r) => p;");
var show = () => [ts.toString(), ts.name, ts.length, anon.name, anon.length, arrow.name, arrow.length, arrow.toString()].join("|");
var before = show();
ts(1); anon(); arrow();
print(before);
print(before === show());
"#,
    [
        "function ts(a, b) { return a }|ts|2|anon|1|arrow|3|(p, q, r) => p",
        "true"
    ]
);

case!(
    legacy_caller_and_arguments_before_the_first_call,
    r#"
(0, eval)("function lc() { return lc.caller }");
print(lc.caller, lc.arguments);
function callsLc() { return lc() }
print(callsLc() === callsLc, lc.caller);
"#,
    ["null null", "true null"]
);

case!(
    bound_functions_call_and_construct,
    r#"
(0, eval)("function bf(a, b) { return this.v + a + b } function BC(x, y) { this.x = x + y }");
var b1 = bf.bind({ v: 1 }, 2);
var BB = BC.bind(null, 4);
print(b1.name, b1.length, BB.name, BB.length);
print(b1(3), new BB(5).x);
"#,
    ["bound bf 1 bound BC 1", "6 9"]
);

case!(
    reflect_apply_construct_apply_and_call,
    r#"
(0, eval)("function ra1(a, b) { return [this.t, a, b].join() } function ra2(a, b) { return [this.t, a, b].join() } function ra3(a, b) { return [this.t, a, b].join() } function RC1(a) { this.a = a } function RC2(a) { this.a = a } function Sub() {}");
print(Reflect.apply(ra1, { t: "t" }, [1, 2]), ra2.apply({ t: "u" }, [3, 4]), ra3.call({ t: "w" }, 5, 6));
var rc = Reflect.construct(RC1, [7], Sub);
print(rc.a, Object.getPrototypeOf(rc) === Sub.prototype, new RC2(8).a);
"#,
    ["t,1,2 u,3,4 w,5,6", "7 true 8"]
);

case!(
    proxies_with_and_without_traps,
    r#"
(0, eval)("function pt1(a) { return a * 2 } function pt2(a) { return a * 2 } function PT3(a) { this.a = a }");
var p1 = new Proxy(pt1, { apply(t, th, args) { return t(...args) + 1 } });
var p2 = new Proxy(pt2, {});
var p3 = new Proxy(PT3, {});
print(p1(5), p2(6), new p3(9).a);
"#,
    ["11 12 9"]
);

case!(
    a_call_from_another_realm,
    r#"
var r = createRealm();
var xf = r.eval("function xr(a) { return [a, typeof Array, this === globalThis].join() } xr");
var rf = r.Function("a", "return a + 1");
print(xf(1), xf instanceof Function, rf(41), Object.getPrototypeOf(rf) === r.Function.prototype);
"#,
    ["1,function,true false 42 true"]
);

case!(
    closures_made_in_a_loop_of_function_0,
    r#"
(0, eval)("var fs = []; for (let i = 0; i < 3; i++) fs[i] = function () { return i * 10 }");
print(fs[0](), fs[1](), fs[2](), fs[1]());
"#,
    ["0 10 20 10"]
);

case!(
    sloppy_direct_eval_inside_a_lazy_function,
    r#"
(0, eval)("function de(s) { var local = 3; return eval(s) } function dv() { eval('var made = 4'); return made }");
print(de("local + 1"), dv(), typeof made);
"#,
    ["4 4 undefined"]
);

case!(
    with_inside_a_lazy_function,
    r#"
(0, eval)("function wf(o) { with (o) { return a + b } }");
print(wf({ a: 1, b: 2 }), wf({ a: "x", b: "y" }));
"#,
    ["3 xy"]
);

case!(
    the_function_constructor_family,
    r#"
var nf = new Function("a", "b", "function inner(x) { return x * a } return inner(b)");
var gf = Function("return function* () { yield 1 }")();
var GF = Object.getPrototypeOf(function* () {}).constructor;
var g2 = new GF("x", "function twice(v) { return v * 2 } yield x; yield twice(x)");
var AF = Object.getPrototypeOf(async function () {}).constructor;
var af2 = new AF("x", "function plus(v) { return v + 1 } return plus(await x)");
var AGF = Object.getPrototypeOf(async function* () {}).constructor;
var ag2 = new AGF("x", "function id(v) { return v } yield id(x)");
print(nf(3, 4), gf().next().value, [...g2(5)].join(), nf.length, nf.name);
af2(9).then(v => { print("af2", v); return ag2(3).next(); }).then(r => print("ag2", r.value, r.done));
"#,
    ["12 1 5,10 2 anonymous", "af2 10", "ag2 3 false"]
);

case!(
    errors_thrown_by_lazy_functions,
    r#"
(0, eval)("function thrower(m) { throw new TypeError(m) } function bad() { return undefinedName }");
try { thrower("boom") } catch (e) { print(e.name, e.message) }
try { bad() } catch (e) { print(e.name, e.message) }
"#,
    [
        "TypeError boom",
        "ReferenceError undefinedName is not defined"
    ]
);

case!(
    getters_setters_and_methods_of_a_literal,
    r#"
(0, eval)("var store = { _v: 1, get v() { return this._v * 2 }, set v(x) { this._v = x }, m() { return 'm' } }");
store.v = 5;
print(store.v, store.m(), Object.getOwnPropertyDescriptor(store, "v").get.name);
"#,
    ["10 m get v"]
);

// ---- where lazy is taken, and when the eager twin compiles ---------------------------------

/// The `(lazy log, eager count)` of each mode for `src`, with its lines checked against `want`.
/// The stubs take the whole text.
fn counts(src: &'static str, want: &[&str]) -> [(Vec<bool>, u32); 3] {
    let want: Vec<String> = want.iter().map(ToString::to_string).collect();
    run_all_by(run_whole, src).map(|o| {
        assert_eq!(o.result, Ok(want.clone()), "{src}");
        (o.lazy, o.eager)
    })
}

/// A text that only declares a function is lazy in on and force: nothing compiles eagerly
/// until the function runs, then E compiles once.
#[test]
fn a_declaring_text_is_lazy_and_compiles_at_the_first_call() {
    let src = r#"
(0, eval)("function t() { return 1 }");
var before = eagerCount();
var r = t();
print(r, t(), eagerCount() - before);
"#;
    let modes = MODES.map(|mode| {
        common::on_big_stack(move || {
            let o = run_whole(src, mode, false);
            assert_eq!(o, run_whole(src, mode, true), "GC stress ({mode:?})");
            o
        })
    });
    let [off, on, force] = modes;
    // off: the eval compiled E (count 1 before t runs); t() compiles nothing.
    assert_eq!(off.result, Ok(vec!["1 1 0".to_string()]));
    assert_eq!((off.lazy, off.eager), (vec![], 1));
    // on and force: U at the eval, E at the first call of t, nothing at the second.
    for (mode, o) in [(Mode::On, on), (Mode::Force, force)] {
        assert_eq!(o.result, Ok(vec!["1 1 1".to_string()]), "{mode:?}");
        assert_eq!((o.lazy, o.eager), (vec![true], 1), "{mode:?}");
    }
}

/// The size limit of on (`LazyEval::MIN_TEXT`), with the CLI's hooks and texts that the script
/// pads: one byte less is eager (`lazy` false, no eager twin), the limit is lazy; the calls give
/// the same values.
#[test]
fn the_size_limit_of_on() {
    let src = format!(
        r#"
var text = "function t(a) {{ return a + 1 }}";
for (var n of [{0} - 1, {0}]) {{
  (0, eval)(text.padEnd(n));
  print(t(n), t(1));
}}
"#,
        Mode::MIN_TEXT
    );
    for stress in [false, true] {
        let src = src.clone();
        let o = common::on_big_stack(move || run_with(&src, Some(&LAZY_ON_PLAIN), stress));
        let line = |n: usize| format!("{n} 2");
        let want = vec![line(Mode::MIN_TEXT), line(Mode::MIN_TEXT + 1)];
        assert_eq!(o.result, Ok(want), "stress {stress}");
        assert_eq!((o.lazy, o.eager), (vec![false, true], 1), "stress {stress}");
    }
}

/// H-CALL: a text whose top level calls is eager in on (`lazy` false, no eager twin) and lazy
/// in force (E compiles at the call inside the eval).
#[test]
fn a_calling_top_level_is_eager_in_on_and_lazy_in_force() {
    let [off, on, force] = counts(
        r#"print((0, eval)("(function () { return 1 })()"));"#,
        &["1"],
    );
    assert_eq!(off, (vec![], 1));
    assert_eq!(on, (vec![false], 0));
    assert_eq!(force, (vec![true], 1));
}

/// The eval cache: the same text 3 times gives one lazy compile (then hits on U) and one eager
/// compile (the first call; the later U copies find E in the cache).
#[test]
fn the_same_text_three_times_compiles_once_lazy_and_once_eager() {
    let [off, on, force] = counts(
        r#"
for (var i = 0; i < 3; i++) {
  (0, eval)("function k(a) { return a + 7 }");
  print(k(i));
}
"#,
        &["7", "8", "9"],
    );
    assert_eq!(off, (vec![], 1));
    assert_eq!(on, (vec![true], 1));
    assert_eq!(force, (vec![true], 1));
}

/// Closures of one function made in a loop of function 0: each resolves at its own first call;
/// E compiles once.
#[test]
fn closures_made_in_a_loop_compile_the_eager_unit_once() {
    let [off, on, force] = counts(
        r#"
(0, eval)("var fs = []; for (let i = 0; i < 3; i++) fs[i] = function () { return i * 10 }");
print(fs[0](), fs[1](), fs[2](), fs[1]());
"#,
        &["0 10 20 10"],
    );
    assert_eq!(off, (vec![], 1));
    assert_eq!(on, (vec![true], 1));
    assert_eq!(force, (vec![true], 1));
}

/// `Function()` is eager in on (no lazy `compile_function`) and lazy in force.
#[test]
fn function_bodies_are_lazy_in_force_only() {
    let [off, on, force] = counts(
        r#"
var f = new Function("a", "function inner() { return a * 2 } return inner()");
print(f(21));
"#,
        &["42"],
    );
    assert_eq!(off, (vec![], 1));
    assert_eq!(on, (vec![], 1));
    assert_eq!(force, (vec![true], 1));
}

// ---- R2: an error that only the eager compile finds ----------------------------------------

/// R2 (documented behavior): a nested class auto-accessor is an `unsupported` codegen site.
/// off compiles it at the eval (the eval throws; `g` is not defined); on and force compile it
/// at the first call of `g`, which throws, and so does every later call (the failure is kept).
#[test]
fn an_unsupported_nested_construct_throws_at_the_first_call() {
    const SRC: &str = r#"
try { (0, eval)("function g() { class C { accessor x = 1 } return 1 }"); print("defined"); } catch (e) { print("eval threw", e.name, e.message); }
for (var i = 0; i < 2; i++) { try { print(g()); } catch (e) { print("call threw", e.name, e.message); } }
"#;
    const UNSUPPORTED: &str = "Error not implemented in ep9 v0: unsupported: class auto-accessors";
    let [off, on, force] = run_all_by(run_whole, SRC);
    let not_defined = "call threw ReferenceError g is not defined".to_string();
    assert_eq!(
        off.result,
        Ok(vec![
            format!("eval threw {UNSUPPORTED}"),
            not_defined.clone(),
            not_defined
        ])
    );
    let call = format!("call threw {UNSUPPORTED}");
    for (mode, o) in [(Mode::On, on), (Mode::Force, force)] {
        assert_eq!(
            o.result,
            Ok(vec!["defined".to_string(), call.clone(), call.clone()]),
            "{mode:?}"
        );
        // One eager compile: the failure is kept, the second call does not compile again.
        assert_eq!((o.lazy, o.eager), (vec![true], 1), "{mode:?}");
    }
}

/// R2 is per eval text, not per function (review F4): E compiles as a whole, so a nested
/// construct that codegen does not support in `g` makes the first call of `a`, another function
/// of the same text, throw; every later call of `a` or `g` throws the kept failure; one eager
/// compile.
#[test]
fn an_unsupported_nested_construct_fails_every_function_of_its_text() {
    const SRC: &str = r#"
try { (0, eval)("function a() { return 1 } function g() { class C { accessor x = 1 } return 2 }"); print("defined"); } catch (e) { print("eval threw", e.name, e.message); }
for (var i = 0; i < 2; i++) { try { print(a()); } catch (e) { print("a threw", e.name, e.message); } }
try { print(g()); } catch (e) { print("g threw", e.name, e.message); }
"#;
    const UNSUPPORTED: &str = "Error not implemented in ep9 v0: unsupported: class auto-accessors";
    let [off, on, force] = run_all_by(run_whole, SRC);
    let a_undefined = "a threw ReferenceError a is not defined".to_string();
    assert_eq!(
        off.result,
        Ok(vec![
            format!("eval threw {UNSUPPORTED}"),
            a_undefined.clone(),
            a_undefined,
            "g threw ReferenceError g is not defined".to_string(),
        ])
    );
    let a_threw = format!("a threw {UNSUPPORTED}");
    for (mode, o) in [(Mode::On, on), (Mode::Force, force)] {
        assert_eq!(
            o.result,
            Ok(vec![
                "defined".to_string(),
                a_threw.clone(),
                a_threw.clone(),
                format!("g threw {UNSUPPORTED}"),
            ]),
            "{mode:?}"
        );
        assert_eq!((o.lazy, o.eager), (vec![true], 1), "{mode:?}");
    }
}

// ---- resolve under GC stress ----------------------------------------------------------------

/// Each call path's function comes from its own eval text, so its first call is the first
/// resolve of its unit U: there the resolve compiles and loads E. Each function has a string
/// of its own (`'six:'`, `'ra:'`, ...), which only its E has, so E's load interns it (an
/// allocation: E's other strings are atoms already) and GC stress 1 (with the heap verifier;
/// and plain) collects inside the resolve. (One text for all paths would load E at the first
/// call only, and the later resolves would allocate nothing: review F2.) The paths: a
/// bytecode call; `Reflect.apply`, an `Array.prototype.map` callback and a
/// `String.prototype.replace` replacer (calls from Rust: `call_lazy_from_rust`); `new` (the
/// construct path of `slow::call`); `Reflect.construct` (a construct from Rust:
/// `construct_function_object`, then `call_lazy_from_rust` with the receiver among its
/// copies). The arguments are fresh objects and strings, and the values after show that no
/// argument or receiver died. In these paths a caller also holds the arguments (registers,
/// the array, the builtin's frame); arguments that only Rust memory holds are the ep9_vm test
/// `tests::eval_lazy::calls_from_rust_keep_arguments_that_only_rust_memory_holds`.
#[test]
fn resolve_under_gc_stress() {
    let [off, on, force] = counts(
        r#"
function o(v) { return { v: v, pad: [v, v, v] } }
(0, eval)("function six(a, b, c, d, e, f) { return 'six:' + [a.v, b.v, c.v, d.v, e.v, f.v].join('') }");
print(six(o(1), o(2), o(3), o(4), o(5), o(6)));
(0, eval)("function ra(a, b, c, d, e, f) { return 'ra:' + [this.t, a.v, b.v, c.v, d.v, e.v, f.v].join('') }");
print(Reflect.apply(ra, { t: "t" }, [o(1), o(2), o(3), o(4), o(5), o(6)]));
(0, eval)("function cb(o, i, arr) { return 'cb:' + o.v + i + arr.length }");
print([o("a"), o("b")].map(cb).join());
(0, eval)("function rep(m, at, s) { return '[rep:' + m + at + s.length + ']' }");
print("abcdef".replace(/cd|ef/g, rep));
(0, eval)("function Six(a, b, c, d, e, f) { this.s = 'Six:' + [a.v, b.v, c.v, d.v, e.v, f.v].join('') }");
print(new Six(o(6), o(5), o(4), o(3), o(2), o(1)).s);
(0, eval)("function RC(a, b, c, d, e, f) { this.s = 'RC:' + [a.v, b.v, c.v, d.v, e.v, f.v].join('') }");
print(Reflect.construct(RC, [o(1), o(2), o(3), o(4), o(5), o(6)]).s);
"#,
        &[
            "six:123456",
            "ra:t123456",
            "cb:a02,cb:b12",
            "ab[rep:cd26][rep:ef46]",
            "Six:654321",
            "RC:123456",
        ],
    );
    // off: each eval compiles E; on and force: 6 lazy units, each E at its first call.
    assert_eq!(off, (vec![], 6));
    assert_eq!(on, (vec![true; 6], 6));
    assert_eq!(force, (vec![true; 6], 6));
}

// ---- the parse state that the first call uses (A2 PREPARSE) ---------------------------------
// Only the full path keeps one. An indirect eval text whose functions the recognizer takes
// (`ep9_frontend`, `recognize`) has none to keep, so the texts here have a direct eval in a
// function (`full`), which it does not take. A direct eval text is never one of its texts.

/// Runs `src` with on and force (no GC stress) and checks the lines against off; gives the front
/// end's counts (parked, resumed, dropped), which must be equal in both modes. The run's isolate
/// is gone then, so each state had an end.
fn kept(src: &'static str, want: &[&str]) -> (u64, u64, u64) {
    let want: Vec<String> = want.iter().map(ToString::to_string).collect();
    let off = common::on_big_stack(move || run(src, Mode::Off, false));
    assert_eq!(off.result, Ok(want.clone()), "{src}");
    let [on, force] = [Mode::On, Mode::Force].map(|mode| {
        let want = want.clone();
        common::on_big_stack(move || {
            let before = ep9_frontend::keep_counts();
            let o = run_whole(src, mode, false);
            assert_eq!(o.result, Ok(want), "{mode:?}: {src}");
            let c = ep9_frontend::keep_counts();
            let c = (
                c.parked - before.parked,
                c.resumed - before.resumed,
                c.dropped - before.dropped,
            );
            assert_eq!(c.0, c.1 + c.2, "{mode:?}: each state has one end: {src}");
            c
        })
    });
    assert_eq!(on, force, "on against force: {src}");
    on
}

/// The first call of the newest eval text uses its parse state, also when another realm made the
/// function. A text with a lone surrogate is never lazy, so it keeps nothing.
#[test]
fn the_first_call_uses_the_kept_parse_state() {
    let one = r#"(0, eval)("function t() { return 1 } function u() { return 2 } function full() { eval('') }"); print(t(), u(), t());"#;
    assert_eq!(kept(one, &["1 2 1"]), (1, 1, 0));
    let direct = r#"
function f(a) { eval("var g = function () { return a + new.target }"); return g() }
print(f("x"));
"#;
    assert_eq!(kept(direct, &["xundefined"]), (1, 1, 0));
    let realm = r#"
var r = createRealm();
r.eval("function t() { return this === globalThis } function full() { eval('') }");
print(Reflect.apply(r.t, undefined, []));
"#;
    assert_eq!(kept(realm, &["true"]), (1, 1, 0));
    let lone = r#"
(0, eval)("function t() { return '\ud800'.charCodeAt(0) }");
print(t());
"#;
    assert_eq!(kept(lone, &["55296"]), (0, 0, 0));
}

/// Only the newest text keeps a state: with many texts, one resumes. The others compile anew,
/// with the same results. A short text does so on the thread of the caller, and the state stays; a long
/// one is a job of the worker, which has the state on its stack.
#[test]
fn only_the_newest_eval_text_keeps_its_parse_state() {
    let newest_first = r#"
(0, eval)("function a() { return 'a' } function full() { eval('') }");
(0, eval)("function b() { return 'b' } function full() { eval('') }");
print(b(), a());
"#;
    assert_eq!(kept(newest_first, &["b a"]), (2, 1, 1));
    let oldest_first = r#"
(0, eval)("function a() { return 'a' } function full() { eval('') }");
(0, eval)("function b() { return 'b' } function full() { eval('') }");
print(a(), b());
"#;
    assert_eq!(kept(oldest_first, &["a b"]), (2, 1, 1));
    let oldest_is_long = r#"
(0, eval)("function a() { return 'a' } function full() { eval('') }" + " ".repeat(17000));
(0, eval)("function b() { return 'b' } function full() { eval('') }");
print(a(), b());
"#;
    assert_eq!(kept(oldest_is_long, &["a b"]), (2, 0, 2));
    let many = r#"
for (var i = 0; i < 100; i++) (0, eval)("function f" + i + "() { return " + i + " } function full() { eval('') }");
var sum = 0;
for (var i = 99; i >= 0; i--) sum += globalThis["f" + i]();
print(sum);
"#;
    assert_eq!(kept(many, &["4950"]), (100, 1, 99));
}

/// A collection, another compile of the worker and the end of the isolate drop the state. The compile of a
/// short text on the thread of the caller does not.
#[test]
fn a_collection_drops_the_kept_parse_state() {
    let gc = r#"
(0, eval)("function t() { return 1 } function full() { eval('') }");
gc();
print(t());
"#;
    assert_eq!(kept(gc, &["1"]), (1, 0, 1));
    let function = r#"
(0, eval)("function t() { return 1 } function full() { eval('') }");
var f = Function("return 2");
print(t(), f());
"#;
    assert_eq!(kept(function, &["1 2"]), (1, 1, 0));
    let long_function = r#"
(0, eval)("function t() { return 1 } function full() { eval('') }");
var f = Function("return 2" + " ".repeat(17000));
print(t(), f());
"#;
    assert_eq!(kept(long_function, &["1 2"]), (1, 0, 1));
    let never =
        r#"(0, eval)("function t() { return 1 } function full() { eval('') }"); print(typeof t);"#;
    assert_eq!(kept(never, &["function"]), (1, 0, 1));
}

/// GC stress: a collection at each allocation drops each state before the first call, so the
/// call compiles anew. (The other tests of this file compare the lines of these runs.)
#[test]
fn gc_stress_keeps_no_parse_state() {
    let src = r#"(0, eval)("function t() { return { v: 1 } } function full() { eval('') }"); print(t().v);"#;
    for mode in [Mode::On, Mode::Force] {
        common::on_big_stack(move || {
            let o = run_whole(src, mode, true);
            assert_eq!(o.result, Ok(vec!["1".to_string()]), "{mode:?}");
            let c = ep9_frontend::keep_counts();
            assert_eq!((c.parked, c.resumed, c.dropped), (1, 0, 1), "{mode:?}");
        });
    }
}

/// The unit of a long ASCII text has no copy of it (`eval_text.rs` of `ep9_vm`): the string that eval
/// got is dead for the program, but `toString`, the first call of a function, the place of an error
/// and an eval inside read the text as before. The string is flat, a rope, a slice and a property
/// key; the function is of an indirect, a direct and a cached eval.
#[test]
fn a_text_without_a_copy_outlives_its_string() {
    let src = r#"
var pad = "// some text\n".repeat(25000);
function text(i) {
  return pad + "function f(x) { if (x > 1) { throw new Error('no ' + x) } return (y => y + " + i + ")(x) }\n" +
    "function late(z) { return eval('z + " + i + "') } [f, late, () => f.name]";
}
function flat(s) { s.charCodeAt(5); return s }
function direct(s) { let own = 7; return eval(s) }
var made = [];
made.push((0, eval)(flat(text(0))));
made.push((0, eval)(text(1)));
made.push((0, eval)(("//" + text(2) + "//").slice(2)));
made.push((0, eval)(flat(text(1))));
made.push(direct(text(4)), direct(flat(text(5))));
(function () { let s = text(6), o = {}; o[s] = 1; made.push((0, eval)(s)); o[s + ""]++; })();
gc();
for (var i = 0; i < 6; i++) pad.replace("some", "s" + i).charCodeAt(9);
gc();
for (var [f, late, name] of made) {
  var error; try { f(2) } catch (e) { error = e }
  print(f(1), late(1), name(), f, late, error.message, /:(25001:\d+)/.exec(error.stack)[1]);
}
"#;
    let whole = |i: u32| {
        format!(
            "{} {} f function f(x) {{ if (x > 1) {{ throw new Error('no ' + x) }} return (y => y + {i})(x) }} \
             function late(z) {{ return eval('z + {i}') }} no 2 25001:",
            1 + i,
            1 + i
        )
    };
    for (mode, stress) in [
        (Mode::Off, false),
        (Mode::On, false),
        (Mode::Force, false),
        (Mode::On, true),
    ] {
        common::on_big_stack(move || {
            let lines = run_whole(src, mode, stress).result.expect("no error");
            assert_eq!(lines.len(), 7);
            for (line, i) in lines.iter().zip([0, 1, 2, 1, 4, 5, 6]) {
                let start = whole(i);
                assert!(line.starts_with(&start), "{mode:?} {stress}: {line}");
            }
        });
    }
}

// ---- skeleton units (H04, `ep9_frontend` `recognize`) --------------------------------------

/// The unit of an indirect eval text whose function bodies the front end did not parse: the text
/// is lazy and keeps no parse state (that is how the test knows it). Its functions are found in
/// the eager unit at the first call: a getter, a static method, `super()`, a generator, a
/// function in a default value and one in an arrow function of the top level, the second one of
/// 2 equal texts, and captures of a `let`, a class name, a loop variable and a catch parameter.
#[test]
fn a_text_with_unparsed_bodies_runs_as_the_eager_one() {
    let src = r#"
(0, eval)(`
function early() { return late }
var twice = [function () { return late }, function () { return late }];
var tdz; try { early() } catch (e) { tdz = e.name + ": " + e.message }
let late = 1;
class A { constructor(x) { this.x = x } get g() { return this.x } static s() { return A.name } }
class B extends A { constructor(x) { super(x + 1); this.y = late } m() { return super.g + (() => super.g)() } }
var made = [B, A];
var gen = function* (n = (function () { return 2 })()) { while (n) yield n-- };
var outer = (a) => { let b = a + 1; return { inner() { return [a, b, late++].join() } } };
var inner = outer(1).inner;
var each = []; for (let i of [7, 8]) each.push(function () { return i++ });
var caught; try { null.x } catch (e) { caught = function () { return e.name } }
var own = function self(n) { return n ? self(n - 1) + 1 : typeof self };
var literal = { a: 1, f() { return super.toString === Object.prototype.toString }, ["c" + 1]: function () { return "c" } };
`);
print(tdz);
var before = [early, twice[1], inner, own, made[0]].map(String);
print(early(), twice[0](), twice[1](), twice[0] === twice[1]);
var b = new made[0](4);
print(b.x, b.y, b.g, b.m(), made[1].s(), b instanceof made[1]);
print([...gen()].join(), [...gen(3)].join(), inner(), inner(), inner());
print(each[0](), each[0](), each[1](), caught(), own(2));
print(literal.f(), literal.c1(), literal.c1.name);
gc();
print(before.join() === [early, twice[1], inner, own, made[0]].map(String).join(), before[1], inner.name);
"#;
    let src: &'static str = src;
    let want = [
        "ReferenceError: Cannot access 'late' before initialization",
        "1 1 1 false",
        "5 1 5 10 A true",
        "2,1 3,2,1 1,2,1 1,2,2 1,2,3",
        "7 8 8 TypeError function11",
        "true c c1",
        "true function () { return late } inner",
    ];
    check(src, &want);
    let force = common::on_big_stack(move || {
        let before = ep9_frontend::keep_counts().parked;
        let o = run_whole(src, Mode::Force, false);
        (o.lazy, o.eager, ep9_frontend::keep_counts().parked - before)
    });
    assert_eq!(force, (vec![true], 1, 0), "lazy, 1 eager compile, no state");
}

/// Classes with no constructor that stand outside the unparsed bodies and that function 0 does not
/// make itself: in an arrow function (also the module table of a bundle), in a default value and
/// as a parent class. The other functions of the text have inner functions, so the tables of the
/// lazy and the eager unit differ. Each function runs, and a class gives its own text.
#[test]
fn classes_outside_the_unparsed_bodies_have_no_constructor() {
    let src = r#"
(0, eval)(`
function one() { return (() => 1)() }
var make = () => { class Item { list() { return [1, 2].map(x => x + 1) } } return Item };
var modules = {
  1: (module, exports) => { class View { render() { return [1].map(x => x * 2) } } module.exports = View },
  2: function (module) { module.exports = function () { return 3 } } };
var mixin = B => class extends B { hi() { return [1].map(v => v + super.list().length) } };
var byDefault = function (Base = class {}) { return class extends Base { go() { return () => 5 } } };
class Child extends (class { up() { return (() => 6)() } }) { own() { return () => super.up() } }
var child = Child;
`);
print(one(), new (make())().list().join(), String(make()));
var m = {}; modules[1](m); print(new m.exports().render()); modules[2](m); print(m.exports());
print(new (mixin(make()))().hi(), new (byDefault())().go()(), new child().own()(), one());
"#;
    let want = [
        "1 2,3 class Item { list() { return [1, 2].map(x => x + 1) } }",
        "2",
        "3",
        "3 5 6 1",
    ];
    for (lazy, eager) in &counts(src, &want)[2..] {
        assert_eq!((lazy.as_slice(), *eager), (&[true][..], 1));
    }
}

/// The same skeleton text 2 times: the second one is a hit of the eval cache, and the 2 lazy
/// units share 1 eager unit. In another realm: a unit of its own.
#[test]
fn a_repeated_text_with_unparsed_bodies() {
    let src = r#"
var text = "var last = function () { return [typeof Array, this === globalThis].join() }";
(0, eval)(text); var one = last;
(0, eval)(text); var two = last;
print(one === two, one(), two());
var r = createRealm();
r.eval(text);
print(r.last(), r.last instanceof Function, Reflect.apply(r.last, undefined, []));
"#;
    let want = [
        "false function,true function,true",
        "function,true false function,true",
    ];
    for (_, eager) in &counts(src, &want)[1..] {
        assert_eq!(*eager, 2, "1 for each realm");
    }
}

// ---- functions that compile alone at their first call (`compile_one`) -----------------------
// The cases above run with it too. The lines are node's, whatever the front end answers: where it
// gives no fragment, the function comes from the whole text.

/// A function compiles alone or with the whole text, once.
#[test]
fn a_function_compiles_alone_or_with_the_whole_text() {
    let src = r#"(0, eval)("function t() { return 1 }"); print(t(), t());"#;
    for mode in [Mode::On, Mode::Force] {
        let (o, (asked, got)) = common::on_big_stack(move || (run(src, mode, false), ONE.get()));
        assert_eq!(o.result, Ok(vec!["1 1".to_string()]), "{mode:?}");
        assert_eq!((asked, got + o.eager), (1, 1), "{mode:?}");
    }
}

/// Each function that compiles alone reads and copies the scopes around it. Below many of them, or
/// under long names, the whole text compiles after a few functions.
#[test]
fn functions_below_many_scopes_take_the_whole_text() {
    let blocks = r#"
var list = Array.from({ length: 100 }, (_, i) => "function () { return " + i + " }").join();
(0, eval)("{".repeat(1000) + "var fs = [" + list + "];" + "}".repeat(1000));
var sum = 0; for (var f of fs) sum += f(); print(sum);
"#;
    let names = r#"
var names = Array.from({ length: 100 }, (_, i) => "n".repeat(1000) + i);
var list = Array.from({ length: 100 }, (_, i) => "function () { return " + i + " }").join();
(0, eval)("(function () { let " + names.join() + "; globalThis.g = function () { return [" + names.join() + "] }; globalThis.fs = [" + list + "]; })()");
var sum = g().length; for (var f of fs) sum += f(); print(sum);
"#;
    for (src, sum, most) in [(blocks, "4950", 3), (names, "5050", 40)] {
        let (o, (asked, got)) =
            common::on_big_stack(move || (run(src, Mode::On, false), ONE.get()));
        assert_eq!(o.result, Ok(vec![sum.to_string()]));
        assert_eq!((asked, o.eager), (got, 1));
        assert!((1..=most).contains(&asked), "{asked} functions alone");
    }
}

case!(
    every_call_path_of_a_function_that_compiles_alone,
    r##"
var log = [];
(0, eval)(`
function plain(a, b) { return "plain" + a + b }
function Made(x) { this.x = x; if (!new.target) return "called" }
Made.prototype.get = function () { return this.x };
function bound(a, b) { return [this.t, a, b].join() }
var Base = class Base { constructor(v) { this.v = v } who() { return "base" + this.v } static make(v) { return new this(v) } }
var Derived = class Derived extends Base { f = () => this.v + 1; constructor(v) { super(v * 2); this.w = v } who() { return super.who() + "d" } get g() { return this.w } set g(v) { this.w = v + 1 } }
var obj = { get lazy() { return "got" }, set lazy(v) { log.push("set" + v) }, *[Symbol.iterator]() { yield 1; yield* [2, 3] }, toString() { return "str" }, valueOf() { return 42 }, toJSON(k) { return "json" + k } };
function* gen(n) { try { while (n) { var got = yield n--; if (got) log.push("sent" + got) } } finally { log.push("closed") } }
async function later(v) { var w = await v; log.push("later" + w); return w + 1 }
async function* stream(n) { for (var i = 0; i < n; i++) yield i }
var arrow = (a, b = (() => a + 1)()) => [a, b].join();
function Trap(target, self, args) { return "trapped" + args.length }
function compare(a, b) { return b - a }
function spread(...all) { return all.length + all.join("") }
`);
print(plain(1, 2), new Made(3).get(), Made(4));
print(bound.bind({ t: "t" }, "a")("b"), bound.call({ t: "c" }, 1, 2), bound.apply({ t: "p" }, [3, 4]));
print(Reflect.apply(plain, null, [5, 6]), Reflect.construct(Made, [7]).get(), Reflect.construct(Made, [8], Base) instanceof Base);
var d = Derived.make(5);
print(d.who(), d.f(), d.g, (d.g = 9, d.g), d.x);
print(obj.lazy, (obj.lazy = 1, log.pop()), [...obj].join(), `${obj}`, obj * 2, JSON.stringify({ k: obj }));
var it = gen(3);
print(it.next().value, it.next("A").value, it.return(9).value, log.splice(0).join());
print(arrow(1), arrow(1, 5), new Proxy(plain, { apply: Trap })(1, 2, 3), [3, 1, 2].sort(compare).join(), spread(...[1, 2], 3));
later(1).then(function (v) { log.push("then" + v) });
(async function () { for await (var v of stream(3)) log.push("s" + v); print(log.join()) })();
"##,
    [
        "plain12 3 called",
        "t,a,b c,1,2 p,3,4",
        "plain56 7 true",
        "base10d 11 5 10 undefined",
        r#"got set1 1,2,3 str 84 {"k":"jsonk"}"#,
        "3 2 9 sentA,closed",
        "1,2 1,5 trapped3 3,2,1 3123",
        "later1,then2,s0,s1,s2"
    ]
);

case!(
    functions_inside_functions_compile_one_by_one,
    r##"
(0, eval)(`
var x = 1;
function a(p) {
  let q = p * 10;
  function b(r) {
    var s = () => { q++; return function c(t) { return [x, p, q, r, t, arguments.length, typeof this].join() } };
    return { s, again: b, up: () => q };
  }
  class K { #v = q; read() { return (() => this.#v + p)() } static twice(k) { return [k.#v, k.read()].join() } }
  return { b, K };
}
`);
var one = a(1), two = a(2);
var b1 = one.b(5), b2 = two.b(6);
print(b1.s()(7), b2.s()(8), b1.s()(9), b1.up(), b2.up());
print(b1.again(1).s()(2), new one.K().read(), two.K.twice(new two.K()));
print(one.b === two.b, one.b === one.b, b1.again === one.b, one.b.name, one.K.name, b1.s().name, b1.s.name);
var fs = []; for (var i = 0; i < 4; i++) fs.push(a(i));
print(fs.map(function (o) { return o.b(1).s()(2) }).join(" "));
"##,
    [
        "1,1,11,5,7,1,object 1,2,21,6,8,1,object 1,1,12,5,9,1,object 12 21",
        "1,1,13,1,2,1,object 14 21,23",
        "false true true b K c s",
        "1,0,1,1,2,1,object 1,1,11,1,2,1,object 1,2,21,1,2,1,object 1,3,31,1,2,1,object"
    ]
);

// The stack lines without the names: ep9 gives no type name there (`at first`, not `at Object.first`).
case!(
    positions_and_texts_of_functions_that_compile_alone,
    r##"
(0, eval)(`
function outer() {
  return {
    first: function first() { return new Error("e1") },
    /* a comment */ second() {
      var inner = function inner() {
        return   new Error("e2");
      };
      return inner();
    },
    third: (a, b) => { throw new Error(a + b) },
  };
}
`);
function places(e) { return e.stack.split("\n").slice(1, 4).filter(function (l) { return /<anonymous>:\d|<eval>/.test(l) }).map(function (l) { return /(\d+:\d+)\)?$/.exec(l)[1] }).join(" | ") }
var before = outer.toString();
var o = outer();
var t = o.second + "", f = o.first + "";
print(places(o.first()));
print(places(o.second()));
try { o.third("k") } catch (e) { print(places(e), e.constructor.name) }
print(before === String(outer), t === o.second + "", f === o.first + "");
print(f); print(t.length, String(o.third), o.third.length, outer.length);
"##,
    [
        "4:38",
        "7:18 | 9:14",
        "11:30 Error",
        "true true true",
        r#"function first() { return new Error("e1") }"#,
        "118 (a, b) => { throw new Error(a + b) } 2 0"
    ]
);

case!(
    a_template_object_belongs_to_its_place_in_the_text,
    r##"
var text = `
function tag(s) { return s }
function make() { return function site() { return tag\`a\${1}b\` } }
function other() { return tag\`a\${1}b\` }
`;
(0, eval)(text);
var s1 = make(), s2 = make();
var t1 = s1();
print(t1 === s1(), t1 === s2(), t1 === make()(), t1 === other(), other() === other(), t1.raw.join());
(0, eval)(text);
print(t1 === make()(), make()() === make()(), Object.isFrozen(make()()));
"##,
    ["true true true false true a,b", "false true true"]
);

case!(
    direct_eval_inside_a_function_that_compiles_alone,
    r##"
(0, eval)(`
function f(a, b) { eval("var made = a + b; a = 5"); return [made, a, arguments[0], eval("new.target"), eval("arguments.length")].join() }
class P { hi() { return "P" + this.n } }
var C = class C extends P {
  #secret = 3; n = eval("1 + 1");
  constructor() { eval("super()"); this.t = eval("new.target === C") }
  m() { return () => eval("super.hi() + this.#secret + this.#hidden()") }
  #hidden() { return "h" }
  nested() { return { k() { return (() => eval("typeof super.hi + super.toString.name"))() } } }
  static read(o) { return function () { return eval("#secret in o && o.#secret") } }
}
function g() { var v = 1; { let v = 2; var h = function () { return eval("(() => v++)()") } } return [h(), h(), v].join() }
function strict() { "use strict"; eval("var hidden = 1"); return typeof hidden }
var direct = function (n) { return eval("(function (m) { return n + m + eval('m * 2') })") };
`);
print(f(1, 2)); var c = new C(); print(c.t, c.n, c.m()(), c.nested().k(), C.read(c)());
print(g(), strict(), direct(10)(1));
function t(s) { try { return String((0, eval)(s)) } catch (e) { return e.name } }
print(t("(function () { return eval('super.x') })()"), t("({ m() { return (() => eval('super()'))() } }).m()"), t("(() => eval('new.target'))()"), t("(() => eval('arguments'))()"));
"##,
    [
        "3,5,5,,2",
        "true 2 P23h undefinedtoString 3",
        "2,3,1 undefined 13",
        "SyntaxError SyntaxError SyntaxError ReferenceError"
    ]
);

case!(
    scopes_around_a_function_that_compiles_alone,
    r##"
function t(f) { try { return String(f()) } catch (e) { return e.name + ": " + e.message } }
(0, eval)(`
var early = function () { return late };
var first = t(early);
let late = "L";
function sloppy(a, a2) { a2 = 9; return [arguments[1], this === globalThis].join() }
function strict(a, a2) { "use strict"; a2 = 9; return [arguments[1], this === undefined].join() }
var fact = function self(n) { return n < 2 ? 1 : n * self(n - 1) };
function defaults(a, b = () => a, c = function () { return b() + arguments.length }) { var a = 5; return [a, b(), c(1, 2)].join() }
function loops() { var fs = []; for (let i = 0, k = () => i; i < 3; i++) fs.push(() => i * 10 + k()); return fs.map((f) => f()).join() }
function caught() { try { throw { m: 1 } } catch ({ m }) { return (() => m + 1)() } }
function hoisted() { return typeof inner + typeof v; function inner() {} var v }
function assign() { const c = 1; return () => { c = 2 } }
function withs(o) { with (o) { return (function () { return p + (() => q)() })() } }
var q = "Q";
function units() { return ["\\ud800".charCodeAt(0), "\\u{1F600}".length, "é€".length, "\\udc00\\ud800".length].join() }
function labels(n) { a: for (;;) { for (;;) { if (n--) continue a; break a } } return n }
var A = class A { static #n = 0; static next() { return ++A.#n } static { this.block = () => A.next() + "b" } [(() => "computed")()]() { return super.constructor === Object } }
`);
print(first, early(), sloppy(1, 2), strict(1, 2), fact(5));
print(defaults(1), loops(), caught(), hoisted(), t(assign()));
print(withs({ p: "P" }), withs({ p: "P", q: "O" }), units(), labels(3));
print(A.next(), A.block(), new A().computed());
"##,
    [
        "ReferenceError: Cannot access 'late' before initialization L 9,true 2,true 120",
        "5,1,3 0,10,20 2 functionundefined TypeError: Assignment to constant variable.",
        "PQ PO 55296,2,2,2 -1",
        "1 2b true"
    ]
);

case!(
    a_repeated_text_whose_functions_compile_alone,
    r##"
var text = "var api = (function () { return { count: 0, up(by) { var self = this; function add(v) { self.count += v; return self.count } return add(by) }, make: function (k) { return function () { return k + '!' } } } })";
var out = [];
for (var i = 0; i < 5; i++) {
  (0, eval)(text);
  var o = api();
  out.push(o.up(i), o.up(1), o.make("k" + i)());
  if (i == 2) gc();
}
print(out.join());
"##,
    ["0,1,k0!,1,2,k1!,2,3,k2!,3,4,k3!,4,5,k4!"]
);

plain_case!(
    another_realm_whose_functions_compile_alone,
    r##"
var text = "var api = (function () { return { up(by) { return (() => by + 1)() }, make: function (k) { return function () { return k + '!' } } } })";
(0, eval)(text); print(api().up(1));
var r = createRealm();
r.eval(text);
print(r.api().up(3), r.api().make instanceof r.Function, r.api() instanceof Object);
r = null; o = null; api = null; gc(); gc();
(0, eval)(text); print(api().up(4));
"##,
    ["2", "4 true false", "5"]
);

// Over the bound of the VM (`lazy_eval.rs`, 256 functions): the rest comes from the whole text.
plain_case!(
    more_functions_than_compile_alone,
    r##"
var text = "", n = 400;
for (var i = 0; i < n; i++) text += "function f" + i + "(a) { return { v: a + " + i + ", again: function g" + i + "() { return f" + ((i * 7) % n) + "(a).v } } }\n";
(0, eval)(text + "/*" + " ".repeat(8000) + "*/");
var sum = 0, sum2 = 0, names = 0;
for (var i = 0; i < n; i++) { var o = globalThis["f" + i](1); sum += o.v; sum2 += o.again(); names += o.again.name === "g" + i }
print(sum, sum2, names, f7(1).again(), f399.name, String(f399).length);
"##,
    ["80200 80200 400 50 f399 87"]
);

/// `Isolate::off_heap_bytes`: the tables and the texts of the units. A text counts once, also when functions
/// of it compile later, each as a unit of its own. No garbage collection frees them.
#[test]
fn the_code_of_an_isolate_counts_outside_of_its_heap() {
    common::on_big_stack(|| {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&HOOKS),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        iso.set_lazy_eval_hooks(Some(&LAZY_FORCE));
        // How much the code grows by a run of `src`.
        let mut grows = |src: &str| {
            let before = iso.off_heap_bytes();
            let options = SourceOpts::script(Strictness::Sloppy);
            let unit = ep9_frontend::compile(src, options, CompileOptions::default());
            let unit = unit.expect("the test script compiles");
            iso.with_cx(|cx| cx.run_script(unit, "test.js").map(|_| ()))
                .expect("no exception");
            iso.collect_garbage();
            iso.off_heap_bytes() - before
        };
        let small = grows("1");
        assert!((1..10_000).contains(&small), "{small}");
        let text = grows(
            "var t = ' '.repeat(1e6); for (var i = 0; i < 50; i++) t += \
             'function f' + i + '(a) { return a + ' + i + ' }'; (0, eval)(t);",
        );
        assert!((1_000_000..1_100_000).contains(&text), "{text}");
        let calls = grows("for (var i = 0; i < 50; i++) globalThis['f' + i](1)");
        assert!((10_000..500_000).contains(&calls), "{calls}");
        assert_eq!(grows("1"), small);
    });
}
