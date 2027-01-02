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

//! `vm.compileFunction` (`lib/vm.js` of node, v24.22.1).
//!
//! ```text
//!  (function (a, b) {<code>                                 one wrapper script on one line, then the code
//!  })
//!  (function () { with (this) return function (a, b) {…     with context extensions: one `with` scope for each,
//!  } })                                                     the last one innermost
//! ```
//!
//! So the lines of the code keep their numbers; the columns of its first line move by the wrapper text, which no stack
//! counts. After the wrapper compiles, and before it runs, the body alone is checked (`compile.rs`), so a body that
//! closes the function early (`}); f(); (function () {`) is a SyntaxError and none of its code runs, as in node, which
//! parses the body alone.

use ep9_vm::{Args, Cx, ErrorKind, JsResult, JsStr, JsString, Local};

use super::compile::{self, Import, Wrapper};
use super::script::{offset, place_of};
use super::{Data, cached, checked_find, context};
use crate::node::buffer::check::old_kind;
use crate::node::crypto::calls::{call, read, type_error};
use crate::node::errors::{self, validate};

/// Maximum parameter count supported by the bytecode verifier.
const MAX_PARAMS: u64 = ep9_bytecode::MAX_PARAMETERS as u64;
/// Maximum cumulative byte length of joined parameters / wrapper source (matches `ep9_vm` string limit).
const MAX_SOURCE_BYTES: usize = (1 << 29) - 24;

/// Checks `units` for invalid parameter characters and returns its UTF-8 byte length, or `Err(())` if invalid.
fn inspect_param(units: JsStr<'_>) -> Result<usize, ()> {
    match units {
        JsStr::Latin1(bytes) => {
            if bytes.is_empty() {
                return Err(());
            }
            let mut len = 0usize;
            for &b in bytes {
                let c = char::from(b);
                if is_no_name(c) {
                    return Err(());
                }
                len += c.len_utf8();
            }
            Ok(len)
        }
        JsStr::Utf16(units) => {
            if units.is_empty() {
                return Err(());
            }
            let mut len = 0usize;
            for r in char::decode_utf16(units.iter().copied()) {
                let c = r.unwrap_or(char::REPLACEMENT_CHARACTER);
                if is_no_name(c) {
                    return Err(());
                }
                len += c.len_utf8();
            }
            Ok(len)
        }
    }
}

/// Appends the UTF-8 bytes of `units` onto `out`.
fn push_units(out: &mut String, units: JsStr<'_>) {
    match units {
        JsStr::Latin1(bytes) => {
            if let Ok(ascii) = std::str::from_utf8(bytes) {
                out.push_str(ascii);
            } else {
                for &b in bytes {
                    out.push(char::from(b));
                }
            }
        }
        JsStr::Utf16(units) => {
            for r in char::decode_utf16(units.iter().copied()) {
                out.push(r.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
        }
    }
}

old_kind! {
    compile_function => compile_function_steps;
}

/// Whether `c` can leave the parameter list of the wrapper: a parameter name is one identifier, with no space and no
/// punctuation (node 24 ends the process on such a name).
fn is_no_name(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}' || "(){}[],;:=.+-*/%!?<>|&^~'\"`@#".contains(c)
}

/// `JSON.stringify` of a text.
pub(crate) fn quoted(text: &str) -> String {
    quoted_units(text.encode_utf16())
}

/// The same of a text that can have a half of a surrogate pair.
pub(crate) fn quoted_units(units: impl IntoIterator<Item = u16>) -> String {
    let mut out = String::from('"');
    for c in char::decode_utf16(units) {
        let c = match c {
            Ok(c) => c,
            Err(half) => {
                out.push_str(&format!("\\u{:04x}", half.unpaired_surrogate()));
                continue;
            }
        };
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `list.length` of an Array.
fn length<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<u64> {
    cx.poll_interrupt()?;
    let n = read(cx, list, "length")?;
    cx.to_length(n)
}

fn item<'s>(cx: &mut Cx<'s>, list: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    match list.as_object() {
        Some(list) => cx.get_index(list, i),
        None => Ok(Local::undefined()),
    }
}

/// `params[i]` of the parameter names: a string.
fn param<'s>(cx: &mut Cx<'s>, params: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let name = item(cx, params, i)?;
    if !name.is_string() {
        validate::string(cx, name, format!("params[{i}]").as_str().into())?;
    }
    Ok(name)
}

/// The checked options of compileFunction.
struct FunctionOptions<'s> {
    filename: Local<'s>,
    line: i32,
    column: i32,
    cached: Local<'s>,
    produce: Local<'s>,
    parsing: Local<'s>,
    extensions: Local<'s>,
    import: Import,
}

