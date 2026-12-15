//! The JSON.parse fast build (route JSON-PARSE-FAST; FASTDIFF row `json-parse`): the parse
//! loop of `parse.rs` for a call with no callable reviver, on the text in place.
//!
//! ```text
//! text     Cx::json_parse_text gives a SEQ string, Cx::json_units its units in place (u8 for
//!          a Latin-1 text, u16 for a UTF-16 one): a view that borrows the Cx (H20 R3), so
//!          each step takes it again after a `&mut Cx` call
//! keys     the key cache (KeyCache: 64 entries of keys up to 24 code units, from the 33rd
//!          key on), else Cx::json_key: the atom of the text range, no string when it exists
//! strings  Cx::json_string: a copy of the text range; with an escape, the decoded units
//! objects  Cx::json_member (the transition of the shape, then the field store), else
//!          CreateDataProperty: the same property either way
//! arrays   CreateDataPropertyOrThrow(A, ! ToString(𝔽(i)), v) (parse.rs `append_element`)
//! numbers  as parse.rs, read in place
//! errors   the checks of parse.rs in the same order at the same positions, with its texts
//!          (parse.rs `unexpected`, `unterminated`, `bad_control`, `bad_escape`)
//! polls    one Cx::poll_interrupt per value, where parse.rs takes it
//! roots    one ScratchList: per depth the container and the pending key (2 entries, pushed
//!          at the first use of the depth), and the atoms of the key cache (one block)
//! ```
//!
//! No JS runs while the loop runs, and the text never changes (a SEQ string), so a step that
//! scans units and the `&mut Cx` call after it see the same text. The nesting depth is bounded
//! by the heap, not by the native stack (no Rust recursion), as in parse.rs.

use ep9_vm::{Cx, FlatStr, JsKey, JsResult, JsStr, JsString, Local, ScratchList, Throw};

use super::{append_element, bad_control, bad_escape, is_ws, unexpected, unterminated};

/// JSON.parse ( text ) steps 2-4 and 6 with no callable reviver, on `text` (from
/// `Cx::json_parse_text`).
pub(super) fn parse<'s>(cx: &mut Cx<'s>, text: Local<'s, FlatStr>) -> JsResult<Local<'s>> {
    let list = cx.scratch_list();
    let len = cx.string_len(text);
    match cx.json_units(text) {
        JsStr::Latin1(_) => Fast::<u8>::new(text, len, &list).run(cx),
        JsStr::Utf16(_) => Fast::<u16>::new(text, len, &list).run(cx),
    }
}

/// A code unit of the text: a Latin-1 byte or a UTF-16 code unit.
trait Unit: Copy + Eq + Into<u16> + 'static {
    /// The unit 0, for an empty cache entry.
    const ZERO: Self;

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

    /// The hash of a key for the key cache (any function of the units: the cache compares
    /// the units of a hit).
    #[inline(always)]
    fn key_hash(key: &[Self]) -> u64 {
        key.iter()
            .fold(key.len() as u64, |h, &u| mix(h, u64::from(u.into())))
    }

    /// `a == b` for two keys of the same length (at most [`CACHE_KEY_MAX`] units).
    #[inline(always)]
    fn same(a: &[Self], b: &[Self]) -> bool {
        a == b
    }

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

/// The 4 bytes at `i`, as [`word`] reads them.
#[inline(always)]
fn half(t: &[u8], i: usize) -> u64 {
    u64::from(u32::from_le_bytes(t[i..i + 4].try_into().expect("4 bytes")))
}

/// One step of the key hash: an FxHash-style mix.
#[inline(always)]
fn mix(h: u64, x: u64) -> u64 {
    (h.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95)
}

impl Unit for u8 {
    const ZERO: u8 = 0;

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

    /// The length and the first and last 8 (or 4) bytes: no loop.
    #[inline(always)]
    fn key_hash(key: &[u8]) -> u64 {
        let n = key.len();
        let (a, b) = if n >= 8 {
            (word(key, 0), word(key, n - 8))
        } else if n >= 4 {
            (half(key, 0), half(key, n - 4))
        } else {
            (key.iter().fold(0, |h, &c| h << 8 | u64::from(c)), 0)
        };
        mix(mix(n as u64, a), b)
    }

