//! Tests of `compile_one`. The rule of all of them: a function that compiles alone has the code
//! of the eager compile of the whole text (Q2), through any chain of requests.
//!
//! ```text
//! text --eager--> E                                 (one unit, every function)
//!   |
//!   +--lazy--> U --each stub--> F --each stub--> F' ..     each compiled function against E
//! ```
//!
//! ```text
//! tables     the places and forms of functions
//! corpus     every test262 and benchmark file as an indirect eval text           (ignored)
//! speed      the called functions of the JetStream code-load texts               (ignored)
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ep9_bytecode::{
    CodeKind, CompiledUnit, EvalContext, FragmentUnit, FunctionBuilder, FunctionId, FunctionKind,
    FunctionMeta, FunctionRequest, ScopeFlags, ScopeKind, UnitBuilder, UnitOptions, UnitString,
    VariableMode, is_stub,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, Program, Statement};
use oxc_span::SourceType;

use super::{MAX_AROUND, Refused, Work, compile_one, compile_one_or_why};
use crate::bytecodegen::lazy_unit::fragment_matches;
use crate::{CompileOptions, LazyMode, compile_eval, compile_eval_lazy, lazy_unit_matches};

/// What the oracle saw of one text or of many.
#[derive(Debug, Default)]
struct Seen {
    /// Functions of the eager units, but function 0.
    functions: usize,
    /// Compiled in the lazy unit, or together with the function around them.
    eager: usize,
    /// Compiled alone.
    alone: usize,
    /// Not compiled alone, by the reason. The functions in them are in no count but `functions`.
    refused: BTreeMap<Refused, usize>,
    /// The first difference.
    wrong: Option<String>,
}

/// The oracle on one text. `None`: it is no valid text, or it has one function.
fn check(text: &str) -> Option<Seen> {
    let context = EvalContext::default();
    let eager = compile_eval(text, &context, CompileOptions::default()).ok()?;
    let mut seen = Seen {
        functions: eager.functions.len() - 1,
        ..Seen::default()
    };
    let lazy = compile_eval_lazy(text, &context, CompileOptions::default(), LazyMode::Force);
    let lazy = match lazy {
        Ok(lazy) if lazy.lazy => lazy,
        // One function, or lone surrogates.
        Ok(_) => return None,
        Err(e) => {
            seen.wrong = Some(format!("the lazy entry: {e}"));
            return Some(seen);
        }
    };
    seen.wrong = lazy_unit_matches(&lazy.unit, &eager).err();
    let place = |u: &CompiledUnit, i: usize| {
        let f = &u.functions[i];
        (f.source_start, f.source_end, f.kind)
    };
    let mut rest = 0..eager.functions.len();
    let map = (0..lazy.unit.functions.len())
        .map(|i| rest.find(|&j| place(&eager, j) == place(&lazy.unit, i)))
        .collect::<Option<Vec<_>>>();
    let Some(map) = map else {
        seen.wrong = Some("a function of the lazy unit is not in the eager unit".into());
        return Some(seen);
    };
    let mut units = vec![(lazy.unit, map, context, 0)];
    while let Some((unit, map, context, first)) = units.pop() {
        for (i, f) in unit.functions.iter().enumerate().skip(first + 1) {
            if !is_stub(f) {
                seen.eager += 1;
                continue;
            }
            // Only a function that runs makes closures.
            if f.parent.is_none_or(|p| is_stub(&unit.functions[p.index()])) {
                continue;
            }
            let request = FunctionRequest {
                unit: &unit,
                function: FunctionId(i as u32),
                context: &context,
            };
            match compile_one_or_why(&request) {
                Err(why) => *seen.refused.entry(why).or_default() += 1,
                Ok(one) => {
                    seen.alone += 1;
                    match fragment_matches(&one.unit, &eager, map[i]) {
                        Ok(map) => units.push((one.unit, map, one.context, 1)),
                        Err(difference) => {
                            let (from, to) = (f.source_start as usize, f.source_end as usize);
                            let short: String = text[from..to].chars().take(200).collect();
                            let what = format!("function {} {difference}: {short}", map[i]);
                            seen.wrong.get_or_insert(what);
                        }
                    }
                }
            }
        }
    }
    Some(seen)
}

