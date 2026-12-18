//! The turn (lane L5 design 5.1, 5.3; H40 Decision rows 1 and 3): one callback from the loop
//! into JS, then the drain. Every turn runs inside `Isolate::with_cx` and the 3-hook module
//! host `Cx::with_module_text_host` (H40 rule 10), so `import()` of a JS, JSON or text module
//! works in every callback and job.
//!
//! ```text
//!  turn = with_cx(|cx| K = keep::of_global; with_module_text_host(resolve, load, text, |cx|
//!           guard(callback(cx, K))              a throw ─► the uncaught rule below
//!           drain(cx, K)))                      the nextTick list, then the checkpoint, until
//!                                               both are empty; each throw ─► guard
//!         then: unhandled rejections ─► one more drain (its error dropped), report the first
//!  Task::Io (an HTTP request: serve.rs) = the fetch handler, then the drain; a promise of the
//!           handler ─► after the drain its answer, then one more drain (both: Ticks::Pushed)
//!  guard(throw) = K.hooks.fatal(error, "uncaughtException") (node/process.rs):
//!                  an 'uncaughtException' listener took it ─► the turn goes on
//!                  else ─► the 'exit' event (code 1), then the throw goes on
//! ```
//!
//! [`drain`] holds the only call of `perform_microtask_checkpoint` in the crate (H40 rule 1).
//! The uncaught rule (node's, stage 3; H40 rule 2):
//!
//! | Event | Result |
//! |---|---|
//! | a callback, a tick or a job throws, with an `uncaughtException` listener | the listener runs (origin `uncaughtException`); the ticks and jobs behind it run |
//! | the same with no listener | the `exit` event (code 1), the report, at once: nothing behind it runs. Status: the low 8 bits of `process.exitCode` (1 if it is not set), so an `exit` listener can change it (node's rule) |
//! | the CommonJS entry or `[eval]` code throws | as a callback (node: no drain; RT call R5) |
//! | the entry script of `--script` (the ep9 CLI form) throws | one drain in the same host form (the jobs it queued run; an error there is dropped), then status 1 |
//! | a rejection has no handler after a full drain | the `exit` event (code 1), its report; the status as for an uncaught error (status 1 after the `--script` entry turn, the ep9 CLI form) |
//! | `process.exit(n)` (a termination) | no report: status n (RT call C1) |
//! | a listener of `uncaughtException` throws | its report, status 7 (node's code) |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
use ep9_vm::{Cx, Exception, Isolate, JsObject, JsResult, Local};

use crate::error::EXIT_JS_ERROR;
use crate::keep;
use crate::loop_::{Stop, Task, Turn, TurnHost};
use crate::module::{BOOT_NAME, EVAL_NAME, Hooks, ModuleId, WRAP_NAME, cjs};
use crate::net::http::Next;
use crate::node::process;
use crate::serve;
use crate::state::ExitState;
use crate::state::Shared;

/// node's exit code when an `uncaughtException` listener throws.
const EXIT_HANDLER_THREW: u8 = 7;

/// What turn 0 runs.
pub(crate) enum EntryJob {
    /// A classic script and its file name (`--script`: the ep9 CLI form).
    Script { unit: VerifiedUnit, file: String },
    /// node's `-e` form: the CommonJS names of `[eval]` (graph node `id`, `require` from `cwd`)
    /// on the global object, then the classic script `unit`.
    Eval {
        unit: VerifiedUnit,
        id: ModuleId,
        cwd: PathBuf,
    },
    /// A CommonJS entry (rule R4): the module `id` with its compiled wrapper (`None` for a
    /// JSON file); its module object is `require.main`.
    Cjs {
        id: ModuleId,
        unit: Option<VerifiedUnit>,
    },
    /// A module entry: `boot` (the host script `(function (s) { return import(s); })`) imports
    /// the entry wrapper ([`WRAP_NAME`]: `import "<token>"`, no export), which imports the
    /// entry; the loader holds both units. The promise goes to `K.main`; it resolves with the
    /// wrapper's empty namespace, so a `then` export of the entry is not called. Through
    /// `import()` a top-level `await` can wait for a later turn (a timer);
    /// `Cx::run_module_with_text` would throw "never settled" at the end of its own checkpoint.
    Module { boot: VerifiedUnit },
}

