//! Tests of the recognizer. The rule of all of them: a text that it accepts is accepted by the
//! full path, with the same facts (`oracle.rs`).
//!
//! ```text
//! tables        one row per rule: accepted (with its free names), or refused for this reason
//! corpus        every test262 and benchmark file, as it is and in 5 wrappers    (ignored)
//! mutations     accepted corpus texts with 1 to 3 changed tokens                (ignored)
//! speed         MB/s on the JetStream code-load texts                           (ignored)
//! ```
//!
//! ```text
//! cargo test -p ep9_frontend --release --locked --lib recognize:: -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::lex::{Lexer, T};
use super::*;
use crate::bytecodegen::{CompileOptions, LazyMode};

fn on_worker<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> R {
    crate::l1::run(crate::l1::WORKER, job).expect("a worker")
}

enum Verdict {
    Refused(NotSure),
    /// With this many skipped bodies, and the skipped bytes.
    Accepted(usize, usize),
    Wrong(String),
}

/// Recognizer against the full path.
fn compare(text: &str) -> Verdict {
    compare_as(text, Code::Script)
}

/// [`compare`] for a script or a module.
fn compare_as(text: &str, code: Code) -> Verdict {
    let text = text.to_owned();
    on_worker(move || {
        if code == Code::Script
            && let Err(wrong) = with_a_helper(&text)
        {
            return Verdict::Wrong(wrong);
        }
        let r = match recognize_file(&text, code, LazyMode::Force) {
            Ok(r) => r,
            Err(refused) => return Verdict::Refused(refused),
        };
        // The same with only the lists that the unit of the text needs.
        let arrows = ArrowScan::default();
        let limits = Limits::whole(0);
        let needed = scan_with::<true>(
            &text,
            code,
            Literals::Unknown,
            None,
            false,
            limits,
            (arrows, None),
        );
        let needed = needed.expect("as before").program(0);
        let module = code != Code::Script;
        let estimate = crate::prescan::estimate(text.as_bytes(), module).depth;
        if estimate > r.facts.units {
            return Verdict::Wrong(format!("{estimate} units, bound {}", r.facts.units));
        }
        let check = |parsed: crate::bytecodegen::Parsed<'_>, sa: &crate::ScopeAnalysis| {
            oracle::check(&text, &r, parsed.program, sa)?;
            oracle::check(&text, &needed, parsed.program, sa)
        };
        match match code {
            Code::Script => crate::eval::analyzed(&text, check),
            Code::Module | Code::InModule => {
                crate::file::checked(&text, crate::eval::TextOf::Module, check)
            }
        } {
            Err(e) => Verdict::Wrong(format!("the full path fails: {e:?}")),
            Ok(Err(difference)) => Verdict::Wrong(difference),
            Ok(Ok(())) if !a_short_skeleton_parses_the_same(&text, &r, module) => {
                Verdict::Wrong("the short skeleton has another program".into())
            }
            Ok(Ok(())) => Verdict::Accepted(
                r.functions.len(),
                r.functions
                    .iter()
                    .map(|f| (f.body_close - f.keep_to) as usize)
                    .sum(),
            ),
        }
    })
}

/// S4 of `skeleton.rs`: the program of the short skeleton is that of the skeleton, with all its
/// offsets. Here each body with 2 bytes or more is cut out, not only the long ones.
fn a_short_skeleton_parses_the_same(text: &str, r: &Recognized, module: bool) -> bool {
    let parse = |skeleton: &str, cuts: &skeleton::Cuts| {
        let arena = crate::buffers::arena(skeleton.len());
        let source_type = if module {
            oxc_span::SourceType::mjs()
        } else {
            oxc_span::SourceType::script()
        };
        let parsed =
            crate::regex_check::parse_with(&arena, skeleton, source_type, Literals::Checked);
        let mut parsed = parsed.ok()?;
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return None;
        }
        cuts.restore(&mut parsed.program, text);
        // The blanks are comments, and nobody reads the comments of a skeleton.
        parsed.program.comments.clear();
        parsed.program.source_text = "";
        Some(format!("{:?}", parsed.program))
    };
    let whole = skeleton::with(text, r, |s| parse(s, &skeleton::Cuts::default()));
    let (short, cuts) = skeleton::short(text, r, 2);
    whole == parse(&short, &cuts)
}

/// The pass over `text` with a helper that is ready (`ahead.rs`), for blocks of some sizes and for each
/// guess of the strictness: the same answer as with none. Gives the most functions that it took.
fn with_a_helper(text: &str) -> Result<usize, String> {
    let alone = recognize(text, Code::Script);
    let shared: SourceText = text.into();
    let mut most = 0;
    for (size, strict) in [(40, false), (40, true), (300, false), (4_000, false)] {
        ahead::TAKEN.set(0);
        let helper = Ahead::ready(&shared, size, strict);
        let with = whole_text::<false>(text, Code::Script, u32::MAX, 0, Some(helper));
        let same = match (&alone, &with) {
            (Ok(a), Ok(b)) => a.facts.same(&b.facts, text) && a.eager == b.eager,
            (Err(_), Err(_)) => true,
            _ => false,
        };
        if !same {
            return Err(format!(
                "another answer with blocks of {size}, strict {strict}"
            ));
        }
        most = most.max(ahead::TAKEN.get());
    }
    Ok(most)
}

/// `ahead.rs`: which functions the pass takes from its helper (A2), and what is no function.
#[test]
fn a_helper_reads_functions_from_the_end() {
    #[track_caller]
    fn takes(text: &str, functions: usize) {
        let pad = " ".repeat(40);
        let text = format!("{pad}{text}");
        let taken = on_worker(move || with_a_helper(&text));
        assert_eq!(taken, Ok(functions));
    }
    takes("a = function(){}; b = function(x, y){ return z + x }", 2);
    // A name: that of an expression is its own, that of a declaration is not.
    takes(
        "a = function f(){ return f + g }; function h(){ return h }",
        2,
    );
    // One in another: the outer one alone, or those in it if it is too long.
    takes("a = function(){ return function(){ return q } }", 1);
    let long = format!(
        "function(){{ {} }}",
        "b = function(p){ return p + q }; ".repeat(600)
    );
    takes(&format!("a = {long}"), 600);
    // The names of the parameters, of the body and of the code around.
    takes(
        "function f(a, {b, c: [d]}, ...e){ var g; let h; return a+b+c+d+e+g+h+i } var i;",
        1,
    );
    takes(
        "a = function(x = function(){ return y }){ return x + arguments }",
        1,
    );
    takes(
        "a = function(){ return arguments[0] + (() => arguments) + this }",
        1,
    );
    takes("a = function(){ return [eval, v] }; b = eval", 1);
    // Classes, arrow functions, labels and regex literals in it.
    takes(
        "a = function(){ class C extends D { constructor(){ super() } m(){ return n } } }",
        1,
    );
    takes("a = function(){ return x => y => x + y + z }", 1);
    takes("a = function(){ b: for(;;) { continue b } }", 1);
    takes("a = function(){ return /[(]function(){/.test(b) }", 1);
    // Not the same with a helper: a call at once, a generator, a method, a class around it, strict code.
    takes("(function(){ a = 1 })(); !function(){ b = 2 }()", 0);
    takes(
        "a = function*(){ yield b }; c = async function(){ await d }",
        0,
    );
    takes("a = { b(){ return c }, get d(){ return e } }", 0);
    takes("class A { b(){ return function(){ return c } } }", 0);
    takes("class A { #x; b(){ return function(){ return c.#x } } }", 0);
    takes(
        "a = function(){ return 1 }; function f(){ 'use strict'; b = function(){ return c } }",
        2,
    );
    // A call has functions as arguments.
    takes(
        "a(function(){ return b }); c[0](function(){ return d }, function(){ return e })",
        3,
    );
    // No function: the word in a string, a comment, a template, a regex literal and a longer word.
    takes(
        "a = 'function(){ b }'; /* function(){ c } */ d = `function(){ e }`",
        0,
    );
    takes(
        "a = /function(){}/; b.function(1); functions(2); afunction(3)",
        0,
    );
    takes(
        "a = 'x = function(){ '; b = function(){ return 'function(){' }",
        1,
    );
    // The word in a comment between the name and the `(`.
    takes("a = function // function\n(){ return b }", 0);
    takes("a = function b // function c\n(){ return b + c }", 0);
    takes("a = function b(/* function c */){ return b + c }", 1);
    // The last function literal in `f` has a hint, and the argument behind it has none.
    takes(
        "({ m(){ function f(){ return !function(){} } } }).m(function(){ return 1 })",
        2,
    );
    // The literal before `f` has a hint, and the argument behind it has none.
    takes(
        "[() => { !function(){ return 1 }; function f(){ return 2 } }].map(function(){ return 3 })",
        2,
    );
    // An error is one with a helper too.
    takes("a = function(){ return 1 }; b = function(){ return ) }", 1);
    takes("a = function(){ let b; let b }", 0);
}

/// The helper starts at a word in a string. There a `!` stands before the last function, and in the text
/// that is a part of a string too. So it has no hint when the helper comes to the function around it.
#[test]
fn a_helper_forgets_the_hint_of_what_is_no_function() {
    let text =
        "s = 'function(){ x = '; a = function b(){ c = [ ' + ! //',\n function(){ return 1 } ] };";
    let text = format!("{}{text}", " ".repeat(400));
    assert_eq!(on_worker(move || with_a_helper(&text)), Ok(1));
}

/// Without a helper the scan for arrow functions reads this text from its first `(` on. It takes the `/` after
/// the `if (x)` for a division, so there is a string from the `'` to the end of the line, and no `=>` after `(b)`.
const WRONG_GUESS: &str = "(a, function(x){ if (x) /'/.test(x); return (b) => b })";

/// A2 of `ahead.rs`: a helper has guesses of its own. So the pass can take a text that it refuses alone, and
/// refuse one that it takes alone. It never takes one that is not valid.
#[test]
fn a_helper_has_guesses_of_its_own() {
    // Alone, the wrong guess in the function ends in the string of the arrow function behind it.
    let other = "a = function(){ (c, function(x){ if (x) /'/.test(x) }) }; \
                 (a, z => { if (y) /'/.test(y); return (b) => b })";
    for (text, alone) in [(WRONG_GUESS, false), (other, true)] {
        let text: SourceText = format!("{}{text}", " ".repeat(40)).into();
        assert!(full_path_accepts(&text));
        on_worker(move || {
            assert_eq!(recognize(&text, Code::Script).is_ok(), alone);
            let helper = Ahead::ready(&text, 40, false);
            let with = whole_text::<false>(&text, Code::Script, u32::MAX, 0, Some(helper));
            assert_eq!(with.is_ok(), !alone);
        });
    }
}

/// An eval and a first call with the notes of a pass that takes the text only with its helper: the checks of
/// debug builds know that the pass over the text, or over the function, can refuse it alone.
#[test]
fn a_first_call_after_a_pass_that_needs_its_helper() {
    let names = names::of_one_slot(1 << 10, 80);
    let functions = names
        .chunks(8)
        .map(|n| format!("a = function(){{ var {}; }}; ", n.join(", ")));
    let run = |body: String, why| {
        let text: SourceText =
            format!("{}function g(){{ {body} }}", "a = 1; ".repeat(6_000)).into();
        let alone = recognize(&text, Code::Script).map(|_| ());
        assert_eq!(alone.unwrap_err().why, why);
        let (context, options) = (
            ep9_bytecode::EvalContext::default(),
            CompileOptions::default(),
        );
        let start = Instant::now();
        // The helper is too late now and then.
        let unit = loop {
            assert!(start.elapsed().as_secs() < 60, "no function of the helper");
            // The worker waits now. It is the first time, or it has dropped the parse state of the last round.
            crate::l1::run(crate::l1::WORKER, || ()).expect("a worker");
            let made = ep9_bytecode::with_shared_text(&text, || {
                crate::compile_eval_lazy(&text, &context, options, LazyMode::Force)
            });
            let unit = made.expect("valid").unit;
            if kept::find(&unit).is_some() {
                break unit;
            }
            // With the parse state of the full path the worker takes no helper.
            crate::release_kept();
        };
        let one = crate::compile_one(&ep9_bytecode::FunctionRequest {
            unit: &unit,
            function: ep9_bytecode::FunctionId(1),
            context: &context,
            names: &ep9_bytecode::SlotNames::default(),
        });
        assert!(one.is_some());
    };
    let job = move || {
        let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
        crate::run_small_jobs_here(bounds.low);
        crate::worker::CROWDED.set(true);
        run(functions.collect(), Reason::HashProbe);
        run(WRONG_GUESS.into(), Reason::Syntax);
    };
    std::thread::scope(|threads| {
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let thread = thread.spawn_scoped(threads, job).expect("a thread");
        thread.join().expect("no panic");
    });
}

