//! Units with native code (`ep9c::native`; 05-aot.md stage A3): what the writer puts in,
//! and that a unit runs with the results of its bytecode. This crate has `ep9_vm` with no JIT, so an
//! isolate here is the one of an ep9 that is built without the feature `jit`. It has no builtins, so
//! the programs are scripts that use the language only.
//!
//! | Test | What it shows |
//! |---|---|
//! | `the_limits_of_a_unit_are_the_ones_of_the_jit` | the 3 limits in the key are the ones of `ep9_tier/src/facts.rs`, the file that both compilers take their VM facts from |
//! | `the_key_has_every_number_of_the_text` | each VM number in the text is in the key `codegen_flags` |
//! | `the_choice_agrees_with_the_measured_loops` | the function choice of `src/choice.rs` takes the loops that native code ran faster on every processor, and none that it ran slower on every one. A call of a method is neither: a loop of calls of a host method is taken and is slower (`src/choice.rs`) |
//! | `the_choice_takes_the_functions_that_gain` | the default choice, in both code forms |
//! | `the_choice_has_a_limit_for_a_big_unit` | the default choice leaves small functions out where the text does not fit the caches, stops at `BYTECODE_MAX`, and takes none in a very large unit |
//! | `the_facts_of_a_run_name_the_functions` | with `--facts` only the functions of the run get code, a large library beside them changes nothing, and facts of another text are not used |
//! | `a_rebuild_gives_the_same_bytes`, `the_text_lies_in_pieces` | the writer |
//! | `native_code_gives_the_results_of_the_bytecode` | the same output, with a vector at the first call and at the eighth, and with a collection before each allocation |
//! | `a_unit_that_does_not_fit_runs_its_bytecode` | another key, another CPU, another architecture, a wrong digest, a bad table: the bytecode with the same output; a damaged text: no unit |
//! | `every_way_out_of_a_shared_table_call` | the same for a program of throws, accessors, field initializers, calls, loop polls and jumps that go on in another frame or in the interpreter, in both code forms |
//! | `a_terminate_request_ends_a_native_loop` | the result 0 of the loop poll, in both code forms |
//! | `native_code_writes_the_facts_of_the_bytecode` | H33: the export of a native run is valid for the unit and equal to the one of the bytecode, but for the count of a construct site in form N |
//! | `the_native_unwinder_walks_through_unit_text` | a host function under two unit frames sees the Rust frames below them, also through the shared code of a piece, in both code forms |
//! | `the_first_run_of_a_loop_is_native` | an entry code, and a function with a loop that JS or Rust calls once, run in native code, in both code forms |
//! | `an_array_of_a_function_with_a_loop_can_have_another_kind` | such a function records from its first call on, so an array literal in it can have another elements kind than without the unit (doc 13 M-R9); the output is the same |
//! | `a_loop_comes_back_to_its_native_code` | a frame that left the code by a caught throw goes on in it one poll later: at each loop header, with a receiver and with contexts that the code reads; a frame that does not show them stays in the interpreter |
//! | `isolates_share_a_unit` | two threads at one time, then again after both are gone |
//! | `an_offer_is_for_its_own_source` | a waiting native part never goes to another program |

use std::cell::RefCell;
use std::collections::BTreeSet;

use ep9_bytecode::{Instructions, Opcode, OperandKind, VerifiedUnit};
use ep9_facts::FactSnapshot;
use ep9_unit::blob::write_unit_with;
use ep9_unit::bunit::{self, Opened};
use ep9_unit::functions::TEXT_PIECE;
use ep9_unit::{CodegenOptions, HostInfo};
use ep9_vm::abi::export_facts;
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};
use ep9c::build::{Goal, unit_bytes, unit_bytes_with};
use ep9c::choice::{BYTECODE_MAX, CANDIDATES_MAX, Choice, facts as facts_of};
use ep9c::native::{Native, Request, native_part};

