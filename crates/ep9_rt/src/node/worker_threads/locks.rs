//! `worker_threads.locks` (the Web Locks API): a port of node's lib/internal/locks.js and src/node_locks.cc (v24.22.1,
//! MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  request(name, options, callback) ─► checks ─► Table::ask (one table for all threads of the program)
//!        run(): each request of this thread that can go on
//!           free   ─► held ─► callback(Lock) ─► its value or its promise ─► given back ─► the promise of request
//!           busy   ─► `ifAvailable`: callback(null); else it waits
//!           of another thread that can go on ─► Down::Locks ─► run() there
//!        steal     ─► the locks with that name are gone; the promise of each of them rejects with an AbortError
//! ```
//!
//! The table has names and numbers only. The callback and the promise of a request are in [`Wt::Requests`] of the thread
//! that asked.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, ObjectClass,
    PromiseState, WellKnownSymbol,
};

use super::super::errors::validate;
use super::super::event_target::data::Data;
use super::super::event_target::{fail, js};
use super::super::{get, shared, throw_code};
use super::{WT_FILE, Wt, broken};
use crate::clone;
use crate::flow::{self, Flow, FlowState, Got, Next};

/// A lock, or a request for one.
struct Entry {
    thread: u32,
    /// Its number among the requests of that thread.
    number: u32,
    name: Arc<[u16]>,
    shared: bool,
    steal: bool,
    if_available: bool,
}

/// The locks of a program.
#[derive(Default)]
pub(crate) struct Table(Mutex<Lists>);

#[derive(Default)]
struct Lists {
    held: Vec<Entry>,
    waiting: VecDeque<Entry>,
    /// The locks that a thread lost by `steal`, which it has not been told.
    stolen: Vec<(u32, u32)>,
}

/// What a thread does next.
enum Work {
    Grant(Entry, Vec<u32>),
    Busy(Entry),
    Nothing,
}

impl Lists {
    fn is_free(&self, r: &Entry) -> bool {
        r.steal
            || !self
                .held
                .iter()
                .any(|h| h.name == r.name && (!r.shared || !h.shared))
    }

    /// The first request of `thread` that can go on. `wake`: the other threads with one.
    fn next(&mut self, thread: u32, wake: &mut Vec<u32>) -> Work {
        let mut first: BTreeMap<&[u16], bool> = BTreeMap::new();
        let mut found = None;
        for (i, r) in self.waiting.iter().enumerate() {
            let after = match first.get(&*r.name) {
                Some(of_first) => !r.shared || !of_first,
                None => {
                    first.insert(&r.name, r.shared);
                    false
                }
            };
            let free = !after && self.is_free(r);
            if !free && !r.if_available {
                continue;
            }
            if r.thread == thread {
                found = Some((i, free));
                break;
            }
            if !wake.contains(&r.thread) {
                wake.push(r.thread);
            }
        }
        let Some((i, free)) = found else {
            return Work::Nothing;
        };
        let Some(r) = self.waiting.remove(i) else {
            return Work::Nothing;
        };
        if !free {
            return Work::Busy(r);
        }
        let mut lost = Vec::new();
        if r.steal {
            for h in self.held.extract_if(.., |h| h.name == r.name) {
                if h.thread == thread {
                    lost.push(h.number);
                } else {
                    self.stolen.push((h.thread, h.number));
                    if !wake.contains(&h.thread) {
                        wake.push(h.thread);
                    }
                }
            }
        }
        self.held.push(Entry {
            thread,
            number: r.number,
            name: Arc::clone(&r.name),
            shared: r.shared,
            steal: false,
            if_available: false,
        });
        Work::Grant(r, lost)
    }
}

impl Table {
    fn lists(&self) -> MutexGuard<'_, Lists> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A worker ends: its locks are free. Gives the threads that can go on then.
    pub(crate) fn leave(&self, thread: u32) -> Vec<u32> {
        let mut lists = self.lists();
        lists.held.retain(|e| e.thread != thread);
        lists.waiting.retain(|e| e.thread != thread);
        lists.stolen.retain(|(t, _)| *t != thread);
        let mut wake = Vec::new();
        lists.next(thread, &mut wake);
        wake
    }
}

// ---- what a thread does ------------------------------------------------------------------------------------

