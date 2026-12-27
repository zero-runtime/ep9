//! Handlers of signals: who watches which one, and the way from the handler to a loop.
//!
//! ```text
//!  watch(sig, f) ─► the first watcher of sig sets the handler of ep9 and keeps the action that was there
//!
//!  Linux, macOS   handler (any thread, at any instruction): the number and the newest watcher of this moment
//!                 into QUEUE, one byte into a pipe
//!                   ├─► the thread "ep9-signals" waits on the pipe ─► dispatch()
//!                   └─► a loop calls dispatch() before it looks at its events, so a signal that the program
//!                       sent to itself is there at once, not when the thread gets its turn
//!  Windows        Ctrl+C, Ctrl+Break, close: the system calls the handler on a thread of its own;
//!                 the size of the console: a thread asks for it while SIGWINCH is watched
//!
//!  dispatch()     takes the numbers out of QUEUE in their order ─► f of each watcher that was there when the
//!                 signal came (it marks its loop). Nobody watched it then ─► it does what it did before ep9
//!  drop(Watch)    the last watcher of sig puts the old action back: the one of the host. In a process that is
//!                 all ours (own_process) an action "ignore" becomes the default action, as in libuv
//!  before_end(f)  Linux, macOS: while the guard lives, a SIGINT or SIGTERM that nobody watches takes the
//!                 same way: f runs on an ordinary thread, then the signal ends the process
//! ```
//!
//! The handler does only what is allowed in one: atomics that need no lock, `write`, and `signal`. The statics
//! hold no state of an isolate: signals belong to the process, and each watcher gets the number of the signal.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

use super::sys;

/// What a watcher does with a signal: it runs on the thread that calls [`dispatch`], so it must be short, and it
/// must not make or end a watch.
pub type Action = Arc<dyn Fn(i32) + Send + Sync>;

struct Watcher {
    id: u64,
    sig: i32,
    action: Action,
    /// The thread that made it.
    thread: ThreadId,
    /// That thread had the signal blocked, and blocks it again when its last watch of the signal goes.
    blocked: bool,
}

struct Watchers {
    next: u64,
    list: Vec<Watcher>,
    /// The guards of [`before_end`].
    ends: Vec<(u64, fn())>,
    /// The signals that have the handler of ep9, each with what was there before.
    old: Vec<(i32, sys::watch::Old)>,
}

static WATCHERS: Mutex<Watchers> = Mutex::new(Watchers {
    next: 0,
    list: Vec::new(),
    ends: Vec::new(),
    old: Vec::new(),
});

/// [`own_process`]
static OWN: AtomicBool = AtomicBool::new(false);

fn watchers() -> MutexGuard<'static, Watchers> {
    WATCHERS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Watchers {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn watched(&self, sig: i32) -> bool {
        self.list.iter().any(|x| x.sig == sig)
    }

    /// The function of [`before_end`] for `sig`: only if the signal would end the process. (The handler of ep9 is
    /// there for a signal that nobody watches only if this gives one.)
    fn end(&self, sig: i32) -> Option<fn()> {
        let old = self.old.iter().find(|o| o.0 == sig)?;
        let (_, f) = self.ends.last()?;
        (sys::watch::ENDS.contains(&sig) && old.1.is_default()).then_some(*f)
    }

    /// Sets the handler of ep9 if `sig` does not have it.
    fn take(&mut self, sig: i32) -> io::Result<()> {
        if !self.old.iter().any(|o| o.0 == sig) {
            self.old.push((sig, sys::watch::start(sig)?));
        }
        Ok(())
    }

    /// Nobody may need the handler of `sig` any more: then the old action comes back.
    fn leave(&mut self, sig: i32) {
        if self.watched(sig) {
            return;
        }
        match self.end(sig) {
            Some(_) => newest(sig, 0),
            None => self.put_back(sig),
        }
    }

    fn put_back(&mut self, sig: i32) {
        if let Some(i) = self.old.iter().position(|o| o.0 == sig) {
            let (_, old) = self.old.swap_remove(i);
            sys::watch::stop(sig, &old, OWN.load(Ordering::Relaxed));
        }
    }
}

/// This process belongs to the program that ep9 runs (the command line), not to a host: after the last watcher
/// of a signal that the parent has switched off (`nohup`), it ends the process, as in node.
pub fn own_process() {
    OWN.store(true, Ordering::Relaxed);
}

/// A watcher of a signal; its drop ends it.
#[derive(Debug)]
pub struct Watch {
    id: u64,
    sig: i32,
}

