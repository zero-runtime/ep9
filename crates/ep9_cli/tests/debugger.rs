//! The debugger of the VM (`ep9_vm::debug`) with a host that a test scripts: the programs are JS
//! texts, so the front end gives the bytecode and the scopes, as in the binaries.
//!
//! A session is text, one line per pause: `reason function line:column`, with lines from 1 and
//! columns from 0. The last reference for the places and the reasons is node 24.22.1
//! (`tools/cdp/scripts/session.golden.jsonl`); here each test says what it wants.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use ep9_bytecode::DebugInfo;
use ep9_frontend::{CodegenError, CompileError, CompileOptions, DebugGoal, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::debug::{
    DebugCx, DebugHandle, DebugHost, Debugger, Go, PauseOnThrow, PlaceKind, ScopeKind, ScriptNote,
    UnitNote, Why, WriteError,
};
use ep9_vm::{
    Args, CompileFailure, CompilerHooks, Cx, Dispatch, Exception, ExecOptions, IntrinsicId,
    Isolate, IsolateConfig, JsArray, JsResult, Local, Throw,
};

// ---- the isolate -------------------------------------------------------------------------------

thread_local! {
    static PRINTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn print<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let mut texts = Vec::new();
    for i in 0..args.len() {
        let s = cx.to_string(args.get(i))?;
        texts.push(cx.display(s));
    }
    PRINTED.with_borrow_mut(|p| p.push(texts.join(" ")));
    Ok(Local::undefined())
}

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        other => CompileFailure::Internal(other.to_string()),
    }
}

/// The compiler of the isolate: every text gives its completion value.
static COMPILER: CompilerHooks = CompilerHooks {
    compile_script: |source| {
        ep9_frontend::compile_script_with_completion(source, Strictness::Sloppy).map_err(failure)
    },
    compile_eval: |source, ctx| {
        ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
    },
    compile_function: |kind, params, body| {
        ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
            .map_err(failure)
    },
};

#[derive(Clone, Copy)]
struct Mode {
    gc_stress: u32,
    dispatch: Dispatch,
    forced_t1: bool,
    /// `--tier=baseline`: code for hot functions only.
    hot_t1: bool,
    /// `--force-tier=opt`, with `forced_t1`.
    opt: bool,
}

const PLAIN: Mode = Mode {
    gc_stress: 0,
    dispatch: Dispatch::DEFAULT,
    forced_t1: false,
    hot_t1: false,
    opt: false,
};

/// Every mode in which a session must be the same.
fn modes() -> Vec<Mode> {
    let mut modes: Vec<Mode> = Dispatch::ALL
        .iter()
        .map(|&dispatch| Mode { dispatch, ..PLAIN })
        .collect();
    modes.push(Mode {
        gc_stress: 1,
        ..PLAIN
    });
    modes.extend(t1_modes());
    modes
}

/// Forced T1 with each dispatch, so with both forms of T1 code: a call is a jump (form T), or a nested
/// native call (form N: under the match loop). Empty in a build with no T1.
fn t1_modes() -> Vec<Mode> {
    let dispatches = Dispatch::ALL.iter().filter(|_| cfg!(feature = "jit"));
    let mode = |&dispatch| Mode {
        dispatch,
        forced_t1: true,
        ..PLAIN
    };
    dispatches.map(mode).collect()
}

/// The modes for a program that runs long: with no tail calls (a debug build), the sibling dispatch
/// needs native stack for each instruction.
fn long_modes() -> Vec<Mode> {
    let mut modes = modes();
    modes.retain(|m| !(cfg!(debug_assertions) && m.dispatch == Dispatch::Sibling));
    modes
}

fn isolate(mode: Mode) -> Isolate {
    PRINTED.with_borrow_mut(Vec::clear);
    let config = IsolateConfig {
        heap: HeapConfig {
            gc_stress: mode.gc_stress,
            verify_after_gc: mode.gc_stress > 0,
            ..HeapConfig::default()
        },
        dispatch: mode.dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&COMPILER),
        ..IsolateConfig::default()
    };
    let exec = if mode.forced_t1 || mode.hot_t1 {
        t1_options(mode)
    } else {
        ExecOptions::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 2, print);
    iso
}

/// `--force-tier=baseline` or `--tier=baseline`.
#[cfg(feature = "jit")]
fn t1_options(mode: Mode) -> ExecOptions {
    let _ = ep9_tier::set_permit(ep9_tier::Permit::BUILD);
    let flags = ep9_tier::TierFlags {
        force: mode.forced_t1,
        t1: mode.hot_t1,
        opt: mode.opt,
    };
    ep9_tier::exec_options_for(ExecOptions::default().preset(), flags, mode.dispatch)
        .expect("the build has T1")
}

#[cfg(not(feature = "jit"))]
fn t1_options(_: Mode) -> ExecOptions {
    unreachable!("no mode of this build has T1")
}

/// The output of the program, with its uncaught error as the last line.
fn output(r: Result<(), Exception>) -> Vec<String> {
    let mut out = PRINTED.with_borrow_mut(std::mem::take);
    if let Err(e) = r {
        out.push(format!("uncaught {}", e.message));
    }
    out
}

fn run_script(iso: &mut Isolate, source: &str) -> Vec<String> {
    let r = iso.with_cx_checkpoint(|cx| cx.evaluate_script(source, "test.js").map(|_| ()));
    output(r)
}

/// The output of `source` with no debugger.
fn plain(source: &str, mode: Mode) -> Vec<String> {
    run_script(&mut isolate(mode), source)
}

// ---- the host ----------------------------------------------------------------------------------

type Paused = Box<dyn FnMut(&mut DebugCx<'_, '_>, &Why) -> Go>;
type Loaded = Box<dyn FnMut(&Debugger<'_>, u32)>;
type Poll = Box<dyn FnOnce(&mut DebugCx<'_, '_>)>;

thread_local! {
    /// The index of the newest unit that is the program's.
    static LAST_UNIT: Cell<u32> = const { Cell::new(0) };
    /// What the next poll runs.
    static POLLS: RefCell<VecDeque<Poll>> = const { RefCell::new(VecDeque::new()) };
    static HANDLE: RefCell<Option<DebugHandle>> = const { RefCell::new(None) };
    /// The script that made each eval unit, as the debugger told the host.
    static CALLERS: RefCell<Vec<Option<u32>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `job` as a request of the client, at the next poll.
fn ask(job: impl FnOnce(&mut DebugCx<'_, '_>) + 'static) {
    POLLS.with_borrow_mut(|p| p.push_back(Box::new(job)));
    handle().request();
}

/// [`ask`] from another thread after `ms` milliseconds.
fn ask_later(ms: u64, job: impl FnOnce(&mut DebugCx<'_, '_>) + 'static) {
    POLLS.with_borrow_mut(|p| p.push_back(Box::new(job)));
    let handle = handle();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        handle.request();
    });
}

fn handle() -> DebugHandle {
    HANDLE.with_borrow(|h| h.clone().expect("a session"))
}

struct Host {
    loaded: RefCell<Loaded>,
    paused: RefCell<Paused>,
}

impl DebugHost for Host {
    fn script(&self, unit: &UnitNote<'_>) -> Option<ScriptNote> {
        LAST_UNIT.set(unit.unit);
        if let Some(eval) = unit.eval {
            CALLERS.with_borrow_mut(|c| c.push(eval.script));
        }
        // (a script with no name is a text of the client)
        let is_own = unit.file == "internal.js" || unit.eval.is_none() && unit.file.is_empty();
        (!is_own).then(|| ScriptNote {
            url: if unit.eval.is_some() {
                String::new()
            } else {
                unit.file.to_owned()
            },
            ..ScriptNote::default()
        })
    }

    fn script_loaded(&self, debugger: &Debugger<'_>, script: u32) {
        (self.loaded.borrow_mut())(debugger, script);
    }

    fn debug_info(&self, unit: &UnitNote<'_>) -> Option<DebugInfo> {
        let strictness = if unit.strict {
            Strictness::Strict
        } else {
            Strictness::Sloppy
        };
        let goal = if let Some(eval) = unit.eval {
            eval.context.map_or(DebugGoal::Function, DebugGoal::Eval)
        } else if unit.module {
            DebugGoal::Module
        } else {
            DebugGoal::ScriptWithCompletion(strictness)
        };
        ep9_frontend::debug_info(unit.source, goal).ok()
    }

    fn poll(&self, cx: &mut DebugCx<'_, '_>) {
        while let Some(job) = POLLS.with_borrow_mut(VecDeque::pop_front) {
            job(cx);
        }
    }

    fn paused(&self, cx: &mut DebugCx<'_, '_>, why: &Why) -> Go {
        (self.paused.borrow_mut())(cx, why)
    }
}

/// `reason function line:column` of a pause.
fn text(cx: &DebugCx<'_, '_>, why: &Why) -> String {
    let reason = match why {
        Why::Start => "start".to_owned(),
        Why::Breakpoints(ids) => format!("bp{ids:?}"),
        Why::DebuggerStatement => "debugger".to_owned(),
        Why::Step => "step".to_owned(),
        Why::Request => "request".to_owned(),
        Why::Exception { uncaught, rejects } => format!(
            "{}{}",
            if *uncaught { "uncaught" } else { "caught" },
            if *rejects { " rejection" } else { "" }
        ),
    };
    match cx.frames().first() {
        Some(f) => format!(
            "{reason} {} {}:{}",
            if f.function.is_empty() {
                "-"
            } else {
                &f.function
            },
            f.place.line + 1,
            f.place.column
        ),
        None => format!("{reason} no frame"),
    }
}

/// An isolate with an attached host whose session started.
struct Session {
    iso: Isolate,
}

impl Session {
    fn new(
        mode: Mode,
        loaded: impl FnMut(&Debugger<'_>, u32) + 'static,
        paused: impl FnMut(&mut DebugCx<'_, '_>, &Why) -> Go + 'static,
    ) -> Session {
        let mut session = Session::attached(mode, loaded, paused);
        session.serve(|cx| cx.debugger().connect());
        session
    }

    /// The host is there, and no client.
    fn attached(
        mode: Mode,
        loaded: impl FnMut(&Debugger<'_>, u32) + 'static,
        paused: impl FnMut(&mut DebugCx<'_, '_>, &Why) -> Go + 'static,
    ) -> Session {
        let mut iso = isolate(mode);
        POLLS.with_borrow_mut(VecDeque::clear);
        CALLERS.with_borrow_mut(Vec::clear);
        let handle = iso.attach_debugger(Rc::new(Host {
            loaded: RefCell::new(Box::new(loaded)),
            paused: RefCell::new(Box::new(paused)),
        }));
        HANDLE.set(Some(handle));
        Session { iso }
    }

    /// Runs `job` as a request of the client, with no JS on the stack.
    fn serve(&mut self, job: impl FnOnce(&mut DebugCx<'_, '_>) + 'static) {
        ask(job);
        self.iso.with_cx(|cx| cx.debug_poll()).expect("a poll");
        assert!(POLLS.with_borrow(VecDeque::is_empty), "the poll ran");
    }
}

/// The pauses and the output of `source` with breakpoints at `lines` (from 1, column 0). `go` gives
/// the way on for each pause.
fn session_in(
    mode: Mode,
    source: &str,
    lines: &[u32],
    mut go: impl FnMut(&mut DebugCx<'_, '_>, &Why, &str) -> Go + 'static,
) -> (Vec<String>, Vec<String>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let pauses = Rc::clone(&log);
    let lines = lines.to_vec();
    let mut s = Session::new(
        mode,
        move |d, id| {
            if d.script(id).expect("a script").url == "test.js" {
                for &line in &lines {
                    d.set_breakpoint(id, line - 1, 0, None).expect("a location");
                }
            }
        },
        move |cx, why| {
            let text = text(cx, why);
            pauses.borrow_mut().push(text.clone());
            go(cx, why, &text)
        },
    );
    let out = run_script(&mut s.iso, source);
    drop(s);
    let pauses = log.take();
    (pauses, out)
}

/// [`session_in`] in every mode, with the steps `steps` and then `Resume`; the output must be that of
/// a run with no debugger.
fn steps(source: &'static str, lines: &[u32], steps: &[Go]) -> Vec<String> {
    let mut first = None;
    for (i, mode) in modes().into_iter().enumerate() {
        let mut rest: VecDeque<Go> = steps.iter().copied().collect();
        let (pauses, out) = session_in(mode, source, lines, move |_, _, _| {
            rest.pop_front().unwrap_or(Go::Resume)
        });
        assert_eq!(out, plain(source, PLAIN), "mode {i}");
        match &first {
            None => first = Some(pauses),
            Some(first) => assert_eq!(&pauses, first, "mode {i}"),
        }
    }
    first.expect("a mode")
}

use Go::{Into, Out, Over, Resume};

// ---- breakpoints ---------------------------------------------------------------------------------

const ADD: &str = "\
function add(a, b) {
  const sum = a + b;
  return sum;
}
function outer(n) {
  let x = n;
  let y = 0;
  y = add(x, 2);
  return x + y;
}
print(outer(1));
";

#[test]
fn a_session_of_steps() {
    assert_eq!(
        steps(ADD, &[8], &[Into, Over, Out, Over, Resume]),
        [
            "bp[1] outer 8:2",
            "step add 2:14",
            "step add 3:13",
            "step outer 9:2",
            "step outer 9:15",
        ]
    );
}

#[test]
fn two_breakpoints_in_one_statement() {
    // The statement and the 2 calls in it are 3 places of line 2.
    const TEXT: &str = "function f(x) { return x; }\nprint(f(1) + f(2));\n";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |d, id| {
                let places = d.places(id, (1, 0), Some((2, 0)));
                assert_eq!(
                    places.iter().map(|p| (p.0.column, p.1)).collect::<Vec<_>>(),
                    [
                        (0, PlaceKind::Call),
                        (6, PlaceKind::Call),
                        (13, PlaceKind::Call),
                        (19, PlaceKind::Return),
                    ]
                );
                for (place, _) in places.into_iter().take(3) {
                    d.set_breakpoint(id, place.line, place.column, None)
                        .expect("a location");
                }
            },
            move |cx, why| {
                pauses.borrow_mut().push(text(cx, why));
                Go::Resume
            },
        );
        assert_eq!(run_script(&mut s.iso, TEXT), ["3"]);
        assert_eq!(
            *log.borrow(),
            ["bp[1] - 2:0", "bp[2] - 2:6", "bp[3] - 2:13"]
        );
    }
}

