//! Tests of eval and the `Function` constructor in the VM (P3-EVAL-VM): the compiler hook
//! contract with hand-built units (ep9_vm has no edge to the front end, not even as a
//! dev-dependency), runtime ids 7 and 27-28, the failure mapping (D7) and the isolate with no
//! hook (O2), and the host hook HostEnsureCanCompileStrings (`host.rs`, M6-P2 REALM-CLOSE).
//! Every case runs under every dispatch expansion, with and without GC stress. The
//! JS-level tests (the real front end: direct vs indirect, sloppy vs strict, `.eval_ext`,
//! `with`) are in `crates/ep9_builtins/tests/eval.rs`.

use ep9_bytecode::{
    CodeKind, EvalContext, FunctionCtorKind, FunctionId, FunctionMeta, HandlerKind, RegisterList,
    RuntimeId, ScopeKind, UnitBuilder, UnitOptions, VerifiedUnit, shared_text,
};

use super::{Asm, Run, config, meta, on_big_stack, opts, run_in, unit_with_scopes};
use crate::{CompileFailure, CompileResult, CompilerHooks, Dispatch, IsolateConfig};

/// Options of a hand-built eval unit.
fn eval_opts() -> UnitOptions {
    UnitOptions {
        code_kind: CodeKind::Eval,
        ..opts()
    }
}

/// An eval unit of the functions `fns` (function 0 first).
fn eval_unit(fns: Vec<ep9_bytecode::FunctionCode>) -> VerifiedUnit {
    let mut u = UnitBuilder::new("", eval_opts());
    for (i, f) in fns.into_iter().enumerate() {
        u.set_function(FunctionId(i as u32), f);
    }
    u.finish().unwrap()
}

/// Function 0 of an eval unit.
fn eval_entry() -> Asm {
    Asm::new(FunctionMeta::entry(CodeKind::Eval, false, 0))
}

/// `return 42`.
fn unit_42() -> VerifiedUnit {
    let mut s = eval_entry();
    s.b.lda_smi(42).return_();
    eval_unit(vec![s.finish()])
}

/// Sloppy eval code `var v; function fn() { return 9 }`: DeclareEvalFunction("fn", closure),
/// DeclareEvalVar("v"), then `return 1`.
fn unit_decl() -> VerifiedUnit {
    let mut s = eval_entry();
    let args = s.b.new_register_list(2);
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.star(args.get(1));
    s.lda_str("fn");
    s.b.star(args.get(0));
    s.b.call_runtime(RuntimeId::DeclareEvalFunction, args, 2);
    s.lda_str("v");
    s.b.star(args.get(0));
    s.b.call_runtime(
        RuntimeId::DeclareEvalVar,
        RegisterList::new(args.first().local_index().unwrap(), 1),
        1,
    );
    s.b.lda_smi(1).return_();
    let mut f = Asm::new(meta("fn", 0, 0, 0, 0));
    f.b.lda_smi(9).return_();
    eval_unit(vec![s.finish(), f.finish()])
}

/// The number of `var` names of [`unit_decl_many`].
const MANY_VARS: usize = 8;

/// Sloppy eval code `function fn() { return 9 } var v0, .., v7`: DeclareEvalFunction("fn",
/// closure), then DeclareEvalVar per var name, then `return 1`.
fn unit_decl_many() -> VerifiedUnit {
    let mut s = eval_entry();
    let args = s.b.new_register_list(2);
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.star(args.get(1));
    s.lda_str("fn");
    s.b.star(args.get(0));
    s.b.call_runtime(RuntimeId::DeclareEvalFunction, args, 2);
    let one = RegisterList::new(args.first().local_index().unwrap(), 1);
    for i in 0..MANY_VARS {
        s.lda_str(&format!("v{i}"));
        s.b.star(args.get(0));
        s.b.call_runtime(RuntimeId::DeclareEvalVar, one, 1);
    }
    s.b.lda_smi(1).return_();
    let mut f = Asm::new(meta("fn", 0, 0, 0, 0));
    f.b.lda_smi(9).return_();
    eval_unit(vec![s.finish(), f.finish()])
}

/// The `Function("a", "return a")` unit of the FNCTOR contract (D8): function 0 returns a
/// closure of function 1, which returns its argument.
fn unit_identity_function() -> VerifiedUnit {
    let mut s = eval_entry();
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.return_();
    let mut f = Asm::new(meta("anonymous", 1, 0, 0, 0));
    let a = f.b.parameter(0);
    f.b.ldar(a).return_();
    eval_unit(vec![s.finish(), f.finish()])
}

/// The test hook: a source text names the unit or the failure it gives.
fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    match source {
        "unit42" => Ok(unit_42()),
        "decl" => Ok(unit_decl()),
        "decl_many" => Ok(unit_decl_many()),
        // Direct eval at a sloppy script's top level: only `direct` is set.
        "direct?" if ctx.direct && !ctx.strict && !ctx.in_function => Ok(unit_42()),
        "syntax" => Err(CompileFailure::Syntax("bad token".into())),
        "range" => Err(CompileFailure::Range("too deep".into())),
        "unsupported" => Err(CompileFailure::Unsupported("a thing".into())),
        "internal" => Err(CompileFailure::Internal("verifier".into())),
        _ => Err(CompileFailure::Syntax(format!(
            "unknown test source {source:?}"
        ))),
    }
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    match (kind, params, body) {
        (FunctionCtorKind::Normal, "a", "return a") => Ok(unit_identity_function()),
        (FunctionCtorKind::Normal, "a,b", "") => Err(CompileFailure::Syntax("params a,b".into())),
        _ => Err(CompileFailure::Unsupported(format!(
            "{kind:?} {params:?} {body:?}"
        ))),
    }
}

