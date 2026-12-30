//! The errors of the host classes of this folder, in node's form, and the parts of `util.inspect` that
//! they share (a port of the parts of node v24.22.1's `lib/internal/errors.js` and
//! `lib/internal/util.js` that the classes use, MIT).
//!
//! ```text
//!  node's JS part    e ─► the prototype of the code (`crate::node::errors`) ─► TypeError.prototype
//!                    own keys: stack, message, code     the message is a text of node's table
//!                              stack, code, .., message a function of the table makes the message
//!                    the head of the stack: TypeError [ERR_X]: message
//!  node's C++ part   e ─► TypeError.prototype; stack, message, then `code` by a [[Set]]
//! ```
//!
//! A message is a list of code units: a text of a program can have a lone surrogate.

use ep9_vm::{Cx, HostKey, JsObject, JsResult, JsonText, Local, PropertyDescriptor, Throw};

use crate::node::errors::new_error;
pub(super) use crate::node::errors::{Code, invalid_this};
use crate::node::inspect;

pub(super) const BAD_ARG: &str = "ERR_INVALID_ARG_TYPE";
pub(super) const INVALID_URL: &str = "ERR_INVALID_URL";

/// V8's text for an operator with a Number and a BigInt.
pub(super) const MIXED_BIGINT: &str = "Cannot mix BigInt and other types, use explicit conversions";

/// The key of the custom form of `util.inspect`.
pub(super) const INSPECT: HostKey = HostKey::For("nodejs.util.inspect.custom");

// ---- texts --------------------------------------------------------------------------------------

pub(super) fn push(out: &mut Vec<u16>, text: &str) {
    out.extend(text.encode_utf16());
}

/// Appends `ToString(v)`.
pub(super) fn push_value<'s>(
    cx: &mut Cx<'s>,
    out: &mut Vec<u16>,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let s = cx.to_string(v.into())?;
    let len = cx.string_len(s);
    let flat = cx.flatten(s)?;
    cx.push_code_units(flat, 0, len, out);
    Ok(())
}

pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Appends node's text of the type of a value that a check refused (`determineSpecificType`), with its
/// reads: `constructor`, then its `name`, each one time.
fn push_type<'s>(cx: &mut Cx<'s>, out: &mut Vec<u16>, v: Local<'s>) -> JsResult<()> {
    if v.is_undefined_or_null() {
        push(out, if v.is_null() { "null" } else { "undefined" });
        return Ok(());
    }
    let ty = cx.type_of(v);
    match ty {
        "function" => {
            let name = cx.get_v(v, "name")?;
            push(out, "function ");
            push_value(cx, out, name)
        }
        "object" => {
            let class = cx.get_v(v, "constructor")?;
            let name = match class.is_undefined_or_null() {
                true => Local::undefined(),
                false => cx.get_v(class, "name")?,
            };
            match name.as_string() {
                Some(text) if cx.string_len(text) > 0 => {
                    push(out, "an instance of ");
                    push_value(cx, out, name)
                }
                _ => {
                    let text = inspect::inspect(cx, v, -1)?;
                    push(out, &text);
                    Ok(())
                }
            }
        }
        "string" => {
            let mut text = Vec::new();
            push_value(cx, &mut text, v)?;
            if text.len() > 28 {
                text.truncate(25);
                push(&mut text, "...");
            }
            push(out, "type string (");
            if text.contains(&u16::from(b'\'')) {
                let s = cx.new_string_utf16(&text)?;
                let flat = cx.flatten(s)?;
                let mut quoted = JsonText::new();
                cx.json_quote_into(flat, &mut quoted);
                let quoted = cx.json_text_finish(quoted)?;
                push_value(cx, out, quoted)?;
            } else {
                push(out, "'");
                out.append(&mut text);
                push(out, "'");
            }
            push(out, ")");
            Ok(())
        }
        _ => {
            push(out, &format!("type {ty} ("));
            match (v.as_symbol(), v.as_number()) {
                (Some(symbol), _) => {
                    let text = cx.descriptive_string(symbol)?;
                    push_value(cx, out, text)?;
                }
                (_, Some(n)) if n == 0.0 && n.is_sign_negative() => push(out, "-0"),
                _ => push_value(cx, out, v)?,
            }
            push(out, if ty == "bigint" { "n)" } else { ")" });
            Ok(())
        }
    }
}

/// The steps of `Array.prototype.push`.
pub(super) fn push_items<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    items: &[Local<'s>],
) -> JsResult<u64> {
    let n = match cx.array_length(list) {
        Some(n) => n,
        None => {
            let length = cx.get(list, "length")?;
            cx.to_length(length)?
        }
    };
    let end = n + items.len() as u64;
    if end >= 1 << 53 {
        return Err(cx.throw_type_error(&format!(
            "Pushing {} elements on an array-like of length {n} is disallowed, as the total surpasses \
             2**53-1",
            items.len()
        )));
    }
    for (i, &v) in (n..).zip(items) {
        cx.set_index(list, i, v, true)?;
    }
    if !cx.array_length_is(list, end) {
        cx.set(list, "length", Local::number(end as f64), true)?;
    }
    Ok(end)
}

// ---- the errors of node's JS part ----------------------------------------------------------------

