//! T1 S6 code runs: the inline int32 paths and the inline named load. The hook of `common/t1.rs` translates each function
//! at its offer under `TierStart::FirstEntry`, and the next calls of the function enter the code.
//! Each script runs in 2 arms against T0: form N with the default dispatch, and form T with
//! `Dispatch::Sibling` (Windows: the hook makes form N there).
//!
//! | Test | It shows |
//! |---|---|
//! | `int32_scripts_give_the_t0_results` | with and without the instruction count (a compare jumps for the `JumpIf` after it only without it), each opcode with an int32 path (the e2e program `arith/int32-edges.js`), with small values, the int32 edges, overflow both ways, `>>> 0` of a negative value, shift counts past 31, and the operands that miss (doubles, -0, NaN, strings, null, undefined, a boolean, objects with a `valueOf` that gives a value or throws): the T0 result of each call |
//! | `ic_scripts_give_the_t0_results` | the e2e programs `objects/ic-methods.js` (method sites) and `objects/ic-states.js`: own fields in the object and out of line, 2 to 6 shapes at 1 site, a property added, deleted, made an accessor and back, a dictionary-mode object, a prototype whose value is set, deleted, made an accessor, hidden, or that changes, receivers that are no object, a proxy, the Star form into the object register, shapes that die: the T0 result of each load |
//! | `the_inline_int32_op_is_what_runs` | the negative controls: code with another int32 tag gives another result of the arithmetic, and code with `true` and `false` changed gives the other answer of each compare. So the inline paths make the results, not the miss entry |
//! | `the_inline_load_is_what_runs` | the negative control `ic_bias`: the inline path gives the value of the next field, the miss entry gives the right one. So the result of each call shows which path gave it: the first execution, a wrong shape, 2 and 5 shapes at 1 site, a deleted property, an accessor in the place of the field, a dictionary-mode object, a receiver that is no object; and for a prototype field: a new value, a deleted property, an accessor, another prototype at each step of the chain, a nearer property, the other handler kinds, a string and a symbol. Each row runs at a data site and at a method site (head 3b); a data site has no prototype path |
//! | `the_site_hits_after_a_gc_in_the_frame` | a collection between 2 loads of 1 frame, with the same control: both loads hit (the data register and the slot are good after the GC) |
//! | `r11_facts_are_the_t0_facts` | rule R11: the facts records of every function after a T1 run are those after a T0 run, under feedback `full` and `ics_only`; no GC runs in a compared run |
//! | `s6_scripts_under_gc_stress` | the scripts (debug: a small one) with a GC before each allocation and the heap check after it |
//! | `r1_a_leave_at_each_offset_of_the_s6_scripts` | rule R1 in form T: a leave for T0 at each offset of each function gives the T0 result (release only: 1 run per offset) |
//! | `head_2_scripts_give_the_t0_results`, `head_2_facts_are_the_t0_facts`, `head_2_scripts_under_gc_stress`, `r1_a_leave_at_each_offset_of_the_head_2_scripts` | the same 4 checks for the programs of head 2, 1 per family of inline paths |
//! | `the_head_2_path_is_what_runs` | the negative controls of head 2: changed code gives a changed result where the inline path answers, and the right result where a guard sent the instruction to the table entry |
//!
//! The isolate of these tests has the builtins of `ep9_vm` only (`ep9_tier` has no edge to
//! `ep9_builtins`), so [`PRELUDE`] makes the others that the programs use, over host functions.
//!
//! Every test body runs on a worker thread with a 60 s guard (R1: 120 s).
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
/// seconds (the queue has no job time limit). A hung thread ends with the test process. A panic
/// in the worker is the test's panic.
fn guarded_for(secs: u64, f: impl FnOnce() + Send + 'static) {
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

fn guarded(f: impl FnOnce() + Send + 'static) {
    guarded_for(60, f);
}

/// The 2 arms: the control form and the dispatch that runs it.
const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::DEFAULT),
    (Control::Threaded, Dispatch::Sibling),
];

