//! String search and bulk copy on the string payload (H20 part 2; OXC-PERF wave 2
//! STR-SEARCH-SIMD).
//!
//! ```text
//! Cx::string_index_of       StringIndexOf (§6.1.4.1)            indexOf, includes
//! Cx::string_last_index_of  the lastIndexOf scan (§22.1.3.11)   lastIndexOf
//! Cx::push_code_units       one bulk copy of a range of units   the `units` helper
//! Cx::push_substrings       pieces of one string into a new Array   split, match
//! Cx::string_splice         one string with some spans replaced     replace
//! Cx::string_concat         a + b for two strings                   concat
//! Cx::string_ascii_case     the case mapping of an ASCII string     toLowerCase, toUpperCase
//! Cx::string_of_unit        the string of one code unit             fromCharCode
//! ```
//!
//! The two searches flatten both strings (the only GC point before the search), then read the
//! code units in place: no copy, no call per unit. The first-unit scan of a forward search
//! uses the SIMD body of the CPU (`string/search.rs`; SSE2 or AVX2 on x86-64, NEON on
//! aarch64). That body is a human fast path (FASTDIFF row `unit-search`):
//! `Cx::set_human_fast_paths(false)` makes the scan scalar. A search polls once per 256 code
//! units of work, as [`Cx::poll_interrupt`] does, and takes its views again after each poll.
//!
//! `push_substrings` and `string_splice` are human fast paths too (FASTDIFF row
//! `string-pieces`): off, the first runs CreateDataPropertyOrThrow per piece, and the second
//! joins the parts in a buffer.

use ep9_value::JsResult;

use super::{Args, Cx, FlatStr, JsArray, JsString, Local};
use crate::frame::{UNDEFINED, int32_bits};
use crate::object::{self, arr, elems};
use crate::string::{self, Dir, JsStr, JsonText, MAX_STRING_LENGTH, search};

impl<'s> Cx<'s> {
    /// StringIndexOf ( string, searchValue, fromIndex ) (§6.1.4.1) on UTF-16 code units: the
    /// first index `i >= from` at which `search` occurs in `s`, or `None` (the spec's
    /// not-found). An empty `search` gives `from` when `from <= len(s)`. Either string can be
    /// Latin-1 or UTF-16. Flattens both strings (a GC point; the only allocation), then
    /// searches their units in place. Polls once per 256 code units of work; `Err` only when
    /// the isolate terminates.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("abcabc")?;
    ///         let c = cx.new_string("ca")?;
    ///         Ok((cx.string_index_of(s, c, 0)?, cx.string_index_of(s, c, 3)?))
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, (Some(2), None));
    /// ```
    pub fn string_index_of(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        search: impl Into<Local<'s, JsString>>,
        from: usize,
    ) -> JsResult<Option<usize>> {
        let (s, search) = (s.into().bits(), search.into().bits());
        let (len, n) = (string::str_len(s), string::str_len(search));
        if n == 0 {
            return Ok((from <= len).then_some(from));
        }
        if from >= len || n > len - from {
            return Ok(None);
        }
        self.search(Dir::Forward, s, search, from)
    }

    /// The scan of String.prototype.lastIndexOf (§22.1.3.11 steps 10-12) on UTF-16 code
    /// units: the last index `i <= from` at which `search` occurs in `s`, or `None`. An empty
    /// `search` gives `min(from, len(s))`. Flattens both strings (a GC point), then searches
    /// their units in place, backward. Polls once per 256 code units of work.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("abcabc")?;
    ///         let c = cx.new_string("bc")?;
    ///         Ok((cx.string_last_index_of(s, c, 9)?, cx.string_last_index_of(s, c, 3)?))
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, (Some(4), Some(1)));
    /// ```
    pub fn string_last_index_of(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        search: impl Into<Local<'s, JsString>>,
        from: usize,
    ) -> JsResult<Option<usize>> {
        let (s, search) = (s.into().bits(), search.into().bits());
        let (len, n) = (string::str_len(s), string::str_len(search));
        let Some(last) = len.checked_sub(n) else {
            return Ok(None);
        };
        let start = from.min(last);
        if n == 0 {
            return Ok(Some(start));
        }
        self.search(Dir::Backward, s, search, start)
    }

    /// Appends the code units `from..to` of the flat string `s` to `out` in one bulk copy. Not
    /// a GC point. Panics on a range that is not inside `s` (`from <= to <= len(s)`).
    pub fn push_code_units(
        &self,
        s: Local<'s, FlatStr>,
        from: usize,
        to: usize,
        out: &mut Vec<u16>,
    ) {
        string::push_units(s.bits(), from, to, out);
    }

    /// The search loop of [`Cx::string_index_of`] and [`Cx::string_last_index_of`]: `search`
    /// is not empty, and `start` is a valid first candidate.
    fn search(&mut self, dir: Dir, s: u64, search: u64, start: usize) -> JsResult<Option<usize>> {
        // GC points: both strings are in the caller's Locals, and a flat form is held by its
        // CONS (V9-D13), so neither flat cell can die; cells never move (H19).
        let s = string::flatten(self.cx, s);
        let search = string::flatten(self.cx, search);
        let k = if crate::call::human_fast_paths(self.rt()) {
            search::Kernel::detect()
        } else {
            search::Kernel::scalar()
        };
        if dir == Dir::Forward && k != search::Kernel::scalar() {
            crate::call::fast_hit!(7);
        }
        let mut c = search::Cursor::new(start);
        loop {
            // Not a GC point: the step takes the views and drops them before it returns.
            match string::search_step(k, dir, s, search, &mut c) {
                search::Step::Found(i) => return Ok(Some(i)),
                search::Step::NotFound => return Ok(None),
                search::Step::Poll => self.poll_interrupt()?,
            }
        }
    }
}

