//! `assert.CallTracker` (node's `lib/internal/assert/calltracker.js`), deprecated in node: functions that note their
//! calls, and a check of how often each one ran.
//!
//! ```text
//!  tracker.calls(f, n) ─► a proxy of f: each call goes into a list ─► report(), verify(): the lists of a wrong length
//! ```

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass};

use super::{Data, Item, set_record};
use crate::node::errors::{self, Code, validate};
use crate::node::{get, process};

const CLASS: &str = "CallTracker";
const MESSAGE: &str = "assert.CallTracker is deprecated.";

/// The items of a tracker: the list of its functions, and the WeakMap from a function to its record ([`T`]).
const CHECKS: u64 = 0;
const TRACKED: u64 = 1;

/// The items of a tracked function.
#[derive(Clone, Copy)]
#[repr(u64)]
enum T {
    Calls,
    Expected,
    Name,
    Stack,
}

fn table(t: &mut HostTable) {
    t.file("node:internal/assert/calltracker");
    t.class(CLASS, 0, construct);
    t.method("reset", 1, reset);
    t.method("getCalls", 1, get_calls);
    t.method("calls", 1, calls);
    t.method("report", 0, report);
    t.method("verify", 0, verify);
}

fn deprecated_table(t: &mut HostTable) {
    t.file("node:internal/util");
    t.function_class("deprecated", 0, deprecated);
}

/// `deprecate(CallTracker, 'assert.CallTracker is deprecated.', 'DEP0173')`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<()> {
    let id = cx.new_private_name("#tracker");
    data.set(cx, Item::CallTrackerId, id.value());
    let class = cx.new_host_class(table, data.0, None)?;
    data.set(cx, Item::CallTrackerClass, class);
    let shown = cx.new_host_class(deprecated_table, data.0, None)?;
    cx.set_prototype_of(shown, class)?;
    let proto = cx.get(class, "prototype")?;
    cx.put(shown, "prototype", proto)?;
    data.set(cx, Item::CallTracker, shown);
    Ok(())
}

fn data_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    match Data::of(cx, args) {
        Some(data) => Ok(data),
        None => Err(cx.throw_type_error("ep9_rt: missing assert state")),
    }
}

/// The function that a program has: it warns once.
fn deprecated<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    if data.get(cx, Item::CallTrackerWarned).is_undefined() {
        data.set(cx, Item::CallTrackerWarned, Local::boolean(true));
        let k = data.keep(cx)?;
        let process = get(cx, k, "node:process")?;
        let warn = cx.get_v(process, "emitWarning")?;
        let mut given = [Local::undefined(); 4];
        for (to, text) in given
            .iter_mut()
            .zip([MESSAGE, "DeprecationWarning", "DEP0173"])
        {
            *to = cx.new_string(text)?.into();
        }
        given[3] = args.callee().into();
        cx.call(warn, process, &given)?;
    }
    if new_target.is_undefined() {
        let text = "Class constructor CallTracker cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    }
    let class = data.get(cx, Item::CallTrackerClass);
    Ok(cx.construct(class, &[], new_target)?.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let Some(class) = new_target.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: CallTracker has no class"));
    };
    let o = cx.ordinary_create_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    let checks = cx.new_record(&[]);
    let tracked = cx.new_collection(Local::null(), ObjectClass::WeakMap);
    let own = cx.new_record(&[checks.into(), tracked.into()]);
    if let Some(id) = cx.as_key(data.get(cx, Item::CallTrackerId)) {
        cx.private_define(o, id, own);
    }
    Ok(o.into())
}

/// The record of a tracker.
fn own<'s>(cx: &mut Cx<'s>, args: &Args<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let data = data_of(cx, args)?;
    let id = cx.as_key(data.get(cx, Item::CallTrackerId));
    match id
        .and_then(|id| cx.private_get(this, id))
        .and_then(|v| v.as_object())
    {
        Some(own) => Ok(own),
        None => Err(cx.throw_type_error("Receiver must be an instance of class CallTracker")),
    }
}

fn item<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: u64) -> Local<'s> {
    let item = record.as_object().and_then(|r| cx.dense_element(r, i));
    item.unwrap_or(Local::undefined())
}

fn length(cx: &Cx<'_>, list: Local<'_>) -> u64 {
    cx.array_length(list).unwrap_or(0)
}

/// `this.#getTrackedFunction(tracked)`.
fn tracked<'s>(
    cx: &mut Cx<'s>,
    own: Local<'s, JsObject>,
    function: Local<'s>,
) -> JsResult<Local<'s>> {
    let map = item(cx, own.into(), TRACKED);
    let found = match function.is_object() {
        true => cx.collection_get(map, ObjectClass::WeakMap, function)?,
        false => None,
    };
    match found {
        Some(check) => Ok(check),
        None => {
            let why = "is not a tracked function";
            Err(errors::invalid_arg_value(
                cx,
                &"tracked".into(),
                function,
                &why.into(),
            ))
        }
    }
}

fn empty_calls<'s>(cx: &mut Cx<'s>, check: Local<'s>) {
    let calls = cx.new_record(&[]);
    if let Some(check) = check.as_array() {
        set_record(cx, check, T::Calls as u64, calls.into());
    }
}

