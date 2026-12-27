//! The standard streams: `process.stdin`, `process.stdout`, `process.stderr`, `node:tty` and the way of
//! `console` to the output. `lib/tty.js` has node's stream classes; here are the reads and writes.
//!
//! ```text
//!  a write to a pipe     Output::write_now takes what fits: all is written ─► the result at once (node
//!                        too), else the rest goes to a list and a thread waits for the reader ─► Wrote.
//!                        While the list has something, each write, also of the console, and the end of
//!                        the stream go behind it
//!  to a file, a terminal a write that waits, on this thread (node does the same)
//!  stream.write(text)    lib/stream.js calls n.fast at once if the stream is quiet: no other JS runs
//!  a read of stdin       a thread waits for input (a Gate: readStop ends the wait, so nothing is read
//!                        that nobody asked for), reads one chunk ─► Read, then waits until JS took it
//!  Wrote, Read           ─► the list `events` and one Task::Stream each ─► one turn: hooks.stream
//!  the loop stays alive  while a stream with a reference reads, and while a write waits
//!
//!  console.log ─► nobody made process.stdout: a direct write
//!              ─► else K.console (consoleState in lib/process.js) says if a program can see a difference:
//!                   no ─► a direct write    yes, or the direct write failed ─► hooks.console: the stream
//! ```
//!
//! All threads of a program write stdout and stderr through one [`Queue`] for each ([`Outs`]), so no text cuts
//! the text of another thread, and what a worker wrote goes out also after the end of the worker.
//!
//! The end of the process waits for the writes that wait ([`finish`]), as long as the reader takes some of
//! them: node drops them at `process.exit()` and after the event `exit`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Error, ErrorKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ep9_os::{FdKind, Gate, Input, Output, TtyMode, TtyModes, Wait};
use ep9_platform::signal::{BeforeEnd, before_end};
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::process::chunk_bytes;
use super::signals::EndWait;
use super::{buffer, event_target, get, host_load, object_of, run_lib, shared, uv};
use crate::keep;
use crate::loop_::{Task, Waker};
use crate::state::{Out, Shared};

/// Not module ids: the record of `lib/tty.js`, and the color rules of `lib/colors.js`.
pub(crate) const RECORD: &str = "ep9:stdio";
pub(crate) const COLORS: &str = "ep9:colors";

/// How long the end of the process waits for a reader that is there and takes nothing.
const LAST_WAIT: Duration = Duration::from_secs(10);

/// How often a wait at the end of the process looks whether a signal has made it short ([`EndWait`]).
const LOOK: Duration = Duration::from_millis(50);

/// How long the thread of a pipe waits for the next chunk before it ends.
const KEEP: Duration = Duration::from_millis(500);

/// The bytes of one read, as in libuv.
const CHUNK: usize = 64 << 10;

/// What happened to a stream.
pub(crate) enum Event {
    /// A chunk; an empty one is the end.
    Read(u32, Result<Vec<u8>, Error>),
    /// The write `token` of the stream ended: node's `errno`, or 0.
    Wrote(u32, u32, i32),
}

/// The events that wait for their turn, and the way to the loop.
#[derive(Clone)]
struct Inbox {
    list: Arc<Mutex<VecDeque<Event>>>,
    waker: Waker,
}

