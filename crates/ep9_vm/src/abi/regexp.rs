//! RegExp on the builtin ABI (owners M4-P2 RX0A, then M4-P3 REGEXP1; V9-D15): the part-2 `Cx`
//! methods through which `ep9_builtins` reaches `ep9_regexp` (a dependency of `ep9_vm` only,
//! dep-guards check 14), and the match record they return.
//!
//! ```text
//! ep9_builtins regexp.rs ──Cx::regexp_create / Cx::regexp_exec (RX0A)──> regexp.rs (VM)
//!   (the RegExp builtins, REGEXP1)                                        └─> ep9_regexp
//!   MatchRecord: spans + group names (REGEXP1); Cx::is_builtin: the fast-path test (REGEXP1)
//! ```
//!
//! | Method | Spec | Errors |
//! |---|---|---|
//! | `regexp_create(proto, pattern, flags)` | RegExpAlloc (§22.2.3.1) with the prototype `proto`, then RegExpInitialize (§22.2.3.3) for the strings `pattern` and `flags` (the caller ran ToString, after its GetPrototypeFromConstructor, so the spec order holds): the slots, `lastIndex` = 0, the program compiled now | SyntaxError for a bad flags string (a letter not in `dgimsuvy`, a letter twice, `u` with `v`) or a pattern that does not compile |
//! | `regexp_exec(re, s, index)` | the matcher step of RegExpBuiltinExec (§22.2.7.2): the first match at or after code unit `index` (sticky: only at `index`; Unicode mode: an `index` inside a surrogate pair starts at the pair, as V8); no `lastIndex` read or write, no result object. The [`MatchRecord`] also names the groups (`[[GroupName]]`, M4-P3) | TypeError if `re` is not a RegExp object; SyntaxError if a literal's pattern does not compile (literals compile at their first exec); the termination of an interrupt |
//! | `regexp_initialize(re, pattern, flags)` (M5-P2 REGEXP2) | RegExpInitialize (§22.2.3.3) steps 5-15 on an existing RegExp, for Annex B `compile` (B.2.4.1); the program from the cache or compiled now; no `lastIndex` step | TypeError if `re` is not a RegExp object; SyntaxError for bad flags or a pattern that does not compile (then `re` is unchanged) |
//! | `regexp_legacy_features(re)`, `regexp_disable_legacy_features(re)` (M5-P2) | `[[Realm]]` and `[[LegacyFeaturesEnabled]]` of the legacy RegExp features proposal (Annex B): the `compile` receiver test; RegExpAlloc for a NewTarget that is not `%RegExp%` | none |
//! | `regexp_note_match(re, s, m)`, `regexp_legacy_static(which)`, `regexp_set_legacy_input(s)` (M5-P2) | UpdateLegacyRegExpStaticProperties / InvalidateLegacyRegExpStaticProperties after a RegExpBuiltinExec match; GetLegacyRegExpStaticProperty and SetLegacyRegExpStaticProperty steps after the receiver check (`RegExp.input`, `$_`, `lastMatch`, `$&`, `lastParen`, `$+`, `leftContext`, `` $` ``, `rightContext`, `$'`, `$1`-`$9`) | `None` for the spec's `empty` (the caller throws) |
//! | `is_builtin(f, id)` (M4-P3 REGEXP1) | whether `f` is the current realm's function object of builtin `id`: the "still the intrinsic?" test of a fast path (the RegExp builtins take theirs only while `%RegExp.prototype%.exec` is the builtin `exec`, the exec fuse of H31) | none (no allocation, no JS) |
//! | `regexp_has_initial_flags(rx, getters)` (M5-P3 RX0b) | whether `? ToString(? Get(rx, "flags"))` (§22.2.6.4) is the text of `rx`'s flags with nothing observable: `rx` has the initial RegExp shape and the current realm's `%RegExp.prototype%`, whose 9 flag accessors are the builtins `getters` (checked once, then kept by a kind-1 fuse of H31) | none (false when it does not hold; no JS) |
//! | `regexp_push_units(s, from, to, out)` (M5-P3 RX0b) | the code units `from..to` of `s` (a substring of S) appended to a Rust buffer, read in place: @@replace keeps no copy of S | none (no JS; a panic for a range past the end) |
//! | `regexp_test_direct`, `regexp_exec_direct`, `regexp_replace_direct` | `test`, `exec`, `match`, `search`, `split` and `replace` of an untouched RegExp in one call (the end of the file) | `None`: nothing done |
//! | `regexp_fast`, `regexp_exec_last`, `regexp_last_span`, `regexp_last_array`, `regexp_exec_batch` | the matcher with one receiver check and one span buffer (the section at the end of the file) | as `regexp_exec` |
//! | `regexp_kept_matches`, `regexp_keep_matches`, `regexp_kept_text`, `split_kept`, `split_keep`, `regexp_split_kept`, `regexp_split_keep`, `regexp_made_before`, `regexp_note_made` | the results that the VM keeps for the next time (the end of the file) | `None`: nothing done |
//! | `regexp_push_spliced`, `new_substrings`, `single_units` | the string of a long replace, the Array of a split (the end of the file) | RangeError for a string over the length limit |
//!
//! Each method is a part-2 addition: an `h20-core.txt` line (EP9_BLESS) and an H20 Change-log
//! row (V9-A1, V9-A14).

use ep9_value::JsResult;

use super::{Cx, JsArray, JsObject, JsString, JsSymbol, Local};
use crate::builtins::{self, BuiltinId, WellKnownSymbol};
use crate::frame::NULL;
use crate::kinds;
use crate::regexp::{self, Names};
use crate::string::{self, JsStr, JsonText};

