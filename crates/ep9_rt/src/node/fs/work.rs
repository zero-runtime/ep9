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
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, Local};

use super::super::signals::EndWait;
use super::super::{k_of, shared};
use super::files;
use super::promises::PendingOp;
use crate::keep;
use crate::loop_::{Task, Waker};
use crate::state::Shared;

/// What waits for the next step, by the id of the step.
pub(super) enum Work {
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

/// Compact open-addressed table keyed by monotonic loop op `id: u32`.
/// Avoids monomorphizing `BTreeMap<u32, PendingOp>` (~10.6 KB `.text`) while keeping O(1)
/// insert/remove with backward-shift deletion (no tombstones) and exact `id` matching.
#[derive(Default)]
pub(super) struct OpMap {
    slots: Vec<Option<(u32, PendingOp)>>,
    len: usize,
}

impl OpMap {
    fn slot_idx(id: u32, mask: usize) -> usize {
        (id.wrapping_mul(0x9E37_79B1) as usize) & mask
    }

    #[inline(never)]
    fn grow(&mut self) {
        let new_cap = (self.slots.len() * 2).max(16);
        let mask = new_cap - 1;
        let mut next: Vec<Option<(u32, PendingOp)>> = Vec::with_capacity(new_cap);
        next.resize_with(new_cap, || None);
        for entry in self.slots.drain(..).flatten() {
            let mut i = Self::slot_idx(entry.0, mask);
            while next.get(i).is_some_and(Option::is_some) {
                i = (i + 1) & mask;
            }
            if let Some(dst) = next.get_mut(i) {
                *dst = Some(entry);
            }
        }
        self.slots = next;
    }

