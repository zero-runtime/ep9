//! The kept parse state of the newest lazy eval text (A2 PREPARSE part 1): the first call of a
//! lazy function compiles the whole text (H04-Q2), and with the state it runs the code generation
//! only, not the pre-scan, the parse, the checks and the scope pass again.
//!
//! ```text
//! caller thread (the VM)                        front-end worker of that thread (worker.rs)
//! lazy entry (eval.rs compile_lazy_at)
//!   run_lazy --------------- post(job) -------> parse, checks, semantic, scope pass (drop semantic)
//!                                               the lazy unit U
//!   parked += 1 <-------- U, `parked` --------- Desk::park: publishes key in mailbox slot; frame
//!                                               waits up to KEEP_IDLE_TIMEOUT (2 s) with arena+scope
//! eager entry, the same input
//!   resume ----------------- a request -------> the eager unit E from the same state
//!   E <------------------------ E ------------- the frame returned: the state is dropped
//! any other job of the worker, release_kept, 2 s idle timeout, thread end -> the frame returns: state dropped
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | K1 | Kept only: eval code (not `Function()`) whose unit has stubs, in a job on the worker, with an arena of at most [`KEEP_MAX_ARENA`] | `Function()` is lazy in the mode Force only; the cap of 01-front-end §8 (L1) |
//! | K2 | One state per caller thread: the newest lazy text | The bound of the memory |
//! | K3 | The state is on the stack of the parked job. That frame owns the text too (`Arc<Key>`), and drops it last: no state outlives its text. It holds no JS value, realm or unit, so a collection or a realm switch does not touch it | No `unsafe`; nothing of oxc leaves the worker thread |
//! | K4 | `resume` answers only for equal text bytes, [`EvalContext`] and [`CompileOptions`], whoever asks (another realm or isolate of the thread too) | A compile is a function of its input (`ep9_vm` compiler.rs) |
//! | K5 | E comes from the parsed program and scope analysis of U (`oxc_semantic` is dropped before codegen and park) | The same bytes as a new compile (the corpus check in `bytecodegen/lazy_unit.rs`) |
//! | K6 | A panic of the job goes to the caller that waits; a job that is gone gives `None`, and the caller compiles again | As `worker::run` |
//! | K7 | The host calls [`release_kept`] after GC, on isolate drop, and on `ep9_rt` blocking POLL; an idle worker also drops after [`KEEP_IDLE_TIMEOUT`] (2 s, K8) | Bounds idle memory on every host even without GC, an event loop, or another compile |

use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use ep9_bytecode::{EvalContext, SourceText, VerifiedUnit};

use crate::bytecodegen::{CodegenError, CompileOptions};
use crate::l1::Stack;
use crate::worker::{self, Job, Mailbox, SpawnError};

/// K1: the largest arena that a kept state may hold, in bytes (`Allocator::capacity`), the start
/// value of 01-front-end §8. The arena has 48 B per source byte, so a text of at most 1.4 MB.
pub(crate) const KEEP_MAX_ARENA: usize = 64 << 20;

/// A unit, and whether its functions other than 0 are stubs; or the error of the text.
pub(crate) type Compiled = Result<(VerifiedUnit, bool), CodegenError>;

/// What a lazy eval job answers.
pub(crate) struct Answer {
    compiled: Compiled,
    /// The job waits with its state: the caller keeps the key.
    parked: bool,
}

/// Where the answer of a job, or of a parked job that goes on, goes (a panic as its payload).
pub(crate) type Reply = mpsc::SyncSender<thread::Result<Answer>>;

/// The input of a kept state. The job and the caller share it.
#[derive(Debug)]
pub(crate) struct Key {
    text: SourceText,
    ctx: EvalContext,
    options: CompileOptions,
}

impl Key {
    pub(crate) fn new(
        text: impl Into<SourceText>,
        ctx: EvalContext,
        options: CompileOptions,
    ) -> Arc<Self> {
        let text = text.into();
        Arc::new(Self { text, ctx, options })
    }

    pub(crate) fn text(&self) -> &SourceText {
        &self.text
    }

    /// K4. The text last: it is the long compare.
    fn is(&self, text: &str, ctx: &EvalContext, options: CompileOptions) -> bool {
        self.options == options && self.ctx == *ctx && *self.text == *text
    }
}

