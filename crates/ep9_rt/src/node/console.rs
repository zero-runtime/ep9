//! `console` (lane L5 design section 8, stage 3: Rust): `log`, `info`, `debug` to stdout;
//! `error`, `warn` to stderr; `dir` and `assert`. The text is node's `util.format`
//! (`format_with`, node's `formatWithOptionsInternal`; `util.format` and
//! `util.formatWithOptions` call it too) on `inspect.rs`. On a terminal, or with FORCE_COLOR, the
//! values have colors (`colored`). A write goes to the file at once if no program can see a
//! difference, else through `process.stdout` or `process.stderr` (`stdio.rs`).
//! `table`, `time`, `count`, `group` and `trace` are in `console_state.rs`. Not here yet: the
//! `Console` class.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

use super::inspect::{self, Options, bigint_text, has_builtin_to_string, number_text};
use super::{console_state, object_of, shared};

/// The closure data of a method: 1 for stdout, 2 for stderr.
pub(super) const STDOUT: i32 = 1;
pub(super) const STDERR: i32 = 2;

pub(crate) fn make<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let c = cx.new_object();
    let table: [(&str, i32); 6] = [
        ("log", STDOUT),
        ("info", STDOUT),
        ("debug", STDOUT),
        ("error", STDERR),
        ("warn", STDERR),
        ("dirxml", STDOUT),
    ];
    for (name, fd) in table {
        let f = cx.new_builtin_closure(log, name, 0, Local::int32(fd));
        cx.create_data_property_or_throw(c, name, f)?;
    }
    let more: [(&str, u32, HostFn); 2] = [("dir", 0, dir), ("assert", 0, assert)];
    let extra = object_of(cx, &more, Local::undefined())?;
    for (name, _, _) in more {
        let f = cx.get(extra, name)?;
        cx.create_data_property_or_throw(c, name, f)?;
    }
    let state = object_of(cx, &console_state::METHODS, Local::undefined())?;
    for (name, _, _) in console_state::METHODS {
        let f = cx.get(state, name)?;
        cx.create_data_property_or_throw(c, name, f)?;
    }
    let tag = inspect::sym_well_known(cx, "toStringTag")?;
    let name = cx.new_string("console")?;
    cx.define_property_or_throw(
        c,
        tag,
        PropertyDescriptor::data(name.into(), false, false, true),
    )?;
    Ok(c)
}

/// Writes `text` and a newline to the stream `fd`; in a group, with its spaces before each line.
pub(super) fn write_line(cx: &mut Cx<'_>, fd: i32, mut text: String) -> JsResult<()> {
    let rt = shared(cx)?;
    let indent = rt.console.indent.get();
    if indent != 0 {
        let spaces = " ".repeat(indent);
        text = format!("{spaces}{}", text.replace('\n', &format!("\n{spaces}")));
    }
    text.push('\n');
    // (to the file at once, or through the stream that the program has in `process`)
    super::stdio::print(cx, &rt, fd, &text)
}

/// node's `kGetInspectOptions`: `{ colors: true }` if the stream `fd` shows colors (a terminal, or
/// FORCE_COLOR). `None` too for the arguments from `from` on that are one string, which gets no color.
/// `quiet`: see [`super::stdio::colors`].
pub(super) fn colored<'s>(
    cx: &mut Cx<'s>,
    fd: i32,
    args: &Args<'s>,
    from: usize,
    quiet: bool,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let one = args.len() <= from + 1;
    if (one && (args.len() <= from || args.get(from).is_string()))
        || !super::stdio::colors(cx, fd, quiet)?
    {
        return Ok(None);
    }
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "colors", Local::boolean(true))?;
    Ok(Some(o))
}

fn log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = cx.closure_data(args.callee()).as_int32().unwrap_or(STDOUT);
    // (the text of values that are no objects runs no JS code)
    let quiet = (0..args.len()).all(|i| !args.get(i).is_object());
    let opts = colored(cx, fd, &args, 0, quiet)?;
    let text = format_with(cx, opts, &args, 0);
    if text.is_err() {
        shared(cx)?.stdio.forget();
    }
    write_line(cx, fd, text?)?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

/// `console.dir(value, options)`: node's `inspect(object, { customInspect: false, ...options })`
/// (a string too is quoted).
fn dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "customInspect", Local::boolean(false))?;
    if super::stdio::colors(cx, STDOUT, false)? {
        cx.create_data_property_or_throw(opts, "colors", Local::boolean(true))?;
    }
    let given = args.get(1);
    if !given.is_undefined_or_null() {
        let from = cx.to_object(given)?;
        inspect::copy_data_properties(cx, opts, from)?;
    }
    let o = Options::from_call(cx, 2, opts.into(), Local::undefined(), Local::undefined())?;
    let text = inspect::inspect_with(cx, args.get(0), &o)?;
    write_line(cx, STDOUT, text)?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

