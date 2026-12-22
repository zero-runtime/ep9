//! `RegExp.prototype[@@match]`, `[@@replace]`, `[@@search]` and `[@@split]` (§22.2.6.8,
//! §22.2.6.11, §22.2.6.12, §22.2.6.14).
//!
//! ```text
//! [@@match](S)       flags = ToString(Get(rx, "flags")); no "g": RegExpExec once;
//!                    "g": lastIndex = 0, RegExpExec until null, each "0" into an array
//! [@@replace](S, r)  the results of RegExpExec (one, or all with "g"), then for each: the
//!                    captures, "index", "groups", then r(...) or GetSubstitution
//! [@@search](S)      lastIndex = 0 around one RegExpExec, restored; the "index"
//! [@@split](S, lim)  C = SpeciesConstructor(rx, %RegExp%); splitter = new C(rx, flags + "y");
//!                    a sticky RegExpExec at each position (fast path: one non-sticky search
//!                    per piece while C is %RegExp% and exec is the builtin, module doc)
//! ```
//!
//! Each loop that runs JS or allocates once per pass polls the interrupt word
//! (`Cx::poll_interrupt`). A list of results lives in a `ScratchList` (an object result) or
//! as a `MatchRecord` (a record: Rust memory), never as a `Local` in a Rust `Vec` (H20 R2).

use ep9_vm::{
    Args, Cx, FlatStr, IntrinsicId, JsObject, JsResult, JsStr, JsString, JsonText, LastMatch,
    Local, MatchRecord, ObjectClass, RegExpFast, RegExpUse, ScratchList, WellKnownSymbol,
};

use super::def;
use super::exec::{
    self, Exec, advance_string_index, is_builtin_exec, is_regexp_object, number, set_last_index,
    slot, substring,
};
use super::fast::{self, Captures, Pieces};
use crate::array::length_of_array_like;
use crate::string::pattern::get_substitution;
use crate::string::units;

/// The this value as an Object, else a TypeError naming the method.
fn this_object<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str) -> JsResult<Local<'s, JsObject>> {
    match this.as_object() {
        Some(o) => Ok(o),
        None => {
            let shown = cx.display(this);
            let msg = format!("RegExp.prototype[Symbol.{name}] called on non-object {shown}");
            Err(cx.throw_type_error(&msg))
        }
    }
}

/// The builtin getters of the `flags` fast path, in the order of
/// `Cx::regexp_has_initial_flags`: `flags`, then the 8 flag accessors in the order of the
/// `flags` getter (§22.2.6.4 steps 4-11).
pub(super) const FLAG_GETTERS: [ep9_vm::BuiltinId; 9] = [
    super::MODULE.id(def::FLAGS),
    super::MODULE.id(def::HAS_INDICES),
    super::MODULE.id(def::GLOBAL),
    super::MODULE.id(def::IGNORE_CASE),
    super::MODULE.id(def::MULTILINE),
    super::MODULE.id(def::DOT_ALL),
    super::MODULE.id(def::UNICODE),
    super::MODULE.id(def::UNICODE_SETS),
    super::MODULE.id(def::STICKY),
];

/// ? ToString(? Get(rx, "flags")) as code units. Fast path (M5-P3 RX0b): for a RegExp with
/// its initial shape and an unmodified `%RegExp.prototype%`
/// (`Cx::regexp_has_initial_flags`), the Gets run only builtin getters, so the text comes
/// from the `[[RegExpRecord]]` bits, in the `flags` getter's order. RX-GLUE-FAST: that text
/// (at most 8 code units) is kept in a buffer in the [`FlagText`] value, with no heap
/// allocation per call (@@match, @@replace, @@split and @@matchAll each read the flags);
/// the text of a `flags` Get is kept in a `Vec`. Either way the caller reads the code units
/// (`FlagText` derefs to `[u16]`), and the text is the same: only where it is kept differs
/// (an empty text of a Get reads as the empty buffer, the same empty slice).
pub(super) fn flags_of<'s>(cx: &mut Cx<'s>, rx: Local<'s, JsObject>) -> JsResult<FlagText> {
    if cx.regexp_has_initial_flags(rx, &FLAG_GETTERS) {
        let bits = exec::flag_bits(cx, rx)?;
        return Ok(FlagText::of_bits(bits));
    }
    let flags = cx.get(rx, "flags")?;
    let flags = cx.to_string(flags)?;
    Ok(FlagText::of_units(units(cx, flags)?))
}

/// Whether the flags text contains the letter `c`.
pub(super) fn has(flags: &[u16], c: u8) -> bool {
    flags.contains(&u16::from(c))
}

/// ? ToLength(? Get(rx, "lastIndex")).
pub(super) fn last_index<'s>(cx: &mut Cx<'s>, rx: Local<'s, JsObject>) -> JsResult<u64> {
    let v = exec::get_last_index(cx, rx)?;
    cx.to_length(v)
}

/// The step after an empty match of a global loop (@@match 6.e.iii, @@replace 12.c.iii):
/// lastIndex = AdvanceStringIndex(S, ToLength(Get(rx, "lastIndex")), fullUnicode).
fn step_past_empty<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    full_unicode: bool,
) -> JsResult<()> {
    let this_index = last_index(cx, rx)?;
    let next_index = advance_string_index(cx, s, this_index, full_unicode)?;
    set_last_index(cx, rx, next_index)
}

/// RegExp.prototype [ %Symbol.match% ] ( string ) (§22.2.6.8).
pub(super) fn match_<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let rx be the this value.
    // 2. If rx is not an Object, throw a TypeError exception.
    let rx = this_object(cx, this, "match")?;
    // 3. Let S be ? ToString(string).
    let s = cx.to_string(args.get(0))?;
    // (steps 4-6 with no property step: `fast`)
    if let Some(f) = fast::ask(cx, rx, RegExpUse::Match) {
        return fast::match_(cx, rx, s, f);
    }
    // 4. Let flags be ? ToString(? Get(rx, "flags")).
    let flags = flags_of(cx, rx)?;
    // 5. If flags does not contain "g", then
    if !has(&flags, b'g') {
        //    a. Return ? RegExpExec(rx, S).
        let r = exec::regexp_exec(cx, rx, s)?;
        return r.to_value(cx, rx, s);
    }
    // 6. Else,
    //    a. If flags contains "u" or flags contains "v", let fullUnicode be true. Otherwise,
    //       let fullUnicode be false.
    let full_unicode = has(&flags, b'u') || has(&flags, b'v');
    //    b. Perform ? Set(rx, "lastIndex", +0𝔽, true).
    set_last_index(cx, rx, 0)?;
    //    c. Let A be ! ArrayCreate(0).
    let a = cx.new_array();
    //    d. Let n be 0.
    let mut n = 0u64;
    //    e. Repeat,
    loop {
        // (one JS call or one string per pass, and no back edge)
        cx.poll_interrupt()?;
        //   i. Let result be ? RegExpExec(rx, S).
        let result = exec::regexp_exec(cx, rx, s)?;
        //   ii. If result is null, then
        //       1. If n = 0, return null.
        //       2. Return A.
        if matches!(result, Exec::Null) {
            return Ok(if n == 0 { Local::null() } else { a.value() });
        }
        //   iii. Else,
        //       1. Let matchStr be ? ToString(? Get(result, "0")).
        let match_str = result.matched(cx, s)?;
        //       2. Perform ! CreateDataPropertyOrThrow(A, ! ToString(𝔽(n)), matchStr).
        cx.create_data_property_index_or_throw(a, n, match_str)?;
        //       3. If matchStr is the empty String, then
        //          a. Let thisIndex be ℝ(? ToLength(? Get(rx, "lastIndex"))).
        //          b. Let nextIndex be AdvanceStringIndex(S, thisIndex, fullUnicode).
        //          c. Perform ? Set(rx, "lastIndex", 𝔽(nextIndex), true).
        if cx.string_len(match_str) == 0 {
            step_past_empty(cx, rx, s, full_unicode)?;
        }
        //       4. Set n to n + 1.
        n += 1;
    }
}

/// One result of the @@replace loop kept for step 15: the values of a match of the builtin
/// exec, made at once as JS values in the scratch list (so they live in the heap and count
/// against its budget, F5), or an object result of another `exec`.
enum Found {
    /// A record: its position and match length; at `at` in the scratch list the matched
    /// string, then its `n` captures (strings or undefined), then the groups object
    /// (undefined if the pattern names no group).
    Record {
        position: usize,
        match_length: usize,
        at: usize,
        n: usize,
    },
    /// The index of the result object in the scratch list.
    Object(usize),
}

/// The longest string (code units): `crate::string`'s `MAX_LENGTH` (2^29 - 24).
const MAX_STRING_UNITS: usize = (1 << 29) - 24;

/// RegExp.prototype [ %Symbol.replace% ] ( string, replaceValue ) (§22.2.6.11).
///
/// Step 15 for a template (no replace function) and a match of the builtin exec runs no JS
/// and reads nothing that JS can change, so each such match streams directly into a
/// Latin-1-first `JsonText` buffer with a pre-parsed `$` template (RX-REPLACE-TEMPLATE;
/// M5-P2 F5: no per-match memory outside the heap). The first result that is not such a
/// record (an object of another `exec`), or any replacement that could pass the string
/// length limit, takes the spec's list so side effects and RangeErrors keep step-15 timing.
pub(super) fn replace<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let rx be the this value.
    // 2. If rx is not an Object, throw a TypeError exception.
    let rx = this_object(cx, this, "replace")?;
    // 3. Let S be ? ToString(string).
    let s = cx.to_string(args.get(0))?;
    replace_string(cx, rx, s, args.get(1), None)
}