/// Every function of `text` compiles alone, or with the code around it, as in the eager unit.
#[track_caller]
fn all_alone(text: &str) -> Seen {
    let seen = check(text).unwrap_or_else(|| panic!("no lazy text: {text}"));
    assert_eq!(seen.wrong, None, "{text}");
    assert_eq!(seen.refused, BTreeMap::new(), "{text}");
    assert_eq!(seen.eager + seen.alone, seen.functions, "{text}");
    seen
}

/// The words of a text, in any place of it, and what no text spells.
#[test]
fn the_words_of_a_text() {
    let words = super::Words::of(b"(a1, $b) => a1 + _c['d e'] /* fg */ + h");
    // The last ones are longer than every word.
    for name in [
        "a1",
        "$b",
        "_c",
        "d",
        "e",
        "fg",
        "h",
        "this",
        "new.target",
        ".callee",
        "#long",
    ] {
        assert!(words.can_use(name.as_bytes()), "{name}");
    }
    assert_eq!(words.longest, 2);
    let other = [
        "",
        "a",
        "b",
        "c",
        "f",
        "g",
        "a1b",
        "arguments",
        "x",
        "caf\u{e9}",
    ];
    for name in other {
        assert!(!words.can_use(name.as_bytes()), "{name}");
    }
}

/// The scopes around a function keep their slots. Only those that it can use have their names
/// (Q6 of `function_request.rs`), also in a request into a fragment.
#[test]
fn slots_around_a_function() {
    let text = "function f(a, b, c) { let d = 1, e = 2; \
                return function g() { return () => (d++, h); function h() { return [a, d, this]; } \
                function i() { return [b, c, e]; } }; }";
    let (units, _) = compile_what_runs(text, &(0..text.len() as u32).collect::<Vec<_>>());
    let names = |start: &str| {
        let at = text.find(start).expect("in the text") as u32;
        let of = |u: &&FragmentUnit| u.unit.functions[1].source_start == at;
        let unit = &units[1..].iter().find(of).expect("a fragment").unit;
        let mut lines = Vec::new();
        let mut scope = unit.functions[1].outer_scope;
        while let Some(s) = scope {
            let s = &unit.scopes[s.index()];
            let name = |slot: &ep9_bytecode::ScopeSlot| match unit.string(slot.name).quoted() {
                name if name == "\"\"" => "-".to_owned(),
                name => name.trim_matches('"').to_owned(),
            };
            lines.push(s.slots.iter().map(name).collect::<Vec<_>>().join(" "));
            scope = s.outer;
        }
        lines.join(" | ")
    };
    assert_eq!(names("function g"), "a b c d e | ");
    // With the scope of the name `g`, which has no slot.
    assert_eq!(names("() => (d"), "h |  | - - - d - | ");
    assert_eq!(names("function h"), "h |  | a - - d - | ");
    assert_eq!(names("function i"), "- |  | - b c - e | ");
    all_alone(text);
}

/// The bound on the scopes and slots around a function: a scope with no slot counts too.
#[test]
fn too_many_scopes_around_a_function() {
    let text = "f(){}";
    let ask = |scopes: usize| {
        let options = UnitOptions {
            code_kind: CodeKind::Eval,
            strict: false,
            typescript: None,
            engine_build_id: [0; 16],
            embed_source: true,
        };
        let mut unit = UnitBuilder::new(text, options);
        let mut outer = None;
        for i in 0..scopes {
            let kind = if i == 0 {
                ScopeKind::Eval
            } else {
                ScopeKind::Block
            };
            let none = Vec::<(UnitString, VariableMode)>::new();
            outer = Some(unit.add_scope(kind, ScopeFlags::default(), outer, none));
        }
        let end = text.len() as u32;
        let entry = FunctionMeta::entry(CodeKind::Eval, false, end);
        let f = FunctionMeta {
            kind: FunctionKind::Method,
            name: Some("f".into()),
            parent: Some(FunctionId(0)),
            outer_scope: outer,
            ..entry.clone()
        };
        for (id, meta) in [(0, entry), (1, f)] {
            let mut code = FunctionBuilder::new(meta);
            code.lda_undefined();
            code.throw();
            unit.set_function(FunctionId(id), code.finish().expect("a stub"));
        }
        let unit = unit.finish().expect("a unit");
        let request = FunctionRequest {
            unit: &unit,
            function: FunctionId(1),
            context: &EvalContext::default(),
        };
        Work::new(&request).err()
    };
    assert_eq!(ask(MAX_AROUND), None);
    assert_eq!(ask(MAX_AROUND + 1), Some(Refused::Around));
}

