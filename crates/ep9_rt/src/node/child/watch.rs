//! The children that run beside the program (`child_process.spawn`): threads that wait, and one handle
//! of the loop for each child. Rust data only (rule G-1): `state.rs` `Shared` holds it.
//!
//! ```text
//!  a thread per output pipe  read ─► Data(i, bytes) .. Closed(i)  ┐
//!  a thread for stdin        write ─► Written                     ├─► Inbox ─► the signal of the handle
//!  a thread for the end      ExitWatch::wait ─► Ended             ┘
//!  Task::Wake(handle) ─► each event that is there ─► one call of lib/child_process.js, with its drain
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The status | Only the thread of the loop takes it, at `Ended`. So a signal before that can hit no other process, and no child stays as a zombie |
//! | A pipe | Its reader stops while the stream wants nothing, and has at most [`AHEAD`] parts on their way. A closed pipe goes away when the read of now ends |
//! | The order | What a child wrote before its end comes before `Ended`, as in node: the thread for the end first waits for the readers, at most [`LAST`] (a process that the child left behind can hold the pipes) |
//! | A child that did not start | Its streams end like those of a child that wrote nothing |
//! | The loop | The handle keeps it alive while the child runs (`unref` ends that), a stream reads, or a write is on its way |

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{Error, ErrorKind, Read, Result, Write as _};
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ep9_os::child::ExitWatch;

use super::run::{self, End, Options, READ, kill, thread};
use crate::loop_::{Loop, Signal};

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
    /// A write to stdin is done.
    Written(Result<()>),
    /// The child has ended (its status: [`Children::take_end`]).
    Ended,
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
        self.signal.send();
    }
}

/// What the stream of a pipe wants from the thread that reads it.
struct Want {
    reading: bool,
    closed: bool,
    /// The parts that the program did not get yet.
    ahead: usize,
    /// The thread is at the end of the pipe.
    done: bool,
}

struct Tap {
    want: Mutex<Want>,
    changed: Condvar,
}

impl Tap {
    fn change(&self, f: impl FnOnce(&mut Want)) {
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
    refed: bool,
    reading: bool,
    open: bool,
}

impl Output {
    /// The stream `i` with its thread. Its first bytes come with no `read`: node's stream asks for them
    /// when it is made.
    fn start(pipe: Option<Pipe>, i: usize, inbox: &Arc<Inbox>) -> Result<Output> {
        let tap = Arc::new(Tap {
            want: Mutex::new(Want {
                reading: true,
                closed: false,
                ahead: 0,
                done: pipe.is_none(),
            }),
            changed: Condvar::new(),
        });
        let open = pipe.is_some();
        if let Some(pipe) = pipe {
            let (tap, inbox) = (Arc::clone(&tap), Arc::clone(inbox));
            thread(move || read_pipe(pipe, i, &tap, &inbox))?;
        }
        Ok(Output {
            tap,
            refed: true,
            reading: true,
            open,
        })
    }

