//! The signals of `process.on("SIGINT")` and `process.kill` (node: `signal_wrap.cc`,
//! `node_process_methods.cc`), on `ep9_platform::signal`.
//!
//! ```text
//!  node/process.rs: the first listener of a signal ─► watchSignal(number) ─► a handle of the loop with no
//!                  reference, and a watch of ep9_platform
//!     a signal ─► the handler of the system ─► the queue of ep9_platform ─► its thread, or the loop before
//!                 POLL ─► a mark of the handle ─► Task::Signal ─► one turn: hooks.signal(id) emits the event
//!  the last listener goes ─► n.unwatchSignal(id): what the signal did before is back at once; the handle
//!                  closes, and the signals that wait for it are gone
//! ```
//!
//! No listener keeps the loop alive, and a signal ends each kind of wait of the loop. A signal that comes in a
//! long turn of JS waits for the end of the turn.
//!
//! **The end of the program.** The watches stay until the end of the process (a host: until the drop of the
//! runtime), so a second SIGTERM does not change the status of a program that is about to end. But the end can
//! wait 10 seconds for a reader that takes nothing (`stdio.rs`, `fs/work.rs`): a SIGINT, SIGTERM, SIGHUP, SIGQUIT or
//! SIGBREAK for a listener makes this wait short ([`EndWait`]).
//!
//! **Workers.** Signals belong to the main thread, as in node: in a worker a listener is taken and never called.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use ep9_platform::signal::{self, SIGNALS, Watch};
use ep9_vm::{Args, Cx, ErrorKind, HostTable, JsObject, JsResult, Local, PropAttrs};

use super::async_hooks::scope::{self, Held};
use super::{shared, uv};
use crate::keep;
use crate::loop_::{Loop, Source};

/// The most signals that wait for one listener; more are lost. libuv: 4,096 for all, the room of its pipe; on
/// Windows a second one is the same event.
const MOST: u32 = if cfg!(windows) { 1 } else { 4096 };

/// The signals that somebody sends who wants the end of the program. (Not the new size of a terminal, the end of a
/// child, or a signal that means what the program says.)
const WANT_THE_END: [&str; 5] = ["SIGINT", "SIGTERM", "SIGHUP", "SIGQUIT", "SIGBREAK"];

/// The signals that a program listens to.
#[derive(Default)]
pub(crate) struct State {
    /// By the number of the handle. `None`: the listener is gone, and the handle closes.
    open: RefCell<BTreeMap<u32, Option<Listener>>>,
    /// A signal of [`WANT_THE_END`] came for a listener.
    came: Arc<AtomicBool>,
    /// [`State::end_waits`] was called, and no signal had its turn since then.
    ending: Cell<bool>,
    /// The watch of `util.setTraceSigInt(true)`.
    trace: RefCell<Option<Watch>>,
}

struct Listener {
    /// (its drop puts back what the signal did before)
    _watch: Watch,
    /// The signals that wait for their turn.
    waits: Arc<AtomicU32>,
}

impl State {
    /// A listener for the signal `sig`: the number of its handle. `None`: the loop has no number left.
    fn watch(&self, lp: &Loop, sig: i32) -> std::io::Result<Option<u32>> {
        let Some((id, mark)) = lp.open_handle() else {
            return Ok(None);
        };
        lp.set_handle_ref(id, false);
        let waits = Arc::new(AtomicU32::new(0));
        let (more, came) = (Arc::clone(&waits), Arc::clone(&self.came));
        let ends = (SIGNALS.iter()).any(|(name, n)| *n == sig && WANT_THE_END.contains(name));
        let action = move |_| {
            if ends {
                came.store(true, Ordering::Release);
            }
            let room = |n| (n < MOST).then_some(n + 1);
            if (more.try_update(Ordering::AcqRel, Ordering::Acquire, room)).is_ok() {
                mark.send_from(Source::Signal);
            }
        };
        let watch = signal::watch(sig, Arc::new(action));
        let (listener, r) = match watch {
            Ok(_watch) => (Some(Listener { _watch, waits }), Ok(Some(id))),
            Err(e) => {
                lp.close_handle(id);
                (None, Err(e))
            }
        };
        self.open.borrow_mut().insert(id, listener);
        r
    }