#[test]
fn a_breakpoint_in_a_loop() {
    const TEXT: &str = "\
let t = 0;
for (let i = 0; i < 4; i++) {
  t += i;
}
print(t);
";
    assert_eq!(steps(TEXT, &[3], &[]), ["bp[1] - 3:2"; 4]);
}

/// The returns that the text does not have (a generator resumed with `return`, the way out of a
/// `finally`, the reject of an async function) take no breakpoint. The places are those of node.
#[test]
fn breakpoints_at_the_ends_of_functions() {
    const TEXT: &str = "\
function* g(n) {
  yield n;
  n--;
}
print([...g(3)].join());
function k(a) {
  try {
    if (a) return a;
  } finally {
    a = 5;
  }
  return 2;
}
print(k(1), k(0));
async function f(n) {
  await n;
  return n;
}
f(1);
async function h(n) {
  if (n) return 5;
  n++;
}
h(0);
";
    for (line, places) in [
        (1, &["bp[1] g 2:2"][..]),
        (2, &["bp[1] g 2:2"]),
        (4, &["bp[1] g 4:0"]),
        (6, &["bp[1] k 8:4", "bp[1] k 8:4"]),
        (13, &["bp[1] k 12:11"]),
        (18, &["bp[1] f 17:11"]),
        (23, &["bp[1] h 23:0"]),
    ] {
        assert_eq!(steps(TEXT, &[line], &[]), places, "line {line}");
    }
}

/// Each place of `places` takes a breakpoint, and the lines around it go to the next place of the
/// innermost function there, or of a function inside of it. The places are those of node.
#[test]
fn breakpoints_bind_to_the_nearest_place() {
    const TEXT: &str = "\
class M {
  n = 1;
  constructor() {
    this.x = 1;
  }
  static s = print('s');
  get g() { return this.x; }

  one() { return 6; }
}
class Late extends M {
  more = 2;
}
function outer() {
  const o = {
    a() { return 1; },
    b() {
      return 2;
    },
  };
  if (o.a() > 1) {
    return [1].map((x) => x + 1);
  }
}
outer();
new Late().one();
{
  function inner(a) {
    if (a) return a;
  }
  inner(1);
}
";
    let mut s = Session::new(
        PLAIN,
        |d, id| {
            let places = d.places(id, (0, 0), None);
            assert!(places.len() > 25, "{places:?}");
            for (place, kind) in places {
                let (n, at) = d
                    .set_breakpoint(id, place.line, place.column, None)
                    .expect("a location");
                assert_eq!(at, place, "{kind:?}");
                assert!(d.remove_breakpoint(n));
            }
            // The line of the place for each line from 1 on.
            let lines = [
                2, 2, 4, 4, 5, 6, 7, 9, 9, 11, 11, 12, 15, 15, 15, 16, 18, 18, 18, 21, 21, 22, 24,
                24, 25, 26, 29, 29, 29, 30, 31, 32,
            ];
            for (line, want) in (1..).zip(lines) {
                let (n, at) = d.set_breakpoint(id, line - 1, 0, None).expect("a location");
                assert_eq!(at.line + 1, want, "line {line}");
                assert!(d.remove_breakpoint(n));
            }
        },
        |_, _| panic!("no breakpoint is left"),
    );
    assert_eq!(run_script(&mut s.iso, TEXT), ["s"]);
}

#[test]
fn a_breakpoint_in_a_generator_and_in_an_async_function() {
    const GENERATOR: &str = "\
function* g(n) {
  while (n > 0) {
    yield n;
    n--;
  }
}
const it = g(3);
print([...it].join());
";
    assert_eq!(steps(GENERATOR, &[4], &[]), ["bp[1] g 4:4"; 3]);
    const ASYNC: &str = "\
async function f(n) {
  let s = 0;
  while (n > 0) {
    s += await n;
    n--;
  }
  return s;
}
f(3).then((v) => print(v));
print('first');
";
    assert_eq!(steps(ASYNC, &[5], &[]), ["bp[1] f 5:4"; 3]);
}

#[test]
fn a_breakpoint_that_is_removed_or_has_a_condition() {
    const TEXT: &str = "\
function f(i) {
  return i * 2;
}
for (let i = 0; i < 6; i++) f(i);
print('end');
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |d, id| {
                let set = |c: &str| d.set_breakpoint(id, 1, 0, Some(c)).expect("a location").0;
                // Truthy for 1, 3, 5; throws; no expression.
                assert_eq!([set("i % 2"), set("nothing.x"), set("i i")], [1, 2, 3]);
            },
            move |cx, why| {
                let i = cx.evaluate_in_frame(0, "i").expect("a value");
                let i = i.as_int32().expect("a number");
                pauses.borrow_mut().push(format!("{} i={i}", text(cx, why)));
                if i == 3 {
                    assert!(cx.debugger().remove_breakpoint(1));
                    assert!(!cx.debugger().remove_breakpoint(1));
                }
                Go::Resume
            },
        );
        assert_eq!(run_script(&mut s.iso, TEXT), ["end"]);
        assert_eq!(*log.borrow(), ["bp[1] f 2:2 i=1", "bp[1] f 2:2 i=3"]);
    }
}

/// The hook that can refuse a text (`set_compile_strings_hook`) is for the texts of the program: a
/// client and a condition evaluate, and their `eval` too.
#[test]
fn a_program_that_may_not_compile_strings() {
    thread_local! {
        static ASKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    const TEXT: &str = "\
function f(a) {
  try { print(eval('a')); } catch (e) { print(e.name); }
  try { print(Function('return 1')()); } catch (e) { print(e.name); }
}
f(1);
f(2);
";
    for mode in modes() {
        ASKED.take();
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |d, id| {
                let set = |c: &str| d.set_breakpoint(id, 1, 0, Some(c)).expect("a location");
                set("eval('a') === 2");
            },
            move |cx, why| {
                let mut pauses = pauses.borrow_mut();
                pauses.push(text(cx, why));
                for e in ["a + 1", "eval('a + 2')", "Function('return 5')()"] {
                    let v = cx.evaluate_in_frame(0, e).expect("a value");
                    pauses.push(cx.cx().display(v));
                }
                Go::Resume
            },
        );
        s.iso.set_compile_strings_hook(Some(|_, _, body, _| {
            ASKED.with_borrow_mut(|a| a.push(body.to_owned()));
            Err(Throw)
        }));
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(out, ["EvalError"; 4]);
        assert_eq!(*log.borrow(), ["bp[1] f 2:8", "3", "4", "5"]);
        assert_eq!(ASKED.take(), ["a", "return 1", "a", "return 1"]);
    }
}

/// A condition compiles once: no unit stays of each hit. One that calls `eval` too.
#[test]
fn a_condition_makes_no_unit_at_each_hit() {
    const TEXT: &str = "\
function f(i) {
  const local = i;
  {
    let i = 'inner';
  }
  return local;
}
let before = eval('1');
for (let i = 0; i < 300; i++) f(i);
let after = eval('2');
";
    for mode in long_modes() {
        let units = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&units);
        let mut s = Session::new(
            mode,
            move |d, id| {
                seen.borrow_mut().push(LAST_UNIT.get());
                if id == 1 {
                    for condition in ["local === 299", "eval('i') === 299 && local > 0", "i i"] {
                        d.set_breakpoint(id, 5, 0, Some(condition))
                            .expect("a location");
                    }
                }
            },
            |cx, why| {
                assert_eq!(text(cx, why), "bp[1, 2] f 6:2");
                assert_eq!(scopes(cx)[0], "Local{i=299 local=299}");
                Go::Resume
            },
        );
        run_script(&mut s.iso, TEXT);
        let units = units.borrow();
        assert_eq!(units.len(), 3);
        // The units of 2 conditions, with the function around each.
        assert!(units[2] - units[1] < 10, "{units:?}");
    }
}

/// A condition reads the top frame alone, however deep it is.
#[test]
fn a_condition_in_a_deep_recursion() {
    const TEXT: &str = "\
function walk(n) {
  if (n === 0) return 0;
  return walk(n - 1) + 1;
}
print(walk(20000));
";
    let mode = if cfg!(debug_assertions) {
        PLAIN
    } else {
        *t1_modes().last().unwrap_or(&PLAIN)
    };
    let mut s = Session::new(
        mode,
        |d, id| {
            d.set_breakpoint(id, 1, 0, Some("n === 1"))
                .expect("a location");
        },
        |cx, _| {
            assert_eq!(cx.frames().len(), 20001);
            Go::Resume
        },
    );
    assert_eq!(run_script(&mut s.iso, TEXT), ["20000"]);
}

/// A request that a poll of a call serves arms this very call: 40 times a pause and 40 times a
/// breakpoint, in a loop with 7 calls.
#[test]
fn a_poll_of_a_call_that_arms_the_call() {
    const TEXT: &str = "\
var stop = false;
function a(x) { return x + 1; }
function b(x) { return x ^ 3; }
function work() {
  let s = 0;
  while (!stop) {
    s = (a(b(a(s) & 1023)) + b(a(s) | 1)) & 65535;
    s = a(b(s)) & 65535;
  }
  return s >= 0;
}
print(work());
";
    /// The next request: a pause, or a breakpoint at the first statement of the loop.
    fn next(n: u32) {
        ask(move |cx| {
            let d = cx.debugger();
            if n.is_multiple_of(2) {
                d.request_pause();
            } else {
                d.set_breakpoint(1, 6, 0, None).expect("a location");
            }
        });
    }
    for mode in long_modes() {
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, why| {
                let n = pauses.get();
                match why {
                    Why::Request => assert_eq!(n % 2, 0),
                    Why::Breakpoints(ids) => {
                        assert_eq!(
                            (n % 2, &*text(cx, why)),
                            (1, &*format!("bp{ids:?} work 7:4"))
                        );
                        assert!(cx.debugger().remove_breakpoint(ids[0]));
                    }
                    _ => panic!("{why:?}"),
                }
                pauses.set(n + 1);
                if n < 79 {
                    next(n + 1);
                } else {
                    cx.evaluate("stop = true").expect("runs");
                }
                Go::Resume
            },
        );
        ask_later(20, |cx| cx.debugger().request_pause());
        assert_eq!(run_script(&mut s.iso, TEXT), ["true"]);
        assert_eq!(count.get(), 80);
    }
}

#[test]
fn a_breakpoint_that_its_own_statement_reaches_again() {
    // The callback runs while the instruction of the outer pause runs.
    const TEXT: &str = "\
function walk(n) {
  return n === 0 ? 0 : [n - 1].map(walk)[0] + 1;
}
print(walk(3));
";
    assert_eq!(steps(TEXT, &[2], &[]), ["bp[1] walk 2:2"; 4]);
}

#[test]
fn a_breakpoint_in_a_getter_that_a_cache_answers() {
    const TEXT: &str = "\
class C {
  #p = 1;
  constructor() { this.x = 2; }
  get a() {
    return this.x;
  }
  get b() {
    return this.#p;
  }
}
const c = new C();
let t = 0;
for (let i = 0; i < 100; i++) t += c.a + c.b;
debugger;
t += c.a;
t += c.b;
print(t);
";
    for mode in long_modes() {
        let (pauses, out) = session_in(mode, TEXT, &[], |cx, why, _| {
            if *why == Why::DebuggerStatement {
                let script = cx.frames()[0].place.script;
                for line in [4, 7] {
                    cx.debugger()
                        .set_breakpoint(script, line, 0, None)
                        .expect("a location");
                }
            }
            Go::Resume
        });
        assert_eq!(out, ["303"]);
        assert_eq!(
            pauses,
            ["debugger - 14:0", "bp[1] get a 5:16", "bp[2] get b 8:4"]
        );
    }
}

// ---- steps ---------------------------------------------------------------------------------------

#[test]
fn steps_and_recursion() {
    const TEXT: &str = "\
function fact(n) {
  if (n < 2) return 1;
  const below = fact(n - 1);
  return n * below;
}
print(fact(3));
print('end');
";
    // Over does not stop in the deeper calls of the same function.
    assert_eq!(
        steps(TEXT, &[3], &[Over, Resume]),
        ["bp[1] fact 3:16", "bp[1] fact 3:16"]
    );
    const NO: &str = "\
function fact(n) {
  if (n < 2) return 1;
  const below = fact(n - 1);
  return n * below;
}
debugger;
print(fact(3));
print('end');
";
    assert_eq!(
        steps(NO, &[], &[Over, Into, Over, Over, Over, Out, Over]),
        [
            "debugger - 6:0",
            "step - 7:0",
            "step fact 2:2",
            "step fact 3:16",
            "step fact 4:2",
            "step fact 4:19",
            // The call of `print`.
            "step - 7:0",
            "step - 8:0",
        ]
    );
}

