//! The wake-up handles of the loop: libuv's `uv_async_t`. A message port has one (`crate::port`).
//!
//! ```text
//!  Loop::open_handle() ─► an id (in the order of creation) and a Signal for it
//!  Signal::send()      from any thread: a mark that stays until POLL looks at the handle (more
//!                      sends change nothing); a send from another thread also wakes POLL
//!  POLL, after its tasks (Loop::run_handles) ─► one Task::Wake per marked handle
//!     Order::Created   in the order of creation; a mark that comes while the pass runs is served by
//!                      it if the pass is not past the handle (libuv uv__async_io: Linux, macOS)
//!     Order::Sent      the marks that were there when the pass began, in the order of the sends
//!                      (the completion port of Windows)
//!  Loop::close_handle(id) ─► CLOSE of this iteration, the last one closed first ─► Task::Close
//!     Order::Created   one that a close callback closes: the next iteration
//!     Order::Sent      the same phase; a handle with a mark closes after the POLL that takes the mark
//!  alive: a handle with a reference, or one that closes
//! ```

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

use super::Waker;

/// The marks of all handles of one loop, in the order of the sends.
struct Inbox {
    sent: Mutex<Vec<u32>>,
    waker: Waker,
    /// The thread of the loop: POLL looks at the marks before it waits, so a send from there needs
    /// no wake.
    home: ThreadId,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Vec<u32>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks one handle of a loop, from any thread.
#[derive(Clone)]
pub(crate) struct Signal {
    id: u32,
    /// The handle has a mark, or it closes: a send does nothing.
    sent: Arc<AtomicBool>,
    inbox: Arc<Inbox>,
}

impl Signal {
    /// The loop looks at the handle in its next POLL.
    pub(crate) fn send(&self) {
        if self.sent.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inbox.lock().push(self.id);
        if std::thread::current().id() != self.inbox.home {
            self.inbox.waker.wake();
        }
    }
}

/// The order in which POLL and CLOSE take the handles (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    Created,
    Sent,
}

impl Order {
    /// The order of libuv on this system.
    pub(super) const SYSTEM: Order = if cfg!(windows) {
        Order::Sent
    } else {
        Order::Created
    };
}

struct Handle {
    refed: bool,
    closing: bool,
    sent: Arc<AtomicBool>,
}

/// One pass over the marked handles.
pub(super) struct Sweep {
    /// The first id that the pass has not reached, and the newest handle at its start.
    at: u32,
    last: u32,
    /// [`Order::Sent`]: the marks at its start.
    list: VecDeque<u32>,
}

pub(super) struct Handles {
    open: BTreeMap<u32, Handle>,
    /// The newest id.
    last: u32,
    /// How many handles have a reference and do not close.
    refed: usize,
    /// The handles that CLOSE takes, from the end.
    closing: Vec<u32>,
    /// The handles that close once POLL has taken their mark ([`Order::Sent`]).
    late: usize,
    /// Marks out of the inbox that no pass has served ([`Order::Created`]).
    waiting: BTreeSet<u32>,
    inbox: Option<Arc<Inbox>>,
    order: Order,
}

impl Handles {
    pub(super) fn new(order: Order) -> Handles {
        Handles {
            open: BTreeMap::new(),
            last: 0,
            refed: 0,
            closing: Vec::new(),
            late: 0,
            waiting: BTreeSet::new(),
            inbox: None,
            order,
        }
    }

    /// A new handle with a reference, and its signal. `None` after 2^32 - 1 handles: the order of the
    /// ids is the order of creation, so none is given twice.
    pub(super) fn open(&mut self, waker: impl FnOnce() -> Waker) -> Option<(u32, Signal)> {
        self.last = self.last.checked_add(1)?;
        let sent = Arc::new(AtomicBool::new(false));
        let handle = Handle {
            refed: true,
            closing: false,
            sent: Arc::clone(&sent),
        };
        self.open.insert(self.last, handle);
        self.refed += 1;
        let inbox = self.inbox.get_or_insert_with(|| {
            Arc::new(Inbox {
                sent: Mutex::new(Vec::new()),
                waker: waker(),
                home: std::thread::current().id(),
            })
        });
        let signal = Signal {
            id: self.last,
            sent,
            inbox: Arc::clone(inbox),
        };
        Some((self.last, signal))
    }