/// The result of one successful match: the capture spans in UTF-16 code units (index 0 is the
/// whole match; `None` for a capture that did not take part) and the group names of the
/// pattern. Rust memory with no Value in it (plan rule 8), so it may outlive a GC point.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchRecord {
    captures: regexp::Spans,
    /// `[[GroupName]]` of group `i` at `i - 1`; `None` if no group has a name.
    names: Option<Names>,
}

impl MatchRecord {
    /// The start of the whole match (a code unit index).
    pub fn start(&self) -> usize {
        self.get(0).map_or(0, |(s, _)| s)
    }

    /// The end of the whole match (one past its last code unit).
    pub fn end(&self) -> usize {
        self.get(0).map_or(0, |(_, e)| e)
    }

    /// The number of capture groups of the pattern (not counting the whole match).
    pub fn group_count(&self) -> usize {
        self.captures.len().saturating_sub(1)
    }

    /// The span of capture `i` (0 = the whole match), or `None` if it did not take part or
    /// `i` > [`MatchRecord::group_count`].
    pub fn get(&self, i: usize) -> Option<(usize, usize)> {
        self.captures.get(i)
    }

    /// True if a group of the pattern has a name (`(?<name>...)`): the match result then has
    /// a `groups` object (§22.2.7.2 step 29).
    pub fn has_group_names(&self) -> bool {
        self.names.is_some()
    }

    /// The `[[GroupName]]` of capture group `i` (1 = the first group) as UTF-16 code units, or
    /// `None` for an unnamed group, `i` = 0 or `i` > [`MatchRecord::group_count`]. With
    /// duplicate named groups (`(?<a>x)|(?<a>y)`) several groups have the same name.
    pub fn group_name(&self, i: usize) -> Option<&[u16]> {
        let n = self.names.as_ref()?.get(i.checked_sub(1)?)?;
        n.as_deref()
    }
}