/// A2 of `ahead.rs`: a refusal that a helper can take away. The names of the functions that the pass
/// takes are not in its table, and each block has a table of its own.
#[test]
fn a_helper_has_a_name_table_of_its_own() {
    let names = names::of_one_slot(1 << 10, 80);
    let functions = names.chunks(8).map(|names| {
        let pad = " ".repeat(150);
        format!("a = function(){{ var {}; }};{pad}", names.join(", "))
    });
    let text: SourceText = functions.collect::<String>().into();
    on_worker(move || {
        let alone = recognize(&text, Code::Script).map(|_| ());
        assert_eq!(alone.unwrap_err().why, Reason::HashProbe);
        ahead::TAKEN.set(0);
        let helper = Ahead::ready(&text, 300, false);
        let with = whole_text::<false>(&text, Code::Script, u32::MAX, 0, Some(helper));
        assert_eq!(with.expect("valid").functions.len(), 10);
        // The other two start in block 0.
        assert_eq!(ahead::TAKEN.get(), 8);
    });
}

/// The helper of a pass on the worker of the thread, at any speed: the facts are the same (a debug build
/// compares them), and the worker takes its next job after it.
#[test]
fn a_helper_and_the_next_job_of_the_worker() {
    crate::worker::CROWDED.set(true);
    crate::l1::run(crate::l1::WORKER, || ()).expect("a worker");
    let mut text = "a = function(b){ return b + c + /[d]/.test(b) }; ".repeat(1_500);
    let _limit = crate::l1::LimitScope::small();
    for round in 0..20 {
        text.push_str(&format!("e{round} = function(){{ return a }}; "));
        let shared: SourceText = text.as_str().into();
        let facts = recognize_shared(&shared, Code::Script).expect("valid");
        assert_eq!(facts.functions.len(), 1_501 + round);
        assert_eq!(on_worker(move || round + 1), round + 1);
    }
    // The worker does read ahead, sooner or later.
    let (shared, start) = (SourceText::from(text.as_str()), std::time::Instant::now());
    while ahead::TAKEN.get() == 0 {
        assert!(start.elapsed().as_secs() < 60, "no function of the helper");
        recognize_shared(&shared, Code::Script).expect("valid");
    }
    // An error ends the pass before the helper.
    let bad: SourceText = format!("a b; {text}").into();
    assert!(recognize_shared(&bad, Code::Script).is_err());
    assert_eq!(on_worker(|| 7), 7);
}

/// A8 of `ahead.rs`: at the end of a pass nobody but the caller has a lent text, also when the pass ends at the
/// start of the text, and when there is no pass (as after a panic).
#[test]
fn a_lent_text_is_free_when_the_pass_ends() {
    struct Owner(String);
    impl ep9_bytecode::TextOwner for Owner {
        fn text(&self) -> &str {
            &self.0
        }
    }
    crate::worker::CROWDED.set(true);
    let _limit = crate::l1::LimitScope::small();
    let good = format!("a = function(b){{ {} }}; ", "b = c + 1; ".repeat(1_200)).repeat(6);
    let bad = format!("a b; {good}");
    for (text, valid) in [(good.clone(), Some(true)), (bad, Some(false)), (good, None)] {
        let owner = Arc::new(Owner(text));
        for round in 0..150 {
            crate::l1::run(crate::l1::WORKER, || ()).expect("a worker");
            let lent = SourceText::lent(owner.clone());
            let helper = Ahead::start(&lent);
            assert!(helper.is_some());
            let start = Instant::now();
            // The helper is at another place in each round.
            while start.elapsed() < Duration::from_micros(4 * round) {
                std::hint::spin_loop();
            }
            if let Some(valid) = valid {
                let pass = whole_text::<false>(&lent, Code::Script, u32::MAX, 0, helper);
                assert_eq!(pass.is_ok(), valid);
            } else {
                drop(helper);
            }
            drop(lent);
            assert_eq!(Arc::strong_count(&owner), 1, "round {round}, {valid:?}");
        }
    }
}

fn full_path_accepts(text: &str) -> bool {
    let text = text.to_owned();
    on_worker(move || crate::eval::analyzed(&text, |_, _| ()).is_ok())
}

/// The free names of each skipped body, `a b` for one body and `|` between bodies.
fn free_names(text: &str) -> String {
    let text = text.to_owned();
    on_worker(move || {
        let r = recognize(&text, Code::Script).expect("accepted");
        let lists = r.functions.iter().map(|f| {
            let mut names: Vec<_> = r.free(&text, f).collect();
            names.sort_unstable();
            names.join(" ")
        });
        lists.collect::<Vec<_>>().join("|")
    })
}

#[track_caller]
fn accepts(text: &str) {
    match compare(text) {
        Verdict::Accepted(..) => {}
        Verdict::Refused(r) => panic!("refused {r:?}: {text}"),
        Verdict::Wrong(w) => panic!("{w}: {text}"),
    }
}

#[track_caller]
fn refuses(text: &str, why: Reason) {
    match compare(text) {
        Verdict::Refused(r) => assert_eq!(r.why, why, "{text}"),
        Verdict::Accepted(..) => panic!("accepted: {text}"),
        Verdict::Wrong(w) => panic!("{w}: {text}"),
    }
}

/// Statements that are valid in a function body, sloppy and strict.
const GOOD: &[&str] = &[
    "class A { a }",
    "class A { a = 1 }",
    "class A { a; b = 1; static c; static d = 2 }",
    "class A { a\nb = 1\nc\nd() {} }",
    "class A { get; set; static; async }",
    "class A { get = 1; set = 2; static = 3; async = 4 }",
    "class A { async\nstatic\na() {} }",
    "class A { get\na() {} set\nb(c) {} }",
    "class A { static get; static set; static async; static static }",
    "class A { static get() {} static set() {} static async() {} static static() {} }",
    "class A { 'a' = 1; 2 = 3; [b + c] = d; if; [e] }",
    "class A { static 'constructor'() {} static prototypes = 1 }",
    "class A { a = this; b = () => this.a; c = function () { return this + arguments[0] } }",
    "class A extends B { a = super.a; b = () => super.b; c = new.target }",
    "class A extends B { a = 1; constructor(b = () => super()) { super(); } }",
    "class A extends B { a = 1; constructor() { const s = () => { super() }; s() } }",
    "class A extends B { a = 1 }",
    "class A { a = 1; constructor() { this.b = () => this } }",
    "class A { static { } }",
    "class A { static { var a = this; let b; { let b } for (;;) { break } l: { break l } } static { var a } }",
    "class A { static { this.a = function () { return arguments } } static b = () => { return 1 } }",
    "class A { static { class B { static { C } c = D } } }",
    "class A { static { try { a } catch { b } new.target; super.c } }",
    "class A { #a() {} }",
    "class A { #a; b() { return this.#a } }",
    "class A { #a = 1; static #b = 2; c = this.#a; static d = A.#b }",
    "class A { b() { return this.#a } #a }",
    "class A { get #a() {} set #a(b) {} static get #c() {} static set #c(d) {} }",
    "class A { #a() {} async #b() {} *#c() {} async *#d() {} static #e() {} }",
    "class A { #a; b() { this.#a = 1; this.#a++; [this.#a] = c; ({ d: this.#a } = e) } }",
    "class A { #a; b(c) { return #a in c && !(#a in this) } }",
    "class A { #a; b(c) { return #a in c == d, #a in c in d } }",
    "class A { #a; b(c) { return c?.#a, c?.d.#a, c.#a?.e, c.#a(), new c.#a() } }",
    "class A { #a; b() { return () => this.#a } }",
    "class A { #a; b() { return function () { return c.#a } } }",
    "class A { #a; b() { class C { #d; e() { return this.#a + this.#d } } return C } }",
    "class A { #a; b() { class C { #a; e() { return this.#a } } return () => 1 } }",
    "class A { #a; b() { return class C extends d.#a { } } }",
    "class A { #a; [b] = 1; static c = d.#a; static { d.#a } }",
    "class A { #a; b() { delete this.a; return `${this.#a}` } }",
    "class A { #a() {} constructor() { return () => { return () => 1 } } }",
    "class A { #get; #set; #static; #async; #if; #a$1 }",
    "function f() { var a; return class { b = a; c() { return a } } }",
    "function f() { return class { b = (function () { return () => 1 })(); c = d(() => 2) } }",
    "(function () { class A { a = () => { return () => 1 } } })()",
    "function f() { for (var a = 1; a; ) {} function a() {} }",
    "function f() { function a() {} for (var a = 1; a; ) {} { var a } var a }",
    "function f() { function a() { for (var a = 1; a; ) {} } } function g() { { var a } }",
    ";",
    "{}",
    "a; b\nc",
    "var a, b = 1, [c, , d = 2, ...e] = f, { g, h: i, [j]: k = 3, 'l': m, 4: n, ...o } = p;",
    "let a, b = 1; const c = 2, { d } = e;",
    "if (a) b; else if (c) d; else { e }",
    "if (a) ; else ;",
    "for (;;) break;",
    "for (var i = 0, n = 9; i < n; i++) continue;",
    "for (let i = 0; i < 9; i++) { let i; }",
    "for (var k in o) f(k); for (let k in o); for (const k in o);",
    "for (k in o); for (o.k in o); for (o[k] in o); for ([k] in o); for ({ k } in o);",
    "for (var x of y); for (let [x] of y); for (const { x = 1 } of y); for (x of y);",
    "for ({ x = 1 } of y); for ([x = 1, ...z] of y); for (o.x of y); for (var of of y);",
    "for (a = b, c; ;) break; for (a in b, c); for (a ? b : c; ;) break;",
    "while (a) { if (b) continue; break }",
    "do a; while (b) c",
    "do { } while (b); c",
    "l: for (;;) { m: for (;;) { continue l; break m; } }",
    "l: { break l }",
    "l: m: while (1) { continue l; continue m }",
    "l: ; l: ;",
    "switch (a) { case 1: case b: c; break; default: let d; }",
    "switch (a) { }",
    "try { a } catch { b }",
    "try { a } catch (e) { let f; e } finally { c }",
    "try { a } catch ({ e, f: [g] }) { } ",
    "try { a } finally { b }",
    "throw a",
    "debugger",
    "return",
    "return a, b",
    "return\na",
    "a = b = c; a += 1; a.b -= 1; a[b] *= 2; a /= 3; a %= 4; a <<= 1; a >>= 1; a >>>= 1",
    "a &= 1; a |= 1; a ^= 1; a **= 2; (a) = 1; (a.b) = 1; ((a)) += 1",
    "[a, b.c, d[0], ...e] = f; [, , ] = f; [[a] = 1, { b }] = c; [a = 1, ] = c",
    "({ a, b: c, d: e.f, 'g': h = 1, 5: i, [j]: k, ...l } = m)",
    "({ a = 1, b: { c = 2 } } = m); [{ a = 1 }] = m;",
    "a ? b : c ? d : e; a ? b = 1 : c = 2",
    "a || b && c | d ^ e & f == g != h === i !== j < k > l <= m >= n",
    "a instanceof b; a in b; a << 1 >> 2 >>> 3 + 4 - 5 * 6 / 7 % 8 ** 9 ** 10",
    "(-a) ** 2; a ** -b; (a, b); a++ ** 2; ++a ** 2",
    "!a; ~a; +a; -a; typeof a; void a; delete a.b; delete a[b]; delete a.b.c; delete (a.b)",
    "while (a-->0); a --> b; a /* */ --> b",
    "++a; --a.b; a++; a[b]--; ++(a); a\n++b",
    "a.b.c[d](e)(f, ...g, h, ).i; a.if.class.new.eval.arguments",
    "new A; new A(); new A.b.c(1, 2); new new A()(); new (a())(); new A().b; new A`x`",
    "new (class {}); new function () {}; new.target; new.target.name",
    "`a`; `a${b}c${d}`; `${`${a}`}`; a`b${c}`; `\\n\\x41\\u0041\\u{41}\\0`; `$`; `$$${a}$`; `a\nb`",
    "/a/; /a/g.test(b); a / b / c; (a) / b; [/[/]/]; a = /=/; /\\//.x; /(?<n>a)\\k<n>/u",
    "'a'; \"b\"; 'a\\'b'; 'a\\\nb'; '\\0'; '\\x41\\u0041\\u{1F600}\\q'; 'é'",
    "0; 1.5; .5; 5.; 1e3; 1E-3; 0x1F; 0b11; 0O17; 1..a; 1.5.a; 0.0",
    "[]; [,]; [a, , b]; [...a, b]; [...a, ]; ({}); ({ a }); ({ a, })",
    "({ a: 1, 'b': 2, 3: 4, [c]: 5, d() {}, get e() {}, set e(v) {}, *f() {}, ...g })",
    "({ get: 1, set: 2 }); ({ get, set }); ({ get() {}, set() {} }); ({ if: 1, class: 2 })",
    "({ get if() {}, set class(v) {}, get 'x'() {}, set 1(v) {}, get [y]() {}, *[z]() {} })",
    "({ async: 1, await: 2, static: 3, let: 4 }); ({ async() {} }); ({ __proto__: a, __proto__ })",
    "(function () {}); (function f(a, b = a, ...c) {}); (function* () { yield; yield a; yield* b })",
    "(function* g() { a = yield; [yield, yield a]; f(yield b, yield); (yield) ? yield : yield })",
    "(function ({ a, b }, [c, d] = e) {}); (function (a, ) {}); (function f() { f })",
    "a => b; (a) => b; (a, b) => { c }; () => {}; ({ a, b = 1 }, [c], ...d) => a; (a, ) => b",
    "a = b => c => d; f(a => b, (c) => d); (a => b)(c); a ? (b) : (c) => d; a ? b => c : d => e",
    "(a, b); (a)(b); (a) + b; ((a) => b); (a = (b, c) => d) => e; (/\\)/) + a; (a /* ) */) => b",
    "(a = '(', b = `)${(x) => y}`, c = /[)]/) => d; ((a, b) => { (c) => d; (e); })",
    "x => { }\n(y)",
    "var f = function () { return arguments.length + this.a }; () => arguments; eval; typeof eval",
    "(0, eval)('a'); a(eval); (a == eval); (eval).call(a); (eval.b)('c'); a ? (eval) : eval",
    "class A {} class B extends A { constructor() { super(); super.a; super.b() } }",
    "class A { a() {} static b() {} get c() {} set c(v) {} *d() {} static *e() {} [f]() {} ; }",
    "class A { static() {} get() {} set() {} async() {} static static() {} static get get() {} }",
    "class A { 'a'() {} 1() {} static get 'b'() {} if() {} get constructor2() {} }",
    "class A { static constructor() {} static get constructor() {} 'constructor'() {} }",
    "(class {}); (class A extends (b, c) { m() { return A } }); (class extends f() {})",
    "(class extends null { constructor() { () => super() } m() { return () => super.m } })",
    "({ m() { return super.m() } , get a() { return super[b] } })",
    "'use strict'; function f() { 'use strict'; }",
    "'a' + function (b, c) { return b }; 'd'",
    "function f() {} function* g() {} function f() {}",
    "{ let a; { let a } } { const a = 1 }",
    "/* a */ b // c",
    "of; get; set; target; as; from; of = 1; get(set)",
    "a = { b: function () { return { c: () => ({ d: [function () { return e }] }) } } }",
    // Optional chains.
    "a?.b; a?.[b]; a?.(b); a?.b.c[d](e)?.f; a.b?.c?.(); a()?.b; new a()?.b; a?.if; a?.5:1",
    "delete a?.b; delete a?.[b].c; (a?.b).c = 1; (a?.b)`x`; a?.b(function () { c }); eval?.('a')",
    "a?.[b ?? c]?.(...d, e, ); `${a?.b}`; f(a?.b, () => a?.c); this?.a; (function () {})?.a",
    // `??` and the logical assignments.
    "a ?? b; a ?? b ?? c; (a ?? b) || c; a || (b ?? c); (a && b) ?? c; a ?? b | c; a ?? b == c",
    "a ?? (b, c); a ? b ?? c : d; a = b ?? c; f(a ?? b); for (var i = a ?? b; ;) break; a ?? -b",
    "a ??= b; a.b ||= c; a[b] &&= c; a ??= b ||= c; (a) ??= 1; a ??= function () { b }",
    // Numbers.
    "1_000; 1_0.0_1; .1_2; 1e1_0; 0x1_F; 0b1_0; 0O1_7; 1n; 0n; 12_3n; 0xFn; 0b1n; 0o7n; 1n.a",
    "({ 1n: a, 1_0: b, 0x1n() {} })",
    // The word `async` as a name.
    "async; async = 1; async.a; async + 1; async\nfunction f() {}; f(async); [async]; a.async",
    "var async = 1, b; async(a); async (a, b).c; async[a]; ({ async, b }); ({ async }) => a",
    "async\n(a); async => a; (async) => a; (async, b) => a; async ? a : b; async`a`; async * a",
    "function async() {} (function async() {}); async(a, ...b); a ? async(b) : c; async?.a",
    // Async functions.
    "async function f() { await a; await (await b).c; return await d } f()",
    "(async function () { await a }); (async function f(a, b = 1) { await f })(); async () => a",
    "async () => { await a }; async a => await b; async (a, { b }) => { await a + b }; f(async a => b)",
    "async () => { for (var i of a) await i; for await (var j of b) c; for await (k of b); }",
    "async () => { for await (let j of b) c; for await (const { k } of b); for await ([k] of b); }",
    "async function* f() { yield await a; await (yield); yield* b; for await (const c of d) yield c }",
    "({ async a() { await b }, async *b() { yield await c }, async [c]() {}, async 'd'() {} })",
    "({ async get() {}, async set() {}, async async() {}, async if() {}, async 1() {}, async: 1 })",
    "class A { async a() { await b } static async b() {} async *c() {} static async *[d]() {} }",
    "class A { async() {} static async() {} async async() {} async get() {} async static() {} }",
    "async () => { -await a; !await a; await -a; (await a) ** 2; await a ? b : c; typeof await a }",
    "async () => { (function () { a }); (() => { a }); async () => { await a } }",
    "async (a) => { return async (b) => { await a(b) } }; (async () => {})().a; async () => {}\na",
    "for (async in b); for (async.a of b); for (async(); ;) break; for ((async) of b);",
    // The dynamic import.
    "import('a'); import(a).then(b => c); f(import('a')); import(a, b); import(a, ); import(a, b, )",
    "async () => { (await import('a')).b; const { c } = await import(d); }",
    // Escapes in a key.
    "({ 'a\\t': 1, '\\v': 2, __proto__: a, '\\x41': 3, 'a\\\nb': 4, '\\u{5f}': 5 })",
    "({ __proto__: a, '__proto_\\_x': b, '\\n__proto__': c, '__proto__\\0': d })",
];

