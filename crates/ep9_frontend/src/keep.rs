//! The kept parse state of the newest lazy eval text (A2 PREPARSE part 1): the first call of a
//! lazy function compiles the whole text (H04-Q2), and with the state it runs the code generation
//! only, not the pre-scan, the parse, the checks and the scope pass again.
//!
//! ```text
//! caller thread (the VM)                        front-end worker of that thread (worker.rs)
//! lazy entry (eval.rs compile_lazy_at)
//!   run_lazy --------------- post(job) -------> parse, checks, semantic, scope pass
//!                                               the lazy unit U
//!   worker::set_kept(key) <- U, `parked` ------ Desk::park: the frame waits; the arena, the
//!                                               semantic and the scope data stay on its stack
//! eager entry, the same input
//!   resume ----------------- a request -------> the eager unit E from the same state
//!   E <------------------------ E ------------- the frame returned: the state is dropped
//! any other job, release_kept, thread end ----> the frame returns: the state is dropped
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | K1 | Kept only: eval code (not `Function()`) whose unit has stubs, in a job on the worker, with an arena of at most [`KEEP_MAX_ARENA`] | `Function()` is lazy in the mode Force only; the cap of 01-front-end §8 (L1) |
//! | K2 | One state per caller thread: the newest lazy text | The bound of the memory |
//! | K3 | The state is on the stack of the parked job. That frame owns the text too (`Arc<Key>`), and drops it last: no state outlives its text. It holds no JS value, realm or unit, so a collection or a realm switch does not touch it | No `unsafe`; nothing of oxc leaves the worker thread |
//! | K4 | `resume` answers only for equal text bytes, [`EvalContext`] and [`CompileOptions`], whoever asks (another realm or isolate of the thread too) | A compile is a function of its input (`ep9_vm` compiler.rs) |
//! | K5 | E comes from the [`FrontEnd`](crate::FrontEnd) and the scope analysis of U; nothing changes them after the scope pass | The same bytes as a new compile (the corpus check in `bytecodegen/lazy_unit.rs`) |
//! | K6 | A panic of the job goes to the caller that waits; a job that is gone gives `None`, and the caller compiles again | As `worker::run` |
//! | K7 | The host calls [`release_kept`] after each collection and at the end of an isolate (`LazyEvalHooks::release`) | A text that is never called again does not hold its arena until the next compile |

use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, mpsc};
use std::thread;

use ep9_bytecode::{EvalContext, VerifiedUnit};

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
    text: String,
    ctx: EvalContext,
    options: CompileOptions,
}

impl Key {
    pub(crate) fn new(text: String, ctx: EvalContext, options: CompileOptions) -> Arc<Self> {
        Arc::new(Self { text, ctx, options })
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// K4. The text last: it is the long compare.
    fn is(&self, text: &str, ctx: &EvalContext, options: CompileOptions) -> bool {
        self.options == options && self.ctx == *ctx && self.text == text
    }
}

/// The kept states of the calling thread since it started ([`keep_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeepCounts {
    /// Lazy eval texts whose parse state was kept.
    pub parked: u64,
    /// Eager compiles that used the kept state.
    pub resumed: u64,
    /// Kept states that another front-end job or [`release_kept`] ended.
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

/// A state of this thread ended with no use.
pub(crate) fn count_dropped() {
    count(|c| c.dropped += 1);
}

/// The counts of the kept parse states of this thread, for tests and reports.
#[must_use]
pub fn keep_counts() -> KeepCounts {
    COUNTS.with(Cell::get)
}

/// Drops the parse state that this thread keeps for the first call of its newest lazy eval text
/// ([`compile_eval_lazy`](crate::compile_eval_lazy)), if it keeps one. A later first call
/// compiles the text again, with the same result.
///
/// The host calls it when the memory matters more than that compile:
/// `ep9_vm::LazyEvalHooks::release` does after each collection and at the end of the isolate. It
/// does not allocate, wait or take a lock.
pub fn release_kept() {
    if worker::release_kept() {
        count_dropped();
    }
}

/// The side of a lazy eval job on the worker: it answers the caller that waits.
pub(crate) struct Desk<'m> {
    mailbox: &'m Mailbox,
    reply: Cell<Option<Reply>>,
    /// [`KEEP_MAX_ARENA`], or the value of a test.
    max_arena: usize,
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

    /// Answers with the lazy unit `unit`, then waits in this frame. True: the eager unit of the
    /// same state is asked for, and the job answers once more. False: the job must return.
    pub(crate) fn park(&self, unit: VerifiedUnit) -> bool {
        let compiled = Ok((unit, true));
        let parked = self.answer(Ok(Answer {
            compiled,
            parked: true,
        }));
        if !parked {
            return false;
        }
        let resume = self.mailbox.wait_kept();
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
    #[cfg(not(test))]
    let max_arena = KEEP_MAX_ARENA;
    #[cfg(test)]
    let max_arena = tests::MAX_ARENA.with(Cell::get);
    let posted: Job = Box::new(move |mailbox| {
        let desk = Desk {
            mailbox,
            reply: Cell::new(Some(reply)),
            max_arena,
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
                worker::set_kept(key);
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
}