    /// uv_ref and uv_unref.
    pub(super) fn set_ref(&mut self, id: u32, refed: bool) {
        let Some(h) = self.open.get_mut(&id) else {
            return;
        };
        if h.refed != refed && !h.closing {
            self.refed = if refed {
                self.refed + 1
            } else {
                self.refed - 1
            };
        }
        h.refed = refed;
    }

    /// uv_has_ref; `None` for a closed handle.
    pub(super) fn has_ref(&self, id: u32) -> Option<bool> {
        self.open.get(&id).map(|h| h.refed)
    }

    /// The handle is there and does not close.
    pub(super) fn is_open(&self, id: u32) -> bool {
        self.open.get(&id).is_some_and(|h| !h.closing)
    }

    /// uv_close. Nothing for a handle that closes already.
    pub(super) fn close(&mut self, id: u32) {
        let Some(h) = self.open.get_mut(&id).filter(|h| !h.closing) else {
            return;
        };
        h.closing = true;
        if h.refed {
            self.refed -= 1;
        }
        // (from now on a send does nothing)
        let marked = h.sent.swap(true, Ordering::AcqRel);
        if marked && self.order == Order::Sent {
            self.late += 1;
        } else {
            self.closing.push(id);
        }
    }

    /// A handle keeps the loop alive.
    pub(super) fn alive(&self) -> bool {
        self.refed > 0 || self.closes()
    }

    /// A handle closes.
    fn closes(&self) -> bool {
        !self.closing.is_empty() || self.late > 0
    }

    /// POLL must not wait: a handle closes or has a mark.
    pub(super) fn ready(&self) -> bool {
        self.closes()
            || !self.waiting.is_empty()
            || self.inbox.as_ref().is_some_and(|i| !i.lock().is_empty())
    }

    /// Starts a CLOSE phase: the handles for [`Handles::next_close`].
    pub(super) fn start_closes(&mut self) -> Vec<u32> {
        match self.order {
            Order::Created => std::mem::take(&mut self.closing),
            Order::Sent => Vec::new(),
        }
    }

    /// The next handle of the CLOSE phase `pass`: it is closed now.
    pub(super) fn next_close(&mut self, pass: &mut Vec<u32>) -> Option<u32> {
        let id = match self.order {
            Order::Created => pass.pop()?,
            Order::Sent => self.closing.pop()?,
        };
        self.open.remove(&id);
        Some(id)
    }

    fn take_inbox(&self) -> Vec<u32> {
        match &self.inbox {
            Some(i) => std::mem::take(&mut *i.lock()),
            None => Vec::new(),
        }
    }

    /// Starts a pass over the marked handles; `None` if there is no mark.
    pub(super) fn start_sweep(&mut self) -> Option<Sweep> {
        let sent = self.take_inbox();
        let list = match self.order {
            Order::Created => {
                self.waiting.extend(sent);
                VecDeque::new()
            }
            Order::Sent => VecDeque::from(sent),
        };
        if self.waiting.is_empty() && list.is_empty() {
            return None;
        }
        Some(Sweep {
            at: 0,
            last: self.last,
            list,
        })
    }

    /// The next marked handle of the pass `s`. Its mark is off: a send from now on is a new one.
    pub(super) fn next(&mut self, s: &mut Sweep) -> Option<u32> {
        loop {
            let id = match self.order {
                Order::Sent => s.list.pop_front()?,
                Order::Created => {
                    let sent = self.take_inbox();
                    self.waiting.extend(sent);
                    if s.at > s.last {
                        return None;
                    }
                    let id = *self.waiting.range(s.at..=s.last).next()?;
                    self.waiting.remove(&id);
                    s.at = id.saturating_add(1);
                    id
                }
            };
            let Some(h) = self.open.get(&id) else {
                continue;
            };
            if !h.closing {
                h.sent.store(false, Ordering::Release);
                return Some(id);
            }
            if self.order == Order::Sent {
                self.late -= 1;
                self.closing.push(id);
            }
        }
    }
}
