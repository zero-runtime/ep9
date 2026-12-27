//! Intl.Collator (ECMA-402 §10; block 32): `%Intl.Collator%` and `%Intl.Collator.prototype%`,
//! a module of the lazy group "Intl" (INTL-I1-D8): its properties target only `%Intl%` and
//! its own intrinsics. Also the body of `String.prototype.localeCompare` (§19.1.1,
//! [`locale_compare`]), which `ep9_builtins` calls (INTL-I1 §1.5).
//!
//! ```text
//! Intl.Collator {w, c}            %Intl.Collator%            prototype {}, supportedLocalesOf
//! Intl.Collator.prototype         %Intl.Collator.prototype%  constructor {w, c},
//!                                                            resolvedOptions {w, c},
//!                                                            compare (get, {c}),
//!                                                            [@@toStringTag] "Intl.Collator" {c}
//! slots (ObjectClass::IntlCollator, SLOTS = 3):
//!   0 [[Locale]]        a String ("de-u-co-phonebk")
//!   1 options           an int32 (Packed): [[Usage]], [[Sensitivity]], [[IgnorePunctuation]],
//!                       [[Numeric]], [[CaseFirst]], [[Collation]]
//!   2 [[BoundCompare]]  undefined, or the compare function (made by the first `compare` get)
//! compare(x, y) ─ ToString both ─ cache::get_or_make(Service::Collator, data locale,
//!                                  packed) ─> Rc<Collator>  ─ compare_utf16
//! a.localeCompare(b) ─ two flat printable ASCII strings, a default locale with the root
//!                      collation ─> a weight table (`locale_compare_ascii`), no ICU4X call
//! ```
//!
//! Locale data (§10.2.3): `co` comes from the ICU4X tailoring data (a collation type is
//! supported for a locale if the data has a tailoring for it, through the locale fallback);
//! `kf` and `ignorePunctuation` defaults come from [`UPPER_FIRST`] and [`SHIFTED`], which a
//! test checks against the ICU4X data for every available locale. No ICU4X object is in a
//! slot (INTL-I1-D7, plan rule 8): the constructor checks the options and resolves the locale
//! with no ICU4X object; the first compare makes one through `crate::cache`.
//!
//! `usage: "search"` (`[[SearchLocaleData]]`): the compiled data has no search tailoring, so a
//! search collator reads the search table of `cldr::collator_search` through `search`
//! (INTL-V2-D17 Form A); its `co` list is « null » (no other collation type for search).
//!
//! Ids are append-only: definition `i` of [`DEFS`] is `BuiltinId::new(BLOCK, i)`, pinned by
//! `crates/ep9_builtins/tests/golden/ids-collator.txt`.

use core::cell::{Cell, OnceCell};
use core::cmp::Ordering;
use std::borrow::Cow;
use std::rc::Rc;

use ep9_vm::{
    Args, Atom, BuiltinDef, BuiltinModule, ConstValue, Cx, FlatStr, IntrinsicDef, IntrinsicId,
    IntrinsicValue, JsResult, JsStr, Local, ObjectClass, ObjectProps, PropAttrs, PropDef, PropKey,
    WellKnownSymbol,
};
use icu_collator::options::{AlternateHandling, CaseLevel, CollatorOptions, Strength};
use icu_collator::preferences::{CollationCaseFirst, CollationNumericOrdering, CollationType};
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_normalizer::properties::{
    CanonicalCombiningClassMap, CanonicalCombiningClassMapBorrowed, CanonicalDecompositionBorrowed,
    Decomposed,
};

use crate::cache::{self, Service};
use crate::locale::is_unicode_type;
use crate::options::{POLL_UNITS, units};
use crate::options::{
    coerce_options_to_object, get_boolean_option, get_locale_matcher, get_string_option,
};
use crate::resolve::{self, KeyData};
use crate::tag;
use crate::tag::icu_locale;

/// This module's block of builtin ids.
pub const BLOCK: u8 = 32;

/// The class of an Intl.Collator object.
pub const CLASS: ObjectClass = ObjectClass::IntlCollator;

/// Slot 0: `[[Locale]]`, the resolved locale (a String).
pub const SLOT_LOCALE: usize = 0;
/// Slot 1: the [`Packed`] options (an int32).
pub const SLOT_OPTIONS: usize = 1;
/// Slot 2: `[[BoundCompare]]` (undefined until the first `compare` get).
pub const SLOT_BOUND_COMPARE: usize = 2;
/// The slot count of an Intl.Collator object.
pub const SLOTS: usize = 3;

/// Definition indices.
mod def {
    pub const SUPPORTED_LOCALES_OF: u16 = 1;
    pub const GET_COMPARE: u16 = 2;
    pub const RESOLVED_OPTIONS: u16 = 3;
}

/// The builtin functions, in id order (append-only).
pub const DEFS: &[BuiltinDef] = &[
    BuiltinDef::constructor("Collator", 0, constructor), // 0 (10.1.1)
    BuiltinDef::method("supportedLocalesOf", 1, supported_locales_of), // 1 (10.2.2)
    BuiltinDef::getter("compare", get_compare),          // 2 (10.3.3)
    BuiltinDef::method("resolvedOptions", 0, resolved_options), // 3 (10.3.4)
];

/// The intrinsics this module makes.
pub const INTRINSICS: &[IntrinsicDef] = &[
    IntrinsicDef {
        id: IntrinsicId::IntlCollator,
        value: IntrinsicValue::Builtin(0),
    },
    IntrinsicDef {
        id: IntrinsicId::IntlCollatorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::ObjectPrototype),
        },
    },
];

/// The properties this module adds, per object.
pub const PROPS: &[ObjectProps] = &[
    ObjectProps {
        target: IntrinsicId::IntlCollator,
        props: &[
            PropDef::intrinsic(
                PropKey::Atom(Atom::Prototype),
                IntrinsicId::IntlCollatorPrototype,
                PropAttrs::NONE,
            ),
            PropDef::method(
                PropKey::Str("supportedLocalesOf"),
                def::SUPPORTED_LOCALES_OF,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::IntlCollatorPrototype,
        props: &[
            PropDef::intrinsic(
                PropKey::Atom(Atom::Constructor),
                IntrinsicId::IntlCollator,
                PropAttrs::METHOD,
            ),
            // The key order of V8 (node): resolvedOptions, then compare.
            PropDef::method(PropKey::Str("resolvedOptions"), def::RESOLVED_OPTIONS),
            // get Intl.Collator.prototype.compare ({c}, 10.3.3).
            PropDef::accessor(PropKey::Str("compare"), Some(def::GET_COMPARE), None),
            // Intl.Collator.prototype [ @@toStringTag ] ({c}, 10.3.2).
            PropDef::constant(
                PropKey::Symbol(WellKnownSymbol::TO_STRING_TAG),
                ConstValue::Str("Intl.Collator"),
                PropAttrs::CONFIGURABLE,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Intl,
        props: &[PropDef::intrinsic(
            PropKey::Str("Collator"),
            IntrinsicId::IntlCollator,
            PropAttrs::METHOD,
        )],
    },
];

/// The module.
pub const MODULE: BuiltinModule = BuiltinModule {
    name: "collator",
    block: BLOCK,
    defs: DEFS,
    intrinsics: INTRINSICS,
    props: PROPS,
};

// ---- the resolved options ---------------------------------------------------------------------

/// `[[Sensitivity]]` values, in their packed order.
const SENSITIVITIES: [&str; 4] = ["base", "accent", "case", "variant"];
/// `[[CaseFirst]]` values, in their packed order.
const CASE_FIRSTS: [&str; 3] = ["false", "lower", "upper"];
/// The CLDR collation types (`common/bcp47/collation.xml` without "standard" and "search"),
/// in their packed order (append-only; packed index i + 1).
const COLLATION_TYPES: [&str; 13] = [
    "compat", "dict", "emoji", "eor", "phonebk", "phonetic", "pinyin", "searchjl", "stroke",
    "trad", "unihan", "zhuyin", "ducet",
];

/// The resolved options of a collator, packed in one int32 (slot 1; the cache key without
/// the usage bit):
///
/// ```text
/// bit 0      [[Usage]]              0 "sort", 1 "search"
/// bits 1-2   [[Sensitivity]]        index in SENSITIVITIES
/// bit 3      [[IgnorePunctuation]]
/// bit 4      [[Numeric]]
/// bits 5-6   [[CaseFirst]]          index in CASE_FIRSTS
/// bits 7-10  [[Collation]]          0 "default", i + 1 COLLATION_TYPES[i]
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packed(pub u32);

impl Packed {
    const SEARCH: u32 = 1;

    /// Packs the resolved options. `sensitivity` is an index in SENSITIVITIES, `case_first`
    /// in CASE_FIRSTS, `collation` 0 or 1 + an index in COLLATION_TYPES.
    fn new(
        search: bool,
        sensitivity: u32,
        ignore_punctuation: bool,
        numeric: bool,
        case_first: u32,
        collation: u32,
    ) -> Packed {
        Packed(
            u32::from(search)
                | (sensitivity & 3) << 1
                | u32::from(ignore_punctuation) << 3
                | u32::from(numeric) << 4
                | (case_first & 3) << 5
                | (collation & 15) << 7,
        )
    }

    /// `[[Usage]]`.
    pub fn usage(self) -> &'static str {
        if self.0 & Self::SEARCH != 0 {
            "search"
        } else {
            "sort"
        }
    }

    /// `[[Sensitivity]]`.
    pub fn sensitivity(self) -> &'static str {
        SENSITIVITIES[self.level() as usize]
    }

    /// The index of `[[Sensitivity]]` in SENSITIVITIES.
    fn level(self) -> u32 {
        self.0 >> 1 & 3
    }

    /// `[[IgnorePunctuation]]`.
    pub fn ignore_punctuation(self) -> bool {
        self.0 >> 3 & 1 != 0
    }

    /// `[[Numeric]]`.
    pub fn numeric(self) -> bool {
        self.0 >> 4 & 1 != 0
    }

    /// `[[CaseFirst]]`.
    pub fn case_first(self) -> &'static str {
        CASE_FIRSTS
            .get((self.0 >> 5 & 3) as usize)
            .copied()
            .unwrap_or("false")
    }

    /// `[[Collation]]`: "default" or a CLDR collation type.
    pub fn collation(self) -> &'static str {
        match self.0 >> 7 & 15 {
            0 => "default",
            i => COLLATION_TYPES
                .get(i as usize - 1)
                .copied()
                .unwrap_or("default"),
        }
    }

    /// The cache key: the options that change the ICU4X collator (all of them; the usage
    /// picks the search data).
    fn key(self) -> u64 {
        u64::from(self.0)
    }
}

/// The result of InitializeCollator: `[[Locale]]` and the packed options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// `[[Locale]]`.
    pub locale: String,
    /// The other resolved options.
    pub options: Packed,
}

// ---- the locale data (§10.2.3) ----------------------------------------------------------------

/// The data locales whose default `kf` is "upper" (the CLDR collation data; a test checks the
/// list against the ICU4X data for every available locale). A locale gets the value of its
/// longest listed prefix.
pub const UPPER_FIRST: &[&str] = &["da", "mt"];

/// The data locales whose default alternate handling is "shifted", so `ignorePunctuation` is
/// true by default (checked as [`UPPER_FIRST`] is).
pub const SHIFTED: &[&str] = &["th"];

/// Whether `data_locale` (canonical, no extension) or one of its prefixes is in `list`.
fn in_locale_list(list: &[&str], data_locale: &str) -> bool {
    let mut prefix = data_locale;
    loop {
        if list.contains(&prefix) {
            return true;
        }
        match prefix.rfind('-') {
            Some(i) => prefix = &prefix[..i],
            None => return false,
        }
    }
}

/// The default `[[CaseFirst]]` of `data_locale` (the first element of its `kf` list).
pub fn default_case_first(data_locale: &str) -> &'static str {
    if in_locale_list(UPPER_FIRST, data_locale) {
        "upper"
    } else {
        "false"
    }
}

/// The default `[[IgnorePunctuation]]` of `data_locale` (`resolvedLocaleData.[[ignorePunctuation]]`).
pub fn default_ignore_punctuation(data_locale: &str) -> bool {
    in_locale_list(SHIFTED, data_locale)
}