/// Statements that the recognizer refuses in a sloppy function body.
const REFUSED: &[(&str, Reason)] = &[
    ("a b", Reason::Syntax),
    ("a +", Reason::Syntax),
    ("(a", Reason::Syntax),
    ("[a", Reason::Syntax),
    ("if a", Reason::Syntax),
    ("for (var a = 1 of b);", Reason::Syntax),
    ("for (var a = 1 in b);", Reason::Syntax),
    ("for (let a, b of c);", Reason::Syntax),
    ("for (a, b of c);", Reason::Syntax),
    ("for (var a of b, c);", Reason::Syntax),
    ("for (a = 1 of b);", Reason::Syntax),
    ("for (f() of b);", Reason::Syntax),
    ("for (async of b);", Reason::Async),
    ("for (async /* */ of b);", Reason::Async),
    ("for (let of b);", Reason::Syntax),
    ("try { }", Reason::Syntax),
    ("throw\na", Reason::Syntax),
    ("switch (a) { default: default: }", Reason::Syntax),
    ("switch (a) { b }", Reason::Syntax),
    ("const a;", Reason::Syntax),
    ("let [a];", Reason::Syntax),
    ("var { a };", Reason::Syntax),
    ("if (a) let b;", Reason::ReservedName),
    ("if (a) class B {}", Reason::Syntax),
    ("while (a) const b = 1;", Reason::Syntax),
    ("l: let a;", Reason::ReservedName),
    ("a => {} + 1", Reason::Syntax),
    ("a => {}()", Reason::Syntax),
    ("(a)\n=> b", Reason::Syntax),
    ("a || b => c", Reason::Syntax),
    ("(a, b) + () => c", Reason::Syntax),
    ("(a + b) => c", Reason::Syntax),
    ("(a.b) => c", Reason::Syntax),
    ("((a)) => c", Reason::Syntax),
    ("([a.b]) => c", Reason::Syntax),
    ("(...a, b) => c", Reason::Syntax),
    ("()", Reason::Syntax),
    ("(a, )", Reason::Syntax),
    ("(...a)", Reason::Syntax),
    ("new a.b => c", Reason::Syntax),
    ("var if = 1", Reason::Syntax),
    ("a.#b", Reason::PrivateName),
    ("function f( {}", Reason::Syntax),
    ("function () {}", Reason::Syntax),
    ("function f(...a, b) {}", Reason::Syntax),
    ("function f(...a = 1) {}", Reason::Syntax),
    ("class { }", Reason::Syntax),
    ("class A { get\na = 1 }", Reason::Syntax),
    ("class A { get a }", Reason::Syntax),
    ("class A { *a }", Reason::Syntax),
    ("class A { *a = 1 }", Reason::Syntax),
    ("class A { get\n*a() {} }", Reason::Syntax),
    ("class A { a b }", Reason::Syntax),
    ("class A { a = 1 b }", Reason::Syntax),
    ("class A { a = 1, b }", Reason::Syntax),
    ("class A { a = 1\n*b() {} }", Reason::Syntax),
    ("class A { constructor }", Reason::ClassElement),
    ("class A { constructor = 1 }", Reason::ClassElement),
    ("class A { static constructor }", Reason::ClassElement),
    ("class A { 'constructor' = 1 }", Reason::ClassElement),
    ("class A { static prototype = 1 }", Reason::ClassElement),
    ("class A { static 'prototype' }", Reason::ClassElement),
    ("class A { a = arguments }", Reason::EvalOrArguments),
    ("class A { a = () => arguments }", Reason::EvalOrArguments),
    ("class A { static { arguments } }", Reason::EvalOrArguments),
    (
        "class A { static { var arguments } }",
        Reason::EvalOrArguments,
    ),
    ("class A { a = super() }", Reason::Super),
    ("class A extends B { a = super() }", Reason::Super),
    ("class A extends B { static { super() } }", Reason::Super),
    ("class A { static { return } }", Reason::Jump),
    ("class A { static { await } }", Reason::Await),
    ("async () => { class A { a = await b } }", Reason::Await),
    ("function* f() { class A { a = yield } }", Reason::Yield),
    (
        "async () => { class A { static { await b } } }",
        Reason::Await,
    ),
    ("for (;;) { class A { static { break } } }", Reason::Jump),
    ("l: { class A { static { break l } } }", Reason::Jump),
    ("class A { static { let a; var a } }", Reason::Redeclare),
    ("class A { static { let a; let a } }", Reason::Redeclare),
    ("class A { static { }", Reason::Syntax),
    ("class A { static async { } }", Reason::Syntax),
    ("class A { #a() {} #a() {} }", Reason::PrivateName),
    ("class A { #a; #a }", Reason::PrivateName),
    ("class A { #a; get #a() {} }", Reason::PrivateName),
    ("class A { get #a() {} get #a() {} }", Reason::PrivateName),
    (
        "class A { static get #a() {} set #a(b) {} }",
        Reason::PrivateName,
    ),
    (
        "class A { get #a() {} set #a(b) {} #a }",
        Reason::PrivateName,
    ),
    ("class A { #constructor }", Reason::PrivateName),
    ("class A { a() { this.#b } }", Reason::PrivateName),
    ("class A { #a } a.#a", Reason::PrivateName),
    (
        "class A { #a; b() { class C extends d.#e { #e } } }",
        Reason::PrivateName,
    ),
    ("class A extends b.#a { #a }", Reason::PrivateName),
    (
        "class A { #a; b() { delete this.#a } }",
        Reason::PrivateName,
    ),
    (
        "class A { #a; b() { delete (this.#a) } }",
        Reason::PrivateName,
    ),
    (
        "class A { #a; b() { delete this?.#a } }",
        Reason::PrivateName,
    ),
    ("class A { #a; b() { super.#a } }", Reason::PrivateName),
    ("class A { #a; b() { #a } }", Reason::PrivateName),
    ("class A { #a; b() { #a + 1 } }", Reason::PrivateName),
    (
        "class A { #a; b() { 1 + #a in this } }",
        Reason::PrivateName,
    ),
    (
        "class A { #a; b() { c in #a in this } }",
        Reason::PrivateName,
    ),
    ("class A { #a; b() { (#a) in this } }", Reason::PrivateName),
    (
        "class A { #a; b() { for (#a in this); } }",
        Reason::PrivateName,
    ),
    ("class A { # a }", Reason::PrivateName),
    ("class A { #1 }", Reason::PrivateName),
    ("({ #a: 1 })", Reason::Syntax),
    ("({ #a() {} })", Reason::Syntax),
    ("class A { #a = { #b } }", Reason::Syntax),
    (
        "class A { constructor() {} constructor() {} }",
        Reason::ClassElement,
    ),
    (
        "class A { constructor() {} 'constructor'() {} }",
        Reason::ClassElement,
    ),
    ("class A { get constructor() {} }", Reason::ClassElement),
    ("class A { *constructor() {} }", Reason::ClassElement),
    ("class A { static prototype() {} }", Reason::ClassElement),
    (
        "class A { static get 'prototype'() {} }",
        Reason::ClassElement,
    ),
    ("class A { 'con\\x73tructor'() {} }", Reason::ClassElement),
    ("class A { constructor() { super() } }", Reason::Super),
    ("class A extends B { m() { super() } }", Reason::Super),
    (
        "class A extends B { constructor() { function f() { super() } } }",
        Reason::Super,
    ),
    ("super.a", Reason::Super),
    ("(function () { super.a })", Reason::Super),
    ("({ a: function () { super.b } })", Reason::Super),
    ("({ a() { super } })", Reason::Super),
    ("with (a) b", Reason::With),
    ("eval('a')", Reason::DirectEval),
    ("(eval)('a')", Reason::DirectEval),
    ("((eval))\n('a')", Reason::DirectEval),
    ("a = (eval)('a')", Reason::DirectEval),
    ("{ function f() {} function f() {} }", Reason::Redeclare),
    ("{ function f() {} var f }", Reason::Redeclare),
    ("{ let f; function f() {} }", Reason::Redeclare),
    (
        "try {} catch (f) { { function f() {} } }",
        Reason::SloppyBlockFunction,
    ),
    (
        "try {} catch ([f]) { if (a) { function f() {} } }",
        Reason::SloppyBlockFunction,
    ),
    ("try {} catch (f) { function f() {} }", Reason::Redeclare),
    ("if (a) function f() {}", Reason::SloppyBlockFunction),
    ("l: function f() {}", Reason::SloppyBlockFunction),
    ("await a", Reason::Await),
    ("yield", Reason::Yield),
    ("yield = 1", Reason::Yield),
    ("(function* () { function f() { yield } })", Reason::Yield),
    ("(function* (a = yield) {})", Reason::Yield),
    ("(function* () { (a = yield) => b })", Reason::Yield),
    ("var let = 1", Reason::ReservedName),
    ("static", Reason::ReservedName),
    ("public = 1", Reason::ReservedName),
    ("a = enum", Reason::ReservedName),
    ("({ let })", Reason::Syntax),
    ("({ if })", Reason::Syntax),
    ("({ 'a' })", Reason::Syntax),
    ("var eval", Reason::EvalOrArguments),
    ("function arguments() {}", Reason::EvalOrArguments),
    ("(function eval() {})", Reason::EvalOrArguments),
    ("eval => 1", Reason::EvalOrArguments),
    ("(arguments) => 1", Reason::EvalOrArguments),
    ("eval = 1", Reason::Target),
    ("arguments++", Reason::Target),
    ("[arguments] = a", Reason::Target),
    ("({ eval } = a)", Reason::Target),
    ("({ eval = 1 } = a)", Reason::CoverInit),
    ("a() = 1", Reason::Target),
    ("a + b = 1", Reason::Target),
    ("(a = 1) = 2", Reason::Target),
    ("({ a }) = 1", Reason::Target),
    ("([a]) = 1", Reason::Target),
    ("[(a = 1)] = 1", Reason::Target),
    ("[([a])] = 1", Reason::Target),
    ("[...a, ] = 1", Reason::Target),
    ("[...a, b] = 1", Reason::Target),
    ("[...a = 1] = 1", Reason::Target),
    ("({ ...{ a } } = 1)", Reason::Target),
    ("({ ...a, b } = 1)", Reason::Target),
    ("({ a() {} } = 1)", Reason::Target),
    ("({ a: 1 } = 1)", Reason::Target),
    ("[a] += 1", Reason::Target),
    ("1++", Reason::Target),
    ("++a++", Reason::Target),
    ("new.target = 1", Reason::Target),
    ("a => b = 1; (a => b) = 1", Reason::Target),
    ("({ a = 1 })", Reason::CoverInit),
    ("({ a = 1 }).b", Reason::CoverInit),
    ("[{ a = 1 }].b = c", Reason::CoverInit),
    ("f({ a = 1 })", Reason::CoverInit),
    ("[{ a = 1 }]", Reason::CoverInit),
    ("({ a = 1 }, b)", Reason::CoverInit),
    ("a = { b = 1 }", Reason::CoverInit),
    ("({ a: { b = 1 } })", Reason::CoverInit),
    ("({ a: { b = 1 }.c } = d)", Reason::CoverInit),
    ("({ a = 1 } + b)", Reason::CoverInit),
    ("({ __proto__: a, '__proto__': b })", Reason::DuplicateProto),
    (
        "({ '__pr\\x6fto__': a, __proto__: b })",
        Reason::DuplicateProto,
    ),
    ("delete a", Reason::DeleteName),
    ("delete ((a))", Reason::DeleteName),
    ("-a ** 2", Reason::UnaryPower),
    ("typeof a ** 2", Reason::UnaryPower),
    ("function f(a, a) { 'use strict' }", Reason::Parameters),
    ("'use strict'; 'a' + function (b, b) {}", Reason::Parameters),
    ("function f(a = 1) { 'use strict' }", Reason::Parameters),
    ("function f(a, [a]) {}", Reason::Parameters),
    ("function f(a, a = 1) {}", Reason::Parameters),
    ("(a, a) => 1", Reason::Parameters),
    ("({ m(a, a) {} })", Reason::Parameters),
    ("({ get a(b) {} })", Reason::Parameters),
    ("({ set a() {} })", Reason::Parameters),
    ("({ set a(b, c) {} })", Reason::Parameters),
    ("({ set a(...b) {} })", Reason::Parameters),
    ("let a; let a", Reason::Redeclare),
    ("let a; var a", Reason::Redeclare),
    ("var a; let a", Reason::Redeclare),
    ("let a; { var a }", Reason::Redeclare),
    ("{ var a; } const a = 1", Reason::Redeclare),
    ("{ let a; { var a } }", Reason::Redeclare),
    ("let a; function a() {}", Reason::Redeclare),
    ("function f(a) { let a }", Reason::Redeclare),
    ("(a) => { const a = 1 }", Reason::Redeclare),
    ("try { } catch (a) { let a }", Reason::Redeclare),
    ("try { } catch (a) { var a }", Reason::Redeclare),
    ("try { } catch ([a, a]) { }", Reason::Redeclare),
    ("for (let a of b) { var a }", Reason::Redeclare),
    (
        "switch (a) { case 1: let b; case 2: let b }",
        Reason::Redeclare,
    ),
    ("class A {} class A {}", Reason::Redeclare),
    ("l: l: ;", Reason::Label),
    ("l: { l: ; }", Reason::Label),
    ("break", Reason::Jump),
    ("continue", Reason::Jump),
    ("break l", Reason::Jump),
    ("l: { continue l }", Reason::Jump),
    ("switch (a) { case 1: continue }", Reason::Jump),
    ("for (;;) { (function f() { break }) }", Reason::Jump),
    ("while (1) { (function () { break }) }", Reason::Jump),
    ("while (1) { () => { break } }", Reason::Jump),
    ("l: for (;;) { () => { break l } }", Reason::Jump),
    ("/a", Reason::Lex),
    ("/a\n/", Reason::Lex),
    ("/(/", Reason::Regex),
    ("/a/gg", Reason::Regex),
    ("/a/x", Reason::Regex),
    ("/[b-a]/", Reason::Regex),
    ("'a", Reason::Lex),
    ("'a\nb'", Reason::Lex),
    ("'\\u{110000}'", Reason::Lex),
    ("'\\x4'", Reason::Lex),
    ("`a", Reason::Lex),
    ("`${a`", Reason::Lex),
    ("`\\x4`", Reason::TemplateEscape),
    ("a`\\u`", Reason::TemplateEscape),
    ("`\\01`", Reason::LegacyOctal),
    ("'\\01'", Reason::LegacyOctal),
    ("'\\8'", Reason::LegacyOctal),
    ("010", Reason::LegacyOctal),
    ("09", Reason::LegacyOctal),
    ("3in []", Reason::Lex),
    ("0x", Reason::Lex),
    ("1e", Reason::Lex),
    ("/* a", Reason::Lex),
    ("a <!-- b", Reason::HtmlComment),
    ("a\n--> b", Reason::HtmlComment),
    ("a /*\n*/ --> b", Reason::HtmlComment),
    ("var \\u0061", Reason::IdentifierEscape),
    ("var é", Reason::NonAscii),
    ("aé", Reason::NonAscii),
    ("a\u{2028}b", Reason::NonAscii),
    ("// a\u{2028}b", Reason::NonAscii),
    ("import.meta", Reason::ModuleSyntax),
    ("import a from 'b'", Reason::ModuleSyntax),
    ("import()", Reason::Syntax),
    ("import(...a)", Reason::Syntax),
    ("import(a, b, c)", Reason::Syntax),
    ("new import(a)", Reason::ModuleSyntax),
    ("import(a) = 1", Reason::Target),
    ("export var a", Reason::ModuleSyntax),
    ("@a", Reason::Lex),
    ("a?.b = 1", Reason::Target),
    ("a?.b.c = 1", Reason::Target),
    ("a?.b++", Reason::Target),
    ("a?.b += 1", Reason::Target),
    ("[a?.b] = 1", Reason::Target),
    ("for (a?.b of c);", Reason::Syntax),
    ("a?.b`c`", Reason::OptionalChain),
    ("a?.`c`", Reason::Syntax),
    ("new a?.b", Reason::OptionalChain),
    ("new a?.b()", Reason::OptionalChain),
    ("new new a()?.b", Reason::OptionalChain),
    ("a?.", Reason::Syntax),
    ("a?.#b", Reason::PrivateName),
    (
        "class A { #a; b() { new this?.#a() } }",
        Reason::OptionalChain,
    ),
    ("a ?? b || c", Reason::Nullish),
    ("a || b ?? c", Reason::Nullish),
    ("a ?? b && c", Reason::Nullish),
    ("a && b ?? c", Reason::Nullish),
    ("a || b && c ?? d", Reason::Nullish),
    ("a ??", Reason::Syntax),
    ("[a] ??= 1", Reason::Target),
    ("a() ||= 1", Reason::Target),
    ("1__0", Reason::Separator),
    ("1_", Reason::Separator),
    ("0_1", Reason::Separator),
    ("0x_1", Reason::Lex),
    ("1_.0", Reason::Separator),
    ("1._0", Reason::Separator),
    ("1e_1", Reason::Lex),
    ("1.5n", Reason::BigInt),
    ("1e3n", Reason::BigInt),
    ("01n", Reason::LegacyOctal),
    ("1na", Reason::Lex),
    ("0b2", Reason::Lex),
    ("0b12", Reason::Lex),
    ("async a", Reason::Syntax),
    ("async 1", Reason::Syntax),
    ("async function () {}", Reason::Syntax),
    ("if (a) async function f() {}", Reason::SloppyBlockFunction),
    ("l: async function f() {}", Reason::SloppyBlockFunction),
    ("async a\n=> b", Reason::Syntax),
    ("async (a)\n=> b", Reason::Syntax),
    ("async (a, a) => b", Reason::Parameters),
    ("async (a = await b) => c", Reason::Await),
    ("async function f(a = await b) {}", Reason::Await),
    ("async () => { function f() { await a } }", Reason::Await),
    ("async () => { var await }", Reason::Await),
    ("async () => { await }", Reason::Syntax),
    ("async () => { await a ** 2 }", Reason::UnaryPower),
    ("async () => { await a = 1 }", Reason::Target),
    ("async () => { for await (a in b); }", Reason::Syntax),
    ("async () => { for await (;;); }", Reason::Syntax),
    ("async () => { for await (async of b); }", Reason::Async),
    ("for await (a of b);", Reason::Await),
    ("async await => 1", Reason::Await),
    ("async () => { a => await b }", Reason::Await),
    ("({ async get a() {} })", Reason::Syntax),
    ("({ async a: 1 })", Reason::Syntax),
    ("({ async a })", Reason::Syntax),
    ("({ async a = 1 } = b)", Reason::Syntax),
    ("class A { async constructor() {} }", Reason::ClassElement),
    ("class A { async a }", Reason::Syntax),
    ("class A { async a = 1 }", Reason::Syntax),
    (
        "({ __proto__: a, '\\u{005f}_proto__': b })",
        Reason::DuplicateProto,
    ),
    (
        "({ __proto__: a, '__pr\\oto__': b, })",
        Reason::DuplicateProto,
    ),
];

