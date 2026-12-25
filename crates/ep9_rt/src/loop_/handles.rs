//! The wake-up handles of the loop: libuv's `uv_async_t`. A message port has one (`crate::port`).
//!
//! ```text
//!  Loop::open_handle() ─► an id (in the order of creation), a place in the list and a Signal
//!  Signal::send()      from any thread: a mark that stays until POLL looks at the handle (more
//!                      sends change nothing); a send from another thread also wakes POLL
//!  POLL, after its tasks (Loop::run_handles) ─► one Task::Wake per marked handle
//!     Order::Listed    in the order of the list; a mark that comes while the pass runs is served by
//!                      it if the pass is not past the handle (libuv uv__async_io: Linux, macOS)
//!     Order::Sent      the marks that were there when POLL had its tasks, in the order of the sends
//!                      (the completion port of Windows)
//!     A handle that the tasks of this POLL open waits for the next one.
//!  Loop::close_handle(id) ─► CLOSE of this iteration, the last one closed first ─► Task::Close
//!     Order::Listed    one that a close callback closes: the next iteration
//!     Order::Sent      the same phase; a handle with a mark closes after the POLL that takes the mark
//!  alive: a handle with a reference, or one that closes
//! ```
//!
//! **The list.** A new handle goes to its end, so most lists have the order of creation. But
//! uv__async_io moves each handle to the end when it reaches it. So one that is opened in a pass comes
//! right behind the running handle and what that one has opened, and before the older handles that the
//! pass has not reached. The callback of the thread pool (the completions of `node:fs`) is the one of
//! the first handle of the loop: what it opens comes before all others.
//!
//! ```text
//!  list    a ── b ── c          the callback of a opens x, then y
//!  later   a ── x ── y ── b ── c
//! ```

use std::collections::{BTreeMap, VecDeque};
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
    Listed,
    Sent,
}

impl Order {
    /// The order of libuv on this system.
    pub(super) const SYSTEM: Order = if cfg!(windows) {
        Order::Sent
    } else {
        Order::Listed
    };
}

struct Handle {
    refed: bool,
    closing: bool,
    /// Its place in [`List`] ([`Order::Listed`]).
    place: u64,
    sent: Arc<AtomicBool>,
}

/// One pass over the marked handles.
pub(super) struct Sweep {
    /// The newest handle at its start.
    last: u32,
    /// [`Order::Sent`]: the marks at its start.
    list: VecDeque<u32>,
}

/// Where a pass is ([`Order::Listed`]): two places, 0 before the first handle.
#[derive(Clone, Copy)]
struct At {
    running: u64,
    /// The last handle that the callback of the running one opened, else the running one: the next
    /// new handle comes right behind it.
    newest: u64,
}

/// The list of [`Order::Listed`] (module docs): a number for each handle, its place. There is room
/// between two places, so a handle in the middle of the list moves no other one, or a few
/// ([`Handles::make_room`]).
#[derive(Default)]
struct List {
    ids: BTreeMap<u64, u32>,
    /// The handles with a mark that no pass has served.
    marked: BTreeMap<u64, u32>,
    /// `None`: no pass runs.
    at: Option<At>,
    /// How many handles [`Handles::make_room`] has moved.
    #[cfg(test)]
    moves: u64,
}

