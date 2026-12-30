//! Worker-thread adjustments to `process` (node: `lib/internal/bootstrap/switches/is_not_main_thread.js`
//! and `lib/internal/process/worker_thread_only.js`, v24.22.1). Replaces `lib/worker_process.js`.

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, PropAttrs};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, Code};

const FILE: &str = "node:internal/process/worker_thread_only";

old_kind! {
    unavailable_fn => unavailable_steps;
    worker_umask_fn => worker_umask_steps;
}

fn unavailable_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("f", 0, unavailable_fn)
        .named("unavailableInWorker")
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn umask_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("umask", 1, worker_umask_fn)
        .named("wrappedUmask")
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn make_unavailable<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    let mut text = String::with_capacity(name.len() + 10);
    text.push_str("process.");
    text.push_str(name);
    text.push_str("()");
    let what = cx.new_string(&text)?;
    let holder = cx.new_object();
    cx.define_host_members(holder, unavailable_table, what)?;
    let func = cx.get(holder, "f")?;
    if let Some(o) = func.as_object() {
        cx.create_data_property_or_throw(o, "disabled", Local::boolean(true))?;
    }
    Ok(func)
}

#[inline(never)]
fn unavailable_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let what = cx.to_rust_string(cx.closure_data(args.callee()))?;
    Err(errors::throw_with(
        cx,
        Code::WorkerUnsupportedOperation,
        &[&what],
    ))
}

#[inline(never)]
fn worker_umask_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !args.get(0).is_undefined() {
        return Err(errors::throw_with(
            cx,
            Code::WorkerUnsupportedOperation,
            &["Setting process.umask()"],
        ));
    }
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let proc = cx.dense_element(data, 0).unwrap_or(Local::undefined());
    let read = cx.dense_element(data, 1).unwrap_or(Local::undefined());
    cx.call(read, proc, &[])
}

/// Applies worker-thread overrides to the newly built `process` object.
pub(crate) fn apply<'s>(
    cx: &mut Cx<'s>,
    process: Local<'s, JsObject>,
    exec_argv: &[String],
) -> JsResult<()> {
    let list = cx.new_array();
    for (i, arg) in (0u64..).zip(exec_argv) {
        let s = cx.new_string(arg)?;
        cx.create_data_property_index_or_throw(list, i, s)?;
    }
    cx.put(process, "execArgv", list)?;

    for name in ["abort", "chdir"] {
        let f = make_unavailable(cx, name)?;
        cx.put(process, name, f)?;
    }
    #[cfg(not(windows))]
    for name in [
        "initgroups",
        "setegid",
        "seteuid",
        "setgid",
        "setgroups",
        "setuid",
    ] {
        let f = make_unavailable(cx, name)?;
        cx.put(process, name, f)?;
    }

    let read = cx.get(process, "umask")?;
    if read.is_callable() {
        let data = cx.new_record(&[process.into(), read]);
        let holder = cx.new_object();
        cx.define_host_members(holder, umask_table, data)?;
        let wrapped = cx.get(holder, "umask")?;
        cx.put(process, "umask", wrapped)?;
    }
    Ok(())
}