    #[inline(never)]
    pub(super) fn insert(&mut self, id: u32, op: PendingOp) {
        if (self.len + 1) * 4 >= self.slots.len() * 3 {
            self.grow();
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::slot_idx(id, mask);
        loop {
            match self.slots.get_mut(i) {
                Some(slot @ None) => {
                    *slot = Some((id, op));
                    self.len += 1;
                    return;
                }
                Some(Some((k, v))) if *k == id => {
                    *v = op;
                    return;
                }
                Some(Some(_)) => i = (i + 1) & mask,
                None => return,
            }
        }
    }

    #[inline(never)]
    pub(super) fn get(&self, id: &u32) -> Option<&PendingOp> {
        if self.len == 0 {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::slot_idx(*id, mask);
        loop {
            match self.slots.get(i) {
                Some(Some((k, v))) if k == id => return Some(v),
                Some(Some(_)) => i = (i + 1) & mask,
                _ => return None,
            }
        }
    }

    pub(super) fn into_values(self) -> impl Iterator<Item = PendingOp> {
        self.slots.into_iter().flatten().map(|(_, v)| v)
    }

    #[inline(never)]
    pub(super) fn remove(&mut self, id: &u32) -> Option<PendingOp> {
        if self.len == 0 {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::slot_idx(*id, mask);
        loop {
            match self.slots.get(i) {
                Some(Some((k, _))) if k == id => break,
                Some(Some(_)) => i = (i + 1) & mask,
                _ => return None,
            }
        }
        let found = self.slots.get_mut(i).and_then(Option::take).map(|(_, v)| v);
        self.len -= 1;
        let mut hole = i;
        let mut cur = (hole + 1) & mask;
        while let Some(Some((k, _))) = self.slots.get(cur) {
            let home = Self::slot_idx(*k, mask);
            if (hole.wrapping_sub(home) & mask) < (cur.wrapping_sub(home) & mask) {
                let item = self.slots.get_mut(cur).and_then(Option::take);
                if let Some(dst) = self.slots.get_mut(hole) {
                    *dst = item;
                }
                hole = cur;
            }
            cur = (cur + 1) & mask;
        }
        if self.len == 0 && self.slots.len() > 256 {
            self.slots.clear();
            self.slots.shrink_to_fit();
        }
        found
    }
}

/// The state of all async forms (in [`Files`](files::Files)).
#[derive(Default)]
pub(super) struct Works {
    kept: RefCell<BTreeMap<u32, Work>>,
    /// Pure-Rust pending operations (`promises.rs`), keyed by loop op id.
    pub(super) ops: RefCell<OpMap>,
    /// Active `rimraf` removals (capped at 16).
    pub(super) active_removals: Cell<usize>,
    /// Op ids of `rimraf` removals waiting for a concurrency slot.
    pub(super) waiting_removals: RefCell<VecDeque<u32>>,
    /// The threads of the open files.
    lines: RefCell<BTreeMap<Way, Line>>,
    /// Is this open file a pipe? (Asked once.)
    pipes: RefCell<BTreeMap<Way, bool>>,
    /// The current directories that async calls have seen ([`Works::folder`]).
    folders: RefCell<BTreeMap<usize, &'static PathBuf>>,
    /// [`last_calls`] runs: a call ends before it comes back, or it is not made.
    ending: Cell<bool>,
    /// True once [`last_calls`] has run at least once (so `S_EARLY` may be populated on states).
    pub(super) ever_early: Cell<bool>,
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
        for op in self.ops.take().into_values() {
            op.finish_on_drop();
        }
        for work in self.kept.take().into_values() {
            let Work::Answer {
                answer,
                last: Last::ToTheEnd,
                ..
            } = work
            else {
                continue;
            };
            self.wait(&answer, Last::ToTheEnd, &EndWait::default());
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
    works.ever_early.set(true);
    // (first those that a thread has: a later write to the same file comes behind them)
    for id in &ops {
        let begun = match works.kept.borrow().get(id) {
            Some(Work::Answer { answer, last, .. }) => Some((Arc::clone(answer), *last)),
            None => None,
        };
        if let Some((answer, last)) = begun {
            works.wait(&answer, last, &rt.signals.end_waits());
        }
    }
    let r = ops.into_iter().try_for_each(|id| {
        let made = works.kept.borrow().contains_key(&id)
            || works
                .ops
                .borrow()
                .get(&id)
                .is_some_and(PendingOp::skip_at_exit);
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
        let Work::Answer {
            answer, under_way, ..
        } = work;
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

// ---- pure-Rust thread handoff (`promises.rs`) ----------------------------------------------------

/// Outcome of submitting a blocking OS call from a Rust `PendingOp`.
pub(super) enum ThreadRun {
    /// Spawned on a worker thread; the op has been re-registered under a new id.
    Spawned,
    /// Ending (`early == true`) and `Last::Never`: left in `works.ops` untouched.
    Deferred,
    /// Ran synchronously during `early == true` (`Last::ToTheEnd` / `Last::Limited`).
    Ready(Box<PendingOp>, Result<Gave>),
}

/// Takes a completed `Work::Answer` for `id`, if one is waiting.
pub(super) fn take_answer(works: &Works, id: u32) -> Option<Result<Gave>> {
    let mut kept = works.kept.borrow_mut();
    if kept.is_empty() {
        return None;
    }
    let work = kept.remove(&id);
    drop(kept);
    match work {
        Some(Work::Answer {
            answer, under_way, ..
        }) => {
            under_way.set(under_way.get().saturating_sub(1));
            let r = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
            let none = || Err(Error::from(ErrorKind::Other));
            Some(r.unwrap_or_else(none))
        }
        None => None,
    }
}

/// Target state for [`submit_thread`].
pub(super) struct ThreadTarget<'s> {
    pub(super) k: Local<'s, JsObject>,
    pub(super) step_fn: Local<'s>,
    pub(super) state: Local<'s, JsArray>,
    pub(super) old_id: u32,
    pub(super) early: bool,
}

/// Runs `call` on a worker thread for a Rust `PendingOp`.
pub(super) fn submit_thread<'s>(
    cx: &mut Cx<'s>,
    target: ThreadTarget<'s>,
    op: PendingOp,
    way: Option<Way>,
    call: Call,
) -> JsResult<ThreadRun> {
    let ThreadTarget {
        k,
        step_fn,
        state,
        old_id,
        early,
    } = target;
    let rt = shared(cx)?;
    let answer = Answer::default();
    let last = call.last();
    let works = &rt.files.works;
    if early || works.ending() {
        if last == Last::Never {
            works.ops.borrow_mut().insert(old_id, op);
            return Ok(ThreadRun::Deferred);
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
        return Ok(ThreadRun::Ready(Box::new(op), r.unwrap_or_else(late)));
    }
    let id = rt.lp.next_id();
    super::front::put_slot(cx, state.into(), 0, Local::int32(id.cast_signed()));
    let entry = cx.new_record(&[step_fn, state.into()]);
    keep::store(cx, k, id, entry)?;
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
    works.ops.borrow_mut().insert(id, op);
    Ok(ThreadRun::Spawned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::fs::promises::Mode;

    fn dummy_op(fd: i32) -> PendingOp {
        PendingOp::Close {
            mode: Mode::Callback,
            fd,
        }
    }

    fn fd_of(op: Option<PendingOp>) -> Option<i32> {
        match op {
            Some(PendingOp::Close { fd, .. }) => Some(fd),
            _ => None,
        }
    }

    #[test]
    fn op_map_handles_collisions_overwrites_stale_ids_and_shrink() {
        let mut map = OpMap::default();
        assert!(map.remove(&1).is_none());

        // Find keys that collide on the last slot (15) and on slot 0 of the initial 16-slot table.
        let mask16 = 15usize;
        let end_keys = (1u32..)
            .filter(|&k| OpMap::slot_idx(k, mask16) == mask16)
            .take(4)
            .collect::<Vec<u32>>();
        let zero_keys = (1u32..)
            .filter(|&k| OpMap::slot_idx(k, mask16) == 0)
            .take(3)
            .collect::<Vec<u32>>();
        let [e0, e1, e2, e3] = <[u32; 4]>::try_from(end_keys.as_slice()).unwrap_or([0; 4]);
        let [z0, z1, z2] = <[u32; 3]>::try_from(zero_keys.as_slice()).unwrap_or([0; 3]);
        assert_ne!(e0, 0);
        assert_ne!(z0, 0);

        // Insert 4 keys hashing to slot 15 (land at 15, 0, 1, 2 wrapping across the end),
        // then 2 keys hashing to slot 0 (displaced to 3, 4 behind the wrapped cluster).
        for k in [e0, e1, e2, e3, z0, z1] {
            map.insert(k, dummy_op(k.cast_signed()));
        }
        assert_eq!(map.slots.len(), 16);
        assert_eq!(map.len, 6);

        // Delete the head at slot 15: wrapped entries shift backward across the wrap boundary.
        assert_eq!(fd_of(map.remove(&e0)), Some(e0.cast_signed()));
        assert!(map.get(&e0).is_none());
        // Overwrite a displaced wrapped key and verify every remaining key stays reachable.
        map.insert(e3, dummy_op(-99));
        for k in [e1, e2, z0, z1] {
            assert!(
                matches!(map.get(&k), Some(PendingOp::Close { fd, .. }) if *fd == k.cast_signed())
            );
        }
        assert!(matches!(
            map.get(&e3),
            Some(PendingOp::Close { fd: -99, .. })
        ));

        // Delete the middle of the wrapped cluster (at slot 0), then insert a fresh slot-0 key
        // sitting at its home slot 0 while e1 sits at 15; deleting e1 must NOT shift z2 from 0 to 15.
        assert_eq!(fd_of(map.remove(&e2)), Some(e2.cast_signed()));
        assert_eq!(fd_of(map.remove(&e3)), Some(-99));
        assert_eq!(fd_of(map.remove(&z0)), Some(z0.cast_signed()));
        assert_eq!(fd_of(map.remove(&z1)), Some(z1.cast_signed()));
        map.insert(z2, dummy_op(777));
        assert_eq!(fd_of(map.remove(&e1)), Some(e1.cast_signed()));
        assert!(matches!(
            map.get(&z2),
            Some(PendingOp::Close { fd: 777, .. })
        ));
        assert_eq!(fd_of(map.remove(&z2)), Some(777));
        assert_eq!(map.len, 0);

        // Insert across multiple grows (including colliding clusters rehashed on resize),
        // overwrite a key, check stale IDs, remove in mixed order, and verify shrink-on-empty.
        for i in 1u32..=600 {
            map.insert(i, dummy_op(i.cast_signed()));
        }
        map.insert(42, dummy_op(-42));
        assert!(matches!(
            map.get(&42),
            Some(PendingOp::Close { fd: -42, .. })
        ));
        assert_eq!(fd_of(map.remove(&42)), Some(-42));
        assert!(map.get(&42).is_none());
        assert!(map.remove(&42).is_none());

        for i in (2u32..=600).step_by(2) {
            if i == 42 {
                continue;
            }
            assert_eq!(fd_of(map.remove(&i)), Some(i.cast_signed()));
        }
        for i in (1u32..=599).step_by(2) {
            assert_eq!(fd_of(map.remove(&i)), Some(i.cast_signed()));
        }
        assert_eq!(map.len, 0);
        assert!(map.slots.is_empty());

        // Exercise into_values() on a non-empty map with wrapped collisions.
        for k in [e0, e1, e2, e3] {
            map.insert(k, dummy_op(k.cast_signed()));
        }
        let mut vals = map
            .into_values()
            .filter_map(|op| fd_of(Some(op)))
            .collect::<Vec<i32>>();
        vals.sort_unstable();
        let mut expected = [e0, e1, e2, e3]
            .into_iter()
            .map(u32::cast_signed)
            .collect::<Vec<i32>>();
        expected.sort_unstable();
        assert_eq!(vals, expected);
    }
}
