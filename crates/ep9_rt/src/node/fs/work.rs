//! The work of an async form that does not end in one POLL phase.
//!
//! ```text
//!  op(work, done) of the JS files ─► step() ─► work(step, id) ─► a host function that gets `step`:
//!    the call ends now                   ─► its result
//!    there is more to do (rm, copyFile)  ─► [`again`]: `step(id)` runs in the next POLL phase
//!    the call can wait for another       ─► [`by`]: a thread makes it, and posts a completion when it is
//!      program (a pipe, a FIFO), or is      done: then `step(id)` runs
//!      long and has no steps (`copy.rs`)
//!      (both give `step` itself, and `op` knows that the end comes later)
//!  step(id) ─► work(step, id) ─► the host function takes what was kept under `id`, and goes on
//! ```
//!
//! Between two steps the loop runs timers and all other events. A sync form gives no `step`: it does all
//! of the work, or waits, as in node.
//!
//! The thread is not a pool: regular files (but for a large copy) and folders stay on the JS thread. An
//! open file has at most one thread for its reads and one for its writes, so the calls keep their order;
//! it ends when the file is closed. It knows no JS value, only the open file and bytes. It
//! reaches the loop through [`Waker::post`] only (H40 rule 5).
//!
//! An async call uses an open pipe on the JS thread only through [`ep9_os::files::read_now`] and `write_now`, which
//! never wait. To ask if bytes are there and then to read is not enough: another reader (a worker, `process.stdin`, a
//! child, another program) can take them between the two. And on Windows a call on a pipe, also a question about it,
//! waits as long as another thread or program is in one.
//!
//! The end of the program ([`last_calls`]): a call that waits for its turn is made before the event `exit`
//! runs, and once more behind it, because node's threads have made it by then. So `fs.unlink(lock, () => {})`
//! before `process.exit()` takes the file away.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ep9_vm::{Args, Cx, JsObject, JsResult, Local};

use super::super::signals::EndWait;
use super::super::{k_of, shared};
use super::copy::FileCopy;
use super::files;
use super::remove::Removal;
use crate::keep;
use crate::loop_::{Task, Waker};
use crate::state::Shared;

/// What waits for the next step, by the id of the step.
pub(super) enum Work {
    Removal(Removal),
    #[cfg_attr(windows, expect(dead_code, reason = "a thread copies a large file"))]
    Copy(FileCopy),
    /// The result of a call that a thread makes.
    Answer {
        answer: Answer,
        /// The count of the calls of its thread.
        under_way: Rc<Cell<usize>>,
        /// How long the end of the program waits for it.
        last: Last,
    },
}

/// How long the end of the program waits for a call of a thread. (node: without end for each.)
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Last {
    /// Until it is done: the copy of a file.
    ToTheEnd,
    /// Until its reader has taken nothing for [`LAST_WAIT`]: a write. That time is over once for all of them.
    Limited,
    /// Not at all: an open or a read that waits for another program takes nothing with it.
    Never,
}

/// As the end of the program waits for the text of `console.log` (`node/stdio.rs`).
const LAST_WAIT: Duration = Duration::from_secs(10);

/// The state of all async forms (in [`Files`](files::Files)).
#[derive(Default)]
pub(super) struct Works {
    kept: RefCell<BTreeMap<u32, Work>>,
    /// The threads of the open files.
    lines: RefCell<BTreeMap<Way, Line>>,
    /// Is this open file a pipe? (Asked once.)
    pipes: RefCell<BTreeMap<Way, bool>>,
    /// The current directories that async calls have seen ([`Works::folder`]).
    folders: RefCell<BTreeMap<usize, &'static PathBuf>>,
    /// [`last_calls`] runs: a call ends before it comes back, or it is not made.
    ending: Cell<bool>,
    /// The time for the writes is over: nobody waits for one any more.
    late: Cell<bool>,
    /// How many parts of a write ([`write_parts`]) the readers have taken.
    taken: Arc<AtomicUsize>,
}

/// A file number, and true for the writes to it.
pub(super) type Way = (i32, bool);

impl Works {
    /// The number of the current directory `now`. (There are few: `process.chdir` keeps each one once.)
    pub(super) fn folder(&self, now: &'static PathBuf) -> usize {
        let mut all = self.folders.borrow_mut();
        let known = all.iter().find(|(_, f)| **f == now).map(|(at, _)| *at);
        known.unwrap_or_else(|| {
            let at = all.len();
            all.insert(at, now);
            at
        })
    }

