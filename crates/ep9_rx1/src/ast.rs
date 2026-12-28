// Copyright 2016 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-ast.h at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The tree that the parser builds (the node kinds of V8 `regexp-ast.h`).
//!
//! ```text
//! V8 (zone objects, pointers)            RX1 (values and slices in the arena of the job, memory.rs)
//! Tree subclasses                        Tree enum, one variant per subclass
//! CharacterRange lists (ICU sets)        ClassItem lists: ranges, \d \s \w ., \p{..} by name
//! Capture objects shared by references   Tree::Capture in place; BackReference holds indices
//!                                        (one shared list per name)
//! CharacterClassStrings (a ZoneMap)      ClassStrings (a list in V8's order)
//! ```
//!
//! The parser keeps class escapes and property escapes by name ([`ClassItem`]). V8 turns them
//! into code point ranges in the parser (`CharacterRange::AddClassEscape`, ICU sets, the case
//! closure under `i`). In RX1 that step is the compiler's (RX1-1), with the Unicode sets.
//! `min_match` and `max_match` are not stored; [`Tree::max_match_is_zero`] is the one question
//! the parser asks (V8 `Builder::AddQuantifierToAtom`).

use std::cell::Cell;

use ep9_mem::{AVec, Arena};

use crate::flags::Flags;
use crate::memory;

/// V8 `Tree::kInfinity`: an unbounded quantifier maximum.
pub const INFINITY: u32 = i32::MAX as u32;

