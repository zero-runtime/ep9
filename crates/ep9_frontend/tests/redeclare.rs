//! Two declarations of one name (`src/scope/redeclare.rs`): which programs are an error, with which
//! text and place. The table of all pairs, with the values at run time, is
//! `ep9_builtins/tests/redeclare.rs`.

use std::fmt::Write;
use std::time::{Duration, Instant};

use ep9_bytecode::EvalContext;
use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, EarlyErrors, LazyMode, SourceOpts, Strictness,
    check_early_errors, compile, compile_eval, compile_eval_lazy,
};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

const SLOPPY: SourceOpts = SourceOpts::script(Strictness::Sloppy);
const STRICT: SourceOpts = SourceOpts::script(Strictness::Strict);
const MODULE: SourceOpts = SourceOpts::module();

/// Sloppy scripts that are valid, and `oxc_semantic` 0.165.1 has a redeclaration for each one: a
/// function in a block, and a lexical name in the scope that its `var` would go to.
const VALID: &[&str] = &[
    "function g() { { function f() {} } let f = 1; return f; }",
    "{ function f() {} } let f = 1;",
    "{ function f() {} } const f = 1;",
    "{ function f() {} } class f {}",
    "if (1) function f() {} else; let f;",
    "switch (1) { case 1: function f() {} } let f;",
    "(() => { { function f() {} } let f; });",
    "l: { function f() {} } let f;",
];

/// Sloppy scripts that are valid with a function and a `var`. `oxc_semantic` had a redeclaration
/// for each one up to 0.164.0.
const VALID_VAR: &[&str] = &[
    "function g() { { function f() {} } { var f = 1; } return f; }",
    "{ function f() {} } { var f = 1; }",
    "{ function f() {} } for (var f of []) {}",
    "function f() {} if (1) { var f = 1; }",
    "function f() {} for (var f = 1; ; ) {}",
    "function f() {} function f() {} { var f; }",
    "async function f() {} { var f; }",
    "if (1) { if (2) function f() {} var f; }",
    "try { function f() {} } catch { var [f] = []; }",
    "(function (p = 1) { { function f() {} } { var { f } = {}; } });",
    "(class { static { function f() {} { var f; } } });",
];

/// Errors that `oxc_semantic` did not report up to 0.164.0.
const INVALID: &[(&str, SourceOpts)] = &[
    ("class f {} if (1) function f() {} function f() {}", SLOPPY),
    ("function f() {} try {} catch (f) { var f; }", MODULE),
    (
        "{ function f() {} try {} catch (f) { { var f; } } } function f() {}",
        SLOPPY,
    ),
];

/// Errors in every kind of code.
const ALWAYS: &[&str] = &[
    "function g() { { let f = 1; { var f = 2; } } }",
    "function g() { { function f() {} var f = 2; } }",
    "function g() { { function f() {} { var f = 2; } } }",
    "{ var f; function f() {} }",
    "{ { var f; } function f() {} }",
    "{ var f; let f; }",
    "{ for (var f in {}); let f; }",
    "let f; { var f; }",
    "{ var f; } let f;",
    "let f; function f() {}",
    "function f() {} class f {}",
    "{ function f() {} class f {} }",
    "{ function f() {} async function f() {} }",
    "{ function* f() {} function f() {} }",
    "switch (1) { case 1: let f; case 2: function f() {} }",
    "switch (1) { case 1: let f; case 2: { var f; } }",
    "for (let f; ; ) { var f; }",
    "for (const f of []) { { var f; } }",
    "for (let [f, f] of []) {}",
    "try {} catch (f) { let f; }",
    "try {} catch (f) { function f() {} }",
    "try {} catch ([f]) { var f; }",
    "try {} catch ({ f }) { { for (var f of []); } }",
    // The scopes around a `var`, after others of the same name.
    "{ let f; { let f; } var f; }",
    "{ let f; { var g; } } { let g; } { let f; { var f; } }",
    "{ let f; { { let f; } { let f; } { var f; } } }",
    "{ let f; { let f; { let f; } } { { var f; } } }",
    "{ let f; (function () { { let f; } }); { var f; } }",
    "(function () { { let f; { var f; } } });",
    "(class { static { { let f; { var f; } } } });",
    "(class { static {} static { { var f; let f; } } });",
    "try {} catch ([f, f]) {}",
    "(function (f) { let f; });",
    "(function (f = 1) { const f = 1; });",
    "(function ([f]) { class f {} });",
    "((f) => { let f; });",
    "(function (f, f = 1) {});",
    "(function (f, [f]) {});",
    "(function (f, ...f) {});",
    "(f, f) => 1;",
    "({ m(f, f) {} });",
    "(class { static { let f; { var f; } } });",
    "(class { static { let f; function f() {} } });",
];