fn hook_script(_source: &str) -> CompileResult {
    Err(CompileFailure::Unsupported("scripts".into()))
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// Runs the unit from `make` under every dispatch expansion, with and without GC stress, on
/// isolates with `hooks`; all runs must agree.
fn run_every(make: fn() -> VerifiedUnit, hooks: Option<&'static CompilerHooks>) -> Run {
    let mut first: Option<(String, Run)> = None;
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let r = on_big_stack(move || {
                let c = IsolateConfig {
                    compiler: hooks,
                    ..config(d, stress)
                };
                run_in(c, make())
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

/// `print(eval(<acc>))` through the global `eval` (an indirect call), inside
/// `try { ... } catch (e) { print(e) }`.
fn print_indirect(s: &mut Asm, source: &str) {
    s.lda_str(source);
    let a0 = s.a.get(0);
    s.b.star(a0);
    s.lda_global("eval");
    let f = s.f;
    s.b.star(f);
    s.b.call_undefined_receiver1(f, a0, s.call);
    s.print_acc();
}

/// `print(eval(source))` as a direct eval: `ResolvePossiblyDirectEval(%eval%, source,
/// <current function>, scope 0, 0)`, then a call of its result with the source.
fn print_direct(s: &mut Asm, source: &str) {
    let r = s.b.new_register_list(5);
    let callee = s.b.new_register();
    s.lda_global("eval");
    s.b.star(r.get(0));
    s.lda_str(source);
    s.b.star(r.get(1));
    s.b.lda_current_function().star(r.get(2));
    s.b.lda_smi(0).star(r.get(3));
    s.b.lda_smi(0).star(r.get(4));
    s.b.call_runtime(RuntimeId::ResolvePossiblyDirectEval, r, 5);
    s.b.star(callee);
    s.b.call_undefined_receiver1(callee, r.get(1), s.call);
    s.print_acc();
}

/// Wraps `body` in `try { body } catch (e) { print(e) }` (ToString of the error: "Name:
/// message").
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

/// A script with a script scope 0 (the direct eval's scope operand).
fn script_unit(s: Asm) -> VerifiedUnit {
    unit_with_scopes(
        "",
        vec![(ScopeKind::Script, None, vec![])],
        vec![s.finish()],
    )
}

/// O2: with no compiler hook, `eval(string)` (indirect and direct) and `Function(...)` throw
/// an EvalError; `eval` of a value that is not a string returns it without the hook.
#[test]
fn no_compiler_hook_is_an_eval_error() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        // eval(5) -> 5 (PerformEval step 2 comes before HostEnsureCanCompileStrings).
        s.b.lda_smi(5).star(s.a.get(0));
        s.lda_global("eval");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver1(f, s.a.get(0), s.call);
        s.print_acc();
        try_print(&mut s, |s| print_indirect(s, "unit42"));
        try_print(&mut s, |s| print_direct(s, "unit42"));
        try_print(&mut s, |s| {
            let (f, args) = (s.f, s.a);
            s.lda_global("Function");
            s.b.star(f);
            s.b.call_undefined_receiver0(f, s.call);
            let _ = args;
            s.print_acc();
        });
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, None);
    let e = "EvalError: code generation from strings is not available (no compiler hook)";
    assert_eq!(r.output, ["5", e, e, e]);
}

/// D7: Syntax -> SyntaxError, Range -> RangeError, Unsupported -> the v0 not-implemented
/// Error "unsupported: <f>" (never a SyntaxError), Internal -> an internal error.
#[test]
fn compile_failures_map_to_errors() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        for src in ["syntax", "range", "unsupported", "internal"] {
            try_print(&mut s, |s| print_indirect(s, src));
        }
        try_print(&mut s, |s| print_direct(s, "unsupported"));
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, Some(&HOOKS));
    assert_eq!(
        r.output,
        [
            "SyntaxError: bad token",
            "RangeError: too deep",
            "Error: not implemented in ep9 v0: unsupported: a thing",
            "Error: ep9 internal error: verifier",
            "Error: not implemented in ep9 v0: unsupported: a thing",
        ]
    );
}

/// Indirect and direct eval run the hook's unit (function 0's return value is the result);
/// the direct one gets an EvalContext with `direct` set; `eval(5)` is 5 and `eval()` is
/// undefined.
#[test]
fn eval_runs_the_hook_unit() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        print_indirect(&mut s, "unit42");
        print_direct(&mut s, "direct?");
        // eval() with no argument: undefined.
        s.lda_global("eval");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver0(f, s.call);
        s.print_acc();
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, Some(&HOOKS));
    assert_eq!(r.output, ["42", "42", "undefined"]);
}

/// Ids 27-28 at the global level (indirect eval code): CreateGlobalFunctionBinding and
/// CreateGlobalVarBinding with D = true, so both are configurable (`delete` gives true).
#[test]
fn declare_eval_ids_make_configurable_globals() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let g = s.b.new_register();
        print_indirect(&mut s, "decl");
        // fn() -> 9, v -> undefined
        s.lda_global("fn");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver0(f, s.call);
        s.print_acc();
        s.lda_global("v");
        s.print_acc();
        // delete globalThis.v, delete globalThis.fn
        for name in ["v", "fn"] {
            s.lda_global("globalThis");
            s.b.star(g);
            s.lda_str(name);
            s.b.delete_property_sloppy(g);
            s.print_acc();
        }
        // A second run of the same code finds no binding to keep and makes them again.
        print_indirect(&mut s, "decl");
        s.lda_global("v");
        s.print_acc();
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, Some(&HOOKS));
    assert_eq!(
        r.output,
        ["1", "9", "undefined", "true", "true", "1", "undefined"]
    );
}

/// A run of sloppy eval code decodes its prologue once, however many names it declares: the
/// first DeclareEval* call of the run checks every name (EvalDeclarationInstantiation), the
/// later calls find that they are not the first without decoding function 0 again (P3 review:
/// one decode per call made a run with D names cost D times the function length). Two runs,
/// each a new unit: two decodes.
#[test]
fn eval_prologue_is_decoded_once_per_run() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        print_indirect(&mut s, "decl_many");
        print_indirect(&mut s, "decl_many");
        s.lda_global("fn");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver0(f, s.call);
        s.print_acc();
        s.lda_global("v7");
        s.print_acc();
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let (r, decodes) = on_big_stack(move || {
                crate::interp::slow::PROLOGUE_DECODES.with(|n| n.set(0));
                let c = IsolateConfig {
                    compiler: Some(&HOOKS),
                    ..config(d, stress)
                };
                let r = run_in(c, make());
                (r, crate::interp::slow::PROLOGUE_DECODES.with(|n| n.get()))
            });
            let label = format!("{} stress={stress}", d.name());
            assert_eq!(r.output, ["1", "1", "9", "undefined"], "{label}");
            assert_eq!(decodes, 2, "{label}: 2 runs of {} names", MANY_VARS + 1);
        }
    }
}

/// The Function constructor runs function 0 of the hook's unit (the FNCTOR contract, D8) and
/// returns the closure it gives: `Function("a", "return a")(7)` and `new Function(...)`. The
/// parameters are joined with ","; the body is the last argument ("" when absent).
#[test]
fn function_constructor_runs_function_zero() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let args = s.b.new_register_list(2);
        let g = s.b.new_register();
        let f = s.f;
        s.lda_str("a");
        s.b.star(args.get(0));
        s.lda_str("return a");
        s.b.star(args.get(1));
        s.lda_global("Function");
        s.b.star(f);
        s.b.call_undefined_receiver2(f, args.get(0), args.get(1), s.call);
        s.b.star(g);
        s.b.lda_smi(7).star(args.get(0));
        s.b.call_undefined_receiver1(g, args.get(0), s.call);
        s.print_acc();
        // new Function("a", "return a")(8)
        s.lda_str("a");
        s.b.star(args.get(0));
        s.lda_global("Function");
        s.b.star(f);
        s.b.construct(f, args, 2, s.call);
        s.b.star(g);
        s.b.lda_smi(8).star(args.get(0));
        s.b.call_undefined_receiver1(g, args.get(0), s.call);
        s.print_acc();
        // Function("a", "b", ""): params "a,b", body "".
        try_print(&mut s, |s| {
            let f = s.f;
            s.lda_str("a");
            s.b.star(s.a.get(0));
            s.lda_str("b");
            s.b.star(s.a.get(1));
            s.lda_str("");
            s.b.star(s.a.get(2));
            s.lda_global("Function");
            s.b.star(f);
            s.b.call_undefined_receiver(f, s.a, 3, s.call);
            s.print_acc();
        });
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, Some(&HOOKS));
    assert_eq!(r.output, ["7", "8", "SyntaxError: params a,b"]);
}

