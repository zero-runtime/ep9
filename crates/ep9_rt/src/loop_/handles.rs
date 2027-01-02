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
//!  Signal::send_from(..) ─► a mark of another kind ([`Source`]): Order::Listed serves the end of a worker
//!     before the list, then the ends of the children and the signals of the system: on Linux as they came, on macOS
//!     the ends first. The streams of a child are sockets ([`Sweep::streams`]). If a signal (Linux: or an end)
//!     waited at the start of the pass, the signals that a callback of the pass sends come in it too (libuv reads its
//!     pipe of signals last). Order::Sent knows no kinds
//!  the end of a worker, both orders: if the loop was not busy for long ([`Handles::was_busy`]), it comes in a
//!     pass of its own, behind the messages, the immediates and the handles that close ([`Handles::end_waits`])
//!  Loop::close_handle(id) ─► CLOSE of this iteration, the last one closed first ─► Task::Close
//!     Order::Listed    one that a close callback closes: the next iteration
//!     Order::Sent      the same phase; a handle with a mark closes after the POLL that takes the mark, and a
//!                      socket in the next phase
//!     Both: a listener of a signal closes after the POLL that takes its last signal. So the loop is alive for one
//!     more POLL, which the signals of the other listeners have too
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
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::Waker;

/// What a mark comes from. In libuv of Linux and macOS all `uv_async_t` of a loop share one descriptor, and the
/// signals (SIGCHLD) wait until all descriptors are served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// uv_async_send: a message port, a word of a worker.
    Async,
    /// The end of a worker, and the error before it: in node a callback of the first `uv_async_t` of the loop
    /// behind the one of the thread pool. One mark for each event.
    First,
    /// A signal of the system that the program listens to: [`super::Task::Signal`]. Each one is an event, so a
    /// handle can have more than one mark of it.
    Signal,
    /// The end of a child process: [`super::Task::End`]. It comes once.
    End,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    id: u32,
    source: Source,
    /// The time of the send of a [`Source::End`] or a [`Source::First`].
    at: Option<Instant>,
    /// How many passes have put it off ([`PUT_OFF`]).
    put_off: u8,
}

/// The end of a child comes in the pass that serves its last bytes only if it is at least so old: the loop
/// was busy when the child ended. Else the program hears of the end in a later pass, behind the CLOSE of its
/// streams: a loop of node that waits wakes for the pipe before the system sends SIGCHLD.
const BUSY: Duration = Duration::from_millis(10);

/// The most passes that put the end of a child off: one for its last bytes and one for the end of its pipes. (A
/// process that the child left behind can write on for ever.) The end of a worker: one for other ports and one for
/// its error; its own messages have no limit.
const PUT_OFF: u8 = 2;

/// A loop that finds the end of a worker so long after it was busy with something else. The number is large:
/// a thread that waits for a processor is not busy, but looks like it.
const WORKER_BUSY: Duration = Duration::from_millis(100);