/// The plan of the arm `control` with nothing changed: the code of the library producer (no
/// count).
fn arm(control: Control) -> Plan {
    Plan {
        control,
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

/// The result of one run: the completion text or the message of the uncaught exception, the
/// facts records of every function (1 line each), and the number of GCs.
struct Run {
    text: Result<String, String>,
    facts: Vec<String>,
    gcs: u64,
}

/// Runs [`PRELUDE`] with no plan, then `src` as a script in `iso` with the hook under `p`
/// (`None`: T0 only).
fn run(iso: &mut Isolate, src: &str, p: Option<Plan>) -> (Run, Vec<t1::Seen>) {
    iso.register_host_function("hDefine", 3, h_define);
    iso.register_host_function("hSetProto", 2, h_set_proto);
    iso.register_host_function("hProto", 1, h_proto);
    iso.register_host_function("hPrevent", 1, h_prevent);
    iso.register_host_function("hString", 1, h_string);
    iso.register_host_function("hSymbol", 1, h_symbol);
    iso.register_host_function("hProxy", 2, h_proxy);
    plan(None);
    let prelude =
        ep9_frontend::compile_script_with_completion(PRELUDE, ep9_frontend::Strictness::Sloppy)
            .expect("the prelude compiles");
    iso.with_cx(|cx| cx.run_script(prelude, "prelude.js").map(|_| ()))
        .map_err(|e| e.message)
        .expect("the prelude runs");
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let hash = unit.content_hash();
    plan(p);
    let before = iso.gc_stats().collections;
    let text = iso
        .with_cx(|cx| {
            let v = cx.run_script(unit, "t.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e: ep9_vm::Exception| e.message);
    let gcs = iso.gc_stats().collections - before;
    let offers = seen();
    plan(None);
    let facts = ep9_vm::abi::export_facts(iso, &hash).expect("the unit is loaded");
    let facts = facts
        .records()
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .collect();
    (Run { text, facts, gcs }, offers)
}

/// The T0 run of `src` with `dispatch` (the same isolate form as the T1 run: each function has
/// its vector at its first call). A ReferenceError in the text is a builtin that [`PRELUDE`]
/// does not make: the run would compare error lines.
fn t0(src: &str, dispatch: Dispatch, feedback: Feedback) -> Run {
    let r = run(&mut isolate_of(dispatch, feedback, false), src, None).0;
    let text = r.text.as_ref().unwrap_or_else(|e| panic!("T0 throws {e}"));
    assert!(!text.contains("ReferenceError"), "{text}");
    r
}

/// Fails at the first line of `got` that is not the line of `want`.
fn same_text(got: &Result<String, String>, want: &Result<String, String>, what: &str) {
    if got == want {
        return;
    }
    if let (Ok(g), Ok(w)) = (got, want) {
        for (g, w) in g.lines().zip(w.lines()) {
            assert_eq!(g, w, "{what}: the first line that is not T0's");
        }
    }
    panic!("{what}: T1 gives {got:?}, T0 gives {want:?}");
}

/// Each function of `offers` got code (but the script, and a class constructor, which T1
/// refuses: `Refusal::ClassConstructor`).
fn all_compiled(offers: &[t1::Seen], what: &str) {
    let class = |s: &t1::Seen| matches!(&s.result, Err(e) if e == "refused ClassConstructor");
    let functions: Vec<_> = offers
        .iter()
        .filter(|s| s.function_id != 0 && !class(s))
        .collect();
    assert!(!functions.is_empty(), "{what}: no function got an offer");
    for s in functions {
        assert!(s.result.is_ok(), "{what}: no code: {s:?}");
    }
}

/// The program `src` of the e2e corpus as a script whose completion is the text it prints.
fn as_script(src: &str) -> String {
    assert!(
        src.ends_with("\nprint(out.trimEnd());\n"),
        "the program prints `out`"
    );
    src.replace("\nprint(out.trimEnd());\n", "\nout;\n")
}

/// The int32 program with the values `v`.
fn int32_script(v: &str) -> String {
    let src = as_script(include_str!("../../ep9_cli/tests/e2e/arith/int32-edges.js"));
    let at = src.find("\nconst V = ").expect("the values") + 1;
    let end = at + src[at..].find('\n').expect("the end of the line");
    format!("{}const V = {v};{}", &src[..at], &src[end..])
}

/// The named-load program.
fn ic_script() -> String {
    as_script(include_str!("../../ep9_cli/tests/e2e/objects/ic-states.js"))
}

/// The program of the method form of the load (head 3b).
fn method_script() -> String {
    as_script(include_str!(
        "../../ep9_cli/tests/e2e/objects/ic-methods.js"
    ))
}

/// Every kind of operand.
const ALL_VALUES: &str = "[0, 1, -1, 5, -7, 2147483647, -2147483648, 2147483646, -2147483647,
    1073741824, 0.5, -0, NaN, 1e10, '12', 'x', null, undefined, true,
    { valueOf() { return 9; } }, { valueOf() { throw 5; } }]";

/// The edges and 2 operands that miss.
const FEW_VALUES: &str = "[1, -2, 2147483647, -2147483648, 0.5, '7']";

/// The values for a run with `dispatch`: a debug sibling call is a real call, so a long T0 run
/// nests a native frame per instruction there.
fn values(dispatch: Dispatch) -> &'static str {
    if cfg!(debug_assertions) && dispatch == Dispatch::Sibling {
        FEW_VALUES
    } else {
        ALL_VALUES
    }
}

/// Programs, each with its arm.
type Runs = Vec<((Control, Dispatch), String)>;

/// Each arm with each program.
fn arms_and_scripts() -> Runs {
    ARMS.into_iter()
        .flat_map(|arm| {
            [
                (arm, int32_script(FEW_VALUES)),
                (arm, ic_script()),
                (arm, method_script()),
            ]
        })
        .collect()
}

/// A small script for GC stress in a debug build (a collection with its heap check takes about
/// 20 ms there): shapes that die, a warm site with other shapes, prototypes that live and die,
/// int32 hits and misses.
const SMALL: &str = "function f(o) { return o.a; }
    function p(o) { return o.m; }
    const sub = Object.create({m: 7});
    function g(a, b) { const c = a - b; return (c | 1) > b ? c : c - 1; }
    const keep = {a: 1, b: 2}; let s = 0;
    for (let i = 0; i < 10; i++) {
      const o = {}; o['q' + i % 4] = i; o.a = i;
      s = s + f(o) + f(keep) + f(o) + g(i, 3) + g(i, 0.5) + f({a: i});
      s = s + p(sub) + p(Object.create({m: i})) + p(sub);
    }
    s;";

/// The id of the function `name` in the unit of `src` (its index in the unit's functions).
fn id_of(src: &str, name: &str) -> u32 {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want: Vec<u16> = name.encode_utf16().collect();
    let i = unit
        .functions
        .iter()
        .position(|f| {
            f.name.is_some_and(|sid| {
                let s = unit.string(sid);
                s.len() == want.len() && (0..s.len()).all(|i| s.code_unit(i) == want[i])
            })
        })
        .unwrap_or_else(|| panic!("no function {name}"));
    i as u32
}

#[test]
fn int32_scripts_give_the_t0_results() {
    guarded(|| {
        for (control, dispatch) in ARMS {
            let src = int32_script(values(dispatch));
            let want = t0(&src, dispatch, Feedback::FULL);
            assert!(want.text.is_ok(), "T0: {:?}", want.text);
            for count in [false, true] {
                let p = Plan {
                    count,
                    ..arm(control)
                };
                let what = format!("{control:?} count {count}");
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                let (got, offers) = run(&mut iso, &src, Some(p));
                same_text(&got.text, &want.text, &what);
                all_compiled(&offers, &what);
            }
        }
    });
}

#[test]
fn the_inline_int32_op_is_what_runs() {
    guarded(|| {
        // The text of 3 calls of `function f(a, b) { return EXPR; }`. Form N: the first call is
        // the offer and it runs in T0. Form T: the offer call enters the new code too.
        let check = |expr: &str, args: &str, real: &str, changed: &str, p: Plan| {
            let src = format!(
                "function f(a, b) {{ return {expr}; }}
                 let r = []; for (let k = 0; k < 3; k++) r.push(f({args})); r.join();"
            );
            for (control, dispatch) in ARMS {
                let what = format!("{expr} {control:?}");
                let go = |p: Plan| {
                    let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                    run(&mut iso, &src, Some(Plan { control, ..p })).0.text
                };
                let same = format!("{real},{real},{real}");
                assert_eq!(go(Plan::default()), Ok(same), "{what}");
                let first = if control_here(control) == Control::Threaded {
                    changed
                } else {
                    real
                };
                let want = format!("{first},{changed},{changed}");
                assert_eq!(go(p), Ok(want), "{what}: the changed code");
            }
        };
        // The int32 tag with bit 1 set: each result that the code boxes itself has bit 1 set
        // (the operands are 2 or more, so they pass the changed tag test).
        let tag = Plan {
            tag_bits: 2,
            ..Plan::default()
        };
        for (expr, args, real, changed) in [
            ("a - b", "9, 4", "5", "7"),
            ("a - 4", "9", "5", "7"),
            ("--a", "6", "5", "7"),
            // On x86-64 the result keeps the tag of one operand: the code boxes nothing.
            (
                "a ^ b",
                "9, 12",
                "5",
                if cfg!(target_arch = "x86_64") {
                    "5"
                } else {
                    "7"
                },
            ),
            ("a << 2", "9", "36", "38"),
            ("a >> 1", "9", "4", "6"),
            ("a >>> 1", "9", "4", "6"),
        ] {
            check(expr, args, real, changed, tag);
        }
        // `true` and `false` changed: each compare that the code answers itself.
        let flip = Plan {
            flip_bool: true,
            ..Plan::default()
        };
        for (op, args, real, changed) in [
            ("<", "4, 9", "true", "false"),
            (">", "9, 4", "true", "false"),
            ("<=", "4, 4", "true", "false"),
            (">=", "4, 4", "true", "false"),
            ("==", "4, 9", "false", "true"),
            ("===", "9, 9", "true", "false"),
        ] {
            check(&format!("a {op} b"), args, real, changed, flip);
        }
    });
}

#[test]
fn ic_scripts_give_the_t0_results() {
    guarded(|| {
        for src in [ic_script(), method_script()] {
            for arm in ARMS {
                gives_the_t0_results(arm, &src);
            }
        }
    });
}

/// `src` in the arm `arm`, with and without the instruction count, against T0.
fn gives_the_t0_results((control, dispatch): (Control, Dispatch), src: &str) {
    let want = t0(src, dispatch, Feedback::FULL);
    for count in [false, true] {
        let p = Plan {
            count,
            ..arm(control)
        };
        let what = format!("{control:?} count {count}");
        let mut iso = isolate_of(dispatch, Feedback::FULL, false);
        let (got, offers) = run(&mut iso, src, Some(p));
        same_text(&got.text, &want.text, &what);
        all_compiled(&offers, &what);
    }
}

/// `calls` with a function that gives the number in the place of each number of the fields `a`
/// and `b`.
fn with_functions(calls: &str) -> String {
    let (mut out, mut rest) = (String::new(), calls);
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        let (head, tail) = rest.split_at(i);
        let end = tail.find(|c: char| !c.is_ascii_digit());
        let (digits, after) = tail.split_at(end.unwrap_or(tail.len()));
        out.push_str(head);
        let of_field = ["a: ", "b: ", ".a = ", ".b = ", "return "];
        if of_field.iter().any(|p| head.ends_with(p)) {
            out += &format!("K({digits})");
        } else {
            out += digits;
        }
        rest = after;
    }
    out + rest
}

#[test]
fn the_inline_load_is_what_runs() {
    guarded(|| {
        // Each script pushes the result of each execution of the 1 load of `f` into `r`.
        // `real`: T0 and T1. `biased`: T1 code whose inline path reads the next field, so `2`
        // in the place of `1` is an inline hit, and a right value is the miss entry. The rows
        // run 2 times: the load of a data site has no prototype path, and the load of a method
        // site (the fields hold functions that give the number) has the own path too.
        let rows: [(&str, &str, &str, &str); 24] = [
            (
                "the first execution fills the slot, the next ones hit",
                "const o = {a: 1, b: 2}; go(o); go(o); go(o);",
                "1,1,1",
                "1,2,2",
            ),
            (
                "a wrong shape misses, and then the site has 2 cases: the inline path has 1",
                "const o = {a: 1, b: 2}; go(o); go(o); go({c: 0, a: 3, b: 4}); go(o);",
                "1,1,3,1",
                "1,2,3,1",
            ),
            (
                "a deleted property",
                "const o = {a: 1, b: 2}; go(o); go(o); delete o.a; go(o); go(o);",
                "1,1,undefined,undefined",
                "1,2,undefined,undefined",
            ),
            (
                "an accessor in the place of the field",
                "const o = {a: 1, b: 2}; go(o); go(o);
                 Object.defineProperty(o, 'a', {get() { return 77; }}); go(o); go(o);",
                "1,1,77,77",
                "1,2,77,77",
            ),
            (
                "a receiver that is no object",
                "const o = {a: 1, b: 2}; go(o); go(o); go(5); go(2.5); go('s'); go(true); go(null);",
                "1,1,undefined,undefined,undefined,undefined,TypeError",
                "1,2,undefined,undefined,undefined,undefined,TypeError",
            ),
            (
                "a field out of line",
                "const o = {}; for (let i = 0; i < 20; i++) o['p' + i] = i; o.a = 1; o.b = 2;
                 go(o); go(o); go(o);",
                "1,1,1",
                "1,2,2",
            ),
            (
                "a dictionary-mode object",
                "const o = {}; for (let i = 0; i < 40; i++) o['p' + i] = i; o.a = 1; o.b = 2;
                 for (let i = 0; i < 30; i++) delete o['p' + i]; go(o); go(o); go(o);",
                "1,1,1",
                "1,1,1",
            ),
            (
                "a field of the prototype",
                "const o = Object.create({a: 1, b: 2}); go(o); go(o); go(o);",
                "1,1,1",
                "1,2,2",
            ),
            (
                "a field of the prototype 2 steps up",
                "const o = Object.create(Object.create({a: 1, b: 2})); go(o); go(o); go(o);",
                "1,1,1",
                "1,2,2",
            ),
            (
                "a field out of line of the prototype",
                "const p = {}; for (let i = 0; i < 20; i++) p['p' + i] = i; p.a = 1; p.b = 2;
                 const o = Object.create(p); go(o); go(o); go(o);",
                "1,1,1",
                "1,2,2",
            ),
            (
                "a new value in the prototype: the site stays warm and reads it",
                "const p = {a: 1, b: 2}; const o = Object.create(p); go(o); go(o);
                 p.a = 5; p.b = 6; go(o); go(o);",
                "1,1,5,5",
                "1,2,6,6",
            ),
            (
                "a deleted property of the prototype",
                "const p = {a: 1, b: 2}; const o = Object.create(p); go(o); go(o);
                 delete p.a; go(o); go(o);",
                "1,1,undefined,undefined",
                "1,2,undefined,undefined",
            ),
            (
                "an accessor in the place of the field of the prototype",
                "const p = {a: 1, b: 2}; const o = Object.create(p); go(o); go(o);
                 Object.defineProperty(p, 'a', {get() { return 77; }}); go(o); go(o);",
                "1,1,77,77",
                "1,2,77,77",
            ),
            (
                "another prototype of the receiver",
                "const o = Object.create({a: 1, b: 2}); go(o); go(o);
                 Object.setPrototypeOf(o, {a: 3, b: 4}); go(o); go(o);",
                "1,1,3,3",
                "1,2,3,3",
            ),
            (
                "another prototype of the prototype: the shape of the receiver stays",
                "const p = Object.create({a: 1, b: 2}); const o = Object.create(p); go(o); go(o);
                 Object.setPrototypeOf(p, {a: 3, b: 4}); go(o); go(o);",
                "1,1,3,3",
                "1,2,3,4",
            ),
            (
                "a nearer prototype gets the name: the shape of the receiver stays",
                "const p = Object.create({a: 1, b: 2}); const o = Object.create(p); go(o); go(o);
                 p.a = 7; p.b = 8; go(o); go(o);",
                "1,1,7,7",
                "1,2,7,8",
            ),
            (
                "an own property over the field of the prototype",
                "const o = Object.create({a: 1, b: 2}); go(o); go(o); o.a = 9; go(o); go(o);",
                "1,1,9,9",
                "1,2,9,9",
            ),
            (
                "a dictionary-mode prototype: its handler kind is another one",
                "const p = {}; for (let i = 0; i < 40; i++) p['p' + i] = i; p.a = 1; p.b = 2;
                 for (let i = 0; i < 30; i++) delete p['p' + i];
                 const o = Object.create(p); go(o); go(o); go(o);",
                "1,1,1",
                "1,1,1",
            ),
            (
                "no object of the chain has the name: its handler kind is another one",
                "const o = Object.create({b: 2}); go(o); go(o); go(o);",
                "undefined,undefined,undefined",
                "undefined,undefined,undefined",
            ),
            (
                "an accessor of the prototype: its handler kind is another one",
                "const p = {b: 2}; Object.defineProperty(p, 'a', {get() { return 77; }});
                 const o = Object.create(p); go(o); go(o); go(o);",
                "77,77,77",
                "77,77,77",
            ),
            (
                "a string and then a symbol: both have the ShapeId 0",
                "String.prototype.a = 1; String.prototype.b = 2;
                 go('s'); go('s'); go('t'); go(Symbol('q')); go('s');",
                "1,1,1,undefined,1",
                "1,1,1,undefined,1",
            ),
            (
                "an own field and a prototype field with 1 site: 2 cases",
                "const o = {a: 1, b: 2}; const q = Object.create({a: 3, b: 4});
                 go(q); go(q); go(o); go(o); go(q);",
                "3,3,1,1,3",
                "3,4,1,1,3",
            ),
            (
                "1 shape, then 2, then 5: the site hits inline only while it has 1",
                "const o = {a: 1, b: 2}; go(o); go(o); go({c: 0, a: 3, b: 4}); go(o);
                 go({d: 0, a: 5, b: 6}); go({e: 0, a: 7, b: 8}); go({g: 0, a: 9, b: 10}); go(o); go(o);",
                "1,1,3,1,5,7,9,1,1",
                "1,2,3,1,5,7,9,1,1",
            ),
            (
                "a value that changes its type under the same shape",
                "const o = {a: 1, b: 2}; go(o); go(o); o.b = 'x'; go(o); o.b = 0.5; go(o);",
                "1,1,1,1",
                "1,2,x,0.5",
            ),
        ];
        for (name, calls, real, biased) in rows {
            let of_proto = calls.contains("Object.create(") || calls.contains("String.prototype");
            let data = (
                calls.to_string(),
                real.to_string(),
                if of_proto { real } else { biased },
            );
            let called = |t: &str| t.replace("undefined", "TypeError");
            let method = (with_functions(calls), called(real), biased);
            for (body, (calls, real, biased)) in [("o.a", data), ("o.a()", method)] {
                let biased = if body == "o.a()" {
                    called(biased)
                } else {
                    biased.to_string()
                };
                // A value that is no function has no call.
                if body == "o.a()" && calls.contains("'x'") {
                    continue;
                }
                let src = format!(
                    "function f(o) {{ return {body}; }}
                     const K = (n) => () => n; const r = [];
                     function go(o) {{ try {{ r.push(String(f(o))); }} catch (e) {{ r.push(e.name); }} }}
                     {calls} r.join();"
                );
                let f = id_of(&src, "f");
                for (control, dispatch) in ARMS {
                    let what = format!("{name}: {body} {control:?}");
                    let go = |ic_bias: u32| {
                        let p = Plan {
                            only: Some(f),
                            ic_bias,
                            ..arm(control)
                        };
                        let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                        let (r, offers) = run(&mut iso, &src, Some(p));
                        all_compiled(&offers, &what);
                        r.text
                    };
                    let want = t0(&src, dispatch, Feedback::FULL).text;
                    assert_eq!(want, Ok(real.clone()), "{what}: T0");
                    assert_eq!(go(0), Ok(real.clone()), "{what}");
                    assert_eq!(go(8), Ok(biased.clone()), "{what}, biased");
                }
            }
        }
        // The Star form: the next field goes to the register too, also to the object register.
        for (body, real, biased) in [
            ("const x = o.a; return x;", "1,1,1", "1,2,2"),
            ("o = o.a; return o;", "1,1,1", "1,2,2"),
        ] {
            let src = format!(
                "function f(o) {{ {body} }}
                 const r = []; const o = {{a: 1, b: 2}}; for (let k = 0; k < 3; k++) r.push(f(o)); r.join();"
            );
            for (control, dispatch) in ARMS {
                for (ic_bias, want) in [(0, real), (8, biased)] {
                    let p = Plan {
                        ic_bias,
                        ..arm(control)
                    };
                    let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                    let (r, _) = run(&mut iso, &src, Some(p));
                    assert_eq!(r.text, Ok(want.into()), "{body} {control:?} {ic_bias}");
                }
            }
        }
    });
}

#[test]
fn the_site_hits_after_a_gc_in_the_frame() {
    guarded(|| {
        let src = "function junk() { const a = []; for (let i = 0; i < 4; i++) a.push({i, s: 'j' + i}); return a; }
            function f(o) { const x = LOAD; junk(); const y = LOAD; junk(); return x + '/' + y + '/' + LOAD; }
            const r = []; const o = OBJECT;
            for (let k = 0; k < 3; k++) r.push(f(o));
            r.join();";
        // An own field and a field of a prototype (its handler, its validity cell and its holder
        // are cells that the collections see).
        for (object, load) in [
            ("{a: 1, b: 2}", "o.a"),
            ("Object.create({a: () => 1, b: () => 2})", "o.a()"),
        ] {
            let src = &src.replace("OBJECT", object).replace("LOAD", load);
            for (control, dispatch) in ARMS {
                for (ic_bias, want) in [(0, "1/1/1,1/1/1,1/1/1"), (8, "1/1/1,2/2/2,2/2/2")] {
                    let p = Plan {
                        only: Some(id_of(src, "f")),
                        ic_bias,
                        ..arm(control)
                    };
                    let mut iso = isolate_of(dispatch, Feedback::FULL, true);
                    let (r, offers) = run(&mut iso, src, Some(p));
                    all_compiled(&offers, "f");
                    let what = format!("{object} {control:?} bias {ic_bias}");
                    assert_eq!(r.text, Ok(want.into()), "{what}");
                    assert!(r.gcs > 24, "{what}: {} collections", r.gcs);
                }
            }
        }
    });
}

#[test]
fn r11_facts_are_the_t0_facts() {
    guarded(|| facts_are_the_t0_facts(arms_and_scripts));
}

/// Rule R11 for each run of `runs`.
fn facts_are_the_t0_facts(runs: fn() -> Runs) {
    for feedback in [Feedback::FULL, Feedback::ICS_ONLY] {
        for ((control, dispatch), src) in runs() {
            let what = format!("{control:?} {}", feedback.name());
            let want = t0(&src, dispatch, feedback);
            let mut iso = isolate_of(dispatch, feedback, false);
            let (got, offers) = run(&mut iso, &src, Some(arm(control)));
            all_compiled(&offers, &what);
            same_text(&got.text, &want.text, &what);
            assert_eq!(
                (want.gcs, got.gcs),
                (0, 0),
                "{what}: no GC in a compared run"
            );
            assert!(!want.facts.is_empty(), "{what}: T0 has facts");
            for (g, w) in got.facts.iter().zip(&want.facts) {
                assert_eq!(g, w, "{what}: the first record that is not T0's");
            }
            assert_eq!(got.facts.len(), want.facts.len(), "{what}");
        }
    }
}

#[test]
fn s6_scripts_under_gc_stress() {
    guarded(|| {
        let runs = if cfg!(debug_assertions) {
            ARMS.map(|arm| (arm, SMALL.to_string())).to_vec()
        } else {
            arms_and_scripts()
        };
        under_gc_stress(runs);
    });
}

/// Each run of `runs` with a GC before each allocation and the heap check after it.
fn under_gc_stress(runs: Runs) {
    for ((control, dispatch), src) in runs {
        let what = format!("{control:?} under GC stress");
        let want = t0(&src, dispatch, Feedback::FULL);
        let mut iso = isolate_of(dispatch, Feedback::FULL, true);
        let (got, offers) = run(&mut iso, &src, Some(arm(control)));
        same_text(&got.text, &want.text, &what);
        all_compiled(&offers, &what);
        assert!(got.gcs > 0, "{what}: no GC ran");
    }
}

/// Release only (the time: 1 run per offset).
#[cfg(not(debug_assertions))]
#[test]
fn r1_a_leave_at_each_offset_of_the_s6_scripts() {
    guarded_for(120, || {
        a_leave_at_each_offset(vec![
            int32_script("[1, -2147483648, 0.5]"),
            ic_script(),
            method_script(),
        ]);
    });
}

/// Rule R1 in form T for each script.
#[cfg(not(debug_assertions))]
fn a_leave_at_each_offset(scripts: Vec<String>) {
    let (control, dispatch) = ARMS[1];
    for src in scripts {
        let want = t0(&src, dispatch, Feedback::FULL);
        let go = |p: Plan| {
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            run(&mut iso, &src, Some(p))
        };
        let (_, offers) = go(arm(control));
        all_compiled(&offers, "R1");
        for s in offers.into_iter().filter(|s| s.function_id != 0) {
            for off in 0..s.len {
                let p = Plan {
                    only: Some(s.function_id),
                    leave_at: Some(off),
                    ..arm(control)
                };
                let what = format!("function {} with a leave at offset {off}", s.function_id);
                same_text(&go(p).0.text, &want.text, &what);
            }
        }
    }
}

// ---- T1 S6 head 2 -----------------------------------------------------------------------------

/// The e2e programs of the inline paths of head 2, 1 per family.
fn head_2_scripts() -> Vec<String> {
    [
        include_str!("../../ep9_cli/tests/e2e/scope/context-loads.js"),
        include_str!("../../ep9_cli/tests/e2e/arrays/keyed-elements.js"),
        include_str!("../../ep9_cli/tests/e2e/arith/number-edges.js"),
        include_str!("../../ep9_cli/tests/e2e/scope/global-loads.js"),
    ]
    .map(as_script)
    .to_vec()
}

/// Each arm with each program of head 2. A debug sibling call is a real call, so there form T
/// runs [`SMALL_2`] only (see [`values`]).
fn head_2_runs() -> Runs {
    let mut runs: Runs = head_2_scripts()
        .into_iter()
        .map(|src| (ARMS[0], src))
        .collect();
    if cfg!(debug_assertions) {
        runs.push((ARMS[1], SMALL_2.to_string()));
    } else {
        runs.extend(head_2_scripts().into_iter().map(|src| (ARMS[1], src)));
    }
    runs
}

#[test]
fn head_2_scripts_give_the_t0_results() {
    guarded(|| {
        for ((control, dispatch), src) in head_2_runs() {
            let want = t0(&src, dispatch, Feedback::FULL);
            for count in [false, true] {
                let p = Plan {
                    count,
                    ..arm(control)
                };
                let what = format!("{control:?} count {count}");
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                let (got, offers) = run(&mut iso, &src, Some(p));
                same_text(&got.text, &want.text, &what);
                all_compiled(&offers, &what);
            }
        }
    });
}

#[test]
fn head_2_facts_are_the_t0_facts() {
    guarded(|| facts_are_the_t0_facts(head_2_runs));
}

/// A small program for GC stress in a debug build: each family of head 2.
const SMALL_2: &str = "function mk(a) { let x = a; const y = {v: a};
      return (b) => { let z = b; const g = () => [x, y.v, z].join(); x = {t: 1, toString() { return 's' + b; }}; return g; }; }
    let s = '';
    for (let i = 0; i < 6; i++) { const f = mk(i), g = f(i + 1); s += g() + (i === null) + !g + (i != null); }
    function el(a, i, v) { const x = a[i]; a[i] = v; return x + '/' + a[i]; }
    const k = [1, 2, 3], d = [0.5, 1.5], t = ['a', {}];
    for (let i = 0; i < 80; i++) el(k, i % 3, i);
    for (let i = 0; i < 4; i++) { s += el(k, i, i) + el(d, i, i / 2) + el(t, i, 'v' + i) + el([i, 'n' + i], 1, i); }
    function num(a, b) { const c = a * b; return c / 3 - a + (c < b ? b : 'n' + c); }
    for (let i = 0; i < 6; i++) s += num(i, 2) + num(i + 0.5, i) + num(i * 0.1, -0.5) + num('3', i);
    s;";

#[test]
fn head_2_scripts_under_gc_stress() {
    guarded_for(300, || {
        under_gc_stress(if cfg!(debug_assertions) {
            ARMS.map(|arm| (arm, SMALL_2.to_string())).to_vec()
        } else {
            head_2_runs()
        });
    });
}

/// Release only (the time: 1 run per offset).
#[cfg(not(debug_assertions))]
#[test]
fn r1_a_leave_at_each_offset_of_the_head_2_scripts() {
    guarded_for(300, || a_leave_at_each_offset(head_2_scripts()));
}

/// A lexical binding of a later script hides a property of the global object. The shape of the
/// global object stays, so only the shape of the lexical record ends the hits of the site.
#[test]
fn a_later_binding_hides_the_global_property() {
    guarded(|| {
        for (control, dispatch) in ARMS {
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            plan(Some(arm(control)));
            for (src, want) in [
                (
                    "this.ga = 1; function f() { return ga; } [f(), f(), f()] + ''",
                    "1,1,1",
                ),
                ("let ga = 2; [f(), f()] + ''", "2,2"),
            ] {
                let sloppy = ep9_frontend::Strictness::Sloppy;
                let unit = ep9_frontend::compile_script_with_completion(src, sloppy)
                    .expect("the script compiles");
                let got = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| cx.display(v)));
                assert_eq!(got.map_err(|e| e.message), Ok(want.into()), "{control:?}");
            }
            plan(None);
        }
    });
}