/// A node of the pattern tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tree<'a> {
    /// `a|b|...` (two or more alternatives).
    Disjunction(&'a [Tree<'a>]),
    /// A sequence of two or more terms.
    Alternative(&'a [Tree<'a>]),
    /// `^`, `$`, `\b`, `\B`.
    Assertion(AssertionType),
    /// A character class without `v`, or a class escape or `.` outside a class.
    ClassRanges(ClassRanges<'a>),
    /// A `v`-mode class operand (V8 `ClassSetOperand`): code points and strings.
    ClassSetOperand(ClassSetOperand<'a>),
    /// A `v`-mode class (V8 `ClassSetExpression`).
    ClassSetExpression(ClassSetExpression<'a>),
    /// Literal code units.
    Atom(&'a [u16]),
    /// Two or more text elements ([`Tree::Atom`] or [`Tree::ClassRanges`]).
    Text(&'a [Tree<'a>]),
    /// A quantified atom.
    Quantifier(Quantifier<'a>),
    /// A capturing group.
    Capture(Capture<'a>),
    /// A non-capturing group `(?:...)`, with its modifiers applied (`(?i:...)`).
    Group(Group<'a>),
    /// A look-ahead or look-behind.
    Lookaround(Lookaround<'a>),
    /// `\1` or `\k<name>`.
    BackReference(BackReference<'a>),
    /// The empty pattern.
    Empty,
}

/// The kinds of [`Tree::Assertion`] (V8 `Assertion::Type`; `END_OF_BUFFER` comes only
/// with V8's `--js-regexp-buffer-boundaries` flag, which RX1 does not port).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssertionType {
    /// `^` with `m`.
    StartOfLine,
    /// `^`.
    StartOfInput,
    /// `$` with `m`.
    EndOfLine,
    /// `$`.
    EndOfInput,
    /// `\b`.
    Boundary,
    /// `\B`.
    NonBoundary,
}

/// The named standard sets (V8 `StandardCharacterSet`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StandardSet {
    /// `\s`.
    Whitespace,
    /// `\S`.
    NotWhitespace,
    /// `\w`.
    Word,
    /// `\W`.
    NotWord,
    /// `\d`.
    Digit,
    /// `\D`.
    NotDigit,
    /// `.` without `s`.
    NotLineTerminator,
    /// `.` with `s`.
    Everything,
}

impl StandardSet {
    /// The set of the escape letter `c` (`d D s S w W`).
    pub(crate) fn of_escape(c: u32) -> Option<StandardSet> {
        Some(match char::from_u32(c)? {
            'd' => StandardSet::Digit,
            'D' => StandardSet::NotDigit,
            's' => StandardSet::Whitespace,
            'S' => StandardSet::NotWhitespace,
            'w' => StandardSet::Word,
            'W' => StandardSet::NotWord,
            _ => return None,
        })
    }

    /// True if the set holds a code point above U+FFFF (V8 `NeedsDesugaringForUnicode`).
    fn has_non_bmp(self) -> bool {
        matches!(
            self,
            StandardSet::NotWhitespace
                | StandardSet::NotWord
                | StandardSet::NotDigit
                | StandardSet::NotLineTerminator
                | StandardSet::Everything
        )
    }
}

/// A Unicode property of `\p{...}` and `\P{...}`, by its short name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    /// A General_Category value (`\p{Lu}`, `\p{gc=Letter}`).
    GeneralCategory(&'static str),
    /// A Script value (`\p{sc=Grek}`).
    Script(&'static str),
    /// A Script_Extensions value (`\p{scx=Grek}`).
    ScriptExtensions(&'static str),
    /// A binary property, by its canonical name (`\p{Alpha}` is `Alphabetic`).
    Binary(&'static str),
    /// A binary property of strings (`v` only; `\p{RGI_Emoji}`).
    OfStrings(&'static str),
    /// `Any`.
    Any,
    /// `ASCII`.
    Ascii,
    /// `Assigned`.
    Assigned,
}

/// One element of a class: code points or a named set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassItem {
    /// The code points `from..=to`.
    Range(u32, u32),
    /// `\d`, `\s`, `\w`, `.` and their complements.
    Standard(StandardSet),
    /// `\p{..}` (`negated: false`) or `\P{..}` (`negated: true`).
    Property {
        /// The property.
        property: Property,
        /// `\P`.
        negated: bool,
    },
}

impl ClassItem {
    /// True if the item may hold a code point above U+FFFF or a surrogate (V8
    /// `NeedsDesugaringForUnicode` on the ranges; a property counts as may).
    fn may_need_desugaring(self) -> bool {
        match self {
            ClassItem::Range(from, to) => to >= 0x10000 || (from <= 0xdfff && to >= 0xd800),
            ClassItem::Standard(s) => s.has_non_bmp(),
            ClassItem::Property { .. } => true,
        }
    }
}

/// A class of single code points (V8 `ClassRanges`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassRanges<'a> {
    /// The items, in pattern order (not canonicalized).
    pub items: &'a [ClassItem],
    /// `[^...]`.
    pub negated: bool,
}

impl ClassRanges<'_> {
    /// V8 `TextBuilder::NeedsDesugaringForUnicode`: in Unicode mode a class that may match a
    /// surrogate pair or a lone surrogate is its own term, not part of a [`Tree::Text`]. This
    /// form only decides the tree shape; a negated class always counts.
    pub(crate) fn needs_desugaring_for_unicode(&self, flags: Flags) -> bool {
        if !flags.either_unicode() {
            return false;
        }
        if flags.ignore_case() || self.negated {
            return true;
        }
        self.items.iter().any(|i| i.may_need_desugaring())
    }
}

/// The strings of a `v`-mode class: code points -> the string as a tree (V8
/// `CharacterClassStrings`), each key once, in V8's order of the keys (`class_strings`).
pub type ClassStrings<'a> = &'a [(ClassString<'a>, Tree<'a>)];

/// A key of [`ClassStrings`]: longer strings sort first, then by code point (V8
/// `CharacterClassStringLess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassString<'a>(pub &'a [u32]);

/// The strings of `list` in order. Of two with one key, the first one stays (V8 `emplace`).
pub(crate) fn class_strings<'a>(
    mut list: AVec<'a, (ClassString<'a>, Tree<'a>)>,
) -> ClassStrings<'a> {
    list.sort_by_key(|string| string.0);
    list.dedup_by_key(|string| string.0);
    memory::done(list)
}

impl Ord for ClassString<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .0
            .len()
            .cmp(&self.0.len())
            .then_with(|| self.0.cmp(other.0))
    }
}

impl PartialOrd for ClassString<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A `v`-mode class operand (V8 `ClassSetOperand`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ClassSetOperand<'a> {
    /// The code point items. A property of strings is an item too ([`Property::OfStrings`]):
    /// its strings come with the Unicode set (RX1-1).
    pub items: &'a [ClassItem],
    /// The strings of `\q{..}` (each alternative whose length is not 1).
    pub strings: ClassStrings<'a>,
}

/// The set operation of a [`ClassSetExpression`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassSetOperation {
    /// `[ab]`.
    Union,
    /// `[a&&b]`.
    Intersection,
    /// `[a--b]`.
    Subtraction,
}

/// A `v`-mode class (V8 `ClassSetExpression`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassSetExpression<'a> {
    /// The operation.
    pub operation: ClassSetOperation,
    /// `[^...]`.
    pub negated: bool,
    /// MayContainStrings (ECMA-262 22.2.1.6).
    pub may_contain_strings: bool,
    /// The operands: [`Tree::ClassSetOperand`] or [`Tree::ClassSetExpression`].
    pub operands: &'a [Tree<'a>],
}

impl ClassSetExpression<'_> {
    /// V8 `ClassSetExpression::Empty`: `[]` (nothing) or `[^]` (everything).
    pub(crate) fn empty(negated: bool, arena: &Arena) -> Tree<'_> {
        let nothing = Tree::ClassSetOperand(ClassSetOperand::default());
        Tree::ClassSetExpression(ClassSetExpression {
            operation: ClassSetOperation::Union,
            negated,
            may_contain_strings: false,
            operands: std::slice::from_ref(memory::one(arena, nothing)),
        })
    }
}

/// The kinds of [`Quantifier`] (V8 `Quantifier::QuantifierType`; `POSSESSIVE` comes only
/// with a V8 debug flag and is not ported).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuantifierType {
    /// `a*`.
    Greedy,
    /// `a*?`.
    NonGreedy,
}