/// Valid in sloppy code, errors in strict code.
const SLOPPY_ONLY: &[&str] = &[
    "{ function f() {} function f() {} }",
    "switch (1) { case 1: function f() {} case 2: function f() {} }",
    "(function (f, f) {});",
    "(function* (f, f) {});",
    "(async function (f, f) {});",
];

/// Valid in a script, and an error at the top of a module.
const SCRIPT_ONLY: &[&str] = &[
    "function f() {} var f;",
    "var f; function f() {}",
    "function f() {} function f() {}",
    "function f() {} { var f; }",
    "for (var f; ; ) {} function f() {}",
];

/// Valid in every kind of code.
const NEVER: &[&str] = &[
    "var f; var f; { var f; }",
    "let f; { let f; { let f; } }",
    "let f; (function () { var f; });",
    "let f; (() => { { var f; } });",
    "let f; (class { static { { var f; } } });",
    "(function (f) { var f; function f() {} { let f; } { var f; } });",
    "(function f(f) { var f; });",
    "(function f() { let f; });",
    "(function (f = 1) { var f; { var f; } });",
    "try {} catch (f) { var f; { let f; } { function f() {} } }",
    "try {} catch (f) { for (var f of []); for (var f in {}); }",
    "try {} catch ([f]) { { let f; } }",
    "class f { f() { let f; } }",
    "for (var f of []) { let f; }",
    "for (let f of []) { let f; }",
    "(function () { function f() {} var f; { var f; } });",
    "(class { static { function f() {} var f; function f() {} } });",
    // The other scope is before, after or in the block of the `var`, or around its function.
    "{ let f; } { var f; }",
    "{ var f; } { let f; }",
    "{ { let f; { let f; } } var f; { let f; } }",
    "{ { let f; } { { var f; } } { let f; } }",
    "{ let f; (function () { { var f; } }); }",
    "{ let f; (() => { { let g; { var f; } } }); }",
    "{ let f; (class { static { { var f; } } }); }",
    "(class { static { { let f; } } static { { var f; } } });",
    "{ let f; { var g; } } { let g; { var f; } }",
    "{ var f; } { let f; { var g; } } { let g; }",
    "{ let f; } { let f; } { let f; } { var f; }",
];

fn errors(r: Result<(), CodegenError>) -> Option<EarlyErrors> {
    match r {
        Ok(()) => None,
        Err(CodegenError::Compile(CompileError::Syntax(e))) => Some(e),
        Err(e) => panic!("{e}"),
    }
}

/// The errors of the program, as a script or a module and, for a sloppy script, as eval code.
#[track_caller]
fn check(source: &str, opts: SourceOpts) -> Option<EarlyErrors> {
    let o = CompileOptions::default();
    let r = errors(compile(source, opts, o).map(drop));
    let early = check_early_errors(source, opts).map_err(CodegenError::from);
    assert_eq!(errors(early), r, "check_early_errors: {source}");
    if opts == SLOPPY {
        let indirect = EvalContext::default();
        let direct = EvalContext {
            direct: true,
            ..EvalContext::default()
        };
        for context in [indirect, direct] {
            let eval = errors(compile_eval(source, &context, o).map(drop));
            assert_eq!(eval, r, "eval: {source}");
            let lazy = compile_eval_lazy(source, &context, o, LazyMode::Force);
            assert_eq!(errors(lazy.map(drop)), r, "lazy eval: {source}");
        }
    }
    r
}