/// The places of a record of [`Wt::Requests`].
const CALLBACK: u64 = 0;
const PROMISE: u64 = 1;

fn requests<'s>(cx: &mut Cx<'s>, wt: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(all) = wt.item(cx, Wt::Requests).as_object() {
        return Ok(all);
    }
    let all = cx.new_collection(Local::null(), ObjectClass::Map);
    wt.put(cx, Wt::Requests, all)?;
    Ok(all)
}

/// The callback and the promise of the request `number`; they are out of the list then.
fn take<'s>(
    cx: &mut Cx<'s>,
    wt: Data<'s>,
    number: u32,
) -> JsResult<Option<(Local<'s>, Local<'s, JsObject>)>> {
    let all = requests(cx, wt)?;
    let key = Local::number(f64::from(number));
    let Some(r) = cx
        .collection_get(all, ObjectClass::Map, key)?
        .and_then(|r| r.as_array())
    else {
        return Ok(None);
    };
    cx.collection_delete(all, ObjectClass::Map, key)?;
    let f = cx.dense_element(r, CALLBACK).unwrap_or(Local::undefined());
    let p = cx.dense_element(r, PROMISE).and_then(|p| p.as_object());
    Ok(p.map(|p| (f, p)))
}

fn thread_of(cx: &mut Cx<'_>) -> JsResult<u32> {
    Ok(shared(cx)?.workers.thread_id())
}

/// The promise of a lock that another request took.
fn lose<'s>(cx: &mut Cx<'s>, wt: Data<'s>, number: u32) -> JsResult<()> {
    let lost = lost_of(cx, wt)?;
    let key = Local::number(f64::from(number));
    let Some(promise) = cx.collection_get(lost, ObjectClass::Map, key)? else {
        return Ok(());
    };
    cx.collection_delete(lost, ObjectClass::Map, key)?;
    let e = abort_error(cx, wt)?;
    if let Some(p) = promise.as_object() {
        cx.reject_promise(p, e);
    }
    Ok(())
}

/// Map: the number of a lock that this thread holds ─► its promise.
fn lost_of<'s>(cx: &mut Cx<'s>, wt: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(all) = wt.item(cx, Wt::Granted).as_object() {
        return Ok(all);
    }
    let all = cx.new_collection(Local::null(), ObjectClass::Map);
    wt.put(cx, Wt::Granted, all)?;
    Ok(all)
}

fn dom_error<'s>(cx: &mut Cx<'s>, wt: Data<'s>, text: &str, name: &str) -> JsResult<Local<'s>> {
    let k = wt.object(cx, Wt::K)?;
    clone::new_dom_exception(cx, k, text, name)
}

fn abort_error<'s>(cx: &mut Cx<'s>, wt: Data<'s>) -> JsResult<Local<'s>> {
    dom_error(cx, wt, "The operation was aborted", "AbortError")
}

/// `LockManager::ProcessQueue`: all requests of this thread that can go on.
pub(crate) fn run<'s>(cx: &mut Cx<'s>, wt: Data<'s>) -> JsResult<()> {
    let thread = thread_of(cx)?;
    let rt = shared(cx)?;
    let threads = rt.workers.threads();
    let mine: Vec<u32> = {
        let mut lists = threads.locks.lists();
        let of_me = lists.stolen.extract_if(.., |(t, _)| *t == thread);
        of_me.map(|(_, n)| n).collect()
    };
    for number in mine {
        lose(cx, wt, number)?;
    }
    loop {
        let mut wake = Vec::new();
        let work = threads.locks.lists().next(thread, &mut wake);
        for id in wake {
            threads.wake_for_locks(id);
        }
        let (r, lost) = match work {
            Work::Nothing => return Ok(()),
            Work::Busy(r) => {
                if let Some((f, promise)) = take(cx, wt, r.number)? {
                    let got = js::call(cx, f, Local::undefined(), &[Local::null()]);
                    settle(cx, promise, got)?;
                }
                continue;
            }
            Work::Grant(r, lost) => (r, lost),
        };
        for number in lost {
            lose(cx, wt, number)?;
        }
        let Some((f, promise)) = take(cx, wt, r.number)? else {
            continue;
        };
        let held = lost_of(cx, wt)?;
        let number = Local::number(f64::from(r.number));
        cx.collection_set(held, ObjectClass::Map, number, promise)?;
        let name = cx.new_string_utf16(&r.name)?;
        let lock = new_lock(cx, wt, name, r.shared)?;
        let got = js::call(cx, f, Local::undefined(), &[lock]);
        match got {
            Ok(v) if cx.is_promise(v) => {
                let origin = (Local::undefined(), Local::undefined());
                flow::start::<Held>(cx, origin, &[wt.value(), number, v])?;
            }
            got => give_back(cx, wt, r.number, got)?,
        }
    }
}

