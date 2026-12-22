// Ported for ep9 from ada-url include/ada/url_pattern-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_helpers-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_pattern_helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! A URLPattern component (<https://urlpattern.spec.whatwg.org/#component>): ada's
//! `url_pattern_component` (`url_pattern.h:173-235`) with its compile, its 2 fast paths and its
//! match result (`url_pattern-inl.h:157-180, 266-390`); the 2 generators the compile calls and
//! `convert_modifier_to_string` (`url_pattern_helpers.cpp:26-163, 180-196, 1077-1258`); and
//! `protocol_component_matches_special_scheme` (`url_pattern_helpers-inl.h:841-871`).
//!
//! ```text
//!  compile(pattern string, encoding callback, options)
//!    parse_pattern_string -> part list (parser.rs)
//!    the type, before any regex:
//!      no part                                  EMPTY          regexp None
//!      1 fixed-text part, no modifier, no       EXACT_MATCH    regexp None, the exact value
//!        ignore case
//!      1 full-wildcard part, no modifier,       FULL_WILDCARD  regexp None, 1 group name
//!        no prefix, no suffix
//!      Steps::of takes the part list            STEPS          regexp None, the steps
//!        (steps.rs; not in ada)
//!      any other                                REGEXP         regexp Some(provider.create(
//!                                                              the regular expression))
//!    the pattern string: generate_pattern_string (every type)
//!  fast_test(input):  FULL_WILDCARD true | EXACT_MATCH == | EMPTY empty | STEPS run |
//!                     REGEXP is_match
//!  fast_match(input): FULL_WILDCARD the input or [] | EXACT_MATCH, EMPTY [] or none |
//!                     STEPS run | REGEXP search
//! ```
//!
//! **Past ada.** The type STEPS, and no compile for the pattern `*`, which is the value of each
//! component that an init or a string does not name ([`UrlPatternComponent::wildcard`]). Both
//! give what ada gives (`PORT.md`, "Past ada in the URLPattern code"). A provider whose
//! [`RegexProvider::STEPS`] is false gets ada's form: a regex for each such component.
//!
//! **The type and the regex.** R38 section 7, decision 2: a component holds
//! `Option<R::Regex>`, `None` for EMPTY, EXACT_MATCH, FULL_WILDCARD and STEPS, where ada stores
//! a default-built `regex_type`. The compile sets `Some` exactly for REGEXP, so the REGEXP
//! branches of the fast paths always have a regex; with none (no compile makes that) they do
//! not match.
//!
//! **The first byte as a code point.** `generate_pattern_string` asks whether the first byte
//! of a fixed text, or of a suffix, is a valid name code point: ada passes the `char` to
//! `valid_name_code_point(char32_t, bool)`. A byte at or above 0x80 is a negative `char` on
//! x86-64 and on Apple arm64, and its `char32_t` is above U+10FFFF, so the answer is false; the
//! port gives false too. (On a platform with an unsigned `char`, ada would test the byte as a
//! Latin-1 code point.) The values come from the canonicalizers, which give ASCII, so the
//! public path never meets such a byte.
//!
//! **No panic.** ada asserts that every part but fixed text has a name, and the modifier and
//! affixes of the repeated form; the pattern parser makes them so (`parser.rs`), and the port
//! has no assert.

use std::borrow::Cow;

use super::canonicalize::escape_pattern_string;
use super::parser::{escape_regexp_string, generate_segment_wildcard_regexp, parse_pattern_string};
use super::regex::RegexProvider;
use super::steps::Steps;
use super::{
    UrlPatternCompileComponentOptions, UrlPatternComponentResult, UrlPatternError,
    UrlPatternGroups, UrlPatternPart, UrlPatternPartModifier, UrlPatternPartType,
};
use crate::error::ParseError;
use crate::idna::valid_name_code_point;

/// The type of a component, for the fast paths: ada `url_pattern_component_type`
/// (`url_pattern.h:51-62`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UrlPatternComponentType {
    /// `EMPTY`: the pattern `^$`, which matches the empty string only.
    Empty,
    /// `EXACT_MATCH`: `^<literal>$`, a string compare.
    ExactMatch,
    /// `FULL_WILDCARD`: `^(.*)$`, which matches anything.
    FullWildcard,
    /// A list of steps in place of a regular expression ([`Steps`]; not in ada).
    Steps,
    /// `REGEXP`: a regular expression of the provider.
    Regexp,
}

/// The name of a group: static for the `0` of a `*`.
type Name = Cow<'static, [u8]>;

/// A component: ada `url_pattern_component<regex_provider>` (`url_pattern.h:173-235`), over the
/// provider's regex type `X`.
pub(crate) struct UrlPatternComponent<X> {
    /// The regular expression: `Some` for REGEXP, else `None` (module docs).
    pub(crate) regexp: Option<X>,
    /// The pattern string (<https://urlpattern.spec.whatwg.org/#component-pattern-string>).
    pub(crate) pattern: Cow<'static, [u8]>,
    /// The group name list.
    pub(crate) group_name_list: Cow<'static, [Name]>,
    /// For EXACT_MATCH: the literal to compare with.
    pub(crate) exact_match_value: Vec<u8>,
    /// Whether a part is a regexp part
    /// (<https://urlpattern.spec.whatwg.org/#component-has-regexp-groups>).
    pub(crate) has_regexp_groups: bool,
    /// The type, for the fast paths.
    pub(crate) component_type: UrlPatternComponentType,
    /// For STEPS: the steps.
    pub(crate) steps: Option<Box<Steps>>,
}

