//! A1 EVAL-LAZY (R37 section 5.6), the front-end part: the lazy entries
//! `compile_eval_lazy` and `compile_function_ctor_lazy` against the eager ones.
//!
//! ```text
//! cargo test -p ep9_frontend --test lazy_eval
//! ```
//!
//! - U against E (`lazy_unit_matches`): the header, the source, the scope table and function 0
//!   equal, each direct child of function 0 with the same meta, every other function a stub; on
//!   hand texts of the shapes of the VM tests (closures, classes, generators, async, `with`,
//!   direct eval, default and destructured parameters), indirect and direct.
//! - Auto: a text whose function 0 calls is lazy if the recognizer takes it, else eager (H-CALL;
//!   the texts are padded to `LazyEval::MIN_TEXT`: Auto takes no shorter text).
//! - `Function()` with Force: the same checks; Auto is lazy too (function 0 makes no call).
//! - Early errors: for each bad text, the eager and the lazy entry give the same error.

use ep9_bytecode::{EvalContext, FunctionCtorKind, VerifiedUnit};
use ep9_frontend::{
    AST_CAP, CodegenError, CompileOptions, LazyEval, LazyMode, PRESCAN_CAP, compile_eval,
    compile_eval_lazy, compile_function_ctor, compile_function_ctor_lazy, lazy_unit_matches,
};

/// Texts with more than one function (each has a function other than 0).
const TEXTS: &[&str] = &[
    "function t() { return 1; }",
    "var f = function named(n) { return n ? named(n - 1) : 0; };",
    "function outer() { function mid() { function inner() { return 3; } return inner; } return mid; }",
    "var k = 1; var g = (a) => (b) => a + b + k;",
    "let x = 1; const y = 2; function r() { return x + y; }",
    "function a() { return arguments.length; }",
    "function th() { return this; }",
    "function nt() { return new.target; }",
    "var o = { m() { return super.toString; }, get g() { return 1; }, set s(v) {} };",
    "class C { x = 1; #p = 2; static s = 3; m() { return this.#p; } #pm() {} has(o) { return #p in o; } static { this.t = 1; } }",
    "class D extends Object { constructor() { super(); } }",
    "class E2 { accessor_like() {} get v() { return 1; } set v(x) {} static m() {} }",
    "function* gen() { yield 1; yield 2; }",
    "async function af() { await 1; return 2; }",
    "async function* ag() { yield 1; }",
    "var arrow = async (x) => await x;",
    "function defaults(a, b = 2, { c, d } = {}, [e, f] = [], ...rest) { return a + b; }",
    "function src(a, b) { return a; } var s = src.toString();",
    "var fs = []; for (let i = 0; i < 3; i++) { fs.push(function () { return i; }); }",
    "function de() { return eval('1 + 1'); }",
    "function w(o) { with (o) { return x; } }",
    "'use strict'; function strict() { return 1; }",
    "var n = function () {}; var m = () => {}; var q = { r: function () {} };",
    "label: { function inBlock() {} }",
    "if (true) { function annexB() { return 1; } }",
    "try { throw 1; } catch (e) { var ce = function () { return e; }; }",
    "var tpl = function () { return `a${1}b`; }; var tag = function (s) { return s; };",
    "var obj = { __proto__: null, ['k' + 1]: function () {} };",
    "class Base {} class Derived extends Base {}",
    "var nested = { a: { b: function () { return () => 1; } } };",
];

fn indirect() -> EvalContext {
    EvalContext::default()
}

fn direct_in_function() -> EvalContext {
    EvalContext {
        direct: true,
        in_function: true,
        new_target_ok: true,
        ..EvalContext::default()
    }
}

fn direct_strict() -> EvalContext {
    EvalContext {
        direct: true,
        strict: true,
        ..EvalContext::default()
    }
}

fn eager(src: &str, ctx: &EvalContext) -> Result<VerifiedUnit, CodegenError> {
    compile_eval(src, ctx, CompileOptions::default())
}

fn lazy(
    src: &str,
    ctx: &EvalContext,
    mode: LazyMode,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    compile_eval_lazy(src, ctx, CompileOptions::default(), mode).map(|c| (c.unit, c.lazy))
}