impl<'s> Cx<'s> {
    /// RegExpAlloc + RegExpInitialize (§22.2.3.1, §22.2.3.3): a new RegExp object with
    /// prototype `proto` (an object or null; the RegExp constructor passes the result of
    /// [`Cx::get_prototype_from_constructor`]), pattern `pattern` and flags `flags`, its
    /// program compiled now. SyntaxError for bad flags or a pattern that does not compile.
    /// Panics if `proto` is not an object or null.
    pub fn regexp_create(
        &mut self,
        proto: impl Into<Local<'s>>,
        pattern: impl Into<Local<'s, JsString>>,
        flags: impl Into<Local<'s, JsString>>,
    ) -> JsResult<Local<'s, JsObject>> {
        let p = proto.into().bits();
        assert!(
            p == NULL || kinds::is_object(p),
            "a prototype is an object or null"
        );
        let (pattern, flags) = (pattern.into().bits(), flags.into().bits());
        let o = regexp::create(self.inner(), p, pattern, flags)?;
        Ok(Self::local(o))
    }

    /// The first match of the RegExp object `re` in `s` at or after code unit `index` (a
    /// sticky RegExp: only at `index`), or `None` (also when `index` > the length): the
    /// matcher step of RegExpBuiltinExec (§22.2.7.2). It reads and writes no property
    /// (`lastIndex` is the caller's). TypeError if `re` is not a RegExp object.
    pub fn regexp_exec(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        index: usize,
    ) -> JsResult<Option<MatchRecord>> {
        let (re, s) = (re.into().bits(), s.into().bits());
        let m = regexp::exec(self.inner(), re, s, index)?;
        Ok(m.map(|(captures, names)| MatchRecord { captures, names }))
    }

    /// The slot steps of RegExpInitialize (§22.2.3.3) on the existing RegExp object `re`, for
    /// Annex B `RegExp.prototype.compile` (B.2.4.1): the strings `pattern` and `flags` (the
    /// caller ran ToString) give `[[OriginalSource]]`, `[[OriginalFlags]]`,
    /// `[[RegExpRecord]]` and a new `[[RegExpMatcher]]`. The flags and the pattern are
    /// checked first: a SyntaxError leaves `re` as it was. No `lastIndex` step (the caller
    /// runs `Set(re, "lastIndex", 0, true)`). TypeError if `re` is not a RegExp object.
    pub fn regexp_initialize(
        &mut self,
        re: impl Into<Local<'s>>,
        pattern: impl Into<Local<'s, JsString>>,
        flags: impl Into<Local<'s, JsString>>,
    ) -> JsResult<()> {
        let re = re.into().bits();
        let (pattern, flags) = (pattern.into().bits(), flags.into().bits());
        regexp::initialize(self.inner(), re, pattern, flags)
    }

    /// Whether `re` is a RegExp object made in the current realm (`[[Realm]]`) with
    /// `[[LegacyFeaturesEnabled]]` true (Annex B legacy RegExp features): the receiver checks
    /// of `RegExp.prototype.compile`. False for any other value.
    pub fn regexp_legacy_features(&self, re: impl Into<Local<'s>>) -> bool {
        regexp::legacy_features(self.rt(), re.into().bits())
    }

    /// Sets `[[LegacyFeaturesEnabled]]` of the RegExp object `re` to false: RegExpAlloc
    /// (legacy proposal) when NewTarget is not the current realm's `%RegExp%` (a subclass).
    /// [`Cx::regexp_create`] makes it true. No effect on another value.
    pub fn regexp_disable_legacy_features(&mut self, re: impl Into<Local<'s>>) {
        regexp::disable_legacy_features(self.rt(), re.into().bits());
    }

    /// The legacy step of RegExpBuiltinExec (legacy proposal) after the match `m` of `re` in
    /// `s` (and after the `lastIndex` Set): in `re`'s realm, UpdateLegacyRegExpStaticProperties
    /// of the current `%RegExp%` when `re` has `[[LegacyFeaturesEnabled]]`, else
    /// InvalidateLegacyRegExpStaticProperties; in another realm nothing. No allocation, no JS.
    pub fn regexp_note_match(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        m: &MatchRecord,
    ) {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::note_match(self.rt(), re, s, &m.captures);
    }

    /// The legacy static value `which` of the current realm's `%RegExp%`
    /// (GetLegacyRegExpStaticProperty steps 3-5, after the caller's receiver check): 0
    /// `[[RegExpInput]]`, 1 `[[RegExpLastMatch]]`, 2 `[[RegExpLastParen]]`, 3
    /// `[[RegExpLeftContext]]`, 4 `[[RegExpRightContext]]`, 5 ... 13 `[[RegExpParen1]]` ...
    /// `[[RegExpParen9]]`. `None` when the value is the spec's `empty` (the caller throws a
    /// TypeError); the empty String before the first match. Panics if `which` > 13.
    pub fn regexp_legacy_static(&mut self, which: u32) -> JsResult<Option<Local<'s, JsString>>> {
        Ok(regexp::legacy_value(self.rt(), which).map(Self::local))
    }

    /// SetLegacyRegExpStaticProperty(%RegExp%, thisValue, `[[RegExpInput]]`, val) step 3,
    /// after the caller's receiver check and ToString: `[[RegExpInput]]` of the current
    /// realm's `%RegExp%` becomes `s`.
    pub fn regexp_set_legacy_input(&mut self, s: impl Into<Local<'s, JsString>>) {
        regexp::set_legacy_input(self.rt(), s.into().bits());
    }

    /// Whether `f` is the function object of the builtin `id` of the current realm (no
    /// allocation, no JS). False for a function of another realm, and in a realm after the
    /// first (the builtin table keeps the first realm's function objects only), so a fast path
    /// that tests this takes its spec steps there. The RegExp builtins test the exec fuse
    /// with it: `%RegExp.prototype%.exec` is still the builtin `exec` (MC-w14-18).
    pub fn is_builtin(&self, f: impl Into<Local<'s>>, id: BuiltinId) -> bool {
        let f = f.into().bits();
        kinds::is_function(f) && builtins::existing_function(self.rt(), id) == Some(f)
    }

    /// Whether `? ToString(? Get(rx, "flags"))` gives the flags of `rx`'s `[[OriginalFlags]]`
    /// (as bits: `regexp_exec`'s record) with no JS run and nothing observable, so a RegExp
    /// builtin may skip those Gets (M5-P3 RX0b): `rx` is a RegExp object with its initial
    /// shape (its only own property is `lastIndex`) whose `[[Prototype]]` is the current
    /// realm's `%RegExp.prototype%`, and there `flags`, `hasIndices`, `global`, `ignoreCase`,
    /// `multiline`, `dotAll`, `unicode`, `unicodeSets` and `sticky` are accessors whose
    /// getters are the builtins `getters` (in that order). The prototype check runs once and
    /// a kind-1 fuse (H31) keeps it until a structural change of the prototype chain; after
    /// that pop it is false for the life of the isolate. One `getters` list per isolate (a
    /// call with another list is false). False for any other value. GC point (the first
    /// call arms the fuse); no JS.
    pub fn regexp_has_initial_flags(
        &mut self,
        rx: impl Into<Local<'s>>,
        getters: &[BuiltinId; 9],
    ) -> bool {
        let rx = rx.into().bits();
        regexp::has_initial_flags(self.rt(), rx, getters)
    }

    /// Appends the code units `from..to` of the string `s` to `out`, read in place (a rope
    /// is flattened first): the subject reads of the RegExp builtins, which then keep no copy
    /// of the whole subject (M5-P3 RX0b). No JS. GC point (the flatten of a rope). Panics if
    /// `from > to` or `to` > the length of `s`.
    pub fn regexp_push_units(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        from: usize,
        to: usize,
        out: &mut Vec<u16>,
    ) {
        let flat = string::flatten(self.inner(), s.into().bits());
        match string::view(self.inner(), flat) {
            JsStr::Latin1(b) => out.extend(b[from..to].iter().map(|&u| u16::from(u))),
            JsStr::Utf16(w) => out.extend_from_slice(&w[from..to]),
        }
    }

    // ---- RX-GLUE-FAST (part 2): the glue between the RegExp builtins and the engine ----
    //
    // | Method | Spec | Errors |
    // |---|---|---|
    // | `well_known_symbol(w)` | the well-known symbol `w` (§6.1.5.1), the value of `Get(%Symbol%, name)` (a non-writable, non-configurable data property, §20.4.2) with no lookup | none |
    // | `regexp_last_index(r)` | `Get(r, "lastIndex")` of a RegExp object: its own data property (made with the object, not configurable), so no prototype is read and no JS runs | `None` if `r` is not a RegExp object or the fast paths are off |
    // | `regexp_set_last_index(r, v)` | `Set(r, "lastIndex", v, true)` when that own property is writable (OrdinarySet finds it first) | false if it did not store (the caller's Set throws) |
    // | `regexp_exec_is_builtin(r, id)` | whether `Get(r, "exec")` gives the builtin `id` of the current realm with no JS: only `lastIndex` own, the realm's `%RegExp.prototype%`, an own data `exec` there with that value (read each call: a value store pops no fuse) | none |
    // | `regexp_symbol_method(r, w)` | `Get(r, @@w)` for GetMethod (§7.3.11) of the String pattern methods, when `r` is such a RegExp and `@@w` is an own data property of that prototype: its value with no walk | `None`: the caller runs `Cx::get` |
    // | `regexp_match_array(s, m, indices)` | RegExpBuiltinExec steps 20-34 for a pattern with no named group: the result array with a cached shape and its fields stored in place | `None` if the pattern names a group or the fast paths are off |
    //
    // Each is a human fast path (FASTDIFF rows `regexp-literal`, `regexp-last-index`,
    // `regexp-method-get`, `regexp-result`): `Cx::set_human_fast_paths(false)` makes it answer
    // `None` or false, and the caller runs the spec steps.

    /// The well-known symbol `w` (§6.1.5.1 table 1): the isolate's symbol. It is the value of
    /// `Get(%Symbol%, name)` (a non-writable, non-configurable data property, §20.4.2), read
    /// with no property lookup and no key. No allocation, no JS.
    pub fn well_known_symbol(&self, w: WellKnownSymbol) -> Local<'s, JsSymbol> {
        Self::local(crate::symbol::well_known(self.rt(), w.0))
    }

    /// `Get(r, "lastIndex")` (§7.3.2) of the RegExp object `r`, with no property-name
    /// interning: its own `lastIndex` data property (a RegExp object always has one; it is
    /// not configurable), so the Get reads no prototype and runs no JS. `None` if `r` is not a
    /// RegExp object, or with the human fast paths off: the caller runs `Cx::get`. A GC point.
    pub fn regexp_last_index(&mut self, r: impl Into<Local<'s>>) -> Option<Local<'s>> {
        let r = r.into().bits();
        regexp::last_index(self.rt(), r).map(Self::local)
    }

    /// `Set(r, "lastIndex", v, true)` (§7.3.4) of the RegExp object `r` when its own
    /// `lastIndex` is writable: `v` is stored there, as OrdinarySet does. False, with nothing
    /// stored, if `r` is not a RegExp object, its `lastIndex` is not writable (frozen, or
    /// defined read-only), or the human fast paths are off: the caller runs `Cx::set`, which
    /// throws for a read-only one. A GC point.
    pub fn regexp_set_last_index(
        &mut self,
        r: impl Into<Local<'s>>,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let (r, v) = (r.into().bits(), v.into().bits());
        regexp::set_last_index(self.rt(), r, v)
    }

    /// Whether `Get(r, "exec")` (step 1 of RegExpExec, §22.2.7.1) gives the function object of
    /// the builtin `id` of the current realm with nothing observable: `r` is a RegExp object
    /// whose only own property is `lastIndex`, its `[[Prototype]]` is the current realm's
    /// `%RegExp.prototype%`, and there `exec` is an own data property holding that function.
    /// The prototype is read at each call (a value store pops no fuse). False otherwise, and
    /// with the human fast paths off. A GC point.
    pub fn regexp_exec_is_builtin(&mut self, r: impl Into<Local<'s>>, id: BuiltinId) -> bool {
        regexp::exec_is_builtin(self.rt(), r.into().bits(), id)
    }

    /// `Get(r, w)` (§7.3.2) of the well-known symbol `w` when it reads no own property and
    /// runs no JS: `r` is a RegExp object whose only own property is `lastIndex`, its
    /// `[[Prototype]]` is the current realm's `%RegExp.prototype%`, and there `w` is an own data
    /// property; its value (any value: the caller's GetMethod checks it). Read at each call.
    /// `None` otherwise, and with the human fast paths off: the caller runs `Cx::get`. No
    /// allocation, no JS.
    pub fn regexp_symbol_method(
        &self,
        r: impl Into<Local<'s>>,
        w: WellKnownSymbol,
    ) -> Option<Local<'s>> {
        regexp::symbol_method(self.rt(), r.into().bits(), w.0).map(Self::local)
    }

    /// The result array of RegExpBuiltinExec (§22.2.7.2 steps 20-34) for the match `m` in `s`
    /// when the pattern has no named group: an Array whose elements are the matched substring
    /// and each capture (a substring, or undefined), with `index`, `input`, `groups`
    /// (undefined) and, if `indices` is given (the d flag), `indices`, each a {w, e, c} data
    /// property, as the spec steps make them; the shape is cached and the fields are stored in
    /// place. `None`, with nothing made, if the pattern names a group, the human fast paths
    /// are off or no fast shape fits: the caller runs the spec steps. A GC point.
    pub fn regexp_match_array(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        m: &MatchRecord,
        indices: Option<Local<'s>>,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        if m.has_group_names() {
            return Ok(None);
        }
        let s = s.into().bits();
        let indices = indices.map(|v| v.bits());
        Ok(regexp::match_array(self.rt(), s, m.captures.words(), indices).map(Self::local))
    }
}

