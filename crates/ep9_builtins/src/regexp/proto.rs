//! `%RegExp.prototype%` methods and accessors (§22.2.6): exec, test, toString, flags, source
//! and the eight flag accessors (RegExpHasFlag, §22.2.6.4.1).

use ep9_vm::{
    Args, Cx, FlatStr, IntrinsicId, JsObject, JsResult, JsStr, Local, ObjectClass, RegExpUse,
};

use super::exec::{self, flag, is_regexp_object, slot};
use super::fast;
use super::symbols::{FLAG_GETTERS, FlagText};

/// The this value as an Object, else a TypeError naming the method `what` (V8's text).
fn this_object<'s>(cx: &mut Cx<'s>, this: Local<'s>, what: &str) -> JsResult<Local<'s, JsObject>> {
    match this.as_object() {
        Some(o) => Ok(o),
        None => {
            let shown = cx.shown(this);
            let msg = match what.ends_with(" getter") {
                true => format!("{what} called on non-object {shown}"),
                false => format!("Method {what} called on incompatible receiver {shown}"),
            };
            Err(cx.throw_type_error(&msg))
        }
    }
}

/// RegExp.prototype.exec ( string ) (§22.2.6.2).
pub(super) fn exec<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = fast::exec_direct(cx, this, args.get(0), RegExpUse::Exec) {
        return Ok(r);
    }
    // (ToString of a primitive runs no JS, and the receiver check is part of `fast::ask`)
    let text = match args.get(0) {
        v if v.is_undefined_or_null() => cx.to_string(v)?.value(),
        v => v,
    };
    if let Some((r, s, f)) = fast::ask_for_string(cx, text, this, RegExpUse::Exec) {
        return fast::exec(cx, r, s, f);
    }
    // 1. Let R be the this value.
    // 2. Perform ? RequireInternalSlot(R, [[RegExpMatcher]]).
    let r = match this.as_object() {
        Some(o) if is_regexp_object(cx, o) => o,
        _ => {
            let shown = cx.shown(this);
            let msg =
                format!("Method RegExp.prototype.exec called on incompatible receiver {shown}");
            return Err(cx.throw_type_error(&msg));
        }
    };
    // 3. Let S be ? ToString(string).
    let s = cx.to_string(args.get(0))?;
    // 4. Return ? RegExpBuiltinExec(R, S).
    match exec::builtin_match(cx, r, s)? {
        None => Ok(Local::null()),
        Some(m) => {
            let bits = exec::flag_bits(cx, r)?;
            Ok(exec::result_array(cx, s, &m, bits)?.value())
        }
    }
}

/// RegExp.prototype.test ( S ) (§22.2.6.16).
pub(super) fn test<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(hit) = fast::test_direct(cx, this, args.get(0)) {
        return Ok(Local::boolean(hit));
    }
    if let Some((r, s, f)) = fast::ask_for_string(cx, args.get(0), this, RegExpUse::Test) {
        return Ok(Local::boolean(fast::test(cx, r, s, f)?));
    }
    // 1. Let R be the this value.
    // 2. If R is not an Object, throw a TypeError exception.
    let r = this_object(cx, this, "RegExp.prototype.test")?;
    // 3. Let string be ? ToString(S).
    let s = cx.to_string(args.get(0))?;
    // 4. Let match be ? RegExpExec(R, string).
    let m = exec::regexp_exec(cx, r, s)?;
    // 5. If match is not null, return true; else return false.
    Ok(Local::boolean(!matches!(m, exec::Exec::Null)))
}

/// RegExp.prototype.toString ( ) (§22.2.6.17).
pub(super) fn to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let R be the this value.
    // 2. If R is not an Object, throw a TypeError exception.
    let r = this_object(cx, this, "RegExp.prototype.toString")?;
    // 3. Let pattern be ? ToString(? Get(R, "source")).
    let source = cx.get(r, "source")?;
    let pattern = cx.to_string(source)?;
    // 4. Let flags be ? ToString(? Get(R, "flags")).
    let flags = cx.get(r, "flags")?;
    let flags = cx.to_string(flags)?;
    // 5. Let result be the string-concatenation of "/", pattern, "/", and flags.
    let slash = cx.key("/").value().as_string().expect("the key is a text");
    // 6. Return result.
    Ok(cx.concat_all(&[slash, pattern, slash, flags])?.value())
}

