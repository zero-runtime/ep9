//! More of `node:util`: `_errnoException`, `_exceptionWithHostPort`, `convertProcessSignalToExitCode`, `diff`,
//! `aborted`, `transferableAbortController`, `transferableAbortSignal` and `setTraceSigInt`, as node's lib/util.js,
//! lib/internal/util/diff.js and lib/internal/abort_controller.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").

use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::super::assert::diff::{self, Op};
use super::super::errors::{self, Code, Text, validate};
use super::super::event_target::js;
use super::super::{abort, get, shared, signals};
use super::parse_args::push;
use crate::keep;

/// `_errnoException(err, syscall, original)`, and with `HOST` `_exceptionWithHostPort(err, syscall, address, port,
/// additional)`: the error, which is not thrown. Its stack starts at the caller.
pub(super) fn errno_exception<'s, const HOST: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (errno, syscall) = (args.get(0), args.get(1));
    let code = super::system::error_part(cx, errno, 0)?;
    let mut text = Text::new();
    text.push_value(cx, syscall)?;
    text.push(" ");
    text.push_value(cx, code)?;
    let (address, port, local) = (args.get(2), args.get(3), args.get(4));
    let has_port = HOST && cx.to_boolean(port);
    if has_port || cx.to_boolean(address) {
        text.push(" ");
        text.push_value(cx, address)?;
    }
    if has_port {
        text.push(":");
        text.push_value(cx, port)?;
    }
    if HOST && cx.to_boolean(local) {
        text.push(" - Local (");
        text.push_value(cx, local)?;
        text.push(")");
    }
    let message = text.finish(cx)?;
    let proto = errors::errno_prototype(cx)?;
    let e = cx.new_error_object(proto, Some(message));
    for (name, v) in [("errno", errno), ("code", code), ("syscall", syscall)] {
        cx.put(e, name, v)?;
    }
    if HOST {
        cx.put(e, "address", address)?;
        if has_port {
            cx.put(e, "port", port)?;
        }
    }
    Ok(e.into())
}

/// `convertProcessSignalToExitCode(signal)`: 128 and the number of the signal.
pub(super) fn exit_code<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = args.get(0);
    if name.is_string() {
        let name = cx.to_rust_string(name)?;
        if let Some(number) = signals::lookup(&name) {
            return Ok(Local::int32(128 + number));
        }
    }
    let all = cx.new_array();
    for name in signals::names() {
        let name = cx.new_string(name)?;
        push(cx, all, name)?;
    }
    validate::one_of(cx, name, "signalCode".into(), all)?;
    Ok(Local::undefined())
}

// ---- diff --------------------------------------------------------------------------------------------------

/// What `diff` compares: the units of a string, or the strings of an Array. The text of item `i` is
/// `text[ends[i - 1]..ends[i]]`; a string has no `ends`.
struct Side<'s> {
    text: Vec<u16>,
    ends: Vec<usize>,
    /// The strings of an Array: a record of ours.
    items: Option<Local<'s, JsArray>>,
}

impl<'s> Side<'s> {
    fn of(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Side<'s>> {
        let mut side = Side {
            text: Vec::new(),
            ends: Vec::new(),
            items: None,
        };
        if !cx.is_array_or_throw(v)? {
            validate::string(cx, v, name.into())?;
            side.add(cx, v)?;
            return Ok(side);
        }
        let list = cx.to_object(v)?;
        let n = cx.get(list, "length")?;
        let n = cx.to_length(n)?;
        let items = cx.new_array();
        side.items = Some(items);
        for i in 0..n {
            cx.poll_interrupt()?;
            let v = cx.get_index(list, i)?;
            if !v.is_string() {
                validate::string(cx, v, format!("{name}[{i}]").as_str().into())?;
            }
            side.add(cx, v)?;
            side.ends.push(side.text.len());
            cx.put_element(items, i, v, n)?;
        }
        Ok(side)
    }

