//! The shared routines of T1 (`ep9_baseline` `templates/shared.rs`) in each form that a site can
//! have. The library gives the first sites of a function blocks of their own, and the sites past a
//! limit no in-line path; a small program has only first sites. Here the plan of the hook changes
//! the 2 numbers, so each site of each program takes each form:
//!
//! ```text
//!  own_sites  sites_max   the 2nd case of a site       a named access
//!  16         256         a block of the site          in line               (the library)
//!  0          256         the shared routine           in line
//!  0          1           the shared routine           the 1st in line, then the whole routine
//!  0          0           the miss                     the family entry      (no routine)
//! ```
//!
//! | Test | It shows |
//! |---|---|
//! | `each_site_form_gives_the_t0_results_and_facts` | the e2e programs of the loads, the stores, the numbers, the equality tests, and the elements, in both control forms: the T0 result, and the T0 facts of every function (H38 R11) |
//! | `the_shared_routine_is_what_runs` | the negative controls: code with a changed fact (the next field, a changed int32 tag, `true` and `false` changed) gives a changed result where a routine answers |
//! | `a_global_store_needs_the_barrier` | the store of a new cell to a global name: the miss; with the barrier left out, the text |
//! | `a_global_and_an_element_past_the_cap_take_the_routine` | the same for the global loads and the keyed loads past the site cap, and each way out of the routine of the keyed loads |
//! | `a_later_binding_ends_the_hits_of_the_global_routine` | the way out of the routine of the global loads: a later `let` hides a property of the global object; and `typeof` of a global takes the routine |
//! | `an_added_field_needs_the_barrier` | the add of a field that holds a new cell: the miss for an old object, the routine for a new one; with the barrier left out, the routine for both |
//! | `each_site_form_under_gc_stress` | a small program of all routines with a collection before each allocation and the heap check after it |
//!
//! The isolate has the builtins of `ep9_vm` only, as in `t1_ic.rs`; the programs that need the
//! others (TypedArrays, `Function`) are in the e2e corpus, and `t1_shared.rs` of ep9_cli reads their
//! facts. Each test runs on a worker thread with a time guard.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::Control;
use ep9_vm::{Args, Cx, Dispatch, Feedback, Isolate, JsResult, Local};
use t1::{Plan, control_here, isolate_of, plan, seen};

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after `secs`
/// seconds. A panic in the worker is the test's panic.
fn guarded(secs: u64, f: impl FnOnce() + Send + 'static) {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            f();
            let _ = tx.send(());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after {secs} s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

/// The 2 arms: the control form and the dispatch that runs it.
const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::DEFAULT),
    (Control::Threaded, Dispatch::Sibling),
];

/// The site forms: `own_sites`, `sites_max` (`None`: the library number).
const FORMS: [(Option<u32>, Option<u32>); 4] = [
    (None, None),
    (Some(0), None),
    (Some(0), Some(1)),
    (Some(0), Some(0)),
];

/// The plan of a site form: the code of the library producer (no count).
fn site_form(control: Control, (own_sites, sites_max): (Option<u32>, Option<u32>)) -> Plan {
    Plan {
        control,
        own_sites,
        sites_max,
        count: false,
        ..Plan::default()
    }
}

/// `hDefine(o, key, desc)`: `Object.defineProperty`.
fn h_define<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(args.get(0))?;
    let key = cx.to_property_key(args.get(1))?;
    let desc = cx.to_property_descriptor(args.get(2))?;
    cx.define_property_or_throw(o, key, desc)?;
    Ok(args.get(0))
}

/// `hSetProto(o, proto)`: `Object.setPrototypeOf`.
fn h_set_proto<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(args.get(0))?;
    cx.set_prototype_of(o, args.get(1))?;
    Ok(args.get(0))
}

/// `hProto(v)`: the prototype of `ToObject(v)`.
fn h_proto<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let o = cx.to_object(args.get(0))?;
    cx.get_prototype_of(o)
}

