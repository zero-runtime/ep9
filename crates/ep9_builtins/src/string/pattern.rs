//! The pattern methods (§22.1.3.13, §22.1.3.19-20, §22.1.3.22-23): match, replace,
//! replaceAll, search and split, plus GetSubstitution (§22.1.3.19.1). IsRegExp (§7.2.8) is
//! `crate::regexp::is_reg_exp`.
//!
//! ```text
//! s.split(sep, lim)        sep an Object with a @@split method ──> Call(it, sep, «O, lim»)
//! s.replace(pat, r)        pat an Object with a @@replace method ──> Call(it, pat, «O, r»)
//! s.replaceAll(pat, r)     the same, after the IsRegExp "g" flag check
//! otherwise                ToString(pat): a code-unit search (StringIndexOf); r a function
//!                          ──> Call(r, undefined, «match, position, string»), else
//!                          GetSubstitution with no captures ($$, $&, $`, $' only)
//! s.match(re), s.search(re)  re an Object with a @@match / @@search method ──> Call it;
//!                          otherwise RegExpCreate(re), then Invoke(rx, @@match / @@search)
//!                          (M4-P3 REGEXP1; their ids are in the regexp block)
//! ```
//!
//! A RegExp object's `[Symbol.replace]` and `[Symbol.split]` (the regexp module) take the
//! RegExp arms; `[Symbol.replace]` shares [`get_substitution`] with captures and named
//! captures.
//!
//! The symbols are the isolate's well-known symbols (`Cx::well_known_symbol`: the values of
//! `%Symbol%`'s non-writable, non-configurable properties, read with no Get; RX-GLUE-FAST), and
//! GetMethod of a RegExp with only `lastIndex` own reads its method on `%RegExp.prototype%`
//! with no walk (`Cx::regexp_symbol_method`). The spec looks the method up only
//! when the pattern is an Object (ecma262 PR 3009, test262 `cstm-*-on-*-primitive.js`); V8 in
//! node 24 still reads it from a primitive's prototype. ep9 follows the spec.

use ep9_vm::{
    Args, Cx, JsObject, JsResult, JsStr, JsString, JsonText, Local, RegExpUse, WellKnownSymbol,
};

use super::{MAX_LENGTH, push_units, this_string, to_units, units};
use crate::regexp::fast::{self, Pieces};
pub(crate) use crate::regexp::is_reg_exp;
use crate::regexp::{flag, match_all_string, push_flat_slice, replace_string};

/// GetMethod ( V, P ) (§7.3.11) for an object `V` and the well-known symbol `w`
/// (`Symbol.<name>`): `None` for undefined or null.
fn get_method<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s, JsObject>,
    w: WellKnownSymbol,
    name: &str,
) -> JsResult<Option<Local<'s>>> {
    // 1. Let func be ? GetV(V, P). (A RegExp with only `lastIndex` own: the method of
    //    %RegExp.prototype%, read with no walk; `Cx::regexp_symbol_method`.)
    let func = match cx.regexp_symbol_method(v, w) {
        Some(f) => f,
        None => {
            let key = cx.well_known_symbol(w);
            cx.get(v, key)?
        }
    };
    // 2. If func is either undefined or null, return undefined.
    if func.is_undefined_or_null() {
        return Ok(None);
    }
    // 3. If IsCallable(func) is false, throw a TypeError exception.
    if !cx.is_callable(func) {
        let msg = format!("Symbol.{name} is not a function");
        return Err(cx.throw_type_error(&msg));
    }
    // 4. Return func.
    Ok(Some(func))
}

/// RequireObjectCoercible(this value): step 1 of replace, replaceAll and split, which look at
/// the pattern before ToString(O).
fn require_object_coercible<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str) -> JsResult<()> {
    if this.is_undefined_or_null() {
        let msg = format!("String.prototype.{name} called on null or undefined");
        return Err(cx.throw_type_error(&msg));
    }
    Ok(())
}

