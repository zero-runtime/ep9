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
// Ported for ep9 from Node.js lib/internal/assert/assertion_error.js (v24.22.1).

//! `AssertionError` class, diff formatting, error copying, color state, and custom inspection.

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local,
    PropertyDescriptor,
};

use super::diff::{
    Colors, myers_diff_lines, myers_diff_units, print_myers_diff, print_simple_myers_diff,
};
use super::source::is_error_stack_trace_limit_writable;
use super::{Data, Item};
use crate::keep;
use crate::node::errors::{self, Text};
use crate::node::inspect::{self, Options};
use crate::node::{get, shared};

const MAX_SHORT_STRING_LENGTH: isize = 12;
const MAX_LONG_STRING_LENGTH: usize = 512;

type Line<'a> = &'a str;

/// Joins slices into a single `String` without `core::fmt` formatting machinery.
pub(super) fn join_parts(parts: &[&str]) -> String {
    let cap: usize = parts.iter().map(|s| s.len()).sum();
    let mut out = String::with_capacity(cap);
    for &p in parts {
        out.push_str(p);
    }
    out
}

/// Primordial `String(value)` (§22.1.1.1): formats Symbols via `SymbolDescriptiveString` instead
/// of throwing `TypeError` as abstract `ToString` does.
pub(super) fn string_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    match v.as_symbol() {
        Some(sym) => cx.descriptive_string(sym),
        None => cx.to_string(v),
    }
}

/// Readable operator descriptions (`kReadableOperator`).
fn readable_operator(op: &str) -> Option<&'static str> {
    Some(match op {
        "deepStrictEqual" => "Expected values to be strictly deep-equal:",
        "partialDeepStrictEqual" => "Expected values to be partially and strictly deep-equal:",
        "strictEqual" => "Expected values to be strictly equal:",
        "strictEqualObject" => "Expected \"actual\" to be reference-equal to \"expected\":",
        "deepEqual" => "Expected values to be loosely deep-equal:",
        "notDeepStrictEqual" => "Expected \"actual\" not to be strictly deep-equal to:",
        "notStrictEqual" => "Expected \"actual\" to be strictly unequal to:",
        "notStrictEqualObject" => "Expected \"actual\" not to be reference-equal to \"expected\":",
        "notDeepEqual" => "Expected \"actual\" not to be loosely deep-equal to:",
        "notIdentical" => "Values have same structure but are not reference-equal:",
        "notDeepEqualUnequal" => "Expected values not to be loosely deep-equal:",
        _ => return None,
    })
}

fn is_method_with_custom_message_diff(op: &str) -> bool {
    matches!(
        op,
        "deepStrictEqual" | "strictEqual" | "partialDeepStrictEqual"
    )
}

/// Host table of `class AssertionError extends Error`.
pub(super) fn table(t: &mut HostTable) {
    t.file("node:internal/assert/assertion_error");
    t.class("AssertionError", 1, constructor);
    t.method("toString", 0, to_string);
    t.method(
        HostKey::For("nodejs.util.inspect.custom"),
        2,
        custom_inspect,
    );
}

// ---- color state (lazy wrt node:process) ----------------------------------------------------------

fn force_color_allows(val: &str) -> bool {
    matches!(val, "" | "1" | "true" | "2" | "3")
}

/// Refreshes `colors.hasColors` in `data`. Avoids eagerly loading `node:process` when it is not
/// loaded yet on the main thread and stderr is not a terminal.
pub(super) fn refresh_colors<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Colors> {
    let k = data.keep(cx)?;
    let is_worker = shared(cx)?.workers.is_worker();
    let loaded_process = keep::mods_get(cx, k, "node:process")?;
    let on = if let Some(process) = loaded_process {
        should_colorize_from_process(cx, process)?
    } else if is_worker {
        let process = get(cx, k, "node:process")?;
        should_colorize_from_process(cx, process)?
    } else if let Some(val) = std::env::var_os("FORCE_COLOR") {
        val.to_str().is_some_and(force_color_allows)
    } else if ep9_os::fd_kind(2) == ep9_os::FdKind::Tty {
        let process = get(cx, k, "node:process")?;
        should_colorize_from_process(cx, process)?
    } else {
        false
    };
    data.set(cx, Item::HasColors, Local::boolean(on));
    Ok(Colors { has_colors: on })
}

