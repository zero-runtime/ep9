//! The tier hook of the isolate tests. At the first offer of function 1 of a unit (the first
//! function that the script declares) after a [`plan`], it publishes a [`word_stub`] that
//! returns the planned int32 through `ep9_tier::publish`, with the planned profiler step, and
//! keeps what it saw ([`seen`]).
//!
//! The stub returns the planned value where the bytecode of the function returns another, so
//! a call's result tells which tier ran it. Both are int32 Values, so the VM state stays sound.

use std::cell::RefCell;
use std::io;
use std::ops::Range;

use ep9_masm::finalize_jit;
use ep9_platform::perf::PerfMap;
use ep9_tier::{Counts, Held};
use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState, TierWord};
use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Value};

use super::{Env, word_stub};

/// The profiler step of a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profiler {
    /// Records the call only.
    Good,
    /// Also writes the perf map line through a writer whose writes all fail (a full disk).
    FullDisk,
}

/// What the hook does at the next offer of function 1.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// The int32 that the stub returns.
    pub value: i32,
    pub profiler: Profiler,
}

/// What the hook saw at one publish.
#[derive(Debug)]
pub struct Seen {
    pub reason: HotReason,
    pub word_before: TierWord,
    pub word_after: TierWord,
    /// Each call of the profiler closure: the code range, the name, and the state in the word
    /// at the call.
    pub profiler_calls: Vec<(Range<usize>, String, TierState)>,
    /// The published range, or the error.
    pub result: Result<Range<usize>, String>,
    /// The profiler records not written, and the first error of the writer.
    pub not_written: u32,
    pub error: Option<io::ErrorKind>,
    /// The state after the publish.
    pub chunk: Range<usize>,
    pub counts: Counts,
    pub registrations: usize,
}

thread_local! {
    static PLAN: RefCell<Option<Plan>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// The hook table.
pub static HOOKS: TierHooks = TierHooks {
    on_hot,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// Sets the plan of the next publish on this thread.
pub fn plan(p: Plan) {
    PLAN.with(|x| *x.borrow_mut() = Some(p));
}

/// What the hook saw on this thread, from the first publish on (then cleared).
pub fn seen() -> Vec<Seen> {
    SEEN.with(RefCell::take)
}

/// A writer whose writes all fail.
struct FullDisk;

impl io::Write for FullDisk {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "the disk is full",
        ))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason) {
    if f.function_id() != 1 {
        return;
    }
    let Some(plan) = PLAN.with(|p| p.borrow_mut().take()) else {
        return;
    };
    let mut held = Held::take(cx).expect("the tier state");
    let word_before = f.tier();
    let stub = word_stub(Value::int32(plan.value).to_bits());
    let unwound = {
        let r = held
            .space()
            .reserve(stub.desc.text.len(), stub.unwind.clone())
            .expect("reserve");
        let env = Env {
            at: r.addr() as u64,
            stub: 0,
        };
        let code = finalize_jit(&stub.desc, &env).expect("finalize_jit");
        r.write(&code.text)
            .expect("write and close")
            .register_unwind()
            .expect("register the unwind info")
    };
    let mut calls = Vec::new();
    let mut map = PerfMap::new(FullDisk);
    let (mut not_written, mut error) = (0, None);
    // SAFETY: the stub has the NativeEntry ABI: a leaf with no frame that ignores its 2
    // arguments and returns the bits of an int32 Value (the RuntimeTable rules: valid Value
    // bits, never 0); the module doc says why it returns another value than the bytecode. Its
    // space is in the isolate's tier state, which goes back into the slot below and drops
    // with the isolate.
    let r = unsafe {
        ep9_tier::publish(unwound, cx, f, "ep9 t1 test", |code, name| {
            calls.push((code.clone(), name.to_owned(), f.tier().state()));
            if plan.profiler == Profiler::FullDisk {
                if error.is_some() {
                    not_written += 1;
                } else if let Err(e) = map.code(code.start, code.len(), name) {
                    error = Some(e.kind());
                    not_written += 1;
                }
            }
        })
    };
    held.count(&r);
    let seen = Seen {
        reason,
        word_before,
        word_after: f.tier(),
        profiler_calls: calls,
        result: r.map(|p| p.range()).map_err(|e| format!("{e:?}")),
        not_written,
        error,
        chunk: held.code_space().chunk_range(),
        counts: held.counts(),
        registrations: held.code_space().registrations(),
    };
    held.put_back(cx);
    SEEN.with(|s| s.borrow_mut().push(seen));
}

/// An isolate with the jit preset and [`HOOKS`] under `TierStart::FirstEntry`: each function
/// gets its vector at its first call, so the hook sees function 1 at its first call.
pub fn isolate() -> Isolate {
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate")
}

/// Runs `src` as a script and gives its completion value as an int32.
pub fn run(iso: &mut Isolate, src: &str) -> Option<i32> {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
        .expect("the script runs")
}

/// The script of the tests: `f` returns 1 on T0; its first call is the offer.
pub const F: &str = "function f() { return 1; }\nf();";
