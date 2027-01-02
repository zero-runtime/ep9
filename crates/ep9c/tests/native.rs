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
//! | `a_run_says_which_sites_have_no_path` | with `--facts` no code for a loop whose elements or BigInts the text gives to the runtime |
//! | `the_facts_of_a_run_name_the_functions` | with `--facts` only the functions of the run get code, a large library beside them changes nothing, and facts of another text are not used |
//! | `a_rebuild_gives_the_same_bytes`, `the_text_lies_in_pieces` | the writer |
//! | `optimized_code_lies_in_pieces` | the same for optimized code: each function of a large unit runs its own |
//! | `native_code_gives_the_results_of_the_bytecode` | the same output, with a vector at the first call and at the eighth, and with a collection before each allocation |
//! | `a_unit_that_does_not_fit_runs_its_bytecode` | another key, another CPU, another architecture, a wrong digest, a bad table: the bytecode with the same output; a damaged text: no unit |
//! | `every_way_out_of_a_shared_table_call` | the same for a program of throws, accessors, field initializers, calls, loop polls and jumps that go on in another frame or in the interpreter, in both code forms |
//! | `a_terminate_request_ends_a_native_loop` | the result 0 of the loop poll, in both code forms |
//! | `native_code_writes_the_facts_of_the_bytecode` | H33: the export of a native run is valid for the unit and equal to the one of the bytecode, but for the count of a construct site in form N |
//! | `the_native_unwinder_walks_through_unit_text` | a host function under two unit frames sees the Rust frames below them, also through the shared code of a piece, in both code forms |
//! | `the_first_run_of_a_loop_is_native` | an entry code, and a function with a loop that JS or Rust calls once, run in native code, in both code forms |
//! | `an_array_of_a_function_with_a_loop_can_have_another_kind` | such a function records from its first call on, so an array literal in it can have another elements kind than without the unit (doc 13 M-R9); the output is the same |
//! | `a_loop_comes_back_to_its_native_code` | a frame that left the code by a caught throw goes on in it one poll later: at each loop header, with a receiver and with contexts that the code reads; a frame that does not show them stays in the interpreter |
//! | `a_wrong_fact_costs_time_and_no_result` | optimized code of a training run: with other values it leaves at its checks, has its baseline code after the bound, also with frames of the optimized code on the stack, and the output is the one of the bytecode |
//! | `a_cache_with_another_way_to_the_value_is_a_failed_check` | a shape with the value in another field, or on its prototype: no wrong value, and the exits stop at the bound |
//! | `a_collection_that_empties_a_cache_takes_no_code_away` | an exit at a cache that a collection emptied is no wrong guess, however many there are |
//! | `a_debugger_session_starts_no_code_of_a_unit` | a function that gets hot in a session gets its code at the end of it, in both kinds of units |
//! | `a_frame_leaves_when_a_debugger_comes` | a client that comes while native or optimized code runs: the frame goes on in the interpreter with its registers |
//! | `a_loop_sees_the_write_of_a_client_that_is_gone` | a debugger client that comes, writes a field and goes within one poll of a loop: the loop reads the new value |
//! | `a_method_is_the_one_of_its_own_class`, `a_constructor_that_counts_counts_once`, `a_constructor_keeps_the_shape_of_its_objects` | the links of a unit, where a live object has the shape of another text of the facts |
//! | `a_link_is_true_or_the_code_leaves` | the same for what the links of a unit name: globals, shapes, prototypes, constructors and their objects, also when the program changes them in the middle of a loop, and with a collection at each allocation |
//! | `an_object_has_the_method_of_its_own_class` | the same for classes with equal methods whose prototypes change one by one |
//! | `a_constructor_with_an_effect_has_code` | the same for a constructor that stores into other objects too: the function with the `new` has optimized code, and each effect is there once |
//! | `a_terminate_request_ends_an_optimized_loop` | the poll of optimized code; it prints how long the loop ran on |
//! | `isolates_share_a_unit` | two threads at one time, then again after both are gone |
//! | `an_offer_is_for_its_own_source` | a waiting native part never goes to another program |

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

use ep9_bytecode::{Instructions, Opcode, OperandKind, VerifiedUnit};
use ep9_facts::FactSnapshot;
use ep9_unit::blob::write_unit_with;
use ep9_unit::bunit::{self, Opened};
use ep9_unit::functions::TEXT_PIECE;
use ep9_unit::{CodegenOptions, HostInfo};
use ep9_vm::abi::export_facts;
use ep9_vm::debug::{DebugCx, DebugHandle, DebugHost, Debugger, Go, ScriptNote, UnitNote, Why};
use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};
use ep9c::build::{FileMode, unit_bytes, unit_bytes_with};
use ep9c::choice::{BYTECODE_MAX, CANDIDATES_MAX, Choice, facts as facts_of};
use ep9c::native::{Native, OptCounts, Optimize, Request, native_part};
use ep9c::opt::Take;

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
    /// The debugger client of `come()`.
    static CLIENT: RefCell<Option<(std::rc::Rc<Client>, DebugHandle)>> = const { RefCell::new(None) };
    /// The function of `hold()`.
    static HELD: Cell<u32> = const { Cell::new(0) };
    /// What `mode()` gives.
    static MODE: Cell<i32> = const { Cell::new(0) };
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

/// `mode()`: the number of the values that the program takes.
fn mode_number<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    Ok(ep9_vm::Local::int32(MODE.get()))
}

/// `native_frames()` when `mode()` is not 0, else 0.
fn native_frames_later<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    this: ep9_vm::Local<'s>,
    args: ep9_vm::Args<'s>,
    nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    match MODE.get() {
        0 => mode_number(cx, this, args, nt),
        _ => native_frames(cx, this, args, nt),
    }
}

/// The functions of the programs, always in this order: optimized code guesses the place of a global in the global
/// object of its training run.
fn with_functions(iso: &mut Isolate) {
    iso.register_host_function("print", 1, print);
    iso.register_host_function("walk", 0, walk);
    iso.register_host_function("native_frames", 0, native_frames);
    iso.register_host_function("call", 1, call);
    iso.register_host_function("mode", 0, mode_number);
    iso.register_host_function("come", 0, come);
}

/// `come()`: the debugger client of this thread, if there is one, connects at the next poll.
fn come<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    _args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    CLIENT.with_borrow(|c| {
        if let Some((client, handle)) = c {
            client.0.set(true);
            handle.request();
        }
    });
    Ok(ep9_vm::Local::undefined())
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
    let thread = std::thread::Builder::new().stack_size(4 << 30);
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
    // As `ep9 --facts-out`: the garbage collection below takes no shape out of the facts.
    let exec = if mode.feedback == Feedback::FULL {
        exec.stable_facts()
    } else {
        exec
    };
    let mut iso = Isolate::new_with(config, exec).expect("the preset");
    PRINTED.with(|p| p.borrow_mut().clear());
    with_functions(&mut iso);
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
    let bytes = unit_bytes("unit.js", text, FileMode::SCRIPT, &HostInfo::current()).unwrap();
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
        opt: None,
    }
}

fn native(unit: &VerifiedUnit) -> Native {
    native_part(unit, &request(Choice::All))
}

