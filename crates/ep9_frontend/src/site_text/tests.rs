//! Where the parse for a message runs, and what happens when it cannot: no answer, never a wait.

use std::thread;

use ep9_bytecode::{CompiledUnit, EvalContext, FunctionId, Instructions, SiteText};

use super::{Failed, What, find, site_text};
use crate::l1::WORKER;
use crate::{CompileOptions, LazyMode, SourceOpts, Strictness};

const SLOPPY: SourceOpts = SourceOpts::script(Strictness::Sloppy);

/// The unit of the script `text`, and the place of the last call in it.
fn unit(text: &str) -> (CompiledUnit, FunctionId, u32) {
    let options = CompileOptions {
        embed_source: true,
        ..CompileOptions::default()
    };
    let unit = crate::compile(text, SLOPPY, options).expect("the text compiles");
    let unit = CompiledUnit::clone(&unit);
    let calls = unit.functions.iter().enumerate().flat_map(|(f, code)| {
        let code = Instructions::new(&code.bytecode).map(|i| i.expect("valid code"));
        let calls = code.filter(|i| What::of(i.opcode) == Some(What::Call));
        calls.map(move |i| (FunctionId(f as u32), i.offset))
    });
    let (f, at) = calls.last().expect("a call");
    (unit, f, at)
}

/// A text with a place that the bytes around it do not answer, and the answer.
fn needs_a_parse() -> ((CompiledUnit, FunctionId, u32), Option<SiteText>) {
    let text = "function f(o) { return o['k'](1); }";
    (unit(text), Some(SiteText::Operand("o.k".into())))
}

/// The function is parsed alone, whatever its kind, and the whole text only if that fails. Both together
/// have at most 8 KB (and the few bytes around the function).
#[test]
fn the_text_that_is_parsed() {
    let answer = Some(SiteText::Operand("o.k".into()));
    let long = " ".repeat(super::MAX_TEXT);
    // The last two parse only in the whole text: the comment looks like a private name, and
    // a class cannot have such a constructor.
    for (text, want) in [
        ("function f(o) { return o['k'](1); } LONG", true),
        ("function f(o) { HALF return o['k'](1); }", true),
        ("function f(o) { LONG return o['k'](1); }", false),
        ("class A { m(o) { return o['k'](1); } } LONG", true),
        ("class A { #m(o) { HALF return o['k'](1); } }", true),
        (
            "class A { static async *#m(o) { return o['k'](1); } } LONG",
            true,
        ),
        (
            "class A { get/**/#m() { var o; return o['k'](1); } } LONG",
            true,
        ),
        (
            "class A { constructor(o) { return o['k'](1); } } LONG",
            true,
        ),
        (
            "class A extends B { constructor(o) { super(o['k'](1)); } } LONG",
            true,
        ),
        (
            "function f(o) { return () => { HALF new.target; o['k'](1); }; }",
            true,
        ),
        (
            "class A { m(o) { return async () => super.x + o['k'](1); } } LONG",
            true,
        ),
        (
            "class A extends B { constructor(o) { (() => super(o['k'](1)))(); } } LONG",
            true,
        ),
        ("LONG; undefined['k'](1);", false),
        ("class A { x = o['k'](1); HALF }", true),
        ("class A { static { o['k'](1); } HALF }", true),
        (
            "({ async/* #a */constructor(o) { return o['k'](1); } });",
            true,
        ),
        (
            "({ async/* #a */constructor(o) { HALF return o['k'](1); } });",
            false,
        ),
    ] {
        let text = text.replace("LONG", &long).replace("HALF", &long[..5_000]);
        let (unit, f, at) = unit(&text);
        let want = answer.as_ref().filter(|_| want);
        super::PARSED.set(0);
        let got = site_text(&unit, f, at);
        assert_eq!(got.as_ref(), want, "{}", text.trim());
        let parsed = super::PARSED.get();
        assert!(
            parsed <= super::MAX_TEXT + 16,
            "{parsed} B: {}",
            text.trim()
        );
    }
}

/// Runs `job` on a new thread, which has no worker yet, with the stack of an isolate thread.
fn on_new_thread<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> R {
    let thread = thread::Builder::new().stack_size(64 << 20);
    thread.spawn(job).unwrap().join().expect("no panic")
}

/// H01 B2: only the worker parses, also where a small job would have the room on this thread.
#[test]
fn the_parse_runs_on_the_worker() {
    let ((unit, f, at), answer) = needs_a_parse();
    on_new_thread(move || {
        let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
        crate::run_small_jobs_here(bounds.low);
        assert!(crate::l1::LimitScope::small_here().is_some());
        assert_eq!(site_text(&unit, f, at), answer);
        // Each thread keeps the arena of its last parse.
        assert_eq!(crate::buffers::kept_bytes(), None, "a parse here");
        let there = crate::l1::run(WORKER, crate::buffers::kept_bytes).unwrap();
        assert!(there.is_some_and(|(arena, _)| arena > 0));
    });
}