// ---- the last match: one receiver check, one span buffer -----------------------------------------
//
// ```text
// regexp_fast(rx, ids, use) -> Some(flags, lastIndex)   no property step of `use` runs JS
//   regexp_exec_last(rx, s, i) -> LastMatch             the spans stay in the VM
//     regexp_last_span(k), regexp_last_array(s)         read them (until the next exec or JS)
//   regexp_exec_batch(rx, s, i, out) -> Done | More(j)  up to 64 matches of a global loop
// regexp_fast -> None                                   the builtin runs the spec steps
// ```

/// The builtin ids that [`Cx::regexp_fast`] compares with (ep9_vm does not know them).
#[derive(Clone, Copy, Debug)]
pub struct RegExpIds {
    /// `RegExp.prototype.exec`.
    pub exec: BuiltinId,
    /// The getters `flags`, `hasIndices`, `global`, `ignoreCase`, `multiline`, `dotAll`,
    /// `unicode`, `unicodeSets` and `sticky` of %RegExp.prototype%, in this order (as
    /// [`Cx::regexp_has_initial_flags`]).
    pub flags: [BuiltinId; 9],
    /// The getter `RegExp[Symbol.species]`.
    pub species: BuiltinId,
    /// `RegExp.prototype[Symbol.match]`.
    pub match_: BuiltinId,
    /// `RegExp.prototype[Symbol.matchAll]`.
    pub match_all: BuiltinId,
    /// `RegExp.prototype[Symbol.replace]`.
    pub replace: BuiltinId,
    /// `RegExp.prototype[Symbol.search]`.
    pub search: BuiltinId,
    /// `RegExp.prototype[Symbol.split]`.
    pub split: BuiltinId,
}