fn should_colorize_from_process<'s>(cx: &mut Cx<'s>, process: Local<'s>) -> JsResult<bool> {
    let env = cx.get_v(process, "env")?;
    let fc = cx.get_v(env, "FORCE_COLOR")?;
    if !fc.is_undefined() {
        return Ok(fc
            .as_string()
            .and_then(|s| cx.to_rust_string(s).ok())
            .is_some_and(|s| force_color_allows(&s)));
    }
    let stderr = cx.get_v(process, "stderr")?;
    if stderr.is_undefined_or_null() {
        return Ok(false);
    }
    let is_tty = cx.get_v(stderr, "isTTY")?;
    if !cx.to_boolean(is_tty) {
        return Ok(false);
    }
    let get_depth = cx.get_v(stderr, "getColorDepth")?;
    if get_depth.is_callable() {
        let depth = cx.call(get_depth, stderr, &[])?;
        return Ok(cx.to_number(depth)? > 2.0);
    }
    Ok(true)
}

fn current_colors(cx: &Cx<'_>, data: Data<'_>) -> Colors {
    Colors {
        has_colors: data.get(cx, Item::HasColors).as_bool() == Some(true),
    }
}

/// Terminal width for `getStackedDiff` (`process.stderr.isTTY ? process.stderr.columns : 80`).
fn terminal_columns<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<f64> {
    let k = data.keep(cx)?;
    let process = match keep::mods_get(cx, k, "node:process")? {
        Some(p) => p,
        None => {
            if !shared(cx)?.workers.is_worker() && ep9_os::fd_kind(2) != ep9_os::FdKind::Tty {
                return Ok(80.0);
            }
            get(cx, k, "node:process")?
        }
    };
    let stderr = cx.get_v(process, "stderr")?;
    let is_tty = cx.get_v(stderr, "isTTY")?;
    if cx.to_boolean(is_tty) {
        let cols = cx.get_v(stderr, "columns")?;
        cx.to_number(cols)
    } else {
        Ok(80.0)
    }
}

// ---- helpers --------------------------------------------------------------------------------------

#[cold]
#[inline(never)]
fn copy_error<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    source: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    cx.check_native_stack()?;
    cx.poll_interrupt()?;
    let proto = cx.get_prototype_of(source)?;
    let target = cx.new_object_with_proto(proto);
    assign_into(cx, target, source)?;
    let msg = cx.get(source, "message")?;
    cx.define_property_or_throw(
        target,
        "message",
        PropertyDescriptor {
            value: Some(msg),
            ..PropertyDescriptor::default()
        },
    )?;
    if cx.has_own_property(source, "cause")? {
        let mut cause = cx.get(source, "cause")?;
        if data.is_error(cx, cause)?
            && let Some(c_obj) = cause.as_object()
        {
            cause = copy_error(cx, data, c_obj)?.into();
        }
        cx.define_property_or_throw(
            target,
            "cause",
            PropertyDescriptor {
                value: Some(cause),
                ..PropertyDescriptor::default()
            },
        )?;
    }
    Ok(target)
}

/// `Object.assign(target, source)`.
pub(super) fn assign_into<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s, JsObject>,
    source: Local<'s, JsObject>,
) -> JsResult<()> {
    if cx.assign_own(target, source)? {
        return Ok(());
    }
    let keys = cx.own_property_keys(source)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(k)?;
        if cx
            .get_own_property(source, pk)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            let v = cx.get(source, pk)?;
            cx.put(target, pk, v)?;
        }
    }
    Ok(())
}

/// `inspectValue(val)` using Node's exact options object.
#[cold]
#[inline(never)]
fn inspect_value<'s>(cx: &mut Cx<'s>, data: Data<'s>, val: Local<'s>) -> JsResult<String> {
    let opts_obj = data.inspect_options(cx)?;
    let opts = Options::from_call(
        cx,
        2,
        opts_obj.into(),
        Local::undefined(),
        Local::undefined(),
    )?;
    inspect::inspect_with(cx, val, &opts)
}