impl<X> UrlPatternComponent<X> {
    /// The component of the pattern `*`, with any options: what [`Self::compile`] gives for it.
    /// Its parse makes 1 full-wildcard part with the name `0`, asks the encoding callback only
    /// for the empty string, and takes no regex. No allocation.
    fn wildcard() -> UrlPatternComponent<X> {
        const NAMES: &[Name] = &[Cow::Borrowed(b"0")];
        UrlPatternComponent {
            regexp: None,
            pattern: Cow::Borrowed(b"*"),
            group_name_list: Cow::Borrowed(NAMES),
            exact_match_value: Vec::new(),
            has_regexp_groups: false,
            component_type: UrlPatternComponentType::FullWildcard,
            steps: None,
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#compile-a-component>: ada
    /// `url_pattern_component::compile` (`url_pattern-inl.h:266-342`). The type is found
    /// before any regex, and only a REGEXP component asks the provider for one (module docs).
    ///
    /// # Errors
    ///
    /// ada's type error: the pattern parser fails (a callback error too), or the provider
    /// refuses the regular expression. An error of the provider passes out as it is.
    pub(crate) fn compile<R, F>(
        provider: &mut R,
        input: &[u8],
        encoding_callback: &mut F,
        options: &UrlPatternCompileComponentOptions,
    ) -> Result<UrlPatternComponent<X>, UrlPatternError<R::Error>>
    where
        R: RegexProvider<Regex = X>,
        F: FnMut(&[u8]) -> Result<Vec<u8>, ParseError>,
    {
        // The value of a component that the caller did not name (parse_url_pattern_impl).
        if input == b"*" {
            return Ok(Self::wildcard());
        }
        // Let part list be the result of running parse a pattern string given input, options,
        // and encoding callback.
        let part_list = parse_pattern_string(input, options, encoding_callback)?;

        // The type, early, to skip the regex of a simple pattern.
        let has_regexp_groups = part_list
            .iter()
            .any(|part| part.part_type == UrlPatternPartType::Regexp);
        let mut component_type = UrlPatternComponentType::Regexp;
        let mut exact_match_value = Vec::new();
        let mut steps = None;
        match part_list.as_slice() {
            [] => component_type = UrlPatternComponentType::Empty,
            [part] => {
                if part.part_type == UrlPatternPartType::FixedText
                    && part.modifier == UrlPatternPartModifier::None
                    && !options.ignore_case
                {
                    component_type = UrlPatternComponentType::ExactMatch;
                    exact_match_value.clone_from(&part.value);
                } else if part.part_type == UrlPatternPartType::FullWildcard
                    && part.modifier == UrlPatternPartModifier::None
                    && part.prefix.is_empty()
                    && part.suffix.is_empty()
                {
                    component_type = UrlPatternComponentType::FullWildcard;
                }
            }
            _ => {}
        }
        if component_type == UrlPatternComponentType::Regexp && R::STEPS {
            steps = Steps::of(&part_list, options).map(Box::new);
            if steps.is_some() {
                component_type = UrlPatternComponentType::Steps;
            }
        }

        // A simple pattern: no regular expression. FULL_WILDCARD and STEPS keep the group names
        // that generate_regular_expression_and_name_list would give.
        if component_type != UrlPatternComponentType::Regexp {
            let pattern = generate_pattern_string(&part_list, options);
            // Not a collect: it would keep the memory of the part list for the names.
            let is_group = |part: &UrlPatternPart| part.part_type != UrlPatternPartType::FixedText;
            let groups = part_list.iter().filter(|part| is_group(part)).count();
            let mut group_name_list = Vec::with_capacity(groups);
            for part in part_list {
                if is_group(&part) {
                    group_name_list.push(Cow::Owned(part.name));
                }
            }
            return Ok(UrlPatternComponent {
                regexp: None,
                pattern: Cow::Owned(pattern),
                group_name_list: Cow::Owned(group_name_list),
                exact_match_value,
                has_regexp_groups,
                component_type,
                steps,
            });
        }

        // The regular expression and the name list, then the pattern string.
        let (regular_expression_string, group_name_list) =
            generate_regular_expression_and_name_list(&part_list, options);
        let pattern = generate_pattern_string(&part_list, options);
        let source = String::from_utf8_lossy(&regular_expression_string);
        let Some(regexp) = provider
            .create(&source, options.ignore_case)
            .map_err(UrlPatternError::Regex)?
        else {
            return Err(UrlPatternError::Type);
        };
        Ok(UrlPatternComponent {
            regexp: Some(regexp),
            pattern: Cow::Owned(pattern),
            group_name_list: Cow::Owned(group_name_list.into_iter().map(Cow::Owned).collect()),
            exact_match_value,
            has_regexp_groups,
            component_type,
            steps: None,
        })
    }

    /// Whether `input` matches, with no group values: ada `fast_test`
    /// (`url_pattern-inl.h:344-360`). Only REGEXP asks the provider.
    ///
    /// # Errors
    ///
    /// An error of the provider, as it is (#1309).
    pub(crate) fn fast_test<R>(&self, provider: &mut R, input: &[u8]) -> Result<bool, R::Error>
    where
        R: RegexProvider<Regex = X>,
    {
        match self.component_type {
            UrlPatternComponentType::FullWildcard => Ok(true),
            UrlPatternComponentType::ExactMatch => Ok(input == self.exact_match_value),
            UrlPatternComponentType::Empty => Ok(input.is_empty()),
            UrlPatternComponentType::Steps => {
                Ok(self.steps.as_ref().is_some_and(|s| s.run(input, |_| ())))
            }
            UrlPatternComponentType::Regexp => match &self.regexp {
                Some(regexp) => provider.is_match(&text(input), regexp),
                None => Ok(false),
            },
        }
    }

    /// The group values when `input` matches, else `None`: ada `fast_match`
    /// (`url_pattern-inl.h:362-390`), with values that borrow from `input` where they can.
    /// FULL_WILDCARD takes the input (even empty) when it has a group name; EXACT_MATCH and EMPTY
    /// give no value; only REGEXP asks the provider.
    ///
    /// # Errors
    ///
    /// An error of the provider, as it is (#1309).
    pub(crate) fn fast_match<'a, R>(
        &self,
        provider: &mut R,
        input: &'a [u8],
    ) -> Result<Option<UrlPatternGroups<'a>>, R::Error>
    where
        R: RegexProvider<Regex = X>,
    {
        match self.component_type {
            UrlPatternComponentType::FullWildcard => {
                if self.group_name_list.is_empty() {
                    return Ok(Some(UrlPatternGroups::None));
                }
                Ok(Some(UrlPatternGroups::Input))
            }
            UrlPatternComponentType::ExactMatch => {
                Ok((input == self.exact_match_value).then_some(UrlPatternGroups::None))
            }
            UrlPatternComponentType::Empty => {
                Ok(input.is_empty().then_some(UrlPatternGroups::None))
            }
            UrlPatternComponentType::Steps => {
                let mut values = Vec::with_capacity(self.group_name_list.len());
                let matched = self.steps.as_ref().is_some_and(|steps| {
                    steps.run(input, |value| values.push(value.map(Cow::Borrowed)))
                });
                Ok(matched.then_some(UrlPatternGroups::List(values)))
            }
            UrlPatternComponentType::Regexp => {
                let Some(regexp) = &self.regexp else {
                    return Ok(None);
                };
                Ok(provider.search(&text(input), regexp)?.map(|groups| {
                    let own = |g: String| Cow::Owned(g.into_bytes());
                    UrlPatternGroups::List(groups.into_iter().map(|g| g.map(own)).collect())
                }))
            }
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#create-a-component-match-result>: ada
    /// `create_component_match_result` (`url_pattern-inl.h:157-180`). The values start at
    /// index 0 (the provider leaves out the whole match), and the 2 lists are cut to the
    /// shorter, as ada's `min`. The groups keep the order of the name list (ada: a hash map;
    /// the names are unique, as the pattern parser refuses a duplicate).
    pub(crate) fn create_component_match_result(
        &self,
        input: &[u8],
        exec_result: UrlPatternGroups<'_>,
    ) -> UrlPatternComponentResult {
        let values = match exec_result {
            UrlPatternGroups::None => Vec::new(),
            UrlPatternGroups::Input => vec![Some(Cow::Borrowed(input))],
            UrlPatternGroups::List(values) => values,
        };
        let groups = self
            .group_name_list
            .iter()
            .map(|name| name.to_vec())
            .zip(values.into_iter().map(|v| v.map(Cow::into_owned)))
            .collect();
        UrlPatternComponentResult {
            input: input.to_vec(),
            groups,
        }
    }
}

/// A component input or a regex source for the provider: ASCII on every path of the crate (the
/// regex provider module docs), so the borrow of a valid UTF-8 slice; a byte that is not UTF-8
/// (no path of the crate makes one) becomes U+FFFD.
fn text(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// <https://urlpattern.spec.whatwg.org/#protocol-component-matches-a-special-scheme>: ada
/// `protocol_component_matches_special_scheme` (`url_pattern_helpers-inl.h:841-871`). The 3
/// simple types need no regex; STEPS and REGEXP are asked about `http`, `https`, `ws`, `wss`,
/// `ftp` and `file` in that order, up to the first match.
///
/// # Errors
///
/// An error of the provider, as it is (#1309).
pub(crate) fn protocol_component_matches_special_scheme<R: RegexProvider>(
    provider: &mut R,
    component: &UrlPatternComponent<R::Regex>,
) -> Result<bool, R::Error> {
    const SPECIAL_SCHEMES: [&[u8]; 6] = [b"http", b"https", b"ws", b"wss", b"ftp", b"file"];
    match component.component_type {
        UrlPatternComponentType::Empty => Ok(false),
        UrlPatternComponentType::ExactMatch => {
            Ok(SPECIAL_SCHEMES.contains(&component.exact_match_value.as_slice()))
        }
        UrlPatternComponentType::FullWildcard => Ok(true),
        UrlPatternComponentType::Steps | UrlPatternComponentType::Regexp => {
            for scheme in SPECIAL_SCHEMES {
                if component.fast_test(provider, scheme)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

/// <https://urlpattern.spec.whatwg.org/#convert-a-modifier-to-a-string>: ada
/// `convert_modifier_to_string` (`url_pattern_helpers.cpp:180-196`).
pub(crate) fn convert_modifier_to_string(modifier: UrlPatternPartModifier) -> &'static [u8] {
    match modifier {
        UrlPatternPartModifier::ZeroOrMore => b"*",
        UrlPatternPartModifier::Optional => b"?",
        UrlPatternPartModifier::OneOrMore => b"+",
        UrlPatternPartModifier::None => b"",
    }
}

/// The regular expression of a part list and its group names
/// (<https://urlpattern.spec.whatwg.org/#generate-a-regular-expression-and-name-list>): ada
/// `generate_regular_expression_and_name_list` (`url_pattern_helpers.cpp:26-163`).
///
/// ```text
///  fixed text          escaped                      (?:escaped)<modifier>
///  group, no affixes   (<re>)<modifier> (none, ?)   ((?:<re>)<modifier>) (*, +)
///  group with affixes  (?:<prefix>(<re>)<suffix>)<modifier> (none, ?)
///                      (?:<prefix>((?:<re>)(?:<suffix><prefix>(?:<re>))*)<suffix>)[?] (*, +)
///  <re>: a segment wildcard [^<delimiter>]+?, a full wildcard .*, or the regexp value;
///  the whole between ^ and $
/// ```
pub(crate) fn generate_regular_expression_and_name_list(
    part_list: &[UrlPatternPart],
    options: &UrlPatternCompileComponentOptions,
) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut result = b"^".to_vec();
    // ada reserves 16 bytes a part, and a name a part: size hints only.
    let _ = result.try_reserve(part_list.len().saturating_mul(16));
    let mut name_list: Vec<Vec<u8>> = Vec::new();
    let _ = name_list.try_reserve(part_list.len());
    // The segment wildcard regexp, made on first use.
    let mut segment_wildcard_regexp = Vec::new();

    for part in part_list {
        // Fixed text: escaped, in a non-capturing group when it has a modifier.
        if part.part_type == UrlPatternPartType::FixedText {
            if part.modifier == UrlPatternPartModifier::None {
                result.extend_from_slice(&escape_regexp_string(&part.value));
            } else {
                result.extend_from_slice(b"(?:");
                result.extend_from_slice(&escape_regexp_string(&part.value));
                result.push(b')');
                result.extend_from_slice(convert_modifier_to_string(part.modifier));
            }
            continue;
        }

        // ada asserts the name is not empty (module docs).
        name_list.push(part.name.clone());

        let regexp_value: &[u8] = match part.part_type {
            UrlPatternPartType::SegmentWildcard => {
                if segment_wildcard_regexp.is_empty() {
                    segment_wildcard_regexp = generate_segment_wildcard_regexp(options);
                }
                &segment_wildcard_regexp
            }
            UrlPatternPartType::FullWildcard => b".*",
            UrlPatternPartType::Regexp | UrlPatternPartType::FixedText => &part.value,
        };

        // No prefix and no suffix.
        if part.prefix.is_empty() && part.suffix.is_empty() {
            if matches!(
                part.modifier,
                UrlPatternPartModifier::None | UrlPatternPartModifier::Optional
            ) {
                // (<regexp value>)<modifier>
                result.push(b'(');
                result.extend_from_slice(regexp_value);
                result.push(b')');
                result.extend_from_slice(convert_modifier_to_string(part.modifier));
            } else {
                // ((?:<regexp value>)<modifier>)
                result.extend_from_slice(b"((?:");
                result.extend_from_slice(regexp_value);
                result.push(b')');
                result.extend_from_slice(convert_modifier_to_string(part.modifier));
                result.push(b')');
            }
            continue;
        }

        let prefix = escape_regexp_string(&part.prefix);
        let suffix = escape_regexp_string(&part.suffix);
        if matches!(
            part.modifier,
            UrlPatternPartModifier::None | UrlPatternPartModifier::Optional
        ) {
            // (?:<prefix>(<regexp value>)<suffix>)<modifier>
            result.extend_from_slice(b"(?:");
            result.extend_from_slice(&prefix);
            result.push(b'(');
            result.extend_from_slice(regexp_value);
            result.push(b')');
            result.extend_from_slice(&suffix);
            result.push(b')');
            result.extend_from_slice(convert_modifier_to_string(part.modifier));
            continue;
        }

        // ada asserts: the modifier is zero-or-more or one-or-more, and an affix is not empty.
        // (?:<prefix>((?:<regexp value>)(?:<suffix><prefix>(?:<regexp value>))*)<suffix>)?
        result.extend_from_slice(b"(?:");
        result.extend_from_slice(&prefix);
        result.extend_from_slice(b"((?:");
        result.extend_from_slice(regexp_value);
        result.extend_from_slice(b")(?:");
        result.extend_from_slice(&suffix);
        result.extend_from_slice(&prefix);
        result.extend_from_slice(b"(?:");
        result.extend_from_slice(regexp_value);
        result.extend_from_slice(b"))*)");
        result.extend_from_slice(&suffix);
        result.push(b')');
        // Zero-or-more: the whole group is optional.
        if part.modifier == UrlPatternPartModifier::ZeroOrMore {
            result.push(b'?');
        }
    }

    result.push(b'$');
    (result, name_list)
}

/// `c` as ada's `char` passed to `valid_name_code_point(char32_t, bool)`: an ASCII byte is its
/// code point; a byte at or above 0x80 is a negative `char`, whose `char32_t` is above U+10FFFF
/// (module docs).
fn char_as_code_point(c: u8) -> u32 {
    if c < 0x80 {
        u32::from(c)
    } else {
        0xFFFF_FF00 | u32::from(c)
    }
}

/// Whether the first byte of `value` is a valid name code point that is not the first of a
/// name; an empty value reads ada's terminating NUL, which is not one.
fn first_is_name_code_point(value: &[u8]) -> bool {
    valid_name_code_point(
        char_as_code_point(value.first().copied().unwrap_or(0)),
        false,
    )
}

/// Whether the first byte of `name` is an ASCII digit (an empty name reads ada's NUL: no).
fn starts_with_digit(name: &[u8]) -> bool {
    name.first().is_some_and(u8::is_ascii_digit)
}

/// The pattern string of a part list
/// (<https://urlpattern.spec.whatwg.org/#generate-a-pattern-string>): ada
/// `generate_pattern_string` (`url_pattern_helpers.cpp:1077-1258`). A group is written in
/// braces when its affixes need them (a prefix that is not the options's prefix code point as a
/// whole: ada #1329), or when the text around it would join it.
pub(crate) fn generate_pattern_string(
    part_list: &[UrlPatternPart],
    options: &UrlPatternCompileComponentOptions,
) -> Vec<u8> {
    let mut result = Vec::new();
    for (index, part) in part_list.iter().enumerate() {
        let previous_part = index.checked_sub(1).and_then(|i| part_list.get(i));
        let next_part = part_list.get(index + 1);

        // Fixed text: escaped, in braces with its modifier when it has one.
        if part.part_type == UrlPatternPartType::FixedText {
            if part.modifier == UrlPatternPartModifier::None {
                result.extend_from_slice(&escape_pattern_string(&part.value));
                continue;
            }
            result.push(b'{');
            result.extend_from_slice(&escape_pattern_string(&part.value));
            result.push(b'}');
            result.extend_from_slice(convert_modifier_to_string(part.modifier));
            continue;
        }

        // Let custom name be true if part's name[0] is not an ASCII digit.
        let custom_name = !starts_with_digit(&part.name);
        // Needs grouping: a suffix, or a prefix that is not the options's prefix code point
        // (the whole prefix: "/9" starts with it and still needs grouping).
        let mut needs_grouping = !part.suffix.is_empty()
            || (!part.prefix.is_empty() && part.prefix.as_slice() != options.get_prefix());

        // A named segment wildcard with no modifier, before a part with no affixes.
        if !needs_grouping
            && custom_name
            && part.part_type == UrlPatternPartType::SegmentWildcard
            && part.modifier == UrlPatternPartModifier::None
            && let Some(next_part) = next_part
            && next_part.prefix.is_empty()
            && next_part.suffix.is_empty()
        {
            if next_part.part_type == UrlPatternPartType::FixedText {
                // Fixed text that would continue the name.
                if first_is_name_code_point(&next_part.value) {
                    needs_grouping = true;
                }
            } else {
                // A group with a numeric name.
                needs_grouping = starts_with_digit(&next_part.name);
            }
        }

        // No prefix, after fixed text that ends with the options's prefix code point.
        if !needs_grouping
            && part.prefix.is_empty()
            && let Some(previous_part) = previous_part
            && previous_part.part_type == UrlPatternPartType::FixedText
            && let (Some(&last), Some(&prefix)) =
                (previous_part.value.last(), options.get_prefix().first())
            && last == prefix
        {
            needs_grouping = true;
        }

        // ada asserts the name is not empty (module docs).
        if needs_grouping {
            result.push(b'{');
        }
        result.extend_from_slice(&escape_pattern_string(&part.prefix));
        if custom_name {
            result.push(b':');
            result.extend_from_slice(&part.name);
        }
        match part.part_type {
            UrlPatternPartType::Regexp => {
                result.push(b'(');
                result.extend_from_slice(&part.value);
                result.push(b')');
            }
            UrlPatternPartType::SegmentWildcard if !custom_name => {
                result.push(b'(');
                result.extend_from_slice(&generate_segment_wildcard_regexp(options));
                result.push(b')');
            }
            UrlPatternPartType::FullWildcard => {
                // "*" when it cannot be read as the modifier of what comes before; else "(.*)".
                if !custom_name
                    && (previous_part.is_none_or(|p| {
                        p.part_type == UrlPatternPartType::FixedText
                            || p.modifier != UrlPatternPartModifier::None
                    }) || needs_grouping
                        || !part.prefix.is_empty())
                {
                    result.push(b'*');
                } else {
                    result.extend_from_slice(b"(.*)");
                }
            }
            UrlPatternPartType::SegmentWildcard | UrlPatternPartType::FixedText => {}
        }
        // A named segment wildcard whose suffix would continue the name: a "\" between.
        if part.part_type == UrlPatternPartType::SegmentWildcard
            && custom_name
            && !part.suffix.is_empty()
            && first_is_name_code_point(&part.suffix)
        {
            result.push(b'\\');
        }
        result.extend_from_slice(&escape_pattern_string(&part.suffix));
        if needs_grouping {
            result.push(b'}');
        }
        result.extend_from_slice(convert_modifier_to_string(part.modifier));
    }
    result
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod tests {
    use super::super::regex::test_providers::{Recorder, Throwing};
    use super::*;

    type O = UrlPatternCompileComponentOptions;

    fn identity(value: &[u8]) -> Result<Vec<u8>, ParseError> {
        Ok(value.to_vec())
    }

    fn compile(input: &str, options: &O) -> (UrlPatternComponent<usize>, Recorder) {
        let mut provider = Recorder::default();
        let component =
            UrlPatternComponent::compile(&mut provider, input.as_bytes(), &mut identity, options)
                .unwrap_or_else(|e| panic!("{input}: {e:?}"));
        (component, provider)
    }

    /// The 3 types that skip the regex (R38 section 7, decision 5) and REGEXP: the provider
    /// is asked for a regex only for REGEXP (ada `compile`, `url_pattern-inl.h:283-342`).
    #[test]
    fn the_component_types() {
        type T = UrlPatternComponentType;
        for (input, options, ty, pattern, names, exact) in [
            ("", O::DEFAULT, T::Empty, "", vec![], ""),
            (
                "/foo/bar",
                O::PATHNAME,
                T::ExactMatch,
                "/foo/bar",
                vec![],
                "/foo/bar",
            ),
            ("*", O::DEFAULT, T::FullWildcard, "*", vec!["0"], ""),
            ("(.*)", O::DEFAULT, T::FullWildcard, "*", vec!["0"], ""),
            (
                ":x(.*)",
                O::DEFAULT,
                T::FullWildcard,
                ":x(.*)",
                vec!["x"],
                "",
            ),
            ("*?", O::DEFAULT, T::Regexp, "*?", vec!["0"], ""),
            ("/*", O::PATHNAME, T::Regexp, "/*", vec!["0"], ""),
            ("{a}?", O::DEFAULT, T::Regexp, "{a}?", vec![], ""),
            ("/:id", O::PATHNAME, T::Regexp, "/:id", vec!["id"], ""),
        ] {
            let (c, provider) = compile(input, &options);
            assert_eq!(c.component_type, ty, "{input}");
            assert_eq!(c.pattern, pattern.as_bytes(), "{input}");
            let names: Vec<Vec<u8>> = names.iter().map(|n| n.as_bytes().to_vec()).collect();
            assert_eq!(c.group_name_list, names, "{input}");
            assert_eq!(c.exact_match_value, exact.as_bytes(), "{input}");
            assert_eq!(c.regexp.is_some(), ty == T::Regexp, "{input}");
            assert_eq!(
                provider.created.len(),
                usize::from(ty == T::Regexp),
                "{input}"
            );
        }
        // Ignore case makes fixed text a regex (the compare would be case-sensitive).
        let mut options = O::PATHNAME;
        options.ignore_case = true;
        let (c, provider) = compile("/foo", &options);
        assert_eq!(c.component_type, T::Regexp);
        assert_eq!(provider.created, [("^\\/foo$".to_string(), true)]);
    }

    /// A `*` takes no compile ([`UrlPatternComponent::wildcard`]): the component is the one that
    /// a compile gives for it with each option set and callback, and `(.*)` still has that compile.
    #[test]
    fn a_wildcard_is_the_component_of_a_compile() {
        use super::super::canonicalize as canon;
        type Callback = fn(&[u8]) -> Result<Vec<u8>, ParseError>;
        let callbacks: [Callback; 10] = [
            canon::canonicalize_protocol,
            canon::canonicalize_username,
            canon::canonicalize_password,
            canon::canonicalize_hostname,
            canon::canonicalize_ipv6_hostname,
            canon::canonicalize_port,
            canon::canonicalize_pathname,
            canon::canonicalize_opaque_pathname,
            canon::canonicalize_search,
            canon::canonicalize_hash,
        ];
        for mut options in [O::DEFAULT, O::HOSTNAME, O::PATHNAME] {
            for mut callback in callbacks {
                for ignore_case in [false, true] {
                    options.ignore_case = ignore_case;
                    // The parts of "*" and "(.*)" are equal, so "(.*)" shows what a compile gives.
                    let parts =
                        |s: &[u8], f: &mut Callback| parse_pattern_string(s, &options, f).unwrap();
                    assert_eq!(parts(b"*", &mut callback), parts(b"(.*)", &mut callback));
                    let mut provider = Recorder::default();
                    let mut compile = |s: &[u8]| {
                        UrlPatternComponent::compile(&mut provider, s, &mut callback, &options)
                            .unwrap()
                    };
                    let (a, b) = (compile(b"*"), compile(b"(.*)"));
                    assert_eq!(a.component_type, UrlPatternComponentType::FullWildcard);
                    assert_eq!(a.component_type, b.component_type);
                    assert_eq!(
                        (&a.pattern, &a.group_name_list),
                        (&b.pattern, &b.group_name_list)
                    );
                    assert_eq!(a.exact_match_value, b.exact_match_value);
                    assert_eq!(a.has_regexp_groups, b.has_regexp_groups);
                    assert_eq!((a.regexp, a.steps), (b.regexp, b.steps));
                    assert!(provider.created.is_empty());
                }
            }
        }
    }

    /// The fast paths of the 3 simple types answer with no provider call (ada `fast_test`,
    /// `fast_match`, `url_pattern-inl.h:344-390`); REGEXP asks the provider.
    #[test]
    fn the_fast_paths() {
        use UrlPatternGroups::{Input, List, None as NoGroup};
        let (empty, _) = compile("", &O::DEFAULT);
        let (exact, _) = compile("abc", &O::DEFAULT);
        let (wild, _) = compile("*", &O::DEFAULT);
        let (re, _) = compile(":a", &O::DEFAULT);
        let mut provider = Recorder {
            matches: vec!["yes".to_string()],
            ..Recorder::default()
        };
        for (c, input, test, groups) in [
            (&empty, "", true, Some(NoGroup)),
            (&empty, "x", false, None),
            (&exact, "abc", true, Some(NoGroup)),
            (&exact, "abcd", false, None),
            (&wild, "", true, Some(Input)),
            (&wild, "anything", true, Some(Input)),
            (&re, "yes", true, Some(List(vec![]))),
            (&re, "no", false, None),
        ] {
            assert_eq!(c.fast_test(&mut provider, input.as_bytes()), Ok(test));
            assert_eq!(c.fast_match(&mut provider, input.as_bytes()), Ok(groups));
        }
        assert_eq!(provider.asked, [("yes".into(), 0), ("no".into(), 0)]);
        assert_eq!(provider.searched, [("yes".into(), 0), ("no".into(), 0)]);
        // The provider's error passes out of both (ada's test
        // throwing_regex_provider_fast_test_propagates_exception, `wpt_urlpattern_tests.cpp:
        // 1642-1673`, the component part).
        let mut throwing = Throwing;
        let c = UrlPatternComponent::compile(
            &mut throwing,
            b"/foo/(bar)",
            &mut super::super::canonicalize::canonicalize_pathname,
            &O::PATHNAME,
        )
        .unwrap();
        assert_eq!(
            c.fast_test(&mut throwing, b"/foo/bar"),
            Err("custom regex match exception")
        );
        assert_eq!(
            c.fast_match(&mut throwing, b"/foo/bar"),
            Err("custom regex search exception")
        );
        // A FULL_WILDCARD component with no group name gives no value: not made by a compile
        // (the full-wildcard part always has a name), as in ada.
        let bare: UrlPatternComponent<usize> = UrlPatternComponent {
            group_name_list: Cow::Borrowed(&[]),
            ..compile("*", &O::DEFAULT).0
        };
        assert_eq!(bare.fast_match(&mut provider, b"x"), Ok(Some(NoGroup)));
    }

    /// A refused regex is ada's type error; a provider error passes out of the compile.
    #[test]
    fn compile_errors() {
        let mut provider = Recorder {
            refuse: Some("bad".into()),
            ..Recorder::default()
        };
        let got = UrlPatternComponent::compile(&mut provider, b"(bad)", &mut identity, &O::DEFAULT);
        assert!(matches!(got, Err(UrlPatternError::Type)));
        // A parse error is the type error, with no provider call.
        let got = UrlPatternComponent::compile(&mut provider, b"(", &mut identity, &O::DEFAULT);
        assert!(matches!(got, Err(UrlPatternError::Type)));
        assert!(provider.created.is_empty());
        struct Failing;
        impl RegexProvider for Failing {
            type Regex = ();
            type Error = u8;
            fn create(&mut self, _: &str, _: bool) -> Result<Option<()>, u8> {
                Err(7)
            }
            fn search(&mut self, _: &str, (): &()) -> Result<Option<Vec<Option<String>>>, u8> {
                Err(8)
            }
            fn is_match(&mut self, _: &str, (): &()) -> Result<bool, u8> {
                Err(9)
            }
        }
        let got = UrlPatternComponent::compile(&mut Failing, b"(x)", &mut identity, &O::DEFAULT);
        assert!(matches!(got, Err(UrlPatternError::Regex(7))));
        // The simple types never call the provider, so its error cannot show.
        let got = UrlPatternComponent::compile(&mut Failing, b"*", &mut identity, &O::DEFAULT);
        assert!(got.is_ok());
    }

    /// ada `protocol_component_matches_special_scheme` (`url_pattern_helpers-inl.h:841-871`):
    /// the 3 simple types answer alone; REGEXP asks about the 6 schemes in order, up to a
    /// match.
    #[test]
    fn special_scheme_test() {
        let mut provider = Recorder::default();
        for (input, want) in [
            ("", false),
            ("http", true),
            ("file", true),
            ("wss", true),
            ("htt", false),
            ("*", true),
        ] {
            let (c, _) = compile(input, &O::DEFAULT);
            assert_eq!(
                protocol_component_matches_special_scheme(&mut provider, &c),
                Ok(want),
                "{input}"
            );
        }
        assert!(provider.asked.is_empty());
        let (c, _) = compile("(foo|ftp)", &O::DEFAULT);
        provider.matches = vec!["ftp".into()];
        assert_eq!(
            protocol_component_matches_special_scheme(&mut provider, &c),
            Ok(true)
        );
        let asked: Vec<&str> = provider.asked.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(asked, ["http", "https", "ws", "wss", "ftp"]);
        assert_eq!(
            protocol_component_matches_special_scheme(
                &mut Throwing,
                &UrlPatternComponent {
                    regexp: Some(()),
                    pattern: Cow::Borrowed(b""),
                    group_name_list: Cow::Borrowed(&[]),
                    exact_match_value: Vec::new(),
                    has_regexp_groups: true,
                    component_type: UrlPatternComponentType::Regexp,
                    steps: None,
                }
            ),
            Err("custom regex match exception")
        );
    }

    /// The regular expressions of the forms of `generate_regular_expression_and_name_list`
    /// (`url_pattern_helpers.cpp:26-163`).
    #[test]
    fn regular_expressions() {
        let mut provider = Recorder::default();
        for (input, options, want, names) in [
            (
                "/foo/:bar",
                O::PATHNAME,
                "^\\/foo(?:\\/([^\\/]+?))$",
                vec!["bar"],
            ),
            ("{a.b}?", O::DEFAULT, "^(?:a\\.b)?$", vec![]),
            (":a?", O::DEFAULT, "^([^]+?)?$", vec!["a"]),
            (":a+", O::HOSTNAME, "^((?:[^\\.]+?)+)$", vec!["a"]),
            (
                "{x:a(\\d+)y}*",
                O::DEFAULT,
                "^(?:x((?:\\d+)(?:yx(?:\\d+))*)y)?$",
                vec!["a"],
            ),
            (
                "/:a+",
                O::PATHNAME,
                "^(?:\\/((?:[^\\/]+?)(?:\\/(?:[^\\/]+?))*))$",
                vec!["a"],
            ),
            ("*/(x)", O::DEFAULT, "^(.*)\\/(x)$", vec!["0", "1"]),
        ] {
            let c = UrlPatternComponent::compile(
                &mut provider,
                input.as_bytes(),
                &mut identity,
                &options,
            )
            .unwrap();
            assert_eq!(
                provider.created.last().map(|(s, _)| s.as_str()),
                Some(want),
                "{input}"
            );
            let names: Vec<Vec<u8>> = names.iter().map(|n| n.as_bytes().to_vec()).collect();
            assert_eq!(c.group_name_list, names, "{input}");
        }
    }

    /// The braces and escapes of `generate_pattern_string` (`url_pattern_helpers.cpp:
    /// 1077-1258`; ada's tests grouped_part_keeps_braces_without_prefix_option and
    /// grouped_part_keeps_braces_with_longer_prefix, `wpt_urlpattern_tests.cpp:666-756`, the
    /// pattern strings; ada #1329).
    #[test]
    fn pattern_strings() {
        for (input, options, want) in [
            ("{-:e}?.example.com", O::HOSTNAME, "{-:e}?.example.com"),
            ("{a:x}?", O::DEFAULT, "{a:x}?"),
            ("/a{/:b}?", O::PATHNAME, "/a/:b?"),
            ("{/9*}", O::PATHNAME, "{/9*}"),
            ("/a{/9*}?", O::PATHNAME, "/a{/9*}?"),
            ("/a{/ab:id}?", O::PATHNAME, "/a{/ab:id}?"),
            (":a{b}", O::DEFAULT, "{:a}b"),
            (":a(x)", O::DEFAULT, ":a(x)"),
            (":a(\\d)", O::DEFAULT, ":a(\\d)"),
            (":a{(x)}", O::DEFAULT, "{:a}(x)"),
            ("(x)", O::DEFAULT, "(x)"),
            ("{:a\\b}", O::DEFAULT, "{:a\\b}"),
            ("{:a-b}", O::DEFAULT, "{:a-b}"),
            ("/(.*)", O::PATHNAME, "/*"),
            ("/a/(.*)", O::PATHNAME, "/a/*"),
            (":a(.*)", O::DEFAULT, ":a(.*)"),
            (":a*", O::DEFAULT, ":a*"),
            (":a(.*)(.*)", O::DEFAULT, ":a(.*)(.*)"),
            ("{a\\:b}?", O::DEFAULT, "{a\\:b}?"),
            ("([^\\/]+?)", O::PATHNAME, "([^\\/]+?)"),
            ("/a/{:b}", O::PATHNAME, "/a/{:b}"),
            ("/:x\u{e9}", O::PATHNAME, "/:x\u{e9}"),
        ] {
            let mut provider = Recorder::default();
            let c = UrlPatternComponent::compile(
                &mut provider,
                input.as_bytes(),
                &mut identity,
                &options,
            )
            .unwrap();
            assert_eq!(String::from_utf8_lossy(&c.pattern), want, "{input}");
        }
        // A byte at or above 0x80 first in fixed text or a suffix: not a name code point
        // (module docs), so no grouping and no "\".
        assert!(!first_is_name_code_point(b"\xc3\xa9"));
        assert!(first_is_name_code_point(b"a"));
        assert!(!first_is_name_code_point(b""));
        assert_eq!(char_as_code_point(0xc3), 0xFFFF_FFC3);
    }

    /// `create_component_match_result` (`url_pattern-inl.h:157-180`): the 2 lists cut to the
    /// shorter.
    #[test]
    fn match_results() {
        let (c, _) = compile("(a)(b)", &O::DEFAULT);
        let own = |v: &[u8]| Some(Cow::Owned(v.to_vec()));
        let r = c.create_component_match_result(b"in", UrlPatternGroups::List(vec![own(b"x")]));
        assert_eq!(r.input, b"in");
        assert_eq!(r.groups, [(b"0".to_vec(), Some(b"x".to_vec()))]);
        let r = c.create_component_match_result(
            b"",
            UrlPatternGroups::List(vec![None, own(b""), own(b"z")]),
        );
        assert_eq!(
            r.groups,
            [(b"0".to_vec(), None), (b"1".to_vec(), Some(Vec::new()))]
        );
        // The 2 forms with no list.
        let (c, _) = compile("*", &O::DEFAULT);
        let r = c.create_component_match_result(b"in", UrlPatternGroups::Input);
        assert_eq!(r.groups, [(b"0".to_vec(), Some(b"in".to_vec()))]);
        let r = c.create_component_match_result(b"in", UrlPatternGroups::None);
        assert_eq!((r.input, r.groups), (b"in".to_vec(), Vec::new()));
    }
}