impl Inbox {
    fn post(&self, e: Event) {
        lock(&self.list).push_back(e);
        self.waker.post(Task::Stream);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A write that waits for the reader.
struct Item {
    /// The stream and the token of its write. The stream 0 is the console, which waits for no answer.
    of: (u32, u32),
    work: Work,
    /// The runtime that gets the answer.
    inbox: Inbox,
}

/// What waits for the reader of a file.
enum Work {
    /// The bytes from a place on.
    Bytes(Vec<u8>, usize),
    /// The end of the data, for a local socket.
    End,
}

/// The writes to one file.
#[derive(Default)]
struct Queue {
    list: VecDeque<Item>,
    /// The thread has work, or gets it now: nobody else writes to the file.
    busy: bool,
    /// There is a thread.
    thread: bool,
    /// A write waits for the reader (`setBlocking`, a file).
    blocking: bool,
    /// More than one thread of the program can write.
    shared: bool,
    /// So many bytes of the next [`write()`] are written already ([`fast_write`]).
    early: usize,
    /// How often the reader has taken something of the work of the thread.
    steps: u64,
    out: Output,
}

/// A [`Queue`] and its two signals.
#[derive(Default)]
struct WriteThread {
    queue: Mutex<Queue>,
    /// To the thread: there is work.
    work: Condvar,
    /// From the thread: a step is done.
    moved: Condvar,
    /// The end of the program has met a reader here that takes nothing: it waits for it only once.
    gave_up: AtomicBool,
}

impl WriteThread {
    /// Each write that the system takes is a step, so [`finish`] sees whether the reader takes something.
    fn write(&self, fd: i32, out: &mut Output, bytes: &[u8]) -> Result<(), Error> {
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = out.write_some(fd, rest)?;
            rest = rest.get(n..).unwrap_or_default();
            lock(&self.queue).steps += 1;
            self.moved.notify_all();
        }
        Ok(())
    }

    /// The thread: does the work of the list, and ends if there is none for a while.
    fn run(&self, fd: i32) {
        let mut q = lock(&self.queue);
        loop {
            let Some(item) = q.list.pop_front() else {
                q.busy = false;
                self.moved.notify_all();
                let r = self.work.wait_timeout_while(q, KEEP, |q| !q.busy);
                q = r.unwrap_or_else(PoisonError::into_inner).0;
                if !q.busy {
                    q.thread = false;
                    return;
                }
                continue;
            };
            let mut out = std::mem::take(&mut q.out);
            drop(q);
            let r = match item.work {
                Work::Bytes(bytes, from) => {
                    self.write(fd, &mut out, bytes.get(from..).unwrap_or_default())
                }
                Work::End => {
                    ep9_os::shutdown_write(fd);
                    Ok(())
                }
            };
            let errno = r.map_or_else(|e| uv::of(&e).1, |()| 0);
            let (id, token) = item.of;
            item.inbox.post(Event::Wrote(id, token, errno));
            q = lock(&self.queue);
            q.out = out;
        }
    }

    /// Puts `work` behind what waits; `q` is the lock of the queue.
    fn add(
        self: &Arc<Self>,
        rt: &Shared,
        mut q: MutexGuard<'_, Queue>,
        fd: i32,
        of: (u32, u32),
        work: Work,
    ) -> Result<(), Error> {
        if !q.thread {
            let own = Arc::clone(self);
            std::thread::Builder::new()
                .name("ep9-stdout".into())
                .stack_size(256 << 10)
                .spawn(move || own.run(fd))?;
            q.thread = true;
        }
        rt.lp.hold();
        let inbox = rt.stdio.inbox(rt);
        q.list.push_back(Item { of, work, inbox });
        q.busy = true;
        self.work.notify_one();
        Ok(())
    }

    /// Adds a short text of the console to the one that waits as the last of the list. The two are not longer
    /// than what a pipe takes as a whole, so no other program can write between them and cut a line.
    fn join(&self, text: &[u8]) -> bool {
        const WHOLE: usize = if cfg!(target_os = "linux") { 4096 } else { 512 };
        let mut q = lock(&self.queue);
        // (after `setBlocking` a write comes back when its text is out)
        let blocking = q.blocking;
        match q.list.back_mut() {
            Some(Item {
                of: (0, 0),
                work: Work::Bytes(b, 0),
                ..
            }) if !blocking && b.len() + text.len() <= WHOLE => {
                b.extend_from_slice(text);
                true
            }
            _ => false,
        }
    }

    /// The queue `q` once nothing waits in it.
    fn idle<'q>(&self, q: MutexGuard<'q, Queue>) -> MutexGuard<'q, Queue> {
        let r = self.moved.wait_while(q, |q| q.busy);
        r.unwrap_or_else(PoisonError::into_inner)
    }

    /// Something waits, or another thread writes now.
    fn waits(&self) -> bool {
        use std::sync::TryLockError::{Poisoned, WouldBlock};
        match self.queue.try_lock() {
            Ok(q) => q.busy,
            Err(Poisoned(q)) => q.get_ref().busy,
            Err(WouldBlock) => true,
        }
    }

    /// Waits until nothing waits, and calls `moved` each time that the reader has taken something. False: the
    /// reader is there and took nothing for [`LAST_WAIT`] (`end`: or less).
    fn settle(&self, moved: impl Fn(), end: &EndWait) -> bool {
        let mut q = lock(&self.queue);
        let mut since = Instant::now();
        while q.busy {
            if since.elapsed() >= end.limit(LAST_WAIT) {
                return false;
            }
            let seen = q.steps;
            let r = self.moved.wait_timeout(q, LOOK);
            q = r.unwrap_or_else(PoisonError::into_inner).0;
            if q.steps != seen {
                since = Instant::now();
                moved();
            }
        }
        true
    }
}

/// The writes to stdout and stderr of a program: its runtimes, one on each thread, share them.
#[derive(Clone)]
pub(crate) struct Outs([Arc<WriteThread>; 2]);

/// What the thread of a reader and JS tell each other.
#[derive(Default)]
struct Order {
    /// JS wants a chunk.
    want: bool,
    /// A chunk waits for its turn.
    full: bool,
    closed: bool,
}

struct ReadThread {
    order: Mutex<Order>,
    changed: Condvar,
    gate: Gate,
}

impl ReadThread {
    fn tell(&self, f: impl FnOnce(&mut Order)) {
        f(&mut lock(&self.order));
        self.changed.notify_one();
    }

    /// The thread ends.
    fn close(&self) {
        self.tell(|o| o.closed = true);
        self.gate.cancel();
    }

    /// Waits until JS wants a chunk and has taken the one before. False: closed.
    fn wanted(&self) -> bool {
        let mut o = lock(&self.order);
        while !o.closed && (!o.want || o.full) {
            o = self.changed.wait(o).unwrap_or_else(PoisonError::into_inner);
        }
        !o.closed
    }

    /// JS still wants the chunk that is there now: it is taken for it.
    fn take_place(&self) -> bool {
        let mut o = lock(&self.order);
        let yes = o.want && !o.closed;
        o.full = yes;
        yes
    }