/// [`flags`] of an unmodified RegExp whose `[[OriginalFlags]]` has the letters in the order of the getter: that string.
/// `None` before the first call of [`flags`], which makes the check of the prototype. No GC point, no JS.
#[inline(always)]
pub(crate) fn plain_flags<'s>(cx: &mut Cx<'s>, r: Local<'s>) -> Option<Local<'s>> {
    let o = r.as_object()?;
    if !cx.regexp_has_checked_flags(o, &FLAG_GETTERS) {
        return None;
    }
    let text = cx.slots(o, ObjectClass::RegExp)?.get(slot::FLAGS);
    let JsStr::Latin1(letters) = cx.json_units(text.downcast::<FlatStr>()?) else {
        return None;
    };
    letters.is_sorted().then_some(text)
}

/// get RegExp.prototype.flags (§22.2.6.4).
pub(super) fn flags<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let R be the this value.
    // 2. If R is not an Object, throw a TypeError exception.
    let r = this_object(cx, this, "RegExp.prototype.flags getter")?;
    // (an unmodified RegExp: each Get below would run the getter of this realm for the flag)
    if cx.regexp_has_initial_flags(r, &FLAG_GETTERS) {
        if let Some(slots) = cx.slots(r, ObjectClass::RegExp) {
            let text = slots.get(slot::FLAGS);
            if let Some(flat) = text.downcast::<FlatStr>()
                && let JsStr::Latin1(letters) = cx.json_units(flat)
                && letters.is_sorted()
            {
                return Ok(text);
            }
        }
        let text = FlagText::of_bits(exec::flag_bits(cx, r)?);
        return Ok(cx.new_string_utf16(&text)?.value());
    }
    // 3. Let codeUnits be a new empty List.
    let mut code_units = String::new();
    // 4-11. For each of hasIndices (d), global (g), ignoreCase (i), multiline (m), dotAll
    //    (s), unicode (u), unicodeSets (v), sticky (y): if ToBoolean(? Get(R, name)) is
    //    true, append the code unit.
    for (name, c) in [
        ("hasIndices", 'd'),
        ("global", 'g'),
        ("ignoreCase", 'i'),
        ("multiline", 'm'),
        ("dotAll", 's'),
        ("unicode", 'u'),
        ("unicodeSets", 'v'),
        ("sticky", 'y'),
    ] {
        let v = cx.get(r, name)?;
        if cx.to_boolean(v) {
            code_units.push(c);
        }
    }
    // 12. Return the String value whose code units are the elements of the List codeUnits.
    Ok(cx.new_string(&code_units)?.value())
}

/// RegExpHasFlag ( R, codeUnit ) (§22.2.6.4.1) for the flag bit `bit`; `name` is the accessor
/// for the error text.
fn has_flag<'s>(cx: &mut Cx<'s>, this: Local<'s>, bit: u8, name: &str) -> JsResult<Local<'s>> {
    // (The error texts are built only on the error paths: the flags getter calls these
    // getters on every @@replace, @@match and @@split.)
    // 1. If R is not an Object, throw a TypeError exception.
    let Some(r) = this.as_object() else {
        let shown = cx.shown(this);
        let msg = format!("RegExp.prototype.{name} getter called on non-object {shown}");
        return Err(cx.throw_type_error(&msg));
    };
    // 2. If R does not have an [[OriginalFlags]] internal slot, then
    if !is_regexp_object(cx, r) {
        //    a. If SameValue(R, %RegExp.prototype%) is true, return undefined.
        let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
        if cx.same_value(r, proto) {
            return Ok(Local::undefined());
        }
        //    b. Otherwise, throw a TypeError exception.
        let msg = format!("RegExp.prototype.{name} getter called on non-RegExp object");
        return Err(cx.throw_type_error(&msg));
    }
    // 3. Let flags be R.[[OriginalFlags]].
    // 4. If flags contains codeUnit, return true.
    // 5. Return false.
    let bits = exec::flag_bits(cx, r)?;
    Ok(Local::boolean(bits & bit != 0))
}

