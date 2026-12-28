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
// Ported for ep9 from Node.js lib/internal/errors/error_source.js and
// lib/internal/assert/utils.js (v24.22.1).

//! Source-expression extraction for failed `assert.ok(...)` calls.
//!
//! Reads the top structured stack frame directly via `Cx::stack_frames` (without touching
//! `Error.prepareStackTrace`), uses the in-memory unit source when present (falling back to disk
//! for precompiled units up to 16 MiB), and extracts the call expression with a plain UTF-16
//! scanner (no regular expressions).

use ep9_vm::{Cx, IntrinsicId, JsResult, JsString, Local, ObjectClass};

use super::diff::is_js_whitespace;
use super::{Data, Item};
use crate::module::{file_url_path, unwrapped};

/// Maximum source file size read from disk when a unit embeds no source text.
const MAX_SOURCE: u64 = 16 << 20;

/// Maximum cached expressions per realm (cleared on overflow, matching Node's bounded map).
const MAX_CACHE: usize = 256;

/// Whether `Error.stackTraceLimit` can be assigned (matching Node's
/// `isErrorStackTraceLimitWritable`).
pub(super) fn is_error_stack_trace_limit_writable<'s>(
    cx: &mut Cx<'s>,
    error_ctor: Local<'s, ep9_vm::JsObject>,
) -> JsResult<bool> {
    let desc = cx.get_own_property(error_ctor, "stackTraceLimit")?;
    match desc {
        None => cx.is_extensible(error_ctor),
        Some(d) => Ok(match d.writable {
            Some(w) => w,
            None => d.set.is_some_and(|s| !s.is_undefined()),
        }),
    }
}

/// Builds `"The expression evaluated to a falsy value:\n\n  <expr>\n"` for `assert.ok()`, or
/// `Ok(None)` if no source expression can be extracted.
#[cold]
#[inline(never)]
pub(super) fn get_err_message<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    fn_val: Local<'s>,
) -> JsResult<Option<Local<'s, JsString>>> {
    let error_ctor = cx.intrinsic(IntrinsicId::Error);
    let tmp_limit = cx.get(error_ctor, "stackTraceLimit")?;
    let writable = is_error_stack_trace_limit_writable(cx, error_ctor)?;
    if writable {
        cx.set(error_ctor, "stackTraceLimit", Local::int32(1), true)?;
    }
    let expr = get_error_source_expression(cx, data, fn_val)?;
    if writable {
        cx.set(error_ctor, "stackTraceLimit", tmp_limit, true)?;
    }
    let Some(expr) = expr else {
        return Ok(None);
    };
    if expr.is_empty() {
        return Ok(None);
    }
    let escaped = escape_control_chars(&expr);
    let mut out: Vec<u16> = Vec::<u16>::with_capacity(escaped.len() + 48);
    out.extend("The expression evaluated to a falsy value:\n\n  ".encode_utf16());
    out.extend_from_slice(&escaped);
    out.push(u16::from(b'\n'));
    Ok(Some(cx.new_string_utf16(&out)?))
}

fn get_error_source_expression<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    fn_val: Local<'s>,
) -> JsResult<Option<Vec<u16>>> {
    let err = cx.new_object();
    if let Err(t) = cx.capture_stack_trace(err, fn_val) {
        // Re-throw terminations; swallow ordinary capture errors as Node's try/catch does.
        cx.catch_exception(t)?;
        return Ok(None);
    }
    let (frames, count) = cx.stack_frames(err);
    if count == 0 {
        return Ok(None);
    }
    let Some(frame) = cx.stack_frame(frames, 0) else {
        return Ok(None);
    };
    let Some((line_no, col_no)) = frame.line_column(cx) else {
        return Ok(None);
    };
    let Some(uid) = frame.unit_index(cx) else {
        return Ok(None);
    };

    // Key the expression cache by `(unit_index, line, col)` so two `vm.Script` instances sharing
    // an absolute filename and assertion position never collide, while repeated failures in the
    // same unit hit the cache without re-reading or cloning source text.
    let mut place = String::with_capacity(28);
    push_u32(&mut place, uid);
    place.push(':');
    push_u32(&mut place, line_no);
    place.push(':');
    push_u32(&mut place, col_no);
    let key = cx.new_string(&place)?;
    let map = data.expressions_map(cx)?;
    if let Some(cached) = cx.collection_get(map, ObjectClass::Map, key)? {
        if cached.is_undefined() {
            return Ok(None);
        }
        if let Some(s) = cached.as_string() {
            let flat = cx.flatten(s)?;
            let mut units: Vec<u16> = Vec::<u16>::new();
            cx.push_code_units(flat, 0, cx.string_len(s), &mut units);
            return Ok(Some(units));
        }
    }

    let line = load_source_line(cx, &frame, line_no as usize);
    let expr = line.map(|l| {
        let units = l.encode_utf16().collect::<Vec<u16>>();
        get_first_expression(&units, (col_no as usize).saturating_sub(1))
    });
    if cx.collection_size(map, ObjectClass::Map)? >= MAX_CACHE {
        cx.collection_clear(map, ObjectClass::Map)?;
    }
    let stored: Local<'s> = match &expr {
        Some(units) => cx.new_string_utf16(units)?.into(),
        None => Local::undefined(),
    };
    cx.collection_set(map, ObjectClass::Map, key, stored)?;
    Ok(expr)
}