fn check_operator<'s>(actual: Local<'s>, expected: Local<'s>, operator: &'s str) -> &'s str {
    if operator == "strictEqual" {
        let both_obj = actual.is_object()
            && !actual.is_callable()
            && expected.is_object()
            && !expected.is_callable();
        let both_fn = actual.is_callable() && expected.is_callable();
        if both_obj || both_fn {
            return "strictEqualObject";
        }
    }
    operator
}

fn is_simple_diff(
    actual: Local<'_>,
    split_actual: &[&str],
    expected: Local<'_>,
    split_expected: &[&str],
) -> bool {
    if split_actual.len() > 1 || split_expected.len() > 1 {
        return false;
    }
    !actual.is_object() || actual.is_callable() || !expected.is_object() || expected.is_callable()
}

#[cold]
#[inline(never)]
fn get_colored_myers_diff<'s>(
    cx: &mut Cx<'s>,
    actual: &str,
    expected: &str,
    colors: Colors,
) -> JsResult<(Vec<u16>, String)> {
    let header = join_parts(&[
        colors.green(),
        "actual",
        colors.white(),
        " ",
        colors.red(),
        "expected",
        colors.white(),
    ]);
    let a_units = actual.encode_utf16().collect::<Vec<u16>>();
    let e_units = expected.encode_utf16().collect::<Vec<u16>>();
    let diff = myers_diff_units(cx, &a_units, &e_units)?;
    let message = print_simple_myers_diff(cx, &a_units, &e_units, &diff, colors)?;
    Ok((message, header))
}

#[cold]
#[inline(never)]
fn get_stacked_diff<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    actual: &str,
    expected: &str,
    colors: Colors,
) -> JsResult<String> {
    let mut message = join_parts(&[
        "\n",
        colors.green(),
        "+",
        colors.white(),
        " ",
        actual,
        "\n",
        colors.red(),
        "- ",
        colors.white(),
        expected,
    ]);
    let a_units = actual.encode_utf16().collect::<Vec<u16>>();
    let e_units = expected.encode_utf16().collect::<Vec<u16>>();
    let strings_len = (a_units.len() + e_units.len()) as f64;
    let max_term_len = terminal_columns(cx, data)?;
    if strings_len <= max_term_len {
        let mut indicator_idx: Option<usize> = None;
        for (i, &au) in a_units.iter().enumerate() {
            if e_units.get(i).copied() != Some(au) {
                if i >= 3 {
                    indicator_idx = Some(i);
                }
                break;
            }
        }
        if let Some(idx) = indicator_idx {
            message.push('\n');
            for _ in 0..(idx + 2) {
                message.push(' ');
            }
            message.push('^');
        }
    }
    Ok(message)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn create_err_diff<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    actual: Local<'s>,
    expected: Local<'s>,
    operator: &str,
    custom_message: Option<Local<'s>>,
    diff_is_full: bool,
) -> JsResult<Local<'s, JsString>> {
    let mut op = check_operator(actual, expected, operator);
    let colors = current_colors(cx, data);

    let mut skipped = false;
    let inspected_actual = inspect_value(cx, data, actual)?;
    let inspected_expected = inspect_value(cx, data, expected)?;
    let split_actual = inspected_actual.split('\n').collect::<Vec<Line<'_>>>();
    let split_expected = inspected_expected.split('\n').collect::<Vec<Line<'_>>>();
    let show_simple = is_simple_diff(actual, &split_actual, expected, &split_expected);
    let mut header = join_parts(&[
        colors.green(),
        "+ actual",
        colors.white(),
        " ",
        colors.red(),
        "- expected",
        colors.white(),
    ]);

    enum Body {
        Str(String),
        Units(Vec<u16>),
    }

    let body = if show_simple {
        let a0 = split_actual.first().copied().unwrap_or("");
        let e0 = split_expected.first().copied().unwrap_or("");
        let mut strings_len = (a0.encode_utf16().count() + e0.encode_utf16().count()) as isize;
        if actual.is_string() {
            strings_len -= 2;
        }
        if expected.is_string() {
            strings_len -= 2;
        }
        let both_zero = actual.as_number() == Some(0.0) && expected.as_number() == Some(0.0);
        if strings_len <= MAX_SHORT_STRING_LENGTH && !both_zero {
            header.clear();
            Body::Str(join_parts(&[a0, " !== ", e0]))
        } else if actual.is_string() && expected.is_string() && colors.has_colors {
            let (units, h) = get_colored_myers_diff(cx, a0, e0, colors)?;
            header = h;
            Body::Units(units)
        } else {
            let msg = get_stacked_diff(cx, data, a0, e0, colors)?;
            Body::Str(msg)
        }
    } else if inspected_actual == inspected_expected {
        op = "notIdentical";
        header.clear();
        if split_actual.len() > 50 && !diff_is_full {
            let head = split_actual.get(..50).unwrap_or(&split_actual).join("\n");
            skipped = true;
            Body::Str(join_parts(&[&head, "\n...}"]))
        } else {
            Body::Str(inspected_actual)
        }
    } else {
        let check_comma = actual.is_object() && !actual.is_callable();
        let diff = myers_diff_lines(cx, &split_actual, &split_expected, check_comma)?;
        let (msg, myers_skipped) = print_myers_diff(
            cx,
            &split_actual,
            &split_expected,
            check_comma,
            &diff,
            op,
            colors,
        )?;
        if op == "partialDeepStrictEqual" {
            let prefix = if colors.has_colors { "" } else { "+ " };
            header = join_parts(&[
                colors.gray(),
                prefix,
                "actual",
                colors.white(),
                " ",
                colors.red(),
                "- expected",
                colors.white(),
            ]);
        }
        if myers_skipped {
            skipped = true;
        }
        Body::Str(msg)
    };

    let mut out = Text::new();
    match custom_message {
        Some(m) if cx.to_boolean(m) => out.push_value(cx, m)?,
        _ => {
            if let Some(readable) = readable_operator(op) {
                out.push(readable);
            } else {
                out.push("undefined");
            }
        }
    }
    out.push("\n");
    out.push(&header);
    if skipped {
        out.push("\n... Skipped lines");
    }
    out.push("\n");
    match body {
        Body::Str(s) => out.push(&s),
        Body::Units(u) => out.push_units(&u),
    }
    out.push("\n");
    out.finish(cx)
}

