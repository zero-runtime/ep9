//! node's arrow lines in front of the stack of an error that leaves `node:vm`: the file and the line, the line of
//! source, then `^` under the place.
//!
//! ```text
//!  evalmachine.<anonymous>:2          the lines of the source that the program gave, counted from its lineOffset
//!  throw new Error('x')
//!  ^
//!
//!  Error: x                           the stack as it was
//! ```
//!
//! A SyntaxError marks its span. For a thrown error node marks the `throw`, but the first frame of ep9 names the
//! operation that made the error. So the arrow is there for the head of a `throw` statement (it moves to the
//! `throw`), and for a text that looks like the load of a name or of a property ([`is_load`]), which throws at
//! once. There is none for `new`, `super(`, a class and a call: the code can throw that error later, on a line
//! that the stack does not name. What is left (the throw site from ep9_vm: route RT-VM-ORIGIN): the arrow is on
//! the line where the error was made for a call that looks like a load on that line (`(a.f)(x)`, a line break or
//! a comment before the `(`), for an error that the code catches and throws again on another line, and for an
//! error that a built-in constructor makes as a getter or a trap of a proxy.

use ep9_vm::{Cx, IntrinsicId, JsObject, JsResult, JsStr, JsString, Local, ObjectClass};

use super::{Data, VmItem};
use crate::node::crypto::calls::read;

/// Where the code of a program stands in the text that was compiled.
#[derive(Debug, Default)]
pub(crate) struct SourcePlace {
    /// The option `filename`.
    pub(super) filename: String,
    /// The options `lineOffset` and `columnOffset`.
    pub(super) line: i32,
    pub(super) column: i32,
    /// The lines in front of the code, and the characters in front of its first line.
    pub(super) lines: u32,
    pub(super) columns: u32,
}

impl SourcePlace {
    /// The name in stack traces (V8 shows an empty name so).
    pub(super) fn file(&self) -> &str {
        match self.filename.as_str() {
            "" => "<anonymous>",
            name => name,
        }
    }
}

/// The place that an arrow marks, counted from 1.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub(super) line: u32,
    pub(super) column: u32,
    /// The number of `^` of a SyntaxError (0 at the end of the input, as V8); `None`: a thrown error, one `^`.
    pub(super) width: Option<u32>,
}

/// The set of the objects that have their arrow lines.
fn decorated<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    super::kept(cx, data, VmItem::Decorated, |cx| {
        let proto = cx.intrinsic(IntrinsicId::WeakSetPrototype);
        Ok(cx.new_collection(proto, ObjectClass::WeakSet).into())
    })
}

/// The arrow of an error `e` that a script threw: at its first stack frame, if that frame is in the file of the
/// script. Only a termination is an error here.
pub(super) fn on_throw<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    e: Local<'s>,
    code: Local<'s, JsString>,
    place: &SourcePlace,
) -> JsResult<()> {
    let Some(error) = e.as_object().filter(|_| !e.is_callable()) else {
        return Ok(());
    };
    let done = decorated(cx, data)?;
    if cx.collection_has(done, ObjectClass::WeakSet, e)? {
        return Ok(());
    }
    // (before the read of `stack`, which can give any text of the program)
    let (frames, count) = cx.stack_frames(error);
    let first = if count == 0 {
        None
    } else {
        cx.stack_frame(frames, 0)
    };
    let mut known_stack = None;
    let at = match first {
        Some(frame) => frame.file_name(cx).zip(frame.line_column(cx)),
        None => match stack_of(cx, error)? {
            Some(stack) => {
                known_stack = Some(stack);
                first_frame(&cx.to_rust_string(stack)?)
            }
            None => None,
        },
    };
    let Some((file, (line, column))) = at else {
        return Ok(());
    };
    if file != place.file() {
        return Ok(());
    }
    let mark = Mark {
        line,
        column,
        width: None,
    };
    decorate_with(cx, data, e, code, place, mark, known_stack)
}

/// The file, the line and the column of the first line `at …` of a stack text.
fn first_frame(stack: &str) -> Option<(String, (u32, u32))> {
    let mut lines = stack.split('\n').map(str::trim_start);
    let at = lines.find_map(|line| line.strip_prefix("at "))?;
    let at = match at.rfind(" (") {
        Some(open) if at.ends_with(')') => at.get(open + 2..at.len() - 1)?,
        _ => at,
    };
    let (rest, column) = at.rsplit_once(':')?;
    let (file, line) = rest.rsplit_once(':')?;
    Some((file.to_owned(), (line.parse().ok()?, column.parse().ok()?)))
}