/// The language with no builtin: numbers, strings, properties of 1 to 6 shapes, elements, classes
/// with accessors and private names, closures, exceptions through native frames, loops, switch.
const PROGRAM: &str = r#"
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
function mix(n) {
  let s = 0, d = 0.5;
  for (let i = 0; i < n; i++) { s = (s * 31 + i) | 0; d = d * 1.0001 + i / 3; if (i % 7 === 3) s ^= i << 2; }
  return s + ":" + d;
}
class P {
  #n = 1;
  constructor(x) { this.x = x; }
  get next() { return this.x + this.#n; }
  set next(v) { this.x = v; this.#n++; }
  add(o) { return new P(this.x + o.x); }
}
class Q extends P { constructor(x) { super(x); this.q = x; } add(o) { return super.add(o); } }
function shapes(k) {
  const o = k === 0 ? { v: 1 } : k === 1 ? { a: 1, v: 2 } : k === 2 ? { b: 1, v: 3 } : k === 3 ? { c: 1, v: 4 }
    : k === 4 ? { d: 1, v: 5 } : { e: 1, v: 6 };
  return o.v;
}
function fail(n) { if (n === 0) throw { code: 7 }; return fail(n - 1); }
function guarded(n) { let r = ""; try { fail(n); } catch (e) { r += e.code; } finally { r += "f"; } return r; }
function counter() { let c = 0; return () => ++c; }
function name(k) { switch (k) { case 0: return "zero"; case 1: return "one"; default: return "many " + k; } }
function compare(a, b) { return (a < b ? "l" : "g") + (a == b ? "e" : "n") + (a === b ? "s" : "d"); }
let t = 0, text = "", keep = [];
const c = counter();
for (let i = 0; i < 60; i++) {
  const p = i % 3 ? new P(i) : new Q(i);
  p.next = p.next + 1;
  t += p.add(p).x + shapes(i % 6) + c();
  keep[i % 9] = p;
  text = name(i % 4) + guarded(i % 5) + compare(i, "3") + compare("a" + i, "a3") + compare(null, undefined) + compare(p, keep[1]);
}
print(fib(14), mix(900), t, text, keep.length, keep[8].next);
"#;

/// The ways out of a table call that the functions of a piece share (`ep9_baseline`,
/// `templates/piece.rs`): the result, a handler in the same frame, one in a caller, none; the same for a
/// `throw` statement; a jump whose test the interpreter does; the frame of a getter, a setter and a field
/// initializer, with a result and with a throw; a call and a construct that `call_push` does; the poll of a
/// loop (each 10,000 turns). (The overflow of the stack is in the e2e programs: a debug build of the
/// interpreter has no room for it.)
const WAYS: &str = r#"
let out = "", lines = 0;
function log(a, b, c, d) { out += a + "," + b + "," + c + "," + d + "\n"; lines++; }
function boom(k) { if (k > 2) throw { k }; return k; }
class G {
  a = boom(1); b = this.a + 1;
  constructor(x) { this.x = x; }
  get g() { return boom(this.x) + 0.5; }
  set g(v) { this.y = boom(v); }
  static make(x) { return new G(x); }
}
class Bad { z = boom(9); }
class H extends G { c = boom(this.x) * 2; constructor(x) { super(x); log("super", this.c, 0, 0); } }
function same(o, k) { try { return o.g + k; } catch (e) { return "same " + e.k + k; } }
function there(o, k) { return o.g + k; }
function caller(o, k) { try { return there(o, k); } catch (e) { return "caller " + e.k + k; } finally { log("f", k, 0, 0); } }
function put(o, v) { try { const r = (o.g = v); return r + ":" + o.y; } catch (e) { return "put " + e.k + ":" + o.y; } }
function step(a, b) { try { return a in b ? "in" : "out"; } catch (e) { return "step"; } }
function steps(a, b) { return a in b ? "in" : "out"; }
function outer(a, b) { try { return steps(a, b); } catch (e) { return "outer"; } }
function jump(x) { let r = ""; if (x) r += "t"; else r += "f"; while (!x) { r += "w"; x = 1n; } return x && r ? r : r + "z"; }
function bad(x) { return x < 1 ? "less" : "not less"; }
function tryBad(x) { try { return bad(x); } catch (e) { return "bad"; } }
function many(a, b, c, d, e, f) { return a + b + c + d + e + (f === undefined ? 100 : f); }
function made(C) { try { return new C(5).x; } catch (e) { return "made " + e.k; } }
function wrong(C) { try { return C(1); } catch (e) { return "wrong"; } }
function rethrow(o) { try { return there(o, 0); } catch (e) { throw { k: e.k + 1 }; } }
function twice(o) { try { return rethrow(o); } catch (e) { return "twice " + e.k; } }
function own(k) { let r = "own"; try { if (k > 1) throw k; r += "-"; } catch (e) { r += e; } finally { r += "f"; } return r; }
function turns(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i) & 1023; return s; }
function doubles(a, i, v) { a[i] = v; return a[i] + a.length; }
function look(o, k) { return o[k]; }
const nums = [0.5, 1.5, 2.5], ints = [1, 2, 3], holes = [1, , 3];
for (let i = 0; i < 6; i++) {
  const o = new G(i), h = i < 3 ? new H(i) : 0;
  log(same(o, i), caller(o, i), put(o, i), h && h.c);
  log(step(i, [1, 2]), step(i, 1), outer(i, [i]), outer(i, "s"));
  log(jump(0), jump(1.5), jump(0n), jump(""));
  log(jump("s"), jump(0 / 0), jump(null) + jump(o), jump(undefined));
  log(tryBad(i / 3), tryBad(i ? "0.5" : { valueOf() { return 2; } }), tryBad({ valueOf() { return boom(i); } }), tryBad(1n));
  log(many(1, 2, i), many(1, 2, 3, 4, 5, i, 7), G.make(i).x, twice(o));
  log(made(G), made(Bad), wrong(G) + wrong(boom), wrong(i) + own(i));
  log(doubles(nums, i % 3, i ? i / 4 : 7), doubles(ints, i % 3, i % 2 ? i : -0), doubles(holes, i % 4, "s" + i), look(nums, 9) + look("abc", i));
}
log("turns", turns(15000), 0, 0);
print(out, lines);
boom(7);
"#;

thread_local! {
    static PRINTED: RefCell<String> = const { RefCell::new(String::new()) };
    /// The encoded facts of the last run of this thread.
    static FACTS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The same facts as text, by function and slot.
    static RECORDS: RefCell<Vec<((u32, u32), String)>> = const { RefCell::new(Vec::new()) };
}

fn print<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    PRINTED.with(|p| *p.borrow_mut() += &(parts.join(" ") + "\n"));
    Ok(ep9_vm::Local::undefined())
}

/// How a program runs.
#[derive(Clone, Copy, Debug)]
struct Mode {
    dispatch: Dispatch,
    threshold: u32,
    gc_stress: u32,
    feedback: Feedback,
}

/// Each function has its vector, and so its native code, from its first call.
const FIRST: Mode = Mode {
    dispatch: Dispatch::Sibling,
    threshold: 0,
    gc_stress: 0,
    feedback: Feedback::ICS_ONLY,
};

/// `walk()`: true if the native unwinder gets from here through every frame to the Rust code that
/// started the program.
fn walk<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    let text = std::backtrace::Backtrace::force_capture().to_string();
    PRINTED.with(|p| *p.borrow_mut() += &format!("walk {}\n", text.contains("run_here")));
    Ok(ep9_vm::Local::undefined())
}

/// `native_frames()`: how many frames below this one return into native code of a unit.
fn native_frames<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    let code = ep9_platform::CodeRange::process().expect("the code range");
    let ips = ep9_platform::unwind::native_return_addresses(512);
    let n = ips.iter().filter(|&&ip| code.contains(ip)).count();
    Ok(ep9_vm::Local::int32(n as i32))
}

/// `call(f)`: calls `f` from Rust.
fn call<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    cx.call(args.get(0), ep9_vm::Local::undefined(), &[])
}