/// The kept states of the calling thread since it started ([`keep_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepCounts {
    /// Lazy eval texts whose parse state was kept.
    pub parked: u64,
    /// Eager compiles that used the kept state.
    pub resumed: u64,
    /// Kept states that another front-end job, [`release_kept`], or the idle timeout ended.
    pub dropped: u64,
}

thread_local! {
    static COUNTS: Cell<KeepCounts> = const { Cell::new(KeepCounts { parked: 0, resumed: 0, dropped: 0 }) };
}

fn count(f: impl FnOnce(&mut KeepCounts)) {
    COUNTS.with(|c| {
        let mut counts = c.get();
        f(&mut counts);
        c.set(counts);
    });
}

/// The counts of the kept parse states of this thread, for tests and reports (teardown-safe).
#[must_use]
pub fn keep_counts() -> KeepCounts {
    let mut counts = COUNTS.try_with(Cell::get).unwrap_or_default();
    counts.dropped = worker::dropped_count();
    counts
}

/// Drops the parse state that this thread keeps for the first call of its newest lazy eval text
/// ([`compile_eval_lazy`](crate::compile_eval_lazy)), if it keeps one. A later first call
/// compiles the text again, with the same result.
///
/// The host calls it when memory matters more than that compile (`LazyEvalHooks::release` after GC
/// and isolate drop, and `ep9_rt` before a blocking POLL wait). No lock, allocation, free or wait.
pub fn release_kept() {
    let _ = worker::release_kept();
}

/// The side of a lazy eval job on the worker: it answers the caller that waits.
pub(crate) struct Desk<'m> {
    mailbox: &'m Mailbox,
    key: Arc<Key>,
    reply: Cell<Option<Reply>>,
    /// [`KEEP_MAX_ARENA`], or the value of a test.
    max_arena: usize,
    /// [`KEEP_IDLE_TIMEOUT`], or the value of a test.
    idle_timeout: Duration,
}

impl Desk<'_> {
    /// K1: a state with an arena of `bytes` may be kept.
    pub(crate) fn keeps(&self, bytes: usize) -> bool {
        bytes <= self.max_arena
    }

    /// False when nobody waits: the caller unwound (never expected).
    fn answer(&self, answer: thread::Result<Answer>) -> bool {
        self.reply.take().is_some_and(|r| r.send(answer).is_ok())
    }

    /// Answers with the lazy unit `unit`, then waits in this frame up to `idle_timeout`. True:
    /// the eager unit of the same state is asked for, and the job answers once more. False: return.
    /// H23:44 cites the line of `run_lazy`'s `catch_unwind`.
    pub(crate) fn park(&self, unit: VerifiedUnit) -> bool {
        let state = self.mailbox.begin_kept(Arc::clone(&self.key));
        let compiled = Ok((unit, true));
        let parked = self.answer(Ok(Answer {
            compiled,
            parked: true,
        }));
        if !parked {
            self.mailbox.cancel_unreported_kept(state);
            return false;
        }
        let resume = self.mailbox.wait_kept(state, self.idle_timeout);
        let go_on = resume.is_some();
        self.reply.set(resume);
        go_on
    }
}