/// Throws the error of `code` with `message`. `fields`: what the function that makes the message writes
/// to the error before it (`input`, `base`), each by a `[[Set]]`.
#[cold]
#[inline(never)]
pub(super) fn coded<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    message: &[u16],
    fields: &[(&'static str, Local<'s>)],
) -> Throw {
    match new_coded(cx, code, message, fields) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

fn new_coded<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    message: &[u16],
    fields: &[(&'static str, Local<'s>)],
) -> JsResult<Local<'s, JsObject>> {
    let message = cx.new_string_utf16(message)?;
    let e = new_error(cx, code, message)?;
    if !fields.is_empty() {
        // (own keys: stack, code, the fields, message)
        cx.delete(e, "message")?;
        for &(key, v) in fields {
            cx.put(e, key, v)?;
        }
        let hidden = PropertyDescriptor::data(message.into(), true, false, true);
        cx.define_property_or_throw(e, "message", hidden)?;
    }
    Ok(e)
}

/// [`coded`] with a plain text.
pub(super) fn plain(cx: &mut Cx<'_>, code: Code, message: &str) -> Throw {
    coded(cx, code, &units(message), &[])
}

/// node's `ERR_MISSING_ARGS`; `what` as `"url" argument`.
#[cold]
pub(super) fn missing_args(cx: &mut Cx<'_>, what: &str) -> Throw {
    let text = format!("The {what} must be specified");
    plain(cx, Code::MissingArgs, &text)
}

/// node's `ERR_INVALID_ARG_TYPE`: the argument `name` is not `v`, but one of the types, or an instance of
/// one of the classes, in `of`.
#[cold]
pub(super) fn bad_arg<'s>(cx: &mut Cx<'s>, name: &str, of: [&[&str]; 2], v: Local<'s>) -> Throw {
    let mut text = units(&format!("The \"{name}\" argument must be "));
    match push_expected(cx, &mut text, of).and_then(|()| push_type(cx, &mut text, v)) {
        Ok(()) => coded(cx, Code::InvalidArgType, &text, &[]),
        Err(t) => t,
    }
}

fn push_expected(
    cx: &mut Cx<'_>,
    out: &mut Vec<u16>,
    [types, classes]: [&[&str]; 2],
) -> JsResult<()> {
    // node pushes the words to new Arrays and reads them back: an index accessor of a prototype sees it.
    let mut lists = [cx.new_array(); 2];
    lists[1] = cx.new_array();
    for (list, words) in lists.into_iter().zip([types, classes]) {
        for &word in words {
            let word = cx.new_string(word)?;
            push_items(cx, list.into(), &[word.into()])?;
        }
    }
    let of_type = match types {
        [_, _, ..] => "one of type ",
        _ => "of type ",
    };
    let mut is_first = true;
    for (list, before) in lists.into_iter().zip([of_type, "an instance of "]) {
        for i in 0..cx.array_length(list).unwrap_or(0) {
            if !core::mem::take(&mut is_first) {
                push(out, " or ");
            }
            if i == 0 {
                push(out, before);
            }
            let word = cx.get_index(list, i)?;
            push_value(cx, out, word)?;
        }
    }
    push(out, ". Received ");
    Ok(())
}

pub(super) fn no_new(cx: &mut Cx<'_>, name: &str) -> Throw {
    cx.throw_type_error(&format!(
        "Class constructor {name} cannot be invoked without 'new'"
    ))
}

// ---- the errors of node's C++ part ----------------------------------------------------------------

/// An error of node's C++ bindings (`THROW_ERR_*`, `ThrowInvalidURL`): a plain TypeError whose `code`
/// and `fields` are set, with no throw when one cannot be set: a setter of the prototype runs.
#[cold]
#[inline(never)]
pub(super) fn binding_error<'s>(
    cx: &mut Cx<'s>,
    message: &str,
    code: &str,
    fields: &[(&'static str, Local<'s>)],
) -> Throw {
    match new_binding_error(cx, message, code, fields) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

fn new_binding_error<'s>(
    cx: &mut Cx<'s>,
    message: &str,
    code: &str,
    fields: &[(&'static str, Local<'s>)],
) -> JsResult<Local<'s>> {
    let t = cx.throw_type_error(message);
    let e = cx.catch_exception(t)?;
    if let Some(o) = e.as_object() {
        let code = cx.new_string(code)?;
        cx.set(o, "code", code, false)?;
        for &(key, v) in fields {
            cx.set(o, key, v, false)?;
        }
    }
    Ok(e)
}

// ---- util.inspect ---------------------------------------------------------------------------------

/// Whether the depth that `util.inspect` gives to a custom form is used up.
pub(super) fn too_deep(depth: Local<'_>) -> bool {
    depth.as_number().is_some_and(|d| d < 0.0)
}

/// node's `getConstructorOf`: the first `constructor` on the prototype chain of `this` that is a data
/// property with a named function.
pub(super) fn constructor_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Option<Local<'s>>> {
    // (`while (obj)`: a primitive has the properties of its wrapper)
    let mut at = match cx.to_boolean(this) {
        true => cx.to_object(this)?.into(),
        false => Local::undefined(),
    };
    let mut hops = 0;
    while let Some(o) = at.as_object() {
        let own = cx.get_own_property(o, "constructor")?;
        if let Some(f) = own.and_then(|own| own.value)
            && f.is_callable()
        {
            let name = cx.get_v(f, "name")?;
            if name.as_string().is_none_or(|name| cx.string_len(name) > 0) {
                return Ok(Some(f));
            }
        }
        at = cx.prototype_walk_step(o, &mut hops)?;
    }
    Ok(None)
}