/// The marks of all handles of one loop, in the order of the sends.
struct Inbox {
    sent: Mutex<Vec<Mark>>,
    waker: Waker,
    /// The thread of the loop: POLL looks at the marks before it waits, so a send from there needs
    /// no wake.
    home: ThreadId,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Vec<Mark>> {
        self.sent.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks one handle of a loop, from any thread.
#[derive(Clone)]
pub(crate) struct Signal {
    id: u32,
    sent: Arc<Sent>,
    inbox: Arc<Inbox>,
}

/// What the sends to a handle leave there.
#[derive(Default)]
struct Sent {
    /// The handle has a mark, or it closes: a send does nothing.
    mark: AtomicBool,
    /// The marks of [`Source::Signal`] that no pass has taken.
    signals: AtomicU32,
}

impl Signal {
    /// The loop looks at the handle in its next POLL.
    pub(crate) fn send(&self) {
        self.send_from(Source::Async);
    }

    /// [`Signal::send`] of a mark of the kind `source`.
    pub(crate) fn send_from(&self, source: Source) {
        let at = match source {
            Source::Async => {
                if self.sent.mark.swap(true, Ordering::AcqRel) {
                    return;
                }
                None
            }
            Source::Signal => {
                self.sent.signals.fetch_add(1, Ordering::AcqRel);
                None
            }
            Source::First | Source::End => Some(Instant::now()),
        };
        self.inbox.lock().push(Mark {
            id: self.id,
            source,
            at,
            put_off: 0,
        });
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

/// What [`Handles::next_close`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Closed {
    Handle(u32),
    /// A socket of `node:net`: it has its own table, and only its place in this phase is here.
    Sock(u32),
}

struct Handle {
    refed: bool,
    closing: bool,
    /// It closes when a pass has taken the last of its signals.
    waits: bool,
    /// The port of the messages of a worker ([`Handles::set_port`]).
    port: Option<u32>,
    /// Its place in [`List`] ([`Order::Listed`]).
    place: u64,
    sent: Arc<Sent>,
}

/// One pass over the marked handles.
#[derive(Default)]
pub(super) struct Sweep {
    /// The newest handle at its start.
    last: u32,
    /// The marks at its start that it serves before the list: [`Order::Sent`] has all of them here.
    before: VecDeque<Mark>,
    /// Those behind the list (macOS: the ends of the children).
    behind: VecDeque<Mark>,
    /// The signals of the system, behind all others ([`Handles::next_signal`]). Linux: also the ends of the children.
    signals: VecDeque<Mark>,
    /// `signals` get those that came since the start of the pass, when `left` is 0.
    read: bool,
    /// How many of `signals` come before the next look at `read`.
    left: usize,
    /// A completion of the thread pool has run in it, and no other handle yet.
    pool: bool,
    /// The pass is past the list.
    past_list: bool,
    /// It has served a port or an event of a worker.
    served: bool,
    /// A port or an event of a worker had a mark at its start.
    words: bool,
    /// The children with a stream that it has served, or that it may not have seen.
    streams: Vec<u32>,
}

impl Sweep {
    /// Are there words of ports and workers? The streams of the children come behind them then: the loop was busy,
    /// and nobody knows which came first. (libuv hears of both by `epoll`, in the order of their coming.)
    pub(super) fn has_words(&self) -> bool {
        self.words
    }

    /// The pass serves a stream of `child`.
    pub(super) fn stream(&mut self, child: u32) {
        self.streams.push(child);
    }

    /// The children whose end is in this pass (Windows: so their pipes can catch up first).
    #[cfg(windows)]
    pub(super) fn ended_children(&self) -> Vec<u32> {
        let all = [&self.before, &self.behind, &self.signals];
        let mut out = Vec::new();
        for m in all.into_iter().flatten() {
            if m.source == Source::End && !out.contains(&m.id) {
                out.push(m.id);
            }
        }
        out
    }

    /// The end of a child can be newer than the look of POLL at its streams, and then the bytes before it came unseen.
    /// So the end of one that `has_streams` waits for the next look.
    pub(super) fn look_again(&mut self, has_streams: impl Fn(u32) -> bool) {
        let all = [&self.before, &self.behind, &self.signals];
        let ends = all.into_iter().flatten();
        let ends = ends.filter(|m| m.source == Source::End && m.put_off == 0 && has_streams(m.id));
        self.streams.extend(ends.map(|m| m.id));
    }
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

/// libuv reads so many signals at a time. If there were so many, it reads again.
const READ: usize = 32;

/// The room before a handle at the end of the list.
const ROOM: u64 = 1 << 32;

pub(super) struct Handles {
    open: BTreeMap<u32, Handle>,
    /// The newest id.
    last: u32,
    /// How many handles have a reference and do not close.
    refed: usize,
    /// The handles that CLOSE takes, from the end.
    closing: Vec<Closed>,
    /// The sockets that a CLOSE phase closes ([`Order::Sent`]): they close in the next one. (The completion port of
    /// Windows gives back the read and the writes of a socket first, so it closes after a POLL.)
    closing_next: Vec<Closed>,
    /// A CLOSE phase runs.
    in_closes: bool,
    /// The handles that close once POLL has taken their mark ([`Order::Sent`]) or their signals.
    late: usize,
    list: List,
    inbox: Option<Arc<Inbox>>,
    /// The marks for the next pass that the inbox does not have any more.
    later: Vec<Mark>,
    /// The end of the wait of the last POLL. `None`: it did not wait.
    woke: Option<Instant>,
    /// [`WORKER_BUSY`] and [`BUSY`]; the tests take others, so that no clock decides.
    pub(super) worker_busy: Duration,
    pub(super) child_busy: Duration,
    order: Order,
}

impl Handles {
    pub(super) fn new(order: Order) -> Handles {
        Handles {
            open: BTreeMap::new(),
            last: 0,
            refed: 0,
            closing: Vec::new(),
            closing_next: Vec::new(),
            in_closes: false,
            late: 0,
            list: List::default(),
            inbox: None,
            later: Vec::new(),
            woke: None,
            worker_busy: WORKER_BUSY,
            child_busy: BUSY,
            order,
        }
    }

    /// A new handle with a reference, and its signal. `None` after 2^32 - 1 handles: the order of the
    /// ids is the order of creation, so none is given twice.
    pub(super) fn open(&mut self, waker: impl FnOnce() -> Waker) -> Option<(u32, Signal)> {
        self.last = self.last.checked_add(1)?;
        let sent = Arc::<Sent>::default();
        let place = match self.order {
            Order::Listed => self.new_place(),
            Order::Sent => 0,
        };
        let handle = Handle {
            refed: true,
            closing: false,
            waits: false,
            port: None,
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

    /// The messages of the worker with the handle `id` come to the port `port`.
    pub(super) fn set_port(&mut self, id: u32, port: u32) {
        if let Some(h) = self.open.get_mut(&id) {
            h.port = Some(port);
        }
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
        let marked = h.sent.mark.swap(true, Ordering::AcqRel);
        h.waits = h.sent.signals.load(Ordering::Acquire) > 0;
        if h.waits || marked && self.order == Order::Sent {
            self.late += 1;
        } else {
            self.closing.push(Closed::Handle(id));
        }
    }

    /// A handle keeps the loop alive. So does the end of a worker that a pass had and has put off: it comes also
    /// if the worker has no reference and nothing else runs on.
    pub(super) fn alive(&self) -> bool {
        let put_off = |m: &Mark| m.source == Source::First && m.put_off > 0 && self.is_open(m.id);
        self.refed > 0 || self.closes() || self.later.iter().any(put_off)
    }

    /// A handle closes.
    pub(super) fn closes(&self) -> bool {
        !self.closing.is_empty() || !self.closing_next.is_empty() || self.late > 0
    }

    /// POLL must not wait: a handle closes or has a mark.
    pub(super) fn ready(&self) -> bool {
        self.closes()
            || !self.list.marked.is_empty()
            || !self.later.is_empty()
            || self.inbox.as_ref().is_some_and(|i| !i.lock().is_empty())
    }

    /// Starts a CLOSE phase: the handles for [`Handles::next_close`].
    pub(super) fn start_closes(&mut self) -> Vec<Closed> {
        self.in_closes = true;
        self.closing.append(&mut self.closing_next);
        match self.order {
            Order::Listed => std::mem::take(&mut self.closing),
            Order::Sent => Vec::new(),
        }
    }

    /// The next handle of the CLOSE phase `pass`: it is closed now.
    pub(super) fn next_close(&mut self, pass: &mut Vec<Closed>) -> Option<Closed> {
        let next = match self.order {
            Order::Listed => pass.pop(),
            Order::Sent => self.closing.pop(),
        };
        let Some(closed) = next else {
            self.in_closes = false;
            return None;
        };
        if let Closed::Handle(id) = closed
            && let Some(h) = self.open.remove(&id)
        {
            self.list.ids.remove(&h.place);
            self.list.marked.remove(&h.place);
        }
        Some(closed)
    }

    /// The socket `id` of `node:net` closes: it has its place among the handles that close.
    pub(super) fn close_sock(&mut self, id: u32) {
        match self.order {
            Order::Sent if self.in_closes => self.closing_next.push(Closed::Sock(id)),
            _ => self.closing.push(Closed::Sock(id)),
        }
    }

    fn take_inbox(&self) -> Vec<Mark> {
        match &self.inbox {
            Some(i) => std::mem::take(&mut *i.lock()),
            None => Vec::new(),
        }
    }

    /// Puts the marks of the inbox into the list ([`Order::Listed`]); those of another kind wait for the next
    /// pass. `firsts`: the pass still comes to the handle of [`Source::First`].
    fn look(&mut self, mut firsts: Option<&mut VecDeque<Mark>>) {
        for mark in self.take_inbox() {
            match (mark.source, &mut firsts) {
                (Source::Async, _) => {
                    if let Some(h) = self.open.get(&mark.id) {
                        self.list.marked.insert(h.place, mark.id);
                    }
                }
                (Source::First, Some(firsts)) => firsts.push_back(mark),
                _ => self.later.push(mark),
            }
        }
    }

    /// POLL has its tasks: a pass over the marked handles, for after them. `None` if there is no mark.
    /// `waited`: this POLL has waited for them.
    pub(super) fn start_sweep(&mut self, waited: bool) -> Option<Sweep> {
        // (a program with no port: nothing to do in each iteration)
        self.inbox.as_ref()?;
        let mut marks = std::mem::take(&mut self.later);
        marks.append(&mut self.take_inbox());
        // (behind the look: what the pass starts with came in the wait)
        self.woke = waited.then(Instant::now);
        let mut s = Sweep {
            last: self.last,
            ..Sweep::default()
        };
        if self.order == Order::Sent {
            s.words = (marks.iter()).any(|m| matches!(m.source, Source::Async | Source::First));
            s.before = VecDeque::from(marks);
            return (!s.before.is_empty()).then_some(s);
        }
        let mut list = !self.list.marked.is_empty();
        let (mut firsts, mut signals, mut ends): (Vec<Mark>, Vec<Mark>, Vec<Mark>) =
            Default::default();
        // The signals that come before the ends.
        let mut first_end = 0;
        for mark in marks {
            match mark.source {
                Source::Async => {
                    list = true;
                    if let Some(h) = self.open.get(&mark.id) {
                        self.list.marked.insert(h.place, mark.id);
                    }
                }
                Source::First => {
                    list = true;
                    firsts.push(mark);
                }
                Source::Signal => signals.push(mark),
                Source::End => {
                    // (macOS: libuv hears of the end of a child by an event of the kernel, before it looks at
                    // its signals; Linux: by a signal, so it has its place among the others)
                    if ends.is_empty() {
                        first_end = signals.len();
                    }
                    ends.push(mark);
                }
            }
        }
        s.words = list;
        s.before.extend(firsts);
        // (one SIGCHLD for all: libuv looks at its children in the order of their creation)
        ends.sort_by_key(|m| m.id);
        if cfg!(target_os = "macos") {
            s.behind.extend(ends);
            s.signals.extend(signals);
        } else {
            let after = signals.split_off(first_end);
            s.signals.extend(signals);
            s.signals.extend(ends);
            s.signals.extend(after);
        }
        s.read = !s.signals.is_empty();
        let any = list || !s.before.is_empty() || !s.behind.is_empty() || s.read;
        any.then_some(s)
    }

    /// A completion of the thread pool runs now. On Linux and macOS this is the first handle of the
    /// pass, so there is a pass after it also if no other handle has a mark yet.
    pub(super) fn completion(&mut self, sweep: &mut Option<Sweep>) {
        if self.order == Order::Listed && self.list.at.is_none() {
            let last = self.last;
            let sweep = sweep.get_or_insert_with(|| Sweep {
                last,
                ..Sweep::default()
            });
            sweep.pool = true;
            self.start_list();
        }
    }

    /// The first handle of the list runs: what it opens comes before all others.
    fn start_list(&mut self) {
        self.list.at = Some(At {
            running: 0,
            newest: 0,
        });
    }

    /// The next marked handle of the list ([`Order::Listed`]).
    fn next_listed(&mut self, s: &mut Sweep) -> Option<Mark> {
        if s.past_list || self.order == Order::Sent {
            return None;
        }
        self.look(None);
        let running = self.list.at.map_or(0, |at| at.running);
        let mut marks = self.list.marked.range(running + 1..);
        let Some((&place, &id)) = marks.find(|(_, id)| **id <= s.last) else {
            // (a handle that a pipe or the end of a child opens comes at the end of the list)
            s.past_list = true;
            self.list.at = None;
            return None;
        };
        self.list.marked.remove(&place);
        self.list.at = Some(At {
            running: place,
            newest: place,
        });
        Some(Mark {
            id,
            source: Source::Async,
            at: None,
            put_off: 0,
        })
    }

    /// The next signal of the pass `s` (Linux: or the end of a child), behind all other marks ([`Order::Listed`]).
    fn next_signal(&mut self, s: &mut Sweep) -> Option<Mark> {
        if s.left == 0 {
            if !std::mem::take(&mut s.read) {
                return None;
            }
            ep9_platform::signal::dispatch();
            self.look(None);
            let new = self.later.extract_if(.., |m| m.source == Source::Signal);
            s.signals.extend(new);
            s.left = s.signals.len().min(READ);
            s.read = s.left == READ;
        }
        s.left = s.left.checked_sub(1)?;
        s.signals.pop_front()
    }

    /// Was the loop busy until long after the worker ended at `at`?
    ///
    /// The worker of node ends 0.3 to 1.1 ms after its last message, so a loop that waits hears of each event in a
    /// callback of its own, and the promise that waits for a message goes on before `exit`. A loop that was busy
    /// for longer finds all of them, and node gives them in one callback. The worker of ep9 ends 2 to 4 times
    /// faster, so a loop that waited finds all of them too: the marks alone do not show which of the two it is.
    pub(super) fn was_busy(&self, at: Instant) -> bool {
        self.late(at, self.worker_busy)
    }

    /// The loop comes to an event of the time `at` after `limit` or later, and it did not wait when that came.
    fn late(&self, at: Instant, limit: Duration) -> bool {
        self.woke.is_none_or(|woke| at > woke) && at.elapsed() >= limit
    }

    /// Does the end of a worker (or its error), `mark`, wait for the next pass? `Some`: yes, with this
    /// [`Mark::put_off`]. Not after a busy loop: there node has the error before the messages too, if the worker has
    /// not ended. Else it comes behind the messages of the worker, however many passes they take (a listener that
    /// throws ends the pass of its port), and for [`PUT_OFF`] passes behind the other things of a pass: another port,
    /// the error.
    fn end_waits(&self, s: &Sweep, mark: &Mark) -> Option<u8> {
        // (the end that waits behind an error decides for both: `worker::take` gives them together)
        let of_it = |m: &&Mark| m.source == Source::First && m.id == mark.id;
        let end = s.before.iter().rfind(of_it).unwrap_or(mark);
        if end.at.is_none_or(|at| self.was_busy(at)) {
            return None;
        }
        let port = self.open.get(&mark.id).and_then(|h| h.port);
        let port = port.and_then(|id| self.open.get(&id));
        if port.is_some_and(|p| p.sent.mark.load(Ordering::Acquire)) {
            return Some(mark.put_off.max(1));
        }
        let is_async = |m: &Mark| m.source == Source::Async;
        let others = s.served
            || !self.list.marked.is_empty()
            || s.before.iter().any(is_async)
            || (self.inbox.as_ref()).is_some_and(|i| i.lock().iter().any(is_async));
        (others && mark.put_off < PUT_OFF).then_some(mark.put_off + 1)
    }

    /// The next marked handle of the pass `s`, and what the mark comes from. Its mark is off: a send from now
    /// on is a new one.
    pub(super) fn next(&mut self, s: &mut Sweep) -> Option<(u32, Source)> {
        if std::mem::take(&mut s.pool) {
            self.look(Some(&mut s.before));
        }
        loop {
            let mark = (s.before.pop_front())
                .or_else(|| self.next_listed(s))
                .or_else(|| s.behind.pop_front())
                .or_else(|| self.next_signal(s))?;
            let Mark { id, source, .. } = mark;
            if source == Source::First
                && let Some(put_off) = self.end_waits(s, &mark)
            {
                self.later.push(Mark { put_off, ..mark });
                continue;
            }
            let late = mark.at.is_some_and(|at| self.late(at, self.child_busy));
            let Some(h) = self.open.get_mut(&id) else {
                continue;
            };
            match source {
                Source::First | Source::End if h.closing => continue,
                Source::Signal => {
                    let last = h.sent.signals.fetch_sub(1, Ordering::AcqRel) == 1;
                    if h.closing {
                        if last && std::mem::take(&mut h.waits) {
                            self.late -= 1;
                            self.closing.push(Closed::Handle(id));
                        }
                        continue;
                    }
                }
                Source::First => {
                    if self.order == Order::Listed && self.list.at.is_none() {
                        self.start_list();
                    }
                }
                Source::End => {
                    let put_off = match mark.put_off {
                        0 => !late,
                        n => n < PUT_OFF,
                    };
                    if put_off && s.streams.contains(&id) {
                        let put_off = mark.put_off + 1;
                        self.later.push(Mark { put_off, ..mark });
                        continue;
                    }
                }
                Source::Async if h.closing => {
                    if self.order == Order::Sent {
                        self.late -= 1;
                        self.closing.push(Closed::Handle(id));
                    }
                    continue;
                }
                Source::Async => h.sent.mark.store(false, Ordering::Release),
            }
            s.served |= matches!(source, Source::Async | Source::First);
            return Some((id, source));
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
