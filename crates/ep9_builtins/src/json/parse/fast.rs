//! The JSON.parse fast build (route JSON-PARSE-FAST; FASTDIFF row `json-parse`): the parse
//! loop of `parse.rs` for a call with no callable reviver, on the text in place.
//!
//! ```text
//!  run ──> scan (reads the text; no GC point, no allocation of a cell) ──┐
//!   ^      a value ─> push    , ─> the next value or key    { [ ─> a frame │ what needs the Cx
//!   │      stops at what is not ready:                                     v
//!   └──── its value on the stack <── a new string, object or array; another key; an error; polls
//! ```
//!
//! ```text
//! text     Cx::json_parse_text gives a SEQ string, Cx::json_units its units in place (u8 for
//!          a Latin-1 text, u16 for a UTF-16 one): a view that borrows the Cx (H20 R3), so
//!          each scan takes it again
//! keys     the key tree (ep9_vm JsonObjects): the key that came here the last time, by one
//!          compare with the text; else another key that the tree has; else Cx::json_key and a
//!          new node
//! values   JsonValues, a stack: the values that are not in a container yet
//! objects  at `}`: Cx::json_object, one allocation with the last values
//! arrays   at `]`: Cx::json_array, one elements cell of the final size and kind
//! strings  Cx::json_known_string, else Cx::json_string: the units of the text range; with an
//!          escape, the decoded units
//! numbers  a short integer in one pass; a decimal with its digits in one pass, then as parse.rs
//! alone    a text with no container (`17`, `"a"`, `true`): [`lone_value`], with no tree and no stack
//! errors   the checks of parse.rs in the same order at the same positions, with its texts
//!          (parse.rs `unexpected`, `unterminated`, `bad_control`, `bad_escape`)
//! polls    one Cx::poll_interrupt per value, as parse.rs takes them: those of the values of one
//!          scan (at most [`MAX_POLLS`]) at its end, before anything that JS or the caller sees
//! ```
//!
//! | Frame | Its entries on the stack of values | At `}` or `]` |
//! |---|---|---|
//! | [`Kind::Members`] | the values of the members so far; `node` is the key of the next one | the object of these values |
//! | [`Kind::Elements`] | the elements so far | the array of these values |
//! | [`Kind::Object`] | the object, the key of the next member | the object |
//!
//! An object starts as `Members`. A key that the tree does not take (a duplicate, an array index, a
//! key with an escape, too many keys: `Cx::json_add_key`) makes the object from the members so far
//! and goes on as `Object`, where each member is added at once: Cx::json_member (the transition of
//! the shape, then the field store), else CreateDataProperty.
//!
//! No JS runs while the loop runs, and the text never changes (a SEQ string), so nobody sees that
//! an object is made at its end. The nesting depth is bounded by the heap, not by the native stack
//! (no Rust recursion), as in parse.rs.

use ep9_vm::{
    Cx, FlatStr, JsKey, JsResult, JsStr, JsString, JsonNode, JsonObjects, JsonText, JsonValues,
    Local, Throw,
};

use super::{bad_control, bad_escape, is_ws, unexpected, unterminated};

/// JSON.parse ( text ) steps 2-4 and 6 with no callable reviver, on `text` (from
/// `Cx::json_parse_text`).
pub(super) fn parse<'s>(cx: &mut Cx<'s>, text: Local<'s, FlatStr>) -> JsResult<Local<'s>> {
    let two_byte = matches!(cx.json_units(text), JsStr::Utf16(_));
    if two_byte {
        parse_units::<u16>(cx, text)
    } else {
        parse_units::<u8>(cx, text)
    }
}

fn parse_units<'s, U: Unit>(cx: &mut Cx<'s>, text: Local<'s, FlatStr>) -> JsResult<Local<'s>> {
    if let Some(v) = lone_value::<U>(cx, text) {
        cx.poll_interrupt()?;
        return Ok(v);
    }
    let mut parse = Fast::<U> {
        text,
        at: 0,
        polls: 0,
        top: Frame {
            kind: Kind::Text,
            start: 0,
            node: JsonNode::ROOT,
            place: JsonNode::ROOT,
        },
        frames: Vec::new(),
        values: JsonValues::default(),
        objects: cx.json_objects(),
        units: core::marker::PhantomData,
    };
    let r = parse.run(cx);
    cx.json_objects_keep(parse.objects);
    r
}