    /// The thread: ends after the end of the file, an error, or a close.
    fn run(&self, id: u32, fd: i32, inbox: &Inbox) {
        let mut buf: Vec<u8> = vec![0; CHUNK];
        let mut input = Input::default();
        while self.wanted() {
            match self.gate.wait(fd) {
                Ok(Wait::Cancelled) => continue,
                Ok(Wait::Ready) => {}
                Err(e) => return inbox.post(Event::Read(id, Err(e))),
            }
            if !self.take_place() {
                continue;
            }
            match input.read(fd, &mut buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => self.tell(|o| o.full = false),
                Err(e) => return inbox.post(Event::Read(id, Err(e))),
                Ok(n) => {
                    let chunk = buf.get(..n).unwrap_or_default().to_vec();
                    inbox.post(Event::Read(id, Ok(chunk)));
                    if n == 0 {
                        return;
                    }
                }
            }
        }
    }
}

/// A stream that `lib/tty.js` opened.
struct Stream {
    fd: i32,
    reader: Option<Arc<ReadThread>>,
    /// JS wants chunks.
    reading: bool,
    refed: bool,
    /// The end or an error came: no chunk comes after it.
    ended: bool,
    /// It holds the loop.
    holds: bool,
    /// A chunk that came after `readStop`: the next `readStart` gets it.
    parked: Option<Event>,
    /// The bytes that were written or that wait.
    written: u64,
}

/// What [`State::asked`] and `consoleState` say about the console of a file: a direct write is the same as
/// one through the stream; values have colors.
const DIRECT: u8 = 1;
const COLORED: u8 = 2;

/// Whose stream `console` writes to.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Bound {
    /// It has written nothing yet.
    #[default]
    Unknown,
    /// The stream of the runtime.
    Own,
    /// Another one that the program put into `process`.
    Other,
}

/// The streams of a runtime.
#[derive(Default)]
pub(crate) struct State {
    events: Arc<Mutex<VecDeque<Event>>>,
    streams: RefCell<BTreeMap<u32, Stream>>,
    last: Cell<u32>,
    /// Those of stdout and stderr, and the others by file number.
    outs: [OnceCell<Arc<WriteThread>>; 2],
    writers: RefCell<BTreeMap<i32, Arc<WriteThread>>>,
    /// The kinds of stdout and stderr, once they were asked.
    kinds: [Cell<Option<FdKind>>; 2],
    /// `console.log` and `console.error`.
    bound: [Cell<Bound>; 2],
    /// The answer for a file, for the write that follows it with no JS code between.
    asked: Cell<Option<(i32, u8)>>,
    /// JS has made `process.stdout` and `process.stderr`; the number of its stream, or 0.
    made: [Cell<Option<u32>>; 2],
    /// The bytes that the console and [`fast_write`] have written to stdout and stderr past their streams.
    past: [Cell<u64>; 2],
    /// JS has made `process`: a program can have changed its environment.
    process: Cell<bool>,
    /// The environment of the start has FORCE_COLOR.
    forced: OnceCell<bool>,
    modes: RefCell<TtyModes>,
    /// By the number of a terminal in another mode: a SIGTERM that ends the process gives the mode back first.
    before_end: RefCell<BTreeMap<i32, BeforeEnd>>,
}

impl State {
    /// The streams of a runtime; `outs`: those of the program, for a worker.
    pub(crate) fn new(outs: Option<Outs>) -> State {
        State {
            outs: match outs {
                Some(Outs(outs)) => outs.map(OnceCell::from),
                None => Default::default(),
            },
            ..State::default()
        }
    }

    /// stdout and stderr, for a worker of this runtime.
    pub(super) fn outs(&self) -> Outs {
        Outs([1, 2].map(|fd| {
            let writer = self.writer(fd);
            lock(&writer.queue).shared = true;
            writer
        }))
    }

    /// No write followed the answer of [`colors`].
    pub(super) fn forget(&self) {
        self.asked.set(None);
    }

    /// `process` was made.
    pub(super) fn process_made(&self) {
        self.process.set(true);
    }

    fn forced(&self, rt: &Shared) -> bool {
        *self.forced.get_or_init(|| match rt.workers.env() {
            Some(pairs) => pairs.iter().any(|(name, _)| name == "FORCE_COLOR"),
            None => std::env::var_os("FORCE_COLOR").is_some(),
        })
    }
}

const HOST: [(&str, u32, HostFn); 19] = [
    ("errors", 0, event_target::host_errors),
    ("load", 1, host_load),
    ("kind", 1, kind),
    ("isTTY", 1, is_tty),
    ("windowSize", 1, window_size),
    ("setMode", 2, set_mode),
    ("prepare", 1, prepare),
    ("open", 1, open),
    ("close", 1, close),
    ("readStart", 1, read_start),
    ("readStop", 1, read_stop),
    ("setRef", 2, set_ref),
    ("setBlocking", 2, set_blocking),
    ("write", 3, write),
    ("fast", 1, fast),
    ("bytesWritten", 1, bytes_written),
    ("shutdown", 2, shutdown),
    ("writeFile", 2, write_file),
    ("madeStream", 1, made),
];

/// Makes the record `ep9:stdio`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let process = get(cx, k, "node:process")?;
    let errors = get(cx, k, uv::RECORD)?;
    let n = object_of(cx, &HOST, k.into())?;
    let (epipe, einval) = match cfg!(windows) {
        true => (-4047, -4071),
        false => (-32, -22),
    };
    cx.create_data_property_or_throw(n, "EPIPE", Local::int32(epipe))?;
    cx.create_data_property_or_throw(n, "EINVAL", Local::int32(einval))?;
    let worker = Local::boolean(shared(cx)?.workers.is_worker());
    cx.create_data_property_or_throw(n, "worker", worker)?;
    let f = run_lib(cx, "node:tty", include_str!("lib/tty.js"))?;
    cx.call(f, Local::undefined(), &[process, n.into(), errors])
}