#[test]
fn a_step_out_stops_at_the_next_call_of_the_same_statement() {
    const TEXT: &str = "\
function a(x) { return x + 1; }
function b(y) { return y * 2; }
debugger;
print(a(b(1)), a(b(2)));
catchAll();
function catchAll() {}
";
    assert_eq!(
        steps(TEXT, &[], &[Over, Into, Out, Into, Out, Over, Over]),
        [
            "debugger - 3:0",
            "step - 4:0",
            "step b 2:16",
            "step - 4:6",
            "step a 1:16",
            // The second call of `b`.
            "step - 4:17",
            "step - 5:0",
            "step - 6:22",
        ]
    );
}

#[test]
fn a_step_into_a_callback_of_a_builtin() {
    const TEXT: &str = "\
debugger;
[1, 2].forEach((x) => {
  print(x);
});
print('end');
";
    assert_eq!(
        steps(TEXT, &[], &[Over, Into, Over, Into, Over, Over, Resume]),
        [
            "debugger - 1:0",
            "step - 2:0",
            "step - 3:2",
            "step - 4:0",
            // The builtin calls the callback again.
            "step - 3:2",
            "step - 4:0",
            "step - 5:0",
        ]
    );
}

#[test]
fn a_step_over_an_await_stays_in_the_function() {
    const TEXT: &str = "\
async function f() {
  debugger;
  const a = await 1;
  const b = await 2;
  return a + b;
}
f().then((v) => print(v));
print('first');
";
    assert_eq!(
        steps(TEXT, &[], &[Over, Over, Over, Over, Over, Resume]),
        [
            "debugger f 2:2",
            "step f 3:12",
            "step f 4:12",
            "step f 5:2",
            "step f 5:15",
            "step - 7:16",
        ]
    );
}

#[test]
fn a_step_over_a_yield_stays_in_the_generator() {
    const TEXT: &str = "\
function* g() {
  debugger;
  yield 1;
  print('later');
}
const it = g();
it.next();
print('caller');
it.next();
";
    assert_eq!(
        steps(TEXT, &[], &[Over, Over, Resume]),
        ["debugger g 2:2", "step g 3:2", "step g 4:2"]
    );
}

#[test]
fn a_step_out_through_a_builtin() {
    // The frame of `outer` waits for `forEach` and cannot get traps: the step ends in the next
    // function that it calls.
    const TEXT: &str = "\
function next() {
  return 1;
}
function outer() {
  [1, 2].forEach((x) => {
    if (x === 1) debugger;
  });
  print('after');
  return next();
}
print(outer());
";
    assert_eq!(
        steps(TEXT, &[], &[Out, Out, Resume]),
        ["debugger - 6:17", "step next 2:2", "step outer 9:16"]
    );
}

#[test]
fn a_step_out_of_a_throw_stops_at_the_catch() {
    const TEXT: &str = "\
function f() {
  debugger;
  throw new Error('x');
}
try {
  f();
} catch (e) {
  print(e.message);
}
";
    assert_eq!(
        steps(TEXT, &[], &[Over, Over, Resume]),
        ["debugger f 2:2", "step f 3:2", "step - 8:2"]
    );
}

#[test]
fn a_pause_at_the_start_and_on_request() {
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, why| {
                pauses.borrow_mut().push(text(cx, why));
                Go::Resume
            },
        );
        s.serve(|cx| cx.debugger().break_on_start());
        assert_eq!(run_script(&mut s.iso, ADD), ["4"]);
        assert_eq!(log.take(), ["start - 11:0"]);
        // The functions of the script run again, with no trap of the step left.
        assert_eq!(run_script(&mut s.iso, "print(outer(2))"), ["6"]);
        assert!(log.take().is_empty());
        s.serve(|cx| cx.debugger().request_pause());
        assert_eq!(run_script(&mut s.iso, "print(outer(3))"), ["8"]);
        assert_eq!(log.take(), ["request - 1:0"]);
    }
}

#[test]
fn a_pause_request_in_a_loop_with_no_statement() {
    // A client stops the loop from another thread.
    const TEXT: &str = "var stop = false; while (!stop); print('stopped');";
    for mode in long_modes() {
        let mut s = Session::new(
            mode,
            |_, _| {},
            |cx, why| {
                assert_eq!(*why, Why::Request);
                assert_eq!(cx.frames().len(), 1);
                cx.evaluate("stop = true").expect("runs");
                Go::Resume
            },
        );
        ask_later(50, |cx| cx.debugger().request_pause());
        assert_eq!(run_script(&mut s.iso, TEXT), ["stopped"]);
    }
}

// ---- throws --------------------------------------------------------------------------------------

#[test]
fn pauses_at_throws() {
    const TEXT: &str = "\
function f(x) {
  try {
    throw x;
  } finally {
    print('finally');
  }
}
try {
  f(1);
} catch {}
try {
  null.x;
} catch (e) {
  print(e.message);
}
new Promise(() => { throw 2; }).catch(() => {});
[3].forEach(f);
";
    let run = |mode, which: PauseOnThrow| {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, why| {
                let value = cx.exception().expect("a pause at a throw has its value");
                let value = cx.cx().display(value);
                pauses
                    .borrow_mut()
                    .push(format!("{} {value}", text(cx, why)));
                Go::Resume
            },
        );
        s.serve(move |cx| cx.debugger().pause_on_throw(which));
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(out, plain(TEXT, PLAIN));
        log.take()
    };
    for mode in modes() {
        let all = run(mode, PauseOnThrow::All);
        assert_eq!(all.len(), 4, "{all:?}");
        assert_eq!(all[0], "caught f 3:4 1");
        assert!(all[1].starts_with("caught - 12:"), "{all:?}");
        assert!(all[2].starts_with("uncaught - 16:"), "{all:?}");
        assert_eq!(all[3], "uncaught f 3:4 3");
        let uncaught = run(mode, PauseOnThrow::Uncaught);
        assert_eq!(uncaught[..], all[2..]);
        assert!(run(mode, PauseOnThrow::None).is_empty());
    }
}

/// A throw leaves one run of the interpreter for each builtin that calls back: it is one throw all the
/// way, and the same value is a new one after a `catch`.
#[test]
fn a_throw_through_many_builtins() {
    const TEXT: &str = "\
function deep(n, x) {
  if (n === 0) throw x;
  try {
    [1].forEach(() => { [1].map(() => deep(n - 1, x)); });
  } finally {
    done++;
  }
}
var done = 0;
for (let i = 0; i < 2; i++) {
  try {
    deep(20, 'x');
  } catch (e) {
    print(e, done);
  }
}
[1].some(() => { deep(20, 'y'); });
";
    fn test() {
        for mode in long_modes() {
            let log = Rc::new(RefCell::new(Vec::new()));
            let pauses = Rc::clone(&log);
            let mut s = Session::new(
                mode,
                |_, _| {},
                move |cx, why| {
                    pauses.borrow_mut().push(text(cx, why));
                    Go::Resume
                },
            );
            s.serve(|cx| cx.debugger().pause_on_throw(PauseOnThrow::All));
            let out = run_script(&mut s.iso, TEXT);
            assert_eq!(out, ["x 20", "x 40", "uncaught y"]);
            let want = ["caught deep 2:15", "caught deep 2:15", "uncaught deep 2:15"];
            assert_eq!(log.take(), want);
        }
    }
    on_a_large_stack(test);
}

/// Runs `test` on a thread with the native stack of `ep9`: with no optimization a run of the interpreter
/// that another one calls takes about 245 KiB.
fn on_a_large_stack(test: fn()) {
    let thread = std::thread::Builder::new().stack_size(64 << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

/// The throws of async code. `uncaught`: nothing waits for the promise at the time of the throw, as far
/// as the frames and the code after the call show it. A rejected `await` is no new throw.
#[test]
fn throws_that_reject_a_promise() {
    const TEXT: &str = "\
async function sync(n) { throw n; }
async function late(n) { await null; throw n; }
async function pass(n) { await late(n); }
async function* gen(n) { await null; throw n; }
function f(n) { throw n; }
async function main() {
  try { await sync(1); } catch {}
  try { await late(2); } catch {}
  try { await pass(3); } catch {}
  sync(4).catch(() => {});
  late(5).catch(() => {});
  sync(6);
  late(7);
  await 0; await 0;
  Promise.resolve().then(() => f(8)).catch(() => {});
  Promise.resolve().then(() => f(9));
  await 0; await 0; await 0;
  try { for await (const x of gen(10)); } catch {}
  try { f(11); } finally { f(12); }
}
main().catch((e) => print('main', e));
";
    let run = |mode, which: PauseOnThrow| {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, why| {
                let value = cx.exception().expect("a pause at a throw has its value");
                let value = cx.cx().display(value);
                let place = text(cx, why);
                let (what, _) = place.rsplit_once(' ').expect("a place");
                pauses.borrow_mut().push(format!("{value} {what}"));
                Go::Resume
            },
        );
        s.serve(move |cx| cx.debugger().pause_on_throw(which));
        assert_eq!(run_script(&mut s.iso, TEXT), ["main 12"]);
        log.take()
    };
    let want = [
        "1 caught rejection sync",
        "2 caught rejection late",
        "3 caught rejection late",
        "4 caught rejection sync",
        "6 uncaught rejection sync",
        "5 caught rejection late",
        "7 uncaught rejection late",
        "8 caught rejection f",
        "9 uncaught rejection f",
        "10 caught rejection gen",
        "11 caught rejection f",
        "12 caught rejection f",
    ];
    for mode in modes() {
        assert_eq!(run(mode, PauseOnThrow::All), want);
        let uncaught = want.into_iter().filter(|w| w.contains("uncaught"));
        assert_eq!(
            run(mode, PauseOnThrow::Uncaught),
            uncaught.collect::<Vec<_>>()
        );
    }
}

/// `later(f)`: a flow of the host (`Cx::await_host`) whose second step calls `f`; its promise gets the throw.
fn later<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let state = cx.new_record(&[promise.into(), args.callee().into(), this, args.get(0)]);
    cx.await_host(Local::undefined(), call_it, state)?;
    Ok(promise.into())
}

fn call_it<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>, _: Local<'s>, _: bool) -> JsResult<()> {
    let (promise, f) = (cx.get_index(state, 0)?, cx.get_index(state, 3)?);
    let promise = promise.as_object().expect("the promise");
    match cx.call(f, Local::undefined(), &[]) {
        Ok(v) => cx.resolve_pending(promise, v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
            Ok(())
        }
    }
}

/// A throw in a step of a host flow rejects the promise of the flow, as one in an async function.
#[test]
fn a_throw_in_a_step_of_a_host_flow() {
    const TEXT: &str = "\
function f(n) { throw n; }
later(() => f(1)).catch(() => {});
later(() => f(2));
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, why| {
                let value = cx.exception().expect("a pause at a throw has its value");
                let value = cx.cx().display(value);
                let place = text(cx, why);
                let (what, _) = place.rsplit_once(' ').expect("a place");
                pauses.borrow_mut().push(format!("{value} {what}"));
                Go::Resume
            },
        );
        s.iso.register_host_function("later", 1, later);
        s.serve(move |cx| cx.debugger().pause_on_throw(PauseOnThrow::All));
        assert_eq!(run_script(&mut s.iso, TEXT), [""; 0]);
        assert_eq!(
            log.take(),
            ["1 caught rejection f", "2 uncaught rejection f"]
        );
    }
}

// ---- scopes --------------------------------------------------------------------------------------

/// `kind{name=value, ..}` of the scopes of frame 0.
fn scopes(cx: &mut DebugCx<'_, '_>) -> Vec<String> {
    let mut all = Vec::new();
    for (i, s) in cx.scopes(0).iter().enumerate() {
        let mut bindings = Vec::new();
        cx.for_each_binding(0, i, |cx, name, value| {
            let value = value.map_or("-".to_owned(), |v| cx.display(v));
            bindings.push(format!("{name}={value}"));
        });
        all.push(format!("{:?}{{{}}}", s.kind, bindings.join(" ")));
    }
    all
}

#[test]
fn the_scopes_of_a_frame() {
    const TEXT: &str = "\
let top = 1;
function outer(p, q) {
  let captured = 2;
  const own = 3;
  {
    let block = 4;
    try { throw 5; } catch (e) {
      const f = function inner(a) {
        let late;
        debugger;
        let tdz = captured + a + e;
        return tdz;
      };
      print(f(6));
      debugger;
    }
  }
  return own;
}
print(outer(7));
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&log);
        let (_, out) = session_in(mode, TEXT, &[], move |cx, _, _| {
            let s = scopes(cx);
            seen.borrow_mut().push(s);
            Go::Resume
        });
        assert_eq!(out, ["13", "3"]);
        let log = log.take();
        assert_eq!(
            log[0],
            [
                "Local{a=6 late=undefined tdz=undefined}",
                "Catch{e=5}",
                "Closure{captured=2}",
                "Script{top=1}",
                "Global{}"
            ]
        );
        assert_eq!(log[1].len(), 6, "{:?}", log[1]);
        assert!(log[1][0].starts_with("Block{f="), "{:?}", log[1]);
        assert_eq!(
            log[1][1..],
            [
                "Catch{e=5}",
                "Block{block=4}",
                "Local{p=7 q=undefined captured=2 own=3}",
                "Script{top=1}",
                "Global{}"
            ]
        );
    }
}

