// Copyright (c) 2009 Thomas Robinson <280north.com>
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/assert.js (v24.22.1).

//! Synchronous assertion functions, `Assert` class, internal `Comparison` helper class, and
//! zero-frame `HostForm` short paths for the hot checks (`ok`, `strict`, `strictEqual`,
//! `notStrictEqual`, `equal`, `ifError`).

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor,
};

use super::compare::{self, Mode};
use super::error::{ErrOpts, assign_into, join_parts, new_assertion_error, string_of};
use super::source::get_err_message;
use super::{Data, Item};
use crate::node::buffer::check::old_kind;
use crate::node::errors::{self, Code, Text};
use crate::node::get;
use crate::node::inspect::{self, Options};

// ---- HostForm zero-frame short paths --------------------------------------------------------------

/// `assert(v)` / `assert.ok(v)` / `assert.strict(v)` with 1 truthy argument.
pub(super) struct ShortOk;

impl HostForm for ShortOk {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        cx.to_boolean(a).then_some(Local::undefined())
    }
}

/// `assert.strictEqual(a, b)` with 2 arguments when `Object.is(a, b)`.
pub(super) struct ShortStrictEqual;

impl HostForm for ShortStrictEqual {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        cx.same_value(a, b).then_some(Local::undefined())
    }
}

/// `assert.notStrictEqual(a, b)` with 2 arguments when `!Object.is(a, b)`.
pub(super) struct ShortNotStrictEqual;

impl HostForm for ShortNotStrictEqual {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        (!cx.same_value(a, b)).then_some(Local::undefined())
    }
}

/// `assert.equal(a, b)` with 2 arguments when `Object.is(a, b)` (never runs JS).
pub(super) struct ShortEqual;

impl HostForm for ShortEqual {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        b: Local<'s>,
    ) -> Option<Local<'s>> {
        cx.same_value(a, b).then_some(Local::undefined())
    }
}

/// `assert.ifError(v)` with 1 nullish argument.
pub(super) struct ShortIfError;

impl HostForm for ShortIfError {
    #[inline]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        a.is_undefined_or_null().then_some(Local::undefined())
    }
}

// ---- old_kind wrappers for constructible functions ------------------------------------------------

old_kind! {
    ok_fn => ok_call;
    strict_fn => strict_call;
    proto_ok_fn => proto_ok_call;
    fail_fn => fail_call;
    equal_fn => equal_call;
    not_equal_fn => not_equal_call;
    deep_equal_fn => deep_equal_call;
    not_deep_equal_fn => not_deep_equal_call;
    deep_strict_equal_fn => deep_strict_equal_call;
    not_deep_strict_equal_fn => not_deep_strict_equal_call;
    strict_equal_fn => strict_equal_call;
    not_strict_equal_fn => not_strict_equal_call;
    partial_deep_strict_equal_fn => partial_deep_strict_equal_call;
    throws_fn => throws_call;
    does_not_throw_fn => does_not_throw_call;
    if_error_fn => if_error_call;
    match_fn => match_call;
    does_not_match_fn => does_not_match_call;
}

// ---- Assert class & Comparison class --------------------------------------------------------------

/// True iff `Assert.prototype` still has its untouched writable data methods and no
/// `AssertionError` property exists on `Assert.prototype` or its prototype chain.
#[inline(never)]
fn assert_proto_clean<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    assert_proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    const CHECKS: [(Item, Item); 8] = [
        (Item::KeyEqual, Item::EqualFn),
        (Item::KeyDeepEqual, Item::DeepEqualFn),
        (Item::KeyNotEqual, Item::NotEqualFn),
        (Item::KeyNotDeepEqual, Item::NotDeepEqualFn),
        (Item::KeyStrictEqual, Item::StrictEqualFn),
        (Item::KeyDeepStrictEqual, Item::DeepStrictEqualFn),
        (Item::KeyNotStrictEqual, Item::NotStrictEqualFn),
        (Item::KeyNotDeepStrictEqual, Item::NotDeepStrictEqualFn),
    ];
    for (k_slot, f_slot) in CHECKS {
        let Some(k) = cx.as_key(data.get(cx, k_slot)) else {
            return Ok(false);
        };
        if !cx.own_is_as(assert_proto, k, data.get(cx, f_slot), false) {
            return Ok(false);
        }
    }
    let Some(epoch) = cx.prototype_changes() else {
        return Ok(false);
    };
    let epoch_i32 = epoch as i32;
    if data.get(cx, Item::AssertProtoEpoch).as_int32() == Some(epoch_i32) {
        return Ok(true);
    }
    let Some(k_ae) = cx.as_key(data.get(cx, Item::KeyAssertionError)) else {
        return Ok(false);
    };
    if !cx.reads_undefined(assert_proto, k_ae) {
        return Ok(false);
    }
    // `own_is_as` checks kind and value, not `writable`; verify writability of the four alias
    // targets whenever the prototype epoch changed (e.g. `Object.defineProperty(..., { writable: false })`).
    for (k_slot, _) in &CHECKS[..4] {
        let Some(k) = cx.as_key(data.get(cx, *k_slot)) else {
            return Ok(false);
        };
        if !cx
            .get_own_property(assert_proto, k)?
            .is_some_and(|d| d.writable == Some(true))
        {
            return Ok(false);
        }
    }
    data.set(cx, Item::AssertProtoEpoch, Local::int32(epoch_i32));
    Ok(true)
}

