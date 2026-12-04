//! `console` (lane L5 design section 8, stage 3: Rust): `log`, `info`, `debug` to stdout;
//! `error`, `warn` to stderr; `dir` and `assert`. The text is node's `util.format`
//! (`inspect.rs`). Each write is sync. Not here yet: `table`, `time`, `count`, `group`,
//! `trace` and the `Console` class.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::inspect::{DEFAULT_DEPTH, inspect};
use super::{object_of, shared};

/// The closure data of a method: 1 for stdout, 2 for stderr.
const STDOUT: i32 = 1;
const STDERR: i32 = 2;

pub(crate) fn make<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let c = cx.new_object();
    let table: [(&str, i32); 5] = [
        ("log", STDOUT),
        ("info", STDOUT),
        ("debug", STDOUT),
        ("error", STDERR),
        ("warn", STDERR),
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
    Ok(c)
}

/// Writes `text` and a newline to the stream `fd`.
fn write_line(cx: &mut Cx<'_>, fd: i32, mut text: String) -> JsResult<()> {
    text.push('\n');
    let rt = shared(cx)?;
    if fd == STDERR {
        rt.out.print_err(text.as_bytes());
    } else {
        rt.out.print(text.as_bytes());
    }
    Ok(())
}

fn log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = cx.closure_data(args.callee()).as_int32().unwrap_or(STDOUT);
    let text = format(cx, &args, 0)?;
    write_line(cx, fd, text)?;
    Ok(Local::undefined())
}

/// `console.dir(value)`: the inspect text of the value (a string too is quoted).
fn dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = inspect(cx, args.get(0), DEFAULT_DEPTH)?;
    write_line(cx, STDOUT, text)?;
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
    let text = if args.len() < 2 {
        "Assertion failed".to_string()
    } else if args.get(1).is_string() {
        format!("Assertion failed: {}", format(cx, &args, 1)?)
    } else {
        format!("Assertion failed {}", format(cx, &args, 1)?)
    };
    write_line(cx, STDERR, text)?;
    Ok(Local::undefined())
}

/// The text of an argument that is not used by a directive: a string as is, else inspected.
fn plain<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => inspect(cx, v, DEFAULT_DEPTH),
    }
}

/// A global function by name (`parseInt`, `parseFloat`, `JSON`): read at the call.
fn global_fn<'s>(cx: &mut Cx<'s>, path: &[&str]) -> JsResult<Local<'s>> {
    let mut v: Local<'s> = cx.global().into();
    for p in path {
        let Some(o) = v.as_object() else {
            return Ok(Local::undefined());
        };
        v = cx.get(o, *p)?;
    }
    Ok(v)
}

/// A number as `formatNumber` prints it (`-0`).
fn number(cx: &mut Cx<'_>, n: f64) -> JsResult<String> {
    if n == 0.0 && n.is_sign_negative() {
        return Ok("-0".to_string());
    }
    cx.to_rust_string(Local::number(n))
}

/// True if `o` has no `toString` of its own code: a `toString` found on the chain belongs to an
/// object whose `constructor` is a built-in (node's `hasBuiltInToString`, the common case).
fn builtin_to_string<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    let ts = cx.get(o, "toString")?;
    if !ts.is_callable() {
        return Ok(true);
    }
    if cx.get_own_property(o, "toString")?.is_some() {
        return Ok(false);
    }
    let mut p = o;
    for _ in 0..1000 {
        match cx.get_prototype_of(p)?.as_object() {
            Some(next) => p = next,
            None => return Ok(true),
        }
        if cx.get_own_property(p, "toString")?.is_some() {
            break;
        }
    }
    let Some(d) = cx.get_own_property(p, "constructor")? else {
        return Ok(false);
    };
    let Some(f) = d.value.and_then(|v| v.as_object()) else {
        return Ok(false);
    };
    let name = cx.get(f, "name")?;
    let name = cx.to_rust_string(name)?;
    Ok(matches!(
        name.as_str(),
        "Object"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "SyntaxError"
            | "ReferenceError"
            | "EvalError"
            | "URIError"
            | "AggregateError"
            | "Array"
            | "Date"
            | "RegExp"
            | "Function"
            | "Map"
            | "Set"
            | "Promise"
            | "Number"
            | "String"
            | "Boolean"
            | "Symbol"
            | "BigInt"
    ))
}

/// The text of one directive `%c` for the argument `v`.
fn directive<'s>(cx: &mut Cx<'s>, c: char, v: Local<'s>) -> JsResult<String> {
    let bigint = cx.type_of(v) == "bigint";
    Ok(match c {
        's' => {
            if bigint {
                format!("{}n", cx.to_rust_string(v)?)
            } else if v.is_number() {
                number(cx, v.as_number().unwrap_or(f64::NAN))?
            } else if let Some(o) = v.as_object().filter(|_| !v.is_callable()) {
                if builtin_to_string(cx, o)? {
                    inspect(cx, v, 0)?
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
        'j' => {
            let f = global_fn(cx, &["JSON", "stringify"])?;
            let json = global_fn(cx, &["JSON"])?;
            match cx.call(f, json, &[v]) {
                Ok(r) => cx.to_rust_string(r)?,
                Err(t) => {
                    let e = cx.catch_exception(t)?;
                    let msg = match e.as_object() {
                        Some(o) => {
                            let m = cx.get(o, "message")?;
                            cx.to_rust_string(m)?
                        }
                        None => String::new(),
                    };
                    if msg.to_ascii_lowercase().contains("circular") {
                        "[Circular]".to_string()
                    } else {
                        return Err(cx.throw(e));
                    }
                }
            }
        }
        'd' => {
            if bigint {
                format!("{}n", cx.to_rust_string(v)?)
            } else if v.is_symbol() {
                "NaN".to_string()
            } else {
                let n = cx.to_number(v)?;
                number(cx, n)?
            }
        }
        'i' | 'f' => {
            if bigint && c == 'i' {
                format!("{}n", cx.to_rust_string(v)?)
            } else if v.is_symbol() {
                "NaN".to_string()
            } else {
                let name = if c == 'i' { "parseInt" } else { "parseFloat" };
                let f = global_fn(cx, &[name])?;
                let r = cx.call(f, Local::undefined(), &[v])?;
                let n = r.as_number().unwrap_or(f64::NAN);
                number(cx, n)?
            }
        }
        'O' => inspect(cx, v, DEFAULT_DEPTH)?,
        'o' => inspect(cx, v, 4)?,
        _ => String::new(),
    })
}

/// node's `util.format` of `args` from index `from`.
pub(crate) fn format<'s>(cx: &mut Cx<'s>, args: &Args<'s>, from: usize) -> JsResult<String> {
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
            let s = plain(cx, args.get(i))?;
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
                        directive(cx, next, args.get(a))?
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
        let s = plain(cx, v)?;
        out.push_str(&s);
        join = " ";
        a += 1;
    }
    Ok(out)
}