/// `promise` gets what a callback gave.
fn settle<'s>(
    cx: &mut Cx<'s>,
    promise: Local<'s, JsObject>,
    got: JsResult<Local<'s>>,
) -> JsResult<()> {
    match got {
        Ok(v) => cx.resolve_pending(promise, v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
            Ok(())
        }
    }
}

/// The lock `number` of this thread is free; the promise of its request gets `got`.
fn give_back<'s>(
    cx: &mut Cx<'s>,
    wt: Data<'s>,
    number: u32,
    got: JsResult<Local<'s>>,
) -> JsResult<()> {
    let thread = thread_of(cx)?;
    {
        let threads = shared(cx)?.workers.threads();
        let mut lists = threads.locks.lists();
        lists
            .held
            .retain(|h| h.thread != thread || h.number != number);
    }
    let held = lost_of(cx, wt)?;
    let key = Local::number(f64::from(number));
    let promise = cx.collection_get(held, ObjectClass::Map, key)?;
    cx.collection_delete(held, ObjectClass::Map, key)?;
    match promise.and_then(|p| p.as_object()) {
        Some(promise) => settle(cx, promise, got)?,
        // (another request took it)
        None => {
            if let Err(t) = got {
                cx.catch_exception(t)?;
            }
        }
    }
    Ok(())
}

/// A callback gave a promise. Items: the record, the number of the lock, the promise.
struct Held;

impl Flow for Held {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        if at == 0 {
            return Ok(flow::wait(state.get(cx, 2), 1));
        }
        let Some(wt) = Data::from(state.get(cx, 0)) else {
            return Err(broken(cx));
        };
        let number = state.get(cx, 1).as_number().unwrap_or(0.0) as u32;
        let got = match got {
            Got::Fulfilled(v) => Ok(v),
            Got::Rejected(e) => Err(cx.throw(e)),
        };
        give_back(cx, wt, number, got)?;
        run(cx, wt)?;
        Ok(flow::done(Local::undefined()))
    }
}

// ---- the classes -----------------------------------------------------------------------------------------

pub(super) fn manager_table(t: &mut HostTable) {
    t.file(WT_FILE);
    t.class("LockManager", 0, new_manager);
    t.method("request", 2, request).enumerable();
    t.method("query", 0, query).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "LockManager");
}

fn lock_table(t: &mut HostTable) {
    t.file(WT_FILE);
    t.class("Lock", 0, new_lock_class);
    t.getter("name", lock_name).enumerable();
    t.getter("mode", lock_mode).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "Lock");
}

fn new_manager<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "LockManager"));
    }
    Err(fail::illegal_constructor(cx))
}

fn new_lock_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "Lock"));
    }
    Err(fail::illegal_constructor(cx))
}

/// `new Lock(name, mode)`, as node makes it.
fn new_lock<'s>(
    cx: &mut Cx<'s>,
    wt: Data<'s>,
    name: Local<'s, JsString>,
    shared: bool,
) -> JsResult<Local<'s>> {
    if wt.item(cx, Wt::LockProto).is_undefined() {
        for (at, text) in [(Wt::LockName, "kName"), (Wt::LockMode, "kMode")] {
            let text = cx.new_string(text)?;
            let symbol = cx.new_symbol(text)?;
            wt.put(cx, at, symbol)?;
        }
        let class = cx.new_host_class(lock_table, wt.value(), None)?;
        let proto = cx.get(class, "prototype")?;
        wt.put(cx, Wt::LockProto, proto)?;
    }
    let proto = wt.object(cx, Wt::LockProto)?;
    let o = cx.new_object_with_proto(proto);
    let (k_name, k_mode) = (wt.key(cx, Wt::LockName)?, wt.key(cx, Wt::LockMode)?);
    let mode = cx.key(if shared { "shared" } else { "exclusive" }).value();
    cx.create_data_property_or_throw(o, k_name, name)?;
    cx.create_data_property_or_throw(o, k_mode, mode)?;
    Ok(o.into())
}

