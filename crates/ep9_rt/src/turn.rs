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
//!         then: unhandled rejections ─► the `unhandledRejection` listeners, else guard, and a
//!               drain, until none is left; with no `process`: one more drain (its error
//!               dropped), report the first
//!  Task::Immediate, Task::Signal: after a throw that a listener took, the drain comes after the next callback
//!           (node; `VmHost::immediate_turn`)
//!  Task::Io (an HTTP request: serve.rs) = the fetch handler, then the drain; a promise of the
//!           handler ─► after the drain its answer, then one more drain (both: Ticks::Pushed)
//!  Task::Wake (a message port) = one turn for each message (`VmHost::messages`); of a worker: one turn
//!           for each of its events (`VmHost::worker_events`)
//!  after a Task::Io or a turn that gave an answer: Isolate::request_ended, once for all its answers
//!           (the sampled tier asks how often a function runs in 1 request)
//!  guard(throw) = K.hooks.fatal(error, "uncaughtException") (node/process.rs):
//!                  an 'uncaughtException' listener took it ─► an empty immediate; the turn goes on
//!                  else ─► the 'exit' event (code 1), then the throw goes on
//! ```
//!
//! [`drain`] holds the only call of `perform_microtask_checkpoint` in the crate (H40 rule 1).
//! The uncaught rule (node's, stage 3; H40 rule 2):
//!
//! | Event | Result |
//! |---|---|
//! | a callback, a tick or a job throws, with an `uncaughtException` listener | the listener runs (origin `uncaughtException`); the ticks and jobs behind it run (behind an immediate: after the next one, which can be the empty one that node queues then) |
//! | the same with no listener | the `exit` event (code 1), the report, at once: nothing behind it runs. Status: the low 8 bits of `process.exitCode` (1 if it is not set), so an `exit` listener can change it (node's rule) |
//! | the CommonJS entry or `[eval]` code throws | as a callback (node: no drain; RT call R5) |
//! | the entry script of `--script` (the ep9 CLI form) throws | one drain in the same host form (the jobs it queued run; an error there is dropped), then status 1 |
//! | a rejection has no handler after a full drain, with an `unhandledRejection` listener (or one of `uncaughtException`: origin `unhandledRejection`) | the listener gets it, then a drain; the run goes on |
//! | the same with no listener | the `exit` event (code 1), its report; the status as for an uncaught error (status 1 after the `--script` entry turn, the ep9 CLI form) |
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
use crate::loop_::{SLOT, Stop, Task, Turn, TurnHost};
use crate::module::{BOOT_NAME, EVAL_NAME, Hooks, ModuleId, WRAP_NAME, cjs};
use crate::net::http::Next;
use crate::net::sock::Pass;
use crate::net::udp::UdpPass;
use crate::node::async_hooks;
use crate::node::async_hooks::scope::{self, Held};
use crate::node::{
    addon, dgram, last_calls, line, net, perf_hooks, process, timers, worker, worker_threads,
};
use crate::runtime::line::STDIN_NAME;
use crate::serve;
use crate::state::ExitState;
use crate::state::{self, Shared};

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
        /// `[eval]`, or `[stdin]`.
        name: &'static str,
        /// The text of stdin, for `process._eval`.
        code: String,
        /// `-p`: the value of the script goes to stdout at the end.
        print: bool,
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
    /// `--test`: the runner of `node:test` starts the files.
    Tests,
}

/// The product [`TurnHost`]: runs each task in JS.
pub(crate) struct VmHost<'a> {
    iso: &'a mut Isolate,
    shared: Rc<Shared>,
    /// The last turn left its drain to the next one ([`TurnHost::owes_drain`]).
    owes_drain: bool,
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
    let at = cx.thrown_at();
    let e = cx.catch_exception(t)?;
    match process::fatal(cx, k, e, "uncaughtException") {
        Ok(true) => {
            after_caught();
            scope::after_caught(cx)
        }
        Ok(false) => {
            process::show_uncaught(cx, e, Some(at))?;
            last_calls(cx, k)?;
            worker::uncaught(cx, k, e)?;
            Err(cx.throw(e))
        }
        Err(t) => {
            threw.set(true);
            Err(listener_threw(cx, k, t)?)
        }
    }
}

/// An `uncaughtException` listener took an error: node queues an empty immediate then
/// (`onGlobalUncaughtException`), behind those of the listener. So one more CHECK phase comes.
pub(crate) fn after_caught() {
    if let Some(rt) = state::current() {
        rt.lp.add_immediate(rt.lp.next_id());
    }
}

