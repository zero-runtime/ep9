//! The argument checks of node's `lib/internal/validators.js` (v24.22.1): functions for the Rust
//! of the runtime and their host-function wrappers on `ep9:errors` / `ep9:uv`. MIT (THIRD-PARTY-LICENSE, "Node.js").
//!
//! A check that holds makes nothing: the name of the argument becomes a text only for an error.

use ep9_vm::{Args, Cx, HostFn, JsArray, JsObject, JsResult, Local, Throw};

use super::{Word, invalid_arg_type, invalid_arg_value, invalid_this, out_of_range};

/// The name of an argument, as it came.
#[derive(Clone, Copy)]
pub(crate) enum Name<'a, 's> {
    Text(&'a str),
    Js(Local<'s>),
}

impl<'a, 's> From<&'a str> for Name<'a, 's> {
    fn from(name: &'a str) -> Self {
        Name::Text(name)
    }
}

impl<'a, 's> Name<'a, 's> {
    fn word(self, cx: &mut Cx<'s>) -> JsResult<Word<'a>> {
        match self {
            Name::Text(name) => Ok(name.into()),
            Name::Js(name) => Word::of(cx, name),
        }
    }

    /// Throws `ERR_INVALID_ARG_TYPE`: the argument must be one of `expected`, and is `v`.
    fn is_no(self, cx: &mut Cx<'s>, expected: &[&str], v: Local<'s>) -> Throw {
        let expected: Vec<Word<'_>> = expected.iter().map(|&e| e.into()).collect();
        match self.word(cx) {
            Ok(name) => invalid_arg_type(cx, &name, &expected, v),
            Err(t) => t,
        }
    }

    /// Throws `ERR_OUT_OF_RANGE`: the argument must be `range`, and is `v`.
    fn is_not_in(self, cx: &mut Cx<'s>, range: &str, v: Local<'s>) -> Throw {
        match self.word(cx) {
            Ok(name) => out_of_range(cx, &name, range, v),
            Err(t) => t,
        }
    }
}

/// `validateString`.
pub(crate) fn string<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    match v.is_string() {
        true => Ok(()),
        false => Err(name.is_no(cx, &["string"], v)),
    }
}

/// `validateBoolean`.
pub(crate) fn boolean<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    match v.as_bool() {
        Some(_) => Ok(()),
        None => Err(name.is_no(cx, &["boolean"], v)),
    }
}

/// `validateFunction`.
pub(crate) fn function<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    match v.is_callable() {
        true => Ok(()),
        false => Err(name.is_no(cx, &["Function"], v)),
    }
}

/// `validateArray` (with no least length).
pub(crate) fn array<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    match v.is_object() && cx.is_array_or_throw(v)? {
        true => Ok(()),
        false => Err(name.is_no(cx, &["Array"], v)),
    }
}

/// `validateBuffer`.
pub(crate) fn buffer<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    match super::super::process::is_view(cx, v) {
        true => Ok(()),
        false => Err(name.is_no(cx, &["Buffer", "TypedArray", "DataView"], v)),
    }
}

/// `${n}`.
fn digits(cx: &mut Cx<'_>, n: f64) -> JsResult<String> {
    cx.to_rust_string(Local::number(n))
}

/// `validateNumber`; `None`: no limit.
pub(crate) fn number<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
    min: Option<f64>,
    max: Option<f64>,
) -> JsResult<f64> {
    let Some(n) = v.as_number() else {
        return Err(name.is_no(cx, &["number"], v));
    };
    let is_in = min.is_none_or(|min| n >= min) && max.is_none_or(|max| n <= max);
    if is_in {
        return Ok(n);
    }
    let mut range = String::new();
    if let Some(min) = min {
        range += &format!(">= {}", digits(cx, min)?);
    }
    if let Some(max) = max {
        let and = if range.is_empty() { "" } else { " && " };
        range += &format!("{and}<= {}", digits(cx, max)?);
    }
    Err(name.is_not_in(cx, &range, v))
}