/// The output of `unit` (an uncaught exception is a part of it), and the counts of its unit code. The
/// thread has a big stack: in a debug build each instruction of the `Sibling` dispatch takes some.
fn run(unit: VerifiedUnit, mode: Mode) -> (String, Vec<(&'static str, u64)>) {
    std::thread::scope(|s| on_a_thread(s, || run_here(unit, mode)))
}

fn on_a_thread<'s, T: Send + 's>(
    s: &'s std::thread::Scope<'s, '_>,
    f: impl FnOnce() -> T + Send + 's,
) -> T {
    let thread = std::thread::Builder::new().stack_size(512 << 20);
    let thread = thread.spawn_scoped(s, f).expect("a thread");
    thread
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}

#[inline(never)]
fn run_here(unit: VerifiedUnit, mode: Mode) -> (String, Vec<(&'static str, u64)>) {
    let mut config = IsolateConfig {
        dispatch: mode.dispatch,
        feedback_threshold: mode.threshold,
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = mode.gc_stress;
    config.heap.verify_after_gc = mode.gc_stress != 0;
    let exec = ExecOptions::jitless().feedback(mode.feedback);
    let mut iso = Isolate::new_with(config, exec).expect("the preset");
    PRINTED.with(|p| p.borrow_mut().clear());
    iso.register_host_function("print", 1, print);
    iso.register_host_function("walk", 0, walk);
    iso.register_host_function("native_frames", 0, native_frames);
    iso.register_host_function("call", 1, call);
    let compiled = unit.unit().clone();
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "unit.js").map(|_| ()));
    if let Err(e) = r {
        PRINTED.with(|p| *p.borrow_mut() += &format!("{} at {:?}\n", e.message, e.location));
    }
    iso.collect_garbage();
    iso.verify_heap().expect("a clean heap");
    let facts = export_facts(&iso, &compiled.content_hash()).expect("the unit is loaded");
    let bytes = facts.encode();
    let (kept, dropped) = facts.validate(&compiled).expect("the facts of this unit");
    assert!(dropped.is_empty() && kept.encode() == bytes);
    FACTS.with(|f| *f.borrow_mut() = bytes);
    let records = kept
        .records()
        .map(|(k, f)| ((k.function, k.slot), format!("{f:?}")));
    RECORDS.with(|r| *r.borrow_mut() = records.collect());
    let counts = iso.with_cx(|cx| Ok(cx.unit_code_counts())).unwrap();
    (PRINTED.with(|p| p.borrow().clone()), counts)
}

fn count(counts: &[(&'static str, u64)], name: &str) -> u64 {
    counts
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(0, |(_, n)| *n)
}

fn compiled(text: &str) -> VerifiedUnit {
    let bytes = unit_bytes("unit.js", text, Goal::Script, false, &HostInfo::current()).unwrap();
    match bunit::open(&bytes, &HostInfo::current()) {
        Opened::Load(unit) => unit,
        o => panic!("want load, got {}", o.outcome_name()),
    }
}

/// Every function, but where a test is about the choice: so the tests run native code of all kinds,
/// on Windows too, where form N pays in few functions.
fn request(choice: Choice) -> Request<'static> {
    Request {
        options: CodegenOptions::current(),
        choice,
        facts: &[],
    }
}

fn native(unit: &VerifiedUnit) -> Native {
    native_part(unit, &request(Choice::All))
}

fn baseline(text: &str) -> Vec<u8> {
    let (host, all) = (HostInfo::current(), request(Choice::All));
    unit_bytes_with("unit.js", text, Goal::Script, false, &host, Some(&all))
        .unwrap()
        .0
}

/// The output of a unit file as `ep9 --unit` runs it, and the counts.
fn run_file(bytes: &[u8], mode: Mode) -> (String, Vec<(&'static str, u64)>) {
    let open_and_run = || match bunit::open(bytes, &HostInfo::current()) {
        Opened::Native { unit, native } => {
            native.code(&unit).expect("the rows lie in pieces").offer();
            run_here(unit, mode)
        }
        o => panic!("want a unit with native code, got {}", o.outcome_name()),
    };
    std::thread::scope(|s| on_a_thread(s, open_and_run))
}

/// `ep9c` takes the VM facts from the file of the JIT (`#[path]`), so only the limits are written 2 times: they
/// are tuning numbers of both.
#[test]
fn the_limits_of_a_unit_are_the_ones_of_the_jit() {
    let options = CodegenOptions::current();
    let jit = include_str!("../../ep9_tier/src/facts.rs");
    for want in [
        format!("const IC_SITES_MAX: u32 = {};", options.ic_sites_max),
        format!("const OWN_SITES: u32 = {};", options.own_sites),
        "const IC_CELL_MAX: u32 = (8 * 4095 - layout::FEEDBACK_SLOTS) / 8;".to_string(),
    ] {
        assert!(jit.contains(&want), "ep9_tier::facts has no `{want}`");
    }
}

#[test]
fn the_key_has_every_number_of_the_text() {
    let names = |text: &str| -> Vec<String> {
        text.split("layout::")
            .skip(1)
            .map(|t| {
                t.chars()
                    .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                    .collect::<String>()
            })
            .filter(|n| !n.is_empty())
            .collect()
    };
    let key = names(include_str!("../../ep9_unit/src/codegen.rs"));
    let mut used = names(include_str!("../../ep9_tier/src/facts.rs"));
    used.extend(names(include_str!("../../ep9_tier/src/steps.rs")));
    assert!(used.len() > 100, "the names of facts.rs are not found");
    // A fact of the value encoding: its version is in the header (`ep9_unit::codegen`).
    let known = |n: &String| key.contains(n) || n == "NATIVE_WORD_OFFSET";
    let missing: Vec<_> = used.iter().filter(|n| !known(n)).collect();
    assert!(
        missing.is_empty(),
        "add to ep9_unit::codegen::LAYOUT: {missing:?}"
    );
}

/// Loops around 1 statement, of the kind that gave the times of `src/choice.rs`, and for form T and form N
/// if native code ran them faster than the interpreter.
#[test]
fn the_choice_agrees_with_the_measured_loops() {
    // `None`: some processors gain and some lose, or a host function has the other sign. The choice cannot
    // tell `o.m(i)` from `s.charCodeAt(i)`: it takes both, and the second one is slower.
    let rows = [
        ("x = (x + i) | 0;", Some(true), true),
        ("y = o.a; o.b = i;", Some(true), true),
        ("y = a[i & 7];", Some(true), true),
        ("if (i < 0) x = 1;", Some(true), true),
        // A call and a construct: in form N they go through Rust.
        ("y = id(i);", Some(true), false),
        ("o.m(i);", None, false),
        ("w = new C(i);", None, false),
        // Table calls.
        ("w = [i, i];", Some(false), false),
        ("w = () => i;", Some(false), false),
        ("s = `${str}x`;", Some(false), false),
        ("for (const k in o) x = 1;", Some(false), false),
        ("y = 'a' in o;", Some(false), false),
    ];
    for (body, threaded, nested) in rows {
        let copies = format!("{{ {body} }}").repeat(8);
        let unit = compiled(&format!(
            "function f(n, o, a, str, id, C) {{ let x = 1, y, w, s; for (let i = 0; i < n; i++) {{ {copies} }} return x; }}\n"
        ));
        for (form, want) in [(true, threaded), (false, Some(nested))] {
            let options = CodegenOptions {
                threaded: form,
                ..CodegenOptions::current()
            };
            let facts = facts_of(&unit.functions[1], &options);
            let takes = Choice::Gain.takes(facts, false);
            assert!(want.is_none_or(|w| w == takes), "{body} {form} {facts:?}");
        }
    }
}

/// Big units. Where the text no longer fits the caches, a small function with no loop gains nothing; the loops
/// stop at a limit, and in a very large unit the default choice takes none.
#[test]
fn the_choice_has_a_limit_for_a_big_unit() {
    let sum = |i: usize| format!("return a.x * b.y + {i} - a.z * b.x - a.y * b.z;");
    let many = |n: usize, body: &dyn Fn(usize) -> String| -> String {
        (0..n)
            .map(|i| format!("function f{i}(a, b) {{ {} }}\n", body(i)))
            .collect()
    };
    let looped = |i: usize| {
        format!("let s = 0; for (let j = 0; j < a; j++) s = (s * {i} + b) | 0; return s;")
    };
    let texts = [
        // Few bytes, all taken; more, none but the loop at the end.
        (many(100, &sum), 1),
        (many(1000, &sum), 0),
        // Loops up to the limit, and above the other one.
        (many(1500, &looped), 2),
        (many(9000, &looped), 3),
    ];
    for (text, case) in texts {
        let text = text
            + "function hot(n) { let s = 0; for (let i = 0; i < n; i++) s = (s * 31 + i) | 0; return s; }\n";
        let unit = compiled(&text);
        let options = CodegenOptions {
            threaded: true,
            ..CodegenOptions::current()
        };
        let size = |choice: Choice| -> (usize, bool) {
            let picked = choice.pick(&unit.functions, &options, None);
            let taken = unit.functions.iter().zip(&picked);
            let taken = taken.filter(|(_, f)| f.is_some());
            let bytes = taken.map(|(f, _)| f.bytecode.len()).sum();
            (bytes, picked.last().unwrap().is_some_and(|f| f.loops))
        };
        let (all, _) = size(Choice::All);
        let entry = unit.functions[0].bytecode.len();
        let hot = unit.functions.last().unwrap().bytecode.len();
        let (gain, with_hot) = size(Choice::Gain);
        match case {
            0 => assert_eq!((gain, with_hot), (hot, true)),
            1 => assert_eq!((gain, with_hot), (all - entry, true)),
            2 => assert!(all > BYTECODE_MAX && gain <= BYTECODE_MAX && gain > BYTECODE_MAX - 100),
            _ => assert!(all > CANDIDATES_MAX + entry && gain == 0),
        }
    }
}

/// The default choice: two nested loops of operators gain in both forms; a function of table calls, and a small
/// function in form N, do not; the entry code needs a loop.
#[test]
fn the_choice_takes_the_functions_that_gain() {
    let text = "function hot(n) { let s = 0; for (let i = 0; i < n; i++) for (let j = 0; j < n; j++) s = (s * i + j) | 0; return s; }\n\
                function small(a, b) { return a + b; }\n\
                function steps(a) { return [a, [a], { b: a }, typeof a, () => a]; }\n\
                hot(small(1, 2)); steps(1);\n";
    let unit = compiled(text);
    let taken = |unit: &VerifiedUnit, threaded| {
        let options = CodegenOptions {
            threaded,
            ..CodegenOptions::current()
        };
        let takes = |(i, f)| Choice::Gain.takes(facts_of(f, &options), i == 0);
        let functions = unit.functions.iter().enumerate();
        functions.map(takes).collect::<Vec<_>>()
    };
    // The entry code, hot, small, steps, and the arrow function in it.
    assert_eq!(taken(&unit, true)[..4], [false, true, true, false]);
    assert_eq!(taken(&unit, false)[..4], [false, true, false, false]);
    let looped = compiled("let s = 0; for (let i = 0; i < 9; i++) s += i * i;\n");
    assert_eq!(taken(&looped, true), [true]);
}

#[test]
fn the_facts_of_a_run_name_the_functions() {
    // Functions that gain and never run, more than `CANDIDATES_MAX` of them, then the program. Few and long
    // ones: in a debug build each instruction of the entry code takes native stack.
    let work = "s = (s * j + b) | 0; ".repeat(100);
    let library: String = (0..400)
        .map(|i| {
            format!("function lib{i}(a, b) {{ let s = {i}; for (let j = 0; j < a; j++) {{ {work} }} return s; }}\n")
        })
        .collect();
    let program = "function hot(o) { return o.a * o.b + o.a - o.b; }\n\
                   function cold(o) { return o.a * o.b - o.a + o.b; }\n\
                   function loop(n) { let s = 0; for (let i = 0; i < n; i++) s += hot({ a: i, b: 2 }); return s; }\n\
                   print(loop(20), cold({ a: 1, b: 2 }));\n";
    let text = format!("{library}{program}");
    let unit = compiled(&text);
    let facts_of_run = |feedback| {
        let mode = Mode {
            dispatch: Dispatch::Match,
            threshold: 8,
            feedback,
            ..FIRST
        };
        let (out, facts) = std::thread::scope(|s| {
            on_a_thread(s, || (run_here(compiled(&text), mode).0, FACTS.take()))
        });
        (out, FactSnapshot::decode(&facts).unwrap())
    };
    let (want, facts) = facts_of_run(Feedback::FULL);
    let picks = |facts: &[FactSnapshot]| -> (bool, Vec<u32>) {
        let asked = Request {
            facts,
            ..request(Choice::Gain)
        };
        let n = native_part(&unit, &asked);
        (
            n.counts.run,
            n.functions.iter().map(|e| e.function).collect(),
        )
    };
    // The entry code, the library, `hot`.
    let hot = 1 + 400;
    assert_eq!(picks(std::slice::from_ref(&facts)), (true, vec![hot]));
    // Without facts, the choice of a large unit takes none.
    assert_eq!(picks(&[]), (false, vec![]));
    // The facts of another text: as without.
    let other = compiled("print(1);\n");
    let part = native_part(
        &other,
        &Request {
            facts: std::slice::from_ref(&facts),
            ..request(Choice::Gain)
        },
    );
    assert!(!part.counts.run);
    // The facts of an isolate that records properties only: as without, for a hot function of numbers is not
    // in them.
    let (_, lean) = facts_of_run(Feedback::ICS_ONLY);
    assert!(!lean.is_empty());
    assert_eq!(picks(&[lean]), (false, vec![]));
    // The unit of the build with facts runs as the bytecode does.
    let asked = Request {
        facts: &[facts],
        ..request(Choice::Gain)
    };
    let host = HostInfo::current();
    let (bytes, counts) =
        unit_bytes_with("unit.js", &text, Goal::Script, false, &host, Some(&asked)).unwrap();
    assert_eq!((counts.native, counts.run), (1, true));
    let (got, counts) = run_file(&bytes, FIRST);
    assert_eq!((got, count(&counts, "installed")), (want, 1), "{counts:?}");
}

#[test]
fn a_rebuild_gives_the_same_bytes() {
    let a = baseline(PROGRAM);
    assert!(a == baseline(PROGRAM));
    let plain = unit_bytes(
        "unit.js",
        PROGRAM,
        Goal::Script,
        false,
        &HostInfo::current(),
    )
    .unwrap();
    assert!(a.len() > plain.len());
}

/// No function crosses the end of a piece, but one that is larger, which has its piece and the ones after
/// it alone; and the table has each function that the translator takes.
#[test]
fn the_text_lies_in_pieces() {
    // 1 function larger than a piece, and enough others for more than one piece.
    let mut text = String::from("function big(a) { let s = 0;\n");
    for i in 0..1500 {
        text += &format!("s += a.p{} * {i} + a.q;\n", i % 40);
    }
    text += "return s; }\n";
    for i in 0..300 {
        text += &format!("function f{i}(a) {{ return a.x{i} + big(a) * (a.y - {i}); }}\n");
    }
    text += "function* g() { yield 1; }\n";
    let unit = compiled(&text);
    let n = native(&unit);
    // The generator too.
    assert_eq!(n.counts.native, 303);
    assert_eq!(n.counts.functions, 303);
    assert_eq!(n.counts.refused, 0);
    let mut spans: Vec<(usize, usize)> = n
        .functions
        .iter()
        .map(|e| {
            let v = &e.variants[0];
            (v.entry as usize, (v.entry + v.text_len) as usize)
        })
        .collect();
    assert!(spans.is_sorted());
    // The entry code, then the large one, after the shared code of its piece.
    assert!(spans[1].1 - spans[1].0 > TEXT_PIECE && spans[1].0 / TEXT_PIECE == 1);
    assert!(spans.last().unwrap().0 > 2 * TEXT_PIECE);
    spans.push((n.text.len().next_multiple_of(TEXT_PIECE), 0));
    for w in spans.windows(2) {
        let ((start, end), (next, _)) = (w[0], w[1]);
        assert!(start.is_multiple_of(16) && end <= next);
        if end - start > TEXT_PIECE {
            assert!(start - start / TEXT_PIECE * TEXT_PIECE < 8192);
            assert!(next / TEXT_PIECE > (end - 1) / TEXT_PIECE);
        } else {
            assert_eq!(start / TEXT_PIECE, (end - 1) / TEXT_PIECE);
        }
    }
}

#[test]
fn native_code_gives_the_results_of_the_bytecode() {
    let bytes = baseline(PROGRAM);
    for mode in [
        FIRST,
        Mode {
            threshold: 8,
            ..FIRST
        },
        Mode {
            gc_stress: 13,
            ..FIRST
        },
        // An isolate that records: the operator sites of the text start with no hint.
        Mode {
            feedback: Feedback::FULL,
            ..FIRST
        },
        // `Match` runs the bytecode of a function with form T code.
        Mode {
            dispatch: Dispatch::Match,
            ..FIRST
        },
    ] {
        let (want, none) = run(compiled(PROGRAM), mode);
        assert_eq!(count(&none, "units"), 0);
        assert!(want.starts_with("377 "), "{want}");
        let (got, counts) = run_file(&bytes, mode);
        assert_eq!(got, want, "{mode:?}");
        assert_eq!(count(&counts, "units"), 1);
        assert!(count(&counts, "installed") >= 12, "{mode:?} {counts:?}");
        assert!(count(&counts, "mapped-bytes") > 0);
        // An install is no run.
        let entered = count(&counts, "entered");
        assert_eq!(
            entered == 0,
            mode.dispatch == Dispatch::Match,
            "{mode:?} {counts:?}"
        );
    }
}

#[test]
fn every_way_out_of_a_shared_table_call() {
    let host = CodegenOptions::current();
    let (want, _) = run(compiled(WAYS), FIRST);
    assert!(want.contains("caller 3"), "{want}");
    assert!(
        want.contains("super,0,0") && want.contains("twice 4"),
        "{want}"
    );
    assert!(
        want.contains("own-f") && want.contains("own5f") && want.contains("turns,980,0"),
        "{want}"
    );
    for threaded in [host.threaded, false] {
        let options = CodegenOptions { threaded, ..host };
        let all = Request {
            options,
            ..request(Choice::All)
        };
        let unit = compiled(WAYS);
        let sections = native_part(&unit, &all);
        let bytes =
            write_unit_with(&unit, WAYS, &HostInfo::current(), Some(sections.sections())).unwrap();
        for gc_stress in [0, 7] {
            let mode = Mode { gc_stress, ..FIRST };
            let (got, counts) = run_file(&bytes, mode);
            assert_eq!(got, want, "form T: {threaded}, stress {gc_stress}");
            assert!(count(&counts, "installed") > 30, "{counts:?}");
        }
    }
}

/// The code forms that this host runs: form T where the VM has it, and form N.
fn forms() -> &'static [bool] {
    if CodegenOptions::current().threaded {
        &[true, false]
    } else {
        &[false]
    }
}

/// `text` with native code for every function, in the code form `threaded`.
fn in_form(text: &str, threaded: bool) -> Vec<u8> {
    let options = CodegenOptions {
        threaded,
        ..CodegenOptions::current()
    };
    let all = Request {
        options,
        ..request(Choice::All)
    };
    let host = HostInfo::current();
    unit_bytes_with("unit.js", text, Goal::Script, false, &host, Some(&all))
        .unwrap()
        .0
}

/// The poll of a loop gives 0 when the isolate terminates: no handler of the program takes that. With a
/// time guard, because a loop that goes on has no other end.
#[test]
fn a_terminate_request_ends_a_native_loop() {
    let text =
        "function f() { try { for (;;); } catch (e) { print(e); } finally { print(1); } }\nf();\n";
    for &threaded in forms() {
        let bytes = in_form(text, threaded);
        let (done, ended) = std::sync::mpsc::channel();
        let run = move || {
            let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
                panic!("a unit with native code");
            };
            native.code(&unit).expect("the rows lie in pieces").offer();
            let config = IsolateConfig {
                dispatch: FIRST.dispatch,
                feedback_threshold: FIRST.threshold,
                ..IsolateConfig::default()
            };
            let mut iso = Isolate::new_with(config, ExecOptions::jitless()).expect("the preset");
            iso.register_host_function("print", 1, print);
            let handle = iso.terminate_handle();
            let stopper = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                handle.terminate();
            });
            let r = iso.with_cx(|cx| cx.run_script(unit, "unit.js").map(|_| ()));
            stopper.join().expect("the stopper");
            assert!(r.expect_err("terminated").terminated, "form T: {threaded}");
            assert_eq!(PRINTED.take(), "");
            let counts = iso.with_cx(|cx| Ok(cx.unit_code_counts())).unwrap();
            assert_eq!(count(&counts, "installed"), 2);
            let _ = done.send(());
        };
        let thread = std::thread::Builder::new().stack_size(512 << 20);
        let thread = thread.spawn(run).expect("a thread");
        let late = ended.recv_timeout(std::time::Duration::from_secs(120));
        if late == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            panic!("form T: {threaded}: the loop still runs after 120 s");
        }
        thread
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e));
    }
}