/// The start of a span of [`Cx::push_substrings`] that stands for undefined.
pub const NO_SPAN: u32 = u32::MAX;

impl<'s> Cx<'s> {
    /// CreateDataPropertyOrThrow(`a`, ! ToString(𝔽(n)), v) for each span of `spans`, in order,
    /// where n is the length of `a` and v the substring of `s` from the first number of the span
    /// to the second (UTF-16 code units), or undefined for a span that starts at [`NO_SPAN`]. `a`
    /// is an Array that the caller made with [`Cx::new_array`] and gave to no script; the
    /// elements it has came from this method. No JS and no poll: the caller polls. A GC point.
    /// Panics on a span that is not inside `s`.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let n = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("ab,cd")?;
    ///         let a = cx.new_array();
    ///         cx.push_substrings(a, s, &[(0, 2), (3, 5)])?;
    ///         let second = cx.get_index(a, 1)?;
    ///         Ok((cx.array_length(a), cx.to_rust_string(second)?))
    ///     })
    ///     .unwrap();
    /// assert_eq!(n, (Some(2), "cd".to_string()));
    /// ```
    pub fn push_substrings(
        &mut self,
        a: Local<'s, JsArray>,
        s: impl Into<Local<'s, JsString>>,
        spans: &[(u32, u32)],
    ) -> JsResult<()> {
        let s = s.into();
        let (a_bits, s_bits) = (a.bits(), s.bits());
        let piece = |rt: &_, (from, to): (u32, u32)| {
            if from == NO_SPAN {
                UNDEFINED
            } else {
                string::substring(rt, s_bits, from as usize, to as usize)
            }
        };
        let at = object::array_len_dense(a_bits);
        let end = at as usize + spans.len();
        if !crate::call::human_fast_paths(self.rt()) || end > arr::MAX_LENGTH as usize {
            for (i, &span) in spans.iter().enumerate() {
                let v: Local<'s> = Self::local(piece(self.rt(), span));
                self.create_data_property_index_or_throw(a, u64::from(at) + i as u64, v)?;
            }
            return Ok(());
        }
        if spans.is_empty() {
            return Ok(());
        }
        crate::call::fast_hit!(34);
        let rt = self.rt();
        // GC points: `a`, `s` and the elements cell live in this frame. The elements past the
        // length are not holes until the last store: no JS runs before it.
        let e = super::room_for(rt, a_bits, spans.len() as u32);
        for (i, &span) in spans.iter().enumerate() {
            let v = piece(rt, span);
            object::wr(&rt.heap, e, elems::DATA + 8 * (at as usize + i), v);
        }
        object::init(object::cell(a_bits), arr::LENGTH, int32_bits(end as i32));
        Ok(())
    }