/// Steps 4-17 of @@replace. `known`: what [`fast::ask`] said just before (the String methods
/// ask it in place of GetMethod); no user code ran since.
pub(crate) fn replace_string<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    mut replace_value: Local<'s>,
    mut known: Option<RegExpFast>,
) -> JsResult<Local<'s>> {
    // 4. Let lengthS be the length of S.
    let length_s = cx.string_len(s);
    // 5. Let functionalReplace be IsCallable(replaceValue).
    let functional_replace = cx.is_callable(replace_value);
    // 6. If functionalReplace is false, then
    //    a. Set replaceValue to ? ToString(replaceValue).
    let template_str = if !functional_replace {
        if replace_value.as_string().is_none() {
            // (ToString can run user code)
            known = None;
        }
        let t = cx.to_string(replace_value)?;
        replace_value = t.value();
        Some(t)
    } else {
        None
    };
    // (steps 7-17 with no property step: `fast`)
    if let Some(f) = known.or_else(|| fast::ask(cx, rx, RegExpUse::Replace))
        && let Some(r) = fast::replace(cx, rx, s, replace_value, f)?
    {
        return Ok(r);
    }
    // 7. Let flags be ? ToString(? Get(rx, "flags")).
    let flags = flags_of(cx, rx)?;
    // 8. If flags contains "g", let global be true. Otherwise, let global be false.
    let global = has(&flags, b'g');
    // 9. If global is true, then
    //    a. If flags contains "u" or flags contains "v", let fullUnicode be true. Otherwise,
    //       let fullUnicode be false.
    //    b. Perform ? Set(rx, "lastIndex", +0𝔽, true).
    let full_unicode = has(&flags, b'u') || has(&flags, b'v');
    if global {
        set_last_index(cx, rx, 0)?;
    }
    let mut flat_s: Option<Local<'s, FlatStr>> = None;
    let mut subject_units: Option<Vec<u16>> = None;
    let mut template = ReplaceTemplate::new(template_str, length_s, global);
    // 13. Let accumulatedResult be the empty String.
    let mut accumulated = JsonText::new();
    // 14. Let nextSourcePosition be 0.
    let mut next_source_position = 0usize;
    let mut matched_any = false;
    // 10. Let results be a new empty List.
    let objects = cx.scratch_list();
    let mut results: Vec<Found> = Vec::new();
    // 11. Let done be false.
    // 12. Repeat, while done is false,
    loop {
        // (one JS call or one match per pass, and no back edge)
        cx.poll_interrupt()?;
        //  a. Let result be ? RegExpExec(rx, S).
        //  b. If result is null, set done to true.
        //  c. Else,
        //     i. Append result to results.
        let result = match exec::regexp_exec(cx, rx, s)? {
            Exec::Null => break,
            r => r,
        };
        matched_any = true;
        //     ii. If global is false, set done to true.
        //     iii. Else,
        //         1. Let matchStr be ? ToString(? Get(result, "0")).
        //         2. If matchStr is the empty String, then
        //            a. Let thisIndex be ℝ(? ToLength(? Get(rx, "lastIndex"))).
        //            b. Let nextIndex be AdvanceStringIndex(S, thisIndex, fullUnicode).
        //            c. Perform ? Set(rx, "lastIndex", 𝔽(nextIndex), true).
        let empty = if global {
            match &result {
                Exec::Record(m) => Some(m.start() == m.end()),
                _ => {
                    let match_str = result.matched(cx, s)?;
                    Some(cx.string_len(match_str) == 0)
                }
            }
        } else {
            None
        };
        match result {
            Exec::Record(m) if !functional_replace && results.is_empty() => {
                let bound = template.ensure_bound(cx)?;
                let gap = m.start().saturating_sub(next_source_position);
                if accumulated.len().saturating_add(gap).saturating_add(bound) <= MAX_STRING_UNITS {
                    let fs = ensure_flat(cx, s, &mut flat_s)?;
                    apply_record_template(
                        cx,
                        rx,
                        fs,
                        length_s,
                        &m,
                        &mut template,
                        &mut accumulated,
                        &mut next_source_position,
                    )?;
                } else {
                    push_found_record(cx, s, &m, &objects, &mut results)?;
                }
            }
            Exec::Record(m) => {
                push_found_record(cx, s, &m, &objects, &mut results)?;
            }
            Exec::Object(o) => results.push(Found::Object(objects.push(o))),
            Exec::Null => unreachable!(),
        }
        match empty {
            None => break,
            Some(true) => step_past_empty(cx, rx, s, full_unicode)?,
            Some(false) => {}
        }
    }
    // 15. For each element result of results, do
    for found in &results {
        // (one JS call or one string per pass)
        cx.poll_interrupt()?;
        match *found {
            Found::Record {
                position,
                match_length,
                at,
                n,
            } => {
                let matched = objects.get(at).as_string().expect("the matched substring");
                let named_captures = objects.get(at + 1 + n);
                if functional_replace {
                    let repl = call_replacer(
                        cx,
                        matched,
                        s,
                        position,
                        (&objects, at + 1, n),
                        named_captures,
                        replace_value,
                    )?;
                    accumulate_str(
                        cx,
                        &mut accumulated,
                        &mut next_source_position,
                        s,
                        &mut flat_s,
                        position,
                        match_length,
                        repl,
                    )?;
                } else {
                    let all = ensure_units(cx, s, &mut subject_units);
                    let tpl = template.units(cx)?;
                    let repl = substitute_from_values(
                        cx,
                        matched,
                        all,
                        position,
                        (&objects, at + 1, n),
                        named_captures,
                        tpl,
                    )?;
                    accumulate_u16(
                        cx,
                        &mut accumulated,
                        &mut next_source_position,
                        s,
                        &mut flat_s,
                        position,
                        match_length,
                        &repl,
                    )?;
                }
            }
            Found::Object(i) => {
                replace_object_result(
                    cx,
                    objects.get(i),
                    s,
                    length_s,
                    &mut flat_s,
                    &mut subject_units,
                    functional_replace,
                    replace_value,
                    &mut template,
                    &mut accumulated,
                    &mut next_source_position,
                )?;
            }
        }
    }
    // 16. If nextSourcePosition ≥ lengthS, return accumulatedResult.
    // 17. Return the string-concatenation of accumulatedResult and the substring of S from
    //     nextSourcePosition.
    if !matched_any {
        return Ok(s.value());
    }
    if next_source_position < length_s {
        let fs = ensure_flat(cx, s, &mut flat_s)?;
        push_flat_slice(cx, &mut accumulated, fs, next_source_position, length_s)?;
    }
    drop(objects);
    Ok(cx.json_text_finish(accumulated)?.value())
}

/// Steps 15.a-p of @@replace for a result object `result` (the spec's Gets, in order).
#[allow(clippy::too_many_arguments)]
fn replace_object_result<'s>(
    cx: &mut Cx<'s>,
    result: Local<'s>,
    s: Local<'s, JsString>,
    length_s: usize,
    flat_s: &mut Option<Local<'s, FlatStr>>,
    subject_units: &mut Option<Vec<u16>>,
    functional_replace: bool,
    replace_value: Local<'s>,
    template: &mut ReplaceTemplate<'s>,
    accumulated: &mut JsonText,
    next_source_position: &mut usize,
) -> JsResult<()> {
    let result = result.as_object().expect("an object result");
    //  a. Let resultLength be ? LengthOfArrayLike(result).
    let result_length = length_of_array_like(cx, result)?;
    //  b. Let nCaptures be max(resultLength - 1, 0).
    let n_captures = result_length.saturating_sub(1);
    //  c. Let matched be ? ToString(? Get(result, "0")).
    let matched = cx.get_index(result, 0)?;
    let matched = cx.to_string(matched)?;
    //  d. Let matchLength be the length of matched.
    let match_length = cx.string_len(matched);
    //  e. Let position be ? ToIntegerOrInfinity(? Get(result, "index")).
    let position = cx.get(result, "index")?;
    let position = cx.to_integer_or_infinity(position)?;
    //  f. Set position to the result of clamping position between 0 and lengthS.
    let position = position.clamp(0.0, length_s as f64) as usize;
    //  g. Let captures be a new empty List.
    let captures = cx.scratch_list();
    //  h. Let n be 1.
    //  i. Repeat, while n ≤ nCaptures,
    let mut n = 1;
    while n <= n_captures {
        // (one Get per pass, and no back edge)
        cx.poll_interrupt()?;
        //   i. Let capN be ? Get(result, ! ToString(𝔽(n))).
        let mut cap_n = cx.get_index(result, n)?;
        //   ii. If capN is not undefined, then
        //       1. Set capN to ? ToString(capN).
        if !cap_n.is_undefined() {
            cap_n = cx.to_string(cap_n)?.value();
        }
        //   iii. Append capN to captures.
        captures.push(cap_n);
        //   iv. NOTE: When n = 1, the preceding step puts the first element into captures (at
        //       index 0). More generally, the nth capture (the first capture having index 1)
        //       is put at index n - 1.
        //   v. Set n to n + 1.
        n += 1;
    }
    //  j. Let namedCaptures be ? Get(result, "groups").
    let named_captures = cx.get(result, "groups")?;
    let count = captures.len();
    if functional_replace {
        let repl = call_replacer(
            cx,
            matched,
            s,
            position,
            (&captures, 0, count),
            named_captures,
            replace_value,
        )?;
        drop(captures);
        accumulate_str(
            cx,
            accumulated,
            next_source_position,
            s,
            flat_s,
            position,
            match_length,
            repl,
        )
    } else {
        let all = ensure_units(cx, s, subject_units);
        let tpl = template.units(cx)?;
        let repl = substitute_from_values(
            cx,
            matched,
            all,
            position,
            (&captures, 0, count),
            named_captures,
            tpl,
        )?;
        drop(captures);
        accumulate_u16(
            cx,
            accumulated,
            next_source_position,
            s,
            flat_s,
            position,
            match_length,
            &repl,
        )
    }
}