/// The first difference of these 2 lists is the reason in the row.
#[test]
fn each_rule_accepts_or_refuses_by_its_row() {
    let mut wrong = Vec::new();
    for text in GOOD {
        for text in [
            format!("function w() {{ {text}\n}}"),
            format!("function w() {{ 'use strict'; {text}\n}}"),
            format!("({{ m() {{ {text}\n}} }})"),
            format!("(() => {{ {text}\n}})"),
        ] {
            match compare(&text) {
                Verdict::Accepted(..) => {}
                // Level 0 has no `new.target`.
                Verdict::Refused(r) if r.why == Reason::NewTarget && text.starts_with("(()") => {}
                Verdict::Refused(r) => {
                    let at = &text.as_bytes()[r.at as usize..];
                    let at = String::from_utf8_lossy(&at[..at.len().min(20)]);
                    wrong.push(format!("refused {:?} at {at:?}: {text}", r.why));
                }
                Verdict::Wrong(w) => wrong.push(format!("{w}: {text}")),
            }
        }
    }
    for &(text, why) in REFUSED {
        let text = format!("function w() {{ {text}\n}}");
        match compare(&text) {
            Verdict::Refused(r) if r.why == why => {}
            Verdict::Refused(r) => wrong.push(format!("{:?}, not {why:?}: {text}", r.why)),
            Verdict::Accepted(..) => wrong.push(format!("accepted, not {why:?}: {text}")),
            Verdict::Wrong(w) => wrong.push(format!("accepted, not {why:?} ({w}): {text}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Annex B.3.2: the function of a block is a `var` name of the function around it, or it is not. Each
/// text is compared with the full analysis: `f` is free in it or not.
#[test]
fn functions_in_blocks_of_sloppy_code() {
    let (mut wrong, mut refused) = (Vec::new(), 0);
    for body in [
        "{ function f() {} } f",
        "f; { { function f() { f } } }",
        "if (a) { function f() {} } else { function f() {} } f()",
        "switch (a) { case 1: function f() {} default: f } f",
        "for (;;) { function f() {} } f",
        "for (let g of a) { function f() { g } } f",
        // A declaration between the block and the function stops it: `f` is free.
        "{ let f; { function f() {} } } f",
        "for (let f;;) { function f() {} } f",
        "for (const f of a) { { function f() {} } } f",
        "{ class f {} { function f() {} } } f",
        "switch (a) { case 1: let f; default: { function f() {} } } f",
        "{ function* f() {} { function f() {} } } f",
        // The function of the outer block stops the inner one, and is a `var` itself.
        "{ function f() {} { function f() {} } } f",
        // The names of the body.
        "let f; { function f() {} } f",
        "{ function f() {} } let f",
        "var f; { function f() {} } f",
        "{ function f() {} } var f",
        "function f() {} { function f() {} } f",
        "class f {} { { function f() {} } }",
        "try { function f() {} } catch (g) { function h() {} } finally { function i() {} } f, g, h, i",
        "try {} catch (g) { { function f() { g } } } f",
        // Not Annex B.
        "{ async function f() {} } f",
        "{ function* f() {} } f",
        "'use strict'; { function f() {} } f",
        "() => { { function f() {} } f }; f",
        "() => { { function f() {} } let f }; f",
        "class A { static { { function f() {} } f } }",
    ] {
        for text in [
            format!("function w() {{ {body}\n}}"),
            format!("function w(f) {{ {body}\n}}"),
            format!("function w(g = f) {{ {body}\n}}"),
            format!("(function f() {{ {body}\n}})"),
            format!("function w() {{ let f; return function () {{ {body}\n}} }}"),
            format!("{body}\nfunction w() {{ f }}"),
            format!("({{ m() {{ {body}\n}} }})"),
        ] {
            match compare(&text) {
                Verdict::Accepted(..) => {}
                // A `let` of the name of a parameter, or a default value and `'use strict'`.
                Verdict::Refused(r) if [Reason::Redeclare, Reason::Parameters].contains(&r.why) => {
                    refused += 1;
                }
                Verdict::Refused(r) => wrong.push(format!("{:?}: {text}", r.why)),
                Verdict::Wrong(w) => wrong.push(format!("{w}: {text}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // With a parameter `f`: the 3 bodies with a lexical `f`. With `g = f`: the strict one.
    assert_eq!(refused, 4);
}

/// The parts of the grammar that are the program's own, and the 2 strict-only rows.
#[test]
fn the_top_level_has_its_own_rules() {
    refuses("return 1", Reason::Jump);
    refuses("() => new.target", Reason::NewTarget);
    refuses("new.target", Reason::NewTarget);
    refuses("super.a", Reason::Super);
    accepts("#!a");
    refuses(" #!a", Reason::PrivateName);
    let eval = on_worker(|| recognize("#!a", Code::Script).map(|_| ()));
    assert_eq!(eval.map_err(|e| e.why), Err(Reason::Hashbang));
    refuses(" --> a", Reason::HtmlComment);
    refuses("let a; var a", Reason::Redeclare);
    refuses("a }", Reason::Syntax);
    accepts("");
    accepts("a; this; arguments; let b; class C {} function f() {}");
    accepts("'use strict'; { function f() {} } switch (1) { case 1: function f() {} }");
    refuses(
        "'use strict'; { function f() {} function f() {} }",
        Reason::Redeclare,
    );
    refuses(
        "'use strict'; if (a) function f() {}",
        Reason::SloppyBlockFunction,
    );
    accepts("function f() { 'a'; 'use strict'; { function g() {} } }");
    refuses(
        "function f() { ('use strict'); if (a) function g() {} }",
        Reason::SloppyBlockFunction,
    );
    refuses(
        "function f() { 'use strict'.x; if (a) function g() {} }",
        Reason::SloppyBlockFunction,
    );
    refuses(
        "function f() { 'use\\x20strict'; if (a) function g() {} }",
        Reason::SloppyBlockFunction,
    );
    accepts("function f(a, a) {}");
    refuses("'use strict'; function f(a, a) {}", Reason::Parameters);
    refuses("function f(a, a) { 'use strict' }", Reason::Parameters);
    refuses("(a = 1) => { 'use strict' }", Reason::Parameters);
}

/// Modules that the recognizer takes.
const MODULES: &[&str] = &[
    "import 'a'; import a from 'a'; import * as b from 'b'; import { c, d as e, default as f } from 'c'",
    "import a, { b, } from 'a'; import c, * as d from 'b'; import {} from 'c'",
    "import from from 'a'; import as, { as as from2, from as as2 } from 'b'",
    "import { if as a, async as b, async } from 'a'; import source from 'b'; import defer from 'c'",
    "export { a, b as c, d as default, e as if }; var a, b; let d; function e() {}",
    "export {}; export { a as b, a as c }; import { a } from 'a'",
    "export * from 'a'; export * as b from 'b'; export * as default from 'c'",
    "export { a, if, default, default as b, c as default2, let as d } from 'a'; export {} from 'b'",
    "export var a, b = 1, [c, { d, e: f = 2, ...g }, ...h] = i; export let j; export const k = 3",
    "export function a() {} export async function b() {} export function* c() {} export class d {}",
    "export default function () {} let a",
    "export default function a() {} a()",
    "export default async function () {} let a",
    "export default function* a() {} a()",
    "export default class { a() {} } let a",
    "export default class a extends b { static c = a } a",
    "export default async () => 1",
    "export default a\nexport { b }; var b",
    "export default (function () {})()",
    "export default [a, b]; export { default as c } from 'c'",
    "export const a = function b() { let a; var c }, d = class e { f() { let d } }; var c",
    "export const { [(function () { var a; return b })()]: c, d = () => { let e } } = f; let e",
    "import.meta; import.meta.a; f(import.meta); import('a'); import.meta.b = 1; [import.meta.c] = d",
    "function f() { return import.meta.a } const g = () => import.meta; class A { a = import.meta }",
    "await a; await (async () => await b)(); for await (const c of d) e(c); const f = await g",
    "if (a) { await b } export const c = await d; export default await e",
    "async function f() { await a } class A { async b() { await c } static async *d() { await e } }",
    "let a; { function a() {} } function b() { function c() {} function c() {} var c }",
    "'use strict'; let a; this; arguments; () => this; var b; var b",
    "label: for (;;) { break label }",
    "export async function a() {} export { a as b }",
    "var a; export { a }; var a",
];

/// The rules of `module.rs`, against the full path.
#[test]
fn modules_have_their_own_rules() {
    let mut wrong = Vec::new();
    for text in MODULES {
        match compare_as(text, Code::Module) {
            Verdict::Accepted(..) => {}
            Verdict::Refused(r) => wrong.push(format!("refused {r:?}: {text}")),
            Verdict::Wrong(w) => wrong.push(format!("{w}: {text}")),
        }
    }
    use Reason::{Await, ModuleSyntax, NewTarget, Redeclare, Syntax};
    for (text, why) in [
        ("import a from b", Syntax),
        ("import a b from 'a'", Syntax),
        ("import a, from 'a'", Syntax),
        ("import a, b from 'a'", Syntax),
        ("import { a b } from 'a'", Syntax),
        ("import { if } from 'a'", Syntax),
        ("import { a as if } from 'a'", Syntax),
        ("import { as as } from 'a'", Syntax),
        ("import * from 'a'", Syntax),
        ("import * as if from 'a'", Syntax),
        ("import { 'a' as b } from 'a'", Syntax),
        ("import 'a' 'b'", Syntax),
        ("import a from 'a' with { type: 'json' }", Syntax),
        ("import defer * as a from 'a'", Syntax),
        ("import source a from 'a'", Syntax),
        ("import { a, a } from 'a'", Redeclare),
        ("import a from 'a'; let a", Redeclare),
        ("import a from 'a'; var a", Redeclare),
        ("import a from 'a'; function a() {}", Redeclare),
        ("import { eval } from 'a'", Reason::EvalOrArguments),
        (
            "import { a as arguments } from 'a'",
            Reason::EvalOrArguments,
        ),
        ("{ import a from 'a' }", ModuleSyntax),
        ("function f() { import 'a' }", ModuleSyntax),
        ("if (a) export {}", ModuleSyntax),
        ("function f() { export {} }", ModuleSyntax),
        ("export { a }", ModuleSyntax),
        ("export { a }; { let a }", ModuleSyntax),
        ("export { a }; function f() { var a }", ModuleSyntax),
        ("export { if }; let a", Syntax),
        ("export { default }; let a", Syntax),
        ("export { a, a }; let a", ModuleSyntax),
        ("export { a, b as a }; let a, b", ModuleSyntax),
        ("export let a; export { a }", ModuleSyntax),
        ("export var a, a", ModuleSyntax),
        ("export default 1; export default 2", ModuleSyntax),
        (
            "export default 1; export { a as default }; let a",
            ModuleSyntax,
        ),
        ("export * as a from 'a'; export let a", ModuleSyntax),
        ("export let a = class {}, a2; export { a2 }", ModuleSyntax),
        ("export let a = () => 1, b; export { b }", ModuleSyntax),
        (
            "export const { [() => 1]: a, b } = c; export { b }",
            ModuleSyntax,
        ),
        ("export { a as 'b' }; let a", Syntax),
        ("export * as 'a' from 'a'", Syntax),
        ("export a", Syntax),
        ("export default let a", Reason::ReservedName),
        ("export default var a", Syntax),
        ("export default const a = 1", Syntax),
        ("export default a, b", Syntax),
        ("export default function a() {} let a", Redeclare),
        ("export default class a {} let a", Redeclare),
        ("export async a => 1", Syntax),
        ("export function () {}", Syntax),
        ("export class {}", Syntax),
        ("export const a", Syntax),
        ("function a() {} function a() {}", Redeclare),
        ("var a; function a() {}", Redeclare),
        ("function f() { await a }", Await),
        ("var await", Await),
        ("let a = await => 1", Syntax),
        ("(a = await b) => 1", Await),
        ("class A { a = await b }", Await),
        ("new.target", NewTarget),
        ("new import.meta()", ModuleSyntax),
        ("import.meta = 1", Reason::Target),
        ("import.a", ModuleSyntax),
        ("function f(a, a) {}", Reason::Parameters),
        ("with (a) b", Reason::With),
        ("return", Reason::Jump),
        ("a <!-- b", Reason::HtmlComment),
    ] {
        match compare_as(text, Code::Module) {
            Verdict::Refused(r) if r.why == why => {}
            Verdict::Refused(r) => wrong.push(format!("{:?}, not {why:?}: {text}", r.why)),
            Verdict::Accepted(..) => wrong.push(format!("accepted, not {why:?}: {text}")),
            Verdict::Wrong(w) => wrong.push(format!("accepted, not {why:?} ({w}): {text}")),
        }
    }
    // A script has none of it.
    for (text, why) in [
        ("import 'a'", ModuleSyntax),
        ("export {}", ModuleSyntax),
        ("import.meta", ModuleSyntax),
    ] {
        refuses(text, why);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The statement after a `"use strict"` is strict too when it starts with a string: no directive,
/// but read by the loop that reads the directives.
#[test]
fn a_directive_holds_for_a_statement_that_starts_with_a_string() {
    let repeats = [
        "'a' + function (b, b) {}",
        "'a', function (b, b) {}",
        "'a'.c(function (b, b) {})",
        "'a' in { m: function (b, b) {} }",
        "'a' ? () => { function f(b, b) {} } : 1",
        "'c'; 'a' + function (b, b) {}",
    ];
    let block = "'a' + function () { { function f() {} } }";
    for around in ["#", "function f() { # }", "() => { # }", "({ m() { # } })"] {
        let body = |text: &str| around.replace('#', text);
        let strict = |text: &str| body(&format!("'use strict'; {text}"));
        for text in repeats {
            refuses(&strict(text), Reason::Parameters);
            accepts(&body(text));
        }
        accepts(&strict(block));
        accepts(&body(block));
    }
    // The code after such a body is sloppy again.
    accepts("function f() { 'use strict'; 'a' + 1 } function g(b, b) {}");
    accepts("(() => { 'use strict'; 'a' + 1 }); (function (b, b) {})");
}

/// The switch of the hosts. (A test that needs it off sets `OFF_HERE`: other tests run beside.)
#[test]
fn it_is_on_from_the_start() {
    assert!(is_on());
    set_eval_recognizer(true);
    OFF_HERE.set(true);
    assert!(!is_on());
    OFF_HERE.set(false);
    assert!(is_on());
}

/// The functions that compile with the code around them (`Recognized::eager`), by their text
/// up to the body, or `=>` for an arrow function.
#[test]
fn the_hints_of_a_call_at_once() {
    for (text, eager) in [
        ("(function a() {})()", "a"),
        ("(function a() {}())", "a"),
        ("!function a() {}(); -function b() {}()", "a b"),
        // No hint: it is seen after the body.
        ("x = function a() {}()", ""),
        (
            "function a() {} a(); f(function b() {}); x = function c() {}",
            "",
        ),
        // The hints of the code in it count too, but not those in a function that is not one.
        (
            "(function a() { (function b() { function c() {} })() })()",
            "a b",
        ),
        (
            "(function a() { function b() { (function c() {})() } })()",
            "a",
        ),
        ("function a() { (function b() {})() }", ""),
        ("x = () => { (function a() {})() }", ""),
        ("function f(a = (function b() {})()) {}", ""),
        ("(() => { (function a() {})() })()", "=> a"),
        ("(x => x)(1); (a, x => x)", "=>"),
        // The arguments of such a call.
        (
            "(function a(b) { b() })(1, function c() {}, function d() {})",
            "a c d",
        ),
        (
            "(function a() {}).call(this, function c() {}); f(function d() {})",
            "a c",
        ),
        ("(function a() {})(1)(function b() {})", "a"),
        ("(f, function a() {})", ""),
        // A method and a constructor are not called at once.
        ("({ a() {} }); (class { constructor() {} })", ""),
    ] {
        accepts(text);
        let r = on_worker(move || recognize(text, Code::Script)).expect(text);
        let names = r.eager.iter().map(|&at| {
            let before = &text[..at as usize];
            let name = before.rfind("function ").map(|i| &before[i + 9..]);
            match text.as_bytes()[at as usize] {
                b'{' => name.and_then(|n| n.split('(').next()).unwrap_or("?"),
                _ => "=>",
            }
        });
        assert_eq!(names.collect::<Vec<_>>().join(" "), eager, "{text}");
    }
}

#[test]
fn the_free_names_are_exact() {
    for (text, free) in [
        ("function f(a) { var b; let c; a; b; c; d; f }", "d f"),
        ("function f() { x; { let x; x } }", "x"),
        ("function f() { { let x; x } }", ""),
        ("function f() { x; var x }", ""),
        ("function f() { { var x } x }", ""),
        ("function f() { g; function g() {} }", ""),
        ("(function f() { f })", ""),
        ("(function f() { let f; f })", ""),
        // The parameters are not the body.
        ("function f(a = b) { a }", ""),
        ("function f(a = b) { b }", "b"),
        ("function f(a = b) { var b }", ""),
        ("function f(a = function () { b; c }) { var b }", "b c|"),
        ("function f(a = () => b) { b }", "b"),
        // Nested functions hand their free names on.
        (
            "function f(a) { return function (b) { return a + b + c } }",
            "c",
        ),
        ("function f() { return () => { var a; return a + b } }", "b"),
        ("function f() { function g(h = i) { var i; j } }", "i j"),
        ("function f() { try { } catch (e) { e; g } e }", "e g"),
        ("function f() { for (let i of i); }", ""),
        ("function f() { for (let i = 0; i; ) i; i }", "i"),
        (
            "function f() { class A extends B { [A]() { A; C } } }",
            "B C",
        ),
        ("function f() { (class A { m() { A } }); A }", "A"),
        ("function f() { switch (a) { case b: let b, a } }", "a"),
        (
            "function f() { l: for (;;) break l; o.p; ({ q: 1, r, s() {} }) }",
            "o r",
        ),
        (
            "function f() { ({ a, b: c, [d]: e.f = g } = h) }",
            "a c d e g h",
        ),
        ("function f() { arguments; () => arguments; eval }", "eval"),
        // Bodies outside other bodies.
        ("() => { function f() { a } } ", "a"),
        ("class A { m() { a } get b() { c } }", "a|c"),
        ("({ a: function () { b }, c() { d } })", "b|d"),
        ("let a; function f() { a } a = function () { a }", "a|a"),
    ] {
        accepts(text);
        assert_eq!(free_names(text), free, "{text}");
    }
}

/// The pass for one function writes the names that its compile needs, and those are the ones of the
/// pass over the whole text: each function and class of each text as the goal.
#[test]
fn the_names_that_one_compile_needs() {
    let forms = "function f(a, b = function(x) { return [a, x, v]; }, c = () => b) {
            (function(e) { let g = () => [this, d, e, function() { m }]; !function h() {
                return function() { return h(n); }; }(); })(a, function() { return () => o; });
            return { m(p = () => q) { return () => (function() { r; s => t; })(p); },
                     get [function() { u }]() { return a; }, *n() { yield () => w; } };
        }
        (class extends (function() { return () => a1; })() {
            before() { (function() { return b1; })(); } [(function() { return c1; })()]() { }
            constructor(q = function() { d1 }) { super(() => e1); (() => { (x => f1 + x)(q); })(); }
            static after() { return class { constructor() { g1 } i() { return () => h1; } }; } });
        class D { m() { i1 } [(() => function() { j1 })()]() { } }
        k = x => y => (function() { return function() { return x + y + k1; }; })();
        (function() { (() => { !function() { (function l() { l; l1; })(); }(); })(); })();";
    let mut goals = 0;
    for text in GOOD.iter().map(|s| format!("function z(o) {{ {s}\n}}")) {
        goals += on_worker(move || each_goal(&text)).0;
    }
    let (more, unread) = on_worker(move || each_goal(forms));
    assert!(goals + more > 80, "{goals} {more}");
    // The scope pass reads neither the key of a method nor the heritage. It reads nothing beside a
    // constructor too, but in a class each function has its names.
    assert_eq!(unread, ["a1", "u"]);
}

/// Compares the facts for each goal in `text`, if the recognizer takes it: the number of goals, and
/// the names of the functions in one that its compile does not read.
fn each_goal(text: &str) -> (usize, Vec<String>) {
    let pass = |goal, room| {
        let arrows = ArrowScan::default();
        scan_with::<false>(
            text,
            Code::Script,
            Literals::Unknown,
            goal,
            false,
            Limits::whole(room),
            (arrows, None),
        )
    };
    let Ok(all) = pass(None, usize::MAX) else {
        return (0, Vec::new());
    };
    assert!(all.whole);
    let all = Arc::new(all);
    let functions = all.nodes.iter().map(|n| Goal::Function(n.start, n.end));
    let classes = all.classes.iter().map(|c| Goal::Class(c.start, c.end));
    let goals: Vec<_> = functions.chain(classes).collect();
    let mut unread = Vec::new();
    for &goal in &goals {
        let (Goal::Function(start, _) | Goal::Class(start, _)) = goal;
        let needed = Arc::new(pass(Some(start), 0).expect("as before"));
        let (one, two) = match (
            all.one(goal, 0, 0, Bodies::default()),
            needed.one(goal, 0, 0, Bodies::default()),
        ) {
            (Some(one), Some(two)) => (one, two),
            (None, None) => continue,
            _ => panic!("{goal:?}: {text}"),
        };
        assert_eq!(one.inside.eager, two.inside.eager, "{goal:?}: {text}");
        assert!(one.free(text).eq(two.free(text)), "{goal:?}: {text}");
        let place = |f: &FnFacts| (f.body_open, f.body_close, f.keep_to, f.uses);
        let (one, two) = (one.inside, two.inside);
        assert_eq!(one.functions.len(), two.functions.len(), "{goal:?}: {text}");
        for (f, g) in one.functions.iter().zip(&two.functions) {
            assert_eq!(place(f), place(g), "{goal:?}: {text}");
            let names: Vec<_> = one.free(text, f).collect();
            if g.free.start == NO_LIST {
                unread.push(names.join(" "));
            } else {
                assert!(names.into_iter().eq(two.free(text, g)), "{goal:?}: {text}");
            }
        }
    }
    unread.sort_unstable();
    unread.dedup();
    (goals.len(), unread)
}

/// R5: a name in the innermost of n functions is a free name of each of them. The notes stay
/// linear in the text, and the unit of the text has all that it needs.
#[test]
fn deep_functions_with_many_names() {
    let names: Vec<_> = (0..3_000).map(|i| format!("n{i}")).collect();
    let deep = |depth: usize| {
        let open = |i| format!("function f{i}() {{ ");
        let open: String = (0..depth).map(open).collect();
        format!("{open} g({}); {}", names.join(","), "}".repeat(depth))
    };
    for (depth, whole) in [(2, true), (100, false)] {
        for text in [deep(depth), format!("({})();", deep(depth))] {
            accepts(&text);
            let bytes = text.len();
            let facts = on_worker(move || recognize(&text, Code::Script))
                .expect("accepted")
                .facts;
            assert_eq!(facts.whole, whole, "{depth}");
            // The names of the function that passes the bound, and of the one that is needed.
            let most = room::<false>(&" ".repeat(bytes)) + 2 * names.len() + 2;
            assert!(facts.free.len() <= most, "{depth}: {}", facts.free.len());
        }
    }
}

/// The notes of a large file with ordinary functions are whole: `kept.rs` has more room for files than
/// for eval texts.
#[test]
fn a_large_file_has_its_notes() {
    let uses: String = (0..60).map(|i| format!("name{i}+")).collect();
    let text = format!("function f(x) {{ return {uses}x; }}\n").repeat(10_000);
    let one = || recognize_file(&text, Code::Script, LazyMode::Force);
    let facts = one().expect("accepted").facts;
    assert!(facts.free.len() * size_of::<NameId>() > kept::BYTES);
    assert!(facts.whole && facts.size() < kept::FILE_BYTES);
}

#[test]
fn what_a_body_uses_of_its_function() {
    for (text, uses) in [
        ("function f() { }", 0),
        ("function f() { this }", THIS),
        ("function f() { () => this }", THIS),
        (
            "function f() { function g() { this; arguments; new.target } }",
            0,
        ),
        ("function f(a = this) { }", 0),
        ("function f(a = arguments) { }", 0),
        ("function f() { arguments }", ARGUMENTS),
        ("function f() { () => () => arguments }", ARGUMENTS),
        ("function f() { new.target }", NEW_TARGET),
        ("({ m() { super.a } })", HOME_OBJECT | THIS),
        ("({ m() { () => super.a } })", HOME_OBJECT | THIS),
        ("({ m(a = super.b) { } })", 0),
        ("({ m() { ({ n() { super.a } }) } })", 0),
        (
            "class A extends B { constructor() { super() } }",
            SUPER_CALL | NEW_TARGET | THIS,
        ),
        (
            "class A { m() { class B { [super.a]() { } } } }",
            HOME_OBJECT | THIS,
        ),
    ] {
        accepts(text);
        let r = on_worker(move || recognize(text, Code::Script)).expect(text);
        assert_eq!(r.functions[0].uses, uses, "{text}");
    }
}

/// The skeleton keeps every byte outside the bodies, and the directives of a strict body.
#[test]
fn the_skeleton_keeps_all_but_the_bodies() {
    let build = |text: &'static str| {
        on_worker(move || {
            let r = recognize(text, Code::Script).expect(text);
            skeleton::with(text, &r, str::to_owned)
        })
    };
    for (text, skeleton) in [
        ("a", "a"),
        ("function f(a) { b\n'é' } c", "function f(a) {        } c"),
        (
            "function f() { 'a'; 'use strict'; b } () => { c; ({ d() { e } }) }",
            "function f() { 'a'; 'use strict';   } () => { c; ({ d() {   } }) }",
        ),
        (
            "function f() { 'a'; b } class A { m(a = function () { c }) { d } }",
            "function f() {        } class A { m(a = function () {   }) {   } }",
        ),
    ] {
        assert_eq!(build(text), skeleton);
        assert_eq!(skeleton.len(), text.len());
    }
    for n in [40, 63, 64, 65, 5_000, 20_000] {
        let text = format!("function f() {{{}}} f", ";".repeat(n));
        let skeleton = {
            let text = text.clone();
            on_worker(move || {
                skeleton::with(
                    &text,
                    &recognize(&text, Code::Script).unwrap(),
                    str::to_owned,
                )
            })
        };
        assert_eq!(skeleton.len(), text.len());
        let blank = skeleton["function f() {".len()..]
            .strip_suffix("} f")
            .unwrap();
        let inside = blank.strip_prefix("/*-").and_then(|b| b.strip_suffix("*/"));
        assert_eq!(inside.is_some(), n >= 64, "{n}");
        assert!(inside.unwrap_or(blank).bytes().all(|b| b == b' '));
    }
}

/// S4: one space for each long body, also after directives; the parse of a long text gets this form.
#[test]
fn a_short_skeleton_has_one_space_for_a_long_body() {
    let long = "x;".repeat(40);
    let text = format!(
        "a; function f() {{{long}}} class A {{ m() {{ 'use strict'; {long} }} n() {{ b }} o() {{}} }} \
         () => {{ (function (c = d) {{{long}}}) }}; e"
    );
    let shape = "a; function f() { } class A { m() { 'use strict'; } n() {   } o() {} } \
                 () => { (function (c = d) { }) }; e";
    let big = |body: &str| format!("; function big() {{{body}}}");
    let code = "/* a comment that makes the text long */\n".repeat(7_000);
    on_worker(move || {
        let of = |text: &str| {
            let facts = recognize(text, Code::Script).expect("valid");
            assert!(a_short_skeleton_parses_the_same(text, &facts, false));
            skeleton::with_short(text, &facts, |skeleton, _| skeleton.to_owned())
        };
        assert_eq!(of(&text).len(), text.len(), "a text that is not long");
        let short = format!("{shape}{}", big(" "));
        assert_eq!(of(&format!("{text}{}", big(&code))), short);
        // A long text with no body, with an empty one, and with less than 7 / 8 in long bodies.
        for text in [format!("a{code}"), format!("function f() {{}} {code}")] {
            assert_eq!(of(&text), text);
        }
        let code = &code[..41_000];
        for (body, whole) in [(code.len() * 67 / 10, true), (code.len() * 73 / 10, false)] {
            let text = format!("a;{code}{}", big(&" ".repeat(body)));
            assert_eq!(of(&text).len() == text.len(), whole, "{body}");
        }
    });
}

/// A thread keeps the memory of a skeleton and of the names of a text for the next ones, but not that
/// of a large text. A job inside a job has its own.
#[test]
fn a_thread_keeps_the_memory_of_small_texts() {
    let job = || {
        let keeps = |text: &str| {
            let facts = recognize(text, Code::Script).expect("valid");
            let skeleton = skeleton::with(text, &facts, str::to_owned);
            (facts, skeleton, skeleton::kept_bytes(), names::kept_bytes())
        };
        let small = "function f(a) { return a + b; } f(c)";
        let (facts, skeleton, text, table) = keeps(small);
        assert!(text >= small.len() && table > 0);
        let large = (0..20_000).map(|i| format!("function f{i}() {{ return g{i}; }}\n"));
        let large = large.collect::<String>();
        for _ in 0..3 {
            let (_, _, kept_text, kept_table) = keeps(&large);
            // A large skeleton takes a pool block of its own and leaves the small kept string untouched.
            assert_eq!((kept_text, kept_table), (text, 0));
            let again = keeps(small);
            assert_eq!(format!("{:?}", again.0), format!("{facts:?}"));
            assert_eq!(again.1, skeleton);
            assert!((small.len()..256 << 10).contains(&again.2));
            assert!((1..256 << 10).contains(&again.3));
        }
        skeleton::with(small, &facts, |outer| {
            assert_eq!(keeps("function g() { a }").1, "function g() {   }");
            assert_eq!(outer, skeleton);
        });
        // One cold body with many nested functions must not reserve capacity for all descendants.
        let nested_in_cold = format!(
            "function outer() {{ {} }}",
            (0..500)
                .map(|i| format!("function f{i}() {{ return {i}; }}"))
                .collect::<String>()
        );
        let nested_facts = recognize(&nested_in_cold, Code::Script).expect("valid nested");
        assert_eq!(nested_facts.functions.len(), 1);
        assert!(
            nested_facts.functions.capacity() < 64,
            "reserved too much: {}",
            nested_facts.functions.capacity()
        );
    };
    on_worker(job);
}

/// A name hash of one slot chain, and one name table over its first size.
#[test]
fn many_names_and_deep_texts_have_bounds() {
    let many: String = (0..5_000)
        .map(|i| format!("var name_{i} = name_{i};"))
        .collect();
    accepts(&format!("function f() {{ {many} other }}"));
    assert_eq!(
        free_names(&format!("function f() {{ {many} other }}")),
        "other"
    );
    let nested = |n: usize| {
        let (open, close) = ("function f() { a; ".repeat(n), "}".repeat(n));
        format!("{open}{close}")
    };
    accepts(&nested(150));
    refuses(&nested(250), Reason::Depth);
    refuses(
        &format!("function f() {{ {}0 }}", "1 + ".repeat(3_000)),
        Reason::Depth,
    );
}

/// T4: each nesting form at growing sizes. Accepted means that the full path accepts it too (the
/// depth caps at the first call of a lazy function are the same ones).
#[test]
fn no_nesting_form_passes_the_depth_caps_of_the_full_path() {
    let start = Instant::now();
    for form in crate::forms::FORMS {
        let mut accepted = 0;
        for n in [1, 10, 40, 100, 190, 260, 900, 2_500, 6_000] {
            let inner = (form.build)(n);
            for text in [inner.clone(), format!("function w() {{ {inner}\n}}")] {
                match compare(&text) {
                    Verdict::Accepted(..) => accepted = n,
                    Verdict::Refused(_) => {}
                    Verdict::Wrong(w) => panic!("{} at {n}: {w}", form.name),
                }
            }
        }
        assert!(accepted < 2_500, "{} accepted at {accepted}", form.name);
        assert!(start.elapsed() < Duration::from_mins(5));
    }
}

/// R6: bodies that layer 0 counts as deep and that are not, statements side by side. The
/// recognizer takes them, so the compile of the whole text at the first call must take them too,
/// and gives the unit that fits. Without the recognizer layer 0 stops them.
#[test]
fn an_accepted_text_passes_layer_0_at_the_first_call() {
    let start = Instant::now();
    let n = crate::PRESCAN_CAP as usize + 100;
    for body in ["if (a) return\n", "do a\nwhile (b)\n", "a = yield\n"] {
        let text = format!(
            "function g() {{ return 2; }} function* w(a, b, r) {{ {} }}",
            body.repeat(n)
        );
        let name = shorten(body);
        let estimate = crate::prescan::estimate(text.as_bytes(), false).depth;
        assert!(estimate > crate::PRESCAN_CAP, "{name}: {estimate}");
        let (context, options) = (
            ep9_bytecode::EvalContext::default(),
            CompileOptions::default(),
        );
        let lazy = crate::compile_eval_lazy(&text, &context, options, LazyMode::Force);
        let lazy = lazy.unwrap_or_else(|e| panic!("{name}: {e}"));
        let eager = crate::compile_eval(&text, &context, options);
        let eager = eager.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(lazy.lazy, "{name}");
        assert_eq!(crate::lazy_unit_matches(&lazy.unit, &eager), Ok(()));
        OFF_HERE.set(true);
        let off = crate::compile_eval(&text, &context, options);
        OFF_HERE.set(false);
        let off = off.expect_err("layer 0").to_string();
        assert!(off.contains("nesting depth limit"), "{name}: {off}");
        assert!(start.elapsed() < Duration::from_mins(3), "{name}");
    }
    // Real nesting stays an error of layer 0, with the recognizer too, also in a regex literal.
    let groups = crate::PRESCAN_CAP as usize / 4 + 100;
    for (open, close) in [
        ("[".repeat(n), "]".repeat(n)),
        (
            format!("/{}", "(".repeat(groups)),
            format!("{}/", ")".repeat(groups)),
        ),
    ] {
        let deep = format!("function w() {{ {open}1{close} }}");
        let (context, options) = (
            ep9_bytecode::EvalContext::default(),
            CompileOptions::default(),
        );
        let lazy = crate::compile_eval_lazy(&deep, &context, options, LazyMode::Force);
        assert!(lazy.is_err(), "{}", &open[..1]);
        assert!(crate::compile_eval(&deep, &context, options).is_err());
    }
}

/// R6: the same statements side by side in code that the lazy unit compiles: at the top level, and
/// in the body of a function that runs at once (L7). Layer 0 counts the skeleton as deep; the
/// lazy unit is made all the same, with no stop in a debug build, and it fits the eager unit.
#[test]
fn a_skeleton_that_layer_0_counts_as_deep_gives_a_lazy_unit() {
    let start = Instant::now();
    let n = crate::PRESCAN_CAP as usize + 100;
    let g = "function g() { return 2; }";
    let (rets, dos) = ("if (a) return\n".repeat(n), "do a\nwhile (b)\n".repeat(n));
    for text in [
        format!("{g} {dos}"),
        format!("{g} (function (a, b) {{ {rets} }})(1, g)"),
        format!("{g} (function (a, b) {{ {dos} }})(1, g)"),
    ] {
        let name = shorten(&text[..text.len().min(80)]);
        let facts = recognize(&text, Code::Script).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let skeleton = skeleton::with(&text, &facts, str::to_owned);
        let estimate = crate::prescan::estimate(skeleton.as_bytes(), false).depth;
        assert!(estimate > crate::PRESCAN_CAP, "{name}: {estimate}");
        let (context, options) = (
            ep9_bytecode::EvalContext::default(),
            CompileOptions::default(),
        );
        let lazy = crate::compile_eval_lazy(&text, &context, options, LazyMode::Force);
        let lazy = lazy.unwrap_or_else(|e| panic!("{name}: {e}"));
        let eager = crate::compile_eval(&text, &context, options);
        let eager = eager.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(lazy.lazy, "{name}");
        assert_eq!(crate::lazy_unit_matches(&lazy.unit, &eager), Ok(()));
        assert!(start.elapsed() < Duration::from_mins(3), "{name}");
    }
}

/// R6: the limit of the nesting in a regex literal is a count, so the eval and the first call give
/// the same answer on each stack.
#[test]
fn a_regex_literal_has_a_count_of_nested_groups() {
    let text = |n: usize| {
        let (open, close) = ("(".repeat(n), ")".repeat(n));
        format!("function f() {{ return /{open}a{close}/; }}")
    };
    accepts(&text(super::MAX_NEST as usize));
    refuses(&text(super::MAX_NEST as usize + 1), Reason::Regex);
}

/// Changed tokens in a text (T3). A few rounds over the tables here, the corpus in the ignored
/// test.
#[test]
fn changed_tokens_never_make_a_wrong_accept() {
    let mut random = Random(0x9e37_79b9);
    let mut counts = [0usize; 2];
    let rounds = env_count("EP9_RECOGNIZE_MUTATIONS", 4);
    for text in GOOD {
        let text = format!("function w(a, b) {{ {text}\n}} () => {{ {text}\n}}");
        let bad = mutate(&text, Code::Script, rounds, &mut random, &mut counts);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
    for text in MODULES {
        let bad = mutate(text, Code::Module, 8 * rounds, &mut random, &mut counts);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
    println!("{} accepted, {} refused", counts[0], counts[1]);
    assert!(counts[0] > 20 && counts[1] > 20);
}

fn env_count(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Tokens to put in. Names of the tables and of real code are among them, so that a change can
/// also make a clash of names.
const POOL: &str = "a b c d e f x y arguments eval of get set static async await yield let const \
    var function class extends super this new typeof void delete in instanceof return break \
    continue if else for while do switch case default try catch finally throw debugger with null \
    true import export enum target constructor __proto__ ( ) { } [ ] ; , . ... ? : => = += /= ! ~ \
    ++ -- + - * / % ** < > <= << >>> == === && || & | ^ ?? ?. ??= ||= &&= => async( await( ?.[ ?.( async 1_0 0x1n 0 1 .5 010 1n 'a' 'use strict' \"b\" \
    `c` `d${ }e` #a #b as from meta export import * /r/ /s/g # \\ // /* */ <!-- -->";

/// The start of each token of an accepted text, and its end.
fn tokens(text: &str) -> Vec<(usize, usize)> {
    // A plain scan is enough here: words, numbers, strings with no escape, single other bytes.
    let mut lx = Lexer::<'_, false>::new(text);
    let mut out = Vec::new();
    loop {
        lx.next();
        match lx.kind {
            T::End | T::Bad => return out,
            _ => out.push((lx.start as usize, lx.end() as usize)),
        }
    }
}

/// `rounds` changed copies of `text`, each one compared with the full path. `counts`: accepted
/// and refused ones.
fn mutate(
    text: &str,
    code: Code,
    rounds: usize,
    random: &mut Random,
    counts: &mut [usize; 2],
) -> Vec<String> {
    let pool: Vec<&str> = POOL.split_whitespace().collect();
    let tokens = tokens(text);
    let mut bad = Vec::new();
    if tokens.len() < 4 {
        return bad;
    }
    for _ in 0..rounds {
        let mut changed = text.to_owned();
        // From the back, so the offsets before stay right.
        let mut places: Vec<usize> = (0..=random.below(3))
            .map(|_| random.below(tokens.len() - 1))
            .collect();
        places.sort_unstable();
        places.dedup();
        for &i in places.iter().rev() {
            let (from, to) = tokens[i];
            let (next_from, next_to) = tokens[i + 1];
            let word = pool[random.below(pool.len())];
            let other = tokens[random.below(tokens.len())];
            match random.below(7) {
                0 => changed.replace_range(from..to, " "),
                1 => changed.insert_str(to, &format!(" {}", &text[from..to])),
                2 if next_to <= changed.len() && places.binary_search(&(i + 1)).is_err() => {
                    let swapped = format!(
                        "{}{}{}",
                        &text[next_from..next_to],
                        &text[to..next_from],
                        &text[from..to]
                    );
                    changed.replace_range(from..next_to, &swapped);
                }
                3 => changed.insert_str(to, &format!(" {word} ")),
                4 => changed.insert(to, '\n'),
                5 => changed.replace_range(from..to, &format!(" {} ", &text[other.0..other.1])),
                _ => changed.replace_range(from..to, &format!(" {word} ")),
            }
        }
        match compare_as(&changed, code) {
            Verdict::Accepted(..) => counts[0] += 1,
            Verdict::Refused(_) => counts[1] += 1,
            Verdict::Wrong(w) => bad.push(format!("{w}\n    {}", shorten(&changed))),
        }
    }
    bad
}

fn shorten(text: &str) -> String {
    text.chars().take(1_500).collect()
}

/// Runs `job` for each file on all cores.
fn for_each_file(files: &[PathBuf], job: impl Fn(&Path, &str) + Sync) {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Ok(text) = std::fs::read_to_string(path) {
                        job(path, &text);
                    }
                }
            });
        }
    });
}

fn corpus() -> Vec<PathBuf> {
    crate::bytecodegen::corpus::corpus_files()
        .into_iter()
        .map(|(path, ..)| path)
        .collect()
}

/// The texts that hold `text` as a function body, one per kind of function; and as a module.
fn wrapped(text: &str) -> [String; 7] {
    [
        text.to_owned(),
        format!("function w(){{ {text}\n}}"),
        format!("function w(){{ \"use strict\"; {text}\n}}"),
        format!("function* w(){{ {text}\n}}"),
        format!("class C {{ m(){{ {text}\n}} }}"),
        format!("var o = {{ get p(){{ {text}\n}} }}"),
        text.to_owned(),
    ]
}

/// What the text `form` of [`wrapped`] is.
fn code_of(form: usize) -> Code {
    if form == 6 {
        Code::Module
    } else {
        Code::Script
    }
}

#[derive(Default)]
struct Counts {
    texts: usize,
    accepted: usize,
    bodies: usize,
    /// Of the texts as they are: valid, accepted, and their bytes.
    valid: [usize; 2],
    taken: [usize; 2],
    /// The bytes in their skipped bodies.
    skipped: usize,
    why: BTreeMap<Reason, usize>,
    wrong: Vec<String>,
}

/// T2 (a, b): every text of the corpus, as it is and in 5 wrappers.
pub(crate) fn check_corpus(files: &[PathBuf]) {
    let all = Mutex::new(Counts::default());
    for_each_file(files, |path, text| {
        for (i, wrapped) in wrapped(text).iter().enumerate() {
            let verdict = compare_as(wrapped, code_of(i));
            // The refused ones: which are valid texts?
            let valid = i == 0
                && match verdict {
                    Verdict::Refused(_) => full_path_accepts(wrapped),
                    _ => true,
                };
            let mut c = all.lock().unwrap();
            c.texts += 1;
            if valid {
                c.valid[0] += 1;
                c.valid[1] += text.len();
            }
            match verdict {
                Verdict::Accepted(bodies, skipped) => {
                    c.accepted += 1;
                    c.bodies += bodies;
                    if i == 0 {
                        c.skipped += skipped;
                        c.taken[0] += 1;
                        c.taken[1] += text.len();
                    }
                }
                Verdict::Refused(r) if valid => *c.why.entry(r.why).or_default() += 1,
                Verdict::Refused(_) => {}
                Verdict::Wrong(w) => {
                    c.wrong.push(format!("{} form {i}: {w}", path.display()));
                }
            }
        }
    });
    let c = all.into_inner().unwrap();
    println!(
        "recognizer: {} texts, {} accepted, {} skipped bodies, {} wrong",
        c.texts,
        c.accepted,
        c.bodies,
        c.wrong.len()
    );
    println!(
        "recognizer: of the {} valid files as they are, {} accepted ({:.1}%); of their bytes {:.1}%, \
         {:.1}% in skipped bodies",
        c.valid[0],
        c.taken[0],
        100.0 * c.taken[0] as f64 / c.valid[0] as f64,
        100.0 * c.taken[1] as f64 / c.valid[1] as f64,
        100.0 * c.skipped as f64 / c.valid[1] as f64
    );
    let mut why: Vec<_> = c.why.into_iter().collect();
    why.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    println!("recognizer: valid files refused for: {why:?}");
    for w in c.wrong.iter().take(40) {
        println!("  WRONG {w}");
    }
    assert!(c.wrong.is_empty(), "{} wrong accepts", c.wrong.len());
    assert!(c.texts >= 7 * files.len() * 9 / 10, "{} texts", c.texts);
    assert!(c.accepted > files.len(), "{} accepted", c.accepted);
}

#[test]
#[ignore = "corpus run: needs third_party/test262 and the benchmarks, release"]
fn corpus_against_the_full_path() {
    check_corpus(&corpus());
}

/// The corpus with a helper that runs at its own speed on the worker: texts of 32 to 300 KB, made of
/// files that are valid side by side. `recognize_shared` compares only in debug builds, so this does.
#[test]
#[ignore = "corpus run: needs third_party/test262 and the benchmarks, release"]
fn corpus_with_a_helper_at_its_own_speed() {
    let long = Mutex::new((String::new(), 0usize));
    for_each_file(&corpus(), |_, text| {
        crate::worker::CROWDED.set(true);
        let _limit = crate::l1::LimitScope::small();
        let text = {
            let mut long = long.lock().unwrap();
            let before = long.0.len();
            // Its own scope, so the names of two files do not meet.
            long.0.push_str(&format!("a = function(){{ {text}\n}};\n"));
            if recognize(&long.0, Code::Script).is_err() {
                long.0.truncate(before);
                return;
            }
            if long.0.len() < 32 << 10 {
                return;
            }
            std::mem::take(&mut long.0)
        };
        if text.len() > 300 << 10 {
            return;
        }
        crate::l1::run(crate::l1::WORKER, || ()).expect("a worker");
        let alone = recognize(&text, Code::Script).expect("valid");
        let shared: SourceText = text.as_str().into();
        for _ in 0..4 {
            let with = recognize_shared(&shared, Code::Script).expect("valid");
            assert!(with.facts.same(&alone.facts, &text));
            assert_eq!(with.eager, alone.eager);
        }
        long.lock().unwrap().1 += 1;
    });
    let texts = long.into_inner().unwrap().1;
    println!("mutations: {texts} long texts with a helper");
    assert!(texts > 100, "{texts} texts");
}

/// T3 over the accepted corpus texts under 64 KiB.
#[test]
#[ignore = "corpus run: needs third_party/test262 and the benchmarks, release"]
fn corpus_mutations_against_the_full_path() {
    let rounds = env_count("EP9_RECOGNIZE_MUTATIONS", 4);
    let limit = Duration::from_secs(env_count("EP9_RECOGNIZE_SECONDS", 600) as u64);
    let start = Instant::now();
    let all = Mutex::new(([0usize; 2], Vec::<String>::new(), 0usize));
    for_each_file(&corpus(), |path, text| {
        if text.len() > 64 << 10 || start.elapsed() > limit {
            return;
        }
        // The seed is the path, so one file gives one result.
        let name = path.to_string_lossy();
        let name = name.rsplit("third_party").next().unwrap_or_default();
        let seed = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
        let mut random = Random(seed | 1);
        let form = random.below(7);
        let (text, code) = (&wrapped(text)[form], code_of(form));
        if !matches!(compare_as(text, code), Verdict::Accepted(..)) {
            return;
        }
        let mut counts = [0; 2];
        let bad = mutate(text, code, rounds, &mut random, &mut counts);
        let mut all = all.lock().unwrap();
        all.0[0] += counts[0];
        all.0[1] += counts[1];
        all.2 += 1;
        all.1
            .extend(bad.into_iter().map(|b| format!("{name} form {form}: {b}")));
    });
    let (counts, bad, texts) = all.into_inner().unwrap();
    println!(
        "mutations: {texts} texts x {rounds}: {} accepted, {} refused, {} wrong, {:.0?}",
        counts[0],
        counts[1],
        bad.len(),
        start.elapsed()
    );
    for b in bad.iter().take(30) {
        println!("  WRONG {b}");
    }
    assert!(bad.is_empty());
    assert!(counts[0] > 1_000 && counts[1] > 1_000, "{counts:?}");
}

/// The speed on the texts of the JetStream code-load rows, and what is left of them.
#[test]
#[ignore = "timing: needs third_party/bench-jetstream, release"]
fn speed_on_the_code_load_texts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/bench-jetstream");
    let mut found = 0;
    for file in [
        "code-load/inspector-payload-minified.js",
        "code-load/inspector-payload.js",
        "Octane/code-first-load.js",
        "TypeScript/dist/bundle.js",
        "babylonjs/dist/bundle.es5.min.js",
        "threejs/three.js",
        "Octane/typescript-compiler.js",
    ] {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            println!("speed: no {file}");
            continue;
        };
        let text = format!("function test0() {{ let top = 0.5; {text}\n}}");
        let (len, bare) = (text.len(), text.clone());
        let row = on_worker(move || {
            let mut times = Vec::new();
            let mut last = None;
            for _ in 0..30 {
                let start = Instant::now();
                last = Some(recognize(&bare, Code::Script));
                times.push(start.elapsed().as_secs_f64());
            }
            times.sort_by(f64::total_cmp);
            let result = match last.expect("30 runs") {
                Ok(r) => format!("{} bodies", r.functions.len()),
                Err(e) => {
                    let at = &bare.as_bytes()[e.at as usize..];
                    let at = String::from_utf8_lossy(&at[..at.len().min(40)]);
                    format!("REFUSED {:?} at {}: {at:?}", e.why, e.at)
                }
            };
            (times[0], times[times.len() / 2], result)
        });
        let speed = |s: f64| len as f64 / s / 1e6;
        println!(
            "speed: {file} {len} bytes: median {:.0} MB/s ({:.2} ms), best {:.0} MB/s; {}",
            speed(row.1),
            row.1 * 1e3,
            speed(row.0),
            row.2
        );
        found += 1;
    }
    assert!(found > 0);
}