/// `validateFiniteNumber`: `None` for undefined and NaN, for which the caller has a value.
pub(crate) fn finite<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
) -> JsResult<Option<f64>> {
    match v.as_number() {
        Some(n) if n.is_finite() => Ok(Some(n)),
        Some(n) if n.is_nan() => Ok(None),
        Some(_) => Err(name.is_not_in(cx, "a finite number", v)),
        None if v.is_undefined() => Ok(None),
        None => Err(name.is_no(cx, &["number"], v)),
    }
}

/// `checkRangesOrGetDefault`: `None` for undefined and NaN.
pub(crate) fn range<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
    (lower, upper): (f64, f64),
) -> JsResult<Option<f64>> {
    let n = finite(cx, v, name)?;
    if n.is_some_and(|n| n < lower || n > upper) {
        let range = format!(">= {} and <= {}", digits(cx, lower)?, digits(cx, upper)?);
        return Err(name.is_not_in(cx, &range, v));
    }
    Ok(n)
}

/// The limits of `validateInteger`: the safe integers.
pub(crate) const SAFE: (f64, f64) = (-9_007_199_254_740_991.0, 9_007_199_254_740_991.0);
/// Those of `validateInt32`.
pub(crate) const INT32: (f64, f64) = (-2_147_483_648.0, 2_147_483_647.0);
/// Those of `validateUint32`.
pub(crate) const UINT32: (f64, f64) = (0.0, 4_294_967_295.0);

/// `validateInteger`, `validateInt32` and `validateUint32`: a whole number of these limits.
pub(crate) fn integer<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
    (min, max): (f64, f64),
) -> JsResult<f64> {
    let Some(n) = v.as_number() else {
        return Err(name.is_no(cx, &["number"], v));
    };
    if !n.is_finite() || n.trunc() != n {
        return Err(name.is_not_in(cx, "an integer", v));
    }
    if n < min || n > max {
        let range = format!(">= {} && <= {}", digits(cx, min)?, digits(cx, max)?);
        return Err(name.is_not_in(cx, &range, v));
    }
    Ok(n)
}

/// What `validateObject` takes beside a plain object (its bits `kValidateObjectAllow..`).
pub(crate) const ALLOW_NULL: i32 = 1;
pub(crate) const ALLOW_ARRAY: i32 = 2;
pub(crate) const ALLOW_FUNCTION: i32 = 4;
/// `kValidateObjectAllowObjects`.
pub(super) const ALLOW_OBJECTS: i32 = ALLOW_ARRAY | ALLOW_FUNCTION;

/// `validateObject`.
pub(crate) fn object<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
    allow: i32,
) -> JsResult<()> {
    let is_in = if v.is_null() {
        allow & ALLOW_NULL != 0
    } else if v.is_callable() {
        allow & ALLOW_FUNCTION != 0
    } else {
        v.is_object() && (allow & ALLOW_ARRAY != 0 || !cx.is_array_or_throw(v)?)
    };
    match is_in {
        true => Ok(()),
        false => Err(name.is_no(cx, &["Object"], v)),
    }
}

/// `validateOneOf`.
pub(crate) fn one_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: Name<'_, 's>,
    allowed: Local<'s, JsArray>,
) -> JsResult<()> {
    let mut shown = String::from("must be one of: ");
    let mut i = 0;
    while let Some(one) = cx.dense_element(allowed, i) {
        if cx.is_strictly_equal(one, v) {
            return Ok(());
        }
        let quote = if one.is_string() { "'" } else { "" };
        let text = match one.as_symbol() {
            Some(symbol) => cx.descriptive_string(symbol)?.into(),
            None => one,
        };
        let text = cx.to_rust_string(text)?;
        let comma = if i > 0 { ", " } else { "" };
        shown.extend([comma, quote, &text, quote]);
        i += 1;
    }
    let name = name.word(cx)?;
    Err(invalid_arg_value(cx, &name, v, &(&*shown).into()))
}

/// `validateAbortSignal`: undefined, or an object with `aborted`.
pub(crate) fn abort_signal<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: Name<'_, 's>) -> JsResult<()> {
    let is_in = v.is_undefined()
        || match v.as_object() {
            Some(signal) if !v.is_callable() => cx.has_property(signal, "aborted")?,
            _ => false,
        };
    match is_in {
        true => Ok(()),
        false => Err(name.is_no(cx, &["AbortSignal"], v)),
    }
}