/// ResolvePossiblyDirectEval gives the callee back when it is not %eval% or the source is
/// not a string (the call then goes on as written).
#[test]
fn resolve_gives_the_callee_back() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let r = s.b.new_register_list(5);
        for (callee, src) in [("print", true), ("eval", false)] {
            s.lda_global(callee);
            s.b.star(r.get(0));
            if src {
                s.lda_str("unit42");
            } else {
                s.b.lda_smi(3);
            }
            s.b.star(r.get(1));
            s.b.lda_current_function().star(r.get(2));
            s.b.lda_smi(0).star(r.get(3));
            s.b.lda_smi(0).star(r.get(4));
            s.b.call_runtime(RuntimeId::ResolvePossiblyDirectEval, r, 5);
            s.b.test_equal_strict(r.get(0), s.cmp);
            s.print_acc();
        }
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let r = run_every(make, Some(&HOOKS));
    assert_eq!(r.output, ["true", "true"]);
}

// ---- HostEnsureCanCompileStrings (§19.2.1.2; M6-P2 REALM-CLOSE, V9-A12) ------------------------

thread_local! {
    /// The calls of [`record`] on this thread: "<parameters> <body> direct=<d> realm=<tag>".
    static SEEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn take_seen() -> Vec<String> {
    SEEN.with_borrow_mut(std::mem::take)
}

/// The test HostEnsureCanCompileStrings hook: it reads the global `realmTag` of the realm it
/// runs in (ABI code in the hook, then a collection), records the call, and refuses three
/// bodies: "deny" with an EvalError, "deny-silent" with an `Err` and no pending exception,
/// "throw-value" by throwing 7.
fn record(
    cx: &mut crate::Cx<'_>,
    parameters: &[String],
    body: &str,
    direct: bool,
) -> crate::JsResult<()> {
    let g = cx.global();
    let tag = cx.get(g, "realmTag")?;
    let tag = cx.display(tag);
    cx.collect_garbage();
    SEEN.with_borrow_mut(|s| {
        s.push(format!(
            "{parameters:?} {body:?} direct={direct} realm={tag}"
        ))
    });
    match body {
        "deny" => Err(cx.throw_error(crate::ErrorKind::EvalError, "denied")),
        "deny-silent" => Err(ep9_value::Throw),
        "throw-value" => Err(cx.throw(crate::Local::int32(7))),
        _ => Ok(()),
    }
}

/// A hook that refuses every text.
fn deny_all(
    cx: &mut crate::Cx<'_>,
    _parameters: &[String],
    body: &str,
    _direct: bool,
) -> crate::JsResult<()> {
    Err(cx.throw_error(crate::ErrorKind::EvalError, &format!("no: {body}")))
}

/// `print(Function(p1, .., pn, body))` inside try/catch: the call's result (a function) or
/// the error.
fn print_function(s: &mut Asm, strings: &[&str]) {
    try_print(s, |s| {
        let f = s.f;
        for (i, t) in strings.iter().enumerate() {
            s.lda_str(t);
            s.b.star(s.a.get(i as u32));
        }
        s.lda_global("Function");
        s.b.star(f);
        let n = strings.len() as u32;
        let list = match n {
            0 => RegisterList::EMPTY,
            _ => RegisterList::new(s.a.first().local_index().unwrap(), n),
        };
        s.b.call_undefined_receiver(f, list, n, s.call);
        s.b.lda_smi(1);
        s.print_acc();
    });
}

/// Runs the unit from `make` under every dispatch, with and without GC stress, on an isolate
/// with [`HOOKS`], the global `realmTag` = "one" and the compile-strings hook `hook`; all runs
/// must agree. Returns the run and the [`record`] calls.
fn run_hooked(
    make: fn() -> VerifiedUnit,
    hook: Option<crate::host::CompileStringsHook>,
) -> (Run, Vec<String>) {
    let mut first: Option<(String, (Run, Vec<String>))> = None;
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let r = on_big_stack(move || {
                let mut iso = super::isolate(IsolateConfig {
                    compiler: Some(&HOOKS),
                    ..config(d, stress)
                });
                iso.set_compile_strings_hook(hook);
                iso.with_cx(|cx| {
                    let (g, one) = (cx.global(), cx.new_string("one")?);
                    cx.set(g, "realmTag", one, true)
                })
                .unwrap();
                super::take_output();
                take_seen();
                let result = iso.with_cx_checkpoint(|cx| {
                    cx.run_script(make(), "test.js").map(|v| cx.display(v))
                });
                let output = super::take_output();
                iso.collect_garbage();
                iso.verify_heap().unwrap();
                (Run { result, output }, take_seen())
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

/// The hook runs at the one compile point of code from strings, with the spec's arguments:
/// indirect eval (« », x, false), direct eval (« », x, true) and the Function constructor
/// (the ToString of each parameter, the body, false); `eval(5)` asks nothing. It runs before
/// the compiler hook: a refused text never reaches it ([`hook_eval`] would give a
/// SyntaxError for "deny"). A refusal is the hook's throw (an EvalError, or any value); an
/// `Err` with no pending exception is the VM's EvalError.
#[test]
fn the_compile_strings_hook_runs_before_each_compile_and_can_refuse() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        print_indirect(&mut s, "unit42");
        print_direct(&mut s, "direct?");
        s.b.lda_smi(5).star(s.a.get(0));
        s.lda_global("eval");
        let f = s.f;
        s.b.star(f);
        s.b.call_undefined_receiver1(f, s.a.get(0), s.call);
        s.print_acc();
        print_function(&mut s, &["a", "return a"]);
        for src in ["deny", "deny-silent", "throw-value"] {
            try_print(&mut s, |s| print_indirect(s, src));
        }
        try_print(&mut s, |s| print_direct(s, "deny"));
        print_function(&mut s, &["a", "b", "deny"]);
        print_function(&mut s, &[]);
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    let (r, seen) = run_hooked(make, Some(record));
    assert_eq!(r.result.as_deref(), Ok("undefined"));
    let silent = "EvalError: code generation from strings disallowed for this realm";
    assert_eq!(
        r.output,
        [
            "42",
            "42",
            "5",
            "1",
            "EvalError: denied",
            silent,
            "7",
            "EvalError: denied",
            "EvalError: denied",
            "Error: not implemented in ep9 v0: unsupported: Normal \"\" \"\"",
        ]
    );
    assert_eq!(
        seen,
        [
            "[] \"unit42\" direct=false realm=one",
            "[] \"direct?\" direct=true realm=one",
            "[\"a\"] \"return a\" direct=false realm=one",
            "[] \"deny\" direct=false realm=one",
            "[] \"deny-silent\" direct=false realm=one",
            "[] \"throw-value\" direct=false realm=one",
            "[] \"deny\" direct=true realm=one",
            "[\"a\", \"b\"] \"deny\" direct=false realm=one",
            "[] \"\" direct=false realm=one",
        ]
    );
    // With no hook, the same code compiles each text (the default host allows).
    let (r, seen) = run_hooked(make, None);
    assert_eq!(&r.output[..4], ["42", "42", "5", "1"]);
    assert_eq!(r.output[4], "SyntaxError: unknown test source \"deny\"");
    assert!(seen.is_empty());
}

/// The hook runs in the callee realm (§19.2.1.2 calleeRealm): `%eval%` and `Function` of a
/// second realm, called from the first, give the hook the second realm. `Cx::evaluate_script`
/// (a host's own script) asks no hook, and neither does `eval` of a value that is not a
/// string.
#[test]
fn the_compile_strings_hook_runs_in_the_callee_realm() {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let (r, seen) = on_big_stack(move || {
                let mut iso = super::isolate(IsolateConfig {
                    compiler: Some(&HOOKS),
                    ..config(d, stress)
                });
                iso.set_compile_strings_hook(Some(record));
                take_seen();
                let r = iso.with_cx(|cx| {
                    let (g1, one) = (cx.global(), cx.new_string("one")?);
                    cx.set(g1, "realmTag", one, true)?;
                    let g2 = cx.create_realm()?;
                    let two = cx.new_string("two")?;
                    cx.set(g2, "realmTag", two, true)?;
                    let (eval1, eval2) = (cx.get(g1, "eval")?, cx.get(g2, "eval")?);
                    let function2 = cx.get(g2, "Function")?;
                    let text = cx.new_string("unit42")?;
                    let a = cx.call(eval2, g1, &[text.into()])?;
                    let b = cx.call(eval1, g1, &[text.into()])?;
                    let (p, body) = (cx.new_string("a")?, cx.new_string("return a")?);
                    let id = cx.call(function2, g1, &[p.into(), body.into()])?;
                    let c = cx.call(id, g1, &[crate::Local::int32(3)])?;
                    let script = cx.evaluate_script("unit42", "host.js").map(|_| ());
                    let script = script.is_err() && cx.inner().rt().take_pending() != 0;
                    let five = cx.call(eval2, g1, &[crate::Local::int32(5)])?;
                    cx.collect_garbage();
                    Ok([a, b, c, five].map(|v| cx.display(v)).join(" ") + &format!(" {script}"))
                });
                iso.collect_garbage();
                iso.verify_heap().unwrap();
                (r, take_seen())
            });
            let label = format!("{} stress={stress}", d.name());
            assert_eq!(r.as_deref(), Ok("42 42 3 5 true"), "{label}");
            assert_eq!(
                seen,
                [
                    "[] \"unit42\" direct=false realm=two",
                    "[] \"unit42\" direct=false realm=one",
                    "[\"a\"] \"return a\" direct=false realm=two",
                ],
                "{label}"
            );
        }
    }
}

/// The hook gets the text of the JS strings (M7-P2 fixer, FE-SHIM VM half): not the shim text
/// of `Cx::source_text`. A real U+FDD0 stays itself and a lone surrogate is U+FFFD.
#[test]
fn the_compile_strings_hook_gets_the_string_text_not_the_shim_text() {
    let seen = on_big_stack(|| {
        let mut iso = super::isolate(IsolateConfig {
            compiler: Some(&HOOKS),
            ..config(Dispatch::ALL[0], false)
        });
        iso.set_compile_strings_hook(Some(record));
        take_seen();
        let _ = iso.with_cx(|cx| {
            let g = cx.global();
            let tag = cx.new_string("one")?;
            cx.set(g, "realmTag", tag, true)?;
            let (eval, function) = (cx.get(g, "eval")?, cx.get(g, "Function")?);
            let a = cx.new_string_utf16(&[0x61, 0xFDD0, 0x62])?;
            let b = cx.new_string_utf16(&[0x61, 0xD800, 0x62, 0xFDD0, 0xDC38])?;
            // The test compiler does not know the texts: a SyntaxError after the hook ran.
            if cx.call(eval, g, &[a.into()]).is_err() {
                cx.inner().rt().take_pending();
            }
            if cx.call(function, g, &[b.into(), a.into()]).is_err() {
                cx.inner().rt().take_pending();
            }
            Ok(())
        });
        take_seen()
    });
    assert_eq!(
        seen,
        [
            "[] \"a\\u{fdd0}b\" direct=false realm=one",
            "[\"a\u{fffd}b\\u{fdd0}\u{fffd}\"] \"a\\u{fdd0}b\" direct=false realm=one",
        ]
    );
}

/// `%eval%` of `text`: the result or the message of the error.
fn eval_text(iso: &mut crate::Isolate, text: &str) -> Result<String, String> {
    iso.with_cx(|cx| {
        let g = cx.global();
        let eval = cx.get(g, "eval")?;
        let t = cx.new_string(text)?;
        let v = cx.call(eval, g, &[t.into()])?;
        Ok(cx.display(v))
    })
    .map_err(|e| e.message)
}

/// The hook is per isolate (H22-Q6: several isolates on one thread, one after another and
/// at the same time): an isolate without a hook compiles what another isolate's hook refuses;
/// `None` removes a hook; the table drops the entry of a dropped isolate at the next set.
#[test]
fn the_compile_strings_hook_is_per_isolate() {
    let with_hooks = || IsolateConfig {
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    };
    let mut a = crate::Isolate::new(with_hooks()).unwrap();
    let mut b = crate::Isolate::new(with_hooks()).unwrap();
    a.set_compile_strings_hook(Some(deny_all));
    assert_eq!(
        eval_text(&mut a, "unit42"),
        Err("EvalError: no: unit42".into())
    );
    assert_eq!(eval_text(&mut b, "unit42"), Ok("42".into()));
    b.set_compile_strings_hook(Some(deny_all));
    b.set_compile_strings_hook(None);
    assert_eq!(eval_text(&mut b, "unit42"), Ok("42".into()));
    assert_eq!(crate::host::hook_count(), 1, "a's entry");
    drop(a);
    let mut c = crate::Isolate::new(with_hooks()).unwrap();
    c.set_compile_strings_hook(Some(deny_all));
    assert_eq!(crate::host::hook_count(), 1, "c's entry; a's went with a");
    assert_eq!(
        eval_text(&mut c, "unit42"),
        Err("EvalError: no: unit42".into())
    );
    assert_eq!(eval_text(&mut b, "unit42"), Ok("42".into()));
    c.set_compile_strings_hook(None);
    assert_eq!(crate::host::hook_count(), 0);
}

// ---- the eval cache (route EVAL-LAZY-CACHE, `eval_cache.rs`) ---------------------------------

thread_local! {
    /// The calls of [`COUNTING`]'s eval hook on this thread.
    static EVAL_COMPILES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn counting_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    EVAL_COMPILES.with(|c| c.set(c.get() + 1));
    hook_eval(source, ctx)
}

/// [`HOOKS`] whose eval hook counts its calls.
static COUNTING: CompilerHooks = CompilerHooks {
    compile_eval: counting_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// Overwrites the stack below the caller's frame with zeros, so the conservative scan finds
/// no stale copy of a dead realm's cells there (the pattern of `tests/isolate_api.rs`).
#[inline(never)]
fn scrub_stack() {
    let mut words = [0usize; 1 << 15];
    std::hint::black_box(&mut words);
}

/// The first step of [`the_eval_cache_asks_the_host_hook_on_a_hit_and_forgets_dead_realms`]:
/// 3 evals of "unit42" in the first realm (tag "one"), then a second realm (tag "two") and 2
/// evals through its `%eval%`. Returns the results and a global handle on that `%eval%`, which
/// keeps the second realm live until the caller drops the handle. The hook [`record`]
/// collects at each call, so without the handle the second realm would live past such a GC
/// only if the conservative scan found a stale `Local` of it on the stack. Out of line, so
/// no Value of the second realm stays in the caller's frame (as `keep_a_realm` in
/// `tests/isolate_api.rs`).
#[inline(never)]
fn evals_in_two_realms(
    iso: &mut crate::Isolate,
) -> Result<(String, ep9_heap::GlobalHandle), crate::Exception> {
    iso.with_cx(|cx| {
        let g1 = cx.global();
        let one = cx.new_string("one")?;
        cx.set(g1, "realmTag", one, true)?;
        let eval1 = cx.get(g1, "eval")?;
        let text = cx.new_string("unit42")?;
        let mut out = Vec::new();
        for _ in 0..3 {
            let v = cx.call(eval1, g1, &[text.into()])?;
            out.push(cx.display(v));
        }
        // A second realm: its own key.
        let g2 = cx.create_realm()?;
        let two = cx.new_string("two")?;
        cx.set(g2, "realmTag", two, true)?;
        let eval2 = cx.get(g2, "eval")?;
        for _ in 0..2 {
            let v = cx.call(eval2, g1, &[text.into()])?;
            out.push(cx.display(v));
        }
        let rt = cx.inner().rt();
        let keep = rt.heap.new_global(crate::runtime::val(eval2.bits()));
        Ok((out.join(" "), keep))
    })
}

/// The eval cache (MC-w26-7; the check part of MC-w27-7a): HostEnsureCanCompileStrings runs
/// at every call, a hit too, before the lookup, so a hook set after the first compile refuses
/// the kept text; the realm is in the key (the `%eval%` of a second realm compiles again); the
/// human fast paths off compile each time and keep nothing; a GC drops the entries of a realm
/// that died, and keeps the others. The second realm is held by a global handle until the GC
/// step, and the stack is zeroed before and after that GC (rule 35): the counts do not depend
/// on the GCs that the hook runs or on stale stack words (PR #66 CI, release linux-arm64).
#[test]
fn the_eval_cache_asks_the_host_hook_on_a_hit_and_forgets_dead_realms() {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let (r, seen) = on_big_stack(move || {
                let mut iso = super::isolate(IsolateConfig {
                    compiler: Some(&COUNTING),
                    ..config(d, stress)
                });
                iso.set_compile_strings_hook(Some(record));
                take_seen();
                EVAL_COMPILES.with(|c| c.set(0));
                let mut steps = Vec::new();
                let mut step = |iso: &mut crate::Isolate, what: &str| {
                    let n = EVAL_COMPILES.with(|c| c.get());
                    let (entries, _) = crate::eval_cache::stats(&iso.rt);
                    steps.push(format!("{what}: compiles {n}, entries {entries}"));
                };
                let r = evals_in_two_realms(&mut iso);
                step(&mut iso, "3 evals in realm one, 2 in realm two");
                // The fast paths off: each call compiles, nothing is kept. The hook collects
                // here too; the handle keeps realm two and its entry.
                let off = iso.with_cx(|cx| {
                    cx.set_human_fast_paths(false);
                    let g = cx.global();
                    let (eval, text) = (cx.get(g, "eval")?, cx.new_string("unit42")?);
                    let v = cx.call(eval, g, &[text.into()])?;
                    cx.set_human_fast_paths(true);
                    Ok(cx.display(v))
                });
                step(&mut iso, "1 eval with the fast paths off");
                // Realm two dies: its handle goes, and the stack below this frame is zeroed (no
                // stale `Local` of it for the conservative scan). A GC drops its entry. The
                // second scrub clears the GC's frames before later calls lie over them (rule 35).
                let r = r.map(|(text, keep)| {
                    iso.rt.heap.drop_global(keep);
                    text
                });
                scrub_stack();
                iso.collect_garbage();
                scrub_stack();
                step(&mut iso, "a GC");
                // A hook that refuses every text: the kept text is refused too.
                iso.set_compile_strings_hook(Some(deny_all));
                let denied = iso.with_cx(|cx| {
                    let g = cx.global();
                    let (eval, text) = (cx.get(g, "eval")?, cx.new_string("unit42")?);
                    cx.call(eval, g, &[text.into()]).map(|_| ())
                });
                step(&mut iso, "a refused eval");
                iso.set_compile_strings_hook(None);
                iso.verify_heap().unwrap();
                ((r, off, denied.map_err(|e| e.message), steps), take_seen())
            });
            let (r, off, denied, steps) = r;
            assert_eq!(r.as_deref(), Ok("42 42 42 42 42"), "{label}");
            assert_eq!(off.as_deref(), Ok("42"), "{label}");
            assert_eq!(denied, Err("EvalError: no: unit42".into()), "{label}");
            assert_eq!(
                steps,
                [
                    "3 evals in realm one, 2 in realm two: compiles 2, entries 2",
                    "1 eval with the fast paths off: compiles 3, entries 2",
                    "a GC: compiles 3, entries 1",
                    "a refused eval: compiles 3, entries 1",
                ],
                "{label}"
            );
            // The host hook ran at each of the 6 calls it was set for, hits included.
            let one = "[] \"unit42\" direct=false realm=one";
            let two = "[] \"unit42\" direct=false realm=two";
            assert_eq!(seen, [one, one, one, two, two, one], "{label}");
        }
    }
}