/// An `uncaughtException` listener threw `t`: in a worker its error goes to the parent.
fn listener_threw<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    t: ep9_vm::Throw,
) -> JsResult<ep9_vm::Throw> {
    let at = cx.thrown_at();
    let e = cx.catch_exception(t)?;
    process::show_uncaught(cx, e, Some(at))?;
    last_calls(cx, k)?;
    worker::uncaught(cx, k, e)?;
    // (the report has the code of an error of node then: `TypeError [ERR_X]: ..`)
    if let Some(o) = e
        .as_object()
        .filter(|_| cx.error_note(e).as_bool() == Some(true))
        && let Err(t) = cx.get(o, "stack")
    {
        cx.catch_exception(t)?;
    }
    Ok(cx.throw(e))
}

/// The drain: the nextTick list (each batch, until it stays empty), then a microtask
/// checkpoint (promise jobs, ClearKeptObjects, FinalizationRegistry cleanup: one VM call),
/// again until both are empty. A throw goes to [`guard`]; if a listener takes it, the ticks
/// and jobs behind it still run. The only checkpoint call of `ep9_rt`. With [`Ticks::Pushed`] it
/// does not read the list while `maybe` (`Shared::ticks_maybe`) is false.
///
/// In a worker the other jobs run also behind an error that ends it, with no tick (in node the main
/// thread ends inside the job, and a worker at the end of the checkpoint). Their errors are lost.
fn drain<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ticks: Ticks,
    maybe: &Cell<bool>,
    threw: &Cell<bool>,
) -> JsResult<()> {
    let read = || match ticks {
        Ticks::All => true,
        Ticks::Pushed => maybe.get(),
        Ticks::Jobs => false,
    };
    if scope::may_be_on() {
        state::with_current(|rt| scope::clean(cx, rt));
    }
    // The error that ends this worker.
    let mut last: Option<Local<'s>> = None;
    loop {
        while last.is_none() && read() {
            match keep::run_ticks(cx, k, maybe) {
                Ok(true) => {}
                Ok(false) => break,
                Err(t) => {
                    if let Some(rt) = state::current() {
                        rt.tick_threw.set(true);
                    }
                    guard(cx, k, t, threw)?;
                }
            }
        }
        if let Err(t) = cx.perform_microtask_checkpoint() {
            if last.is_some() {
                cx.catch_exception(t)?;
            } else if let Err(t) = guard(cx, k, t, threw) {
                if !state::current().is_some_and(|rt| rt.workers.is_worker()) {
                    return Err(t);
                }
                // (a termination goes on at once)
                last = Some(cx.catch_exception(t)?);
            }
            continue;
        }
        if let Some(e) = last {
            return Err(cx.throw(e));
        }
        if !read() || !keep::ticks_pending(cx, k)? {
            return Ok(());
        }
    }
}

/// The report of an uncaught exception: `file:line:col: Uncaught Name: message`, then the `at`
/// lines of the error's stack (the form of the ep9 CLI, `run.rs` `uncaught_text`). Two things of the
/// stack stand in it too: the `[code]` behind the name, and the lines that show the place of a text that
/// does not compile (`module/error.rs`), in front.
pub(crate) fn uncaught_text(e: &Exception) -> String {
    let stack = e.stack.as_deref().unwrap_or("");
    let top = stack.find("\n    at ").map_or(stack, |i| &stack[..i]);
    let (name, text) = e.message.split_once(": ").unwrap_or((&e.message, ""));
    let mut place = "";
    let mut head = e.message.as_str();
    // (a message can have lines that look like frames)
    let rest = stack.strip_prefix(head);
    let mut usual =
        stack.is_empty() || rest.is_some_and(|r| r.is_empty() || r.starts_with("\n    at "));
    if let Some(before) = top.strip_suffix(text).filter(|_| !text.is_empty()) {
        // `before` is `<the lines of the place>Name: ` or `Name [code]: `.
        let start = before.rfind('\n').map_or(0, |i| i + 1);
        let named = before[start..].strip_prefix(name);
        if named
            .is_some_and(|rest| rest == ": " || (rest.starts_with(" [") && rest.ends_with("]: ")))
        {
            (place, head) = top.split_at(start);
            usual = true;
        }
    }
    let mut s = match &e.location {
        Some(l) => format!("{place}{l}: Uncaught {head}"),
        None => format!("{place}Uncaught {head}"),
    };
    if !usual {
        // The program made this text (`Error.prepareStackTrace`, a write to `stack`): all of it.
        s.push('\n');
        s.push_str(stack);
        return s;
    }
    for line in stack.lines().filter(|l| l.trim_start().starts_with("at ")) {
        s.push('\n');
        s.push_str(line);
    }
    s
}