/// Step 15.k of @@replace: calls `replace_value` with `(matched, captures..., position, S[,
/// namedCaptures])` and returns `? ToString(replValue)`.
#[allow(clippy::too_many_arguments)]
fn call_replacer<'s>(
    cx: &mut Cx<'s>,
    matched: Local<'s, JsString>,
    s: Local<'s, JsString>,
    position: usize,
    (list, first, count): (&ScratchList<'s>, usize, usize),
    named_captures: Local<'s>,
    replace_value: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    //   i. Let replacerArgs be the list-concatenation of « matched », captures, and
    //      « 𝔽(position), S ».
    //   ii. If namedCaptures is not undefined, then
    //       1. Append namedCaptures to replacerArgs.
    let mut replacer_args = cx.args_builder();
    replacer_args.push(cx, matched)?;
    for i in 0..count {
        replacer_args.push(cx, list.get(first + i))?;
    }
    replacer_args.push(cx, number(position as u64))?;
    replacer_args.push(cx, s)?;
    if !named_captures.is_undefined() {
        replacer_args.push(cx, named_captures)?;
    }
    //   iii. Let replValue be ? Call(replaceValue, undefined, replacerArgs).
    let repl_value = cx.call_built(replace_value, Local::undefined(), replacer_args)?;
    //   iv. Let replacement be ? ToString(replValue).
    cx.to_string(repl_value)
}

/// Step 15.l of @@replace for the fallback list path: `ToObject(namedCaptures)` if defined,
/// then `GetSubstitution` into a UTF-16 buffer.
#[allow(clippy::too_many_arguments)]
fn substitute_from_values<'s>(
    cx: &mut Cx<'s>,
    matched: Local<'s, JsString>,
    string: &[u16],
    position: usize,
    (list, first, count): (&ScratchList<'s>, usize, usize),
    named_captures: Local<'s>,
    template: &[u16],
) -> JsResult<Vec<u16>> {
    //  l. Else,
    //     i. If namedCaptures is not undefined, then
    //        1. Set namedCaptures to ? ToObject(namedCaptures).
    let named_captures = if named_captures.is_undefined() {
        None
    } else {
        Some(cx.to_object(named_captures)?)
    };
    //     ii. Let replacement be ? GetSubstitution(matched, S, position, captures,
    //         namedCaptures, replaceValue).
    let matched = units(cx, matched)?;
    let mut caps = Vec::with_capacity(count);
    for i in 0..count {
        let c = list.get(first + i);
        caps.push(match c.as_string() {
            Some(c) => Some(units(cx, c)?),
            None => None,
        });
    }
    let mut replacement = Vec::new();
    get_substitution(
        cx,
        &matched,
        string,
        position,
        &caps,
        named_captures,
        template,
        &mut replacement,
    )?;
    Ok(replacement)
}

/// Materializes a builtin-exec match record into the spec's `results` scratch list using
/// direct VM substrings (`RX-SLICE`, no whole-subject UTF-16 copy).
fn push_found_record<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    m: &MatchRecord,
    objects: &ScratchList<'s>,
    results: &mut Vec<Found>,
) -> JsResult<()> {
    let at = objects.len();
    let (position, end) = (m.start(), m.end());
    objects.push(substring(cx, s, position, end)?);
    for i in 1..=m.group_count() {
        let cap = match m.get(i) {
            Some((from, to)) => substring(cx, s, from, to)?.value(),
            None => Local::undefined(),
        };
        objects.push(cap);
    }
    let groups = exec::groups_object(cx, s, m)?;
    objects.push(groups);
    results.push(Found::Record {
        position,
        match_length: end - position,
        at,
        n: m.group_count(),
    });
    Ok(())
}

/// Step 15.p of @@replace with a JS string replacement appended into `accumulated`.
#[allow(clippy::too_many_arguments)]
fn accumulate_str<'s>(
    cx: &mut Cx<'s>,
    accumulated: &mut JsonText,
    next_source_position: &mut usize,
    s: Local<'s, JsString>,
    flat_s: &mut Option<Local<'s, FlatStr>>,
    position: usize,
    match_length: usize,
    replacement: Local<'s, JsString>,
) -> JsResult<()> {
    if position >= *next_source_position {
        let fs = ensure_flat(cx, s, flat_s)?;
        push_flat_slice(cx, accumulated, fs, *next_source_position, position)?;
        let fr = cx.flatten(replacement)?;
        let rlen = cx.string_len(replacement);
        push_flat_slice(cx, accumulated, fr, 0, rlen)?;
        *next_source_position = position + match_length;
    }
    Ok(())
}

/// Step 15.p of @@replace with a UTF-16 slice replacement appended into `accumulated`.
/// NOTE: position should not normally move backwards. If it does, it is an indication of an
/// ill-behaving RegExp subclass or side-effecting access, and the corresponding substitution
/// is ignored.
#[allow(clippy::too_many_arguments)]
fn accumulate_u16<'s>(
    cx: &mut Cx<'s>,
    accumulated: &mut JsonText,
    next_source_position: &mut usize,
    s: Local<'s, JsString>,
    flat_s: &mut Option<Local<'s, FlatStr>>,
    position: usize,
    match_length: usize,
    replacement: &[u16],
) -> JsResult<()> {
    if position >= *next_source_position {
        let fs = ensure_flat(cx, s, flat_s)?;
        push_flat_slice(cx, accumulated, fs, *next_source_position, position)?;
        push_u16_slice(cx, accumulated, replacement)?;
        *next_source_position = position + match_length;
    }
    Ok(())
}

/// RegExp.prototype [ %Symbol.search% ] ( string ) (§22.2.6.12).
pub(super) fn search<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let rx be the this value.
    // 2. If rx is not an Object, throw a TypeError exception.
    let rx = this_object(cx, this, "search")?;
    // 3. Let S be ? ToString(string).
    let s = cx.to_string(args.get(0))?;
    // (steps 4-10 with no property step: `fast`)
    if fast::ask(cx, rx, RegExpUse::Search).is_some() {
        return fast::search(cx, rx, s);
    }
    // 4. Let previousLastIndex be ? Get(rx, "lastIndex").
    let previous_last_index = exec::get_last_index(cx, rx)?;
    // 5. If SameValue(previousLastIndex, +0𝔽) is false, then
    //    a. Perform ? Set(rx, "lastIndex", +0𝔽, true).
    if !cx.same_value(previous_last_index, Local::int32(0)) {
        set_last_index(cx, rx, 0)?;
    }
    // 6. Let result be ? RegExpExec(rx, S).
    let result = exec::regexp_exec(cx, rx, s)?;
    // 7. Let currentLastIndex be ? Get(rx, "lastIndex").
    let current_last_index = exec::get_last_index(cx, rx)?;
    // 8. If SameValue(currentLastIndex, previousLastIndex) is false, then
    //    a. Perform ? Set(rx, "lastIndex", previousLastIndex, true).
    if !cx.same_value(current_last_index, previous_last_index) {
        exec::put_last_index(cx, rx, previous_last_index)?;
    }
    // 9. If result is null, return -1𝔽.
    // 10. Return ? Get(result, "index").
    match result {
        Exec::Null => Ok(Local::int32(-1)),
        Exec::Record(m) => Ok(number(m.start() as u64)),
        Exec::Object(o) => cx.get(o, "index"),
    }
}

/// SpeciesConstructor ( O, %RegExp% ) (§7.3.22).
pub(super) fn species_constructor<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    // 1. Let C be ? Get(O, "constructor").
    let c = cx.get(o, "constructor")?;
    // 2. If C is undefined, return defaultConstructor.
    if c.is_undefined() {
        return Ok(cx.intrinsic(IntrinsicId::RegExp).value());
    }
    // 3. If C is not an Object, throw a TypeError exception.
    let Some(c) = c.as_object() else {
        return Err(cx.throw_type_error("The .constructor property is not an object"));
    };
    // 4. Let S be ? Get(C, %Symbol.species%).
    let species = cx.well_known_symbol(ep9_vm::WellKnownSymbol::SPECIES);
    let s = cx.get(c, species)?;
    // 5. If S is either undefined or null, return defaultConstructor.
    if s.is_undefined_or_null() {
        return Ok(cx.intrinsic(IntrinsicId::RegExp).value());
    }
    // 6. If IsConstructor(S) is true, return S.
    if cx.is_constructor(s) {
        return Ok(s);
    }
    // 7. Throw a TypeError exception.
    Err(cx.throw_type_error("object.constructor[Symbol.species] is not a constructor"))
}

/// Appends `v` at index `*length` of the array `a` (CreateDataPropertyOrThrow) and counts it;
/// true when the count reached `lim`.
fn append<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, ep9_vm::JsArray>,
    length: &mut u64,
    v: impl Into<Local<'s>>,
    lim: u64,
) -> JsResult<bool> {
    cx.create_data_property_index_or_throw(a, *length, v)?;
    *length += 1;
    Ok(*length == lim)
}