/// Indirect and direct eval through the cache with hand-built code: each text compiles once.
#[test]
fn the_eval_cache_serves_indirect_and_direct_eval() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        print_indirect(&mut s, "unit42");
        print_indirect(&mut s, "unit42");
        print_direct(&mut s, "direct?");
        print_direct(&mut s, "direct?");
        s.b.lda_undefined().return_();
        script_unit(s)
    }
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let (r, n) = on_big_stack(move || {
                EVAL_COMPILES.with(|c| c.set(0));
                let c = IsolateConfig {
                    compiler: Some(&COUNTING),
                    ..config(d, stress)
                };
                let r = run_in(c, make());
                (r, EVAL_COMPILES.with(|c| c.get()))
            });
            assert_eq!(r.output, ["42", "42", "42", "42"], "{label}");
            // The two direct evals have one key here: the same function and the same
            // position operand (0, as `print_direct` writes it).
            assert_eq!(n, 2, "{label}");
        }
    }
}

/// An eval hook that keeps the text that the VM offers: `return 42`.
fn keeping_eval(source: &str, _ctx: &EvalContext) -> CompileResult {
    let text = shared_text(source).expect("the VM offers it");
    assert_eq!(&*text, source);
    assert!(shared_text(&source[1..]).is_none());
    if source.starts_with("bad") {
        return Err(CompileFailure::Syntax("bad".into()));
    }
    let mut s = eval_entry();
    s.b.lda_smi(42).return_();
    let mut u = UnitBuilder::with_text(text, eval_opts(), Box::default());
    u.set_function(FunctionId(0), s.finish());
    Ok(u.finish().unwrap())
}

