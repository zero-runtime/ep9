//! What one thread of the program sends to another: the questions of a parent (`worker.cpuUsage()`), the texts for
//! `process.stdin` and `postMessageToThread` (node's lib/internal/worker/messaging.js, v24.22.1, MIT).
//!
//! ```text
//!  each runtime with workers, and each worker, has an Inbox and a control handle (no reference)
//!  Inbox::push(Down) ─► the handle's Signal ─► Task::Wake ─► received(): a turn for each Down
//!
//!  postMessageToThread(id, value)   Threads::inbox(id) ─► Down::Message with a shared block of 2 words
//!       sender     Atomics.waitAsync on word 0          receiver   process.emit('workerMessage', value, source)
//!       the promise ◄── word 1: 0 delivered, 1 nobody listened, 2 a listener threw ──┘
//!
//!  a question     Down::Ask + InterruptHandle::request: also a worker that runs JS with no end says its CPU time
//! ```
//!
//! node sends each message through the main thread; here it goes straight to the thread, so a main thread that is busy
//! does not hold it up.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use ep9_vm::{Cx, IntrinsicId, JsObject, JsResult, Local, SharedBlockRef};

use super::super::errors::{self, Code, validate};
use super::super::event_target::js;
use super::super::worker_threads::locks::Table;
use super::super::{get, uv};
use super::{Event, Link, lock, ports, stdio};
use crate::clone;
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::loop_::Signal;
use crate::node::shared;
use crate::port::Message;
use crate::state::Shared;

/// What another thread sends to a runtime.
pub(crate) enum Down {
    /// The reader of stdout (1) or stderr (2) of this worker wants more.
    More(u8),
    /// What the parent wrote to `worker.stdin`; `None` is its end.
    Input(Vec<Option<Vec<u8>>>),
    /// A question of the parent and its number.
    Ask(u32, Question),
    /// A lock of `worker_threads.locks` that this thread waits for is free, or it lost one.
    Locks,
    /// `postMessageToThread` of the thread `source`. `answer`: two Int32 words, "answered" and the result.
    Message {
        source: u32,
        message: Box<Message>,
        answer: SharedBlockRef,
    },
}

/// What a parent asks its worker.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Question {
    /// The CPU time of the thread.
    Cpu,
    /// `v8.getHeapStatistics()`.
    Heap,
}

/// What waits for a runtime, from all threads.
#[derive(Default)]
pub(crate) struct Inbox(Mutex<InboxState>);

#[derive(Default)]
struct InboxState {
    list: Vec<Down>,
    signal: Option<Signal>,
    /// The runtime has ended.
    closed: bool,
}

impl Inbox {
    /// False: the runtime has ended.
    pub(super) fn push(&self, d: Down) -> bool {
        let mut st = lock(&self.0);
        if st.closed {
            return false;
        }
        st.list.push(d);
        if let Some(signal) = &st.signal {
            signal.send();
        }
        true
    }

    pub(super) fn open(&self, signal: Signal) {
        let mut st = lock(&self.0);
        if !st.list.is_empty() {
            signal.send();
        }
        st.signal = Some(signal);
    }

    fn take(&self) -> Vec<Down> {
        std::mem::take(&mut lock(&self.0).list)
    }

    fn close(&self) -> Vec<Down> {
        let mut st = lock(&self.0);
        st.closed = true;
        std::mem::take(&mut st.list)
    }

    /// The thread of the worker answers the questions for its CPU time, in the middle of a script.
    fn answer_cpu(&self, link: &Link) {
        let asked = {
            let mut st = lock(&self.0);
            let cpu = |d: &mut Down| matches!(d, Down::Ask(_, Question::Cpu));
            st.list.extract_if(.., cpu).collect::<Vec<Down>>()
        };
        for d in asked {
            if let Down::Ask(number, _) = d {
                link.push(Event::Answer(number, cpu_time()));
            }
        }
    }
}

/// `[user, system]` of this thread in microseconds, or `[errno]`.
fn cpu_time() -> Vec<f64> {
    match ep9_os::thread_time() {
        Ok((user, system)) => vec![user as f64, system as f64],
        Err(e) => vec![f64::from(uv::of(&e).1)],
    }
}

/// The threads of a program.
#[derive(Default)]
pub(crate) struct Threads {
    /// The newest thread id; the main thread is 0.
    last_id: AtomicU32,
    inboxes: Mutex<BTreeMap<u32, Weak<Inbox>>>,
    /// `worker_threads.locks`.
    pub(in crate::node) locks: Table,
    /// `performance.timeOrigin`.
    origin: OnceLock<f64>,
}