#[test]
fn this_and_with() {
    const TEXT: &str = "\
class Base { constructor() { this.v = 1; } }
class Derived extends Base {
  constructor() {
    debugger;
    super();
    (() => { debugger; this.v; })();
  }
  m() { debugger; }
}
new Derived().m();
function sloppy() { debugger; }
sloppy.call(undefined);
sloppy.call(5);
with ({ w: 8 }) { debugger; }
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&log);
        session_in(mode, TEXT, &[], move |cx, _, _| {
            let this = cx.this(0);
            let kind = if this.is_undefined() {
                "undefined".to_owned()
            } else if this.is_same_bits(&cx.cx().global()) {
                "global".to_owned()
            } else if let Some(n) = this.as_number() {
                format!("{n}")
            } else {
                let v = cx.evaluate_in_frame(0, "this.v").expect("a value");
                format!("v={}", cx.cx().display(v))
            };
            let with = cx.scopes(0).iter().any(|s| s.kind == ScopeKind::With);
            let w = cx.evaluate_in_frame(0, "typeof w").expect("a value");
            assert_eq!(cx.cx().display(w) == "number", with);
            seen.borrow_mut().push(kind);
            Go::Resume
        });
        let log = log.take();
        assert_eq!(log[..4], ["undefined", "v=1", "v=1", "global"]);
        // A primitive receiver of a sloppy function is what the call gave or its wrapper.
        assert!(log[4] == "5" || log[4] == "v=undefined", "{log:?}");
        assert_eq!(log[5], "global");
    }
}

/// `other(text)`: the completion value of `text` in a new realm.
fn other<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let text = cx.to_string(args.get(0))?;
    let text = cx.display(text);
    let global = cx.create_realm()?;
    cx.with_realm(global, |cx| cx.evaluate_script(&text, "other.js"))
}

/// A frame has the globals of the realm of its function, and the console those of the program.
#[test]
fn frames_of_two_realms() {
    const TEXT: &str = "\
var who = 'main', result;
let own = 'm';
const f = other(`
  var who = 'other'; let own = 'o';
  (function f(cb) { let r = cb(); debugger; return who + own + r; })`);
print(f(() => { debugger; return typeof f; }), who, own);
";
    for mode in long_modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, _| {
                let mut log = pauses.borrow_mut();
                for frame in 0..cx.frames().len() {
                    let v = cx.evaluate_in_frame(frame, "who + own + (this === globalThis)");
                    log.push(cx.cx().display(v.expect("runs")));
                }
                let v = cx.evaluate("who + own + typeof f").expect("runs");
                log.push(cx.cx().display(v));
                let scopes = cx.scopes(1);
                let script = scopes.iter().position(|s| s.kind == ScopeKind::Script);
                let script = script.expect("a script scope");
                let at = |frame| cx.scopes(frame).len() - 1;
                let (first, second) = (at(0), at(1));
                let globals = (cx.scope_object(0, first), cx.scope_object(1, second));
                let (Some(a), Some(b)) = globals else {
                    panic!("a global scope is an object");
                };
                assert!(!cx.cx().same_value(a, b));
                if log.len() == 4 {
                    // In the frame of `f`, which waits for the callback.
                    cx.evaluate_in_frame(1, "who = 'O'; own += '1'")
                        .expect("runs");
                    let new = cx.evaluate("'2'").expect("runs");
                    cx.write(1, script, "own", new).expect("a binding");
                }
                Go::Resume
            },
        );
        s.iso.register_host_function("other", 1, other);
        assert_eq!(run_script(&mut s.iso, TEXT), ["O2function main m"]);
        let want = ["mainmtrue", "otherotrue", "mainmtrue", "mainmfunction"];
        assert_eq!(log.take()[..4], want);
    }
}

#[test]
fn writes_to_every_kind_of_binding() {
    const TEXT: &str = "\
let top = 1;
function outer(p, args) {
  let captured = 2;
  const own = 3;
  const inner = () => {
    debugger;
    return captured;
  };
  const seen = inner();
  debugger;
  return [p, captured, own, seen, top].join();
}
print(outer(0));
";
    for mode in modes() {
        let mut n = 0;
        let (_, out) = session_in(mode, TEXT, &[], move |cx, _, _| {
            n += 1;
            let value = |cx: &mut DebugCx<'_, '_>, text: &str| {
                let v = cx.evaluate(text).expect("a value");
                cx.cx().debug_hold(v)
            };
            let of = |cx: &DebugCx<'_, '_>, kind| {
                let scopes = cx.scopes(0);
                scopes.iter().position(|s| s.kind == kind).expect("a scope")
            };
            if n == 1 {
                let v = value(cx, "'c' + 1");
                let (scope, v) = (
                    of(cx, ScopeKind::Closure),
                    cx.cx().debug_held(v).expect("held"),
                );
                assert_eq!(cx.write(0, scope, "captured", v), Ok(()));
                assert_eq!(cx.write(0, scope, "nothing", v), Err(WriteError::NoBinding));
                let script = of(cx, ScopeKind::Script);
                assert_eq!(cx.write(0, script, "top", v), Ok(()));
                let global = of(cx, ScopeKind::Global);
                assert_eq!(
                    cx.write(0, global, "print", v),
                    Err(WriteError::NotWritable)
                );
            } else {
                let v = value(cx, "({ toString() { return 'o'; } })");
                let (scope, v) = (
                    of(cx, ScopeKind::Local),
                    cx.cx().debug_held(v).expect("held"),
                );
                // A parameter, and a constant in a register.
                assert_eq!(cx.write(0, scope, "p", v), Ok(()));
                assert_eq!(cx.write(0, scope, "own", v), Ok(()));
                cx.debugger().release_all();
                // An evaluation reads and writes them too.
                let r = cx.evaluate_in_frame(0, "seen + own + (p = `${p}!`)");
                assert_eq!(cx.cx().display(r.expect("a value")), "c1oo!");
            }
            Go::Resume
        });
        assert_eq!(out, ["o!,c1,o,c1,c1"]);
    }
}

#[test]
fn evaluations_in_a_frame() {
    const TEXT: &str = "\
function f(a) {
  'use strict';
  let b = 2;
  const c = 3;
  {
    let b = 20;
    debugger;
    a += b;
  }
  if (a < 0) print(tdz);
  let tdz = 1;
  return a + b + c + tdz;
}
print(f(1));
";
    for mode in modes() {
        let (_, out) = session_in(mode, TEXT, &[], |cx, _, _| {
            let mut show = |text: &str| match cx.evaluate_in_frame(0, text) {
                Ok(v) => cx.cx().display(v),
                Err(e) => format!(
                    "throws {}",
                    cx.cx()
                        .to_string(e)
                        .map_or_else(|_| "?".to_owned(), |s| cx.cx().display(s),)
                ),
            };
            assert_eq!(show("a + b + c"), "24");
            assert_eq!(show("[1, 2].map((x) => x + b).join()"), "21,22");
            assert_eq!(show("this"), "undefined");
            assert_eq!(
                show("tdz"),
                "throws ReferenceError: Cannot access 'tdz' before initialization"
            );
            assert_eq!(show("none"), "throws ReferenceError: none is not defined");
            assert!(show("1 +").starts_with("throws SyntaxError"));
            assert_eq!(show("'line\\n' + \"q\\\"\" // \u{2028}\n"), "line\nq\"");
            assert_eq!(show("throw 4"), "throws 4");
            // Only the inner b is there; the constant does not change.
            assert_eq!(
                show("c = 9"),
                "throws TypeError: Assignment to constant variable."
            );
            assert_eq!(
                show("b = 5; try { c = 9 } catch {} ; a = 100; a + b"),
                "105"
            );
            assert_eq!(show("c"), "3");
            // No evaluation pauses.
            assert_eq!(show("debugger; 7"), "7");
            Go::Resume
        });
        assert_eq!(out, ["111"]);
    }
}

/// The own name of a function expression: a constant of strict code, and sloppy code can write to it
/// with no effect.
#[test]
fn the_own_name_of_a_function() {
    const TEXT: &str = "\
const sloppy = function own(n) { debugger; return n; };
const strict = function own(n) { 'use strict'; debugger; return n; };
const captured = function own(n) { const f = () => own; debugger; return f === own; };
print(sloppy(1), strict(2));
print(captured(3) === false);
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&log);
        let (_, out) = session_in(mode, TEXT, &[], move |cx, _, _| {
            for text in ["typeof own", "own = 4; typeof own", "typeof own"] {
                let text = match cx.evaluate_in_frame(0, text) {
                    Ok(v) => cx.cx().display(v),
                    Err(_) => "throws".to_owned(),
                };
                seen.borrow_mut().push(text);
            }
            Go::Resume
        });
        assert_eq!(out, ["1 2", "true"]);
        let sloppy = ["function", "number", "function"];
        assert_eq!(log.borrow()[..3], sloppy);
        assert_eq!(log.borrow()[3..6], ["function", "throws", "function"]);
        assert_eq!(log.borrow()[6], "function");
    }
}

// ---- eval code, internal code, termination -------------------------------------------------------

#[test]
fn eval_code_is_a_script_and_internal_code_is_not() {
    const TEXT: &str = "\
eval('let q = 1;\\ndebugger;\\nq');
new Function('a', 'debugger; return a')(2);
print(internal(() => { debugger; return 3; }));
";
    for mode in modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let (pauses, urls) = (Rc::clone(&log), Rc::new(RefCell::new(Vec::new())));
        let loaded = Rc::clone(&urls);
        let mut s = Session::new(
            mode,
            move |d, id| {
                let script = d.script(id).expect("a script");
                let source = d.source(id).expect("its text").to_owned();
                assert_eq!(script.length as usize, source.len());
                loaded.borrow_mut().push((script.url, source));
            },
            move |cx, why| {
                let frames = cx.frames().len();
                pauses
                    .borrow_mut()
                    .push(format!("{} of {frames}", text(cx, why)));
                Go::Into
            },
        );
        s.iso
            .with_cx(|cx| {
                cx.evaluate_script(
                    "globalThis.internal = function (f) { debugger; let x = f(); return x; }",
                    "internal.js",
                )
                .map(|_| ())
            })
            .expect("runs");
        assert_eq!(run_script(&mut s.iso, TEXT), ["3"]);
        let log = log.take();
        assert_eq!(log[0], "debugger - 2:0 of 2");
        assert!(
            log.contains(&"debugger anonymous 3:0 of 2".to_owned()),
            "{log:?}"
        );
        // The frame of the internal function is not listed, and no step stops in it.
        assert!(log.contains(&"debugger - 3:23 of 2".to_owned()), "{log:?}");
        assert!(!log.iter().any(|l| l.contains(" internal ")), "{log:?}");
        let urls = urls.take();
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0].0, "test.js");
        assert_eq!(
            urls[1],
            (String::new(), "let q = 1;\ndebugger;\nq".to_owned())
        );
        assert!(urls[2].1.contains("debugger; return a"), "{urls:?}");
    }
}

/// Eval code and `Function()` texts from before the client came are scripts too, with the script that made
/// them, but not a text that ended and has no function.
#[test]
fn eval_code_from_before_the_client() {
    const BEFORE: &str = "\
(0, eval)('globalThis.a = function a(x) { debugger; return x; }');
(function () { let q = 5; globalThis.b = eval('(function b(x) { debugger; return x + q; })'); })();
globalThis.c = new Function('x', 'debugger; return x;');
for (let i = 0; i < 30; i++) eval('i + ' + i);
[1].forEach(() => { globalThis.d = internal('(function d() { debugger; })'); });
";
    for mode in long_modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let (pauses, loaded) = (Rc::clone(&log), Rc::clone(&log));
        let mut s = Session::attached(
            mode,
            move |d, id| {
                let source = d.source(id).expect("its text").to_owned();
                if d.script(id).expect("a script").url.is_empty() {
                    loaded.borrow_mut().push(source);
                }
            },
            move |cx, why| {
                pauses.borrow_mut().push(text(cx, why));
                let own = "globalThis.e = function () {}";
                cx.evaluate(own).expect("runs");
                cx.evaluate_in_frame(0, own).expect("runs");
                Go::Resume
            },
        );
        s.iso
            .with_cx(|cx| {
                cx.evaluate_script("globalThis.internal = (x) => (0, eval)(x)", "internal.js")
                    .map(|_| ())
            })
            .expect("runs");
        run_script(&mut s.iso, BEFORE);
        assert!(log.take().is_empty());
        s.serve(|cx| cx.debugger().connect());
        let texts = log.take();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert_eq!(CALLERS.take(), [Some(1); 34]);
        assert!(texts[1].starts_with("(function b(x)"), "{texts:?}");
        run_script(&mut s.iso, "a(1); b(1); c(1); d();");
        let want = [
            "debugger a 1:31",
            "debugger b 1:17",
            "debugger anonymous 3:0",
            "debugger d 1:16",
        ];
        assert_eq!(log.take(), want);
        // The next client gets the same list, and no text of this one.
        s.serve(|cx| {
            cx.debugger().disconnect();
            cx.debugger().connect();
        });
        assert_eq!(log.take(), texts);
    }
}

/// A text with no function that eval runs again is one script, with its breakpoints; the same text inside
/// of itself is another one.
#[test]
fn eval_code_that_runs_again() {
    const TEXT: &str = "\
function run(text) { return eval(text); }
for (let i = 0; i < 4; i++) run('n += 1;\\nn;');
function nest(d) { return d && eval('nest(d - 1)'); }
nest(3);
run('n += 1;\\nn;');
for (let i = 0; i < 4; i++) (0, eval)('n += 1;\\ndebugger;');
print(n);
";
    for mode in long_modes() {
        for late in [false, true] {
            let log = Rc::new(RefCell::new(Vec::new()));
            let (pauses, loaded) = (Rc::clone(&log), Rc::clone(&log));
            let mut s = Session::attached(
                mode,
                move |d, id| {
                    let source = d.source(id).expect("its text").to_owned();
                    if source.ends_with("\nn;") {
                        d.set_breakpoint(id, 1, 0, None).expect("a location");
                    }
                    if d.script(id).expect("a script").url.is_empty() {
                        loaded.borrow_mut().push(source.replace('\n', " "));
                    }
                },
                move |cx, why| {
                    let n = cx.evaluate("n").expect("runs");
                    let n = cx.cx().display(n);
                    let place = cx.frames()[0].place;
                    let what = matches!(why, Why::Breakpoints(_));
                    let what = if what { "bp" } else { "debugger" };
                    pauses
                        .borrow_mut()
                        .push(format!("{what} {} n = {n}", place.line));
                    Go::Resume
                },
            );
            run_script(&mut s.iso, "var n = 0;");
            if late {
                assert_eq!(run_script(&mut s.iso, TEXT), ["9"]);
                assert!(log.take().is_empty());
            }
            s.serve(|cx| cx.debugger().connect());
            assert!(log.take().is_empty());
            let start = if late { 9 } else { 0 };
            assert_eq!(run_script(&mut s.iso, TEXT), [(start + 9).to_string()]);
            let n = |i: i32| start + i;
            let mut want = vec!["n += 1; n;".to_owned()];
            want.extend((1..=4).map(|i| format!("bp 1 n = {}", n(i))));
            want.extend(["nest(d - 1)"; 3].map(str::to_owned));
            want.push(format!("bp 1 n = {}", n(5)));
            want.push("n += 1; debugger;".to_owned());
            want.extend((6..=9).map(|i| format!("debugger 1 n = {}", n(i))));
            assert_eq!(log.take(), want, "late {late}");
        }
    }
}