/// Whether the ICU4X data has the collation type `co` for `data_locale` (through the locale
/// fallback: "de-CH" finds the "de" phonebk tailoring). A trie lookup; no ICU4X object.
pub fn has_collation(data_locale: &str, co: &str) -> bool {
    use icu_collator::provider::{Baked, CollationMetadataV1};
    use icu_provider::prelude::*;
    let Ok(attributes) = DataMarkerAttributes::try_from_str(co) else {
        return false;
    };
    let prefs = CollatorPreferences::from(&icu_locale(data_locale));
    let locale = CollationMetadataV1::make_locale(prefs.locale_preferences);
    let req = DataRequest {
        id: DataIdentifierBorrowed::for_marker_attributes_and_locale(attributes, &locale),
        metadata: {
            let mut m = DataRequestMetadata::default();
            m.silent = true;
            m
        },
    };
    DataProvider::<CollationMetadataV1>::load(&Baked, req).is_ok()
}

/// The collation types of `data_locale` (`localeData.[[<locale>]].[[co]]` without the
/// leading null; also `Intl.Locale.prototype.getCollations`), sorted.
pub fn collations_of(data_locale: &str) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = COLLATION_TYPES
        .iter()
        .copied()
        .filter(|co| has_collation(data_locale, co))
        .collect();
    v.sort_unstable();
    v
}

/// `localeData.[[<locale>]].[[<key>]]` (§10.2.3) for the relevant keys "co", "kf" and "kn",
/// default first. The null of "co" is "". `search`: the `[[SearchLocaleData]]` (its "co" is
/// « null »; INTL-I1 §5.3 row 12).
fn key_data(data_locale: &str, key: &str, search: bool) -> KeyData {
    match key {
        "co" => {
            let mut v = vec![String::new()];
            if !search {
                v.extend(collations_of(data_locale).into_iter().map(str::to_string));
            }
            v
        }
        "kf" => {
            let first = default_case_first(data_locale);
            let mut v = vec![first.to_string()];
            v.extend(
                ["false", "lower", "upper"]
                    .iter()
                    .filter(|s| **s != first)
                    .map(|s| (*s).to_string()),
            );
            v
        }
        "kn" => vec!["false".to_string(), "true".to_string()],
        _ => Vec::new(),
    }
}

// ---- InitializeCollator (10.1.2) --------------------------------------------------------------

/// InitializeCollator steps 4-32 (10.1.1; the object creation of step 3 is the caller's): the
/// `[[Locale]]` and the packed options of a collator for `locales` and `options`, in the spec
/// order of the observable steps. No ICU4X object is made.
pub fn initialize<'s>(
    cx: &mut Cx<'s>,
    locales: Local<'s>,
    options: Local<'s>,
) -> JsResult<Resolved> {
    // 4. Let requestedLocales be ? CanonicalizeLocaleList(locales).
    let requested = tag::canonicalize_locale_list(cx, locales)?;
    // 5. Set options to ? CoerceOptionsToObject(options).
    let options = coerce_options_to_object(cx, options)?;
    // 6. Let usage be ? GetOption(options, "usage", string, « "sort", "search" », "sort").
    let usage = get_string_option(cx, options, "usage", &["sort", "search"], Some("sort"))?;
    let search = usage.as_deref() == Some("search");
    // 9-11. Let matcher be ? GetOption(options, "localeMatcher", ...).
    get_locale_matcher(cx, options)?;
    // 12. Let collation be ? GetOption(options, "collation", string, empty, undefined).
    let collation = get_string_option(cx, options, "collation", &[], None)?;
    // 13. If collation is not undefined and does not match the type nonterminal, throw a
    //     RangeError exception.
    if let Some(c) = &collation
        && !is_unicode_type(c)
    {
        return Err(cx.throw_range_error(&format!("Invalid collation : {c}")));
    }
    // 15-16. Let numeric be ? GetOption(options, "numeric", boolean, empty, undefined); if
    //        it is not undefined, set it to ! ToString(numeric).
    let numeric = get_boolean_option(cx, options, "numeric", None)?.map(|b| b.to_string());
    // 18. Let caseFirst be ? GetOption(options, "caseFirst", string, « "upper", "lower",
    //     "false" », undefined).
    let case_first =
        get_string_option(cx, options, "caseFirst", &["upper", "lower", "false"], None)?;
    // 20-21. Let r be ResolveLocale(%Intl.Collator%.[[AvailableLocales]], requestedLocales,
    //        opt, « "co", "kf", "kn" », localeData).
    let opt = [("co", collation), ("kn", numeric), ("kf", case_first)];
    let r = resolve::resolve_locale(cx, &requested, &opt, &["co", "kf", "kn"], &|l, k| {
        key_data(l, k, search)
    })?;
    let keyword = |k: &str| {
        r.keywords
            .iter()
            .find(|(key, _)| key == k)
            .map_or("", |(_, v)| v.as_str())
    };
    // 23-24. Let collation be r.[[co]]; null is "default".
    let collation = COLLATION_TYPES
        .iter()
        .position(|c| *c == keyword("co"))
        .map_or(0, |i| i as u32 + 1);
    // 25. [[Numeric]] is SameValue(r.[[kn]], "true").
    let numeric = keyword("kn") == "true";
    // 26. [[CaseFirst]] is r.[[kf]].
    let case_first = CASE_FIRSTS
        .iter()
        .position(|c| *c == keyword("kf"))
        .unwrap_or(0) as u32;
    // 28-29. [[Sensitivity]]: ? GetOption(options, "sensitivity", string, « "base",
    //        "accent", "case", "variant" », "variant") (the search default is "variant"
    //        too).
    let sensitivity =
        get_string_option(cx, options, "sensitivity", &SENSITIVITIES, Some("variant"))?;
    let sensitivity = SENSITIVITIES
        .iter()
        .position(|s| Some(*s) == sensitivity.as_deref())
        .unwrap_or(3) as u32;
    // 30-32. [[IgnorePunctuation]]: ? GetOption(options, "ignorePunctuation", boolean,
    //        empty, undefined), else the locale data.
    let ignore_punctuation = get_boolean_option(cx, options, "ignorePunctuation", None)?
        .unwrap_or_else(|| default_ignore_punctuation(&r.data_locale));
    Ok(Resolved {
        locale: r.locale,
        options: Packed::new(
            search,
            sensitivity,
            ignore_punctuation,
            numeric,
            case_first,
            collation,
        ),
    })
}

// ---- the ICU4X collator and CompareStrings (10.3.3.2) -----------------------------------------

/// A new ICU4X collator for `data_locale` and `options` (`None` if the data has none). Usage
/// "search" takes the search tailoring of the locale (`-u-co-search`; "und" has one, so the
/// locale fallback always finds one) from [`search::SearchProvider`].
fn make_collator(data_locale: &str, options: Packed) -> Option<Collator> {
    let mut prefs = CollatorPreferences::from(&icu_locale(data_locale));
    prefs.collation_type = match options.collation() {
        "default" => None,
        co => CollationType::try_from(
            &icu_locale_core::extensions::unicode::Value::try_from_str(co).ok()?,
        )
        .ok(),
    };
    prefs.case_first = Some(match options.case_first() {
        "upper" => CollationCaseFirst::Upper,
        "lower" => CollationCaseFirst::Lower,
        _ => CollationCaseFirst::False,
    });
    prefs.numeric_ordering = Some(if options.numeric() {
        CollationNumericOrdering::True
    } else {
        CollationNumericOrdering::False
    });
    let mut o = CollatorOptions::default();
    // "base": primary; "accent": secondary; "case": primary with the case level; "variant":
    // tertiary.
    let (strength, case_level) = match options.sensitivity() {
        "base" => (Strength::Primary, CaseLevel::Off),
        "accent" => (Strength::Secondary, CaseLevel::Off),
        "case" => (Strength::Primary, CaseLevel::On),
        _ => (Strength::Tertiary, CaseLevel::Off),
    };
    o.strength = Some(strength);
    o.case_level = Some(case_level);
    o.alternate_handling = Some(if options.ignore_punctuation() {
        AlternateHandling::Shifted
    } else {
        AlternateHandling::NonIgnorable
    });
    if options.usage() == "search" {
        prefs.collation_type = Some(CollationType::Search);
        return Collator::try_new_unstable(&search::SearchProvider, prefs, o).ok();
    }
    Collator::try_new(prefs, o)
        .ok()
        .map(CollatorBorrowed::static_to_owned)
}

/// A collator of the cache, with what the compare function knows of its order.
struct Kept {
    collator: Collator,
    /// True after the first compare: a collator with one compare is not asked for its order.
    compared: Cell<bool>,
    /// [`has_root_ascii_order`] of the collator, once it was asked.
    root_ascii: OnceCell<bool>,
}

impl Kept {
    /// [`root_order`] of the texts `x` and `y`, if this collator of `locale` and `options` has it: from its second
    /// compare on.
    fn root_order(&self, locale: &str, options: Packed, x: &[u8], y: &[u8]) -> Option<Ordering> {
        let root = self.compared.replace(true)
            && *self.root_ascii.get_or_init(|| {
                has_root_ascii_order(&tag::without_unicode_extension(locale), options)
            });
        if !root {
            return None;
        }
        if options.numeric() {
            root_order::<true>(x, y, options.level())
        } else {
            root_order::<false>(x, y, options.level())
        }
    }
}

/// The cached ICU4X collator of `locale` (a `[[Locale]]`) and `options` (crate::cache; the
/// "und" data if the locale has none).
fn collator_for(locale: &str, options: Packed) -> Option<Rc<Kept>> {
    let data_locale = tag::without_unicode_extension(locale);
    cache::get_or_make(Service::Collator, &data_locale, options.key(), || {
        let made = make_collator(&data_locale, options).or_else(|| make_collator("und", options));
        made.map(|collator| Kept {
            collator,
            compared: Cell::new(false),
            root_ascii: OnceCell::new(),
        })
    })
}

/// The most non-starters in a row that the collator gets (UAX #15 §13, Stream-Safe Text
/// Format).
const MAX_NON_STARTERS: usize = 30;

/// U+034F COMBINING GRAPHEME JOINER: a starter with no collation weight (completely
/// ignorable), so it ends a run of non-starters and changes no order by itself. The step
/// puts in two: the collator's identical-prefix step goes back from the first difference
/// until it finds two starters in a row, one code point at a time, each with a shift of its
/// list (`prepend_upcoming_before_init`, icu_collator `elements.rs`), so with one CGJ a long
/// identical prefix of runs still cost O(n^2).
const CGJ: u16 = 0x034F;

/// The canonical combining class, the one-step canonical decomposition and NFD of the
/// ICU4X normalizer (compiled data: the NFD tables that the collator reads too).
const CCC: CanonicalCombiningClassMapBorrowed<'static> = CanonicalCombiningClassMap::new();
const DECOMPOSITION: CanonicalDecompositionBorrowed<'static> =
    CanonicalDecompositionBorrowed::new();
const NFD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfd();

/// Adds the code points of the full canonical decomposition of `c` to `run`, the count of
/// non-starters in a row (a starter sets it to 0); true once `run` is above
/// [`MAX_NON_STARTERS`]. The canonical reorder of NFD moves no starter, so this counts the
/// runs of NFD.
fn nfd_run(c: char, run: &mut usize) -> bool {
    match DECOMPOSITION.decompose(c) {
        Decomposed::Default => {
            if CCC.get_u8(c) == 0 {
                *run = 0;
            } else {
                *run += 1;
            }
            *run > MAX_NON_STARTERS
        }
        Decomposed::Singleton(d) => nfd_run(d, run),
        Decomposed::Expansion(a, b) => nfd_run(a, run) || nfd_run(b, run),
    }
}

/// False if the NFD of `s` has no run of more than [`MAX_NON_STARTERS`] non-starters: a quick test for most
/// text. The code units of the ranges below (Latin, Greek and Cyrillic letters, the ideographs, the Hangul
/// syllables) start with a starter and have at most 3 non-starters behind it, and any other code point has at
/// most 4 of them (`tests::the_quick_test_of_a_run`), so 7 other units in a row are too few.
fn may_have_a_long_run(s: &[u16]) -> bool {
    let mut others = 0;
    s.iter().any(|&u| {
        others = if starts_with_a_starter(u) {
            0
        } else {
            others + 1
        };
        others >= 7
    })
}