/// The answer on the thread of the caller is the one of the worker, and each text of a nesting
/// form that the recognizer takes has the room there.
#[test]
fn small_jobs_on_the_thread_of_the_caller() {
    let texts = |what: &mut dyn FnMut(&str, &str)| {
        for form in crate::forms::FORMS {
            for n in [3, 60, 190] {
                what(
                    form.name,
                    &format!("function w() {{ {}\n}}", (form.build)(n)),
                );
            }
        }
    };
    let compile = |text: &str| {
        let context = EvalContext::default();
        let options = CompileOptions::default();
        let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).ok()?;
        let one = compile_one_or_why(&FunctionRequest {
            unit: &lazy.unit,
            function: FunctionId(1),
            context: &context,
        });
        Some((lazy, one))
    };
    let mut there = Vec::new();
    texts(&mut |_, text| there.push(compile(text)));
    let here = std::thread::Builder::new().stack_size(64 << 20);
    let run = move || {
        let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
        crate::run_small_jobs_here(bounds.low);
        assert!(crate::l1::LimitScope::small_here().is_some());
        let mut there = there.into_iter();
        let mut alone = 0;
        texts(&mut |name, text| {
            let here = compile(text);
            assert!(here == there.next().expect("as many"), "{name}: {text}");
            match here {
                Some((_, Ok(_))) => alone += 1,
                Some((_, Err(why))) => {
                    assert!(
                        !matches!(why, Refused::Parse | Refused::Code),
                        "{name}: {why:?}"
                    );
                }
                None => {}
            }
        });
        assert!(alone > 60, "{alone}");
        // With the stack of the caller nearly used up, the worker has the job.
        crate::run_small_jobs_here(crate::l1::stack_address() - (1 << 20));
        assert!(crate::l1::LimitScope::small_here().is_none());
        assert!(compile("function f() { return 1; }").is_some_and(|(_, one)| one.is_ok()));
    };
    here.spawn(run).expect("a thread").join().expect("no panic");
}

#[test]
fn functions_in_all_places() {
    for text in [
        "function f(a, b) { return a + b; }",
        "function f(a, b) { function g(c) { return a + c; } return g(b); }",
        "var f = function (a) { return function () { return () => a; }; };",
        "let a = 1, b = 2; const c = 3; function f() { a = b + c; return a; }",
        "function f() { try { c = 1; } catch (e) { return e; } finally { g(); } } const c = 1;",
        "class C { constructor(a) { this.a = a; } m(b) { return this.a + b + C; } }",
        "class C { m() { C = 1; } static s() { return C; } get x() { return 1; } set x(v) { v; } }",
        "class C {} class D extends C {}",
        "class C {} class D extends C { constructor(a) { super(a); this.a = () => this; } }",
        "class C { *g() { yield 1; yield* this.g(); } *[Symbol.iterator]() { yield; } }",
        "function* g(a) { const b = yield a; try { yield b; } finally { yield 3; } }",
        "o = { m() { return super.m() + 1; }, get a() { return 1; }, set a(v) { super.a = v; } };",
        "o = { m() { return () => super.m(this, () => new.target); }, 'q r'() {}, 1() {}, [k]() {} };",
        "o = { f: function () { return this; }, g: () => this, h() { return arguments; } };",
        "function f() { return () => () => [this, arguments, new.target]; }",
        "f = () => { const x = () => this; return x; }; g = x => x * 2; h = (a, ...b) => ({ a, b });",
        "function f(a) { arguments[0] = 2; return a; }",
        "function f(a) { return () => { a++; return arguments.length; }; }",
        "function f(a, a) { return function () { return a; }; }",
    ] {
        all_alone(text);
        all_alone(&format!(
            "'use strict'; {}",
            text.replace("f(a, a)", "f(b, a)")
        ));
        all_alone(&format!("function w(o, k) {{ {text}\n}}"));
        all_alone(&format!("(function (o, k) {{ {text}\n}})(1, 2)"));
        all_alone(&format!(
            "function w(o, k) {{ 'use strict'; {}\n}}",
            text.replace("f(a, a)", "f(b, a)")
        ));
        all_alone(&format!("w = (o, k) => {{ {text}\n}}"));
    }
}