fn lock_part<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, at: Wt) -> JsResult<Local<'s>> {
    let wt = Data::of(cx, args)?;
    let proto = wt.object(cx, Wt::LockProto)?;
    let mut o = this.as_object();
    while let Some(up) = o {
        o = cx.get_prototype_of(up)?.as_object();
        if o.is_some_and(|o| cx.is_strictly_equal(o, proto)) {
            let key = wt.key(cx, at)?;
            return js::get_key(cx, this, key);
        }
    }
    Err(fail::invalid_this(cx, "Lock"))
}

fn lock_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    lock_part(cx, this, &args, Wt::LockName)
}

fn lock_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    lock_part(cx, this, &args, Wt::LockMode)
}

// ---- request ---------------------------------------------------------------------------------------------

/// `async request(name, options, callback)`.
fn request<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let u = Local::undefined();
    let items = [args.get(0), args.get(1), args.get(2), data, u, u, u, u, u];
    let p = flow::start::<Request>(cx, (args.callee(), this), &items)?;
    Ok(p.into())
}

/// The items of a [`Request`]: `name`, `options` and `callback` of the program, the record, then these.
const NAME: u32 = 0;
const OPTIONS: u32 = 1;
const CALL: u32 = 2;
const WT: u32 = 3;
const MODE: u32 = 4;
const IF_AVAILABLE: u32 = 5;
const STEAL: u32 = 6;
const SIGNAL: u32 = 7;
/// `[granted]` of a request with a signal.
const MARK: u32 = 8;

struct Request;

fn bad_value(cx: &mut Cx<'_>, text: &str, code: &str) -> ep9_vm::Throw {
    throw_code(cx, ErrorKind::TypeError, text, code)
}