    /// By words: the first, middle and last 8 bytes cover a key of 8 to 24 bytes, the first
    /// and last 4 one of 4 to 7.
    #[inline(always)]
    fn same(a: &[u8], b: &[u8]) -> bool {
        let n = a.len();
        debug_assert!(n == b.len() && n <= CACHE_KEY_MAX);
        if n >= 8 {
            let mid = (n - 8) / 2;
            word(a, 0) == word(b, 0)
                && word(a, mid) == word(b, mid)
                && word(a, n - 8) == word(b, n - 8)
        } else if n >= 4 {
            half(a, 0) == half(b, 0) && half(a, n - 4) == half(b, n - 4)
        } else {
            a == b
        }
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
    const ZERO: u16 = 0;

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

/// The end of the JSON number at `at` and the end of its integer part (parse.rs
/// `Parser::number`), or the position of the unit that is not one (an error there).
fn number_end<U: Unit>(t: &[U], mut at: usize) -> Result<(usize, usize), usize> {
    let digit = |i: usize| unit(t, i).is_some_and(|u| (0x30..=0x39).contains(&u));
    if unit(t, at) == Some(0x2D) {
        at += 1;
    }
    match unit(t, at) {
        Some(0x30) => at += 1,
        Some(0x31..=0x39) => {
            while digit(at) {
                at += 1;
            }
        }
        _ => return Err(at),
    }
    let int_end = at;
    if unit(t, at) == Some(0x2E) {
        at += 1;
        if !digit(at) {
            return Err(at);
        }
        while digit(at) {
            at += 1;
        }
    }
    if matches!(unit(t, at), Some(0x65 | 0x45)) {
        at += 1;
        if matches!(unit(t, at), Some(0x2B | 0x2D)) {
            at += 1;
        }
        if !digit(at) {
            return Err(at);
        }
        while digit(at) {
            at += 1;
        }
    }
    Ok((at, int_end))
}

/// The value of the JSON number `units` (parse.rs `Parser::number`): a short integer folds
/// exactly; a short decimal takes Clinger's fast path ([`exact_decimal`]); anything else is
/// Rust's correctly rounded `f64` parse.
fn number_value<U: Unit>(units: &[U], integer: bool) -> f64 {
    if integer && units.len() <= 15 {
        let (neg, digits) = match units.first().map(|&u| u.into()) {
            Some(0x2D) => (true, &units[1..]),
            _ => (false, units),
        };
        let n = digits
            .iter()
            .fold(0u64, |n, &u| n * 10 + u64::from(u.into() - 0x30)) as f64;
        return if neg { -n } else { n };
    }
    if let Some(v) = exact_decimal(units) {
        return v;
    }
    U::number_text(units, |t| {
        t.parse::<f64>()
            .expect("a JSON number is a Rust float literal")
    })
}

/// 10^0 ..= 10^22: each one is a double exactly (5^22 < 2^53).
const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// Clinger's fast path for the JSON number `units` (its grammar checked): with all its digits
/// as an integer m <= 2^53 and the value m x 10^e for |e| <= 22, both m and 10^|e| are
/// doubles exactly, so one IEEE multiply or divide gives the correctly rounded value, the
/// value Rust's parse gives. `None` for any other number (more than 19 digits, a larger m or
/// |e|).
fn exact_decimal<U: Unit>(units: &[U]) -> Option<f64> {
    let u = |i: usize| units.get(i).map(|&x| x.into());
    let digit = |i: usize| {
        u(i).filter(|c| (0x30..=0x39).contains(c))
            .map(|c| u64::from(c - 0x30))
    };
    let mut i = 0;
    let neg = u(0) == Some(0x2D);
    if neg {
        i = 1;
    }
    // At most 19 digits: m < 10^19 < 2^64.
    let (mut m, mut digits, mut e) = (0u64, 0u32, 0i32);
    while let Some(d) = digit(i) {
        if digits == 19 {
            return None;
        }
        m = m * 10 + d;
        digits += 1;
        i += 1;
    }
    if u(i) == Some(0x2E) {
        i += 1;
        while let Some(d) = digit(i) {
            if digits == 19 {
                return None;
            }
            m = m * 10 + d;
            digits += 1;
            e -= 1;
            i += 1;
        }
    }
    if matches!(u(i), Some(0x65 | 0x45)) {
        i += 1;
        let sign = match u(i) {
            Some(0x2D) => {
                i += 1;
                -1
            }
            Some(0x2B) => {
                i += 1;
                1
            }
            _ => 1,
        };
        let mut x = 0i32;
        while let Some(d) = digit(i) {
            if x > 1000 {
                return None;
            }
            x = x * 10 + d as i32;
            i += 1;
        }
        e += sign * x;
    }
    debug_assert_eq!(i, units.len(), "a whole JSON number");
    if m > 1 << 53 || !(-22..=22).contains(&e) {
        return None;
    }
    let p = POW10[e.unsigned_abs() as usize];
    let v = if e >= 0 { m as f64 * p } else { m as f64 / p };
    Some(if neg { -v } else { v })
}

/// Entries of the key cache (a power of 2).
const CACHE_SLOTS: usize = 64;
/// The longest key the cache holds, in code units. `Unit::same` of u8 reads 3 words: they
/// cover a key of at most 24 bytes.
const CACHE_KEY_MAX: usize = 24;
const _: () = assert!(CACHE_KEY_MAX <= 24 && CACHE_KEY_MAX < EMPTY as usize);
/// The cache starts at the key after this many keys (a small text pays no cache setup).
const CACHE_AFTER: u32 = 32;
/// The `len` of an empty entry.
const EMPTY: u8 = u8::MAX;

/// The recent-key cache: per entry the units of a key, their hash, and the key's atom (in
/// list entry `base + i`). A key goes to the entry its hash picks; a miss interns the key and
/// replaces the entry. Its size is fixed: 64 x 24 units (1,536 bytes for u8, 3,072 for u16),
/// 64 hashes (512 bytes) and lengths (64 bytes), and 64 list entries (512 bytes).
struct KeyCache<U> {
    base: usize,
    hashes: [u64; CACHE_SLOTS],
    lens: [u8; CACHE_SLOTS],
    keys: [[U; CACHE_KEY_MAX]; CACHE_SLOTS],
}

impl<U: Unit> KeyCache<U> {
    fn new(base: usize) -> Box<KeyCache<U>> {
        Box::new(KeyCache {
            base,
            hashes: [0; CACHE_SLOTS],
            lens: [EMPTY; CACHE_SLOTS],
            keys: [[U::ZERO; CACHE_KEY_MAX]; CACHE_SLOTS],
        })
    }

    /// The entry of a key with hash `h`: its top bits.
    #[inline(always)]
    fn slot(h: u64) -> usize {
        (h >> (64 - CACHE_SLOTS.trailing_zeros())) as usize
    }
}

/// One open container (parse.rs `Frame` without the records).
#[derive(Clone, Copy)]
struct Frame {
    /// The list entry of the container.
    container: usize,
    /// The list entry of the pending key of an object; [`NO_KEY`] for an array.
    key: usize,
    /// The next index of an array.
    next: u32,
}

/// [`Frame::key`] of an array.
const NO_KEY: usize = usize::MAX;

/// The fast parse of one text.
struct Fast<'s, 'l, U: Unit> {
    text: Local<'s, FlatStr>,
    len: usize,
    at: usize,
    /// The innermost ScratchList while the parse runs (no JS runs), so it can push.
    list: &'l ScratchList<'s>,
    /// The open containers, innermost last.
    frames: Vec<Frame>,
    /// The first of the 2 list entries of each depth reached so far.
    depths: Vec<usize>,
    /// Keys seen before the cache starts.
    keys_seen: u32,
    cache: Option<Box<KeyCache<U>>>,
}

impl<'s, 'l, U: Unit> Fast<'s, 'l, U> {
    fn new(text: Local<'s, FlatStr>, len: usize, list: &'l ScratchList<'s>) -> Self {
        Fast {
            text,
            len,
            at: 0,
            list,
            frames: Vec::new(),
            depths: Vec::new(),
            keys_seen: 0,
            cache: None,
        }
    }

    /// The unit at the read position.
    #[inline(always)]
    fn peek(&self, cx: &Cx<'s>) -> Option<u16> {
        unit(view::<U>(cx, self.text), self.at)
    }

    /// Skips whitespace; the unit there.
    #[inline(always)]
    fn ws_peek(&mut self, cx: &Cx<'s>) -> Option<u16> {
        let t = view::<U>(cx, self.text);
        self.at = skip_ws(t, self.at);
        unit(t, self.at)
    }

    /// The SyntaxError at the read position (parse.rs `Parser::error`).
    fn error(&self, cx: &mut Cx<'s>) -> Throw {
        let u = self.peek(cx);
        unexpected(cx, u, self.at)
    }

    /// Opens `container` at the next depth, with its first key (an object) or none (an
    /// array). Its 2 list entries are pushed at the first use of the depth.
    fn open(&mut self, container: Local<'s>, key: Option<Local<'s>>) {
        let d = self.frames.len();
        if d == self.depths.len() {
            let i = self.list.push(Local::undefined());
            self.list.push(Local::undefined());
            self.depths.push(i);
        }
        let i = self.depths[d];
        self.list.set(i, container);
        let key = match key {
            Some(k) => {
                self.list.set(i + 1, k);
                i + 1
            }
            None => NO_KEY,
        };
        self.frames.push(Frame {
            container: i,
            key,
            next: 0,
        });
    }

    /// Parses the whole text: one JSON value with optional whitespace around it (parse.rs
    /// `Parser::run` without the records).
    fn run(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        'value: loop {
            cx.poll_interrupt()?;
            // A value starts here.
            let mut value: Local<'s> = match self.ws_peek(cx) {
                Some(0x7B) => {
                    // `{`: an object; `}` or the first key follows.
                    self.at += 1;
                    let o = cx.new_object();
                    if self.ws_peek(cx) == Some(0x7D) {
                        self.at += 1;
                        o.value()
                    } else {
                        // GC points in `key`: `o` lives in this Rust local (H20 R1).
                        let key = self.key(cx)?;
                        self.open(o.value(), Some(key));
                        continue 'value;
                    }
                }
                Some(0x5B) => {
                    // `[`: an array; `]` or the first element follows.
                    self.at += 1;
                    let a = cx.new_array();
                    if self.ws_peek(cx) == Some(0x5D) {
                        self.at += 1;
                        a.value()
                    } else {
                        self.open(a.value(), None);
                        continue 'value;
                    }
                }
                Some(0x22) => self.string(cx)?.value(),
                Some(0x2D | 0x30..=0x39) => Local::number(self.number(cx)?),
                Some(0x74) => self.literal(cx, b"true", Local::boolean(true))?,
                Some(0x66) => self.literal(cx, b"false", Local::boolean(false))?,
                Some(0x6E) => self.literal(cx, b"null", Local::null())?,
                _ => return Err(self.error(cx)),
            };
            // The value ends here: the open containers take it, innermost first, while they
            // close.
            loop {
                let Some(&frame) = self.frames.last() else {
                    self.ws_peek(cx);
                    if self.at != self.len {
                        return Err(self.error(cx));
                    }
                    return Ok(value);
                };
                let container = self
                    .list
                    .get(frame.container)
                    .as_object()
                    .expect("open containers are objects");
                if frame.key == NO_KEY {
                    // An array element: CreateDataPropertyOrThrow(A, ! ToString(𝔽(i)), v).
                    append_element(cx, container, u64::from(frame.next), value)?;
                    self.frames.last_mut().expect("open").next += 1;
                    match self.ws_peek(cx) {
                        Some(0x2C) => {
                            self.at += 1;
                            continue 'value;
                        }
                        Some(0x5D) => self.at += 1,
                        _ => return Err(self.error(cx)),
                    }
                } else {
                    // An object member: CreateDataProperty (`__proto__` is an ordinary key).
                    // The key is an atom, so `intern` gives it back with no allocation.
                    let k = self
                        .list
                        .get(frame.key)
                        .as_string()
                        .expect("a member key is a string");
                    let k = cx.intern(k);
                    if !cx.json_member(container, k, value) {
                        cx.create_data_property_or_throw(container, k, value)?;
                    }
                    match self.ws_peek(cx) {
                        Some(0x2C) => {
                            self.at += 1;
                            let key = self.key(cx)?;
                            self.list.set(frame.key, key);
                            continue 'value;
                        }
                        Some(0x7D) => self.at += 1,
                        _ => return Err(self.error(cx)),
                    }
                }
                // The container closed: it is the value for the next one out.
                value = container.value();
                self.frames.pop();
            }
        }
    }

