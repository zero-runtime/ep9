//! The tier hook of the isolate tests. At the first offer of function 1 of a unit (the first
//! function that the script declares) after a [`plan`], it publishes a [`word_stub`] that
//! returns the planned int32 through `ep9_tier::publish`, with the planned profiler step, and
//! keeps what it saw ([`seen`]). After [`panic_at_next_offer`] it panics at the next offer of
//! any function, before `Held::take`. After [`publish_before`] it publishes another stub first, so
//! the publish of the plan is refused.
//!
//! The stub returns the planned value where the bytecode of the function returns another, so
//! a call's result tells which tier ran it. Both are int32 Values, so the VM state stays sound.

use std::cell::{Cell, RefCell};
use std::io;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ep9_masm::finalize_jit;
use ep9_platform::perf::PerfMap;
use ep9_tier::{Counts, Held, Unwound};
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
    /// Records the call, then panics with [`PROFILER_PANIC`]. The hook catches the panic
    /// around `publish` (no unwind through VM frames), counts nothing, and puts the state back.
    Panics,
}

/// The panic of [`Profiler::Panics`], and the result text of its publish in [`Seen`].
pub const PROFILER_PANIC: &str = "the planned panic of the profiler step";

/// The panic of the hook after [`panic_at_next_offer`].
pub const HOOK_PANIC: &str = "the planned panic of the hook, before Held::take";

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
    /// The published range, or the error (`{:?}` of the `PublishError`; [`PROFILER_PANIC`]
    /// for a caught panic of the profiler step).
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
    static PANIC_AT_OFFER: Cell<bool> = const { Cell::new(false) };
    static BEFORE: Cell<Option<i32>> = const { Cell::new(None) };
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

/// Makes the hook panic with [`HOOK_PANIC`] at the next offer on this thread, before
/// `Held::take`: the VM's sample call holds the isolate's state then (not the hook).
pub fn panic_at_next_offer() {
    PANIC_AT_OFFER.with(|p| p.set(true));
}

/// Makes the hook publish a stub that returns `value` before the publish of the next plan.
#[allow(dead_code)] // tests/isolate.rs
pub fn publish_before(value: i32) {
    BEFORE.with(|b| b.set(Some(value)));
}

/// The closed text of a stub that returns `value`, in the space of `held`.
fn stub_code(held: &mut Held, value: i32) -> Unwound<'_> {
    let stub = word_stub(Value::int32(value).to_bits());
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
    if PANIC_AT_OFFER.with(|p| p.replace(false)) {
        std::panic::panic_any(HOOK_PANIC);
    }
    if f.function_id() != 1 {
        return;
    }
    let Some(plan) = PLAN.with(|p| p.borrow_mut().take()) else {
        return;
    };
    let mut held = Held::take(cx).expect("the tier state");
    if let Some(value) = BEFORE.with(Cell::take) {
        let unwound = stub_code(&mut held, value);
        // SAFETY: as the publish below.
        let r = unsafe { ep9_tier::publish(unwound, cx, f, "ep9 t1 test, before", |_, _| {}) };
        r.expect("the first publish");
    }
    let word_before = f.tier();
    let unwound = stub_code(&mut held, plan.value);
    let mut calls = Vec::new();
    let mut map = PerfMap::new(FullDisk);
    let (mut not_written, mut error) = (0, None);
    // The panic of `Profiler::Panics` stops at this catch: it unwinds through `publish` and
    // the sink only, not through VM frames.
    let r = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the stub has the NativeEntry ABI: a leaf with no frame that ignores its 2
        // arguments and returns the bits of an int32 Value (the RuntimeTable rules: valid
        // Value bits, never 0); the module doc says why it returns another value than the
        // bytecode. Its space is in the isolate's tier state, which goes back into the slot
        // below and drops with the isolate.
        unsafe {
            ep9_tier::publish(unwound, cx, f, "ep9 t1 test", |code, name| {
                calls.push((code.clone(), name.to_owned(), f.tier().state()));
                match plan.profiler {
                    Profiler::Good => {}
                    Profiler::FullDisk => {
                        if error.is_some() {
                            not_written += 1;
                        } else if let Err(e) = map.code(code.start, code.len(), name) {
                            error = Some(e.kind());
                            not_written += 1;
                        }
                    }
                    Profiler::Panics => std::panic::panic_any(PROFILER_PANIC),
                }
            })
        }
    }));
    let result = match r {
        Ok(r) => {
            held.count(&r);
            r.map(|p| p.range()).map_err(|e| format!("{e:?}"))
        }
        Err(payload) => {
            assert_eq!(
                payload.downcast_ref::<&str>(),
                Some(&PROFILER_PANIC),
                "only the planned panic"
            );
            Err(PROFILER_PANIC.to_owned())
        }
    };
    let seen = Seen {
        reason,
        word_before,
        word_after: f.tier(),
        profiler_calls: calls,
        result,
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