impl Request {
    /// The options; what `request` refuses throws.
    fn checks<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, wt: Data<'s>) -> JsResult<()> {
        if s.get(cx, CALL).is_undefined() {
            let f = s.get(cx, OPTIONS);
            s.set(cx, CALL, f);
            s.set(cx, OPTIONS, Local::undefined());
        }
        let type_code = "ERR_INVALID_ARG_TYPE";
        let name = s.get(cx, NAME);
        if name.as_symbol().is_some() {
            let text = concat!("Val", "ue is a Symbol and cannot be converted to a string.");
            return Err(bad_value(cx, text, type_code));
        }
        let name = cx.to_string(name)?;
        s.set(cx, NAME, name);
        let callback = s.get(cx, CALL);
        validate::function(cx, callback, "callback".into())?;
        let mut options = s.get(cx, OPTIONS);
        if options.is_callable() {
            options = Local::undefined();
        }
        if !options.is_undefined_or_null() && !options.is_object() {
            let text = concat!("Val", "ue cannot be converted to a dictionary");
            return Err(bad_value(cx, text, type_code));
        }
        let mut flags = [false; 2];
        let mut mode = false;
        let mut signal = Local::undefined();
        if let Some(o) = options.as_object() {
            // (the order of the keys of the dictionary)
            let v = cx.get(o, "ifAvailable")?;
            flags[0] = cx.to_boolean(v);
            let v = cx.get(o, "mode")?;
            if !v.is_undefined() {
                if v.as_symbol().is_some() {
                    let text = "mode is a Symbol and cannot be converted to a string.";
                    return Err(bad_value(cx, text, type_code));
                }
                let text = cx.to_rust_string(v)?;
                mode = match text.as_str() {
                    "shared" => true,
                    "exclusive" => false,
                    _ => {
                        let text =
                            format!("mode '{text}' is not a valid enum value of type LockMode.");
                        return Err(bad_value(cx, &text, "ERR_INVALID_ARG_VALUE"));
                    }
                };
            }
            signal = cx.get(o, "signal")?;
            if !signal.is_undefined() && !signal.is_object() {
                return Err(bad_value(cx, "signal is not an object.", type_code));
            }
            let v = cx.get(o, "steal")?;
            flags[1] = cx.to_boolean(v);
        }
        let [if_available, steal] = flags;
        validate::abort_signal(cx, signal, "options.signal".into())?;
        if !signal.is_undefined() {
            let f = js::get(cx, signal, "throwIfAborted")?;
            js::call(cx, f, signal, &[])?;
        }
        let hyphen = cx.to_rust_string(name)?.starts_with('-');
        let refused = if hyphen {
            Some("Lock name may not start with hyphen")
        } else if if_available && steal {
            Some("ifAvailable and steal are mutually exclusive")
        } else if mode && steal {
            Some("mode: \"shared\" and steal are mutually exclusive")
        } else if !signal.is_undefined() && (steal || if_available) {
            Some("signal cannot be used with steal or ifAvailable")
        } else {
            None
        };
        if let Some(text) = refused {
            let e = dom_error(cx, wt, text, "NotSupportedError")?;
            return Err(cx.throw(e));
        }
        s.set(cx, MODE, Local::boolean(mode));
        s.set(cx, IF_AVAILABLE, Local::boolean(if_available));
        s.set(cx, STEAL, Local::boolean(steal));
        s.set(cx, SIGNAL, signal);
        Ok(())
    }

    fn is(cx: &Cx<'_>, s: FlowState<'_>, at: u32) -> bool {
        s.get(cx, at).as_bool() == Some(true)
    }

    /// The request goes into the table. Gives the promise of its lock.
    fn ask<'s>(
        cx: &mut Cx<'s>,
        s: FlowState<'s>,
        wt: Data<'s>,
        callback: Local<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
        let promise = cx.new_promise(proto);
        let number = match wt.item(cx, Wt::LastRequest).as_number() {
            Some(n) => n + 1.0,
            None => 1.0,
        };
        wt.put(cx, Wt::LastRequest, Local::number(number))?;
        let all = requests(cx, wt)?;
        let record = cx.new_record(&[callback, promise.into()]);
        cx.collection_set(all, ObjectClass::Map, Local::number(number), record)?;
        let name = s.get(cx, NAME);
        let name = cx.to_string(name)?;
        let flat = cx.flatten(name)?;
        let name: Arc<[u16]> = cx.string_units(flat).to_utf16().into();
        let entry = Entry {
            thread: thread_of(cx)?,
            number: number as u32,
            name,
            shared: Self::is(cx, s, MODE),
            steal: Self::is(cx, s, STEAL),
            if_available: Self::is(cx, s, IF_AVAILABLE),
        };
        {
            let threads = shared(cx)?.workers.threads();
            let mut lists = threads.locks.lists();
            match entry.steal {
                true => lists.waiting.push_front(entry),
                false => lists.waiting.push_back(entry),
            }
        }
        run(cx, wt)?;
        Ok(promise)
    }

    /// Publishes on a channel of `diagnostics_channel` if somebody listens.
    fn tell<'s>(
        cx: &mut Cx<'s>,
        s: FlowState<'s>,
        wt: Data<'s>,
        event: &str,
        error: Option<Local<'s>>,
    ) -> JsResult<()> {
        if wt.item(cx, Wt::Channels).is_undefined() {
            let k = wt.object(cx, Wt::K)?;
            let dc = get(cx, k, "node:diagnostics_channel")?;
            let channel = js::get(cx, dc, "channel")?;
            let all = cx.new_object_with_proto(Local::null());
            for name in ["start", "grant", "miss", "end"] {
                let full = cx.new_string(&format!("locks.request.{name}"))?;
                let c = js::call(cx, channel, dc, &[full.into()])?;
                cx.create_data_property_or_throw(all, name, c)?;
            }
            wt.put(cx, Wt::Channels, all)?;
        }
        let all = wt.object(cx, Wt::Channels)?;
        let c = cx.get(all, event)?;
        let listens = js::get(cx, c, "hasSubscribers")?;
        if !js::truthy(cx, listens) {
            return Ok(());
        }
        let message = cx.new_object();
        let name = s.get(cx, NAME);
        cx.create_data_property_or_throw(message, "name", name)?;
        let mode = match Self::is(cx, s, MODE) {
            true => "shared",
            false => "exclusive",
        };
        let mode = cx.key(mode).value();
        cx.create_data_property_or_throw(message, "mode", mode)?;
        if let Some(error) = error {
            for (name, at) in [("ifAvailable", IF_AVAILABLE), ("steal", STEAL)] {
                let v = s.get(cx, at);
                cx.create_data_property_or_throw(message, name, v)?;
            }
            cx.create_data_property_or_throw(message, "error", error)?;
        }
        let publish = js::get(cx, c, "publish")?;
        js::call(cx, publish, c, &[message.into()])?;
        Ok(())
    }
}