/// U against E on each text, in 3 contexts, with Force: lazy, and the units match. In the
/// strict context the `with` text is an early error: both entries give the same one.
#[test]
fn lazy_units_match_the_eager_units() {
    for ctx in [indirect(), direct_in_function(), direct_strict()] {
        for src in TEXTS {
            if ctx.strict && src.contains("with (") {
                let e = eager(src, &ctx).expect_err(src);
                let l = lazy(src, &ctx, LazyMode::Force).expect_err(src);
                assert_eq!(format!("{e:?}"), format!("{l:?}"), "{src}");
                continue;
            }
            let e = eager(src, &ctx).unwrap_or_else(|err| panic!("{src}: {err}"));
            let (u, stubs) =
                lazy(src, &ctx, LazyMode::Force).unwrap_or_else(|err| panic!("{src}: {err}"));
            assert!(e.functions.len() > 1, "{src}");
            assert!(stubs, "{src}: Force gives stubs");
            lazy_unit_matches(&u, &e).unwrap_or_else(|d| panic!("{src} ({ctx:?}): {d}"));
            // The same input gives the same lazy unit (the eval cache keys on the input).
            let (u2, _) = lazy(src, &ctx, LazyMode::Force).unwrap();
            assert_eq!(u, u2, "{src}");
        }
    }
}

/// Auto: H-CALL keeps a text that calls at its top and that the recognizer does not take eager.
/// So is a text whose one function is compiled with its call.
#[test]
fn auto_on_a_calling_top_level() {
    let ctx = indirect();
    for (src, stubs) in [
        ("function t() { return 1; }", true),
        ("(function () { return 1; })()", false),
        ("(function () { return function () {}; })()", true),
        // The recognizer skips no arrow function.
        ("(function () { return () => 1; })()", false),
        ("function t() { return 1; } t();", true),
        ("var o = { m() {} }; o.m();", true),
        ("function C() {} new C();", true),
        ("function t() {} for (var v of [1]) {}", true),
        ("function t() {} eval('t()');", false),
        ("async function t() {} t();", true),
        ("function t() {} with (o) t();", false),
        ("class S { static #x = 1; static { S.y = 2; } }", false),
        ("var f = () => 1;", true),
    ] {
        let src = &format!("{src}{}", " ".repeat(LazyEval::MIN_TEXT));
        let (u, got) = lazy(src, &ctx, LazyMode::Auto).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(got, stubs, "{src}");
        let e = eager(src, &ctx).unwrap();
        if stubs {
            lazy_unit_matches(&u, &e).unwrap_or_else(|d| panic!("{src}: {d}"));
        } else {
            assert_eq!(u, e, "{src}: Auto with a call is the eager unit");
        }
    }
}

/// Auto: a text of many tiny functions takes the full path, where H-CALL holds. With larger
/// functions, or with fewer of them, it has a skeleton.
#[test]
fn auto_on_many_tiny_functions() {
    let text = |count: usize, body: &str| -> String {
        let one = |i| format!("function f{i}(a) {{ {body} }} out.push(f{i});\n");
        (0..count).map(one).collect()
    };
    let large = "return a.first + a.second + a.third + a.fourth + a.fifth;";
    for (src, stubs) in [
        (text(300, "return a;"), false),
        (text(300, large), true),
        (text(200, "return a;"), true),
    ] {
        let (u, got) = lazy(&src, &indirect(), LazyMode::Auto).unwrap();
        assert_eq!(got, stubs, "{}", &src[..80]);
        assert!(lazy(&src, &indirect(), LazyMode::Force).unwrap().1);
        let e = eager(&src, &indirect()).unwrap();
        lazy_unit_matches(&u, &e).unwrap();
    }
}

/// Never lazy: one function, a text with U+FDD0, `embed_source` off.
#[test]
fn the_eager_cases_stay_eager() {
    let ctx = indirect();
    let (_, stubs) = lazy("1 + 2", &ctx, LazyMode::Force).unwrap();
    assert!(!stubs);
    let shim = "function t() { return '\u{FDD0}\u{FDD0}'; }";
    let (u, stubs) = lazy(shim, &ctx, LazyMode::Force).unwrap();
    assert!(!stubs);
    assert_eq!(u, eager(shim, &ctx).unwrap());
    let options = CompileOptions {
        embed_source: false,
        ..CompileOptions::default()
    };
    let c = compile_eval_lazy("function t() {}", &ctx, options, LazyMode::Force).unwrap();
    assert!(!c.lazy);
}