/// The value of a text with no container: it needs no key tree and no stack of values. `None` for
/// any other text, and for a string with an escape or an error: the loop reads those. GC point (a
/// string).
#[inline]
fn lone_value<'s, U: Unit>(cx: &mut Cx<'s>, text: Local<'s, FlatStr>) -> Option<Local<'s>> {
    let t = view::<U>(cx, text);
    let at = skip_ws(t, 0);
    let (v, end) = match unit(t, at)? {
        0x5B | 0x7B => return None,
        0x22 => {
            let (start, end) = (at + 1, U::plain_end(t, at + 1));
            if unit(t, end) != Some(0x22) || skip_ws(t, end + 1) != t.len() {
                return None;
            }
            return Some(cx.json_string(text, start, end).value());
        }
        0x2D | 0x30..=0x39 => match short_integer(t, at) {
            Some((n, end)) => (Local::int32(n), end),
            None => {
                let (n, end) = number(t, at).ok()?;
                (Local::number(n), end)
            }
        },
        u => {
            let (word, v) = literal(u)?;
            let is = |(i, &b): (usize, &u8)| unit(t, at + i) == Some(b.into());
            if !word.iter().enumerate().all(is) {
                return None;
            }
            (v, at + word.len())
        }
    };
    (skip_ws(t, end) == t.len()).then_some(v)
}

/// `true`, `false` or `null` by its first unit: its text and its value.
#[inline(always)]
fn literal<'s>(u: u16) -> Option<(&'static [u8], Local<'s>)> {
    match u {
        0x74 => Some((b"true", Local::boolean(true))),
        0x66 => Some((b"false", Local::boolean(false))),
        0x6E => Some((b"null", Local::null())),
        _ => None,
    }
}

/// A code unit of the text: a Latin-1 byte or a UTF-16 code unit.
trait Unit: Copy + Eq + Into<u16> + 'static {
    /// The units of a view of the text. The text is a SEQ string, which keeps its encoding,
    /// so the view always has the form `parse` picked.
    fn of(v: JsStr<'_>) -> &[Self];

    /// Ends the plain run of a string: `"`, `\`, or a unit below U+0020.
    fn stops(self) -> bool;

    /// The first index at or after `at` whose unit ends a plain string run, or the end.
    #[inline(always)]
    fn plain_end(t: &[Self], at: usize) -> usize {
        t[at..]
            .iter()
            .position(|&u| u.stops())
            .map_or(t.len(), |i| at + i)
    }

    /// The units as a string view.
    fn str(t: &[Self]) -> JsStr<'_>;

    /// Appends the units to `out`.
    fn push(out: &mut JsonText, t: &[Self]);

    /// `f` of the units as Rust text (the units are ASCII digits, `.`, `e`, `E`, `+`, `-`).
    fn number_text<R>(units: &[Self], f: impl FnOnce(&str) -> R) -> R;
}

/// The units that end the plain run of a string (`Unit::stops`) by Latin-1 byte.
static STOPS: [bool; 256] = {
    let mut t = [false; 256];
    let mut b = 0;
    while b < 256 {
        t[b] = b < 0x20 || b == 0x22 || b == 0x5C;
        b += 1;
    }
    t
};

/// The 8 bytes at `i` (little-endian: the byte at `i` is the low byte).
#[inline(always)]
fn word(t: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(t[i..i + 8].try_into().expect("8 bytes"))
}

impl Unit for u8 {
    /// 8 bytes per step (SWAR: plain u64 arithmetic). The high bit of byte k of `m` is set
    /// for byte k = `"`, = `\` or < 0x20; a false one sits only above a true one (a borrow
    /// runs up from a true one), so the lowest set bit is the first stop. Then 1 byte per
    /// step for the tail.
    #[inline(always)]
    fn plain_end(t: &[u8], mut at: usize) -> usize {
        const ONES: u64 = 0x0101_0101_0101_0101;
        const HIGH: u64 = 0x8080_8080_8080_8080;
        while at + 8 <= t.len() {
            let x = word(t, at);
            let q = x ^ (ONES * 0x22);
            let b = x ^ (ONES * 0x5C);
            let m = ((q.wrapping_sub(ONES) & !q)
                | (b.wrapping_sub(ONES) & !b)
                | (x.wrapping_sub(ONES * 0x20) & !x))
                & HIGH;
            if m != 0 {
                return at + (m.trailing_zeros() / 8) as usize;
            }
            at += 8;
        }
        while at < t.len() && !t[at].stops() {
            at += 1;
        }
        at
    }

