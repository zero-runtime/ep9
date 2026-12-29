//! Intl.Segmenter (ECMA-402 §19; block 36): `%Intl.Segmenter%`, `%Intl.Segmenter.prototype%`,
//! `%IntlSegmentsPrototype%` and `%IntlSegmentIteratorPrototype%`, a module of the lazy group
//! "Intl" (INTL-I1-D8): its properties target only `%Intl%` and its own intrinsics.
//!
//! ```text
//! Intl.Segmenter {w, c}        %Intl.Segmenter%  prototype {}, supportedLocalesOf
//! Intl.Segmenter.prototype     %Intl.Segmenter.prototype%  constructor {w, c},
//!                                resolvedOptions {w, c}, segment {w, c},
//!                                [@@toStringTag] "Intl.Segmenter" {c}
//! (no global path)            %IntlSegmentsPrototype%  containing {w, c},
//!                                [@@iterator] {w, c}
//! (no global path)            %IntlSegmentIteratorPrototype%  [[Prototype]] %IteratorPrototype%,
//!                                next {w, c}, [@@toStringTag] "Segmenter String Iterator" {c}
//! slots:
//!   IntlSegmenter        0 [[Locale]] (a String), 1 [[SegmenterGranularity]] (an int32),
//!                        2 cache index (an int32 index into the thread-local handle cache)
//!   IntlSegments         0 [[SegmentsSegmenter]], 1 [[SegmentsString]], 2 the boundary table
//!   IntlSegmentIterator  0 [[IteratingSegmenter]], 1 [[IteratedString]],
//!                        2 [[IteratedStringNextSegmentCodeUnitIndex]] (an int32),
//!                        3 the boundary table, 4 the table position of the next segment,
//!                        5 [[SegmenterGranularity]] (an int32), 6 segment data template,
//!                        7 template realm %Object.prototype%
//! segment(s) ─ Segments ─ containing(n) ─┐
//!                 └ [@@iterator] ─ next() ┴ boundary table (made at the first use):
//!     slot-cached Rc<WordSegmenter | SentenceSegmenter> (grapheme: the static one)
//!     ─ segment_latin1 / segment_utf16 ─ packed JsString (u8 for len < 128, u16 for
//!       len < 32768) or internal Array via LateArray (len >= 32768): end << 1 | isWordLike
//! ```
//!
//! ICU4X: `icu_segmenter` with the dictionary for the complex scripts (no LSTM, no `auto`;
//! dep-guards check 26). No ICU4X object is in a slot (INTL-I1-D7, plan rule 8): a slot holds
//! the string and the boundary table, both GC values, so the GC keeps the string of a live
//! Segments or Segment Iterator object.
//!
//! The boundary table holds the end of each segment of the whole string, as FindBoundary
//! (19.8.1) finds them: an ICU4X iterator starts at the start of the string, and a complex
//! script run (Thai, Japanese) is segmented as one run. One pass makes the whole table, so a
//! full iteration is linear and `containing` is a binary search. The table is 8 bytes per
//! segment in the GC heap (a known cost: V8 and SpiderMonkey keep an ICU break iterator per
//! object instead, which rule 8 does not allow here).
//!
//! Interrupt polls while the table is made: the copy of the code units (one budget unit per
//! [`POLL_UNITS`]), the scan (after each boundary, 1 + segment length / [`POLL_UNITS`]
//! units) and the store loop (one per entry). The ICU4X work for one segment does not poll
//! ([`segment_ends`]).
//!
//! Ids are append-only: definition `i` of [`DEFS`] is `BuiltinId::new(BLOCK, i)`, pinned by
//! `crates/ep9_builtins/tests/golden/ids-segmenter.txt`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ep9_vm::{
    Args, Atom, BuiltinDef, BuiltinModule, ConstValue, Cx, FlatStr, IntrinsicDef, IntrinsicId,
    IntrinsicValue, JsObject, JsResult, JsStr, JsString, Local, ObjectClass, ObjectProps,
    PropAttrs, PropDef, PropKey, WellKnownSymbol,
};
use icu_locale_core::LanguageIdentifier;
use icu_segmenter::options::{SentenceBreakOptions, WordBreakInvariantOptions, WordBreakOptions};
use icu_segmenter::{GraphemeClusterSegmenter, SentenceSegmenter, WordSegmenter};

use crate::cache::{self, Service};
use crate::intl;
use crate::options::{POLL_UNITS, get_locale_matcher, get_options_object, get_string_option};
use crate::resolve;
use crate::tag;

/// This module's block of builtin ids.
pub const BLOCK: u8 = 36;

/// The class of an Intl.Segmenter object.
pub const CLASS: ObjectClass = ObjectClass::IntlSegmenter;

/// Slot 0: `[[Locale]]`, the resolved locale (a String).
pub const SLOT_LOCALE: usize = 0;
/// Slot 1: `[[SegmenterGranularity]]`, a [`Granularity`] as an int32.
pub const SLOT_GRANULARITY: usize = 1;
/// Slot 2: index into the thread-local Segmenter handle cache (an int32; undefined until cached).
const SLOT_CACHE_IDX: usize = 2;
/// The slot count of an Intl.Segmenter object.
pub const SLOTS: usize = 3;

/// The slots of a Segments object (ObjectClass::IntlSegments, 19.5).
mod segments_slot {
    /// `[[SegmentsSegmenter]]`: the Intl.Segmenter object.
    pub const SEGMENTER: usize = 0;
    /// `[[SegmentsString]]`: the String.
    pub const STRING: usize = 1;
    /// The boundary table (undefined until the first `containing`: packed `JsString` for
    /// `len < 32768`, else an internal `JsArray`).
    pub const TABLE: usize = 2;
    /// The slot count.
    pub const COUNT: usize = 3;
}

/// The slots of a Segment Iterator object (ObjectClass::IntlSegmentIterator, 19.6).
mod iterator_slot {
    /// `[[IteratingSegmenter]]`: the Intl.Segmenter object.
    pub const SEGMENTER: usize = 0;
    /// `[[IteratedString]]`: the String.
    pub const STRING: usize = 1;
    /// `[[IteratedStringNextSegmentCodeUnitIndex]]`: an int32.
    pub const NEXT_INDEX: usize = 2;
    /// The boundary table (undefined until the first `next`, unless the Segments object had
    /// one: packed `JsString` for `len < 32768`, else an internal `JsArray`).
    pub const TABLE: usize = 3;
    /// The index in the table of the segment that starts at the next index (an int32).
    pub const POSITION: usize = 4;
    /// `[[SegmenterGranularity]]` copied once from the segmenter (an int32: 0/1/2).
    pub const GRANULARITY: usize = 5;
    /// Realm-scoped segment data object template (`{ segment, index, input [, isWordLike] }`).
    pub const TEMPLATE: usize = 6;
    /// `%Object.prototype%` of the realm `TEMPLATE` belongs to (for cross-realm validation).
    pub const REALM_PROTO: usize = 7;
    /// The slot count.
    pub const COUNT: usize = 8;
}

/// Definition indices.
mod def {
    pub const SUPPORTED_LOCALES_OF: u16 = 1;
    pub const RESOLVED_OPTIONS: u16 = 2;
    pub const SEGMENT: u16 = 3;
    pub const CONTAINING: u16 = 4;
    pub const SEGMENTS_ITERATOR: u16 = 5;
    pub const NEXT: u16 = 6;
}

/// The builtin functions, in id order (append-only).
pub const DEFS: &[BuiltinDef] = &[
    BuiltinDef::constructor("Segmenter", 0, constructor), // 0 (19.1.1)
    BuiltinDef::method("supportedLocalesOf", 1, supported_locales_of), // 1 (19.2.2)
    BuiltinDef::method("resolvedOptions", 0, resolved_options), // 2 (19.3.2)
    BuiltinDef::method("segment", 1, segment),            // 3 (19.3.3)
    BuiltinDef::method("containing", 1, containing),      // 4 (19.5.2.1)
    BuiltinDef::method("[Symbol.iterator]", 0, segments_iterator), // 5 (19.5.2.2)
    BuiltinDef::method("next", 0, next),                  // 6 (19.6.2.1)
];