/// The operation that asks [`Cx::regexp_fast`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegExpUse {
    /// RegExpBuiltinExec: `RegExp.prototype.exec` itself.
    Exec,
    /// `RegExp.prototype.test`: RegExpExec.
    Test,
    /// @@match, from `String.prototype.match` or itself.
    Match,
    /// @@matchAll.
    MatchAll,
    /// @@replace.
    Replace,
    /// @@search.
    Search,
    /// @@split.
    Split,
}

/// What [`Cx::regexp_fast`] read: the flags and `lastIndex` of the RegExp.
#[derive(Clone, Copy, Debug)]
pub struct RegExpFast {
    flags: u8,
    last_index: u32,
}

impl RegExpFast {
    /// The flag bits (d = bit 0, g, i, m, s, u, v, y = bit 7; the bits of `[[RegExpRecord]]`).
    pub fn flags(self) -> u8 {
        self.flags
    }

    /// The value of `lastIndex` (an int32, not negative).
    pub fn last_index(self) -> usize {
        self.last_index as usize
    }
}

/// A match of [`Cx::regexp_exec_last`]: the span of the whole match in UTF-16 code units; the
/// spans of the groups are in the VM ([`Cx::regexp_last_span`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastMatch {
    /// The first code unit.
    pub start: u32,
    /// One past the last code unit.
    pub end: u32,
    /// The number of capture groups of the pattern (not counting the whole match).
    pub groups: u32,
    /// True if a group of the pattern has a name.
    pub named: bool,
}

/// The matches of one [`Cx::regexp_exec_batch`], in order: Rust memory, no Value. Reuse one
/// value for all batches of a loop.
#[derive(Clone, Debug, Default)]
pub struct MatchBatch {
    /// `width` words per match: start and end of the whole match, then of each group; a
    /// negative word for a group that took no part.
    spans: Vec<i32>,
    width: usize,
    named: bool,
}

impl MatchBatch {
    /// An empty batch.
    pub const fn new() -> MatchBatch {
        MatchBatch {
            spans: Vec::new(),
            width: 2,
            named: false,
        }
    }

    /// The number of matches.
    pub fn len(&self) -> usize {
        self.spans.len() / self.width.max(2)
    }

    /// True if there is no match.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The number of capture groups of the pattern (0 for an empty batch).
    pub fn group_count(&self) -> usize {
        self.width.max(2) / 2 - 1
    }

    /// True if a group of the pattern has a name (false for an empty batch).
    pub fn named(&self) -> bool {
        self.named
    }

    /// The span of the whole match `m`. Panics if `m` >= [`MatchBatch::len`].
    #[inline]
    pub fn whole(&self, m: usize) -> (usize, usize) {
        let at = m * self.width;
        (self.spans[at] as usize, self.spans[at + 1] as usize)
    }

    /// The span of group `g` of match `m` (0 = the whole match), or `None` if it took no part
    /// or `g` > [`MatchBatch::group_count`]. Panics if `m` >= [`MatchBatch::len`].
    #[inline]
    pub fn get(&self, m: usize, g: usize) -> Option<(usize, usize)> {
        ep9_regexp::span_at(&self.spans[m * self.width..(m + 1) * self.width], g)
    }

    /// The spans of the last match, 2 words per group (empty for an empty batch).
    pub(crate) fn last_words(&self) -> &[i32] {
        &self.spans[self.spans.len().saturating_sub(self.width)..]
    }

    /// Adds the matches of `more`, of the same RegExp, after these.
    pub fn append(&mut self, more: &MatchBatch) {
        if !more.is_empty() {
            self.width = more.width;
            self.named = more.named;
            self.spans.extend_from_slice(&more.spans);
        }
    }

    /// The memory of the spans in bytes.
    pub fn bytes(&self) -> usize {
        size_of_val(&self.spans[..])
    }

    /// The matches and groups together: 1 + groups per match.
    #[inline]
    pub(crate) fn strings(&self) -> usize {
        self.spans.len() / 2
    }

    pub(crate) fn clear(&mut self) {
        self.spans.clear();
        self.width = 2;
        self.named = false;
    }