impl Flow for Request {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let Some(wt) = Data::from(s.get(cx, WT)) else {
            return Err(broken(cx));
        };
        if at == 0 {
            Self::checks(cx, s, wt)?;
            Self::tell(cx, s, wt, "start", None)?;
            let state = Local::from(s.record());
            let signal = s.get(cx, SIGNAL);
            if signal.is_undefined() {
                let f = cx.new_builtin_closure(granted, "wrapCallback", 1, state);
                let p = Self::ask(cx, s, wt, f.into())?;
                return Ok(flow::wait(p, 1));
            }
            let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
            let outer = cx.new_promise(proto);
            let mark = cx.new_record(&[
                Local::boolean(false),
                outer.into(),
                state,
                Local::undefined(),
            ]);
            s.set(cx, MARK, mark);
            let listener = cx.new_builtin_closure(aborted, "abortListener", 0, mark);
            let options = cx.new_object();
            cx.create_data_property_or_throw(options, "once", Local::boolean(true))?;
            let add = js::get(cx, signal, "addEventListener")?;
            let abort = cx.key("abort").value();
            js::call(cx, add, signal, &[abort, listener.into(), options.into()])?;
            let f = cx.new_builtin_closure(granted_later, "wrappedCallback", 1, mark);
            let p = Self::ask(cx, s, wt, f.into())?;
            let origin = (Local::undefined(), Local::undefined());
            flow::start::<WithSignal>(
                cx,
                origin,
                &[state, p.into(), outer.into(), listener.into()],
            )?;
            return Ok(flow::done(outer));
        }
        match got {
            Got::Fulfilled(v) => {
                Self::tell(cx, s, wt, "end", Some(Local::undefined()))?;
                Ok(flow::done(v))
            }
            Got::Rejected(e) => {
                Self::tell(cx, s, wt, "end", Some(e))?;
                Err(cx.throw(e))
            }
        }
    }
}

/// The end of a request with a signal. Items: the state of the request, the promise of the lock, the promise of the
/// program, the listener.
struct WithSignal;

impl Flow for WithSignal {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            return Ok(flow::wait(s.get(cx, 1), 1));
        }
        let Some(of) = s.get(cx, 0).as_array().map(FlowState::of_record) else {
            return Err(broken(cx));
        };
        let Some(wt) = Data::from(of.get(cx, WT)) else {
            return Err(broken(cx));
        };
        let Some(outer) = s.get(cx, 2).as_object() else {
            return Err(broken(cx));
        };
        match got {
            Got::Fulfilled(v) => {
                Request::tell(cx, of, wt, "end", Some(Local::undefined()))?;
                resolve(cx, outer, v)?;
            }
            Got::Rejected(e) => {
                Request::tell(cx, of, wt, "end", Some(e))?;
                if is_pending(cx, outer) {
                    cx.reject_promise(outer, e);
                }
            }
        }
        let signal = of.get(cx, SIGNAL);
        let remove = js::get(cx, signal, "removeEventListener")?;
        let abort = cx.key("abort").value();
        let listener = s.get(cx, 3);
        js::call(cx, remove, signal, &[abort, listener])?;
        Ok(flow::done(Local::undefined()))
    }
}

fn is_pending<'s>(cx: &mut Cx<'s>, promise: Local<'s, JsObject>) -> bool {
    matches!(cx.promise_state(promise), Ok(PromiseState::Pending))
}

fn resolve<'s>(cx: &mut Cx<'s>, promise: Local<'s, JsObject>, v: Local<'s>) -> JsResult<()> {
    match is_pending(cx, promise) {
        true => cx.resolve_pending(promise, v),
        false => Ok(()),
    }
}