/// The `stack` text of a thrown value, or `None` (no text, or a getter or a trap that throws: the arrow never
/// changes what leaves vm).
fn stack_of<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Option<Local<'s, JsString>>> {
    match read(cx, e.into(), "stack") {
        Ok(stack) => Ok(stack.as_string()),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
}

/// Puts the arrow lines of `mark` before the stack of `e`. Only a termination is an error here.
pub(super) fn decorate<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    e: Local<'s>,
    code: Local<'s, JsString>,
    place: &SourcePlace,
    mark: Mark,
) -> JsResult<()> {
    decorate_with(cx, data, e, code, place, mark, None)
}

fn decorate_with<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    e: Local<'s>,
    code: Local<'s, JsString>,
    place: &SourcePlace,
    mark: Mark,
    known_stack: Option<Local<'s, JsString>>,
) -> JsResult<()> {
    let Some(error) = e.as_object() else {
        return Ok(());
    };
    let done = decorated(cx, data)?;
    if cx.collection_has(done, ObjectClass::WeakSet, e)? {
        return Ok(());
    }
    let flat = cx.flatten(code)?;
    let Some(mut shown) = arrow_lines(cx.json_units(flat), place, mark) else {
        return Ok(());
    };
    let stack = match known_stack {
        Some(stack) => stack,
        None => match stack_of(cx, error)? {
            Some(stack) => stack,
            None => return Ok(()),
        },
    };
    shown.extend("\n\n".encode_utf16());
    let stack = cx.flatten(stack)?;
    match cx.json_units(stack) {
        JsStr::Latin1(text) => shown.extend(text.iter().map(|&c| u16::from(c))),
        JsStr::Utf16(text) => shown.extend_from_slice(text),
    }
    // A frozen error, or a proxy that refuses the write, keeps its stack (as in node), and so does the error of a
    // line that is too long for the arrow. A setter or a trap that throws: the value leaves vm as it is.
    let set = match cx.new_string_utf16(&shown) {
        Ok(text) => cx.set(error, "stack", text, false),
        Err(t) => Err(t),
    };
    match set {
        Ok(true) => cx.collection_set(done, ObjectClass::WeakSet, e, Local::undefined()),
        Ok(false) => Ok(()),
        Err(t) => cx.catch_exception(t).map(drop),
    }
}

/// The line `index` of a code of `length` units, or its last one, and the number of that line.
fn line_at(index: i64, length: usize, unit: impl Fn(usize) -> Option<u16>) -> (Vec<u16>, i64) {
    let (mut start, mut line, mut at) = (0, 0, 0);
    while line < index && at < length {
        at = match unit(at) {
            Some(0x0d) if unit(at + 1) == Some(0x0a) => at + 2,
            Some(0x0d | 0x0a | 0x2028 | 0x2029) => at + 1,
            _ => {
                at += 1;
                continue;
            }
        };
        (start, line) = (at, line + 1);
    }
    let text = (start..length)
        .map_while(&unit)
        .take_while(|c| !matches!(c, 0x0d | 0x0a | 0x2028 | 0x2029))
        .collect::<Vec<u16>>();
    (text, line)
}