/// GetSubstitution ( matched, str, position, captures, namedCaptures, replacementTemplate )
/// (§22.1.3.19.1), appended to `result`. `matched` was found at `position` in `string`;
/// `captures[i]` is capture `i + 1` (`None` = undefined; string patterns have none);
/// `named_captures` is undefined (`None`) or an Object.
#[allow(clippy::too_many_arguments)]
pub(crate) fn get_substitution<'s>(
    cx: &mut Cx<'s>,
    matched: &[u16],
    string: &[u16],
    position: usize,
    captures: &[Option<Vec<u16>>],
    named_captures: Option<Local<'s, JsObject>>,
    template: &[u16],
    result: &mut Vec<u16>,
) -> JsResult<()> {
    const DOLLAR: u16 = b'$' as u16;
    let is_digit = |u: &u16| (u16::from(b'0')..=u16::from(b'9')).contains(u);
    // 1. Let stringLength be the length of str.
    let string_length = string.len();
    // 2. Assert: position ≤ stringLength.
    debug_assert!(position <= string_length);
    // 3. Let result be the empty String. (`result` already holds the text before the match.)
    // 4. Let templateRemainder be replacementTemplate.
    let mut rest = template;
    // 5. Repeat, while templateRemainder is not the empty String,
    while !rest.is_empty() {
        //  a. NOTE: The following steps isolate ref (a prefix of templateRemainder), determine
        //     refReplacement (its replacement), and then append that replacement to result.
        let named: Vec<u16>;
        let (ref_len, ref_replacement): (usize, &[u16]) = match rest {
            //  b. If templateRemainder starts with "$$", then
            //     i. Let ref be "$$". ii. Let refReplacement be "$".
            [DOLLAR, DOLLAR, ..] => (2, &rest[..1]),
            //  c. Else if templateRemainder starts with "$`", then
            //     i. Let ref be "$`". ii. Let refReplacement be the substring of str from 0 to
            //        position.
            [DOLLAR, 0x60, ..] => (2, &string[..position]),
            //  d. Else if templateRemainder starts with "$&", then
            //     i. Let ref be "$&". ii. Let refReplacement be matched.
            [DOLLAR, 0x26, ..] => (2, matched),
            //  e. Else if templateRemainder starts with "$'" (0x0024 (DOLLAR SIGN) followed by
            //     0x0027 (APOSTROPHE)), then
            //     i. Let ref be "$'". ii. Let matchLength be the length of matched.
            //     iii. Let tailPos be position + matchLength.
            //     iv. Let refReplacement be the substring of str from min(tailPos,
            //         stringLength).
            [DOLLAR, 0x27, ..] => {
                let tail_pos = (position + matched.len()).min(string_length);
                (2, &string[tail_pos..])
            }
            //  f. Else if templateRemainder starts with "$" followed by 1 or more decimal
            //     digits, then
            [DOLLAR, d, ..] if is_digit(d) => {
                //  i. If templateRemainder starts with "$" followed by 2 or more decimal
                //     digits, let digitCount be 2. Otherwise, let digitCount be 1.
                let two = rest.get(2).is_some_and(is_digit);
                //  ii. Let digits be the substring of templateRemainder from 1 to 1 +
                //      digitCount.
                //  iii. Let index be ℝ(StringToNumber(digits)).
                let digit = |u: u16| usize::from(u - u16::from(b'0'));
                let mut digit_count = if two { 2 } else { 1 };
                let mut index = if two {
                    digit(*d) * 10 + digit(rest[2])
                } else {
                    digit(*d)
                };
                //  iv. Assert: 0 ≤ index ≤ 99.
                //  v. Let captureLen be the number of elements in captures.
                let capture_len = captures.len();
                //  vi. If index > captureLen and digitCount = 2, then
                //      1. NOTE: When a two-digit replacement pattern specifies an index
                //         exceeding the count of capturing groups, it is reinterpreted as a
                //         one-digit replacement pattern followed by a literal digit.
                //      2. Set digitCount to 1.
                //      3. Set digits to the substring of digits from 0 to 1.
                //      4. Set index to ℝ(StringToNumber(digits)).
                if index > capture_len && digit_count == 2 {
                    digit_count = 1;
                    index = digit(*d);
                }
                //  vii. Let ref be the substring of templateRemainder from 0 to 1 +
                //       digitCount.
                let ref_len = 1 + digit_count;
                //  viii. If 1 ≤ index ≤ captureLen, then
                //        1. Let capture be captures[index - 1].
                //        2. If capture is undefined, then
                //           a. Let refReplacement be the empty String.
                //        3. Else,
                //           a. Let refReplacement be capture.
                //  ix. Else,
                //      1. Let refReplacement be ref.
                if (1..=capture_len).contains(&index) {
                    (ref_len, captures[index - 1].as_deref().unwrap_or(&[]))
                } else {
                    (ref_len, &rest[..ref_len])
                }
            }
            //  g. Else if templateRemainder starts with "$<", then
            [DOLLAR, 0x3C, ..] => {
                //  i. Let gtPos be StringIndexOf(templateRemainder, ">", 0).
                let gt_pos = rest.iter().position(|&u| u == u16::from(b'>'));
                match (gt_pos, named_captures) {
                    //  ii. If gtPos = not-found or namedCaptures is undefined, then
                    //      1. Let ref be "$<".
                    //      2. Let refReplacement be ref.
                    (None, _) | (_, None) => (2, &rest[..2]),
                    //  iii. Else,
                    (Some(gt_pos), Some(groups)) => {
                        //   1. Let ref be the substring of templateRemainder from 0 to
                        //      gtPos + 1.
                        //   2. Let groupName be the substring of templateRemainder from 2 to
                        //      gtPos.
                        //   3. Assert: namedCaptures is an Object.
                        //   4. Let capture be ? Get(namedCaptures, groupName).
                        let group_name = cx.new_string_utf16(&rest[2..gt_pos])?;
                        let capture = cx.get(groups, group_name)?;
                        //   5. If capture is undefined, then
                        //      a. Let refReplacement be the empty String.
                        //   6. Else,
                        //      a. Let refReplacement be ? ToString(capture).
                        named = if capture.is_undefined() {
                            Vec::new()
                        } else {
                            to_units(cx, capture)?
                        };
                        (gt_pos + 1, &named[..])
                    }
                }
            }
            //  h. Else,
            //     i. Let ref be the substring of templateRemainder from 0 to 1.
            //     ii. Let refReplacement be ref.
            _ => (1, &rest[..1]),
        };
        //  i. Let refLength be the length of ref.
        //  j. Set templateRemainder to the substring of templateRemainder from refLength.
        //  k. Set result to the string-concatenation of result and refReplacement.
        push_units(cx, result, ref_replacement)?;
        rest = &rest[ref_len..];
    }
    // 6. Return result.
    Ok(())
}