/// `console.assert(value, ...data)`: nothing if `value` is truthy; else `Assertion failed`
/// (with the data) to stderr.
fn assert<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(args.get(0)) {
        return Ok(Local::undefined());
    }
    let opts = colored(cx, STDERR, &args, 1, false)?;
    let text = if args.len() < 2 {
        "Assertion failed".to_string()
    } else if args.get(1).is_string() {
        format!("Assertion failed: {}", format_with(cx, opts, &args, 1)?)
    } else {
        format!("Assertion failed {}", format_with(cx, opts, &args, 1)?)
    };
    write_line(cx, STDERR, text)?;
    crate::inspect::console(cx, &args, 1);
    Ok(Local::undefined())
}

/// node's `inspect(v, inspectOptions)`: with no options object, as `inspect(v, undefined)`.
fn inspect_opts<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<String> {
    let given: Local<'s> = opts.map_or(Local::undefined(), Into::into);
    let o = Options::from_call(cx, 2, given, Local::undefined(), Local::undefined())?;
    inspect::inspect_with(cx, v, &o)
}

/// node's `inspect(v, { ...inspectOptions, <set> })`: the spread copy gets the options `set`.
fn inspect_spread<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
    set: &[(&str, Local<'s>)],
) -> JsResult<String> {
    let copy = cx.new_object();
    if let Some(from) = opts {
        inspect::copy_data_properties(cx, copy, from)?;
    }
    for (name, value) in set {
        cx.create_data_property_or_throw(copy, *name, *value)?;
    }
    let o = Options::from_call(cx, 2, copy.into(), Local::undefined(), Local::undefined())?;
    inspect::inspect_with(cx, v, &o)
}

/// The text of an argument that is not used by a directive: a string as is, else inspected.
pub(super) fn plain<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => inspect_opts(cx, v, opts),
    }
}

/// node's `options?.numericSeparator ?? inspectDefaultOptions.numericSeparator` (truthy).
fn numeric_separator<'s>(cx: &mut Cx<'s>, opts: Option<Local<'s, JsObject>>) -> JsResult<bool> {
    if let Some(o) = opts {
        let v = cx.get(o, "numericSeparator")?;
        if !v.is_undefined_or_null() {
            return Ok(cx.to_boolean(v));
        }
    }
    let d = Options::defaults(cx)?;
    Ok(cx.to_boolean(d.named("numericSeparator")))
}

/// `formatNumberNoColor` / `formatBigIntNoColor`.
fn number_no_color<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<String> {
    let sep = numeric_separator(cx, opts)?;
    if cx.type_of(v) == "bigint" {
        return bigint_text(cx, v, sep);
    }
    number_text(cx, v.as_number().unwrap_or(f64::NAN), sep)
}

/// node's `tryStringify`: `JSONStringify(arg)`; when it throws, in node's order: the first
/// message line of the cycle error (node finds it once by a stringify of `a = {}; a.a = a`;
/// ep9 at each throw), then `err.name` (a property read: a TypeError for null and
/// undefined), and only for the name `'TypeError'` the first line of `err.message`: the same
/// line gives `[Circular]`, else `err` is thrown again. `JSONStringify` is the primordial
/// captured by `node/util/inspect_glue.rs`.
fn try_stringify<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let f = inspect::primordial(cx, "JSONStringify")?;
    match cx.call(f, Local::undefined(), &[v]) {
        Ok(r) => cx.to_rust_string(r),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let a = cx.new_object();
            cx.set(a, "a", a, true)?;
            let circular = match cx.call(f, Local::undefined(), &[a.into()]) {
                Ok(_) => None,
                Err(t) => {
                    let ce = cx.catch_exception(t)?;
                    Some(first_error_line(cx, ce)?)
                }
            };
            let name = cx.get_v(e, "name")?;
            if name.as_string().is_some() && cx.to_rust_string(name)? == "TypeError" {
                let line = first_error_line(cx, e)?;
                if circular.is_some_and(|c| c == line) {
                    return Ok("[Circular]".to_string());
                }
            }
            Err(cx.throw(e))
        }
    }
}

/// node's `firstErrorLine`: `StringPrototypeSplit(error.message, '\n', 1)[0]` (a TypeError
/// when the message is undefined or null, as `split` on them).
fn first_error_line<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<String> {
    let m = cx.get_v(e, "message")?;
    if m.is_undefined_or_null() {
        return Err(cx.throw_type_error("String.prototype.split called on null or undefined"));
    }
    let m = cx.to_rust_string(m)?;
    Ok(m.split('\n').next().unwrap_or("").to_string())
}