/// `hPrevent(o)`: `Object.preventExtensions`.
fn h_prevent<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(args.get(0))?;
    cx.prevent_extensions(o)?;
    Ok(args.get(0))
}

/// `hString(v)`: `ToString(v)`.
fn h_string<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.to_string(args.get(0))?.into())
}

/// `hSymbol(description)`: a new symbol.
fn h_symbol<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_symbol(args.get(0))?.into())
}

/// `hProxy(target, handler)`: a new proxy.
fn h_proxy<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(cx.proxy_create(args.get(0), args.get(1))?.into())
}

/// The builtins of the programs that the bare isolate has not.
const PRELUDE: &str = "
    var String = function (v) { return typeof v === 'symbol' ? 'a symbol' : hString(v); };
    var Number = function (v) { return +v; };
    var Symbol = function (d) { return hSymbol(d); };
    var Proxy = function (target, handler) { return hProxy(target, handler); };
    String.prototype = hProto('s');
    Number.prototype = hProto(1);
    Object.defineProperty = hDefine;
    Object.setPrototypeOf = hSetProto;
    Object.create = function (proto) { return hSetProto({}, proto); };
    Object.freeze = function (o) {
      for (const k in o) hDefine(o, k, {writable: false, configurable: false});
      return hPrevent(o);
    };
    Object.is = function (a, b) { return a === b ? a !== 0 || 1 / a === 1 / b : a !== a && b !== b; };
    hDefine([].constructor.prototype, 'map', {value: function (f) {
      const r = []; for (let i = 0; i < this.length; i++) r.push(f(this[i], i)); return r;
    }});
";

/// The result of one run: the completion text or the message of the uncaught exception, and the
/// facts records of every function, 1 line each.
type Run = (Result<String, String>, Vec<String>);