    /// Adds the match with the spans `regs` (2 words per group).
    #[inline]
    pub(crate) fn push(&mut self, regs: &[i32], named: bool) {
        self.width = regs.len();
        self.named = named;
        self.spans.extend_from_slice(regs);
    }
}

/// How a [`Cx::regexp_exec_batch`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchEnd {
    /// There is no further match.
    Done,
    /// The batch is full: the next one starts at this code unit (it can be past the end).
    More(usize),
}

impl<'s> Cx<'s> {
    /// Whether a RegExp builtin may skip every property step of the operation `u` on `rx`, and
    /// then the flags and `lastIndex` of `rx`. `Some` only if no step that reads a property can
    /// run JS or give another value:
    ///
    /// - always: `rx` is a RegExp object with the initial shape of the current realm (its one
    ///   own property is a writable `lastIndex`, its `[[Prototype]]` is `%RegExp.prototype%`)
    ///   and `lastIndex` is an int32 >= 0;
    /// - [`RegExpUse::Test`]: `exec` of the prototype is the builtin;
    /// - `Match`, `Replace`, `Search`: also the symbol method and the 9 flag getters;
    /// - `Split`, `MatchAll`: also `constructor` is `%RegExp%` with the builtin @@species getter.
    ///
    /// `None` also with the human fast paths off: the caller runs the spec steps. A later JS
    /// call can change each of these, so ask again after one. A GC point; no JS.
    pub fn regexp_fast(
        &mut self,
        rx: impl Into<Local<'s>>,
        ids: &RegExpIds,
        u: RegExpUse,
    ) -> Option<RegExpFast> {
        let rx = rx.into().bits();
        let (flags, last_index) = regexp::fast_receiver(self.rt(), rx, ids, u)?;
        Some(RegExpFast { flags, last_index })
    }

    /// [`Cx::regexp_exec`] with the spans kept in the VM, and the legacy step of
    /// [`Cx::regexp_note_match`] done: on a hit the static values of `%RegExp%` are written
    /// once. No read or write of `lastIndex`. The spans stay valid until the next exec or the
    /// next JS call. A GC point; the errors of `regexp_exec`.
    pub fn regexp_exec_last(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        index: usize,
    ) -> JsResult<Option<LastMatch>> {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::exec_last(self.inner(), re, s, index)
    }

    /// Span `i` of the last match of [`Cx::regexp_exec_last`] (0 = the whole match), or `None`
    /// if the group took no part or `i` > [`LastMatch::groups`]. No allocation, no JS.
    pub fn regexp_last_span(&self, i: usize) -> Option<(usize, usize)> {
        regexp::last_span(self.rt(), i)
    }

    /// The result array of RegExpBuiltinExec (§22.2.7.2 steps 20-34) for the last match of
    /// [`Cx::regexp_exec_last`], whose subject was `s`, with the `groups` object of a pattern
    /// with names. `None`, with nothing made, for a pattern with the `d` flag or with the human
    /// fast paths off: the caller runs [`Cx::regexp_exec`] at the same index (the same match)
    /// and the spec steps. A GC point; no JS.
    pub fn regexp_last_array(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        Ok(regexp::last_array(self.rt(), s.into().bits()).map(Self::local))
    }

    /// The matches of `re` in `s` from code unit `index` on, at most 64, for the global loops
    /// of @@match and @@replace: `out` is cleared, then holds the matches in order. After an
    /// empty match the next try is one unit later, with `u` or `v` one code point later
    /// (AdvanceStringIndex). A sticky pattern stops at its first miss. The legacy static values
    /// are those of the last match found. No read or write of `lastIndex`. On an error the
    /// matches found before it are in `out`. A GC point; the errors of [`Cx::regexp_exec`].
    pub fn regexp_exec_batch(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        index: usize,
        out: &mut MatchBatch,
    ) -> JsResult<BatchEnd> {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::exec_batch(self.inner(), re, s, index, out)
    }

    /// RegExp.prototype.test ( S ) (§22.2.6.16) with the this value `rx` and the argument `s` in one
    /// step: the receiver check of [`Cx::regexp_fast`], the matcher, `lastIndex` and the legacy
    /// step. `None`, with nothing done, if `rx` is no RegExp object that `regexp_fast` takes, `s`
    /// is an Object, a Symbol or a BigInt, or the matcher did not end: the caller runs the steps.
    /// `ids` is the one list of the builtin table: its answers are kept. A GC point; no JS.
    #[inline]
    pub fn regexp_test_direct(
        &mut self,
        rx: impl Into<Local<'s>>,
        s: impl Into<Local<'s>>,
        ids: &'static RegExpIds,
    ) -> Option<bool> {
        let (rx, s) = (rx.into().bits(), s.into().bits());
        regexp::test_direct(self.inner(), rx, s, ids)
    }