    /// The directory with the number `at`.
    pub(super) fn folder_at(&self, at: usize) -> Option<&'static PathBuf> {
        self.folders.borrow().get(&at).copied()
    }

    /// See [`Works::ending`].
    pub(super) fn ending(&self) -> bool {
        self.ending.get()
    }

    /// Waits as long as `last` says. True: `answer` is there.
    fn wait(&self, answer: &Answer, last: Last, end: &EndWait) -> bool {
        let taken = || self.taken.load(Ordering::Relaxed);
        let (mut seen, mut since) = (taken(), Instant::now());
        loop {
            if answer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some()
            {
                return true;
            }
            match last {
                Last::Never => return false,
                Last::Limited if self.late.get() => return false,
                Last::Limited if taken() != seen => (seen, since) = (taken(), Instant::now()),
                Last::Limited if since.elapsed() >= end.limit(LAST_WAIT) => self.late.set(true),
                Last::Limited | Last::ToTheEnd => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// The file `fd` closes.
    pub(super) fn close(&self, fd: i32) {
        for write in [false, true] {
            self.pipes.borrow_mut().remove(&(fd, write));
            // (the thread ends after its last call)
            let line = self.lines.borrow_mut().remove(&(fd, write));
            drop(line);
        }
    }

    /// May the JS thread try the next call of `way`, on a pipe, with a call that never waits? Not if the thread has
    /// one: this one has to come behind it. (A place `at` is an error on a pipe: the usual call gives it.)
    pub(super) fn can_try(&self, way: Way, at: Option<u64>) -> bool {
        let busy = |line: &Line| line.under_way.get() > 0;
        ep9_os::files::NOW && at.is_none() && !self.lines.borrow().get(&way).is_some_and(busy)
    }

    /// Can a call of `way` wait for another program?
    pub(super) fn is_pipe(&self, way: Way, file: &File) -> bool {
        let known = self.pipes.borrow().get(&way).copied();
        known.unwrap_or_else(|| {
            let is = ep9_os::files::is_pipe(file, way.1);
            self.pipes.borrow_mut().insert(way, is);
            is
        })
    }

    /// Gives `job` to the thread of `way`, or to one of its own; the count of the calls of that thread.
    fn give(&self, way: Option<Way>, job: Job) -> Rc<Cell<usize>> {
        let mut lines = self.lines.borrow_mut();
        let mut own = None;
        let line = match way {
            Some(way) => lines.entry(way).or_insert_with(Line::new),
            None => own.insert(Line::new()),
        };
        line.under_way.set(line.under_way.get() + 1);
        // (no thread could start: the call is made here, and the program waits)
        if let Err(back) = line.calls.send(job) {
            back.0.run();
        }
        Rc::clone(&line.under_way)
    }
}

/// The end of the runtime. A copy of a file that began ends first (the end of a worker by `terminate()`;
/// [`last_calls`] did it at the other ends): when the program hears of the end, the target is whole and nobody uses
/// the files.
impl Drop for Works {
    fn drop(&mut self) {
        for work in self.kept.take().into_values() {
            match work {
                Work::Answer {
                    answer,
                    last: Last::ToTheEnd,
                    ..
                } => {
                    self.wait(&answer, Last::ToTheEnd, &EndWait::default());
                }
                #[cfg(unix)]
                Work::Copy(mut copy) => while let Ok(false) = copy.step() {},
                _ => {}
            }
        }
    }
}

/// The kept work of the id in the argument `at`.
pub(super) fn take<'s>(cx: &mut Cx<'s>, args: &Args<'s>, at: usize) -> JsResult<Option<Work>> {
    let Some(id) = args.get(at).as_int32() else {
        return Ok(None);
    };
    let id = id.cast_unsigned();
    Ok(shared(cx)?.files.works.kept.borrow_mut().remove(&id))
}

/// Keeps `work`; `step(id)` runs in the next POLL phase. `at`: the place of `step` in the arguments. The
/// result of the host function.
pub(super) fn again<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    at: usize,
    work: Work,
) -> JsResult<Local<'s>> {
    let id = keep_step(cx, args, at)?;
    let rt = shared(cx)?;
    rt.files.works.kept.borrow_mut().insert(id, work);
    rt.lp.start_op(id);
    Ok(args.get(at))
}

/// Stores the call `step(id)` for the loop; the id.
fn keep_step<'s>(cx: &mut Cx<'s>, args: &Args<'s>, at: usize) -> JsResult<u32> {
    let k = k_of(cx, args)?;
    let id = shared(cx)?.lp.next_id();
    let entry = cx.new_record(&[args.get(at), Local::int32(id.cast_signed())]);
    keep::store(cx, k, id, entry)?;
    Ok(id)
}