/// The intrinsics this module makes.
pub const INTRINSICS: &[IntrinsicDef] = &[
    IntrinsicDef {
        id: IntrinsicId::IntlSegmenter,
        value: IntrinsicValue::Builtin(0),
    },
    IntrinsicDef {
        id: IntrinsicId::IntlSegmenterPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::ObjectPrototype),
        },
    },
    IntrinsicDef {
        id: IntrinsicId::IntlSegmentsPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::ObjectPrototype),
        },
    },
    IntrinsicDef {
        id: IntrinsicId::IntlSegmentIteratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::IteratorPrototype),
        },
    },
];

/// The properties this module adds, per object.
pub const PROPS: &[ObjectProps] = &[
    ObjectProps {
        target: IntrinsicId::IntlSegmenter,
        props: &[
            PropDef::intrinsic(
                PropKey::Atom(Atom::Prototype),
                IntrinsicId::IntlSegmenterPrototype,
                PropAttrs::NONE,
            ),
            PropDef::method(
                PropKey::Str("supportedLocalesOf"),
                def::SUPPORTED_LOCALES_OF,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::IntlSegmenterPrototype,
        props: &[
            PropDef::intrinsic(
                PropKey::Atom(Atom::Constructor),
                IntrinsicId::IntlSegmenter,
                PropAttrs::METHOD,
            ),
            // The key order of V8 (node): resolvedOptions, then segment.
            PropDef::method(PropKey::Str("resolvedOptions"), def::RESOLVED_OPTIONS),
            PropDef::method(PropKey::Str("segment"), def::SEGMENT),
            // Intl.Segmenter.prototype [ @@toStringTag ] ({c}, 19.3.4).
            PropDef::constant(
                PropKey::Symbol(WellKnownSymbol::TO_STRING_TAG),
                ConstValue::Str("Intl.Segmenter"),
                PropAttrs::CONFIGURABLE,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::IntlSegmentsPrototype,
        props: &[
            PropDef::method(PropKey::Str("containing"), def::CONTAINING),
            PropDef::method(
                PropKey::Symbol(WellKnownSymbol::ITERATOR),
                def::SEGMENTS_ITERATOR,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::IntlSegmentIteratorPrototype,
        props: &[
            PropDef::method(PropKey::Str("next"), def::NEXT),
            // %IntlSegmentIteratorPrototype% [ @@toStringTag ] ({c}, 19.6.2.2).
            PropDef::constant(
                PropKey::Symbol(WellKnownSymbol::TO_STRING_TAG),
                ConstValue::Str("Segmenter String Iterator"),
                PropAttrs::CONFIGURABLE,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Intl,
        props: &[PropDef::intrinsic(
            PropKey::Str("Segmenter"),
            IntrinsicId::IntlSegmenter,
            PropAttrs::METHOD,
        )],
    },
];

/// The module.
pub const MODULE: BuiltinModule = BuiltinModule {
    name: "segmenter",
    block: BLOCK,
    defs: DEFS,
    intrinsics: INTRINSICS,
    props: PROPS,
};

// ---- the segmentation -------------------------------------------------------------------------

/// `[[SegmenterGranularity]]` (Table 19 of §19.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Granularity {
    /// "grapheme": extended grapheme clusters (UAX #29).
    Grapheme,
    /// "word": words (UAX #29, the dictionary for the complex scripts).
    Word,
    /// "sentence": sentences (UAX #29).
    Sentence,
}

/// The granularity names, in [`Granularity`] order.
const GRANULARITIES: [&str; 3] = ["grapheme", "word", "sentence"];

impl Granularity {
    /// The value of an int32 slot (0 is "grapheme").
    fn from_slot(v: i32) -> Granularity {
        match v {
            1 => Granularity::Word,
            2 => Granularity::Sentence,
            _ => Granularity::Grapheme,
        }
    }

    /// The option name.
    pub fn name(self) -> &'static str {
        GRANULARITIES[self as usize]
    }
}

/// The ICU4X content locale of `data_locale` (none if ICU4X cannot read it).
fn content_locale(data_locale: &str) -> Option<LanguageIdentifier> {
    LanguageIdentifier::try_from_str(data_locale).ok()
}

/// The cached ICU4X word segmenter of `data_locale` (dictionary for the complex scripts).
fn word_segmenter(data_locale: &str) -> Option<Rc<WordSegmenter>> {
    cache::get_or_make(
        Service::Segmenter,
        data_locale,
        Granularity::Word as u64,
        || {
            let langid = content_locale(data_locale);
            let mut o = WordBreakOptions::default();
            o.content_locale = langid.as_ref();
            WordSegmenter::try_new_dictionary(o).ok().or_else(|| {
                Some(
                    WordSegmenter::new_dictionary(WordBreakInvariantOptions::default())
                        .static_to_owned(),
                )
            })
        },
    )
}

/// The cached ICU4X sentence segmenter of `data_locale` (the locale tailoring, if the data
/// has one: "el" ends a sentence at ';').
fn sentence_segmenter(data_locale: &str) -> Option<Rc<SentenceSegmenter>> {
    cache::get_or_make(
        Service::Segmenter,
        data_locale,
        Granularity::Sentence as u64,
        || {
            let langid = content_locale(data_locale);
            let mut o = SentenceBreakOptions::default();
            o.content_locale = langid.as_ref();
            SentenceSegmenter::try_new(o)
                .ok()
                .or_else(|| Some(SentenceSegmenter::new(Default::default()).static_to_owned()))
        },
    )
}

/// The boundary table of `units` for `data_locale` and `granularity`: for each segment of the
/// string in order, `end << 1 | isWordLike`, where `end` is the code unit index after the
/// segment (the last one is the length) and `isWordLike` is 1 for a word-like segment of the
/// granularity "word" (a letter, number or ideograph segment; ICU4X `WordType` not `None`).
/// An empty string has no segment. Every end is below 2^29 (the string length limit), so
/// each entry fits an int32.
///
/// The ICU4X iterator is lazy: after each boundary, `poll(n)` gets the work of that segment,
/// `n` = 1 + its length / [`POLL_UNITS`] budget units. A `false` from `poll` stops the scan
/// (`None`). The ICU4X work for one segment does not poll: one grapheme, word or sentence,
/// or one complex-script run (Thai, Japanese: the dictionary segments the run in one step).
/// It is linear in its length, at most the string length limit ((1 << 29) - 24 code units).
pub fn segment_ends(
    data_locale: &str,
    granularity: Granularity,
    units: &[u16],
    poll: &mut dyn FnMut(usize) -> bool,
) -> Option<Vec<u32>> {
    let mut ends: Vec<u32> = Vec::new();
    let mut start = 0;
    let mut push = |end: usize, word_like: bool| {
        if end > 0 {
            ends.push((end as u32) << 1 | u32::from(word_like));
        }
        let n = 1 + (end - start) / POLL_UNITS;
        start = end;
        poll(n)
    };
    // Each step of an ICU4X iterator runs to the next boundary with no poll, so a long
    // segment is one call (H23 gap, route INTL-H23-POLL-TEXT).
    match granularity {
        Granularity::Grapheme => {
            for end in GraphemeClusterSegmenter::new().segment_utf16(units) {
                if !push(end, false) {
                    return None;
                }
            }
        }
        Granularity::Word => match word_segmenter(data_locale) {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_utf16(units).iter_with_word_type() {
                    if !push(end, t.is_word_like()) {
                        return None;
                    }
                }
            }
            None => {
                if !push(units.len(), false) {
                    return None;
                }
            }
        },
        Granularity::Sentence => match sentence_segmenter(data_locale) {
            Some(s) => {
                for end in s.as_borrowed().segment_utf16(units) {
                    if !push(end, false) {
                        return None;
                    }
                }
            }
            None => {
                if !push(units.len(), false) {
                    return None;
                }
            }
        },
    }
    Some(ends)
}

/// Latin-1 counterpart of [`segment_ends`]: segments a Latin-1 byte slice directly using
/// ICU4X's `segment_latin1` (skipping UTF-16 widening and complex-script dictionary dispatch).
pub fn segment_ends_latin1(
    data_locale: &str,
    granularity: Granularity,
    bytes: &[u8],
    poll: &mut dyn FnMut(usize) -> bool,
) -> Option<Vec<u32>> {
    let mut ends: Vec<u32> = Vec::new();
    let mut start = 0;
    let mut push = |end: usize, word_like: bool| {
        if end > 0 {
            ends.push((end as u32) << 1 | u32::from(word_like));
        }
        let n = 1 + (end - start) / POLL_UNITS;
        start = end;
        poll(n)
    };
    match granularity {
        Granularity::Grapheme => {
            for end in GraphemeClusterSegmenter::new().segment_latin1(bytes) {
                if !push(end, false) {
                    return None;
                }
            }
        }
        Granularity::Word => match word_segmenter(data_locale) {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_latin1(bytes).iter_with_word_type() {
                    if !push(end, t.is_word_like()) {
                        return None;
                    }
                }
            }
            None => {
                if !push(bytes.len(), false) {
                    return None;
                }
            }
        },
        Granularity::Sentence => match sentence_segmenter(data_locale) {
            Some(s) => {
                for end in s.as_borrowed().segment_latin1(bytes) {
                    if !push(end, false) {
                        return None;
                    }
                }
            }
            None => {
                if !push(bytes.len(), false) {
                    return None;
                }
            }
        },
    }
    Some(ends)
}

// ---- slot-indexed handle cache & packed boundary tables ---------------------------------------

/// Number of entries in the thread-local Segmenter handle cache.
const SEG_CACHE_CAP: usize = 32;

/// String length below which `(end << 1) | word_like` fits in `u8` (max `127 * 2 + 1 = 255`).
const PACKED_U8_LIMIT: usize = 128;
/// String length below which `(end << 1) | word_like` fits in `u16` (max `32767 * 2 + 1 = 65535`).
const PACKED_U16_LIMIT: usize = 32_768;

/// Pre-resolved Segmenter handle cached by slot index in `SLOT_CACHE_IDX`.
struct CachedSeg {
    granularity: Granularity,
    locale: String,
    word: Option<Rc<WordSegmenter>>,
    sentence: Option<Rc<SentenceSegmenter>>,
}

impl CachedSeg {
    fn new(locale: String, granularity: Granularity) -> CachedSeg {
        let (word, sentence) = match granularity {
            Granularity::Grapheme => (None, None),
            Granularity::Word => {
                let data_locale = tag::remove_unicode_extension(&locale);
                (word_segmenter(&data_locale), None)
            }
            Granularity::Sentence => {
                let data_locale = tag::remove_unicode_extension(&locale);
                (None, sentence_segmenter(&data_locale))
            }
        };
        CachedSeg {
            granularity,
            locale,
            word,
            sentence,
        }
    }
}

struct SegCache {
    entries: [Option<Rc<CachedSeg>>; SEG_CACHE_CAP],
    next: usize,
}

impl SegCache {
    const fn new() -> SegCache {
        SegCache {
            entries: [const { None }; SEG_CACHE_CAP],
            next: 0,
        }
    }
}

thread_local! {
    /// Slot-indexed cache of Segmenter handles (32 entries, zero-alloc hit validation).
    static SEG_CACHE: RefCell<SegCache> = const { RefCell::new(SegCache::new()) };
    /// Reusable packed boundary buffer for strings shorter than 128 code units.
    static SEG_BUF_U8: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    /// Reusable packed boundary buffer for strings shorter than 32,768 code units.
    static SEG_BUF_U16: Cell<Vec<u16>> = const { Cell::new(Vec::new()) };
}

/// Unpolled segmentation of a short (`len <= POLL_UNITS`) Latin-1 slice using `seg`.
fn segment_cached_latin1_unpolled(
    seg: &CachedSeg,
    bytes: &[u8],
    mut emit: impl FnMut(usize, bool),
) {
    match seg.granularity {
        // In UAX #29, every Latin-1 byte (0x00..=0xFF) is its own grapheme cluster except
        // CR + LF (0x0D 0x0A, GB3). Verified exhaustively against ICU4X for all 65,536 pairs.
        Granularity::Grapheme => {
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                emit(i, false);
            }
        }
        Granularity::Word => match &seg.word {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_latin1(bytes).iter_with_word_type() {
                    if end > 0 {
                        emit(end, t.is_word_like());
                    }
                }
            }
            None => {
                if !bytes.is_empty() {
                    emit(bytes.len(), false);
                }
            }
        },
        Granularity::Sentence => match &seg.sentence {
            Some(s) => {
                for end in s.as_borrowed().segment_latin1(bytes) {
                    if end > 0 {
                        emit(end, false);
                    }
                }
            }
            None => {
                if !bytes.is_empty() {
                    emit(bytes.len(), false);
                }
            }
        },
    }
}

/// Unpolled segmentation of a short (`len <= POLL_UNITS`) UTF-16 slice using `seg`.
fn segment_cached_utf16_unpolled(
    seg: &CachedSeg,
    units: &[u16],
    mut emit: impl FnMut(usize, bool),
) {
    match seg.granularity {
        Granularity::Grapheme => {
            for end in GraphemeClusterSegmenter::new().segment_utf16(units) {
                if end > 0 {
                    emit(end, false);
                }
            }
        }
        Granularity::Word => match &seg.word {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_utf16(units).iter_with_word_type() {
                    if end > 0 {
                        emit(end, t.is_word_like());
                    }
                }
            }
            None => {
                if !units.is_empty() {
                    emit(units.len(), false);
                }
            }
        },
        Granularity::Sentence => match &seg.sentence {
            Some(s) => {
                for end in s.as_borrowed().segment_utf16(units) {
                    if end > 0 {
                        emit(end, false);
                    }
                }
            }
            None => {
                if !units.is_empty() {
                    emit(units.len(), false);
                }
            }
        },
    }
}

/// Polled segmentation of a Latin-1 slice (`len > POLL_UNITS`) using `seg`.
fn segment_cached_latin1_polled(
    seg: &CachedSeg,
    bytes: &[u8],
    emit: &mut dyn FnMut(usize, bool),
    poll: &mut dyn FnMut(usize) -> bool,
) -> bool {
    let mut start = 0;
    let mut push = |end: usize, word_like: bool| {
        if end > 0 {
            emit(end, word_like);
        }
        let n = 1 + (end - start) / POLL_UNITS;
        start = end;
        poll(n)
    };
    match seg.granularity {
        Granularity::Grapheme => {
            if !push(0, false) {
                return false;
            }
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                if !push(i, false) {
                    return false;
                }
            }
        }
        Granularity::Word => match &seg.word {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_latin1(bytes).iter_with_word_type() {
                    if !push(end, t.is_word_like()) {
                        return false;
                    }
                }
            }
            None => {
                if !push(bytes.len(), false) {
                    return false;
                }
            }
        },
        Granularity::Sentence => match &seg.sentence {
            Some(s) => {
                for end in s.as_borrowed().segment_latin1(bytes) {
                    if !push(end, false) {
                        return false;
                    }
                }
            }
            None => {
                if !push(bytes.len(), false) {
                    return false;
                }
            }
        },
    }
    true
}