    /// `exec`, `match`, `search`, or `split` with no limit (`u`) of `rx` on `s` in one step, as
    /// [`Cx::regexp_test_direct`]: the result of the method. `None`, with nothing done, also for the
    /// array of one match of a pattern with the `d` flag or with one name for two groups, for an array
    /// from a text of a million units, and for another use. A GC point; no JS.
    #[inline]
    pub fn regexp_exec_direct(
        &mut self,
        rx: impl Into<Local<'s>>,
        s: impl Into<Local<'s>>,
        ids: &'static RegExpIds,
        u: RegExpUse,
    ) -> Option<Local<'s>> {
        let (rx, s) = (rx.into().bits(), s.into().bits());
        regexp::exec_direct(self.inner(), rx, s, ids, u).map(Self::local)
    }

    /// `s.split(rx, limit)` in one step with a `limit` of 1 or more, as [`Cx::regexp_exec_direct`].
    #[inline]
    pub fn regexp_split_direct(
        &mut self,
        rx: impl Into<Local<'s>>,
        s: impl Into<Local<'s>>,
        limit: u32,
        ids: &'static RegExpIds,
    ) -> Option<Local<'s>> {
        assert!(limit > 0, "a limit of 1 or more");
        let (rx, s) = (rx.into().bits(), s.into().bits());
        regexp::split_direct(self.inner(), rx, s, limit, ids).map(Self::local)
    }

    /// `s.matchAll(rx)` for a `rx` with the g flag in one step, as [`Cx::regexp_test_direct`]: a new
    /// RegExp String Iterator.
    #[inline]
    pub fn regexp_match_all_direct(
        &mut self,
        rx: impl Into<Local<'s>>,
        s: impl Into<Local<'s>>,
        ids: &'static RegExpIds,
    ) -> Option<Local<'s>> {
        let (rx, s) = (rx.into().bits(), s.into().bits());
        regexp::match_all_direct(self.inner(), rx, s, ids).map(Self::local)
    }

    /// `next` of a RegExp String Iterator in one step, as [`Cx::regexp_test_direct`]: the result object.
    /// `None`, with nothing done, also for an `it` that is no such iterator, or that runs already.
    #[inline]
    pub fn regexp_next_direct(
        &mut self,
        it: impl Into<Local<'s>>,
        ids: &'static RegExpIds,
    ) -> Option<Local<'s>> {
        regexp::next_direct(self.inner(), it.into().bits(), ids).map(Self::local)
    }

    /// `s.replace(rx, with)` in one step, as [`Cx::regexp_test_direct`], for a `with` that
    /// is no Object, Symbol or BigInt. `None`, with nothing done, also for a long `with` that has a
    /// `$`, or one that is not Latin-1. A GC point; no JS.
    #[inline]
    pub fn regexp_replace_direct(
        &mut self,
        rx: impl Into<Local<'s>>,
        s: impl Into<Local<'s>>,
        with: impl Into<Local<'s>>,
        ids: &'static RegExpIds,
    ) -> Option<Local<'s>> {
        let (rx, s, with) = (rx.into().bits(), s.into().bits(), with.into().bits());
        regexp::replace_direct(self.inner(), rx, s, with, ids).map(Self::local)
    }
}

// ---- results kept for the next time (`regexp/results.rs`) ------------------------------------------
//
// ```text
// replace(/x/g, f)  regexp_kept_matches ─ None ─> the matcher ─> regexp_keep_matches
//                     └─ Some(texts): the calls ─> regexp_kept_text, regexp_push_spliced
// split(sep)        split_kept, regexp_split_kept ─ None ─> the steps ─> split_keep, regexp_split_keep
// RegExp(p, f)      regexp_made_before ─ None ─> the steps ─> regexp_note_made
// ```
//
// Each `kept` and `before` method answers `None` with nothing done, and each `keep` and `note`
// method does nothing a script can see. They run no JS. With the human fast paths off all of
// them do nothing.