impl Threads {
    pub(super) fn time_origin(&self, make: impl FnOnce() -> f64) -> f64 {
        *self.origin.get_or_init(make)
    }

    pub(super) fn next_id(&self) -> u32 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The program has made a worker.
    pub(super) fn any(&self) -> bool {
        self.last_id.load(Ordering::Relaxed) > 0
    }

    pub(super) fn enter(&self, id: u32, inbox: &Arc<Inbox>) {
        lock(&self.inboxes).insert(id, Arc::downgrade(inbox));
    }

    /// The main thread is there when it starts its first worker.
    pub(super) fn enter_main(&self, rt: &Shared) {
        if !rt.workers.is_worker() {
            self.enter(0, &rt.workers.inbox);
        }
    }

    pub(super) fn leave(&self, rt: &Shared) {
        if let Some(me) = &rt.workers.me {
            lock(&self.inboxes).remove(&me.id);
            for id in self.locks.leave(me.id) {
                self.wake_for_locks(id);
            }
        }
    }

    /// The thread `id` looks at its requests for locks.
    pub(in crate::node) fn wake_for_locks(&self, id: u32) {
        if let Some(inbox) = self.inbox(id) {
            inbox.push(Down::Locks);
        }
    }

    fn inbox(&self, id: u32) -> Option<Arc<Inbox>> {
        lock(&self.inboxes).get(&id).and_then(Weak::upgrade)
    }
}

/// The loop handle `id` is the control handle of this runtime.
pub(crate) fn is_control(rt: &Shared, id: u32) -> bool {
    rt.workers.control.get() == Some(id)
}

/// What waits for this runtime.
pub(crate) fn take(rt: &Shared) -> Vec<Down> {
    rt.workers.inbox.take()
}

/// The turn of one [`Down`].
pub(crate) fn received<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, d: Down) -> JsResult<()> {
    match d {
        Down::More(fd) => stdio::own_more(cx, k, usize::from(fd)),
        Down::Locks => super::super::worker_threads::locks_changed(cx, k),
        Down::Input(chunks) => stdio::input(cx, k, &chunks),
        Down::Ask(number, question) => {
            let rt = shared(cx)?;
            if let Some(me) = &rt.workers.me {
                me.link.push(answer(cx, number, question));
            }
            Ok(())
        }
        Down::Message {
            source,
            message,
            answer,
        } => {
            let result = match told(cx, k, source, &message) {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(t) => {
                    // (a termination goes on)
                    cx.catch_exception(t)?;
                    2
                }
            };
            reply(cx, &answer, result)
        }
    }
}

fn answer(cx: &mut Cx<'_>, number: u32, question: Question) -> Event {
    Event::Answer(
        number,
        match question {
            Question::Cpu => cpu_time(),
            Question::Heap => super::super::v8::heap_numbers(cx).to_vec(),
        },
    )
}

/// The end of a worker: the questions that wait get their answers, and nothing comes in any more.
pub(super) fn last_answers(cx: &mut Cx<'_>, link: &Link) {
    for d in link.inbox.close() {
        if let Down::Ask(number, question) = d {
            link.push(answer(cx, number, question));
        }
    }
}

/// Asks the worker `id`; the answer comes as [`Event::Answer`] with `number`. False: it has ended.
pub(super) fn ask(rt: &Shared, id: u32, number: u32, question: Question) -> bool {
    let children = rt.workers.children.borrow();
    let Some(child) = children.get(&id).filter(|c| !c.gone) else {
        return false;
    };
    let link = Arc::clone(&child.link);
    let sent = link.inbox.push(Down::Ask(number, question));
    if sent && question == Question::Cpu {
        let st = lock(&child.link.state);
        if let Some((.., interrupts)) = &st.stopper {
            interrupts.request(Box::new(move || link.inbox.answer_cpu(&link)));
        }
    }
    sent
}

// ---- postMessageToThread -----------------------------------------------------------------------------------

/// The element code of an Int32Array (`ep9_vm`: `Cx::atomic_store`).
const INT32: u8 = 5;
/// The bytes of the two words, and the places of them.
const WORDS: u64 = 8;
const ANSWERED: u64 = 0;
const RESULT: u64 = 4;

