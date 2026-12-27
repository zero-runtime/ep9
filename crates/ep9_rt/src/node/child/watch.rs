//! The children that run beside the program (`child_process.spawn`): threads that wait, and one handle
//! of the loop for each child. Rust data only (rule G-1): `state.rs` `Shared` holds it.
//!
//! ```text
//!  a write to stdin          what the pipe takes goes out in the call, as in node
//!  a thread for its rest     ─► Written                           ┐
//!  a thread per output pipe  read ─► Data(i, bytes) .. Closed(i)  ├─► Inbox ─► the signal of the handle
//!  a thread for the end      Watch::wait ─► Source::End           ┘
//!  Task::Wake(handle) ─► each event that is there ─► one call of lib/child_process.js, with its drain
//!  Task::End(handle)  ─► the end: one more call. The loop knows its place (`loop_/handles.rs`): behind all
//!                        that waits, or after the CLOSE of the streams if the loop was not busy
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The status | Only the thread of the loop takes it, at `Task::End`. So a signal before that can hit no other process, and no child stays as a zombie |
//! | A pipe | Its reader stops while the stream wants nothing, and has at most [`AHEAD`] parts on their way. The bell of the child ends a read or a write that waits, so a closed stream has no thread and no descriptor, also if a process that the child left behind holds the other end |
//! | The order | What a child wrote before its end comes before the end, as in node: the thread for the end first waits for the readers, at most [`LAST`] (a process that the child left behind can hold the pipes) |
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
    thread: Option<Sender<PipeWriter>>,
    /// The stream is destroyed: the thread gives up.
    stop: Arc<AtomicBool>,
    bell: Option<Arc<Bell>>,
    refed: bool,
    /// The [`Event::Written`] that will come.
    writing: usize,
}

impl Input {
    fn new(pipe: Option<PipeWriter>, bell: Option<&Arc<Bell>>) -> Input {
        Input {
            pipe: pipe.map_or(Stdin::Closed, Stdin::Idle),
            thread: None,
            stop: Arc::default(),
            bell: bell.cloned(),
            refed: true,
            writing: 0,
        }
    }

    /// Writes `bytes`; true: they are out.
    fn write(&mut self, bytes: Vec<u8>, inbox: &Arc<Inbox>) -> Result<bool> {
        let Stdin::Idle(pipe) = &mut self.pipe else {
            return Err(Error::from(ErrorKind::BrokenPipe));
        };
        if pipe.start(bytes)? {
            return Ok(true);
        }
        if self.thread.is_none()
            && let Some(bell) = &self.bell
        {
            let (to, parts) = channel::<PipeWriter>();
            let (inbox, stop, bell) = (Arc::clone(inbox), Arc::clone(&self.stop), Arc::clone(bell));
            thread(move || write_pipe(&parts, &stop, &bell, &inbox))?;
            self.thread = Some(to);
        }
        if let (Some(to), Stdin::Idle(pipe)) = (
            &self.thread,
            std::mem::replace(&mut self.pipe, Stdin::Busy { last: false }),
        ) {
            // (the thread waits for it as long as `to` is there)
            let _ = to.send(pipe);
            self.writing += 1;
        }
        Ok(false)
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
        let threads = || {
            let [out, err] = pipes.outputs;
            let outputs = [
                Output::start(out, 1, &inbox, bell)?,
                Output::start(err, 2, &inbox, bell)?,
            ];
            if let Some(watch) = watch {
                let to = Arc::clone(&inbox);
                let [out, err] = outputs.each_ref().map(|o| Arc::clone(&o.tap));
                thread(move || {
                    // (an error: the read of the status gives it)
                    let _ = watch.wait();
                    let until = Instant::now() + LAST;
                    out.last(until);
                    err.last(until);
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
            input: Input::new(pipes.input, bell),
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

fn write_pipe(parts: &Receiver<PipeWriter>, stop: &AtomicBool, bell: &Bell, inbox: &Inbox) {
    while let Ok(mut pipe) = parts.recv() {
        let end = loop {
            match pipe.finish(bell) {
                Ok(Some(())) => break Ok(()),
                Ok(None) if stop.load(Ordering::Acquire) => return,
                Ok(None) => {}
                Err(e) => break Err(e),
            }
        };
        inbox.send(Event::Written(end, Some(pipe)));
    }
}

/// The children of a runtime by the handles of its loop.
#[derive(Default)]
pub(crate) struct Children {
    running: RefCell<HashMap<u32, ChildState>>,
    /// The streams that close, by handles of their own: the child and the number of the stream.
    closing: RefCell<HashMap<u32, (u32, usize)>>,
}

impl Children {
    /// Starts a child: the id of its handle, and its process id.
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
        if running.finished() && lock(&running.inbox.events).is_empty() {
            all.remove(&id);
            lp.close_handle(id);
        } else {
            lp.set_handle_ref(id, running.keeps_alive());
        }
        Some(r)
    }

    /// How many events of the child `id` this pass of the loop takes. On Linux and macOS the end of a pipe
    /// waits for the next pass if bytes of the pipe come in this one, as in node: libuv finds the end with
    /// its next read.
    pub(crate) fn events(&self, id: u32) -> usize {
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

    /// The stream that the handle `id` closes: its child and its number.
    pub(super) fn closed(&self, id: u32) -> Option<(u32, usize)> {
        self.closing.borrow_mut().remove(&id)
    }

    /// The next event of the child `id`.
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
                Event::Written(_, writer) => r.input.written(writer.take()),
            }
            Some(event)
        })?
    }

    /// Takes the status of the child `id`, which has ended. An error: nobody knows how it ended.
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
    pub(super) fn write(&self, lp: &Loop, id: u32, bytes: Vec<u8>) -> Result<bool> {
        let written = self.with(lp, id, |r| {
            let done = r.input.write(bytes, &r.inbox)?;
            // (libuv on Windows has no write that is done at once: its word comes in a later phase)
            if done && cfg!(windows) {
                r.input.writing += 1;
                r.inbox.send(Event::Written(Ok(()), None));
                return Ok(false);
            }
            Ok(done)
        });
        written.unwrap_or_else(|| Err(Error::from(ErrorKind::BrokenPipe)))
    }

    /// Closes the stream `i` (0: stdin) now. The program hears of it in the CLOSE phase of the loop
    /// ([`Children::closed`]).
    pub(super) fn close(&self, lp: &Loop, id: u32, i: usize) {
        if let Some((handle, _)) = lp.open_handle() {
            self.closing.borrow_mut().insert(handle, (id, i));
            lp.close_handle(handle);
        }
        self.with(lp, id, |r| match i {
            0 => r.input.destroy(),
            _ => {
                if let Some(o) = r.outputs.get_mut(i - 1) {
                    o.close();
                }
            }
        });
    }

    /// The end of stdin after its writes, with no word to the program.
    pub(super) fn shut(&self, lp: &Loop, id: u32) {
        self.with(lp, id, |r| r.input.end());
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