/// Makes the record `ep9:colors`.
pub(super) fn make_colors<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let process = get(cx, k, "node:process")?;
    let errors = get(cx, k, event_target::ERRORS)?;
    let load = cx.new_builtin_closure(host_load, "load", 1, k);
    let f = run_lib(cx, "node:internal/tty", include_str!("lib/colors.js"))?;
    cx.call(f, Local::undefined(), &[process, errors, load.into()])
}

// ---- the files -------------------------------------------------------------------------------------

/// The kind of a file for this runtime: captured output is a file. That of stdout and stderr is asked
/// once: they do not change (node asks when it makes the stream).
fn kind_of(rt: &Shared, fd: i32) -> FdKind {
    match (&rt.out, fd) {
        (Out::Capture(_), 1 | 2) => FdKind::File,
        (_, 1 | 2) => {
            let known = place(&rt.stdio.kinds, fd);
            let kind = known.get().unwrap_or_else(|| ep9_os::fd_kind(fd));
            known.set(Some(kind));
            kind
        }
        _ => ep9_os::fd_kind(fd),
    }
}

/// `n.kind(fd)`: TTY, FILE, PIPE, or UNKNOWN.
fn kind<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let name = match kind_of(&rt, uv::int(args.get(0))) {
        FdKind::Tty => "TTY",
        FdKind::File => "FILE",
        FdKind::Pipe | FdKind::Tcp => "PIPE",
        FdKind::Udp | FdKind::Unknown => "UNKNOWN",
    };
    Ok(cx.new_string(name)?.into())
}

/// `n.isTTY(fd)`.
pub(super) fn is_tty<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let tty = ep9_os::fd_kind(uv::int(args.get(0))) == FdKind::Tty;
    Ok(Local::boolean(tty))
}

/// `n.windowSize(fd)`: `[columns, rows]`, or the errno.
fn window_size<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match ep9_os::window_size(uv::int(args.get(0))) {
        Err(e) => Ok(Local::int32(uv::of(&e).1)),
        Ok((columns, rows)) => {
            let a = cx.new_array();
            for (i, n) in [(0, columns), (1, rows)] {
                cx.create_data_property_index_or_throw(a, i, Local::number(f64::from(n)))?;
            }
            Ok(a.into())
        }
    }
}

/// `n.setMode(fd, mode)`: 0 normal, 1 raw, 2 io; gives 0 or the errno.
fn set_mode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mode = match uv::int(args.get(1)) {
        0 => TtyMode::Normal,
        1 => TtyMode::Raw,
        _ => TtyMode::Io,
    };
    let rt = shared(cx)?;
    let fd = uv::int(args.get(0));
    let r = change_mode(&rt.stdio, fd, mode);
    Ok(Local::int32(r.map_or_else(|e| uv::of(&e).1, |()| 0)))
}

/// The exit of the process puts the first mode back, but a SIGTERM is no exit: so there is a guard as long as the mode
/// is another one, from before the change until after the way back. With no guard (its error) nothing changes.
fn change_mode(io: &State, fd: i32, mode: TtyMode) -> Result<(), Error> {
    let mut guards = io.before_end.borrow_mut();
    let guard = match mode == TtyMode::Normal || guards.contains_key(&fd) {
        true => None,
        false => Some(before_end(ep9_os::reset_ttys)?),
    };
    io.modes.borrow_mut().set(fd, mode)?;
    if mode == TtyMode::Normal {
        guards.remove(&fd);
    }
    guards.extend(guard.map(|guard| (fd, guard)));
    Ok(())
}

fn prepare<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ep9_os::prepare_terminal(uv::int(args.get(0)));
    Ok(Local::undefined())
}

// ---- reads -----------------------------------------------------------------------------------------

/// The stream number of an argument.
fn id_of(args: &Args<'_>) -> u32 {
    uv::int(args.get(0)).cast_unsigned()
}

impl State {
    fn inbox(&self, rt: &Shared) -> Inbox {
        Inbox {
            list: Arc::clone(&self.events),
            waker: rt.lp.waker(),
        }
    }

    /// Changes the stream `id`, then lets it hold the loop or not.
    fn change<R>(&self, rt: &Shared, id: u32, f: impl FnOnce(&mut Stream) -> R) -> Option<R> {
        let mut all = self.streams.borrow_mut();
        let s = all.get_mut(&id)?;
        let r = f(s);
        let holds = s.reading && s.refed && !s.ended;
        if holds != s.holds {
            s.holds = holds;
            if holds {
                rt.lp.hold();
            } else {
                rt.lp.release();
            }
        }
        Some(r)
    }
}

/// `n.open(fd)`: the number of a new stream on `fd`.
fn open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let id = rt.stdio.last.get() + 1;
    rt.stdio.last.set(id);
    let s = Stream {
        fd: uv::int(args.get(0)),
        reader: None,
        reading: false,
        refed: true,
        ended: false,
        holds: false,
        parked: None,
        written: 0,
    };
    rt.stdio.streams.borrow_mut().insert(id, s);
    Ok(Local::number(f64::from(id)))
}