/// Extracts 1-based line `line_no` from the unit's in-memory source, falling back to reading the
/// file from disk if the unit carries no embedded source.
#[cold]
#[inline(never)]
fn load_source_line(cx: &Cx<'_>, frame: &ep9_vm::StackFrame<'_>, line_no: usize) -> Option<String> {
    if let Some(raw) = frame.source(cx) {
        let text = unwrapped(&raw);
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        return extract_line(text, line_no).map(str::to_owned);
    }
    if frame.is_eval() {
        return None;
    }
    let file = frame.file_name(cx)?;
    let path = match file.strip_prefix("file:") {
        Some(url) => file_url_path(url).ok(),
        None => Some(std::path::PathBuf::from(file)),
    }?;
    let meta = std::fs::metadata(&path).ok()?;
    if !path.is_absolute() || !meta.is_file() || meta.len() > MAX_SOURCE {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    extract_line(text, line_no).map(str::to_owned)
}

fn extract_line(text: &str, line_no: usize) -> Option<&str> {
    let line = line_no
        .checked_sub(1)
        .and_then(|i| text.split(['\n', '\u{2028}', '\u{2029}']).nth(i))?;
    Some(line.strip_suffix('\r').unwrap_or(line))
}

fn push_u32(out: &mut String, mut n: u32) {
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    loop {
        i -= 1;
        if let Some(slot) = buf.get_mut(i) {
            *slot = b'0' + (n % 10) as u8;
        }
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if let Some(tail) = buf.get(i..)
        && let Ok(s) = std::str::from_utf8(tail)
    {
        out.push_str(s);
    }
}

// ---- control-character escaping -------------------------------------------------------------------

const META: [&str; 32] = [
    "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007", "\\b",
    "", "", "\\u000b", "\\f", "", "\\u000e", "\\u000f", "\\u0010", "\\u0011", "\\u0012", "\\u0013",
    "\\u0014", "\\u0015", "\\u0016", "\\u0017", "\\u0018", "\\u0019", "\\u001a", "\\u001b",
    "\\u001c", "\\u001d", "\\u001e", "\\u001f",
];

fn escape_control_chars(units: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::<u16>::with_capacity(units.len());
    for &u in units {
        if u < 0x20 && u != 0x09 && u != 0x0a && u != 0x0d {
            if let Some(&esc) = META.get(usize::from(u)) {
                out.extend(esc.encode_utf16());
            }
        } else {
            out.push(u);
        }
    }
    out
}

// ---- plain UTF-16 JS line tokenizer (no regex) ----------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Name,
    String,
    Num,
    /// Keywords that behave as primary expressions before `/` (`this`, `super`, `null`, `true`, `false`).
    ValueKw,
    /// All other keywords (`if`, `return`, `typeof`, ...).
    Kw,
    Backtick,
    Slash,
    Dot,
    OptChain,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Semi,
    Other,
}

#[derive(Clone, Copy)]
struct Token {
    kind: Tok,
    start: usize,
    end: usize,
}

impl Tok {
    fn is_member_access(self) -> bool {
        matches!(
            self,
            Tok::Dot | Tok::OptChain | Tok::LBracket | Tok::RBracket
        )
    }

    fn is_member_name(self) -> bool {
        matches!(self, Tok::Name | Tok::String | Tok::Num)
    }

    /// Whether `/` following this token is division rather than a RegExp literal.
    fn precedes_division(self) -> bool {
        matches!(
            self,
            Tok::Name
                | Tok::Num
                | Tok::String
                | Tok::ValueKw
                | Tok::Backtick
                | Tok::Slash
                | Tok::RParen
                | Tok::RBracket
                | Tok::RBrace
        )
    }
}

/// Decodes the Unicode scalar (or lone surrogate) starting at `code[i]`, returning `(char_opt, width)`.
fn decode_at(code: &[u16], i: usize) -> (Option<char>, usize) {
    let Some(&u) = code.get(i) else {
        return (None, 0);
    };
    if (0xD800..=0xDBFF).contains(&u)
        && let Some(&lo) = code.get(i + 1)
        && (0xDC00..=0xDFFF).contains(&lo)
    {
        let cp = 0x10000 + ((u32::from(u) - 0xD800) << 10) + (u32::from(lo) - 0xDC00);
        return (char::from_u32(cp), 2);
    }
    (char::from_u32(u32::from(u)), 1)
}

fn is_ident_start(c: char) -> bool {
    c == '$' || c == '_' || c == '\\' || c == '#' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '$' || c == '_' || c == '\\' || c == '\u{200c}' || c == '\u{200d}' || c.is_alphanumeric()
}

fn is_ascii_digit(u: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&u)
}