/// `function Assert(options)` constructor.
pub(super) fn assert_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(errors::throw_with(
            cx,
            Code::ConstructCallRequired,
            &["Assert"],
        ));
    };
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };

    let input = args.get(0);
    // Fast path for `new Assert()` with default options and untouched `Assert.prototype`.
    if input.is_undefined_or_null()
        && target.is_same_bits(&data.get(cx, Item::AssertCtor))
        && let Some(assert_proto) = data.get(cx, Item::AssertProto).as_object()
        && let Some((opts_model, inst_model)) = data.assert_templates(cx)?
        && let Some(k_proto) = cx.as_key(data.get(cx, Item::KeyPrototype))
        && cx.own_is_as(target, k_proto, assert_proto, false)
        && assert_proto_clean(cx, data, assert_proto)?
        && let Some(opts) =
            cx.new_object_from(opts_model, &[Local::boolean(true), Local::boolean(false)])
        && let Some(this) = cx.new_object_from(
            inst_model,
            &[
                data.get(cx, Item::AssertionError),
                data.get(cx, Item::StrictEqualFn),
                data.get(cx, Item::DeepStrictEqualFn),
                data.get(cx, Item::NotStrictEqualFn),
                data.get(cx, Item::NotDeepStrictEqualFn),
            ],
        )
    {
        let k_options = data.k_options(cx)?;
        cx.define_property_or_throw(
            this,
            k_options,
            PropertyDescriptor::data(opts.into(), false, false, false),
        )?;
        return Ok(this.into());
    }

    assert_ctor_slow(cx, data, target, input)
}

#[cold]
#[inline(never)]
fn assert_ctor_slow<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    target: Local<'s, JsObject>,
    input: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = match cx.get(target, "prototype")?.as_object() {
        Some(p) => p,
        None => match data.get(cx, Item::AssertProto).as_object() {
            Some(p) => p,
            None => cx.intrinsic(IntrinsicId::ObjectPrototype),
        },
    };
    let this = cx.new_object_with_proto(proto);

    let opts = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(opts, "strict", Local::boolean(true))?;
    cx.create_data_property_or_throw(opts, "skipPrototype", Local::boolean(false))?;
    if !input.is_undefined_or_null() {
        let src = cx.to_object(input)?;
        assign_into(cx, opts, src)?;
    }

    let diff = cx.get(opts, "diff")?;
    if !diff.is_undefined() {
        let ok = diff
            .as_string()
            .and_then(|s| cx.to_rust_string(s).ok())
            .is_some_and(|t| t == "simple" || t == "full");
        if !ok {
            return Err(errors::invalid_arg_value(
                cx,
                &"options.diff".into(),
                diff,
                &"must be one of: 'simple', 'full'".into(),
            ));
        }
    }

    let ae = data.get(cx, Item::AssertionError);
    cx.put(this, "AssertionError", ae)?;
    let k_options = data.k_options(cx)?;
    cx.define_property_or_throw(
        this,
        k_options,
        PropertyDescriptor::data(opts.into(), false, false, false),
    )?;

    let strict_val = cx.get(opts, "strict")?;
    if cx.to_boolean(strict_val) {
        for (src, dst) in [
            ("strictEqual", "equal"),
            ("deepStrictEqual", "deepEqual"),
            ("notStrictEqual", "notEqual"),
            ("notDeepStrictEqual", "notDeepEqual"),
        ] {
            let f = cx.get(this, src)?;
            cx.put(this, dst, f)?;
        }
    }

    Ok(this.into())
}

/// Internal `class Comparison` used to format `throws` / `rejects` validation-object diffs.
pub(super) fn comparison_table(t: &mut HostTable) {
    t.file("node:assert");
    t.class("Comparison", 3, comparison_ctor);
}

fn comparison_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor Comparison cannot be invoked without 'new'")
        );
    };
    let proto = cx.get(target, "prototype")?;
    Ok(cx.new_object_with_proto(proto).into())
}

#[cold]
#[inline(never)]
fn new_comparison<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    obj: Local<'s, JsObject>,
    keys: Local<'s, ep9_vm::JsArray>,
    actual: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = data.get(cx, Item::ComparisonProto);
    let this = cx.new_object_with_proto(proto);
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(k)?;
        if cx.has_property(obj, pk)? {
            let mut set_val: Option<Local<'s>> = None;
            if let Some(act) = actual {
                let av = cx.get(act, pk)?;
                if av.is_string() {
                    let ov = cx.get(obj, pk)?;
                    if is_regexp(cx, ov) {
                        // Node reads `obj[key]` and `actual[key]` again for `RegExpPrototypeExec`.
                        let ov2 = cx.get(obj, pk)?;
                        let av2 = cx.get(act, pk)?;
                        if regexp_exec_matches(cx, data, ov2, av2)? {
                            set_val = Some(cx.get(act, pk)?);
                        }
                    }
                }
            }
            let val = match set_val {
                Some(v) => v,
                None => cx.get(obj, pk)?,
            };
            cx.put(this, pk, val)?;
        }
    }
    Ok(this)
}