/// `n.close(id)`: the stream is gone; its file stays open.
fn close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let id = id_of(&args);
    rt.stdio.change(&rt, id, |s| s.reading = false);
    let old = rt.stdio.streams.borrow_mut().remove(&id);
    if let Some(r) = old.and_then(|s| s.reader) {
        r.close();
    }
    Ok(Local::undefined())
}

fn read_start<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let id = id_of(&args);
    let inbox = rt.stdio.inbox(&rt);
    let failed = rt.stdio.change(&rt, id, |s| {
        s.reading = true;
        if let Some(e) = s.parked.take() {
            // (the thread goes on when this chunk was taken: nobody asks again if JS wants more then)
            if let Some(r) = &s.reader {
                r.tell(|o| o.want = true);
            }
            inbox.post(e);
            return None;
        }
        if s.ended {
            return None;
        }
        if let Some(r) = &s.reader {
            r.tell(|o| o.want = true);
            return None;
        }
        let start = || -> Result<Arc<ReadThread>, Error> {
            let r = Arc::new(ReadThread {
                order: Mutex::new(Order {
                    want: true,
                    ..Order::default()
                }),
                changed: Condvar::new(),
                gate: Gate::new()?,
            });
            let (own, fd, inbox) = (Arc::clone(&r), s.fd, inbox.clone());
            std::thread::Builder::new()
                .name("ep9-stdin".into())
                .stack_size(256 << 10)
                .spawn(move || own.run(id, fd, &inbox))?;
            Ok(r)
        };
        match start() {
            Ok(r) => s.reader = Some(r),
            Err(e) => return Some(e),
        }
        None
    });
    if let Some(Some(e)) = failed {
        inbox.post(Event::Read(id, Err(e)));
    }
    Ok(Local::undefined())
}

fn read_stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let reader = rt.stdio.change(&rt, id_of(&args), |s| {
        s.reading = false;
        s.reader.clone()
    });
    if let Some(Some(r)) = reader {
        r.tell(|o| o.want = false);
        r.gate.cancel();
    }
    Ok(Local::undefined())
}

/// `n.setRef(id, on)`.
fn set_ref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let on = cx.to_boolean(args.get(1));
    rt.stdio.change(&rt, id_of(&args), |s| s.refed = on);
    Ok(Local::undefined())
}

// ---- writes ----------------------------------------------------------------------------------------

impl State {
    fn writer(&self, fd: i32) -> Arc<WriteThread> {
        Arc::clone(match fd {
            1 | 2 => place(&self.outs, fd).get_or_init(Arc::default),
            _ => return Arc::clone(self.writers.borrow_mut().entry(fd).or_default()),
        })
    }

    /// `n` more bytes went to `fd` past its stream.
    fn past(&self, fd: i32, n: usize) {
        let past = place(&self.past, fd);
        past.set(past.get() + n as u64);
    }
}

/// Writes what the pipe `fd` takes now of `bytes`; the rest goes to its list, and a thread writes it.
/// `Ok(true)`: all is written.
fn write_pipe(
    rt: &Shared,
    fd: i32,
    (id, token): (u32, u32),
    bytes: Cow<'_, [u8]>,
) -> Result<bool, Error> {
    rt.out.flush();
    let writer = rt.stdio.writer(fd);
    let mut q = lock(&writer.queue);
    let mut from = std::mem::take(&mut q.early);
    if q.blocking {
        let rest = bytes.get(from..).unwrap_or_default();
        return (writer.idle(q).out.write_all(fd, rest)).map(|()| true);
    }
    if !q.busy {
        // (one try, as node: a second one could write more because the reader took some bytes meanwhile)
        from += q.out.write_now(fd, bytes.get(from..).unwrap_or_default())?;
        if from >= bytes.len() {
            return Ok(true);
        }
    }
    let work = match bytes {
        Cow::Owned(bytes) => Work::Bytes(bytes, from),
        Cow::Borrowed(bytes) => Work::Bytes(bytes.get(from..).unwrap_or_default().to_vec(), 0),
    };
    writer.add(rt, q, fd, (id, token), work)?;
    Ok(false)
}

/// Writes all of `bytes` behind what waits for the file, and waits for the reader.
fn write_file_now(rt: &Shared, fd: i32, bytes: &[u8]) -> Result<(), Error> {
    if let (Out::Capture(_), 1 | 2) = (&rt.out, fd) {
        rt.out.print(bytes);
        return Ok(());
    }
    rt.out.flush();
    let writer = rt.stdio.writer(fd);
    let mut q = writer.idle(lock(&writer.queue));
    q.out.write_all(fd, bytes)
}

/// `n.setBlocking(id, on)`.
fn set_blocking<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let on = cx.to_boolean(args.get(1));
    if let Some(fd) = rt.stdio.change(&rt, id_of(&args), |s| s.fd) {
        lock(&rt.stdio.writer(fd).queue).blocking = on;
    }
    Ok(Local::undefined())
}

/// `n.bytesWritten(id)`. The bytes of the console count for the stream of the runtime.
fn bytes_written<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let (io, id) = (&rt.stdio, id_of(&args));
    let (fd, mut n) = io
        .change(&rt, id, |s| (s.fd, s.written))
        .unwrap_or_default();
    if matches!(fd, 1 | 2) && place(&io.made, fd).get() == Some(id) {
        n += place(&io.past, fd).get();
    }
    Ok(Local::number(n as f64))
}