fn function_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    options: Local<'s>,
) -> JsResult<FunctionOptions<'s>> {
    let undefined = Local::undefined();
    let mut out = FunctionOptions {
        filename: undefined,
        line: 0,
        column: 0,
        cached: undefined,
        produce: undefined,
        parsing: undefined,
        extensions: undefined,
        import: Import::Missing,
    };
    if options.is_undefined() {
        return Ok(out);
    }
    out.filename = read(cx, options, "filename")?;
    let column = read(cx, options, "columnOffset")?;
    let line = read(cx, options, "lineOffset")?;
    out.cached = read(cx, options, "cachedData")?;
    out.produce = read(cx, options, "produceCachedData")?;
    out.parsing = read(cx, options, "parsingContext")?;
    out.extensions = read(cx, options, "contextExtensions")?;
    let import = read(cx, options, "importModuleDynamically")?;
    if !out.filename.is_undefined() {
        validate::string(cx, out.filename, "options.filename".into())?;
    }
    out.column = offset(cx, column, "options.columnOffset")?;
    out.line = offset(cx, line, "options.lineOffset")?;
    if !out.cached.is_undefined() {
        validate::buffer(cx, out.cached, "options.cachedData".into())?;
    }
    if !out.produce.is_undefined() {
        validate::boolean(cx, out.produce, "options.produceCachedData".into())?;
    }
    if !out.parsing.is_undefined() {
        let is_object = out.parsing.is_object() && !out.parsing.is_callable();
        if !is_object || checked_find(cx, data, out.parsing)?.is_none() {
            let (name, class) = ("options.parsingContext".into(), "Context".into());
            return Err(errors::invalid_arg_type(cx, &name, &[class], out.parsing));
        }
    }
    if !out.extensions.is_undefined() {
        let name = "options.contextExtensions";
        validate::array(cx, out.extensions, name.into())?;
        // (`ArrayPrototypeForEach`: the length once, and no step for a hole)
        for i in 0..length(cx, out.extensions)? {
            cx.poll_interrupt()?;
            let Some(list) = out.extensions.as_object() else {
                break;
            };
            if cx.has_index(list, i)? {
                let one = cx.get_index(list, i)?;
                if !one.is_object() || one.is_callable() || cx.is_array_or_throw(one)? {
                    let name = format!("{name}[{i}]");
                    validate::object(cx, one, name.as_str().into(), validate::ALLOW_NULL)?;
                }
            }
        }
    }
    out.import = Import::of(cx, data, import)?;
    Ok(out)
}