/// The names of function expressions, and what a closure sees of declarations.
#[test]
fn names_of_functions() {
    for text in [
        "x = function f() { return f; };",
        "x = function f() { f = 1; return () => f; };",
        "x = function f() { 'use strict'; f = 1; };",
        "x = function f(f) { return f; }; y = function g() { var g; return g; };",
        "function f() { return f; } function g() { f = 1; return () => g; }",
        "function w() { function f() { return f; } var g = function g() { return g; }; }",
        "var f = function () {}, g = () => {}, h = class { static m() {} };",
        "o = { f: function () {}, g: () => {}, h: class {}, ['i' + 1]: function () {} };",
        "({ f = function () {}, g: { h = () => {} } } = {});",
        "class C { static name() {} } x = class extends C {};",
        "function f() { switch (1) { case 0: let a; case 1: return () => a; } }",
    ] {
        all_alone(text);
        all_alone(&format!("function w() {{ {text}\n}}"));
    }
}

/// The bindings with a TDZ that the mode of their slot does not show.
#[test]
fn uninitialized_bindings_of_the_scopes_around() {
    for text in [
        "function f(a = () => b, b) { return () => a + b; }",
        "function f({ a, b: [c] }, d) { var e; return () => a + c + d + e; }",
        "function f(a = 1) { var a; return () => a; }",
        "function f(a) { return () => a; }",
        "function f() { try { g(); } catch ({ a, b = () => a }) { return () => a + b; } }",
        "function f() { try { g(); } catch (e) { return () => e; } }",
        "class C {} class D extends C { constructor() { const f = () => this; super(f); f(); } }",
        "class C {} class D extends C { constructor() { (() => super(() => super.m))(); } }",
        "class C {} class D extends C { constructor() { return () => () => super(new.target); } }",
        "function f([a]) { return () => () => { a = 1; return () => a; }; }",
        "let a = () => b; { let b; c = () => a + b; } const b = 1;",
    ] {
        all_alone(text);
        all_alone(&format!("function w() {{ {text}\n}}"));
    }
}

/// The recognizer refuses some constructs only where they stand: the functions beside them
/// compile alone. Such a unit is of the whole text (`eval.rs`).
#[test]
fn functions_of_a_unit_of_the_whole_text() {
    let refused = |text: &str, reasons: &[(Refused, usize)]| {
        let seen = check(text).unwrap_or_else(|| panic!("no lazy text: {text}"));
        assert_eq!(seen.wrong, None, "{text}");
        assert_eq!(seen.refused, reasons.iter().copied().collect(), "{text}");
        seen.alone
    };
    use crate::recognize::Reason;
    // `with` and a sloppy direct eval: the names in the closures are looked up at run time.
    let with = "with (o) { f = function (a) { return a + b; }; g = () => b; }";
    assert_eq!(refused(with, &[]), 2);
    let eval =
        "function f() { eval('var b'); }  function g(a) { return function () { return a; }; }";
    assert_eq!(refused(eval, &[(Refused::Text(Reason::DirectEval), 1)]), 2);
    let class = "class C { #x = 1; m() { return this.#x; } n() { return () => C; } } a ??= 1;";
    let private = Refused::Text(Reason::PrivateName);
    let alone = refused(class, &[(private, 2), (Refused::Initializer, 1)]);
    assert_eq!(alone, 2, "n and its arrow function");
    // `super()` in an arrow function calls the initializer of the fields.
    let fields = "class C {} class D extends C { y = 1; constructor() { (() => super())(); } }";
    let field = Refused::Text(Reason::ClassField);
    refused(fields, &[(field, 1), (Refused::Initializer, 1)]);
}

/// The regex literals of a function were checked at the eval (`regex_check::Literals`), so its
/// first call takes each one, also one with more groups than the recognizer takes.
#[test]
fn regex_literals_were_checked_at_the_eval() {
    let few = "function f(a) { return /[/(]\\/{2}/g.test(a) + a / 2 / 1; } f";
    assert_eq!(all_alone(few).alone, 1);
    let deep = format!("/{}a{}/", "(".repeat(300), ")".repeat(300));
    let nested = format!("function f(a) {{ return () => {{ return {deep}.test(a); }}; }} f");
    assert_eq!(all_alone(&nested).alone, 2);
}