/// UTF-16 slice `0..limit` + `"..."` if length exceeds `max_len`.
fn slice_utf16_head(s: &str, max_len: usize, keep_len: usize) -> Option<Vec<u16>> {
    let units = s.encode_utf16().collect::<Vec<u16>>();
    if units.len() <= max_len {
        return None;
    }
    let mut out: Vec<u16> = Vec::<u16>::with_capacity(keep_len + 3);
    if let Some(head) = units.get(..keep_len) {
        out.extend_from_slice(head);
    }
    out.extend([u16::from(b'.'); 3]);
    Some(out)
}

/// `addEllipsis(string)` — matches Node 24.22.1 verbatim (including `string.slice(512)` from 512
/// to end when a single-line or <= 10-line string exceeds 512 UTF-16 code units).
#[cold]
#[inline(never)]
fn add_ellipsis<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Local<'s, JsString>> {
    let len = cx.string_len(s);
    let flat = cx.flatten(s)?;
    let mut units: Vec<u16> = Vec::<u16>::with_capacity(len);
    cx.push_code_units(flat, 0, len, &mut units);

    let mut nl_count = 0usize;
    let mut tenth_nl: Option<usize> = None;
    for (idx, &u) in units.iter().enumerate() {
        if u == u16::from(b'\n') {
            nl_count += 1;
            if nl_count == 10 {
                tenth_nl = Some(idx);
                break;
            }
        }
    }
    if let Some(end) = tenth_nl {
        // `string.split('\n', 11).length > 10` iff there are at least 10 '\n' characters.
        let mut out: Vec<u16> = Vec::<u16>::with_capacity(end + 4);
        if let Some(head) = units.get(..end) {
            out.extend_from_slice(head);
        }
        out.extend("\n...".encode_utf16());
        return cx.new_string_utf16(&out);
    }
    if units.len() > MAX_LONG_STRING_LENGTH {
        let tail = units.get(MAX_LONG_STRING_LENGTH..).unwrap_or(&[]);
        let mut out: Vec<u16> = Vec::<u16>::with_capacity(tail.len() + 3);
        out.extend_from_slice(tail);
        out.extend([u16::from(b'.'); 3]);
        return cx.new_string_utf16(&out);
    }
    Ok(s)
}