/// Defines the getter of one flag accessor (§22.2.6.3, .5-.7, .9, .12, .15, .18, .19).
macro_rules! flag_getter {
    ($(#[$doc:meta])* $fn:ident, $bit:expr, $name:literal) => {
        $(#[$doc])*
        pub(super) fn $fn<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            _args: Args<'s>,
            _new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            has_flag(cx, this, $bit, $name)
        }
    };
}

flag_getter! {
    /// get RegExp.prototype.dotAll (§22.2.6.3): RegExpHasFlag(R, "s").
    dot_all, flag::DOT_ALL, "dotAll"
}
flag_getter! {
    /// get RegExp.prototype.global (§22.2.6.5): RegExpHasFlag(R, "g").
    global, flag::GLOBAL, "global"
}
flag_getter! {
    /// get RegExp.prototype.hasIndices (§22.2.6.6): RegExpHasFlag(R, "d").
    has_indices, flag::HAS_INDICES, "hasIndices"
}
flag_getter! {
    /// get RegExp.prototype.ignoreCase (§22.2.6.7): RegExpHasFlag(R, "i").
    ignore_case, flag::IGNORE_CASE, "ignoreCase"
}
flag_getter! {
    /// get RegExp.prototype.multiline (§22.2.6.9): RegExpHasFlag(R, "m").
    multiline, flag::MULTILINE, "multiline"
}
flag_getter! {
    /// get RegExp.prototype.sticky (§22.2.6.15): RegExpHasFlag(R, "y").
    sticky, flag::STICKY, "sticky"
}
flag_getter! {
    /// get RegExp.prototype.unicode (§22.2.6.18): RegExpHasFlag(R, "u").
    unicode, flag::UNICODE, "unicode"
}
flag_getter! {
    /// get RegExp.prototype.unicodeSets (§22.2.6.19): RegExpHasFlag(R, "v").
    unicode_sets, flag::UNICODE_SETS, "unicodeSets"
}

/// RegExp.escape ( S ) (§22.2.5.1, ES2025).
pub(super) fn escape<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If S is not a String, throw a TypeError exception.
    let Some(s) = args.get(0).as_string() else {
        return Err(cx.throw_type_error("RegExp.escape requires a string"));
    };
    let flat = cx.flatten(s)?;
    if let JsStr::Latin1(text) = cx.json_units(flat)
        && text.len() <= MOST_ESCAPED
        && text.is_ascii()
    {
        // (each character gives at most 4)
        let (mut few, mut more) = ([0; FEW_ESCAPED], Vec::new());
        let room = text.len() * 4;
        let out = match few.get_mut(..room) {
            Some(out) => out,
            None => {
                more.resize(room, 0);
                &mut more[..]
            }
        };
        let n = escape_ascii(text, out);
        return Ok(cx.new_string_latin1(&out[..n])?.value());
    }
    let units = crate::string::units(cx, s)?;
    // The longest string the VM makes is checked before the buffer grows (the rule of the
    // string builders, `crate::string::MAX_LENGTH`; Codex M5-P2 r1 regexp2 2).
    let Some(escaped) = escape_units(&units, crate::string::MAX_LENGTH) else {
        return Err(cx.throw_range_error("Invalid string length"));
    };
    Ok(cx.new_string_utf16(&escaped)?.value())
}

/// The longest text of [`escape_ascii`], and the room for a result on the stack.
const MOST_ESCAPED: usize = 1 << 14;
const FEW_ESCAPED: usize = 256;

/// How RegExp.escape writes an ASCII character (`encode_for_regexp_escape`): 0 for itself, the letter behind a `\`, or
/// [`HEX_ESCAPE`] for `\xHH`.
const ESCAPES: [u8; 128] = {
    let mut t = [0; 128];
    let hex = b",-=<>#&!%:;@~'`\" ";
    let mut i = 0;
    while i < hex.len() {
        t[hex[i] as usize] = HEX_ESCAPE;
        i += 1;
    }
    let syntax = b"^$\\.*+?()[]{}|/";
    i = 0;
    while i < syntax.len() {
        t[syntax[i] as usize] = syntax[i];
        i += 1;
    }
    t[0x09] = b't';
    t[0x0A] = b'n';
    t[0x0B] = b'v';
    t[0x0C] = b'f';
    t[0x0D] = b'r';
    t
};
const HEX_ESCAPE: u8 = 1;