/// RegExp.prototype [ %Symbol.split% ] ( string, limit ) (§22.2.6.14).
///
/// Steps 1-7 (`ToString(string)`, `SpeciesConstructor`, `Get(rx, "flags")`) always run in
/// exact spec order. When the `RX-SPLIT-DIRECT` guards hold (`C === %RegExp%`, current-realm
/// non-sticky RegExp with legacy features enabled, canonical `flags`, unmodified `%RegExp.prototype%`
/// `@@match` data property and builtin `exec`, and `limit` is `undefined` or a Number), the
/// search loop runs directly on `rx` with zero `splitter`/`searcher` RegExp allocations.
pub(super) fn split<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let limit = args.get(1);
    // 1. Let rx be the this value.
    // 2. If rx is not an Object, throw a TypeError exception.
    let rx = this_object(cx, this, "split")?;
    // 3. Let S be ? ToString(string).
    let s = cx.to_string(args.get(0))?;
    // (steps 4-22 with no property step: `fast`)
    if let Some(f) = fast::ask(cx, rx, RegExpUse::Split)
        && let Some(r) = fast::split(cx, rx, s, limit, f)?
    {
        return Ok(r);
    }
    // 4. Let C be ? SpeciesConstructor(rx, %RegExp%).
    let c = species_constructor(cx, rx)?;
    // 5. Let flags be ? ToString(? Get(rx, "flags")).
    let flags = flags_of(cx, rx)?;
    // 6. If flags contains "u" or flags contains "v", let unicodeMatching be true.
    // 7. Else, let unicodeMatching be false.
    let unicode_matching = has(&flags, b'u') || has(&flags, b'v');
    if let Some(res) = try_split_direct(cx, rx, s, c, &flags, unicode_matching, limit)? {
        return Ok(res);
    }
    // 8. If flags contains "y", let newFlags be flags.
    // 9. Else, let newFlags be the string-concatenation of flags and "y".
    let mut new_flags = flags.to_vec();
    if !has(&flags, b'y') {
        new_flags.push(u16::from(b'y'));
    }
    // 10. Let splitter be ? Construct(C, « rx, newFlags »).
    let new_flags_value = cx.new_string_utf16(&new_flags)?;
    let splitter = cx.construct(c, &[rx.value(), new_flags_value.value()], c)?;
    // 11. Let A be ! ArrayCreate(0).
    let a = cx.new_array();
    // 12. Let lengthA be 0.
    let mut length_a = 0u64;
    // 13. If limit is undefined, let lim be 2^32 - 1; else let lim be ℝ(? ToUint32(limit)).
    let lim = if limit.is_undefined() {
        u64::from(u32::MAX)
    } else {
        u64::from(cx.to_uint32(limit)?)
    };
    // 14. If lim = 0, return A.
    if lim == 0 {
        return Ok(a.value());
    }
    // 15. If S is the empty String, then
    let size = cx.string_len(s);
    if size == 0 {
        //  a. Let z be ? RegExpExec(splitter, S).
        let z = exec::regexp_exec(cx, splitter, s)?;
        //  b. If z is not null, return A.
        if !matches!(z, Exec::Null) {
            return Ok(a.value());
        }
        //  c. Perform ! CreateDataPropertyOrThrow(A, "0", S).
        //  d. Return A.
        append(cx, a, &mut length_a, s, lim)?;
        return Ok(a.value());
    }
    // (fast path, module doc: the splitter is a %RegExp% made here, and exec is the builtin)
    if cx.same_value(c, cx.intrinsic(IntrinsicId::RegExp)) && is_regexp_object(cx, splitter) {
        let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
        let exec = cx.get_own_property(proto, "exec")?;
        if let Some(d) = exec
            && d.is_data()
            && d.value.is_some_and(|f| is_builtin_exec(cx, f))
        {
            return split_by_search(cx, splitter, s, unicode_matching, lim);
        }
    }
    // 16. Let size be the length of S.
    // 17. Let p be 0.
    let mut p = 0usize;
    // 18. Let q be p.
    let mut q = p;
    // 19. Repeat, while q < size,
    while q < size {
        // (one JS call per pass, and no back edge)
        cx.poll_interrupt()?;
        //  a. Perform ? Set(splitter, "lastIndex", 𝔽(q), true).
        set_last_index(cx, splitter, q as u64)?;
        //  b. Let z be ? RegExpExec(splitter, S).
        let z = exec::regexp_exec(cx, splitter, s)?;
        //  c. If z is null, then
        //     i. Set q to AdvanceStringIndex(S, q, unicodeMatching).
        if matches!(z, Exec::Null) {
            q = advance_string_index(cx, s, q as u64, unicode_matching)? as usize;
            continue;
        }
        //  d. Else,
        //     i. Let e be ℝ(? ToLength(? Get(splitter, "lastIndex"))).
        //     ii. Set e to min(e, size).
        let e = (last_index(cx, splitter)?).min(size as u64) as usize;
        //     iii. If e = p, then
        //          1. Set q to AdvanceStringIndex(S, q, unicodeMatching).
        if e == p {
            q = advance_string_index(cx, s, q as u64, unicode_matching)? as usize;
            continue;
        }
        //     iv. Else,
        //         1. Let T be the substring of S from p to q.
        //         2. Perform ! CreateDataPropertyOrThrow(A, ! ToString(𝔽(lengthA)), T).
        //         3. Set lengthA to lengthA + 1.
        //         4. If lengthA = lim, return A.
        let t = substring(cx, s, p, q)?;
        if append(cx, a, &mut length_a, t, lim)? {
            return Ok(a.value());
        }
        //         5. Set p to e.
        p = e;
        //         6. Let numberOfCaptures be ? LengthOfArrayLike(z).
        //         7. Set numberOfCaptures to max(numberOfCaptures - 1, 0).
        //         8. Let i be 1.
        //         9. Repeat, while i ≤ numberOfCaptures,
        //            a. Let nextCapture be ? Get(z, ! ToString(𝔽(i))).
        //            b. Perform ! CreateDataPropertyOrThrow(A, ! ToString(𝔽(lengthA)),
        //               nextCapture).
        //            c. Set i to i + 1.
        //            d. Set lengthA to lengthA + 1.
        //            e. If lengthA = lim, return A.
        match z {
            Exec::Record(m) => {
                for i in 1..=m.group_count() {
                    let cap = match m.get(i) {
                        Some((from, to)) => substring(cx, s, from, to)?.value(),
                        None => Local::undefined(),
                    };
                    if append(cx, a, &mut length_a, cap, lim)? {
                        return Ok(a.value());
                    }
                }
            }
            Exec::Object(z) => {
                let number_of_captures = length_of_array_like(cx, z)?.saturating_sub(1);
                let mut i = 1;
                while i <= number_of_captures {
                    cx.poll_interrupt()?;
                    let next_capture = cx.get_index(z, i)?;
                    if append(cx, a, &mut length_a, next_capture, lim)? {
                        return Ok(a.value());
                    }
                    i += 1;
                }
            }
            Exec::Null => unreachable!(),
        }
        //         10. Set q to p.
        q = p;
    }
    // 20. Let T be the substring of S from p to size.
    // 21. Perform ! CreateDataPropertyOrThrow(A, ! ToString(𝔽(lengthA)), T).
    // 22. Return A.
    let t = substring(cx, s, p, size)?;
    append(cx, a, &mut length_a, t, lim)?;
    Ok(a.value())
}

/// Steps 16-22 of @@split when no JS can observe them: the splitter is a RegExp that this
/// call made with %RegExp% (so it is reachable from nowhere else), and `exec` on it is the
/// builtin exec. A sticky exec at each position q from p on fails until the first position
/// where the pattern matches, and there it gives the match a search from q finds first, so
/// one non-sticky search per piece (a second program, the same pattern and flags without
/// `y`) gives the same pieces as the position loop; the `lastIndex` writes and reads go to
/// the unreachable splitter and are left out. Each match is noted for the Annex B legacy
/// static values, as each successful sticky exec would note it.
fn split_by_search<'s>(
    cx: &mut Cx<'s>,
    splitter: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    unicode_matching: bool,
    lim: u64,
) -> JsResult<Local<'s>> {
    let source = cx.slot(splitter, ObjectClass::RegExp, slot::SOURCE)?;
    let source = source.as_string().expect("[[OriginalSource]] is a string");
    let flags = cx.slot(splitter, ObjectClass::RegExp, slot::FLAGS)?;
    let flags = flags.as_string().expect("[[OriginalFlags]] is a string");
    let mut flags = units(cx, flags)?;
    flags.retain(|&u| u != u16::from(b'y'));
    let flags = cx.new_string_utf16(&flags)?;
    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
    let searcher = cx.regexp_create(proto, source, flags)?;
    Ok(split_search_loop(cx, searcher, s, unicode_matching, lim)?.0)
}

