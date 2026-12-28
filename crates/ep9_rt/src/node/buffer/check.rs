//! What the host functions of `node:buffer` and `node:string_decoder` share: node's argument checks, the
//! errors of `crate::node::errors` with the arguments of these two modules, the functions of the engine as
//! they were before any program, and the functions of the old kind.
//!
//! A conversion (a compare, `+v`) runs code of the program, so a function reads the bytes of its view
//! after the last one.

use ep9_vm::{
    Args, BuiltinId, Cx, ErrorKind, HostFn, IntrinsicId, JsResult, Local, PropValue, Throw,
    ToPrimitiveHint,
};

use super::codec::Enc;
use super::{MAX_LENGTH, UINT8, name_enc};
use crate::node::console;
use crate::node::errors::{self, Code, Text, Word, throw_code};

// ---- functions of the old kind -------------------------------------------------------------------

/// The steps of a function of node's JS that also runs with `new` (`function f() {}`).
pub(in crate::node) type Steps =
    for<'s> fn(&mut Cx<'s>, Local<'s>, Args<'s>) -> JsResult<Local<'s>>;

/// Host functions with the given steps, for [`ep9_vm::HostMember::constructs`].
macro_rules! old_kind {
    ($($name:ident => $steps:path;)*) => {$(
        pub(super) fn $name<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            this: ep9_vm::Local<'s>,
            args: ep9_vm::Args<'s>,
            new_target: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            if new_target.is_undefined() {
                return $steps(cx, this, args);
            }
            $crate::node::buffer::check::run_by_new(cx, args, new_target, $steps)
        }
    )*};
}
pub(in crate::node) use old_kind;

/// `new f(..)`: a new object is the `this` of the steps, and the result when they give no object.
#[cold]
#[inline(never)]
pub(in crate::node) fn run_by_new<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
    steps: Steps,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: a new.target that is no object"));
    };
    let this = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let r = steps(cx, this.into(), args)?;
    Ok(if r.is_object() { r } else { this.into() })
}

// ---- the functions of the engine -----------------------------------------------------------------

/// The host function of the method or getter `name` that the engine puts on `target`. The
/// module is made at its first use: then a program can have changed the object already.
pub(in crate::node) fn host_of(target: IntrinsicId, name: &str) -> Option<HostFn> {
    ep9_builtins::TABLE.modules.iter().find_map(|module| {
        let on = module.props.iter().filter(|on| on.target == target);
        on.flat_map(|on| on.props).find_map(|p| {
            let (PropValue::Builtin(i) | PropValue::Accessor { get: Some(i), .. }) = p.value else {
                return None;
            };
            let def = module.defs.get(usize::from(i))?;
            (def.name == name).then_some(def.f)
        })
    })
}

/// `Object.prototype.valueOf`, a function of the engine itself (its ids never change: H20).
const VALUE_OF: BuiltinId = BuiltinId::new(0, 4);

/// `Object.prototype.valueOf` and the getter `length` of `%TypedArray%.prototype`; undefined for one that a
/// program changed before.
pub(super) fn engine_reads<'s>(cx: &mut Cx<'s>) -> JsResult<[Local<'s>; 2]> {
    let objects = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let same = cx.get_own_property(objects, "valueOf")?;
    let same = same.and_then(|d| d.value);
    let same = same.filter(|f| cx.is_builtin(*f, VALUE_OF));
    let typed = cx.intrinsic(IntrinsicId::TypedArrayPrototype);
    let count = cx.get_own_property(typed, "length")?.and_then(|d| d.get);
    let host = host_of(IntrinsicId::TypedArrayPrototype, "length");
    let count = count.filter(|f| host.is_some_and(|host| cx.runs_host(*f, host)));
    Ok([same, count].map(|v| v.unwrap_or(Local::undefined())))
}

/// A function that does what the method `name` of `%TypedArray%.prototype` did before any program.
pub(in crate::node) fn typed_method<'s>(cx: &mut Cx<'s>, name: &str) -> Local<'s> {
    match host_of(IntrinsicId::TypedArrayPrototype, name) {
        Some(f) => {
            let f = cx.new_builtin_closure(f, name, 1, Local::undefined());
            f.into()
        }
        None => Local::undefined(),
    }
}