impl<'a> VmHost<'a> {
    pub(crate) fn new(iso: &'a mut Isolate, shared: Rc<Shared>) -> VmHost<'a> {
        VmHost {
            iso,
            shared,
            owes_drain: false,
        }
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

    /// The text of the error that ends the program, behind all that the program wrote before. (The parent
    /// of a worker has its error already: `worker::uncaught`.)
    fn report(&mut self, e: &Exception) {
        if self.shared.workers.is_worker() {
            return;
        }
        // (no JS of the program runs on this thread any more. On Windows a write can wait 9 s for a
        // processor while 30 workers spin)
        worker::ask_all(&self.shared);
        self.hand_over();
        crate::node::stdio::settle(&self.shared);
        let with_lines;
        let e = match self.shared.uncaught_lines.take() {
            Some(lines) if e.stack.is_none() => {
                let stack = Some(format!("{}{lines}", e.message));
                with_lines = Exception { stack, ..e.clone() };
                &with_lines
            }
            _ => e,
        };
        let mapped;
        let e = match self.shared.source_maps.error_at.take() {
            Some(at) => {
                mapped = Exception {
                    location: Some(at),
                    ..e.clone()
                };
                &mapped
            }
            None => e,
        };
        let place = self.shared.uncaught_place.take();
        let text = if self.shared.node.argv0.is_some() {
            let shown = self.shared.uncaught_shown.take();
            crate::runtime::line::uncaught_text(e, place.as_deref(), shown, &self.shared)
        } else {
            let text = uncaught_text(e);
            match &place {
                Some(place) => format!("{place}\n\n{text}"),
                None => text,
            }
        };
        self.shared.out.error_line(&text);
        crate::inspect::thrown(e, place.as_deref());
        if self.shared.node.on("--abort-on-uncaught-exception") {
            std::process::abort();
        }
    }

    /// The calls of `node:fs` that still wait are made ([`last_calls`]), and the texts that wait in the streams of
    /// the program go to the lists of the files ([`stdio::hand_over`]).
    ///
    /// [`stdio::hand_over`]: crate::node::stdio::hand_over
    pub(crate) fn hand_over(&mut self) {
        let _ = self.iso.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            // (its error stops no text)
            if let Err(t) = last_calls(cx, k) {
                cx.catch_exception(t)?;
            }
            crate::node::stdio::hand_over(cx, k)
        });
    }

    /// A turn that serves the client of the debugger, with no JS on the stack.
    pub(crate) fn serve_debugger(&mut self) -> Turn {
        self.turn(|cx, _| cx.debug_poll())
    }

    /// The end of a turn that threw: a `process.exit(n)` termination is status n with no
    /// report (RT call C1); any other error is reported. The status is 7 if the
    /// `uncaughtException` hook threw. Else, in a guarded turn (`node`), it is node's
    /// [`VmHost::error_status`]; in the `--script` entry turn and for a termination from
    /// another thread, 1.
    fn failed(&mut self, e: &Exception, threw: bool, node: bool) -> Turn {
        #[cfg(feature = "napi")]
        if e.terminated
            && let Some((e, threw)) = addon::take_fatal(self.iso, &self.shared.addons)
        {
            return self.failed(&e, threw, true);
        }
        if e.terminated
            && let Some(code) = self.shared.exit.stop.get()
        {
            return Turn::Exit(ExitState::status(code));
        }
        self.report(e);
        if threw {
            worker::listener_threw(&self.shared);
        }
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

    /// The turn of an immediate or of a signal: as [`VmHost::turn`], but after a throw that a listener took, the
    /// drain waits for the next callback, as in node.
    fn immediate_turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let shared = Rc::clone(&self.shared);
        let (threw, owes) = (Cell::new(false), Cell::new(false));
        let ran = self.host_with(false, None, &threw, |cx, k| match f(cx, k) {
            Ok(()) => drain(cx, k, Ticks::All, &shared.ticks_maybe, &threw),
            Err(t) => {
                guard(cx, k, t, &threw)?;
                owes.set(true);
                Ok(())
            }
        });
        self.owes_drain = owes.get();
        let turn = match ran {
            Ok(()) if self.owes_drain => Turn::Continue,
            Ok(()) => self.after_drain(true),
            Err(e) => self.failed(&e, threw.get(), true),
        };
        self.end_turn();
        turn
    }