/// The replaceValue of replace and replaceAll with a String pattern.
enum Replacer<'s> {
    /// A function: ToString(Call(replaceValue, undefined, «searchString, 𝔽(position),
    /// string»)).
    Function(Local<'s>),
    /// ToString(replaceValue) with no "$": GetSubstitution gives it as it is.
    Text(Local<'s, JsString>),
    /// A template for GetSubstitution, and the code units of string.
    Template(Vec<u16>, Vec<u16>),
}

impl<'s> Replacer<'s> {
    /// The replacement for the match of `search` at `position` in `string`.
    #[inline(always)]
    fn text(
        &self,
        cx: &mut Cx<'s>,
        string: Local<'s, JsString>,
        search: Local<'s, JsString>,
        position: usize,
    ) -> JsResult<Local<'s, JsString>> {
        match self {
            Replacer::Function(f) => {
                let args = [
                    search.value(),
                    Local::int32(position as i32),
                    string.value(),
                ];
                let r = cx.call(*f, Local::undefined(), &args)?;
                match r.as_string() {
                    Some(r) => Ok(r),
                    None => cx.to_string(r),
                }
            }
            Replacer::Text(t) => Ok(*t),
            Replacer::Template(template, all) => {
                let end = position + cx.string_len(search);
                let mut out = Vec::new();
                let matched = &all[position..end];
                get_substitution(cx, matched, all, position, &[], None, template, &mut out)?;
                cx.new_string_utf16(&out)
            }
        }
    }
}

/// Steps 3-6 of replace and replaceAll: ToString(O), ToString(searchValue), then
/// replaceValue as a function or ToString(replaceValue).
fn prepare<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    search_value: Local<'s>,
    replace_value: Local<'s>,
    name: &str,
) -> JsResult<(Local<'s, JsString>, Local<'s, JsString>, Replacer<'s>)> {
    // 3. Let string be ? ToString(O).
    let string = this_string(cx, this, name)?;
    // 4. Let searchString be ? ToString(searchValue).
    let search = cx.to_string(search_value)?;
    // 5. Let functionalReplace be IsCallable(replaceValue).
    // 6. If functionalReplace is false, then
    //    a. Set replaceValue to ? ToString(replaceValue).
    if cx.is_callable(replace_value) {
        return Ok((string, search, Replacer::Function(replace_value)));
    }
    let text = cx.to_string(replace_value)?;
    let flat = cx.flatten(text)?;
    let dollar = match cx.json_units(flat) {
        JsStr::Latin1(b) => b.contains(&b'$'),
        JsStr::Utf16(u) => u.contains(&u16::from(b'$')),
    };
    let replacer = if dollar {
        Replacer::Template(units(cx, text)?, units(cx, string)?)
    } else {
        Replacer::Text(text)
    };
    Ok((string, search, replacer))
}

/// Returns whether the string `text` contains a `$` code unit (so `GetSubstitution` may expand it).
#[inline(always)]
fn has_dollar<'s>(cx: &mut Cx<'s>, text: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(text)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(b) => b.contains(&b'$'),
        JsStr::Utf16(u) => u.contains(&u16::from(b'$')),
    })
}

/// String.prototype.replace ( searchValue, replaceValue ) (§22.1.3.19).
pub(super) fn replace<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (search_value, replace_value) = (args.get(0), args.get(1));
    // (two Strings: no method to look up, and with a String or function nothing to convert)
    if let (Some(string), Some(search)) = (this.as_string(), search_value.as_string()) {
        if let Some(text) = replace_value.as_string() {
            let Some(position) = cx.string_index_of(string, search, 0)? else {
                return Ok(string.value());
            };
            let search_length = cx.string_len(search);
            let replacement = if has_dollar(cx, text)? {
                let template = units(cx, text)?;
                let all = units(cx, string)?;
                let mut out = Vec::new();
                get_substitution(
                    cx,
                    &all[position..position + search_length],
                    &all,
                    position,
                    &[],
                    None,
                    &template,
                    &mut out,
                )?;
                cx.new_string_utf16(&out)?
            } else {
                text
            };
            let span = (position as u32, (position + search_length) as u32);
            return Ok(cx.string_splice(string, &[span], &[replacement])?.value());
        }
        if cx.is_callable(replace_value) {
            return replace_first(cx, string, search, &Replacer::Function(replace_value));
        }
    }
    replace_steps(cx, this, search_value, replace_value)
}

