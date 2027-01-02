//! `v8.promiseHooks`: a port of node's lib/internal/promise_hooks.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//! The engine has one promise hook for a runtime; `async_hooks/hooks.rs` shares it out.

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, PromiseEvent};

use super::super::async_hooks::hooks;
use super::super::errors;
use super::super::event_target::js;
use super::super::util::types;
use super::super::{shared, worker};
use crate::keep;

const FILE: &str = "node:internal/promise_hooks";

/// The lists: a record of 4 JS arrays, in the order of [`NAMES`].
const NAMES: [&str; 4] = ["init", "before", "after", "settled"];

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.method("createHook", 0, create_hook)
        .enumerable()
        .constructs();
    t.method("onInit", 1, on::<0>).named("").enumerable();
    t.method("onBefore", 1, on::<1>).named("").enumerable();
    t.method("onAfter", 1, on::<2>).named("").enumerable();
    t.method("onSettled", 1, on::<3>).named("").enumerable();
}

pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let lists = [(); 4].map(|()| Local::from(cx.new_array()));
    let lists = cx.new_record(&lists);
    let o = cx.new_object();
    cx.define_host_members(o, table, lists)?;
    Ok(o)
}

/// Item `at` of a record.
fn of<'s>(cx: &mut Cx<'s>, record: Local<'s>, at: u64) -> JsResult<Local<'s>> {
    let record = cx.to_object(record)?;
    cx.get_index(record, at)
}

/// `validatePlainFunction`, then the hook is in the list `at`. Gives the function that takes it out.
fn add<'s>(cx: &mut Cx<'s>, lists: Local<'s>, at: usize, hook: Local<'s>) -> JsResult<Local<'s>> {
    let name = NAMES.get(at).copied().unwrap_or_default();
    let is_plain = match hook.as_function() {
        Some(f) => !types::is_async(cx, f.into())?,
        None => hook.is_callable(),
    };
    if !is_plain {
        let name = format!("{name}Hook");
        let want = &["Function".into()];
        return Err(errors::invalid_arg_type(
            cx,
            &name.as_str().into(),
            want,
            hook,
        ));
    }
    let list = of(cx, lists, at as u64)?;
    let list = cx.to_object(list)?;
    let n = cx.array_length(list).unwrap_or(0);
    cx.create_data_property_index_or_throw(list, n, hook)?;
    update(cx, lists)?;
    let record = cx.new_record(&[lists, list.into(), hook]);
    Ok(cx.new_builtin_closure(stop, "bound stop", 0, record).into())
}

/// The engine tells of promises while a list has a hook.
fn update<'s>(cx: &mut Cx<'s>, lists: Local<'s>) -> JsResult<()> {
    let mut any = false;
    for at in 0..NAMES.len() as u64 {
        let list = of(cx, lists, at)?;
        let list = cx.to_object(list)?;
        any |= cx.array_length(list).unwrap_or(0) > 0;
    }
    hooks::tell_program(cx, any.then_some(lists))
}

fn stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [lists, list, hook] = [0, 1, 2].map(|i| of(cx, record, i));
    let (lists, list, hook) = (lists?, list?, hook?);
    let list = cx.to_object(list)?;
    let n = cx.array_length(list).unwrap_or(0);
    for i in 0..n {
        let v = cx.get_index(list, i)?;
        if js::same(cx, v, hook) {
            for j in i + 1..n {
                let v = cx.get_index(list, j)?;
                cx.set_index(list, j - 1, v, true)?;
            }
            cx.set(list, "length", Local::number((n - 1) as f64), true)?;
            update(cx, lists)?;
            break;
        }
    }
    Ok(Local::undefined())
}

fn on<'s, const AT: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lists = cx.closure_data(args.callee());
    add(cx, lists, AT, args.get(0))
}

fn create_hook<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lists = cx.closure_data(args.callee());
    let stops = cx.new_array();
    let mut n = 0;
    if !args.get(0).is_undefined() {
        let hooks = NAMES.map(|name| js::get(cx, args.get(0), name));
        for (at, hook) in hooks.into_iter().enumerate() {
            let hook = hook?;
            if cx.to_boolean(hook) {
                let stop = add(cx, lists, at, hook)?;
                cx.create_data_property_index_or_throw(stops, n, stop)?;
                n += 1;
            }
        }
    }
    let f = cx.new_builtin_closure(stop_all, "", 0, stops);
    Ok(js::made(this, nt, f.into()))
}

fn stop_all<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let stops = cx.closure_data(args.callee());
    let stops = cx.to_object(stops)?;
    for i in 0..cx.array_length(stops).unwrap_or(0) {
        let f = cx.get_index(stops, i)?;
        js::call(cx, f, Local::undefined(), &[])?;
    }
    Ok(Local::undefined())
}

/// An event of the promise `p`: each hook of its list runs; their errors are uncaught errors, after the last one.
pub(in crate::node) fn run<'s>(
    cx: &mut Cx<'s>,
    lists: Local<'s>,
    event: PromiseEvent,
    p: Local<'s, JsObject>,
    parent: Local<'s>,
) -> JsResult<()> {
    let at = match event {
        PromiseEvent::Init => 0,
        PromiseEvent::Before => 1,
        PromiseEvent::After => 2,
        PromiseEvent::Resolve => 3,
    };
    let list = of(cx, lists, at)?;
    let list = cx.to_object(list)?;
    let n = cx.array_length(list).unwrap_or(0);
    let args = [p.into(), parent];
    let args = if at == 0 { &args[..] } else { &args[..1] };
    if n < 2 {
        let hook = cx.get_index(list, 0)?;
        if n == 1
            && let Err(t) = js::call(cx, hook, Local::undefined(), args)
        {
            let e = cx.catch_exception(t)?;
            uncaught(cx, e)?;
        }
        return Ok(());
    }
    // (a hook can take itself or others out: those of this event still run)
    let all = cx.new_record(&[]);
    for i in 0..n {
        let hook = cx.get_index(list, i)?;
        cx.create_data_property_index_or_throw(all, i, hook)?;
    }
    let (thrown, mut errors) = (cx.new_record(&[]), 0);
    for i in 0..n {
        let hook = cx.get_index(all, i)?;
        if let Err(t) = js::call(cx, hook, Local::undefined(), args) {
            let e = cx.catch_exception(t)?;
            cx.create_data_property_index_or_throw(thrown, errors, e)?;
            errors += 1;
        }
    }
    for i in 0..errors {
        let e = cx.get_index(thrown, i)?;
        uncaught(cx, e)?;
    }
    Ok(())
}

/// `triggerUncaughtException(e)`: a tick throws it.
fn uncaught<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<()> {
    let (rt, k) = (shared(cx)?, keep::of_global(cx)?);
    let throw = cx.new_builtin_closure(worker::host_throw, "", 0, e);
    let entry = cx.new_array();
    cx.create_data_property_index_or_throw(entry, 0, throw)?;
    keep::push_tick(cx, k, entry, &rt.ticks_maybe)
}