    /// A turn: `f` (guarded), the drain, then the unhandled rejections.
    pub(crate) fn turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let threw = Cell::new(false);
        self.owes_drain = false;
        let turn = match self.host(true, &threw, f) {
            Ok(()) => self.after_drain(true),
            Err(e) => self.failed(&e, threw.get(), true),
        };
        self.end_turn();
        turn
    }

    /// The end of a turn or of a task of requests: its answers are at the kernel, and no JS runs. The
    /// one place that tells the VM of it: the heap can have its GC here, and the sampled tier learns that
    /// a request has ended.
    fn end_turn(&mut self) {
        self.iso.end_turn();
        if self.shared.perf.take_gc_probe_recheck() && self.shared.perf.has_active_probes() {
            let _ = self.iso.with_cx(|cx| {
                cx.clear_dead_stack();
                cx.collect_garbage();
                perf_hooks::sweep_probes(cx, &self.shared);
                Ok(())
            });
        } else if self.shared.perf.has_active_probes() {
            let _ = self.iso.with_cx(|cx| {
                perf_hooks::sweep_probes(cx, &self.shared);
                Ok(())
            });
        }
        addon::after_turn(self.iso, &self.shared.addons);
        if serve::take_over(&self.shared) {
            self.iso.request_ended();
        }
    }

    /// One request of [`VmHost::requests_batch`]: its handler, the drains, its unhandled rejections.
    ///
    /// Never in line: the frame holds the arguments of the handler (the body of the request) after the
    /// request is done. The GC between two turns ([`Isolate::end_turn`]) must not find them.
    #[inline(never)]
    fn request(&mut self, hooks: &Hooks, handle: u32, token: u32) -> Turn {
        let shared = Rc::clone(&self.shared);
        let maybe = &shared.ticks_maybe;
        let threw = Cell::new(false);
        let res = self.iso.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            let mut resolve = |r: &str, s: &str| hooks.resolve(r, s);
            let mut load = |n: &str| hooks.load(n);
            let mut text = |n: &str, t: &str| hooks.text(n, t);
            cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
                if let Some(p) = serve::dispatch(cx, &shared, handle, token)? {
                    drain(cx, k, Ticks::Pushed, maybe, &threw)?;
                    serve::settle_after_drain(cx, &shared, handle, token, p)?;
                }
                drain(cx, k, Ticks::Pushed, maybe, &threw)
            })
        });
        match res {
            Ok(()) => self.after_drain(true),
            Err(e) => self.failed(&e, threw.get(), true),
        }
    }

    /// Runs a batch of ready HTTP `Task::Io` tasks from one POLL pass, reusing shared batch setup
    /// (`Rc<Shared>` and module [`Hooks`]) across the batch while preserving per-request microtask
    /// drains, per-request unhandled-rejection checks (`after_drain`), termination checks, and
    /// prompt per-connection flushes (`serve::flush`, including on exit/termination so answers
    /// already buffered still reach the client).
    fn requests_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
        let shared = Rc::clone(&self.shared);
        let hooks = Hooks::new(Rc::clone(&shared.loader));
        for task in tasks {
            let Task::Io { handle, mut token } = *task else {
                continue;
            };
            let mut ran = 0usize;
            let mut next = None;
            loop {
                if self.terminated() {
                    if ran > 0 {
                        serve::flush(&shared, handle, None);
                    }
                    return Some(Stop::Terminated);
                }
                if !serve::begin(&shared, handle, token) {
                    break;
                }
                ran += 1;
                let turn = self.request(&hooks, handle, token);
                if let Turn::Exit(s) = turn {
                    serve::flush(&shared, handle, None);
                    return Some(Stop::Exit(s));
                }
                if self.terminated() {
                    serve::flush(&shared, handle, None);
                    return Some(Stop::Terminated);
                }
                next = serve::after_turn(&shared, handle);
                match next {
                    Some(Next::Ready(s))
                        if ran < serve::BATCH_MAX && !serve::batch_full(&shared) =>
                    {
                        token = s;
                    }
                    _ => break,
                }
            }
            if ran > 0 {
                serve::flush(&shared, handle, next);
                self.end_turn();
            }
        }
        None
    }

    /// The events of a socket of `node:net` in one POLL pass: a turn for each, as libuv calls back for each.
    fn socket(&mut self, id: u32) -> Turn {
        let shared = Rc::clone(&self.shared);
        let mut pass = Pass::default();
        while let Some(event) = shared.lp.sock_next(id, &mut pass) {
            shared.tick_threw.set(false);
            let mut turn = self.turn(|cx, k| net::deliver(cx, k, id, event));
            loop {
                match turn {
                    Turn::Continue if !self.terminated() => {}
                    end => return end,
                }
                // (a parser of node:http stops behind each part of a body: the ticks run there, and for the
                // parser a tick that throws is a throw of the listener)
                if !shared.http.has_rest() {
                    break;
                }
                let threw = shared.tick_threw.replace(false);
                turn = self.turn(|cx, k| crate::node::http::go_on(cx, k, threw));
            }
        }
        Turn::Continue
    }

    /// The events of the watched files: those of the watcher `id` from its thread, or those of the descriptor
    /// that all watchers have. A turn for each (node's `FSEventWrap::OnEvent`).
    fn watched(&mut self, id: Option<u32>) -> Turn {
        let shared = Rc::clone(&self.shared);
        let next = || match id {
            Some(id) => shared.watches.next_of(id),
            #[cfg(unix)]
            None => shared.watches.next(&shared.lp),
            #[cfg(not(unix))]
            None => None,
        };
        for _ in 0..crate::watch::PASS {
            let Some(event) = next() else {
                return Turn::Continue;
            };
            let source = Held::Handle(event.id);
            let turn = self
                .turn(|cx, k| scope::run_held(cx, source, |cx| crate::node::watched(cx, k, event)));
            match turn {
                Turn::Continue if !self.terminated() => {}
                end => return end,
            }
        }
        match id {
            Some(id) => shared.watches.again_of(id),
            #[cfg(unix)]
            None => shared.watches.again(&shared.lp),
            #[cfg(not(unix))]
            None => {}
        }
        Turn::Continue
    }

    /// The datagrams of a socket of `node:dgram` in one POLL pass, and the sends that waited: a turn for each.
    fn datagrams(&mut self, id: u32) -> Turn {
        let shared = Rc::clone(&self.shared);
        let mut pass = UdpPass::default();
        while let Some(event) = shared.lp.socks(|n| n.udp_next(id, &mut pass)) {
            match self.turn(|cx, k| dgram::deliver(cx, k, id, event)) {
                Turn::Continue if !self.terminated() => {}
                end => return end,
            }
        }
        Turn::Continue
    }

    /// The close callback of a socket of `node:net` or `node:dgram`, behind those of the requests that did not end.
    fn socket_closed(&mut self, id: u32) -> Turn {
        let shared = Rc::clone(&self.shared);
        let is_udp = shared.lp.socks(|n| n.is_udp(id));
        let more = Cell::new(true);
        while more.get() {
            let turn = self.turn(|cx, k| match is_udp {
                true => dgram::closed(cx, k, id, &more),
                false => net::closed(cx, k, id, &more),
            });
            match turn {
                Turn::Continue if !self.terminated() => {}
                end => return end,
            }
        }
        shared.lp.socks(|n| match is_udp {
            true => n.udp_forget(id),
            false => n.sock_forget(id),
        });
        Turn::Continue
    }

    /// The messages of the port `id` in one POLL (node's `MessagePort::OnMessage`): a turn for each.
    /// The rest waits for the next POLL after the limit, after a message that cannot be read, and after
    /// a tick that threw (a listener that throws does it in a tick) if the program goes on.
    fn messages(&mut self, id: u32) -> Turn {
        let shared = Rc::clone(&self.shared);
        for _ in 0..worker_threads::limit(&shared, id) {
            if self.terminated() {
                return Turn::Continue;
            }
            let Some(message) = worker_threads::next(&shared, id) else {
                return Turn::Continue;
            };
            let failed = Cell::new(false);
            shared.tick_threw.set(false);
            let turn = self.turn(|cx, k| worker_threads::deliver(cx, k, id, &message, &failed));
            if turn != Turn::Continue {
                return turn;
            }
            if failed.get() || shared.tick_threw.get() {
                break;
            }
        }
        worker_threads::again(&shared, id);
        Turn::Continue
    }

    /// The calls of a thread-safe function or the ends of async work, each in a turn of its own.
    #[cfg(feature = "napi")]
    fn addon_jobs(&mut self, id: u32) -> Turn {
        for _ in 0..addon::MOST {
            if self.terminated() {
                return Turn::Continue;
            }
            let Some(job) = addon::next(id) else {
                return Turn::Continue;
            };
            let turn = self.turn(|cx, _| addon::run(cx, job));
            if turn != Turn::Continue {
                return turn;
            }
        }
        addon::again(id);
        Turn::Continue
    }

    /// The events of the worker with the handle `id`, a turn for each: what it wrote and told, and for `end` one error
    /// or its end behind them.
    fn worker_events(&mut self, id: u32, end: bool) -> Turn {
        // (a worker that writes on and on does not hold the loop)
        let most = worker::waiting(&self.shared, id);
        for _ in 0..most {
            let Some(work) = worker::take(&self.shared, id, end) else {
                return Turn::Continue;
            };
            let last = work.is_end();
            match self.turn(|cx, k| worker::deliver(cx, k, id, &work)) {
                Turn::Continue if last => break,
                Turn::Continue => {}
                stop => return stop,
            }
        }
        worker::later(&self.shared, id);
        Turn::Continue
    }

    /// What other threads have sent to this runtime, a turn for each.
    fn thread_events(&mut self) -> Turn {
        for d in worker::threads::take(&self.shared) {
            match self.turn(|cx, k| worker::threads::received(cx, k, d)) {
                Turn::Continue => {}
                stop => return stop,
            }
        }
        Turn::Continue
    }

    /// The last turn of a run: `f` (the `exit` event), guarded, with no drain after it. In a worker the
    /// jobs run, but no tick, and a rejection with no handler goes to the parent (node).
    pub(crate) fn last_turn(
        &mut self,
        f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
    ) -> Turn {
        let threw = Cell::new(false);
        let jobs = self.shared.workers.is_worker().then_some(Ticks::Jobs);
        match self.host_with(true, jobs, &threw, f) {
            Ok(()) if jobs.is_some() => self.after_drain(true),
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

    /// The promises rejected with no handler after a full drain. In a guarded turn (`node`) of a
    /// program that uses `process`, the listeners get them ([`VmHost::offer_rejections`]), then
    /// a drain runs, and so on until none is left.
    fn after_drain(&mut self, node: bool) -> Turn {
        while self.iso.has_unhandled_rejections() {
            let (made, threw) = (Cell::new(false), Cell::new(false));
            if !node {
                return self.report_rejections(node);
            }
            match self.offer_rejections(&made, &threw) {
                Err(e) => return self.failed(&e, threw.get(), node),
                Ok(()) if made.get() => {}
                Ok(()) => return self.report_rejections(node),
            }
        }
        Turn::Continue
    }

    /// node's `processPromiseRejections`: each rejected promise that has no handler goes to the
    /// `unhandledRejection` listeners; if there is none, its reason is an uncaught error of the
    /// origin `unhandledRejection` (`K.hooks.fatal`). The promise of a module entry goes there at
    /// once, before the others. If no listener takes one, its reason is thrown (after the `exit`
    /// event). `made` is set if `process` is made: with no `process` no listener can exist, and
    /// this does nothing.
    ///
    /// One step is not node's: after a listener that throws, the rejections behind it come at
    /// once. node keeps them for its next callback, and drops them if none comes.
    fn offer_rejections(&mut self, made: &Cell<bool>, threw: &Cell<bool>) -> Result<(), Exception> {
        let worker = self.shared.workers.is_worker();
        self.host(false, threw, |cx, k| {
            if !process::made(cx, k)? {
                let mode = state::current().is_some_and(|rt| {
                    let mode = rt.node.text("--unhandled-rejections");
                    // (the report of node's command line is made with `process`)
                    rt.node.argv0.is_some() || mode.is_some_and(|m| m != "throw")
                });
                if !worker && !mode {
                    return Ok(());
                }
                // (the parent of a worker gets the error in the same way as from a throw)
                crate::node::get(cx, k, "node:process")?;
            }
            made.set(true);
            let list = cx.take_rejected_with_contexts()?;
            let len = cx.get(list, "length")?.as_number().unwrap_or(0.0) as u64;
            for main in [true, false] {
                for i in (0..len).step_by(3) {
                    let (p, reason) = (cx.get_index(list, i)?, cx.get_index(list, i + 1)?);
                    let context = cx.get_index(list, i + 2)?;
                    // (a listener can give a later promise of the list a handler: it comes all the
                    // same, as in node)
                    if keep::is_main(cx, k, p)? != main {
                        continue;
                    }
                    // (a listener sees the async context of the rejection)
                    cx.swap_async_context(context);
                    let error = match main {
                        true => Some(reason),
                        false => match process::rejected(cx, k, reason, p) {
                            Ok(error) => error,
                            Err(t) => {
                                guard(cx, k, t, threw)?;
                                None
                            }
                        },
                    };
                    let Some(error) = error else { continue };
                    match process::fatal(cx, k, error, "unhandledRejection") {
                        Ok(true) => after_caught(),
                        Ok(false) => {
                            process::show_uncaught(cx, error, None)?;
                            last_calls(cx, k)?;
                            worker::uncaught(cx, k, error)?;
                            return Err(cx.throw(reason));
                        }
                        Err(t) => {
                            threw.set(true);
                            return Err(listener_threw(cx, k, t)?);
                        }
                    }
                    if !main {
                        process::rejected_strict(cx, k, reason, p)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// The report of the first rejected promise with no handler: the `exit` event (code 1), then
    /// its text. The status is node's [`VmHost::error_status`] with `node` (a guarded turn), else
    /// 1 (the `--script` entry turn, the ep9 CLI form). Their reasons' ToString can queue jobs, so
    /// one more drain runs first (its error is dropped), inside the same host form.
    /// An `exit` listener that throws here ends the event; node drops its error too. No drain
    /// runs after the event: a job or a tick that an `exit` listener queues does not run, as in
    /// node (M: node 24.22.1, a job that sets `process.exitCode = 9` in an `exit` listener after
    /// `Promise.reject(...)` does not run; the status is 1).
    fn report_rejections(&mut self, node: bool) -> Turn {
        // (no drain: in node no job runs between this read and the end)
        let read = self.host_with(false, None, &Cell::new(false), |cx, _| {
            match cx.first_rejected_reason() {
                Some(reason) => process::read_for_report(cx, reason),
                None => Ok(()),
            }
        });
        if let Err(e) = read
            && e.terminated
            && let Some(code) = self.shared.exit.stop.get()
        {
            return Turn::Exit(ExitState::status(code));
        }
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
            last_calls(cx, k)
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
                state::with_current(|rt| rt.hooks.enter_main());
                cx.run_script(unit, &file)?;
                scope::leave_main();
                Ok(())
            }),
            EntryJob::Eval {
                unit,
                id,
                cwd,
                name,
                code,
                print,
            } => {
                let worker = self.shared.workers.is_worker();
                self.turn(|cx, k| {
                    state::with_current(|rt| rt.hooks.enter_main());
                    let name = if worker { worker::EVAL_NAME } else { name };
                    if name == EVAL_NAME {
                        line::name_modules(cx)?;
                    }
                    if name == STDIN_NAME {
                        line::name_text(cx, k, &code)?;
                    }
                    cjs::install_eval(cx, k, id, &cwd, name)?;
                    let r = cx.run_script(unit, name);
                    let value = *r.as_ref().unwrap_or(&Local::undefined());
                    worker::entry_ran(cx, k, r.map(|_| ()))?;
                    if print {
                        line::print_at_end(cx, k, value)?;
                    }
                    scope::leave_main();
                    Ok(())
                })
            }
            EntryJob::Cjs { id, unit } => self.turn(|cx, k| {
                state::with_current(|rt| rt.hooks.enter_main());
                let r = cjs::run_main(cx, k, id, unit);
                worker::entry_ran(cx, k, r)?;
                scope::leave_main();
                Ok(())
            }),
            EntryJob::Tests => self.turn(|cx, k| {
                state::with_current(|rt| rt.hooks.enter_main());
                crate::node::test_runner::main(cx, k)?;
                scope::leave_main();
                Ok(())
            }),
            EntryJob::Module { boot } => self.turn(|cx, k| {
                let f = cx.run_script(boot, BOOT_NAME)?;
                let s = cx.new_string(WRAP_NAME)?;
                let p = cx.call(f, Local::undefined(), &[s.into()])?;
                keep::set_main(cx, k, p)
            }),
        }
    }
}

/// The nextTick entries that a [`drain`] runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ticks {
    /// Each entry of `K.ticks`, also one that JS code wrote there.
    All,
    /// The entries of `process.nextTick` (a request turn): the list is read only after a push
    /// (`Shared::ticks_maybe`).
    Pushed,
    /// No entry: only the jobs run.
    Jobs,
}

impl TurnHost for VmHost<'_> {
    fn run_task(&mut self, task: Task) -> Turn {
        match task {
            // The timer of the HTTP servers: Rust only, so no drain. Only a server that ended
            // since the last one needs a turn.
            Task::Timer(id) if self.shared.serve.is_sweep(id) => {
                if !serve::sweep(&self.shared) {
                    return Turn::Continue;
                }
                self.turn(|cx, _| serve::forget(cx))
            }
            Task::Timer(id) => self.immediate_turn(|cx, k| timers::run_timer(cx, k, id)),
            Task::Immediate(id) if id & SLOT == 0 => {
                if self.shared.hooks.counts.takes(id) {
                    let shared = Rc::clone(&self.shared);
                    return self.turn(|cx, _| async_hooks::run_destroyed(cx, &shared));
                }
                if addon::drains(&self.shared.addons, id) {
                    return self.turn(|cx, _| addon::drain(cx));
                }
                self.turn(|_, _| Ok(()))
            }
            Task::Immediate(id) => self.immediate_turn(|cx, k| timers::run_immediate(cx, k, id)),
            Task::Drain => self.turn(|_, _| Ok(())),
            Task::Io { handle, token } => {
                match self.requests_batch(&[Task::Io { handle, token }]) {
                    Some(Stop::Exit(s)) => Turn::Exit(s),
                    _ => Turn::Continue,
                }
            }
            // A step of an operation of `node:fs` (`node/fs/work.rs`).
            Task::Completion { op, .. } => self.turn(|cx, k| keep::call(cx, k, op, true)),
            #[cfg(feature = "napi")]
            Task::Wake(id) if self.shared.addons.has(id) => self.addon_jobs(id),
            #[cfg(feature = "napi")]
            Task::Close(id) if self.shared.addons.has(id) => {
                match addon::closed(&self.shared.addons, id) {
                    Some(job) => self.turn(|cx, _| addon::run(cx, job)),
                    None => Turn::Continue,
                }
            }
            // (a worker, a port, a child and its streams have handles; no number is used twice)
            Task::Wake(id) if self.shared.workers.has(id) => self.worker_events(id, false),
            Task::First(id) => self.worker_events(id, true),
            Task::Wake(id) if worker::threads::is_control(&self.shared, id) => self.thread_events(),
            Task::Close(id) if self.shared.workers.has(id) => {
                worker::closed(&self.shared, id);
                Turn::Continue
            }
            Task::Wake(id) if self.shared.watches.has(id) => self.watched(Some(id)),
            #[cfg(unix)]
            Task::Files => self.watched(None),
            Task::Wake(id) => self.messages(id),
            Task::End(id) => {
                let shared = Rc::clone(&self.shared);
                self.turn(|cx, k| {
                    scope::run_held(cx, Held::Handle(id), |cx| {
                        crate::node::child::end_turn(cx, k, &shared, id)
                    })
                })
            }
            // (node calls nothing at the end of the handle of a watcher)
            Task::Close(id) if self.shared.watches.closed(id) => Turn::Continue,
            // (node calls nothing at the end of the handle of a signal)
            Task::Close(id) if self.shared.signals.closed(id) => Turn::Continue,
            // (only a port may get to `closed`)
            Task::Close(id) => {
                let shared = Rc::clone(&self.shared);
                if worker_threads::end_port(&shared, id) {
                    self.turn(|cx, k| worker_threads::closed(cx, k, id))
                } else {
                    self.turn(|cx, _| crate::node::child::close_turn(cx, id))
                }
            }
            Task::Net(id) => self.socket(id),
            Task::Udp(id) => self.datagrams(id),
            Task::NetClosed(id) => self.socket_closed(id),
            Task::Signal(id) => {
                self.shared.signals.taken(id);
                self.immediate_turn(|cx, k| crate::node::signals::deliver(cx, k, id))
            }
            Task::Stream => match crate::node::stdio::take_event(&self.shared) {
                Some(e) => self.turn(|cx, k| crate::node::stdio::deliver(cx, k, e)),
                None => Turn::Continue,
            },
        }
    }

    fn run_io_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
        self.requests_batch(tasks)
    }

    fn owes_drain(&self) -> bool {
        self.owes_drain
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

    fn trim_due(&mut self) -> bool {
        self.iso.idle_trim_due()
    }

    fn trim(&mut self) -> bool {
        if self.shared.serve.request_waits() {
            return false;
        }
        self.iso.trim_idle();
        if self.shared.perf.has_active_probes() {
            let _ = self.iso.with_cx(|cx| {
                perf_hooks::sweep_probes(cx, &self.shared);
                Ok(())
            });
        }
        true
    }

    fn polled(&mut self) -> Turn {
        match self.shared.inspect.get() {
            Some(inspector) if inspector.has_items() => self.serve_debugger(),
            _ if self.shared.perf.hears_gc() => self.turn(perf_hooks::take_gcs),
            _ => Turn::Continue,
        }
    }
}
