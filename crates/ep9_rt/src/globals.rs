//! The stage 1 globals (lane L5 design section 8): the timer functions and `queueMicrotask` as
//! built-in closures whose closure data is the keep table `K`, and the test functions `print`
//! and `gc` of the ep9 CLI. They are the loop's test surface. Stage 3 adds the lazy globals
//! `process` and `console` and the `node:timers` object (`node/mod.rs`); the `Timeout` object
//! is not here yet (a timer is an int32 id). Map M4 W7 adds the web globals of `web/`
//! (`TextEncoder`, `TextDecoder`, `URLSearchParams`, `URL`, `URLPattern`: data properties, made
//! here).
//!
//! The timer rules (design 5.2; node's rules, G): the delay is `ToNumber`; a value below 1,
//! above 2^31-1 or NaN is 1; a fraction is cut off. Stage 1 returns an int32 id, and
//! `clearTimeout` takes that number.

use std::io::Write as _;

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsArray, JsObject, JsResult, Local, PropertyDescriptor};

use crate::keep;
use crate::state::{self, Shared};

/// The largest delay (node `TIMEOUT_MAX`).
const TIMEOUT_MAX: f64 = 2_147_483_647.0;

/// The 6 timer functions: globals, exports of `node:timers`, and what `node:timers/promises` calls.
pub(crate) const TIMERS: [(&str, u32, HostFn); 6] = [
    ("setTimeout", 5, set_timeout),
    ("clearTimeout", 1, clear_timer),
    ("setInterval", 5, set_interval),
    ("clearInterval", 1, clear_timer),
    ("setImmediate", 4, set_immediate),
    ("clearImmediate", 1, clear_immediate),
];

/// Defines the timer globals and `queueMicrotask` (writable, enumerable, configurable, as node
/// defines them), then the stage 3 globals of `node/mod.rs` (the 6 timer functions are also the
/// `node:timers` exports).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    crate::node::name_global(cx)?;
    let timers = cx.new_object();
    let microtask: [(&str, u32, HostFn); 1] = [("queueMicrotask", 1, queue_microtask)];
    for (name, length, f) in TIMERS.into_iter().chain(microtask) {
        let func = cx.new_builtin_closure(f, name, length, k);
        let g = cx.global();
        cx.define_property_or_throw(
            g,
            name,
            PropertyDescriptor::data(func.into(), true, true, true),
        )?;
        if name != "queueMicrotask" {
            cx.create_data_property_or_throw(timers, name, func)?;
        }
    }
    // The web globals of map M4 W7 that are data properties from the start (`web/`).
    crate::web::install(cx, k)?;
    crate::node::install(cx, k, timers)
}

fn shared(cx: &mut Cx<'_>) -> JsResult<std::rc::Rc<Shared>> {
    match state::current() {
        Some(s) => Ok(s),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: no runtime on this thread")),
    }
}

/// node's `ERR_INVALID_ARG_TYPE` text for a callback that is not a function.
pub(crate) fn not_a_function<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> ep9_vm::Throw {
    crate::node::arg_type_error(cx, "callback", "function", v)
}

/// The delay of a timer in ms.
fn delay_ms<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    let n = cx.to_number(v)?;
    let n = if (1.0..=TIMEOUT_MAX).contains(&n) {
        n.trunc()
    } else {
        1.0
    };
    Ok(n as u64)
}

/// The keep table entry: `f`, then the arguments from index `from` on, as own data properties
/// (no setter of `Array.prototype` runs).
fn entry<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    args: &Args<'s>,
    from: usize,
) -> JsResult<Local<'s, JsArray>> {
    let a = cx.new_array();
    cx.create_data_property_index_or_throw(a, 0, f)?;
    for (at, i) in (1..).zip(from..args.len()) {
        cx.create_data_property_index_or_throw(a, at, args.get(i))?;
    }
    Ok(a)
}

/// The id of a timer or an immediate (an int32 number from 1 up), or `None`.
fn id_of(v: Local<'_>) -> Option<u32> {
    let n = v.as_number()?;
    (n.fract() == 0.0 && (1.0..=TIMEOUT_MAX).contains(&n)).then_some(n as u32)
}

fn int32(id: u32) -> Local<'static> {
    Local::int32(i32::try_from(id).unwrap_or(i32::MAX))
}

fn add_timer<'s>(cx: &mut Cx<'s>, args: Args<'s>, repeat: bool) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let f = args.get(0);
    if !f.is_callable() {
        return Err(not_a_function(cx, f));
    }
    let delay = delay_ms(cx, args.get(1))?;
    let e = entry(cx, f, &args, 2)?;
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    keep::store(cx, k, id, e)?;
    rt.lp.add_timer(id, delay, repeat);
    Ok(int32(id))
}

/// `setTimeout(callback, delay, ...args)`.
fn set_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    add_timer(cx, args, false)
}

/// `setInterval(callback, delay, ...args)`.
fn set_interval<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    add_timer(cx, args, true)
}

/// `clearTimeout(id)` and `clearInterval(id)` (node: the same function). Any other value is
/// no timer: nothing happens.
fn clear_timer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = id_of(args.get(0)) {
        let rt = shared(cx)?;
        // The timer of the HTTP servers is not a JS timer.
        if rt.serve.is_sweep(id) {
            return Ok(Local::undefined());
        }
        // The loop drops the id first; then the keep table entry goes.
        if rt.lp.clear_timer(id) {
            let k = keep::of_callee(cx, &args)?;
            keep::release(cx, k, id)?;
        }
    }
    Ok(Local::undefined())
}

/// `setImmediate(callback, ...args)`.
fn set_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let f = args.get(0);
    if !f.is_callable() {
        return Err(not_a_function(cx, f));
    }
    let e = entry(cx, f, &args, 1)?;
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    keep::store(cx, k, id, e)?;
    rt.lp.add_immediate(id);
    Ok(int32(id))
}

/// `clearImmediate(id)`.
fn clear_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = id_of(args.get(0)) {
        let rt = shared(cx)?;
        if rt.lp.clear_immediate(id) {
            let k = keep::of_callee(cx, &args)?;
            keep::release(cx, k, id)?;
        }
    }
    Ok(Local::undefined())
}

/// `queueMicrotask(callback)`: a job of the VM queue (`Cx::enqueue_job`). A job that throws
/// ends the run (the turn's uncaught rule), as node with no `uncaughtException` listener.
fn queue_microtask<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = args.get(0);
    if !f.is_callable() {
        return Err(not_a_function(cx, f));
    }
    cx.enqueue_job(f, Local::undefined())?;
    Ok(Local::undefined())
}

/// `print(...args)`: ToString of each argument, joined by a space, then a newline (the ep9 CLI
/// form; a symbol prints as `Symbol(desc)`).
pub(crate) fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut line = String::new();
    for (i, v) in args.iter().enumerate() {
        if i > 0 {
            line.push(' ');
        }
        let text = match v.as_symbol() {
            Some(s) => {
                let d = cx.descriptive_string(s)?;
                cx.to_rust_string(d)?
            }
            None => cx.to_rust_string(v)?,
        };
        line.push_str(&text);
    }
    line.push('\n');
    match state::current() {
        Some(rt) => rt.out.print(line.as_bytes()),
        None => {
            let _ = std::io::stdout().lock().write_all(line.as_bytes());
        }
    }
    Ok(Local::undefined())
}

/// `gc()`: a full collection now.
pub(crate) fn gc<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.collect_garbage();
    Ok(Local::undefined())
}