/// Runs [`PRELUDE`] with no plan, then `src` as a script in `iso` with the hook under `p`
/// (`None`: T0 only).
fn run(iso: &mut Isolate, src: &str, p: Option<Plan>) -> Run {
    iso.register_host_function("hDefine", 3, h_define);
    iso.register_host_function("hSetProto", 2, h_set_proto);
    iso.register_host_function("hProto", 1, h_proto);
    iso.register_host_function("hPrevent", 1, h_prevent);
    iso.register_host_function("hString", 1, h_string);
    iso.register_host_function("hSymbol", 1, h_symbol);
    iso.register_host_function("hProxy", 2, h_proxy);
    plan(None);
    let compile = |src: &str| {
        ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
            .expect("the script compiles")
    };
    iso.with_cx(|cx| cx.run_script(compile(PRELUDE), "prelude.js").map(|_| ()))
        .map_err(|e| e.message)
        .expect("the prelude runs");
    let unit = compile(src);
    let hash = unit.content_hash();
    plan(p);
    let text = iso
        .with_cx(|cx| {
            let v = cx.run_script(unit, "t.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e: ep9_vm::Exception| e.message);
    for s in seen() {
        let generator = matches!(&s.result, Err(e) if e == "refused Generator");
        assert!(s.result.is_ok() || generator, "no code: {s:?}");
    }
    plan(None);
    let facts = ep9_vm::abi::export_facts(iso, &hash).expect("the unit is loaded");
    let facts = facts.records().map(|(k, v)| format!("{k:?} {v:?}"));
    (text, facts.collect())
}

/// The programs of the e2e corpus that need no other builtins, as scripts whose completion is the
/// text they print. The int32 program has fewer values here.
fn programs() -> Vec<(&'static str, String)> {
    macro_rules! program {
        ($($name:literal),*) => {
            [$(($name, include_str!(concat!("../../ep9_cli/tests/e2e/", $name)))),*]
        };
    }
    let all = program![
        "arith/int32-edges.js",
        "arith/number-edges.js",
        "arith/int32-divide.js",
        "conv/truth-values.js",
        "conv/masks-and-constants.js",
        "arrays/keyed-elements.js",
        "objects/ic-states.js",
        "objects/ic-stores.js",
        "scope/global-loads.js",
        "objects/keyed-names.js",
        "objects/keyed-chain.js",
        "scope/global-stores.js"
    ];
    all.into_iter()
        .map(|(name, src)| {
            let end = "\nprint(out.trimEnd());\n";
            assert!(src.ends_with(end), "{name}: the program prints `out`");
            let mut src = src.replace(end, "\nout;\n");
            if name == "arith/int32-edges.js" {
                let at = src.find("\nconst V = ").expect("the values") + 1;
                let to = at + src[at..].find('\n').expect("the end of the line");
                src.replace_range(
                    at..to,
                    "const V = [1, -2, 2147483647, -2147483648, 0.5, '7'];",
                );
            }
            (name, src)
        })
        .collect()
}

#[test]
fn each_site_form_gives_the_t0_results_and_facts() {
    guarded(300, || {
        for (name, src) in programs() {
            for (control, dispatch) in ARMS {
                // A debug sibling call is a real call: a long T0 run nests a native frame per
                // instruction there.
                let short = name.starts_with("objects/") && name != "objects/keyed-chain.js";
                let long = !short && name != "arith/int32-edges.js";
                if cfg!(debug_assertions) && dispatch == Dispatch::Sibling && long {
                    continue;
                }
                let isolate = || isolate_of(dispatch, Feedback::FULL, false);
                let want = run(&mut isolate(), &src, None);
                let text = want
                    .0
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{name}: T0 throws {e}"));
                assert!(!text.contains("ReferenceError"), "{name}: {text}");
                for form in FORMS {
                    let what = format!("{name} {control:?} {form:?}");
                    let got = run(&mut isolate(), &src, Some(site_form(control, form)));
                    let lines = got.0.iter().flat_map(|t| t.lines());
                    for (g, w) in lines.zip(text.lines()) {
                        assert_eq!(g, w, "{what}: the first line that is not T0's");
                    }
                    assert_eq!(got.0, want.0, "{what}");
                    for (g, w) in got.1.iter().zip(&want.1) {
                        assert!(same_fact(control, g, w), "{what}: the facts: {g}, not {w}");
                    }
                    assert_eq!(got.1.len(), want.1.len(), "{what}: the facts");
                }
            }
        }
    });
}

/// True if `got` is the record `want`, or a call record with a greater count in form N: there a
/// construct of a function with code records each time (`t1_ic.rs`, `same_fact`).
fn same_fact(control: Control, got: &str, want: &str) -> bool {
    let split = |s: &str| -> Option<(String, u64)> {
        let (head, rest) = s.split_once(" Call(CallFacts { count: ")?;
        let (count, tail) = rest.split_once(',')?;
        Some((format!("{head}{tail}"), count.parse().ok()?))
    };
    let more = match (split(got), split(want)) {
        (Some((g, n)), Some((w, m))) => g == w && n >= m,
        _ => false,
    };
    got == want || more && control_here(control) == Control::Nested
}

/// What a plan changes for a negative control.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// The load reads, or the store writes, the next field or element.
    Next,
    /// An int32 that the code boxes has bit 1 set.
    Tag,
    /// `true` and `false`.
    Flip,
}

#[test]
fn the_shared_routine_is_what_runs() {
    use Change::*;
    // `f(...ARGS)` 4 times: the first call fills the slot in T0 or in the miss, the last 2 give the
    // result `real`, or `changed` with the changed code. Each in-line path misses on the operands.
    // `warm` makes the case of a name of a prototype, which comes only after some loads.
    let rows: [(&str, &str, &str, Change, &str, &str); 45] = [
        ("a name key", "return a[b]", "P, 'x'", Next, "1", "2"),
        ("not a string", "return !a", "'x'", Flip, "false", "true"),
        ("not 0.5", "return !a", "0.5", Flip, "false", "true"),
        ("not NaN", "return !a", "NaN", Flip, "true", "false"),
        ("not a symbol", "return !a", "sym", Flip, "false", "true"),
        ("not 0n", "return !a", "0n", Flip, "true", "false"),
        (
            "a name key out of line",
            "return a[b]",
            "W, 'x'",
            Next,
            "1",
            "2",
        ),
        (
            "a name key of a prototype",
            "return a[b]",
            "warm(Object.create(P)), 'x'",
            Next,
            "1",
            "2",
        ),
        (
            "a name key of a prototype, out of line",
            "return a[b]",
            "warm(Object.create(W)), 'x'",
            Next,
            "1",
            "2",
        ),
        (
            "proto field",
            "return a.x",
            "Object.create(P)",
            Next,
            "1",
            "2",
        ),
        (
            "field out of line",
            "return a.x",
            "wide({}, 1, 2)",
            Next,
            "1",
            "2",
        ),
        (
            "proto field out of line",
            "return a.x",
            "Object.create(W)",
            Next,
            "1",
            "2",
        ),
        (
            "array length",
            "return a.length",
            "[5, 6, 7]",
            Next,
            "3",
            "11",
        ),
        ("string length", "return a.length", "'abc'", Next, "3", "11"),
        (
            "a double",
            "a.x = b; return a",
            "{x: 1.5, y: 2.5}, 0.5",
            Next,
            "0.5",
            "1.5",
        ),
        (
            "an object",
            "a.x = b; return a",
            "{x: old, y: old}, now",
            Next,
            "now",
            "old",
        ),
        (
            "out of line",
            "a.x = 7; return a",
            "wide({}, 1, 2)",
            Next,
            "7",
            "1",
        ),
        (
            "an added field",
            "a.x = b; return a",
            "{}, 9",
            Next,
            "9",
            "undefined",
        ),
        ("a product by 3", "return a * 3", "1.5", Next, "4.5", "9"),
        ("a minus", "return -a", "1.5", Next, "-1.5", "-3"),
        ("a sum", "return a + b", "1.5, 2", Next, "3.5", "7"),
        ("an exact a / b", "return a / b", "20, 4", Tag, "5", "7"),
        ("a fraction a / b", "return a / b", "7, 2", Next, "3.5", "7"),
        (
            "a double a / b",
            "return a / b",
            "1.5, 2",
            Next,
            "0.75",
            "1.5",
        ),
        ("an exact a / 6", "return a / 6", "30", Tag, "5", "7"),
        ("a fraction a / 4", "return a / 4", "7", Next, "1.75", "3.5"),
        (
            "a double a / -3",
            "return a / -3",
            "4.5",
            Next,
            "-1.5",
            "-3",
        ),
        ("a double | 5", "return a | 5", "8.5", Tag, "13", "15"),
        ("2 doubles", "return a | b", "8.5, 5.5", Tag, "13", "15"),
        ("a double << 2", "return a << b", "1.5, 2", Tag, "4", "14"),
        ("a >> b", "return a >> b", "16, 2", Tag, "4", "6"),
        ("a >>> b", "return a >>> b", "16, 2", Tag, "4", "6"),
        (
            "2 strings",
            "return a === b",
            "'a', 'a'",
            Flip,
            "true",
            "false",
        ),
        (
            "2 lengths",
            "return a == b",
            "'a' + a1, 'abc' + a1",
            Flip,
            "false",
            "true",
        ),
        (
            "2 objects",
            "return a === b",
            "{}, {}",
            Flip,
            "false",
            "true",
        ),
        (
            "2 symbols",
            "return a === b",
            "sym, sym",
            Flip,
            "true",
            "false",
        ),
        (
            "2 booleans",
            "return a === b",
            "true, true",
            Flip,
            "true",
            "false",
        ),
        (
            "null",
            "return a == b",
            "null, undefined",
            Flip,
            "true",
            "false",
        ),
        (
            "an object and null",
            "return a == null",
            "{}",
            Flip,
            "false",
            "true",
        ),
        ("a mix", "return a === b", "1, 'a'", Flip, "false", "true"),
        (
            "2 doubles ===",
            "return a === b",
            "0.5, 0.5",
            Flip,
            "true",
            "false",
        ),
        ("less", "return a < b", "0.5, 1", Flip, "true", "false"),
        (
            "instanceof",
            "return a instanceof b",
            "new C(), C",
            Flip,
            "true",
            "false",
        ),
        (
            "no instance",
            "return a instanceof b",
            "{}, C",
            Flip,
            "false",
            "true",
        ),
        (
            "no object",
            "return a instanceof b",
            "k ? 5 : new C(), C",
            Flip,
            "false",
            "true",
        ),
    ];
    const F: u32 = 20;
    guarded(120, move || {
        for (name, body, args, change, real, changed) in rows {
            // The functions of the prelude have the first function ids.
            let first: String = (1..F).map(|i| format!("function q{i}() {{}} ")).collect();
            let src = format!(
                "{first} function f(a, b) {{ {body}; }}
                 function C() {{}}
                 function warm(o) {{ const k = 'x'; for (let i = 0; i < 200; i++) o[k]; return o; }}
                 function show(v) {{ return String(typeof v === 'object' ? v.x : v); }}
                 const old = {{toString() {{ return 'old'; }}}}, now = {{toString() {{ return 'now'; }}}};
                 function wide(o, x, y) {{ for (let i = 0; i < 20; i++) o['p' + i] = i; o.x = x; o.y = y; return o; }}
                 const a1 = 'b', sym = Symbol('s'), P = {{x: 1, y: 2}}, W = wide({{}}, 1, 2); let r = [];
                 for (let k = 0; k < 4; k++) r.push(show(f({args})));
                 r[2] + ',' + r[3];"
            );
            for (control, dispatch) in ARMS {
                let go = |changed: bool| {
                    let on = |c: Change| changed && change == c;
                    let p = Plan {
                        ic_bias: if on(Next) { 8 } else { 0 },
                        slot_bias: if on(Next) { 8 } else { 0 },
                        tag_bits: if on(Tag) { 2 } else { 0 },
                        flip_bool: on(Flip),
                        only: Some(F),
                        ..site_form(control, FORMS[1])
                    };
                    run(
                        &mut isolate_of(dispatch, Feedback::FULL, false),
                        &src,
                        Some(p),
                    )
                    .0
                };
                let what = format!("{name} {:?}", control_here(control));
                assert_eq!(go(false), Ok(format!("{real},{real}")), "{what}");
                assert_eq!(
                    go(true),
                    Ok(format!("{changed},{changed}")),
                    "{what}: changed code"
                );
            }
        }
    });
}

/// Runs `src` in `iso` under `p` and gives its text.
fn text(iso: &mut Isolate, src: &str, p: Plan) -> String {
    run(iso, src, Some(p))
        .0
        .unwrap_or_else(|e| panic!("throws {e}"))
}

/// The sites past the cap (`sites_max`): the first site of `f` takes the one in-line path, and the
/// global load and the keyed loads after it call the routine of the function. The changed code reads
/// the next field of the global object and the next element.
#[test]
fn a_global_and_an_element_past_the_cap_take_the_routine() {
    let rows = [
        ("return g1", "[1], 0", "10", "20"),
        ("return a[k]", "[1, 2, 3, 4], 1", "2", "3"),
        ("return a[k]", "['p', 'q', 'r', 's'], 1", "q", "r"),
        ("return a[k]", "[0.5, 1.5, 2.5, 3.5], 1", "1.5", "2.5"),
        // The miss of the routine: past the end, a hole, a name, a negative key, no Array.
        ("return a[k]", "[1, 2, 3, 4], 4", "undefined", "undefined"),
        ("return a[k]", "[1, , 3], 1", "undefined", "3"),
        ("return a[k]", "[1, 2], 'length'", "2", "2"),
        ("return a[k]", "[1, 2], -1", "undefined", "undefined"),
        ("return a[k]", "'xyz', 1", "y", "y"),
        // A site that has seen another object does not call the routine.
        (
            "return a[k]",
            "k < 2 ? { 1: 2 } : [1, 2, 3, 4], 1",
            "2",
            "2",
        ),
    ];
    guarded(120, move || {
        for (body, args, real, changed) in rows {
            let first: String = (1..20).map(|i| format!("function q{i}() {{}} ")).collect();
            let src = format!(
                "{first} function f(o, a, k) {{ o.z; {body}; }}
                 var g0 = 5, g1 = 10, g2 = 20, g3 = 30; const r = [];
                 for (let k = 0; k < 500; k++); // past the record window: a keyed load misses there
                 for (let k = 0; k < 4; k++) r.push(f({{z: 0, y: 0}}, {args}));
                 r[2] + ',' + r[3];"
            );
            for (control, dispatch) in ARMS {
                for (slot_bias, want) in [(0, real), (8, changed)] {
                    let p = Plan {
                        slot_bias,
                        only: Some(20),
                        ..site_form(control, FORMS[2])
                    };
                    let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                    let what = format!("{body} {args} {:?} {slot_bias}", control_here(control));
                    assert_eq!(text(&mut iso, &src, p), format!("{want},{want}"), "{what}");
                }
            }
        }
    });
}

/// A binding of a later script hides a property of the global object (`t1_ic.rs`,
/// `a_later_binding_hides_the_global_property`), at a site past the cap: only the shape of the lexical
/// record in the routine ends the hits. And the routine serves `typeof` of a global.
#[test]
fn a_later_binding_ends_the_hits_of_the_global_routine() {
    guarded(60, || {
        for (control, dispatch) in ARMS {
            for (slot_bias, first, second) in
                [(0, "1,1,1,number", "2,2,2,string"), (8, "7,7,7,string", "")]
            {
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                plan(Some(Plan {
                    slot_bias,
                    ..site_form(control, FORMS[2])
                }));
                let scripts = [
                    (
                        "this.g0 = 0; this.ga = 1; this.gb = 7; this.gt = 5; this.gu = 'u';
                         function f(o) { o.z; return ga; } function t(o) { o.z; return typeof gt; }
                         const o = { z: 0, y: 0 }; f(o); f(o); t(o); t(o); [f(o), f(o), f(o), t(o)] + ''",
                        first,
                    ),
                    ("let ga = 2, gt = 's'; [f(o), f(o), f(o), t(o)] + ''", second),
                ];
                for (src, want) in scripts.into_iter().filter(|s| !s.1.is_empty()) {
                    let sloppy = ep9_frontend::Strictness::Sloppy;
                    let unit = ep9_frontend::compile_script_with_completion(src, sloppy)
                        .expect("the script compiles");
                    let got = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| cx.display(v)));
                    let what = format!("{:?} {slot_bias}", control_here(control));
                    assert_eq!(got.map_err(|e| e.message), Ok(want.into()), "{what}");
                }
                plan(None);
            }
        }
    });
}