/// RX-SPLIT-DIRECT: steps 8-22 of `RegExp.prototype[@@split]` directly on `rx` with zero
/// RegExp allocations (`splitter` and `searcher` skipped) when every observable step matches
/// the spec:
/// - `C` is the current realm's `%RegExp%` (`SpeciesConstructor` already ran in step 4);
/// - `rx` is a current-realm RegExp with `[[LegacyFeaturesEnabled]]` (so `regexp_note_match`
///   matches `splitter`'s realm and legacy state);
/// - `rx` is non-sticky and `flags` (step 5) equals `rx`'s canonical `[[OriginalFlags]]`;
/// - `rx` has only `lastIndex` own and `%RegExp.prototype%`, where `@@match` (step 1 of
///   `RegExp(rx, newFlags)` -> `IsRegExp(rx)`) is an own data property (runs no JS) and
///   `exec` is the builtin `exec` of the current realm (and human fast paths are on);
/// - `limit` is `undefined` or a Number (so `ToUint32(limit)` runs no JS and cannot mutate
///   `rx` or `%RegExp.prototype%`).
fn try_split_direct<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    c: Local<'s>,
    flags: &[u16],
    unicode_matching: bool,
    limit: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !cx.same_value(c, cx.intrinsic(IntrinsicId::RegExp)) || !cx.regexp_legacy_features(rx) {
        return Ok(None);
    }
    let bits = exec::flag_bits(cx, rx)?;
    if bits & exec::flag::STICKY != 0 || flags != &*FlagText::of_bits(bits) {
        return Ok(None);
    }
    if cx
        .regexp_symbol_method(rx, WellKnownSymbol::MATCH)
        .is_none()
        || !cx.regexp_exec_is_builtin(rx, super::MODULE.id(def::EXEC))
    {
        return Ok(None);
    }
    split_with(cx, rx, s, unicode_matching, limit)
}

/// Steps 11-22 of @@split with `rx` itself as the splitter (RX-SPLIT-DIRECT), after the checks
/// of [`try_split_direct`] or of `fast::split`. `None` if ToUint32(limit) could run JS or
/// step 10 could throw.
pub(super) fn split_with<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    unicode_matching: bool,
    limit: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let lim = if limit.is_undefined() {
        u64::from(u32::MAX)
    } else if limit.as_int32().is_some() || limit.as_number().is_some() {
        u64::from(cx.to_uint32(limit)?)
    } else {
        return Ok(None);
    };
    if lim == 0 {
        // An uncompiled RegExp literal (`[[RegExpMatcher]]` slot 3 is undefined) may still
        // fail Engine::compile (e.g. nesting/capture limits): fall back to
        // Construct(%RegExp%, rx, newFlags) so step 10's SyntaxError still runs before step 13.
        const SLOT_MATCHER: usize = 3;
        if cx
            .slot(rx, ObjectClass::RegExp, SLOT_MATCHER)?
            .is_undefined()
        {
            return Ok(None);
        }
        return Ok(Some(cx.new_array().value()));
    }
    if cx.string_len(s) == 0 {
        let a = cx.new_array();
        if let Some(m) = cx.regexp_exec(rx, s, 0)? {
            cx.regexp_note_match(rx, s, &m);
            return Ok(Some(a.value()));
        }
        let mut length_a = 0u64;
        append(cx, a, &mut length_a, s, lim)?;
        return Ok(Some(a.value()));
    }
    let (a, noted) = split_search_loop(cx, rx, s, unicode_matching, lim)?;
    if limit.is_undefined() {
        // (no user code ran since the last match: `fast::split` asks for it next time)
        cx.regexp_split_keep(rx, s, a, noted);
    }
    Ok(Some(a))
}

/// Steps 16-22 of `@@split` using one non-sticky search per piece on `matcher` (`rx` on the
/// direct path, or `searcher` on the `split_by_search` fallback). The answer also says whether a
/// match went to the Annex B static values.
fn split_search_loop<'s>(
    cx: &mut Cx<'s>,
    matcher: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    unicode_matching: bool,
    lim: u64,
) -> JsResult<(Local<'s>, bool)> {
    let size = cx.string_len(s);
    let mut pieces = Pieces::new(s, u32::try_from(lim).unwrap_or(u32::MAX));
    let (mut p, mut q) = (0usize, 0usize);
    // Where the search for the last match of the spec loop began.
    let mut noted = None;
    while q < size {
        cx.poll_interrupt()?;
        // The first position ≥ q where the sticky exec would match, and its match. (Unicode
        // mode starts a search inside a surrogate pair at the pair, and so does the sticky exec
        // of the spec loop, whose q stays where it was: never move q back.)
        //
        // Each match of the spec loop updates the Annex B static values, but a match at the
        // end of S is not one of them (q < size). So the first match is a record, noted when it
        // counts; a later one is noted by its exec, and after one at the end of S the exec
        // before it runs again.
        let from = q;
        let m = match noted {
            None => match cx.regexp_exec(matcher, s, q)? {
                Some(m) if m.start().max(q) < size => {
                    cx.regexp_note_match(matcher, s, &m);
                    q = m.start().max(q);
                    Piece::Record(m)
                }
                _ => break,
            },
            Some(before) => match cx.regexp_exec_last(matcher, s, q)? {
                Some(m) if (m.start as usize).max(q) < size => {
                    q = (m.start as usize).max(q);
                    Piece::Last(m)
                }
                Some(_) => {
                    cx.regexp_exec_last(matcher, s, before)?;
                    break;
                }
                None => break,
            },
        };
        noted = Some(from);
        let (_, end) = m.span(cx, 0).expect("the span of the whole match");
        let e = end.min(size);
        if e == p {
            q = advance_string_index(cx, s, q as u64, unicode_matching)? as usize;
            continue;
        }
        if pieces.push(cx, Some((p, q)))? {
            return Ok((pieces.finish(cx)?, true));
        }
        p = e;
        for i in 1..=m.groups() {
            let span = m.span(cx, i);
            if pieces.push(cx, span)? {
                return Ok((pieces.finish(cx)?, true));
            }
        }
        q = p;
    }
    pieces.push(cx, Some((p, size)))?;
    Ok((pieces.finish(cx)?, noted.is_some()))
}

/// A match of [`split_search_loop`].
enum Piece {
    Record(MatchRecord),
    Last(LastMatch),
}

impl Captures for Piece {
    fn groups(&self) -> usize {
        match self {
            Piece::Record(m) => m.groups(),
            Piece::Last(m) => m.groups(),
        }
    }
    fn span(&self, cx: &Cx<'_>, i: usize) -> Option<(usize, usize)> {
        match self {
            Piece::Record(m) => m.span(cx, i),
            Piece::Last(m) => m.span(cx, i),
        }
    }
}

// ---- RX-REPLACE-TEMPLATE: pre-parsed `$` template and Latin-1-first buffer ------------------

/// Maximum number of pre-parsed `Part` tokens kept in native memory for a global replacement
/// template (`4096 * 24 B = 96 KiB` cap). Larger templates (and all non-global single-match
/// replaces) stream directly without allocating a `Vec<Part>`.
const MAX_PARSED_PARTS: usize = 4096;

/// One pre-parsed piece of a replacement template for `GetSubstitution` (§22.1.3.19.1).
#[derive(Clone, Copy)]
enum Part {
    /// Code units `from..to` of the template string itself.
    Literal(usize, usize),
    /// `$&`: the matched substring.
    Match,
    /// ``$` ``: the subject prefix `0..position`.
    Prefix,
    /// `$'`: the subject suffix `min(end, lengthS)..lengthS`.
    Suffix,
    /// `$n` / `$nn` (`1 <= n <= captureLen`).
    Capture(usize),
    /// `$<name>` when the RegExp has named groups (`name` is `from..to` of the template).
    Named(usize, usize),
}

enum TemplateCache {
    Empty,
    Parsed {
        capture_len: usize,
        has_named: bool,
        parts: Vec<Part>,
    },
    /// Exceeded `MAX_PARSED_PARTS`: stream directly without caching a `Vec<Part>`.
    Streaming {
        capture_len: usize,
        has_named: bool,
    },
}

/// Threshold above which `$<name>` lookups in `apply_record_template` build a hash index
/// instead of linearly scanning `1..=group_count`. Keeps small patterns zero-allocation while
/// avoiding `O(groups * refs)` quadratic scans on patterns with many capturing groups.
const NAMED_GROUP_INDEX_THRESHOLD: usize = 16;

/// Entry in [`NamedGroupIndex`]: the `[[GroupName]]` UTF-16 code units, the 1-based capture
/// group indices sharing that name in ascending order, and a per-match resolved span cache
/// when duplicate named groups exist (`indices.len() > 1`) so repeated `$<name>` references
/// to an unmatched duplicate name stay O(1).
struct NamedEntry {
    name: Box<[u16]>,
    indices: Vec<usize>,
    resolved_match: u64,
    resolved_span: Option<(usize, usize)>,
}

/// Keyed SipHash of a UTF-16 code-unit slice in bounded chunks (identical value to
/// [`hash_js_str_interruptible`] on the same code units), polling interrupts between chunks.
fn hash_u16_units_interruptible<'s>(
    cx: &mut Cx<'s>,
    hasher: &std::collections::hash_map::RandomState,
    units: &[u16],
) -> JsResult<u64> {
    use core::hash::{BuildHasher, Hash, Hasher};
    let mut h = hasher.build_hasher();
    units.len().hash(&mut h);
    for chunk in units.chunks(MAX_LITERAL_CHUNK) {
        for &u in chunk {
            u.hash(&mut h);
        }
        poll_work(cx, chunk.len())?;
    }
    Ok(h.finish())
}

/// Keyed SipHash of `flat_t[from..to]` as UTF-16 code units in bounded chunks, with zero
/// allocation for both Latin-1 and UTF-16 slices and interrupt polling between chunks.
fn hash_js_str_interruptible<'s>(
    cx: &mut Cx<'s>,
    hasher: &std::collections::hash_map::RandomState,
    flat_t: Local<'s, FlatStr>,
    from: usize,
    to: usize,
) -> JsResult<u64> {
    use core::hash::{BuildHasher, Hash, Hasher};
    let mut h = hasher.build_hasher();
    (to - from).hash(&mut h);
    let mut pos = from;
    while pos < to {
        let end = (pos + MAX_LITERAL_CHUNK).min(to);
        match cx.json_units(flat_t) {
            JsStr::Latin1(b) => {
                for &x in &b[pos..end] {
                    u16::from(x).hash(&mut h);
                }
            }
            JsStr::Utf16(w) => {
                for &x in &w[pos..end] {
                    x.hash(&mut h);
                }
            }
        }
        poll_work(cx, end - pos)?;
        pos = end;
    }
    Ok(h.finish())
}