// ---- shared helpers -------------------------------------------------------------------------------

/// Reads `this?.[kOptions]?.[prop]`.
fn option_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    prop: &str,
) -> JsResult<Local<'s>> {
    if this.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let k_options = data.k_options(cx)?;
    let opts = cx.get_v(this, k_options)?;
    if opts.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    cx.get_v(opts, prop)
}

fn diff_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    option_of(cx, data, this, "diff")
}

fn skip_prototype_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<bool> {
    let v = option_of(cx, data, this, "skipPrototype")?;
    Ok(cx.to_boolean(v))
}

fn is_regexp(cx: &Cx<'_>, v: Local<'_>) -> bool {
    cx.object_class(v) == Some(ObjectClass::RegExp)
}

/// Calls primordial `RegExp.prototype.exec(regexp, val)` and returns `result !== null`.
fn regexp_exec_matches<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    regexp: Local<'s>,
    val: Local<'s>,
) -> JsResult<bool> {
    let exec = data.get(cx, Item::RegExpExec);
    let res = cx.call(exec, regexp, &[val])?;
    Ok(!res.is_null())
}

#[cold]
#[inline(never)]
fn inner_fail<'s>(cx: &mut Cx<'s>, data: Data<'s>, opts: ErrOpts<'s>) -> JsResult<Local<'s>> {
    let error_ctor = data.get(cx, Item::ErrorCtor);
    if cx.instance_of(opts.message, error_ctor)? {
        return Err(cx.throw(opts.message));
    }
    let err = new_assertion_error(cx, data, opts)?;
    Err(cx.throw(err))
}

fn inspect_default<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let mut opts = Options::defaults(cx)?;
    opts.finish();
    inspect::inspect_with(cx, v, &opts)
}

fn is_prototype_of<'s>(cx: &mut Cx<'s>, proto_target: Local<'s>, v: Local<'s>) -> JsResult<bool> {
    let Some(mut cur) = v.as_object() else {
        return Ok(false);
    };
    let mut steps = 0u32;
    loop {
        let next = cx.prototype_walk_step(cur, &mut steps)?;
        let Some(next_obj) = next.as_object() else {
            return Ok(false);
        };
        if next_obj.is_same_bits(&proto_target) {
            return Ok(true);
        }
        cur = next_obj;
    }
}

// ---- ok / strict / fail ---------------------------------------------------------------------------

#[cold]
#[inline(never)]
pub(super) fn inner_ok<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    fn_val: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let value = args.get(0);
    if cx.to_boolean(value) {
        return Ok(Local::undefined());
    }
    let mut generated_message = false;
    let mut message = args.get(1);
    if args.is_empty() {
        generated_message = true;
        message = cx
            .new_string("No value argument passed to `assert.ok()`")?
            .into();
    } else if message.is_undefined_or_null() {
        generated_message = true;
        message = match get_err_message(cx, data, fn_val)? {
            Some(s) => s.into(),
            None => Local::undefined(),
        };
    } else if data.is_error(cx, message)? {
        return Err(cx.throw(message));
    }
    let op = cx.new_string("==")?;
    let err = new_assertion_error(
        cx,
        data,
        ErrOpts {
            actual: value,
            expected: Local::boolean(true),
            message,
            operator: op.into(),
            stack_start_fn: fn_val,
            diff: Local::undefined(),
        },
    )?;
    cx.put(err, "generatedMessage", Local::boolean(generated_message))?;
    Err(cx.throw(err))
}

fn ok_call<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let fn_val = data.get(cx, Item::OkFn);
    inner_ok(cx, data, fn_val, &args)
}

fn strict_call<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let fn_val = data.get(cx, Item::StrictFn);
    inner_ok(cx, data, fn_val, &args)
}

fn proto_ok_call<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    inner_ok(cx, data, args.callee().into(), &args)
}