/// The slots of the `Construct*` instructions, by function and slot.
fn construct_slots(unit: &VerifiedUnit) -> BTreeSet<(u32, u32)> {
    let mut out = BTreeSet::new();
    for (function, f) in unit.functions.iter().enumerate() {
        for i in Instructions::new(&f.bytecode).map(|i| i.expect("verified code")) {
            if matches!(i.opcode, Opcode::Construct | Opcode::ConstructWithSpread) {
                let operands = i.opcode.info().operands;
                let slot = operands.iter().position(|o| o.kind == OperandKind::Slot);
                let slot = i.operand(slot.expect("a construct has a slot"));
                out.insert((function as u32, slot as u32));
            }
        }
    }
    out
}

/// The count of a call record, and the record without it.
fn without_count(record: &str) -> (u32, String) {
    let rest = record.strip_prefix("Call(CallFacts { count: ");
    let (count, rest) = rest.and_then(|r| r.split_once(',')).expect("a call");
    (count.parse().unwrap(), rest.to_owned())
}

/// In form T the exports are equal byte by byte. In form N a construct goes through Rust each time, and
/// the count of a construct site is the one of its cold-path constructs (`CallFacts::count`): it is
/// larger there, and nothing else differs. Form N runs on every system; form T where the VM has it.
#[test]
fn native_code_writes_the_facts_of_the_bytecode() {
    let host = CodegenOptions::current();
    let forms = if host.threaded {
        &[true, false][..]
    } else {
        &[false]
    };
    for &threaded in forms {
        let options = CodegenOptions { threaded, ..host };
        let all = Request {
            options,
            ..request(Choice::All)
        };
        let (bytes, _) = unit_bytes_with(
            "unit.js",
            PROGRAM,
            Goal::Script,
            false,
            &HostInfo::current(),
            Some(&all),
        )
        .unwrap();
        let on_one_thread = || {
            let bytecode = compiled(PROGRAM);
            let constructs = construct_slots(&bytecode);
            run_here(bytecode, FIRST);
            let (want, want_records) = (FACTS.take(), RECORDS.take());
            assert!(want.len() > 1000);
            let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
                panic!("a unit with native code");
            };
            native.code(&unit).expect("the rows lie in pieces").offer();
            let (_, counts) = run_here(unit, FIRST);
            assert!(count(&counts, "installed") >= 12);
            let (got, got_records) = (FACTS.take(), RECORDS.take());
            assert_eq!(got_records.len(), want_records.len());
            for ((at, got), (want_at, want)) in got_records.iter().zip(&want_records) {
                assert_eq!(at, want_at);
                if got != want {
                    assert!(
                        !threaded && constructs.contains(at),
                        "{at:?}: {got} for {want}"
                    );
                    let ((n, got), (least, want)) = (without_count(got), without_count(want));
                    assert!(n > least && got == want, "{at:?}: {got} for {want}");
                }
            }
            assert!(!threaded || got == want, "the encoded facts");
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// The second program is there for the shared code of a piece, which has unwind rows of its own. The getter
/// and `valueOf` run under a table call that many sites share, where the stack is 2 words deeper (form T: only
/// `valueOf`). In form N the interpreter runs the `catch` block, under a call of the shared tail.
#[test]
fn the_native_unwinder_walks_through_unit_text() {
    let direct = "function g(k) { walk(); return k + 1; }\nfunction f(k) { return g(k) + 1; }\nprint(f(1));\n";
    let shared = "const o = { get g() { walk(); return 1; }, get t() { throw 4; }, valueOf() { walk(); return 2; } };\n\
                  function f(o) { return o.g + (o - 0); }\n\
                  function h(o) { try { return o.t; } catch (e) { walk(); return e; } }\n\
                  print(f(o), h(o));\n";
    for &threaded in forms() {
        for (text, want, functions) in [
            (direct, "walk true\n3\n", 3),
            (shared, "walk true\nwalk true\nwalk true\n3 4\n", 6),
        ] {
            let (got, counts) = run_file(&in_form(text, threaded), FIRST);
            assert_eq!(got, want, "form T: {threaded}");
            assert_eq!(count(&counts, "installed"), functions);
        }
    }
}

/// A code that runs once and has a loop is in native code from its start: nothing would bring it there
/// later. The other functions wait for the threshold.
///
/// Form N, which no writer makes now: the first call from JS makes the vector and still runs the bytecode (the
/// short paths of `slow::call` push a T0 frame); the ones after it are native. From Rust it is as form T.
#[test]
fn the_first_run_of_a_loop_is_native() {
    let entry = "for (let i = 0; i < 2; i++) print(native_frames());\n";
    let looped =
        "function f() { let n; for (let i = 0; i < 2; i++) n = native_frames(); return n; }\n";
    let plain = "function f() { return native_frames(); }\n";
    let host = CodegenOptions::current();
    let default = Mode {
        threshold: 8,
        ..FIRST
    };
    // The text, the function with native code, the output in form T and in form N, the installs.
    let cases = [
        (entry.to_string(), 0, "1\n1\n", "1\n1\n", 1),
        (
            format!("{looped}print(f(), f());\n"),
            1,
            "1 1\n",
            "0 1\n",
            1,
        ),
        (format!("{looped}print(call(f));\n"), 1, "1\n", "1\n", 1),
        (
            format!("{plain}print(f(), call(f));\n"),
            1,
            "0 0\n",
            "0 0\n",
            0,
        ),
    ];
    for threaded in [true, false] {
        if threaded && !host.threaded {
            continue;
        }
        let options = CodegenOptions { threaded, ..host };
        let all = Request {
            options,
            ..request(Choice::All)
        };
        for (text, function, form_t, form_n, installed) in &cases {
            let want = if threaded { form_t } else { form_n };
            let unit = compiled(text);
            let mut part = native_part(&unit, &all);
            part.functions.retain(|e| e.function == *function);
            let sections = Some(part.sections());
            let bytes = write_unit_with(&unit, text, &HostInfo::current(), sections).unwrap();
            let (got, counts) = run_file(&bytes, default);
            assert_eq!(&got, want, "form T: {threaded}\n{text}");
            assert_eq!(count(&counts, "installed"), *installed);
            assert_eq!(count(&counts, "entered"), *installed);
        }
    }
}

/// Doc 13 M-R9, its exception. A function with a loop that has native code records from its first call on, and
/// without that code from the eighth one on. So a literal whose first array alone got a string makes its next
/// arrays for any value with the code, and for int32 values without it. No program sees the kind, and a function
/// without a loop has the kinds of its bytecode.
#[test]
fn an_array_of_a_function_with_a_loop_can_have_another_kind() {
    let text = "function f(x) { const a = []; for (let i = 0; i < 2; i++) a[i] = x; return a[0] + a.length; }\n\
                function g(x) { const a = []; a[0] = x; return a[0] + a.length; }\n\
                let s = ''; for (let c = 0; c < 12; c++) s += f(c ? 1 : 's') + ',' + g(c ? 1 : 's') + ' ';\n\
                print(s);\n";
    let default = Mode {
        threshold: 8,
        ..FIRST
    };
    // The output, and the elements kind of the site in `f` and in `g`.
    let kinds = |bytes: Option<&[u8]>| {
        let on_one_thread = || {
            let (out, counts) = match bytes.map(|b| bunit::open(b, &HostInfo::current())) {
                None => run_here(compiled(text), default),
                Some(Opened::Native { unit, native }) => {
                    native.code(&unit).expect("the rows lie in pieces").offer();
                    run_here(unit, default)
                }
                Some(o) => panic!("want a unit with native code, got {}", o.outcome_name()),
            };
            let records = RECORDS.take();
            let kind = |function| {
                let of = |r: &&((u32, u32), String)| {
                    r.0.0 == function && r.1.contains("elements: Some(")
                };
                let (_, text) = records.iter().find(of).expect("a literal site");
                // The last one is that of the site; the one before it is in the shape of its last cold result.
                let kind = text.rsplit("elements: Some(").next().unwrap();
                kind.split(')').next().unwrap().to_string()
            };
            (out, [kind(1), kind(2)], count(&counts, "entered") > 0)
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread))
    };
    let (want, bytecode, none) = kinds(None);
    let (got, unit, native) = kinds(Some(&baseline(text)));
    assert_eq!((got, none, native), (want, false, true));
    assert_eq!(bytecode, ["PackedInt32", "PackedInt32"]);
    assert_eq!(unit, ["PackedElements", "PackedInt32"]);
}

/// The way back of a frame whose code gave up: the loop table of the unit. The throw in the second pass goes to
/// the interpreter with its frame, and the poll of the loop brings the frame back.
#[test]
fn a_loop_comes_back_to_its_native_code() {
    // `last` says if the last pass was in native code; `s` is the work, equal in each mode.
    let body = "try { if (i === 1) throw 7; s += i & 3; if (i > n - 2) last = native_frames(); } catch (e) { s += e; }";
    let cases = [
        format!(
            "function f(n) {{ let s = 0, last = 0; for (let i = 0; i < n; i++) {{ {body} }} print(s); return last; }}\n\
             print('native', f(3), f(15000));\n"
        ),
        // An inner loop: its header is another entry.
        format!(
            "function f(n) {{ let s = 0, last = 0;\n\
             for (let j = 0; j < 2; j++) for (let i = 0; i < n; i++) {{ {body} }} print(s); return last; }}\n\
             print('native', f(3), f(15000));\n"
        ),
        // The receiver with its fields, and a context slot that a closure writes.
        format!(
            "class K {{ constructor() {{ this.v = 1; }}\n\
             m(n) {{ let s = 0, last = 0; const add = () => {{ s += this.v; }};\n\
             for (let i = 0; i < n; i++) {{ {body} add(); this.v = (this.v + s) & 15; }}\n\
             print(s, this.v); return last; }} }}\n\
             print('native', new K().m(3), new K().m(15000));\n"
        ),
    ];
    for text in &cases {
        let work = |s: &str| {
            let lines = s.lines().filter(|l| !l.starts_with("native"));
            lines.map(String::from).collect::<Vec<_>>()
        };
        // The match loop: the handlers of a debug build do not jump to each other, so a long loop of them
        // fills the native stack.
        let reference = Mode {
            dispatch: Dispatch::Match,
            ..FIRST
        };
        let (bytecode, _) = run(compiled(text), reference);
        let (got, counts) = run_file(&baseline(text), FIRST);
        assert_eq!(work(&got).len(), 2);
        assert_eq!(work(&got), work(&bytecode), "{text}");
        assert_ne!(count(&counts, "installed"), 0);
        // 3 passes have no poll (one comes after 10,000), so the frame stays in the interpreter; the long loop
        // came back.
        assert!(got.ends_with("native 0 1\n"), "{got}{text}");
        assert!(bytecode.ends_with("native 0 0\n"));
    }
}

#[test]
fn an_uncaught_exception_has_its_place() {
    let text = "function a(n) { if (n === 0) null.x; return a(n - 1); }\nfor (let i = 0; i < 9; i++) print(i);\na(20);\n";
    let (want, _) = run(compiled(text), FIRST);
    let (got, counts) = run_file(&baseline(text), FIRST);
    assert!(count(&counts, "installed") > 0);
    assert_eq!(got, want);
}

#[test]
fn a_unit_that_does_not_fit_runs_its_bytecode() {
    let bytes = baseline(PROGRAM);
    let host = HostInfo::current();
    let (want, _) = run(compiled(PROGRAM), FIRST);
    let mut others = [host; 3];
    others[0].codegen_flags[0] ^= 1;
    others[1].root_shapes[7] ^= 1;
    others[2].target_arch ^= 3;
    for (i, other) in others.iter().enumerate() {
        match bunit::open(&bytes, other) {
            Opened::Bytecode { unit, .. } => {
                let (got, counts) = run(unit, FIRST);
                assert_eq!(got, want);
                assert_eq!(count(&counts, "units"), 0);
            }
            o => panic!("key {i}: want bytecode, got {}", o.outcome_name()),
        }
    }
    // A verdict for another host is no verdict for this one.
    let mut more = host;
    more.cpu_features ^= 1;
    if let Opened::Native { unit, native } = bunit::open(&bytes, &more) {
        assert!(native.code(&unit).is_none());
    }

    // The digest of another function, and a function that needs a CPU bit that no host has.
    let unit = compiled(PROGRAM);
    let good = native(&unit);
    let write = |n: &Native| write_unit_with(&unit, PROGRAM, &host, Some(n.sections())).unwrap();
    let mut wrong = good.clone();
    let other = wrong.functions[1].digest;
    wrong.functions[0].digest = other;
    let (got, counts) = run_file(&write(&wrong), FIRST);
    assert_eq!(got, want);
    assert_eq!(count(&counts, "digest"), 1);

    // An unwind section that is not the writer's: no text runs.
    let mut bad = good.clone();
    let len = bad.unwind.len();
    bad.unwind.truncate(len - 5);
    let (got, counts) = run_file(&write(&bad), FIRST);
    assert_eq!(got, want);
    assert_eq!(count(&counts, "installed"), 0);

    // A function that crosses the end of a piece into the next one: the part is not taken.
    let mut cross = good;
    cross.text.resize(2 * TEXT_PIECE, 0);
    let last = cross.functions.len() - 1;
    cross.functions[last - 1].variants[0].entry = (TEXT_PIECE - 16) as u32;
    cross.functions[last - 1].variants[0].text_len = 64;
    cross.functions[last].variants[0].entry = (TEXT_PIECE + 64) as u32;
    match bunit::open(&write(&cross), &host) {
        Opened::Native { unit, native } => assert!(native.code(&unit).is_none()),
        Opened::Bytecode { .. } => {}
        o => panic!("got {}", o.outcome_name()),
    }

    // One bit of the text: the unit is not used at all.
    let at = bytes.len() / 2;
    let mut damaged = bytes;
    damaged[at] ^= 4;
    assert!(matches!(bunit::open(&damaged, &host), Opened::LoadError(_)));
}

#[test]
fn isolates_share_a_unit() {
    let bytes = baseline(PROGRAM);
    let (want, _) = run(compiled(PROGRAM), FIRST);
    for _ in 0..2 {
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    let (got, counts) = run_file(&bytes, FIRST);
                    assert_eq!(got, want);
                    assert!(count(&counts, "installed") >= 12);
                });
            }
        });
    }
}

#[test]
fn an_offer_is_for_its_own_source() {
    let bytes = baseline(PROGRAM);
    let other = PROGRAM.replace("fib(14)", "fib(13)");
    assert_eq!(other.len(), PROGRAM.len());
    let on_one_thread = || {
        let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
            panic!("a unit with native code");
        };
        native.code(&unit).expect("the rows lie in pieces").offer();
        let (got, counts) = run_here(compiled(&other), FIRST);
        assert!(got.starts_with("233 "), "{got}");
        assert_eq!(count(&counts, "units"), 0);
        // It still waits for its own.
        let (got, counts) = run_here(unit, FIRST);
        assert!(got.starts_with("377 "), "{got}");
        assert_eq!(count(&counts, "units"), 1);
    };
    std::thread::scope(|s| on_a_thread(s, on_one_thread));
}
