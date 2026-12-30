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
//!          escape, the units that [`decode`] writes: Cx::json_string_of
//! numbers  number.rs: an integer digit by digit, any other one 8 digits per step
//! steps    ep9_vm JsonScan: a string end and 8 digits by the vectors of the target, or without
//!          them (`EP9_SIMD=json-parse=<body>`); one pick per call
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
    Cx, FlatStr, JsKey, JsResult, JsStr, JsString, JsonNode, JsonObjects, JsonScalar, JsonScan,
    JsonUnit, JsonValues, JsonVector, Local, Throw, json_vector,
};

use super::{bad_control, bad_escape, is_ws, number, unexpected, unterminated};

/// JSON.parse ( text ) steps 2-4 and 6 with no callable reviver, on `text` (from
/// `Cx::json_parse_text`).
#[inline(always)]
pub(super) fn parse<'s>(cx: &mut Cx<'s>, text: Local<'s, FlatStr>) -> JsResult<Local<'s>> {
    let two_byte = matches!(cx.json_units(text), JsStr::Utf16(_));
    match (json_vector(), two_byte) {
        (true, false) => parse_units::<u8, JsonVector>(cx, text),
        (true, true) => parse_units::<u16, JsonVector>(cx, text),
        (false, false) => parse_units::<u8, JsonScalar>(cx, text),
        (false, true) => parse_units::<u16, JsonScalar>(cx, text),
    }
}