    /// Whitespace, then a member name and its `:` (parse.rs: `skip_ws`, then `Parser::key`):
    /// the key, an atom.
    fn key(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let t = view::<U>(cx, self.text);
        self.at = skip_ws(t, self.at);
        if unit(t, self.at) != Some(0x22) {
            return Err(self.error(cx));
        }
        let start = self.at + 1;
        let end = U::plain_end(t, start);
        if unit(t, end) != Some(0x22) {
            // An escape (or an error): the string's own steps, then `:`.
            let s = self.string(cx)?;
            if self.ws_peek(cx) != Some(0x3A) {
                return Err(self.error(cx));
            }
            self.at += 1;
            return Ok(cx.intern(s).into());
        }
        self.at = skip_ws(t, end + 1);
        if unit(t, self.at) != Some(0x3A) {
            return Err(self.error(cx));
        }
        self.at += 1;
        Ok(self.intern(cx, start, end))
    }

    /// The atom of the units `start..end` of the text (a key with no escape): from the key
    /// cache, or `Cx::json_key`.
    fn intern(&mut self, cx: &mut Cx<'s>, start: usize, end: usize) -> Local<'s> {
        let n = end - start;
        if self.cache.is_none() {
            self.keys_seen += 1;
            if self.keys_seen > CACHE_AFTER {
                let base = self.list.len();
                for _ in 0..CACHE_SLOTS {
                    self.list.push(Local::undefined());
                }
                self.cache = Some(KeyCache::new(base));
            }
        }
        let Some(c) = self.cache.as_deref_mut().filter(|_| n <= CACHE_KEY_MAX) else {
            return cx.json_key(self.text, start, end).into();
        };
        let key = &view::<U>(cx, self.text)[start..end];
        let h = U::key_hash(key);
        let i = KeyCache::<U>::slot(h);
        if c.hashes[i] == h && usize::from(c.lens[i]) == n && U::same(&c.keys[i][..n], key) {
            return self.list.get(c.base + i);
        }
        let k: Local<'s, JsKey> = cx.json_key(self.text, start, end);
        c.keys[i][..n].copy_from_slice(&view::<U>(cx, self.text)[start..end]);
        c.hashes[i] = h;
        c.lens[i] = n as u8;
        self.list.set(c.base + i, k);
        k.into()
    }

    /// `true`, `false` or `null` (parse.rs `Parser::literal`).
    fn literal(&mut self, cx: &mut Cx<'s>, word: &[u8], v: Local<'s>) -> JsResult<Local<'s>> {
        let t = view::<U>(cx, self.text);
        for &b in word {
            if unit(t, self.at) != Some(u16::from(b)) {
                return Err(self.error(cx));
            }
            self.at += 1;
        }
        Ok(v)
    }

