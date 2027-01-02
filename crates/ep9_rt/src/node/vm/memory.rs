//! `vm.measureMemory`.
//!
//! The heap has one set of pages for all contexts, and no walk tells to which one a cell belongs. So `total` has the
//! bytes of the live cells, `current` the same as its upper end, and each other context that is alive has a range
//! from 0 to there, with the estimate 0.

use std::cell::{Cell, RefCell};

use ep9_vm::{Args, Cx, IntrinsicId, JsObject, JsResult, Local, WeakId};

use super::validate;
use crate::node::crypto::calls::{add, read};
use crate::node::shared;

/// The contexts of a runtime that were alive at the last look, and whether the warning was made.
#[derive(Default)]
pub(crate) struct Contexts {
    alive: RefCell<Vec<WeakId>>,
    /// The length at which the dead ones go out.
    clean_at: Cell<usize>,
    warned: Cell<bool>,
}

/// Keeps a new context, by its global object.
pub(super) fn note<'s>(cx: &mut Cx<'s>, global: Local<'s, JsObject>) -> JsResult<()> {
    let rt = shared(cx)?;
    let weak = cx.new_weak(global, 0);
    let of = &rt.vm_contexts;
    let n = {
        let mut alive = of.alive.borrow_mut();
        alive.push(weak);
        alive.len()
    };
    if n >= of.clean_at.get().max(64) {
        let left = count(cx)?;
        rt.vm_contexts.clean_at.set(2 * left);
    }
    Ok(())
}

/// The number of contexts that are alive; the dead ones leave the list.
fn count(cx: &mut Cx<'_>) -> JsResult<usize> {
    let rt = shared(cx)?;
    let mut alive = rt.vm_contexts.alive.borrow_mut();
    alive.retain(|w| {
        let is_alive = cx.weak_value(*w).is_some();
        if !is_alive {
            cx.drop_weak(*w);
        }
        is_alive
    });
    Ok(alive.len())
}

/// `measureMemory(options)`
pub(super) fn measure_memory<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    if !rt.vm_contexts.warned.replace(true) {
        let text = "vm.measureMemory is an experimental feature and might change at any time";
        let text = cx.new_string(text)?;
        let kind = cx.new_string("ExperimentalWarning")?;
        let g = cx.global();
        let process = cx.get(g, "process")?;
        let emit = cx.get_v(process, "emitWarning")?;
        cx.call(emit, process, &[text.into(), kind.into()])?;
    }
    let options = args.get(0);
    let mut detailed = false;
    let mut eager = false;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        detailed = one_of(
            cx,
            options,
            ("mode", "options.mode"),
            ["summary", "detailed"],
        )?;
        eager = one_of(
            cx,
            options,
            ("execution", "options.execution"),
            ["default", "eager"],
        )?;
    }
    if eager {
        cx.collect_garbage();
    }
    let used = cx.heap_sizes().used as f64;
    let result = cx.new_object();
    let total = estimate(cx, used, [used, used])?;
    add(cx, result, "total", total)?;
    if detailed {
        let others = count(cx)?;
        let current = estimate(cx, used, [0.0, used])?;
        add(cx, result, "current", current)?;
        let list = cx.new_array();
        for i in 0..others {
            let one = estimate(cx, 0.0, [0.0, used])?;
            cx.create_data_property_index_or_throw(list, i as u64, one)?;
        }
        add(cx, result, "other", list.into())?;
    }
    let sizes = cx.new_object();
    add(cx, sizes, "code", Local::int32(0))?;
    add(cx, sizes, "metadata", Local::int32(0))?;
    add(cx, result, "WebAssembly", sizes.into())?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    cx.resolve_pending(promise, result)?;
    Ok(promise.into())
}

fn estimate<'s>(cx: &mut Cx<'s>, n: f64, [low, high]: [f64; 2]) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    add(cx, o, "jsMemoryEstimate", Local::number(n))?;
    let range = cx.create_array_from_list(&[Local::number(low), Local::number(high)])?;
    add(cx, o, "jsMemoryRange", range.into())?;
    Ok(o.into())
}

/// An option with two values: whether it is the second one.
fn one_of<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    (key, name): (&str, &'static str),
    values: [&str; 2],
) -> JsResult<bool> {
    let v = read(cx, options, key)?;
    if v.is_undefined() {
        return Ok(false);
    }
    let [a, b] = values;
    let (a, b) = (cx.key(a).value(), cx.key(b).value());
    let list = cx.create_array_from_list(&[a, b])?;
    validate::one_of(cx, v, name.into(), list)?;
    Ok(cx.is_strictly_equal(v, b))
}