/// [`escape_units`] of an ASCII text in `out`, which has room for 4 bytes for each character: the length.
fn escape_ascii(text: &[u8], out: &mut [u8]) -> usize {
    let hex = |c: u8| {
        let digit = |d: u8| b"0123456789abcdef"[usize::from(d)];
        [b'\\', b'x', digit(c >> 4), digit(c & 15)]
    };
    let mut n = 0;
    for (i, &c) in text.iter().enumerate() {
        let to = &mut out[n..n + 4];
        n += match ESCAPES[usize::from(c)] {
            _ if i == 0 && c.is_ascii_alphanumeric() => {
                to.copy_from_slice(&hex(c));
                4
            }
            HEX_ESCAPE => {
                to.copy_from_slice(&hex(c));
                4
            }
            0 => {
                to[0] = c;
                1
            }
            letter => {
                to[..2].copy_from_slice(&[b'\\', letter]);
                2
            }
        };
    }
    n
}

/// Steps 2-5 of RegExp.escape (§22.2.5.1) on the code units of S, or `None` if the result
/// would be longer than `max` code units. Two passes: the exact length first (each code
/// point's escape into a small scratch buffer, stopping past `max`), then one allocation of
/// that length, so a long input never grows a buffer past `max` (up to 6 units per input
/// unit: a lone surrogate is `\uXXXX`).
pub(crate) fn escape_units(s: &[u16], max: usize) -> Option<Vec<u16>> {
    let mut len = 0usize;
    let mut one: Vec<u16> = Vec::with_capacity(12);
    for (i, c) in char::decode_utf16(s.iter().copied()).enumerate() {
        let c = match c {
            Ok(ch) => u32::from(ch),
            Err(e) => u32::from(e.unpaired_surrogate()),
        };
        one.clear();
        if i == 0 && c < 0x80 && (c as u8).is_ascii_alphanumeric() {
            push_hex_escape(&mut one, 'x', c, 2);
        } else {
            encode_for_regexp_escape(&mut one, c);
        }
        len += one.len();
        if len > max {
            return None;
        }
    }
    // 2. Let escaped be the empty String.
    let mut escaped: Vec<u16> = Vec::with_capacity(len);
    // 3. Let cpList be StringToCodePoints(S).
    // 4. For each code point c in cpList, do
    for c in char::decode_utf16(s.iter().copied()) {
        let c = match c {
            Ok(ch) => u32::from(ch),
            Err(e) => u32::from(e.unpaired_surrogate()),
        };
        // a. If escaped is the empty String, and c is matched by either DecimalDigit or
        //    AsciiLetter, then
        //    i-v. escaped = "\x" + the two lowercase hex digits of c.
        if escaped.is_empty() && c < 0x80 && (c as u8).is_ascii_alphanumeric() {
            push_hex_escape(&mut escaped, 'x', c, 2);
        } else {
            // b. Else, set escaped to escaped + EncodeForRegExpEscape(c).
            encode_for_regexp_escape(&mut escaped, c);
        }
    }
    // 5. Return escaped.
    debug_assert_eq!(escaped.len(), len);
    Some(escaped)
}

/// Appends `\`, `letter` and `value` as `digits` lowercase hex digits.
fn push_hex_escape(out: &mut Vec<u16>, letter: char, value: u32, digits: usize) {
    out.push(u16::from(b'\\'));
    out.push(letter as u16);
    for k in (0..digits).rev() {
        let d = (value >> (4 * k)) & 0xF;
        out.push(char::from_digit(d, 16).expect("a hex digit") as u16);
    }
}