fn baseline(text: &str) -> Vec<u8> {
    let (host, all) = (HostInfo::current(), request(Choice::All));
    unit_bytes_with("unit.js", text, FileMode::SCRIPT, &host, Some(&all))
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
    used.extend(names(include_str!("../../ep9_tier/src/t2_facts.rs")));
    assert!(used.len() > 100, "the names of facts.rs are not found");
    // Facts of the value encoding and of the object layout: their versions are in the header
    // (`ep9_unit::codegen`).
    let known = |n: &String| {
        key.contains(n) || ["NATIVE_WORD_OFFSET", "FUNCTION_INFO"].contains(&n.as_str())
    };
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
        unit_bytes_with("unit.js", &text, FileMode::SCRIPT, &host, Some(&asked)).unwrap();
    assert_eq!((counts.native, counts.run), (1, true));
    let (got, counts) = run_file(&bytes, FIRST);
    assert_eq!((got, count(&counts, "installed")), (want, 1), "{counts:?}");
}

/// The loops have the same instructions, or ones of the same weight. Only the run says what their operands are.
#[test]
fn a_run_says_which_sites_have_no_path() {
    let text = "function sum(a, s) { for (let i = 0; i < 20; i++) { s = s + a[i & 1]; } return s; }\n\
                function sum1(a, s) { for (let i = 0; i < 20; i++) { s = s + a[i & 1]; } return s; }\n\
                function mul(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                function mul1(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                for (let k = 0; k < 9; k++) {\n\
                  sum([1, 2], 0); sum1({ 0: 1, 1: 2 }, 0);\n\
                  mul(3, k); mul1(3n, 2n);\n\
                }\n";
    let unit = compiled(text);
    let mode = Mode {
        dispatch: Dispatch::Match,
        threshold: 8,
        feedback: Feedback::FULL,
        ..FIRST
    };
    let facts = std::thread::scope(|s| {
        on_a_thread(s, || {
            run_here(compiled(text), mode);
            FACTS.take()
        })
    });
    let facts = [FactSnapshot::decode(&facts).unwrap()];
    let picks = |facts: &[FactSnapshot]| -> Vec<u32> {
        let asked = Request {
            facts,
            ..request(Choice::Gain)
        };
        let n = native_part(&unit, &asked);
        (n.functions.iter().map(|e| e.function))
            .filter(|&f| f != 0)
            .collect()
    };
    assert_eq!(picks(&[]), [1, 2, 3, 4]);
    assert_eq!(picks(&facts), [1, 3]);
}

#[test]
fn link_facts_also_name_sites_that_have_no_path() {
    let text = "function mul(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                function mul1(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                for (let k = 0; k < 9; k++) { mul(3, k); mul1(3n, 2n); }\n";
    let unit = compiled(text);
    let linked = ep9_aot::link(
        &[ep9_aot::LinkUnit {
            unit: &unit,
            imports: Vec::new(),
        }],
        0,
        &ep9_aot::LinkOptions::default(),
    );
    let asked = Request {
        facts: &linked.snapshots,
        ..request(Choice::Gain)
    };
    let n = native_part(&unit, &asked);
    assert!(!n.counts.run, "link facts are not a training run");
    let picked: Vec<u32> = n
        .functions
        .iter()
        .map(|e| e.function)
        .filter(|&f| f != 0)
        .collect();
    assert_eq!(picked, [1]);
}

#[test]
fn ics_only_facts_prefer_opt_link_weights_and_are_ignored_without_opt() {
    let text = "function mul(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                function mul1(a, b) { let s = a; for (let i = 0; i < 20; i++) { s = a * b; } return s; }\n\
                for (let k = 0; k < 9; k++) { mul(3, k); mul1(3n, 2n); }\n";
    let unit = compiled(text);
    let mode = Mode {
        dispatch: Dispatch::Match,
        threshold: 8,
        feedback: Feedback::ICS_ONLY,
        ..FIRST
    };
    let ics = std::thread::scope(|s| {
        on_a_thread(s, || {
            run_here(compiled(text), mode);
            FACTS.take()
        })
    });
    let ics = [FactSnapshot::decode(&ics).unwrap()];
    let linked = ep9_aot::link(
        &[ep9_aot::LinkUnit {
            unit: &unit,
            imports: Vec::new(),
        }],
        0,
        &ep9_aot::LinkOptions::default(),
    );
    let merged = [ep9_aot::merge::merge(&ep9_aot::merge::Merge {
        profile: Some(&ics[0]),
        link: Some(&linked.snapshots[0]),
        hints: None,
        ran: false,
    })
    .unwrap()];

    // Without `--opt`, rejected ICS_ONLY facts are not used for site weights.
    let base = native_part(
        &unit,
        &Request {
            facts: &ics,
            ..request(Choice::Gain)
        },
    );
    assert!(base.counts.known && !base.counts.run);
    let base_picked: Vec<u32> = base
        .functions
        .iter()
        .map(|e| e.function)
        .filter(|&f| f != 0)
        .collect();
    assert_eq!(base_picked, [1, 2]);

    // With `--opt`, merged link weights are used even when `request.facts` is ICS_ONLY.
    let opt = native_part(
        &unit,
        &Request {
            facts: &ics,
            opt: Some(Optimize {
                facts: &merged,
                take: Take::Worth,
                explain: false,
            }),
            ..request(Choice::Gain)
        },
    );
    assert!(opt.counts.known && !opt.counts.run);
    let opt_picked: Vec<u32> = opt
        .functions
        .iter()
        .map(|e| e.function)
        .filter(|&f| f != 0)
        .collect();
    assert_eq!(opt_picked, [1]);
}

#[test]
fn a_rebuild_gives_the_same_bytes() {
    let a = baseline(PROGRAM);
    assert!(a == baseline(PROGRAM));
    let plain = unit_bytes("unit.js", PROGRAM, FileMode::SCRIPT, &HostInfo::current()).unwrap();
    assert!(a.len() > plain.len());
    // With a training run each time.
    let two = || [0; 2].map(|_| optimized(LEAVES, CodegenOptions::current().threaded, 3));
    let [a, b] = std::thread::scope(|s| on_a_thread(s, two));
    assert!(a == b);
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
    unit_bytes_with("unit.js", text, FileMode::SCRIPT, &host, Some(&all))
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
            FileMode::SCRIPT,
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

/// The unit of `text` as `ep9` compiles a file: the facts of a run name the unit with its source in it.
fn with_source(text: &str) -> VerifiedUnit {
    let options = ep9_frontend::CompileOptions {
        engine_build_id: HostInfo::current().engine_build_id,
        embed_source: true,
    };
    let source = ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy);
    ep9_frontend::compile(text, source, options).expect("it compiles")
}

/// `text` with optimized code, for at least `least` functions, by the facts of a run with `mode()` 0. On the
/// thread of the caller.
fn optimized(text: &str, threaded: bool, least: usize) -> Vec<u8> {
    optimized_as(text, threaded, least, Take::Worth)
}

/// [`optimized`] for the functions that `take` says.
fn optimized_as(text: &str, threaded: bool, least: usize, take: Take) -> Vec<u8> {
    MODE.set(0);
    // With inline caches only, no arithmetic site has a fact.
    let feedback = Feedback::FULL;
    run_here(with_source(text), Mode { feedback, ..FIRST });
    let facts = ep9_facts::decode_set(&FACTS.take()).expect("the facts of the run");
    let (bytes, counts) = optimized_by(text, threaded, &facts, take);
    assert!(counts.functions >= least, "{counts:?}");
    bytes
}