/// Whether `oxc_semantic` alone has an error.
fn oxc_has_an_error(source: &str, module: bool) -> bool {
    let allocator = Allocator::default();
    let kind = if module {
        SourceType::mjs()
    } else {
        SourceType::script()
    };
    let parsed = Parser::new(&allocator, source, kind).parse();
    assert!(!parsed.diagnostics.has_errors(), "{source}");
    let built = SemanticBuilder::new_compiler().build(&parsed.program);
    built.diagnostics.has_errors()
}

/// When this fails after a move of the oxc pin: look if `scope/redeclare.rs` still needs
/// `declaration_errors`.
#[test]
fn oxc_has_another_rule() {
    for source in VALID {
        assert!(oxc_has_an_error(source, false), "{source}");
    }
    for source in VALID_VAR {
        assert!(!oxc_has_an_error(source, false), "{source}");
    }
    for &(source, opts) in INVALID {
        assert!(oxc_has_an_error(source, opts == MODULE), "{source}");
    }
}

#[test]
fn a_block_function_and_a_var_or_let_outside_it() {
    for source in VALID.iter().chain(VALID_VAR) {
        assert_eq!(check(source, SLOPPY), None, "{source}");
        // Strict code has no Annex B, but no second declaration in one scope either.
        let strict_error = source.contains("if (1) function") || source.contains("if (2) function");
        assert_eq!(check(source, STRICT).is_some(), strict_error, "{source}");
    }
    for &(source, opts) in INVALID {
        assert!(check(source, opts).is_some(), "{source}");
    }
}

#[test]
fn pairs_by_the_kind_of_code() {
    for (list, sloppy, strict, module) in [
        (ALWAYS, true, true, true),
        (SLOPPY_ONLY, false, true, true),
        (SCRIPT_ONLY, false, false, true),
        (NEVER, false, false, false),
    ] {
        for source in list {
            let found = [SLOPPY, STRICT, MODULE].map(|opts| check(source, opts).is_some());
            assert_eq!(found, [sloppy, strict, module], "{source}");
        }
    }
}

/// The text of the error, and its place: the declaration that comes first in the text.
#[test]
fn the_error_names_the_first_declaration() {
    for (source, columns) in [
        ("let f; let f;", &[5][..]),
        ("let f; let f; let f;", &[5, 5]),
        ("{ function f() {} var f; }", &[12]),
        ("{ let f; { var f; } }", &[7]),
        ("{ { var f; } let f; }", &[9]),
        ("(function (f) { let f; });", &[12]),
        ("(function (f, p = 1) { let f; });", &[12]),
        ("(f, f) => 1;", &[2]),
        ("try {} catch (f) { let f; }", &[15]),
        ("try {} catch ([f]) { { var f; } }", &[16]),
        // The innermost one, once for each `var`.
        ("{ let f; { let f; { var f; } } }", &[16]),
        ("{ let f; { { let f; } { let f; } { var f; } } }", &[7]),
        ("{ let f; { let f; } { var f; var f; } }", &[7, 7]),
        (
            "{ let f; { let f; { var f; } var f; } var f; }",
            &[16, 16, 7],
        ),
        // The first one of a scope.
        ("{ let f; class f {} var f; }", &[7, 7]),
        // Not the function in the block, which is no error.
        ("{ function f() {} } let f; let f;", &[25]),
        // Only the walk of the scope pass finds these.
        ("class f {} if (1) function f() {} function f() {}", &[7]),
    ] {
        let errors = check(source, SLOPPY).unwrap_or_else(|| panic!("valid: {source}"));
        let errors = errors.into_vec();
        for e in &errors {
            let text = match source {
                "(f, f) => 1;" => "Duplicate parameter name not allowed in this context",
                _ => "Identifier 'f' has already been declared",
            };
            assert_eq!(e.message, text, "{source}");
        }
        let places = errors
            .iter()
            .map(|e| e.position.map(|p| (p.line, p.column)));
        let expected = columns.iter().map(|&column| Some((1, column)));
        assert!(places.eq(expected), "{source}: {errors:?}");
    }
}