    #[inline(always)]
    fn str(t: &[u8]) -> JsStr<'_> {
        JsStr::Latin1(t)
    }

    #[inline(always)]
    fn push(out: &mut JsonText, t: &[u8]) {
        out.push_ascii(t);
    }

    fn of(v: JsStr<'_>) -> &[u8] {
        match v {
            JsStr::Latin1(b) => b,
            JsStr::Utf16(_) => unreachable!("a SEQ string keeps its encoding"),
        }
    }

    #[inline(always)]
    fn stops(self) -> bool {
        STOPS[usize::from(self)]
    }

    fn number_text<R>(units: &[u8], f: impl FnOnce(&str) -> R) -> R {
        f(core::str::from_utf8(units).expect("the units of a JSON number are ASCII"))
    }
}

impl Unit for u16 {
    #[inline(always)]
    fn str(t: &[u16]) -> JsStr<'_> {
        JsStr::Utf16(t)
    }

    fn push(out: &mut JsonText, t: &[u16]) {
        out.push_units(t);
    }

    fn of(v: JsStr<'_>) -> &[u16] {
        match v {
            JsStr::Utf16(u) => u,
            JsStr::Latin1(_) => unreachable!("a SEQ string keeps its encoding"),
        }
    }

    #[inline(always)]
    fn stops(self) -> bool {
        self < 0x100 && STOPS[usize::from(self)]
    }

    fn number_text<R>(units: &[u16], f: impl FnOnce(&str) -> R) -> R {
        let text: String = units.iter().map(|&u| char::from(u as u8)).collect();
        f(&text)
    }
}

