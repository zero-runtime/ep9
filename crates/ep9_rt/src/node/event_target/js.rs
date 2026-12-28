//! Steps of JS that these classes take at many places, each one function: the forms of `Cx` are copied into
//! each caller, about 150 bytes of code per place.

use ep9_vm::{Args, Cx, IntrinsicId, JsKey, JsObject, JsResult, Local, ObjectClass};

/// `v[key]`.
#[inline(never)]
pub(crate) fn get_key<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    key: Local<'s, JsKey>,
) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

/// `v.name`.
#[inline(always)]
pub(crate) fn get<'s>(cx: &mut Cx<'s>, v: impl Into<Local<'s>>, name: &str) -> JsResult<Local<'s>> {
    get_name(cx, v.into(), name)
}

#[inline(never)]
fn get_name<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let key = cx.key(name);
    get_key(cx, v, key)
}

/// `!!v`.
#[inline(never)]
pub(crate) fn truthy<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    cx.to_boolean(v)
}

/// `a === b`.
#[inline(never)]
pub(crate) fn same<'s>(cx: &Cx<'s>, a: Local<'s>, b: Local<'s>) -> bool {
    cx.is_strictly_equal(a, b)
}

/// `v` as the `<` and `>` of JS take it beside a number.
#[inline(never)]
pub(crate) fn number_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let n = cx.to_numeric(v)?;
    match cx.is_bigint(n) {
        true => Ok(cx.bigint_to_number(n)),
        false => cx.to_number(n),
    }
}

/// `v - 1`.
#[inline(never)]
pub(crate) fn one_less<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    let n = cx.to_numeric(v)?;
    if cx.is_bigint(n) {
        let text = "Cannot mix BigInt and other types, use explicit conversions";
        return Err(cx.throw_type_error(text));
    }
    Ok(cx.to_number(n)? - 1.0)
}

/// The `this` of a function that node writes with `function`: a new object behind `new`. The function then ends with
/// [`made`].
#[inline(always)]
pub(crate) fn receiver<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    match new_target.as_object() {
        None => Ok(this),
        Some(class) => new_receiver(cx, class),
    }
}

#[cold]
#[inline(never)]
fn new_receiver<'s>(cx: &mut Cx<'s>, class: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let o = cx.ordinary_create_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    Ok(o.into())
}

/// What such a function gives for its result `r`: behind `new`, an object.
#[inline(always)]
pub(crate) fn made<'s>(this: Local<'s>, new_target: Local<'s>, r: Local<'s>) -> Local<'s> {
    match new_target.is_undefined() || r.is_object() {
        true => r,
        false => this,
    }
}

/// `new class(...args)`.
#[inline(never)]
pub(crate) fn construct<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    cx.construct(class, args, class)
}

/// `f.call(this, ...args)`.
#[inline(never)]
pub(crate) fn call<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    cx.call(f, this, args)
}

/// `Reflect.apply(f, this, args)` for all arguments of a host function.
#[inline(never)]
pub(crate) fn pass_on<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(super::fail::not_applicable(cx, f));
    }
    cx.call_args(f, this, args.rest(0))
}

/// `super(...args)` of the class `class`.
#[inline(never)]
pub(crate) fn above<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s, JsObject>,
    args: &[Local<'s>],
    new_target: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    cx.construct_super(class, args, new_target)
}

/// `weak.deref()` for a WeakRef of node's own code, which names it `name`. A program can put another value in
/// its place, through the symbols: then the text of the error is node's.
#[inline(never)]
pub(crate) fn deref<'s>(cx: &mut Cx<'s>, weak: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    if cx.object_class(weak) == Some(ObjectClass::WeakRef) {
        return cx.weak_ref_deref(weak);
    }
    let f = get(cx, weak, "deref")?;
    super::fail::call(cx, f, weak, &[], &format!("{name}.deref"))
}

/// Whether `v` is the Map or Set that node's own code put there. A program can put another value in its place,
/// through the symbols: then this is the TypeError of node's call `name(...)` of its method `member`.
#[inline(always)]
pub(crate) fn expect<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    class: ObjectClass,
    member: &str,
    name: &str,
) -> JsResult<()> {
    if cx.object_class(v) == Some(class) {
        return Ok(());
    }
    expect_slow(cx, v, member, name)
}

#[cold]
#[inline(never)]
fn expect_slow<'s>(cx: &mut Cx<'s>, v: Local<'s>, member: &str, name: &str) -> JsResult<()> {
    let f = get(cx, v, member)?;
    if f.is_callable() {
        // (the step after this one throws for an object that only looks like one)
        return Ok(());
    }
    super::fail::call(cx, f, v, &[], name).map(|_| ())
}