    /// The listener of the handle `id` goes.
    fn unwatch(&self, lp: &Loop, id: u32) {
        let old = self.open.borrow_mut().get_mut(&id).and_then(Option::take);
        if let Some(old) = old {
            // (first its end: a signal that waits is a mark of the handle then, and the handle closes behind it)
            drop(old);
            lp.close_handle(id);
        }
    }

    /// A signal of the handle `id` gets its turn.
    pub(crate) fn taken(&self, id: u32) {
        self.ending.set(false);
        if let Some(Some(l)) = self.open.borrow().get(&id) {
            l.waits.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// The handle `id` has closed. False: it is none of a signal.
    pub(crate) fn closed(&self, id: u32) -> bool {
        self.open.borrow_mut().remove(&id).is_some()
    }

    /// The end of the runtime: each signal does again what it did before.
    pub(crate) fn end(&self) {
        self.open.take();
        self.trace.take();
    }

    /// The end of the program waits for a reader, maybe not for the first time.
    pub(crate) fn end_waits(&self) -> EndWait {
        if !self.ending.replace(true) {
            self.came.store(false, Ordering::Release);
        }
        EndWait(Arc::clone(&self.came))
    }
}

/// How long the end of the program waits for a reader that takes nothing.
#[derive(Clone, Default)]
pub(crate) struct EndWait(Arc<AtomicBool>);

impl EndWait {
    /// `long`, or a quarter of a second if a signal of [`WANT_THE_END`] has come since [`State::end_waits`]: nobody
    /// will hear it any more. (A reader that takes something still gets all of it.)
    pub(crate) fn limit(&self, long: Duration) -> Duration {
        match self.0.load(Ordering::Acquire) {
            true => long.min(Duration::from_millis(250)),
            false => long,
        }
    }
}

/// Looks up a signal name (`"SIGINT"`) in the platform's signal table.
pub(super) fn lookup(name: &str) -> Option<i32> {
    SIGNALS.iter().find(|&&(n, _)| n == name).map(|&(_, v)| v)
}

/// The names of `os.constants.signals`.
pub(super) fn names() -> Vec<&'static str> {
    SIGNALS.iter().map(|&(name, _)| name).collect()
}

fn signals_table(t: &mut HostTable) {
    let fixed = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };
    for &(name, n) in SIGNALS {
        t.number(name, f64::from(n)).attrs(fixed);
    }
}

/// `os.constants.signals`: a frozen object with no prototype (built via `HostTable`).
#[inline(never)]
pub(super) fn frozen_table<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    cx.define_host_members(o, signals_table, Local::undefined())?;
    cx.prevent_extensions(o)?;
    Ok(o)
}

/// Watches `number`: returns the handle id (`>= 1`), 0 in a worker, or a negative libuv errno.
pub(super) fn watch_signal(cx: &mut Cx<'_>, number: i32) -> JsResult<i64> {
    let rt = shared(cx)?;
    if rt.workers.is_worker() {
        return Ok(0);
    }
    match rt.signals.watch(&rt.lp, number) {
        Ok(Some(id)) => {
            scope::hold(cx, Held::Handle(id), "SIGNALWRAP", Local::undefined())?;
            Ok(i64::from(id))
        }
        Ok(None) => Err(cx.throw_error(ErrorKind::RangeError, "ep9_rt: no number is left")),
        Err(e) => Ok(i64::from(uv::of(&e).1)),
    }
}