#[cold]
#[inline(never)]
fn fail_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let mut actual = args.get(0);
    let expected = args.get(1);
    let mut message = args.get(2);
    let mut operator = args.get(3);
    let stack_start_fn = args.get(4);
    let args_len = args.len();

    let mut internal_message = false;
    if actual.is_undefined_or_null() && args_len <= 1 {
        internal_message = true;
        message = cx.new_string("Failed")?.into();
    } else if args_len == 1 {
        message = actual;
        actual = Local::undefined();
    } else {
        if data.get(cx, Item::Warned).as_bool() != Some(true) {
            data.set(cx, Item::Warned, Local::boolean(true));
            let k = data.keep(cx)?;
            let process = get(cx, k, "node:process")?;
            let emit = cx.get_v(process, "emitWarning")?;
            let msg = cx.new_string(
                "assert.fail() with more than one argument is deprecated. \
                 Please use assert.strictEqual() instead or only pass a message.",
            )?;
            let ty = cx.new_string("DeprecationWarning")?;
            let code = cx.new_string("DEP0094")?;
            cx.call(emit, process, &[msg.into(), ty.into(), code.into()])?;
        }
        if args_len == 2 {
            operator = cx.new_string("!=")?.into();
        }
    }

    let error_ctor = data.get(cx, Item::ErrorCtor);
    if cx.instance_of(message, error_ctor)? {
        return Err(cx.throw(message));
    }

    let op = if operator.is_undefined() {
        cx.new_string("fail")?.into()
    } else {
        operator
    };
    let start_fn = if cx.to_boolean(stack_start_fn) {
        stack_start_fn
    } else {
        data.get(cx, Item::FailFn)
    };
    let diff = diff_of(cx, data, this)?;
    let err = new_assertion_error(
        cx,
        data,
        ErrOpts {
            actual,
            expected,
            message,
            operator: op,
            stack_start_fn: start_fn,
            diff,
        },
    )?;
    if internal_message {
        cx.put(err, "generatedMessage", Local::boolean(true))?;
    }
    Err(cx.throw(err))
}

// ---- equality checks ------------------------------------------------------------------------------

#[cold]
#[inline(never)]
fn fail_op<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    op_name: &str,
) -> JsResult<Local<'s>> {
    let op = cx.new_string(op_name)?;
    let diff = diff_of(cx, data, this)?;
    inner_fail(
        cx,
        data,
        ErrOpts {
            actual: args.get(0),
            expected: args.get(1),
            message: args.get(2),
            operator: op.into(),
            stack_start_fn: args.callee().into(),
            diff,
        },
    )
}

fn missing_actual_expected<'s>(cx: &mut Cx<'s>) -> ep9_vm::Throw {
    errors::missing_args(cx, &["actual", "expected"])
}

fn equal_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_actual_expected(cx));
    }
    let (actual, expected) = (args.get(0), args.get(1));
    if cx.same_value(actual, expected) {
        return Ok(Local::undefined());
    }
    if !cx.is_loosely_equal(actual, expected)?
        && (!actual.as_number().is_some_and(f64::is_nan)
            || !expected.as_number().is_some_and(f64::is_nan))
    {
        let Some(data) = Data::of(cx, &args) else {
            return Err(cx.throw_type_error("ep9_rt: missing assert state"));
        };
        return fail_op(cx, data, this, &args, "==");
    }
    Ok(Local::undefined())
}

fn not_equal_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_actual_expected(cx));
    }
    let (actual, expected) = (args.get(0), args.get(1));
    let both_nan = actual.as_number().is_some_and(f64::is_nan)
        && expected.as_number().is_some_and(f64::is_nan);
    if both_nan || cx.is_loosely_equal(actual, expected)? {
        let Some(data) = Data::of(cx, &args) else {
            return Err(cx.throw_type_error("ep9_rt: missing assert state"));
        };
        return fail_op(cx, data, this, &args, "!=");
    }
    Ok(Local::undefined())
}

fn strict_equal_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_actual_expected(cx));
    }
    if !cx.same_value(args.get(0), args.get(1)) {
        let Some(data) = Data::of(cx, &args) else {
            return Err(cx.throw_type_error("ep9_rt: missing assert state"));
        };
        return fail_op(cx, data, this, &args, "strictEqual");
    }
    Ok(Local::undefined())
}

fn not_strict_equal_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_actual_expected(cx));
    }
    if cx.same_value(args.get(0), args.get(1)) {
        let Some(data) = Data::of(cx, &args) else {
            return Err(cx.throw_type_error("ep9_rt: missing assert state"));
        };
        return fail_op(cx, data, this, &args, "notStrictEqual");
    }
    Ok(Local::undefined())
}

fn check_deep<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    mode: Mode,
    check_skip_proto: bool,
    negate: bool,
    op_name: &str,
) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_actual_expected(cx));
    }
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let cmp = data.cmp(cx)?;
    let mode = if check_skip_proto && skip_prototype_of(cx, data, this)? {
        Mode::StrictWithoutPrototypes
    } else {
        mode
    };
    let eq = compare::deep_equal(cx, cmp, args.get(0), args.get(1), mode)?;
    if eq == negate {
        return fail_op(cx, data, this, &args, op_name);
    }
    Ok(Local::undefined())
}

fn deep_equal_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    check_deep(cx, this, args, Mode::Loose, false, false, "deepEqual")
}

fn not_deep_equal_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_deep(cx, this, args, Mode::Loose, false, true, "notDeepEqual")
}

fn deep_strict_equal_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_deep(cx, this, args, Mode::Strict, true, false, "deepStrictEqual")
}

fn not_deep_strict_equal_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_deep(
        cx,
        this,
        args,
        Mode::Strict,
        true,
        true,
        "notDeepStrictEqual",
    )
}

fn partial_deep_strict_equal_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    check_deep(
        cx,
        this,
        args,
        Mode::Partial,
        false,
        false,
        "partialDeepStrictEqual",
    )
}