/// Eval code ends, a client comes and goes, and the same text runs again with nobody there: the client that
/// comes while it runs gets it as a script and can stop in it.
#[test]
fn eval_code_that_runs_again_between_two_clients() {
    const TEXT: &str = "\
var n = 0, times = 0, served;
function wait() { if (times-- > 0) { ring(); for (let i = 0; i < 20000; i++); } }
function run() { (0, eval)('wait();\\nn += 1;'); }
run();
";
    for mode in long_modes() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let (pauses, loaded) = (Rc::clone(&log), Rc::clone(&log));
        let mut s = Session::attached(
            mode,
            move |d, id| {
                let source = d.source(id).expect("its text").to_owned();
                if d.script(id).expect("a script").url.is_empty() {
                    loaded.borrow_mut().push(source.replace('\n', " "));
                }
            },
            move |cx, why| {
                assert_eq!(*why, Why::Request);
                for f in cx.frames() {
                    let script = cx.debugger().script(f.place.script);
                    let url = script.expect("the client knows the script").url;
                    let line = f.place.line;
                    pauses
                        .borrow_mut()
                        .push(format!("{} {url:?} {line}", f.function));
                }
                Go::Resume
            },
        );
        s.iso.register_host_function("ring", 0, ring);
        run_script(&mut s.iso, TEXT);
        s.serve(|cx| {
            cx.debugger().connect();
            cx.debugger().disconnect();
        });
        assert!(log.take().is_empty(), "the text has ended");
        assert_eq!(run_script(&mut s.iso, "times = 1; run(); print(n);"), ["2"]);
        let want = [
            "wait(); n += 1;",
            "wait \"test.js\" 1",
            " \"\" 0",
            "run \"test.js\" 2",
            " \"test.js\" 0",
        ];
        assert_eq!(log.take(), want);
    }
}

/// The frame of a direct eval has its own locals and the `this` around it, and so has a `Function()`
/// text its own.
#[test]
fn the_frames_of_eval_code() {
    const TEXT: &str = "\
class C {
  #p = 5;
  v = 9;
  method(arg) {
    let outer = 1;
    return eval(\"let a = 2; const k = 3; debugger; a + this.#p; a\") + outer;
  }
  arrow() { return (() => eval(\"'use strict'; let a = 20; debugger; a + this.v\"))(); }
}
print(new C().method(7), new C().arrow());
print((0, eval)('let a = 30; { let b = 1; debugger; a += b; } a'));
print(new Function('x', 'let a = 40; debugger; return a + x')(2));
";
    let want: &[&[&str]] = &[
        &["2", "102", "9", "7", "1", "throws"],
        &["20", "120", "9", "throws", "throws", "throws"],
        &["30", "130", "undefined", "throws", "throws", "1"],
        &["40", "140", "undefined", "throws", "throws", "1"],
    ];
    for mode in modes() {
        let mut n = 0;
        let (_, out) = session_in(mode, TEXT, &[], move |cx, _, _| {
            let shown = scopes(cx);
            assert!(shown[0].starts_with("Local{") || n == 2, "{shown:?}");
            let got = ["a", "a += 100", "this.v", "arg", "outer", "k = 1"].map(|text| {
                match cx.evaluate_in_frame(0, text) {
                    Ok(v) => cx.cx().display(v),
                    Err(_) => "throws".to_owned(),
                }
            });
            assert_eq!(got, want[n], "{shown:?}");
            n += 1;
            Go::Resume
        });
        assert_eq!(out, ["103 129", "131", "142"]);
    }
}

#[test]
fn a_termination_ends_a_pause() {
    for mode in long_modes() {
        let terminated = Rc::new(Cell::new(0));
        let count = Rc::clone(&terminated);
        let stop = Rc::new(RefCell::new(None::<ep9_vm::TerminateHandle>));
        let handle = Rc::clone(&stop);
        let mut s = Session::new(
            mode,
            |_, _| {},
            move |cx, _| {
                handle.borrow().as_ref().expect("a handle").terminate();
                assert!(cx.is_terminating());
                // An evaluation that polls stops too.
                assert!(cx.evaluate("for (;;);").is_err());
                // The poll took the request; the pause is over all the same.
                assert!(cx.is_terminating());
                count.set(count.get() + 1);
                Go::Resume
            },
        );
        *stop.borrow_mut() = Some(s.iso.terminate_handle());
        let r = s.iso.with_cx(|cx| {
            cx.evaluate_script(
                "try { debugger; print('no'); } catch { print('no'); } finally { print('no'); }",
                "test.js",
            )
            .map(|_| ())
        });
        assert!(r.expect_err("terminated").terminated);
        assert_eq!(terminated.get(), 1);
        // The isolate goes on after it.
        assert_eq!(run_script(&mut s.iso, "print('yes')"), ["yes"]);
    }
}

#[test]
fn the_end_of_a_session_leaves_nothing() {
    for mode in modes() {
        let mut s = Session::new(
            mode,
            |d, id| {
                d.set_breakpoint(id, 1, 0, None);
            },
            |cx, _| {
                cx.debugger().disconnect();
                Go::Into
            },
        );
        assert_eq!(run_script(&mut s.iso, ADD), ["4"]);
        assert_eq!(run_script(&mut s.iso, "debugger; print(outer(5))"), ["12"]);
        s.serve(|cx| {
            assert!(!cx.debugger().is_connected());
            // Held values are no part of the session: the host lets go of them.
            let v = cx.evaluate("({})").expect("runs");
            let id = cx.cx().debug_hold(v);
            cx.debugger().connect();
            cx.debugger().disconnect();
            assert!(cx.cx().debug_held(id).is_some());
            cx.debugger().release_all();
            assert!(cx.cx().debug_held(id).is_none());
            cx.debugger().connect();
        });
        // The same scripts again, and their breakpoints from `script_loaded`.
        assert_eq!(run_script(&mut s.iso, "print(outer(6))"), ["14"]);
    }
}

// ---- a session that starts while the program runs ------------------------------------------------

/// The value of the local `name` of the frame `frame`, and then `to` is written there.
fn swap_local(cx: &mut DebugCx<'_, '_>, frame: usize, name: &str, to: &str) -> String {
    let scopes = cx.scopes(frame);
    let scope = scopes.iter().position(|s| s.kind == ScopeKind::Local);
    let (scope, mut old) = (scope.expect("a local scope"), String::new());
    cx.for_each_binding(frame, scope, |cx, binding, v| {
        if binding == name {
            old = cx.display(v.expect("a value"));
        }
    });
    let new = cx.evaluate(to).expect("a value");
    assert_eq!(cx.write(frame, scope, name, new), Ok(()));
    old
}

/// The modes, forced T1 with collections all the time, and T1 code for hot functions only.
fn connect_modes() -> Vec<Mode> {
    let mut modes = long_modes();
    let t1: Vec<Mode> = modes.iter().filter(|m| m.forced_t1).copied().collect();
    let stressed = |&m| Mode { gc_stress: 7, ..m };
    let hot = |&m| Mode {
        forced_t1: false,
        hot_t1: true,
        ..m
    };
    modes.extend(t1.iter().map(stressed));
    modes.extend(t1.iter().map(hot));
    modes
}

/// The client comes while a loop runs, which is machine code under forced T1. The frame goes on in the
/// interpreter: its breakpoints pause, and its locals can be written.
#[test]
fn a_session_that_starts_in_a_running_loop() {
    const TEXT: &str = "\
var stop = false, ran = 0;
function spin(limit) {
  let local = 'l', other = [limit];
  while (!stop) {
    ran++;
  }
  return local + other;
}
stop = true;
spin(0);
stop = false;
print(spin(1), ran > 0);
print(spin(2));
";
    for (i, mode) in connect_modes().into_iter().enumerate() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                assert!(cx.frames()[0].writable);
                let mut log = pauses.borrow_mut();
                let to = ["'m'", "'n'", "stop = true; 'w'"][log.len()];
                let old = swap_local(cx, 0, "local", to);
                log.push(format!("{} {old}", text(cx, why)));
                Go::Resume
            },
        );
        ask_later(100, |cx| {
            let d = cx.debugger();
            d.connect();
            d.set_breakpoint(1, 4, 0, None).expect("a location");
        });
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(out, ["w1 true", "l2"], "mode {i}");
        let want = ["l", "m", "n"].map(|old| format!("bp[1] spin 5:4 {old}"));
        assert_eq!(*log.borrow(), want, "mode {i}");
    }
}

/// The same with a request in place of a breakpoint, and with one session after another.
#[test]
fn sessions_that_come_and_go_in_a_running_loop() {
    const TEXT: &str = "\
var stop = false;
function spin(limit) {
  let local = 'l', n = 0;
  while (!stop) n = (n + limit) | 0;
  return local;
}
stop = true;
spin(0);
stop = false;
print(spin(1));
";
    for (i, mode) in connect_modes().into_iter().enumerate() {
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let start = |cx: &mut DebugCx<'_, '_>| {
            cx.debugger().connect();
            cx.debugger().request_pause();
        };
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                let n = pauses.get();
                assert!(text(cx, why).starts_with("request spin 4:"));
                let old = swap_local(cx, 0, "local", &format!("'{n}'"));
                assert_eq!(
                    old,
                    if n == 0 {
                        "l".into()
                    } else {
                        (n - 1).to_string()
                    }
                );
                pauses.set(n + 1);
                cx.debugger().disconnect();
                if n < 5 {
                    ask(start);
                } else {
                    cx.evaluate("stop = true").expect("runs");
                }
                Go::Resume
            },
        );
        ask_later(50, start);
        assert_eq!(run_script(&mut s.iso, TEXT), ["5"], "mode {i}");
        assert_eq!(count.get(), 6);
    }
}

/// The frame of the loop waits 3 calls below the top one when the client comes: after the calls it
/// goes on in the interpreter all the same. (Only T1: a frame of the interpreter that waits for a
/// builtin gets its breakpoints at its next poll.)
#[test]
fn a_session_that_starts_above_a_running_loop() {
    const CALLS: u32 = 15;
    // `top` waits; each way of a call into it: plain, a method, a getter, a constructor, a builtin
    // that calls back, a spread, the constructors that run with no frame of a default one
    // (`push_construct_at`), and a constructor in Rust that calls back (`default_fields`). In the last 2
    // the text does the next statement with no call of the runtime, and `spend` ends the units after a poll
    // in which another entry makes the call (`profile::CALL_WINDOW`).
    const TEXT: &str = "\
var wait = false, go = false;
function top(x) { while (wait) go = true; return x; }
const o = {
  method(x) { return this.next(x); },
  next(x) { return top(x); },
  get got() { return top(5); },
  set put(v) { top(v); },
};
class Base { constructor(x) { this.x = top(x); } } const each = Function.prototype.call.bind([].forEach); function spend() { for (let i = 0; i < 200; i++); }
class C extends Base { field = top(1); constructor(x) { super(x); this.y = 1; } } class D extends Base {} class E extends D { f = 1 } class P extends Promise { f = 3 }
const calls = [
  function plain(n) { let local = 'l'; let r = o.method(n); r += 1; return local + r; },
  function getter(n) { let local = 'l'; let r = o.got; r += 1; return local + r; },
  function setter(n) { let local = 'l'; let r = 2; o.put = r; r += 1; return local + r; },
  function construct(n) { let local = 'l'; let r = new C(n).x; r += 1; return local + r; },
  function builtin(n) { let local = 'l'; let r = [n].map(o.next)[0]; r += 1; return local + r; },
  function spread(n) { let local = 'l'; let r = o.method(...[n]); r += 1; return local + r; },
  function nested(n) { let local = 'l'; let r = top(top(n) + 1); r += 1; return local + r; },
  function passed(n) { let local = 'l'; let r = new D(n).x; r += 1; return local + r; },
  function fields(n) { let local = 'l'; let r = new E(n).x; r += 1; return local + r; },
  function reflect(n) { let local = 'l'; let r = Reflect.construct(D, [n]).x; r += 1; return local + r; },
  function bound(n) { let local = 'l'; let r = new (D.bind(null, n))().x; r += 1; return local + r; },
  function many(n) { let local = 'l'; let r = new D(...[n, 2]).x; r += 1; return local + r; },
  function host(n) { let local = 'l'; let r = new P((ok) => ok(top(n))).f; r += 1; return local + r; },
  function dropped(n) { let local = 'l'; let r = n; spend(); [n].forEach(o.next); r += 1; return local + r; },
  function uncurried(n) { let local = 'l'; let r = n; spend(); each([n], o.next); r += 1; return local + r; },
];
for (let i = 0; i < 6; i++) for (const f of calls) f(3);
for (const f of calls) { wait = true; print(f.name, f(3)); }
print(calls.map((f) => f(3)).join());
";
    let want: &[&str] = &[
        "plain w4",
        "getter w6",
        "setter w3",
        "construct w4",
        "builtin w4",
        "spread w4",
        "nested w5",
        "passed w4",
        "fields w4",
        "reflect w4",
        "bound w4",
        "many w4",
        "host w4",
        "dropped w4",
        "uncurried w4",
        "l4,l6,l3,l4,l4,l4,l5,l4,l4,l4,l4,l4,l4,l4,l4",
    ];
    let mut t1 = connect_modes();
    t1.retain(|m| m.forced_t1);
    let plain = t1.iter().filter(|m| m.gc_stress == 0);
    let opt: Vec<Mode> = plain.map(|&m| Mode { opt: true, ..m }).collect();
    t1.extend(opt);
    for (i, mode) in t1.into_iter().enumerate() {
        // The loop in `top` runs at the first call after `wait`: the client comes in it, sets a
        // breakpoint behind the call of the frame at the bottom, lets the loop end, and goes.
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let start = |cx: &mut DebugCx<'_, '_>| {
            let d = cx.debugger();
            d.connect();
            d.request_pause();
        };
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                let frames = cx.frames();
                match why {
                    Why::Request if frames[0].function != "top" => {
                        // The client was faster than the program.
                        cx.debugger().disconnect();
                        ask_later(20, start);
                    }
                    Why::Request => {
                        let line = 11 + pauses.get();
                        let bottom = frames.len() - 2;
                        assert_eq!(frames[bottom].place.line, line);
                        assert!(frames[bottom].writable);
                        assert!(bottom >= 1);
                        // `let r = ..`, then `r += 1`.
                        let source = cx.debugger().source(1).expect("the text").to_owned();
                        let text = source.lines().nth(line as usize).expect("a line");
                        let column = text.find("r += 1").expect("in the text") as u32;
                        cx.debugger()
                            .set_breakpoint(1, line, column, None)
                            .expect("a location");
                        assert_eq!(swap_local(cx, bottom, "local", "wait = false; 'v'"), "l");
                    }
                    Why::Breakpoints(_) => {
                        assert_eq!(frames.len(), 2);
                        assert_eq!(swap_local(cx, 0, "local", "'w'"), "v");
                        pauses.set(pauses.get() + 1);
                        cx.debugger().disconnect();
                        if pauses.get() < CALLS {
                            ask_later(20, start);
                        }
                    }
                    _ => panic!("{why:?}"),
                }
                Go::Resume
            },
        );
        ask_later(50, start);
        // T2 code leaves before a call with a spread: that frame is one of the interpreter.
        let text = TEXT.replace("...[n]", "n").replace("...[n, 2]", "n, 2");
        let text = if mode.opt { &text } else { TEXT };
        assert_eq!(run_script(&mut s.iso, text), want, "mode {i}");
        assert_eq!(count.get(), CALLS, "mode {i}");
    }
}