/// The UAX #15 stream-safe form of `s` for the collator. The ICU4X 2.3 collator gathers a
/// run of non-starters in a list that it shifts once per character (`upcoming.remove(0)`,
/// icu_collator `elements.rs`), so a run of n costs O(n^2) ('a' + 320,000 U+0301 took
/// 14.9 s, Codex r1 COLLATOR-1). If NFD(`s`) has a run of more than 30 non-starters, the
/// result is NFD(`s`) with two CGJs before each non-starter that has 30 non-starters right
/// before it, so the collator sees runs of at most 30 and the cost is linear. Else `s` is
/// returned as it is (no copy), so such text gets the same order as before. The test and
/// the result depend only on NFD(`s`), so canonically equivalent strings still compare
/// equal (ECMA-262 `localeCompare`); text with a longer run gets the order of its
/// stream-safe form. Code units below U+00C0 are starters with no decomposition (no
/// lookup); a lone surrogate counts as U+FFFD, as in the collator.
fn stream_safe(s: &[u16]) -> Cow<'_, [u16]> {
    if !may_have_a_long_run(s) {
        return Cow::Borrowed(s);
    }
    let mut run = 0usize;
    let long = char::decode_utf16(s.iter().copied()).any(|c| match c {
        Ok(c) if u32::from(c) >= 0xC0 => nfd_run(c, &mut run),
        _ => {
            run = 0;
            false
        }
    });
    if !long {
        return Cow::Borrowed(s);
    }
    let nfd = NFD.normalize_utf16(s);
    let mut out: Vec<u16> = Vec::with_capacity(nfd.len() + nfd.len() / MAX_NON_STARTERS + 1);
    let mut run = 0usize;
    let mut buf = [0u16; 2];
    for c in char::decode_utf16(nfd.iter().copied()) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        if CCC.get_u8(c) == 0 {
            run = 0;
        } else {
            if run == MAX_NON_STARTERS {
                out.extend_from_slice(&[CGJ, CGJ]);
                run = 0;
            }
            run += 1;
        }
        out.extend_from_slice(c.encode_utf16(&mut buf));
    }
    Cow::Owned(out)
}

/// The common prefix length (code units) of the two stream-safe inputs above which
/// [`icu_compare`] compares sort keys, not `compare_utf16`.
const LONG_PREFIX: usize = 1024;

/// The ICU4X compare of the stream-safe forms of `x` and `y` ([`stream_safe`]).
///
/// It compares their sort keys (`write_sort_key_utf16_to`) instead in two cases. UTS #10
/// defines the order as the binary order of the sort keys (S3, S4), and a sort key is built
/// with no identical-prefix step:
///
/// - The two forms share a prefix of more than [`LONG_PREFIX`] code units. The
///   identical-prefix step of the ICU4X 2.3 compare goes back from the first difference until
///   it finds a safe boundary (two starters in a row, no contraction or prefix rule;
///   icu_collator `comparison.rs`), one code point at a time with an `insert(0)` into its
///   list, and then takes each element with a `remove(0)` (`elements.rs`): O(n^2) for a
///   prefix with no such boundary ('a' + U+0301 repeated 64k times: 17.5 s). The sort keys
///   are linear. With non-ignorable variables the two give the same result (0 differences on
///   220,000 random pairs, 11 locales, 5 option sets).
/// - The collator is shifted (`ignorePunctuation`: alternate handling Shifted) and the two
///   forms share a prefix at all (Codex r2 F1). The boundary of the identical-prefix step can
///   be after a variable ('-' U+034F: two starters), so the compare does not see that the
///   ignorables right after it follow a variable, and gives them weight: '-' U+034F 'a' is
///   less than '-' U+034F U+0301 'a' at sensitivity accent. UTS #10 section 4 (Shifted) sets
///   those ignorables to zero: the two are equal, as their sort keys say (and the ICU4C sort
///   keys). Without this the result changed with the prefix length (a long common prefix
///   took the sort keys), and the order was not consistent: a = b, b = c, a > c (ECMA-262
///   `localeCompare` asks for a total order). With no common prefix there is no
///   identical-prefix step, and `compare_utf16` equals the sort keys.
///
/// The keys are Rust vectors that live only in this call (no GC slot).
fn icu_compare(c: &CollatorBorrowed<'_>, x: &[u16], y: &[u16]) -> Ordering {
    let shared = common_prefix(x, y);
    if shared == x.len() && shared == y.len() {
        return Ordering::Equal;
    }
    let shifted = c.resolved_options().alternate_handling == AlternateHandling::Shifted;
    let from = if shifted { 0 } else { boundary(x, shared) };
    icu_compare_all(c, shifted, &x[from..], &y[from..])
}

/// The number of code units that `x` and `y` have in common at their start.
fn common_prefix(x: &[u16], y: &[u16]) -> usize {
    const BLOCK: usize = 32;
    let blocks = |s| <[u16]>::as_chunks::<BLOCK>(s).0;
    let same = blocks(x)
        .iter()
        .zip(blocks(y))
        .take_while(|(a, b)| a == b)
        .count();
    let at = same * BLOCK;
    let rest = x[at..].iter().zip(&y[at..]);
    at + rest.take_while(|(a, b)| a == b).count()
}

/// The last place in the first `shared` units of `x` where [`icu_compare`] can start: behind a SPACE and before a
/// unit that is a starter, or is one after its decomposition, and that is in the shared part too. 0 if there is none.
///
/// A SPACE starts no contraction, ends none and is in no prefix rule, and it has a collation element of its own in
/// each collation of the data. So the elements of the two texts are those of the shared part, which are the same,
/// and then those of the rest: with no shifted variables the rest has the order of the whole, at each level. The
/// identical-prefix step of the ICU4X compare also starts at such a place or behind it.
fn boundary(x: &[u16], shared: usize) -> usize {
    // (a short part is as fast from its start)
    if shared < 8 {
        return 0;
    }
    x[..shared]
        .windows(2)
        .rposition(|w| w[0] == 0x20 && starts_with_a_starter(w[1]) && w[1] != 0x20)
        .map_or(0, |i| i + 1)
}

/// A unit of the most used scripts whose code point starts with a starter: Latin, Greek and Cyrillic letters, the
/// ideographs and the Hangul syllables.
fn starts_with_a_starter(u: u16) -> bool {
    matches!(u, 0..0x300 | 0x370..0x483 | 0x3400..0xA000 | 0xAC00..0xD7A4)
}

/// [`icu_compare`] of the whole of `x` and `y`.
fn icu_compare_all(c: &CollatorBorrowed<'_>, shifted: bool, x: &[u16], y: &[u16]) -> Ordering {
    let (x, y) = (stream_safe(x), stream_safe(y));
    let prefix = common_prefix(&x, &y);
    if prefix <= LONG_PREFIX && !(shifted && prefix > 0) {
        return c.compare_utf16(&x, &y);
    }
    if prefix == x.len() && prefix == y.len() {
        return Ordering::Equal;
    }
    sort_key(c, &x).cmp(&sort_key(c, &y))
}

/// The ICU4X sort key of `s` (a stream-safe form).
fn sort_key(c: &CollatorBorrowed<'_>, s: &[u16]) -> Vec<u8> {
    let mut key = Vec::with_capacity(s.len() * 3);
    let Ok(()) = c.write_sort_key_utf16_to(s, &mut key);
    key
}

// ---- the ASCII order of the root collation ----------------------------------------------------

/// The printable ASCII characters (U+0020 to U+007E) in the order of the CLDR root collation at
/// tertiary strength with non-ignorable variables, no case level and no numeric ordering: the
/// default options of `localeCompare`. A test makes the same order from the ICU4X data.
const ASCII_ORDER: &[u8; 95] = b" _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789\
aAbBcCdDeEfFgGhHiIjJkKlLmMnNoOpPqQrRsStTuUvVwWxXyYzZ";

/// The primary weight of each printable ASCII character: its place in [`ASCII_ORDER`], and the
/// same place for the two cases of a letter.
const ASCII_PRIMARY: [u8; 128] = {
    let mut t = [0u8; 128];
    let mut i = 0;
    while i < ASCII_ORDER.len() {
        let c = ASCII_ORDER[i];
        t[c as usize] = if c.is_ascii_uppercase() {
            i as u8 - 1
        } else {
            i as u8
        };
        i += 1;
    }
    t
};

/// The accents of the letters U+00C0 to U+00FF in the order of the root collation: acute, grave, circumflex, ring,
/// diaeresis, tilde, cedilla. A letter with none is before them.
///
/// `(letter, the forms with these accents; 0: there is none below U+0100)`, lower case. The upper case form is 0x20
/// less.
const ACCENTED: [(u8, [u8; 7]); 8] = [
    (b'a', [0xE1, 0xE0, 0xE2, 0xE5, 0xE4, 0xE3, 0]),
    (b'c', [0, 0, 0, 0, 0, 0, 0xE7]),
    (b'e', [0xE9, 0xE8, 0xEA, 0, 0xEB, 0, 0]),
    (b'i', [0xED, 0xEC, 0xEE, 0, 0xEF, 0, 0]),
    (b'n', [0, 0, 0, 0, 0, 0xF1, 0]),
    (b'o', [0xF3, 0xF2, 0xF4, 0, 0xF6, 0xF5, 0]),
    (b'u', [0xFA, 0xF9, 0xFB, 0, 0xFC, 0, 0]),
    (b'y', [0xFD, 0, 0, 0, 0, 0, 0]),
];

/// The weights of the characters below U+0100 that [`root_order`] knows: the primary one from bit 8 on (1 for
/// the first), the accent in the bits 1 to 3, and 1 for an upper case letter. 0: another character.
const WEIGHTS: [u16; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < ASCII_ORDER.len() {
        let c = ASCII_ORDER[i];
        t[c as usize] = (ASCII_PRIMARY[c as usize] as u16 + 1) << 8 | c.is_ascii_uppercase() as u16;
        i += 1;
    }
    let mut l = 0;
    while l < ACCENTED.len() {
        let (letter, forms) = ACCENTED[l];
        let mut a = 0;
        while a < forms.len() {
            if forms[a] != 0 {
                let accent = (a as u16 + 1) << 1;
                t[forms[a] as usize] = t[letter as usize] | accent;
                t[forms[a] as usize - 0x20] = t[letter as usize - 0x20] | accent;
            }
            a += 1;
        }
        l += 1;
    }
    // (U+00FF has no upper case form below U+0100)
    t[0xFF] = t[b'y' as usize] | 5 << 1;
    t
};

/// Whether each byte of `s` is a printable ASCII character.
#[inline]
fn is_printable_ascii(s: &[u8]) -> bool {
    // No early exit: the compiler makes a vector loop of it.
    s.iter()
        .fold(true, |ok, &b| ok & (b.wrapping_sub(0x20) < 0x5F))
}

/// Whether [`WEIGHTS`] has each byte of `s`.
fn all_known(s: &[u8]) -> bool {
    s.chunks(32)
        .all(|b| is_printable_ascii(b) || b.iter().all(|&b| WEIGHTS[usize::from(b)] != 0))
}

/// The most digits of a number in [`root_order`]. (ICU sorts more than 254 of them as several numbers.)
const MOST_DIGITS: usize = 200;