// ---- throws / doesNotThrow (and shared expectsError / expectsNoError for async_checks.rs) ---------

fn get_actual<'s>(cx: &mut Cx<'s>, fn_val: Local<'s>) -> JsResult<Option<Local<'s>>> {
    if !fn_val.is_callable() {
        return Err(errors::invalid_arg_type(
            cx,
            &"fn".into(),
            &["Function".into()],
            fn_val,
        ));
    }
    match cx.call(fn_val, Local::undefined(), &[]) {
        Ok(_) => Ok(None),
        Err(t) => Ok(Some(cx.catch_exception(t)?)),
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn compare_exception_key<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    cmp: compare::Cmp<'s>,
    actual: Local<'s, JsObject>,
    expected: Local<'s, JsObject>,
    key: Local<'s, ep9_vm::JsKey>,
    message: Local<'s>,
    keys: Local<'s, ep9_vm::JsArray>,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let equal = if cx.has_property(actual, key)? {
        let av = cx.get(actual, key)?;
        let ev = cx.get(expected, key)?;
        compare::deep_equal(cx, cmp, av, ev, Mode::Strict)?
    } else {
        false
    };
    if !equal {
        let fn_name = cx.get_v(fn_val, "name")?;
        if !cx.to_boolean(message) {
            let a = new_comparison(cx, data, actual, keys, None)?;
            let b = new_comparison(cx, data, expected, keys, Some(actual))?;
            let op = cx.new_string("deepStrictEqual")?;
            let err = new_assertion_error(
                cx,
                data,
                ErrOpts {
                    actual: a.into(),
                    expected: b.into(),
                    message: Local::undefined(),
                    operator: op.into(),
                    stack_start_fn: fn_val,
                    diff: Local::undefined(),
                },
            )?;
            cx.put(err, "actual", actual)?;
            cx.put(err, "expected", expected)?;
            cx.put(err, "operator", fn_name)?;
            return Err(cx.throw(err));
        }
        let _ = inner_fail(
            cx,
            data,
            ErrOpts {
                actual: actual.into(),
                expected: expected.into(),
                message,
                operator: fn_name,
                stack_start_fn: fn_val,
                diff: Local::undefined(),
            },
        )?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn expected_exception<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    actual: Local<'s>,
    expected: Local<'s>,
    mut message: Local<'s>,
    fn_val: Local<'s>,
) -> JsResult<()> {
    let mut generated_message = false;
    let mut throw_error = false;
    let error_ctor = data.get(cx, Item::ErrorCtor);

    if !expected.is_callable() {
        if is_regexp(cx, expected) {
            let s = string_of(cx, actual)?;
            if regexp_exec_matches(cx, data, expected, s.into())? {
                return Ok(());
            }
            if !cx.to_boolean(message) {
                generated_message = true;
                let exp_s = inspect_default(cx, expected)?;
                let str_s = inspect_default(cx, s.into())?;
                message = cx
                    .new_string(&join_parts(&[
                        "The input did not match the regular expression ",
                        &exp_s,
                        ". Input:\n\n",
                        &str_s,
                        "\n",
                    ]))?
                    .into();
            }
            throw_error = true;
        } else if !actual.is_object() || actual.is_callable() {
            let op = cx.new_string("deepStrictEqual")?;
            let err = new_assertion_error(
                cx,
                data,
                ErrOpts {
                    actual,
                    expected,
                    message,
                    operator: op.into(),
                    stack_start_fn: fn_val,
                    diff: Local::undefined(),
                },
            )?;
            let fn_name = cx.get_v(fn_val, "name")?;
            cx.put(err, "operator", fn_name)?;
            return Err(cx.throw(err));
        } else {
            let Some(exp_obj) = expected.as_object() else {
                return Ok(());
            };
            let Some(act_obj) = actual.as_object() else {
                return Ok(());
            };
            let (keys, _) = compare::own_enumerable_keys(cx, exp_obj)?;
            let mut keys_len = cx.array_length(keys).unwrap_or(0);
            if cx.instance_of(expected, error_ctor)? {
                let name_k = cx.new_string("name")?;
                let msg_k = cx.new_string("message")?;
                cx.create_data_property_index_or_throw(keys, keys_len, name_k)?;
                keys_len += 1;
                cx.create_data_property_index_or_throw(keys, keys_len, msg_k)?;
                keys_len += 1;
            } else if keys_len == 0 {
                return Err(errors::invalid_arg_value(
                    cx,
                    &"error".into(),
                    expected,
                    &"may not be an empty object".into(),
                ));
            }
            let cmp = data.cmp(cx)?;
            for i in 0..keys_len {
                cx.poll_interrupt()?;
                let k = cx.get_index(keys, i)?;
                let pk = cx.to_property_key(k)?;
                let av = cx.get(act_obj, pk)?;
                if av.is_string() {
                    let ev = cx.get(exp_obj, pk)?;
                    if is_regexp(cx, ev) {
                        // Node reads `expected[key]` then `actual[key]` again for `RegExpPrototypeExec`.
                        let ev2 = cx.get(exp_obj, pk)?;
                        let av2 = cx.get(act_obj, pk)?;
                        if regexp_exec_matches(cx, data, ev2, av2)? {
                            continue;
                        }
                    }
                }
                compare_exception_key(cx, data, cmp, act_obj, exp_obj, pk, message, keys, fn_val)?;
            }
            return Ok(());
        }
    } else {
        let exp_proto = cx.get_v(expected, "prototype")?;
        if !exp_proto.is_undefined() && cx.instance_of(actual, expected)? {
            return Ok(());
        }
        if is_prototype_of(cx, error_ctor, expected)? {
            if !cx.to_boolean(message) {
                generated_message = true;
                let exp_name = cx.get_v(expected, "name")?;
                let mut out = Text::new();
                out.push("The error is expected to be an instance of \"");
                out.push_value(cx, exp_name)?;
                out.push("\". Received ");
                if data.is_error(cx, actual)? {
                    let ctor = cx.get_v(actual, "constructor")?;
                    let ctor_name = if !ctor.is_undefined_or_null() {
                        cx.get_v(ctor, "name")?
                    } else {
                        Local::undefined()
                    };
                    let name = if cx.to_boolean(ctor_name) {
                        ctor_name
                    } else {
                        cx.get_v(actual, "name")?
                    };
                    let exp_name2 = cx.get_v(expected, "name")?;
                    if cx.is_strictly_equal(exp_name2, name) {
                        out.push("an error with identical name but a different prototype.");
                    } else {
                        out.push("\"");
                        out.push_value(cx, name)?;
                        out.push("\"");
                    }
                    let act_msg = cx.get_v(actual, "message")?;
                    if cx.to_boolean(act_msg) {
                        out.push("\n\nError message:\n\n");
                        let act_msg2 = cx.get_v(actual, "message")?;
                        out.push_value(cx, act_msg2)?;
                    }
                } else {
                    let shown = inspect::inspect(cx, actual, -1)?;
                    out.push("\"");
                    out.push(&shown);
                    out.push("\"");
                }
                message = out.finish(cx)?.into();
            }
            throw_error = true;
        } else {
            let empty = cx.new_object();
            let res = cx.call(expected, empty, &[actual])?;
            if res.as_bool() != Some(true) {
                if !cx.to_boolean(message) {
                    generated_message = true;
                    let mut out = Text::new();
                    out.push("The ");
                    let exp_name = cx.get_v(expected, "name")?;
                    if cx.to_boolean(exp_name) {
                        let exp_name2 = cx.get_v(expected, "name")?;
                        out.push("\"");
                        out.push_value(cx, exp_name2)?;
                        out.push("\" ");
                    }
                    out.push("validation function is expected to return \"true\". Received ");
                    let shown = inspect_default(cx, res)?;
                    out.push(&shown);
                    if data.is_error(cx, actual)? {
                        out.push("\n\nCaught error:\n\n");
                        out.push_value(cx, actual)?;
                    }
                    message = out.finish(cx)?.into();
                }
                throw_error = true;
            }
        }
    }

    if throw_error {
        let fn_name = cx.get_v(fn_val, "name")?;
        let err = new_assertion_error(
            cx,
            data,
            ErrOpts {
                actual,
                expected,
                message,
                operator: fn_name,
                stack_start_fn: fn_val,
                diff: Local::undefined(),
            },
        )?;
        cx.put(err, "generatedMessage", Local::boolean(generated_message))?;
        return Err(cx.throw(err));
    }
    Ok(())
}

#[cold]
#[inline(never)]
pub(super) fn expects_error<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    stack_start_fn: Local<'s>,
    actual: Option<Local<'s>>,
    mut error: Local<'s>,
    mut message: Local<'s>,
    caller_argc: usize,
) -> JsResult<()> {
    if error.is_string() {
        // In Node: `expectsError(stackStartFn, actual, ...args)` has `arguments.length === 4`
        // when the caller (`throws` / `rejects`) was called with 3 arguments.
        if caller_argc == 3 {
            return Err(errors::invalid_arg_type(
                cx,
                &"error".into(),
                &[
                    "Object".into(),
                    "Error".into(),
                    "Function".into(),
                    "RegExp".into(),
                ],
                error,
            ));
        }
        if let Some(act) = actual {
            if act.is_object() && !act.is_callable() {
                let act_msg = cx.get_v(act, "message")?;
                if cx.is_strictly_equal(act_msg, error) {
                    let act_msg2 = cx.get_v(act, "message")?;
                    let mut text = Text::new();
                    text.push("The \"error/message\" argument is ambiguous. The error message \"");
                    text.push_value(cx, act_msg2)?;
                    text.push("\" is identical to the message.");
                    return Err(errors::throw(cx, Code::AmbiguousArgument, text));
                }
            } else if cx.is_strictly_equal(act, error) {
                let mut text = Text::new();
                text.push("The \"error/message\" argument is ambiguous. The error \"");
                text.push_value(cx, act)?;
                text.push("\" is identical to the message.");
                return Err(errors::throw(cx, Code::AmbiguousArgument, text));
            }
        }
        message = error;
        error = Local::undefined();
    } else if !error.is_undefined_or_null() && !error.is_object() {
        return Err(errors::invalid_arg_type(
            cx,
            &"error".into(),
            &[
                "Object".into(),
                "Error".into(),
                "Function".into(),
                "RegExp".into(),
            ],
            error,
        ));
    }

    let Some(actual) = actual else {
        let mut msg = Text::new();
        let is_rejects = stack_start_fn.is_same_bits(&data.get(cx, Item::RejectsFn));
        msg.push(if is_rejects {
            "Missing expected rejection"
        } else {
            "Missing expected exception"
        });
        if !error.is_undefined_or_null() {
            let name = cx.get_v(error, "name")?;
            if cx.to_boolean(name) {
                let name2 = cx.get_v(error, "name")?;
                msg.push(" (");
                msg.push_value(cx, name2)?;
                msg.push(")");
            }
        }
        if cx.to_boolean(message) {
            msg.push(": ");
            msg.push_value(cx, message)?;
        } else {
            msg.push(".");
        }
        let msg_js = msg.finish(cx)?;
        let fn_name = cx.get_v(stack_start_fn, "name")?;
        let _ = inner_fail(
            cx,
            data,
            ErrOpts {
                actual: Local::undefined(),
                expected: error,
                message: msg_js.into(),
                operator: fn_name,
                stack_start_fn,
                diff: Local::undefined(),
            },
        )?;
        return Ok(());
    };

    if !cx.to_boolean(error) {
        return Ok(());
    }
    expected_exception(cx, data, actual, error, message, stack_start_fn)
}