/// The frame of the loop waits 3 calls below the top one when the client comes: after the calls it
/// goes on in the interpreter all the same. (Only T1: a frame of the interpreter that waits for a
/// builtin gets its breakpoints at its next poll.)
#[test]
fn a_session_that_starts_in_a_getter_of_a_megamorphic_site() {
    const CALLS: u32 = 15;
    // `top` waits; each way of a call into it: plain, a method, a getter, a constructor, a builtin
    // that calls back, a spread, the constructors that run with no frame of a default one
    // (`push_construct_at`), and a constructor in Rust that calls back (`default_fields`). In the last 2
    // the text does the next statement with no call of the runtime, and `spend` ends the units after a poll
    // in which another entry makes the call (`profile::CALL_WINDOW`).
    const TEXT: &str = "\
var wait = false, go = false;
function top(x) { while (wait) go = true; return x; }
const o = {
  method(x) { return this.next(x); },
  next(x) { return top(x); },
  get got() { return top(5); },
  set put(v) { top(v); },
};
const G = { get got() { return top(5); } }, gs = []; for (let i = 0; i < 12; i++) { const q = Object.create(G); q['s' + i] = 1; gs.push(q); } class Base { constructor(x) { this.x = top(x); } } const each = Function.prototype.call.bind([].forEach); function spend() { for (let i = 0; i < 200; i++); }
class C extends Base { field = top(1); constructor(x) { super(x); this.y = 1; } } class D extends Base {} class E extends D { f = 1 } class P extends Promise { f = 3 }
const calls = [
  function plain(n) { let local = 'l'; let r = o.method(n); r += 1; return local + r; },
  function getter(n) { let local = 'l'; let r = gs[n < 1 ? n * 100 | 0 : n].got; r += 1; return local + r; },
  function setter(n) { let local = 'l'; let r = 2; o.put = r; r += 1; return local + r; },
  function construct(n) { let local = 'l'; let r = new C(n).x; r += 1; return local + r; },
  function builtin(n) { let local = 'l'; let r = [n].map(o.next)[0]; r += 1; return local + r; },
  function spread(n) { let local = 'l'; let r = o.method(...[n]); r += 1; return local + r; },
  function nested(n) { let local = 'l'; let r = top(top(n) + 1); r += 1; return local + r; },
  function passed(n) { let local = 'l'; let r = new D(n).x; r += 1; return local + r; },
  function fields(n) { let local = 'l'; let r = new E(n).x; r += 1; return local + r; },
  function reflect(n) { let local = 'l'; let r = Reflect.construct(D, [n]).x; r += 1; return local + r; },
  function bound(n) { let local = 'l'; let r = new (D.bind(null, n))().x; r += 1; return local + r; },
  function many(n) { let local = 'l'; let r = new D(...[n, 2]).x; r += 1; return local + r; },
  function host(n) { let local = 'l'; let r = new P((ok) => ok(top(n))).f; r += 1; return local + r; },
  function dropped(n) { let local = 'l'; let r = n; spend(); [n].forEach(o.next); r += 1; return local + r; },
  function uncurried(n) { let local = 'l'; let r = n; spend(); each([n], o.next); r += 1; return local + r; },
];
for (let i = 0; i < 60; i++) calls[1]((i % 12 + 0.5) / 100); for (const f of calls) f(3);
for (const f of calls) { wait = true; print(f.name, f(3)); }
print(calls.map((f) => f(3)).join());
";
    let want: &[&str] = &[
        "plain w4",
        "getter w6",
        "setter w3",
        "construct w4",
        "builtin w4",
        "spread w4",
        "nested w5",
        "passed w4",
        "fields w4",
        "reflect w4",
        "bound w4",
        "many w4",
        "host w4",
        "dropped w4",
        "uncurried w4",
        "l4,l6,l3,l4,l4,l4,l5,l4,l4,l4,l4,l4,l4,l4,l4",
    ];
    let t1 = connect_modes().into_iter().filter(|m| m.forced_t1);
    for (i, mode) in t1.enumerate() {
        // The loop in `top` runs at the first call after `wait`: the client comes in it, sets a
        // breakpoint behind the call of the frame at the bottom, lets the loop end, and goes.
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let start = |cx: &mut DebugCx<'_, '_>| {
            let d = cx.debugger();
            d.connect();
            d.request_pause();
        };
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                let frames = cx.frames();
                match why {
                    Why::Request if frames[0].function != "top" => {
                        // The client was faster than the program.
                        cx.debugger().disconnect();
                        ask_later(20, start);
                    }
                    Why::Request => {
                        let line = 11 + pauses.get();
                        let bottom = frames.len() - 2;
                        assert_eq!(frames[bottom].place.line, line);
                        assert!(frames[bottom].writable);
                        assert!(bottom >= 1);
                        // `let r = ..`, then `r += 1`.
                        let source = cx.debugger().source(1).expect("the text").to_owned();
                        let text = source.lines().nth(line as usize).expect("a line");
                        let column = text.find("r += 1").expect("in the text") as u32;
                        cx.debugger()
                            .set_breakpoint(1, line, column, None)
                            .expect("a location");
                        assert_eq!(swap_local(cx, bottom, "local", "wait = false; 'v'"), "l");
                    }
                    Why::Breakpoints(_) => {
                        assert_eq!(frames.len(), 2);
                        assert_eq!(swap_local(cx, 0, "local", "'w'"), "v");
                        pauses.set(pauses.get() + 1);
                        cx.debugger().disconnect();
                        if pauses.get() < CALLS {
                            ask_later(20, start);
                        }
                    }
                    _ => panic!("{why:?}"),
                }
                Go::Resume
            },
        );
        ask_later(50, start);
        assert_eq!(run_script(&mut s.iso, TEXT), want, "mode {i}");
        assert_eq!(count.get(), CALLS, "mode {i}");
    }
}

/// `visit(stays)`: a client comes at the next poll and sets a breakpoint in each function of the program;
/// if `stays` is false it goes in the same poll.
fn visit<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let stays = cx.to_boolean(args.get(0));
    ask(move |cx| {
        let d = cx.debugger();
        d.connect();
        for line in 0..40 {
            d.set_breakpoint(1, line, 0, None);
        }
        if !stays {
            d.disconnect();
        }
    });
    Ok(Local::undefined())
}

/// A client that comes while Rust code runs JS for a call that it takes apart: the class has fields and a
/// default constructor, so its frame is there already when the constructor in Rust (`Map`, `Promise`) runs
/// the iterator or the executor (`slow::call`, `default_fields`). The frame of the call gets its copy, also
/// when the client is gone before the call goes on, and a throw out of the call still finds its `catch`.
#[test]
fn a_client_that_comes_inside_of_a_construct() {
    on_a_large_stack(clients_inside_of_a_construct);
}

fn clients_inside_of_a_construct() {
    const TEXT: &str = "\
var stays = false, times = 0;
class M extends Map { f = 3; }
class P extends Promise { f = 3; }
class S extends M { g = 4; }
function ring() { if (times-- > 0) { visit(stays); for (let i = 0; i < 20000; i++); } }
function* pairs() { ring(); yield [1, 2]; }
function* fails() { ring(); throw 'thrown'; }
const calls = [
  function map(n) { let r = new M(pairs()); let s = n; s += r.f + r.get(1); return s; },
  function sub(n) { let r = new S(pairs()); let s = n; s += r.f + r.g; return s; },
  function promise(n) { let r = new P((ok) => { ring(); ok(1); }); let s = n; s += r.f; return s; },
  function spread(n) { let r = new M(...[pairs()]); let s = n; s += r.f + r.get(1); return s; },
  function reflect(n) { let r = Reflect.construct(M, [pairs()]); let s = n; s += r.f; return s; },
  function thrown(n) { let s = n; try { s += new M(fails()).f; } catch (e) { s += e; } return s + calls.length; },
  function loop(n) { let s = n; for (let i = 0; i < 3; i++) { s += new M(pairs()).f; if (i === 1) times = 1; } return s; },
];
for (const f of calls) f(3);
for (stays of [false, true]) for (const f of calls) { times = 1; print(f.name, f(3), f(4)); }
";
    let calls = [
        "map 8 9",
        "sub 10 11",
        "promise 6 7",
        "spread 8 9",
        "reflect 6 7",
        "thrown 3thrown7 4thrown7",
        "loop 12 13",
    ];
    let want = [calls, calls].concat();
    for (i, mode) in connect_modes().into_iter().enumerate() {
        assert_eq!(plain_visited(TEXT, mode), want, "mode {i}");
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                assert!(matches!(why, Why::Breakpoints(_)), "{why:?}");
                pauses.set(pauses.get() + 1);
                // The breakpoints are there for a while, so the frame of the call stops too.
                if pauses.get() % 3 == 0 {
                    cx.debugger().disconnect();
                }
                Go::Resume
            },
        );
        s.iso.register_host_function("visit", 1, visit);
        assert_eq!(run_script(&mut s.iso, TEXT), want, "mode {i}");
        assert!(count.get() > 6, "mode {i}: {} pauses", count.get());
    }
}

/// The client comes while a loop runs that went over into T1 code at its header (`ep9_vm` `tier::loop_entry`): the
/// frame goes on in the interpreter, and the session is that of T0. After the client has gone, the next loop goes
/// over again. (The sampled tier with form T: a build with no optimization cannot run the loop under the sibling
/// dispatch.)
///
/// It runs in a process of its own: the count of the frames that went over is of the process, and the other tests
/// here have such loops too.
#[cfg(all(feature = "jit", not(debug_assertions)))]
#[test]
fn a_session_in_a_loop_that_went_over() {
    const ALONE: &str = "EP9_TEST_LOOP_SESSION_ALONE";
    if std::env::var_os(ALONE).is_none() {
        let out = std::process::Command::new(std::env::current_exe().expect("this program"))
            .args([
                "a_session_in_a_loop_that_went_over",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ALONE, "1")
            .output()
            .expect("a child process");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{:?} {text} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    const TEXT: &str = "\
var stop = false;
function spin(limit) {
  let local = 'l', n = 0;
  while (!stop) {
    n = (n + 1) | 0;
  }
  return local + (n > limit);
}
function other(limit) { let n = 0; while (!stop) { n = (n + 1) | 0; } return n > limit; }
print(spin(1));
stop = false;
print(other(2));
";
    fn entered() -> u64 {
        let lines = ep9_tier::detail_lines();
        let line = lines.iter().find(|l| l.starts_with("t1 loops=")).unwrap();
        line.rsplit('=').next().unwrap().parse().unwrap()
    }
    let session = |hot_t1: bool| {
        let mode = Mode {
            dispatch: Dispatch::Sibling,
            hot_t1,
            ..PLAIN
        };
        let log = Rc::new(RefCell::new(Vec::new()));
        let (pauses, before) = (Rc::clone(&log), entered());
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                let mut log = pauses.borrow_mut();
                let to = if log.len() < 3 {
                    "'m'"
                } else {
                    "stop = true; 'w'"
                };
                let old = swap_local(cx, 0, "local", to);
                log.push(format!("{} {old}", text(cx, why)));
                if log.len() < 4 {
                    return Over;
                }
                cx.debugger().disconnect();
                let before = entered();
                ask_later(300, move |cx| {
                    assert_eq!(entered() > before, hot_t1, "the second loop");
                    cx.evaluate("stop = true").expect("runs");
                });
                Resume
            },
        );
        ask_later(100, move |cx| {
            assert_eq!(entered() > before, hot_t1, "the first loop");
            let d = cx.debugger();
            d.connect();
            d.set_breakpoint(1, 4, 0, None).expect("a location");
        });
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(out, ["wtrue", "true"], "T1 {hot_t1}");
        log.take()
    };
    let want = session(false);
    assert!(
        want[0].starts_with("bp[1] spin 5:4 l") && want.len() == 4,
        "{want:?}"
    );
    assert_eq!(session(true), want);
}