/// `util.setTraceSigInt(on)`: with `on`, a SIGINT writes node's line to stderr and ends the process, also in the middle
/// of a long turn. Not as in node: the stack of the code that runs is not behind the line.
pub(super) fn trace_sigint(cx: &mut Cx<'_>, on: bool) -> JsResult<()> {
    let rt = shared(cx)?;
    let number = lookup("SIGINT").filter(|_| on);
    let action = |_| {
        eprintln!("KEYBOARD_INTERRUPT: Script execution was interrupted by `SIGINT`");
        // (what a shell shows for a process that a SIGINT ended)
        std::process::exit(130);
    };
    let watch = number.and_then(|n| signal::watch(n, Arc::new(action)).ok());
    rt.signals.trace.replace(watch);
    Ok(())
}

/// Stops watching signal handle `id`.
pub(super) fn unwatch_signal(cx: &mut Cx<'_>, id: u32) -> JsResult<()> {
    let rt = shared(cx)?;
    rt.signals.unwatch(&rt.lp, id);
    scope::let_go(cx, Held::Handle(id));
    Ok(())
}

/// Sends `sig` to `pid`: returns 0 or a negative libuv errno.
pub(super) fn kill_raw(rt: &crate::state::Shared, pid: i32, sig: i32) -> i32 {
    // It may end this process: what `print` wrote goes out first.
    rt.out.flush();
    match signal::kill(pid, sig) {
        Ok(()) => 0,
        Err(e) => uv::of(&e).1,
    }
}

/// The turn of one signal.
pub(crate) fn deliver<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<()> {
    if let Some(f) = keep::hook(cx, k, "signal")? {
        let id_v = Local::number(f64::from(id));
        scope::run_held(cx, Held::Handle(id), |cx| {
            cx.call(f, Local::undefined(), &[id_v])
        })?;
    }
    Ok(())
}

/// `process._kill(pid, signal)`: 0, or node's `errno`.
pub(super) fn kill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let (pid, sig) = (cx.to_int32(args.get(0))?, cx.to_int32(args.get(1))?);
    Ok(Local::int32(kill_raw(&rt, pid, sig)))
}

/// `process.abort()`: ends the process with SIGABRT (Windows: the status 134). node writes the 2 stacks
/// first; here is only the text of what happened.
pub(super) fn abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    rt.out.flush();
    rt.out.error_line("process.abort() was called");
    signal::abort()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::{Arc, Mutex};

    use ep9_platform::signal::watched;

    use crate::{Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    /// A library host has its own signals: ep9 takes one only while its program listens (or while a terminal is in
    /// raw mode), and at the latest the drop of the runtime gives it back. (What "give back" means: the tests of
    /// `ep9_platform::signal`.)
    #[test]
    fn the_host_gets_its_signals_back() {
        // SIGWINCH: 28 on every system, and it does nothing by default.
        const WINCH: i32 = 28;
        let run = |code: &str| {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::default();
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Script,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                ..RuntimeOptions::default()
            };
            let thread = std::thread::Builder::new().stack_size(64 << 20);
            let watches = thread.spawn(move || {
                let mut rt = Runtime::new(opts).expect("a runtime");
                assert!(!watched(WINCH), "before the run");
                assert_eq!(rt.run_main(), 0);
                let after = watched(WINCH);
                drop(rt);
                (after, watched(WINCH))
            });
            let watches = watches.expect("a thread").join().expect("a run");
            let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
            (watches, out)
        };
        let none = ((false, false), "end\n".to_owned());
        assert_eq!(run("process; print('end')"), none);
        let on = "const f = () => {}; process.on('SIGWINCH', f);";
        let kept = ((true, false), "end\n".to_owned());
        assert_eq!(run(&format!("{on} print('end')")), kept);
        let off = "process.off('SIGWINCH', f);";
        assert_eq!(run(&format!("{on} {off} print('end')")), none);
        // (many listeners that come and go use up no number of the loop)
        let many = "for (let i = 0; i < 2e4; i++) { process.on('SIGWINCH', f); process.off('SIGWINCH', f); }";
        assert_eq!(run(&format!("{on} {off} {many} print('end')")), none);
    }
}