/// Runs the lazy eval job `job` of `key` on this thread's worker. The job returns its result, or
/// parks ([`Desk::park`]) and returns the second result (`None` if none was asked for). Not on a
/// worker thread.
///
/// # Errors
///
/// Returns [`SpawnError`] if the worker thread cannot be created.
pub(crate) fn run_lazy(
    stack_bytes: usize,
    key: Arc<Key>,
    job: impl FnOnce(&Desk<'_>) -> Result<Option<(VerifiedUnit, bool)>, CodegenError> + Send + 'static,
) -> Result<Compiled, SpawnError> {
    let (reply, answer) = mpsc::sync_channel(1);
    let (max_arena, idle_timeout) = keep_limits();
    let posted: Job = Box::new(move |mailbox| {
        let desk = Desk {
            mailbox,
            key,
            reply: Cell::new(Some(reply)),
            max_arena,
            idle_timeout,
        };
        // The state of the job is dropped when `job` returns, before the answer, as in
        // `worker::run`.
        match panic::catch_unwind(AssertUnwindSafe(|| job(&desk))) {
            Ok(result) => {
                if let Some(compiled) = result.transpose() {
                    desk.answer(Ok(Answer {
                        compiled,
                        parked: false,
                    }));
                }
            }
            Err(payload) => {
                desk.answer(Err(payload));
            }
        }
    });
    worker::post(stack_bytes, posted)?;
    match answer.recv() {
        Ok(Ok(answer)) => {
            if answer.parked {
                count(|c| c.parked += 1);
            }
            Ok(answer.compiled)
        }
        Ok(Err(payload)) => panic::resume_unwind(payload),
        // The worker thread died. Never expected.
        Err(mpsc::RecvError) => Err(SpawnError {
            message: "the front-end worker stopped during a job".into(),
        }),
    }
}

/// K8: how long a kept parse state stays parked on an idle worker before dropping itself.
/// Placed below `run_lazy` so the line that H23:44 cites moves less often.
pub(crate) const KEEP_IDLE_TIMEOUT: Duration = Duration::from_secs(2);

fn keep_limits() -> (usize, Duration) {
    #[cfg(not(test))]
    {
        (KEEP_MAX_ARENA, KEEP_IDLE_TIMEOUT)
    }
    #[cfg(test)]
    {
        (
            tests::MAX_ARENA.with(Cell::get),
            tests::IDLE_TIMEOUT.with(Cell::get),
        )
    }
}

impl Desk<'_> {
    /// The source text of this lazy eval job.
    pub(crate) fn text(&self) -> &SourceText {
        self.key.text()
    }
}