/// `n.write(id, chunk, token)`: the count of bytes if all is written, a negative errno, or undefined: the
/// event `Wrote` with `token` comes later.
fn write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let bytes = chunk_bytes(cx, args.get(1))?;
    let (id, token) = (id_of(&args), uv::int(args.get(2)).cast_unsigned());
    let Some(fd) = rt.stdio.change(&rt, id, |s| s.fd) else {
        return Ok(Local::number(0.0));
    };
    let len = bytes.len();
    let r = write_pipe(&rt, fd, (id, token), Cow::Owned(bytes));
    if r.is_ok() {
        rt.stdio.change(&rt, id, |s| s.written += len as u64);
    }
    Ok(match r {
        Ok(true) => Local::number(len as f64),
        Ok(false) => Local::undefined(),
        Err(e) => Local::int32(uv::of(&e).1),
    })
}

/// `n.fast(fd)`: a function for the texts of stdout or stderr, see [`fast_write`].
fn fast<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let fd = uv::int(args.get(0));
    if kind_of(&rt, fd) == FdKind::File {
        lock(&rt.stdio.writer(fd).queue).blocking = true;
    }
    let f = cx.new_builtin_closure(fast_write, "write", 1, Local::int32(fd));
    Ok(f.into())
}

/// Writes a text or the bytes of a view and gives true if all of it is written. Else false (also for another
/// value: the stream has the error for it), and the stream goes its usual way: its next [`write()`] has the
/// same chunk, and what is written of it now is not written again.
fn fast_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let fd = uv::int(cx.closure_data(args.callee()));
    let chunk = args.get(0);
    if chunk.as_string().is_none() {
        if !super::process::is_view(cx, chunk) {
            return Ok(Local::boolean(false));
        }
        // The bytes of a Buffer go to the file from their place. (Another thread may change shared ones. With no
        // bytes the buffer can be a detached one: node throws for some of them.)
        if let Some((buffer, from, len)) = crate::web::buffer_source(cx, chunk)?
            && !cx.is_shared_array_buffer(buffer)
        {
            let done =
                len > 0 && cx.fill_buffer_bytes(buffer, from, len, |b| write_whole(&rt, fd, b))?;
            return Ok(Local::boolean(done));
        }
    }
    let bytes = chunk_bytes(cx, chunk)?;
    Ok(Local::boolean(write_whole(&rt, fd, &bytes)))
}

/// True if all of `bytes` is written now; else `early` says how much.
fn write_whole(rt: &Shared, fd: i32, bytes: &[u8]) -> bool {
    if matches!(rt.out, Out::Capture(_)) {
        rt.out.print(bytes);
        return true;
    }
    rt.out.flush();
    let writer = rt.stdio.writer(fd);
    let mut q = lock(&writer.queue);
    let done = if q.blocking {
        q = writer.idle(q);
        q.out.write_all(fd, bytes).is_ok()
    } else if q.shared {
        // (a part could not wait for its rest: another thread may write between this and the next `write`)
        false
    } else {
        let n = match q.busy {
            true => 0,
            false => q.out.write_now(fd, bytes).unwrap_or(0),
        };
        q.early = if n < bytes.len() { n } else { 0 };
        n == bytes.len()
    };
    if done {
        rt.stdio.past(fd, bytes.len());
    }
    done
}

/// `n.shutdown(id, token)`: the other end of a local socket gets the end of the data, behind the writes
/// that wait (the stream does not know those of the console); then the event `Wrote` comes.
fn shutdown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let (id, token) = (id_of(&args), uv::int(args.get(1)).cast_unsigned());
    if let Some(fd) = rt.stdio.change(&rt, id, |s| s.fd) {
        rt.out.flush();
        let writer = rt.stdio.writer(fd);
        let q = lock(&writer.queue);
        if q.busy && writer.add(&rt, q, fd, (id, token), Work::End).is_ok() {
            return Ok(Local::undefined());
        }
        ep9_os::shutdown_write(fd);
    }
    rt.lp.hold();
    rt.stdio.inbox(&rt).post(Event::Wrote(id, token, 0));
    Ok(Local::undefined())
}

/// `n.writeFile(fd, chunk)`: 0, or the errno.
pub(super) fn write_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let bytes = chunk_bytes(cx, args.get(1))?;
    let r = write_file_now(&rt, uv::int(args.get(0)), &bytes);
    Ok(Local::int32(r.map_or_else(|e| uv::of(&e).1, |()| 0)))
}

/// `n.hasStreams()`: a stream was opened.
pub(super) fn has_streams<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(shared(cx)?.stdio.last.get() != 0))
}

/// The end of the run, while JS can still run: a stream gives its file one write at a time, and the others wait
/// in JS. They go to the list of the thread here, so that [`settle`] sees them. Their callbacks do not run.
pub(crate) fn hand_over<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let made = shared(cx)?.stdio.made.iter().any(|m| m.get().is_some());
    if made && let Some(f) = keep::hook(cx, k, "handOver")? {
        cx.call(f, Local::undefined(), &[])?;
    }
    Ok(())
}

/// Bytes of the runtime itself (`print`, a warning) for stdout (1) or stderr (2): behind what waits there.
pub(crate) fn print_behind(rt: &Shared, fd: i32, bytes: &[u8]) {
    // (the lock stays for the write: it does not come into the middle of one of another thread)
    let q = place(&rt.stdio.outs, fd).get().map(|w| lock(&w.queue));
    if q.as_ref().is_some_and(|q| q.busy) {
        drop(q);
        // (an error is the end of the reader: nobody misses the bytes)
        let _ = write_direct(rt, fd, bytes);
    } else if fd == 2 {
        rt.out.print_err(bytes);
    } else {
        rt.out.print(bytes);
    }
}