/// The negative controls of the head 2 paths: the changed code of `f` gives a changed result
/// where an inline path answers, and the right result where the table entry answers.
#[test]
fn the_head_2_path_is_what_runs() {
    guarded(|| {
        /// The text uses the next slot, element or constant, and doubles a double result.
        const SLOT: fn(&mut Plan) = |p| p.slot_bias = 8;
        /// The int32 tag of the text has bit 1 set: an int32 result that it boxes has it too.
        const TAG: fn(&mut Plan) = |p| p.tag_bits = 2;
        /// `true` and `false` of the text change places.
        const FLIP: fn(&mut Plan) = |p| p.flip_bool = true;
        // (the path, the script up to `f`, the calls that fill the slots, the calls, the
        // results, the results of the changed code, the change)
        type Row = (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            fn(&mut Plan),
        );
        let rows: &[Row] = &[
            (
                "a constant",
                "function f(a) { if (a) return 'one'; return 'two'; }",
                "go(1);",
                "go(1); go(1);",
                "one,one",
                "two,two",
                SLOT,
            ),
            (
                "a slot of the current context",
                "const f = (function () { let a = 1, b = 2; const g = () => a + b;
                   return function f() { return a; }; })();",
                "go();",
                "go(); go();",
                "1,1",
                "2,2",
                SLOT,
            ),
            (
                "a slot 1 context up",
                "const f = (function () { let a = 1, b = 2; const g = () => a + b;
                   return function f() { let c = 5; const h = () => c; return a; }; })();",
                "go();",
                "go(); go();",
                "1,1",
                "2,2",
                SLOT,
            ),
            (
                "a slot 4 contexts up is the family entry",
                "const f = (function () { let a = 1, b = 2; const g = () => a + b;
                   return (function (c) { const h = () => c++;
                     return (function (d) { const i = () => d++;
                       return (function (e) { const j = () => e++;
                         return function f(x) { const k = () => x++; k(); return a; };
                       })(1); })(1); })(1); })();",
                "go();",
                "go(); go();",
                "1,1",
                "1,1",
                SLOT,
            ),
            (
                "a null test",
                "function f(a) { return a === null; }",
                "go(1);",
                "go(1); go(null); go('s');",
                "false,true,false",
                "true,false,true",
                FLIP,
            ),
            (
                "a not of a value: a string goes to the step entry",
                "function f(a) { return !a; }",
                "go(1);",
                "go(1); go(0); go(null); go(''); go('s');",
                "false,true,true,true,false",
                "true,false,false,true,false",
                FLIP,
            ),
            (
                "a keyed load: a hole, a negative key and a receiver that is no Array miss",
                "function f(a, i) { return a[i]; }",
                "for (let i = 0; i < 200; i++) go([1, 2], 0);",
                "go([1, 2, 3], 0); go([1, 2, 3], 1); go(['x', 'y'], 0); go([1, , , 4], 1); go([1, 2], -1);
                 go([1, 2], 2); go([1, 2], '0'); go({0: 1, 1: 2}, 0); go('ab', 0); go(null, 0);",
                "1,2,x,undefined,undefined,undefined,1,1,a,TypeError",
                "2,3,y,undefined,undefined,undefined,1,1,a,TypeError",
                SLOT,
            ),
            (
                // `p` is the field at the offset of the length of an Array.
                "a keyed load of a plain object misses, also with a number in the place of a length",
                "function f(a, i) { return a[i]; }",
                "for (let i = 0; i < 200; i++) go([1, 2], 0);",
                "go({p: 1000, 0: 'x', 1: 'y'}, 0); go([1, 2], 0);",
                "x,1",
                "x,2",
                SLOT,
            ),
            (
                "a keyed load in the record window misses",
                "function f(a, i) { return a[i]; }",
                "",
                "go([1, 2], 0); go([1, 2], 0);",
                "1,1",
                "1,1",
                SLOT,
            ),
            (
                "a keyed store: the first one, another value, a frozen array and a 2nd shape miss",
                "function f(a, i, v) { a[i] = v; return a; }",
                "go([1, 2, 3], 0, 5);",
                "go([1, 2, 3], 0, 9); go([1, 2, 3], 1, 9); go([1, 2, 3], 0, 'x'); go([1, 2, 3], 3, 9);
                 go(Object.freeze([1, 2, 3]), 0, 9); go([1, 2, 3], 0, 9);",
                "9/2/3,1/9/3,x/2/3,1/2/3/9,1/2/3,9/2/3",
                "1/9/3,1/2/9,x/2/3,1/2/3/9,1/2/3,1/9/3",
                SLOT,
            ),
            (
                "a keyed store to a hole misses",
                "function f(a, i, v) { a[i] = v; return a; }",
                "go([1, , , 4], 0, 5);",
                "go([1, , , 4], 1, 9);",
                "1/9//4",
                "1/9//4",
                SLOT,
            ),
            (
                "a keyed store of doubles to a hole misses",
                "function f(a, i, v) { a[i] = v; return a; }",
                "go([0.5, , , 1.5], 0, 5);",
                "go([0.5, , , 1.5], 1, 9);",
                "0.5/9//1.5",
                "0.5/9//1.5",
                SLOT,
            ),
            (
                "a keyed load between the capacity and the length misses",
                "function f(a, i) { return a[i]; }
                 const raise = (a, n) => { a.length = n; return a; };",
                "for (let i = 0; i < 200; i++) go([1, 2], 0);",
                "const a = raise([1, 2], 10); go(a, 0);
                 for (let i = 2; i < 10; i++) go(a, i);",
                "1,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined",
                "2,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined",
                SLOT,
            ),
            (
                "a keyed store between the capacity and the length misses",
                "function f(a, i, v) { a[i] = v; return a; }
                 const raise = (a, n) => { a.length = n; return a; };",
                "go(raise([1, 2], 6), 0, 5);",
                "go(raise([1, 2], 6), 0, 9); for (let i = 2; i < 6; i++) go(raise([1, 2], 6), i, 9);",
                "9/2////,1/2/9///,1/2//9//,1/2///9/,1/2////9",
                "1/9////,1/2/9///,1/2//9//,1/2///9/,1/2////9",
                SLOT,
            ),
            (
                "a keyed load of an Array with a length and no elements misses",
                "function f(a, i) { return a[i]; }
                 const raise = (a, n) => { a.length = n; return a; };",
                "for (let i = 0; i < 200; i++) go([1, 2], 0);",
                "go([1, 2], 0); go(raise([], 3), 0); go([1, 2], 0);",
                "1,undefined,1",
                "2,undefined,2",
                SLOT,
            ),
            (
                "a keyed store to an Array with a length and no elements misses",
                "function f(a, i, v) { a[i] = v; return a; }
                 const raise = (a, n) => { a.length = n; return a; };",
                "go(raise([1, 2, 3], 4), 0, 5);",
                "go(raise([1, 2, 3], 4), 0, 9); go(raise([], 3), 0, 9); go(raise([1, 2, 3], 4), 0, 9);",
                "9/2/3/,9//,9/2/3/",
                "1/9/3/,9//,1/9/3/",
                SLOT,
            ),
            (
                "a keyed store with 2 shapes at its site is the step entry",
                "function f(a, i, v) { a[i] = v; return a; }",
                "go([1, 2, 3], 0, 5); go(['a', 'b'], 0, 5); go([0.5, 1.5], 0, 5);",
                "go([1, 2, 3], 0, 9);",
                "9/2/3",
                "9/2/3",
                SLOT,
            ),
            (
                "a keyed load of doubles: a hole misses",
                "function f(a, i) { return a[i]; }",
                "for (let i = 0; i < 200; i++) go([0.5, 1.5], 0);",
                "go([0.5, 1.5], 0); go([0.5, 2], 0); go([0.5, , , 1.5], 1);",
                "0.5,0.5,undefined",
                "1.5,2,undefined",
                SLOT,
            ),
            (
                "a keyed store of doubles: a string and a hole miss",
                "function f(a, i, v) { a[i] = v; return a; }",
                "go([0.5, 1.5, 2.5], 0, 3.5);",
                "go([0.5, 1.5, 2.5], 0, 9.5); go([0.5, 1.5, 2.5], 1, 3); go([0.5, 1.5, 2.5], 0, 'x');
                 go([0.5, , , 2.5], 1, 1.5);",
                "9.5/1.5/2.5,0.5/3/2.5,x/1.5/2.5,0.5/1.5//2.5",
                "0.5/9.5/2.5,0.5/1.5/3,x/1.5/2.5,0.5/1.5//2.5",
                SLOT,
            ),
            (
                "a sum of doubles: the first pair misses (no hint), int32 and other types too",
                "function f(a, b) { return a + b; }",
                "",
                "go(1, 2); go(0.5, 0.25); go(0.5, 0.25); go(1, 0.25); go(0.5, 2); go(1, 2);
                 go('a', 0.5); go(0.5, null); go(2147483647, 1);",
                "3,0.75,0.75,1.25,2.5,3,a0.5,0.5,2147483648",
                "3,0.75,1.5,2.5,5,3,a0.5,0.5,2147483648",
                SLOT,
            ),
            (
                "the other 3 operators on doubles, with an int32 result",
                "function f(a, b, c) { return c === 0 ? a - b : c === 1 ? a * b : a / b; }",
                "go(0.5, 2, 0); go(0.5, 2, 1); go(0.5, 2, 2);",
                "go(2.5, 0.5, 0); go(2.5, 2, 1); go(2.5, 0.5, 2); go(6, 2, 2);",
                "2,5,5,3",
                "4,10,10,3",
                SLOT,
            ),
            (
                "an int32 product: an overflow misses",
                "function f(a, b) { return a * b; }",
                "go(3, 3);",
                "go(3, 3); go(65536, 65536); go(2147483647, 2);",
                "9,4294967296,4294967294",
                "11,4294967296,4294967294",
                TAG,
            ),
            (
                "a compare of doubles: the first pair and 2 strings miss",
                "function f(a, b) { return a < b; }",
                "go(1, 2);",
                "go(1, 2); go(0.5, 1); go(0.5, 1); go(NaN, 1); go('a', 'b');",
                "true,true,true,false,true",
                "false,true,false,true,true",
                FLIP,
            ),
            (
                "a loose null test: an Array, a string and a number miss",
                "function f(a) { return a == null; }",
                "go({}); go(null);",
                "go({}); go(null); go(undefined); go([]); go('s'); go(0);",
                "false,true,true,false,false,false",
                "true,false,false,false,false,false",
                FLIP,
            ),
            (
                "a strict undefined test: the first object misses",
                "function f(a) { return a === undefined; }",
                "go(undefined);",
                "go({}); go({}); go(undefined); go(null);",
                "false,false,true,false",
                "false,true,false,true",
                FLIP,
            ),
            (
                "a property of the global object: a new one changes its shape",
                "var ga = 1, gb = 2; function f() { return ga; }",
                "go();",
                "go(); ga = 5; gb = 6; go(); this.gz = 0; go();",
                "1,5,5",
                "2,6,5",
                SLOT,
            ),
            (
                "a lexical binding: the hole of the next one misses",
                "let la = 1; function f() { return la; }",
                "go();",
                "go(); let lb = 2; go(); la = 3; go();",
                "1,1,3",
                "1,2,2",
                SLOT,
            ),
        ];
        let mut bad = Vec::new();
        for &(name, f, warm, calls, real, changed, edit) in rows {
            let src = format!(
                "{f}
                 var r = [];
                 function go(...a) {{ try {{ const v = f(...a);
                   r.push(v && v.join ? v.join('/') : '' + v); }} catch (e) {{ r.push(e.name); }} }}
                 {warm} r.length = 0; {calls} r.join();"
            );
            let id = id_of(&src, "f");
            for (control, dispatch) in ARMS {
                let go = |edit: fn(&mut Plan)| {
                    let mut p = Plan {
                        only: Some(id),
                        ..arm(control)
                    };
                    edit(&mut p);
                    let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                    let (r, offers) = run(&mut iso, &src, Some(p));
                    all_compiled(&offers, name);
                    r.text
                };
                let what = format!("{name}: {control:?}");
                assert_eq!(
                    t0(&src, dispatch, Feedback::FULL).text,
                    Ok(real.into()),
                    "{name}: T0"
                );
                for (edit, want) in [((|_| {}) as fn(&mut Plan), real), (edit, changed)] {
                    let got = go(edit);
                    if got != Ok(want.into()) {
                        bad.push(format!("{what}: {got:?}, not {want}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    });
}

// ---- T1 S6 head 3b --------------------------------------------------------------------------

/// The way of a step result 0 through the shared tail: a value whose `valueOf` or `toString` is
/// a JS function (T0 runs its frame), a throw with a handler in the frame, and one with none,
/// at a class I, F and S site, each the second such site of its function. The offset that the
/// tail passes picks the handler.
const RESULT_0: &str = "const good = {valueOf() { return 3; }, toString() { return 'a'; }};
    const bad = {valueOf() { throw 7; }, toString() { throw 8; }};
    function i1(x) { return 1 - x; }
    function f1(x) { return 5 % x; }
    function s1(x) { return x in {a: 1}; }
    function i2(x) { try { 2 - 1; return 1 - x; } catch (e) { return 'c' + e; } }
    function f2(x) { try { 7 % 4; return 5 % x; } catch (e) { return 'd' + e; } }
    function s2(x) { try { 'b' in good; return x in {a: 1}; } catch (e) { return 'e' + e; } }
    function two(x) {
      let r = '';
      try { r += x - 1; } catch (e) { r += 'f' + e; }
      try { r += x % 2; } catch (e) { r += 'g' + e; }
      try { r += x in good; } catch (e) { r += 'h' + e; }
      return r;
    }
    const all = [i1, f1, s1, i2, f2, s2, two], values = [5, good, bad, 2, bad];
    let out = [];
    for (let k = 0; k < 3; k++)
      for (let i = 0; i < all.length; i++)
        for (let j = 0; j < values.length; j++) {
          let r;
          try { r = all[i](values[j]); } catch (e) { r = 't' + e; }
          out.push(r);
        }
    out.join(' ');";

#[test]
fn head_3b_a_step_result_0_takes_the_tail() {
    guarded(|| {
        for (control, dispatch) in ARMS {
            let want = t0(RESULT_0, dispatch, Feedback::FULL);
            let text = want.text.as_ref().expect("T0 ends");
            for part in ["t7", "t8", "c7", "d7", "e8", "f7g7h8"] {
                assert!(text.contains(part), "{part}: {text}");
            }
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            let (got, offers) = run(&mut iso, RESULT_0, Some(arm(control)));
            same_text(&got.text, &want.text, &format!("{control:?}"));
            all_compiled(&offers, &format!("{control:?}"));
        }
    });
}