fn reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    if !args.get(0).is_undefined() {
        let check = tracked(cx, own, args.get(0))?;
        empty_calls(cx, check);
        return Ok(Local::undefined());
    }
    let checks = item(cx, own.into(), CHECKS);
    for i in 0..length(cx, checks) {
        let check = item(cx, checks, i);
        empty_calls(cx, check);
    }
    Ok(Local::undefined())
}

/// A frozen copy of a list.
fn frozen<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Local<'s>> {
    let all = cx.new_array();
    for i in 0..length(cx, list) {
        let v = item(cx, list, i);
        cx.create_data_property_index_or_throw(all, i, v)?;
    }
    process::freeze_one(cx, all.into())?;
    Ok(all.into())
}

fn get_calls<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    let check = tracked(cx, own, args.get(0))?;
    let calls = item(cx, check, T::Calls as u64);
    frozen(cx, calls)
}

fn calls<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = data.keep(cx)?;
    let process = get(cx, k, "node:process")?;
    let exiting = cx.get_v(process, "_exiting")?;
    if cx.to_boolean(exiting) {
        return Err(errors::throw_with(cx, Code::UnavailableDuringExit, &[]));
    }
    let (mut function, mut expected) = (args.get(0), args.get(1));
    if function.is_number() {
        expected = function;
    }
    if function.is_number() || function.is_undefined() {
        function = cx.intrinsic(IntrinsicId::FunctionPrototype).into();
    }
    let expected = match expected.is_undefined() {
        true => 1.0,
        false => {
            let limits = (1.0, validate::UINT32.1);
            validate::integer(cx, expected, "expected".into(), limits)?
        }
    };
    let error = cx.intrinsic(IntrinsicId::Error);
    let stack = cx.construct(error, &[], error)?;
    let mut name = cx.get_v(function, "name")?;
    if !cx.to_boolean(name) {
        name = cx.new_string("calls")?.into();
    }
    let calls = cx.new_record(&[]);
    let check = cx.new_record(&[calls.into(), Local::number(expected), name, stack.into()]);
    let handler = cx.new_object_with_proto(Local::null());
    let apply = cx.new_builtin_closure(apply, "apply", 3, check);
    cx.create_data_property_or_throw(handler, "apply", apply)?;
    let proxy = cx.proxy_create(function, handler)?;
    let own = own(cx, &args, this)?;
    let checks = item(cx, own.into(), CHECKS);
    if let Some(checks) = checks.as_array() {
        let n = length(cx, checks.into());
        cx.create_data_property_index_or_throw(checks, n, check)?;
    }
    let map = item(cx, own.into(), TRACKED);
    cx.collection_set(map, ObjectClass::WeakMap, proxy, check)?;
    Ok(proxy.into())
}

/// The trap of a tracked function; the closure data is its record.
fn apply<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let check = cx.closure_data(args.callee());
    let (function, this, given) = (args.get(0), args.get(1), args.get(2));
    let call = cx.new_object();
    cx.create_data_property_or_throw(call, "thisArg", this)?;
    let copy = frozen(cx, given)?;
    cx.create_data_property_or_throw(call, "arguments", copy)?;
    process::freeze_one(cx, call)?;
    if let Some(calls) = item(cx, check, T::Calls as u64).as_array() {
        let n = length(cx, calls.into());
        cx.create_data_property_index_or_throw(calls, n, call)?;
    }
    let mut all = cx.args_builder();
    for i in 0..length(cx, given) {
        let v = item(cx, given, i);
        all.push(cx, v)?;
    }
    cx.call_built(function, this, all)
}

fn report<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, &args, this)?;
    let checks = item(cx, own.into(), CHECKS);
    let errors = cx.new_array();
    let mut n = 0;
    for i in 0..length(cx, checks) {
        let check = item(cx, checks, i);
        let calls = item(cx, check, T::Calls as u64);
        let actual = length(cx, calls);
        let expected = item(cx, check, T::Expected as u64);
        if expected.as_number() == Some(actual as f64) {
            continue;
        }
        let name = item(cx, check, T::Name as u64);
        let (shown, times) = (cx.to_rust_string(name)?, cx.to_rust_string(expected)?);
        let message = format!(
            "Expected the {shown} function to be executed {times} time(s) but was executed {actual} time(s)."
        );
        let error = cx.new_object();
        let message = cx.new_string(&message)?;
        let stack = item(cx, check, T::Stack as u64);
        for (name, v) in [
            ("message", message.into()),
            ("actual", Local::number(actual as f64)),
            ("expected", expected),
            ("operator", name),
            ("stack", stack),
        ] {
            cx.create_data_property_or_throw(error, name, v)?;
        }
        cx.create_data_property_index_or_throw(errors, n, error)?;
        n += 1;
    }
    Ok(errors.into())
}

fn verify<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let report = cx.get_v(this, "report")?;
    let errors = cx.call(report, this, &[])?;
    let message = match length(cx, errors) {
        0 => return Ok(Local::undefined()),
        1 => {
            let first = item(cx, errors, 0);
            cx.get_v(first, "message")?
        }
        _ => cx
            .new_string("Functions were not called the expected number of times")?
            .into(),
    };
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "message", message)?;
    cx.create_data_property_or_throw(options, "details", errors)?;
    let class = data.get(cx, Item::AssertionError);
    let e = cx.construct(class, &[options.into()], class)?;
    Err(cx.throw(e))
}