// ---- AssertionError constructor & methods ---------------------------------------------------------

#[cold]
#[inline(never)]
fn constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(
            cx.throw_type_error("Class constructor AssertionError cannot be invoked without 'new'")
        );
    }
    let Some(data) = Data::of(cx, &args) else {
        return Err(cx.throw_type_error("ep9_rt: missing assert state"));
    };

    let options = args.get(0);
    let Some(opts_obj) = options.as_object().filter(|_| !options.is_callable()) else {
        return Err(errors::invalid_arg_type(
            cx,
            &"options".into(),
            &["Object".into()],
            options,
        ));
    };
    if cx.is_array_or_throw(options)? {
        return Err(errors::invalid_arg_type(
            cx,
            &"options".into(),
            &["Object".into()],
            options,
        ));
    }

    // Exact destructuring read order of Node's `AssertionError` constructor.
    let message = cx.get(opts_obj, "message")?;
    let operator = cx.get(opts_obj, "operator")?;
    let stack_start_fn = cx.get(opts_obj, "stackStartFn")?;
    let details = cx.get(opts_obj, "details")?;
    let stack_start_function = cx.get(opts_obj, "stackStartFunction")?;
    let diff_raw = cx.get(opts_obj, "diff")?;
    let diff: Local<'s> = if diff_raw.is_undefined() {
        cx.new_string("simple")?.into()
    } else {
        diff_raw
    };
    let mut actual = cx.get(opts_obj, "actual")?;
    let mut expected = cx.get(opts_obj, "expected")?;

    let diff_is_full = diff
        .as_string()
        .is_some_and(|s| cx.string_len(s) == 4 && cx.to_rust_string(s).is_ok_and(|t| t == "full"));
    let op_str = match operator.as_string() {
        Some(s) => Some(cx.to_rust_string(s)?),
        None => None,
    };

    let error_ctor = cx.intrinsic(IntrinsicId::Error);
    let limit = cx.get(error_ctor, "stackTraceLimit")?;
    if is_error_stack_trace_limit_writable(cx, error_ctor)? {
        cx.set(error_ctor, "stackTraceLimit", Local::int32(0), true)?;
    }

    let super_msg: Local<'s, JsString> = if !message.is_undefined_or_null() {
        if let Some(ref op) = op_str
            && is_method_with_custom_message_diff(op)
        {
            create_err_diff(cx, data, actual, expected, op, Some(message), diff_is_full)?
        } else {
            string_of(cx, message)?
        }
    } else {
        let colors = refresh_colors(cx, data)?;
        if actual.is_object()
            && !actual.is_callable()
            && expected.is_object()
            && !expected.is_callable()
            && let (Some(a_obj), Some(e_obj)) = (actual.as_object(), expected.as_object())
            && cx.has_property(a_obj, "stack")?
            && cx.instance_of(actual, error_ctor)?
            && cx.has_property(e_obj, "stack")?
            && cx.instance_of(expected, error_ctor)?
        {
            actual = copy_error(cx, data, a_obj)?.into();
            expected = copy_error(cx, data, e_obj)?.into();
        }

        if let Some(ref op) = op_str
            && is_method_with_custom_message_diff(op)
        {
            create_err_diff(cx, data, actual, expected, op, None, diff_is_full)?
        } else if matches!(
            op_str.as_deref(),
            Some("notDeepStrictEqual" | "notStrictEqual")
        ) {
            let op = op_str.as_deref().unwrap_or("");
            let mut base = readable_operator(op).unwrap_or("");
            let inspected = inspect_value(cx, data, actual)?;
            let mut lines = inspected.split('\n').collect::<Vec<Line<'_>>>();
            if op == "notStrictEqual" && actual.is_object() {
                base = readable_operator("notStrictEqualObject").unwrap_or(base);
            }
            let collapsed_line = join_parts(&[colors.blue(), "...", colors.white()]);
            if lines.len() > 50 && !diff_is_full {
                lines.truncate(47);
                if let Some(last) = lines.get_mut(46) {
                    *last = &collapsed_line;
                }
            }
            if lines.len() == 1 {
                let first = lines.first().copied().unwrap_or("");
                let sep = if first.encode_utf16().count() > 5 {
                    "\n\n"
                } else {
                    " "
                };
                cx.new_string(&join_parts(&[base, sep, first]))?
            } else {
                let joined = lines.join("\n");
                cx.new_string(&join_parts(&[base, "\n\n", &joined, "\n"]))?
            }
        } else {
            let res_str = inspect_value(cx, data, actual)?;
            let other_str = inspect_value(cx, data, expected)?;
            // Match Node's `kReadableOperator[operator]` property-key coercion before branch tests.
            if !operator.is_string() && !operator.is_symbol() {
                let _ = cx.to_property_key(operator)?;
            }
            let known_op = op_str.as_deref().and_then(readable_operator);
            if op_str.as_deref() == Some("notDeepEqual") && res_str == other_str {
                let full = join_parts(&[known_op.unwrap_or(""), "\n\n", &res_str]);
                if !diff_is_full && let Some(cut) = slice_utf16_head(&full, 1024, 1021) {
                    cx.new_string_utf16(&cut)?
                } else {
                    cx.new_string(&full)?
                }
            } else {
                let mut out = Text::new();
                if op_str.as_deref() == Some("deepEqual") {
                    out.push(known_op.unwrap_or(""));
                    out.push("\n\n");
                    push_cut_or_str(&mut out, &res_str, diff_is_full);
                    out.push("\n\nshould loosely deep-equal\n\n");
                    push_cut_or_str(&mut out, &other_str, diff_is_full);
                } else {
                    // Match Node's `kReadableOperator[`${operator}Unequal`]` coercion.
                    let is_not_deep_equal = match op_str.as_deref() {
                        Some(s) => s == "notDeepEqual",
                        None => {
                            let s = cx.to_string(operator)?;
                            cx.string_len(s) == 12 && cx.to_rust_string(s)? == "notDeepEqual"
                        }
                    };
                    if is_not_deep_equal {
                        out.push(readable_operator("notDeepEqualUnequal").unwrap_or(""));
                        out.push("\n\n");
                        push_cut_or_str(&mut out, &res_str, diff_is_full);
                        out.push("\n\nshould not loosely deep-equal\n\n");
                        push_cut_or_str(&mut out, &other_str, diff_is_full);
                    } else {
                        push_cut_or_str(&mut out, &res_str, diff_is_full);
                        out.push(" ");
                        out.push_value(cx, operator)?;
                        out.push(" ");
                        push_cut_or_str(&mut out, &other_str, diff_is_full);
                    }
                }
                out.finish(cx)?
            }
        }
    };

    let this = cx.construct_super(args.callee(), &[super_msg.into()], new_target)?;
    if is_error_stack_trace_limit_writable(cx, error_ctor)? {
        cx.set(error_ctor, "stackTraceLimit", limit, true)?;
    }

    cx.put(
        this,
        "generatedMessage",
        Local::boolean(!cx.to_boolean(message)),
    )?;
    let name_with_code = cx.new_string("AssertionError [ERR_ASSERTION]")?;
    cx.define_property_or_throw(
        this,
        "name",
        PropertyDescriptor::data(name_with_code.into(), true, false, true),
    )?;
    let code_str = cx.new_string("ERR_ASSERTION")?;
    cx.put(this, "code", code_str)?;

    if cx.to_boolean(details) {
        cx.put(this, "actual", Local::undefined())?;
        cx.put(this, "expected", Local::undefined())?;
        cx.put(this, "operator", Local::undefined())?;
        let mut i = 0u64;
        loop {
            cx.poll_interrupt()?;
            let raw_len = cx.get_v(details, "length")?;
            if !super::compare::js_less_than(cx, Local::number(i as f64), raw_len)? {
                break;
            }
            let idx = i.to_string();
            for (prop, prefix) in [
                ("message", "message "),
                ("actual", "actual "),
                ("expected", "expected "),
                ("operator", "operator "),
                ("stack", "stack trace "),
            ] {
                let item = cx.get_v(details, idx.as_str())?;
                let v = cx.get_v(item, prop)?;
                let key = join_parts(&[prefix, idx.as_str()]);
                cx.put(this, key.as_str(), v)?;
            }
            i += 1;
        }
    } else {
        cx.put(this, "actual", actual)?;
        cx.put(this, "expected", expected)?;
        cx.put(this, "operator", operator)?;
    }

    let start_fn = if cx.to_boolean(stack_start_fn) {
        stack_start_fn
    } else {
        stack_start_function
    };
    if cx.is_proxy(this) {
        return Err(cx.throw_type_error("invalid_argument"));
    }
    if !cx.is_extensible(this)? {
        return Err(cx.throw_type_error("Cannot define property stack, object is not extensible"));
    }
    cx.capture_stack_trace(this, start_fn)?;
    // Materialize `this.stack` while `this.name === 'AssertionError [ERR_ASSERTION]'`.
    let _ = cx.get(this, "stack")?;
    let plain_name = cx.new_string("AssertionError")?;
    cx.put(this, "name", plain_name)?;
    cx.put(this, "diff", diff)?;
    Ok(this.into())
}