/// `process.emit('workerMessage', value, source)`: true if somebody listens.
fn told<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    source: u32,
    message: &Message,
) -> JsResult<bool> {
    let value = ports::read_message(cx, k, message)?;
    let process = get(cx, k, "node:process")?;
    let emit = js::get(cx, process, "emit")?;
    let name = cx.key("workerMessage").value();
    let source = Local::number(f64::from(source));
    let r = js::call(cx, emit, process, &[name, value, source])?;
    Ok(cx.to_boolean(r))
}

fn reply(cx: &mut Cx<'_>, block: &SharedBlockRef, result: i32) -> JsResult<()> {
    let words = cx.new_shared_array_buffer_on_block(Local::null(), block)?;
    cx.atomic_store(words, RESULT, INT32, Local::int32(result))?;
    cx.atomic_store(words, ANSWERED, INT32, Local::int32(1))?;
    cx.atomics_notify(words, ANSWERED, 1)?;
    Ok(())
}

/// `async function postMessageToThread(threadId, value, transferList, timeout)`. Items: the 4 arguments, the thread id
/// of the caller, `K`, then the shared buffer.
pub(crate) struct PostMessageToThread;

const BUFFER: u32 = 6;

impl Flow for PostMessageToThread {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        if at == 0 {
            return send(cx, state);
        }
        let response = got.value(cx)?;
        let late = cx.new_string("timed-out")?;
        if cx.is_strictly_equal(response, late) {
            return Err(errors::throw_with(cx, Code::WorkerMessagingTimeout, &[]));
        }
        let words = state.get(cx, BUFFER);
        let result = match words.is_undefined() {
            true => Some(1),
            false => cx.atomic_load(words, RESULT, INT32)?.as_int32(),
        };
        match result {
            Some(1) => Err(errors::throw_with(cx, Code::WorkerMessagingFailed, &[])),
            Some(2) => Err(errors::throw_with(cx, Code::WorkerMessagingErrored, &[])),
            _ => Ok(flow::done(Local::undefined())),
        }
    }
}

fn send<'s>(cx: &mut Cx<'s>, state: FlowState<'s>) -> JsResult<Next<'s>> {
    let id = state.get(cx, 0);
    let value = state.get(cx, 1);
    let (mut list, mut timeout) = (state.get(cx, 2), state.get(cx, 3));
    if list.is_number() && timeout.is_undefined() {
        (list, timeout) = (Local::undefined(), list);
    }
    let limit = match timeout.is_undefined() {
        true => f64::INFINITY,
        false => {
            validate::number(cx, timeout, "timeout".into(), Some(0.0), None)?;
            timeout.as_number().unwrap_or(f64::INFINITY)
        }
    };
    let own = state.get(cx, 4);
    if id.is_number() && id.as_number() == own.as_number() {
        return Err(errors::throw_with(cx, Code::WorkerMessagingSameThread, &[]));
    }
    let to = match id.as_number() {
        Some(n) if n >= 0.0 && n.fract() == 0.0 && n <= f64::from(u32::MAX) => {
            shared(cx)?.workers.threads.inbox(n as u32)
        }
        _ => None,
    };
    let Some(k) = state.get(cx, 5).as_object() else {
        return Ok(flow::done(Local::undefined()));
    };
    if to.is_none() && own.as_number() == Some(0.0) {
        // (the main thread knows the threads: it writes no message for one that is not there)
        return Ok(flow::wait(Local::undefined(), 1));
    }
    let list = super::super::worker_threads::transfer_list(cx, list)?;
    // (a source that is no port: the buffers leave this isolate as bytes)
    let parcel = clone::serialize(cx, k, value, list, Some(Local::undefined()))?;
    let message = Box::new(Message::new(parcel.wire, parcel.cargo));
    let Some(to) = to else {
        return Ok(flow::wait(Local::undefined(), 1));
    };
    let proto = cx.intrinsic(IntrinsicId::SharedArrayBufferPrototype);
    let words = cx.allocate_shared_array_buffer(proto, WORDS, None)?;
    let answer = cx.shared_array_buffer_block(words)?;
    let r = cx.atomics_wait_async(words, ANSWERED, INT32, Local::int32(0), limit)?;
    let promise = cx.get(r, "value")?;
    let source = own.as_number().unwrap_or(0.0) as u32;
    let sent = to.push(Down::Message {
        source,
        message,
        answer,
    });
    if !sent {
        return Ok(flow::wait(Local::undefined(), 1));
    }
    state.set(cx, BUFFER, words);
    Ok(flow::wait(promise, 1))
}
