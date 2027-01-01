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
// Ported for ep9 from Node.js lib/internal/readline/callbacks.js and CSI of
// lib/internal/readline/utils.js (v24.22.1).

//! The 4 cursor and clear functions of `node:readline`, for a program and for the other files here.

use std::cmp::Ordering;

use ep9_vm::{Args, Cx, JsResult, JsString, Local, ToPrimitiveHint};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, Code, validate};
use super::{It, R, invoke};

/// The control sequences of [`super::promises`] too.
pub(super) const CLEAR_TO_LINE_BEGINNING: &str = "\x1b[1K";
pub(super) const CLEAR_TO_LINE_END: &str = "\x1b[0K";
pub(super) const CLEAR_LINE: &str = "\x1b[2K";
pub(super) const CLEAR_SCREEN_DOWN: &str = "\x1b[0J";

old_kind! {
    clear_line_fn => clear_line;
    clear_screen_down_fn => clear_screen_down;
    cursor_to_fn => cursor_to;
    move_cursor_fn => move_cursor;
}

/// Calls `process.nextTick(callback, null)` if `callback` is callable (reading `nextTick` from
/// `process` so a replaced `process.nextTick` runs).
fn schedule_null<'s>(cx: &mut Cx<'s>, r: R<'s>, callback: Local<'s>) -> JsResult<()> {
    if callback.is_callable() {
        let process = r.item(cx, It::Process);
        invoke(cx, process, "nextTick", &[callback, Local::null()])?;
    }
    Ok(())
}

/// `stream.write(data, callback)`.
#[inline(never)]
fn write_stream<'s>(
    cx: &mut Cx<'s>,
    stream: Local<'s>,
    data: &str,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.new_string(data)?;
    write_stream_js(cx, stream, text, callback)
}

#[inline(never)]
fn write_stream_js<'s>(
    cx: &mut Cx<'s>,
    stream: Local<'s>,
    text: Local<'s, JsString>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    invoke(cx, stream, "write", &[text.into(), callback])
}

/// Abstract relational comparison of `v` against `0` (`v < 0` / `v > 0` in JS).
fn cmp_zero<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Ordering>> {
    if let Some(n) = v.as_number() {
        return Ok(n.partial_cmp(&0.0));
    }
    let p = cx.to_primitive(v, ToPrimitiveHint::Number)?;
    if cx.is_bigint(p) {
        let mut word = [0u64; 1];
        let (neg, len) = cx.bigint_words(p, &mut word);
        return Ok(Some(if len == 0 {
            Ordering::Equal
        } else if neg {
            Ordering::Less
        } else {
            Ordering::Greater
        }));
    }
    let n = cx.to_number(p)?;
    Ok(n.partial_cmp(&0.0))
}

/// `${-v}` in JS (ToNumeric, then unary `-`, then ToString), keeping a JS string.
fn negate_js<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    if let Some(n) = v.as_number() {
        return cx.to_string(Local::number(-n));
    }
    let num = cx.to_numeric(v)?;
    if cx.is_bigint(num) {
        let s = cx.bigint_to_string(num, 10)?;
        let s = cx.to_rust_string(s)?;
        return match s.strip_prefix('-') {
            Some(rest) => cx.new_string(rest),
            None if s == "0" => cx.new_string("0"),
            None => {
                let mut out = String::with_capacity(s.len() + 1);
                out.push('-');
                out.push_str(&s);
                cx.new_string(&out)
            }
        };
    }
    let n = num.as_number().unwrap_or(f64::NAN);
    cx.to_string(Local::number(-n))
}

/// `readline.cursorTo(stream, x, y, callback)` (lib/internal/readline/callbacks.js).
#[inline(never)]
fn cursor_to<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let stream = args.get(0);
    let x = args.get(1);
    let mut y = args.get(2);
    let mut callback = args.get(3);

    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    if y.is_callable() {
        callback = y;
        y = Local::undefined();
    }
    if x.as_number().is_some_and(f64::is_nan) {
        return Err(errors::invalid_arg_value(
            cx,
            &"x".into(),
            x,
            &"is invalid".into(),
        ));
    }
    if y.as_number().is_some_and(f64::is_nan) {
        return Err(errors::invalid_arg_value(
            cx,
            &"y".into(),
            y,
            &"is invalid".into(),
        ));
    }
    if stream.is_undefined_or_null() || (x.as_number().is_none() && y.as_number().is_none()) {
        schedule_null(cx, r, callback)?;
        return Ok(Local::boolean(true));
    }
    let Some(xn) = x.as_number() else {
        return Err(errors::throw_with(cx, Code::InvalidCursorPos, &[]));
    };
    let mut data = String::with_capacity(16);
    data.push_str("\x1b[");
    match y.as_number() {
        None => {
            data.push_str(&cx.to_rust_string(Local::number(xn + 1.0))?);
            data.push('G');
        }
        Some(yn) => {
            data.push_str(&cx.to_rust_string(Local::number(yn + 1.0))?);
            data.push(';');
            data.push_str(&cx.to_rust_string(Local::number(xn + 1.0))?);
            data.push('H');
        }
    }
    write_stream(cx, stream, &data, callback)
}