/// EncodeForRegExpEscape ( c ) (§22.2.5.1.1), appended to `out`.
fn encode_for_regexp_escape(out: &mut Vec<u16>, c: u32) {
    // 1. If c is matched by SyntaxCharacter or c is U+002F (SOLIDUS), then
    //    a. Return the string-concatenation of 0x005C (REVERSE SOLIDUS) and
    //       UTF16EncodeCodePoint(c).
    if c < 0x80 && b"^$\\.*+?()[]{}|/".contains(&(c as u8)) {
        out.extend([u16::from(b'\\'), c as u16]);
        return;
    }
    // 2. If c is the code point listed in some cell of the "Code Point" column of Table 67
    //    (ControlEscape), then return 0x005C followed by the ControlEscape letter.
    let control = match c {
        0x09 => Some(b't'),
        0x0A => Some(b'n'),
        0x0B => Some(b'v'),
        0x0C => Some(b'f'),
        0x0D => Some(b'r'),
        _ => None,
    };
    if let Some(letter) = control {
        out.extend([u16::from(b'\\'), u16::from(letter)]);
        return;
    }
    // 3. Let otherPunctuators be the string-concatenation of ",-=<>#&!%:;@~'`" and the code
    //    unit 0x0022 (QUOTATION MARK).
    // 4. Let toEscape be StringToCodePoints(otherPunctuators).
    let other = c < 0x80 && b",-=<>#&!%:;@~'`\"".contains(&(c as u8));
    // 5. If toEscape contains c, c is matched by either WhiteSpace or LineTerminator, or c
    //    has the same numeric value as a leading surrogate or trailing surrogate, then
    if other || is_white_space_or_line_terminator(c) || (0xD800..=0xDFFF).contains(&c) {
        //  a. Let cNum be the numeric value of c.
        //  b. If cNum ≤ 0xFF, then return "\x" and StringPad(Number::toString(cNum, 16),
        //     2, "0", start).
        if c <= 0xFF {
            push_hex_escape(out, 'x', c, 2);
            return;
        }
        //  c. Let escaped be the empty String.
        //  d. Let codeUnits be UTF16EncodeCodePoint(c).
        //  e. For each code unit cu of codeUnits: escaped += UnicodeEscape(cu).
        //  f. Return escaped.
        let mut buf = [0u16; 2];
        let units: &[u16] = match char::from_u32(c) {
            Some(ch) => ch.encode_utf16(&mut buf),
            None => {
                buf[0] = c as u16;
                &buf[..1]
            }
        };
        for &cu in units {
            push_hex_escape(out, 'u', u32::from(cu), 4);
        }
        return;
    }
    // 6. Return UTF16EncodeCodePoint(c).
    match char::from_u32(c) {
        Some(ch) => {
            let mut buf = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buf));
        }
        None => out.push(c as u16),
    }
}

/// WhiteSpace (§12.2: TAB, VT, FF, ZWNBSP, any Zs code point) or LineTerminator (§12.3: LF,
/// CR, LS, PS).
fn is_white_space_or_line_terminator(c: u32) -> bool {
    // TAB, LF, VT, FF, CR; SP, NBSP; the Zs block and LS, PS; ZWNBSP.
    matches!(c, 0x09..=0x0D | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029)
        || matches!(c, 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

/// get RegExp.prototype.source (§22.2.6.13).
pub(super) fn source<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let R be the this value.
    // 2. If R is not an Object, throw a TypeError exception.
    let r = this_object(cx, this, "RegExp.prototype.source getter")?;
    // 3. If R does not have an [[OriginalSource]] internal slot, then
    if !is_regexp_object(cx, r) {
        //    a. If SameValue(R, %RegExp.prototype%) is true, return "(?:)".
        let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
        if cx.same_value(r, proto) {
            return Ok(cx.new_string("(?:)")?.value());
        }
        //    b. Otherwise, throw a TypeError exception.
        let msg = "RegExp.prototype.source getter called on non-RegExp object";
        return Err(cx.throw_type_error(msg));
    }
    // 4. Assert: R has an [[OriginalFlags]] internal slot.
    // 5. Let src be R.[[OriginalSource]].
    // 6. Let flags be R.[[OriginalFlags]].
    let src = cx.slot(r, ObjectClass::RegExp, slot::SOURCE)?;
    let src = src.as_string().expect("[[OriginalSource]] is a string");
    if cx.string_len(src) == 0 {
        return Ok(cx.key("(?:)").value());
    }
    let nested = exec::flag_bits(cx, r)? & flag::UNICODE_SETS != 0;
    let flat = cx.flatten(src)?;
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            if source_needs_no_escape_latin1(bytes, || nested) {
                return Ok(src.value());
            }
            let mut few = [0u8; 256];
            let mut more = Vec::new();
            let room = bytes.len().saturating_mul(2);
            let out = match few.get_mut(..room) {
                Some(buf) => buf,
                None => {
                    more.resize(room, 0);
                    &mut more[..]
                }
            };
            let n = escape_pattern_latin1(bytes, nested, out);
            return Ok(cx.new_string_latin1(&out[..n])?.value());
        }
        JsStr::Utf16(units) => {
            if source_needs_no_escape_utf16(units, || nested) {
                return Ok(src.value());
            }
        }
    }
    let src = crate::string::units(cx, src)?;
    // 7. Return EscapeRegExpPattern(src, flags).
    Ok(cx.new_string_utf16(&escape_pattern(&src, nested))?.value())
}