fn is_number_cont(u: u16) -> bool {
    u == u16::from(b'.')
        || u == u16::from(b'_')
        || is_ascii_digit(u)
        || (u16::from(b'a')..=u16::from(b'z')).contains(&u)
        || (u16::from(b'A')..=u16::from(b'Z')).contains(&u)
}

fn classify_word(slice: &[u16]) -> Tok {
    // All JS keywords are ASCII of length <= 10.
    if slice.len() > 10 {
        return Tok::Name;
    }
    let mut buf = [0u8; 10];
    for (dst, &u) in buf.iter_mut().zip(slice.iter()) {
        if u > 0x7f {
            return Tok::Name;
        }
        *dst = u as u8;
    }
    let Some(bytes) = buf.get(..slice.len()) else {
        return Tok::Name;
    };
    match bytes {
        b"this" | b"super" | b"null" | b"true" | b"false" => Tok::ValueKw,
        b"break" | b"case" | b"catch" | b"continue" | b"debugger" | b"default" | b"do"
        | b"else" | b"finally" | b"for" | b"function" | b"if" | b"return" | b"switch"
        | b"throw" | b"try" | b"var" | b"const" | b"while" | b"with" | b"new" | b"class"
        | b"extends" | b"export" | b"import" | b"in" | b"instanceof" | b"typeof" | b"void"
        | b"delete" => Tok::Kw,
        _ => Tok::Name,
    }
}

