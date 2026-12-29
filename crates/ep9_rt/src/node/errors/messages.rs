//! The messages of node's coded errors that a function of node makes (v24.22.1, `lib/internal/errors.js`:
//! `determineSpecificType`, `formatList`, `addNumericalSeparator` and the functions of the table). MIT
//! (THIRD-PARTY-LICENSE, "Node.js").
//!
//! | Rule | Why |
//! |---|---|
//! | A text is built from code units | a name or a value of a program can have a lone surrogate, which a Rust string cannot hold |
//! | Each read of a value runs once and in node's order, and its throw goes out | `constructor` and `name` can be getters of a program |

use std::borrow::Cow;

use ep9_vm::{Cx, FlatStr, JsResult, JsStr, JsString, Local};

use super::super::inspect;

/// A message that grows: a text of Rust, and code units from the first lone surrogate on.
#[derive(Default)]
pub(crate) struct Text {
    text: String,
    units: Option<Vec<u16>>,
}

impl Text {
    pub(crate) fn new() -> Text {
        Text {
            text: String::with_capacity(96),
            units: None,
        }
    }

    pub(crate) fn push(&mut self, s: &str) {
        match &mut self.units {
            None => self.text.push_str(s),
            Some(units) => units.extend(s.encode_utf16()),
        }
    }

    #[inline(never)]
    fn push_slice(&mut self, parts: &[&str]) {
        for part in parts {
            self.push(part);
        }
    }

    pub(crate) fn push_all<const N: usize>(&mut self, parts: [&str; N]) {
        self.push_slice(&parts);
    }

    pub(crate) fn push_units(&mut self, more: &[u16]) {
        let units = self.units.get_or_insert_with(|| {
            let text = std::mem::take(&mut self.text);
            text.encode_utf16().collect()
        });
        units.extend_from_slice(more);
    }

    #[inline(never)]
    pub(crate) fn push_js<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        let s = cx.flatten(s)?;
        match text_of(cx.json_units(s)) {
            Ok(text) => self.push(&text),
            Err(units) => self.push_units(units),
        }
        Ok(())
    }

    /// ToString(v), as in a template of JS.
    #[inline(never)]
    pub(crate) fn push_value<'s>(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
        let s = cx.to_string(v)?;
        self.push_js(cx, s)
    }

    /// The first `max` units of `s`, and "..." if it is longer.
    fn push_cut(&mut self, s: &str, max: usize) {
        if s.len() <= max || s.encode_utf16().nth(max).is_none() {
            return self.push(s);
        }
        let head: Vec<u16> = s.encode_utf16().take(max).collect();
        match text_of(JsStr::Utf16(&head)) {
            Ok(text) => self.push(&text),
            Err(units) => self.push_units(units),
        }
        self.push("...");
    }

    pub(crate) fn finish<'s>(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        match &self.units {
            None => cx.new_string(&self.text),
            Some(units) => cx.new_string_utf16(units),
        }
    }
}

/// The text of a string, or its units if one of them is a lone surrogate.
#[inline(never)]
fn text_of(s: JsStr<'_>) -> Result<Cow<'_, str>, &[u16]> {
    match s {
        JsStr::Latin1(bytes) => Ok(match str::from_utf8(bytes) {
            Ok(text) if text.is_ascii() => text.into(),
            _ => bytes.iter().map(|&b| char::from(b)).collect(),
        }),
        JsStr::Utf16(units) => match String::from_utf16(units) {
            Ok(text) => Ok(text.into()),
            Err(_) => Err(units),
        },
    }
}

/// A name or a class in a message. It holds no value of JS: words stand in lists of Rust, which the GC does
/// not see.
pub(crate) struct Word<'a> {
    text: Cow<'a, str>,
    /// The code units, if one of them is a lone surrogate (`text` has U+FFFD there).
    units: Option<Vec<u16>>,
}

impl<'a> From<&'a str> for Word<'a> {
    fn from(text: &'a str) -> Self {
        Word {
            text: text.into(),
            units: None,
        }
    }
}

impl Word<'_> {
    /// ToString(v).
    #[inline(never)]
    pub(super) fn of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Word<'static>> {
        let s = cx.to_string(v)?;
        let s = cx.flatten(s)?;
        Ok(match text_of(cx.json_units(s)) {
            Ok(text) => Word {
                text: text.into_owned().into(),
                units: None,
            },
            Err(units) => Word {
                text: String::from_utf16_lossy(units).into(),
                units: Some(units.to_vec()),
            },
        })
    }

    pub(super) fn push_to(&self, out: &mut Text) {
        match &self.units {
            Some(units) => out.push_units(units),
            None => out.push(&self.text),
        }
    }

    /// "property" for a name with a dot.
    fn noun(&self) -> &'static str {
        match self.text.contains('.') {
            true => "property",
            false => "argument",
        }
    }

    /// node's `kTypes`: the word stands for a result of `typeof`.
    fn is_type(&self) -> bool {
        matches!(
            &*self.text,
            "string"
                | "function"
                | "number"
                | "object"
                | "Function"
                | "Object"
                | "boolean"
                | "bigint"
                | "symbol"
        )
    }

    /// node's `classRegExp`: `/^[A-Z][a-zA-Z0-9]*$/`.
    fn is_class(&self) -> bool {
        self.text.starts_with(|c: char| c.is_ascii_uppercase())
            && self.text.bytes().all(|b| b.is_ascii_alphanumeric())
    }
}