static KEEPING: CompilerHooks = CompilerHooks {
    compile_eval: keeping_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// The eval hook can keep the text as an object (`with_shared_text`), for each kind of string, in an
/// indirect and in a direct eval. After the eval the unit alone has it: no copy in the cache, and no
/// offer that stays, also after an error.
#[test]
fn the_unit_of_an_eval_keeps_the_text_that_the_vm_made() {
    let r = on_big_stack(|| {
        let mut iso = super::isolate(IsolateConfig {
            compiler: Some(&KEEPING),
            ..config(Dispatch::ALL[0], false)
        });
        let made = iso.with_cx(|cx| {
            let g = cx.global();
            let eval = cx.get(g, "eval")?;
            let mut s = Asm::script(0);
            print_direct(&mut s, "a direct eval");
            s.b.lda_undefined().return_();
            cx.run_script(script_unit(s), "test.js")?;
            for text in ["ascii", "latin-1 \u{e9}", "two bytes \u{4e00}"] {
                let text = cx.new_string(text)?;
                cx.call(eval, g, &[text.into()])?;
            }
            let text = cx.new_string_utf16(&[0x61, 0xD800, 0xFDD0])?;
            cx.call(eval, g, &[text.into()]).map(|_| ())
        });
        made.expect("no error");
        let failed = eval_text(&mut iso, "bad text").expect_err("an error");
        let units = iso.rt.units.borrow();
        let evals = units
            .iter()
            .filter(|u| u.unit.header.code_kind == CodeKind::Eval);
        let texts = evals.map(|u| {
            let text = u.unit.source.as_ref().expect("a source");
            assert!(shared_text(text).is_none(), "{text}");
            (text.to_string(), std::sync::Arc::strong_count(text))
        });
        (failed, texts.collect::<Vec<_>>())
    });
    let texts = [
        "a direct eval",
        "ascii",
        "latin-1 \u{e9}",
        "two bytes \u{4e00}",
        "a\u{FDD0}d800\u{FDD0}\u{FDD0}",
    ];
    // The unit and the hash in its header.
    let texts = texts.map(|t| (t.to_owned(), 2)).to_vec();
    assert_eq!(r, ("SyntaxError: bad".into(), texts));
}

/// The function hook of [`TAILS`]: `Function("a", "return a" + any tail)` is the identity
/// function; the rest as [`hook_function`].
fn tail_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    if kind == FunctionCtorKind::Normal && params == "a" && body.starts_with("return a") {
        return Ok(unit_identity_function());
    }
    hook_function(kind, params, body)
}

