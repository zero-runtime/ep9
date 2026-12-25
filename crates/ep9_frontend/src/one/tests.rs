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
    FunctionMeta, FunctionRequest, ScopeFlags, ScopeKind, SlotNames, UnitBuilder, UnitOptions,
    UnitString, VariableMode, is_stub,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, Program, Statement};
use oxc_span::SourceType;

use super::{
    KEPT, KEPT_BYTES, MAX_AROUND, Place, Refused, Used, Work, compile_one, compile_one_or_why,
};
use crate::buffers;
use crate::bytecodegen::lazy_unit::fragment_matches;
use crate::recognize::{Bodies, Code};
use crate::{CompileOptions, LazyMode, compile_eval, compile_eval_lazy, lazy_unit_matches};

/// What the oracle saw of one text or of many.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    /// Functions of the eager units, but function 0.
    pub(crate) functions: usize,
    /// Compiled in the lazy unit, or together with the function around them.
    pub(crate) eager: usize,
    /// Compiled alone.
    pub(crate) alone: usize,
    /// Not compiled alone, by the reason. The functions in them are in no count but `functions`.
    pub(crate) refused: BTreeMap<Refused, usize>,
    /// The first difference.
    pub(crate) wrong: Option<String>,
}

/// The oracle on one text. `None`: it is no valid text, or it has one function.
fn check(text: &str) -> Option<Seen> {
    let context = EvalContext::default();
    let eager = compile_eval(text, &context, CompileOptions::default()).ok()?;
    let lazy = compile_eval_lazy(text, &context, CompileOptions::default(), LazyMode::Force);
    match lazy {
        Ok(lazy) if lazy.lazy => Some(check_units(text, lazy.unit, &eager, context)),
        // One function, or lone surrogates.
        Ok(_) => None,
        Err(e) => Some(Seen {
            wrong: Some(format!("the lazy entry: {e}")),
            ..Seen::default()
        }),
    }
}