/// The product [`TurnHost`]: runs each task in JS.
pub(crate) struct VmHost<'a> {
    iso: &'a mut Isolate,
    shared: Rc<Shared>,
}

/// A throw of a callback, a tick or a job: `K.hooks.fatal` decides (`Ok` if an
/// `uncaughtException` listener took it; else the throw goes on, after the `exit` event). A
/// termination goes on as it is. `threw` is set if the hook itself threw (status 7).
fn guard<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    t: ep9_vm::Throw,
    threw: &Cell<bool>,
) -> JsResult<()> {
    let e = cx.catch_exception(t)?;
    match process::fatal(cx, k, e, "uncaughtException") {
        Ok(true) => Ok(()),
        Ok(false) => Err(cx.throw(e)),
        Err(t) => {
            threw.set(true);
            Err(t)
        }
    }
}

/// The drain: the nextTick list (each batch, until it stays empty), then a microtask
/// checkpoint (promise jobs, ClearKeptObjects, FinalizationRegistry cleanup: one VM call),
/// again until both are empty. A throw goes to [`guard`]; if a listener takes it, the ticks
/// and jobs behind it still run. The only checkpoint call of `ep9_rt`. With [`Ticks::Pushed`] it
/// does not read the list while `maybe` (`Shared::ticks_maybe`) is false.
fn drain<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ticks: Ticks,
    maybe: &Cell<bool>,
    threw: &Cell<bool>,
) -> JsResult<()> {
    let read = || ticks == Ticks::All || maybe.get();
    loop {
        while read() {
            match keep::run_ticks(cx, k, maybe) {
                Ok(true) => {}
                Ok(false) => break,
                Err(t) => guard(cx, k, t, threw)?,
            }
        }
        if let Err(t) = cx.perform_microtask_checkpoint() {
            guard(cx, k, t, threw)?;
            continue;
        }
        if !read() || !keep::ticks_pending(cx, k)? {
            return Ok(());
        }
    }
}

/// The report of an uncaught exception: `file:line:col: Uncaught Name: message`, then the `at`
/// lines of the error's stack (the form of the ep9 CLI, `run.rs` `uncaught_text`).
pub(crate) fn uncaught_text(e: &Exception) -> String {
    let mut s = match &e.location {
        Some(l) => format!("{l}: Uncaught {}", e.message),
        None => format!("Uncaught {}", e.message),
    };
    if let Some(stack) = &e.stack {
        for line in stack.lines().filter(|l| l.trim_start().starts_with("at ")) {
            s.push('\n');
            s.push_str(line);
        }
    }
    s
}