fn push_cut_or_str(out: &mut Text, s: &str, diff_is_full: bool) {
    if !diff_is_full && let Some(cut) = slice_utf16_head(s, MAX_LONG_STRING_LENGTH, 509) {
        out.push_units(&cut);
    } else {
        out.push(s);
    }
}

/// `AssertionError.prototype.toString()`: `` `${this.name} [${this.code}]: ${this.message}` ``.
fn to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut out = Text::new();
    let name = cx.get_v(this, "name")?;
    out.push_value(cx, name)?;
    out.push(" [");
    let code = cx.get_v(this, "code")?;
    out.push_value(cx, code)?;
    out.push("]: ");
    let msg = cx.get_v(this, "message")?;
    out.push_value(cx, msg)?;
    Ok(out.finish(cx)?.into())
}

/// `AssertionError.prototype[Symbol.for('nodejs.util.inspect.custom')](recurseTimes, ctx)`.
fn custom_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ctx = args.get(1);
    let tmp_actual = cx.get_v(this, "actual")?;
    let tmp_expected = cx.get_v(this, "expected")?;

    let cur_actual = cx.get_v(this, "actual")?;
    if let Some(s) = cur_actual.as_string() {
        let short = add_ellipsis(cx, s)?;
        cx.put(this, "actual", short)?;
    }
    let cur_expected = cx.get_v(this, "expected")?;
    if let Some(s) = cur_expected.as_string() {
        let short = add_ellipsis(cx, s)?;
        cx.put(this, "expected", short)?;
    }

    let mut opts = Options::defaults(cx)?;
    if !ctx.is_undefined_or_null() && cx.to_boolean(ctx) {
        opts.apply(cx, ctx)?;
    }
    opts.one_level();
    opts.finish();
    let result = inspect::inspect_with(cx, this, &opts)?;

    cx.put(this, "actual", tmp_actual)?;
    cx.put(this, "expected", tmp_expected)?;
    Ok(cx.new_string(&result)?.into())
}

/// Constructs `new AssertionError(options)` from Rust callers (`checks.rs`, `async_checks.rs`).
pub(super) struct ErrOpts<'s> {
    pub(super) actual: Local<'s>,
    pub(super) expected: Local<'s>,
    pub(super) message: Local<'s>,
    pub(super) operator: Local<'s>,
    pub(super) stack_start_fn: Local<'s>,
    pub(super) diff: Local<'s>,
}

#[cold]
#[inline(never)]
pub(super) fn new_assertion_error<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    opts: ErrOpts<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let ctor = data.get(cx, Item::AssertionError);
    let obj = cx.new_object();
    cx.create_data_property_or_throw(obj, "actual", opts.actual)?;
    cx.create_data_property_or_throw(obj, "expected", opts.expected)?;
    cx.create_data_property_or_throw(obj, "message", opts.message)?;
    cx.create_data_property_or_throw(obj, "operator", opts.operator)?;
    cx.create_data_property_or_throw(obj, "stackStartFn", opts.stack_start_fn)?;
    cx.create_data_property_or_throw(obj, "diff", opts.diff)?;
    cx.construct(ctor, &[obj.into()], ctor)
}