/// `callback(lock)` of the program, with the event before it.
fn call_back<'s>(cx: &mut Cx<'s>, state: Local<'s>, lock: Local<'s>) -> JsResult<Local<'s>> {
    let Some(s) = state.as_array().map(FlowState::of_record) else {
        return Err(broken(cx));
    };
    let Some(wt) = Data::from(s.get(cx, WT)) else {
        return Err(broken(cx));
    };
    let event = if lock.is_null() { "miss" } else { "grant" };
    Request::tell(cx, s, wt, event, None)?;
    let f = s.get(cx, CALL);
    js::call(cx, f, Local::undefined(), &[lock])
}

fn granted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx.closure_data(args.callee());
    call_back(cx, state, args.get(0))
}

/// The same one job later, if the signal did not abort. Items: the mark, the lock.
struct Later;

impl Flow for Later {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            return Ok(flow::wait(Local::undefined(), 1));
        }
        got.value(cx)?;
        let Some(mark) = s.get(cx, 0).as_array() else {
            return Err(broken(cx));
        };
        let state = cx.dense_element(mark, 2).unwrap_or(Local::undefined());
        let Some(of) = state.as_array().map(FlowState::of_record) else {
            return Err(broken(cx));
        };
        let signal = of.get(cx, SIGNAL);
        let aborted = js::get(cx, signal, "aborted")?;
        if js::truthy(cx, aborted) {
            return Ok(flow::done(Local::undefined()));
        }
        cx.set_index(mark, 0, Local::boolean(true), true)?;
        let lock = s.get(cx, 1);
        Ok(flow::done(call_back(cx, state, lock)?))
    }
}

fn granted_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mark = cx.closure_data(args.callee());
    let u = Local::undefined();
    Ok(flow::start::<Later>(cx, (args.callee(), u), &[mark, args.get(0)])?.into())
}

/// The listener of the signal: a request that waits rejects.
fn aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(mark) = cx.closure_data(args.callee()).as_array() else {
        return Err(broken(cx));
    };
    let part = |cx: &Cx<'s>, i| cx.dense_element(mark, i).unwrap_or(Local::undefined());
    if part(cx, 0).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    let Some(s) = part(cx, 2).as_array().map(FlowState::of_record) else {
        return Err(broken(cx));
    };
    let signal = s.get(cx, SIGNAL);
    let mut reason = js::get(cx, signal, "reason")?;
    if !cx.to_boolean(reason) {
        let Some(wt) = Data::from(s.get(cx, WT)) else {
            return Err(broken(cx));
        };
        reason = abort_error(cx, wt)?;
    }
    if let Some(p) = part(cx, 1).as_object()
        && is_pending(cx, p)
    {
        cx.reject_promise(p, reason);
    }
    Ok(Local::undefined())
}

// ---- query -----------------------------------------------------------------------------------------------

/// `async query()`: the locks and the requests of this thread.
fn query<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = flow::promise_of(cx, |cx| {
        let wt = Data::of(cx, &args)?;
        if !js::same(cx, this, wt.item(cx, Wt::Locks)) {
            return Err(fail::invalid_this(cx, "LockManager"));
        }
        let thread = thread_of(cx)?;
        let threads = shared(cx)?.workers.threads();
        let client = format!("node-{}-{thread}", std::process::id());
        let (held, pending) = {
            let lists = threads.locks.lists();
            let of_me = |e: &&Entry| e.thread == thread;
            let part = |e: &Entry| (Arc::clone(&e.name), e.shared);
            (
                lists
                    .held
                    .iter()
                    .filter(of_me)
                    .map(part)
                    .collect::<Vec<_>>(),
                lists
                    .waiting
                    .iter()
                    .filter(of_me)
                    .map(part)
                    .collect::<Vec<_>>(),
            )
        };
        let out = cx.new_object();
        for (key, list) in [("held", held), ("pending", pending)] {
            let array = cx.new_array();
            for (i, (name, shared)) in (0u64..).zip(list) {
                let info = cx.new_object();
                let name = cx.new_string_utf16(&name)?;
                let mode = cx.key(if shared { "shared" } else { "exclusive" }).value();
                let client = cx.new_string(&client)?;
                cx.create_data_property_or_throw(info, "name", name)?;
                cx.create_data_property_or_throw(info, "mode", mode)?;
                cx.create_data_property_or_throw(info, "clientId", client)?;
                cx.create_data_property_index_or_throw(array, i, info)?;
            }
            cx.create_data_property_or_throw(out, key, array)?;
        }
        Ok(out.into())
    })?;
    Ok(p.into())
}