impl<'a> VmHost<'a> {
    pub(crate) fn new(iso: &'a mut Isolate, shared: Rc<Shared>) -> VmHost<'a> {
        VmHost { iso, shared }
    }

    /// Runs `f` inside `with_cx` and the 3-hook module host; with `guarded`, a throw of `f` goes
    /// to [`guard`] and the drain runs after `f`. `threw` is set if the `uncaughtException` hook
    /// threw.
    fn host(
        &mut self,
        guarded: bool,
        threw: &Cell<bool>,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Result<(), Exception> {
        self.host_with(guarded, Some(Ticks::All), threw, f)
    }

    /// [`VmHost::host`] with the kind of the drain; `None`: no drain runs after `f` (the `exit`
    /// event: node runs no tick and no job after it).
    fn host_with(
        &mut self,
        guarded: bool,
        then_drain: Option<Ticks>,
        threw: &Cell<bool>,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Result<(), Exception> {
        let hooks = Hooks::new(Rc::clone(&self.shared.loader));
        let maybe = &self.shared.ticks_maybe;
        self.iso.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            let mut resolve = |r: &str, s: &str| hooks.resolve(r, s);
            let mut load = |n: &str| hooks.load(n);
            let mut text = |n: &str, t: &str| hooks.text(n, t);
            cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
                match f(cx, k) {
                    Ok(()) => {}
                    Err(t) if guarded => guard(cx, k, t, threw)?,
                    Err(t) => return Err(t),
                }
                match then_drain {
                    Some(ticks) => drain(cx, k, ticks, maybe, threw),
                    None => Ok(()),
                }
            })
        })
    }

    fn report(&self, e: &Exception) {
        self.shared.out.error_line(&uncaught_text(e));
    }

    /// The end of a turn that threw: a `process.exit(n)` termination is status n with no
    /// report (RT call C1); any other error is reported. The status is 7 if the
    /// `uncaughtException` hook threw. Else, in a guarded turn (`node`), it is node's
    /// [`VmHost::error_status`]; in the `--script` entry turn and for a termination from
    /// another thread, 1.
    fn failed(&self, e: &Exception, threw: bool, node: bool) -> Turn {
        if e.terminated
            && let Some(code) = self.shared.exit.stop.get()
        {
            return Turn::Exit(ExitState::status(code));
        }
        self.report(e);
        Turn::Exit(if threw {
            EXIT_HANDLER_THREW
        } else if node && !e.terminated {
            self.error_status()
        } else {
            EXIT_JS_ERROR
        })
    }

    /// node's status after an uncaught error or an unhandled rejection: the low 8 bits of
    /// `process.exitCode`, 1 if it is not set. The fatal hook sets it to 1 before the `exit`
    /// event, so it is 1 unless an `exit` listener sets it again (M: node 24.22.1,
    /// `process.on('exit', () => { process.exitCode = 5; }); throw new Error('x')` exits with
    /// 5, and the same with `Promise.reject(...)`).
    fn error_status(&self) -> u8 {
        self.shared
            .exit
            .exit_code
            .get()
            .map_or(EXIT_JS_ERROR, ExitState::status)
    }

    /// A turn: `f` (guarded), the drain, then the unhandled rejections.
    pub(crate) fn turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let threw = Cell::new(false);
        match self.host(true, &threw, f) {
            Ok(()) => self.after_drain(true),
            Err(e) => self.failed(&e, threw.get(), true),
        }
    }

    /// Runs a batch of ready HTTP `Task::Io` tasks from one POLL pass inside a single
    /// `Isolate::with_cx`, `keep::of_global`, and `Cx::with_module_text_host` scope.
    ///
    /// Each request still gets its own `nextTick` + microtask drain, and each connection still
    /// flushes promptly (`serve::flush`) once its pipelined slice finishes (and on any failure
    /// or `process.exit(n)` so answers already buffered still reach the client).
    fn requests_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
        let shared = Rc::clone(&self.shared);
        let any_ready = tasks.iter().any(
            |t| matches!(*t, Task::Io { handle, token } if serve::is_ready(&shared, handle, token)),
        );
        if !any_ready {
            return None;
        }
        let tick_now = shared.lp.now_instant();
        let threw = Cell::new(false);
        let hooks = Hooks::new(Rc::clone(&shared.loader));
        let maybe = &shared.ticks_maybe;
        let res = self.iso.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            let mut resolve = |r: &str, s: &str| hooks.resolve(r, s);
            let mut load = |n: &str| hooks.load(n);
            let mut text = |n: &str, t: &str| hooks.text(n, t);
            cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
                for task in tasks {
                    let Task::Io { handle, token } = *task else {
                        continue;
                    };
                    run_conn_requests(cx, k, &shared, maybe, &threw, handle, token, tick_now)?;
                }
                Ok(())
            })
        });
        // If a synchronous HTTP request batch took at least 50 ms, advance the idle/drop timers
        // of connections stamped at the start of the batch so blocking handlers do not truncate
        // their own connection's idle timeout.
        const BATCH_SINCE_BUMP: std::time::Duration = std::time::Duration::from_millis(50);
        let end = std::time::Instant::now();
        if end.saturating_duration_since(tick_now) >= BATCH_SINCE_BUMP {
            serve::advance_since(&shared, tick_now, end);
        }
        let turn = match res {
            Ok(()) => self.after_drain(true),
            Err(e) => self.failed(&e, threw.get(), true),
        };
        match turn {
            Turn::Continue => None,
            Turn::Exit(s) => Some(Stop::Exit(s)),
        }
    }

    /// The last turn of a run: `f` (the `exit` event), guarded, with no drain after it.
    pub(crate) fn last_turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let threw = Cell::new(false);
        match self.host_with(true, None, &threw, f) {
            Ok(()) => Turn::Continue,
            Err(e) => self.failed(&e, threw.get(), true),
        }
    }

    /// Runs `f` and the drain with no guard on `f` (a throw of `f` ends the call).
    fn in_host(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Result<(), Exception> {
        self.host(false, &Cell::new(false), f)
    }

    /// The promises rejected with no handler after a full drain: the `exit` event (code 1),
    /// then the report of the first. The status is node's [`VmHost::error_status`] with `node`
    /// (a guarded turn), else 1 (the `--script` entry turn, the ep9 CLI form). Their reasons'
    /// ToString can queue jobs, so one more drain runs first (its error is dropped), inside the
    /// same host form. An `unhandledRejection` or `uncaughtException` listener does not see
    /// them yet: the VM gives the host the report text, not the reason (a VM hook can add it).
    /// An `exit` listener that throws here ends the event; node drops its error too. No drain
    /// runs after the event: a job or a tick that an `exit` listener queues does not run, as in
    /// node (M: node 24.22.1, a job that sets `process.exitCode = 9` in an `exit` listener after
    /// `Promise.reject(...)` does not run; the status is 1).
    fn after_drain(&mut self, node: bool) -> Turn {
        let rejections: Vec<Exception> = self.iso.take_unhandled_rejections();
        let Some(first) = rejections.first() else {
            return Turn::Continue;
        };
        let _ = self.in_host(|_, _| Ok(()));
        let shared = Rc::clone(&self.shared);
        let r = self.host_with(false, None, &Cell::new(false), |cx, k| {
            if process::made(cx, k)? && !shared.exit.exit_emitted.get() {
                shared.exit.exit_code.set(Some(1));
                process::exit_event(cx, k, 1)?;
            }
            Ok(())
        });
        if let Err(e) = r
            && e.terminated
            && let Some(code) = self.shared.exit.stop.get()
        {
            return Turn::Exit(ExitState::status(code));
        }
        self.report(first);
        Turn::Exit(if node {
            self.error_status()
        } else {
            EXIT_JS_ERROR
        })
    }

    /// Turn 0 of a `--script` entry (the ep9 CLI form): `f` runs the body, then the drain.
    fn entry_body(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let mut ran = false;
        let r = self.in_host(|cx, k| {
            f(cx, k)?;
            ran = true;
            Ok(())
        });
        match r {
            Ok(()) => self.after_drain(false),
            Err(e) if ran || e.terminated => self.failed(&e, false, false),
            // The body threw: the jobs it queued still run (one drain; its error is dropped),
            // as the ep9 CLI does (run.rs). Then status 1.
            Err(e) => {
                let _ = self.in_host(|_, _| Ok(()));
                self.report(&e);
                Turn::Exit(EXIT_JS_ERROR)
            }
        }
    }

    /// Turn 0.
    pub(crate) fn run_entry(&mut self, job: EntryJob) -> Turn {
        match job {
            EntryJob::Script { unit, file } => self.entry_body(|cx, _| {
                cx.run_script(unit, &file)?;
                Ok(())
            }),
            EntryJob::Eval { unit, id, cwd } => self.turn(|cx, k| {
                cjs::install_eval(cx, k, id, &cwd)?;
                cx.run_script(unit, EVAL_NAME)?;
                Ok(())
            }),
            EntryJob::Cjs { id, unit } => self.turn(|cx, k| cjs::run_main(cx, k, id, unit)),
            EntryJob::Module { boot } => self.turn(|cx, k| {
                let f = cx.run_script(boot, BOOT_NAME)?;
                let s = cx.new_string(WRAP_NAME)?;
                let p = cx.call(f, Local::undefined(), &[s.into()])?;
                keep::set_main(cx, k, p)
            }),
        }
    }
}