/// The add of a field that holds a new cell: the barrier test of the routine sends an old object to
/// the miss, and a new one stays in the routine. Without the test (`drop_barrier`) both do. The
/// biased store shows which path did it: the routine writes the next field.
#[test]
fn an_added_field_needs_the_barrier() {
    guarded(120, || {
        for (control, dispatch) in ARMS {
            for (drop_barrier, want) in [(false, "miss,routine"), (true, "routine,routine")] {
                let p = Plan {
                    slot_bias: 8,
                    drop_barrier,
                    only: Some(20),
                    ..site_form(control, FORMS[1])
                };
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                iso.register_host_function("hGc", 0, |cx, _, _, _| {
                    cx.collect_garbage();
                    Ok(Local::undefined())
                });
                let first: String = (1..20).map(|i| format!("function q{i}() {{}} ")).collect();
                let src = format!(
                    "{first} function f(o, v) {{ o.x = v; }}
                     const old = {{}}; hGc(); hGc();
                     for (let i = 0; i < 3; i++) f({{}}, {{i}});
                     const how = (o) => o.x === undefined ? 'routine' : 'miss'; const r = [];
                     f(old, {{}}); r.push(how(old));
                     const young = {{}}; f(young, {{}}); r.push(how(young)); r.join();"
                );
                assert_eq!(text(&mut iso, &src, p), want, "{control:?} {drop_barrier}");
            }
        }
    });
}