/// `text` with the optimized code that `facts` give, and its counts.
fn optimized_by(
    text: &str,
    threaded: bool,
    facts: &[FactSnapshot],
    take: Take,
) -> (Vec<u8>, OptCounts) {
    let all = Request {
        options: CodegenOptions {
            threaded,
            ..CodegenOptions::current()
        },
        facts,
        opt: Some(Optimize {
            facts,
            take,
            explain: true,
        }),
        ..request(Choice::All)
    };
    let host = HostInfo::current();
    let (bytes, counts) =
        unit_bytes_with("unit.js", text, FileMode::SCRIPT, &host, Some(&all)).unwrap();
    (bytes, counts.opt)
}

/// The link step has no word of the place of a method. Rule L8 of `links.rs` guesses it, for a class with more
/// methods than the prototype has room for, for one with an `extends`, and one step further up.
#[test]
fn the_link_step_alone_finds_the_methods_of_a_class() {
    let text = "class A { constructor() { this.v = 1; } a() { return this.v; } b() { return 2; } c() { return 3; } d() { return 4; } e() { return 5; } }\n\
                class B extends A { constructor() { super(); this.w = 2; } f() { return this.w; } g() { return 7; } h() { return 8; } i() { return 9; } j() { return 10; } }\n\
                function one(o, n) { let s = 0; for (let i = 0; i < n; i++) s = s + o.a() + o.b() + o.c() + o.d() + o.e(); return s; }\n\
                function two(o, n) { let s = 0; for (let i = 0; i < n; i++) s = s + o.f() + o.g() + o.h() + o.i() + o.j() + o.a() + o.e(); return s; }\n\
                const a = new A(), b = new B();\n\
                for (let k = 0; k < 40; k++) print(one(a, 9), two(b, 9));\n";
    for &threaded in forms() {
        let on_one_thread = || {
            let unit = with_source(text);
            let whole = [ep9_aot::LinkUnit {
                unit: &unit,
                imports: Vec::new(),
            }];
            let facts = ep9_aot::link(&whole, 0, &ep9_aot::LinkOptions::default()).snapshots;
            let (bytes, counts) = optimized_by(text, threaded, &facts, Take::All);
            for f in ["one", "two"] {
                let line = counts.lines.iter().find(|l| l.contains(&format!(" {f}:")));
                let line = line.expect("a line for each function");
                assert!(
                    !line.contains("GetNamed") && !line.contains("Call"),
                    "{line}"
                );
            }
            let (want, _) = run_here(unit, FIRST);
            let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
                panic!("a unit with native code");
            };
            native.code(&unit).expect("the rows lie in pieces").offer();
            let (got, counts) = run_here(unit, FIRST);
            assert_eq!(got, want, "form T: {threaded}");
            assert!(
                count(&counts, "pinned") == 0 && count(&counts, "exits") < 32,
                "form T: {threaded}: {counts:?}"
            );
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// Optimized code polls at each pass of a loop: a terminate request ends one with no call and no exit in it.
#[test]
fn a_terminate_request_ends_an_optimized_loop() {
    let text = "const end = mode() ? -1 : 500;\n\
                function f(n) { let s = 0; for (let i = 0; i !== n; i = (i + 1) & 1023) s = (s + i) & 255; return s; }\n\
                f(end); f(end);\n";
    for &threaded in forms() {
        let (done, ended) = std::sync::mpsc::channel();
        let run = move || {
            let bytes = optimized(text, threaded, 1);
            MODE.set(1);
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
            iso.register_host_function("mode", 0, mode_number);
            let handle = iso.terminate_handle();
            let stopper = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let asked = std::time::Instant::now();
                handle.terminate();
                asked
            });
            let r = iso.with_cx(|cx| cx.run_script(unit, "unit.js").map(|_| ()));
            let late = stopper.join().expect("the stopper").elapsed();
            assert!(r.expect_err("terminated").terminated, "form T: {threaded}");
            let counts = iso.with_cx(|cx| Ok(cx.unit_code_counts())).unwrap();
            assert_eq!((count(&counts, "opt"), count(&counts, "exits")), (1, 0));
            eprintln!("form T: {threaded}: the loop ended {late:?} after the request");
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

/// `loops` calls back into itself in the middle of its loops, so its checks fail while more frames of its
/// optimized code are on the stack.
const LEAVES: &str = r#"
const m = mode();
class P { constructor(x) { this.x = x; } }
const values = [(k) => k, (k) => k % 2 ? 2147483647 - k : k + 0.5, (k) => k % 2 ? -0 : { valueOf() { return k; } }];
const objects = [(k) => new P(k), (k) => k % 2 ? { y: 1, x: k } : new P(k + 0.5), (k) => k % 3 ? new P("s") : { get x() { return k; } }];
const value = values[m], object = objects[m];
function sum(a, n) { let s = 0; for (let i = 0; i < n; i++) { s = s + a; } return s; }
function field(p, n) { let s = 0; for (let i = 0; i < n; i++) { s = s + p.x; } return s; }
function loops(a, d, cb) {
  let s = 0;
  for (let i = 0; i < 6; i++) {
    for (let j = 0; j < 10; j++) { s = s + ((a * j) & 7); s = s + (j ^ i); }
    if (i === 3) s = s + cb(d);
    for (let j = 0; j < 10; j++) { s = s + a; }
  }
  return s;
}
function sum1(d) { return d + 1; }
let odd = 0;
function end() { if (m === 2 && odd++ % 2) throw { code: 5 }; return 1; }
function back(d) { return d > 0 ? loops(value(d), d - 1, back) : end(); }
let out = "";
for (let k = 0; k < 24; k++) out += sum(value(k), 10) + "," + field(object(k), 10) + "," + loops(k, 0, sum1) + " ";
for (let k = 0; k < 3; k++) { try { out += loops(1, m ? 18 : 3, back) + " "; } catch (e) { out += "caught " + e.code + " "; } }
try { field(null, 3); } catch (e) { out += "null"; }
print(out);
"#;

/// Calls of the program between its functions: a method of 2 and of 3 classes, one that is too large for a body,
/// a function that calls itself, a body with a frame that throws, closures over one variable, and the loops over
/// an Array with each way out. Modes 1 and 2 have another function behind a name, another class, an Array that
/// changes in its loop, a hole, and things to loop over that are no Array.
const CALLS: &str = r#"
const m = mode();
class A { constructor(k) { this.k = k; } one() { return this.k; } two(v) { return this.one() + v; }
  large(n) { let s = this.k; for (let i = 0; i < n; i++) { s = (s * 3 + i) & 1023; if (s === 77) s = s + this.one(); } return s; } }
class B { constructor(k) { this.k = k; } one() { return this.k * 2; } two(v) { return this.one() - v; }
  large(n) { let s = 1; while (n-- > 0) s = (s + this.one()) & 511; return s; } }
class C { constructor(k) { this.k = k; } one() { return this.k + 0.5; } two(v) { if (v > 8) throw new Error("two " + this.k); return this.one() * v; }
  large(n) { return n; } }
const classes = [A, B, C];
const first = new A(1), second = new B(2), third = new C(3);
const own = { k: 4, two(v) { return v; }, large: (n) => -n };
function kinds(k) { return m === 0 ? [first, second, first] : k % 3 ? [first, third, second] : [own, second, { __proto__: second, k: 9 }]; }
function sum(list, v) { let s = 0; for (const o of list) s = s + o.two(v); return s; }
function larges(list, n) { let s = 0; for (const o of list) s = s + o.large(n); return s; }
function down(n) { return n < 2 ? n : down(n - 1) + down(n - 2); }
function outer(o, v) { const x = o.two(v); return x + o.one(); }
function counter() { let c = 0; return { add(v) { c = c + v; return c; }, get() { return c; } }; }
function count(c, n) { for (let i = 0; i < n; i++) c.add(i); return c.get(); }
function search(list, x) {
  let seen = 0;
  for (const v of list) { try { if (v === x) return seen; if (v < 0) break; if (v === 99) throw v; } finally { seen = seen + 1; } seen = seen + 10; }
  return -seen;
}
function pairs(list) { let s = 0; for (const [a, b] of list) s = s + a * b; return s; }
function* three() { yield 1; yield 2; yield 3; }
function* steps(k) { try { yield 1; yield 2; yield 3; yield 4; } finally { k.ends = k.ends + 1; } }
const ends = { ends: 0 };
const lists = [(k) => [1, 2, 3, k], (k) => k % 2 ? [1, , 3, k] : [0.5, "1", k], (k) => k % 2 ? steps(ends) : k % 4 ? three() : "123"];
const list = lists[m];
let out = "";
for (let k = 0; k < 24; k++) {
  const c = counter();
  out += sum(kinds(k), k & 3) + "," + larges(kinds(k), 5 + (k & 1)) + "," + down(k % 7) + "," + outer(k % 2 ? first : m ? third : first, 2);
  out += "," + count(c, k) + "," + search(list(k), 3) + "," + pairs([[1, k], [k, 2]]) + " ";
  if (m === 1 && k === 11) A.prototype.two = function (v) { return this.one() + v + 100; };
  if (m === 2 && k === 15) { B.prototype.large = (n) => "no"; c.add("x"); out += c.get() + " "; }
}
for (const l of [[1, -1, 3], [1, 99], [3], []]) { try { out += search(l, 3) + " "; } catch (e) { out += "thrown " + e + " "; } }
const grows = [1, 2];
let passes = 0;
for (const v of grows) { if (passes++ < (m ? 40 : 4)) grows.push(v + 1); }
out += grows.length + " ";
out += ends.ends + " ";
try { out += sum([first, third], 9); } catch (e) { out += e.stack; }
try { out += outer(third, 9); } catch (e) { out += e.stack; }
try { (function deep(n) { return deep(n + 1) + 1; })(0); } catch (e) { out += e.name; }
try { outer(null, 1); } catch (e) { out += " null"; }
print(out);
"#;

#[test]
fn a_wrong_fact_costs_time_and_no_result() {
    in_each_mode(LEAVES, 3, 3, &[0, 97]);
}

/// What the links of a unit name: a global of each kind, the shapes of loads and stores, prototypes with their
/// validity cells, and constructors with the shapes of their objects. In the modes 1 to 4 the program gives them
/// other values, from the start or in the middle of a loop.
const LINKS: &str = r#"
const m = mode();
class V {
  x = 0; y;
  constructor(x, y) { this.x = x; this.y = y; }
  add(o) { return new V(this.x + o.x, this.y + o.y); }
  len() { return this.x * this.x + this.y * this.y; }
}
class W {
  constructor(x, y) { this.y = y; this.x = x; }
  add(o) { return new W(o.x - this.x, this.y); }
  len() { return this.y; }
}
function F(v) { this.v = v; this.k = this.unit; }
F.prototype.unit = 3;
function G(v) { this.v = v; this.k = v; }
const C = m === 1 ? W : V;
let g = 1.5;
var h = 2;
const late = m > 1 ? 7 : -1;
function change(i) {
  if (i !== late) return 0;
  if (m === 2) { F.prototype = { unit: 5 }; g = "s"; }
  if (m === 3) { F.prototype.unit = 0.25; words[1] = { length: 3 }; V.prototype.len = W.prototype.len; h = { valueOf() { return 9; } }; }
  if (m === 4) { F.prototype.v = 1; F.prototype.none = 6; Object = 1; h = 0.5; V.prototype.add = function (o) { return o; }; }
  return 1;
}
function step(a, n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const p = new C(i, a), q = p.add(p);
    s = s + q.len() + g + h + change(i);
    q.x = p;
    s = s + q.x.y;
  }
  return s;
}
function list(n) { let p = null; for (let i = 0; i < n; i++) { p = new F(p); change(i); } return p; }
function depth(p) { let k = 0; while (p !== null) { k = k + p.k; if (p.none !== undefined) k = k + p.none; p = p.v; } return k; }
function other(n, K) { let p = null; for (let i = 0; i < n; i++) p = new K(i); return p.v + p.k; }
const words = ["ab", "c"];
function text(n) { let k = 0; for (let i = 0; i < n; i++) { const w = words[i & 1]; k = k + w.length + i ** 2 + (k + 0.5) % 3; change(i); } return k; }
let out = "";
// The shapes of dead objects are no facts.
const alive = [new C(1, 2), new F(0), new G(0)];
for (let k = 0; k < 8; k++) out += step(k, 12) + "," + depth(list(12)) + "," + other(4, m === 0 || k < 4 ? F : G) + "," + text(12) + " ";
print(out);
"#;

#[test]
fn a_link_is_true_or_the_code_leaves() {
    in_each_mode(LINKS, 5, 4, &[0, 5, 97]);
}

#[test]
fn a_call_of_another_function_gives_its_result() {
    in_each_mode(CALLS, 3, 8, &[0, 97]);
}

/// `work` has 2 sites for one shape. Only mode 0 comes to the second, a method of a prototype, so in mode 1 that
/// chain has no validity cell (rule N8 of `unit_links.rs`). A constructor with `this.x = x` would make the cell.
const ONE_SITE_WAITS: &str = r#"
const m = mode();
const first = { __proto__: { last() { return 1; } }, x: 3 };
function work(o, k, all) { let s = 0; for (let i = 0; i < 4; i++) s = s + o.x * k; return all ? s + o.last() : s; }
let out = "";
for (let k = 0; k < 60; k++) out += work(first, k, m === 0) + " ";
if (m === 2) out += work(first, 1, true);
print(out);
"#;

/// A site that did not run yet does not keep the shape from the others: one exit fills the link for all. With no
/// such rule each call leaves, and the function loses its code.
#[test]
fn a_site_that_waits_does_not_keep_the_shape() {
    let host = HostInfo::current();
    for &threaded in forms() {
        let on_one_thread = || {
            let bytes = optimized(ONE_SITE_WAITS, threaded, 1);
            for m in 0..3 {
                MODE.set(m);
                let (want, _) = run_here(with_source(ONE_SITE_WAITS), FIRST);
                let Opened::Native { unit, native } = bunit::open(&bytes, &host) else {
                    panic!("a unit with native code");
                };
                native.code(&unit).expect("the rows lie in pieces").offer();
                let (got, counts) = run_here(unit, FIRST);
                let at = format!("values {m}, form T: {threaded}: {counts:?}");
                assert_eq!(got, want, "{at}");
                assert!(count(&counts, "opt") >= 1, "{at}");
                assert_eq!(count(&counts, "pinned"), 0, "{at}");
                assert!(count(&counts, "exits") < 8, "{at}");
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// `small` runs in the code of `work` only: with `n` 0 `work` gets its code, and no call goes to `small` before that. Its
/// check is below a sum that can run JS, so the exit goes on in the frame of `small`, and T0 never counts a call of
/// it: with no vector from the exit each round of the loop leaves.
#[test]
fn a_small_function_that_only_its_caller_runs_gets_its_links() {
    let text = "const m = mode();\n\
                class P { constructor() { this.a = 1; this.x = 2; } }\n\
                const p = new P();\n\
                function small(o, i) { const t = i + 'a'; return o.x + t.length; }\n\
                function work(o, n) { let s = 0; for (let i = 0; i < n; i++) s = s + small(o, i); return s; }\n\
                for (let k = 0; k < 14; k++) print(work(p, m || k > 1 ? 6 : 0));\n";
    for &threaded in forms() {
        let on_one_thread = || {
            MODE.set(1);
            let feedback = Feedback::FULL;
            run_here(with_source(text), Mode { feedback, ..FIRST });
            let facts = ep9_facts::decode_set(&FACTS.take()).expect("the facts of the run");
            let (bytes, _) = optimized_by(text, threaded, &facts, Take::All);
            MODE.set(0);
            let (want, _) = run_here(with_source(text), FIRST);
            let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
                panic!("a unit with native code");
            };
            native.code(&unit).expect("the rows lie in pieces").offer();
            let (threshold, gc_stress) = (8, 1);
            let hot = Mode {
                threshold,
                gc_stress,
                ..FIRST
            };
            let (got, counts) = run_here(unit, hot);
            assert_eq!(got, want, "form T: {threaded}");
            let (exits, pinned) = (count(&counts, "exits"), count(&counts, "pinned"));
            assert!(
                (1..8).contains(&exits) && pinned == 0,
                "form T: {threaded}: {counts:?}"
            );
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// `A` and `B` have the same fields. `work` asks `wide`, an `A`, for `get` each time, and its first object only in
/// the last call. In mode 1 that one is a `B`. No site asked the prototype of `B` before, so its chain has no
/// validity cell; the chain of `A` has one (rule N10 of `unit_links.rs`).
const TWO_CLASSES: &str = r#"
const m = mode();
class A { x = 1; get() { return 1; } }
class B { x = 1; get() { return 2; } }
const a = new A(), b = new B(), wide = new A(); wide.y = 2;
function work(o, all) { let s = 0; for (let i = 0; i < 4; i++) s = s + o.x + wide.get(); return all ? s * 100 + o.get() : s; }
let out = "";
for (let k = 0; k < 40; k++) out += work(m ? b : a, m === 0) + " ";
out += work(m ? b : a, true);
print(out);
"#;

/// The objects of `K` are made in `run` by way of `make`, and `K` counts them. In the modes 1 and 2 the prototype
/// gets the property `more`, and only a site that does not run any more says that it is missing. So the shape of the new
/// objects has no link from then on, and the function `K` still has one (rule N5).
const COUNTS: &str = r#"
const m = mode(); let made = 0;
function count() { made++; }
class K { constructor() { this.z = 3; count(); } other() { return 2; } }
const first = new K(), wide = new K(); wide.y = 1;
function call(x) { let s = 0; for (let i = 0; i < 2; i++) s += x; return s; }
function make() { call(1); return new K(); }
function run(n, all) { let s = 0; for (let i = 0; i < n; i++) { if (all && first.more) s = 9; s = s + wide.other(); const k = make(); k.z = k.z + 1; } return s; }
let out = "";
for (let k = 0; k < 40; k++) {
  if (m && k === 10) K.prototype.more = 0;
  const before = made; out += run(10, !m || k < 10) + ":" + (made - before) + " ";
}
print(out);
"#;

/// The facts are right: the site `o.z` has objects of 2 classes, and the text of `L` comes first.
const TWO_TEXTS: &str = r#"
class L { z = 1; }
class K { constructor() { this.z = 3; } }
const other = new L(), first = new K();
function call(x) { let s = 0; for (let i = 0; i < 2; i++) s += x; return s; }
function make() { call(1); return new K(); }
function run(n, o) { let s = 0; for (let i = 0; i < n; i++) { o.z = i; const k = make(); k.z = k.z + 1; s = s + k.z; } return s; }
let out = "";
for (let k = 0; k < 40; k++) out += run(10, k & 1 ? other : first) + " ";
print(out);
"#;

/// The output of `text` in each mode, as a unit by the facts of mode 0, is the one of its bytecode. `check` gets the
/// mode and the counts.
fn as_bytecode_does(text: &str, check: impl Fn(i32, &[(&'static str, u64)]) + Sync) {
    let host = HostInfo::current();
    for &threaded in forms() {
        let on_one_thread = || {
            let bytes = optimized(text, threaded, 1);
            for m in 0..3 {
                MODE.set(m);
                let (want, _) = run_here(with_source(text), FIRST);
                let Opened::Native { unit, native } = bunit::open(&bytes, &host) else {
                    panic!("a unit with native code");
                };
                native.code(&unit).expect("the rows lie in pieces").offer();
                let (got, counts) = run_here(unit, FIRST);
                assert_eq!(got, want, "values {m}, form T: {threaded}: {counts:?}");
                assert!(count(&counts, "opt") >= 1, "{counts:?}");
                check(m, &counts);
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

#[test]
fn a_method_is_the_one_of_its_own_class() {
    as_bytecode_does(TWO_CLASSES, |_, _| ());
}

/// The check of the shape of a new object is above the body of its constructor (rule M8 of `build/make.rs`).
#[test]
fn a_constructor_that_counts_counts_once() {
    as_bytecode_does(COUNTS, |_, _| ());
}

/// A second text at a site does not take the shape of the new objects from the code that makes them.
#[test]
fn a_constructor_keeps_the_shape_of_its_objects() {
    as_bytecode_does(TWO_TEXTS, |_, counts| {
        assert_eq!(count(counts, "pinned"), 0, "{counts:?}");
        assert!(count(counts, "exits") < 16, "{counts:?}");
    });
}

/// The facts have 2 shapes of `K1` for `work`, and an object of the second one comes only at the end. Until then its
/// link is free, and a prototype that changes takes the validity cells away. So a live shape of another class, whose
/// chain has no cell then, asks for that link: it never gets it with the methods of `K1` (rule N10 of
/// `unit_links.rs`).
const CLASSES: &str = r#"
const m = mode();
let n = 0, all, out = "";
class K1 { two(x) { } }
class K2 { two(x) { n = n + x; return n; } }
function F1() { }
F1.prototype = { get(x) { }, two(x) { return x; } };
all = [new F1(), new K2(), new K1(), new K1()];
function work(n, x) { for (let i = 0; i < n; i++) x = all[i & 3].two(x << i); return x; }
function go(count, x) { for (let k = 0; k < 3; k++) { n = 0; out += work(count, x) + "," + n + " "; } }
go(61, 5);
(m === 1 ? K2 : m === 2 ? F1 : K1).prototype.d = true;
go(192, 1);
if (m === 3) { F1.prototype.two = K2.prototype.two; go(192, 1); }
all[2].d = 1;
go(192, 1);
print(out);
"#;

#[test]
fn an_object_has_the_method_of_its_own_class() {
    in_each_mode(CLASSES, 4, 1, &[0]);
}

/// Constructors with an effect beside their object. In the modes 1 to 3 a check below the effect fails: the effect
/// is there once. A store into an Array follows in `keep`, so the check of the links can not leave its loop.
const EFFECTS: &str = r#"
const m = mode();
let made = 0;
const tab = { n: 0, v: { w: 1 } };
class A { static n = 0; constructor(x) { A.n++; made = made + 1; this.x = x; this.y = x; } }
class B { constructor(t, x) { t.n = t.n + 1; this.n = t.n; if (x < 0) return; this.w = t.v.w; } }
function keep(a, n) { for (let i = 0; i < n; i++) { a[i & 3] = new A(i); a[4] = new B(tab, i); } return a[1].x + a[2].y + a[4].n + a[4].w; }
function change(k) {
  if (m === 1 && k === 30) tab.v = { z: 1, w: 2.5 };
  if (m === 2 && k === 30) { A.n = 0.5; made = 2147483640; }
  if (m === 3 && k === 30) tab.v = { get w() { made = made + 100; return 1; } };
  if (m === 3 && k === 40) A.prototype.y = 7;
}
let out = "";
const list = [0, 0, 0, 0, 0];
for (let k = 0; k < 60; k++) { change(k); out += keep(list, 9) + "," + A.n + "," + made + "," + tab.n + " "; }
print(out);
"#;

/// The check that the links have shapes is above each effect of a constructor. Below one, the function had no code.
#[test]
fn a_constructor_with_an_effect_has_code() {
    in_each_mode(EFFECTS, 4, 3, &[0, 7]);
}

/// Runs the optimized code of `text`, by the facts of a run with `mode()` 0, in each of `modes`: the output is
/// the one of the bytecode. In the mode 0 it leaves for its links only.
fn in_each_mode(text: &str, modes: i32, least: usize, stress: &[u32]) {
    let host = HostInfo::current();
    for &threaded in forms() {
        let on_one_thread = || {
            let bytecode = || with_source(text);
            let bytes = optimized(text, threaded, least);
            for m in 0..modes {
                MODE.set(m);
                let (want, _) = run_here(bytecode(), FIRST);
                assert!(text != LEAVES || want.contains("null"), "{want}");
                for &gc_stress in stress {
                    let at = format!("values {m}, form T: {threaded}, stress {gc_stress}");
                    let Opened::Native { unit, native } = bunit::open(&bytes, &host) else {
                        panic!("a unit with native code");
                    };
                    native.code(&unit).expect("the rows lie in pieces").offer();
                    let (got, counts) = run_here(unit, Mode { gc_stress, ..FIRST });
                    assert_eq!(got, want, "{at}");
                    assert!(count(&counts, "opt") >= least as u64, "{at}: {counts:?}");
                    let (exits, pinned) = (count(&counts, "exits"), count(&counts, "pinned"));
                    if m == 0 {
                        assert!(pinned == 0 && exits < 32, "{at}: {counts:?}");
                    } else if text == CALLS {
                        assert!(exits > 4, "{at}: {counts:?}");
                    } else if text == LEAVES {
                        assert!(pinned >= 2 && exits > 16, "{at}: {counts:?}");
                    }
                }
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// No code crosses the end of a piece, and that is so for optimized code and for the code of its loops too.
#[test]
fn optimized_code_lies_in_pieces() {
    let mut text = String::from("const o = { x: 1 }; let t = 0;\n");
    for i in 0..150 {
        text += &format!(
            "function f{i}(o, n) {{ let s = {i}; for (let i = 0; i < n; i++) s = s + o.x; return s; }} t = t + f{i}(o, 4);\n"
        );
    }
    text += "print(t);\n";
    let on_one_thread = || {
        let threaded = CodegenOptions::current().threaded;
        let bytes = optimized_as(&text, threaded, 150, Take::All);
        let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current()) else {
            panic!("a unit with native code");
        };
        native.code(&unit).expect("the rows lie in pieces").offer();
        let (got, counts) = run_here(unit, FIRST);
        assert_eq!(got, format!("{}\n", 150 * 149 / 2 + 150 * 4));
        assert!(count(&counts, "opt") >= 150, "{counts:?}");
        assert!(
            count(&counts, "mapped-bytes") > 2 * TEXT_PIECE as u64,
            "{counts:?}"
        );
    };
    std::thread::scope(|s| on_a_thread(s, on_one_thread));
}

/// The inline cache of a site says where the property is, and the code takes only the place that the facts name: for
/// another field of the object, and for a property of its prototype, each check fails, from the first call on. And a
/// loop whose check fails in each round leaves its code for good at the bound.
#[test]
fn a_cache_with_another_way_to_the_value_is_a_failed_check() {
    let text = "const m = mode();\n\
                class A { constructor() { this.y = 5; } }\n\
                A.prototype.x = 7;\n\
                function make(i) { return m === 0 ? { x: 1 } : m === 1 ? { y: 5, x: 7 } : m === 2 ? new A()\n\
                  : i & 1 ? { z: 5, x: 7 } : { y: 5, x: 7 }; }\n\
                function f(a, b, n) { let s = 0; for (let i = 0; i < n; i++) { const o = a; a = b; b = o; s = s + o.x; } return s; }\n\
                print(f(make(0), make(1), 200));\n\
                for (let i = 0; i < 3; i++) print(f(make(0), make(1), 10));\n";
    for &threaded in forms() {
        let on_one_thread = || {
            let bytes = optimized_as(text, threaded, 1, Take::All);
            for m in 0..4 {
                MODE.set(m);
                let x = if m == 0 { 1 } else { 7 };
                let want = format!("{1}\n{0}\n{0}\n{0}\n", 10 * x, 200 * x);
                let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current())
                else {
                    panic!("a unit with native code");
                };
                native.code(&unit).expect("the rows lie in pieces").offer();
                let (got, counts) = run_here(unit, FIRST);
                let at = format!("values {m}, form T: {threaded}: {counts:?}");
                assert_eq!(got, want, "{at}");
                let (exits, pinned) = (count(&counts, "exits"), count(&counts, "pinned"));
                // (16 is the bound of one function, `FAILED_MAX` in `unit_hot.rs`; `make` leaves some times too. Only
                // form T goes back into a loop, so in form N a call leaves 1 time.)
                let bound = threaded && m != 0;
                assert!((pinned >= 1) == bound && exits < 40, "{at}");
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// An exception that nobody catches names its line: thrown by a callee of optimized code, by an instruction of it
/// that has a check, and by a function that is in optimized code 3 times.
#[test]
fn an_exception_in_optimized_code_has_its_place() {
    let text = "const m = mode();\n\
                class P { constructor(x) { this.x = x; } }\n\
                function g(p) {\n\
                  if (m === 1) throw 5;\n\
                  return m === 2 ? p.q.r : p.x;\n\
                }\n\
                function f(p, n, k) {\n\
                  let s = 0;\n\
                  for (let i = 0; i < n; i++) {\n\
                    for (let j = 0; j < 9; j++) s = s + p.x;\n\
                    if (i === k)\n\
                      s = s + g(p);\n\
                  }\n\
                  return s;\n\
                }\n\
                function down(p, d) {\n\
                  let s = 0;\n\
                  for (let i = 0; i < 4; i++) for (let j = 0; j < 9; j++) s = s + p.x;\n\
                  if (d === 0) return m === 4 ? s + undefined.y : s;\n\
                  return s + down(p, d - 1);\n\
                }\n\
                const p = new P(2);\n\
                for (let i = 0; i < 3; i++) print(f(p, 4, 9), down(p, 2));\n\
                print(f(m === 3 ? undefined : p, 4, 2));\n\
                print(down(p, 2));\n";
    for &threaded in forms() {
        let on_one_thread = || {
            let bytes = optimized_as(text, threaded, 4, Take::All);
            for m in 0..5 {
                MODE.set(m);
                let (want, _) = run_here(with_source(text), FIRST);
                assert_eq!(want.contains(" at "), m != 0, "{want}");
                for gc_stress in [0, 11] {
                    let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current())
                    else {
                        panic!("a unit with native code");
                    };
                    native.code(&unit).expect("the rows lie in pieces").offer();
                    let (got, counts) = run_here(unit, Mode { gc_stress, ..FIRST });
                    let at =
                        format!("mode {m}, form T: {threaded}, stress {gc_stress}: {counts:?}");
                    assert_eq!(got, want, "{at}");
                    assert!(count(&counts, "opt") >= 4, "{at}");
                }
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// A function that is called once finds each inline cache empty in the first round of its loop, and leaves its code
/// there. Each time T0 fills the cache, and the frame goes on in the optimized code of that loop at the next round.
/// (Form N has no way into a loop.) A fact that is wrong in each round pins the function.
#[test]
fn a_loop_that_left_goes_on_in_its_optimized_code() {
    let text = "const m = mode();\n\
                class P { constructor(x, y) { this.x = x; this.y = y; } }\n\
                function once(p, n) {\n\
                  let s = 0;\n\
                  for (let i = 0; i < n; i++) {\n\
                    for (let j = 0; j < 20; j++) { s = s + (j & 3); s = s + p.x; }\n\
                    s = s - p.y;\n\
                  }\n\
                  return s;\n\
                }\n\
                print(once(new P(m ? 0.5 : 1, 2), 8));\n";
    for &threaded in forms() {
        let on_one_thread = || {
            let bytes = optimized(text, threaded, 1);
            for (m, want) in [(0, "384\n"), (1, "304\n")] {
                for gc_stress in [0, 13] {
                    MODE.set(m);
                    let Opened::Native { unit, native } = bunit::open(&bytes, &HostInfo::current())
                    else {
                        panic!("a unit with native code");
                    };
                    native.code(&unit).expect("the rows lie in pieces").offer();
                    let (got, counts) = run_here(unit, Mode { gc_stress, ..FIRST });
                    let at =
                        format!("values {m}, form T: {threaded}, stress {gc_stress}: {counts:?}");
                    assert_eq!(got, want, "{at}");
                    let [loops, exits, unfilled, pinned] =
                        ["opt-loops", "exits", "exits-unfilled", "pinned"]
                            .map(|n| count(&counts, n));
                    match (threaded, m) {
                        // The inner loop at `p.x`, and there again until the link of the shape has it ; the outer
                        // one at `p.y`.
                        (true, 0) => assert!(
                            (1..=2).contains(&loops)
                                && (2..=3).contains(&exits)
                                && unfilled == exits
                                && pinned == 0,
                            "{at}"
                        ),
                        (true, _) => assert!(loops >= 1 && exits >= 16 && pinned == 1, "{at}"),
                        (false, _) => assert!(loops == 0 && exits == 1, "{at}"),
                    }
                }
            }
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// The unit of `bytes`, and an isolate that has the host functions of `text` and gives the unit its native code.
fn ready(bytes: &[u8]) -> (VerifiedUnit, Isolate) {
    let Opened::Native { unit, native } = bunit::open(bytes, &HostInfo::current()) else {
        panic!("a unit with native code");
    };
    native.code(&unit).expect("the rows lie in pieces").offer();
    let config = IsolateConfig {
        dispatch: FIRST.dispatch,
        feedback_threshold: FIRST.threshold,
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, ExecOptions::jitless()).expect("the preset");
    PRINTED.with(|p| p.borrow_mut().clear());
    with_functions(&mut iso);
    (unit, iso)
}

fn run_in(iso: &mut Isolate, unit: VerifiedUnit) {
    iso.with_cx(|cx| cx.run_script(unit, "unit.js").map(|_| ()))
        .expect("no exception");
}

/// A major collection takes the shape of an object away with its last object, and the inline caches of that shape
/// with it. The guess is still right, so however often that happens, the function keeps its optimized code.
#[test]
fn a_collection_that_empties_a_cache_takes_no_code_away() {
    // 8 shapes, each at a site of its own. The links keep those that they have. So after each collection the last site
    // of both functions leaves: an exit finds the links of the sites before it.
    const ROUNDS: usize = 48;
    let each = |f: fn(usize) -> String| (0..8).map(f).collect::<String>();
    let text = format!(
        "function f(o, k) {{ {} return 0; }}\n\
         function make(k) {{ const o = {{}}; {} return o; }}\n\
         function round() {{ let t = 0; for (let k = 0; k < 8; k++) t += f(make(k), k); return t; }}\n\
         round();\n",
        each(|k| format!("if (k === {k}) return o.p{k} + 1; ")),
        each(|k| format!("if (k === {k}) o.p{k} = k; ")),
    );
    let on_one_thread = || {
        let threaded = CodegenOptions::current().threaded;
        let (unit, mut iso) = ready(&optimized_as(&text, threaded, 1, Take::All));
        run_in(&mut iso, unit);
        // (From Rust: in a debug build a loop of the interpreter keeps each object that it saw on the native stack.)
        for _ in 0..ROUNDS {
            iso.collect_garbage();
            run_in(&mut iso, compiled("print(round());\n"));
        }
        assert_eq!(PRINTED.with(|p| p.borrow().clone()), "36\n".repeat(ROUNDS));
        let counts = iso.with_cx(|cx| Ok(cx.unit_code_counts())).unwrap();
        // (64 is the bound between two collections, `UNFILLED_MAX` in `unit_hot.rs`.)
        assert!(count(&counts, "exits-unfilled") > 64, "{counts:?}");
        assert_eq!(count(&counts, "pinned"), 0, "{counts:?}");
    };
    std::thread::scope(|s| on_a_thread(s, on_one_thread));
}

/// A debugger that is connected or not, at the next poll.
struct Client(Cell<bool>);

impl DebugHost for Client {
    fn script(&self, unit: &UnitNote<'_>) -> Option<ScriptNote> {
        Some(ScriptNote {
            url: unit.file.to_owned(),
            ..ScriptNote::default()
        })
    }
    fn script_loaded(&self, _: &Debugger<'_>, _: u32) {}
    fn debug_info(&self, _: &UnitNote<'_>) -> Option<ep9_bytecode::DebugInfo> {
        None
    }
    fn poll(&self, cx: &mut DebugCx<'_, '_>) {
        let d = cx.debugger();
        if self.0.get() {
            d.connect();
        } else {
            d.disconnect();
        }
    }
    fn paused(&self, _: &mut DebugCx<'_, '_>, _: &Why) -> Go {
        Go::Resume
    }
}

/// A function that gets its feedback vector in a debugger session runs its bytecode until the session ends, and
/// then its native code: no machine code of a program starts while a client is there (`debug/park.rs`).
#[test]
fn a_debugger_session_starts_no_code_of_a_unit() {
    let text = "class P { constructor(x) { this.x = x; } }\n\
                const p = new P(2);\n\
                function f(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + i) & 255; s = s + p.x; } return s; }\n\
                for (let i = 0; i < 12; i++) print(f(20), native_frames());\n\
                function g(n) { let s = native_frames(); for (let i = 0; i < n; i++) s = s + 1; return s; }\n\
                print(g(3));\n";
    for optimize in [false, true] {
        let on_one_thread = || {
            let bytes = if optimize {
                optimized(text, CodegenOptions::current().threaded, 1)
            } else {
                baseline(text)
            };
            let (unit, mut iso) = ready(&bytes);
            let client = std::rc::Rc::new(Client(Cell::new(true)));
            let handle = iso.attach_debugger(client.clone());
            let installed = |iso: &mut Isolate| {
                let counts = iso.with_cx(|cx| Ok(cx.unit_code_counts())).unwrap();
                assert_eq!(count(&counts, "units"), 1, "{counts:?}");
                (count(&counts, "installed"), count(&counts, "opt"))
            };
            handle.request();
            iso.with_cx(|cx| cx.debug_poll()).expect("a poll");
            run_in(&mut iso, unit);
            assert_eq!(installed(&mut iso), (0, 0), "optimized: {optimize}");
            client.0.set(false);
            handle.request();
            iso.with_cx(|cx| cx.debug_poll()).expect("a poll");
            let (all, opt) = installed(&mut iso);
            assert!(all >= 2 && (opt >= 1) == optimize, "{all} {opt}");
            // (The first call of the optimized code leaves: its links have no value yet.)
            run_in(&mut iso, compiled("g(3); print(f(20), g(3) > 3);\n"));
            let want = "230 0\n".repeat(12) + "3\n230 true\n";
            assert_eq!(PRINTED.with(|p| p.borrow().clone()), want);
        };
        std::thread::scope(|s| on_a_thread(s, on_one_thread));
    }
}

/// A client that comes while a function runs: its frame goes on in the interpreter at the next poll, with each
/// register that it still reads, also if the code is optimized. In form T only: a text of form N calls the
/// interpreter for the rest of its frame, so its own native frame stays below it, and no count says that it left.
#[test]
fn a_frame_leaves_when_a_debugger_comes() {
    // The second loop runs until the frame has left its native code. The third one is longer than a budget: no poll
    // of it takes the frame back.
    let text = "function f(n, d) {\n\
                  let s = 0, a = n * 3, b = d + 0.5, k = 0;\n\
                  for (let i = 0; i < n; i++) { s = (s + i) & 255; b = b + 0.25; }\n\
                  const first = b, native = native_frames() > 0;\n\
                  come();\n\
                  while (k < 3 || (k < 90000 && native_frames() > 0)) { k = k + 1; b = b + d; }\n\
                  const left = k > 3 && k < 90000;\n\
                  if (left) for (let i = 0; i < 12000; i++) s = (s + i) & 255;\n\
                  return s + ' ' + first + ' ' + (b === first + k * d) + ' ' + a + ' ' + native + ' ' + left + ' ' + (native_frames() > 0);\n\
                }\n\
                for (let i = 0; i < 4; i++) f(40, 2);\n";
    for optimize in [false, true] {
        for &threaded in forms().iter().filter(|t| **t) {
            let on_one_thread = || {
                let bytes = if optimize {
                    optimized_as(text, threaded, 1, Take::All)
                } else {
                    in_form(text, threaded)
                };
                let (unit, mut iso) = ready(&bytes);
                let client = std::rc::Rc::new(Client(Cell::new(false)));
                let handle = iso.attach_debugger(client.clone());
                // (0 in the warm-up, so its second loop ends after 3 rounds.)
                iso.register_host_function("native_frames", 0, native_frames_later);
                MODE.set(0);
                run_in(&mut iso, unit);
                MODE.set(1);
                CLIENT.set(Some((client, handle)));
                run_in(&mut iso, compiled("print(f(40, 2));\n"));
                CLIENT.set(None);
                let got = PRINTED.with(|p| p.borrow().clone());
                assert_eq!(
                    got, "156 12.5 true 120 true true false\n",
                    "{optimize} {threaded}"
                );
            };
            std::thread::scope(|s| on_a_thread(s, on_one_thread));
        }
    }
}

/// A client that comes at a poll, calls the JS function that the program gave, and goes before the poll ends.
struct Passer;

impl DebugHost for Passer {
    fn script(&self, _: &UnitNote<'_>) -> Option<ScriptNote> {
        Some(ScriptNote::default())
    }
    fn script_loaded(&self, _: &Debugger<'_>, _: u32) {}
    fn debug_info(&self, _: &UnitNote<'_>) -> Option<ep9_bytecode::DebugInfo> {
        None
    }
    fn poll(&self, cx: &mut DebugCx<'_, '_>) {
        cx.debugger().connect();
        let change = cx.cx().debug_held(HELD.get()).expect("the program gave it");
        cx.cx()
            .call(change, ep9_vm::Local::undefined(), &[])
            .expect("no exception");
        cx.debugger().disconnect();
    }
    fn paused(&self, _: &mut DebugCx<'_, '_>, _: &Why) -> Go {
        Go::Resume
    }
}

/// `hold(f)`: what [`Passer`] calls.
fn hold<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: ep9_vm::Local<'s>,
    args: ep9_vm::Args<'s>,
    _nt: ep9_vm::Local<'s>,
) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
    HELD.set(cx.debug_hold(args.get(0)));
    Ok(ep9_vm::Local::undefined())
}

/// Optimized code reads a field that its loop does not write 1 time, before the loop. A debugger client can write
/// it at a poll of the loop, also one that is gone when the poll ends.
#[test]
fn a_loop_sees_the_write_of_a_client_that_is_gone() {
    let text = "const o = { x: 1 };\n\
                function f(o, n) { let s = 0; for (let i = 0; i < n; i++) s = s + o.x; return s; }\n\
                for (let i = 0; i < 4; i++) f(o, 20);\n\
                if (mode() === 1) hold(() => { o.x = 1000; });\n";
    for optimize in [false, true] {
        let on_one_thread = || {
            let threaded = CodegenOptions::current().threaded;
            let bytes = if optimize {
                optimized_as(text, threaded, 1, Take::All)
            } else {
                baseline(text)
            };
            let (unit, mut iso) = ready(&bytes);
            iso.register_host_function("hold", 1, hold);
            let handle = iso.attach_debugger(std::rc::Rc::new(Passer));
            MODE.set(1);
            run_in(&mut iso, unit);
            handle.request();
            run_in(&mut iso, compiled("print(f(o, 60000) > 60000);\n"));
            assert_eq!(PRINTED.with(|p| p.borrow().clone()), "true\n", "{optimize}");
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