fn has_matching_error<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    actual: Local<'s>,
    expected: Local<'s>,
) -> JsResult<bool> {
    if !expected.is_callable() {
        if is_regexp(cx, expected) {
            let s = string_of(cx, actual)?;
            return regexp_exec_matches(cx, data, expected, s.into());
        }
        return Err(errors::invalid_arg_type(
            cx,
            &"expected".into(),
            &["Function".into(), "RegExp".into()],
            expected,
        ));
    }
    let exp_proto = cx.get_v(expected, "prototype")?;
    if !exp_proto.is_undefined() && cx.instance_of(actual, expected)? {
        return Ok(true);
    }
    let error_ctor = data.get(cx, Item::ErrorCtor);
    if is_prototype_of(cx, error_ctor, expected)? {
        return Ok(false);
    }
    let empty = cx.new_object();
    let res = cx.call(expected, empty, &[actual])?;
    Ok(res.as_bool() == Some(true))
}

#[cold]
#[inline(never)]
pub(super) fn expects_no_error<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    stack_start_fn: Local<'s>,
    actual: Option<Local<'s>>,
    mut error: Local<'s>,
    mut message: Local<'s>,
) -> JsResult<()> {
    let Some(actual) = actual else {
        return Ok(());
    };
    if error.is_string() {
        message = error;
        error = Local::undefined();
    }
    if !cx.to_boolean(error) || has_matching_error(cx, data, actual, error)? {
        let mut msg = Text::new();
        let is_dnr = stack_start_fn.is_same_bits(&data.get(cx, Item::DoesNotRejectFn));
        msg.push(if is_dnr {
            "Got unwanted rejection"
        } else {
            "Got unwanted exception"
        });
        if cx.to_boolean(message) {
            msg.push(": ");
            msg.push_value(cx, message)?;
        } else {
            msg.push(".");
        }
        msg.push("\nActual message: \"");
        let act_msg = if actual.is_undefined_or_null() {
            Local::undefined()
        } else {
            cx.get_v(actual, "message")?
        };
        msg.push_value(cx, act_msg)?;
        msg.push("\"");
        let msg_js = msg.finish(cx)?;
        let fn_name = cx.get_v(stack_start_fn, "name")?;
        let _ = inner_fail(
            cx,
            data,
            ErrOpts {
                actual,
                expected: error,
                message: msg_js.into(),
                operator: fn_name,
                stack_start_fn,
                diff: Local::undefined(),
            },
        )?;
    }
    Err(cx.throw(actual))
}