/// Polled segmentation of a UTF-16 slice (`len > POLL_UNITS`) using `seg`.
fn segment_cached_utf16_polled(
    seg: &CachedSeg,
    units: &[u16],
    emit: &mut dyn FnMut(usize, bool),
    poll: &mut dyn FnMut(usize) -> bool,
) -> bool {
    let mut start = 0;
    let mut push = |end: usize, word_like: bool| {
        if end > 0 {
            emit(end, word_like);
        }
        let n = 1 + (end - start) / POLL_UNITS;
        start = end;
        poll(n)
    };
    match seg.granularity {
        Granularity::Grapheme => {
            for end in GraphemeClusterSegmenter::new().segment_utf16(units) {
                if !push(end, false) {
                    return false;
                }
            }
        }
        Granularity::Word => match &seg.word {
            Some(s) => {
                for (end, t) in s.as_borrowed().segment_utf16(units).iter_with_word_type() {
                    if !push(end, t.is_word_like()) {
                        return false;
                    }
                }
            }
            None => {
                if !push(units.len(), false) {
                    return false;
                }
            }
        },
        Granularity::Sentence => match &seg.sentence {
            Some(s) => {
                for end in s.as_borrowed().segment_utf16(units) {
                    if !push(end, false) {
                        return false;
                    }
                }
            }
            None => {
                if !push(units.len(), false) {
                    return false;
                }
            }
        },
    }
    true
}