/// The order of two one-byte strings by the root collation with non-ignorable variables, no case level and no
/// case-first, at the sensitivity `level` (an index in SENSITIVITIES), and with numbers by their value if `NUMERIC`.
/// `None` if one has a character that [`WEIGHTS`] does not have.
///
/// ```text
/// each of these characters has one primary weight of its own (the root has no contraction
/// that starts with two of them, and none is ignorable), and an accented letter has the secondary
/// weight of its accent behind it:
///   primary    the first two characters with other primaries decide; a string that ends first
///              is less
///   secondary  the first two characters with other accents decide; no accent is less
///   tertiary   the first two characters with other cases decide: lower case is less
/// NUMERIC      a run of digits is one number: with no zeros at its start, more digits are greater
/// ```
fn root_order<const NUMERIC: bool>(x: &[u8], y: &[u8], level: u32) -> Option<Ordering> {
    let blocks = |s| <[u8]>::as_chunks::<32>(s).0;
    let same = blocks(x)
        .iter()
        .zip(blocks(y))
        .take_while(|(a, b)| a == b)
        .count();
    let mut at = 32 * same;
    // (a number has to be read from its first digit)
    while NUMERIC && at > 0 && x[at - 1].is_ascii_digit() {
        at -= 1;
    }
    // (one look at the shared part)
    let (all, rest) = (x, &y[at..]);
    if !(is_printable_ascii(all) && is_printable_ascii(rest) || all_known(all) && all_known(rest)) {
        return None;
    }
    if !NUMERIC {
        return Some(order_of_known(&x[at..], rest, level));
    }
    let (mut accent, mut case) = (Ordering::Equal, Ordering::Equal);
    let (mut i, mut j) = (at, at);
    let mut primary = Ordering::Equal;
    while let (Some(&a), Some(&b)) = (x.get(i), y.get(j)) {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let number = |s: &[u8]| s.iter().take_while(|b| b.is_ascii_digit()).count();
            let (m, n) = (number(&x[i..]), number(&y[j..]));
            if m.max(n) > MOST_DIGITS {
                return None;
            }
            let value = |s: &[u8]| s.iter().take_while(|&&b| b == b'0').count();
            let (a, b) = (&x[i..i + m], &y[j..j + n]);
            let (a, b) = (&a[value(a)..], &b[value(b)..]);
            primary = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
            i += m;
            j += n;
            if primary != Ordering::Equal {
                break;
            }
            continue;
        }
        (i, j) = (i + 1, j + 1);
        if a == b {
            continue;
        }
        let (p, q) = (WEIGHTS[usize::from(a)], WEIGHTS[usize::from(b)]);
        primary = (p >> 8).cmp(&(q >> 8));
        if primary != Ordering::Equal {
            break;
        }
        accent = accent.then((p & 0xE).cmp(&(q & 0xE)));
        case = case.then((p & 1).cmp(&(q & 1)));
    }
    // (one of the two has ended if no primary weight decided)
    let lengths = (x.len() - i).cmp(&(y.len() - j));
    Some(primary.then(lengths).then(at_level(level, accent, case)))
}

/// [`root_order`] of two texts of characters that [`WEIGHTS`] has, with no look at numbers.
#[inline(always)]
fn order_of_known(x: &[u8], y: &[u8], level: u32) -> Ordering {
    let (mut accent, mut case) = (Ordering::Equal, Ordering::Equal);
    for (&a, &b) in x.iter().zip(y) {
        if a == b {
            continue;
        }
        let (p, q) = (WEIGHTS[usize::from(a)], WEIGHTS[usize::from(b)]);
        if p >> 8 != q >> 8 {
            return p.cmp(&q);
        }
        accent = accent.then((p & 0xE).cmp(&(q & 0xE)));
        case = case.then((p & 1).cmp(&(q & 1)));
    }
    x.len().cmp(&y.len()).then(at_level(level, accent, case))
}

/// The secondary and the tertiary order `accent` and `case` as far as the sensitivity `level` counts them.
#[inline(always)]
fn at_level(level: u32, accent: Ordering, case: Ordering) -> Ordering {
    let counts = |bit: u32, o| {
        if level & bit != 0 { o } else { Ordering::Equal }
    };
    counts(1, accent).then(counts(2, case))
}

/// Whether the collator of [`make_collator`] for `data_locale` and `options` has the order of
/// [`root_order`]: the options are the default ones, or other ones for its `level` and `NUMERIC`, and the data of
/// the locale (through the locale fallback) is the root collation. Of the bits of its metadata only bits 0-1 (the
/// highest variable, which matters only when variables are shifted) can be set: no tailoring, no
/// reordering, no case-first and no shifted default.
fn has_root_ascii_order(data_locale: &str, options: Packed) -> bool {
    use icu_collator::provider::{Baked, CollationMetadataV1};
    use icu_provider::prelude::*;
    if options != Packed::new(false, options.level(), false, options.numeric(), 0, 0) {
        return false;
    }
    let prefs = CollatorPreferences::from(&icu_locale(data_locale));
    let locale = CollationMetadataV1::make_locale(prefs.locale_preferences);
    let req = DataRequest {
        id: DataIdentifierBorrowed::for_locale(&locale),
        ..Default::default()
    };
    DataProvider::<CollationMetadataV1>::load(&Baked, req)
        .is_ok_and(|r| r.payload.get().bits & !0b11 == 0)
}

thread_local! {
    /// Whether the default collator of this thread (the cache makes it once) has the order of
    /// [`ASCII_ORDER`]; `None` before the first compare.
    static DEFAULT_IS_ROOT_ASCII: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The result of [`locale_compare`] with `locales` and `options` undefined for two flat strings,
/// if both are printable ASCII and the collation of the default locale is the root one; else
/// `None`, and the caller runs [`locale_compare`]. No copy of the text and no ICU4X object. Not a
/// GC point, no JS.
pub fn locale_compare_ascii<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, FlatStr>,
    that: Local<'s, FlatStr>,
) -> Option<Ordering> {
    let root = DEFAULT_IS_ROOT_ASCII.get().unwrap_or_else(|| {
        let r = default_resolved(&resolve::default_locale(cx));
        let root = has_root_ascii_order(&r.locale, r.options);
        DEFAULT_IS_ROOT_ASCII.set(Some(root));
        root
    });
    if !root {
        return None;
    }
    match (cx.json_units(s), cx.json_units(that)) {
        // (names: too short to look for a shared part)
        (JsStr::Latin1(x), JsStr::Latin1(y))
            if x.len().min(y.len()) < 32 && is_printable_ascii(x) && is_printable_ascii(y) =>
        {
            Some(order_of_known(x, y, 3))
        }
        (JsStr::Latin1(x), JsStr::Latin1(y)) => root_order::<false>(x, y, 3),
        _ => None,
    }
}

/// CompareStrings ( collator, x, y ) (10.3.3.2) of the UTF-16 strings `x` and `y`.
/// Canonically equivalent strings compare as equal (the ICU4X collator normalizes); text
/// whose NFD has a run of more than 30 non-starters is compared in its stream-safe form
/// (`stream_safe`).
pub fn compare_strings(locale: &str, options: Packed, x: &[u16], y: &[u16]) -> Ordering {
    compare_with(collator_for(locale, options).as_deref(), x, y)
}

/// [`compare_strings`] with the collator `c`.
fn compare_with(c: Option<&Kept>, x: &[u16], y: &[u16]) -> Ordering {
    match c {
        Some(c) => icu_compare(&c.collator.as_borrowed(), x, y),
        // No data at all (not the case with the compiled data): the code-unit order.
        None => x.cmp(y),
    }
}

/// -1, 0 or 1 for `o` (the result of a compare function).
fn ordering_value(o: Ordering) -> i32 {
    match o {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

/// String.prototype.localeCompare ( that [ , locales [ , options ] ] ) (§19.1.1) steps 4-5
/// for `s` and `that` (the code units of steps 2-3): CompareStrings with a collator made as
/// Construct(%Intl.Collator%, « locales, options ») makes it. The construct is not
/// observable, so no JS object is made; with `locales` and `options` undefined the
/// resolution is the same each time (its option reads see a new null-prototype object), and
/// the default collator of the cache serves it.
pub fn locale_compare<'s>(
    cx: &mut Cx<'s>,
    s: &[u16],
    that: &[u16],
    locales: Local<'s>,
    options: Local<'s>,
) -> JsResult<Ordering> {
    if locales.is_undefined()
        && options.is_undefined()
        && let Some(c) = default_collator(cx)
    {
        return Ok(icu_compare(&c.as_borrowed(), s, that));
    }
    let r = initialize(cx, locales, options)?;
    Ok(compare_strings(&r.locale, r.options, s, that))
}

/// [`locale_compare`] with `locales` and `options` undefined for two flat strings of at most [`POLL_UNITS`] units,
/// with no copy of a two-byte text; `None` for longer ones.
pub fn locale_compare_flat<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, FlatStr>,
    that: Local<'s, FlatStr>,
) -> Option<Ordering> {
    let c = default_collator(cx)?;
    compare_flat(cx, s, that, |x, y| icu_compare(&c.as_borrowed(), x, y))
}

/// The most units of a text in [`compare_flat`]: the compare polls for no interrupt.
const FLAT_UNITS: usize = 4 * POLL_UNITS;

/// `compare` with the units of two flat strings of at most [`FLAT_UNITS`] units; `None` for longer ones. No GC
/// point.
fn compare_flat<'s>(
    cx: &Cx<'s>,
    x: Local<'s, FlatStr>,
    y: Local<'s, FlatStr>,
    compare: impl FnOnce(&[u16], &[u16]) -> Ordering,
) -> Option<Ordering> {
    let (x, y) = (cx.json_units(x), cx.json_units(y));
    if x.len() > FLAT_UNITS || y.len() > FLAT_UNITS {
        return None;
    }
    let (mut a, mut b) = ([0; WIDENED], [0; WIDENED]);
    let (a, b) = (widened(x, &mut a), widened(y, &mut b));
    Some(compare(&a, &b))
}

/// The most units of a one-byte text that [`widened`] puts into the buffer of the caller.
const WIDENED: usize = 64;

/// The units of `text`, with those of a one-byte text in `buffer` or in a vector.
fn widened<'a>(text: JsStr<'a>, buffer: &'a mut [u16; WIDENED]) -> Cow<'a, [u16]> {
    match text {
        JsStr::Utf16(u) => Cow::Borrowed(u),
        JsStr::Latin1(t) if t.len() <= WIDENED => {
            buffer.iter_mut().zip(t).for_each(|(u, &b)| *u = b.into());
            Cow::Borrowed(&buffer[..t.len()])
        }
        JsStr::Latin1(t) => Cow::Owned(t.iter().map(|&b| b.into()).collect()),
    }
}

/// The collator of [`locale_compare`] with `locales` and `options` undefined.
fn default_collator(cx: &mut Cx<'_>) -> Option<Rc<Collator>> {
    cache::get_or_make_default(Service::Collator, || {
        let r = default_resolved(&resolve::default_locale(cx));
        make_collator(&r.locale, r.options).or_else(|| make_collator("und", r.options))
    })
}

/// The resolution of InitializeCollator with `locales` and `options` undefined and the
/// default locale `locale` (an available locale, no extension).
fn default_resolved(locale: &str) -> Resolved {
    let case_first = CASE_FIRSTS
        .iter()
        .position(|c| *c == default_case_first(locale))
        .unwrap_or(0) as u32;
    Resolved {
        locale: locale.to_string(),
        options: Packed::new(
            false,
            3,
            default_ignore_punctuation(locale),
            false,
            case_first,
            0,
        ),
    }
}

// ---- the builtins -----------------------------------------------------------------------------

/// Intl.Collator ( [ locales [ , options ] ] ) (10.1.1). NewTarget undefined is allowed (step
/// 1 uses the active function object).
fn constructor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If NewTarget is undefined, let newTarget be the active function object, else let
    //    newTarget be NewTarget.
    let nt = match new_target.as_object() {
        Some(nt) => nt,
        None => args.callee().into(),
    };
    // 2-3. Let collator be ? OrdinaryCreateFromConstructor(newTarget,
    //      "%Intl.Collator.prototype%", internalSlotsList).
    let proto = cx.get_prototype_from_constructor(nt, IntrinsicId::IntlCollatorPrototype)?;
    let collator = cx.new_object_with_slots(proto, CLASS, SLOTS);
    // 4-32. InitializeCollator.
    let r = initialize(cx, args.get(0), args.get(1))?;
    let locale = cx.new_string(&r.locale)?;
    cx.set_slot(collator, CLASS, SLOT_LOCALE, locale)?;
    cx.set_slot(
        collator,
        CLASS,
        SLOT_OPTIONS,
        Local::int32(r.options.0 as i32),
    )?;
    // 33. Return collator.
    Ok(collator.into())
}

