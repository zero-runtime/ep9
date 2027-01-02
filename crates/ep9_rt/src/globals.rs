//! The stage 1 globals (lane L5 design section 8): the timer functions (`node/timers.rs`) and
//! `queueMicrotask` as built-in closures, and the test functions `print` and `gc` of the ep9 CLI.
//! They are the loop's test surface. Stage 3 adds the lazy globals `process` and `console` and the
//! `node:timers` object (`node/mod.rs`). Map M4 W7 adds the web globals of `web/`
//! (`TextEncoder`, `TextDecoder`, `URLSearchParams`, `URL`, `URLPattern`: data properties, made
//! here).

use std::io::Write as _;

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

use crate::node::timers;
use crate::state;

/// The 6 timer functions in node's order: globals, exports of `node:timers`, and what
/// `node:timers/promises` calls. Their closure data is the record of the timers (`keep::timers`).
pub(crate) const TIMERS: [(&str, u32, HostFn); 6] = [
    ("setTimeout", 2, timers::set_timeout),
    ("clearTimeout", 1, timers::clear_timeout),
    ("setImmediate", 1, timers::set_immediate),
    ("clearImmediate", 1, timers::clear_immediate),
    ("setInterval", 2, timers::set_interval),
    ("clearInterval", 1, timers::clear_timeout),
];

/// Defines the timer globals and `queueMicrotask` (writable, enumerable, configurable, as node
/// defines them), then the stage 3 globals of `node/mod.rs` (the 6 timer functions are also the
/// `node:timers` exports).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    crate::node::name_global(cx)?;
    let exports = cx.new_object();
    let record = timers::install(cx, k)?;
    let microtask: [(&str, u32, HostFn); 1] = [("queueMicrotask", 1, queue_microtask)];
    for (name, length, f) in TIMERS.into_iter().chain(microtask) {
        let func = cx.new_builtin_closure(f, name, length, record);
        let g = cx.global();
        cx.define_property_or_throw(
            g,
            name,
            PropertyDescriptor::data(func.into(), true, true, true),
        )?;
        if name != "queueMicrotask" {
            cx.create_data_property_or_throw(exports, name, func)?;
        }
    }
    // The web globals of map M4 W7 that are data properties from the start (`web/`).
    crate::web::install(cx, k)?;
    crate::node::install(cx, k, exports)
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
        return Err(timers::not_a_function(cx, f));
    }
    crate::node::async_hooks::queue_microtask(cx, f)?;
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
        Some(rt) => crate::node::stdio::print_behind(&rt, 1, line.as_bytes()),
        None => {
            let _ = std::io::stdout().lock().write_all(line.as_bytes());
        }
    }
    Ok(Local::undefined())
}

/// Overwrites the stack below the caller. The GC takes each word of the stack for a possible object, and the
/// frames of its own functions have places that nobody wrote: there stand the words of older calls, so an
/// object that a program just let go would stay. `gc()` is the call of a program that asks for it.
#[inline(never)]
fn clear_dead_stack() {
    std::hint::black_box(&mut [0_u64; 4096]);
}

/// `gc()`: a full collection now.
pub(crate) fn gc<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.check_native_stack().is_ok() {
        clear_dead_stack();
    }
    cx.clear_dead_stack();
    let rt = crate::state::current();
    if let Some(rt) = &rt {
        rt.gc_log.pull(false);
    }
    cx.collect_garbage();
    if let Some(rt) = &rt {
        rt.gc_log.pull(true);
        crate::node::perf_hooks::sweep_probes(cx, rt);
        rt.perf.mark_gc_probe_recheck();
    }
    crate::node::addon::after_gc(cx);
    Ok(Local::undefined())
}