/// Copies a flat Latin-1 string out into a `Vec<u8>` with H23 interrupt polling every
/// [`POLL_UNITS`] bytes.
fn copy_latin1_polled<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, FlatStr>,
    len: usize,
) -> JsResult<Vec<u8>> {
    let mut out = Vec::with_capacity(len);
    loop {
        let end = len.min(out.len() + POLL_UNITS);
        match cx.json_units(flat) {
            JsStr::Latin1(t) => out.extend_from_slice(&t[out.len()..end]),
            JsStr::Utf16(_) => unreachable!("checked Latin1 before copy"),
        }
        if end == len {
            return Ok(out);
        }
        cx.poll_interrupt()?;
    }
}

/// Copies a flat UTF-16 string out into a `Vec<u16>` with H23 interrupt polling every
/// [`POLL_UNITS`] code units.
fn copy_utf16_polled<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, FlatStr>,
    len: usize,
) -> JsResult<Vec<u16>> {
    let mut out = Vec::with_capacity(len);
    loop {
        let end = len.min(out.len() + POLL_UNITS);
        match cx.json_units(flat) {
            JsStr::Latin1(t) => out.extend(t[out.len()..end].iter().map(|&b| u16::from(b))),
            JsStr::Utf16(t) => out.extend_from_slice(&t[out.len()..end]),
        }
        if end == len {
            return Ok(out);
        }
        cx.poll_interrupt()?;
    }
}

// ---- the builtins -----------------------------------------------------------------------------

/// Intl.Segmenter ( [ locales [ , options ] ] ) (19.1.1).
fn constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If NewTarget is undefined, throw a TypeError exception.
    let Some(nt) = new_target.as_object() else {
        return Err(cx.throw_type_error("Constructor Intl.Segmenter requires 'new'"));
    };
    // 2-3. Let segmenter be ? OrdinaryCreateFromConstructor(NewTarget,
    //      "%Intl.Segmenter.prototype%", internalSlotsList).
    let proto = cx.get_prototype_from_constructor(nt, IntrinsicId::IntlSegmenterPrototype)?;
    let segmenter = cx.new_object_with_slots(proto, CLASS, SLOTS);
    // 4. Let requestedLocales be ? CanonicalizeLocaleList(locales).
    let requested = tag::canonicalize_locale_list(cx, args.get(0))?;
    // 5. Set options to ? GetOptionsObject(options).
    let options = get_options_object(cx, args.get(1))?;
    // 6-8. Let matcher be ? GetOption(options, "localeMatcher", string, « "lookup",
    //      "best fit" », "best fit").
    get_locale_matcher(cx, options)?;
    // 9-11. Let r be ResolveLocale(%Intl.Segmenter%.[[AvailableLocales]], requestedLocales,
    //       opt, %Intl.Segmenter%.[[RelevantExtensionKeys]] (« »), localeData); set
    //       segmenter.[[Locale]] to r.[[Locale]].
    let r = resolve::resolve_locale(cx, &requested, &[], &[], &|_, _| Vec::new())?;
    let locale = cx.new_string(&r.locale)?;
    // 12. Let granularity be ? GetOption(options, "granularity", string, « "grapheme",
    //     "word", "sentence" », "grapheme").
    let granularity =
        get_string_option(cx, options, "granularity", &GRANULARITIES, Some("grapheme"))?;
    // 13. Set segmenter.[[SegmenterGranularity]] to granularity.
    let g = GRANULARITIES
        .iter()
        .position(|n| Some(*n) == granularity.as_deref())
        .unwrap_or(0);
    let slots = cx.slots(segmenter, CLASS).expect("new IntlSegmenter");
    cx.put_slot(&slots, SLOT_LOCALE, locale);
    cx.put_slot(&slots, SLOT_GRANULARITY, Local::int32(g as i32));
    // 14. Return segmenter.
    Ok(segmenter.into())
}

/// Intl.Segmenter.supportedLocalesOf ( locales [ , options ] ) (19.2.2).
fn supported_locales_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let availableLocales be %Intl.Segmenter%.[[AvailableLocales]].
    // 2. Let requestedLocales be ? CanonicalizeLocaleList(locales).
    let requested = tag::canonicalize_locale_list(cx, args.get(0))?;
    // 3. Return ? FilterLocales(availableLocales, requestedLocales, options).
    resolve::supported_locales(cx, &requested, args.get(1))
}

/// The `[[SegmenterGranularity]]` slot value of the segmenter `o`.
#[inline]
fn granularity_slot_of<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> JsResult<i32> {
    if let Some(slots) = cx.slots(o, CLASS) {
        return Ok(slots.get(SLOT_GRANULARITY).as_int32().unwrap_or(0));
    }
    Ok(cx.slot(o, CLASS, SLOT_GRANULARITY)?.as_int32().unwrap_or(0))
}

/// The `[[SegmenterGranularity]]` of the segmenter `o` (a slot read only; no locale text: a
/// segment data object needs only this).
#[inline]
fn granularity_of<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> JsResult<Granularity> {
    Ok(Granularity::from_slot(granularity_slot_of(cx, o)?))
}

/// Looks up (or populates) the slot-cached [`CachedSeg`] handle for `o` (TypeError if `o` is
/// not an Intl.Segmenter: RequireInternalSlot(segmenter, `[[InitializedSegmenter]]`)).
fn cached_seg<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> JsResult<Rc<CachedSeg>> {
    let Some(slots) = cx.slots(o, CLASS) else {
        cx.slot(o, CLASS, SLOT_LOCALE)?;
        unreachable!();
    };
    let granularity = Granularity::from_slot(slots.get(SLOT_GRANULARITY).as_int32().unwrap_or(0));
    if let Some(idx) = slots.get(SLOT_CACHE_IDX).as_int32()
        && let Ok(idx) = usize::try_from(idx)
        && idx < SEG_CACHE_CAP
    {
        let locale_val = slots.get(SLOT_LOCALE);
        let hit = SEG_CACHE.with(|cache| {
            let cache = cache.borrow();
            let entry = cache.entries[idx].as_ref()?;
            if entry.granularity == granularity && intl::slot_str_eq(cx, locale_val, &entry.locale)
            {
                Some(Rc::clone(entry))
            } else {
                None
            }
        });
        if let Some(entry) = hit {
            return Ok(entry);
        }
    }
    let locale = cx.to_rust_string(slots.get(SLOT_LOCALE))?;
    let found = SEG_CACHE.with(|cache| {
        let cache = cache.borrow();
        cache.entries.iter().enumerate().find_map(|(i, slot)| {
            let entry = slot.as_ref()?;
            if entry.granularity == granularity && entry.locale == locale {
                Some((i, Rc::clone(entry)))
            } else {
                None
            }
        })
    });
    let (idx, entry) = match found {
        Some(pair) => pair,
        None => {
            let entry = Rc::new(CachedSeg::new(locale, granularity));
            let idx = SEG_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let idx = cache.next;
                cache.next = (idx + 1) % SEG_CACHE_CAP;
                cache.entries[idx] = Some(Rc::clone(&entry));
                idx
            });
            (idx, entry)
        }
    };
    cx.put_slot(&slots, SLOT_CACHE_IDX, Local::int32(idx as i32));
    Ok(entry)
}