/// [`replace`] of any Values.
#[inline(never)]
fn replace_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    search_value: Local<'s>,
    replace_value: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = fast::replace_direct(cx, search_value, this, replace_value) {
        return Ok(r);
    }
    // (@@replace of an unmodified RegExp with no property step: `regexp::fast`)
    let direct = fast::ask_for_string(cx, this, search_value, RegExpUse::Replace);
    if let Some((rx, s, f)) = direct {
        return replace_string(cx, rx, s, replace_value, Some(f));
    }
    // 1. Let O be ? RequireObjectCoercible(this value).
    require_object_coercible(cx, this, "replace")?;
    // 2. If searchValue is an Object, then
    if let Some(o) = search_value.as_object() {
        //    a. Let replacer be ? GetMethod(searchValue, @@replace).
        //    b. If replacer is not undefined, then
        //       i. Return ? Call(replacer, searchValue, « O, replaceValue »).
        if let Some(replacer) = get_method(cx, o, WellKnownSymbol::REPLACE, "replace")? {
            return cx.call(replacer, search_value, &[this, replace_value]);
        }
    }
    // 3-6. (prepare)
    let (string, search, replacer) = prepare(cx, this, search_value, replace_value, "replace")?;
    replace_first(cx, string, search, &replacer)
}

/// Steps 7-14 of replace.
#[inline(always)]
fn replace_first<'s>(
    cx: &mut Cx<'s>,
    string: Local<'s, JsString>,
    search: Local<'s, JsString>,
    replacer: &Replacer<'s>,
) -> JsResult<Local<'s>> {
    // 7. Let searchLength be the length of searchString.
    let search_length = cx.string_len(search);
    // 8. Let position be StringIndexOf(string, searchString, 0).
    // 9. If position is not-found, return string.
    let Some(position) = cx.string_index_of(string, search, 0)? else {
        return Ok(string.value());
    };
    // 10. Let preceding be the substring of string from 0 to position.
    // 11. Let following be the substring of string from position + searchLength.
    // 12. If functionalReplace is true, then
    //     a. Let replacement be ? ToString(? Call(replaceValue, undefined, « searchString,
    //        𝔽(position), string »)).
    // 13. Else,
    //     a. Assert: replaceValue is a String.
    //     b. Let captures be a new empty List.
    //     c. Let replacement be ! GetSubstitution(searchString, string, position, captures,
    //        undefined, replaceValue).
    let replacement = replacer.text(cx, string, search, position)?;
    // 14. Return the string-concatenation of preceding, replacement, and following.
    let span = (position as u32, (position + search_length) as u32);
    Ok(cx.string_splice(string, &[span], &[replacement])?.value())
}

/// The matches that replaceAll puts into its result in one step.
const CHUNK: usize = 64;