/// Byte classification for [`latin1_plain_source`]: 0 for ordinary bytes, 1 for `\`, 2 for
/// line terminators (`\n`/`\r`), 3 for `/`, 4 for `[`, 5 for `]`.
const PLAIN_SOURCE_TAG: [u8; 256] = {
    let mut t = [0u8; 256];
    t[b'\\' as usize] = 1;
    t[0x0A] = 2;
    t[0x0D] = 2;
    t[b'/' as usize] = 3;
    t[b'[' as usize] = 4;
    t[b']' as usize] = 5;
    t
};

/// Fast table-driven check for whether [`escape_pattern`] leaves a Latin-1 `src` unchanged.
/// Returns `None` only when a nested `[` appears inside `[...]` (which depends on the `/v` flag).
#[inline(always)]
fn latin1_plain_source(src: &[u8]) -> Option<bool> {
    if src.is_empty() {
        return Some(false);
    }
    let mut i = 0usize;
    let mut class_depth = 0usize;
    while i < src.len() {
        let tag = PLAIN_SOURCE_TAG[usize::from(src[i])];
        if tag == 0 {
            i += 1;
            continue;
        }
        match tag {
            1 => {
                if let Some(&next) = src.get(i + 1)
                    && (next == 0x0A || next == 0x0D)
                {
                    return Some(false);
                }
                i += 2;
                continue;
            }
            2 => return Some(false),
            3 => {
                if class_depth == 0 {
                    return Some(false);
                }
            }
            4 => {
                if class_depth == 0 {
                    class_depth = 1;
                } else {
                    return None;
                }
            }
            _ => {
                class_depth = class_depth.saturating_sub(1);
            }
        }
        i += 1;
    }
    Some(true)
}

/// The `source` of the RegExp `r` if [`escape_pattern`] leaves its `[[OriginalSource]]` unchanged.
/// Handles already-escaped `\/` and `/` inside character classes (`[...]`) with no allocation.
#[inline(always)]
pub(crate) fn plain_source<'s>(cx: &Cx<'s>, r: Local<'s>) -> Option<Local<'s>> {
    let slots = cx.slots(r, ObjectClass::RegExp)?;
    let src = slots.get(slot::SOURCE);
    let flat = src.downcast::<FlatStr>()?;
    let unchanged = match cx.json_units(flat) {
        JsStr::Latin1(bytes) => match latin1_plain_source(bytes) {
            Some(ok) => ok,
            None => source_needs_no_escape_latin1(bytes, || {
                slots
                    .get(slot::RECORD)
                    .as_int32()
                    .is_some_and(|bits| (bits as u8) & flag::UNICODE_SETS != 0)
            }),
        },
        JsStr::Utf16(units) => source_needs_no_escape_utf16(units, || {
            slots
                .get(slot::RECORD)
                .as_int32()
                .is_some_and(|bits| (bits as u8) & flag::UNICODE_SETS != 0)
        }),
    };
    unchanged.then_some(src)
}

/// True iff [`escape_pattern`] returns the exact same code units as `src` (Latin-1).
/// `nested` is evaluated lazily only when a `[` appears inside an open character class.
fn source_needs_no_escape_latin1(src: &[u8], nested: impl FnOnce() -> bool) -> bool {
    if let Some(ok) = latin1_plain_source(src) {
        return ok;
    }
    let is_nested = nested();
    let (mut i, mut class_depth) = (0, 0usize);
    while i < src.len() {
        let tag = PLAIN_SOURCE_TAG[usize::from(src[i])];
        if tag == 0 {
            i += 1;
            continue;
        }
        match tag {
            1 => {
                if let Some(&next) = src.get(i + 1)
                    && (next == 0x0A || next == 0x0D)
                {
                    return false;
                }
                i += 2;
                continue;
            }
            2 => return false,
            3 => {
                if class_depth == 0 {
                    return false;
                }
            }
            4 => {
                if class_depth == 0 || is_nested {
                    class_depth += 1;
                }
            }
            _ => {
                class_depth = class_depth.saturating_sub(1);
            }
        }
        i += 1;
    }
    true
}