/// Intl.Segmenter.prototype.resolvedOptions ( ) (19.3.2).
fn resolved_options<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1-2. Let segmenter be the this value; ? RequireInternalSlot(segmenter,
    //      [[InitializedSegmenter]]).
    let seg = cached_seg(cx, this)?;
    // 3. Let options be OrdinaryObjectCreate(%Object.prototype%).
    let o = cx.new_object();
    // 4. For each row of Table 20, in table order: CreateDataPropertyOrThrow(options, p, v).
    let v = cx.new_string(&seg.locale)?;
    cx.create_data_property_or_throw(o, "locale", v)?;
    let v = cx.new_string(seg.granularity.name())?;
    cx.create_data_property_or_throw(o, "granularity", v)?;
    // 5. Return options.
    Ok(o.into())
}

/// Intl.Segmenter.prototype.segment ( string ) (19.3.3).
fn segment<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1-2. Let segmenter be the this value; ? RequireInternalSlot(segmenter,
    //      [[InitializedSegmenter]]).
    if cx.slots(this, CLASS).is_none() {
        cx.slot(this, CLASS, SLOT_LOCALE)?;
    }
    // 3. Let string be ? ToString(string).
    let arg0 = args.get(0);
    let string = match arg0.as_string() {
        Some(s) => s,
        None => cx.to_string(arg0)?,
    };
    // 4. Return CreateSegmentsObject(segmenter, string) (19.5.1).
    let proto = cx.intrinsic(IntrinsicId::IntlSegmentsPrototype);
    let segments = cx.new_object_with_slots(proto, ObjectClass::IntlSegments, segments_slot::COUNT);
    let slots = cx
        .slots(segments, ObjectClass::IntlSegments)
        .expect("new IntlSegments");
    cx.put_slot(&slots, segments_slot::SEGMENTER, this);
    cx.put_slot(&slots, segments_slot::STRING, string);
    Ok(segments.into())
}

/// The boundary table of `string` for the Intl.Segmenter `segmenter`:
/// - For `len < 128`: a flat Latin-1 `JsString` with one `u8` entry `(end << 1) | isWordLike`.
/// - For `128 <= len < 32768`: a flat `JsString` with one `u16` entry `(end << 1) | isWordLike`.
/// - For `len >= 32768`: an internal packed `JsArray` of int32 entries built via `LateArray`.
///
/// The table lives only in an internal slot and is never exposed to JS code.
fn make_table<'s>(
    cx: &mut Cx<'s>,
    segmenter: Local<'s>,
    string: Local<'s, JsString>,
) -> JsResult<Local<'s>> {
    let seg = cached_seg(cx, segmenter)?;
    let len = cx.string_len(string);
    let flat = match string.downcast::<FlatStr>() {
        Some(f) => f,
        None => cx.flatten(string)?,
    };

    // Fast path for short strings (len <= POLL_UNITS = 256): poll once upfront, borrow the
    // flat slice zero-copy, and pack into a reusable thread-local u8/u16 buffer.
    if len <= POLL_UNITS {
        cx.poll_interrupt()?;
        if len < PACKED_U8_LIMIT {
            let mut buf = SEG_BUF_U8.take();
            buf.clear();
            match cx.json_units(flat) {
                JsStr::Latin1(bytes) => {
                    segment_cached_latin1_unpolled(&seg, bytes, |end, wl| {
                        buf.push(((end as u8) << 1) | u8::from(wl));
                    });
                }
                JsStr::Utf16(units) => {
                    segment_cached_utf16_unpolled(&seg, units, |end, wl| {
                        buf.push(((end as u8) << 1) | u8::from(wl));
                    });
                }
            }
            let res = cx.new_string_latin1(&buf);
            if buf.capacity() <= 512 {
                SEG_BUF_U8.set(buf);
            }
            return Ok(res?.value());
        }
        let mut buf = SEG_BUF_U16.take();
        buf.clear();
        match cx.json_units(flat) {
            JsStr::Latin1(bytes) => {
                segment_cached_latin1_unpolled(&seg, bytes, |end, wl| {
                    buf.push(((end as u16) << 1) | u16::from(wl));
                });
            }
            JsStr::Utf16(units) => {
                segment_cached_utf16_unpolled(&seg, units, |end, wl| {
                    buf.push(((end as u16) << 1) | u16::from(wl));
                });
            }
        }
        let res = cx.new_string_utf16(&buf);
        if buf.capacity() <= 1024 {
            SEG_BUF_U16.set(buf);
        }
        return Ok(res?.value());
    }

    // Medium strings (256 < len < 32768): copy with H23 polling, segment with per-boundary
    // polling, and pack into a flat JsString (u16 entries).
    let is_latin1 = matches!(cx.json_units(flat), JsStr::Latin1(_));
    if len < PACKED_U16_LIMIT {
        if is_latin1 {
            let bytes = copy_latin1_polled(cx, flat, len)?;
            let mut buf = SEG_BUF_U16.take();
            buf.clear();
            let mut poll_err = Ok(());
            segment_cached_latin1_polled(
                &seg,
                &bytes,
                &mut |end, wl| buf.push(((end as u16) << 1) | u16::from(wl)),
                &mut |n| {
                    poll_err = (0..n).try_for_each(|_| cx.poll_interrupt());
                    poll_err.is_ok()
                },
            );
            let res = poll_err.and_then(|()| cx.new_string_utf16(&buf));
            if buf.capacity() <= 1024 {
                SEG_BUF_U16.set(buf);
            }
            return Ok(res?.value());
        }
        let units = copy_utf16_polled(cx, flat, len)?;
        let mut buf = SEG_BUF_U16.take();
        buf.clear();
        let mut poll_err = Ok(());
        segment_cached_utf16_polled(
            &seg,
            &units,
            &mut |end, wl| buf.push(((end as u16) << 1) | u16::from(wl)),
            &mut |n| {
                poll_err = (0..n).try_for_each(|_| cx.poll_interrupt());
                poll_err.is_ok()
            },
        );
        let res = poll_err.and_then(|()| cx.new_string_utf16(&buf));
        if buf.capacity() <= 1024 {
            SEG_BUF_U16.set(buf);
        }
        return Ok(res?.value());
    }

    // Long strings (len >= 32768): u32 entries in an internal JS Array built via LateArray.
    let mut ends: Vec<u32> = Vec::new();
    let mut poll_err = Ok(());
    if is_latin1 {
        let bytes = copy_latin1_polled(cx, flat, len)?;
        segment_cached_latin1_polled(
            &seg,
            &bytes,
            &mut |end, wl| ends.push(((end as u32) << 1) | u32::from(wl)),
            &mut |n| {
                poll_err = (0..n).try_for_each(|_| cx.poll_interrupt());
                poll_err.is_ok()
            },
        );
    } else {
        let units = copy_utf16_polled(cx, flat, len)?;
        segment_cached_utf16_polled(
            &seg,
            &units,
            &mut |end, wl| ends.push(((end as u32) << 1) | u32::from(wl)),
            &mut |n| {
                poll_err = (0..n).try_for_each(|_| cx.poll_interrupt());
                poll_err.is_ok()
            },
        );
    }
    poll_err?;
    let mut arr = cx.late_array(ends.len() as u64);
    for (i, &e) in ends.iter().enumerate() {
        cx.poll_interrupt()?;
        cx.put_late(&mut arr, i as u64, Local::int32(e as i32))?;
    }
    Ok(cx.end_late_array(arr, ends.len() as u64).into())
}

/// The string of a Segments or Segment Iterator object (its slot holds a String).
fn string_of<'s>(v: Local<'s>) -> Local<'s, JsString> {
    v.downcast::<JsString>()
        .expect("the string slot holds a String")
}

/// Entry `i` of a boundary table (packed `JsString` or `JsArray`): `(end, isWordLike)`.
#[inline]
fn table_entry<'s>(cx: &mut Cx<'s>, table: Local<'s>, i: usize) -> JsResult<(usize, bool)> {
    if let Some(ts) = table.as_string() {
        let flat = ts
            .downcast::<FlatStr>()
            .expect("packed boundary table is flat");
        let e = match cx.json_units(flat) {
            JsStr::Latin1(b) => u32::from(b[i]),
            JsStr::Utf16(u) => u32::from(u[i]),
        };
        return Ok(((e >> 1) as usize, e & 1 != 0));
    }
    let obj = table
        .as_object()
        .expect("boundary table is a String or Array");
    let v = match cx.dense_element(obj, i as u64) {
        Some(v) => v,
        None => cx.get_index(obj, i as u64)?,
    };
    let e = v.as_int32().unwrap_or(0) as u32;
    Ok(((e >> 1) as usize, e & 1 != 0))
}