/// String.prototype.replaceAll ( searchValue, replaceValue ) (§22.1.3.20).
pub(super) fn replace_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (search_value, replace_value) = (args.get(0), args.get(1));
    let (string, search, replacer, mut next) = if let (Some(string), Some(search), Some(text)) = (
        this.as_string(),
        search_value.as_string(),
        replace_value.as_string(),
    ) {
        // Check for a first match before inspecting or flattening `text`, so a no-match call
        // never flattens a large rope replacement.
        let Some(first) = cx.string_index_of(string, search, 0)? else {
            return Ok(string.value());
        };
        let replacer = if has_dollar(cx, text)? {
            Replacer::Template(units(cx, text)?, units(cx, string)?)
        } else {
            Replacer::Text(text)
        };
        (string, search, replacer, Some(first))
    } else {
        // 1. Let O be ? RequireObjectCoercible(this value).
        require_object_coercible(cx, this, "replaceAll")?;
        // 2. If searchValue is an Object, then
        if let Some(o) = search_value.as_object() {
            //    a. Let isRegExp be ? IsRegExp(searchValue).
            //    b. If isRegExp is true, then
            if is_reg_exp(cx, search_value)? {
                // (an unmodified RegExp: steps i-iii read the flags with no property step, and
                // step 2.c gives the builtin @@replace; `regexp::fast` validates the full RegExp
                // shape, prototype, slot layout, flag getters, and @@replace safely before we ever
                // touch the fast replace path)
                let direct = fast::ask_for_string(cx, this, search_value, RegExpUse::Replace);
                if let Some((rx, s, f)) = direct {
                    if f.flags() & flag::GLOBAL == 0 {
                        return Err(cx.throw_type_error(REPLACE_ALL_NOT_GLOBAL));
                    }
                    // Only take the one-call VM path for short string replacements (<= 256 units,
                    // matching `ready::MAX_TEMPLATE`) so a large rope replacement is never
                    // flattened before the matcher proves there is at least one match.
                    if replace_value
                        .as_string()
                        .is_some_and(|w| cx.string_len(w) <= 256)
                        && let Some(r) =
                            fast::replace_direct(cx, search_value, s.value(), replace_value)
                    {
                        return Ok(r);
                    }
                    return replace_string(cx, rx, s, replace_value, Some(f));
                }
                //   i. Let flags be ? Get(searchValue, "flags").
                let flags = cx.get(o, "flags")?;
                //   ii. Perform ? RequireObjectCoercible(flags).
                if flags.is_undefined_or_null() {
                    return Err(cx.throw_type_error(
                        "String.prototype.replaceAll called with a RegExp whose flags are undefined",
                    ));
                }
                //   iii. If ? ToString(flags) does not contain "g", throw a TypeError exception.
                let flags = to_units(cx, flags)?;
                if !flags.contains(&u16::from(b'g')) {
                    return Err(cx.throw_type_error(REPLACE_ALL_NOT_GLOBAL));
                }
            }
            //    c. Let replacer be ? GetMethod(searchValue, @@replace).
            //    d. If replacer is not undefined, then
            //       i. Return ? Call(replacer, searchValue, « O, replaceValue »).
            if let Some(replacer) = get_method(cx, o, WellKnownSymbol::REPLACE, "replace")? {
                return cx.call(replacer, search_value, &[this, replace_value]);
            }
        }
        // 3-6. (prepare)
        let (string, search, replacer) =
            prepare(cx, this, search_value, replace_value, "replaceAll")?;
        let Some(first) = cx.string_index_of(string, search, 0)? else {
            return Ok(string.value());
        };
        (string, search, replacer, Some(first))
    };
    // 7. Let searchLength be the length of searchString.
    let search_length = cx.string_len(search);
    // 8. Let advanceBy be max(1, searchLength).
    let advance_by = search_length.max(1);
    // 9. Let matchPositions be a new empty List.
    // 10. Let position be StringIndexOf(string, searchString, 0).
    // 11. Repeat, while position is not not-found,
    //     a. Append position to matchPositions.
    //     b. Set position to StringIndexOf(string, searchString, position + advanceBy).
    // (the positions do not depend on the replacements, so each one is used as it is found)
    // 12. Let endOfLastMatch be 0.
    // 13. Let result be the empty String.
    // 14. For each element p of matchPositions, do
    //     a. Let preserved be the substring of string from endOfLastMatch to p.
    //     b. If functionalReplace is true, then
    //        i. Let replacement be ? ToString(? Call(replaceValue, undefined, « searchString,
    //           𝔽(p), string »)).
    //     c. Else,
    //        i. Assert: replaceValue is a String.
    //        ii. Let captures be a new empty List.
    //        iii. Let replacement be ! GetSubstitution(searchString, string, p, captures,
    //             undefined, replaceValue).
    //     d. Set result to the string-concatenation of result, preserved, and replacement.
    //     e. Set endOfLastMatch to p + searchLength.
    // 15. If endOfLastMatch < the length of string, then
    //     a. Set result to the string-concatenation of result and the substring of string from
    //        endOfLastMatch.
    // 16. Return result.
    // (the matches in chunks: a whole result of one chunk is made in one step)
    let mut spans = [(0, 0); CHUNK];
    let mut texts = [string; CHUNK]; // Locals on the native stack, which the collector scans
    let mut result: Option<(JsonText, usize)> = None;
    // The length of the result and the place in `string` after the last match found.
    let (mut length, mut end) = (0, 0);
    loop {
        let mut n = 0;
        while let Some(p) = next.filter(|_| n < CHUNK) {
            // (one JS call or one string per pass, and no back edge)
            cx.poll_interrupt()?;
            texts[n] = replacer.text(cx, string, search, p)?;
            // Step 14.d at this match: a result that is too long ends here, before the next
            // call, and the texts of a chunk are never longer together than one string.
            length += p - end + cx.string_len(texts[n]);
            if length > MAX_LENGTH {
                return Err(cx.throw_range_error("Invalid string length"));
            }
            end = p + search_length;
            spans[n] = (p as u32, end as u32);
            n += 1;
            next = cx.string_index_of(string, search, p + advance_by)?;
        }
        let (spans, texts) = (&spans[..n], &texts[..n]);
        if next.is_none() && result.is_none() {
            let spliced = match replacer {
                Replacer::Text(text) => cx.string_splice(string, spans, &[text])?,
                _ => cx.string_splice(string, spans, texts)?,
            };
            return Ok(spliced.value());
        }
        let flat = cx.flatten(string)?;
        let (out, end_of_last_match) = result.get_or_insert_with(|| (JsonText::new(), 0));
        for (&(from, to), &text) in spans.iter().zip(texts) {
            push_flat_slice(cx, out, flat, *end_of_last_match, from as usize)?;
            let text = cx.flatten(text)?;
            push_flat_slice(cx, out, text, 0, cx.string_len(text))?;
            *end_of_last_match = to as usize;
        }
        if next.is_none() {
            push_flat_slice(cx, out, flat, *end_of_last_match, cx.string_len(flat))?;
            break;
        }
    }
    let (result, _) = result.expect("more than one chunk");
    Ok(cx.json_text_finish(result)?.value())
}

/// The error of step 2.b.iii of replaceAll.
const REPLACE_ALL_NOT_GLOBAL: &str =
    "String.prototype.replaceAll called with a non-global RegExp argument";