fn skip_space_and_comments(code: &[u16], mut i: usize) -> usize {
    let len = code.len();
    while i < len {
        let (ch, w) = decode_at(code, i);
        if ch.is_some_and(is_js_whitespace) {
            i += w;
            continue;
        }
        if code.get(i) == Some(&u16::from(b'/')) {
            if code.get(i + 1) == Some(&u16::from(b'/')) {
                return len;
            }
            if code.get(i + 1) == Some(&u16::from(b'*')) {
                i += 2;
                while i < len {
                    if code.get(i) == Some(&u16::from(b'*'))
                        && code.get(i + 1) == Some(&u16::from(b'/'))
                    {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }
        break;
    }
    i
}

/// Scans to the end of a string, template literal, or RegExp literal starting at `code[start]`.
/// Uses bounded nesting depth for `${ ... }` template interpolations to prevent stack overflow on
/// pathological input.
fn end_of_quoted(code: &[u16], start: usize, depth: u32) -> usize {
    let Some(&quote) = code.get(start) else {
        return code.len();
    };
    let mut in_class = false;
    let mut at = start + 1;
    while at < code.len() {
        let Some(&c) = code.get(at) else {
            break;
        };
        if c == u16::from(b'\\') {
            at += 2;
            continue;
        }
        if quote == u16::from(b'`')
            && c == u16::from(b'$')
            && code.get(at + 1) == Some(&u16::from(b'{'))
        {
            if depth >= 64 {
                return code.len();
            }
            let mut inner_i = at + 1;
            let mut inner_last: Option<Tok> = None;
            let mut brace_depth: usize = 0;
            while let Some(tok) = next_token(code, &mut inner_i, &mut inner_last, depth + 1) {
                if tok.kind == Tok::LBrace {
                    brace_depth += 1;
                } else if tok.kind == Tok::RBrace {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        at = tok.end;
                        break;
                    }
                }
            }
            if brace_depth != 0 {
                return code.len();
            }
            continue;
        }
        if quote == u16::from(b'/') && (c == u16::from(b'[') || c == u16::from(b']')) {
            in_class = c == u16::from(b'[');
        } else if c == quote && !in_class {
            return at + 1;
        }
        at += 1;
    }
    code.len()
}

#[cold]
#[inline(never)]
fn next_token(code: &[u16], i: &mut usize, last: &mut Option<Tok>, depth: u32) -> Option<Token> {
    let start = skip_space_and_comments(code, *i);
    if start >= code.len() {
        *i = code.len();
        return None;
    }
    let &c = code.get(start)?;
    let (ch, w) = decode_at(code, start);
    let kind;
    let end;

    if ch.is_some_and(is_ident_start) {
        let mut pos = start + w;
        while pos < code.len() {
            let (nc, nw) = decode_at(code, pos);
            if nc.is_some_and(is_ident_continue) {
                pos += nw;
            } else {
                break;
            }
        }
        end = pos;
        let is_prop = matches!(*last, Some(Tok::Dot | Tok::OptChain));
        kind = if is_prop {
            Tok::Name
        } else {
            code.get(start..end).map_or(Tok::Name, classify_word)
        };
    } else if is_ascii_digit(c)
        || (c == u16::from(b'.') && code.get(start + 1).is_some_and(|&n| is_ascii_digit(n)))
    {
        let mut pos = start + 1;
        while code.get(pos).is_some_and(|&n| is_number_cont(n)) {
            pos += 1;
        }
        end = pos;
        kind = Tok::Num;
    } else if c == u16::from(b'"')
        || c == u16::from(b'\'')
        || c == u16::from(b'`')
        || (c == u16::from(b'/') && !last.is_some_and(Tok::precedes_division))
    {
        end = end_of_quoted(code, start, depth);
        kind = if c == u16::from(b'"') || c == u16::from(b'\'') {
            Tok::String
        } else if c == u16::from(b'`') {
            Tok::Backtick
        } else {
            Tok::Slash
        };
    } else if c == u16::from(b'?')
        && code.get(start + 1) == Some(&u16::from(b'.'))
        && !code.get(start + 2).is_some_and(|&n| is_ascii_digit(n))
    {
        end = start + 2;
        kind = Tok::OptChain;
    } else if c == u16::from(b'.')
        && code.get(start + 1) == Some(&u16::from(b'.'))
        && code.get(start + 2) == Some(&u16::from(b'.'))
    {
        end = start + 3;
        kind = Tok::Other;
    } else {
        end = start + 1;
        kind = match c as u8 {
            b'.' if c <= 0x7f => Tok::Dot,
            b'(' if c <= 0x7f => Tok::LParen,
            b')' if c <= 0x7f => Tok::RParen,
            b'[' if c <= 0x7f => Tok::LBracket,
            b']' if c <= 0x7f => Tok::RBracket,
            b'{' if c <= 0x7f => Tok::LBrace,
            b'}' if c <= 0x7f => Tok::RBrace,
            b';' if c <= 0x7f => Tok::Semi,
            _ => Tok::Other,
        };
    }

    *i = end;
    *last = Some(kind);
    Some(Token { kind, start, end })
}

/// Extracts the expression at `start_col` (0-based UTF-16 code units) on a single source line,
/// matching Node 24.22.1 `getFirstExpression`.
pub(super) fn get_first_expression(code: &[u16], start_col: usize) -> Vec<u16> {
    let mut last_token: Option<Token> = None;
    let mut first_member_name: Option<Token> = None;
    let mut terminating_col: Option<usize> = None;
    let mut paren_lvl: isize = 0;

    let mut i = 0usize;
    let mut last_tok: Option<Tok> = None;
    while let Some(token) = next_token(code, &mut i, &mut last_tok, 0) {
        if token.start < start_col {
            if token.kind == Tok::Semi {
                first_member_name = None;
                continue;
            }
            if token.kind.is_member_access() && last_token.is_some_and(|t| t.kind == Tok::Name) {
                if first_member_name.is_none() {
                    first_member_name = last_token;
                }
            } else if !token.kind.is_member_access() && !token.kind.is_member_name() {
                first_member_name = None;
            }
            last_token = Some(token);
            continue;
        }

        if token.kind == Tok::LParen {
            paren_lvl += 1;
            continue;
        }
        if token.kind == Tok::RParen {
            paren_lvl -= 1;
            if paren_lvl == 0 {
                terminating_col = Some(token.start + 1);
                break;
            }
            continue;
        }
        if token.kind == Tok::Semi {
            // Node 24.22.1 passes the token object to slice(), yielding an empty string.
            let empty: Vec<u16> = Vec::new();
            return empty;
        }
    }

    let start = first_member_name.map_or(start_col, |t| t.start);
    let end = terminating_col.unwrap_or(code.len()).min(code.len());
    if start >= end {
        let empty: Vec<u16> = Vec::new();
        return empty;
    }
    let out: Vec<u16> = code.get(start..end).map_or_else(Vec::new, |s| s.to_vec());
    out
}

impl<'s> Data<'s> {
    fn expressions_map(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, ep9_vm::JsObject>> {
        if let Some(m) = self.get(cx, Item::Expressions).as_object() {
            return Ok(m);
        }
        let m = cx.new_collection(Local::null(), ObjectClass::Map);
        self.set(cx, Item::Expressions, m);
        Ok(m)
    }
}