/// The units of `text` in place. The view borrows `cx` (H20 R3).
#[inline(always)]
fn view<'c, 's, U: Unit>(cx: &'c Cx<'s>, text: Local<'s, FlatStr>) -> &'c [U] {
    U::of(cx.json_units(text))
}

/// The unit at `i` as a u16, or `None` past the end.
#[inline(always)]
fn unit<U: Unit>(t: &[U], i: usize) -> Option<u16> {
    t.get(i).map(|&u| u.into())
}

/// The first index at or after `at` that is not JSON whitespace (parse.rs `is_ws`).
#[inline(always)]
fn skip_ws<U: Unit>(t: &[U], mut at: usize) -> usize {
    while unit(t, at).is_some_and(is_ws) {
        at += 1;
    }
    at
}

/// The JSON number at `at` if it is an integer of at most 9 digits and not -0, and its end.
#[inline(always)]
fn short_integer<U: Unit>(t: &[U], at: usize) -> Option<(i32, usize)> {
    let digit = |i: usize| unit(t, i).map(|u| u.wrapping_sub(0x30)).filter(|&d| d <= 9);
    let negative = unit(t, at) == Some(0x2D);
    let first = at + usize::from(negative);
    let mut n = i32::from(digit(first)?);
    let mut i = first + 1;
    if n == 0 {
        // A zero has no digit after it (`01` is an error), and -0 is no integer.
        if negative || digit(i).is_some() {
            return None;
        }
    } else {
        while let Some(d) = digit(i) {
            if i == first + 9 {
                return None;
            }
            n = n * 10 + i32::from(d);
            i += 1;
        }
    }
    if matches!(unit(t, i), Some(0x2E | 0x65 | 0x45)) {
        return None;
    }
    Some((if negative { -n } else { n }, i))
}

/// 10^0 ..= 10^22: each one is a double exactly (5^22 < 2^53).
const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// The JSON number at `at` and its end (parse.rs `Parser::number`), or the position of the unit that
/// is an error.
///
/// Clinger's fast path: with all its digits as an integer m <= 2^53 and the value m x 10^e for
/// |e| <= 22, both m and 10^|e| are doubles exactly, so one IEEE multiply or divide gives the
/// correctly rounded value. Any other number (more than 19 digits, a larger m or |e|) is Rust's
/// correctly rounded `f64` parse.
#[inline(never)]
fn number<U: Unit>(t: &[U], at: usize) -> Result<(f64, usize), usize> {
    let digit = |i: usize| unit(t, i).map(|u| u.wrapping_sub(0x30)).filter(|&d| d <= 9);
    let start = at;
    let negative = unit(t, at) == Some(0x2D);
    let mut at = at + usize::from(negative);
    // The digits without the point: m wraps past 19 digits, and then nobody reads it.
    let mut m = match digit(at) {
        Some(d) => u64::from(d),
        None => return Err(at),
    };
    let first = at;
    at += 1;
    if m != 0 {
        while let Some(d) = digit(at) {
            m = m.wrapping_mul(10).wrapping_add(d.into());
            at += 1;
        }
    }
    let mut digits = at - first;
    let mut e = 0i64;
    if unit(t, at) == Some(0x2E) {
        at += 1;
        let point = at;
        while let Some(d) = digit(at) {
            m = m.wrapping_mul(10).wrapping_add(d.into());
            at += 1;
        }
        if at == point {
            return Err(at);
        }
        digits += at - point;
        e = -((at - point) as i64);
    }
    if matches!(unit(t, at), Some(0x65 | 0x45)) {
        at += 1;
        let minus = match unit(t, at) {
            Some(0x2D) => true,
            Some(0x2B) => false,
            _ => {
                at -= 1;
                false
            }
        };
        at += 1;
        let from = at;
        let mut x = 0i64;
        while let Some(d) = digit(at) {
            // Past any exponent of the fast path it stays there.
            x = (x * 10 + i64::from(d)).min(1 << 40);
            at += 1;
        }
        if at == from {
            return Err(at);
        }
        e += if minus { -x } else { x };
    }
    if digits <= 19 && m <= 1 << 53 && (-22..=22).contains(&e) {
        let p = POW10[e.unsigned_abs() as usize];
        let v = if e >= 0 { m as f64 * p } else { m as f64 / p };
        return Ok((if negative { -v } else { v }, at));
    }
    let v = U::number_text(&t[start..at], |t| {
        t.parse::<f64>()
            .expect("a JSON number is a Rust float literal")
    });
    Ok((v, at))
}

/// The most polls that wait for the end of a scan.
const MAX_POLLS: u32 = 256;

/// What a value that ends goes into (module docs).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// No container: the value is the one of the text.
    Text,
    Members,
    Elements,
    Object,
}

/// One open container.
#[derive(Clone, Copy)]
struct Frame {
    kind: Kind,
    /// Its first entry in the values.
    start: usize,
    /// [`Kind::Members`]: the last key read ([`JsonNode::ROOT`]: none yet).
    node: JsonNode,
    /// Where the tree keeps the expected first key: of this object ([`Kind::Members`]), or of the
    /// objects in this container (the others).
    place: JsonNode,
}

/// Where a scan goes on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Before a value (and whitespace).
    Value,
    /// After a value, which is on the stack of values.
    Ended,
    /// Before a key (and whitespace) in the innermost frame.
    Key,
}

/// Why a scan stops, with the read position behind what it names.
enum Step {
    /// Before a value: the polls are many, or the stack of values has no room.
    Pause,
    /// A string with no escape, a new one: the units of this range.
    String(usize, usize),
    /// A string with an escape or an error: the read position is the first unit that is not plain
    /// of the string that starts here.
    OtherString(usize),
    /// `{}`.
    EmptyObject,
    /// `[]`.
    EmptyArray,
    /// `}` of the innermost frame, [`Kind::Members`].
    Members,
    /// `]` of the innermost frame, [`Kind::Elements`].
    Elements,
    /// A value of the innermost frame, [`Kind::Object`] or [`Kind::Text`], is on the stack.
    Other,
    /// A key that is not the expected one, or an error in its place; before it.
    Key,
    /// The unit at the read position is an error.
    Error,
}

