//! The children that run beside the program (`child_process.spawn`): threads that wait, and one handle
//! of the loop for each child. Rust data only (rule G-1): `state.rs` `Shared` holds it.
//!
//! ```text
//!  a write to stdin          what the pipe takes goes out in the call, as in node
//!  a thread for its rest     ─► Written                           ┐
//!  a thread per output pipe  read ─► Data(i, bytes) .. Closed(i)  ├─► Inbox ─► the signal of the handle
//!  a thread for the end      Watch::wait ─► Source::End           ┘
//!  Task::Wake(handle) ─► each event that is there ─► one turn in child.rs, with its drain
//!  Task::End(handle)  ─► the end: one more call. The loop knows its place (`loop_/handles.rs`): behind all
//!                        that waits, or after the CLOSE of the streams if the loop was not busy
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The status | Only the thread of the loop takes it, at `Task::End`. So a signal before that can hit no other process, and no child stays as a zombie |
//! | A pipe | Its reader stops while the stream wants nothing, and has at most [`AHEAD`] parts on their way. The bell of the child ends a read or a write that waits, so a closed stream has no thread and no descriptor, also if a process that the child left behind holds the other end |
//! | The order | What a child wrote before its end comes before the end, as in node: the thread for the end first waits for the readers, at most [`LAST`] (a process that the child left behind can hold the pipes). So does the error of a write that the child did not read ([`LastWrite::last`]) |
//! | A child that did not start | Its streams end like those of a child that wrote nothing |
//! | The loop | The handle keeps it alive while the child runs (`unref` ends that), a stream reads, or a write is on its way |

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{Error, ErrorKind, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ep9_os::pipe::{Bell, PipeReader, PipeWriter};
use ep9_platform::child::{Child, Started, Watch};

use super::run::{self, End, Options, READ, kill, thread};
use crate::loop_::{Loop, Signal, Source};

/// The most parts of one pipe that wait for the program.
const AHEAD: usize = 4;

/// The number of Windows for a call that was canceled.
pub(super) const ERROR_OPERATION_ABORTED: i32 = 995;

/// The longest wait for the last bytes of the pipes of a child that has ended.
const LAST: Duration = Duration::from_millis(10);

/// What a thread tells the loop.
#[derive(Debug)]
pub(super) enum Event {
    /// Bytes of stdout (1) or stderr (2).
    Data(usize, Vec<u8>),
    /// The end of that pipe, or its error.
    Closed(usize, Result<()>),
    /// A write to stdin is done: the writer comes back from its thread.
    Written(Result<()>, Option<PipeWriter>),
    /// The end of stdin is out ([`Children::shut`]).
    Shut,
}

/// What a handle of [`Children::close`] tells the program in the CLOSE phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Closing {
    /// The stream with this number is closed.
    Stream(usize),
    /// The write to stdin that was on its way does not go on (Linux, macOS).
    Write,
}

/// The events of one child.
struct Inbox {
    events: Mutex<VecDeque<Event>>,
    signal: Signal,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inbox {
    fn send(&self, event: Event) {
        lock(&self.events).push_back(event);
        self.signal.send_from(Source::Pipe);
    }
}

/// What the stream of a pipe wants from the thread that reads it.
struct Demand {
    reading: bool,
    closed: bool,
    /// The parts that the program did not get yet.
    ahead: usize,
    /// The thread is at the end of the pipe.
    done: bool,
}

struct Tap {
    want: Mutex<Demand>,
    changed: Condvar,
}

impl Tap {
    fn change(&self, f: impl FnOnce(&mut Demand)) {
        f(&mut lock(&self.want));
        self.changed.notify_all();
    }

    /// Waits until the stream wants bytes; false: it is closed.
    fn next(&self) -> bool {
        let mut want = lock(&self.want);
        while !want.closed && (!want.reading || want.ahead >= AHEAD) {
            want = self
                .changed
                .wait(want)
                .unwrap_or_else(PoisonError::into_inner);
        }
        !want.closed
    }