/// The room before a handle at the end of the list.
const ROOM: u64 = 1 << 32;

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
    list: List,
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
            list: List::default(),
            inbox: None,
            order,
        }
    }

    /// A new handle with a reference, and its signal. `None` after 2^32 - 1 handles: the order of the
    /// ids is the order of creation, so none is given twice.
    pub(super) fn open(&mut self, waker: impl FnOnce() -> Waker) -> Option<(u32, Signal)> {
        self.last = self.last.checked_add(1)?;
        let sent = Arc::new(AtomicBool::new(false));
        let place = match self.order {
            Order::Listed => self.new_place(),
            Order::Sent => 0,
        };
        let handle = Handle {
            refed: true,
            closing: false,
            place,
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

    /// Puts the handle `self.last` into the list and gives its place.
    fn new_place(&mut self) -> u64 {
        loop {
            let before = match self.list.at {
                Some(at) => at.newest,
                None => self.list.ids.last_key_value().map_or(0, |(p, _)| *p),
            };
            let after = self.list.ids.range(before + 1..).next();
            let after = after.map_or(u64::MAX, |(p, _)| *p);
            let place = before + ((after - before) / 2).min(ROOM);
            if place == before {
                self.make_room(before);
                continue;
            }
            self.list.ids.insert(place, self.last);
            if let Some(at) = &mut self.list.at {
                at.newest = place;
            }
            return place;
        }
    }

    /// Moves handles, so that there is room behind `near`: it spreads the handles of a block of 2^n
    /// places around `near`, the smallest one with fewer than 2^(n/2) handles. A block that was spread is
    /// far from its limit, so many handles come before the next move: a new handle moves O(log) others on
    /// average, wherever it goes.
    fn make_room(&mut self, near: u64) {
        let block = |n: u32| {
            let mask = u64::MAX >> (64 - n);
            near & !mask..=near | mask
        };
        let fits = |n: &u32| {
            let held = self.list.ids.range(block(*n)).count() as u128;
            held * held < 1 << n
        };
        // (from 16 places on there are 3 places from one handle to the next; 64: 2^32 - 1 handles fit)
        let block = block((4..64).find(fits).unwrap_or(64));
        let old: Vec<(u64, u32)> = self
            .list
            .ids
            .range(block.clone())
            .map(|(p, id)| (*p, *id))
            .collect::<Vec<(u64, u32)>>();
        let step = (block.end() - block.start()) / (old.len() as u64 + 1);
        let was = self.list.at;
        let mut marked: Vec<(u64, u32)> = Vec::new();
        for (p, _) in &old {
            self.list.ids.remove(p);
        }
        let mut place = *block.start();
        for (p, id) in old {
            #[cfg(test)]
            {
                self.list.moves += 1;
            }
            place += step;
            self.list.ids.insert(place, id);
            if self.list.marked.remove(&p).is_some() {
                marked.push((place, id));
            }
            if let Some(h) = self.open.get_mut(&id) {
                h.place = place;
            }
            if let (Some(at), Some(was)) = (&mut self.list.at, was) {
                if was.running == p {
                    at.running = place;
                }
                if was.newest == p {
                    at.newest = place;
                }
            }
        }
        self.list.marked.extend(marked);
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
    pub(super) fn closes(&self) -> bool {
        !self.closing.is_empty() || self.late > 0
    }

    /// POLL must not wait: a handle closes or has a mark.
    pub(super) fn ready(&self) -> bool {
        self.closes()
            || !self.list.marked.is_empty()
            || self.inbox.as_ref().is_some_and(|i| !i.lock().is_empty())
    }

    /// Starts a CLOSE phase: the handles for [`Handles::next_close`].
    pub(super) fn start_closes(&mut self) -> Vec<u32> {
        match self.order {
            Order::Listed => std::mem::take(&mut self.closing),
            Order::Sent => Vec::new(),
        }
    }

    /// The next handle of the CLOSE phase `pass`: it is closed now.
    pub(super) fn next_close(&mut self, pass: &mut Vec<u32>) -> Option<u32> {
        let id = match self.order {
            Order::Listed => pass.pop()?,
            Order::Sent => self.closing.pop()?,
        };
        if let Some(h) = self.open.remove(&id) {
            self.list.ids.remove(&h.place);
            self.list.marked.remove(&h.place);
        }
        Some(id)
    }

    fn take_inbox(&self) -> Vec<u32> {
        match &self.inbox {
            Some(i) => std::mem::take(&mut *i.lock()),
            None => Vec::new(),
        }
    }

    /// Puts the marks of the inbox into the list ([`Order::Listed`]).
    fn look(&mut self) {
        for id in self.take_inbox() {
            if let Some(h) = self.open.get(&id) {
                self.list.marked.insert(h.place, id);
            }
        }
    }

    /// POLL has its tasks: a pass over the marked handles, for after them. `None` if there is no mark.
    pub(super) fn start_sweep(&mut self) -> Option<Sweep> {
        // (a program with no port: nothing to do in each iteration)
        self.inbox.as_ref()?;
        let list = match self.order {
            Order::Listed => {
                self.look();
                VecDeque::new()
            }
            Order::Sent => VecDeque::from(self.take_inbox()),
        };
        if self.list.marked.is_empty() && list.is_empty() {
            return None;
        }
        let last = self.last;
        Some(Sweep { last, list })
    }

    /// A completion of the thread pool runs now. On Linux and macOS this is the first handle of the
    /// pass, so there is a pass after it also if no other handle has a mark yet.
    pub(super) fn completion(&mut self, sweep: &mut Option<Sweep>) {
        if self.order == Order::Listed && self.list.at.is_none() {
            let last = self.last;
            sweep.get_or_insert_with(|| Sweep {
                last,
                list: VecDeque::new(),
            });
            self.list.at = Some(At {
                running: 0,
                newest: 0,
            });
        }
    }

    /// The next marked handle of the pass `s`. Its mark is off: a send from now on is a new one.
    pub(super) fn next(&mut self, s: &mut Sweep) -> Option<u32> {
        loop {
            let id = match self.order {
                Order::Sent => s.list.pop_front()?,
                Order::Listed => {
                    self.look();
                    let running = self.list.at.map_or(0, |at| at.running);
                    let (&place, &id) = self
                        .list
                        .marked
                        .range(running + 1..)
                        .find(|(_, id)| **id <= s.last)?;
                    self.list.marked.remove(&place);
                    self.list.at = Some(At {
                        running: place,
                        newest: place,
                    });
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

    /// The end of POLL: a new handle comes at the end of the list again.
    pub(super) fn end_sweep(&mut self) {
        self.list.at = None;
    }

    /// The list, and how many handles [`Handles::make_room`] has moved.
    #[cfg(test)]
    pub(super) fn listed(&self) -> (Vec<u32>, u64) {
        assert_eq!(self.list.ids.len(), self.open.len());
        let ids = self.list.ids.values().copied().collect::<Vec<u32>>();
        (ids, self.list.moves)
    }
}