    /// The strings `parts` in one string. RangeError "Invalid string length" past the length limit. No JS. A GC
    /// point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let (a, b) = (cx.new_string("a")?, cx.new_string("\u{4e2d}")?);
    ///         let r = cx.concat_all(&[a, b, a])?;
    ///         cx.to_rust_string(r)
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, "a\u{4e2d}a");
    /// ```
    pub fn concat_all(&mut self, parts: &[Local<'s, JsString>]) -> JsResult<Local<'s, JsString>> {
        const MOST: usize = 8;
        assert!(parts.len() <= MOST);
        // GC point: the strings live in the frame of the caller, and here.
        let mut bits = [0; MOST];
        bits.iter_mut().zip(parts).for_each(|(b, p)| *b = p.bits());
        match string::concat_all(self.rt(), &bits[..parts.len()]) {
            Some(s) => Ok(Self::local(s)),
            None => Err(self.throw_range_error("Invalid string length")),
        }
    }

    /// `s` with each span of `spans` (UTF-16 code units; in order, none starts before the end of
    /// the one before it) replaced by a string: `with[i]` for span `i`, or `with[0]` for all if
    /// `with` has one string. RangeError "Invalid string length" past the length limit. One
    /// poll unit per 512 code units of the result; no JS. A GC point. Panics on a span that is
    /// not inside `s`.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let (s, w) = (cx.new_string("a1b2")?, cx.new_string("--")?);
    ///         let r = cx.string_splice(s, &[(1, 2), (3, 4)], &[w])?;
    ///         cx.to_rust_string(r)
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, "a--b--");
    /// ```
    pub fn string_splice(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        spans: &[(u32, u32)],
        with: &[Local<'s, JsString>],
    ) -> JsResult<Local<'s, JsString>> {
        /// Up to here the parts of a result with a two-byte part go through a buffer: one walk over them, not two.
        const FEW_UNITS: usize = 64;
        /// Gives `put` the parts of the result in order: `s` with `with(i)` in the place of the span `i`.
        fn each_part<'a>(
            s: JsStr<'a>,
            spans: &[(u32, u32)],
            with: impl Fn(usize) -> JsStr<'a>,
            mut put: impl FnMut(JsStr<'a>),
        ) {
            let part = |from: usize, to: usize| match s {
                JsStr::Latin1(b) => JsStr::Latin1(&b[from..to]),
                JsStr::Utf16(u) => JsStr::Utf16(&u[from..to]),
            };
            let mut last = 0;
            for (i, &(from, to)) in spans.iter().enumerate() {
                put(part(last, from as usize));
                put(with(i));
                last = to as usize;
            }
            put(part(last, s.len()));
        }
        let s = s.into().bits();
        if spans.is_empty() {
            return Ok(Self::local(s));
        }
        assert!(with.len() == 1 || with.len() == spans.len());
        let n = string::str_len(s);
        let one = with.len() == 1;
        let new_text = |i: usize| with[if one { 0 } else { i }].bits();
        let (mut len, mut last) = (n as u64, 0);
        for (i, &(from, to)) in spans.iter().enumerate() {
            assert!(last <= from && from <= to && to as usize <= n);
            last = to;
            // `len` keeps every unit after this span, so this never goes below 0.
            len = len - u64::from(to - from) + string::str_len(new_text(i)) as u64;
        }
        if len > MAX_STRING_LENGTH as u64 {
            return Err(self.throw_range_error("Invalid string length"));
        }
        let len = len as usize;
        for _ in 0..len >> 9 {
            self.poll_interrupt()?;
        }
        // GC points: the strings live in this frame and in `with`; each holds its flat form.
        let s = string::flatten(self.cx, s);
        let mut latin1 = matches!(string::view(self.cx, s), JsStr::Latin1(_));
        for w in with {
            let w = string::flatten(self.cx, w.bits());
            latin1 &= matches!(string::view(self.cx, w), JsStr::Latin1(_));
        }
        let rt = self.rt();
        let fast = crate::call::human_fast_paths(rt);
        let view = |b: u64| string::view(self.cx, b);
        let new_view = |i: usize| view(new_text(i));
        // Writes the parts of the result.
        let fill = |mut out: &mut [u16]| {
            each_part(view(s), spans, new_view, |p| {
                let (to, rest) = core::mem::take(&mut out).split_at_mut(p.len());
                match p {
                    JsStr::Latin1(b) => to.iter_mut().zip(b).for_each(|(t, &c)| *t = c.into()),
                    JsStr::Utf16(u) => to.copy_from_slice(u),
                }
                out = rest;
            });
        };
        if fast && latin1 && len != 0 {
            crate::call::fast_hit!(34);
            let bytes = |b: u64| match view(b) {
                JsStr::Latin1(b) => b,
                JsStr::Utf16(_) => unreachable!("checked above"),
            };
            let made = string::new_latin1_with(rt, len, |mut out| {
                let mut put = |b: &[u8]| {
                    let (head, rest) = core::mem::take(&mut out).split_at_mut(b.len());
                    head.copy_from_slice(b);
                    out = rest;
                };
                let (text, mut last) = (bytes(s), 0);
                for (i, &(from, to)) in spans.iter().enumerate() {
                    put(&text[last..from as usize]);
                    put(bytes(new_text(i)));
                    last = to as usize;
                }
                put(&text[last..]);
            });
            return Ok(Self::local(made));
        }
        if fast && len != 0 {
            crate::call::fast_hit!(34);
            // (a result with no unit above U+00FF is a one-byte string)
            let made = if len <= FEW_UNITS {
                let mut units = [0; FEW_UNITS];
                fill(&mut units[..len]);
                string::new_string_utf16(rt, &units[..len])
            } else {
                let mut wide = false;
                each_part(view(s), spans, new_view, |p| {
                    if let JsStr::Utf16(u) = p {
                        wide = wide || string::any_wide(u);
                    }
                });
                if wide {
                    string::new_utf16_with(rt, len, fill)
                } else {
                    string::new_latin1_with(rt, len, |mut out| {
                        each_part(view(s), spans, new_view, |p| {
                            let (to, rest) = core::mem::take(&mut out).split_at_mut(p.len());
                            match p {
                                JsStr::Latin1(b) => string::copy_bytes(to, b),
                                JsStr::Utf16(u) => {
                                    to.iter_mut().zip(u).for_each(|(t, &c)| *t = c as u8);
                                }
                            }
                            out = rest;
                        });
                    })
                }
            };
            return Ok(Self::local(made));
        }
        let mut out = JsonText::new();
        each_part(view(s), spans, new_view, |p| match p {
            JsStr::Latin1(b) => out.push_ascii(b),
            JsStr::Utf16(u) => out.push_units(u),
        });
        self.json_text_finish(out)
    }

    /// The case mapping of `s` (to upper case if `upper`, else to lower case) if `s` is a
    /// one-byte string of ASCII characters only: each letter maps alone there (Unicode
    /// UnicodeData; SpecialCasing has no ASCII entry). `s` itself if no letter changes. `None`
    /// for any other string: the caller runs the full mapping. No JS. A GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let (s, e) = (cx.new_string("Ab1")?, cx.new_string("\u{e9}")?);
    ///         let r = cx.string_ascii_case(s, false).expect("ASCII");
    ///         Ok((cx.to_rust_string(r)?, cx.string_ascii_case(e, true).is_none()))
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, ("ab1".to_string(), true));
    /// ```
    pub fn string_ascii_case(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        upper: bool,
    ) -> Option<Local<'s, JsString>> {
        let s = s.into();
        // GC points: `s` lives in this frame, and a rope holds its flat form.
        let flat = string::flatten(self.cx, s.bits());
        let first = if upper { b'a' } else { b'A' };
        let changes = |b: u8| b.wrapping_sub(first) < 26;
        let (n, one) = {
            let JsStr::Latin1(text) = string::view(self.cx, flat) else {
                return None;
            };
            // No early exit: a vector loop.
            let (all, any) = text
                .iter()
                .fold((0, false), |(all, any), &b| (all | b, any | changes(b)));
            if !all.is_ascii() {
                return None;
            }
            if !any {
                return Some(s);
            }
            (text.len(), text[0])
        };
        let rt = self.rt();
        if n == 1 {
            return Some(Self::local(string::single_char(rt, one ^ 0x20)));
        }
        let made = string::new_latin1_with(rt, n, |out| {
            if let JsStr::Latin1(text) = string::view(self.cx, flat) {
                for (o, &b) in out.iter_mut().zip(text) {
                    *o = b ^ (u8::from(changes(b)) << 5);
                }
            }
        });
        Some(Self::local(made))
    }

    /// The string of the one code unit `unit`: the atom of a Latin-1 unit (no new cell after
    /// its first use, as `s[i]` gives it), else a new string. A GC point; no JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.string_of_unit(0x41);
    ///         cx.to_rust_string(s)
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, "A");
    /// ```
    pub fn string_of_unit(&mut self, unit: u16) -> Local<'s, JsString> {
        let rt = self.rt();
        Self::local(match u8::try_from(unit) {
            Ok(c) => string::single_char(rt, c),
            Err(_) => string::new_string_utf16(rt, &[unit]),
        })
    }

    /// The string-concatenation of `a` and `b`, as `a + b` makes it (a long result is a rope).
    /// RangeError "Invalid string length" past the length limit. A GC point; no JS.
    pub fn string_concat(
        &mut self,
        a: impl Into<Local<'s, JsString>>,
        b: impl Into<Local<'s, JsString>>,
    ) -> JsResult<Local<'s, JsString>> {
        self.concat(a.into(), b.into())
    }
}

