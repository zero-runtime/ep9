//! `captureRejections`: a listener that gives a promise which is rejected ends in the method
//! `[Symbol.for('nodejs.rejection')]` of the emitter, or in its 'error' event.

use ep9_vm::{Args, Cx, HostTable, JsResult, Local, Rest};

use super::data::{Data, Item};
use super::emitter::{cold_members, each, invoke, new_this, old_closure, read};
use super::errors;

/// The places of the state of the reaction: the closure data of [`rejected`].
mod state {
    pub(super) const THAT: u64 = 0;
    pub(super) const TYPE: u64 = 1;
    pub(super) const ARGS: u64 = 2;
    pub(super) const DATA: u64 = 3;
}

/// node's `addCatch` for an emitter with `[kCapture]` on.
#[cold]
#[inline(never)]
pub(super) fn add_catch<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    that: Local<'s>,
    promise: Local<'s>,
    ty: Local<'s>,
    args: Rest<'s>,
) -> JsResult<()> {
    let r = (|| {
        // (a getter `then` may throw at a second read: one read)
        let then = read(cx, promise, "then")?;
        if !then.is_callable() {
            return Ok(());
        }
        let list = cx.new_array();
        for (i, v) in args.iter().enumerate() {
            cx.create_data_property_index_or_throw(list, i as u64, v)?;
        }
        let state = cx.new_record(&[that, ty, list.into(), d.value()]);
        let f = old_closure(cx, reaction, state)?;
        let key = d.key(cx, Item::KeyCall)?;
        let args = [promise, Local::undefined(), f];
        invoke(cx, then, key, "then.call", &args).map(|_| ())
    })();
    let Err(t) = r else {
        return Ok(());
    };
    let e = cx.catch_exception(t)?;
    emit_error(cx, d, that, e)
}

/// `that.emit('error', e)`.
fn emit_error<'s>(cx: &mut Cx<'s>, d: Data<'s>, that: Local<'s>, e: Local<'s>) -> JsResult<()> {
    let (emit, error) = (d.key(cx, Item::KeyEmit)?, d.item(cx, Item::KeyError));
    invoke(cx, that, emit, "that.emit", &[error, e]).map(|_| ())
}

/// The function `rejected`: a `function(err) {}` of node, which a `then` of a program gets.
fn reaction(t: &mut HostTable) {
    t.file(super::FILE);
    t.method("f", 1, rejected).named("").constructs();
}

/// The reaction: `process.nextTick(emitUnhandledRejectionOrErr, that, err, type, args)`, so that no further
/// rejection comes from this promise.
#[cold]
fn rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = match new_target.as_object() {
        Some(new_target) => new_this(cx, new_target)?,
        None => Local::undefined(),
    };
    let Some(state) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let item = |cx: &Cx<'s>, i: u64| cx.dense_element(state, i).unwrap_or(Local::undefined());
    let data = item(cx, state::DATA);
    let d = Data::from(cx, data)?;
    let process = errors::module(cx, d, "node:process")?;
    let key = cx.key("nextTick");
    let list = [
        d.item(cx, Item::OnRejection),
        item(cx, state::THAT),
        args.get(0),
        item(cx, state::TYPE),
        item(cx, state::ARGS),
    ];
    invoke(cx, process, key, "process.nextTick", &list)?;
    Ok(this)
}

cold_members! {
    /// node's `emitUnhandledRejectionOrErr(ee, err, type, args)`.
    emit_rejection = emit_rejection_body;
}

#[cold]
fn emit_rejection_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (ee, err, ty) = (args.get(0), args.get(1), args.get(2));
    let rejection = d.key(cx, Item::Rejection)?;
    if cx.get_v(ee, rejection)?.is_callable() {
        let f = cx.get_v(ee, rejection)?;
        let mut list = cx.args_builder();
        list.push(cx, err)?;
        list.push(cx, ty)?;
        if let Some(rest) = args.get(3).as_array() {
            // `...args`: a program can replace the iterator of an Array
            each(cx, rest, |cx, v| list.push(cx, v))?;
        }
        cx.call_built(f, ee, list)?;
        return Ok(Local::undefined());
    }
    // No capture for the 'error' event, or this could go on for ever.
    let key = d.key(cx, Item::Capture)?;
    let before = cx.get_v(ee, key)?;
    let r = cx
        .put(ee, key, Local::boolean(false))
        .and_then(|()| emit_error(cx, d, ee, err));
    // (`finally`: a program can handle the throw of the listener as an uncaught exception)
    match r {
        Ok(()) => cx.put(ee, key, before)?,
        Err(t) => {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            cx.put(ee, key, before)?;
            return Err(cx.throw_again(e, at));
        }
    }
    Ok(Local::undefined())
}