    /// Waits until the thread has read all, or stopped, or it is `until`.
    fn last(&self, until: Instant) {
        let mut want = lock(&self.want);
        while !want.done && !want.closed && want.reading && want.ahead < AHEAD {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            let woke = self.changed.wait_timeout(want, left);
            want = woke.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// The writes to stdin whose word is not in the [`Inbox`] yet, for the thread that waits for the end.
#[derive(Default)]
struct LastWrite {
    count: Mutex<usize>,
    done: Condvar,
}

/// One write of [`LastWrite`]. It goes with the pipe, and its drop comes behind the word of the write on each way
/// out. (A count and no mark: the program can begin the next write between the word of this one and the drop.)
struct OnWay(Arc<LastWrite>);

impl Drop for OnWay {
    fn drop(&mut self) {
        *lock(&self.0.count) -= 1;
        self.0.done.notify_all();
    }
}

/// How long the end of a child waits for a write until it asks the pipe again.
const ASK: Duration = Duration::from_millis(50);

impl LastWrite {
    fn begin(self: &Arc<Self>) -> OnWay {
        *lock(&self.count) += 1;
        OnWay(Arc::clone(self))
    }

    /// The child has ended: a write that waits for it comes back now with its error, and the program hears of that
    /// before the end, as in node. If another process has the pipe (`ends` is false), the write goes on and the end
    /// does not wait. It asks more than once: on Windows a write that has just begun can look like one that ends.
    fn last(&self, ends: impl Fn() -> bool, until: Instant) {
        let mut count = lock(&self.count);
        while *count > 0 {
            let left = if ends() {
                ASK
            } else if cfg!(windows) {
                // (the thread that began the call has to run before the system says that it ends)
                until.saturating_duration_since(Instant::now())
            } else {
                Duration::ZERO
            };
            if left.is_zero() {
                return;
            }
            let woke = self.done.wait_timeout(count, left);
            count = woke.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// An output pipe of a child.
struct Output {
    tap: Arc<Tap>,
    /// `None`: a child that did not start.
    bell: Option<Arc<Bell>>,
    refed: bool,
    reading: bool,
    open: bool,
}

impl Output {
    /// The stream `i` with its thread. Its first bytes come with no `read`: node's stream asks for them
    /// when it is made.
    fn start(
        pipe: Option<PipeReader>,
        i: usize,
        inbox: &Arc<Inbox>,
        bell: Option<&Arc<Bell>>,
    ) -> Result<Output> {
        let output = Output {
            tap: Arc::new(Tap {
                want: Mutex::new(Demand {
                    reading: true,
                    closed: false,
                    ahead: 0,
                    done: pipe.is_none(),
                }),
                changed: Condvar::new(),
            }),
            bell: bell.cloned(),
            refed: true,
            reading: true,
            open: pipe.is_some(),
        };
        if let (Some(pipe), Some(bell)) = (pipe, bell) {
            let (tap, inbox, bell) = (Arc::clone(&output.tap), Arc::clone(inbox), Arc::clone(bell));
            thread(move || read_pipe(pipe, i, &tap, &inbox, &bell))?;
        }
        Ok(output)
    }

    #[inline(never)]
    fn close(&mut self) {
        self.tap.change(|w| w.closed = true);
        // (a pipe that is at its end has no thread)
        if std::mem::take(&mut self.open)
            && let Some(bell) = &self.bell
        {
            bell.ring();
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.close();
    }
}

/// Who has the stdin of a child.
enum Stdin {
    Closed,
    Idle(PipeWriter),
    /// The thread, until [`Event::Written`]. `last`: it closes then.
    Busy {
        last: bool,
    },
}

/// The stdin of a child.
struct Input {
    pipe: Stdin,
    /// The thread that writes what a pipe did not take at once: from its first use to the close.
    thread: Option<Sender<(PipeWriter, OnWay)>>,
    rest: Arc<LastWrite>,
    /// The stream is destroyed: the thread gives up.
    stop: Arc<AtomicBool>,
    bell: Option<Arc<Bell>>,
    refed: bool,
    /// The [`Event::Written`] that will come.
    writing: usize,
    /// [`Event::Shut`] comes before the next event of the child.
    shut: bool,
}

impl Input {
    fn new(pipe: Option<PipeWriter>, bell: Option<&Arc<Bell>>) -> Input {
        Input {
            pipe: pipe.map_or(Stdin::Closed, Stdin::Idle),
            thread: None,
            rest: Arc::default(),
            stop: Arc::default(),
            bell: bell.cloned(),
            refed: true,
            writing: 0,
            shut: false,
        }
    }

    /// Writes `bytes`; true: they are out, false: [`Event::Written`] will come.
    #[inline(never)]
    fn write(&mut self, bytes: Vec<u8>, inbox: &Arc<Inbox>) -> Result<bool> {
        let Stdin::Idle(pipe) = &mut self.pipe else {
            return Err(Error::from(ErrorKind::BrokenPipe));
        };
        // (from before the call on: the child can end in between)
        let way = self.rest.begin();
        if pipe.start(bytes)? {
            // (libuv on Windows has no write that is done at once: its word comes in a later phase)
            if cfg!(windows) {
                self.writing += 1;
                inbox.send(Event::Written(Ok(()), None));
            }
            return Ok(!cfg!(windows));
        }
        if self.thread.is_none()
            && let Some(bell) = &self.bell
        {
            let (to, parts) = channel::<(PipeWriter, OnWay)>();
            let (inbox, stop, bell) = (Arc::clone(inbox), Arc::clone(&self.stop), Arc::clone(bell));
            thread(move || write_pipe(&parts, &stop, &bell, &inbox))?;
            self.thread = Some(to);
        }
        let pipe = std::mem::replace(&mut self.pipe, Stdin::Busy { last: false });
        if let (Some(to), Stdin::Idle(pipe)) = (&self.thread, pipe)
            && to.send((pipe, way)).is_ok()
        {
            self.writing += 1;
            return Ok(false);
        }
        // (no thread has it, so no word would come)
        self.closed();
        Err(Error::from(ErrorKind::BrokenPipe))
    }

    /// The writer is back.
    fn written(&mut self, writer: Option<PipeWriter>) {
        self.writing = self.writing.saturating_sub(1);
        if let (Some(writer), Stdin::Busy { last }) = (writer, &self.pipe) {
            if *last {
                self.closed();
            } else {
                self.pipe = Stdin::Idle(writer);
            }
        }
    }

    /// Closes the pipe if this thread has it. With no more work the thread for the rest ends.
    fn closed(&mut self) -> Stdin {
        self.thread = None;
        std::mem::replace(&mut self.pipe, Stdin::Closed)
    }

    /// The end of stdin after the write that is on its way.
    fn end(&mut self) {
        if let Stdin::Busy { last } = &mut self.pipe {
            *last = true;
        } else {
            self.closed();
        }
    }

    /// The end of stdin now: a write that waits does not go on and does not keep the loop alive (uv_close).
    #[inline(never)]
    fn destroy(&mut self) {
        self.writing = 0;
        if let (Stdin::Busy { .. }, Some(bell)) = (self.closed(), &self.bell) {
            self.stop.store(true, Ordering::Release);
            bell.ring();
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.destroy();
    }
}

struct ChildState {
    /// `None`: it did not start.
    child: Option<Child>,
    /// The status was taken: the id of the child can belong to another process now.
    ended: bool,
    /// The signal that this process ended it with (Windows).
    sent: Option<i32>,
    refed: bool,
    inbox: Arc<Inbox>,
    input: Input,
    outputs: [Output; 2],
}

/// The ends of the pipes of a child that this process has, and what ends their waits.
#[derive(Default)]
struct Pipes {
    input: Option<PipeWriter>,
    outputs: [Option<PipeReader>; 2],
    bell: Option<Arc<Bell>>,
}

impl ChildState {
    /// Makes the handle and the threads of a child.
    #[inline(never)]
    fn start(lp: &Loop, watch: Option<Watch>, pipes: Pipes) -> Result<(u32, ChildState)> {
        let (id, signal) = lp
            .open_handle()
            .ok_or_else(|| Error::from(ErrorKind::OutOfMemory))?;
        let inbox = Arc::new(Inbox {
            events: Mutex::default(),
            signal,
        });
        let ended = watch.is_none();
        let bell = pipes.bell.as_ref();
        let probe = pipes.input.as_ref().map(PipeWriter::probe);
        let input = Input::new(pipes.input, bell);
        let threads = || {
            let [out, err] = pipes.outputs;
            let outputs = [
                Output::start(out, 1, &inbox, bell)?,
                Output::start(err, 2, &inbox, bell)?,
            ];
            if let Some(watch) = watch {
                let to = Arc::clone(&inbox);
                let [out, err] = outputs.each_ref().map(|o| Arc::clone(&o.tap));
                let rest = Arc::clone(&input.rest);
                thread(move || {
                    // (an error: the read of the status gives it)
                    let _ = watch.wait();
                    let until = Instant::now() + LAST;
                    out.last(until);
                    err.last(until);
                    if let Some(pipe) = probe {
                        rest.last(|| pipe.ends(), until);
                    }
                    to.signal.send_from(Source::End);
                })?;
            }
            Ok(outputs)
        };
        let outputs = match threads() {
            Ok(outputs) => outputs,
            Err(e) => {
                lp.close_handle(id);
                return Err(e);
            }
        };
        let running = ChildState {
            child: None,
            ended,
            sent: None,
            refed: true,
            inbox,
            input,
            outputs,
        };
        Ok((id, running))
    }

    fn keeps_alive(&self) -> bool {
        (self.refed && !self.ended)
            || (self.input.refed && self.input.writing > 0)
            || self.outputs.iter().any(|o| o.open && o.reading && o.refed)
    }

    fn finished(&self) -> bool {
        self.ended
            && matches!(self.input.pipe, Stdin::Closed)
            && self.outputs.iter().all(|o| !o.open)
    }
}

fn read_pipe(mut pipe: PipeReader, i: usize, tap: &Tap, inbox: &Inbox, bell: &Bell) {
    while tap.next() {
        let mut bytes = vec![0; READ];
        let end = match pipe.read(&mut bytes, bell) {
            Ok(None) => continue,
            Ok(Some(0)) => Ok(()),
            Ok(Some(n)) => {
                bytes.truncate(n);
                // (a small part must not hold the memory of a large one)
                bytes.shrink_to_fit();
                tap.change(|w| w.ahead += 1);
                inbox.send(Event::Data(i, bytes));
                continue;
            }
            Err(e) => Err(e),
        };
        drop(pipe);
        inbox.send(Event::Closed(i, end));
        tap.change(|w| w.done = true);
        return;
    }
}

fn write_pipe(
    parts: &Receiver<(PipeWriter, OnWay)>,
    stop: &AtomicBool,
    bell: &Bell,
    inbox: &Inbox,
) {
    while let Ok((mut pipe, way)) = parts.recv() {
        let end = loop {
            match pipe.finish(bell) {
                Ok(Some(())) => break Ok(()),
                Ok(None) if stop.load(Ordering::Acquire) => return,
                Ok(None) => {}
                Err(e) => break Err(e),
            }
        };
        inbox.send(Event::Written(end, Some(pipe)));
        drop(way);
    }
}

/// The children of a runtime by the handles of its loop.
#[derive(Default)]
pub(crate) struct Children {
    running: RefCell<HashMap<u32, ChildState>>,
    /// The streams and writes that end, by handles of their own: the child and what ends.
    closing: RefCell<HashMap<u32, (u32, Closing)>>,
}

impl Children {
    /// Starts a child: the id of its handle, and its process id.
    #[inline(never)]
    pub(super) fn spawn(&self, lp: &Loop, options: Options) -> Result<(u32, u32)> {
        let bell = Arc::new(Bell::new()?);
        let Started { mut child, pipes } = run::spawn(options)?;
        let pid = child.id();
        let start = || {
            let [input, out, err] = pipes;
            let pipes = Pipes {
                input: input.map(PipeWriter::new).transpose()?,
                outputs: [
                    out.map(PipeReader::new).transpose()?,
                    err.map(PipeReader::new).transpose()?,
                ],
                bell: Some(bell),
            };
            ChildState::start(lp, Some(child.watch()?), pipes)
        };
        match start() {
            Ok((id, mut running)) => {
                running.child = Some(child);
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

    /// The streams of a child that did not start: `pipes` says which of stdout and stderr is a pipe.
    #[inline(never)]
    pub(super) fn none(&self, lp: &Loop, pipes: [bool; 2]) -> Result<u32> {
        let (id, mut running) = ChildState::start(lp, None, Pipes::default())?;
        for (i, (o, open)) in (1..).zip(running.outputs.iter_mut().zip(pipes)) {
            o.open = open;
            if open {
                running.inbox.send(Event::Closed(i, Ok(())));
            }
        }
        self.running.borrow_mut().insert(id, running);
        // (with no pipe it is done)
        self.with(lp, id, |_| ());
        Ok(id)
    }

    /// Runs `f` on the child `id`, then sets the reference of its handle; the handle closes when the
    /// child and its pipes have ended. `None`: there is no such child any more.
    fn with<R>(&self, lp: &Loop, id: u32, f: impl FnOnce(&mut ChildState) -> R) -> Option<R> {
        let mut all = self.running.borrow_mut();
        let running = all.get_mut(&id)?;
        let r = f(running);
        Self::finish_with(lp, id, &mut all);
        Some(r)
    }

    #[inline(never)]
    fn finish_with(lp: &Loop, id: u32, all: &mut HashMap<u32, ChildState>) {
        let Some(running) = all.get(&id) else {
            return;
        };
        if running.finished() && lock(&running.inbox.events).is_empty() {
            all.remove(&id);
            lp.close_handle(id);
        } else {
            lp.set_handle_ref(id, running.keeps_alive());
        }
    }

    /// How many events of the child `id` this pass of the loop takes. On Linux and macOS the end of a pipe
    /// waits for the next pass if bytes of the pipe come in this one, as in node: libuv finds the end with
    /// its next read.
    pub(crate) fn events(&self, id: u32) -> usize {
        self.shut_first(id);
        let all = self.running.borrow();
        let Some(r) = all.get(&id) else {
            return 0;
        };
        let mut events = lock(&r.inbox.events);
        let wrote = |i: usize| {
            let mut all = events.iter();
            all.any(|e| matches!(e, Event::Data(n, _) if *n == i))
        };
        let wrote = [wrote(1), wrote(2)];
        if cfg!(windows) || wrote == [false; 2] {
            return events.len();
        }
        let waits = |e: &Event| {
            matches!(
                (e, wrote),
                (Event::Closed(1, _), [true, _]) | (Event::Closed(2, _), [_, true])
            )
        };
        let (ends, now): (VecDeque<Event>, VecDeque<Event>) = events.drain(..).partition(waits);
        let count = now.len();
        *events = now;
        if !ends.is_empty() {
            events.extend(ends);
            r.inbox.signal.send_from(Source::Pipe);
        }
        count
    }

    /// What the handle `id` tells: the child, and what of it ends.
    pub(super) fn closed(&self, id: u32) -> Option<(u32, Closing)> {
        self.closing.borrow_mut().remove(&id)
    }

    /// The next event of the child `id`.
    #[inline(never)]
    pub(super) fn next(&self, lp: &Loop, id: u32) -> Option<Event> {
        self.with(lp, id, |r| {
            let mut event = lock(&r.inbox.events).pop_front()?;
            match &mut event {
                Event::Data(i, _) => {
                    if let Some(o) = r.outputs.get(*i - 1) {
                        o.tap.change(|w| w.ahead -= 1);
                    }
                }
                Event::Closed(i, _) => {
                    if let Some(o) = r.outputs.get_mut(*i - 1) {
                        o.open = false;
                    }
                }
                Event::Written(_, writer) => {
                    let destroyed = matches!(r.input.pipe, Stdin::Closed);
                    r.input.written(writer.take());
                    // (Linux and macOS: [`Closing::Write`] tells of this write)
                    if destroyed && !cfg!(windows) {
                        return None;
                    }
                }
                Event::Shut => {}
            }
            Some(event)
        })?
    }

    /// Takes the status of the child `id`, which has ended. An error: nobody knows how it ended.
    #[inline(never)]
    pub(super) fn take_end(&self, lp: &Loop, id: u32) -> Result<End> {
        let end = self.with(lp, id, |r| {
            r.ended = true;
            // (no wait here: the loop would stand still)
            let status = r.child.as_mut().map(Child::try_end).transpose()?;
            let status = status.flatten().ok_or(ErrorKind::NotFound)?;
            Ok(run::end_of(status, r.sent))
        });
        end.unwrap_or_else(|| Err(Error::from(ErrorKind::NotFound)))
    }

    /// Sends a signal; `Ok(false)`: the child has ended.
    #[inline(never)]
    pub(super) fn kill(&self, lp: &Loop, id: u32, signal: i32) -> Result<bool> {
        let sent = self.with(lp, id, |r| {
            let Some(child) = r.child.as_mut().filter(|_| !r.ended) else {
                return Ok(false);
            };
            // Windows: a process that ended by itself keeps its own status, and one that a signal ends has
            // that signal.
            if cfg!(windows) && ((signal != 0 && r.sent.is_some()) || child.try_end()?.is_some()) {
                return Ok(false);
            }
            kill(child, signal)?;
            if signal != 0 {
                r.sent = Some(signal);
            }
            Ok(true)
        });
        sent.unwrap_or(Ok(false))
    }

    /// `unref` and `ref` of the child (`stream` is `None`) or of one of its streams.
    #[inline(never)]
    pub(super) fn set_ref(&self, lp: &Loop, id: u32, stream: Option<usize>, refed: bool) {
        self.with(lp, id, |r| match stream {
            None => r.refed = refed,
            Some(0) => r.input.refed = refed,
            Some(i) => {
                if let Some(o) = r.outputs.get_mut(i - 1) {
                    o.refed = refed;
                }
            }
        });
    }

    /// The stream `i` (1 or 2) wants bytes, or wants none now.
    #[inline(never)]
    pub(super) fn read(&self, lp: &Loop, id: u32, i: usize, on: bool) {
        self.with(lp, id, |r| {
            if let Some(o) = r.outputs.get_mut(i - 1) {
                o.reading = on;
                o.tap.change(|w| w.reading = on);
            }
        });
    }

    /// Writes to stdin, as far as the pipe takes the bytes in the call: they are on their way also if the
    /// program ends right after it. True: all are out; false: [`Event::Written`] will say so.
    #[inline(never)]
    pub(super) fn write(&self, lp: &Loop, id: u32, bytes: Vec<u8>) -> Result<bool> {
        let written = self.with(lp, id, |r| r.input.write(bytes, &r.inbox));
        written.unwrap_or_else(|| Err(Error::from(ErrorKind::BrokenPipe)))
    }

    /// Closes the stream `i` (0: stdin) now. The program hears of it in the CLOSE phase of the loop
    /// ([`Children::closed`]), and before that of a write that was on its way: on Linux and macOS in the same
    /// phase, on Windows in the next POLL, which the close waits for (libuv: uv__stream_destroy, and the
    /// completion port).
    #[inline(never)]
    pub(super) fn close(&self, lp: &Loop, id: u32, i: usize) {
        let open = |what| {
            let (handle, signal) = lp.open_handle()?;
            self.closing.borrow_mut().insert(handle, (id, what));
            Some((handle, signal))
        };
        let writes = |r: &mut ChildState| i == 0 && r.input.writing > 0;
        let writes = self.with(lp, id, writes) == Some(true);
        if let Some((handle, signal)) = open(Closing::Stream(i)) {
            if writes && cfg!(windows) {
                signal.send();
            }
            lp.close_handle(handle);
        }
        // (the last one closes first)
        if writes
            && !cfg!(windows)
            && let Some((handle, _)) = open(Closing::Write)
        {
            lp.close_handle(handle);
        }
        self.with(lp, id, |r| match i {
            0 => {
                r.input.destroy();
                if writes && cfg!(windows) {
                    // (behind the word of a write that is out already)
                    let canceled = Error::from_raw_os_error(ERROR_OPERATION_ABORTED);
                    r.inbox.send(Event::Written(Err(canceled), None));
                }
            }
            _ => {
                if let Some(o) = r.outputs.get_mut(i - 1) {
                    o.close();
                }
            }
        });
    }

    /// The end of stdin after its writes. The stream hears of it before the next event of the child, also before
    /// its end ([`Children::shut_first`]): libuv ends a shutdown with nothing left to write before it looks at
    /// its descriptors. With no such event an immediate of the stream comes first.
    #[inline(never)]
    pub(super) fn shut(&self, lp: &Loop, id: u32) {
        self.with(lp, id, |r| {
            r.input.end();
            r.input.shut = true;
        });
    }

    /// Puts [`Event::Shut`] in front of the events of the child `id`, if the stream did not hear of it.
    pub(crate) fn shut_first(&self, id: u32) -> bool {
        let mut all = self.running.borrow_mut();
        all.get_mut(&id).is_some_and(|r| {
            let shut = std::mem::take(&mut r.input.shut);
            if shut {
                lock(&r.inbox.events).push_front(Event::Shut);
            }
            shut
        })
    }
}

#[cfg(test)]
mod last_write_tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use std::cell::Cell;

    use super::*;

    /// The first `n` questions get yes; how many there were.
    fn asks(rest: &LastWrite, n: usize) -> usize {
        let asked = Cell::new(0);
        let ends = || {
            asked.set(asked.get() + 1);
            asked.get() <= n
        };
        rest.last(ends, Instant::now());
        asked.get()
    }

    /// The end of a child waits for the error of a write that its reader has left.
    #[test]
    fn the_end_waits_for_the_error() {
        let rest = Arc::<LastWrite>::default();
        let way = rest.begin();
        let (asks, asked) = channel::<()>();
        let end = std::thread::spawn({
            let rest = Arc::clone(&rest);
            move || rest.last(|| asks.send(()).is_ok(), Instant::now())
        });
        // (it asks a second time only if it waits)
        asked.recv().unwrap();
        asked.recv().unwrap();
        drop(way);
        end.join().unwrap();
        rest.last(|| panic!("no write is on its way"), Instant::now());
    }

    /// Not for ever: a write that began in this moment looked like one that ends, but another process has the pipe.
    #[test]
    fn it_asks_again() {
        let rest = Arc::<LastWrite>::default();
        let _way = rest.begin();
        assert_eq!(asks(&rest, 0), 1);
        assert_eq!(asks(&rest, 1), 2);
    }

    /// The program has the word of the first write and begins a second one before the thread counts the first one
    /// down: the end waits for the second one.
    #[test]
    fn an_old_write_does_not_hide_the_next_one() {
        let rest = Arc::<LastWrite>::default();
        let first = rest.begin();
        let second = rest.begin();
        drop(first);
        assert_eq!(asks(&rest, 1), 2);
        drop(second);
        assert_eq!(asks(&rest, 1), 0);
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::io::Read as _;

    use super::*;
    use crate::loop_::{MonotonicClock, ParkReactor};

    /// A write that the pipe takes is out when the call comes back, with no thread: the program can end
    /// right after it. A long one needs the thread, and a close after it waits for its end.
    #[test]
    fn a_write_goes_out_in_the_call() {
        let (mut from, to) = std::io::pipe().unwrap();
        let clock = Box::new(MonotonicClock::new());
        let lp = Loop::new(clock, Box::new(ParkReactor::new()));
        let (_, signal) = lp.open_handle().unwrap();
        let inbox = Arc::new(Inbox {
            events: Mutex::default(),
            signal,
        });
        let bell = Arc::new(Bell::new().unwrap());
        let mut input = Input::new(Some(PipeWriter::new(to.into()).unwrap()), Some(&bell));
        assert!(input.write(b"in the call ".to_vec(), &inbox).unwrap());
        assert!(input.thread.is_none());
        let mut first = [0; 12];
        from.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"in the call ");

        assert!(!input.write(vec![b'x'; 1_000_000], &inbox).unwrap());
        assert!(input.write(b"y".to_vec(), &inbox).is_err());
        input.end();
        let mut all: Vec<u8> = Vec::new();
        let reader = std::thread::spawn(move || {
            from.read_to_end(&mut all).unwrap();
            all.len()
        });
        let written = loop {
            match lock(&inbox.events).pop_front() {
                Some(Event::Written(r, writer)) => break (r, writer),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        assert!(written.0.is_ok());
        input.written(written.1);
        assert_eq!(reader.join().unwrap(), 1_000_000);
    }
}