// ---- threads -------------------------------------------------------------------------------------

type OnFile = dyn FnOnce(&File) -> Result<()> + Send;

/// A call that can wait for another program.
pub(super) enum Call {
    /// Reads at most `count` bytes. `fd`: the number of the file.
    Read {
        file: Arc<File>,
        fd: i32,
        count: usize,
        at: Option<u64>,
    },
    Write {
        file: Arc<File>,
        fd: i32,
        bytes: Vec<u8>,
        at: Option<u64>,
        /// So many are written already.
        from: usize,
        /// [`write_parts`]
        parts: bool,
    },
    /// (a FIFO opens when another program opens its other end)
    Open {
        path: PathBuf,
        flags: i32,
        mode: u32,
    },
    /// Another call on an open pipe of Windows.
    On { file: Arc<File>, call: Box<OnFile> },
    /// A copy of a large file that has no form in steps (see `copy.rs`).
    Copy {
        src: PathBuf,
        dest: PathBuf,
        mode: i32,
    },
}

/// What a call gave.
pub(super) enum Gave {
    Bytes(Vec<u8>),
    Count(usize),
    File(File),
    Nothing,
}

/// The most bytes that a thread reads at once (a pipe gives no more).
const MOST: usize = 1 << 20;

impl Call {
    fn make(self, taken: &AtomicUsize) -> Result<Gave> {
        match self {
            Call::Read {
                file,
                fd,
                count,
                at,
            } => {
                let mut bytes: Vec<u8> = vec![0; count.min(MOST)];
                let n = files::read_of(&file, fd, &mut bytes, at)?;
                bytes.truncate(n);
                Ok(Gave::Bytes(bytes))
            }
            Call::Write {
                file,
                fd,
                bytes,
                from,
                at,
                parts,
            } => {
                let part = if parts { PART } else { usize::MAX };
                write_parts((&file, fd), &bytes, from, at, part, taken).map(Gave::Count)
            }
            Call::On { file, call } => call(&file).map(|()| Gave::Nothing),
            Call::Open { path, flags, mode } => files::open(&path, flags, mode).map(Gave::File),
            Call::Copy { src, dest, mode } => {
                super::copy::copy_file(&src, &dest, mode).map(|()| Gave::Nothing)
            }
        }
    }

    fn last(&self) -> Last {
        match self {
            // (a FIFO waits for another program)
            Call::Copy { src, dest, .. } if src.is_file() && (dest.is_file() || !dest.exists()) => {
                Last::ToTheEnd
            }
            Call::Write { .. } => Last::Limited,
            Call::Copy { .. } | Call::Read { .. } | Call::Open { .. } | Call::On { .. } => {
                Last::Never
            }
        }
    }
}

/// The bytes of one part: a pipe has room for so many.
const PART: usize = 1 << 16;

/// Writes `bytes` from the place `from` on in parts, and counts them in `taken`: the end of the program sees there
/// that a slow reader goes on. The count of all that is written. As one write of the system: an error behind the
/// first bytes is their count.
fn write_parts(
    (file, fd): (&File, i32),
    bytes: &[u8],
    from: usize,
    at: Option<u64>,
    part: usize,
    taken: &AtomicUsize,
) -> Result<usize> {
    let mut count = from;
    // (no bytes are one call too: the system says if the place `at` is right)
    loop {
        let rest = bytes.get(count..).unwrap_or_default();
        let part = rest.get(..part).unwrap_or(rest);
        match files::write_of(file, fd, part, at.map(|at| at + count as u64)) {
            Ok(n) => {
                count += n;
                taken.fetch_add(1, Ordering::Relaxed);
                if n < part.len() || count >= bytes.len() {
                    break;
                }
            }
            Err(_) if count > 0 => break,
            Err(e) => return Err(e),
        }
    }
    Ok(count)
}

/// The result of a [`Call`], when its thread made it.
type Answer = Arc<Mutex<Option<Result<Gave>>>>;

struct Job {
    call: Call,
    answer: Answer,
    /// [`Works::taken`]
    taken: Arc<AtomicUsize>,
    /// The completion that it posts. `None`: somebody waits for `answer`.
    end: Option<(Waker, u32)>,
}

impl Job {
    fn run(self) {
        // (a file that the program has closed meanwhile closes in `make`: before the program hears of the end)
        let r = self.call.make(&self.taken);
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
        if let Some((waker, op)) = self.end {
            waker.post(Task::Completion { op, result: Ok(0) });
        }
    }
}

