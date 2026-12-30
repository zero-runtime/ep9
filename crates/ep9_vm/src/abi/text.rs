//! The steps of the String builtins that `string/steps.rs` runs in place, on the builtin ABI (H20 part 2).
//!
//! ```text
//! Cx::string_trim            TrimString (§22.1.3.32.1)            trim, trimStart, trimEnd
//! Cx::string_has_at          the compare of startsWith, endsWith
//! Cx::string_is_well_formed  IsStringWellFormedUnicode (§7.2.9)   isWellFormed, toWellFormed
//! Cx::string_pad             StringPad (§22.1.3.17.2)             padStart, padEnd
//! Cx::string_repeat          `n` copies of a text                 repeat
//! Cx::number_prefix          the number at the start of a text    parseFloat
//! ```

use ep9_value::JsResult;

use super::{Cx, FlatStr, JsString, Local};
use crate::builtins::BuiltinId;
use crate::numconv;
use crate::string::{self, JsStr, MAX_STRING_LENGTH, steps};
use crate::{kinds, object};

impl<'s> Cx<'s> {
    /// `s` without the white space at its start (`start`) and at its end (`end`): TrimString
    /// (§22.1.3.32.1). `s` itself when there is none. A GC point; no JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("  a b ")?;
    ///         let (both, end) = (cx.string_trim(s, true, true), cx.string_trim(s, false, true));
    ///         Ok((cx.to_rust_string(both)?, cx.to_rust_string(end)?))
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, ("a b".to_string(), "  a b".to_string()));
    /// ```
    pub fn string_trim(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        start: bool,
        end: bool,
    ) -> Local<'s, JsString> {
        // GC points: `s` lives in this frame, and a rope holds its flat form.
        let s = string::flatten(self.cx, s.into().bits());
        Self::local(steps::trim(self.rt(), s, start, end))
    }

    /// True if the code units of `s` from the index `at` on start with those of `part`. A GC point (both
    /// strings are flattened); no JS.
    pub fn string_has_at(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        at: usize,
        part: impl Into<Local<'s, JsString>>,
    ) -> bool {
        // GC points: both strings live in this frame, and a rope holds its flat form.
        let (s, part) = (s.into().bits(), part.into().bits());
        let s = string::flatten(self.cx, s);
        let part = string::flatten(self.cx, part);
        steps::has_at(s, at, part)
    }

    /// IsStringWellFormedUnicode ( `s` ) (§7.2.9). A GC point (`s` is flattened); no JS.
    pub fn string_is_well_formed(&mut self, s: impl Into<Local<'s, JsString>>) -> bool {
        let s = string::flatten(self.cx, s.into().bits());
        steps::is_well_formed(string::view(self.cx, s))
    }

    /// True if `is` holds for a code unit of the flat string `s`; `None` for a rope. Not a GC point.
    #[inline]
    pub fn flat_has_unit(
        &self,
        s: impl Into<Local<'s, JsString>>,
        is: impl Fn(u16) -> bool,
    ) -> Option<bool> {
        let s = s.into().bits();
        string::is_flat(s).then(|| match string::view(self.cx, s) {
            JsStr::Latin1(t) => t.iter().any(|&c| is(u16::from(c))),
            JsStr::Utf16(t) => t.iter().any(|&c| is(c)),
        })
    }

    /// `[[OriginalSource]]` of the RegExp `r`; `None` for another value. Not a GC point.
    pub fn regexp_source_text(&self, r: impl Into<Local<'s>>) -> Option<Local<'s, JsString>> {
        let r = r.into().bits();
        if object::slot_class(r) != Some(super::ObjectClass::RegExp.id()) {
            return None;
        }
        let source = object::slot_get(r, crate::regexp::slot::SOURCE);
        kinds::is_string(source).then(|| Self::local(source))
    }

    /// [`Cx::regexp_has_initial_flags`], known from the check of an earlier call of it; false if there was
    /// none. Not a GC point.
    pub fn regexp_has_checked_flags(
        &self,
        rx: impl Into<Local<'s>>,
        getters: &[BuiltinId; 9],
    ) -> bool {
        crate::regexp::has_checked_flags(self.rt(), rx.into().bits(), getters)
    }

    /// StringPad ( `s`, `to`, `fill`, placement ) (§22.1.3.17.2): `s` with copies of `fill` (`None`: a
    /// space) before it (`at_start`) or after it, `to` code units long; `s` itself if it has that many
    /// units, or for an empty `fill`. RangeError "Invalid string length" past the length limit. A GC
    /// point; no JS.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let r = iso
    ///     .with_cx(|cx| {
    ///         let (s, fill) = (cx.new_string("7")?, cx.new_string("ab")?);
    ///         let r = cx.string_pad(s, 6, Some(fill), true)?;
    ///         cx.to_rust_string(r)
    ///     })
    ///     .unwrap();
    /// assert_eq!(r, "ababa7");
    /// ```
    pub fn string_pad(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        to: u64,
        fill: Option<Local<'s, JsString>>,
        at_start: bool,
    ) -> JsResult<Local<'s, JsString>> {
        let s = s.into();
        if to <= string::str_len(s.bits()) as u64
            || fill.is_some_and(|f| string::str_len(f.bits()) == 0)
        {
            return Ok(s);
        }
        if to > MAX_STRING_LENGTH as u64 {
            return Err(self.throw_range_error("Invalid string length"));
        }
        // GC points: `s` and `fill` live in this frame.
        let flat = fill.map(|f| string::flatten(self.cx, f.bits()));
        Ok(Self::local(steps::pad(
            self.rt(),
            s.bits(),
            to as usize,
            flat,
            at_start,
        )))
    }

    /// `n` copies of `s` one after the other (§22.1.3.18 step 6). RangeError "Invalid string length" past
    /// the length limit. A GC point; no JS.
    pub fn string_repeat(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        n: usize,
    ) -> JsResult<Local<'s, JsString>> {
        let s = s.into();
        let len = string::str_len(s.bits());
        if n == 0 || len == 0 {
            return Ok(Self::local(self.rt().atom(crate::atoms::Atom::Empty)));
        }
        if n > MAX_STRING_LENGTH / len {
            return Err(self.throw_range_error("Invalid string length"));
        }
        Ok(Self::local(steps::repeat(self.rt(), s.bits(), n)))
    }

    /// The value of the longest StrDecimalLiteral that the flat string `s` starts with (§19.2.4), if it
    /// is a one-byte text; NaN for no text and for one that starts with a letter.
    /// `None`: the caller reads the text itself. Not a GC point.
    pub fn number_prefix(&self, s: Local<'s, FlatStr>) -> Option<f64> {
        match string::view(self.cx, s.bits()) {
            JsStr::Latin1(text) => numconv::parse_float(text),
            JsStr::Utf16(_) => None,
        }
    }

    /// parseInt ( `s`, `radix` ) (§19.2.5) with a radix of 2 to 36, or 0 for none, for a flat one-byte string
    /// with a digit of the radix, and a result below 10^15. `None`: the caller runs the steps. Not a GC point.
    pub fn integer_prefix(&self, s: Local<'s, FlatStr>, radix: u32) -> Option<f64> {
        match string::view(self.cx, s.bits()) {
            JsStr::Latin1(text) => numconv::int_prefix(text, radix),
            JsStr::Utf16(_) => None,
        }
    }
}