    /// Puts the units of the string `v` behind the text.
    fn add(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
        let s = cx.to_string(v)?;
        let to = cx.string_len(s);
        let s = cx.flatten(s)?;
        cx.push_code_units(s, 0, to, &mut self.text);
        Ok(())
    }

    fn len(&self) -> usize {
        match self.items {
            Some(_) => self.ends.len(),
            None => self.text.len(),
        }
    }

    fn at(&self, i: usize) -> &[u16] {
        if self.items.is_none() {
            return self.text.get(i..=i).unwrap_or_default();
        }
        let from = i
            .checked_sub(1)
            .and_then(|i| self.ends.get(i))
            .copied()
            .unwrap_or(0);
        let to = self.ends.get(i).copied().unwrap_or(from);
        self.text.get(from..to).unwrap_or_default()
    }

    /// Item `i` as a string.
    fn string(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        match self
            .items
            .and_then(|items| cx.dense_element(items, i as u64))
        {
            Some(s) => Ok(s),
            None => Ok(cx.new_string_utf16(self.at(i))?.into()),
        }
    }
}

/// `diff(actual, expected)`: `[-1 | 0 | 1, text]` for each step.
pub(super) fn diff<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (actual, expected) = (args.get(0), args.get(1));
    let out: Local<'s, JsArray> = cx.new_array();
    if cx.is_strictly_equal(actual, expected) {
        return Ok(out.into());
    }
    let a = Side::of(cx, actual, "actual")?;
    let b = Side::of(cx, expected, "expected")?;
    let steps = diff::myers_diff(cx, a.len(), b.len(), &|i, j| a.at(i) == b.at(j))?;
    let room = steps.len() as u64;
    for (k, &(op, i, j)) in (0u64..).zip(steps.iter().rev()) {
        cx.poll_interrupt()?;
        let (number, text) = match op {
            Op::Delete => (-1, b.string(cx, j as usize)?),
            Op::Nop => (0, a.string(cx, i as usize)?),
            Op::Insert => (1, a.string(cx, i as usize)?),
        };
        let step = cx.create_array_from_list(&[Local::int32(number), text])?;
        cx.put_element(out, k, step.into(), room)?;
    }
    Ok(out.into())
}

// ---- signals of an AbortController ---------------------------------------------------------------------------

/// `aborted(signal, resource)`: a promise for the abort, as long as `resource` lives.
pub(super) fn aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let r = abort::when_aborted(cx, k, args.get(0), args.get(1));
    match r {
        Ok(p) => {
            // (the promise of an async function that returns `p`: it settles some steps later)
            let proto = cx.intrinsic(ep9_vm::IntrinsicId::PromisePrototype);
            let outer = cx.new_promise(proto);
            cx.resolve_pending(outer, p)?;
            Ok(outer.into())
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let class = cx.intrinsic(ep9_vm::IntrinsicId::Promise);
            cx.promise_reject(class, e)
        }
    }
}

/// `transferableAbortController()`
pub(super) fn transferable_controller<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let classes = get(cx, k, abort::RECORD)?;
    let class = js::get(cx, classes, "AbortController")?;
    let controller: Local<'s> = js::construct(cx, class, &[])?.into();
    let signal = js::get(cx, controller, "signal")?;
    abort::make_transferable(cx, k, signal)?;
    Ok(controller)
}

/// `transferableAbortSignal(signal)`
pub(super) fn transferable_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    abort::make_transferable(cx, k, args.get(0))?;
    Ok(args.get(0))
}

/// `setTraceSigInt(on)`: with `on`, a SIGINT writes the stack of the code that runs, and ends the process.
pub(super) fn set_trace_sigint<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    if rt.workers.is_worker() {
        let what = "Calling util.setTraceSigInt";
        return Err(errors::throw_with(
            cx,
            Code::WorkerUnsupportedOperation,
            &[what],
        ));
    }
    let on = cx.to_boolean(args.get(0));
    signals::trace_sigint(cx, on)?;
    Ok(Local::undefined())
}