/// String.prototype.charCodeAt ( pos ) (§22.1.3.3): the host function of `BuiltinId` 6.2
/// (`charCodeAt` of `%String.prototype%`). Moved from `ep9_builtins` (M15-P1 CHARCODE) with no
/// change of its steps, so that the VM can name it: the arm of `CallProperty1` in
/// `interp/slow/call.rs` (`call_property`) knows the builtin by this function pointer, not by a
/// name. The builtin table of `ep9_builtins` names it through
/// `ep9_vm::internals::STRING_CHAR_CODE_AT`. Not generic and never inlined, so the program has
/// one copy of it and one address.
#[inline(never)]
pub(crate) fn char_code_at<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // Fast path (FASTDIFF row `char-code-at`): a String value `this` and an int32 `pos`.
    // ToString(this) is `this` and ToIntegerOrInfinity(pos) is `pos`, so steps 1-3 run no
    // user code and the result is the same. Every other shape takes the spec steps below.
    if let (Some(s), Some(position)) = (this.as_string(), args.get(0).as_int32()) {
        let size = cx.string_len(s);
        if position < 0 || position as usize >= size {
            return Ok(Local::number(f64::NAN));
        }
        let s = cx.flatten(s)?;
        let unit = cx
            .code_unit_at(s, position as usize)
            .expect("position < size");
        return Ok(Local::int32(i32::from(unit)));
    }
    // 1. Let O be ? RequireObjectCoercible(this value).
    if this.is_undefined_or_null() {
        return Err(cx.throw_type_error("String.prototype.charCodeAt called on null or undefined"));
    }
    // 2. Let S be ? ToString(O).
    let s = cx.to_string(this)?;
    // 3. Let position be ? ToIntegerOrInfinity(pos).
    let position = cx.to_integer_or_infinity(args.get(0))?;
    // 4. Let size be the length of S.
    let size = cx.string_len(s);
    // 5. If position < 0 or position ≥ size, return NaN.
    if position < 0.0 || position >= size as f64 {
        return Ok(Local::number(f64::NAN));
    }
    // 6. Return the Number value for the numeric value of the code unit at index position
    //    within the String S.
    let s = cx.flatten(s)?;
    let unit = cx
        .code_unit_at(s, position as usize)
        .expect("position < size");
    Ok(Local::int32(i32::from(unit)))
}