/// Intl.Collator.supportedLocalesOf ( locales [ , options ] ) (10.2.2).
fn supported_locales_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let availableLocales be %Intl.Collator%.[[AvailableLocales]].
    // 2. Let requestedLocales be ? CanonicalizeLocaleList(locales).
    let requested = tag::canonicalize_locale_list(cx, args.get(0))?;
    // 3. Return ? FilterLocales(availableLocales, requestedLocales, options).
    resolve::supported_locales(cx, &requested, args.get(1))
}

/// The `[[Locale]]` text and the packed options of the collator `o` (TypeError if `o` is not
/// an Intl.Collator: RequireInternalSlot(collator, `[[InitializedCollator]]`)).
fn read<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> JsResult<(String, Packed)> {
    let locale = cx.slot(o, CLASS, SLOT_LOCALE)?;
    let options = cx.slot(o, CLASS, SLOT_OPTIONS)?;
    let locale = cx.to_rust_string(locale)?;
    Ok((locale, Packed(options.as_int32().unwrap_or(0) as u32)))
}

/// get Intl.Collator.prototype.compare (10.3.3).
fn get_compare<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1-2. Let collator be the this value; ? RequireInternalSlot(collator,
    //      [[InitializedCollator]]).
    let bound = cx.slot(this, CLASS, SLOT_BOUND_COMPARE)?;
    // 3. If collator.[[BoundCompare]] is undefined, then
    if bound.is_undefined() {
        // a-b. Let F be a new built-in function object as defined in 10.3.3.1 (length 2,
        //      name ""), with F.[[Collator]] collator (the closure data).
        let f = cx.new_builtin_closure(compare_function, "", 2, this);
        // c. Set collator.[[BoundCompare]] to F.
        cx.set_slot(this, CLASS, SLOT_BOUND_COMPARE, f)?;
        return Ok(f.into());
    }
    // 4. Return collator.[[BoundCompare]].
    Ok(bound)
}

/// A Collator compare function (10.3.3.1).
fn compare_function<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1-2. Let collator be F.[[Collator]] (an Intl.Collator).
    let collator = cx.closure_data(args.callee());
    // 3-6. Let X be ? ToString(x); let Y be ? ToString(y).
    let x = cx.to_string(args.get(0))?;
    let y = cx.to_string(args.get(1))?;
    let locale = cx.slot(collator, CLASS, SLOT_LOCALE)?;
    let locale = cx.to_string(locale)?;
    let options = cx.slot(collator, CLASS, SLOT_OPTIONS)?;
    let options = Packed(options.as_int32().unwrap_or(0) as u32);
    // GC points: the strings live in this frame.
    let (flat_x, flat_y): (Local<'s, FlatStr>, Local<'s, FlatStr>) =
        (cx.flatten(x)?, cx.flatten(y)?);
    let locale = cx.flatten(locale)?;
    // (a locale is ASCII text)
    let locale = match cx.json_units(locale) {
        JsStr::Latin1(t) => core::str::from_utf8(t).unwrap_or("und"),
        JsStr::Utf16(_) => "und",
    };
    let c = collator_for(locale, options);
    if let Some(kept) = &c {
        if let (JsStr::Latin1(x), JsStr::Latin1(y)) = (cx.json_units(flat_x), cx.json_units(flat_y))
            && let Some(o) = kept.root_order(locale, options, x, y)
        {
            return Ok(Local::int32(ordering_value(o)));
        }
        let compare = |x: &[u16], y: &[u16]| icu_compare(&kept.collator.as_borrowed(), x, y);
        if let Some(o) = compare_flat(cx, flat_x, flat_y, compare) {
            return Ok(Local::int32(ordering_value(o)));
        }
    }
    let x = units(cx, x)?;
    let y = units(cx, y)?;
    // 7. Return CompareStrings(collator, X, Y).
    Ok(Local::int32(ordering_value(compare_with(
        c.as_deref(),
        &x,
        &y,
    ))))
}

/// Intl.Collator.prototype.resolvedOptions ( ) (10.3.4).
fn resolved_options<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1-2. Let collator be the this value; ? RequireInternalSlot(collator,
    //      [[InitializedCollator]]).
    let (locale, p) = read(cx, this)?;
    // 3. Let options be OrdinaryObjectCreate(%Object.prototype%).
    let o = cx.new_object();
    // 4. For each row of Table 4, in table order: CreateDataPropertyOrThrow(options, p, v).
    let v = cx.new_string(&locale)?;
    cx.create_data_property_or_throw(o, "locale", v)?;
    for (key, value) in [("usage", p.usage()), ("sensitivity", p.sensitivity())] {
        let v = cx.new_string(value)?;
        cx.create_data_property_or_throw(o, key, v)?;
    }
    cx.create_data_property_or_throw(
        o,
        "ignorePunctuation",
        Local::boolean(p.ignore_punctuation()),
    )?;
    let v = cx.new_string(p.collation())?;
    cx.create_data_property_or_throw(o, "collation", v)?;
    cx.create_data_property_or_throw(o, "numeric", Local::boolean(p.numeric()))?;
    let v = cx.new_string(p.case_first())?;
    cx.create_data_property_or_throw(o, "caseFirst", v)?;
    // 5. Return options.
    Ok(o.into())
}

// ---- the search collations (INTL-V2-D17 Form A, INTL-W4-CLDR) ---------------------------------

/// The search collations (`usage: "search"`, `-u-co-search`): the table of
/// `cldr::collator_search`, made by `tools/cldr-tables collator-search` from the ICU export data
/// of the ICU4X 2.4 compiled data, and the data provider of a search collator.
///
/// ```text
/// Collator::try_new_unstable(&SearchProvider, prefs (co "search"), options)
///   CollationMetadataV1, CollationTailoringV1 with a "search*" type ─► SEARCH_COLLATIONS
///                                    (the locale fallback chain of the compiled data, "und" last)
///   every other request (root, jamo, diacritics, reordering, NFD) ─► the compiled data
/// ```
///
/// The table is plain data (no `unsafe`, as the crate asks): a load makes the data struct with
/// the checked constructors (`CodePointTrie::try_new`, owned `ZeroVec`s). The search data has
/// no diacritics or reordering entry (the generator checks it), so the compiled data serves
/// those markers. A collator is made once per locale and options (`crate::cache`).
pub(crate) mod search {
    use icu_collator::provider::{
        Baked, CollationData, CollationDiacriticsV1, CollationJamoV1, CollationMetadata,
        CollationMetadataV1, CollationReorderingV1, CollationRootV1, CollationSpecialPrimariesV1,
        CollationTailoringV1,
    };
    use icu_collections::codepointtrie::{CodePointTrie, CodePointTrieHeader, TrieType};
    use icu_locale::LocaleFallbacker;
    use icu_normalizer::provider::{NormalizerNfdDataV1, NormalizerNfdTablesV1};
    use icu_provider::prelude::*;
    use zerovec::ZeroVec;

    use crate::cldr::collator_search::SEARCH_COLLATIONS;

    /// The parts of a `CodePointTrie<u32>`: the `CodePointTrieHeader` fields, the index and
    /// the data.
    #[derive(Debug)]
    pub(crate) struct SearchTrie {
        /// `high_start`.
        pub(crate) high_start: u32,
        /// `shifted12_high_start`.
        pub(crate) shifted12_high_start: u16,
        /// `index3_null_offset`.
        pub(crate) index3_null_offset: u16,
        /// `data_null_offset`.
        pub(crate) data_null_offset: u32,
        /// `null_value`.
        pub(crate) null_value: u32,
        /// `trie_type`: `Small` if true, else `Fast`.
        pub(crate) small: bool,
        /// The index array.
        pub(crate) index: &'static [u16],
        /// The data array.
        pub(crate) data: &'static [u32],
    }

    /// One search collation: a data id (locale, collation type) with its `CollationMetadata`
    /// bits and its `CollationData` (the tailoring).
    #[derive(Debug)]
    pub(crate) struct SearchCollation {
        /// The data locale ("und", "de", "sr-Latn").
        pub(crate) locale: &'static str,
        /// The collation type ("search", "searchjl").
        pub(crate) collation: &'static str,
        /// `CollationMetadata::bits`.
        pub(crate) metadata: u32,
        /// `CollationData::trie`.
        pub(crate) trie: SearchTrie,
        /// `CollationData::ce32s`.
        pub(crate) ce32s: &'static [u32],
        /// `CollationData::ces`.
        pub(crate) ces: &'static [u64],
        /// `CollationData::contexts`.
        pub(crate) contexts: &'static [u16],
    }