/// [`HOOKS`] whose function hook takes any tail after `return a`.
static TAILS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: tail_function,
    compile_script: hook_script,
};

thread_local! {
    /// The key copies made so far ([`crate::eval_cache::copies`]) when [`proto_trap`] ran.
    static TRAP_COPIES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The `get` trap of a newTarget proxy (`protoTrap`): notes the key copies made so far, runs
/// `Function("a", "return a // inner")`, then gives `target.prototype` (the one key that
/// CreateDynamicFunction reads from newTarget).
fn proto_trap<'s>(
    cx: &mut crate::Cx<'s>,
    _this: crate::Local<'s>,
    args: crate::Args<'s>,
    _nt: crate::Local<'s>,
) -> crate::JsResult<crate::Local<'s>> {
    TRAP_COPIES.with(|c| c.set(Some(crate::eval_cache::copies())));
    let g = cx.global();
    let function = cx.get(g, "Function")?;
    let (a, body) = (cx.new_string("a")?, cx.new_string("return a // inner")?);
    cx.call(function, g, &[a.into(), body.into()])?;
    let target = args.get(0).as_object().expect("the proxy target");
    cx.get(target, "prototype")
}

/// Codex r1 item 2: the eval cache copies a key only to keep it, after the load. `Function()`
/// with a Proxy newTarget whose `get` trap runs `Function()` again: no copy of the outer key
/// is pending while the trap runs; both bodies are kept after the return, the outer one
/// newest. A body over `MAX_ENTRY_BYTES` loads and runs, and its key is never copied or kept.
#[test]
fn the_eval_cache_copies_a_key_only_to_keep_it() {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let (r, trap) = on_big_stack(move || {
                let mut iso = super::isolate(IsolateConfig {
                    compiler: Some(&TAILS),
                    ..config(d, stress)
                });
                iso.register_host_function("protoTrap", 3, proto_trap);
                TRAP_COPIES.with(|c| c.set(None));
                let r = iso.with_cx(|cx| {
                    let g = cx.global();
                    let function = cx.get(g, "Function")?;
                    let handler = cx.new_object();
                    let trap = cx.get(g, "protoTrap")?;
                    cx.set(handler, "get", trap, true)?;
                    let nt = cx.proxy_create(function, handler)?;
                    let (a, outer) = (cx.new_string("a")?, cx.new_string("return a // outer")?);
                    let f = cx.construct(function, &[a.into(), outer.into()], nt)?;
                    let seven = cx.call(f, g, &[crate::Local::int32(7)])?;
                    let kept = crate::eval_cache::texts(cx.inner().rt());
                    let copies = crate::eval_cache::copies();
                    let mut out = vec![
                        cx.display(seven),
                        format!("copies {copies}"),
                        format!("kept {kept:?}"),
                    ];
                    // A body over the entry bound: it loads and runs; no copy, not kept.
                    let tail = " ".repeat(crate::eval_cache::MAX_ENTRY_BYTES);
                    let big = cx.new_string(&format!("return a //{tail}"))?;
                    let f = cx.call(function, g, &[a.into(), big.into()])?;
                    let eight = cx.call(f, g, &[crate::Local::int32(8)])?;
                    let (entries, _) = crate::eval_cache::stats(cx.inner().rt());
                    let copies = crate::eval_cache::copies();
                    out.push(cx.display(eight));
                    out.push(format!("copies {copies}"));
                    out.push(format!("entries {entries}"));
                    Ok(out)
                });
                iso.collect_garbage();
                iso.verify_heap().unwrap();
                (r.map_err(|e| e.message), TRAP_COPIES.with(|c| c.get()))
            });
            // The trap ran with no copy made; 2 copies after the return (the 2 kept keys),
            // still 2 after the big body.
            let kept = format!("kept {:?}", ["return a // inner", "return a // outer"]);
            let want = ["7", "copies 2", &kept, "8", "copies 2", "entries 2"].map(String::from);
            assert_eq!((trap, r), (Some(0), Ok(want.to_vec())), "{label}");
        }
    }
}