/// The request itself.
#[test]
fn no_answer_for_other_units() {
    let options = CompileOptions::default();
    let indirect = EvalContext::default();
    let direct = EvalContext {
        direct: true,
        ..EvalContext::default()
    };
    let ask = |unit: &CompiledUnit, function: u32, context: &EvalContext| {
        let request = FunctionRequest {
            unit,
            function: FunctionId(function),
            context,
        };
        compile_one_or_why(&request)
    };
    let text = "function f() { return () => 1; }";
    let lazy = |context| {
        let lazy = compile_eval_lazy(text, context, options, LazyMode::Force).expect(text);
        lazy.unit
    };
    let unit = lazy(&indirect);
    for (function, context) in [(0, &indirect), (2, &indirect), (1, &direct)] {
        assert_eq!(ask(&unit, function, context), Err(Refused::Unit));
    }
    assert_eq!(ask(&lazy(&direct), 1, &direct), Err(Refused::Unit));
    let eager = compile_eval(text, &indirect, options).expect(text);
    assert_eq!(ask(&eager, 1, &indirect), Err(Refused::Unit), "no stub");
    let one = ask(&unit, 1, &indirect).expect("an answer");
    assert_eq!(ask(&one.unit, 1, &one.context), Err(Refused::Unit));
    // Q4: the same answer again.
    assert_eq!(ask(&unit, 1, &indirect), Ok(one));
}

/// The texts of the code-load rows, by name.
fn code_load_texts() -> Vec<(&'static str, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/bench-jetstream");
    let mut out = Vec::new();
    // `var JQUERY_JS = "..";` and `var BASE_JS = "..";` of the Octane row.
    if let Ok(file) = std::fs::read_to_string(root.join("Octane/code-first-load.js")) {
        let texts = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let allocator = Allocator::default();
                let parsed = oxc_parser::Parser::new(&allocator, &file, SourceType::script());
                let program = parsed.parse().program;
                ["JQUERY_JS", "BASE_JS"].map(|name| string_of(&program, name))
            })
            .expect("a thread")
            .join()
            .expect("the file parses");
        for (name, text) in ["jquery", "closure"].into_iter().zip(texts) {
            out.push((name, text.expect(name)));
        }
    }
    let inspector = root.join("code-load/inspector-payload-minified.js");
    if let Ok(text) = std::fs::read_to_string(inspector) {
        // As the row makes it.
        let text = format!("function test0() {{ let top = 0.5; {text}\n}}");
        out.push(("inspector", text));
    }
    out
}

fn string_of(program: &Program<'_>, name: &str) -> Option<String> {
    program.body.iter().find_map(|s| {
        let Statement::VariableDeclaration(v) = s else {
            return None;
        };
        v.declarations.iter().find_map(|d| {
            let named = matches!(&d.id,
                oxc_ast::ast::BindingPattern::BindingIdentifier(id) if id.name == name);
            match &d.init {
                Some(Expression::StringLiteral(s)) if named => Some(s.value.as_str()?.to_owned()),
                _ => None,
            }
        })
    })
}

/// The texts of the code-load rows: how many functions compile alone, and the reasons of the rest.
#[test]
#[ignore = "needs third_party/bench-jetstream; minutes in debug"]
fn code_load_texts_against_the_eager_units() {
    let texts = code_load_texts();
    assert!(!texts.is_empty());
    for (name, text) in texts {
        let seen = check(&text).expect("a lazy text");
        println!("ONE {name}: {} bytes, {seen:?}", text.len());
        assert_eq!(seen.wrong, None, "{name}");
    }
}

/// The corpus oracle alone.
#[test]
#[ignore = "corpus run: needs third_party/test262 and the benchmarks, release"]
fn corpus_functions_against_the_eager_units() {
    // `EP9_ONE_STEP`: only every n-th file.
    let step: usize = std::env::var("EP9_ONE_STEP").map_or(1, |n| n.parse().expect("n"));
    let files = crate::bytecodegen::corpus::corpus_files();
    let files: Vec<PathBuf> = files.into_iter().step_by(step).map(|f| f.0).collect();
    check_corpus(&files);
}