/// `Function()` with Force: lazy, and matches the eager unit (the same scope table, so the
/// same bindings).
#[test]
fn function_ctor_force_matches_the_eager_unit() {
    for (kind, params, body) in [
        (FunctionCtorKind::Normal, "a, b", "return a + b;"),
        (FunctionCtorKind::Normal, "", "return typeof anonymous;"),
        (FunctionCtorKind::Generator, "x", "yield x;"),
        (FunctionCtorKind::Async, "x", "return await x;"),
        (FunctionCtorKind::AsyncGenerator, "", "yield 1;"),
        (
            FunctionCtorKind::Normal,
            "a = 1, {b}",
            "function inner() { return a; } return inner;",
        ),
    ] {
        let o = CompileOptions::default();
        let e = compile_function_ctor(kind, params, body, o).unwrap();
        let u = compile_function_ctor_lazy(kind, params, body, o, LazyMode::Force).unwrap();
        assert!(u.lazy, "{body}");
        lazy_unit_matches(&u.unit, &e).unwrap_or_else(|d| panic!("{body}: {d}"));
        // Auto: function 0 only returns the closure (no call), so it is lazy too, from the size
        // limit on.
        let long = format!("{body}{}", " ".repeat(LazyEval::MIN_TEXT));
        for (text, lazy) in [(body, false), (&long, true)] {
            let a = compile_function_ctor_lazy(kind, params, text, o, LazyMode::Auto).unwrap();
            assert_eq!(a.lazy, lazy, "{body}");
        }
    }
}

/// Early errors: the eager and the lazy entry give the same error (Debug text), at the top
/// and inside a nested body.
#[test]
fn early_errors_are_the_same_in_both_entries() {
    let deep_ast = format!(
        "{}1{}",
        "[".repeat(AST_CAP as usize + 50),
        "]".repeat(AST_CAP as usize + 50)
    );
    let deep_scan = format!(
        "{}1{}",
        "[".repeat(PRESCAN_CAP as usize + 50),
        "]".repeat(PRESCAN_CAP as usize + 50)
    );
    // Each is an early error at the top and inside a nested function body.
    let mut bad: Vec<String> = [
        "let a; let a;",
        "'use strict'; with (a) {}",
        "'use strict'; 's' + function (a, a) {}",
        "/(?<a>)(?<a>)/",
        "a?.b = 1;",
        "break;",
        "super()",
        "class C { static { var await; } }",
        "function f( { return 1; }",
        "var x = 1 +;",
    ]
    .iter()
    .flat_map(|t| {
        [
            t.to_string(),
            format!("function nest() {{ function f() {{ {t} }} }}"),
        ]
    })
    .collect();
    // An early error only at the top of the eval code (not in a function).
    bad.push("function inner() {} new.target".to_string());
    bad.push(deep_ast.clone());
    bad.push(format!("function nest() {{ return {deep_ast}; }}"));
    bad.push(deep_scan);
    for ctx in [indirect(), direct_strict()] {
        for src in &bad {
            let e = eager(src, &ctx);
            let u = lazy(src, &ctx, LazyMode::Force).map(|(u, _)| u);
            let head: String = src.chars().take(60).collect();
            assert!(e.is_err(), "{head}: eager compiles");
            assert_eq!(
                format!("{:?}", e.unwrap_err()),
                format!("{:?}", u.unwrap_err()),
                "{head}"
            );
        }
    }
}

/// `Function()`: bad parameters alone, a bad body alone, and an early error of the whole
/// function give the same error in both entries.
#[test]
fn function_ctor_early_errors_are_the_same() {
    let o = CompileOptions::default();
    for (params, body) in [
        ("a b", "return 1;"),
        ("/*", "*/){"),
        ("", "}"),
        ("", "return 1; } function g() {"),
        ("a, a", "'use strict';"),
        ("", "let x; let x;"),
        ("", "function inner() { let y; let y; }"),
    ] {
        let k = FunctionCtorKind::Normal;
        let e = compile_function_ctor(k, params, body, o);
        let u = compile_function_ctor_lazy(k, params, body, o, LazyMode::Force).map(|c| c.unit);
        assert!(e.is_err(), "{params} / {body}: eager compiles");
        assert_eq!(
            format!("{:?}", e.unwrap_err()),
            format!("{:?}", u.unwrap_err()),
            "{params} / {body}"
        );
    }
}