/// Chunked, interruptible UTF-16 code-unit equality check between `flat_t[from..to]` and `u`.
fn js_str_eq_u16_interruptible<'s>(
    cx: &mut Cx<'s>,
    flat_t: Local<'s, FlatStr>,
    from: usize,
    to: usize,
    u: &[u16],
) -> JsResult<bool> {
    if to - from != u.len() {
        return Ok(false);
    }
    let mut pos = from;
    while pos < to {
        let end = (pos + MAX_LITERAL_CHUNK).min(to);
        let off = pos - from;
        let eq = js_str_eq_u16(cx.json_units(flat_t), pos, end, &u[off..off + (end - pos)]);
        poll_work(cx, end - pos)?;
        if !eq {
            return Ok(false);
        }
        pos = end;
    }
    Ok(true)
}

/// O(1) lookup table mapping each `[[GroupName]]` (UTF-16 code units) to its capture indices.
/// Keyed by `(source, flag_bits, group_count)` where `source` is rooted in the `HandleScope`
/// so the index is reused across all matches of the same pattern even when `rx` has extra own
/// properties, while invalidating immediately if `compile()` changes the pattern.
struct NamedGroupIndex<'s> {
    source: Local<'s, JsString>,
    flag_bits: u8,
    group_count: usize,
    max_name_len: usize,
    hasher: std::collections::hash_map::RandomState,
    buckets: std::collections::HashMap<u64, Vec<NamedEntry>>,
}

impl<'s> NamedGroupIndex<'s> {
    fn build(
        cx: &mut Cx<'s>,
        source: Local<'s, JsString>,
        flag_bits: u8,
        m: &MatchRecord,
    ) -> JsResult<Self> {
        let group_count = m.group_count();
        let hasher = std::collections::hash_map::RandomState::new();
        let mut buckets: std::collections::HashMap<u64, Vec<NamedEntry>> =
            std::collections::HashMap::new();
        let mut max_name_len = 0usize;
        for i in 1..=group_count {
            cx.poll_interrupt()?;
            if let Some(name) = m.group_name(i) {
                max_name_len = max_name_len.max(name.len());
                let h = hash_u16_units_interruptible(cx, &hasher, name)?;
                let bucket = buckets.entry(h).or_default();
                if let Some(entry) = bucket.iter_mut().find(|e| &*e.name == name) {
                    entry.indices.push(i);
                } else {
                    bucket.push(NamedEntry {
                        name: Box::from(name),
                        indices: vec![i],
                        resolved_match: 0,
                        resolved_span: None,
                    });
                }
            }
        }
        Ok(Self {
            source,
            flag_bits,
            group_count,
            max_name_len,
            hasher,
            buckets,
        })
    }

    fn find(
        &mut self,
        cx: &mut Cx<'s>,
        flat_t: Local<'s, FlatStr>,
        from: usize,
        to: usize,
        m: &MatchRecord,
        match_id: u64,
    ) -> JsResult<Option<(usize, usize)>> {
        if to - from > self.max_name_len {
            return Ok(None);
        }
        let h = hash_js_str_interruptible(cx, &self.hasher, flat_t, from, to)?;
        let Some(bucket_len) = self.buckets.get(&h).map(Vec::len) else {
            return Ok(None);
        };
        let mut matched_slot = None;
        for bi in 0..bucket_len {
            let name = &self.buckets[&h][bi].name;
            if js_str_eq_u16_interruptible(cx, flat_t, from, to, name)? {
                matched_slot = Some(bi);
                break;
            }
        }
        let Some(bi) = matched_slot else {
            return Ok(None);
        };
        let entry = &mut self.buckets.get_mut(&h).expect("bucket exists")[bi];
        if entry.indices.len() == 1 {
            return Ok(m.get(entry.indices[0]));
        }
        if entry.resolved_match == match_id {
            return Ok(entry.resolved_span);
        }
        let mut found = None;
        for &i in &entry.indices {
            cx.poll_interrupt()?;
            if let Some(span) = m.get(i) {
                found = Some(span);
                break;
            }
        }
        entry.resolved_match = match_id;
        entry.resolved_span = found;
        Ok(found)
    }
}

/// Replacement template state across one `@@replace` call: flattened lazily on first match,
/// pre-parsed once per `(capture_len, has_named)` for global replaces up to `MAX_PARSED_PARTS`
/// (streaming directly for non-global or huge templates), and converted to `Vec<u16>` only if
/// the fallback `results` list path needs `get_substitution`.
pub(super) struct ReplaceTemplate<'s> {
    str: Option<Local<'s, JsString>>,
    length_s: usize,
    global: bool,
    flat: Option<Local<'s, FlatStr>>,
    has_dollar: Option<bool>,
    bound: usize,
    cache: TemplateCache,
    named_index: Option<NamedGroupIndex<'s>>,
    match_id: u64,
    units: Option<Vec<u16>>,
}

impl<'s> ReplaceTemplate<'s> {
    pub(super) fn new(str: Option<Local<'s, JsString>>, length_s: usize, global: bool) -> Self {
        Self {
            str,
            length_s,
            global,
            flat: None,
            has_dollar: None,
            bound: 0,
            cache: TemplateCache::Empty,
            named_index: None,
            match_id: 0,
            units: None,
        }
    }

    /// Flattens the template and checks for `$` once, returning the `GetSubstitution` upper
    /// bound for the current subject length.
    pub(super) fn ensure_bound(&mut self, cx: &mut Cx<'s>) -> JsResult<usize> {
        if self.has_dollar.is_some() {
            return Ok(self.bound);
        }
        let s = self
            .str
            .expect("template string for non-functional replace");
        let flat = cx.flatten(s)?;
        let (has_dollar, len) = match cx.json_units(flat) {
            JsStr::Latin1(b) => (b.contains(&b'$'), b.len()),
            JsStr::Utf16(u) => (u.contains(&u16::from(b'$')), u.len()),
        };
        poll_work(cx, len)?;
        self.flat = Some(flat);
        self.has_dollar = Some(has_dollar);
        self.bound = if has_dollar {
            len.saturating_mul(self.length_s.max(1))
        } else {
            len
        };
        Ok(self.bound)
    }

    /// Whether the template has a `$` ([`ReplaceTemplate::ensure_bound`] looked).
    pub(super) fn dollar(&self) -> bool {
        self.has_dollar == Some(true)
    }

    /// Prepares pre-parsed template parts for `(capture_len, has_named)` when `global` is true
    /// and the template fits within `MAX_PARSED_PARTS`; returns `true` when `self.cache` holds
    /// `TemplateCache::Parsed`, or `false` when the caller should stream directly.
    fn prepare_cached_parts(
        &mut self,
        cx: &mut Cx<'s>,
        flat_t: Local<'s, FlatStr>,
        capture_len: usize,
        has_named: bool,
    ) -> JsResult<bool> {
        if !self.global {
            return Ok(false);
        }
        let hit = match &self.cache {
            TemplateCache::Parsed {
                capture_len: c,
                has_named: n,
                ..
            }
            | TemplateCache::Streaming {
                capture_len: c,
                has_named: n,
            } => *c == capture_len && *n == has_named,
            TemplateCache::Empty => false,
        };
        if !hit {
            self.cache = match parse_template_capped(cx, flat_t, capture_len, has_named)? {
                Some(parts) => TemplateCache::Parsed {
                    capture_len,
                    has_named,
                    parts,
                },
                None => TemplateCache::Streaming {
                    capture_len,
                    has_named,
                },
            };
        }
        Ok(matches!(self.cache, TemplateCache::Parsed { .. }))
    }

    /// UTF-16 code units of the template (allocated only on the fallback `results` path).
    fn units(&mut self, cx: &mut Cx<'s>) -> JsResult<&[u16]> {
        if self.units.is_none() {
            let s = self
                .str
                .expect("template string for non-functional replace");
            self.units = Some(units(cx, s)?);
        }
        Ok(self.units.as_deref().expect("template units"))
    }
}

/// Charges `units / 512` interrupt budget units (10_000 units ≈ 5 MiB scanned or copied)
/// so multi-megabyte template scans and copies observe termination promptly while small
/// templates (< 512 code units) pay zero extra polls.
#[inline]
fn poll_work<'s>(cx: &mut Cx<'s>, units: usize) -> JsResult<()> {
    for _ in 0..(units >> 9) {
        cx.poll_interrupt()?;
    }
    Ok(())
}

/// Maximum code units coalesced into one `Part::Literal` chunk so multi-megabyte templates
/// yield regularly to the caller's `poll_interrupt` loop.
const MAX_LITERAL_CHUNK: usize = 65_536;

/// Outcome of one non-interruptible scan slice inside [`next_template_part`].
enum ScanStep {
    /// Emitted a complete template part ending at `next`.
    Part(Part, usize),
    /// Hit `$<` at `dollar_pos` while `*has_gt` is true; caller runs interruptible `'>'` search.
    NeedGt(usize),
}