/// node's `formatList(words, end)`: `A`, `A and B`, `A, B, and C`. This is the text before word `i` of `len`.
fn between(i: usize, len: usize, end: &'static str) -> [&'static str; 2] {
    if i == 0 {
        return ["", ""];
    }
    let end = if i + 1 == len { end } else { "" };
    [if len > 2 { ", " } else { " " }, end]
}

fn push_list(out: &mut Text, words: &[&Word<'_>]) {
    for (i, word) in words.iter().enumerate() {
        out.push_all(between(i, words.len(), "or "));
        word.push_to(out);
    }
}

/// `ERR_INVALID_ARG_TYPE`: `The "name" argument must be of type string. Received ..`.
pub(crate) fn invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    expected: &[Word<'_>],
    actual: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let mut out = Text::new();
    out.push("The ");
    if name.text.ends_with(" argument") {
        name.push_to(&mut out);
        out.push(" ");
    } else {
        out.push("\"");
        name.push_to(&mut out);
        out.push("\" ");
        out.push(name.noun());
        out.push(" ");
    }
    out.push("must be ");
    let (function, object): (Word<'_>, Word<'_>) = ("function".into(), "object".into());
    let class_object: Word<'_> = "Object".into();
    let mut types: Vec<&Word<'_>> = Vec::new();
    let mut instances: Vec<&Word<'_>> = Vec::new();
    let mut other: Vec<&Word<'_>> = Vec::new();
    for word in expected {
        if word.is_type() {
            types.push(match &*word.text {
                "Function" => &function,
                "Object" => &object,
                _ => word,
            });
        } else if word.is_class() {
            instances.push(word);
        } else {
            other.push(word);
        }
    }
    if !instances.is_empty()
        && let Some(at) = types.iter().position(|t| t.text == "object")
    {
        types.remove(at);
        instances.push(&class_object);
    }
    if !types.is_empty() {
        out.push(match types.len() {
            1 => "of type ",
            _ => "one of type ",
        });
        push_list(&mut out, &types);
        if !instances.is_empty() || !other.is_empty() {
            out.push(" or ");
        }
    }
    if !instances.is_empty() {
        out.push("an instance of ");
        push_list(&mut out, &instances);
        if !other.is_empty() {
            out.push(" or ");
        }
    }
    if let [first, rest @ ..] = &*other {
        if !rest.is_empty() {
            out.push("one of ");
        } else if first.text.to_lowercase() != first.text {
            out.push("an ");
        }
        push_list(&mut out, &other);
    }
    out.push(". Received ");
    push_type(cx, &mut out, actual)?;
    out.finish(cx)
}

/// `ERR_INVALID_ARG_VALUE`: `The argument 'name' is invalid. Received ..`.
pub(crate) fn invalid_arg_value<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    value: Local<'s>,
    reason: &Word<'_>,
) -> JsResult<Local<'s, JsString>> {
    let shown = inspect_default(cx, value)?;
    let mut out = Text::new();
    out.push("The ");
    out.push(name.noun());
    out.push(" '");
    name.push_to(&mut out);
    out.push("' ");
    reason.push_to(&mut out);
    out.push(". Received ");
    out.push_cut(&shown, 128);
    out.finish(cx)
}

/// `ERR_OUT_OF_RANGE`: `The value of "name" is out of range. It must be >= 0. Received ..`. With `whole`
/// the name is the whole first sentence.
pub(crate) fn out_of_range<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    range: &Word<'_>,
    value: Local<'s>,
    whole: bool,
) -> JsResult<Local<'s, JsString>> {
    const LARGE: f64 = 4_294_967_296.0;
    let number = value.as_number().filter(|n| n.trunc() == *n);
    let shown = if number.is_some_and(|n| n.is_finite() && n.abs() > LARGE) {
        grouped(&cx.to_rust_string(value)?)
    } else if cx.is_bigint(value) {
        let digits = cx.to_rust_string(value)?;
        // (more than 2^32 or less than its negative; the text is that of a whole number)
        let small = digits
            .parse::<i64>()
            .is_ok_and(|n| n.unsigned_abs() <= 1 << 32);
        match small {
            true => digits + "n",
            false => grouped(&digits) + "n",
        }
    } else {
        inspect_default(cx, value)?
    };
    let mut out = Text::new();
    if whole {
        name.push_to(&mut out);
    } else {
        out.push("The value of \"");
        name.push_to(&mut out);
        out.push("\" is out of range.");
    }
    out.push(" It must be ");
    range.push_to(&mut out);
    out.push(". Received ");
    out.push(&shown);
    out.finish(cx)
}