impl<'s> Cx<'s> {
    /// The matches that [`Cx::regexp_exec_batch`] gives for the global RegExp object `re` in `s`
    /// from code unit 0 on, all of them, if the VM kept them: they are in `out`, the legacy static
    /// values are those of the last one, and the answer holds the matched strings for
    /// [`Cx::regexp_kept_text`]. The answer is a hidden Array: give it to no script. The caller
    /// checked with [`Cx::regexp_fast`] that no step runs JS.
    pub fn regexp_kept_matches(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        out: &mut MatchBatch,
    ) -> Option<Local<'s, JsArray>> {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::results::kept_matches(self.rt(), re, s, out).map(Self::local)
    }

    /// Offers all matches `m` of the global `re` in `s` to the VM, which keeps them if `s` is a
    /// constant (an atom) and this pair came before: then the answer of
    /// [`Cx::regexp_kept_matches`]. A GC point.
    pub fn regexp_keep_matches(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        m: &MatchBatch,
    ) -> Option<Local<'s, JsArray>> {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::results::keep_matches(self.rt(), re, s, m).map(Self::local)
    }

    /// The string of group `g` (0 = the whole match) of match `m`, or undefined, from the hidden
    /// Array `texts` of a pattern with `groups` groups.
    #[inline]
    pub fn regexp_kept_text(
        &self,
        texts: Local<'s, JsArray>,
        groups: usize,
        m: usize,
        g: usize,
    ) -> Local<'s> {
        Self::local(regexp::results::text(texts.bits(), m * (1 + groups) + g))
    }

    /// A new Array of the substrings of `s` with the `spans`: what [`Cx::push_substrings`] makes of
    /// a new Array, with one allocation for the elements. No JS and no poll: the caller polls. A GC
    /// point. Panics on a span that is not inside `s`.
    pub fn new_substrings(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        spans: &[(u32, u32)],
    ) -> JsResult<Local<'s, JsArray>> {
        let s = s.into();
        if let Some(a) = regexp::results::substrings(self.rt(), s.bits(), spans) {
            return Ok(Self::local(a));
        }
        let a = self.new_array();
        self.push_substrings(a, s, spans)?;
        Ok(a)
    }

    /// A new Array of the first `n` code units of `s`, one string each, if `s` has at least `n`
    /// units and is a Latin-1 string. No JS and no poll: the caller polls. A GC point.
    pub fn single_units(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
        n: usize,
    ) -> Option<Local<'s, JsArray>> {
        regexp::results::single_units(self.rt(), s.into().bits(), n).map(Self::local)
    }

    /// `s.split(sep)` (§22.1.3.23) with no limit, as a new Array, if both are strings and the VM
    /// kept the pieces. A GC point.
    #[inline]
    pub fn split_kept(
        &mut self,
        s: impl Into<Local<'s>>,
        sep: impl Into<Local<'s>>,
    ) -> Option<Local<'s, JsArray>> {
        let (s, sep) = (s.into().bits(), sep.into().bits());
        regexp::results::kept_split(self.rt(), s, sep).map(Self::local)
    }

    /// Offers the result `a` of `s.split(sep)` with no limit, which no script has seen, for
    /// [`Cx::split_kept`]. A GC point.
    pub fn split_keep(
        &mut self,
        s: impl Into<Local<'s>>,
        sep: impl Into<Local<'s>>,
        a: impl Into<Local<'s>>,
    ) {
        let (s, sep, a) = (s.into().bits(), sep.into().bits(), a.into().bits());
        if kinds::is_array(a) {
            regexp::results::keep_split(self.rt(), s, sep, a);
        }
    }

    /// The result of @@split (§22.2.6.14) of `re` on `s` with no limit, as a new Array, if the VM
    /// kept the pieces; the legacy static values are those of the last match that the steps note.
    /// The caller checked with [`Cx::regexp_fast`] that no step runs JS. A GC point.
    pub fn regexp_split_kept(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
    ) -> Option<Local<'s, JsArray>> {
        let (re, s) = (re.into().bits(), s.into().bits());
        regexp::results::kept_regexp_split(self.rt(), re, s).map(Self::local)
    }

    /// Offers the result `a` of @@split of `re` on `s` with no limit, which no script has seen, for
    /// [`Cx::regexp_split_kept`]. `noted`: the steps noted a match, and no other match since. A GC
    /// point.
    pub fn regexp_split_keep(
        &mut self,
        re: impl Into<Local<'s>>,
        s: impl Into<Local<'s, JsString>>,
        a: impl Into<Local<'s>>,
        noted: bool,
    ) {
        let (re, s, a) = (re.into().bits(), s.into().bits(), a.into().bits());
        if kinds::is_array(a) {
            regexp::results::keep_regexp_split(self.rt(), re, s, a, noted);
        }
    }

    /// Appends to `out` what stands in the result of a replace for `s` from code unit `from` to the
    /// end of the last span: before each span of `spans` (in order, none starts before the end of the
    /// one before it, the first not before `from`) the units of `s`, and `with[i]` for span `i`.
    /// RangeError "Invalid string length" past the length limit. One poll unit per 512 code units;
    /// no JS. A GC point.
    pub fn regexp_push_spliced(
        &mut self,
        out: &mut JsonText,
        s: impl Into<Local<'s, JsString>>,
        from: usize,
        spans: &[(u32, u32)],
        with: &[Local<'s, JsString>],
    ) -> JsResult<()> {
        assert_eq!(spans.len(), with.len());
        // GC points: the strings live in this frame and in `with`; each holds its flat form.
        let s = string::flatten(self.inner(), s.into().bits());
        let (mut add, mut last) = (0, from);
        for (&(from, to), w) in spans.iter().zip(with) {
            string::flatten(self.inner(), w.bits());
            add += from as usize - last + string::str_len(w.bits());
            last = to as usize;
        }
        if add > string::MAX_STRING_LENGTH.saturating_sub(out.len()) {
            return Err(self.throw_range_error("Invalid string length"));
        }
        for _ in 0..add >> 9 {
            self.poll_interrupt()?;
        }
        let mut last = from;
        for (&(from, to), w) in spans.iter().zip(with) {
            match string::view(self.inner(), s) {
                JsStr::Latin1(b) => out.push_ascii(&b[last..from as usize]),
                JsStr::Utf16(u) => out.push_units(&u[last..from as usize]),
            }
            string::json_push(w.bits(), out);
            last = to as usize;
        }
        Ok(())
    }

    /// The steps of the RegExp constructor (§22.2.4.1) for the constructor `ctor` (NewTarget, or
    /// the active function), the pattern `p` and the flags `f`, if `ctor` is the %RegExp% of the
    /// current realm, `p` a string, `f` undefined or a constant string, and
    /// [`Cx::regexp_note_made`] noted an object of this realm with the same text and flags. Then no
    /// step runs JS or throws. A GC point.
    pub fn regexp_made_before(
        &mut self,
        ctor: impl Into<Local<'s>>,
        p: impl Into<Local<'s>>,
        f: impl Into<Local<'s>>,
    ) -> Option<Local<'s, JsObject>> {
        let (ctor, p, f) = (ctor.into().bits(), p.into().bits(), f.into().bits());
        regexp::results::made_before(self.rt(), ctor, p, f).map(Self::local)
    }

    /// Notes that the last [`Cx::regexp_create`] made `re` for the pattern `p` and the flags `f` (the
    /// arguments before ToString), before anything changes `re`. Not for a program that it compiled: a
    /// new pattern seldom comes again. A GC point.
    pub fn regexp_note_made(
        &mut self,
        p: impl Into<Local<'s>>,
        f: impl Into<Local<'s>>,
        re: Local<'s, JsObject>,
    ) {
        let (p, f) = (p.into().bits(), f.into().bits());
        regexp::results::note_made(self.rt(), p, f, re.bits());
    }
}