/// The end of the run: ends the threads that read, and waits for the writes that wait ([`settle`]). Then the
/// terminal gets its first mode back. The end of a worker leaves stdout, stderr and the terminal to the program.
pub(crate) fn finish(rt: &Shared) {
    rt.out.flush();
    end(rt);
}

/// [`finish`] while a worker hangs in a call of the system: it can be a `print`, which has the lock of std's buffer.
pub(crate) fn finish_beside(rt: &Shared) {
    let flushed = beside(&rt.signals.end_waits(), |_| {
        Out::Inherit.flush();
        true
    });
    if !flushed {
        // (that buffer is the one of stdout; stderr can have a reader)
        rt.stdio.writer(1).gave_up.store(true, Ordering::Relaxed);
    }
    end(rt);
}

fn end(rt: &Shared) {
    for r in rt
        .stdio
        .streams
        .borrow()
        .values()
        .filter_map(|s| s.reader.as_ref())
    {
        r.close();
    }
    settle(rt);
    if !rt.workers.is_worker() {
        ep9_os::reset_ttys();
    }
    rt.stdio.before_end.take();
}

/// Waits for the writes that wait, but not longer than [`LAST_WAIT`] for a reader that takes nothing, and only
/// once for such a reader; a signal that comes now for a listener makes it short ([`EndWait`]). The text of the
/// error that ends the program comes behind them too. In a worker: only for those to files of its own.
///
/// Each file has a wait of its own, so one that nobody reads takes no time from the others.
pub(crate) fn settle(rt: &Shared) {
    let io = &rt.stdio;
    let mut writers: Vec<Arc<WriteThread>> = Vec::new();
    if !rt.workers.is_worker() {
        writers.extend(io.outs.iter().filter_map(OnceCell::get).cloned());
    }
    writers.extend(io.writers.borrow().values().cloned());
    writers.retain(|w| !w.gave_up.load(Ordering::Relaxed) && w.waits());
    let end = rt.signals.end_waits();
    for w in writers {
        let done = match rt.workers.any() {
            true => {
                let (own, w) = (end.clone(), Arc::clone(&w));
                beside(&end, move |tell| {
                    let moved = || {
                        let _ = tell.send(News::Moved);
                    };
                    w.settle(moved, &own)
                })
            }
            false => w.settle(|| {}, &end),
        };
        if !done {
            w.gave_up.store(true, Ordering::Relaxed);
        }
    }
}

/// What the thread of [`beside`] tells.
enum News {
    /// The reader has taken something.
    Moved,
    /// All is done; false: the reader takes nothing.
    Done(bool),
}

/// Runs `work` on another thread, because a worker that hangs in a write can have the lock of its file for ever.
/// Gives what `work` gives, or false once it has told nothing for [`LAST_WAIT`] (`end`: or less).
fn beside(end: &EndWait, work: impl FnOnce(&Sender<News>) -> bool + Send + 'static) -> bool {
    let (tell, news) = channel::<News>();
    let thread = std::thread::Builder::new().spawn(move || {
        let done = work(&tell);
        let _ = tell.send(News::Done(done));
    });
    // (no thread: the system gives nothing any more, so the texts go with the program)
    let mut since = Instant::now();
    while thread.is_ok() && since.elapsed() < end.limit(LAST_WAIT) {
        match news.recv_timeout(LOOK) {
            Ok(News::Moved) => since = Instant::now(),
            Ok(News::Done(done)) => return done,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    false
}

// ---- events ----------------------------------------------------------------------------------------

/// The event of one [`Task::Stream`] if it needs a turn.
pub(crate) fn take_event(rt: &Shared) -> Option<Event> {
    let e = lock(&rt.stdio.events).pop_front()?;
    match e {
        Event::Wrote(id, ..) => {
            rt.lp.release();
            // (the console waits for no answer; a stream that was closed needs none)
            rt.stdio.streams.borrow().contains_key(&id).then_some(e)
        }
        Event::Read(id, ref r) => {
            let last = !r.as_ref().is_ok_and(|b| !b.is_empty());
            let mut e = Some(e);
            rt.stdio.change(rt, id, |s| {
                if s.reading {
                    s.ended |= last;
                    if let Some(r) = &s.reader {
                        r.tell(|o| o.full = false);
                    }
                } else {
                    s.parked = e.take();
                }
            })?;
            e
        }
    }
}

/// The turn of an event.
pub(crate) fn deliver<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, e: Event) -> JsResult<()> {
    let Some(f) = keep::hook(cx, k, "stream")? else {
        return Ok(());
    };
    let number = |n: u32| Local::number(f64::from(n));
    let (id, kind, value, data) = match e {
        Event::Wrote(id, token, errno) => (id, 3, number(token), Local::int32(errno)),
        Event::Read(id, Err(e)) => (id, 2, Local::int32(uv::of(&e).1), Local::undefined()),
        Event::Read(id, Ok(b)) if b.is_empty() => (id, 1, Local::undefined(), Local::undefined()),
        Event::Read(id, Ok(b)) => {
            let chunk = buffer::new_buffer(cx, k, &b)?;
            (id, 0, Local::undefined(), chunk)
        }
    };
    let args = [number(id), Local::int32(kind), value, data];
    cx.call(f, Local::undefined(), &args)?;
    Ok(())
}

// ---- the console -----------------------------------------------------------------------------------

/// The place of stdout (1) or stderr (2) in the two pairs of [`State`].
fn place<T>(pair: &[T; 2], fd: i32) -> &T {
    let [out, err] = pair;
    if fd == 2 { err } else { out }
}

/// `n.madeStream(fd)`: JS has made the stream of stdout or stderr now.
fn made<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let fd = uv::int(args.get(0));
    // (its handle is the last one; a file has none)
    let last = rt.stdio.streams.borrow();
    let id = last.last_key_value().filter(|(_, s)| s.fd == fd);
    place(&rt.stdio.made, fd).set(Some(id.map_or(0, |(id, _)| *id)));
    Ok(Local::undefined())
}