/// Binary search in a boundary table (packed `JsString` or `JsArray`) for the segment
/// containing code unit index `n` (the first entry with `end > n`): returns
/// `Some((start, end, isWordLike))`, or `None` if past the end.
fn table_find<'s>(
    cx: &mut Cx<'s>,
    table: Local<'s>,
    n: usize,
) -> JsResult<Option<(usize, usize, bool)>> {
    if let Some(ts) = table.as_string() {
        let flat = ts
            .downcast::<FlatStr>()
            .expect("packed boundary table is flat");
        let found = match cx.json_units(flat) {
            JsStr::Latin1(b) => {
                let lo = b.partition_point(|&e| usize::from(e >> 1) <= n);
                if lo >= b.len() {
                    None
                } else {
                    let e = b[lo];
                    let start = if lo == 0 {
                        0
                    } else {
                        usize::from(b[lo - 1] >> 1)
                    };
                    Some((start, usize::from(e >> 1), e & 1 != 0))
                }
            }
            JsStr::Utf16(u) => {
                let lo = u.partition_point(|&e| usize::from(e >> 1) <= n);
                if lo >= u.len() {
                    None
                } else {
                    let e = u[lo];
                    let start = if lo == 0 {
                        0
                    } else {
                        usize::from(u[lo - 1] >> 1)
                    };
                    Some((start, usize::from(e >> 1), e & 1 != 0))
                }
            }
        };
        return Ok(found);
    }
    let obj = table
        .as_object()
        .expect("boundary table is a String or Array");
    let count = cx.get(obj, "length")?.as_int32().unwrap_or(0) as usize;
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if table_entry(cx, table, mid)?.0 > n {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    if lo >= count {
        return Ok(None);
    }
    let (end, word_like) = table_entry(cx, table, lo)?;
    let start = if lo == 0 {
        0
    } else {
        table_entry(cx, table, lo - 1)?.0
    };
    Ok(Some((start, end, word_like)))
}

/// CreateSegmentDataObject ( segmenter, string, startIndex, endIndex ) (19.7.1) using the
/// realm-scoped `template` (falling back to ordinary property defines if `new_object_from`
/// returns `None`).
#[inline]
fn segment_data_with_template<'s>(
    cx: &mut Cx<'s>,
    template: Local<'s, JsObject>,
    is_word: bool,
    string: Local<'s, JsString>,
    start: usize,
    end: usize,
    word_like: bool,
) -> JsResult<Local<'s>> {
    // 6-7. Let segment be the substring of string from startIndex to endIndex.
    let segment = cx.substring(string, start, end)?;
    let start_val = Local::int32(start as i32);
    let created = if is_word {
        cx.new_object_from(
            template,
            &[
                segment.value(),
                start_val,
                string.value(),
                Local::boolean(word_like),
            ],
        )
    } else {
        cx.new_object_from(template, &[segment.value(), start_val, string.value()])
    };
    if let Some(o) = created {
        return Ok(o.into());
    }
    let result = cx.new_object();
    cx.create_data_property_or_throw(result, "segment", segment)?;
    cx.create_data_property_or_throw(result, "index", start_val)?;
    cx.create_data_property_or_throw(result, "input", string)?;
    if is_word {
        cx.create_data_property_or_throw(result, "isWordLike", Local::boolean(word_like))?;
    }
    Ok(result.into())
}

/// %IntlSegmentsPrototype%.containing ( index ) (19.5.2.1).
fn containing<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const C: ObjectClass = ObjectClass::IntlSegments;
    // 1-2. Let segments be the this value; ? RequireInternalSlot(segments,
    //      [[SegmentsSegmenter]]).
    let Some(slots) = cx.slots(this, C) else {
        cx.slot(this, C, segments_slot::SEGMENTER)?;
        unreachable!();
    };
    // 3. Let segmenter be segments.[[SegmentsSegmenter]].
    let segmenter = slots.get(segments_slot::SEGMENTER);
    // 4. Let string be segments.[[SegmentsString]].
    let string = string_of(slots.get(segments_slot::STRING));
    // 5. Let len be the length of string.
    let len = cx.string_len(string);
    // 6. Let n be ? ToIntegerOrInfinity(index).
    let n = cx.to_integer_or_infinity(args.get(0))?;
    // 7. If n < 0 or n >= len, return undefined.
    if n < 0.0 || n >= len as f64 {
        return Ok(Local::undefined());
    }
    let n = n as usize;
    let granularity = granularity_of(cx, segmenter)?;
    let is_word = granularity == Granularity::Word;

    // Fast path for short Latin-1 grapheme lookup (len <= POLL_UNITS; longer strings still
    // build the polled boundary table for H23 termination semantics).
    if granularity == Granularity::Grapheme
        && len <= POLL_UNITS
        && let Some(flat) = string.downcast::<FlatStr>()
        && let JsStr::Latin1(bytes) = cx.json_units(flat)
    {
        let (start, end) = if bytes[n] == b'\n' && n > 0 && bytes[n - 1] == b'\r' {
            (n - 1, n + 1)
        } else if bytes[n] == b'\r' && bytes.get(n + 1) == Some(&b'\n') {
            (n, n + 2)
        } else {
            (n, n + 1)
        };
        let template = intl::segment_template(cx, false)?;
        return segment_data_with_template(cx, template, false, string, start, end, false);
    }

    // 8-9. Let startIndex be FindBoundary(segmenter, string, n, before); let endIndex be
    //      FindBoundary(segmenter, string, n, after): the segment of the table whose end is
    //      the first one above n.
    let mut table = slots.get(segments_slot::TABLE);
    if table.is_undefined() {
        table = make_table(cx, segmenter, string)?;
        cx.put_slot(&slots, segments_slot::TABLE, table);
    }
    let Some((start, end, word_like)) = table_find(cx, table, n)? else {
        // Not reached: the last end is len, which is above n.
        return Ok(Local::undefined());
    };
    // 10. Return CreateSegmentDataObject(segmenter, string, startIndex, endIndex).
    let template = intl::segment_template(cx, is_word)?;
    segment_data_with_template(cx, template, is_word, string, start, end, word_like)
}

/// %IntlSegmentsPrototype% \[ @@iterator \] ( ) (19.5.2.2).
fn segments_iterator<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const C: ObjectClass = ObjectClass::IntlSegments;
    const I: ObjectClass = ObjectClass::IntlSegmentIterator;
    // 1-2. Let segments be the this value; ? RequireInternalSlot(segments,
    //      [[SegmentsSegmenter]]).
    let Some(seg_slots) = cx.slots(this, C) else {
        cx.slot(this, C, segments_slot::SEGMENTER)?;
        unreachable!();
    };
    // 3. Let segmenter be segments.[[SegmentsSegmenter]].
    let segmenter = seg_slots.get(segments_slot::SEGMENTER);
    // 4. Let string be segments.[[SegmentsString]].
    let string = seg_slots.get(segments_slot::STRING);
    // A table that `containing` made serves the iterator too (the same segmenter and string;
    // not observable).
    let table = seg_slots.get(segments_slot::TABLE);
    let g_i32 = granularity_slot_of(cx, segmenter)?;
    let template = intl::segment_template(cx, Granularity::from_slot(g_i32) == Granularity::Word)?;
    let realm_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    // 5. Return CreateSegmentIterator(segmenter, string) (19.6.1).
    let proto = cx.intrinsic(IntrinsicId::IntlSegmentIteratorPrototype);
    let it = cx.new_object_with_slots(proto, I, iterator_slot::COUNT);
    let it_slots = cx.slots(it, I).expect("new IntlSegmentIterator");
    cx.put_slot(&it_slots, iterator_slot::SEGMENTER, segmenter);
    cx.put_slot(&it_slots, iterator_slot::STRING, string);
    cx.put_slot(&it_slots, iterator_slot::NEXT_INDEX, Local::int32(0));
    cx.put_slot(&it_slots, iterator_slot::TABLE, table);
    cx.put_slot(&it_slots, iterator_slot::POSITION, Local::int32(0));
    cx.put_slot(&it_slots, iterator_slot::GRANULARITY, Local::int32(g_i32));
    cx.put_slot(&it_slots, iterator_slot::TEMPLATE, template);
    cx.put_slot(&it_slots, iterator_slot::REALM_PROTO, realm_proto);
    Ok(it.into())
}