/// Runs one request and up to [`serve::BATCH_MAX`] pipelined requests on connection `id` inside
/// the caller's `with_cx` + module host scope, flushing `id`'s response buffer before returning
/// (including on error or termination so answers produced before the failure still go out).
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing batch state across a connection's pipelined loop"
)]
fn run_conn_requests<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    shared: &Shared,
    maybe: &Cell<bool>,
    threw: &Cell<bool>,
    id: u32,
    mut seq: u32,
    tick_now: std::time::Instant,
) -> JsResult<()> {
    let mut ran = 0usize;
    let mut next = None;
    while serve::begin(shared, id, seq, tick_now) {
        ran += 1;
        let step = (|| -> JsResult<()> {
            if let Some(p) = serve::dispatch(cx, k, shared, id, seq)? {
                drain(cx, k, Ticks::Pushed, maybe, threw)?;
                serve::settle_after_drain(cx, k, shared, id, seq, p)?;
            }
            drain(cx, k, Ticks::Pushed, maybe, threw)
        })();
        if let Err(t) = step {
            serve::flush(shared, id, None);
            return Err(t);
        }
        next = serve::after_turn(shared, id, tick_now);
        match next {
            Some(Next::Ready(s)) if ran < serve::BATCH_MAX && !serve::batch_full(shared) => {
                seq = s;
            }
            _ => break,
        }
    }
    if ran > 0 {
        serve::flush(shared, id, next);
    }
    Ok(())
}