/// Calls `action` for each signal `sig` that the process gets, in place of what the signal does now. The error
/// of the system for a number that has no handler (`SIGKILL`). Drop the watch on the thread that made it: that
/// thread takes the signal also if the host has blocked it, and blocks it again at the end.
pub fn watch(sig: i32, action: Action) -> io::Result<Watch> {
    // Before each change: the signals that came until now are for those who watch until now.
    dispatch();
    let mut w = watchers();
    let id = w.id();
    // (before the handler is there, so no signal is without a watcher; `deliver` waits for the lock)
    newest(sig, id);
    w.take(sig)?;
    w.list.push(Watcher {
        id,
        sig,
        action,
        thread: std::thread::current().id(),
        blocked: sys::watch::unblock(sig),
    });
    Ok(Watch { id, sig })
}

/// True if a watcher takes `sig`: then it does not end the process.
pub fn watched(sig: i32) -> bool {
    watchers().watched(sig)
}

impl Drop for Watch {
    fn drop(&mut self) {
        dispatch();
        let mut w = watchers();
        if let Some(i) = w.list.iter().position(|x| x.id == self.id) {
            let gone = w.list.remove(i);
            let same = |x: &&mut Watcher| x.sig == gone.sig && x.thread == gone.thread;
            match w.list.iter_mut().find(same) {
                Some(other) => other.blocked |= gone.blocked,
                None if gone.blocked => sys::watch::block(gone.sig),
                None => {}
            }
        }
        w.leave(self.sig);
    }
}

/// A guard of [`before_end`]; its drop ends it.
#[derive(Debug)]
pub struct BeforeEnd {
    id: u64,
}

/// While the guard lives, `f` runs before a SIGINT or a SIGTERM that nobody watches ends the process (the
/// terminal gets its first mode back). Not for a signal that has a handler of the host, and not on Windows.
/// The error of the system if it gives no pipe or no thread for them: then there is no guard.
///
/// `f` runs under the lock of the watchers: it must call nothing of this module and start no child.
pub fn before_end(f: fn()) -> io::Result<BeforeEnd> {
    let mut w = watchers();
    let id = w.id();
    w.ends.push((id, f));
    let mut r = Ok(());
    for &sig in sys::watch::ENDS {
        if r.is_ok() && !w.watched(sig) && sys::watch::is_default(sig) {
            newest(sig, 0);
            r = w.take(sig);
            // (the host can have set a handler after the question: it gets the signal back)
            w.leave(sig);
        }
    }
    drop(w);
    let guard = BeforeEnd { id };
    r.map(|()| guard)
}

impl Drop for BeforeEnd {
    fn drop(&mut self) {
        dispatch();
        let mut w = watchers();
        w.ends.retain(|x| x.0 != self.id);
        for &sig in sys::watch::ENDS {
            w.leave(sig);
        }
    }
}

/// `sig` comes now. Nobody watches it: it does what it does by default, and the function of [`before_end`] runs, if there
/// is one. False: neither a watcher nor such a function.
pub(super) fn prepare_end(sig: i32) -> bool {
    let mut w = watchers();
    if w.watched(sig) {
        return true;
    }
    let Some(f) = w.end(sig) else { return false };
    // (In the background a change of the terminal is a SIGTTOU, which stops the process: it would not end. A
    // thread that blocks this signal may change it, as in node.)
    let blocked = sys::watch::block_terminal_stop();
    f();
    if !blocked {
        sys::watch::unblock_terminal_stop();
    }
    w.put_back(sig);
    true
}

/// Gives `sig` to its watchers now, but not to one that is younger than `newest`. False: there is none.
pub(super) fn deliver(sig: i32, newest: u64) -> bool {
    let actions: Vec<Action> = {
        let w = watchers();
        let there = w.list.iter().filter(|x| x.sig == sig && x.id <= newest);
        there.map(|x| Arc::clone(&x.action)).collect()
    };
    for f in &actions {
        f(sig);
    }
    !actions.is_empty()
}

/// Has `sig` its default action or a function of its host? An action "ignore" becomes the default one now, and if
/// somebody watches `sig`, also for the time after the last watch.
#[cfg(unix)]
pub(crate) fn never_ignore(sig: i32) {
    // (the lock: a watch that begins on another thread between the question and the change would lose its handler)
    let mut w = watchers();
    if let Some((_, old)) = w.old.iter_mut().find(|o| o.0 == sig) {
        old.never_ignore();
    }
    // (also beside a watch: the host can have put "ignore" in the place of the handler of ep9)
    sys::watch::never_ignore(sig);
}