/// %IntlSegmentIteratorPrototype%.next ( ) (19.6.2.1).
fn next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const I: ObjectClass = ObjectClass::IntlSegmentIterator;
    // 1-2. Let iterator be the this value; ? RequireInternalSlot(iterator,
    //      [[IteratingSegmenter]]).
    let Some(slots) = cx.slots(this, I) else {
        cx.slot(this, I, iterator_slot::SEGMENTER)?;
        unreachable!();
    };
    // 4. Let string be iterator.[[IteratedString]].
    let string = string_of(slots.get(iterator_slot::STRING));
    // 5. Let startIndex be iterator.[[IteratedStringNextSegmentCodeUnitIndex]].
    let start = slots.get(iterator_slot::NEXT_INDEX).as_int32().unwrap_or(0) as usize;
    // 6-7. Let len be the length of string. If startIndex >= len, return
    //      CreateIteratorResultObject(undefined, true).
    let len = cx.string_len(string);
    if start >= len {
        return Ok(cx.create_iterator_result(Local::undefined(), true).value());
    }
    let granularity = Granularity::from_slot(
        slots
            .get(iterator_slot::GRANULARITY)
            .as_int32()
            .unwrap_or(0),
    );
    let is_word = granularity == Granularity::Word;

    // Fast path for short Latin-1 grapheme iteration (len <= POLL_UNITS): no table allocation
    // or ICU4X call needed; only CR+LF (GB3) joins two Latin-1 bytes.
    let (end, word_like) = if granularity == Granularity::Grapheme
        && len <= POLL_UNITS
        && let Some(flat) = string.downcast::<FlatStr>()
        && let JsStr::Latin1(bytes) = cx.json_units(flat)
    {
        let end = if bytes[start] == b'\r' && bytes.get(start + 1) == Some(&b'\n') {
            start + 2
        } else {
            start + 1
        };
        (end, false)
    } else {
        // 8. Let endIndex be FindBoundary(segmenter, string, startIndex, after): the end of
        //    the table entry at the iterator's position.
        let mut table = slots.get(iterator_slot::TABLE);
        if table.is_undefined() {
            let segmenter = slots.get(iterator_slot::SEGMENTER);
            table = make_table(cx, segmenter, string)?;
            cx.put_slot(&slots, iterator_slot::TABLE, table);
        }
        let position = slots.get(iterator_slot::POSITION).as_int32().unwrap_or(0);
        let pair = table_entry(cx, table, position as usize)?;
        cx.put_slot(&slots, iterator_slot::POSITION, Local::int32(position + 1));
        pair
    };
    // 9. Set iterator.[[IteratedStringNextSegmentCodeUnitIndex]] to endIndex.
    cx.put_slot(&slots, iterator_slot::NEXT_INDEX, Local::int32(end as i32));
    // 10. Let segmentData be CreateSegmentDataObject(segmenter, string, startIndex, endIndex).
    let template_slot = slots.get(iterator_slot::TEMPLATE);
    let realm_proto = slots.get(iterator_slot::REALM_PROTO);
    let cur_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let template = if cur_proto.is_same_bits(&realm_proto)
        && let Some(t) = template_slot.as_object()
    {
        t
    } else {
        intl::segment_template(cx, is_word)?
    };
    let data = segment_data_with_template(cx, template, is_word, string, start, end, word_like)?;
    // 11. Return CreateIteratorResultObject(segmentData, false).
    Ok(cx.create_iterator_result(data, false).value())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// The (end, isWordLike) pairs of `s`.
    fn ends(locale: &str, g: Granularity, s: &str) -> Vec<(u32, bool)> {
        segment_ends(locale, g, &u16s(s), &mut |_| true)
            .expect("not stopped")
            .into_iter()
            .map(|e| (e >> 1, e & 1 != 0))
            .collect()
    }

    #[test]
    fn graphemes_words_and_sentences() {
        assert_eq!(ends("en", Granularity::Grapheme, ""), []);
        // e + U+0301, the flag of Japan (two regional indicators: 4 code units), "a".
        assert_eq!(
            ends("en", Granularity::Grapheme, "e\u{301}\u{1F1EF}\u{1F1F5}a"),
            [(2, false), (6, false), (7, false)]
        );
        assert_eq!(
            ends("en", Granularity::Word, "Hello, world 42!"),
            [
                (5, true),
                (6, false),
                (7, false),
                (12, true),
                (13, false),
                (15, true),
                (16, false)
            ]
        );
        assert_eq!(
            ends("en", Granularity::Sentence, "Hi there. How are you?"),
            [(10, false), (22, false)]
        );
        // "el" ends a sentence at ';' (the Greek question mark), "en" does not.
        assert_eq!(
            ends("el", Granularity::Sentence, "hello; world"),
            [(7, false), (12, false)]
        );
        assert_eq!(
            ends("en", Granularity::Sentence, "hello; world"),
            [(12, false)]
        );
    }

    /// Thai and Japanese words come from the dictionary (no LSTM).
    #[test]
    fn complex_scripts_use_the_dictionary() {
        assert_eq!(
            ends("th", Granularity::Word, "ทุกสองสัปดาห์"),
            [(3, true), (6, true), (13, true)]
        );
        assert_eq!(
            ends("ja", Granularity::Word, "こんにちは世界"),
            [(5, true), (7, true)]
        );
    }

    /// The scan polls after each boundary that ICU4X gives (the start, 0, first), with
    /// 1 + segment length / 256 units: a `false` from the third poll stops the scan of
    /// 200,000 code units after two words.
    #[test]
    fn the_scan_polls_per_boundary() {
        let text = u16s(&"a ".repeat(100_000));
        let mut calls = Vec::new();
        let r = segment_ends("en", Granularity::Word, &text, &mut |n| {
            calls.push(n);
            calls.len() < 3
        });
        assert_eq!((r, calls), (None, vec![1, 1, 1]));
        let long = u16s(&"a".repeat(1_000));
        let mut calls = Vec::new();
        let r = segment_ends("en", Granularity::Grapheme, &long, &mut |n| {
            calls.push(n);
            true
        });
        assert_eq!(r.map(|e| e.len()), Some(1_000));
        assert_eq!((calls.len(), calls.iter().sum::<usize>()), (1_001, 1_001));
        let mut calls = Vec::new();
        let r = segment_ends("en", Granularity::Word, &long, &mut |n| {
            calls.push(n);
            true
        });
        assert_eq!(
            (r.map(|e| e.len()), calls),
            (Some(1), vec![1, 1 + 1_000 / POLL_UNITS])
        );
    }

    /// `segment_ends_latin1` matches `segment_ends` (UTF-16) for all 3 granularities across
    /// ASCII, Latin-1 accented characters, punctuation, locale tailoring (`el`), and every
    /// byte value `0x00..=0xFF`; and the Latin-1 grapheme CR+LF fast path matches ICU4X
    /// exhaustively for all 65,536 byte pairs.
    #[test]
    fn latin1_matches_utf16_across_all_granularities() {
        let all_latin1: Vec<u8> = (0u8..=255).collect();
        let samples: &[&[u8]] = &[
            b"",
            b"a",
            b"\r\n\r\n\r\n",
            b"\n\r",
            b"Hello, caf\xe9! 42.",
            b"Hi there. How are you? It's 3.14.",
            b"hello; world",
            &all_latin1,
        ];
        for locale in ["en", "el", "de", "fr"] {
            for g in [
                Granularity::Grapheme,
                Granularity::Word,
                Granularity::Sentence,
            ] {
                for &bytes in samples {
                    let utf16: Vec<u16> = bytes.iter().map(|&b| u16::from(b)).collect();
                    let expected = segment_ends(locale, g, &utf16, &mut |_| true).unwrap();
                    let got = segment_ends_latin1(locale, g, bytes, &mut |_| true).unwrap();
                    assert_eq!(got, expected, "locale={locale} g={g:?} len={}", bytes.len());
                    // Also verify CachedSeg unpolled + polled Latin-1 helpers match.
                    let seg = CachedSeg::new(locale.to_string(), g);
                    let mut unpolled_out = Vec::new();
                    segment_cached_latin1_unpolled(&seg, bytes, |end, wl| {
                        unpolled_out.push(((end as u32) << 1) | u32::from(wl));
                    });
                    assert_eq!(unpolled_out, expected, "unpolled {locale} {g:?}");
                    let mut polled_out = Vec::new();
                    assert!(segment_cached_latin1_polled(
                        &seg,
                        bytes,
                        &mut |end, wl| polled_out.push(((end as u32) << 1) | u32::from(wl)),
                        &mut |_| true,
                    ));
                    assert_eq!(polled_out, expected, "polled {locale} {g:?}");
                }
            }
        }
        // Exhaustively verify CR+LF is the ONLY pair in 0x00..=0xFF that merges in UAX #29.
        let grapheme = GraphemeClusterSegmenter::new();
        for a in 0u8..=255 {
            for b in 0u8..=255 {
                let pair = [a, b];
                let breaks: Vec<usize> = grapheme.segment_latin1(&pair).collect();
                let expected: &[usize] = if a == b'\r' && b == b'\n' {
                    &[0, 2]
                } else {
                    &[0, 1, 2]
                };
                assert_eq!(breaks, expected, "pair ({a:#04x}, {b:#04x})");
            }
        }
    }

    /// Packed `u8` (`len < 128`), packed `u16` (`128 <= len < 32768`), and `LateArray`
    /// (`len >= 32768`) boundary tables, `containing`, and iterator round-trip cleanly across
    /// all threshold lengths (`0`, `1`, `127`, `128`, `256`, `257`, `32767`, `32768`).
    #[test]
    fn packed_table_and_round_trip_at_boundary_lengths() {
        let mut iso = ep9_vm::Isolate::new(ep9_vm::IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..ep9_vm::IsolateConfig::default()
        })
        .expect("isolate");
        // Verify internal table representation (`JsString` for len < 32768, `JsArray` for >= 32768)
        // and `table_entry` / `table_find` exact agreement across threshold lengths.
        let lengths = [0usize, 1, 127, 128, 256, 257, 32_767, 32_768];
        iso.with_cx(|cx| {
            let proto = cx.intrinsic(IntrinsicId::IntlSegmenterPrototype);
            let seg = cx.new_object_with_slots(proto, CLASS, SLOTS);
            let slots = cx.slots(seg, CLASS).unwrap();
            let locale = cx.new_string("en")?;
            cx.put_slot(&slots, SLOT_LOCALE, locale);
            cx.put_slot(
                &slots,
                SLOT_GRANULARITY,
                Local::int32(Granularity::Word as i32),
            );
            for &len in &lengths {
                let text = match len {
                    0 => String::new(),
                    1 => "a".to_string(),
                    2 => "a ".to_string(),
                    n => format!("{} b", "a".repeat(n - 2)),
                };
                assert_eq!(text.len(), len);
                let js_str = cx.new_string(&text)?;
                let table = make_table(cx, seg.into(), js_str)?;
                if len < PACKED_U16_LIMIT {
                    assert!(
                        table.is_string(),
                        "len={len} should use packed JsString table"
                    );
                } else {
                    assert!(table.is_object(), "len={len} should use JsArray table");
                }
                let expected =
                    segment_ends_latin1("en", Granularity::Word, text.as_bytes(), &mut |_| true)
                        .unwrap();
                for (i, &e) in expected.iter().enumerate() {
                    let (end, wl) = table_entry(cx, table, i)?;
                    assert_eq!(
                        (end, wl),
                        ((e >> 1) as usize, e & 1 != 0),
                        "len={len} i={i}"
                    );
                }
                if len > 0 {
                    for probe in [0, len / 2, len - 1] {
                        let got = table_find(cx, table, probe)?.expect("found");
                        let idx = expected.partition_point(|&e| (e >> 1) as usize <= probe);
                        let start = if idx == 0 {
                            0
                        } else {
                            (expected[idx - 1] >> 1) as usize
                        };
                        let end = (expected[idx] >> 1) as usize;
                        let wl = expected[idx] & 1 != 0;
                        assert_eq!(got, (start, end, wl), "len={len} probe={probe}");
                    }
                }
            }
            Ok(())
        })
        .expect("table checks");

        // End-to-end JS round-trip of `containing` and iterator across all threshold lengths
        // and all 3 granularities (including CR+LF in Latin-1 grapheme fast path).
        let src = r#"
            const lengths = [0, 1, 127, 128, 256, 257, 32767, 32768];
            const make = (n) => n === 0 ? "" : n === 1 ? "a" : "a".repeat(n - 2) + " b";
            const out = [];
            for (const g of ["grapheme", "word", "sentence"]) {
                const seg = new Intl.Segmenter("en", { granularity: g });
                for (const n of lengths) {
                    const s = make(n);
                    const segs = seg.segment(s);
                    if (n === 0) {
                        if (segs.containing(0) !== undefined) throw new Error("empty containing");
                        if ([...segs].length !== 0) throw new Error("empty iter");
                        continue;
                    }
                    const first = segs.containing(0);
                    const last = segs.containing(n - 1);
                    if (first.index !== 0 || last.index + last.segment.length !== n) {
                        throw new Error("bad containing " + g + " " + n);
                    }
                    if (g !== "grapheme" || n <= 257) {
                        let pos = 0, count = 0;
                        for (const item of segs) {
                            if (item.index !== pos) throw new Error("index " + g + " " + n);
                            if (item.segment !== s.slice(pos, pos + item.segment.length)) {
                                throw new Error("slice " + g + " " + n);
                            }
                            if (g === "word" && typeof item.isWordLike !== "boolean") {
                                throw new Error("isWordLike");
                            }
                            if (g !== "word" && "isWordLike" in item) {
                                throw new Error("unexpected isWordLike");
                            }
                            pos += item.segment.length;
                            count++;
                        }
                        if (pos !== n) throw new Error("end " + g + " " + n);
                        out.push(g[0] + n + ":" + count);
                    }
                }
            }
            // Verify CR+LF Latin-1 grapheme cluster handling in both iterator and containing.
            const crlf = new Intl.Segmenter("en", { granularity: "grapheme" }).segment("a\r\nb\rc");
            const crlfIter = [...crlf].map(x => x.index + ":" + x.segment.length).join(",");
            const crlfCont = [0, 1, 2, 3, 4, 5].map(i => {
                const d = crlf.containing(i);
                return d.index + ":" + d.segment.length;
            }).join(",");
            globalThis.__segOut = out.join(" ") + " | " + crlfIter + " | " + crlfCont;
        "#;
        let unit = ep9_frontend::compile(
            src,
            ep9_frontend::SourceOpts::script(ep9_frontend::Strictness::Sloppy),
            ep9_frontend::CompileOptions::default(),
        )
        .expect("compile");
        let got = iso
            .with_cx_checkpoint(|cx| {
                cx.run_script(unit, "segmenter_boundary.js")?;
                let global = cx.intrinsic(IntrinsicId::GlobalObject);
                let v = cx.get_v(global, "__segOut")?;
                cx.to_rust_string(v)
            })
            .expect("run");
        assert_eq!(
            got,
            "g1:1 g127:127 g128:128 g256:256 g257:257 \
             w1:1 w127:3 w128:3 w256:3 w257:3 w32767:3 w32768:3 \
             s1:1 s127:1 s128:1 s256:1 s257:1 s32767:1 s32768:1 \
             | 0:1,1:2,3:1,4:1,5:1 | 0:1,1:2,1:2,3:1,4:1,5:1"
        );
    }
}