/// The eager unit of eval code from the kept state (K4), or `None`: no state of this input, so
/// the caller compiles. The state is dropped in both cases when the next job runs.
pub(crate) fn resume(
    text: &str,
    ctx: &EvalContext,
    options: CompileOptions,
    stack: Stack,
) -> Option<Result<VerifiedUnit, CodegenError>> {
    let Stack::Worker(stack_bytes) = stack else {
        return None;
    };
    match worker::ask_kept(stack_bytes, |key| key.is(text, ctx, options))?.recv() {
        Ok(Ok(answer)) => {
            count(|c| c.resumed += 1);
            Some(answer.compiled.map(|(unit, _)| unit))
        }
        Ok(Err(payload)) => panic::resume_unwind(payload),
        // K6.
        Err(mpsc::RecvError) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Weak;
    use std::time::{Duration, Instant};

    use ep9_bytecode::FunctionCtorKind;

    use super::*;
    use crate::eval::compile_lazy_at;
    use crate::stack::WORKER_STACK_BYTES;
    use crate::{LazyMode, SourceOpts, Strictness};

    thread_local! {
        /// The K1 cap of the lazy jobs that this thread posts.
        pub(super) static MAX_ARENA: Cell<usize> = const { Cell::new(KEEP_MAX_ARENA) };
        /// The K8 idle timeout of the lazy jobs that this thread posts.
        pub(super) static IDLE_TIMEOUT: Cell<Duration> = const { Cell::new(KEEP_IDLE_TIMEOUT) };
    }

    /// No wait of these tests is longer (not a time bound: a test that needs it hangs).
    const GUARD: Duration = Duration::from_secs(60);

    const TEXT: &str = "var n = 2; function f(a, b = 1) { return a * b + n; } \
                        var g = { m() { return (x) => x + f(x); } }; [f, g]";

    /// A nested class auto-accessor: only the code generation of `g` finds it (R2).
    const R2_TEXT: &str = "function g() { class C { accessor x = 1 } return 1 }";

    /// Runs `f` on a new thread (so with a new worker and counts of 0).
    fn guarded<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        guarded_on(thread::Builder::new(), f)
    }

    /// [`guarded`] on a thread of `builder`.
    fn guarded_on<R: Send + 'static>(
        builder: thread::Builder,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> R {
        let (done, wait) = mpsc::channel();
        let run = move || {
            // A skeleton unit (`recognize`) has no kept state: these tests are of the full path.
            crate::recognize::OFF_HERE.set(true);
            let r = f();
            let _ = done.send(());
            r
        };
        let thread = builder.spawn(run).expect("a thread");
        if wait.recv_timeout(GUARD) == Err(mpsc::RecvTimeoutError::Timeout) {
            panic!("the {GUARD:?} guard ended the test");
        }
        thread.join().unwrap_or_else(|e| panic::resume_unwind(e))
    }

    /// A caller whose eval code is strict and may use `new.target` and `#p`.
    fn direct() -> EvalContext {
        EvalContext {
            direct: true,
            strict: true,
            in_function: true,
            new_target_ok: true,
            private_names: vec!["p".to_owned()],
            ..EvalContext::default()
        }
    }

    fn lazy(text: &str, ctx: &EvalContext) -> bool {
        let o = CompileOptions::default();
        let mode = Some(LazyMode::Force);
        compile_lazy_at(text, ctx, o, crate::l1::WORKER, mode)
            .expect(text)
            .1
    }

    fn eager(text: &str, ctx: &EvalContext) -> Result<VerifiedUnit, CodegenError> {
        crate::compile_eval(text, ctx, CompileOptions::default())
    }

    /// The eager unit of `text` from another thread: no kept state there.
    fn fresh(text: &str, ctx: &EvalContext) -> Result<VerifiedUnit, CodegenError> {
        let (text, ctx) = (text.to_owned(), ctx.clone());
        guarded(move || eager(&text, &ctx))
    }

    fn counts(parked: u64, resumed: u64, dropped: u64) -> KeepCounts {
        KeepCounts {
            parked,
            resumed,
            dropped,
        }
    }

    /// The kept state is gone: its frame held the last reference of the key.
    fn assert_dropped(key: &Weak<Key>) {
        let start = Instant::now();
        while key.strong_count() > 0 {
            assert!(start.elapsed() < GUARD, "the kept state lives on");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_resume_gives_the_bytes_of_a_new_compile() {
        guarded(|| {
            let private = "function h() { return new.target; } var k = (o) => o.#p;";
            for (i, (text, ctx)) in [
                (TEXT, EvalContext::default()),
                (TEXT, direct()),
                (private, direct()),
            ]
            .into_iter()
            .enumerate()
            {
                let i = i as u64;
                let want = fresh(text, &ctx).expect(text);
                assert!(lazy(text, &ctx), "{text}");
                let key = worker::kept_key().expect("a kept state");
                assert_eq!(keep_counts(), counts(i + 1, i, 0), "{text}");
                let got = eager(text, &ctx).expect(text);
                assert_eq!(keep_counts(), counts(i + 1, i + 1, 0), "{text}");
                assert_eq!(got.to_bytes(), want.to_bytes(), "{text}");
                assert_eq!(got.content_hash(), want.content_hash(), "{text}");
                // One use: the state is gone, and the next eager compile is a new one.
                assert!(worker::kept_key().is_none());
                assert_dropped(&key);
                let again = eager(text, &ctx).expect(text);
                assert_eq!(again.to_bytes(), want.to_bytes(), "{text}");
                assert_eq!(keep_counts(), counts(i + 1, i + 1, 0), "{text}");
            }
        });
    }

    /// K4: one different part of the key, and the compile is a new one; it ends the state.
    #[test]
    fn each_part_of_the_key_alone_stops_a_resume() {
        guarded(|| {
            let o = CompileOptions::default();
            let other_text = TEXT.replace("var n = 2", "var n = 3");
            assert_eq!(other_text.len(), TEXT.len());
            let strict = EvalContext {
                strict: true,
                ..EvalContext::default()
            };
            let other_build = CompileOptions {
                engine_build_id: [1; 16],
                ..o
            };
            let plain = EvalContext::default();
            for (i, (text, ctx, options)) in [
                (other_text.as_str(), &plain, o),
                (TEXT, &strict, o),
                (TEXT, &plain, other_build),
            ]
            .into_iter()
            .enumerate()
            {
                let i = i as u64;
                assert!(lazy(TEXT, &plain));
                let key = worker::kept_key().expect("a kept state");
                let unit = crate::compile_eval(text, ctx, options).expect(text);
                assert_eq!(keep_counts(), counts(i + 1, 0, i + 1), "case {i}");
                assert_dropped(&key);
                assert_eq!(unit.header.strict, ctx.strict, "case {i}");
                assert_eq!(unit.header.engine_build_id, options.engine_build_id);
                assert_eq!(unit.source.as_deref(), Some(text), "case {i}");
            }
        });
    }

    /// K2, K7: what ends a kept state.
    #[test]
    fn another_job_a_release_or_the_thread_end_drops_the_state() {
        let key = guarded(|| {
            let ctx = EvalContext::default();
            let kept = || {
                assert!(lazy(TEXT, &ctx));
                worker::kept_key().expect("a kept state")
            };
            // A script, an early error, the next lazy text (its own state is then the kept one).
            let key = kept();
            let script = SourceOpts::script(Strictness::Sloppy);
            crate::compile("1", script, CompileOptions::default()).expect("compiles");
            assert_dropped(&key);
            let key = kept();
            assert!(eager("(", &ctx).is_err());
            assert_dropped(&key);
            let key = kept();
            assert!(lazy("function other() {}", &ctx));
            assert_dropped(&key);
            assert_eq!(keep_counts(), counts(4, 0, 3));
            // The host's release; a second one has nothing to do.
            release_kept();
            release_kept();
            assert_eq!(keep_counts(), counts(4, 0, 4));
            let key = kept();
            release_kept();
            assert_dropped(&key);
            // A release leaves no flag behind: the next text is kept and used.
            let key = kept();
            eager(TEXT, &ctx).expect("compiles");
            assert_dropped(&key);
            assert_eq!(keep_counts(), counts(6, 1, 5));
            // Also when a job follows the release at once.
            kept();
            release_kept();
            let key = kept();
            assert!(key.strong_count() > 0);
            eager(TEXT, &ctx).expect("compiles");
            assert_eq!(keep_counts(), counts(8, 2, 6));
            kept()
        });
        // The thread that kept it ended.
        assert_dropped(&key);
    }

    /// K1: what is never kept.
    #[test]
    fn only_eval_texts_with_stubs_and_a_small_arena_are_kept() {
        guarded(|| {
            let ctx = EvalContext::default();
            let o = CompileOptions::default();
            // One function; H-CALL in Auto.
            assert!(!lazy("1 + 2", &ctx));
            let call = format!("function f() {{}} f();{}", " ".repeat(1 << 14));
            let auto = crate::compile_eval_lazy(&call, &ctx, o, LazyMode::Auto);
            assert!(!auto.expect("compiles").lazy);
            // `Function()`: its job compiles the joined text inline.
            let normal = FunctionCtorKind::Normal;
            let body = "function inner() {} return a";
            let f = crate::compile_function_ctor_lazy(normal, "a", body, o, LazyMode::Force);
            assert!(f.expect("compiles").lazy);
            // The arena is larger than the cap.
            MAX_ARENA.set(16);
            assert!(lazy(TEXT, &ctx));
            assert!(worker::kept_key().is_none());
            assert_eq!(keep_counts(), counts(0, 0, 0));
            MAX_ARENA.set(KEEP_MAX_ARENA);
            assert!(lazy(TEXT, &ctx));
            assert_eq!(keep_counts(), counts(1, 0, 0));
        });
    }

    /// The joined text of a `Function()` as an eval text: the `Function()` compile has another
    /// scope rule (F7), so it never takes the kept state.
    #[test]
    fn a_function_body_does_not_use_the_state_of_the_same_eval_text() {
        guarded(|| {
            let ctx = EvalContext::default();
            let function = || {
                let o = CompileOptions::default();
                crate::compile_function_ctor(FunctionCtorKind::Normal, "a", "return a", o)
                    .expect("compiles")
            };
            let want = guarded(function);
            assert!(lazy("(function anonymous(a\n) {\nreturn a\n})", &ctx));
            assert_eq!(function().to_bytes(), want.to_bytes());
            assert_eq!(keep_counts(), counts(1, 0, 1));
        });
    }

    /// A short text that compiles on the thread of the caller is no job of the worker: the state stays.
    #[test]
    fn a_short_text_on_the_thread_of_the_caller_leaves_the_state() {
        guarded_on(thread::Builder::new().stack_size(64 << 20), || {
            let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
            let ctx = EvalContext::default();
            let want = fresh(TEXT, &ctx).expect("compiles").to_bytes();
            for (here, after) in [(true, counts(1, 1, 0)), (false, counts(2, 1, 1))] {
                crate::run_small_jobs_here(if here { bounds.low } else { 0 });
                assert!(lazy(TEXT, &ctx));
                assert!(eager("1 + 1", &ctx).is_ok() && eager("1 +", &ctx).is_err());
                assert_eq!(worker::kept_key().is_some(), here);
                assert_eq!(eager(TEXT, &ctx).expect("compiles").to_bytes(), want);
                assert_eq!(keep_counts(), after);
            }
        });
    }

    /// A small worker keeps a state too, and it answers only a request that its stack fits; an
    /// inline job never keeps one.
    #[test]
    fn the_worker_of_any_size_keeps_and_an_inline_job_does_not() {
        guarded(|| {
            let ctx = EvalContext::default();
            let o = CompileOptions::default();
            let want = fresh(TEXT, &ctx).expect("compiles").to_bytes();
            let small = Stack::Worker(8 << 20);
            let force = Some(LazyMode::Force);
            for (stack, after) in [
                (small, counts(1, 1, 0)),
                (crate::l1::WORKER, counts(2, 1, 1)),
            ] {
                assert!(compile_lazy_at(TEXT, &ctx, o, small, force).unwrap().1);
                let key = worker::kept_key().expect("a kept state");
                let (unit, stubs) = compile_lazy_at(TEXT, &ctx, o, stack, None).unwrap();
                assert!(!stubs);
                assert_eq!(unit.to_bytes(), want, "{stack:?}");
                assert_eq!(keep_counts(), after, "{stack:?}");
                assert_dropped(&key);
            }
        });
        // A thread with the room of a worker, so the job runs inline.
        let room = WORKER_STACK_BYTES + 2 * crate::stack::RED;
        guarded_on(thread::Builder::new().stack_size(room), || {
            let low = ep9_platform::stack::current_thread_stack_bounds()
                .expect("the stack bounds of this thread")
                .low;
            let (ctx, o) = (EvalContext::default(), CompileOptions::default());
            let inline = Stack::Inline { low };
            let force = Some(LazyMode::Force);
            assert!(compile_lazy_at(TEXT, &ctx, o, inline, force).unwrap().1);
            assert_eq!(keep_counts(), counts(0, 0, 0));
            // A state of the worker does not answer an inline request.
            assert!(lazy(TEXT, &ctx));
            assert!(!compile_lazy_at(TEXT, &ctx, o, inline, None).unwrap().1);
            assert_eq!(keep_counts(), counts(1, 0, 0));
        });
    }

    /// R2: an error that only the code generation finds is the same from the kept state.
    #[test]
    fn a_resume_gives_the_error_of_a_new_compile() {
        guarded(|| {
            let ctx = EvalContext::default();
            let want = fresh(R2_TEXT, &ctx).expect_err("unsupported");
            assert!(matches!(want, CodegenError::Unsupported(_)), "{want}");
            assert!(lazy(R2_TEXT, &ctx));
            assert_eq!(eager(R2_TEXT, &ctx), Err(want));
            assert_eq!(keep_counts(), counts(1, 1, 0));
        });
    }

    /// K6: a panic before the first answer, and one after the request, go to the caller that
    /// waits. The worker lives on.
    #[test]
    fn a_panic_goes_to_the_caller_that_waits() {
        guarded(|| {
            let ctx = EvalContext::default();
            let o = CompileOptions::default();
            let key = || Key::new(TEXT.to_owned(), EvalContext::default(), o);
            let text = |e: Box<dyn std::any::Any + Send>| *e.downcast_ref::<&str>().expect("&str");
            let first = panic::catch_unwind(|| {
                run_lazy(WORKER_STACK_BYTES, key(), |_| panic!("before")).is_ok()
            });
            assert_eq!(text(first.expect_err("a panic")), "before");
            assert_eq!(keep_counts(), counts(0, 0, 0));
            let unit = eager("1", &ctx).expect("compiles");
            let ran = run_lazy(WORKER_STACK_BYTES, key(), move |desk| {
                assert!(desk.park(unit));
                panic!("after")
            });
            assert!(ran.expect("a worker").expect("a unit").1);
            assert_eq!(keep_counts(), counts(1, 0, 0));
            let second = panic::catch_unwind(|| eager(TEXT, &EvalContext::default()).is_ok());
            assert_eq!(text(second.expect_err("a panic")), "after");
            assert!(worker::kept_key().is_none());
            assert!(lazy(TEXT, &ctx));
            assert!(eager(TEXT, &ctx).is_ok());
            assert_eq!(keep_counts(), counts(2, 1, 0));
        });
    }

    /// K8: after `IDLE_TIMEOUT`, the worker drops the kept parse state (including `Key`) on its
    /// own, accounts `dropped += 1`, and a subsequent first call falls back to a byte-identical
    /// fresh compile.
    #[test]
    fn idle_timeout_drops_the_kept_state_and_fallback_matches() {
        guarded(|| {
            let ctx = EvalContext::default();
            let want = fresh(TEXT, &ctx).expect("compiles");
            IDLE_TIMEOUT.set(Duration::from_millis(20));
            assert!(lazy(TEXT, &ctx));
            let key = worker::kept_key().expect("a kept state");
            assert_eq!(keep_counts().parked, 1);
            // Worker drops both `Slot::kept` and the job frame on expiry.
            assert_dropped(&key);
            assert!(worker::kept_key().is_none());
            assert_eq!(keep_counts(), counts(1, 0, 1));
            // A subsequent `release_kept` has nothing to drop and does not double-count.
            release_kept();
            assert_eq!(keep_counts(), counts(1, 0, 1));
            // First call falls back cleanly to an identical eager compile.
            let got = eager(TEXT, &ctx).expect("compiles");
            assert_eq!(got.to_bytes(), want.to_bytes());
            assert_eq!(got.content_hash(), want.content_hash());
            assert_eq!(keep_counts(), counts(1, 0, 1));
            // Worker returns to infinite park and still serves a later lazy + resume.
            IDLE_TIMEOUT.set(KEEP_IDLE_TIMEOUT);
            assert!(lazy(TEXT, &ctx));
            let key = worker::kept_key().expect("a kept state");
            let got = eager(TEXT, &ctx).expect("compiles");
            assert_eq!(got.to_bytes(), want.to_bytes());
            assert_dropped(&key);
            assert_eq!(keep_counts(), counts(2, 1, 1));
        });
    }

    /// K8: resuming before the idle timeout succeeds without dropping.
    #[test]
    fn resume_before_idle_timeout_succeeds() {
        guarded(|| {
            let ctx = EvalContext::default();
            let want = fresh(TEXT, &ctx).expect("compiles");
            IDLE_TIMEOUT.set(Duration::from_secs(5));
            assert!(lazy(TEXT, &ctx));
            let key = worker::kept_key().expect("a kept state");
            thread::sleep(Duration::from_millis(5));
            let got = eager(TEXT, &ctx).expect("compiles");
            assert_eq!(got.to_bytes(), want.to_bytes());
            assert_eq!(got.content_hash(), want.content_hash());
            assert_dropped(&key);
            assert_eq!(keep_counts(), counts(1, 1, 0));
        });
    }

    /// Rapid interleaving of `release_kept`, short idle timeouts, and subsequent lazy parks:
    /// a stale release never drops the next parked job, and `parked == resumed + dropped` holds.
    #[test]
    fn rapid_release_timeout_and_next_park_interleaving() {
        guarded(|| {
            let ctx = EvalContext::default();
            let want = fresh(TEXT, &ctx).expect("compiles").to_bytes();
            let mut want_resumed = 0u64;
            for i in 0..30u64 {
                // Phase 1: park with a short timeout and race `release_kept` right away.
                IDLE_TIMEOUT.set(Duration::from_millis(if i % 3 == 0 { 0 } else { 2 }));
                assert!(lazy(TEXT, &ctx));
                if i % 2 == 0 {
                    release_kept();
                } else {
                    thread::sleep(Duration::from_millis(i % 4));
                    release_kept();
                }
                // Phase 2: immediately park a new job with a long timeout and resume it.
                // The prior release/timeout must NEVER drop this new parked job.
                IDLE_TIMEOUT.set(Duration::from_secs(5));
                assert!(lazy(TEXT, &ctx));
                let got = eager(TEXT, &ctx).expect("compiles");
                assert_eq!(got.to_bytes(), want);
                want_resumed += 1;
                let c = keep_counts();
                assert_eq!(c.resumed, want_resumed, "iteration {i}: {c:?}");
                assert_eq!(c.parked, c.resumed + c.dropped, "iteration {i}: {c:?}");
            }
        });
    }

    /// Multi-iteration stress loop exercising timeout, release, mismatch eviction, non-eval jobs,
    /// and worker replacement (small -> full stack), verifying `parked == resumed + dropped`.
    #[test]
    fn multi_iteration_stress_keeps_exact_counts() {
        guarded(|| {
            let ctx = EvalContext::default();
            let o = CompileOptions::default();
            let want = fresh(TEXT, &ctx).expect("compiles").to_bytes();
            let other = TEXT.replace("var n = 2", "var n = 9");
            let small = Stack::Worker(8 << 20);
            let timeouts = [
                Duration::ZERO,
                Duration::from_millis(1),
                Duration::from_millis(3),
                Duration::from_millis(20),
            ];
            for i in 0..40usize {
                IDLE_TIMEOUT.set(timeouts[i % timeouts.len()]);
                let stack = if i % 7 == 0 { small } else { crate::l1::WORKER };
                assert!(
                    compile_lazy_at(TEXT, &ctx, o, stack, Some(LazyMode::Force))
                        .unwrap()
                        .1
                );
                match i % 5 {
                    0 => {
                        // Race eager resume against timeout.
                        thread::sleep(Duration::from_millis((i % 3) as u64));
                        let got = eager(TEXT, &ctx).expect("compiles");
                        assert_eq!(got.to_bytes(), want);
                    }
                    1 => {
                        // Race explicit release against timeout.
                        thread::sleep(Duration::from_millis((i % 3) as u64));
                        release_kept();
                    }
                    2 => {
                        // Evict with a different eval text (cache miss -> post).
                        let got = eager(&other, &ctx).expect("compiles");
                        assert_eq!(got.source.as_deref(), Some(other.as_str()));
                    }
                    3 => {
                        // Evict with a non-eval script job.
                        let script = SourceOpts::script(Strictness::Sloppy);
                        crate::compile("1 + 2", script, o).expect("compiles");
                    }
                    _ => {
                        // Wait for timeout to fire on its own.
                        if let Some(key) = worker::kept_key() {
                            assert_dropped(&key);
                        }
                    }
                }
                let c = keep_counts();
                assert_eq!(c.parked, c.resumed + c.dropped, "step {i}: {c:?}");
            }
        });
    }

    /// Reading `keep_counts()` from a thread-local destructor registered before the first compile
    /// (so it runs after `WORKER` TLS teardown) must not panic and must preserve the drop count.
    #[test]
    fn keep_counts_in_tls_destructor_after_worker_teardown() {
        struct ReportOnDrop(Option<mpsc::Sender<KeepCounts>>);
        impl Drop for ReportOnDrop {
            fn drop(&mut self) {
                if let Some(tx) = self.0.take() {
                    let _ = tx.send(keep_counts());
                }
            }
        }
        thread_local! {
            static GUARD_TLS: std::cell::RefCell<Option<ReportOnDrop>> =
                const { std::cell::RefCell::new(None) };
        }

        // Case 1: parked + dropped (via timeout & release) + resumed, then thread exits.
        let (tx, rx) = mpsc::channel();
        guarded(move || {
            // Register GUARD_TLS before the first compile so WORKER drops before GUARD_TLS.
            GUARD_TLS.with(|g| *g.borrow_mut() = Some(ReportOnDrop(Some(tx))));
            let ctx = EvalContext::default();
            IDLE_TIMEOUT.set(Duration::from_millis(15));
            assert!(lazy(TEXT, &ctx));
            let key = worker::kept_key().expect("a kept state");
            assert_dropped(&key);
            IDLE_TIMEOUT.set(Duration::from_secs(5));
            assert!(lazy(TEXT, &ctx));
            release_kept();
            assert!(lazy(TEXT, &ctx));
            assert!(eager(TEXT, &ctx).is_ok());
            assert_eq!(keep_counts(), counts(3, 1, 2));
        });
        let seen = rx
            .recv_timeout(GUARD)
            .expect("TLS destructor reported counts without panicking");
        assert_eq!(seen, counts(3, 1, 2));

        // Case 2: a kept state is still parked when the thread exits.
        let (tx, rx) = mpsc::channel();
        guarded(move || {
            GUARD_TLS.with(|g| *g.borrow_mut() = Some(ReportOnDrop(Some(tx))));
            let ctx = EvalContext::default();
            IDLE_TIMEOUT.set(Duration::from_secs(5));
            assert!(lazy(TEXT, &ctx));
            release_kept();
            assert!(lazy(TEXT, &ctx));
        });
        let seen = rx
            .recv_timeout(GUARD)
            .expect("TLS destructor reported counts while a job was parked");
        assert_eq!(seen, counts(2, 0, 1));
    }
}