/// The store of a new cell to a global name: the barrier test sends it to the miss, because the host
/// (the global object, or its cell of out-of-line fields) is old. Without the test (`drop_barrier`)
/// the text does it. The biased store shows which one did it: the text writes the next field.
#[test]
fn a_global_store_needs_the_barrier() {
    guarded(120, || {
        for (control, dispatch) in ARMS {
            for (drop_barrier, want) in [(false, "text,miss"), (true, "text,text")] {
                let p = Plan {
                    slot_bias: 8,
                    drop_barrier,
                    only: Some(20),
                    ..site_form(control, FORMS[1])
                };
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                iso.register_host_function("hGc", 0, |cx, _, _, _| {
                    cx.collect_garbage();
                    Ok(Local::undefined())
                });
                let first: String = (1..20).map(|i| format!("function q{i}() {{}} ")).collect();
                let src = format!(
                    "{first} function f(v) {{ g1 = v; }}
                     var g0 = 0, g1 = 0, g2 = 0, g3 = 0; hGc(); hGc();
                     for (let i = 0; i < 3; i++) f(i);
                     const how = (v) => {{ g1 = null; f(v); return g1 === v ? 'miss' : 'text'; }};
                     how(1); how(2) + ',' + how({{}});"
                );
                assert_eq!(text(&mut iso, &src, p), want, "{control:?} {drop_barrier}");
            }
        }
    });
}