/// The nextTick entries that a [`drain`] runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ticks {
    /// Each entry of `K.ticks`, also one that JS code wrote there.
    All,
    /// The entries of `process.nextTick` (a request turn): the list is read only after a push
    /// (`Shared::ticks_maybe`).
    Pushed,
}

impl TurnHost for VmHost<'_> {
    fn run_task(&mut self, task: Task) -> Turn {
        match task {
            // The timer of the HTTP servers: Rust only, so no drain. Only a server that ended
            // since the last one needs a turn.
            Task::Timer(id) if self.shared.serve.is_sweep(id) => {
                let gone = serve::sweep(&self.shared);
                if gone.is_empty() {
                    return Turn::Continue;
                }
                self.turn(|cx, k| serve::forget(cx, k, &gone))
            }
            Task::Timer(id) => {
                // A timer that runs once left the loop's table: its entry goes before the call.
                let release = !self.shared.lp.timer_live(id);
                self.turn(|cx, k| keep::call(cx, k, id, release))
            }
            Task::Immediate(id) => self.turn(|cx, k| keep::call(cx, k, id, true)),
            Task::Drain => self.turn(|_, _| Ok(())),
            Task::Io { handle, token } => {
                match self.requests_batch(&[Task::Io { handle, token }]) {
                    Some(Stop::Exit(s)) => Turn::Exit(s),
                    Some(Stop::Terminated) => Turn::Exit(EXIT_JS_ERROR),
                    _ => Turn::Continue,
                }
            }
            // Stage 4: no op and no handle posts these yet.
            Task::Completion { .. } | Task::Close(_) => Turn::Continue,
        }
    }

    fn run_io_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
        self.requests_batch(tasks)
    }

    fn waiters(&mut self) -> usize {
        self.iso.async_waiter_count()
    }

    /// The VM's own test: with `max` 0 it does not sleep, and it reads the terminate word
    /// without clearing it (the host recipe of `Isolate::block_for_async_waiters`).
    fn terminated(&mut self) -> bool {
        self.iso.block_for_async_waiters(std::time::Duration::ZERO)
    }

    /// Before POLL blocks: release any kept lazy-eval parse state at once (0 ms idle release).
    fn on_idle(&mut self) {
        ep9_frontend::release_kept();
    }
}