    /// A JSON number (parse.rs `Parser::number`).
    fn number(&mut self, cx: &mut Cx<'s>) -> JsResult<f64> {
        let t = view::<U>(cx, self.text);
        let start = self.at;
        match number_end(t, start) {
            Ok((end, int_end)) => {
                self.at = end;
                Ok(number_value(&t[start..end], end == int_end))
            }
            Err(at) => {
                self.at = at;
                Err(self.error(cx))
            }
        }
    }

    /// A JSON string at `"` (parse.rs `Parser::string`): a copy of the text range, or with an
    /// escape the decoded units.
    fn string(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        self.at += 1;
        let start = self.at;
        let t = view::<U>(cx, self.text);
        let end = U::plain_end(t, start);
        match unit(t, end) {
            Some(0x22) => {
                self.at = end + 1;
                return Ok(cx.json_string(self.text, start, end));
            }
            None => {
                self.at = end;
                return Err(unterminated(cx, end));
            }
            Some(0x5C) => {}
            Some(_) => {
                self.at = end;
                return Err(bad_control(cx, end));
            }
        }
        // An escape at `end`.
        let mut out: Vec<u16> = t[start..end].iter().map(|&u| u.into()).collect();
        self.at = end;
        loop {
            match unit(t, self.at) {
                None => return Err(unterminated(cx, self.at)),
                Some(0x22) => {
                    self.at += 1;
                    return cx.new_string_utf16(&out);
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
                    out.push(u);
                }
                Some(u) if u < 0x20 => return Err(bad_control(cx, self.at)),
                Some(u) => {
                    self.at += 1;
                    out.push(u);
                }
            }
        }
    }
}