// ---- the lone surrogates of eval source (SHIM-TOSTRING, `abi/script.rs` `lone_units`) -------

thread_local! {
    /// The calls of [`LONE`]'s eval hook on this thread.
    static LONE_COMPILES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// An eval unit over `src` whose function 0 returns a closure of function 1, `f`, over the
/// source bytes from the first `function` to the `}` of the first `})`.
fn closure_eval_unit(src: &str) -> VerifiedUnit {
    let (start, end) = (super::pos(src, "function"), super::pos(src, "})") + 1);
    let mut s = eval_entry();
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.return_();
    let mut f = Asm::new(meta("f", 0, 0, start, end));
    f.b.lda_undefined().return_();
    let mut u = UnitBuilder::new(src, eval_opts());
    u.set_function(FunctionId(0), s.finish());
    u.set_function(FunctionId(1), f.finish());
    u.finish().unwrap()
}

/// An eval hook that does not decode the shim text (Codex r1 C1): the unit source is the
/// shim text as it is, plus a comment with a U+FFFD at its end, so the source has as many
/// U+FFFD as the text has lone surrogates and real U+FFFD.
fn raw_eval(source: &str, _ctx: &EvalContext) -> CompileResult {
    Ok(closure_eval_unit(&format!("{source}/*\u{FFFD}*/")))
}

/// An eval hook that decodes the shim text as ep9_frontend does (U+FDD0 U+FDD0 is U+FDD0,
/// U+FDD0 and 4 hex digits a U+FFFD), and counts its calls.
fn decoding_eval(source: &str, _ctx: &EvalContext) -> CompileResult {
    LONE_COMPILES.with(|c| c.set(c.get() + 1));
    let mut src = String::new();
    let mut it = source.chars();
    while let Some(c) = it.next() {
        if c != '\u{FDD0}' {
            src.push(c);
        } else if it.clone().next() == Some('\u{FDD0}') {
            it.next();
            src.push(c);
        } else {
            it.nth(3);
            src.push('\u{FFFD}');
        }
    }
    Ok(closure_eval_unit(&src))
}

static RAW: CompilerHooks = CompilerHooks {
    compile_eval: raw_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

static LONE: CompilerHooks = CompilerHooks {
    compile_eval: decoding_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// The UTF-16 code units of `text` with `lone` (a lone surrogate) at each `#`.
fn units_with(text: &str, lone: u16) -> Vec<u16> {
    text.encode_utf16()
        .map(|u| if u == u16::from(b'#') { lone } else { u })
        .collect()
}

/// What [`eval_lone`] saw: the code units of each toString, the data addresses of the lists,
/// and the calls of [`LONE`]'s eval hook.
type LoneRun = (Vec<Vec<u16>>, Vec<usize>, u32);

/// `%eval%` of the WTF-16 `units` `n` times: the code units of the toString of each result
/// (`Cx::function_source_text`), the data addresses of the lone-surrogate lists of the loaded
/// units that keep one (`LoadedUnit::lone`), and the calls of [`LONE`]'s eval hook (counted
/// on the thread of the run).
fn eval_lone(
    hooks: &'static CompilerHooks,
    d: Dispatch,
    stress: bool,
    units: Vec<u16>,
    n: usize,
) -> LoneRun {
    on_big_stack(move || {
        LONE_COMPILES.with(|c| c.set(0));
        let mut iso = super::isolate(IsolateConfig {
            compiler: Some(hooks),
            ..config(d, stress)
        });
        let r = iso.with_cx(|cx| {
            let g = cx.global();
            let eval = cx.get(g, "eval")?;
            let text = cx.new_string_utf16(&units)?;
            let mut out = Vec::new();
            for _ in 0..n {
                let f = cx.call(eval, g, &[text.into()])?;
                let s = cx.function_source_text(f)?.expect("embedded");
                let flat = cx.flatten(s)?;
                let len = cx.string_len(s);
                out.push((0..len).filter_map(|i| cx.code_unit_at(flat, i)).collect());
            }
            let lists = cx
                .inner()
                .rt()
                .units
                .borrow()
                .iter()
                .filter_map(|u| u.lone.get().map(|l| l.as_ptr() as usize))
                .collect();
            Ok((out, lists))
        });
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        let (out, lists) = r.unwrap();
        (out, lists, LONE_COMPILES.with(|c| c.get()))
    })
}

/// Codex r1 C1: a hook that does not decode can give a unit source with as many U+FFFD as the
/// text has marks (a lone surrogate in a comment, a real U+FFFD in a string, and a U+FFFD the
/// hook adds). The VM keeps a list only when the unit source is the decoded text, so the real
/// U+FFFD of the string stays U+FFFD in toString (counting would give it the lone unit).
#[test]
fn a_hook_that_does_not_decode_keeps_no_lone_list() {
    let text = "// #\n(function f() { return '\u{FFFD}'; })";
    let want: Vec<u16> = "function f() { return '\u{FFFD}'; }"
        .encode_utf16()
        .collect();
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let r = eval_lone(&RAW, d, stress, units_with(text, 0xD800), 1);
            assert_eq!(r, (vec![want.clone()], vec![], 0), "{label}");
        }
    }
}

/// Codex r1 C2: hits of the eval cache share the lone-surrogate list of the kept unit (one
/// list for 3 evals of one text, one hook call), and each toString gives the code unit.
#[test]
fn eval_cache_hits_share_one_lone_list() {
    let text = "(function f() { return '#'; })";
    let want = units_with("function f() { return '#'; }", 0xDC38);
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let (out, lists, compiles) = eval_lone(&LONE, d, stress, units_with(text, 0xDC38), 3);
            assert_eq!(out, vec![want.clone(); 3], "{label}");
            assert_eq!(lists.len(), 3, "{label}: 3 units keep a list");
            assert!(
                lists.iter().all(|&p| p == lists[0]),
                "{label}: one list {lists:?}"
            );
            assert_eq!(compiles, 1, "{label}: 2 hits");
        }
    }
}