/// `validateThisInternalField`: the receiver of a method of `class` has the own property `key`.
fn this_field<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    key: Local<'s>,
    class: Local<'s>,
) -> JsResult<()> {
    if let Some(this) = this.as_object().filter(|_| !this.is_callable()) {
        let key = cx.to_property_key(key)?;
        if cx.has_own_property(this, key)? {
            return Ok(());
        }
    }
    let class = cx.to_rust_string(class)?;
    Err(invalid_this(cx, &class))
}

// ---- the host functions: (value, name, ..) ---------------------------------------------------------

macro_rules! host {
    ($($f:ident($cx:ident, $args:ident, $v:ident, $name:ident) $body:expr;)*) => {$(
        fn $f<'s>(
            $cx: &mut Cx<'s>,
            _this: Local<'s>,
            $args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let ($v, $name) = ($args.get(0), Name::Js($args.get(1)));
            $body?;
            Ok(Local::undefined())
        }
    )*};
}

/// `min` and `max` of the arguments 2 and 3: those of `limits` for undefined.
fn limits(args: &Args<'_>, limits: (f64, f64)) -> (f64, f64) {
    let min = args.get(2).as_number().unwrap_or(limits.0);
    (min, args.get(3).as_number().unwrap_or(limits.1))
}

host! {
    host_string(cx, args, v, name) string(cx, v, name);
    host_boolean(cx, args, v, name) boolean(cx, v, name);
    host_function(cx, args, v, name) function(cx, v, name);
    host_array(cx, args, v, name) array(cx, v, name);
    host_buffer(cx, args, v, name) buffer(cx, v, name);
    host_number(cx, args, v, name) number(cx, v, name, args.get(2).as_number(), args.get(3).as_number());
    host_integer(cx, args, v, name) integer(cx, v, name, limits(&args, SAFE));
    host_int32(cx, args, v, name) integer(cx, v, name, limits(&args, INT32));
    // (value, name, positive)
    host_uint32(cx, args, v, name) {
        let min = if cx.to_boolean(args.get(2)) { 1.0 } else { UINT32.0 };
        integer(cx, v, name, (min, UINT32.1))
    };
    host_object(cx, args, v, name) object(cx, v, name, args.get(2).as_number().map_or(0, |n| n as i32));
    host_one_of(cx, args, v, name) {
        let Some(allowed) = args.get(2).as_array() else {
            return Err(cx.throw_type_error("ep9_rt: validateOneOf with no list"));
        };
        one_of(cx, v, name, allowed)
    };
    host_abort_signal(cx, args, v, name) abort_signal(cx, v, name);
}

/// (object, fieldKey, className)
fn host_this_field<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    this_field(cx, args.get(0), args.get(1), args.get(2))?;
    Ok(Local::undefined())
}

/// The checks of the record `ep9:uv`.
pub(super) const OF_SYSTEM: [(&str, u32, HostFn); 2] = [
    ("validateInt32", 4, host_int32),
    ("validateNumber", 4, host_number),
];

/// The checks of the record `ep9:errors`.
pub(super) fn define<'s>(cx: &mut Cx<'s>, record: Local<'s, JsObject>) -> JsResult<()> {
    let table: [(&str, u32, HostFn); 13] = [
        ("validateAbortSignal", 2, host_abort_signal),
        ("validateArray", 2, host_array),
        ("validateBoolean", 2, host_boolean),
        ("validateBuffer", 2, host_buffer),
        ("validateFunction", 2, host_function),
        ("validateInt32", 4, host_int32),
        ("validateInteger", 4, host_integer),
        ("validateNumber", 4, host_number),
        ("validateObject", 3, host_object),
        ("validateOneOf", 3, host_one_of),
        ("validateString", 2, host_string),
        ("validateThisInternalField", 3, host_this_field),
        ("validateUint32", 3, host_uint32),
    ];
    super::define_functions(cx, record, &table)
}