/// Scans `t` starting from `cur` (extending literal run `lit_start..`) until a complete part,
/// `MAX_LITERAL_CHUNK` units, or a `$<` requiring `'>'` search when `has_gt` is true.
fn scan_template_step(
    t: JsStr<'_>,
    lit_start: usize,
    cur: usize,
    capture_len: usize,
    has_gt: bool,
) -> ScanStep {
    const DOLLAR: u16 = b'$' as u16;
    let is_digit = |u: u16| (u16::from(b'0')..=u16::from(b'9')).contains(&u);
    let len = t.len();
    let mut i = cur;
    while i < len {
        if i - lit_start >= MAX_LITERAL_CHUNK {
            return ScanStep::Part(Part::Literal(lit_start, i), i);
        }
        if t.at(i) != DOLLAR || i + 1 == len {
            i += 1;
            continue;
        }
        let next = t.at(i + 1);
        match next {
            // `$$` -> literal `$` (attach the first `$` to the current literal run).
            DOLLAR => return ScanStep::Part(Part::Literal(lit_start, i + 1), i + 2),
            // `$&`, ``$` ``, `$'` -> emit pending literal first, then the special part.
            0x26 | 0x60 | 0x27 => {
                if lit_start < i {
                    return ScanStep::Part(Part::Literal(lit_start, i), i);
                }
                let part = match next {
                    0x26 => Part::Match,
                    0x60 => Part::Prefix,
                    _ => Part::Suffix,
                };
                return ScanStep::Part(part, i + 2);
            }
            // `$n` or `$nn`.
            d if is_digit(d) => {
                let d1 = usize::from(d - u16::from(b'0'));
                let two = i + 2 < len && is_digit(t.at(i + 2));
                let (mut digit_count, mut index) = if two {
                    let d2 = usize::from(t.at(i + 2) - u16::from(b'0'));
                    (2usize, d1 * 10 + d2)
                } else {
                    (1usize, d1)
                };
                if index > capture_len && digit_count == 2 {
                    digit_count = 1;
                    index = d1;
                }
                let ref_len = 1 + digit_count;
                if (1..=capture_len).contains(&index) {
                    if lit_start < i {
                        return ScanStep::Part(Part::Literal(lit_start, i), i);
                    }
                    return ScanStep::Part(Part::Capture(index), i + ref_len);
                }
                // Out-of-range `$0`, `$00`, `$n`: stays literal inside the current run.
                i += ref_len;
            }
            // `$<name>`: consumes up to `>` ONLY when `has_named` is true and `>` exists.
            0x3C => {
                if has_gt {
                    return ScanStep::NeedGt(i);
                }
                // Literal `$<` (2 units only; `$<a$1>` without named groups expands `$1`).
                i += 2;
            }
            // Any other `$x`: `$` alone is literal (1 unit).
            _ => i += 1,
        }
    }
    ScanStep::Part(Part::Literal(lit_start, len), len)
}

/// Interruptible search for `'>'` in `flat_t[from..]`, scanning in 64 KiB chunks and charging
/// interrupt budget proportional to units scanned.
fn find_gt_interruptible<'s>(
    cx: &mut Cx<'s>,
    flat_t: Local<'s, FlatStr>,
    from: usize,
) -> JsResult<Option<usize>> {
    let len = cx.string_len(flat_t);
    let mut pos = from;
    while pos < len {
        let end = (pos + MAX_LITERAL_CHUNK).min(len);
        let found = match cx.json_units(flat_t) {
            JsStr::Latin1(b) => b[pos..end].iter().position(|&c| c == b'>').map(|d| pos + d),
            JsStr::Utf16(w) => w[pos..end]
                .iter()
                .position(|&c| c == u16::from(b'>'))
                .map(|d| pos + d),
        };
        if let Some(gt) = found {
            poll_work(cx, gt - pos)?;
            return Ok(Some(gt));
        }
        poll_work(cx, end - pos)?;
        pos = end;
    }
    Ok(None)
}

/// Scans the next `GetSubstitution` (§22.1.3.19.1) part starting at `start` (`start < len`),
/// returning `(part, next_index)` while charging interrupt work proportional to scanned text
/// (including `'>'` searches for `$<name>`). `*has_gt` starts as `has_named` and is cleared
/// once a `$<` search reaches the end without finding `'>'`, keeping unclosed `$<` linear.
fn next_template_part<'s>(
    cx: &mut Cx<'s>,
    flat_t: Local<'s, FlatStr>,
    start: usize,
    capture_len: usize,
    has_gt: &mut bool,
) -> JsResult<(Part, usize)> {
    let mut cur = start;
    loop {
        match scan_template_step(cx.json_units(flat_t), start, cur, capture_len, *has_gt) {
            ScanStep::Part(part, next) => {
                poll_work(cx, next - cur)?;
                return Ok((part, next));
            }
            ScanStep::NeedGt(dollar_pos) => {
                poll_work(cx, dollar_pos - cur)?;
                if let Some(gt) = find_gt_interruptible(cx, flat_t, dollar_pos + 2)? {
                    if start < dollar_pos {
                        return Ok((Part::Literal(start, dollar_pos), dollar_pos));
                    }
                    return Ok((Part::Named(dollar_pos + 2, gt), gt + 1));
                }
                *has_gt = false;
                cur = dollar_pos + 2;
            }
        }
    }
}

/// Parses `flat_t` into at most `MAX_PARSED_PARTS` tokens; returns `None` if the cap is
/// exceeded so callers stream directly without unbounded native memory allocation.
fn parse_template_capped<'s>(
    cx: &mut Cx<'s>,
    flat_t: Local<'s, FlatStr>,
    capture_len: usize,
    has_named: bool,
) -> JsResult<Option<Vec<Part>>> {
    let len = cx.string_len(flat_t);
    let mut parts = Vec::new();
    let mut has_gt = has_named;
    let mut i = 0usize;
    while i < len {
        cx.poll_interrupt()?;
        if parts.len() == MAX_PARSED_PARTS {
            return Ok(None);
        }
        let (part, next) = next_template_part(cx, flat_t, i, capture_len, &mut has_gt)?;
        parts.push(part);
        i = next;
    }
    Ok(Some(parts))
}

/// Emits one template `part` into `accumulated`.
#[allow(clippy::too_many_arguments)]
fn emit_part<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    flat_s: Local<'s, FlatStr>,
    flat_t: Local<'s, FlatStr>,
    length_s: usize,
    m: &impl Captures,
    position: usize,
    end: usize,
    part: Part,
    named_index: &mut Option<NamedGroupIndex<'s>>,
    match_id: u64,
    accumulated: &mut JsonText,
) -> JsResult<()> {
    match part {
        Part::Literal(from, to) => push_flat_slice(cx, accumulated, flat_t, from, to),
        Part::Match => push_flat_slice(cx, accumulated, flat_s, position, end),
        Part::Prefix => push_flat_slice(cx, accumulated, flat_s, 0, position),
        Part::Suffix => {
            let tail_pos = end.min(length_s);
            push_flat_slice(cx, accumulated, flat_s, tail_pos, length_s)
        }
        Part::Capture(idx) => {
            if let Some((from, to)) = m.span(cx, idx) {
                push_flat_slice(cx, accumulated, flat_s, from, to)?;
            }
            Ok(())
        }
        Part::Named(name_from, name_to) => {
            let m = m
                .named()
                .expect("the template has a name part only for names");
            if let Some((from, to)) =
                find_named_capture(cx, rx, flat_t, name_from, name_to, m, named_index, match_id)?
            {
                push_flat_slice(cx, accumulated, flat_s, from, to)?;
            }
            Ok(())
        }
    }
}

/// Applies one builtin-exec match `m` directly into `accumulated` using the pre-parsed
/// `template` (or streaming directly when non-global or past `MAX_PARSED_PARTS`), reading
/// subject and capture spans straight from `flat_s` with zero temporary JS strings or UTF-16
/// copies.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_record_template<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    flat_s: Local<'s, FlatStr>,
    length_s: usize,
    m: &impl Captures,
    template: &mut ReplaceTemplate<'s>,
    accumulated: &mut JsonText,
    next_source_position: &mut usize,
) -> JsResult<()> {
    let (position, end) = m.span(cx, 0).expect("the span of the whole match");
    if position < *next_source_position {
        return Ok(());
    }
    template.match_id += 1;
    let match_id = template.match_id;
    push_flat_slice(cx, accumulated, flat_s, *next_source_position, position)?;
    let flat_t = template.flat.expect("template flattened by ensure_bound");
    if !template.has_dollar.expect("checked by ensure_bound") {
        let t_len = cx.string_len(flat_t);
        if t_len > 0 {
            push_flat_slice(cx, accumulated, flat_t, 0, t_len)?;
        }
    } else if template.prepare_cached_parts(cx, flat_t, m.groups(), m.named().is_some())? {
        let TemplateCache::Parsed { parts, .. } = &template.cache else {
            unreachable!("prepared parsed cache");
        };
        for &part in parts {
            cx.poll_interrupt()?;
            emit_part(
                cx,
                rx,
                flat_s,
                flat_t,
                length_s,
                m,
                position,
                end,
                part,
                &mut template.named_index,
                match_id,
                accumulated,
            )?;
        }
    } else {
        let t_len = cx.string_len(flat_t);
        let capture_len = m.groups();
        let mut has_gt = m.named().is_some();
        let mut i = 0usize;
        while i < t_len {
            cx.poll_interrupt()?;
            let (part, next) = next_template_part(cx, flat_t, i, capture_len, &mut has_gt)?;
            emit_part(
                cx,
                rx,
                flat_s,
                flat_t,
                length_s,
                m,
                position,
                end,
                part,
                &mut template.named_index,
                match_id,
                accumulated,
            )?;
            i = next;
        }
    }
    *next_source_position = end;
    Ok(())
}