/// Q2 on every corpus file as an indirect eval text: each function alone, through the chain of
/// requests, against the eager unit. The release run of `bytecodegen::corpus` calls it, so CI runs
/// it.
pub(crate) fn check_corpus(files: &[PathBuf]) {
    let next = AtomicUsize::new(0);
    let all = Mutex::new((Seen::default(), 0usize, Vec::<String>::new()));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(text) = std::fs::read_to_string(path) else {
                        continue;
                    };
                    let seen = std::panic::catch_unwind(|| check(&text));
                    let mut all = all.lock().unwrap();
                    let (sum, lazy, bad) = &mut *all;
                    match seen {
                        Ok(None) => {}
                        Ok(Some(seen)) => {
                            *lazy += 1;
                            sum.functions += seen.functions;
                            sum.eager += seen.eager;
                            sum.alone += seen.alone;
                            for (why, n) in seen.refused {
                                *sum.refused.entry(why).or_default() += n;
                            }
                            if let Some(wrong) = seen.wrong {
                                bad.push(format!("{}: {wrong}", path.display()));
                            }
                        }
                        Err(_) => bad.push(format!("{}: panic", path.display())),
                    }
                }
            });
        }
    });
    let (sum, lazy, bad) = all.into_inner().unwrap();
    println!(
        "ONE corpus: {} files, {lazy} lazy texts, {} functions, {} with the code around, {} alone, \
         {} different",
        files.len(),
        sum.functions,
        sum.eager,
        sum.alone,
        bad.len()
    );
    for (why, n) in &sum.refused {
        println!("ONE corpus: no answer {n} {why:?}");
    }
    for b in bad.iter().take(60) {
        println!("ONE corpus: BAD {b}");
    }
    assert!(bad.is_empty(), "{} files differ", bad.len());
    assert!(files.is_empty() || sum.alone > 0);
}

/// The functions that run in one iteration of `octane-code-load`, by the start of their text
/// (node's precise coverage, with 0 as the salt).
const JQUERY_RUNS: [u32; 57] = [
    237, 805, 872, 1049, 2241, 2634, 2656, 4911, 6117, 6259, 6386, 7116, 8561, 9084, 9906, 10303,
    10418, 10528, 10603, 11773, 12176, 12659, 13625, 13672, 14220, 14672, 14730, 15110, 17431,
    31325, 31608, 32158, 32286, 40403, 42242, 44410, 44662, 45448, 54598, 55984, 56546, 58065,
    58575, 62324, 68649, 73448, 74592, 76466, 76545, 76803, 82723, 87423, 90695, 93879, 94219,
    95026, 95094,
];
const CLOSURE_RUNS: [u32; 3] = [3598, 5316, 8364];

/// The texts of the row as it makes them, and the functions that run.
fn octane_texts() -> Vec<(&'static str, String, &'static [u32])> {
    let mut out: Vec<(_, _, &[u32])> = Vec::new();
    for (name, text) in code_load_texts() {
        match name {
            "jquery" => {
                let text = format!(
                    "var windowmock = {{'document':new MockElement(),{0}'location':{{'href':''}},{0}\
                     'navigator':{{'userAgent':''}}}};var jQuerySalt=0;{text}\
                     (function(){{return windowmock.jQuery.grep([jQuerySalt],{1}\
                     function(a,b){{return true;}})[0];}})();",
                    " ".repeat(33),
                    " ".repeat(14),
                );
                out.push((name, text, &JQUERY_RUNS));
            }
            "closure" => {
                let text = format!(
                    "var googsalt=0;{text}(function(){{return goog.cloneObject(googsalt);}})();"
                );
                out.push((name, text, &CLOSURE_RUNS));
            }
            _ => {}
        }
    }
    out
}