/// String.prototype.split ( separator, limit ) (§22.1.3.23).
pub(super) fn split<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (separator, limit) = (args.get(0), args.get(1));
    // (two constant strings that were split before: no step can run JS)
    if limit.is_undefined()
        && let Some(a) = cx.split_kept(this, separator)
    {
        return Ok(a.value());
    }
    if limit.is_undefined()
        && let Some(r) = fast::exec_direct(cx, separator, this, RegExpUse::Split)
    {
        return Ok(r);
    }
    if let Some(r) = fast::split_direct(cx, separator, this, limit) {
        return Ok(r);
    }
    // (@@split of an unmodified RegExp with no property step: `regexp::fast`)
    if let Some((rx, s, f)) = fast::ask_for_string(cx, this, separator, RegExpUse::Split)
        && let Some(r) = fast::split(cx, rx, s, limit, f)?
    {
        return Ok(r);
    }
    // 1. Let O be ? RequireObjectCoercible(this value).
    require_object_coercible(cx, this, "split")?;
    // 2. If separator is an Object, then
    if let Some(o) = separator.as_object() {
        //    a. Let splitter be ? GetMethod(separator, @@split).
        //    b. If splitter is not undefined, then
        //       i. Return ? Call(splitter, separator, « O, limit »).
        if let Some(splitter) = get_method(cx, o, WellKnownSymbol::SPLIT, "split")? {
            return cx.call(splitter, separator, &[this, limit]);
        }
    }
    // 3. Let S be ? ToString(O).
    let s = this_string(cx, this, "split")?;
    // 4. If limit is undefined, let lim be 2^32 - 1; else let lim be ℝ(? ToUint32(limit)).
    let lim = if limit.is_undefined() {
        u32::MAX
    } else {
        cx.to_uint32(limit)?
    };
    // 5. Let R be ? ToString(separator).
    let r = cx.to_string(separator)?;
    // 6. If lim = 0, then
    //    a. Return CreateArrayFromList(« »).
    if lim == 0 {
        return Ok(cx.new_array().value());
    }
    let a = split_string(cx, s, separator, r, lim)?;
    if limit.is_undefined() && !separator.is_undefined() {
        cx.split_keep(s, r, a);
    }
    Ok(a)
}

/// The most pieces that `s.split("")` makes in one step: 512 KiB of words. A longer text takes the
/// chunks of [`Pieces`], with a poll in between.
const MAX_SINGLE_UNITS: usize = 1 << 16;

/// Steps 7-17 of split for the string `s`, the string `r` of the separator, and `lim` > 0.
fn split_string<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    separator: Local<'s>,
    r: Local<'s, JsString>,
    lim: u32,
) -> JsResult<Local<'s>> {
    let mut substrings = Pieces::new(s, lim);
    let size = cx.string_len(s);
    // 7. If separator is undefined, then
    //    a. Return CreateArrayFromList(« S »).
    if separator.is_undefined() {
        substrings.push(cx, Some((0, size)))?;
        return substrings.finish(cx);
    }
    // 8. Let separatorLength be the length of R.
    let separator_length = cx.string_len(r);
    // 9. If separatorLength = 0, then
    if separator_length == 0 {
        //    a. Let head be the substring of S from 0 to lim.
        //    b. Let codeUnits be a List consisting of the sequence of code units that are the
        //       elements of head.
        //    c. Return CreateArrayFromList(codeUnits).
        let n = size.min(lim as usize);
        // (a string is made only for a unit above U+00FF; one budget unit per 64 code units)
        if n <= MAX_SINGLE_UNITS
            && let Some(a) = cx.single_units(s, n)
        {
            for _ in 0..n >> 6 {
                cx.poll_interrupt()?;
            }
            return Ok(a.value());
        }
        for i in 0..size {
            if substrings.push(cx, Some((i, i + 1)))? {
                break;
            }
        }
        return substrings.finish(cx);
    }
    // 10. If S is the empty String, return CreateArrayFromList(« S »).
    // (the loop below gives it: R is not empty, so it is not in S)
    // 11. Let substrings be a new empty List.
    // 12. Let i be 0.
    let mut i = 0;
    // 13. Let j be StringIndexOf(S, R, 0).
    // 14. Repeat, while j is not not-found,
    while let Some(j) = cx.string_index_of(s, r, i)? {
        //  a. Let T be the substring of S from i to j.
        //  b. Append T to substrings.
        //  c. If the number of elements in substrings is lim, return
        //     CreateArrayFromList(substrings).
        if substrings.push(cx, Some((i, j)))? {
            return substrings.finish(cx);
        }
        //  d. Set i to j + separatorLength.
        i = j + separator_length;
        //  e. Set j to StringIndexOf(S, R, i).
    }
    // 15. Let T be the substring of S from i.
    // 16. Append T to substrings.
    substrings.push(cx, Some((i, size)))?;
    // 17. Return CreateArrayFromList(substrings).
    substrings.finish(cx)
}

/// String.prototype.match ( regexp ) (§22.1.3.13).
pub(crate) fn match_<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = fast::exec_direct(cx, args.get(0), this, RegExpUse::Match) {
        return Ok(r);
    }
    // (@@match of an unmodified RegExp with no property step: `regexp::fast`)
    if let Some((rx, s, f)) = fast::ask_for_string(cx, this, args.get(0), RegExpUse::Match) {
        return fast::match_(cx, rx, s, f);
    }
    let w = WellKnownSymbol::MATCH;
    matcher_call(cx, this, args.get(0), w, RegExpUse::Match, "match")
}