/// First participating capture span in `m` whose `[[GroupName]]` equals `flat_t[from..to]`
/// (handles duplicate named capturing groups identically to `exec::groups_object`). Uses a
/// linear scan for small group counts and a lazily built [`NamedGroupIndex`] above
/// [`NAMED_GROUP_INDEX_THRESHOLD`].
#[allow(clippy::too_many_arguments)]
fn find_named_capture<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    flat_t: Local<'s, FlatStr>,
    name_from: usize,
    name_to: usize,
    m: &MatchRecord,
    named_index: &mut Option<NamedGroupIndex<'s>>,
    match_id: u64,
) -> JsResult<Option<(usize, usize)>> {
    if m.group_count() > NAMED_GROUP_INDEX_THRESHOLD
        && let Some(cur_source) = cx.slot(rx, ObjectClass::RegExp, slot::SOURCE)?.as_string()
    {
        let cur_bits = exec::flag_bits(cx, rx)?;
        let reuse = named_index.as_ref().is_some_and(|idx| {
            idx.group_count == m.group_count()
                && idx.flag_bits == cur_bits
                && cx.same_value(idx.source.value(), cur_source.value())
        });
        if !reuse {
            *named_index = Some(NamedGroupIndex::build(cx, cur_source, cur_bits, m)?);
        }
        return named_index
            .as_mut()
            .expect("built above")
            .find(cx, flat_t, name_from, name_to, m, match_id);
    }
    let t = cx.json_units(flat_t);
    for i in 1..=m.group_count() {
        if let Some(name) = m.group_name(i)
            && js_str_eq_u16(t, name_from, name_to, name)
            && let Some(span) = m.get(i)
        {
            return Ok(Some(span));
        }
    }
    Ok(None)
}

/// True if `s[from..to]` has the exact UTF-16 code units `u`.
fn js_str_eq_u16(s: JsStr<'_>, from: usize, to: usize, u: &[u16]) -> bool {
    if to - from != u.len() {
        return false;
    }
    match s {
        JsStr::Latin1(b) => b[from..to].iter().zip(u).all(|(&x, &y)| u16::from(x) == y),
        JsStr::Utf16(w) => &w[from..to] == u,
    }
}

/// Appends code units `from..to` of `flat` into `out` (Latin-1 stays 1-byte; widens only on a
/// code unit above 0xFF); throws RangeError past `MAX_STRING_UNITS`. Copies larger than 1 MiB
/// chunk and charge interrupt work so near-limit copies observe termination before finishing.
pub(crate) fn push_flat_slice<'s>(
    cx: &mut Cx<'s>,
    out: &mut JsonText,
    flat: Local<'s, FlatStr>,
    from: usize,
    to: usize,
) -> JsResult<()> {
    const COPY_CHUNK: usize = 1 << 20;
    let add = to - from;
    if add == 0 {
        return Ok(());
    }
    if add > MAX_STRING_UNITS.saturating_sub(out.len()) {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    if add <= COPY_CHUNK {
        poll_work(cx, add)?;
        match cx.json_units(flat) {
            JsStr::Latin1(b) => out.push_ascii(&b[from..to]),
            JsStr::Utf16(u) => out.push_units(&u[from..to]),
        }
        return Ok(());
    }
    let mut pos = from;
    while pos < to {
        let end = (pos + COPY_CHUNK).min(to);
        poll_work(cx, end - pos)?;
        match cx.json_units(flat) {
            JsStr::Latin1(b) => out.push_ascii(&b[pos..end]),
            JsStr::Utf16(u) => out.push_units(&u[pos..end]),
        }
        pos = end;
    }
    Ok(())
}

/// Flattens `s` at most once per `replace` call and returns its cached `FlatStr`.
fn ensure_flat<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    cache: &mut Option<Local<'s, FlatStr>>,
) -> JsResult<Local<'s, FlatStr>> {
    match *cache {
        Some(f) => Ok(f),
        None => {
            let f = cx.flatten(s)?;
            *cache = Some(f);
            Ok(f)
        }
    }
}

/// Copies the UTF-16 units of `s` at most once (only on fallback `GetSubstitution` paths).
fn ensure_units<'a, 's>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    cache: &'a mut Option<Vec<u16>>,
) -> &'a [u16] {
    cache.get_or_insert_with(|| {
        let mut v = Vec::with_capacity(cx.string_len(s));
        cx.regexp_push_units(s, 0, cx.string_len(s), &mut v);
        v
    })
}

/// Appends `units` into `out`; throws RangeError past `MAX_STRING_UNITS`.
fn push_u16_slice<'s>(cx: &mut Cx<'s>, out: &mut JsonText, units: &[u16]) -> JsResult<()> {
    if units.is_empty() {
        return Ok(());
    }
    if units.len() > MAX_STRING_UNITS.saturating_sub(out.len()) {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    out.push_units(units);
    Ok(())
}

/// The flags text of [`flags_of`]: the letters of the flag bits in a buffer (the record's
/// text, at most 8 code units, no allocation), or the code units of a `flags` Get.
pub(super) struct FlagText {
    buf: [u16; 8],
    len: usize,
    text: Vec<u16>,
}

impl FlagText {
    /// The letters of the flag bits `bits` (`[[RegExpRecord]]`), in the order `dgimsuvy`.
    fn of_bits(bits: u8) -> FlagText {
        let mut f = FlagText {
            buf: [0; 8],
            len: 0,
            text: Vec::new(),
        };
        for (i, &c) in b"dgimsuvy".iter().enumerate() {
            if bits & (1 << i) != 0 {
                f.buf[f.len] = u16::from(c);
                f.len += 1;
            }
        }
        f
    }

    /// The code units `text` (the result of a `flags` Get).
    fn of_units(text: Vec<u16>) -> FlagText {
        FlagText {
            buf: [0; 8],
            len: 0,
            text,
        }
    }
}

impl core::ops::Deref for FlagText {
    type Target = [u16];

    fn deref(&self) -> &[u16] {
        if self.text.is_empty() {
            &self.buf[..self.len]
        } else {
            &self.text
        }
    }
}

/// The fast paths of M5-P3 RX0b (the `flags` text from the record, S read in place): the
/// same output as node v24.22.0 for an unmodified RegExp, for one whose own properties or
/// prototype differ, and after `%RegExp.prototype%` changes once the fuse is armed (each
/// line also under GC stress).
#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
    use ep9_heap::HeapConfig;
    use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

    thread_local! {
        static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn print<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let mut parts = Vec::new();
        for v in args.iter() {
            parts.push(cx.to_rust_string(v)?);
        }
        OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
        Ok(Local::undefined())
    }

    fn run(src: &'static str, stress: bool) -> Vec<String> {
        let f = move || {
            let unit = ep9_frontend::compile(
                src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the script compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: u32::from(stress),
                    verify_after_gc: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&crate::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            OUT.with(|o| o.borrow_mut().clear());
            let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
            assert!(
                r.is_ok(),
                "the script throws: {:?}",
                r.err().map(|e| e.message)
            );
            OUT.with(|o| core::mem::take(&mut *o.borrow_mut()))
        };
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(f)
            .expect("a thread")
            .join()
            .expect("no panic")
    }

    #[test]
    fn the_flags_fast_path_keeps_every_observable_get() {
        let src = r#"var log = [];
var big = "x"; for (var i = 0; i < 6; i++) big = big + big + "a";
print("xaxa".replace(/a/g, "b"), "xaxa".replace(/a/, "b"), "a,b,,c".split(/,/).length, "aXa".match(/a/g).length, big.replace(/a/g, "").length);
print("ĀaĀa".replace(/a/g, "[$&]"), ("x" + "a" + big).replace(/x/, "y").slice(0, 4), "a1b2".replace(/(\d)/g, "<$1>"), [..."a1b2".matchAll(/\d/g)].length);
var own = /a/g;
Object.defineProperty(own, "flags", { value: "" });
print("xaxa".replace(own, "b"), "a,b".split(own).length);
class R extends RegExp { get flags() { log.push("R.flags"); return ""; } }
print("xaxa".replace(new R("a", "g"), "b"), log.join());
log = [];
var proto = Object.getPrototypeOf(/a/);
var g = Object.getOwnPropertyDescriptor(proto, "global").get;
Object.defineProperty(proto, "global", { get: function () { log.push("global"); return false; }, configurable: true });
print("xaxa".replace(/a/g, "b"), log.join());
Object.defineProperty(proto, "global", { get: g, configurable: true });
log = [];
var u = Object.getOwnPropertyDescriptor(proto, "unicode").get;
Object.defineProperty(proto, "unicode", { get: function () { log.push("unicode"); return u.call(this); }, configurable: true });
print("xaxa".replace(/a/g, "b"), "a".split(/(?:)/u).length, log.join());
Object.prototype.extra = 1;
print("xaxa".replace(/a/g, "c"), "xaxa".replace(/a/y, "c"));"#;
        let want = [
            "xbxb xbxa 4 2 64",
            "\u{100}[a]\u{100}[a] yaxx a<1>b<2> 2",
            "xbxa 2",
            "xbxa R.flags",
            "xbxa global",
            "xbxb 1 unicode,unicode",
            "xcxc xaxa",
        ];
        for stress in [false, true] {
            assert_eq!(run(src, stress), want, "gc stress {stress}");
        }
    }
}