/// The units of `text` with the functions that start at `runs`: the lazy unit, then the fragments
/// as the calls ask for them. Gives each request that was made: the unit in the list, its stub.
fn compile_what_runs(text: &str, runs: &[u32]) -> (Vec<FragmentUnit>, Vec<(usize, FunctionId)>) {
    let context = EvalContext::default();
    let options = CompileOptions::default();
    let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect("a lazy text");
    assert!(lazy.lazy);
    let mut units = vec![FragmentUnit {
        unit: lazy.unit,
        context,
    }];
    let mut requests = Vec::new();
    let mut at = 0;
    while at < units.len() {
        for i in 1..units[at].unit.functions.len() {
            let FragmentUnit { unit, context } = &units[at];
            let f = &unit.functions[i];
            let made = f
                .parent
                .is_some_and(|p| !is_stub(&unit.functions[p.index()]));
            if made && is_stub(f) && runs.binary_search(&f.source_start).is_ok() {
                let function = FunctionId(i as u32);
                let request = FunctionRequest {
                    unit,
                    function,
                    context,
                };
                let one = compile_one_or_why(&request).expect("an answer");
                requests.push((at, function));
                units.push(one);
            }
        }
        at += 1;
    }
    (units, requests)
}

/// Every function that runs in the row compiles alone, or with the code around it.
#[test]
#[ignore = "needs third_party/bench-jetstream"]
fn what_runs_in_the_octane_row() {
    let texts = octane_texts();
    assert!(!texts.is_empty());
    for (name, text, runs) in texts {
        let (units, requests) = compile_what_runs(&text, runs);
        let compiled = units.iter().flat_map(|u| &u.unit.functions[1..]);
        let compiled = compiled.filter(|f| !is_stub(f)).count();
        assert_eq!(compiled, runs.len(), "{name}");
        let context = EvalContext::default();
        let auto = compile_eval_lazy(&text, &context, CompileOptions::default(), LazyMode::Auto);
        let bytes: u32 = units[1..]
            .iter()
            .map(|u| u.unit.functions[1].source_end - u.unit.functions[1].source_start)
            .sum();
        println!(
            "ONE {name}: {} bytes, {} functions run, {} requests of {bytes} bytes, lazy in Auto: {}",
            text.len(),
            runs.len(),
            requests.len(),
            auto.expect("a valid text").lazy
        );
    }
}

/// Milliseconds of the parts of one iteration of the row in the front end (medians).
#[test]
#[ignore = "timing: needs third_party/bench-jetstream, release"]
fn speed_of_the_octane_row() {
    let rounds: usize = std::env::var("EP9_ONE_ROUNDS").map_or(200, |n| n.parse().expect("n"));
    let context = EvalContext::default();
    let options = CompileOptions::default();
    let median = |f: &mut dyn FnMut() -> f64| {
        let mut times: Vec<f64> = (0..rounds).map(|_| f()).collect();
        times.sort_by(f64::total_cmp);
        times[rounds / 2] * 1e3
    };
    for (name, text, runs) in octane_texts() {
        let (units, requests) = compile_what_runs(&text, runs);
        let request = |&(unit, function): &(usize, FunctionId)| FunctionRequest {
            unit: &units[unit].unit,
            function,
            context: &units[unit].context,
        };
        let eager = median(&mut || {
            let start = Instant::now();
            compile_eval(&text, &context, options).expect("valid");
            start.elapsed().as_secs_f64()
        });
        let lazy = median(&mut || {
            let start = Instant::now();
            compile_eval_lazy(&text, &context, options, LazyMode::Force).expect("valid");
            start.elapsed().as_secs_f64()
        });
        let alone = median(&mut || {
            let start = Instant::now();
            for r in &requests {
                compile_one(&request(r)).expect("an answer");
            }
            start.elapsed().as_secs_f64()
        });
        let caller = median(&mut || {
            let start = Instant::now();
            for r in &requests {
                std::hint::black_box(super::Work::new(&request(r)).expect("an answer"));
            }
            start.elapsed().as_secs_f64()
        });
        // All of them in one job: no hop between the threads.
        let worker = median(&mut || {
            let works = requests.iter().map(|r| super::Work::new(&request(r)));
            let works: Vec<_> = works.map(|w| w.expect("an answer").0).collect();
            crate::l1::run(crate::l1::WORKER, move || {
                let start = Instant::now();
                for work in works {
                    std::hint::black_box(work.run().expect("an answer"));
                }
                start.elapsed().as_secs_f64()
            })
            .expect("a worker")
        });
        println!(
            "ONE {name}: eager {eager:.3} ms; lazy unit {lazy:.3} ms, {} requests {alone:.3} ms \
             (caller {caller:.3}, worker {worker:.3}, hops {:.3}); in all {:.3} ms",
            requests.len(),
            alone - caller - worker,
            lazy + alone
        );
    }
}