/// A call on the worker runs there: it does not wait for the thread that it is on.
#[test]
fn a_call_on_the_worker_has_an_answer() {
    let ((unit, f, at), answer) = needs_a_parse();
    let there = crate::l1::run(WORKER, move || site_text(&unit, f, at));
    assert_eq!(there.unwrap(), answer);
}

/// The worker waits with the parse state of a lazy eval text (keep.rs): the parse for the message
/// takes its place, and the first call of a function of that text compiles it again.
#[test]
fn a_kept_parse_state_makes_room() {
    let ((unit, f, at), answer) = needs_a_parse();
    on_new_thread(move || {
        let text = "function g(a) { return a + 1; } g";
        let context = EvalContext {
            direct: true,
            ..EvalContext::default()
        };
        let options = CompileOptions::default();
        let lazy = crate::compile_eval_lazy(text, &context, options, LazyMode::Force);
        assert!(lazy.expect("a unit").lazy);
        assert_eq!(crate::keep_counts().parked, 1);
        assert_eq!(site_text(&unit, f, at), answer);
        let whole = || crate::compile_eval(text, &context, options).expect("a unit");
        let again = whole().to_bytes();
        let counts = crate::keep_counts();
        assert_eq!((counts.resumed, counts.dropped), (0, 1));
        assert!(again == whole().to_bytes());
    });
}

/// No thread for the worker: no answer, so the message shows the value. The next call tries again.
#[test]
fn no_worker_gives_no_answer() {
    let ((unit, f, at), answer) = needs_a_parse();
    let (plain, g, call) = self::unit("function f(o) { return o.k(1); }");
    on_new_thread(move || {
        crate::worker::NO_THREADS.set(true);
        assert_eq!(site_text(&unit, f, at), None);
        // A plain callee needs no parse.
        assert_eq!(site_text(&plain, g, call), answer);
        crate::worker::NO_THREADS.set(false);
        assert_eq!(site_text(&unit, f, at), answer);
    });
}

/// H01 B3: layer 0 stops a text over its cap before the worker gets it.
#[test]
fn a_text_that_is_too_deep_has_no_answer() {
    let failed = |at| Failed {
        what: What::Call,
        at,
        nth: 0,
        one_argument: false,
    };
    let nested = |n: usize| {
        let groups = format!("/{}a{}/", "(".repeat(n), ")".repeat(n));
        (format!("{groups}; o['k']()"), 2 * n as u32 + 5)
    };
    let (text, at) = nested(100);
    let answer = Some(Some(SiteText::Operand("o.k".into())));
    assert_eq!(find(text, SLOPPY, &failed(at), at), answer);
    // (a group counts as 4 units)
    let (text, at) = nested(super::PRESCAN_CAP as usize / 4 + 1);
    on_new_thread(move || {
        assert_eq!(find(text, SLOPPY, &failed(at), at), None);
        let there = crate::l1::run(WORKER, crate::buffers::kept_bytes).unwrap();
        assert_eq!(there, None, "a parse");
    });
    // Deep, but below the caps: the worker has the stack for it.
    let brackets = |n: usize| format!("{}o['k'](){}", "(".repeat(n), ")".repeat(n));
    assert_eq!(find(brackets(4_000), SLOPPY, &failed(4_000), 4_000), answer);
}

/// A throw can come with the stack nearly full: `ep9_vm` keeps at least 128 KiB free below the last
/// call (`margin_for`). What runs on the thread of the caller, also the start of a worker, takes less
/// than half of it, whatever the depth of the text.
#[test]
fn the_caller_needs_little_stack() {
    let brackets = "(".repeat(3_000);
    let deep = format!(
        "function f(o) {{ return {brackets}o['k'](1){}; }}",
        ")".repeat(3_000)
    );
    let answer = Some(SiteText::Operand("o.k".into()));
    let (unit, f, at) = unit(&deep);
    on_new_thread(move || {
        for name in ["with a new worker", "with a worker"] {
            let sp = crate::l1::stack_address();
            let call = || site_text(&unit, f, at);
            let (low, got) = crate::probe::deepest_point(1 << 20, call);
            println!("{name}: {} B", sp - low);
            assert_eq!(got, answer);
            assert!(sp - low < 64 << 10, "{name}: {} B", sp - low);
        }
    });
}