/// The fast parse of one text.
struct Fast<'s, U: Unit> {
    text: Local<'s, FlatStr>,
    at: usize,
    /// The polls of the values since the last one.
    polls: u32,
    /// The innermost open container.
    top: Frame,
    /// The containers around it, innermost last.
    frames: Vec<Frame>,
    values: JsonValues<'s>,
    objects: JsonObjects<'s>,
    units: core::marker::PhantomData<U>,
}

impl<'s, U: Unit> Fast<'s, U> {
    /// Skips whitespace; the unit there.
    fn ws_peek(&mut self, cx: &Cx<'s>) -> Option<u16> {
        let t = view::<U>(cx, self.text);
        self.at = skip_ws(t, self.at);
        unit(t, self.at)
    }

    /// The SyntaxError at the read position (parse.rs `Parser::error`).
    #[cold]
    fn error(&self, cx: &mut Cx<'s>) -> Throw {
        let u = unit(view::<U>(cx, self.text), self.at);
        unexpected(cx, u, self.at)
    }

    /// Opens a container of `kind` in the present one.
    #[inline(always)]
    fn open(&mut self, kind: Kind) {
        let place = match self.top.kind {
            // A value of the member `node`.
            Kind::Members => self.top.node,
            Kind::Text | Kind::Elements | Kind::Object => self.top.place,
        };
        self.frames.push(self.top);
        self.top = Frame {
            kind,
            start: self.values.len(),
            node: JsonNode::ROOT,
            place,
        };
    }

    /// The container closed.
    #[inline(always)]
    fn close(&mut self) {
        self.top = self.frames.pop().expect("a container in a container");
    }

    /// Parses the whole text: one JSON value with optional whitespace around it (parse.rs
    /// `Parser::run` without the records).
    fn run(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let mut state = State::Value;
        loop {
            let step = self.scan(cx, state);
            // The polls of the values up to here, before an error or the end.
            cx.poll_interrupts(core::mem::take(&mut self.polls))?;
            // Each arm but the last ones leaves the value that ended on the stack. GC points: the
            // values are on the native stack.
            match step {
                Step::Members => {
                    let node = self.top.node;
                    let o = cx.json_object(&mut self.objects, node, &mut self.values)?;
                    self.values.push(o);
                    self.close();
                }
                Step::String(start, end) => {
                    let s = cx.json_string(self.text, start, end);
                    self.values.push(s);
                }
                Step::Elements => {
                    let count = self.values.len() - self.top.start;
                    let a = cx.json_array(&mut self.objects, &mut self.values, count)?;
                    self.values.push(a);
                    self.close();
                }
                Step::EmptyArray => {
                    let a = cx.json_array(&mut self.objects, &mut self.values, 0)?;
                    self.values.push(a);
                }
                Step::EmptyObject => {
                    let o = cx.json_object(&mut self.objects, JsonNode::ROOT, &mut self.values)?;
                    self.values.push(o);
                }
                Step::OtherString(start) => {
                    let s = self.other_string(cx, start)?;
                    self.values.push(s);
                }
                Step::Key => {
                    self.other_key(cx)?;
                    state = State::Value;
                    continue;
                }
                Step::Pause => {
                    cx.json_spill(&mut self.values);
                    state = State::Value;
                    continue;
                }
                Step::Other if self.top.kind == Kind::Text => {
                    if self.ws_peek(cx).is_some() {
                        return Err(self.error(cx));
                    }
                    return Ok(self.values.pop());
                }
                Step::Other => {
                    self.member(cx)?;
                    match self.ws_peek(cx) {
                        Some(0x2C) => {
                            self.at += 1;
                            self.ws_peek(cx);
                            self.other_key(cx)?;
                            state = State::Value;
                            continue;
                        }
                        Some(0x7D) => self.at += 1,
                        _ => return Err(self.error(cx)),
                    }
                    // The object stays on the stack, its key goes.
                    self.values.pop();
                    self.close();
                }
                Step::Error => return Err(self.error(cx)),
            }
            state = State::Ended;
        }
    }