/// True iff [`escape_pattern`] returns the exact same code units as `src` (UTF-16).
/// `nested` is evaluated lazily only when a `[` appears inside an open character class.
fn source_needs_no_escape_utf16(src: &[u16], nested: impl FnOnce() -> bool) -> bool {
    if src.is_empty() {
        return false;
    }
    let (mut i, mut class_depth) = (0, 0usize);
    let mut nested = Some(nested);
    let mut is_nested = false;
    while i < src.len() {
        let c = src[i];
        if c == u16::from(b'\\') {
            if let Some(&next) = src.get(i + 1)
                && matches!(next, 0x0A | 0x0D | 0x2028 | 0x2029)
            {
                return false;
            }
            i += 2;
            continue;
        }
        if matches!(c, 0x0A | 0x0D | 0x2028 | 0x2029) {
            return false;
        }
        if c == u16::from(b'/') {
            if class_depth == 0 {
                return false;
            }
        } else if c == u16::from(b'[') {
            if class_depth == 0 {
                class_depth = 1;
            } else {
                if let Some(f) = nested.take() {
                    is_nested = f();
                }
                if is_nested {
                    class_depth += 1;
                }
            }
        } else if c == u16::from(b']') && class_depth > 0 {
            class_depth -= 1;
        }
        i += 1;
    }
    true
}

/// [`escape_pattern`] for a non-empty Latin-1 `src`, writing into `out` (which has at least
/// `2 * src.len()` bytes): returns the bytes written. Every escaped form of a Latin-1 unit
/// (`\/`, `\n`, `\r`) is Latin-1.
fn escape_pattern_latin1(src: &[u8], nested: bool, out: &mut [u8]) -> usize {
    let (mut i, mut n, mut class_depth) = (0, 0, 0usize);
    while i < src.len() {
        let c = src[i];
        if c == b'\\' {
            out[n] = c;
            n += 1;
            if let Some(&next) = src.get(i + 1) {
                out[n] = match next {
                    0x0A => b'n',
                    0x0D => b'r',
                    other => other,
                };
                n += 1;
            }
            i += 2;
            continue;
        }
        match c {
            0x0A => {
                out[n] = b'\\';
                out[n + 1] = b'n';
                n += 2;
            }
            0x0D => {
                out[n] = b'\\';
                out[n + 1] = b'r';
                n += 2;
            }
            b'/' if class_depth == 0 => {
                out[n] = b'\\';
                out[n + 1] = b'/';
                n += 2;
            }
            _ => {
                if c == b'[' && (class_depth == 0 || nested) {
                    class_depth += 1;
                } else if c == b']' && class_depth > 0 {
                    class_depth -= 1;
                }
                out[n] = c;
                n += 1;
            }
        }
        i += 1;
    }
    n
}