/// The same in a hot function whose class is cold, so only the frame of the call runs T1 code. In form N
/// that code calls Rust for the whole construct and goes on after it (`native::rt_construct`), but the frame
/// has its copy by then.
#[test]
fn a_client_that_comes_inside_of_a_cold_construct_in_hot_code() {
    const TEXT: &str = "\
var stays = false, times = 0;
class M extends Map { f = 3; }
function ring() { if (times-- > 0) { visit(stays); for (let i = 0; i < 20000; i++); } }
function* pairs() { ring(); yield [1, 2]; }
function hot(n, make) {
  let s = 0;
  for (let i = 0; i < n; i++) s = (s + i) | 0;
  if (make) s += new M(pairs()).f;
  for (let i = 0; i < 100; i++) s = (s + 1) | 0;
  return s;
}
for (let i = 0; i < 60; i++) hot(20000, false);
for (stays of [false, true]) { times = 1; print(hot(10, true), hot(10, true)); }
";
    for mode in t1_modes() {
        let mode = Mode {
            forced_t1: false,
            hot_t1: true,
            ..mode
        };
        if cfg!(debug_assertions) && mode.dispatch == Dispatch::Sibling {
            continue;
        }
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |_, _| {
                pauses.set(pauses.get() + 1);
                Go::Resume
            },
        );
        s.iso.register_host_function("visit", 1, visit);
        let dispatch = mode.dispatch;
        assert_eq!(run_script(&mut s.iso, TEXT), ["148 148"; 2], "{dispatch:?}");
        assert!(count.get() > 1, "{dispatch:?}: {} pauses", count.get());
    }
}

/// A client that comes while the getter or the setter of a named access runs, in each way that a warm site of
/// T1 code calls one: directly, and from Rust (a bound function, a proxy, a string as the receiver, a getter in
/// Rust that calls back). The frame of the access goes on in the interpreter, with the value in the register of
/// the load: it pauses at its next statement, not only the next call of the function.
#[test]
fn a_client_that_comes_inside_of_an_accessor() {
    on_a_large_stack(clients_inside_of_an_accessor);
}

fn clients_inside_of_an_accessor() {
    const TEXT: &str = "\
var stays = false, times = 0, last = 0;
function ring() { if (times-- > 0) { visit(stays); for (let i = 0; i < 20000; i++); } }
function get() { ring(); return 5; }
function set(v) { ring(); last = v; }
const pair = (get, set) => Object.defineProperty({}, 'x', { get, set });
const own = pair(get, set), bound = pair(get.bind(null), set.bind(null)), proxy = pair(new Proxy(get, {}), new Proxy(set, {}));
const text = 'a', regexp = Object.defineProperty(/a/g, 'global', { get() { ring(); return true; } });
Object.defineProperty(String.prototype, 'x', { get });
const calls = [
  function direct(n) { let r = own.x; let s = n; s += r; return s + own.x; },
  function fromBound(n) { let r = bound.x; let s = n; s += r; return s + bound.x; },
  function fromProxy(n) { let r = proxy.x; let s = n; s += r; return s + proxy.x; },
  function fromText(n) { let r = text.x; let s = n; s += r; return s + text.x; },
  function fromRust(n) { let r = regexp.flags; let s = n; s += r; return s + regexp.flags; },
  function store(n) { let r = own.x = n; let s = r; s += last; return s + (own.x = 2); },
  function storeBound(n) { let r = bound.x = n; let s = r; s += last; return s + (bound.x = 2); },
];
for (let i = 0; i < 4; i++) for (const f of calls) f(3);
for (stays of [false, true]) for (const f of calls) for (const k of [1, 2]) { times = k; print(f.name, f(3), f(4)); }
";
    let calls = [
        "direct 13 14",
        "fromBound 13 14",
        "fromProxy 13 14",
        "fromText 13 14",
        "fromRust 3gg 4gg",
        "store 8 10",
        "storeBound 8 10",
    ];
    let twice = calls.into_iter().flat_map(|c| [c, c]).collect::<Vec<_>>();
    let want = [twice.clone(), twice].concat();
    for (i, mode) in connect_modes().into_iter().enumerate() {
        assert_eq!(plain_visited(TEXT, mode), want, "mode {i}");
        let list = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&list);
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                assert!(matches!(why, Why::Breakpoints(_)), "{why:?}");
                let name = cx.frames()[0].function.clone();
                let n = cx.evaluate_in_frame(0, "n").expect("a value");
                let n = cx.cx().display(n);
                pauses.borrow_mut().push(format!("{name} {n}"));
                cx.debugger().disconnect();
                Go::Resume
            },
        );
        s.iso.register_host_function("visit", 1, visit_sums);
        assert_eq!(run_script(&mut s.iso, TEXT), want, "mode {i}");
        // A frame of the interpreter that waits for Rust code gets its breakpoints at its next poll.
        if mode.forced_t1 {
            let names = calls.map(|c| c.split(' ').next().expect("a name"));
            let at = names.map(|f| [format!("{f} 3"), format!("{f} 3"), format!("{f} 4")]);
            assert_eq!(*list.borrow(), at.concat(), "mode {i}");
        }
    }
}

/// [`visit`] with the breakpoints at the statements `s += ..`.
fn visit_sums<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let stays = cx.to_boolean(args.get(0));
    ask(move |cx| {
        let d = cx.debugger();
        d.connect();
        let source = d.source(1).expect("the text").to_owned();
        for (line, text) in source.lines().enumerate() {
            if let Some(column) = text.find("s += ") {
                d.set_breakpoint(1, line as u32, column as u32, None);
            }
        }
        if !stays {
            d.disconnect();
        }
    });
    Ok(Local::undefined())
}

/// The output of a program that calls `visit`, with no client.
fn plain_visited(source: &str, mode: Mode) -> Vec<String> {
    let mut iso = isolate(mode);
    iso.register_host_function("visit", 1, |_, _, _, _| Ok(Local::undefined()));
    run_script(&mut iso, source)
}

/// A `debugger` statement that the frame of the running loop reaches after the client came.
#[test]
fn a_debugger_statement_after_the_client_came() {
    const TEXT: &str = "\
var n = 0, from = Infinity;
function spin(limit) {
  let i = 0;
  for (; i < limit; i++) {
    if (i > from) { debugger; from = Infinity; }
    n = i;
  }
  return i;
}
spin(3);
print(spin(1e8));
";
    for (i, mode) in connect_modes().into_iter().enumerate() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let pauses = Rc::clone(&log);
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                pauses.borrow_mut().push(text(cx, why));
                assert_eq!(swap_local(cx, 0, "limit", "7"), "100000000");
                Go::Resume
            },
        );
        ask_later(50, |cx| {
            cx.debugger().connect();
            cx.evaluate("from = n + 10").expect("runs");
        });
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(*log.borrow(), ["debugger spin 5:20"], "mode {i}");
        assert_eq!(out.len(), 1);
    }
}

/// `copies()`: how many frames run a debug copy now.
fn copies<'s>(cx: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let n = cx.debugger().map_or(0, |d| d.copies_on_stack());
    let n = i32::try_from(n).expect("a few frames");
    Ok(Local::int32(n))
}

/// A loop whose breakpoint is gone, or whose client, goes on in its own code, with its inline caches.
#[test]
fn a_loop_goes_back_to_its_own_code() {
    const TEXT: &str = "\
let on = true, before = -1;
function spin() {
  let n = 0;
  while (on) {
    n = (n + 1) | 0;
  }
  return copies();
}
print(spin(), before);
";
    for (i, mode) in connect_modes().into_iter().enumerate() {
        for goes in [true, false] {
            let mut s = Session::attached(
                mode,
                |_, _| {},
                move |cx, why| {
                    assert_eq!(text(cx, why), "bp[1] spin 5:4");
                    let d = cx.debugger();
                    assert!(d.remove_breakpoint(1));
                    if goes {
                        d.disconnect();
                    }
                    ask(|cx| {
                        cx.evaluate("before = copies(); on = false").expect("runs");
                    });
                    Go::Resume
                },
            );
            s.iso.register_host_function("copies", 0, copies);
            ask_later(30, |cx| {
                let d = cx.debugger();
                d.connect();
                d.set_breakpoint(1, 4, 0, None).expect("a location");
            });
            assert_eq!(run_script(&mut s.iso, TEXT), ["0 1"], "mode {i}");
        }
    }
}

/// `ring()`: the client asks for something now.
fn ring<'s>(_: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    ask(|cx| {
        cx.evaluate("served = n").expect("runs");
        cx.debugger().connect();
        cx.debugger().request_pause();
    });
    Ok(Local::undefined())
}

/// The client gets its answer and its pause while the program spends its time in builtins, or in
/// functions with no loop and no call that a builtin calls. `n` counts the calls or the rounds.
#[test]
fn a_request_while_the_time_goes_to_builtins() {
    // Each one takes more than 3 times the budget between 2 polls.
    const CALLBACKS: [&str; 12] = [
        "big.forEach((x) => { n++; });",
        "big.map((x) => n++);",
        "big.slice().sort((a, b) => { n++; return a - b; });",
        "new Map(big.map((x, i) => [i, x])).forEach((x) => { n++; });",
        "Array.from({ length: 30000 }, () => n++);",
        "'a'.repeat(30000).replace(/a/g, () => { n++; return ''; });",
        "JSON.parse(JSON.stringify(big), (k, v) => { n++; return v; });",
        "JSON.stringify(big, (k, v) => { n++; return v; });",
        "Array.from((function* () { for (;;) { if (n++ > 30000) return; yield n; } })());",
        "Array.from({ length: 30000, get [0]() { return n++; } }, (x) => { n++; });",
        "big.forEach(function (x) { n++; }.bind(null));",
        "Promise.all(big).then(() => {}); for (let i = 0; i < 5; i++) big.reduce((s, x) => { n++; return s; }, 0);",
    ];
    const ROUNDS: [&str; 6] = [
        "holes.indexOf(1)",
        "JSON.parse(text)",
        "big.slice().sort()",
        "holes.join()",
        "Object.keys(big)",
        "/^(a+)+$/.test(tries)",
    ];
    let callbacks = CALLBACKS.iter().map(|body| (body.to_string(), 25_000));
    let rounds = ROUNDS.iter().map(|call| {
        // A round is many units of the budget and one of the loop; the match takes none for its 2^16 tries.
        let body = format!("while (n < 400 && paused < 0) {{ n++; {call}; }}");
        (body, 40)
    });
    for (body, most) in callbacks.chain(rounds) {
        let source = format!(
            "let n = 0, served = -1, paused = -1;
const big = new Array(30000).fill(1), holes = []; holes.length = 5000; const text = '[' + big.slice(0, 5000) + ']';
const tries = 'a'.repeat(16) + 'b';
ring();
(function () {{ {body} }})();
print(served, paused);
"
        );
        // (a collection at each of the 30,000 allocations would take minutes)
        let modes = long_modes().into_iter().filter(|m| m.gc_stress == 0);
        for (i, mode) in modes.enumerate() {
            let mut s = Session::attached(
                mode,
                |_, _| {},
                |cx, why| {
                    assert_eq!(*why, Why::Request);
                    cx.evaluate("paused = n").expect("runs");
                    cx.debugger().disconnect();
                    Go::Resume
                },
            );
            s.iso.register_host_function("ring", 0, ring);
            let out = run_script(&mut s.iso, &source);
            let numbers: Vec<i64> = out[0]
                .split(' ')
                .map(|n| n.parse().expect("a number"))
                .collect();
            let [served, paused] = numbers[..] else {
                panic!("{out:?}")
            };
            assert!((0..most).contains(&served), "mode {i}: {body}: {out:?}");
            assert!(
                (served..=served + most / 10).contains(&paused),
                "mode {i}: {body}: {out:?}"
            );
        }
    }
}

/// A request that comes in a pause, while code of the client runs whose polls serve nobody: the program
/// serves it at its first poll, not at the end of a budget of slow matches.
#[test]
fn a_request_that_comes_in_a_pause() {
    const TEXT: &str = "\
const tries = 'a'.repeat(16) + 'b';
let n = 0, served = -1;
debugger;
while (n < 300 && served < 0) { n++; /^(a+)+$/.test(tries); }
print(served);
";
    for (i, mode) in long_modes().into_iter().enumerate() {
        if mode.gc_stress > 0 {
            continue;
        }
        let mut s = Session::new(
            mode,
            |_, _| {},
            |cx, why| {
                assert_eq!(*why, Why::DebuggerStatement);
                ask(|cx| {
                    cx.evaluate("served = n").expect("runs");
                });
                cx.evaluate("for (let i = 0; i < 30000; i++);")
                    .expect("runs");
                Go::Resume
            },
        );
        let out = run_script(&mut s.iso, TEXT);
        let served: i64 = out[0].parse().expect("a number");
        assert!((0..4).contains(&served), "mode {i}: {out:?}");
    }
}