// ---- errors --------------------------------------------------------------------------------------

/// `ERR_INVALID_ARG_TYPE`: `name` must be one of `expected`, and is `v`.
#[cold]
#[inline(never)]
pub(in crate::node) fn invalid_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    v: Local<'s>,
) -> Throw {
    let expected = expected.iter().map(|&want| want.into());
    let expected = expected.collect::<Vec<Word<'_>>>();
    errors::invalid_arg_type(cx, &name.into(), &expected, v)
}

/// `ERR_OUT_OF_RANGE`: `name` must be `range`, and is `v`.
#[cold]
#[inline(never)]
pub(super) fn out_of_range<'s>(cx: &mut Cx<'s>, name: &str, range: &str, v: Local<'s>) -> Throw {
    errors::out_of_range(cx, &name.into(), range, v)
}

/// `ERR_BUFFER_OUT_OF_BOUNDS` for the argument `name`, or with no name.
#[cold]
#[inline(never)]
pub(super) fn out_of_bounds(cx: &mut Cx<'_>, name: Option<&str>) -> Throw {
    let mut text = Text::new();
    match name {
        Some(name) => text.push(&format!("\"{name}\" is outside of buffer bounds")),
        None => text.push("Attempt to access memory outside buffer bounds"),
    }
    errors::throw(cx, Code::BufferOutOfBounds, text)
}

/// `ERR_UNKNOWN_ENCODING`, with the text of `util.format('%s', encoding)`.
#[cold]
#[inline(never)]
pub(in crate::node) fn unknown_encoding<'s>(cx: &mut Cx<'s>, encoding: Local<'s>) -> Throw {
    fn format<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let text = console::format_with(cx, None, &args, 0)?;
        Ok(cx.new_string(&text)?.into())
    }
    let mut text = Text::new();
    let mut fill = || {
        if let Some(name) = encoding.as_string() {
            text.push("Unknown encoding: ");
            return text.push_js(cx, name);
        }
        let f = cx.new_builtin_closure(format, "format", 0, Local::undefined());
        let pattern = cx.new_string("Unknown encoding: %s")?;
        let shown = cx.call(f, Local::undefined(), &[pattern.into(), encoding])?;
        text.push_value(cx, shown)
    };
    match fill() {
        Ok(()) => errors::throw(cx, Code::UnknownEncoding, text),
        Err(t) => t,
    }
}

/// The error of node's C++ for a value that is no string.
#[cold]
#[inline(never)]
pub(super) fn not_a_string(cx: &mut Cx<'_>) -> Throw {
    let message = "argument must be a string";
    throw_code(cx, ErrorKind::TypeError, message, "ERR_INVALID_ARG_TYPE")
}

// ---- checks --------------------------------------------------------------------------------------

/// The number `n` as JS writes it.
pub(super) fn digits(cx: &mut Cx<'_>, n: f64) -> JsResult<String> {
    cx.to_rust_string(Local::number(n))
}

/// node's `validateNumber(v, name, 0, max)`.
#[inline]
pub(super) fn number<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    max: Option<f64>,
) -> JsResult<f64> {
    match v.as_number() {
        Some(n) if (0.0..=max.unwrap_or(f64::INFINITY)).contains(&n) => Ok(n),
        Some(_) => {
            let mut range = ">= 0".to_owned();
            if let Some(max) = max {
                range = format!("{range} && <= {}", digits(cx, max)?);
            }
            Err(out_of_range(cx, name, &range, v))
        }
        None => Err(invalid_type(cx, name, &["number"], v)),
    }
}

/// The size of a new Buffer.
#[inline]
pub(super) fn size<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    number(cx, v, "size", Some(MAX_LENGTH))
}

/// node's `validateInteger(v, name, 0, max)`.
#[inline]
pub(super) fn whole<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, max: f64) -> JsResult<f64> {
    match v.as_number() {
        Some(n) if !n.is_finite() || n.trunc() != n => Err(out_of_range(cx, name, "an integer", v)),
        _ => number(cx, v, name, Some(max)),
    }
}