/// A quantified atom (V8 `Quantifier`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantifier<'a> {
    /// The minimum count.
    pub min: u32,
    /// The maximum count ([`INFINITY`] for none).
    pub max: u32,
    /// Greedy or not.
    pub kind: QuantifierType,
    /// The quantifier's number in pattern order (V8 `index`).
    pub index: u32,
    /// The atom.
    pub body: &'a Tree<'a>,
}

/// A capturing group (V8 `Capture`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture<'a> {
    /// The group number (1 for the first group).
    pub index: u32,
    /// The group name (code units), if any.
    pub name: Option<&'a [u16]>,
    /// The body.
    pub body: &'a Tree<'a>,
}

/// A non-capturing group (V8 `Group`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    /// The flags inside the group (the modifiers applied).
    pub flags: Flags,
    /// The body.
    pub body: &'a Tree<'a>,
}

/// The direction of a [`Lookaround`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LookaroundType {
    /// `(?=` and `(?!`.
    Lookahead,
    /// `(?<=` and `(?<!`.
    Lookbehind,
}

/// A look-around assertion (V8 `Lookaround`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lookaround<'a> {
    /// `(?=`, `(?<=`.
    pub positive: bool,
    /// The direction.
    pub kind: LookaroundType,
    /// The number of captures inside.
    pub capture_count: u32,
    /// The first capture index inside (V8 `capture_from`).
    pub capture_from: u32,
    /// The look-around's number in pattern order (V8 `index`).
    pub index: u32,
    /// The body.
    pub body: &'a Tree<'a>,
}

/// A back reference (V8 `BackReference`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackReference<'a> {
    /// The groups it refers to: one for `\n`; for `\k<name>` every group of that name. The
    /// references to one name share one list (V8 shares the `Capture` objects), which the parser
    /// puts in at the end of the pattern.
    pub captures: &'a Cell<&'a [u32]>,
    /// The name of `\k<name>`.
    pub name: Option<&'a [u16]>,
}

impl Tree<'_> {
    /// True for the text elements (V8 `IsTextElement`).
    pub fn is_text_element(&self) -> bool {
        matches!(
            self,
            Tree::Atom(_)
                | Tree::Text(_)
                | Tree::ClassRanges(_)
                | Tree::ClassSetOperand(_)
                | Tree::ClassSetExpression(_)
        )
    }

    /// True if the node only ever matches the empty string (V8 `max_match() == 0`). A class
    /// with a property item counts as non-empty (the ranges are known only to the compiler);
    /// that keeps a quantifier V8 may drop, which matches the same strings.
    pub fn max_match_is_zero(&self) -> bool {
        match self {
            Tree::Assertion(_) | Tree::Lookaround(_) | Tree::Empty => true,
            Tree::Atom(units) => units.is_empty(),
            Tree::Text(elements) => elements.iter().all(Tree::max_match_is_zero),
            Tree::ClassRanges(_) => false,
            Tree::ClassSetOperand(op) => {
                op.items.is_empty() && op.strings.iter().all(|s| s.1.max_match_is_zero())
            }
            Tree::ClassSetExpression(e) => {
                !e.negated && e.operands.iter().all(Tree::max_match_is_zero)
            }
            Tree::Disjunction(alts) | Tree::Alternative(alts) => {
                alts.iter().all(Tree::max_match_is_zero)
            }
            Tree::Quantifier(q) => q.max == 0 || q.body.max_match_is_zero(),
            Tree::Capture(c) => c.body.max_match_is_zero(),
            Tree::Group(g) => g.body.max_match_is_zero(),
            Tree::BackReference(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_strings_sort_longest_first() {
        let arena = ep9_mem::Arena::new();
        let mut list = Vec::new_in(&arena);
        list.push((ClassString(&[1]), Tree::Empty));
        list.push((ClassString(&[2, 3]), Tree::Atom(&[2])));
        list.push((ClassString(&[1, 4]), Tree::Empty));
        list.push((ClassString(&[2, 3]), Tree::Empty));
        let strings = class_strings(list);
        let keys: Vec<&[u32]> = strings.iter().map(|s| s.0.0).collect();
        assert_eq!(keys, [&[1, 4][..], &[2, 3], &[1]]);
        // The first string with a key stays.
        assert_eq!(strings[1].1, Tree::Atom(&[2]));
    }

    #[test]
    fn max_match_is_zero_follows_v8() {
        assert!(Tree::Empty.max_match_is_zero());
        assert!(Tree::Assertion(AssertionType::Boundary).max_match_is_zero());
        assert!(!Tree::Atom(&[0x61]).max_match_is_zero());
        let arena = &Arena::new();
        assert!(ClassSetExpression::empty(false, arena).max_match_is_zero());
        assert!(!ClassSetExpression::empty(true, arena).max_match_is_zero());
        let q = Tree::Quantifier(Quantifier {
            min: 0,
            max: 0,
            kind: QuantifierType::Greedy,
            index: 0,
            body: &Tree::Atom(&[0x61]),
        });
        assert!(q.max_match_is_zero());
    }
}