    fn close(&mut self) {
        self.open = false;
        self.tap.change(|w| w.closed = true);
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.close();
    }
}

type Pipe = Box<dyn Read + Send>;

/// The stdin of a child.
enum Input {
    Closed,
    /// No write so far: no thread.
    Idle(ChildStdin),
    Thread(Sender<Vec<u8>>),
}

struct Running {
    /// `None`: it did not start.
    child: Option<Child>,
    /// The status was taken: the id of the child can belong to another process now.
    ended: bool,
    /// The signal that this process ended it with (Windows).
    sent: Option<i32>,
    refed: bool,
    inbox: Arc<Inbox>,
    input: Input,
    input_refed: bool,
    writing: usize,
    outputs: [Output; 2],
}

/// The ends of the pipes of a child that this process has.
struct Pipes {
    input: Input,
    outputs: [Option<Pipe>; 2],
}

impl Running {
    /// Makes the handle and the threads of a child.
    fn start(lp: &Loop, watch: Option<ExitWatch>, pipes: Pipes) -> Result<(u32, Running)> {
        let (id, signal) = lp
            .open_handle()
            .ok_or_else(|| Error::from(ErrorKind::OutOfMemory))?;
        let inbox = Arc::new(Inbox {
            events: Mutex::default(),
            signal,
        });
        let ended = watch.is_none();
        let threads = || {
            let [out, err] = pipes.outputs;
            let outputs = [
                Output::start(out, 1, &inbox)?,
                Output::start(err, 2, &inbox)?,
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
                    to.send(Event::Ended);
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
        let running = Running {
            child: None,
            ended,
            sent: None,
            refed: true,
            inbox,
            input: pipes.input,
            input_refed: true,
            writing: 0,
            outputs,
        };
        Ok((id, running))
    }

    fn keeps_alive(&self) -> bool {
        (self.refed && !self.ended)
            || (self.input_refed && self.writing > 0)
            || self.outputs.iter().any(|o| o.open && o.reading && o.refed)
    }

    fn finished(&self) -> bool {
        self.ended && matches!(self.input, Input::Closed) && self.outputs.iter().all(|o| !o.open)
    }
}

fn read_pipe(mut pipe: Pipe, i: usize, tap: &Tap, inbox: &Inbox) {
    while tap.next() {
        let mut bytes = vec![0; READ];
        let end = match pipe.read(&mut bytes) {
            Ok(0) => Ok(()),
            Ok(n) => {
                bytes.truncate(n);
                // (a small part must not hold the memory of a large one)
                bytes.shrink_to_fit();
                tap.change(|w| w.ahead += 1);
                inbox.send(Event::Data(i, bytes));
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => Err(e),
        };
        drop(pipe);
        inbox.send(Event::Closed(i, end));
        tap.change(|w| w.done = true);
        return;
    }
}

fn write_pipe(mut pipe: ChildStdin, parts: &Receiver<Vec<u8>>, inbox: &Inbox) {
    // (the end of the channel closes the pipe)
    while let Ok(bytes) = parts.recv() {
        inbox.send(Event::Written(pipe.write_all(&bytes)));
    }
}

/// The children of a runtime by the handles of its loop.
#[derive(Default)]
pub(crate) struct Children {
    running: RefCell<HashMap<u32, Running>>,
    /// The streams that close, by handles of their own: the child and the number of the stream.
    closing: RefCell<HashMap<u32, (u32, usize)>>,
}

impl Children {
    /// Starts a child: the id of its handle, and its process id.
    pub(super) fn spawn(&self, lp: &Loop, options: Options) -> Result<(u32, u32)> {
        let mut child = run::spawn(options)?;
        let pid = child.id();
        let pipes = Pipes {
            input: child.stdin.take().map_or(Input::Closed, Input::Idle),
            outputs: [
                child.stdout.take().map(|p| Box::new(p) as Pipe),
                child.stderr.take().map(|p| Box::new(p) as Pipe),
            ],
        };
        let started = ExitWatch::of(&child).and_then(|w| Running::start(lp, Some(w), pipes));
        match started {
            Ok((id, mut running)) => {
                running.child = Some(child);
                self.running.borrow_mut().insert(id, running);
                Ok((id, pid))
            }
            Err(e) => {
                // Nobody could tell the program of its end, so it does not stay.
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    /// The streams of a child that did not start: `pipes` says which of stdout and stderr is a pipe.
    pub(super) fn none(&self, lp: &Loop, pipes: [bool; 2]) -> Result<u32> {
        let none = Pipes {
            input: Input::Closed,
            outputs: [None, None],
        };
        let (id, mut running) = Running::start(lp, None, none)?;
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
    fn with<R>(&self, lp: &Loop, id: u32, f: impl FnOnce(&mut Running) -> R) -> Option<R> {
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

    /// How many events of the child `id` this pass of the loop takes. The end of the child waits for the
    /// next pass if there are others before it: node hears of it after the ends of the pipes too, when
    /// their streams have closed.
    pub(crate) fn events(&self, id: u32) -> usize {
        let all = self.running.borrow();
        let Some(r) = all.get(&id) else {
            return 0;
        };
        let events = lock(&r.inbox.events);
        match events.iter().position(|e| matches!(e, Event::Ended)) {
            Some(before @ 1..) => {
                r.inbox.signal.send();
                before
            }
            _ => events.len(),
        }
    }

    /// The stream that the handle `id` closes: its child and its number.
    pub(super) fn closed(&self, id: u32) -> Option<(u32, usize)> {
        self.closing.borrow_mut().remove(&id)
    }

    /// The next event of the child `id`.
    pub(super) fn next(&self, lp: &Loop, id: u32) -> Option<Event> {
        self.with(lp, id, |r| {
            let event = lock(&r.inbox.events).pop_front()?;
            match &event {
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
                Event::Written(_) => r.writing -= 1,
                Event::Ended => {}
            }
            Some(event)
        })?
    }

    /// Takes the status of the child `id`, which has ended.
    pub(super) fn take_end(&self, lp: &Loop, id: u32) -> Result<End> {
        let end = self.with(lp, id, |r| {
            r.ended = true;
            let status = r.child.as_mut().map(Child::wait).transpose()?;
            Ok(status.map_or(End::Code(0), |s| run::end_of(s, r.sent)))
        });
        end.unwrap_or_else(|| Err(Error::from(ErrorKind::NotFound)))
    }

    /// Sends a signal; `Ok(false)`: the child has ended.
    pub(super) fn kill(&self, lp: &Loop, id: u32, signal: i32) -> Result<bool> {
        let sent = self.with(lp, id, |r| {
            let Some(child) = r.child.as_mut().filter(|_| !r.ended) else {
                return Ok(false);
            };
            if cfg!(windows) {
                // (a process that ended by itself keeps its own status; 0 only asks)
                if child.try_wait()?.is_some() {
                    return Ok(false);
                }
                if signal == 0 {
                    return Ok(true);
                }
            }
            kill(child, signal)?;
            r.sent = Some(signal);
            Ok(true)
        });
        sent.unwrap_or(Ok(false))
    }

    /// `unref` and `ref` of the child (`stream` is `None`) or of one of its streams.
    pub(super) fn set_ref(&self, lp: &Loop, id: u32, stream: Option<usize>, refed: bool) {
        self.with(lp, id, |r| match stream {
            None => r.refed = refed,
            Some(0) => r.input_refed = refed,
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

    /// Writes to stdin; [`Event::Written`] says how it ended.
    pub(super) fn write(&self, lp: &Loop, id: u32, bytes: Vec<u8>) -> Result<()> {
        let started = self.with(lp, id, |r| {
            if let Input::Idle(_) = r.input
                && let Input::Idle(pipe) = std::mem::replace(&mut r.input, Input::Closed)
            {
                let (to, parts) = channel::<Vec<u8>>();
                let inbox = Arc::clone(&r.inbox);
                thread(move || write_pipe(pipe, &parts, &inbox))?;
                r.input = Input::Thread(to);
            }
            match &r.input {
                Input::Thread(to) if to.send(bytes).is_ok() => {
                    r.writing += 1;
                    Ok(())
                }
                _ => Err(Error::from(ErrorKind::BrokenPipe)),
            }
        });
        started.unwrap_or_else(|| Err(Error::from(ErrorKind::BrokenPipe)))
    }

    /// Closes the stream `i`: 0 is stdin, whose writes before this one still go out. The program hears of
    /// it in the CLOSE phase of the loop ([`Children::closed`]).
    pub(super) fn close(&self, lp: &Loop, id: u32, i: usize) {
        if let Some((handle, _)) = lp.open_handle() {
            self.closing.borrow_mut().insert(handle, (id, i));
            lp.close_handle(handle);
        }
        self.shut(lp, id, i);
    }

    /// The end of stdin with no word to the program.
    pub(super) fn shut(&self, lp: &Loop, id: u32, i: usize) {
        self.with(lp, id, |r| match i {
            0 => r.input = Input::Closed,
            _ => {
                if let Some(o) = r.outputs.get_mut(i - 1) {
                    o.close();
                }
            }
        });
    }
}