    impl SearchCollation {
        /// The `CollationData` of this record (an error if the trie parts do not check).
        pub(crate) fn data(&self) -> Result<CollationData<'static>, DataError> {
            let t = &self.trie;
            let header = CodePointTrieHeader {
                high_start: t.high_start,
                shifted12_high_start: t.shifted12_high_start,
                index3_null_offset: t.index3_null_offset,
                data_null_offset: t.data_null_offset,
                null_value: t.null_value,
                trie_type: if t.small {
                    TrieType::Small
                } else {
                    TrieType::Fast
                },
            };
            let trie = CodePointTrie::try_new(
                header,
                ZeroVec::alloc_from_slice(t.index),
                ZeroVec::alloc_from_slice(t.data),
            )
            .map_err(|_| DataError::custom("search collation trie"))?;
            Ok(CollationData {
                trie,
                ces: ZeroVec::alloc_from_slice(self.ces),
                ce32s: ZeroVec::alloc_from_slice(self.ce32s),
                contexts: ZeroVec::alloc_from_slice(self.contexts),
            })
        }
    }

    /// The record of the collation type of `req` on the locale fallback chain of its locale
    /// (`M`'s fallback config: the chain of the compiled data), or a not-found error.
    fn find<M: DataMarker>(req: DataRequest) -> Result<&'static SearchCollation, DataError> {
        let attrs = req.id.marker_attributes.as_str();
        let fallbacker = LocaleFallbacker::new().for_config(M::INFO.fallback_config);
        let mut it = fallbacker.fallback_for(*req.id.locale);
        loop {
            let locale = it.get();
            if let Some(r) = SEARCH_COLLATIONS
                .iter()
                .find(|r| r.collation == attrs && locale.strict_cmp(r.locale.as_bytes()).is_eq())
            {
                return Ok(r);
            }
            if locale.is_unknown() {
                return Err(DataErrorKind::IdentifierNotFound.with_req(M::INFO, req));
            }
            it.step();
        }
    }

    /// Whether `req` asks for a search collation type ("search", "searchjl").
    fn is_search(req: &DataRequest) -> bool {
        req.id.marker_attributes.as_str().starts_with("search")
    }

    /// The data provider of a search collator: the search table for the metadata and the
    /// tailoring of a "search*" type, the compiled data for the rest.
    pub(crate) struct SearchProvider;

    impl DataProvider<CollationMetadataV1> for SearchProvider {
        fn load(&self, req: DataRequest) -> Result<DataResponse<CollationMetadataV1>, DataError> {
            if !is_search(&req) {
                return Baked.load(req);
            }
            let r = find::<CollationMetadataV1>(req)?;
            Ok(DataResponse {
                metadata: Default::default(),
                payload: DataPayload::from_owned(CollationMetadata { bits: r.metadata }),
            })
        }
    }

    impl DataProvider<CollationTailoringV1> for SearchProvider {
        fn load(&self, req: DataRequest) -> Result<DataResponse<CollationTailoringV1>, DataError> {
            if !is_search(&req) {
                return Baked.load(req);
            }
            let data = find::<CollationTailoringV1>(req)?.data()?;
            Ok(DataResponse {
                metadata: Default::default(),
                payload: DataPayload::from_owned(data),
            })
        }
    }

    /// The markers that the compiled data serves for every request.
    macro_rules! compiled {
        ($($provider:expr => $($marker:ty),+;)+) => {
            $($(
                impl DataProvider<$marker> for SearchProvider {
                    fn load(&self, req: DataRequest) -> Result<DataResponse<$marker>, DataError> {
                        $provider.load(req)
                    }
                }
            )+)+
        };
    }

    compiled! {
        Baked => CollationRootV1, CollationSpecialPrimariesV1, CollationJamoV1,
            CollationDiacriticsV1, CollationReorderingV1;
        icu_normalizer::provider::Baked => NormalizerNfdDataV1, NormalizerNfdTablesV1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::available;
    use icu_collator::options::{AlternateHandling, CaseLevel, Strength};

    /// A small seeded generator (xorshift64*), so the pairs are the same on every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// The text parts of the random pairs: contractions ("ch", "dz", "ll"), U+00DF, Hangul
    /// syllables and jamo, kana and U+30FC, digits, U+0301, U+0316, U+034F CGJ, U+FFFD, a lone
    /// surrogate, case and punctuation.
    const PARTS: &[&str] = &[
        "a", "b", "c", "h", "d", "z", "l", "s", "i", "e", "A", "C", "ch", "Ch", "dz", "ll", "ss",
        "\u{df}", "\u{e9}", "\u{c5}", "\u{ac00}", "\u{ac01}", "\u{1100}", "\u{1161}", "\u{304b}",
        "\u{304c}", "\u{30ab}", "\u{30fc}", "0", "1", "9", "10", "\u{301}", "\u{316}", "\u{34f}",
        "\u{fffd}", "-", " ", "'",
    ];

    /// A random string of 0 to `max` parts (a lone surrogate now and then).
    fn random_text(r: &mut Rng, max: usize) -> Vec<u16> {
        let mut out = Vec::new();
        for _ in 0..r.below(max + 1) {
            if r.below(64) == 0 {
                out.push(0xD800);
            } else {
                out.extend(PARTS[r.below(PARTS.len())].encode_utf16());
            }
        }
        out
    }

    /// The sort-key order equals `compare_utf16` (UTS #10 S3, S4), so the long-prefix path of
    /// [`icu_compare`] gives the same results: random pairs with a common prefix, for 11
    /// locales and 6 option sets (the verifier's 5: default, primary, secondary + numeric,
    /// identical, quaternary + numeric; and the ep9 "case" + ignorePunctuation form: primary,
    /// case level, shifted, upper first). 400 pairs per set (26,400) in the test run;
    /// `EP9_SORT_KEY_PAIRS=4000` gives the 264,000 of the evidence run.
    #[test]
    fn sort_keys_order_as_compare_on_random_pairs() {
        let per_set: usize = std::env::var("EP9_SORT_KEY_PAIRS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(400);
        let locales = [
            "en",
            "cs",
            "sk",
            "ja",
            "de-u-co-phonebk",
            "fr-CA",
            "es-u-co-trad",
            "ko",
            "sv",
            "hu",
            "ca",
        ];
        let sets: [(Strength, bool, CaseLevel, bool, bool); 6] = [
            (Strength::Tertiary, false, CaseLevel::Off, false, false),
            (Strength::Primary, false, CaseLevel::Off, false, false),
            (Strength::Secondary, true, CaseLevel::Off, false, false),
            (Strength::Identical, false, CaseLevel::Off, false, false),
            (Strength::Quaternary, true, CaseLevel::Off, false, false),
            (Strength::Primary, false, CaseLevel::On, true, true),
        ];
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut pairs, mut diffs, mut long) = (0usize, Vec::new(), 0usize);
        for l in locales {
            for (strength, numeric, case_level, shifted, upper) in sets {
                let mut prefs =
                    CollatorPreferences::from(&icu_locale_core::Locale::try_from_str(l).unwrap());
                if numeric {
                    prefs.numeric_ordering = Some(CollationNumericOrdering::True);
                }
                if upper {
                    prefs.case_first = Some(CollationCaseFirst::Upper);
                }
                let mut o = CollatorOptions::default();
                o.strength = Some(strength);
                o.case_level = Some(case_level);
                if shifted {
                    o.alternate_handling = Some(AlternateHandling::Shifted);
                }
                let c = icu_collator::Collator::try_new(prefs, o).unwrap();
                for i in 0..per_set {
                    let prefix = random_text(&mut r, 6);
                    let mut x = prefix.clone();
                    x.extend(random_text(&mut r, 6));
                    let mut y = prefix;
                    y.extend(random_text(&mut r, 6));
                    let want = c.compare_utf16(&x, &y);
                    if sort_key(&c, &x).cmp(&sort_key(&c, &y)) != want {
                        diffs.push(format!("{l} {strength:?} {x:04x?} {y:04x?} {want:?}"));
                    }
                    // Every 50th pair also goes through icu_compare with a common prefix of
                    // 1,100 parts in front (the sort-key path).
                    if i % 50 == 0 {
                        let mut head: Vec<u16> = Vec::new();
                        while head.len() <= LONG_PREFIX {
                            head.extend(PARTS[r.below(PARTS.len())].encode_utf16());
                        }
                        let (hx, hy) = ([&head[..], &x].concat(), [&head[..], &y].concat());
                        let want = c.compare_utf16(&stream_safe(&hx), &stream_safe(&hy));
                        if icu_compare(&c, &hx, &hy) != want {
                            diffs.push(format!("long {l} {strength:?} {x:04x?} {y:04x?}"));
                        }
                        long += 1;
                    }
                    pairs += 1;
                }
            }
        }
        eprintln!(
            "sort keys: {pairs} pairs, {long} long-prefix pairs, {} differences",
            diffs.len()
        );
        assert!(pairs >= 20_000);
        assert!(
            diffs.is_empty(),
            "{} differences: {:?}",
            diffs.len(),
            &diffs[..diffs.len().min(5)]
        );
    }

    /// UTF-16 of `s`.
    fn u16s(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// The sign of the sort-key order of the stream-safe forms of `x` and `y` (the UTS #10
    /// order, S3 and S4) with the "en" collator of `p`.
    fn key_order(p: Packed, x: &[u16], y: &[u16]) -> Ordering {
        let c = collator_for("en", p).unwrap();
        let c = c.collator.as_borrowed();
        sort_key(&c, &stream_safe(x)).cmp(&sort_key(&c, &stream_safe(y)))
    }

    /// `x` and `y` with 1,025 'b' in front of each (a common prefix past [`LONG_PREFIX`]).
    fn long(x: &[u16]) -> Vec<u16> {
        let mut v = u16s(&"b".repeat(1025));
        v.extend_from_slice(x);
        v
    }

    /// Codex r2 F1: with `ignorePunctuation` (shifted), '-' U+034F 'a' and '-' U+034F U+0301 'a'
    /// are equal by UTS #10 section 4 (the ignorables right after a variable get zero weight),
    /// and so by their sort keys, at each sensitivity and with numeric. The old compare path
    /// gave -1 at accent, variant and numeric for the short pair and 0 for the long one (the
    /// sort keys). node v26.13.0 (ICU4C `ucol_strcoll`) gives -1 at both lengths: its
    /// identical-prefix step has the same back-up as ICU4X, and its own sort keys give 0 (the
    /// verifier's C probe), so node is not a total order there (see
    /// `shifted_compare_is_a_total_order`). ep9 follows UTS #10 and the sort keys. Without
    /// `ignorePunctuation` (control) the pair is -1 (base and case 0) at both lengths.
    #[test]
    fn shifted_compare_with_a_common_prefix_follows_the_sort_keys() {
        let x = u16s("-\u{34f}a");
        let y = u16s("-\u{34f}\u{301}a");
        // (sensitivity index: base, accent, case, variant; numeric)
        for (s, numeric) in [(0, false), (1, false), (2, false), (3, false), (3, true)] {
            let shifted = Packed::new(false, s, true, numeric, 0, 0);
            let short = compare_strings("en", shifted, &x, &y);
            let long_ = compare_strings("en", shifted, &long(&x), &long(&y));
            assert_eq!(short, Ordering::Equal, "shifted {s} {numeric}");
            assert_eq!(long_, Ordering::Equal, "shifted long {s} {numeric}");
            assert_eq!(key_order(shifted, &x, &y), Ordering::Equal);
            let plain = Packed::new(false, s, false, numeric, 0, 0);
            let want = if s == 0 || s == 2 {
                Ordering::Equal
            } else {
                Ordering::Less
            };
            assert_eq!(compare_strings("en", plain, &x, &y), want, "plain {s}");
            assert_eq!(
                compare_strings("en", plain, &long(&x), &long(&y)),
                want,
                "plain long {s}"
            );
            // The same behind a SPACE, the variable where [`boundary`] cuts the shared part of a plain collator.
            let (x, y) = (
                u16s("aaaaaaaaaaaa \u{ad}\u{301}b"),
                u16s("aaaaaaaaaaaa \u{ad}b"),
            );
            assert_eq!(boundary(&x, common_prefix(&x, &y)), 13);
            assert_eq!(compare_strings("en", shifted, &x, &y), Ordering::Equal);
        }
    }

    /// Codex r2 F1, the stream-safe case (43357dea): '-' + 31 U+0301 + 'a' and '-' + 32
    /// U+0301 + 'a' (shifted, variant). The stream-safe form puts CGJ CGJ after 30 marks, and
    /// two CGJs are a safe boundary for the identical-prefix step inside a run that follows a
    /// variable: the old short path gave -1. By UTS #10 (and the sort keys) every mark after
    /// the '-' has zero weight: 0 at both lengths, as for 28 to 30 marks. node gives 0.
    #[test]
    fn shifted_compare_of_a_long_run_after_a_variable() {
        let p = Packed::new(false, 3, true, false, 0, 0);
        for n in [28, 30, 31, 40] {
            let x = u16s(&format!("-{}a", "\u{301}".repeat(n)));
            let y = u16s(&format!("-{}a", "\u{301}".repeat(n + 1)));
            assert_eq!(compare_strings("en", p, &x, &y), Ordering::Equal, "{n}");
            assert_eq!(
                compare_strings("en", p, &long(&x), &long(&y)),
                Ordering::Equal,
                "long {n}"
            );
        }
    }

    /// Codex r2 F1: a = '-' U+034F U+0301 'a', b = '_' U+034F 'a', c = '-' U+034F 'a' (shifted,
    /// variant). The old compare gave a = b, b = c and a > c, which is not a consistent
    /// comparator (ECMA-262 `localeCompare`: "a total ordering on the set of all Strings").
    /// Now all three are equal (UTS #10). node gives 0, 0, 1 (its compare has the old back-up).
    #[test]
    fn shifted_compare_is_a_total_order() {
        let p = Packed::new(false, 3, true, false, 0, 0);
        let (a, b, c) = (
            u16s("-\u{34f}\u{301}a"),
            u16s("_\u{34f}a"),
            u16s("-\u{34f}a"),
        );
        let r = [
            compare_strings("en", p, &a, &b),
            compare_strings("en", p, &b, &c),
            compare_strings("en", p, &a, &c),
        ];
        assert_eq!(r, [Ordering::Equal; 3]);
    }

    /// The verifier's deterministic set of Codex r2 F1 (gen.js: xorshift32, seed 0x9E3779B9;
    /// 17 symbols: variables, CGJ, U+0000, U+00AD, accents, letters, digits; a shared prefix of
    /// 0-3 symbols; a third of the pairs are x with one symbol put in): 20,000 pairs, "en",
    /// sensitivity base, accent, case, variant and numeric, each with and without
    /// `ignorePunctuation`. On each pair the short path and the sort-key order give the same
    /// sign, and so does the long path (1,025 'b' in front) on every 20th pair (on every pair
    /// with `EP9_VERIFIER_SET_ALL=1`: the evidence run of the INTL W1 fixer r4; a debug build
    /// makes two sort keys of 1,030 code units per long pair): 0 differences. The old code had 37 pairs per
    /// shifted accent, variant and numeric set where the short path differed from the sort
    /// keys. node v26.13.0 differs from the sort keys (UTS #10) on 45 pairs of each of those
    /// sets, at both lengths: each has a variable, then ignorables, then an accent, in the
    /// shared prefix, where ICU4C `ucol_strcoll` has the same identical-prefix back-up (not a
    /// total order there; the ICU4C sort keys agree with ep9). The set is the one node made
    /// (a hash of its 20,000 pairs).
    #[test]
    fn short_and_long_paths_agree_on_the_verifier_set() {
        const SYMBOLS: [u16; 17] = [
            0x2D, 0x20, 0x5F, 0x2E, 0x34F, 0x301, 0x316, 0x61, 0x62, 0x41, 0x31, 0x32, 0xE9, 0xAD,
            0x63, 0x68, 0x00,
        ];
        let mut st: u32 = 0x9E37_79B9;
        let mut rnd = |n: usize| {
            st ^= st << 13;
            st ^= st >> 17;
            st ^= st << 5;
            (st % n as u32) as usize
        };
        fn word(n: usize, rnd: &mut impl FnMut(usize) -> usize) -> Vec<u16> {
            (0..n).map(|_| SYMBOLS[rnd(SYMBOLS.len())]).collect()
        }
        let mut pairs: Vec<(Vec<u16>, Vec<u16>)> = Vec::new();
        for _ in 0..20_000 {
            let n = rnd(4);
            let pre = word(n, &mut rnd);
            let n = 1 + rnd(5);
            let x = [&pre[..], &word(n, &mut rnd)].concat();
            let n = 1 + rnd(5);
            let mut y = [&pre[..], &word(n, &mut rnd)].concat();
            if rnd(3) == 0 {
                let k = rnd(x.len() + 1);
                y = [&x[..k], &[SYMBOLS[rnd(SYMBOLS.len())]], &x[k..]].concat();
            }
            pairs.push((x, y));
        }
        // FNV-1a over the code units, 0xFFFF after each string: the node dump's value.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for (x, y) in &pairs {
            for w in [x, y] {
                for &u in w.iter().chain(&[0xFFFF]) {
                    h ^= u64::from(u);
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        assert_eq!(h, 0x020d_7695_a8f2_4297, "not the verifier's set");
        let every = if std::env::var_os("EP9_VERIFIER_SET_ALL").is_some() {
            1
        } else {
            20
        };
        let (mut diffs, mut longs) = (Vec::new(), 0usize);
        for shifted in [true, false] {
            for (s, numeric) in [(0, false), (1, false), (2, false), (3, false), (3, true)] {
                let p = Packed::new(false, s, shifted, numeric, 0, 0);
                for (i, (x, y)) in pairs.iter().enumerate() {
                    let short = compare_strings("en", p, x, y);
                    let mut bad = short != key_order(p, x, y);
                    if i % every == 0 {
                        bad |= short != compare_strings("en", p, &long(x), &long(y));
                        longs += 1;
                    }
                    if bad {
                        diffs.push(format!("{shifted} {s} {numeric} {x:04x?} {y:04x?}"));
                    }
                }
            }
        }
        eprintln!(
            "verifier set: {} pairs x 10 sets, {longs} long pairs, {} differences",
            pairs.len(),
            diffs.len()
        );
        assert!(
            diffs.is_empty(),
            "{} differences: {:?}",
            diffs.len(),
            &diffs[..diffs.len().min(5)]
        );
    }

    /// The `kf` and `ignorePunctuation` defaults ([`UPPER_FIRST`], [`SHIFTED`]) equal the
    /// ICU4X data defaults for every available locale, and no locale has another default
    /// strength or case level (the constructor sets both from `sensitivity`).
    #[test]
    fn locale_defaults_match_the_icu4x_data() {
        let mut bad = Vec::new();
        for l in available::locales() {
            let prefs = CollatorPreferences::from(&icu_locale(l));
            let c = icu_collator::Collator::try_new(prefs, CollatorOptions::default()).unwrap();
            let r = c.resolved_options();
            let case_first = match r.case_first {
                CollationCaseFirst::Upper => "upper",
                CollationCaseFirst::Lower => "lower",
                _ => "false",
            };
            let shifted = r.alternate_handling == AlternateHandling::Shifted;
            if case_first != default_case_first(l)
                || shifted != default_ignore_punctuation(l)
                || r.strength != Strength::Tertiary
                || r.case_level != CaseLevel::Off
            {
                bad.push(l.as_str());
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
        assert!(available::locales().len() > 700);
    }

    /// The collation types per locale equal node v26.13.0's
    /// `new Intl.Locale(l).getCollations()`, except "searchjl" of "ko" (the ICU4X baked data
    /// has no search tailorings, INTL-I1 §5.3 row 12) and "phonetic" of "ln" (the compiled
    /// data is CLDR "recommended", which has no "ln" tailoring; INTL-I1-D4).
    #[test]
    fn collations_per_locale_match_node() {
        for (l, want) in [
            ("en", "emoji,eor"),
            ("und", "emoji,eor"),
            ("de", "emoji,eor,phonebk"),
            ("de-CH", "emoji,eor,phonebk"),
            ("de-AT", "emoji,eor,phonebk"),
            ("zh", "emoji,eor,pinyin,stroke,unihan,zhuyin"),
            ("zh-Hant", "emoji,eor,pinyin,stroke,unihan,zhuyin"),
            ("ja", "emoji,eor,unihan"),
            ("ko", "emoji,eor,unihan"),
            ("es", "emoji,eor,trad"),
            ("ar", "compat,emoji,eor"),
            ("si", "dict,emoji,eor"),
            ("sv", "emoji,eor,trad"),
            ("fi", "emoji,eor,trad"),
            ("ln", "emoji,eor"),
            ("bn", "emoji,eor,trad"),
            ("hi", "emoji,eor"),
            ("fr", "emoji,eor"),
        ] {
            assert_eq!(collations_of(l).join(","), want, "{l}");
        }
    }

    /// Each value of `supportedValuesOf("collation")` (`available::COLLATIONS`) is a
    /// collation type of the data for a locale of the test262 list
    /// (`collations-accepted-by-Collator.js`), and no other type is (the INTL W1 fixer
    /// dropped "phonetic" and "searchjl" from the list: the compiled data has no tailoring
    /// for them; see `collations_per_locale_match_node`).
    #[test]
    fn supported_collations_are_the_data_types() {
        let locales = ["en", "ar", "de", "es", "hi", "ko", "ln", "si", "sv", "zh"];
        let mut in_data: Vec<&str> = locales.iter().flat_map(|l| collations_of(l)).collect();
        in_data.sort_unstable();
        in_data.dedup();
        assert_eq!(in_data, available::COLLATIONS);
    }

    #[test]
    fn packed_options_round_trip() {
        for search in [false, true] {
            for s in 0..4 {
                for ip in [false, true] {
                    for n in [false, true] {
                        for cf in 0..3 {
                            for co in 0..=COLLATION_TYPES.len() as u32 {
                                let p = Packed::new(search, s, ip, n, cf, co);
                                assert_eq!(p.usage(), if search { "search" } else { "sort" });
                                assert_eq!(p.sensitivity(), SENSITIVITIES[s as usize]);
                                assert_eq!(p.ignore_punctuation(), ip);
                                assert_eq!(p.numeric(), n);
                                assert_eq!(p.case_first(), CASE_FIRSTS[cf as usize]);
                                let want = if co == 0 {
                                    "default"
                                } else {
                                    COLLATION_TYPES[co as usize - 1]
                                };
                                assert_eq!(p.collation(), want);
                                assert_eq!(p.key(), u64::from(p.0));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unicode_type_values() {
        for ok in ["phonebk", "abc", "a1b2c3d4", "abc-defgh", "PHONEBK"] {
            assert!(is_unicode_type(ok), "{ok}");
        }
        for bad in [
            "",
            "ab",
            "abcdefghi",
            "abc-",
            "-abc",
            "abc--def",
            "ab_cd",
            "a\u{e9}cd",
        ] {
            assert!(!is_unicode_type(bad), "{bad}");
        }
    }

    /// Every record of the search table makes its CollationData (the trie parts check) and a
    /// collator for its locale and type (the diacritics and reordering data that its metadata
    /// asks for load), the ids are sorted and unique, and the root ("und") has a search
    /// tailoring, so the locale fallback of a search collator always ends at a record.
    #[test]
    fn search_table_records_make_their_data() {
        use crate::cldr::collator_search::SEARCH_COLLATIONS;
        for w in SEARCH_COLLATIONS.windows(2) {
            assert!(
                (w[0].locale, w[0].collation) < (w[1].locale, w[1].collation),
                "{} {}",
                w[0].locale,
                w[1].locale
            );
        }
        for r in &SEARCH_COLLATIONS {
            assert!(r.collation.starts_with("search"), "{}", r.collation);
            let d = r.data().unwrap();
            assert_eq!(d.ce32s.len(), r.ce32s.len());
            let mut prefs = CollatorPreferences::from(&icu_locale(r.locale));
            prefs.collation_type = Some(
                CollationType::try_from(
                    &icu_locale_core::extensions::unicode::Value::try_from_str(r.collation)
                        .unwrap(),
                )
                .unwrap(),
            );
            let c = Collator::try_new_unstable(
                &search::SearchProvider,
                prefs,
                CollatorOptions::default(),
            );
            assert!(c.is_ok(), "{} {}", r.locale, r.collation);
        }
        assert!(
            SEARCH_COLLATIONS
                .iter()
                .any(|r| r.locale == "und" && r.collation == "search")
        );
    }

    /// A search collator (usage bit set) compares with the search tailoring of its locale, or
    /// of the root through the locale fallback; the sort collator of the same options does
    /// not (node v26.13.1 gives the same results). The cache keeps the two apart.
    #[test]
    fn search_collators_take_the_search_tailoring() {
        let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let cmp = |locale: &str, p: Packed, a: &str, b: &str| {
            ordering_value(compare_strings(locale, p, &u(a), &u(b)))
        };
        let search = Packed::new(true, 3, false, false, 0, 0);
        let sort = Packed::new(false, 3, false, false, 0, 0);
        let base = Packed::new(true, 0, false, false, 0, 0);
        assert_eq!(cmp("de", search, "AE", "\u{c4}"), -1);
        assert_eq!(cmp("de", sort, "AE", "\u{c4}"), 1);
        // Again, with the sort collator in the cache: the usage is part of the cache key.
        assert_eq!(cmp("de", search, "AE", "\u{c4}"), -1);
        assert_eq!(cmp("de", base, "ae", "\u{e4}"), 0);
        assert_eq!(cmp("de-AT", base, "ae", "\u{e4}"), 0);
        assert_eq!(cmp("en", base, "ae", "\u{e4}"), 1);
        assert_eq!(cmp("en", base, "a", "\u{e4}"), 0);
        assert_eq!(cmp("sv", base, "a", "\u{e4}"), -1);
        assert_eq!(cmp("da", base, "aa", "\u{e5}"), 0);
        assert_eq!(cmp("sr-Latn", base, "dj", "\u{111}"), -1);
        assert_eq!(cmp("tr", base, "i", "\u{131}"), 1);
        assert_eq!(cmp("es", base, "n", "\u{f1}"), -1);
    }

    /// [`root_order`] with the options of `localeCompare`.
    fn root_ascii_order(x: &[u8], y: &[u8]) -> Option<Ordering> {
        root_order::<false>(x, y, 3)
    }

    /// [`root_order`] is the order of the collator for random texts of all its characters, at each sensitivity and
    /// with numbers by their value.
    #[test]
    fn root_order_at_each_level() {
        let known: Vec<u8> = (0..=255)
            .filter(|&b| WEIGHTS[usize::from(b)] != 0)
            .collect();
        assert_eq!(known.len(), 95 + 53);
        let mut r = Rng(0x51AB_7E0C_9D34_2F61);
        let mut decided = 0;
        for (level, numeric) in (0..4).flat_map(|l| [(l, false), (l, true)]) {
            let options = Packed::new(false, level, false, numeric, 0, 0);
            assert!(has_root_ascii_order("en", options));
            let c = make_collator("en", options).unwrap();
            for n in 0..30_000 {
                // Few characters, so that many pairs differ at one level only.
                let sets: [&[u8]; 4] = [
                    b"0012 a",
                    b"aA\xe1\xc1\xe0\xe4\xe3",
                    b"eE\xe9n\xf1N\xd1o ",
                    &known,
                ];
                let set = sets[n % 4];
                let mut text = |shared: &[u8]| {
                    let mut t = shared.to_vec();
                    t.extend((0..r.below(9)).map(|_| set[r.below(set.len())]));
                    t
                };
                let shared = [text(b""), text(b""), text(b"")].concat().repeat(1 + n % 5);
                let shared = &shared[..shared.len() * (n % 3) / 2];
                let (x, y) = (text(shared), text(shared));
                let wide = |w: &[u8]| w.iter().map(|&b| u16::from(b)).collect::<Vec<u16>>();
                let order = if numeric {
                    root_order::<true>(&x, &y, level)
                } else {
                    root_order::<false>(&x, &y, level)
                };
                let icu = icu_compare_all(&c.as_borrowed(), false, &wide(&x), &wide(&y));
                assert_eq!(order, Some(icu), "{level} {numeric} {x:x?} {y:x?}");
                decided += usize::from(icu != Ordering::Equal);
            }
        }
        assert!(decided > 100_000);
        // More digits than ICU puts into one number.
        let long = [b'1'; 260];
        assert_eq!(root_order::<true>(&long, b"1", 3), None);
        assert!(root_order::<false>(&long, b"1", 3).is_some());
    }

    /// [`icu_compare`] starts at a space of the shared part: the same order as with the whole texts, for every locale
    /// and with accents, letter groups, lone surrogates and jamo on both sides of the space.
    #[test]
    fn the_shared_part_decides_nothing() {
        let mut r = Rng(0x0DD5_71A3_66E2_9B1F);
        let mut cut = 0;
        for l in available::locales() {
            for options in [
                default_resolved(l).options,
                Packed::new(false, 1, false, true, 0, 0),
            ] {
                let Some(c) = make_collator(l, options) else {
                    continue;
                };
                let c = c.as_borrowed();
                let shifted = c.resolved_options().alternate_handling == AlternateHandling::Shifted;
                for _ in 0..40 {
                    let mut x = random_text(&mut r, 6);
                    x.push(0x20);
                    x.extend(random_text(&mut r, 4));
                    let mut y = x.clone();
                    x.extend(random_text(&mut r, 4));
                    y.extend(random_text(&mut r, 4));
                    cut += usize::from(!shifted && boundary(&x, common_prefix(&x, &y)) > 0);
                    assert_eq!(
                        icu_compare(&c, &x, &y),
                        icu_compare_all(&c, shifted, &x, &y),
                        "{l} {x:x?} {y:x?}"
                    );
                }
            }
        }
        assert!(cut > 5_000, "{cut}");
    }

    /// The options of `localeCompare` with no locale and no options, for a root locale.
    fn default_options() -> Packed {
        Packed::new(false, 3, false, false, 0, 0)
    }

    /// Checks `words` (printable ASCII) in the order of [`root_ascii_order`]: the collator `c`
    /// says "less" for each word and the next one, so its order (a total one) and the order of
    /// the table are the same on every pair of them.
    fn check_ascii_order(c: &CollatorBorrowed<'_>, words: &mut Vec<Vec<u8>>, what: &str) {
        words.sort_by(|a, b| root_ascii_order(a, b).expect("printable ASCII"));
        words.dedup();
        let wide = |w: &[u8]| w.iter().map(|&b| u16::from(b)).collect::<Vec<u16>>();
        for w in words.windows(2) {
            assert_eq!(root_ascii_order(&w[0], &w[1]), Some(Ordering::Less));
            assert_eq!(root_ascii_order(&w[1], &w[0]), Some(Ordering::Greater));
            assert_eq!(
                icu_compare(c, &wide(&w[0]), &wide(&w[1])),
                Ordering::Less,
                "{what}: {:?} {:?}",
                String::from_utf8_lossy(&w[0]),
                String::from_utf8_lossy(&w[1])
            );
        }
    }

    /// [`ASCII_ORDER`] is the order that the ICU4X collator gives for the 95 characters, and
    /// [`root_ascii_order`] is its order for every pair of the 9,121 strings of up to two of
    /// them, of the strings of three from a set with each class (space, punctuation, symbol,
    /// digit, both cases), and of random longer strings.
    #[test]
    fn ascii_table_is_the_root_order() {
        let c = make_collator("en-US", default_options()).unwrap();
        let c = c.as_borrowed();
        let mut chars: Vec<u8> = (0x20..=0x7E).collect();
        chars.sort_by(|&a, &b| c.compare_utf16(&[u16::from(a)], &[u16::from(b)]));
        assert_eq!(chars, ASCII_ORDER);

        let mut words = vec![Vec::new()];
        for a in 0x20..=0x7E {
            words.push(vec![a]);
            words.extend((0x20..=0x7E).map(|b| vec![a, b]));
        }
        assert_eq!(words.len(), 1 + 95 + 95 * 95);
        check_ascii_order(&c, &mut words, "two");

        // EP9_ASCII_ORDER_ALL=1: all 857,375 strings of three.
        let all = std::env::var_os("EP9_ASCII_ORDER_ALL").is_some();
        let set: Vec<u8> = if all {
            (0x20..=0x7E).collect()
        } else {
            b" _-,.'\"()\\&`~$09aAbBcChHlLsSzZ".to_vec()
        };
        let mut words = Vec::new();
        for &a in &set {
            for &b in &set {
                words.extend(set.iter().map(|&d| vec![a, b, d]));
            }
        }
        check_ascii_order(&c, &mut words, "three");

        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut below = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        let mut words = Vec::new();
        for _ in 0..20_000 {
            // A few characters, so that common prefixes and case-only differences are common.
            let from = &ASCII_ORDER[below(88)..];
            let from = &from[..from.len().min(8)];
            let n = below(24);
            words.push((0..n).map(|_| from[below(from.len())]).collect());
        }
        check_ascii_order(&c, &mut words, "random");
    }

    /// Each available locale that [`has_root_ascii_order`] takes sorts printable ASCII as the
    /// table does: the characters, and the letter groups that some languages sort as one letter.
    #[test]
    fn root_locales_have_the_ascii_order() {
        let mut roots = Vec::new();
        for l in available::locales() {
            let options = default_resolved(l).options;
            if !has_root_ascii_order(l, options) {
                continue;
            }
            roots.push(l.as_str());
            let c = make_collator(l, options).unwrap();
            let mut words: Vec<Vec<u8>> = ASCII_ORDER.iter().map(|&b| vec![b]).collect();
            for g in [
                "aa", "ch", "cs", "dd", "dh", "dz", "dzs", "ff", "gb", "gj", "gy", "ij", "kp",
                "lj", "ll", "ly", "ng", "nj", "ny", "oe", "ph", "rh", "rr", "sh", "ss", "sz", "th",
                "tj", "ty", "ue", "xh", "zh", "zs",
            ] {
                let first = &g[..1];
                for w in [
                    g.to_string(),
                    g.to_uppercase(),
                    format!("{first}{first}"),
                    format!("{first}a"),
                    format!("{first}z"),
                    format!("{g}a"),
                    format!("{first} {}", &g[1..]),
                ] {
                    words.push(w.into_bytes());
                }
            }
            check_ascii_order(&c.as_borrowed(), &mut words, l);
        }
        for l in [
            "en", "en-US", "en-GB", "de", "de-AT", "fr", "it", "pt-BR", "nl",
        ] {
            assert!(roots.contains(&l), "{l}: {roots:?}");
        }
        // Upper case first, letter groups, shifted variables, another script first.
        for l in ["da", "mt", "cs", "hu", "th", "zh", "ja"] {
            assert!(!roots.contains(&l), "{l}");
        }
        // Not with other options.
        for p in [
            Packed::new(true, 3, false, false, 0, 0),
            Packed::new(false, 3, true, false, 0, 0),
            Packed::new(false, 3, false, false, 2, 0),
            Packed::new(false, 3, false, false, 0, 1),
        ] {
            assert!(!has_root_ascii_order("en", p));
        }
    }

    #[test]
    fn other_text_has_no_table_order() {
        for (x, y) in [
            (&b"a\0"[..], &b"a"[..]),
            (b"a", b"\x7f"),
            (b"a\tb", b"a b"),
            (b"caf\xe6", b"cafe"),
            (b"b", b"a\xad"),
            (b"l\xb7", b"l"),
            (b"\xdf", b"ss"),
        ] {
            assert_eq!(root_ascii_order(x, y), None);
            assert_eq!(root_ascii_order(y, x), None);
        }
        assert_eq!(root_ascii_order(b"", b""), Some(Ordering::Equal));
        assert_eq!(root_ascii_order(b"", b"a"), Some(Ordering::Less));
        assert_eq!(root_ascii_order(b"ab", b"AC"), Some(Ordering::Less));
        assert_eq!(root_ascii_order(b"aB", b"Ab"), Some(Ordering::Less));
        assert_eq!(root_ascii_order(b"Ab", b"ab "), Some(Ordering::Less));
    }

    /// The facts that [`may_have_a_long_run`] counts with.
    #[test]
    fn the_quick_test_of_a_run() {
        for c in (0..0x11_0000).filter_map(char::from_u32) {
            // The decomposition after a starter: the run at its end, and the longest one.
            let (mut run, nfd) = (0, NFD.normalize(c.encode_utf8(&mut [0; 4])).into_owned());
            let first = CCC.get_u8(nfd.chars().next().expect("a character"));
            for d in nfd.chars() {
                run = if CCC.get_u8(d) == 0 { 0 } else { run + 1 };
            }
            let u = u32::from(c);
            if matches!(u, 0..0x300 | 0x370..0x483 | 0x3400..0xA000 | 0xAC00..0xD7A4) {
                assert!(first == 0 && run <= 3, "U+{u:04X}");
            }
            assert!(run <= 4, "U+{u:04X}");
        }
        let marks = |n: usize| [vec![0x61], vec![0x301; n], vec![0x62]].concat();
        assert!(!may_have_a_long_run(&marks(6)) && may_have_a_long_run(&marks(7)));
        assert!(may_have_a_long_run(&marks(31)) && stream_safe(&marks(31)).len() > 33);
        assert_eq!(stream_safe(&marks(30)).len(), 32);
    }

    /// The ICU4X collator follows the options: sensitivity, ignorePunctuation, numeric,
    /// caseFirst and a collation type (the node v26.13.0 results of the same compares).
    #[test]
    fn compare_strings_follows_the_options() {
        let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let cmp = |locale: &str, p: Packed, a: &str, b: &str| {
            ordering_value(compare_strings(locale, p, &u(a), &u(b)))
        };
        let variant = Packed::new(false, 3, false, false, 0, 0);
        assert_eq!(cmp("en", variant, "a", "b"), -1);
        assert_eq!(cmp("en", variant, "a", "A"), -1);
        assert_eq!(cmp("en", variant, "\u{e4}", "a\u{308}"), 0);
        assert_eq!(
            cmp(
                "en",
                Packed::new(false, 0, false, false, 0, 0),
                "a",
                "\u{c1}"
            ),
            0
        );
        assert_eq!(
            cmp("en", Packed::new(false, 1, false, false, 0, 0), "a", "A"),
            0
        );
        assert_eq!(
            cmp(
                "en",
                Packed::new(false, 1, false, false, 0, 0),
                "a",
                "\u{e1}"
            ),
            -1
        );
        assert_eq!(
            cmp(
                "en",
                Packed::new(false, 2, false, false, 0, 0),
                "a",
                "\u{e1}"
            ),
            0
        );
        assert_eq!(
            cmp("en", Packed::new(false, 2, false, false, 0, 0), "a", "A"),
            -1
        );
        assert_eq!(cmp("en", variant, "", " "), -1);
        assert_eq!(
            cmp("en", Packed::new(false, 3, true, false, 0, 0), "", " "),
            0
        );
        assert_eq!(cmp("en", variant, "2", "10"), 1);
        assert_eq!(
            cmp("en", Packed::new(false, 3, false, true, 0, 0), "2", "10"),
            -1
        );
        assert_eq!(
            cmp("en", Packed::new(false, 3, false, false, 2, 0), "a", "A"),
            1
        );
        // de phonebk (co index 5): "\u{e4}" sorts as "ae", so it comes before "af".
        let phonebk = COLLATION_TYPES
            .iter()
            .position(|c| *c == "phonebk")
            .unwrap() as u32
            + 1;
        assert_eq!(
            cmp(
                "de",
                Packed::new(false, 3, false, false, 0, phonebk),
                "\u{e4}",
                "ab"
            ),
            1
        );
        assert_eq!(cmp("de", variant, "\u{e4}", "ab"), -1);
        assert_eq!(
            cmp(
                "de-u-co-phonebk",
                Packed::new(false, 3, false, false, 0, phonebk),
                "\u{e4}",
                "ab"
            ),
            1
        );
        assert!(cache::len(Service::Collator) > 0);
    }
}