/// String.prototype.search ( regexp ) (§22.1.3.22).
pub(crate) fn search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(r) = fast::exec_direct(cx, args.get(0), this, RegExpUse::Search) {
        return Ok(r);
    }
    // (@@search of an unmodified RegExp with no property step: `regexp::fast`)
    if let Some((rx, s, _)) = fast::ask_for_string(cx, this, args.get(0), RegExpUse::Search) {
        return fast::search(cx, rx, s);
    }
    let w = WellKnownSymbol::SEARCH;
    matcher_call(cx, this, args.get(0), w, RegExpUse::Search, "search")
}

/// String.prototype.matchAll ( regexp ) (§22.1.3.14; M5-P2 REGEXP2).
pub(crate) fn match_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let regexp = args.get(0);
    if let Some(it) = fast::match_all_direct(cx, regexp, this) {
        return Ok(it);
    }
    // 1. Let O be ? RequireObjectCoercible(this value).
    require_object_coercible(cx, this, "matchAll")?;
    // 2. If regexp is an Object, then
    if let Some(o) = regexp.as_object() {
        //  a. Let isRegExp be ? IsRegExp(regexp).
        //  b. If isRegExp is true, then
        if is_reg_exp(cx, regexp)? {
            // (an unmodified RegExp: steps i-iii read the flags with no property step, and
            // step 2.c gives the builtin @@matchAll; `regexp::fast`)
            let direct = fast::ask_for_string(cx, this, regexp, RegExpUse::MatchAll);
            if let Some((rx, s, f)) = direct {
                if f.flags() & flag::GLOBAL == 0 {
                    return Err(cx.throw_type_error(MATCH_ALL_NOT_GLOBAL));
                }
                return match_all_string(cx, rx, s, Some(f));
            }
            //   i. Let flags be ? Get(regexp, "flags").
            let flags = cx.get(o, "flags")?;
            //   ii. Perform ? RequireObjectCoercible(flags).
            if flags.is_undefined_or_null() {
                return Err(cx.throw_type_error(
                    "String.prototype.matchAll called with a RegExp whose flags are undefined",
                ));
            }
            //   iii. If ? ToString(flags) does not contain "g", throw a TypeError exception.
            let flags = to_units(cx, flags)?;
            if !flags.contains(&u16::from(b'g')) {
                return Err(cx.throw_type_error(MATCH_ALL_NOT_GLOBAL));
            }
        }
        //  c. Let matcher be ? GetMethod(regexp, %Symbol.matchAll%).
        //  d. If matcher is not undefined, then
        //     i. Return ? Call(matcher, regexp, « O »).
        if let Some(m) = get_method(cx, o, WellKnownSymbol::MATCH_ALL, "matchAll")? {
            return cx.call(m, regexp, &[this]);
        }
    }
    // 3. Let S be ? ToString(O).
    let s = this_string(cx, this, "matchAll")?;
    // 4. Let rx be ? RegExpCreate(regexp, "g").
    let rx = crate::regexp::regexp_create(cx, regexp, "g")?;
    // 5. Return ? Invoke(rx, %Symbol.matchAll%, « S »).
    let key = cx.well_known_symbol(WellKnownSymbol::MATCH_ALL);
    let f = cx.get(rx, key)?;
    cx.call(f, rx, &[s.value()])
}

/// The error of step 2.b.iii of matchAll.
const MATCH_ALL_NOT_GLOBAL: &str =
    "String.prototype.matchAll called with a non-global RegExp argument";

/// The steps of String.prototype.match and search (§22.1.3.13, §22.1.3.22; they differ only
/// in the symbol `w`, `Symbol.<name>`, whose builtin method has the use `u`).
fn matcher_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    regexp: Local<'s>,
    w: WellKnownSymbol,
    u: RegExpUse,
    name: &str,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? RequireObjectCoercible(this value).
    require_object_coercible(cx, this, name)?;
    // 2. If regexp is an Object, then
    if let Some(o) = regexp.as_object() {
        //    a. Let matcher (searcher) be ? GetMethod(regexp, @@match (@@search)).
        //    b. If it is not undefined, then
        //       i. Return ? Call(matcher, regexp, « O »).
        if let Some(m) = get_method(cx, o, w, name)? {
            return cx.call(m, regexp, &[this]);
        }
    }
    // 3. Let S be ? ToString(O).
    let s = this_string(cx, this, name)?;
    // 4. Let rx be ? RegExpCreate(regexp, undefined).
    let rx = crate::regexp::regexp_create(cx, regexp, "")?;
    // 5. Return ? Invoke(rx, @@match (@@search), « S »).
    // (The new RegExp is an untouched one: in one step, while the method is the builtin.)
    if let Some(r) = fast::exec_direct(cx, rx.value(), s.value(), u) {
        return Ok(r);
    }
    let key = cx.well_known_symbol(w);
    let f = cx.get(rx, key)?;
    cx.call(f, rx, &[s.value()])
}