fn throws_call<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let actual = get_actual(cx, args.get(0))?;
    let fn_val = data.get(cx, Item::ThrowsFn);
    expects_error(
        cx,
        data,
        fn_val,
        actual,
        args.get(1),
        args.get(2),
        args.len(),
    )?;
    Ok(Local::undefined())
}

fn does_not_throw_call<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let actual = get_actual(cx, args.get(0))?;
    let fn_val = data.get(cx, Item::DoesNotThrowFn);
    expects_no_error(cx, data, fn_val, actual, args.get(1), args.get(2))?;
    Ok(Local::undefined())
}

// ---- ifError --------------------------------------------------------------------------------------

#[cold]
#[inline(never)]
fn if_error_call<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let err = args.get(0);
    if err.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let mut msg = Text::new();
    msg.push("ifError got unwanted exception: ");
    let mut used_err_msg = false;
    if err.is_object() && !err.is_callable() {
        let em = cx.get_v(err, "message")?;
        if let Some(em_str) = em.as_string() {
            used_err_msg = true;
            if cx.string_len(em_str) == 0 {
                let ctor = cx.get_v(err, "constructor")?;
                if cx.to_boolean(ctor) {
                    let ctor2 = cx.get_v(err, "constructor")?;
                    let name = cx.get_v(ctor2, "name")?;
                    msg.push_value(cx, name)?;
                } else {
                    let em2 = cx.get_v(err, "message")?;
                    msg.push_value(cx, em2)?;
                }
            } else {
                let em2 = cx.get_v(err, "message")?;
                msg.push_value(cx, em2)?;
            }
        }
    }
    if !used_err_msg {
        let shown = inspect_default(cx, err)?;
        msg.push(&shown);
    }

    let msg_js = msg.finish(cx)?;
    let op = cx.new_string("ifError")?;
    let diff = diff_of(cx, data, this)?;
    let new_err = new_assertion_error(
        cx,
        data,
        ErrOpts {
            actual: err,
            expected: Local::null(),
            message: msg_js.into(),
            operator: op.into(),
            stack_start_fn: data.get(cx, Item::IfErrorFn),
            diff,
        },
    )?;

    let orig_stack = cx.get_v(err, "stack")?;
    if let Some(orig_s) = orig_stack.as_string() {
        let orig_text = cx.to_rust_string(orig_s)?;
        if let Some(start) = orig_text.find("\n    at") {
            type FrameLine<'a> = &'a str;
            let tail = orig_text.get(start + 1..).unwrap_or("");
            let orig_frames = tail.split('\n').collect::<Vec<FrameLine<'_>>>();
            let new_stack = cx.get(new_err, "stack")?;
            let new_text = cx.to_rust_string(new_stack)?;
            let mut new_frames = new_text.split('\n').collect::<Vec<FrameLine<'_>>>();
            for err_frame in &orig_frames {
                if let Some(pos) = new_frames.iter().position(|f| f == err_frame) {
                    new_frames.truncate(pos);
                    break;
                }
            }
            let new_joined = new_frames.join("\n");
            let orig_joined = orig_frames.join("\n");
            let combined = join_parts(&[&new_joined, "\n", &orig_joined]);
            let combined_js = cx.new_string(&combined)?;
            cx.put(new_err, "stack", combined_js)?;
        }
    }
    Err(cx.throw(new_err))
}