/// The condition of a breakpoint uses up the poll of each call, and the client asks while it runs: the
/// program serves it a few calls later, not at the end of the recursion or of the loop.
#[test]
fn a_request_that_comes_in_a_condition() {
    on_a_large_stack(requests_in_a_condition);
}

fn requests_in_a_condition() {
    // The breakpoint is in line 2, at its first location.
    const PROGRAMS: [&str; 5] = [
        "function walk(k) {
  return k === 0 ? n : (n++, walk(k - 1));
}
walk(200);",
        "function walk(k) {
  try { return (n++, walk(k - 1)); } catch (e) { return 0; }
}
walk(200);",
        "function walk(k) { n++; if (k > 0)
  walk(k - 1);
}
walk(200);",
        "new Array(3000).fill(1).forEach((x) => {
  n++;
});",
        "for (let i = 0; i < 3000; i++) {
  n++;
}",
    ];
    for body in PROGRAMS {
        let source =
            format!("var n = 0, served = -1, paused = -1; {body}\nprint(served, paused);\n");
        // (a collection at each allocation of 3,000 conditions would take minutes)
        let modes = long_modes().into_iter().filter(|m| m.gc_stress == 0);
        for (i, mode) in modes.enumerate() {
            let mut s = Session::new(
                mode,
                |d, id| {
                    d.set_breakpoint(id, 1, 0, Some("n === 100 && ring()"))
                        .expect("a location");
                },
                |cx, why| {
                    assert_eq!(*why, Why::Request);
                    cx.evaluate("paused = n").expect("runs");
                    cx.debugger().disconnect();
                    Go::Resume
                },
            );
            s.iso.register_host_function("ring", 0, ring);
            let out = run_script(&mut s.iso, &source);
            let numbers: Vec<i64> = out[0]
                .split(' ')
                .map(|n| n.parse().expect("a number"))
                .collect();
            let [served, paused] = numbers[..] else {
                panic!("{out:?}")
            };
            assert!((100..104).contains(&served), "mode {i}: {body}: {out:?}");
            assert!((100..108).contains(&paused), "mode {i}: {body}: {out:?}");
        }
    }
}

// ---- random sessions -----------------------------------------------------------------------------

/// xorshift64*: the same numbers on every system.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % n
    }
}

/// Programs with every way in and out of a frame.
const PROGRAMS: [&str; 4] = [
    "\
function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
const memo = new Map();
function mem(n) {
  if (memo.has(n)) return memo.get(n);
  const v = n < 2 ? n : mem(n - 1) + mem(n - 2);
  memo.set(n, v);
  return v;
}
print(fib(6), mem(12));
label: for (let i = 0; i < 3; i++) {
  for (const k in { a: 1, b: 2 }) {
    if (i === 1) continue label;
    print(i, k);
  }
}
switch (fib(3)) { case 1: print('one'); case 2: print('two'); case 3: print('three'); break; default: print('d'); }
",
    "\
class A {
  static count = 0;
  #x;
  constructor(x) { this.#x = x; A.count++; }
  get x() { return this.#x; }
  set x(v) { this.#x = v; }
  add(o) { return new A(this.x + o.x); }
  static make(...xs) { return xs.map((x) => new A(x)); }
  *[Symbol.iterator]() { yield this.x; yield* [this.x + 1, this.x + 2]; }
}
class B extends A {
  constructor(x, y) { super(x); this.y = y; }
  add(o) { const s = super.add(o); return new B(s.x, this.y); }
}
const [a, b] = A.make(1, 2);
print(a.add(b).x, [...a].join(), new B(3, 4).add(b).x, A.count);
b.x = 9;
const { x, ...rest } = { x: b.x, r: 1, s: 2 };
print(x, Object.keys(rest).join());
print([5, 3, 9].sort((p, q) => p - q).join(), Reflect.construct(B, [1, 2]).y);
",
    "\
async function step(n) {
  try {
    await null;
    if (n % 2) throw new Error('odd ' + n);
    return n;
  } finally {
    print('finally', n);
  }
}
async function* numbers(n) { for (let i = 0; i < n; i++) yield i; }
async function main() {
  let s = 0;
  for await (const n of numbers(4)) {
    try { s += await step(n); } catch (e) { print(e.message); }
  }
  const all = await Promise.allSettled([step(2), step(3)]);
  print(s, all.map((r) => r.status).join());
}
main().then(() => print('done'));
print('first');
",
    "\
function thrower(d) { if (d === 0) throw new TypeError('deep'); try { thrower(d - 1); } finally { print('f' + d); } }
try { thrower(3); } catch (e) { print(e.name); }
const o = { get g() { return this.h; }, h: 4, toString() { return 'str' + this.g; } };
print(`${o}`, o + 1);
print(eval('var z = 2; ((k) => { return k * z; })(4)'), new Function('p', 'return p + 1')(1));
const tag = (s, ...v) => s.raw.join('|') + v.join();
for (let i = 0; i < 2; i++) print(tag`a${i}b${i + 1}c`);
const p = new Proxy({}, { get(t, k) { return typeof k === 'string' ? k.length : undefined; } });
print(p.abc + p.de);
print(JSON.stringify({ a: [1, { toJSON() { return 'j'; } }] }), JSON.parse('[1,2]', (k, v) => (v === 1 ? 7 : v)).join());
(function r(n) { if (n) { with ({ n: n - 1 }) { r(n); } } })(3);
let u; print(u?.x ?? 'none', (() => { try { return 'try'; } finally { print('fin'); } })());
",
];

/// Random steps, breakpoints, evaluations and writes back do not change what a program does.
#[test]
fn random_sessions_give_the_output_of_a_plain_run() {
    let count: u64 = std::env::var("EP9_DEBUG_SESSIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(if cfg!(debug_assertions) { 200 } else { 2000 });
    let want: Vec<Vec<String>> = PROGRAMS.iter().map(|p| plain(p, PLAIN)).collect();
    let modes = long_modes();
    let total = Rc::new(Cell::new(0u64));
    for seed in 0..count {
        let program = seed as usize % PROGRAMS.len();
        let mut mode = modes[(seed / 4) as usize % modes.len()];
        if mode.gc_stress > 0 {
            mode.gc_stress = 37;
        }
        let mut random = Random(seed * 2 + 0x9e37_79b9_7f4a_7c15);
        let mut places = Random(seed * 2 + 1);
        let pauses = Rc::clone(&total);
        let mut s = Session::new(
            mode,
            move |d, id| {
                for _ in 0..places.below(4) {
                    let line = u32::try_from(places.below(20)).expect("small");
                    let column = u32::try_from(places.below(60)).expect("small");
                    d.set_breakpoint(id, line, column, None);
                }
            },
            move |cx, _| {
                pauses.set(pauses.get() + 1);
                let frames = cx.frames().len() as u64;
                assert!(frames > 0);
                if random.below(8) == 0 {
                    let frame = random.below(frames) as usize;
                    for i in 0..cx.scopes(frame).len() {
                        cx.for_each_binding(frame, i, |_, _, _| {});
                    }
                    cx.this(frame);
                    let v = cx.evaluate_in_frame(frame, "[1, 2].map((v) => v * 2).length");
                    assert_eq!(v.expect("a value").as_int32(), Some(2));
                }
                if random.below(16) == 0 {
                    let script = 1 + random.below(u64::from(cx.debugger().script_count()));
                    let script = u32::try_from(script).expect("small");
                    let line = u32::try_from(random.below(20)).expect("small");
                    let d = cx.debugger();
                    match d.set_breakpoint(script, line, 0, None) {
                        Some((id, _)) if random.below(2) == 0 => {
                            assert!(d.remove_breakpoint(id));
                        }
                        _ => {}
                    }
                }
                match random.below(10) {
                    0 => Go::Resume,
                    1..=4 => Go::Into,
                    5..=8 => Go::Over,
                    _ => Go::Out,
                }
            },
        );
        s.serve(move |cx| {
            if seed % 3 != 0 {
                cx.debugger().break_on_start();
            }
            if seed % 5 == 0 {
                cx.debugger().pause_on_throw(PauseOnThrow::All);
            }
        });
        let out = run_script(&mut s.iso, PROGRAMS[program]);
        assert_eq!(out, want[program], "seed {seed}, program {program}");
    }
    assert!(total.get() > 5 * count, "only {} pauses", total.get());
}

/// More traps than any native stack could hold as nested calls: the trap ends in a tail call.
#[test]
fn a_million_traps_on_one_native_frame() {
    let mut iso = isolate(PLAIN);
    iso.debug_stress();
    let out = run_script(
        &mut iso,
        "let t = 0; for (let i = 0; i < 100000; i++) { t = (t + i) & 0xffff; } print(t);",
    );
    assert_eq!(
        out,
        plain(
            "let t = 0; for (let i = 0; i < 100000; i++) { t = (t + i) & 0xffff; } print(t);",
            PLAIN,
        )
    );
}

/// The client comes while a frame of T2 code waits for a call, once with the code still in the slot, and once
/// after other calls made the function lose it. The frame goes on in the interpreter after the call: with the new
/// value of its local, and with the breakpoint.
#[test]
fn a_session_that_starts_above_a_frame_of_t2_code() {
    const TEXT: &str = "\
var wait = false, go = false;
function top() { while (wait) go = true; }
function change(d) { if (d === 0) return; const v = ['a', 1.5, 2n, {}, null, true]; for (let i = 0; i < 90; i++) f(1, 0, v[i % 6], v[i % 6]); wait = true; }
function f(n, d, a, b) {
  let local = n * 2 + 1; let p = a + b;
  change(d);
  top();
  local = local + n;
  return local + ':' + p;
}
for (let i = 0; i < 9; i++) f(i, 0, i, 1);
wait = true; print(f(5, 0, 3, 4));
wait = false; print(f(5, 1, 3, 4));
";
    for mode in t1_modes() {
        let mode = Mode { opt: true, ..mode };
        let count = Rc::new(Cell::new(0));
        let pauses = Rc::clone(&count);
        let start = |cx: &mut DebugCx<'_, '_>| {
            cx.debugger().connect();
            cx.debugger().request_pause();
        };
        let mut s = Session::attached(
            mode,
            |_, _| {},
            move |cx, why| {
                let frames = cx.frames();
                match why {
                    // The client was faster than the program: a call of `top` in the first calls of `f`, which
                    // does not wait, is no place either.
                    Why::Request
                        if frames[0].function != "top"
                            || cx.evaluate("wait").expect("runs").as_bool() != Some(true) =>
                    {
                        cx.debugger().disconnect();
                        ask_later(5, start);
                    }
                    Why::Request => {
                        assert_eq!(frames[1].function, "f");
                        assert!(frames[1].writable);
                        assert_eq!(swap_local(cx, 1, "local", "wait = false; 1000"), "11");
                        let d = cx.debugger();
                        d.set_breakpoint(1, 7, 2, None).expect("a location");
                    }
                    Why::Breakpoints(_) => {
                        assert_eq!(
                            (frames[0].function.as_str(), frames[0].place.line),
                            ("f", 7)
                        );
                        pauses.set(pauses.get() + 1);
                        cx.debugger().disconnect();
                        if pauses.get() < 2 {
                            ask_later(5, start);
                        }
                    }
                    _ => panic!("{why:?}"),
                }
                Go::Resume
            },
        );
        ask_later(5, start);
        let out = run_script(&mut s.iso, TEXT);
        assert_eq!(out, ["1005:7", "1005:7"], "{:?}", mode.dispatch);
        assert_eq!(count.get(), 2, "{:?}", mode.dispatch);
    }
}

/// Code of T2 keeps the element store of an Array of doubles over the polls of a loop. `shift` moves the start of a
/// store, and the heap can give the places before it to other cells. So a frame leaves its code after each poll that
/// served a client, also if the client is gone when the poll ends: the loop here sees the elements after the shifts.
/// The tier is the sampled one: the forced one compiles before the site has a record of the kind, and keeps no store.
///
/// T0 runs the first passes, so a dispatch with no tail calls (a build whose handlers are not optimized, as the one
/// of the feature matrix) has no native stack for them and is left out. The other debug builds and the release build
/// have them.
#[test]
fn a_client_that_shifts_the_array_of_a_loop_in_t2_code() {
    const TEXT: &str = "\
function wait(a, n) { let s = 0; for (let i = 0; i < n; i++) { const v = a[i & 7]; if (v > 100) return true; s = s + v; } return s < 0; }
const a = [0.5, 1.5]; for (let i = 2; i < 1000; i++) a.push(i + 0.5);
for (let i = 0; i < 20; i++) wait(a, 30000);
";
    for mode in t1_modes() {
        let mode = Mode {
            forced_t1: false,
            hot_t1: true,
            opt: true,
            ..mode
        };
        let t0 = Mode {
            dispatch: mode.dispatch,
            ..PLAIN
        };
        if cfg!(debug_assertions) && !plain(TEXT, t0).is_empty() {
            continue;
        }
        let mut s = Session::attached(mode, |_, _| {}, |_, _| Go::Resume);
        let out = run_script(&mut s.iso, TEXT);
        assert!(out.is_empty(), "{:?} {out:?}", mode.dispatch);
        ask_later(20, |cx: &mut DebugCx<'_, '_>| {
            cx.debugger().connect();
            cx.evaluate("for (let i = 0; i < 500; i++) a.shift();")
                .expect("runs");
            cx.debugger().disconnect();
        });
        // The elements 0 to 7 are 0.5 to 7.5 before, and 500.5 to 507.5 after.
        let out = run_script(&mut s.iso, "print(wait(a, 1000000000));");
        assert_eq!(out, ["true"], "{:?}", mode.dispatch);
    }
}