/// The three lines of the arrow in the text `code`; `None`: this place has none.
fn arrow_lines(code: JsStr<'_>, place: &SourcePlace, mark: Mark) -> Option<Vec<u16>> {
    let mut index = i64::from(mark.line) - 1 - i64::from(place.lines);
    if index < 0 {
        return None;
    }
    let (text, line) = match code {
        JsStr::Latin1(text) => line_at(index, text.len(), |i| text.get(i).map(|&c| c.into())),
        JsStr::Utf16(text) => line_at(index, text.len(), |i| text.get(i).copied()),
    };
    let mut width = mark.width;
    let mut column = i64::from(mark.column) - 1;
    if index == 0 {
        column -= i64::from(place.columns);
    }
    if line < index {
        // A SyntaxError in the text after the code (compileFunction): V8 parses the body alone, so it marks the
        // end of the input.
        width?;
        index = line;
        column = text.len() as i64;
        width = Some(0);
    }
    let mut column = usize::try_from(column).unwrap_or(0).min(text.len());
    let (head, tail) = text.split_at(column);
    if width.is_none() {
        match throw_before(head) {
            Some(at) => column = at,
            None if is_load(head, tail) => {}
            None => return None,
        }
    }
    let shown_line = index + 1 + i64::from(place.line);
    let mut out: Vec<u16> = format!("{}:{shown_line}\n", place.filename)
        .encode_utf16()
        .collect::<Vec<u16>>();
    out.extend_from_slice(&text);
    out.push(0x0a);
    let pad = text.iter().take(column);
    out.extend(pad.map(|&c| if c == 9 { 9 } else { 32 }));
    out.extend(std::iter::repeat_n(
        u16::from(b'^'),
        width.unwrap_or(1) as usize,
    ));
    Some(out)
}

