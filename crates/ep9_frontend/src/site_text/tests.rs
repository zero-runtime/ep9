//! Where the parse for a message runs, and what happens when it cannot: no answer, never a wait.

use std::thread;

use ep9_bytecode::{CompiledUnit, EvalContext, FunctionId, FunctionKind, Instructions, SiteText};

use super::{Program, What, find, find_in, site_text, trace_place};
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
    let look = |p: &Program<'_>, at| find_in(p, What::Call, at, 0);
    let nested = |n: usize| {
        let groups = format!("/{}a{}/", "(".repeat(n), ")".repeat(n));
        (format!("{groups}; o['k']()"), 2 * n as u32 + 5)
    };
    let (text, at) = nested(100);
    let answer = Some(Some(SiteText::Operand("o.k".into())));
    assert_eq!(find(text, SLOPPY, at, look), answer);
    // (a group counts as 4 units)
    let (text, at) = nested(super::PRESCAN_CAP as usize / 4 + 1);
    on_new_thread(move || {
        assert_eq!(find(text, SLOPPY, at, look), None);
        let there = crate::l1::run(WORKER, crate::buffers::kept_bytes).unwrap();
        assert_eq!(there, None, "a parse");
    });
    // Deep, but below the caps: the worker has the stack for it.
    let brackets = |n: usize| format!("{}o['k'](){}", "(".repeat(n), ")".repeat(n));
    assert_eq!(find(brackets(4_000), SLOPPY, 4_000, look), answer);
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

/// `«`: where the position table has an instruction of the function `f`; `»`: where V8 has it. All of them
/// were measured with node 24.
#[test]
fn the_place_of_a_trace_is_the_one_of_v8() {
    for text in [
        // calls: the last word in front of `(`, else `(`
        "return «»f(1)",
        "return «(f)»(1)",
        "return o.«»f(1)",
        "return (o.«f)»(1)",
        "return «o['k']»(1)",
        "return «o[0][1]»(1)",
        "return o.«catch»(1)",
        "return o.«finally /* ( */ »(1)",
        "return o.«»get(1)",
        "return o.«f?.»(1)",
        "return o?.«»f(1)",
        "return «o?.['k']»(1)",
        "return «(() => { x(1); })»()",
        "return «(function () { return ')'; })»()",
        "return «(0, o.f)»(1)",
        "return «f»`x`",
        "return «o.f»`x`",
        "return «f(1)»(2)",
        "return «f(1)(2)»(3)",
        // loads
        "return o.a.«»b",
        "return o.a»[«b]",
        "return o.a»[ «'b' ]",
        "return o.f(1)».«b",
        "return o»?.«b",
        "«return o.»a",
        "var a = 1, «b = o.»c",
        // stores
        "«o.a »= 1",
        "«o['a'] »= 1",
        "«o.a.b »= o.c + 1",
        "«o.m.n »+= 1",
        "«o.m.n»++",
        "++«o.m.»n",
        // operators
        "return «x »+ y",
        "return «x »in y",
        "return «x »instanceof y",
        "return «1 + 2 »+ y",
        "return «x === 1 »== y",
        "«x += »y",
        // iterations and patterns
        "const «[a] = »y",
        "let a; «[a] »= y",
        "return [1, «...»y]",
        "return »f(«...y)",
        "return f(«...»y, 1)",
        "const «{ »a } = y",
        "const «{ a: »{ b } } = y",
        "let a; («{ »a } = y)",
        "«for (const »a of y) f()",
        "«for (const a in »y) f()",
        "return «class extends »y {}",
    ] {
        let text = format!("function f(f, o, x, y) {{ {text} }}");
        let place = |mark, other| {
            let text = text.replace(other, "");
            text.find(mark).expect("a mark") as u32
        };
        let (at, v8) = (place('«', '»'), place('»', '«'));
        let text = text.replace(['«', '»'], "");
        let options = CompileOptions {
            embed_source: true,
            ..CompileOptions::default()
        };
        let unit = crate::compile(&text, SLOPPY, options).expect(&text);
        let index =
            |f: &ep9_bytecode::Function| f.source_start == 0 && f.kind != FunctionKind::Script;
        let f = unit.functions.iter().position(index).expect("f");
        let code = &unit.functions[f];
        let here = code.positions.iter().filter(|p| p.source_offset == at);
        let answers: Vec<_> = here
            .map(|p| {
                let (f, at) = (FunctionId(f as u32), p.bytecode_offset);
                let place = trace_place(&unit, f, at, true).expect("a parse can tell");
                // (without one: the same, or no answer)
                let quick = trace_place(&unit, f, at, false);
                assert!(quick.is_none_or(|quick| quick == place), "{text}");
                place
            })
            .collect();
        let want = (v8 != at).then_some(v8);
        assert!(answers.contains(&want), "{answers:?}, not {want:?}: {text}");
    }
}

/// A text over [`super::MAX_TEXT`] is parsed too, but a thread does it for a few megabytes only. A long
/// chain of operators needs no more stack than the worker has.
#[test]
fn a_long_text_has_places() {
    let long = " ".repeat(100_000);
    let long = format!("function f(o) {{ return o['k'](1); {long} }}");
    let chain = format!(
        "function f(o) {{ return o['k'](1){}; }}",
        " + o".repeat(15_000)
    );
    on_new_thread(move || {
        let (u, f, at) = unit(&chain);
        assert_eq!(trace_place(&u, f, at, true), Some(Some(29)));
        assert_eq!(trace_place(&u, f, at, false), None);
        let (u, f, at) = unit(&long);
        let answers = (0..60).filter(|_| trace_place(&u, f, at, true).flatten().is_some());
        assert!((35..45).contains(&answers.count()));
    });
}

/// All places of a function with many statements, and the callees of a call that is very deep: each answer looks at its own
/// statement only, and with no recursion.
#[test]
fn a_long_function_has_places() {
    let sums = "a + b; ".repeat(40_000);
    let sums = format!("function f(a, b) {{ {sums} return f(1); }}");
    let calls = format!("{}1{}", "g(".repeat(1_000), ")".repeat(1_000));
    on_new_thread(move || {
        let (u, f, _) = unit(&sums);
        let start = std::time::Instant::now();
        let places = &u.functions[f.0 as usize].positions;
        assert!(places.len() > 40_000);
        for p in places.iter() {
            assert!(trace_place(&u, f, p.bytecode_offset, false).is_none_or(|p| p.is_none()));
        }
        // (0.1 s in a debug build; with a look at all later places 100 s and more)
        let time = start.elapsed();
        assert!(time < std::time::Duration::from_secs(10), "{time:?}");
        let (u, f, _) = unit(&calls);
        let loads: Vec<_> = Instructions::new(&u.functions[f.0 as usize].bytecode)
            .map(|i| i.expect("valid code"))
            .filter(|i| i.opcode == ep9_bytecode::Opcode::LdaGlobal)
            .map(|i| i.offset)
            .collect();
        assert_eq!(loads.len(), 1_000);
        // (V8: a callee has the place of the step before it, so all have the one of the statement)
        let last = trace_place(&u, f, loads[999], true);
        assert_eq!(last, trace_place(&u, f, loads[0], true));
    });
}