/// `compileFunction(code, params, options)`
fn compile_function_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (code, params, options) = (args.get(0), args.get(1), args.get(2));
    validate::string(cx, code, "code".into())?;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    if !params.is_undefined() {
        validate::array(cx, params, "params".into())?;
        let mut i = 0;
        while i < length(cx, params)? {
            param(cx, params, i)?;
            i += 1;
        }
    }
    let options = function_options(cx, data, options)?;

    // What the binding of node reads: keep validated JS string handles in a VM array and bound
    // count + cumulative UTF-8 byte length before allocating the single joined parameter buffer.
    let kept_params = cx.new_array();
    let mut param_count: u64 = 0;
    let mut param_bytes: usize = 0;
    let mut prev_param: Option<(Local<'s, JsString>, usize)> = None;
    let mut i = 0;
    while !params.is_undefined() && i < length(cx, params)? {
        if i >= MAX_PARAMS {
            return Err(cx.throw_range_error("Too many parameters"));
        }
        let name = param(cx, params, i)?;
        let Some(s) = name.as_string() else {
            return Err(type_error(cx, "ep9_rt vm: parameter is no string"));
        };
        let utf8_len = match prev_param {
            Some((prev, len)) if prev.is_same_bits(&s) => len,
            _ => {
                let flat = cx.flatten(s)?;
                match inspect_param(cx.json_units(flat)) {
                    Ok(len) => {
                        prev_param = Some((s, len));
                        len
                    }
                    Err(()) => {
                        let bad = cx.to_rust_string(name)?;
                        let text = format!("Invalid parameter name: {}", quoted(&bad));
                        let realm = match context::find(cx, data, options.parsing)? {
                            Some(context) => Some(context.global(cx)?),
                            None => None,
                        };
                        return compile::in_realm(cx, realm, |cx| {
                            Err(cx.throw_error(ErrorKind::SyntaxError, &text))
                        });
                    }
                }
            }
        };
        let sep = if i == 0 { 0 } else { 2 };
        let Some(next_bytes) = param_bytes
            .checked_add(sep)
            .and_then(|n| n.checked_add(utf8_len))
        else {
            return Err(cx.throw_range_error("Parameter list exceeds maximum length"));
        };
        if next_bytes > MAX_SOURCE_BYTES {
            return Err(cx.throw_range_error("Parameter list exceeds maximum length"));
        }
        param_bytes = next_bytes;
        cx.put_element(kept_params, i, name, 4)?;
        param_count = i + 1;
        i += 1;
    }
    let scopes = cx.new_array();
    let mut depth = 0;
    i = 0;
    while !options.extensions.is_undefined() && i < length(cx, options.extensions)? {
        let one = item(cx, options.extensions, i)?;
        if one.is_object() {
            cx.put_element(scopes, depth, one, 4)?;
            depth += 1;
        }
        i += 1;
    }

    let mut joined_params = String::new();
    if joined_params.try_reserve_exact(param_bytes).is_err() {
        return Err(cx.throw_range_error("Parameter list exceeds maximum length"));
    }
    for j in 0..param_count {
        cx.poll_interrupt()?;
        if j > 0 {
            joined_params.push_str(", ");
        }
        let one = item(cx, kept_params.into(), j)?;
        if let Some(s) = one.as_string() {
            let flat = cx.flatten(s)?;
            push_units(&mut joined_params, cx.json_units(flat));
        }
    }

    let filename = match options.filename.is_undefined() {
        true => String::new(),
        false => cx.to_rust_string(options.filename)?,
    };
    let mut place = place_of(filename, options.line, options.column);
    let body = cx.to_rust_string(code)?;
    const WITH: &str = "function () { with (this) return ";
    let depth_usize = usize::try_from(depth).unwrap_or(usize::MAX);
    let total_source = 1usize
        .checked_add(depth_usize.saturating_mul(WITH.len()))
        .and_then(|n| n.checked_add("function (".len()))
        .and_then(|n| n.checked_add(joined_params.len()))
        .and_then(|n| n.checked_add(") {".len()))
        .and_then(|n| n.checked_add(place.lines as usize))
        .and_then(|n| n.checked_add(place.columns as usize))
        .and_then(|n| n.checked_add(body.len()))
        .and_then(|n| n.checked_add("\n}".len()))
        .and_then(|n| n.checked_add(depth_usize.saturating_mul(2)))
        .and_then(|n| n.checked_add(1));
    let Some(total_source) = total_source.filter(|&n| n <= MAX_SOURCE_BYTES) else {
        return Err(cx.throw_range_error("Invalid string length"));
    };
    let mut source = String::new();
    if source.try_reserve_exact(total_source).is_err() {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    source.push('(');
    for _ in 0..depth {
        cx.poll_interrupt()?;
        source.push_str(WITH);
    }
    source.push_str("function (");
    source.push_str(&joined_params);
    source.push_str(") {");
    let head = source.encode_utf16().count() as u32;
    for _ in 0..place.lines {
        source.push('\n');
    }
    for _ in 0..place.columns {
        source.push(' ');
    }
    if place.lines == 0 {
        place.columns += head;
    }
    source.push_str(&body);
    source.push_str("\n}");
    for _ in 0..depth {
        source.push_str(" }");
    }
    source.push(')');

    let realm = match context::find(cx, data, options.parsing)? {
        Some(context) => Some(context.global(cx)?),
        None => None,
    };
    let wrapper = Wrapper {
        source: &source,
        head,
        params: &joined_params,
        body: &body,
        import: options.import,
        produce: options.produce.as_bool() == Some(true),
    };
    let cached = cached::unit(cx, options.cached, &source)?;
    let is_rejected = cached.is_none();
    let Some(code) = code.as_string() else {
        return Err(type_error(cx, "ep9_rt vm: the code is no string"));
    };
    let (mut f, bytes) = compile::function(cx, data, &wrapper, code, &place, (realm, cached))?;
    for i in 0..depth {
        cx.poll_interrupt()?;
        let scope = item(cx, scopes.into(), i)?;
        f = call(cx, f, scope, &[])?;
    }
    if let Some(bytes) = bytes {
        let bytes = cached::buffer(cx, &bytes)?;
        // (the other way round than in vm.Script)
        cx.put(f, "cachedDataProduced", Local::boolean(true))?;
        cx.put(f, "cachedData", bytes)?;
    }
    if !options.cached.is_undefined() {
        cx.put(f, "cachedDataRejected", Local::boolean(is_rejected))?;
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_a_message_is_quoted_as_json() {
        assert_eq!(quoted_units([0x61, 0xd83d]), r#""a\ud83d""#);
        assert_eq!(quoted("a\"b\\c\n\u{1}\u{e9}"), r#""a\"b\\c\n\u0001é""#);
    }

    #[test]
    fn a_parameter_name_stays_in_its_list() {
        for name in ["a", "$_1", "\u{e9}", "\\u0061"] {
            assert!(!name.contains(is_no_name), "{name}");
        }
        for name in ["a b", "a,b", "a)", "a\u{2028}b", "...a", "a=1", "#a", "`"] {
            assert!(name.contains(is_no_name), "{name}");
        }
    }

    /// A small JS array referencing one long identifier many times (or exceeding `MAX_PARAMETERS`)
    /// fails cleanly with a catchable `RangeError` without exhausting native memory.
    #[test]
    fn compile_function_caps_parameter_list_memory() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code = "const vm = require('node:vm');\n\
            const out = [];\n\
            const big = 'a'.repeat(1 << 20);\n\
            try {\n\
              vm.compileFunction('', Array(600).fill(big));\n\
              out.push('no-throw-bytes');\n\
            } catch (e) {\n\
              out.push(e.name);\n\
            }\n\
            try {\n\
              vm.compileFunction('', Array(65535).fill('a'));\n\
              out.push('no-throw-count');\n\
            } catch (e) {\n\
              out.push(e.name);\n\
            }\n\
            out.push(vm.compileFunction('return a + b', ['a', 'b'])(2, 3));\n\
            print(out.join('|'));\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                Some(rt.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, Some(0), "{out}");
        assert_eq!(out, "RangeError|RangeError|5\n");
    }
}