    /// Reads the text from the read position on until something needs the Cx (module docs).
    #[inline(never)]
    fn scan(&mut self, cx: &Cx<'s>, mut state: State) -> Step {
        let t = view::<U>(cx, self.text);
        let mut at = self.at;
        // Each way out writes the read position back.
        macro_rules! stop {
            ($step:expr) => {{
                self.at = at;
                return $step;
            }};
        }
        loop {
            if state == State::Value {
                if self.polls == MAX_POLLS || !self.values.has_room(1) {
                    stop!(Step::Pause);
                }
                self.polls += 1;
                at = skip_ws(t, at);
                let value: Local<'s> = match unit(t, at) {
                    Some(0x22) => {
                        let start = at + 1;
                        at = U::plain_end(t, start);
                        if unit(t, at) != Some(0x22) {
                            stop!(Step::OtherString(start));
                        }
                        let run = U::str(&t[start..at]);
                        let end = at;
                        at += 1;
                        match cx.json_known_string(run) {
                            Some(s) => s.value(),
                            None => stop!(Step::String(start, end)),
                        }
                    }
                    Some(0x2D | 0x30..=0x39) => match short_integer(t, at) {
                        Some((n, end)) => {
                            at = end;
                            Local::int32(n)
                        }
                        None => match number(t, at) {
                            Ok((n, end)) => {
                                at = end;
                                Local::number(n)
                            }
                            Err(place) => {
                                at = place;
                                stop!(Step::Error);
                            }
                        },
                    },
                    Some(0x7B) => {
                        // `{`: an object; `}` or the first key follows.
                        at = skip_ws(t, at + 1);
                        if unit(t, at) == Some(0x7D) {
                            at += 1;
                            stop!(Step::EmptyObject);
                        }
                        self.open(Kind::Members);
                        state = State::Key;
                        continue;
                    }
                    Some(0x5B) => {
                        // `[`: an array; `]` or the first element follows.
                        at = skip_ws(t, at + 1);
                        if unit(t, at) == Some(0x5D) {
                            at += 1;
                            stop!(Step::EmptyArray);
                        }
                        self.open(Kind::Elements);
                        continue;
                    }
                    Some(u) => {
                        let Some((word, v)) = literal(u) else {
                            stop!(Step::Error);
                        };
                        for &b in word {
                            if unit(t, at) != Some(u16::from(b)) {
                                stop!(Step::Error);
                            }
                            at += 1;
                        }
                        v
                    }
                    None => stop!(Step::Error),
                };
                self.values.push(value);
                state = State::Ended;
            }
            if state == State::Ended {
                // The innermost container takes the value.
                if matches!(self.top.kind, Kind::Object | Kind::Text) {
                    stop!(Step::Other);
                }
                at = skip_ws(t, at);
                let members = self.top.kind == Kind::Members;
                match unit(t, at) {
                    Some(0x2C) => {
                        at += 1;
                        if !members {
                            state = State::Value;
                            continue;
                        }
                    }
                    Some(0x7D) if members => {
                        at += 1;
                        stop!(Step::Members);
                    }
                    Some(0x5D) if !members => {
                        at += 1;
                        stop!(Step::Elements);
                    }
                    _ => stop!(Step::Error),
                }
            }
            // Whitespace, then a member name and its `:` (parse.rs `Parser::key`), of a frame
            // `Members`: the expected key and `:`, or the caller looks at it.
            at = skip_ws(t, at);
            if unit(t, at) != Some(0x22) {
                stop!(Step::Error);
            }
            let seen = if self.top.node == JsonNode::ROOT {
                self.objects.first_key(self.top.place, U::str(t), at + 1)
            } else {
                self.objects.next_key(self.top.node, U::str(t), at + 1)
            };
            match seen {
                Some((node, end)) if unit(t, end) == Some(0x3A) => {
                    self.top.node = node;
                    at = end + 1;
                    state = State::Value;
                }
                _ => stop!(Step::Key),
            }
        }
    }

    /// CreateDataProperty of the last value under the pending key of the innermost frame,
    /// [`Kind::Object`] (`__proto__` is an ordinary key); the value leaves the stack.
    fn member(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        let value = self.values.pop();
        let o = self.values.last(1).as_object().expect("an open object");
        // The key is an atom, so `intern` gives it back with no allocation.
        let k = self.values.last(0).as_string();
        let k = cx.intern(k.expect("a member key is a string"));
        if !cx.json_member(o, k, value) {
            cx.create_data_property_or_throw(o, k, value)?;
        }
        Ok(())
    }

    /// A member name at the read position (after whitespace) and its `:` (parse.rs `Parser::key`):
    /// the key of the next member of the innermost frame.
    #[inline(never)]
    fn other_key(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        let t = view::<U>(cx, self.text);
        if unit(t, self.at) != Some(0x22) {
            return Err(self.error(cx));
        }
        let (start, members) = (self.at + 1, self.top.kind == Kind::Members);
        let end = U::plain_end(t, start);
        let key: Local<'s, JsKey> = if unit(t, end) == Some(0x22) {
            self.at = skip_ws(t, end + 1);
            if unit(t, self.at) != Some(0x3A) {
                return Err(self.error(cx));
            }
            self.at += 1;
            if members {
                let text = U::str(&t[start..end]);
                let (from, place) = (self.top.node, self.top.place);
                if let Some(node) = self.objects.find_key(from, place, text) {
                    self.top.node = node;
                    return Ok(());
                }
            }
            cx.json_key(self.text, start, end)
        } else {
            // An escape (or an error): the string's own steps, then `:`.
            self.at = end;
            let s = self.other_string(cx, start)?;
            if self.ws_peek(cx) != Some(0x3A) {
                return Err(self.error(cx));
            }
            self.at += 1;
            cx.intern(s)
        };
        if !members {
            self.values.set_last(key.value());
            return Ok(());
        }
        let (from, place) = (self.top.node, self.top.place);
        if let Some(node) = cx.json_add_key(&mut self.objects, from, place, key) {
            self.top.node = node;
            return Ok(());
        }
        // The members so far, then one by one. GC points: `key` and `o` live in Rust locals.
        let o = cx.json_object(&mut self.objects, from, &mut self.values)?;
        if !self.values.has_room(2) {
            cx.json_spill(&mut self.values);
        }
        self.values.push(o);
        self.values.push(key.value());
        self.top.kind = Kind::Object;
        Ok(())
    }

    /// The rest of a JSON string (parse.rs `Parser::string`) that starts at `start`, from the read
    /// position on: the first unit that is not plain.
    #[inline(never)]
    fn other_string(&mut self, cx: &mut Cx<'s>, start: usize) -> JsResult<Local<'s, JsString>> {
        let t = view::<U>(cx, self.text);
        let mut out = JsonText::new();
        U::push(&mut out, &t[start..self.at]);
        loop {
            match unit(t, self.at) {
                None => return Err(unterminated(cx, self.at)),
                Some(0x22) => {
                    self.at += 1;
                    return cx.json_text_finish(out);
                }
                Some(0x5C) => {
                    self.at += 1;
                    let u = match unit(t, self.at) {
                        Some(0x22) => 0x22,
                        Some(0x5C) => 0x5C,
                        Some(0x2F) => 0x2F,
                        Some(0x62) => 0x08,
                        Some(0x66) => 0x0C,
                        Some(0x6E) => 0x0A,
                        Some(0x72) => 0x0D,
                        Some(0x74) => 0x09,
                        Some(0x75) => {
                            let mut u = 0u16;
                            for k in 1..=4 {
                                let d = unit(t, self.at + k)
                                    .and_then(|h| char::from_u32(u32::from(h)))
                                    .and_then(|c| c.to_digit(16));
                                let Some(d) = d else {
                                    self.at += k;
                                    return Err(bad_escape(cx, self.at));
                                };
                                u = u * 16 + d as u16;
                            }
                            self.at += 4;
                            u
                        }
                        _ => return Err(bad_escape(cx, self.at)),
                    };
                    self.at += 1;
                    match u8::try_from(u) {
                        Ok(b) => out.push_ascii(&[b]),
                        Err(_) => out.push_units(&[u]),
                    }
                }
                Some(u) if u < 0x20 => return Err(bad_control(cx, self.at)),
                Some(_) => {
                    // The plain run up to the next unit that is not.
                    let end = U::plain_end(t, self.at);
                    U::push(&mut out, &t[self.at..end]);
                    self.at = end;
                }
            }
        }
    }
}
