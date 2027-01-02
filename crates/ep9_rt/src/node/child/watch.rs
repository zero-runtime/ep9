//! The children that run beside the program (`child_process.spawn`): a thread for each that waits for its end, and a
//! handle of the loop. Rust data only (rule G-1): `state.rs` `Shared` holds it. The streams of a child are sockets of
//! `node:net` (`net/child.rs`).
//!
//! ```text
//!  a thread    Watch::wait ─► Source::End ─► Task::End(handle) ─► child.rs: the status, `onexit`
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The status | Only the thread of the loop takes it, at `Task::End`. So a signal before that can hit no other process, and no child stays as a zombie |
//! | The order | What a child wrote before its end comes before the end, as in node: the loop looks at the streams of the child once more (`loop_/handles.rs`) |
//! | The loop | The handle keeps it alive while the child runs (`unref` ends that) |

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{ErrorKind, Result};

use ep9_platform::child::{Child, Started};

use super::run::{self, End, Options, kill, thread};
use crate::loop_::{Loop, Source};

struct Running {
    child: Child,
    /// The signal that this process ended it with (Windows).
    sent: Option<i32>,
    refed: bool,
}

/// The children of a runtime by the handles of its loop.
#[derive(Default)]
pub(crate) struct Children {
    running: RefCell<HashMap<u32, Running>>,
    /// `node:cluster` has the form of a worker in this process.
    cluster_worker: Cell<bool>,
}

impl Children {
    pub(in crate::node) fn is_cluster_worker(&self) -> bool {
        self.cluster_worker.get()
    }

    pub(in crate::node) fn set_cluster_worker(&self) {
        self.cluster_worker.set(true);
    }

    /// Starts a child: the id of its handle, and its process id.
    #[inline(never)]
    pub(super) fn spawn(&self, lp: &Loop, options: Options) -> Result<(u32, u32)> {
        let Started { mut child, .. } = run::spawn(options)?;
        let pid = child.id();
        match Self::start(lp, &child) {
            Ok(id) => {
                let running = Running {
                    child,
                    sent: None,
                    refed: true,
                };
                self.running.borrow_mut().insert(id, running);
                Ok((id, pid))
            }
            Err(e) => {
                // Nobody could tell the program of its end, so it does not stay.
                let _ = child.kill(run::SIGKILL);
                let _ = child.wait();
                Err(e)
            }
        }
    }

    fn start(lp: &Loop, child: &Child) -> Result<u32> {
        let watch = child.watch()?;
        let (id, signal) = lp.open_handle().ok_or(ErrorKind::OutOfMemory)?;
        let wait = move || {
            // (an error: the read of the status gives it)
            let _ = watch.wait();
            signal.send_from(Source::End);
        };
        if let Err(e) = thread(wait) {
            lp.close_handle(id);
            return Err(e);
        }
        Ok(id)
    }

    /// The handle of a child that did not start: it closes at once.
    pub(super) fn none(&self, lp: &Loop) -> Option<u32> {
        let (id, _) = lp.open_handle()?;
        lp.close_handle(id);
        Some(id)
    }

    /// Takes the status of the child `id`, which has ended. An error: nobody knows how it ended.
    #[inline(never)]
    pub(super) fn take_end(&self, lp: &Loop, id: u32) -> Result<End> {
        let running = self.running.borrow_mut().remove(&id);
        lp.close_handle(id);
        let Some(mut r) = running else {
            return Err(ErrorKind::NotFound.into());
        };
        // (no wait here: the loop would stand still)
        let status = r.child.try_end()?.ok_or(ErrorKind::NotFound)?;
        Ok(run::end_of(status, r.sent))
    }

    /// Sends a signal; `Ok(false)`: the child has ended.
    #[inline(never)]
    pub(super) fn kill(&self, id: u32, signal: i32) -> Result<bool> {
        let mut all = self.running.borrow_mut();
        let Some(r) = all.get_mut(&id) else {
            return Ok(false);
        };
        // Windows: a process that ended by itself keeps its own status, and one that a signal ends has
        // that signal.
        if cfg!(windows) && ((signal != 0 && r.sent.is_some()) || r.child.try_end()?.is_some()) {
            return Ok(false);
        }
        kill(&mut r.child, signal)?;
        if signal != 0 {
            r.sent = Some(signal);
        }
        Ok(true)
    }

    /// `ref` and `unref` of the child.
    pub(super) fn set_ref(&self, lp: &Loop, id: u32, refed: bool) {
        if let Some(r) = self.running.borrow_mut().get_mut(&id) {
            r.refed = refed;
            lp.set_handle_ref(id, refed);
        }
    }

    pub(super) fn has_ref(&self, id: u32) -> bool {
        self.running.borrow().get(&id).is_some_and(|r| r.refed)
    }

    /// How many children run that keep the loop alive (`process.getActiveResourcesInfo`).
    pub(crate) fn refed(&self) -> usize {
        self.running.borrow().values().filter(|r| r.refed).count()
    }
}