#[cfg(unix)]
pub use queue::dispatch;
#[cfg(unix)]
use queue::newest;
#[cfg(unix)]
pub(super) use queue::push;

/// Gives the signals that wait to their watchers. (Windows calls them on the thread of the signal.)
#[cfg(windows)]
pub fn dispatch() {}

/// (Windows asks for the watchers on the thread of the signal.)
#[cfg(windows)]
fn newest(_sig: i32, _id: u64) {}

#[cfg(unix)]
mod queue {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError};

    use crate::signal::sys;

    /// The most signals that wait for [`dispatch`]. More are lost, as in the full pipe of libuv.
    const ROOM: usize = 4096;

    /// For each signal the id of its newest watcher, or 0 if it has the handler with no watcher (`before_end`). A
    /// handler reads it once, at its start, and this is the moment at which the signal comes: it is for those who watch
    /// then, however late [`dispatch`] sees it. So one whose watcher goes meanwhile is gone (as in libuv) and never ends
    /// the process, and one that nobody watched still ends it if the guard goes meanwhile.
    static NEWEST: [AtomicU64; 65] = [const { AtomicU64::new(0) }; 65];

    /// What handlers gave, from `TAKEN` to `GIVEN` (both only grow): the number of the signal in the low 8 bits, and
    /// [`NEWEST`]. 0: a handler has the place but has not written yet.
    static QUEUE: [AtomicU64; ROOM] = [const { AtomicU64::new(0) }; ROOM];
    static GIVEN: AtomicUsize = AtomicUsize::new(0);
    /// The signals before it are at their watchers.
    static TAKEN: AtomicUsize = AtomicUsize::new(0);
    /// One [`dispatch`] at a time: the order of the numbers stays.
    static DISPATCH: Mutex<()> = Mutex::new(());

    fn of(sig: i32) -> Option<&'static AtomicU64> {
        NEWEST.get(usize::try_from(sig).ok()?)
    }

    /// Sets [`NEWEST`] of `sig`. (The caller has the lock of the watchers. A number that is no signal has none.)
    pub(super) fn newest(sig: i32, id: u64) {
        if let Some(n) = of(sig) {
            n.store(id, Ordering::Release);
        }
    }

    /// Puts `sig` into the queue. Only atomics: a signal handler calls it. No room: it is lost.
    pub(in crate::signal) fn push(sig: i32) {
        let Some(newest) = of(sig) else { return };
        let what = newest.load(Ordering::Acquire) << 8 | u64::from(sig.cast_unsigned());
        let mut at = GIVEN.load(Ordering::Relaxed);
        loop {
            if at.wrapping_sub(TAKEN.load(Ordering::Acquire)) >= ROOM {
                return;
            }
            match GIVEN.compare_exchange_weak(
                at,
                at.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(now) => at = now,
            }
        }
        QUEUE[at % ROOM].store(what, Ordering::Release);
    }

    /// Gives the signals that wait to their watchers. When it returns, each signal that a handler took before
    /// the call is at its watchers, also one that another thread hands over now. A loop calls it in each POLL
    /// phase: with nothing there it costs two loads.
    pub fn dispatch() {
        if TAKEN.load(Ordering::Acquire) == GIVEN.load(Ordering::Acquire) {
            return;
        }
        let one = DISPATCH.lock().unwrap_or_else(PoisonError::into_inner);
        let mut looks = 0;
        loop {
            let at = TAKEN.load(Ordering::Relaxed);
            if at == GIVEN.load(Ordering::Acquire) {
                break;
            }
            let what = QUEUE[at % ROOM].swap(0, Ordering::AcqRel);
            if what == 0 {
                // Its handler runs on another thread now and is a few instructions before the end. (If the system
                // has stopped that thread for longer: the byte that it writes then brings the thread of the
                // signals here again.)
                looks += 1;
                if looks > 1000 {
                    break;
                }
                std::thread::yield_now();
                continue;
            }
            let sig = (what & 0xFF) as i32;
            match what >> 8 {
                // Nobody watched it: it does what it did before ep9, with the function of `before_end` first. (Not if the
                // host has a function there by now: it can call this handler, as the one that was there before it, and
                // then the two would call each other for ever.)
                0 => {
                    if super::prepare_end(sig) || sys::watch::is_default(sig) {
                        sys::kill_process(sig);
                    }
                }
                newest => {
                    super::deliver(sig, newest);
                }
            }
            TAKEN.store(at.wrapping_add(1), Ordering::Release);
        }
        drop(one);
    }
}

#[cfg(all(test, not(miri)))]
mod tests;