/// A false redeclaration hides no other error, and the other ones with that text stay.
#[test]
fn other_errors_stay() {
    for (rest, text) in [
        (
            "({ __proto__: 1, __proto__: 2 });",
            "Duplicate __proto__ fields",
        ),
        ("(class { #a; #a; });", "'#a' has"),
        ("let g; let g;", "'g' has"),
        ("break;", "Illegal break"),
        ("(function (a = 1) { 'use strict'; });", ""),
    ] {
        for source in [
            format!("{{ function f() {{}} }} let f; {rest}"),
            format!("{rest} {{ function f() {{}} }} let f;"),
        ] {
            let errors = check(&source, SLOPPY).unwrap_or_else(|| panic!("valid: {source}"));
            assert_eq!(errors.len(), 1, "{source}: {errors:?}");
            assert!(errors.first().message.contains(text), "{errors}");
        }
    }
    // The name `__proto__` can be declared too.
    assert_eq!(
        check(
            "{ function __proto__() {} } let __proto__; ({ __proto__: 1 });",
            SLOPPY
        ),
        None
    );
}

/// Imports are lexical names of the module.
#[test]
fn imports() {
    for (source, error) in [
        ("import f from 'a'; { var f; }", true),
        ("import f from 'a'; var f;", true),
        ("import f from 'a'; function f() {}", true),
        ("import f from 'a'; let f;", true),
        ("import { f, g as f } from 'a';", true),
        ("import * as f from 'a'; class f {}", true),
        ("import f from 'a'; { let f; { function f() {} } }", false),
        ("import f from 'a'; (function () { var f; });", false),
        ("export default function f() {} { var f; }", true),
        ("export default function () {} var f;", false),
        ("export function f() {} export var g; { var g; }", false),
    ] {
        assert_eq!(check(source, MODULE).is_some(), error, "{source}");
    }
}

/// The time grows with the text, also where nearly every declaration is a second one.
#[test]
fn many_declarations() {
    const N: usize = 4_000;
    let list = |one: &dyn Fn(usize) -> String| {
        (0..N).fold(String::new(), |mut out, i| {
            let _ = write!(out, "{}", one(i));
            out
        })
    };
    let functions = list(&|i| format!("function f{i}() {{}} "));
    let names = list(&|i| format!("f{i}, "));
    let deep = |block: &str, names: &str| {
        let open = format!("{{ {block} ").repeat(200);
        format!("{open} var {names} end; {}", "}".repeat(200))
    };
    let start = Instant::now();
    for (source, error) in [
        (format!("{{ {functions} }} let {names} end;"), false),
        (format!("{functions} {{ var {names} end; }}"), false),
        (
            format!("{functions} {{ var {{ {names} }} = {{}}; }}"),
            false,
        ),
        (format!("{{ {functions} {functions} }}"), false),
        (format!("{{ {functions} {{ var {names} end; }} }}"), true),
        (format!("{{ let {names} end; {functions} }}"), true),
        (
            format!("{{ {} }}", list(&|_| "function f() {} ".into())),
            false,
        ),
        (list(&|_| "{ var f; } ".into()), false),
        // oxc_semantic 0.165 reads the list of these functions again for each inner `var`, so this
        // time grows with the square of the text.
        (
            format!(
                "var f; {{ {} {} }}",
                list(&|_| "if (1) function f() {} ".into()),
                list(&|_| "var f; ".into())
            ),
            false,
        ),
        // Many names in many blocks, one in the other.
        (deep("", &names), false),
        (deep("let g, h;", &names), false),
        (deep("let g, h;", &format!("{names} g, ")), true),
        (deep("let f;", &list(&|_| "f, ".into())), true),
    ] {
        let found = check_early_errors(&source, SLOPPY);
        assert_eq!(found.is_err(), error, "{}", &source[..60]);
    }
    assert!(start.elapsed() < Duration::from_secs(60), "too slow");
}