/// A write of the console past the stream. `Err`: the stream has to try it, and gives its error as node
/// does (a program that logs to a closed pipe ends).
fn write_direct(rt: &Shared, fd: i32, bytes: &[u8]) -> Result<(), Error> {
    match kind_of(rt, fd) {
        FdKind::Pipe | FdKind::Tcp if !cfg!(windows) => {
            if !rt.stdio.writer(fd).join(bytes) {
                write_pipe(rt, fd, (0, 0), Cow::Borrowed(bytes))?;
            }
        }
        _ => write_file_now(rt, fd, bytes)?,
    }
    rt.stdio.past(fd, bytes.len());
    Ok(())
}

/// The stream of `fd` is one of a terminal (never in a worker: node).
fn is_terminal(rt: &Shared, fd: i32) -> bool {
    kind_of(rt, fd) == FdKind::Tty && !rt.workers.is_worker()
}

/// How the console writes to `fd` now ([`DIRECT`], [`COLORED`]).
fn console_state(cx: &mut Cx<'_>, rt: &Shared, fd: i32) -> JsResult<u8> {
    let io = &rt.stdio;
    let tty = is_terminal(rt, fd);
    // (no program has touched `process`: the streams and the environment are those of the start)
    if !io.process.get() {
        place(&io.bound, fd).set(Bound::Own);
        if !io.forced(rt) && !tty {
            return Ok(DIRECT);
        }
    }
    let k = keep::of_global(cx)?;
    if !io.process.get() {
        get(cx, k, "node:process")?;
    }
    let f = keep::console_fn(cx, k)?;
    let own = place(&io.bound, fd).get() == Bound::Own;
    let known = i32::from(own) + 2 * i32::from(tty);
    let args = [Local::int32(fd), Local::int32(known)];
    let r = cx.call(f, Local::undefined(), &args)?;
    let bits = uv::int(r) as u8;
    if place(&io.bound, fd).get() == Bound::Unknown {
        let own = bits & DIRECT != 0;
        place(&io.bound, fd).set(if own { Bound::Own } else { Bound::Other });
    }
    Ok(bits)
}

/// `console.clear()`: hooks.clear, if stdout can be a terminal.
pub(super) fn clear(cx: &mut Cx<'_>) -> JsResult<()> {
    let rt = shared(cx)?;
    console_state(cx, &rt, 1)?;
    // (a program can write `isTTY` of a stream that it has)
    let own = place(&rt.stdio.bound, 1).get() == Bound::Own;
    if own && place(&rt.stdio.made, 1).get().is_none() && !is_terminal(&rt, 1) {
        return Ok(());
    }
    let k = keep::of_global(cx)?;
    get(cx, k, "node:process")?;
    if let Some(f) = keep::hook(cx, k, "clear")? {
        cx.call(f, Local::undefined(), &[])?;
    }
    Ok(())
}

/// Writes `text` of the console to stdout (1) or stderr (2): at once if no program can see a difference,
/// else through the stream in `process`.
pub(super) fn print<'s>(cx: &mut Cx<'s>, rt: &Shared, fd: i32, text: &str) -> JsResult<()> {
    let io = &rt.stdio;
    // (the stream of the runtime, and JS has never made it: nobody can have changed it)
    let own = place(&io.bound, fd).get() == Bound::Own && place(&io.made, fd).get().is_none();
    let bits = match io.asked.take() {
        Some((of, bits)) if of == fd => bits,
        _ if own => DIRECT,
        _ => console_state(cx, rt, fd)?,
    };
    if bits & DIRECT != 0 && write_direct(rt, fd, text.as_bytes()).is_ok() {
        return Ok(());
    }
    let k = keep::of_global(cx)?;
    get(cx, k, "node:process")?;
    if let Some(f) = keep::hook(cx, k, "console")? {
        let text = cx.new_string(text)?;
        cx.call(f, Local::undefined(), &[Local::int32(fd), text.into()])?;
    }
    Ok(())
}

/// node's `shouldColorize(stream)` for the console: the texts of values get colors. `quiet`: no JS code runs
/// between this and the write of the text, so [`print()`] does not ask again.
pub(super) fn colors(cx: &mut Cx<'_>, fd: i32, quiet: bool) -> JsResult<bool> {
    let rt = shared(cx)?;
    let bits = console_state(cx, &rt, fd)?;
    let colored = bits & COLORED != 0;
    // (the names of the colors are in objects of the program: a getter there is JS code)
    let keep = (quiet && !colored).then_some((fd, bits));
    rt.stdio.asked.set(keep);
    Ok(colored)
}