fn parse_units<'s, U: Unit, S: JsonScan>(
    cx: &mut Cx<'s>,
    text: Local<'s, FlatStr>,
) -> JsResult<Local<'s>> {
    if let Some(v) = lone_value::<U, S>(cx, text) {
        cx.poll_interrupt()?;
        return Ok(v);
    }
    let top = Frame {
        kind: Kind::Text,
        start: 0,
        node: JsonNode::ROOT,
        place: JsonNode::ROOT,
    };
    let mut parse = Fast::<U, S> {
        text,
        at: 0,
        start: 0,
        polls: 0,
        top,
        frames: Frames {
            len: 0,
            near: [top; Frames::NEAR],
            far: Vec::new(),
        },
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
fn lone_value<'s, U: Unit, S: JsonScan>(
    cx: &mut Cx<'s>,
    text: Local<'s, FlatStr>,
) -> Option<Local<'s>> {
    let t = view::<U>(cx, text);
    let at = skip_ws(t, 0);
    let (v, end) = match unit(t, at)? {
        0x5B | 0x7B => return None,
        0x22 => {
            let (start, end) = (at + 1, S::plain_end(t, at + 1));
            if unit(t, end) != Some(0x22) || skip_ws(t, end + 1) != t.len() {
                return None;
            }
            return Some(cx.json_string(text, start, end).value());
        }
        0x2D | 0x30..=0x39 => match number::short_integer(t, at) {
            Some((n, end)) => (Local::int32(n), end),
            None => {
                let (n, end) = number::number::<U, S>(t, at).ok()?;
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
pub(super) trait Unit: JsonUnit {
    /// The units of a view of the text. The text is a SEQ string, which keeps its encoding,
    /// so the view always has the form `parse` picked.
    fn of(v: JsStr<'_>) -> &[Self];

    /// The units as a string view.
    fn str(t: &[Self]) -> JsStr<'_>;

    /// `f` of the units as Rust text (the units are ASCII digits, `.`, `e`, `E`, `+`, `-`).
    fn number_text<R>(units: &[Self], f: impl FnOnce(&str) -> R) -> R;
}

impl Unit for u8 {
    #[inline(always)]
    fn str(t: &[u8]) -> JsStr<'_> {
        JsStr::Latin1(t)
    }

    fn of(v: JsStr<'_>) -> &[u8] {
        match v {
            JsStr::Latin1(b) => b,
            JsStr::Utf16(_) => unreachable!("a SEQ string keeps its encoding"),
        }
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

    fn of(v: JsStr<'_>) -> &[u16] {
        match v {
            JsStr::Utf16(u) => u,
            JsStr::Latin1(_) => unreachable!("a SEQ string keeps its encoding"),
        }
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
pub(super) fn unit<U: Unit>(t: &[U], i: usize) -> Option<u16> {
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

/// One open container. 16 bytes at a multiple of 16: a copy of it never crosses the end of a page.
#[derive(Clone, Copy)]
#[repr(align(16))]
struct Frame {
    kind: Kind,
    /// Its first entry in the values. (A text has fewer than 2^32 units.)
    start: u32,
    /// [`Kind::Members`]: the last key read ([`JsonNode::ROOT`]: none yet).
    node: JsonNode,
    /// Where the tree keeps the expected first key: of this object ([`Kind::Members`]), or of the
    /// objects in this container (the others).
    place: JsonNode,
}
const _: () = assert!(size_of::<Frame>() == 16 && size_of::<Step>() == 1);

/// The containers around the innermost one, innermost last. The first ones are in place: a text of
/// the usual depth needs no allocation for them.
struct Frames {
    len: usize,
    near: [Frame; Frames::NEAR],
    far: Vec<Frame>,
}

impl Frames {
    const NEAR: usize = 4;

    #[inline(always)]
    fn push(&mut self, f: Frame) {
        match self.near.get_mut(self.len) {
            Some(place) => *place = f,
            None => self.far.push(f),
        }
        self.len += 1;
    }

    /// Takes the last one; there is one.
    #[inline(always)]
    fn pop(&mut self) -> Frame {
        self.len -= 1;
        match self.near.get(self.len) {
            Some(f) => *f,
            None => self.far.pop().expect("a container in a container"),
        }
    }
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

/// Why a scan stops, with the read position behind what it names. One byte, so it comes back in a
/// register ([`Fast::scan`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Before a value: the polls are many, or the stack of values has no room.
    Pause,
    /// A string with no escape, a new one: the units from [`Fast::start`] up to its quote, which is
    /// before the read position.
    String,
    /// A string with an escape or an error: the read position is the first unit that is not plain
    /// of the string that starts at [`Fast::start`].
    OtherString,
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

/// The fast parse of one text. The window of `values` is at offset 0 ([`Fast::scan`]).
#[repr(C)]
struct Fast<'s, U: Unit, S: JsonScan> {
    values: JsonValues<'s>,
    text: Local<'s, FlatStr>,
    at: usize,
    /// The start of the string that [`Step::String`] or [`Step::OtherString`] names.
    start: usize,
    /// The polls of the values since the last one.
    polls: u32,
    /// The innermost open container.
    top: Frame,
    /// The containers around it.
    frames: Frames,
    objects: JsonObjects<'s>,
    units: core::marker::PhantomData<(U, S)>,
}

impl<'s, U: Unit, S: JsonScan> Fast<'s, U, S> {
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
            start: self.values.len() as u32,
            node: JsonNode::ROOT,
            place,
        };
    }

    /// The container closed.
    #[inline(always)]
    fn close(&mut self) {
        self.top = self.frames.pop();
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
                Step::String => {
                    let s = cx.json_string(self.text, self.start, self.at - 1);
                    self.values.push(s);
                }
                Step::Elements => {
                    let count = self.values.len() - self.top.start as usize;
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
                Step::OtherString => {
                    let s = self.other_string(cx, self.start)?;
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
    ///
    /// Its loop keeps no value on the native stack (route JSON-SCAN). On aarch64 the compiler moves
    /// two such values as one pair of 16 bytes. At an odd multiple of 8 the pair lies across the end
    /// of a page for one place of the stack in 256, and there each store and load of it takes 11 to
    /// 22 cycles in place of 1 to 5: a parse took up to 1.9 times as long. So few values are alive at
    /// a call in the loop: a [`Step`] is one byte (no pointer to a result), `self` is also the address
    /// of the window of the values, and the compare of a long text is a call of its own.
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
                        at = S::plain_end(t, start);
                        if unit(t, at) != Some(0x22) {
                            self.start = start;
                            stop!(Step::OtherString);
                        }
                        let run = U::str(&t[start..at]);
                        at += 1;
                        match cx.json_known_string(run) {
                            Some(s) => s.value(),
                            None => {
                                self.start = start;
                                stop!(Step::String);
                            }
                        }
                    }
                    Some(0x2D | 0x30..=0x39) => match number::short_integer(t, at) {
                        Some((n, end)) => {
                            at = end;
                            Local::int32(n)
                        }
                        None => match number::number::<U, S>(t, at) {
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
        let end = S::plain_end(t, start);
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
    /// position on: the first unit that is not plain. GC point.
    #[inline(never)]
    fn other_string(&mut self, cx: &mut Cx<'s>, start: usize) -> JsResult<Local<'s, JsString>> {
        let t = view::<U>(cx, self.text);
        let (bytes, units) = self.objects.buffers();
        match decode::<U, S>(t, start, bytes, units) {
            Ok((s, end)) => {
                self.at = end;
                Ok(cx.json_string_of(s))
            }
            Err(at) => Err(self.string_error(cx, at)),
        }
    }

    /// The error of a string whose plain runs and escapes are right up to `at`: the end of the text,
    /// an escape or a control unit (parse.rs `Parser::string`).
    #[cold]
    #[inline(never)]
    fn string_error(&self, cx: &mut Cx<'s>, at: usize) -> Throw {
        let t = view::<U>(cx, self.text);
        match unit(t, at) {
            None => unterminated(cx, at),
            Some(0x5C) => {
                let mut at = at + 1;
                if unit(t, at) == Some(0x75) {
                    // The first unit that is no hex digit.
                    at += 1;
                    while unit(t, at).is_some_and(|u| hex(u) <= 0xF) {
                        at += 1;
                    }
                }
                bad_escape(cx, at)
            }
            Some(_) => bad_control(cx, at),
        }
    }
}

/// The value of a hex digit, or a value above 0xF.
#[inline(always)]
fn hex(u: u16) -> u16 {
    static HEX: [u8; 256] = {
        let mut t = [0xFF; 256];
        let mut i = 0;
        while i < 16 {
            t[b"0123456789abcdef"[i] as usize] = i as u8;
            t[b"0123456789ABCDEF"[i] as usize] = i as u8;
            i += 1;
        }
        t
    };
    u8::try_from(u).map_or(0xFF, |b| HEX[usize::from(b)].into())
}

/// The unit of the 4 hex digits at `at`, if they are that.
#[inline(always)]
fn hex4<U: Unit>(t: &[U], at: usize) -> Option<u16> {
    let h = t.get(at..)?.first_chunk::<4>()?;
    let [a, b, c, d] = h.map(|u| hex(u.into()));
    (a | b | c | d <= 0xF).then_some(a << 12 | b << 8 | c << 4 | d)
}

/// The string with escapes that starts at `start`, and the place after its closing quote. `out` takes
/// its units while they are bytes, else `wide` takes all. Each step reads 16 units, writes them and
/// finds the first one that is not plain; the first step after an escape reads 8, because most runs
/// end there and a word tells its end sooner than a vector. For an error its position
/// ([`Fast::string_error`]).
#[inline(never)]
fn decode<'o, U: Unit, S: JsonScan>(
    t: &[U],
    start: usize,
    out: &'o mut Vec<u8>,
    wide: &'o mut Vec<u16>,
) -> Result<(JsStr<'o>, usize), usize> {
    /// One step of `N` units: whether the plain run goes on.
    #[inline(always)]
    fn step<U: Unit, const N: usize>(
        t: &[U; N],
        i: &mut usize,
        out: &mut Vec<u8>,
        copy: impl FnOnce(&[U; N], &mut [u8; N]) -> Option<usize>,
    ) -> bool {
        let mut bytes = [0; N];
        let stop = copy(t, &mut bytes);
        out.extend_from_slice(&bytes);
        match stop {
            Some(k) => {
                out.truncate(out.len() - N + k);
                *i += k;
                false
            }
            // A constant behind a branch: the next load does not wait for this one.
            None => {
                *i += N;
                true
            }
        }
    }
    out.clear();
    let mut i = start;
    loop {
        // The plain run.
        let mut more = true;
        if !U::WIDE
            && let Some(b) = t.get(i..).and_then(|t| t.first_chunk::<8>())
        {
            more = step(b, &mut i, out, S::copy8);
        }
        while more && let Some(b) = t.get(i..).and_then(|t| t.first_chunk::<16>()) {
            more = step(b, &mut i, out, S::copy16);
        }
        // The unit that ends it, and the escapes that come one after the other.
        loop {
            let mut u = unit(t, i).ok_or(i)?;
            let mut next = i + 1;
            match u {
                0x22 => return Ok((JsStr::Latin1(out), next)),
                0x5C => (u, next) = escape(t, next).ok_or(i)?,
                0..0x20 => return Err(i),
                _ => {}
            }
            let Ok(b) = u8::try_from(u) else {
                // The first unit above 0xFF.
                wide.clear();
                wide.extend(out.iter().map(|&b| u16::from(b)));
                let end = decode_wide::<U, S>(t, i, wide)?;
                return Ok((JsStr::Utf16(wide), end));
            };
            out.push(b);
            i = next;
            if unit(t, i) != Some(0x5C) {
                break;
            }
        }
    }
}

/// The rest of [`decode`] from `i` on, with two-byte units.
#[inline(never)]
fn decode_wide<U: Unit, S: JsonScan>(
    t: &[U],
    mut i: usize,
    out: &mut Vec<u16>,
) -> Result<usize, usize> {
    loop {
        while let Some(b) = t.get(i..).and_then(|t| t.first_chunk::<16>()) {
            let stop = S::stop16(b);
            if stop == Some(0) {
                break;
            }
            out.extend(b.map(Into::<u16>::into));
            if let Some(k) = stop {
                out.truncate(out.len() - 16 + k);
                i += k;
                break;
            }
            i += 16;
        }
        // The escapes that come one after the other, and the end of the text.
        loop {
            let u = unit(t, i).ok_or(i)?;
            match u {
                0x22 => return Ok(i + 1),
                0x5C => {
                    let (u, next) = escape(t, i + 1).ok_or(i)?;
                    out.push(u);
                    i = next;
                }
                0..0x20 => return Err(i),
                _ if t.len() - i < 16 => {
                    out.push(u);
                    i += 1;
                }
                _ => break,
            }
        }
    }
}

/// The unit of the escape whose `\` is before `at`, and the place after it.
#[inline(always)]
fn escape<U: Unit>(t: &[U], at: usize) -> Option<(u16, usize)> {
    let u = match unit(t, at)? {
        u @ (0x22 | 0x5C | 0x2F) => u,
        0x6E => 0x0A,
        0x74 => 0x09,
        0x72 => 0x0D,
        0x62 => 0x08,
        0x66 => 0x0C,
        0x75 => return Some((hex4(t, at + 1)?, at + 5)),
        _ => return None,
    };
    Some((u, at + 1))
}