/// The lazy unit `lazy` of `text`, and each of its functions alone, through the chain of requests,
/// against the unit `eager`.
pub(crate) fn check_units(
    text: &str,
    lazy: ep9_bytecode::VerifiedUnit,
    eager: &CompiledUnit,
    context: EvalContext,
) -> Seen {
    let mut seen = Seen {
        functions: eager.functions.len() - 1,
        wrong: lazy_unit_matches(&lazy, eager).err(),
        ..Seen::default()
    };
    let place = |u: &CompiledUnit, i: usize| {
        let f = &u.functions[i];
        (f.source_start, f.source_end, f.kind)
    };
    let mut rest = 0..eager.functions.len();
    let map = (0..lazy.functions.len())
        .map(|i| rest.find(|&j| place(eager, j) == place(&lazy, i)))
        .collect::<Option<Vec<_>>>();
    let Some(map) = map else {
        seen.wrong = Some("a function of the lazy unit is not in the eager unit".into());
        return seen;
    };
    let mut units = vec![(lazy, map, context, 0)];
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
                names: &SlotNames::default(),
            };
            match compile_one_or_why(&request) {
                Err(why) => {
                    if std::env::var_os("EP9_SHOW").is_some() {
                        let at = f.source_start as usize..f.source_end as usize;
                        println!("{why:?} {:?}: {}", f.kind, &text[at]);
                    }
                    *seen.refused.entry(why).or_default() += 1;
                }
                Ok(one) => {
                    seen.alone += 1;
                    match fragment_matches(&one.unit, eager, map[i]) {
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
    seen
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

/// The work of a request on the thread of the caller.
fn work(request: &FunctionRequest<'_>) -> Result<Work, Refused> {
    let place = Place::of(request)?;
    place.work(request, true)
}

/// The names that a function uses, and what no text spells.
#[test]
fn the_names_that_a_function_uses() {
    let mut used = Used::default();
    for name in ["a1", "$b", "_c"] {
        used.add(name);
    }
    for name in ["a1", "$b", "_c", "this", "new.target", ".callee", "#long"] {
        assert!(used.has(name.as_bytes()), "{name}");
    }
    for name in ["", "a", "b", "a1b", "a2", "arguments", "x", "caf\u{e9}"] {
        assert!(!used.has(name.as_bytes()), "{name}");
    }
}

/// The scopes around a function keep their slots. Only those that it can use have their names
/// (Q6 of `function_request.rs`), also in a request into a fragment. In a file they have only the
/// slots that it can use, each one with its place in the context (Q8).
#[test]
fn slots_around_a_function() {
    let text = "function f(a, b, c) { let d = 1, e = 2; \
                return function g() { return () => (d++, h); function h() { return [a, d, this]; } \
                function i() { return [b, c, e]; } }; }";
    let runs: Vec<_> = (0..text.len() as u32).collect();
    let names_in = |units: &[FragmentUnit], start: &str| {
        let at = text.find(start).expect("in the text") as u32;
        let of = |u: &&FragmentUnit| u.unit.functions[1].source_start == at;
        let unit = &units[1..].iter().find(of).expect("a fragment").unit;
        let mut lines = Vec::new();
        let mut scope = unit.functions[1].outer_scope;
        while let Some(s) = scope {
            let places = unit.places_of(s);
            let s = &unit.scopes[s.index()];
            let name = |(i, slot): (usize, &ep9_bytecode::ScopeSlot)| {
                let name = unit.string(slot.name).quoted();
                match (name.trim_matches('"'), places) {
                    ("", _) => "-".to_owned(),
                    (name, None) => name.to_owned(),
                    (name, Some(places)) => format!("{}{name}", places[i]),
                }
            };
            let slots = s.slots.iter().enumerate();
            lines.push(slots.map(name).collect::<Vec<_>>().join(" "));
            scope = s.outer;
        }
        lines.join(" | ")
    };
    let units = compile_what_runs(text, &runs).0;
    let names = |start: &str| names_in(&units, start);
    assert_eq!(names("function g"), "a b c d e | ");
    // With the scope of the name `g`, which has no slot.
    assert_eq!(names("() => (d"), "h |  | - - - d - | ");
    // It has the word `h`, but it does not use that name.
    assert_eq!(names("function h"), "- |  | a - - d - | ");
    assert_eq!(names("function i"), "- |  | - b c - e | ");
    all_alone(text);
    let units = compile_what_runs_in_a_file(text, &runs);
    let names = |start: &str| names_in(&units, start);
    assert_eq!(names("function g"), "0a 1b 2c 3d 4e | ");
    // With the scope of the name `g`, which has no slot.
    assert_eq!(names("() => (d"), "0h |  | 3d | ");
    // It has the word `h`, but it does not use that name.
    assert_eq!(names("function h"), " |  | 0a 3d | ");
    assert_eq!(names("function i"), " |  | 1b 2c 4e | ");
    crate::file::tests::all_alone(text);
}

/// In a file a request finds its names below a scope with many slots in a table (`SlotNames`): the
/// same slots as a walk gives, also for names with one start, and for those that no source text spells.
#[test]
fn a_table_has_the_slots_of_a_large_scope() {
    for n in [
        4,
        SlotNames::FEW - 1,
        SlotNames::FEW,
        SlotNames::FEW + 1,
        700,
    ] {
        let names: Vec<_> = (0..n).map(|i| format!("a_long_start_{i}")).collect();
        let sum = [3, 0, n - 1].map(|i| names[i].as_str()).join(" + ");
        let text = format!(
            "function f(x) {{ var {}; class C extends x {{ constructor() {{ const k = () => \
             super() + {sum} + x; k() }} m() {{ return () => super.m({sum}) }} }} \
             return () => {sum} + (() => {sum} + x)() }}",
            names.join(", "),
        );
        crate::file::tests::all_alone(&text);
        let runs: Vec<_> = (0..text.len() as u32).collect();
        let units = compile_what_runs_in_a_file(&text, &runs);
        assert!(units.len() > 6, "{}", units.len());
        for u in &units[2..] {
            let slots = u.unit.places.iter().map(|(_, places)| places.len());
            let most = slots.max().expect("scopes around");
            assert!(most <= 5, "{n}: {most}");
        }
    }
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
            // Function 0 makes the closure, so it is no stub.
            match id {
                0 => code.return_(),
                _ => code.throw(),
            };
            unit.set_function(FunctionId(id), code.finish().expect("code"));
        }
        let unit = unit.finish().expect("a unit");
        let request = FunctionRequest {
            unit: &unit,
            function: FunctionId(1),
            context: &EvalContext::default(),
            names: &SlotNames::default(),
        };
        work(&request).err()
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
            names: &SlotNames::default(),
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

/// A first call leaves its buffers to the next job of its thread.
#[test]
fn a_first_call_gives_its_buffers_back() {
    let job = || {
        let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
        crate::run_small_jobs_here(bounds.low);
        let context = EvalContext::default();
        let options = CompileOptions::default();
        let text = "function f(a) { return a + b; }";
        let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect("a unit");
        let stop = || buffers::with(|_, _| std::panic::resume_unwind(Box::new("a test")));
        assert!(std::panic::catch_unwind(stop).is_err());
        assert_eq!(buffers::kept_bytes(), None);
        let request = FunctionRequest {
            unit: &lazy.unit,
            function: FunctionId(1),
            context: &context,
            names: &SlotNames::default(),
        };
        assert!(compile_one(&request).is_some());
        let (arena, analysis) = buffers::kept_bytes().expect("buffers");
        assert!(arena > 0 && analysis > 0, "{arena} {analysis}");
    };
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread
        .spawn(job)
        .expect("a thread")
        .join()
        .expect("no panic");
}

/// The lists of a first call stay for the next one of the thread, up to the limit, and do not change
/// its unit.
#[test]
fn a_first_call_keeps_small_lists() {
    let job = || {
        let context = EvalContext::default();
        let options = CompileOptions::default();
        // `f` uses `n` variables of the code around it.
        let text = |n: usize| {
            let names: Vec<String> = (0..n).map(|i| format!("name_{i}")).collect();
            let names = names.join(",");
            format!("let {names}; function f(a) {{ return [a,{names}]; }}")
        };
        let run = |text: &str| {
            let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect("a unit");
            let request = FunctionRequest {
                unit: &lazy.unit,
                function: FunctionId(1),
                context: &context,
                names: &SlotNames::default(),
            };
            compile_one(&request).expect("a fragment")
        };
        let kept = || {
            let kept = KEPT.take();
            let bytes = kept.as_ref().map(|k| k.bytes());
            KEPT.set(kept);
            bytes
        };
        let small = run(&text(3));
        assert!(kept().is_some_and(|bytes| (1..=KEPT_BYTES).contains(&bytes)));
        run(&text(5_000));
        // A debug build compiles each function twice, and the second time with new lists.
        assert!(kept().is_none_or(|bytes| bytes <= KEPT_BYTES));
        for _ in 0..3 {
            assert!(run(&text(3)) == small);
            assert!(kept().is_some_and(|bytes| (1..=KEPT_BYTES).contains(&bytes)));
        }
    };
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    let done = thread.spawn(job).expect("a thread").join();
    done.expect("no panic");
}

/// A first call knows only the names of its own function: the unit has a blank name for every other
/// slot around it, also when the call before on this thread used that slot. The two names have one
/// `Used::bit`.
#[test]
fn a_first_call_forgets_the_names_of_the_one_before() {
    let text = "let one = 1, old = 2; function f() { return one; } function g() { return old; }";
    let context = EvalContext::default();
    let options = CompileOptions::default();
    let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect("a unit");
    let run = |function: u32| {
        let request = FunctionRequest {
            unit: &lazy.unit,
            function: FunctionId(function),
            context: &context,
            names: &SlotNames::default(),
        };
        compile_one(&request).expect("a fragment")
    };
    let alone = |function: u32| {
        std::thread::scope(|threads| threads.spawn(|| run(function)).join()).expect("no panic")
    };
    let new = [alone(1), alone(2)];
    let names = |one: &FragmentUnit| {
        let slots = one.unit.scopes.iter().flat_map(|s| &s.slots);
        slots
            .map(|s| one.unit.string(s.name).quoted())
            .collect::<Vec<_>>()
    };
    let blank = "\"\"";
    assert!(names(&new[0]).iter().all(|n| n == "\"one\"" || n == blank));
    assert!(names(&new[1]).iter().all(|n| n == "\"old\"" || n == blank));
    for function in [1, 2, 1, 1, 2] {
        assert!(run(function) == new[function as usize - 1], "{function}");
    }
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
    // The two hidden functions of a class and the constructor compile with the class.
    let class = "class C { #x = 1; m() { return this.#x; } n() { return () => C; } } eval('');";
    let private = Refused::Text(Reason::PrivateName);
    let alone = refused(class, &[(private, 1)]);
    assert_eq!(alone, 2, "n and its arrow function");
    // `super()` in an arrow function calls the initializer of the fields.
    let fields = "class C {} class D extends C { y = 1; constructor() { (() => super())(); } } \
                  eval('');";
    refused(fields, &[(Refused::NotAlone, 1)]);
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
            names: &SlotNames::default(),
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

/// `recognize/kept.rs` N3: the unit of each function with the facts of the eval, and without them.
/// Each form of a function is in the text, also in a parameter list, and in one that is called at
/// once.
#[test]
fn the_same_unit_with_and_without_kept_facts() {
    let text = "var v = 1, C = class { a() { return v; } };
        function f(a, b = function(x) { return [a, x, v]; }, c = () => b) {
            let d = 1;
            (function(e) { let g = () => [this, d, e]; !function h() { return h; }(); })(a);
            return { m(p) { return () => super.m(p, d); }, get x() { return a; },
                     set ['y' + a](z) { d = z; }, *n() { yield arguments; } };
        }
        class D extends C { constructor(q) { super(); this.r = () => super.a(q); }
                            static s() { return new.target; } }
        class E extends D { }
        x => y => x + y + v;
        'use strict; no directive';
        (function() { 'use strict'; return function(i) { return typeof undeclared + i; }; })();";
    let all: Vec<u32> = (0..text.len() as u32).collect();
    let (units, requests) = compile_what_runs(text, &all);
    assert!(requests.len() > 12, "{}", requests.len());
    let ask = |&(unit, function): &(usize, FunctionId)| {
        let FragmentUnit { unit, context } = &units[unit];
        let request = FunctionRequest {
            unit,
            function,
            context,
            names: &SlotNames::default(),
        };
        let place = Place::of(&request).expect("a stub");
        let kept = place.kept_facts(&request, Bodies::default()).is_some();
        (kept, compile_one_or_why(&request).expect("an answer"))
    };
    for (i, r) in requests.iter().enumerate() {
        assert_eq!(ask(r), (true, units[i + 1].clone()), "{i}");
    }
    crate::recognize::kept::forget();
    for (i, r) in requests.iter().enumerate() {
        assert_eq!(ask(r), (false, units[i + 1].clone()), "{i}");
    }
    all_alone(text);
}

/// The eval keeps no facts of a text with many names in deep functions (`Facts::whole`): each
/// first call scans the text of its function.
#[test]
fn deep_functions_with_no_kept_facts() {
    let names: Vec<_> = (0..1_500).map(|i| format!("n{i}")).collect();
    let open: String = (0..30)
        .map(|i| format!("function f{i}(a{i}) {{ "))
        .collect();
    let text = format!("{open} g(a3, {}); {}", names.join(","), "}".repeat(30));
    let context = EvalContext::default();
    let options = CompileOptions::default();
    let lazy = compile_eval_lazy(&text, &context, options, LazyMode::Force).expect("valid");
    assert!(crate::recognize::kept::find(&lazy.unit).is_none());
    assert_eq!(all_alone(&text).alone, 30);
}

/// `Context::placed`: the text of a method or a class can have an expression that belongs to the
/// function around it. Such a function takes the way with no kept facts, which refuses it.
#[test]
fn a_key_that_needs_its_place() {
    use crate::recognize::Reason;
    let refused = |text: &str| {
        let seen = check(text).unwrap_or_else(|| panic!("no lazy text: {text}"));
        assert_eq!(seen.wrong, None, "{text}");
        seen.refused.into_iter().collect::<Vec<_>>()
    };
    for (text, why) in [
        (
            "function* g() { return { get [yield]() { return 1; } }; }",
            Reason::Yield,
        ),
        (
            "function* g() { return { a: 1, [yield 1]() { return 1; } }; }",
            Reason::Yield,
        ),
        (
            "class A { m() { return { [super.x]() { return 1; } }; } }",
            Reason::Super,
        ),
        (
            "function f() { return { [new.target]() { return 1; } }; }",
            Reason::NewTarget,
        ),
        (
            "function f() { return { [(() => new.target)()]() { return 1; } }; }",
            Reason::NewTarget,
        ),
        (
            "function* g() { return class extends (yield) { constructor() { super(); } }; }",
            Reason::Yield,
        ),
        (
            "function f() { return class extends new.target { constructor() { super(); } }; }",
            Reason::NewTarget,
        ),
    ] {
        assert_eq!(refused(text), [(Refused::Text(why), 1)], "{text}");
    }
    // The class has the key, and so has its method.
    assert_eq!(
        refused("function f() { return class { constructor() {} [new.target]() {} }; }"),
        [(Refused::Text(Reason::NewTarget), 2)]
    );
    // An expression of the function itself, or one that is not in the text of the function.
    for text in [
        "function* g() { yield 1; return { m() { return 1; }, *[2]() { yield 3; } }; }",
        "function* g() { return class { *m() { yield 1; } constructor() { new.target; } }; }",
        "function* g() { return { n: yield, m() { return 1; } }; }",
        "class A { m() { super.x; return { n() { return super.y; } }; } }",
    ] {
        all_alone(text);
    }
}

/// `recognize/class.rs` C2 and C3: the functions that compile with the class around them, in the places
/// where only the text before their parameter list, or the function around their function, tells it. The
/// debug check of each compile (`Place::check`) finds a function that the rule missed, or took too many.
#[test]
fn functions_that_need_their_class() {
    for (text, alone) in [
        // The key of a method has a private name: directly, in an arrow function, in a function.
        (
            "class A { #a = 1; b() { return { [this.#a]() { return () => 1; } }; } }",
            1,
        ),
        (
            "class A { #a = 1; b() { return { get [(() => this.#a)()]() { return 1; }, \
             set [(function (c) { return c.#a; })(this)](d) { }, async *[this.#a]() { }, e() { } }; } }",
            1,
        ),
        (
            "class A { #a = 1; b() { return class { [this.#a]() { } static [this.#a]() { } c() { } }; } }",
            1,
        ),
        // A name of a class in the key is none of a class around it.
        (
            "function f() { return { [class { #a; static b(c) { return #a in c; } }.name]() { } }; }",
            2,
        ),
        // So is the heritage of a class, also of one with a default constructor.
        (
            "class A { #a; b() { return class extends this.#a { constructor() { super(); q(() => 1); } \
             c() { } }; } }",
            1,
        ),
        (
            "class A { #a; b() { return class extends (() => this.#a)() { c() { } }; } }",
            1,
        ),
        // An arrow function in the parameters of a function in a constructor is not one of the
        // constructor.
        (
            "class A { a = 1; constructor() { const b = function (c = () => { return () => 2; }) { \
             return c; }; q(b); } }",
            3,
        ),
        (
            "class A extends B { a = 1; constructor(b = () => super()) { b(); q({ [(() => this)()](c = \
             () => 1) { return c; } }); q(class { d = () => 1; constructor(e = () => 2) { } }); } }",
            3,
        ),
        (
            "class A extends B { a = 1; constructor() { super(); q(class C extends B { \
             constructor(d = () => super()) { d(); } }); } }",
            2,
        ),
    ] {
        // With no function that can wait, the text has no skeleton unit.
        let seen = all_alone(&format!("function wait() {{ }} {text}"));
        assert_eq!(seen.alone, 1 + alone, "{text}");
    }
}

/// F6: each error of a script that `oxc_semantic` has and the parser has not, in a function body.
/// The eval reports it, so no function with one compiles alone, and the recognizer refuses it, so
/// the scan of a function alone finds it too. (The other errors of `oxc_semantic` are of modules
/// and of TypeScript.)
#[test]
fn every_semantic_error_is_an_error_of_the_eval() {
    let mut wrong = Vec::new();
    for (message, body) in [
        ("has already been declared", "let a; let a;"),
        (
            "has already been declared",
            "'use strict'; function g(a, a) {}",
        ),
        ("has already been declared", "(a, a) => 1"),
        ("", "({ __proto__: 1, __proto__: 2 })"),
        ("", "class C { static get #a() {} set #a(v) {} }"),
        ("", "'use strict'; var package;"),
        ("", "'use strict'; eval = 1;"),
        ("", "'use strict'; arguments++;"),
        ("", "let let = 1;"),
        ("'arguments' is not allowed", "class C { a = arguments; }"),
        ("not allowed outside class bodies", "this.#a"),
        ("", "class C { m() { this.#b; } }"),
        ("'0'-prefixed octal", "'use strict'; 010"),
        ("'0'-prefixed octal", "'use strict'; '\\01'"),
        ("leading zeros", "'use strict'; 09"),
        ("Invalid escape sequence", "'use strict'; '\\8'"),
        ("", "function g(a = 1) { 'use strict'; }"),
        (
            "Invalid function declaration",
            "'use strict'; if (a) function g() {}",
        ),
        ("Invalid function declaration", "while (a) function g() {}"),
        ("'with' statements", "'use strict'; with (a) {}"),
        (
            "cross function boundary",
            "a: { (function() { break a; }); }",
        ),
        ("", "break b;"),
        ("can only jump to a label", "a: { while (b) continue a; }"),
        ("Illegal break", "break;"),
        ("Illegal continue", "continue;"),
        ("has already been declared", "a: a: ;"),
        (
            "may not have an initializer",
            "'use strict'; for (var a = 1 in b);",
        ),
        ("may not have an initializer", "for (var [a] = 1 in b);"),
        ("class name is required", "class {}"),
        (
            "Multiple constructor",
            "class C { constructor() {} constructor() {} }",
        ),
        ("", "class C { constructor() { super(); } }"),
        ("", "super();"),
        ("'super' can only be", "super.a"),
        ("Delete of an unqualified", "'use strict'; delete a;"),
        (
            "cannot be a private",
            "class C { #a; m() { delete this.#a; } }",
        ),
        (
            "not allowed in formal parameter",
            "function* g(a = yield) {}",
        ),
        (
            "not allowed in formal parameter",
            "async function g(a = await 1) {}",
        ),
    ] {
        let text = format!("function f() {{ {body}\n}}");
        let allocator = Allocator::default();
        let parsed = oxc_parser::Parser::new(&allocator, &text, SourceType::script()).parse();
        let errors = oxc_semantic::SemanticBuilder::new_compiler()
            .build(&parsed.program)
            .diagnostics;
        let refused = crate::l1::run(crate::l1::WORKER, {
            let text = text.clone();
            move || crate::recognize::recognize(&text, Code::Script).is_err()
        });
        let options = CompileOptions::default();
        let eval = compile_eval_lazy(&text, &EvalContext::default(), options, LazyMode::Force);
        for (holds, what) in [
            (!parsed.diagnostics.has_errors(), "the parser has an error"),
            (
                errors.errors().any(|e| e.message.contains(message)),
                "no such error of oxc_semantic",
            ),
            (refused.expect("a worker"), "the recognizer takes it"),
            (eval.is_err(), "the eval takes it"),
        ] {
            if !holds {
                wrong.push(format!("{what}: {body}"));
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// Four texts of a random test that stopped a debug check, each one with another cause.
#[test]
fn texts_that_stopped_a_debug_check() {
    // The scan for names that hold an object (`key_once.rs`) looked into the body of a function in
    // a target. The skeleton has blanks there.
    all_alone(
        "'use strict'\nfunction t(){}for(;b=NaN;)for(function(){class NaN{r(){}}}.x of t)var NaN",
    );
    // `eval` before the `)` of the wrapper is no direct eval.
    all_alone("function _(){function _(){}}b?N=>(b)%eval:c");
    all_alone("function _(){function _(){}}b?N=>eval:c");
    // The scan for arrow functions guesses that a `/` after `of` starts a regex. It began at the
    // `(` of the wrapper, so it met the `/`; in the text it begins after it.
    all_alone("for(;;)try{class a{c(){class b extends(of/=()=>(_)){b(){}}}a(){}}}catch(a){}");
    // A request for a stub that no closure has: its parent is a stub too.
    let text = "function _(){function _(){a}}const a=a;function t(){}()=>{return function a(){a}}";
    all_alone(text);
    let context = EvalContext::default();
    let options = CompileOptions::default();
    let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect(text);
    let answers = (1..lazy.unit.functions.len()).map(|i| {
        let request = FunctionRequest {
            unit: &lazy.unit,
            function: FunctionId(i as u32),
            context: &context,
            names: &SlotNames::default(),
        };
        compile_one_or_why(&request).map(drop)
    });
    let refused = Err(Refused::Unit);
    assert_eq!(
        answers.collect::<Vec<_>>(),
        [Ok(()), Ok(()), Ok(()), refused]
    );
}

/// N1: the facts are of one source object, and each request must name one of its functions.
#[test]
fn kept_facts_fit_their_source_and_the_range() {
    let context = EvalContext::default();
    let lazy = |text: &str| {
        let options = CompileOptions::default();
        let lazy = compile_eval_lazy(text, &context, options, LazyMode::Force).expect(text);
        lazy.unit
    };
    let kept = |unit: &CompiledUnit| {
        let request = FunctionRequest {
            unit,
            function: FunctionId(1),
            context: &context,
            names: &SlotNames::default(),
        };
        let place = Place::of(&request).expect("a stub");
        place.kept_facts(&request, Bodies::default()).is_some()
    };
    let unit = lazy("function f(a) { return a; }");
    assert!(kept(&unit));
    // Another text of the same length is another source, and so is a copy of the text.
    assert!(kept(&lazy("function f(a) { return b; }")));
    let mut other = CompiledUnit::clone(&unit);
    other.source = Some(String::from(&**unit.source.as_ref().expect("a source")).into());
    assert!(!kept(&other));
    assert!(kept(&unit));
    // A range that is no function of the text.
    for (start, end) in [(1, 27), (0, 26), (14, 27)] {
        let mut other = CompiledUnit::clone(&unit);
        let f = &mut other.functions[1];
        (f.source_start, f.source_end) = (start, end);
        assert!(!kept(&other), "{start}..{end}");
    }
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
        let facts = crate::recognize::kept::newest_bytes();
        let bytes = text.len();
        println!("ONE {name}: {bytes} bytes, facts of {facts} bytes, {seen:?}");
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
    check_corpus_as(files, "ONE corpus", check);
}

/// [`check_corpus`] with another check of one text; `what` starts each line.
pub(crate) fn check_corpus_as(
    files: &[PathBuf],
    what: &str,
    check: impl Fn(&str) -> Option<Seen> + Sync + std::panic::RefUnwindSafe,
) {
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
        "{what}: {} files, {lazy} lazy texts, {} functions, {} with the code around, {} alone, \
         {} different",
        files.len(),
        sum.functions,
        sum.eager,
        sum.alone,
        bad.len()
    );
    for (why, n) in &sum.refused {
        println!("{what}: no answer {n} {why:?}");
    }
    for b in bad.iter().take(60) {
        println!("{what}: BAD {b}");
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
    let unit = lazy.unit;
    compile_from(FragmentUnit { unit, context }, runs)
}

/// The same for the script `text`, and with no function that compiles with the one around it for its
/// size.
fn compile_what_runs_in_a_file(text: &str, runs: &[u32]) -> Vec<FragmentUnit> {
    super::SMALL_NOW.set(0);
    let kind = crate::FileKind::Script;
    let unit = crate::compile_file_lazy(text, kind, LazyMode::Force).expect("a lazy text");
    let context = EvalContext::default();
    let units = compile_from(FragmentUnit { unit, context }, runs).0;
    super::SMALL_NOW.set(super::SMALL);
    units
}

fn compile_from(
    first: FragmentUnit,
    runs: &[u32],
) -> (Vec<FragmentUnit>, Vec<(usize, FunctionId)>) {
    let mut units = vec![first];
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
                    names: &SlotNames::default(),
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
        let names: Vec<SlotNames> = units.iter().map(|_| SlotNames::default()).collect();
        let request = |&(unit, function): &(usize, FunctionId)| FunctionRequest {
            unit: &units[unit].unit,
            function,
            context: &units[unit].context,
            names: &names[unit],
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
                std::hint::black_box(work(&request(r)).expect("an answer"));
            }
            start.elapsed().as_secs_f64()
        });
        // All of them in one job: no hop between the threads.
        let worker = median(&mut || {
            let works = requests.iter().map(|r| work(&request(r)));
            let works: Vec<_> = works.map(|w| w.expect("an answer")).collect();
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