/// The `ic-stats` counters of the `charCodeAt` arm (M15-P1 CHARCODE; feature `ic-stats`, never
/// in `ep9`, dep-guards check 11; the report build form of `ic.rs` `stats`). Per thread (the
/// isolate's thread); one line on stderr when that thread ends, if a count is not 0:
///
/// ```text
/// ep9 ic-stats: charcode arm=A host=B (not-string=a rope=b index=c poll=d off=e other=f stack=g)
/// ```
///
/// A: the calls that the arm answered (`interp/slow/call.rs` `call_property::<1>`). B: the runs
/// of [`char_code_at`] entered from `call::call_host_from_bytecode`. a to e and g: the calls
/// whose callee is this builtin that the arm sent to the old body, by the test that failed: the
/// receiver is not a string (a); a rope (b); the index is not an int32 in range (c); a poll
/// due (d, counted where the budget test fails); the fast paths off, or the arm off in a test
/// (e); a stack test (g: `call::host_call_fits`, redesign D-11). So a + b + c + d + e + g <= B;
/// the rest of B are the runs from another call path (on x86-64 the calls in the call record
/// window, which take `slow::call`; a `Wide` call). f: the host calls of `call_property::<1>`
/// whose callee is another host function (`Math.sqrt`, `a.push`): they pass the host test and
/// fail the `charCodeAt` test of the seam (SET-16 car 2, C'), so they never reach the arm.
#[cfg(feature = "ic-stats")]
pub(crate) mod char_code_stats {
    use core::cell::Cell;