/// EscapeRegExpPattern ( P, F ) (§22.2.6.13.1), as V8 writes it: `/` outside a class becomes
/// `\/`, a line terminator becomes `\n`, `\r`, `\u2028` or `\u2029` (after a backslash only
/// the letters are added), and the empty pattern is `(?:)`. `nested`: the `v` flag (classes
/// nest).
pub(crate) fn escape_pattern(src: &[u16], nested: bool) -> Vec<u16> {
    if src.is_empty() {
        return "(?:)".encode_utf16().collect();
    }
    let mut out = Vec::with_capacity(src.len() + 2);
    let (mut i, mut class_depth) = (0, 0usize);
    let escape_of = |u: u16| -> Option<&'static str> {
        match u {
            0x0A => Some("n"),
            0x0D => Some("r"),
            0x2028 => Some("u2028"),
            0x2029 => Some("u2029"),
            _ => None,
        }
    };
    while i < src.len() {
        let c = src[i];
        if c == u16::from(b'\\') {
            out.push(c);
            if let Some(&next) = src.get(i + 1) {
                match escape_of(next) {
                    Some(e) => out.extend(e.encode_utf16()),
                    None => out.push(next),
                }
            }
            i += 2;
            continue;
        }
        if let Some(e) = escape_of(c) {
            out.push(u16::from(b'\\'));
            out.extend(e.encode_utf16());
        } else if c == u16::from(b'/') && class_depth == 0 {
            out.extend([u16::from(b'\\'), c]);
        } else {
            if c == u16::from(b'[') && (class_depth == 0 || nested) {
                class_depth += 1;
            } else if c == u16::from(b']') && class_depth > 0 {
                class_depth -= 1;
            }
            out.push(c);
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        escape_pattern, escape_pattern_latin1, escape_units, source_needs_no_escape_latin1,
        source_needs_no_escape_utf16,
    };

    /// Codex M5-P2 r1 regexp2 2: the length is checked before the one allocation, at the
    /// bound itself (10 lone surrogates escape to 60 units).
    #[test]
    fn escape_checks_the_length_before_it_allocates() {
        let lone = [0xD800u16; 10];
        assert_eq!(escape_units(&lone, 59), None);
        let v = escape_units(&lone, 60).expect("60 units fit");
        assert_eq!((v.len(), v.capacity()), (60, 60));
        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let text = |v: Vec<u16>| String::from_utf16(&v).expect("UTF-16");
        assert_eq!(text(escape_units(&units("a.b"), 100).unwrap()), "\\x61\\.b");
        assert_eq!(escape_units(&units("a.b"), 6), None);
        assert_eq!(escape_units(&[], 0), Some(Vec::new()));
    }

    fn esc(s: &str, nested: bool) -> String {
        let units: Vec<u16> = s.encode_utf16().collect();
        String::from_utf16(&escape_pattern(&units, nested)).unwrap()
    }

    // Each pair is node v24.22.1's `new RegExp(p).source`.
    #[test]
    fn escape_regexp_pattern_matches_node() {
        for (p, want) in [
            ("/", "\\/"),
            ("\\/", "\\/"),
            ("[/]", "[/]"),
            ("[\\]/]", "[\\]/]"),
            ("\n", "\\n"),
            ("\\\n", "\\n"),
            ("\r", "\\r"),
            ("\u{2028}", "\\u2028"),
            ("\u{2029}", "\\u2029"),
            ("", "(?:)"),
            ("a/b[/]c/", "a\\/b[/]c\\/"),
            ("[\\/]", "[\\/]"),
            ("\\\\/", "\\\\\\/"),
            ("\\[/", "\\[\\/"),
        ] {
            assert_eq!(esc(p, false), want, "{p:?}");
        }
        assert_eq!(esc("[[a\\/]]/", true), "[[a\\/]]\\/");
    }

    #[test]
    fn plain_source_scanner_matches_escape_pattern() {
        let cases = [
            "",
            "abc",
            "hello\\/world\\d+",
            "/",
            "\\/",
            "[/]",
            "[\\]/]",
            "\n",
            "\\\n",
            "\r",
            "\\\r",
            "\u{2028}",
            "\\\u{2028}",
            "\u{2029}",
            "\\\u{2029}",
            "a/b[/]c/",
            "[\\/]",
            "\\\\/",
            "\\\\\\/",
            "\\[/",
            "[[a]/]",
            "[[a\\/]]/",
            "[[a\\/]]\\/",
            "abc\\",
            "[/a\nb]",
            "[\u{2028}]",
            "a\u{00e9}\\/b",
        ];
        for p in cases {
            for nested in [false, true] {
                let units: Vec<u16> = p.encode_utf16().collect();
                let escaped = escape_pattern(&units, nested);
                let unchanged = escaped == units;
                assert_eq!(
                    source_needs_no_escape_utf16(&units, || nested),
                    unchanged,
                    "utf16 p={p:?} nested={nested}"
                );
                if units.iter().all(|&u| u <= 0xFF) {
                    let bytes: Vec<u8> = units.iter().map(|&u| u as u8).collect();
                    assert_eq!(
                        source_needs_no_escape_latin1(&bytes, || nested),
                        unchanged,
                        "latin1 p={p:?} nested={nested}"
                    );
                    if !bytes.is_empty() {
                        let mut out = vec![0u8; bytes.len() * 2];
                        let n = escape_pattern_latin1(&bytes, nested, &mut out);
                        let got: Vec<u16> = out[..n].iter().map(|&b| u16::from(b)).collect();
                        assert_eq!(got, escaped, "escape_latin1 p={p:?} nested={nested}");
                    }
                }
            }
        }
    }
}
