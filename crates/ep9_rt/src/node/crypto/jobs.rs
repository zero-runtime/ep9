//! The functions of `node:crypto` with a callback or a promise: the work runs on a thread of `pool.rs`, or here if it is
//! short, and the answer comes in its own turn.
//!
//! ```text
//!  begin(.., work, finish, kept)  ─► a thread, or this one if it is short ([`Cost`]):  work() ─► place
//!                                 ─► Task::Completion ─► done ─► finish(cx, data, kept, result)
//! ```

use std::sync::{Arc, Mutex, PoisonError};

use ep9_crypto::key::KeyData;
use ep9_crypto::wiped::Wiped;
use ep9_vm::{Args, Cx, HostFn, JsArray, JsResult, Local};

use super::Item;
use super::args::Fail;
use super::data::Data;
use super::webcrypto::CryptoKeyData;
use crate::keep;
use crate::loop_::Task;
use crate::node::{pool, shared};

/// What a job gives.
pub(super) enum JobValue {
    Bytes(Vec<u8>),
    /// Bytes that are a secret, like a shared key or a derived one.
    Hidden(Wiped),
    /// A new shared key, and its sealed text.
    Two(Wiped, Vec<u8>),
    Flag(bool),
    Secret(Arc<KeyData>),
    CryptoKey(Arc<CryptoKeyData>),
    /// A public and a private key of `crypto.subtle`.
    CryptoKeys([Arc<CryptoKeyData>; 2]),
    /// A public and a private key, and the forms in which they go out.
    Pair(Arc<KeyData>, Arc<KeyData>, Box<super::keygen::Forms>),
}

pub(super) type JobEnd = Result<JobValue, Fail>;
pub(super) type JobWork = Box<dyn FnOnce() -> JobEnd + Send>;
/// What runs with the result.
trait Finish {
    /// `kept` is the record of [`begin`].
    fn run<'s>(
        self: Box<Self>,
        cx: &mut Cx<'s>,
        data: Data<'s>,
        kept: Local<'s, JsArray>,
        done: JobEnd,
    ) -> JsResult<()>;
}

impl<F> Finish for F
where
    F: for<'t> FnOnce(&mut Cx<'t>, Data<'t>, Local<'t, JsArray>, JobEnd) -> JsResult<()>,
{
    fn run<'s>(
        self: Box<Self>,
        cx: &mut Cx<'s>,
        data: Data<'s>,
        kept: Local<'s, JsArray>,
        done: JobEnd,
    ) -> JsResult<()> {
        self(cx, data, kept, done)
    }
}

/// How long the work of a job takes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cost {
    /// Less than a thread needs to start it, some microseconds: it is done at once.
    Tiny,
    /// At most about 50 us. It is done at once too, unless the program started more of them before it reads the first
    /// answer: then the threads do them side by side.
    Short,
    Long,
}

impl Cost {
    /// Of a hash function or a cipher over `len` bytes.
    pub(super) fn of_bytes(len: usize) -> Cost {
        match len {
            0..=0x4000 => Cost::Tiny,
            0x4001..=0x1_0000 => Cost::Short,
            _ => Cost::Long,
        }
    }

    /// [`Cost::Short`], or a long one.
    pub(super) fn short_if(is_short: bool) -> Cost {
        if is_short { Cost::Short } else { Cost::Long }
    }
}

/// So many short jobs without a read answer are done at once.
const AT_ONCE: u32 = 2;

/// A job whose answer did not come yet.
pub(super) struct Waiting {
    cost: Cost,
    place: Arc<Mutex<Option<JobEnd>>>,
    finish: Box<dyn Finish>,
}

/// Runs `work`, and then `finish` with its result and `kept`. `name`: the type of the resource (node's async_hooks).
pub(super) fn begin<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    name: &str,
    cost: Cost,
    work: JobWork,
    finish: impl for<'t> FnOnce(&mut Cx<'t>, Data<'t>, Local<'t, JsArray>, JobEnd) -> JsResult<()>
    + 'static,
    kept: &[Local<'s>],
) -> JsResult<()> {
    let rt = shared(cx)?;
    let k = data.object(cx, Item::Keep)?;
    let op = rt.lp.next_id();
    let done_fn = match data.item(cx, Item::JobDone) {
        made if !made.is_undefined() => made,
        _ => {
            let made = cx.new_builtin_closure(done as HostFn, "", 2, data.value());
            data.put(cx, Item::JobDone, made)?;
            made.into()
        }
    };
    let kept = cx.new_record(kept);
    let all = cx.new_record(&[Local::number(f64::from(op)), kept.into()]);
    let entry = cx.new_record(&[done_fn, all.into()]);
    keep::store(cx, k, op, name, entry)?;
    let place = Arc::new(Mutex::new(None));
    let waiting = Waiting {
        cost,
        place: Arc::clone(&place),
        finish: Box::new(finish),
    };
    rt.crypto.jobs.borrow_mut().insert(op, waiting);
    rt.lp.begin_op(op);
    let waker = rt.lp.waker();
    let job = move || {
        let result = work();
        *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
        waker.post(Task::Completion { op, result: Ok(0) });
    };
    let short = &rt.crypto.short_jobs;
    let is_here = match cost {
        Cost::Tiny => true,
        Cost::Short => {
            short.set(short.get() + 1);
            short.get() <= AT_ONCE
        }
        Cost::Long => false,
    };
    match is_here {
        true => job(),
        false => pool::run(Box::new(job)),
    }
    Ok(())
}

/// The answer for the entry `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
fn done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let data = Data::of(cx, &args)?;
    let is_end = args.get(1).as_bool() == Some(true);
    let Some(all) = args.get(0).as_array().filter(|_| !is_end) else {
        return Ok(none);
    };
    let [op, kept] = [0, 1].map(|i| cx.dense_element(all, i).unwrap_or(none));
    let op = cx.to_uint32(op)?;
    let rt = shared(cx)?;
    let waiting = rt.crypto.jobs.borrow_mut().remove(&op);
    if waiting.as_ref().is_some_and(|w| w.cost == Cost::Short) {
        let short = &rt.crypto.short_jobs;
        short.set(short.get().saturating_sub(1));
    }
    if let (Some(waiting), Some(kept)) = (waiting, kept.as_array()) {
        let mut place = waiting.place.lock().unwrap_or_else(PoisonError::into_inner);
        let result = place.take();
        drop(place);
        if let Some(result) = result {
            waiting.finish.run(cx, data, kept, result)?;
        }
    }
    Ok(none)
}

/// The item `i` of a record.
pub(super) fn item<'s>(cx: &Cx<'s>, kept: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(kept, i).unwrap_or(Local::undefined())
}

/// `callback(error)`, or `callback(null, give(result))`. The callback is the item 0.
pub(super) fn to_callback<'s>(
    cx: &mut Cx<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
    give: impl FnOnce(&mut Cx<'s>, JobValue) -> JsResult<Local<'s>>,
) -> JsResult<()> {
    let none = Local::undefined();
    let callback = item(cx, kept, 0);
    match done {
        Ok(out) => {
            let v = give(cx, out)?;
            cx.call(callback, none, &[Local::null(), v])?;
        }
        Err(fail) => {
            let e = fail.value(cx)?;
            cx.call(callback, none, &[e])?;
        }
    }
    Ok(())
}

/// The value of a function that waits for its result.
pub(super) fn now<'s>(cx: &mut Cx<'s>, done: JobEnd) -> JsResult<JobValue> {
    done.map_err(|fail| fail.throw(cx))
}