/// The program ends: makes the calls that wait for their turn, in the order of the calls, and waits for those
/// that a thread makes. Their callbacks and promises keep their turn, because a program can go on (its own
/// function in `process.reallyExit`). Not made: the next step of a removal (node stops in the middle too), and
/// what waits for another program that need not be there.
pub(crate) fn last_calls<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let rt = shared(cx)?;
    let works = &rt.files.works;
    let ops = rt.lp.ops();
    if ops.is_empty() || works.ending() {
        return Ok(());
    }
    works.ending.set(true);
    // (first those that a thread has: a later write to the same file comes behind them)
    for id in &ops {
        let begun = match works.kept.borrow().get(id) {
            Some(Work::Answer { answer, last, .. }) => Some((Arc::clone(answer), *last)),
            _ => None,
        };
        if let Some((answer, last)) = begun {
            works.wait(&answer, last, &rt.signals.end_waits());
        }
    }
    let r = ops.into_iter().try_for_each(|id| {
        let made = matches!(
            works.kept.borrow().get(&id),
            Some(Work::Answer { .. } | Work::Removal(_))
        );
        if made {
            Ok(())
        } else {
            keep::call_early(cx, k, id)
        }
    });
    works.ending.set(false);
    r
}

/// A thread that makes calls one after the other. It ends with its line.
struct Line {
    calls: Sender<Job>,
    /// How many calls gave the program no result yet.
    under_way: Rc<Cell<usize>>,
}

impl Line {
    fn new() -> Line {
        let (calls, jobs) = channel::<Job>();
        // (an error drops `jobs`, so [`Works::give`] sees it)
        let _ = std::thread::Builder::new()
            .name("ep9-fs".to_owned())
            .stack_size(256 * 1024)
            .spawn(move || jobs.into_iter().for_each(Job::run));
        Line {
            calls,
            under_way: Rc::default(),
        }
    }
}

/// Who makes a call of the system.
pub(super) enum By<'s> {
    /// The JS thread, now.
    Here,
    /// A thread, which begins now: the result of the host function.
    Thread(Local<'s>),
    /// It is made.
    Made(Result<Gave>),
}

/// Who makes the call of a host function whose arguments have `step` at the place `at` and the id behind
/// it. `call`: the call for a thread; else [`By::Here`] (it cannot wait), or [`By::Made`]. `way`: the file that is
/// open.
pub(super) fn by<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    at: usize,
    way: Option<Way>,
    call: impl FnOnce(&Shared) -> std::result::Result<Call, By<'s>>,
) -> JsResult<By<'s>> {
    if let Some(work) = take(cx, args, at + 1)? {
        let (answer, under_way) = match work {
            Work::Answer {
                answer, under_way, ..
            } => (answer, under_way),
            // (a call in steps: its host function takes it)
            work => {
                if let Some(id) = args.get(at + 1).as_int32() {
                    let kept = &shared(cx)?.files.works.kept;
                    kept.borrow_mut().insert(id.cast_unsigned(), work);
                }
                return Ok(By::Here);
            }
        };
        under_way.set(under_way.get().saturating_sub(1));
        let r = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
        // (the thread posts after it wrote the result)
        let none = || Err(Error::from(ErrorKind::Other));
        return Ok(By::Made(r.unwrap_or_else(none)));
    }
    if !args.get(at).is_callable() {
        return Ok(By::Here);
    }
    let rt = shared(cx)?;
    let call = match call(&rt) {
        Ok(call) => call,
        Err(by) => return Ok(by),
    };
    let answer = Answer::default();
    let last = call.last();
    let works = &rt.files.works;
    if works.ending() {
        if last == Last::Never {
            return Ok(By::Thread(args.get(at)));
        }
        let job = Job {
            call,
            answer: Arc::clone(&answer),
            taken: Arc::clone(&works.taken),
            end: None,
        };
        let under_way = works.give(way, job);
        works.wait(&answer, last, &rt.signals.end_waits());
        under_way.set(under_way.get().saturating_sub(1));
        let r = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
        let late = || Err(Error::from(ErrorKind::TimedOut));
        return Ok(By::Made(r.unwrap_or_else(late)));
    }
    let id = keep_step(cx, args, at)?;
    rt.lp.begin_op(id);
    let job = Job {
        call,
        answer: Arc::clone(&answer),
        taken: Arc::clone(&works.taken),
        end: Some((rt.lp.waker(), id)),
    };
    let under_way = works.give(way, job);
    let kept = Work::Answer {
        answer,
        under_way,
        last,
    };
    works.kept.borrow_mut().insert(id, kept);
    Ok(By::Thread(args.get(at)))
}