/// `+` string coercion of `v` in JS: `ToPrimitive(v, Default)` then `ToString` (preserves lone
/// UTF-16 surrogates and checks VM string length limits immediately).
fn plus_js<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let prim = cx.to_primitive(v, ToPrimitiveHint::Default)?;
    cx.to_string(prim)
}

fn append_csi<'s>(
    cx: &mut Cx<'s>,
    acc: Local<'s, JsString>,
    mid: Local<'s, JsString>,
    suffix: &str,
) -> JsResult<Local<'s, JsString>> {
    let pre = cx.new_string("\x1b[")?;
    let suf = cx.new_string(suffix)?;
    cx.concat_all(&[acc, pre, mid, suf])
}

/// `readline.moveCursor(stream, dx, dy, callback)` (lib/internal/readline/callbacks.js).
#[inline(never)]
fn move_cursor<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let stream = args.get(0);
    let dx = args.get(1);
    let dy = args.get(2);
    let callback = args.get(3);

    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    if stream.is_undefined_or_null() || (!cx.to_boolean(dx) && !cx.to_boolean(dy)) {
        schedule_null(cx, r, callback)?;
        return Ok(Local::boolean(true));
    }
    let mut data = cx.new_string("")?;
    if cmp_zero(cx, dx)? == Some(Ordering::Less) {
        let mid = negate_js(cx, dx)?;
        data = append_csi(cx, data, mid, "D")?;
    } else if cmp_zero(cx, dx)? == Some(Ordering::Greater) {
        let mid = plus_js(cx, dx)?;
        data = append_csi(cx, data, mid, "C")?;
    }
    if cmp_zero(cx, dy)? == Some(Ordering::Less) {
        let mid = negate_js(cx, dy)?;
        data = append_csi(cx, data, mid, "A")?;
    } else if cmp_zero(cx, dy)? == Some(Ordering::Greater) {
        let mid = plus_js(cx, dy)?;
        data = append_csi(cx, data, mid, "B")?;
    }
    write_stream_js(cx, stream, data, callback)
}

/// `readline.clearLine(stream, dir, callback)` (lib/internal/readline/callbacks.js).
#[inline(never)]
fn clear_line<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let stream = args.get(0);
    let dir = args.get(1);
    let callback = args.get(2);

    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    if stream.is_undefined_or_null() {
        schedule_null(cx, r, callback)?;
        return Ok(Local::boolean(true));
    }
    let seq = if cmp_zero(cx, dir)? == Some(Ordering::Less) {
        CLEAR_TO_LINE_BEGINNING
    } else if cmp_zero(cx, dir)? == Some(Ordering::Greater) {
        CLEAR_TO_LINE_END
    } else {
        CLEAR_LINE
    };
    write_stream(cx, stream, seq, callback)
}

/// `readline.clearScreenDown(stream, callback)` (lib/internal/readline/callbacks.js).
#[inline(never)]
fn clear_screen_down<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let stream = args.get(0);
    let callback = args.get(1);

    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    if stream.is_undefined_or_null() {
        schedule_null(cx, r, callback)?;
        return Ok(Local::boolean(true));
    }
    write_stream(cx, stream, CLEAR_SCREEN_DOWN, callback)
}

// ---- for the other files ------------------------------------------------------------------------

/// `cursorTo(stream, x)`.
pub(super) fn to_column<'s>(cx: &mut Cx<'s>, stream: Local<'s>, x: f64) -> JsResult<()> {
    if x.is_nan() {
        let reason = "is invalid".into();
        return Err(errors::invalid_arg_value(
            cx,
            &"x".into(),
            Local::number(x),
            &reason,
        ));
    }
    if stream.is_undefined_or_null() {
        return Ok(());
    }
    let data = format!("\x1b[{}G", cx.to_rust_string(Local::number(x + 1.0))?);
    write_stream(cx, stream, &data, Local::undefined()).map(drop)
}

/// `moveCursor(stream, dx, dy)`.
pub(super) fn move_by<'s>(cx: &mut Cx<'s>, stream: Local<'s>, dx: f64, dy: f64) -> JsResult<()> {
    let is_none = |n: f64| n == 0.0 || n.is_nan();
    if stream.is_undefined_or_null() || (is_none(dx) && is_none(dy)) {
        return Ok(());
    }
    let mut data = String::with_capacity(16);
    for (n, [back, on]) in [(dx, ['D', 'C']), (dy, ['A', 'B'])] {
        if !is_none(n) {
            data.push_str("\x1b[");
            data.push_str(&cx.to_rust_string(Local::number(n.abs()))?);
            data.push(if n < 0.0 { back } else { on });
        }
    }
    write_stream(cx, stream, &data, Local::undefined()).map(drop)
}

/// `clearScreenDown(stream)`.
pub(super) fn clear_down<'s>(cx: &mut Cx<'s>, stream: Local<'s>) -> JsResult<()> {
    if stream.is_undefined_or_null() {
        return Ok(());
    }
    write_stream(cx, stream, CLEAR_SCREEN_DOWN, Local::undefined()).map(drop)
}