/// Every routine, with a cell in each operand that can hold one, and shapes that die.
const SMALL: &str = "function C(v) { this.v = v; this.w = {v}; this.x = 's' + v; this.y = v / 2; }
    function late(o, v) { o.p0 = v; o.p1 = {v}; o.p2 = 's' + v; o.p3 = [v]; o.p4 = v / 2; o.p5 = o.p1; o.p6 = v; o.p7 = {v}; return o; }
    function sum(o) { return o.p0 + o.p1.v + o.p2.length + o.p3[0] + o.p4 + o.p5.v + o.p6 + o.p7.v; }
    function same(a, b) { return (a === b) + 2 * (a == b) + 4 * (a == null); }
    function bits(a, b) { return (a | b) ^ (a << b) ^ (a >>> 1) ^ -a ^ a * 3; }
    function of(o, c) { return o instanceof c; }
    function set(a, i, v) { a[i] = v; return a[i]; }
    function key(o, k) { return o[k]; }
    var top; function put(v) { top = v; return top; }
    let s = 0; const keep = {}, sub = Object.create({deep: {v: 7}}); const names = ['v', 'x', 'y'];
    for (let i = 0; i < 10; i++) {
      const c = new C(i), o = {}; o['q' + i % 4] = i; const l = late(o, i);
      s += c.w.v + c.x.length + c.y + sum(l) + same(c, l) + same('s' + i, c.x) + same(null, undefined) + same(c, null);
      s += bits(i, 3) + bits(i + 0.5, 2) + of(c, C) + of(l, C) + of(i, C) + sub.deep.v + (sub.gone === undefined);
      s += key(c, names[i % 3]) + key(l, 'p' + i % 8) + key(l, 'p6') + put(i) + put({v: i}).v + put('s' + i).length;
      keep.k = {i}; s += keep.k.i + set([{}, 1], 0, {i}).i + set([1, 2], 1, i) + set([0.5], 0, i) + set(Object.create([{}]), 0, {i}).i;
    }
    s;";

#[test]
fn each_site_form_under_gc_stress() {
    guarded(300, || {
        for (control, dispatch) in ARMS {
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let want = run(&mut iso, SMALL, None).0.expect("T0 ends");
            for form in FORMS {
                let mut iso = isolate_of(dispatch, Feedback::FULL, true);
                let got = text(&mut iso, SMALL, site_form(control, form));
                assert_eq!(got, want, "{control:?} {form:?}");
                assert!(iso.gc_stats().collections > 100, "no GC stress");
            }
        }
    });
}