// ---- `Cx::run_script_from_code_units` (SHIM-EVALSCRIPT-TOSTRING) ----------------------------

/// A script unit over `src` whose function 0 returns a closure of function 1, `f`, over the
/// source bytes from the first `function` to the `}` of the first `})` (the Script form of
/// [`closure_eval_unit`]).
fn closure_script_unit(src: &str) -> VerifiedUnit {
    let (start, end) = (super::pos(src, "function"), super::pos(src, "})") + 1);
    let mut s = Asm::new(FunctionMeta::entry(CodeKind::Script, false, 0));
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.b.return_();
    let mut f = Asm::new(meta("f", 0, 0, start, end));
    f.b.lda_undefined().return_();
    let mut u = UnitBuilder::new(src, opts());
    u.set_function(FunctionId(0), s.finish());
    u.set_function(FunctionId(1), f.finish());
    u.finish().unwrap()
}

/// Runs the unit `make(src)` with `Cx::run_script_from_code_units` and the WTF-16 `units`
/// (`None`: with `Cx::run_script`), and gives the code units of the toString of the function
/// it returns (`Cx::function_source_text`) and whether its loaded unit has an `import()`
/// referrer (`LoadedUnit::script_or_module`; `Cx::run_script` sets none). Checks the heap
/// after the run.
fn script_source_units(
    d: Dispatch,
    stress: bool,
    make: fn(&str) -> VerifiedUnit,
    src: String,
    units: Option<Vec<u16>>,
) -> (Vec<u16>, bool) {
    on_big_stack(move || {
        let mut iso = super::isolate(config(d, stress));
        let r = iso.with_cx(|cx| {
            let unit = make(&src);
            let f = match &units {
                Some(units) => cx.run_script_from_code_units(unit, "t.js", units)?,
                None => cx.run_script(unit, "t.js")?,
            };
            let referrer = crate::object::function_info(f.bits())
                .loaded_unit()
                .is_some_and(|u| u.script_or_module.is_some());
            let s = cx.function_source_text(f)?.expect("embedded");
            let flat = cx.flatten(s)?;
            let len = cx.string_len(s);
            let out = (0..len)
                .filter_map(|i| cx.code_unit_at(flat, i))
                .collect::<Vec<u16>>();
            Ok((out, referrer))
        });
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        r.unwrap()
    })
}

/// `Cx::run_script_from_code_units` (SHIM-EVALSCRIPT-TOSTRING; the `$262.evalScript` case of
/// H05-Q3): a Script unit whose source is the WTF-16 text decoded (U+FFFD for each lone
/// surrogate) keeps the lone surrogates, so toString gives their code units, and a real U+FFFD
/// stays. Controls: `Cx::run_script` of the same unit keeps no list (U+FFFD, as before); a unit
/// whose source is not the decoded text (a comment with a U+FFFD added at its end, or another
/// char at a lone surrogate's place) keeps no list; a text with no lone surrogate (a real
/// U+FFFD, and U+FDD0 before hex digits) gives the source as it is. No run has an `import()`
/// referrer. The unit over the decoded text is also the unit of a text with a real U+FFFD at
/// each of those places (Codex r1 C1): no check can tell them apart, so the caller passes the
/// code units the unit came from.
#[test]
fn run_script_from_code_units_keeps_the_lone_list() {
    let text = "// #\n(function f() { return '#\u{FFFD}'; })";
    let units = units_with(text, 0xDC38);
    let decoded = String::from_utf16_lossy(&units);
    let want = units_with("function f() { return '#\u{FFFD}'; }", 0xDC38);
    let shown: Vec<u16> = "function f() { return '\u{FFFD}\u{FFFD}'; }"
        .encode_utf16()
        .collect();
    let added = format!("{decoded}/*\u{FFFD}*/");
    let other = decoded.replacen('\u{FFFD}', "?", 1);
    let plain = "(function f() { return '\u{FFFD}\u{FDD0}d800'; })";
    let plain_units: Vec<u16> = plain.encode_utf16().collect();
    let plain_want: Vec<u16> = "function f() { return '\u{FFFD}\u{FDD0}d800'; }"
        .encode_utf16()
        .collect();
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let run = |src: &str, units: Option<&Vec<u16>>| {
                script_source_units(
                    d,
                    stress,
                    closure_script_unit,
                    src.to_string(),
                    units.cloned(),
                )
            };
            assert_eq!(
                run(&decoded, Some(&units)),
                (want.clone(), false),
                "{label}: the code units"
            );
            assert_eq!(
                run(&decoded, None),
                (shown.clone(), false),
                "{label}: run_script keeps no list"
            );
            assert_eq!(
                run(&added, Some(&units)),
                (shown.clone(), false),
                "{label}: not the decoded text"
            );
            assert_eq!(
                run(&other, Some(&units)),
                (shown.clone(), false),
                "{label}: another char at a lone place"
            );
            assert_eq!(
                run(plain, Some(&plain_units)),
                (plain_want.clone(), false),
                "{label}: no lone surrogate"
            );
        }
    }
}

/// Codex r1 C2 of SHIM-EVALSCRIPT-TOSTRING (and the unit kinds of its row-1 note R1-2): a unit
/// that is not a Script runs as `Cx::run_script` runs it. An Eval unit (the form of a
/// `compile_eval` unit) keeps no lone list and gets no `import()` referrer, with or without a
/// lone surrogate in the code units. Before, the method loaded it with `Cx::load_entry`, which
/// gives an Eval unit the referrer of the code that runs now (`module::eval_referrer`), and
/// `import()` in its functions resolved from there; `run_script` gives none.
#[test]
fn run_script_from_code_units_runs_other_unit_kinds_as_run_script() {
    let units = units_with("// #\n(function f() { return '#'; })", 0xD800);
    let decoded = String::from_utf16_lossy(&units);
    let shown: Vec<u16> = "function f() { return '\u{FFFD}'; }"
        .encode_utf16()
        .collect();
    let plain = "// a\n(function f() { return 'b'; })";
    let plain_units: Vec<u16> = plain.encode_utf16().collect();
    let plain_want: Vec<u16> = "function f() { return 'b'; }".encode_utf16().collect();
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let label = format!("{} stress={stress}", d.name());
            let run = |src: &str, units: Option<&Vec<u16>>| {
                script_source_units(
                    d,
                    stress,
                    closure_eval_unit,
                    src.to_string(),
                    units.cloned(),
                )
            };
            assert_eq!(
                run(&decoded, None),
                (shown.clone(), false),
                "{label}: run_script"
            );
            assert_eq!(
                run(&decoded, Some(&units)),
                (shown.clone(), false),
                "{label}: a lone surrogate"
            );
            assert_eq!(
                run(plain, Some(&plain_units)),
                (plain_want.clone(), false),
                "{label}: no lone surrogate"
            );
        }
    }
}