// ---- match / doesNotMatch -------------------------------------------------------------------------

#[cold]
#[inline(never)]
fn internal_match<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    string: Local<'s>,
    regexp: Local<'s>,
    mut message: Local<'s>,
    fn_val: Local<'s>,
) -> JsResult<Local<'s>> {
    if !is_regexp(cx, regexp) {
        return Err(errors::invalid_arg_type(
            cx,
            &"regexp".into(),
            &["RegExp".into()],
            regexp,
        ));
    }
    let want_match = fn_val.is_same_bits(&data.get(cx, Item::MatchFn));
    let failed = match string.as_string() {
        Some(s) => regexp_exec_matches(cx, data, regexp, s.into())? != want_match,
        None => true,
    };
    if failed {
        let error_ctor = data.get(cx, Item::ErrorCtor);
        if cx.instance_of(message, error_ctor)? {
            return Err(cx.throw(message));
        }
        let generated_message = !cx.to_boolean(message);
        if generated_message {
            if !string.is_string() {
                let ty = cx.type_of(string);
                let shown = inspect_default(cx, string)?;
                message = cx
                    .new_string(&join_parts(&[
                        "The \"string\" argument must be of type string. Received type ",
                        ty,
                        " (",
                        &shown,
                        ")",
                    ]))?
                    .into();
            } else {
                let prefix = if want_match {
                    "The input did not match the regular expression "
                } else {
                    "The input was expected to not match the regular expression "
                };
                let re_shown = inspect_default(cx, regexp)?;
                let str_shown = inspect_default(cx, string)?;
                message = cx
                    .new_string(&join_parts(&[
                        prefix,
                        &re_shown,
                        ". Input:\n\n",
                        &str_shown,
                        "\n",
                    ]))?
                    .into();
            }
        }
        let fn_name = cx.get_v(fn_val, "name")?;
        let err = new_assertion_error(
            cx,
            data,
            ErrOpts {
                actual: string,
                expected: regexp,
                message,
                operator: fn_name,
                stack_start_fn: fn_val,
                diff: Local::undefined(),
            },
        )?;
        cx.put(err, "generatedMessage", Local::boolean(generated_message))?;
        return Err(cx.throw(err));
    }
    Ok(Local::undefined())
}

fn match_call<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let fn_val = data.get(cx, Item::MatchFn);
    internal_match(cx, data, args.get(0), args.get(1), args.get(2), fn_val)
}

fn does_not_match_call<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };
    let fn_val = data.get(cx, Item::DoesNotMatchFn);
    internal_match(cx, data, args.get(0), args.get(1), args.get(2), fn_val)
}