/// `\s` of a RegExp.
fn is_space(c: u16) -> bool {
    matches!(c, 9..=13 | 32 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

/// `\w` of a RegExp.
fn is_word(c: u16) -> bool {
    u8::try_from(c).is_ok_and(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// A character of a name; any character that is not ASCII counts as one (it can only make the name longer).
fn is_name(c: u16) -> bool {
    is_word(c) || c == u16::from(b'$') || c >= 0x80
}

fn ends_with(text: &[u16], word: &str) -> bool {
    let start = text.len().checked_sub(word.len());
    start
        .and_then(|at| text.get(at..))
        .is_some_and(|end| starts_with(end, word))
}

fn starts_with(text: &[u16], word: &str) -> bool {
    text.len() >= word.len()
        && text
            .iter()
            .zip(word.bytes())
            .all(|(&c, w)| c == u16::from(w))
}

/// The text with no space at its end; `None` if it has none there.
fn before_space(text: &[u16]) -> Option<&[u16]> {
    let end = text
        .iter()
        .rposition(|&c| !is_space(c))
        .map_or(0, |i| i + 1);
    text.get(..end).filter(|_| end < text.len())
}

/// The place of the word at the end of `text`, which no other word touches (`\b`).
fn word_at_end(text: &[u16], word: &str) -> Option<usize> {
    let at = text.len().checked_sub(word.len())?;
    let is_alone = at
        .checked_sub(1)
        .and_then(|i| text.get(i))
        .is_none_or(|&c| !is_word(c));
    (ends_with(text, word) && is_alone).then_some(at)
}

/// The place of the `throw` that `head` ends with: `/\bthrow\s+(?:new\s+)?$/`.
fn throw_before(head: &[u16]) -> Option<usize> {
    let head = before_space(head)?;
    if let Some(at) = word_at_end(head, "throw") {
        return Some(at);
    }
    let new = head
        .len()
        .checked_sub(3)
        .filter(|_| ends_with(head, "new"))?;
    word_at_end(before_space(head.get(..new)?)?, "throw")
}

/// Whether the text at a stack frame (`head`: its line before it; `tail`: its line from it) looks like the load of
/// a name or a property (`a`, `a.b?.c`, `#p`), and not like `new`, a call, `super(` or a class. ep9 marks a call at
/// its callee (`f(`, `a[0](`, `` f`x` ``) or at the property name of a method call (`a.f(`), and `new`, `super(` and
/// a class's default constructor at their keyword. Any other text (a `[`, a `(` or a literal at the frame) counts
/// as no load. Only this line is read: a call looks like one only when `(`, `` ` ``, `[` or `?.` comes after the
/// name on this line, after spaces only.
fn is_load(head: &[u16], tail: &[u16]) -> bool {
    if before_space(head).is_some_and(|head| word_at_end(head, "new").is_some()) {
        return false;
    }
    let at = |i: usize| tail.get(i).copied();
    let keyword = |word: &str| starts_with(tail, word) && !at(word.len()).is_some_and(is_word);
    if ["new", "super", "class"].into_iter().any(keyword) {
        return false;
    }
    let is = |i: usize, c: u8| at(i) == Some(u16::from(c));
    let spaces = |mut i: usize| {
        while at(i).is_some_and(is_space) {
            i += 1;
        }
        i
    };
    // A name with an optional `#` from `i` on: its end.
    let name = |i: usize| {
        let mut i = if is(i, b'#') { i + 1 } else { i };
        if !at(i).is_some_and(|c| is_name(c) && !(0x30..=0x39).contains(&c)) {
            return None;
        }
        while at(i).is_some_and(is_name) {
            i += 1;
        }
        Some(i)
    };
    let Some(mut end) = name(0) else {
        return false;
    };
    loop {
        let mut dot = spaces(end);
        if is(dot, b'?') {
            dot += 1;
        }
        let next = if is(dot, b'.') {
            name(spaces(dot + 1))
        } else {
            None
        };
        match next {
            Some(next) => end = next,
            None => break,
        }
    }
    let after = spaces(end);
    let is_call = b"([`".iter().any(|&c| is(after, c));
    !is_call && !(is(after, b'?') && is(after + 1, b'.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect::<Vec<u16>>()
    }

    #[test]
    fn the_throw_before_a_place_is_found() {
        let at = |head: &str| throw_before(&units(head));
        assert_eq!(at("  throw "), Some(2));
        assert_eq!(at("x; throw new "), Some(3));
        assert_eq!(at("throw\tnew \t"), Some(0));
        assert_eq!(at("throw"), None);
        assert_eq!(at("throwx "), None);
        assert_eq!(at("athrow "), None);
        assert_eq!(at("thrownew "), None);
        assert_eq!(at("new "), None);
        assert_eq!(at("$throw "), Some(1));
        assert_eq!(at(""), None);
    }

    #[test]
    fn a_load_is_a_name_that_is_not_called() {
        let load = |head: &str, tail: &str| is_load(&units(head), &units(tail));
        for tail in [
            "a", "a.b", "a ?. b;", "#p", "a.b + c(", "$x.y", "\u{e9}.z", "newer", "a.1", "a. ",
        ] {
            assert!(load("", tail), "{tail}");
        }
        for tail in [
            "a(",
            "a.b(",
            "a .b  (1)",
            "a`x`",
            "a[0]",
            "a?.(1)",
            "new X",
            "super(",
            "class A {}",
            "1.x",
            "(a)",
            "",
            "a.b?.[0]",
        ] {
            assert!(!load("", tail), "{tail}");
        }
        assert!(!load("x = new ", "Foo"));
        assert!(load("renew ", "foo"));
    }

    #[test]
    fn a_stack_text_gives_its_first_frame() {
        let frame = |stack: &str| first_frame(stack).map(|(f, (l, c))| format!("{f}|{l}|{c}"));
        assert_eq!(
            frame("E: x\n    at f (a b.js:3:4)\n    at q:1:1").as_deref(),
            Some("a b.js|3|4")
        );
        assert_eq!(
            frame("E\n  at file:///x.js:3:4").as_deref(),
            Some("file:///x.js|3|4")
        );
        assert_eq!(frame("E: x"), None);
        assert_eq!(frame("E\n at f (native)"), None);
    }

    #[test]
    fn the_arrow_stands_under_its_place() {
        let place = SourcePlace {
            filename: "f.js".into(),
            line: 10,
            lines: 2,
            columns: 3,
            ..SourcePlace::default()
        };
        let arrow = |code: &str, line, column, width| {
            let code = units(code);
            let mark = Mark {
                line,
                column,
                width,
            };
            let lines = arrow_lines(JsStr::Utf16(&code), &place, mark)?;
            String::from_utf16(&lines).ok()
        };
        // (2 lines and 3 characters stand in front of the code)
        assert_eq!(
            arrow("\tlet x = ;", 3, 13, Some(1)).as_deref(),
            Some("f.js:11\n\tlet x = ;\n\t        ^")
        );
        assert_eq!(
            arrow("a\r\nthrow e", 4, 7, None).as_deref(),
            Some("f.js:12\nthrow e\n^")
        );
        assert_eq!(arrow("a\nf(x)", 4, 1, None), None);
        assert_eq!(
            arrow("a\nb {", 9, 1, Some(2)).as_deref(),
            Some("f.js:12\nb {\n   ")
        );
        assert_eq!(arrow("a\nb", 9, 1, None), None);
        assert_eq!(arrow("a", 1, 1, Some(1)), None);
        assert_eq!(arrow("a\n", 4, 1, Some(0)).as_deref(), Some("f.js:12\n\n"));
    }
}