/// The text of one directive `%c` for the argument `v`.
fn directive<'s>(
    cx: &mut Cx<'s>,
    c: char,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<String> {
    let bigint = cx.type_of(v) == "bigint";
    Ok(match c {
        's' => {
            if v.is_number() || bigint {
                number_no_color(cx, v, opts)?
            } else if let Some(o) = v.as_object().filter(|_| !v.is_callable()) {
                if has_builtin_to_string(cx, o)? {
                    let set = [
                        ("compact", Local::number(3.0)),
                        ("colors", Local::boolean(false)),
                        ("depth", Local::number(0.0)),
                    ];
                    inspect_spread(cx, v, opts, &set)?
                } else {
                    cx.to_rust_string(v)?
                }
            } else if let Some(s) = v.as_symbol() {
                let d = cx.descriptive_string(s)?;
                cx.to_rust_string(d)?
            } else {
                cx.to_rust_string(v)?
            }
        }
        'j' => try_stringify(cx, v)?,
        'd' => {
            if bigint {
                number_no_color(cx, v, opts)?
            } else if v.is_symbol() {
                "NaN".to_string()
            } else {
                // node: `Number(tempNum)`: ToNumeric, and a BigInt (from an object) as its
                // Number value.
                let n = cx.to_numeric(v)?;
                let n = if cx.is_bigint(n) {
                    cx.bigint_to_number(n)
                } else {
                    n.as_number().unwrap_or(f64::NAN)
                };
                number_no_color(cx, Local::number(n), opts)?
            }
        }
        'i' | 'f' => {
            if bigint && c == 'i' {
                number_no_color(cx, v, opts)?
            } else if v.is_symbol() {
                "NaN".to_string()
            } else {
                let name = if c == 'i' {
                    "NumberParseInt"
                } else {
                    "NumberParseFloat"
                };
                let f = inspect::primordial(cx, name)?;
                let r = cx.call(f, Local::undefined(), &[v])?;
                let n = r.as_number().unwrap_or(f64::NAN);
                number_no_color(cx, Local::number(n), opts)?
            }
        }
        'O' => inspect_opts(cx, v, opts)?,
        'o' => {
            let set = [
                ("showHidden", Local::boolean(true)),
                ("showProxy", Local::boolean(true)),
                ("depth", Local::number(4.0)),
            ];
            inspect_spread(cx, v, opts, &set)?
        }
        _ => String::new(),
    })
}

/// node's `formatWithOptionsInternal(inspectOptions, args)` of `args` from index `from`.
pub(crate) fn format_with<'s>(
    cx: &mut Cx<'s>,
    opts: Option<Local<'s, JsObject>>,
    args: &Args<'s>,
    from: usize,
) -> JsResult<String> {
    let n = args.len();
    if from >= n {
        return Ok(String::new());
    }
    let first = args.get(from);
    let Some(first_s) = first.as_string() else {
        let mut out = String::new();
        for i in from..n {
            if i > from {
                out.push(' ');
            }
            let s = plain(cx, args.get(i), opts)?;
            out.push_str(&s);
        }
        return Ok(out);
    };
    let text: Vec<char> = cx.to_rust_string(first_s)?.chars().collect::<Vec<char>>();
    if from + 1 == n {
        return Ok(text.iter().collect::<String>());
    }
    let mut out = String::new();
    let mut a = from;
    let mut last = 0usize;
    let mut i = 0usize;
    let slice = |s: usize, e: usize| text.get(s..e).map(|c| c.iter().collect::<String>());
    while i + 1 < text.len() {
        if text.get(i) == Some(&'%') {
            i += 1;
            let next = text.get(i).copied().unwrap_or('\0');
            if a + 1 != n {
                let piece = match next {
                    's' | 'j' | 'd' | 'O' | 'o' | 'i' | 'f' => {
                        a += 1;
                        directive(cx, next, args.get(a), opts)?
                    }
                    'c' => {
                        a += 1;
                        String::new()
                    }
                    '%' => {
                        out.push_str(&slice(last, i).unwrap_or_default());
                        last = i + 1;
                        i += 1;
                        continue;
                    }
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                if last != i - 1 {
                    out.push_str(&slice(last, i - 1).unwrap_or_default());
                }
                out.push_str(&piece);
                last = i + 1;
            } else if next == '%' {
                out.push_str(&slice(last, i).unwrap_or_default());
                last = i + 1;
            }
        }
        i += 1;
    }
    let mut join = "";
    if last != 0 {
        a += 1;
        join = " ";
        if last < text.len() {
            out.push_str(&slice(last, text.len()).unwrap_or_default());
        }
    }
    while a < n {
        let v = args.get(a);
        out.push_str(join);
        let s = plain(cx, v, opts)?;
        out.push_str(&s);
        join = " ";
        a += 1;
    }
    Ok(out)
}