    /// The columns of the line, in order.
    #[derive(Clone, Copy)]
    pub(crate) enum Col {
        /// The arm answered the call.
        Arm = 0,
        /// A run of the builtin from `call_host_from_bytecode`.
        Host = 1,
        /// Declined: the receiver is not a string.
        NotString = 2,
        /// Declined: a rope.
        Rope = 3,
        /// Declined: the index is not an int32 below the length.
        Index = 4,
        /// Declined: a poll is due.
        Poll = 5,
        /// Declined: the human fast paths are off, or a test turned the arm off.
        Off = 6,
        /// Not this builtin: a host call of `call_property::<1>` with another host function.
        Other = 7,
        /// Declined: a stack test (`call::host_call_fits`).
        Stack = 8,
    }

    struct Counters([Cell<u64>; 9]);

    impl Drop for Counters {
        fn drop(&mut self) {
            let n: Vec<u64> = self.0.iter().map(Cell::get).collect();
            if n.iter().all(|&x| x == 0) {
                return;
            }
            eprintln!(
                "ep9 ic-stats: charcode arm={} host={} (not-string={} rope={} index={} poll={} off={} other={} stack={})",
                n[0], n[1], n[2], n[3], n[4], n[5], n[6], n[7], n[8]
            );
        }
    }

    std::thread_local! {
        static C: Counters = const { Counters([const { Cell::new(0) }; 9]) };
    }

    /// Counts one event of column `col`.
    #[inline(never)]
    pub(crate) fn bump(col: Col) {
        C.with(|c| {
            let x = &c.0[col as usize];
            x.set(x.get() + 1);
        });
    }

    /// Counts a run of the host function `h` from `call_host_from_bytecode` if `h` is
    /// [`super::char_code_at`].
    #[inline(always)]
    pub(crate) fn host_run(h: crate::host::HostFn) {
        if core::ptr::fn_addr_eq(h, super::char_code_at as crate::host::HostFn) {
            bump(Col::Host);
        }
    }
}

/// Counts an event of the `charCodeAt` arm (a column of `char_code_stats::Col`) with feature
/// `ic-stats`; nothing without it.
macro_rules! char_code_count {
    ($col:ident) => {
        #[cfg(feature = "ic-stats")]
        $crate::abi::strings::char_code_stats::bump(
            $crate::abi::strings::char_code_stats::Col::$col,
        );
    };
}
pub(crate) use char_code_count;