/// `ERR_MISSING_ARGS`: `The "a", "b", and "c" arguments must be specified`; a list of 2 is
/// `"a" or "b"`.
pub(crate) fn missing_args<'s>(
    cx: &mut Cx<'s>,
    all: &[Vec<Word<'_>>],
) -> JsResult<Local<'s, JsString>> {
    let mut out = Text::new();
    out.push("The ");
    for (i, names) in all.iter().enumerate() {
        out.push_all(between(i, all.len(), "and "));
        for (i, name) in names.iter().enumerate() {
            out.push(if i > 0 { " or \"" } else { "\"" });
            name.push_to(&mut out);
            out.push("\"");
        }
    }
    out.push(match all.len() {
        0 | 1 => " argument must be specified",
        _ => " arguments must be specified",
    });
    out.finish(cx)
}

/// `util.inspect(value)`, with the default options that a program can change.
pub(super) fn inspect_default<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    let mut options = inspect::Options::defaults(cx)?;
    options.finish();
    inspect::inspect_with(cx, v, &options)
}

/// node's `addNumericalSeparator`: `1_000_000`.
fn grouped(digits: &str) -> String {
    let from = usize::from(digits.starts_with('-'));
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > from && (digits.len() - i).is_multiple_of(3) {
            out.push('_');
        }
        out.push(c);
    }
    out
}

/// node's `determineSpecificType(v)`: what an argument check found.
pub(crate) fn push_type<'s>(cx: &mut Cx<'s>, out: &mut Text, v: Local<'s>) -> JsResult<()> {
    if v.is_null() {
        out.push("null");
        return Ok(());
    }
    if v.is_undefined() {
        out.push("undefined");
        return Ok(());
    }
    if let Some(s) = v.as_string() {
        return push_type_string(cx, out, s);
    }
    if let Some(symbol) = v.as_symbol() {
        let s = cx.descriptive_string(symbol)?;
        out.push("type symbol (");
        out.push_js(cx, s)?;
        out.push(")");
        return Ok(());
    }
    match cx.type_of(v) {
        "object" => {
            let class = cx.get_v(v, "constructor")?;
            if !class.is_undefined_or_null()
                && let Some(name) = cx.get_v(class, "name")?.as_string()
                && cx.string_len(name) > 0
            {
                out.push("an instance of ");
                return out.push_js(cx, name);
            }
            let text = inspect::inspect_js(cx, v, -1)?;
            out.push_js(cx, text)?;
        }
        "function" => {
            let name = cx.get_v(v, "name")?;
            out.push("function ");
            out.push_value(cx, name)?;
        }
        ty => {
            out.push("type ");
            out.push(ty);
            out.push(" (");
            if v.as_number()
                .is_some_and(|n| n == 0.0 && n.is_sign_negative())
            {
                out.push("-0");
            } else {
                out.push_value(cx, v)?;
            }
            out.push(if ty == "bigint" { "n)" } else { ")" });
        }
    }
    Ok(())
}

/// The type of a string: at most 28 of its units, and in the form of JSON if it has a `'`.
fn push_type_string<'s>(cx: &mut Cx<'s>, out: &mut Text, s: Local<'s, JsString>) -> JsResult<()> {
    let mut flat = cx.flatten(s)?;
    if cx.string_len(s) > 28 {
        let mut head: Vec<u16> = match cx.json_units(flat) {
            JsStr::Latin1(b) => b.iter().take(25).map(|&b| b.into()).collect(),
            JsStr::Utf16(u) => u.iter().take(25).copied().collect(),
        };
        head.extend([u16::from(b'.'); 3]);
        let head = cx.new_string_utf16(&head)?;
        flat = cx.flatten(head)?;
    }
    let quoted = has_quote(cx, flat);
    out.push("type string (");
    if quoted {
        let mut json = cx.json_text_begin();
        cx.json_quote_into(flat, &mut json);
        let json = cx.json_text_end(json)?;
        out.push_js(cx, json)?;
    } else {
        out.push("'");
        out.push_js(cx, flat.into())?;
        out.push("'");
    }
    out.push(")");
    Ok(())
}

fn has_quote<'s>(cx: &Cx<'s>, s: Local<'s, FlatStr>) -> bool {
    match cx.json_units(s) {
        JsStr::Latin1(b) => b.contains(&b'\''),
        JsStr::Utf16(u) => u.contains(&u16::from(b'\'')),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_number_has_groups() {
        for (digits, shown) in [
            ("5", "5"),
            ("-5", "-5"),
            ("123", "123"),
            ("-123", "-123"),
            ("1234", "1_234"),
            ("-1234", "-1_234"),
            ("4294967297", "4_294_967_297"),
        ] {
            assert_eq!(grouped(digits), shown);
        }
    }

    #[test]
    fn a_word_is_a_type_or_a_class() {
        let word = |s| Word::from(s);
        assert!(word("Object").is_type() && !word("object ").is_type());
        assert!(word("URL").is_class() && word("Uint8Array").is_class());
        assert!(!word("a URL").is_class() && !word("Foo-like").is_class() && !word("").is_class());
        assert_eq!(word("a.b").noun(), "property");
    }
}