#[cfg(test)]
mod tests {
    use ep9_heap::HeapConfig;
    use ep9_vm::{Isolate, IsolateConfig, Local, ObjectClass};

    /// Regression test: a RegExp-class object created through the embedder API with a null
    /// prototype and zero internal slots must not panic inside `String.prototype.replaceAll`;
    /// it must fall through to the property-based `flags` lookup and throw a JS `TypeError`
    /// with human fast paths both enabled and disabled.
    #[test]
    fn replace_all_zero_slot_regexp_class_throws_type_error() {
        for fast in [true, false] {
            let mut iso = Isolate::new(IsolateConfig {
                builtins: Some(&crate::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            let err = iso
                .with_cx(|cx| {
                    cx.set_human_fast_paths(fast);
                    let fake_re = cx.new_object_with_slots(Local::null(), ObjectClass::RegExp, 0);
                    let s = cx.new_string("ab_cd_ab")?;
                    let rep = cx.new_string("XYZ")?;
                    let string_ctor = cx.get(cx.global(), "String")?;
                    let proto = cx.get(string_ctor.as_object().expect("String"), "prototype")?;
                    let replace_all =
                        cx.get(proto.as_object().expect("String.prototype"), "replaceAll")?;
                    cx.call(replace_all, s.value(), &[fake_re.value(), rep.value()])?;
                    Ok(())
                })
                .expect_err("zero-slot RegExp-class object must throw TypeError");
            assert_eq!(
                err.constructor.as_deref(),
                Some("TypeError"),
                "fast={fast} err={err:?}"
            );
            assert!(
                err.message.contains("flags are undefined"),
                "fast={fast} err={err:?}"
            );
        }
    }

    /// Regression test: a global RegExp `replaceAll` with zero matches must not flatten a large
    /// rope replacement whose logical length exceeds the heap limit; it must return the original
    /// subject unchanged with fast paths both enabled and disabled.
    #[test]
    fn replace_all_no_match_does_not_flatten_large_rope_replacement() {
        for fast in [true, false] {
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    max_heap_bytes: 16 * 1024 * 1024,
                    ..HeapConfig::default()
                },
                builtins: Some(&crate::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            let out = iso
                .with_cx(|cx| {
                    cx.set_human_fast_paths(fast);
                    // 16 * 2^21 = 32 MiB rope (exceeds the 16 MiB heap limit if flattened).
                    let mut huge = cx.new_string("0123456789abcdef")?;
                    for _ in 0..21 {
                        huge = cx.string_concat(huge, huge)?;
                    }
                    let pat = cx.new_string("zzz_no_match")?;
                    let rx = crate::regexp::regexp_create(cx, pat.value(), "g")?;
                    let s = cx.new_string("hello world")?;
                    let string_ctor = cx.get(cx.global(), "String")?;
                    let proto = cx.get(string_ctor.as_object().expect("String"), "prototype")?;
                    let replace_all =
                        cx.get(proto.as_object().expect("String.prototype"), "replaceAll")?;
                    let r = cx.call(replace_all, s.value(), &[rx.value(), huge.value()])?;
                    cx.to_rust_string(r)
                })
                .expect("zero-match replaceAll must not OOM");
            assert_eq!(out, "hello world", "fast={fast}");
        }
    }

    /// Regression test: 3-String `replace` and `replaceAll` with zero matches must not flatten a
    /// large rope replacement whose logical length exceeds the heap limit; both must return the
    /// original subject unchanged with fast paths enabled and disabled.
    #[test]
    fn replace_and_replace_all_string_no_match_do_not_flatten_large_rope_replacement() {
        for fast in [true, false] {
            for method in ["replace", "replaceAll"] {
                let mut iso = Isolate::new(IsolateConfig {
                    heap: HeapConfig {
                        max_heap_bytes: 16 * 1024 * 1024,
                        ..HeapConfig::default()
                    },
                    builtins: Some(&crate::TABLE),
                    ..IsolateConfig::default()
                })
                .expect("an isolate");
                let out = iso
                    .with_cx(|cx| {
                        cx.set_human_fast_paths(fast);
                        // 16 * 2^21 = 32 MiB rope (exceeds the 16 MiB heap limit if flattened).
                        let mut huge = cx.new_string("0123456789abcdef")?;
                        for _ in 0..21 {
                            huge = cx.string_concat(huge, huge)?;
                        }
                        let pat = cx.new_string("zzz_no_match")?;
                        let s = cx.new_string("hello world")?;
                        let string_ctor = cx.get(cx.global(), "String")?;
                        let proto =
                            cx.get(string_ctor.as_object().expect("String"), "prototype")?;
                        let f = cx.get(proto.as_object().expect("String.prototype"), method)?;
                        let r = cx.call(f, s.value(), &[pat.value(), huge.value()])?;
                        cx.to_rust_string(r)
                    })
                    .unwrap_or_else(|e| panic!("zero-match {method} fast={fast} failed: {e:?}"));
                assert_eq!(out, "hello world", "method={method} fast={fast}");
            }
        }
    }
}