/// node's `validateOffset(v, name, 0, length)` with the `length` of a value of the program: undefined is
/// the default limit, and one that is no number refuses nothing. Only a whole number is compared with it.
pub(super) fn whole_to<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    length: Local<'s>,
) -> JsResult<f64> {
    let Some(n) = v.as_number().filter(|n| n.is_finite() && n.trunc() == *n) else {
        return whole(cx, v, name, MAX_LENGTH);
    };
    if length.is_undefined() {
        return whole(cx, v, name, MAX_LENGTH);
    }
    if n >= 0.0 {
        let most = compared(cx, length)?;
        if n <= most || most.is_nan() {
            return Ok(n);
        }
    }
    let range = format!(">= 0 && <= {}", cx.to_rust_string(length)?);
    Err(out_of_range(cx, name, &range, v))
}

/// `v` as a side of `<` whose other side is a number: ToPrimitive, then the Number of it (a BigInt as the
/// nearest double: the other side is a length below 2^53). NaN: each compare is false.
#[inline]
pub(in crate::node) fn compared<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let v = cx.to_primitive(v, ToPrimitiveHint::Number)?;
    if cx.is_bigint(v) {
        return Ok(cx.bigint_to_number(v));
    }
    cx.to_number(v)
}

/// `Math.trunc(v)`.
#[inline]
pub(super) fn trunc<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    Ok(cx.to_number(v)?.trunc())
}

/// node's `getEncodingOps(v)`, which adds `''` to `v` first: `None` for a text that names no encoding.
#[inline]
pub(super) fn encoding_ops<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Enc>> {
    if v.is_string() {
        return name_enc(cx, v);
    }
    let v = cx.to_primitive(v, ToPrimitiveHint::Default)?;
    let text = cx.to_string(v)?;
    name_enc(cx, text.into())
}

/// The encoding that `v` names, else `ERR_UNKNOWN_ENCODING`.
#[inline]
pub(super) fn known_encoding<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Enc> {
    match encoding_ops(cx, v)? {
        Some(enc) => Ok(enc),
        None => Err(unknown_encoding(cx, v)),
    }
}

/// node's `normalizeEncoding` (lib/internal/util.js 258-315): undefined, null and `''` are utf8, `None`
/// for no name. It asks an object for its `length` first.
pub(in crate::node) fn normalized<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Enc>> {
    if v.is_undefined_or_null() {
        return Ok(Some(Enc::Utf8));
    }
    if let Some(s) = v.as_string() {
        if cx.string_len(s) == 0 {
            return Ok(Some(Enc::Utf8));
        }
        return name_enc(cx, v);
    }
    let len = cx.get_v(v, "length")?;
    match len.as_number() {
        Some(n) if (3.0..=9.0).contains(&n) && n.trunc() == n => {
            let text = cx.to_string(v)?;
            if cx.string_len(text) as f64 != n {
                return Ok(None);
            }
            name_enc(cx, text.into())
        }
        _ => Ok(None),
    }
}

/// node's `isUint8Array(v)`, else `ERR_INVALID_ARG_TYPE` for `name`.
#[inline]
pub(super) fn uint8<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    match cx.typed_array_element(v) {
        Some(UINT8) => Ok(()),
        _ => Err(invalid_type(cx, name, &["Buffer", "Uint8Array"], v)),
    }
}

#[cfg(test)]
mod tests {
    use ep9_vm::{Isolate, IsolateConfig};

    use super::*;

    /// A name or a number that is not right costs time or a method and changes no result, so no program sees it.
    #[test]
    fn the_functions_of_the_engine_are_found() {
        for name in ["set", "fill", "subarray"] {
            assert!(host_of(IntrinsicId::TypedArrayPrototype, name).is_some());
        }
        assert!(host_of(IntrinsicId::TypedArrayPrototype, "no").is_none());
        let config = IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        };
        let found = Isolate::new(config)
            .map(|mut iso| iso.with_cx(|cx| Ok(engine_reads(cx)?.map(|v| v.is_callable()))));
        assert!(matches!(found, Ok(Ok([true, true]))));
    }
}
