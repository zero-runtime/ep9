//! The turn (lane L5 design 5.1, 5.3; H40 Decision rows 1 and 3): one callback from the loop
//! into JS, then the drain. Every turn runs inside `Isolate::with_cx` and the 3-hook module
//! host `Cx::with_module_text_host` (H40 rule 10), so `import()` of a JS, JSON or text module
//! works in every callback and job.
//!
//! ```text
//!  turn = with_cx(|cx| K = keep::of_global; with_module_text_host(resolve, load, text, |cx|
//!           callback(cx, K)?;                   a throw ─► the uncaught rule below
//!           drain(cx, K)))                      the nextTick list, then the checkpoint, until
//!                                               both are empty
//!         then: unhandled rejections ─► one more drain (its error dropped), report the first
//! ```
//!
//! [`drain`] holds the only call of `perform_microtask_checkpoint` in the crate (H40 rule 1).
//! The uncaught rule of stage 1 (node with no `uncaughtException` listener; the ep9 CLI for
//! turn 0):
//!
//! | Event | Result |
//! |---|---|
//! | the entry script or CommonJS entry throws | one drain in the same host form (the jobs it queued run; an error there is dropped), then status 1; no later turn |
//! | a later callback throws | status 1 at once: no drain, no later turn |
//! | a job or a tick throws in a drain | status 1 at once: the jobs behind it stay queued and never run |
//! | a rejection has no handler after a full drain | its report, status 1, no later turn |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::PathBuf;
use std::rc::Rc;

use ep9_bytecode::VerifiedUnit;
use ep9_vm::{Cx, Exception, Isolate, JsObject, JsResult, Local};

use crate::error::EXIT_JS_ERROR;
use crate::keep;
use crate::loop_::{Task, Turn, TurnHost};
use crate::module::{BOOT_NAME, EVAL_NAME, Hooks, ModuleId, WRAP_NAME, cjs};
use crate::state::Shared;

/// What turn 0 runs.
pub(crate) enum EntryJob {
    /// A classic script and its file name.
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

/// The drain: the nextTick list (each batch, until it stays empty), then a microtask
/// checkpoint (promise jobs, ClearKeptObjects, FinalizationRegistry cleanup: one VM call),
/// again until both are empty. The only checkpoint call of `ep9_rt`.
fn drain<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    loop {
        while keep::run_ticks(cx, k)? {}
        cx.perform_microtask_checkpoint()?;
        if !keep::ticks_pending(cx, k)? {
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

    /// Runs `f`, then the drain, inside `with_cx` and the 3-hook module host.
    fn in_host(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Result<(), Exception> {
        let hooks = Hooks::new(Rc::clone(&self.shared.loader));
        self.iso.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            let mut resolve = |r: &str, s: &str| hooks.resolve(r, s);
            let mut load = |n: &str| hooks.load(n);
            let mut text = |n: &str, t: &str| hooks.text(n, t);
            cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
                f(cx, k)?;
                drain(cx, k)
            })
        })
    }

    fn report(&self, e: &Exception) {
        self.shared.out.error_line(&uncaught_text(e));
    }

    /// A turn: `f`, the drain, then the unhandled rejections.
    fn turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        match self.in_host(f) {
            Ok(()) => self.after_drain(),
            Err(e) => {
                self.report(&e);
                Turn::Exit(EXIT_JS_ERROR)
            }
        }
    }

    /// The promises rejected with no handler after a full drain: report the first, status 1.
    /// Their reasons' ToString can queue jobs, so one more drain runs first (its error is
    /// dropped), inside the same host form.
    fn after_drain(&mut self) -> Turn {
        let rejections: Vec<Exception> = self.iso.take_unhandled_rejections();
        let Some(first) = rejections.first() else {
            return Turn::Continue;
        };
        let _ = self.in_host(|_, _| Ok(()));
        self.report(first);
        Turn::Exit(EXIT_JS_ERROR)
    }

    /// Turn 0 of a script or a CommonJS entry: `f` runs the body, then the drain.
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
            Ok(()) => self.after_drain(),
            Err(e) if ran || e.terminated => {
                self.report(&e);
                Turn::Exit(EXIT_JS_ERROR)
            }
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
            EntryJob::Eval { unit, id, cwd } => self.entry_body(|cx, k| {
                cjs::install_eval(cx, k, id, &cwd)?;
                cx.run_script(unit, EVAL_NAME)?;
                Ok(())
            }),
            EntryJob::Cjs { id, unit } => self.entry_body(|cx, k| cjs::run_main(cx, k, id, unit)),
            EntryJob::Module { boot } => self.turn(|cx, k| {
                let f = cx.run_script(boot, BOOT_NAME)?;
                let s = cx.new_string(WRAP_NAME)?;
                let p = cx.call(f, Local::undefined(), &[s.into()])?;
                keep::set_main(cx, k, p)
            }),
        }
    }
}

impl TurnHost for VmHost<'_> {
    fn run_task(&mut self, task: Task) -> Turn {
        match task {
            Task::Timer(id) => {
                // A timer that runs once left the loop's table: its entry goes before the call.
                let release = !self.shared.lp.timer_live(id);
                self.turn(|cx, k| keep::call(cx, k, id, release))
            }
            Task::Immediate(id) => self.turn(|cx, k| keep::call(cx, k, id, true)),
            Task::Drain => self.turn(|_, _| Ok(())),
            // Stage 4: no op and no handle posts these yet.
            Task::Completion { .. } | Task::Close(_) => Turn::Continue,
        }
    }

    fn waiters(&mut self) -> usize {
        self.iso.async_waiter_count()
    }

    /// The VM's own test: with `max` 0 it does not sleep, and it reads the terminate word
    /// without clearing it (the host recipe of `Isolate::block_for_async_waiters`).
    fn terminated(&mut self) -> bool {
        self.iso.block_for_async_waiters(std::time::Duration::ZERO)
    }
}
