//! `process.execve(execPath, args, env)`: another program takes the place of this one (lib/internal/process/per_thread.js
//! and src/node_process_methods.cc of Node.js v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js"). The new program gets the
//! mark of a child (`cli::CHILD_ENV`): if it is ep9 again, it reads the command line of node.

#[cfg(unix)]
use ep9_vm::IntrinsicId;
use ep9_vm::{Args, Cx, JsResult, Local, Throw};

use super::super::errors::{self, Code, validate};
use super::super::{diagnostics_channel, shared};
use super::{data_of, proc_of};
use crate::cli::CHILD_ENV;

const FEATURE: &str = "process.execve";

/// A text of a program with no byte 0.
fn clean<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<String>> {
    let Some(s) = v.as_string() else {
        return Ok(None);
    };
    Ok(Some(cx.to_rust_string(s)?).filter(|s| !s.contains('\0')))
}

fn bad_value<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>, reason: &str) -> Throw {
    errors::invalid_arg_value(cx, &name.into(), v, &reason.into())
}

#[inline(never)]
pub(super) fn steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let process = proc_of(cx, data)?;
    let text = "process.execve is an experimental feature and might change at any time";
    let (text, kind) = (cx.new_string(text)?, cx.new_string("ExperimentalWarning")?);
    let warn = cx.get_v(process, "emitWarning")?;
    cx.call(warn, process, &[text.into(), kind.into()])?;
    if shared(cx)?.workers.is_worker() {
        let name = "Calling process.execve";
        return Err(errors::throw_with(
            cx,
            Code::WorkerUnsupportedOperation,
            &[name],
        ));
    }
    if cfg!(windows) {
        let code = Code::FeatureUnavailableOnPlatform;
        return Err(errors::throw_with(cx, code, &[FEATURE]));
    }
    validate::string(cx, args.get(0), "execPath".into())?;
    let file = cx.to_rust_string(args.get(0))?;
    let given = match args.get(1).is_undefined() {
        true => cx.new_array().into(),
        false => args.get(1),
    };
    validate::array(cx, given, "args".into())?;
    let mut list = Vec::new();
    let all = cx.to_object(given)?;
    for i in 0..cx.array_length(all).unwrap_or(0) {
        let one = cx.get_index(all, i)?;
        let Some(text) = clean(cx, one)? else {
            let name = format!("args[{i}]");
            let reason = "must be a string without null bytes";
            return Err(bad_value(cx, &name, one, reason));
        };
        list.push(text);
    }
    let env = match args.get(2).is_undefined() {
        true => cx.get_v(process, "env")?,
        false => args.get(2),
    };
    validate::object(cx, env, "env".into(), 0)?;
    let object = cx.to_object(env)?;
    let mut pairs = vec![format!("{CHILD_ENV}=1")];
    let keys = cx.own_property_keys(object)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.get_index(keys, i)?;
        if !key.is_string() {
            continue;
        }
        let name = cx.to_property_key(key)?;
        let found = cx.get_own_property(object, name)?;
        if found.and_then(|p| p.enumerable) != Some(true) {
            continue;
        }
        let value = cx.get(object, name)?;
        let (Some(name), Some(value)) = (clean(cx, key)?, clean(cx, value)?) else {
            let reason = "must be an object with string keys and values without null bytes";
            return Err(bad_value(cx, "env", env, reason));
        };
        pairs.push(format!("{name}={value}"));
    }
    diagnostics_channel::tell(cx, FEATURE, |cx| {
        let o = cx.new_object();
        let env = cx.new_array();
        for (i, pair) in (0..).zip(pairs.iter().skip(1)) {
            let pair = cx.new_string(pair)?;
            cx.create_data_property_index_or_throw(env, i, pair)?;
        }
        cx.create_data_property_or_throw(o, "execPath", args.get(0))?;
        cx.create_data_property_or_throw(o, "args", given)?;
        cx.create_data_property_or_throw(o, "env", env)?;
        Ok(o.into())
    })?;
    run(cx, &file, &list, &pairs)
}

#[cfg(windows)]
fn run<'s>(cx: &mut Cx<'s>, _file: &str, _args: &[String], _env: &[String]) -> JsResult<Local<'s>> {
    let code = Code::FeatureUnavailableOnPlatform;
    Err(errors::throw_with(cx, code, &[FEATURE]))
}

#[cfg(unix)]
fn run<'s>(cx: &mut Cx<'s>, file: &str, args: &[String], env: &[String]) -> JsResult<Local<'s>> {
    use std::fmt::Write as _;
    shared(cx)?.out.flush();
    let e = ep9_platform::child::replace(file, args, env);
    // (node ends here too: what the program closed for the new one is gone)
    let code = super::super::uv::of(&e).0;
    let mut text = format!("process.execve failed with error code {code}\n");
    let class = cx.intrinsic(IntrinsicId::Error);
    let made = cx.construct(class, &[], class)?;
    let stack = cx.get(made, "stack")?;
    let stack = cx.to_rust_string(stack)?;
    text.push_str("\n----- JavaScript stack trace -----\n\n");
    for (i, line) in (1..).zip(stack.lines().skip(1)) {
        let _ = writeln!(text, "{i}: {}", line.trim_start().trim_start_matches("at "));
    }
    shared(cx)?.out.print_err(text.as_bytes());
    std::process::abort()
}
