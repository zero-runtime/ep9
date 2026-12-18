// Copyright 2019 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-compiler.cc (EmitClassRanges, GenerateBranches,
// EmitBoundaryTest, EmitDoubleBoundaryTest, EmitUseLookupTable, CutOutRange,
// SplitSearchSpace) and src/regexp/regexp-compiler-tonode.cc (ClassRanges::is_standard) at
// 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The code for one class character (V8 `EmitClassRanges`).
//!
//! ```text
//! empty / everything             -> a GoTo or only a bounds check
//! a standard set                 -> CheckSpecialClassRanges (when the backend has it)
//! 3..8 members, few varying bits -> (c & mask) == value and a range check
//! else                           -> a tree of compares on the range borders; a table
//!                                   lookup for a 128-unit page with many borders
//! ```

use crate::ast::StandardSet;
use crate::bytecode::{StandardCharacterSet, TABLE_MASK, TABLE_SIZE};
use crate::charset::{self, CharacterRange};
use crate::compiler::analysis::{
    DIGIT_RANGES, LINE_TERMINATOR_RANGES, SPACE_RANGES, WORD_RANGES, compare_inverse_ranges,
    compare_ranges,
};
use crate::compiler::node::ClassNode;
use crate::compiler::quick_check::{QuickCheckPosition, char_mask};
use crate::flags::Flags;
use crate::macro_assembler::{Label, MacroAssembler, Target};

/// V8 `RegExpMacroAssembler::kTableSizeBits`.
const TABLE_SIZE_BITS: u32 = 7;
/// V8 `String::kMaxOneByteCharCode`.
const MAX_ONE_BYTE_CHAR_CODE: u32 = 0xff;
/// V8 `kMaxRangesForInlineBranchGeneration`.
const MAX_RANGES_FOR_INLINE_BRANCH_GENERATION: usize = 16;

fn standard_character_set(set: StandardSet) -> StandardCharacterSet {
    match set {
        StandardSet::Whitespace => StandardCharacterSet::Whitespace,
        StandardSet::NotWhitespace => StandardCharacterSet::NotWhitespace,
        StandardSet::Word => StandardCharacterSet::Word,
        StandardSet::NotWord => StandardCharacterSet::NotWord,
        StandardSet::Digit => StandardCharacterSet::Digit,
        StandardSet::NotDigit => StandardCharacterSet::NotDigit,
        StandardSet::NotLineTerminator => StandardCharacterSet::NotLineTerminator,
        StandardSet::Everything => StandardCharacterSet::Everything,
    }
}

/// The table compares of V8 `ClassRanges::is_standard`, in V8's order (plus `\d`/`\D`).
fn compare_standard(ranges: &[CharacterRange]) -> Option<StandardCharacterSet> {
    if compare_ranges(ranges, DIGIT_RANGES) {
        Some(StandardCharacterSet::Digit)
    } else if compare_inverse_ranges(ranges, DIGIT_RANGES) {
        Some(StandardCharacterSet::NotDigit)
    } else if compare_ranges(ranges, SPACE_RANGES) {
        Some(StandardCharacterSet::Whitespace)
    } else if compare_inverse_ranges(ranges, SPACE_RANGES) {
        Some(StandardCharacterSet::NotWhitespace)
    } else if compare_inverse_ranges(ranges, LINE_TERMINATOR_RANGES) {
        Some(StandardCharacterSet::NotLineTerminator)
    } else if compare_ranges(ranges, LINE_TERMINATOR_RANGES) {
        Some(StandardCharacterSet::LineTerminator)
    } else if compare_ranges(ranges, WORD_RANGES) {
        Some(StandardCharacterSet::Word)
    } else if compare_inverse_ranges(ranges, WORD_RANGES) {
        Some(StandardCharacterSet::NotWord)
    } else {
        None
    }
}

/// V8 `ClassRanges::is_standard` and `standard_type` as `EmitClassRanges` sees them.
///
/// V8 keeps the type it finds on the class. The analysis asks first, for a class of an `i`
/// node without `u` or `v` (V8 `MakeCaseIndependent`), on the ranges as the parser made them;
/// a type found there stays. Otherwise the code generator asks on the ranges it emits
/// (canonical, and clamped to Latin-1 for a one-byte program).
fn standard_type(
    cr: &ClassNode,
    flags: Flags,
    emitted: &[CharacterRange],
) -> Option<StandardCharacterSet> {
    if cr.negated {
        return None;
    }
    if let Some(set) = cr.standard {
        return Some(standard_character_set(set));
    }
    if flags.ignore_case() && !flags.either_unicode() {
        let found = if charset::is_canonical(&cr.ranges) {
            compare_standard(&cr.ranges)
        } else {
            let mut ranges = cr.ranges.clone();
            charset::canonicalize(&mut ranges);
            compare_standard(&ranges)
        };
        if found.is_some() {
            return found;
        }
    }
    compare_standard(emitted)
}

/// V8 `EmitClassRanges`.
pub(super) fn emit_class_ranges(
    masm: &mut dyn MacroAssembler,
    cr: &ClassNode,
    flags: Flags,
    one_byte: bool,
    on_failure: Target,
    cp_offset: i32,
    check_offset: bool,
    preloaded: bool,
    known: Option<QuickCheckPosition>,
) {
    let mut ranges = cr.ranges.clone();
    charset::canonicalize(&mut ranges);
    // Only the code units the subject can hold.
    if one_byte {
        charset::clamp_to_one_byte(&mut ranges);
    }

    if ranges.is_empty() {
        if !cr.negated {
            masm.go_to(on_failure);
        }
        if check_offset {
            masm.check_position(cp_offset, on_failure);
        }
        return;
    }

    let max_char = char_mask(one_byte);
    if ranges.len() == 1 && ranges[0].is_everything(max_char) {
        if cr.negated {
            masm.go_to(on_failure);
        } else if check_offset {
            // The search loop of an unanchored pattern comes here.
            masm.check_position(cp_offset, on_failure);
        }
        return;
    }

    if !preloaded {
        masm.load_current_character(cp_offset, on_failure, check_offset, 1, None);
    }

    if let Some(set) = standard_type(cr, flags, &ranges)
        && masm.can_optimize_special_class_ranges(set)
    {
        masm.check_special_class_ranges(set, on_failure);
        return;
    }

    if emit_masked_fold(masm, cr, one_byte, &ranges, on_failure, known) {
        return;
    }

    // Many ranges: the backend may have one compact check (V8's bytecode backend does not).
    if ranges.len() > MAX_RANGES_FOR_INLINE_BRANCH_GENERATION {
        // A range check falls through on a miss, so the logic is inverted.
        let done = if cr.negated {
            masm.check_character_in_range_array(&ranges, on_failure)
        } else {
            masm.check_character_not_in_range_array(&ranges, on_failure)
        };
        if done {
            return;
        }
    }

    // The range borders: from each range its start (unless 0) and its end + 1.
    let mut boundaries = Vec::with_capacity(ranges.len() * 2);
    let mut zeroth_entry_is_failure = !cr.negated;
    for (i, range) in ranges.iter().enumerate() {
        if range.from() == 0 {
            debug_assert_eq!(i, 0);
            zeroth_entry_is_failure = !zeroth_entry_is_failure;
        } else {
            boundaries.push(range.from());
        }
        boundaries.push(range.to() + 1);
    }
    let mut end_index = boundaries.len() - 1;
    if boundaries[end_index] > max_char {
        end_index -= 1;
    }

    let fall_through = masm.new_label();
    let (even, odd) = if zeroth_entry_is_failure {
        (Some(fall_through), on_failure)
    } else {
        (on_failure, Some(fall_through))
    };
    generate_branches(
        masm,
        &mut boundaries,
        0,
        end_index,
        0,
        max_char,
        fall_through,
        even,
        odd,
    );
    masm.bind(fall_through);
}

/// The masked fold of V8 `EmitClassRanges`: a class of 3 to 8 members that differ in at most
/// 4 bits, whose span holds no other solution of `(x & mask) == c`, is two checks.
fn emit_masked_fold(
    masm: &mut dyn MacroAssembler,
    cr: &ClassNode,
    one_byte: bool,
    ranges: &[CharacterRange],
    on_failure: Target,
    known: Option<QuickCheckPosition>,
) -> bool {
    const MIN_MEMBERS: u32 = 3;
    const MAX_MEMBERS: u32 = 8;
    let lo = ranges[0].from();
    let hi = ranges[ranges.len() - 1].to();
    if hi > 0xffff {
        return false;
    }
    // The bits that vary across the members.
    let mut diff = 0u32;
    let mut member_count = 0u32;
    'ranges: for r in ranges {
        for ch in r.from()..=r.to() {
            member_count += 1;
            if member_count > MAX_MEMBERS {
                break 'ranges;
            }
            diff |= ch ^ lo;
        }
    }
    if !(MIN_MEMBERS..=MAX_MEMBERS).contains(&member_count) || diff.count_ones() > 4 {
        return false;
    }
    let mask = char_mask(one_byte) & !diff;
    let c = lo & mask;
    // Every solution in the span must be a member (each submask of diff).
    let mut solutions = 0;
    let mut sub = 0u32;
    loop {
        let x = c | sub;
        if (lo..=hi).contains(&x) {
            solutions += 1;
        }
        if sub == diff {
            break;
        }
        sub = sub.wrapping_sub(diff) & diff;
    }
    if solutions != member_count {
        return false;
    }
    // A quick check that passed may have proved the mask equation already.
    let mask_known = known.is_some_and(|k| (k.mask & mask) == mask && (k.value & mask) == c);
    let (lo, hi) = (lo as u16, hi as u16);
    if !cr.negated {
        if !mask_known {
            masm.check_not_character_after_and(c, mask, on_failure);
        }
        masm.check_character_not_in_range(lo, hi, on_failure);
    } else if mask_known {
        masm.check_character_in_range(lo, hi, on_failure);
    } else {
        let ok = masm.new_label();
        masm.check_not_character_after_and(c, mask, Some(ok));
        masm.check_character_in_range(lo, hi, on_failure);
        masm.bind(ok);
    }
    true
}

/// V8 `EmitBoundaryTest`.
fn emit_boundary_test(
    masm: &mut dyn MacroAssembler,
    border: u32,
    fall_through: Label,
    above_or_equal: Target,
    below: Target,
) {
    if below != Some(fall_through) {
        masm.check_character_lt(border as u16, below);
        if above_or_equal != Some(fall_through) {
            masm.go_to(above_or_equal);
        }
    } else {
        masm.check_character_gt((border - 1) as u16, above_or_equal);
    }
}

/// V8 `EmitDoubleBoundaryTest`.
fn emit_double_boundary_test(
    masm: &mut dyn MacroAssembler,
    first: u32,
    last: u32,
    fall_through: Label,
    in_range: Target,
    out_of_range: Target,
) {
    if in_range == Some(fall_through) {
        if first == last {
            masm.check_not_character(first, out_of_range);
        } else {
            masm.check_character_not_in_range(first as u16, last as u16, out_of_range);
        }
    } else {
        if first == last {
            masm.check_character(first, in_range);
        } else {
            masm.check_character_in_range(first as u16, last as u16, in_range);
        }
        if out_of_range != Some(fall_through) {
            masm.go_to(out_of_range);
        }
    }
}

/// V8 `EmitUseLookupTable`: the borders `start_index..=end_index` are on one 128-unit page.
fn emit_use_lookup_table(
    masm: &mut dyn MacroAssembler,
    ranges: &[u32],
    start_index: usize,
    end_index: usize,
    fall_through: Label,
    even_label: Target,
    odd_label: Target,
) {
    let size = TABLE_SIZE as u32;
    let mut templ = [0u8; TABLE_SIZE];
    let (on_bit_set, on_bit_clear, mut bit) = if even_label == Some(fall_through) {
        (odd_label, even_label, 1u8)
    } else {
        (even_label, odd_label, 0u8)
    };
    let mut i = 0;
    while i < (ranges[start_index] & TABLE_MASK) && i < size {
        templ[i as usize] = bit;
        i += 1;
    }
    let mut j = 0;
    bit ^= 1;
    for k in start_index..end_index {
        j = ranges[k] & TABLE_MASK;
        while j < (ranges[k + 1] & TABLE_MASK) {
            templ[j as usize] = bit;
            j += 1;
        }
        bit ^= 1;
    }
    for t in &mut templ[j as usize..] {
        *t = bit;
    }
    masm.check_bit_in_table(&templ, on_bit_set);
    if on_bit_clear != Some(fall_through) {
        masm.go_to(on_bit_clear);
    }
}

/// V8 `CutOutRange`: one test for the range at `cut_index`, then the range is merged into
/// its neighbours (each border keeps its even or odd place).
fn cut_out_range(
    masm: &mut dyn MacroAssembler,
    ranges: &mut [u32],
    start_index: usize,
    end_index: usize,
    cut_index: usize,
    even_label: Target,
    odd_label: Target,
) {
    let odd = (cut_index - start_index) & 1 == 1;
    let in_range_label = if odd { odd_label } else { even_label };
    let dummy = masm.new_label();
    emit_double_boundary_test(
        masm,
        ranges[cut_index],
        ranges[cut_index + 1] - 1,
        dummy,
        in_range_label,
        Some(dummy),
    );
    debug_assert!(!masm.is_linked(dummy));
    for j in (start_index + 1..=cut_index).rev() {
        ranges[j] = ranges[j - 1];
    }
    for j in cut_index + 1..end_index {
        ranges[j] = ranges[j + 1];
    }
}

/// V8 `SplitSearchSpace`: returns (new_start_index, new_end_index, border).
fn split_search_space(ranges: &[u32], start_index: usize, end_index: usize) -> (usize, usize, u32) {
    let size = TABLE_SIZE as u32;
    let first = ranges[start_index];
    let last = ranges[end_index] - 1;

    let mut new_start_index = start_index;
    let mut border = (ranges[start_index] & !TABLE_MASK) + size;
    while new_start_index < end_index {
        if ranges[new_start_index] > border {
            break;
        }
        new_start_index += 1;
    }
    // new_start_index: the first border past this 128-unit page.

    // A wide space: a binary chop, not page by page (not finer than a page, which one
    // table handles).
    let binary_chop_index = (end_index + start_index) / 2;
    // The first test keeps the Latin-1 path to one branch.
    if border - 1 > MAX_ONE_BYTE_CHAR_CODE
        && end_index - start_index > (new_start_index - start_index) * 2
        && last - first > size * 2
        && binary_chop_index > new_start_index
        && ranges[binary_chop_index] >= first + 2 * size
    {
        let mut scan_forward_for_section_border = binary_chop_index;
        let new_border = (ranges[binary_chop_index] | TABLE_MASK) + 1;
        while scan_forward_for_section_border < end_index {
            if ranges[scan_forward_for_section_border] > new_border {
                new_start_index = scan_forward_for_section_border;
                border = new_border;
                break;
            }
            scan_forward_for_section_border += 1;
        }
    }

    debug_assert!(new_start_index > start_index);
    let mut new_end_index = new_start_index - 1;
    if ranges[new_end_index] == border {
        new_end_index -= 1;
    }
    if border >= ranges[end_index] {
        border = ranges[end_index];
        new_start_index = end_index; // Not used.
        new_end_index = end_index - 1;
    }
    (new_start_index, new_end_index, border)
}

/// V8 `GenerateBranches`: the borders `start_index..=end_index`; a character between an even
/// and an odd border (counted from `start_index`) goes to `even_label`, else to `odd_label`.
/// The character is known to be in `min_char..=max_char`.
fn generate_branches(
    masm: &mut dyn MacroAssembler,
    ranges: &mut [u32],
    start_index: usize,
    end_index: usize,
    min_char: u32,
    max_char: u32,
    fall_through: Label,
    even_label: Target,
    odd_label: Target,
) {
    let first = ranges[start_index];
    let last = ranges[end_index] - 1;
    debug_assert!(min_char < first);

    // Only before or on-or-after one character.
    if start_index == end_index {
        emit_boundary_test(masm, first, fall_through, even_label, odd_label);
        return;
    }

    // One interval in the middle.
    if start_index + 1 == end_index {
        emit_double_boundary_test(masm, first, last, fall_through, even_label, odd_label);
        return;
    }

    // Few intervals: test them one by one, single characters first.
    if end_index - start_index <= 6 {
        let cut = (start_index..end_index)
            .find(|&i| ranges[i] == ranges[i + 1] - 1)
            .unwrap_or(start_index);
        cut_out_range(
            masm,
            ranges,
            start_index,
            end_index,
            cut,
            even_label,
            odd_label,
        );
        debug_assert!(end_index - start_index >= 2);
        generate_branches(
            masm,
            ranges,
            start_index + 1,
            end_index - 1,
            min_char,
            max_char,
            fall_through,
            even_label,
            odd_label,
        );
        return;
    }

    // Many intervals: a table per 128-unit page.
    if (max_char >> TABLE_SIZE_BITS) == (min_char >> TABLE_SIZE_BITS) {
        emit_use_lookup_table(
            masm,
            ranges,
            start_index,
            end_index,
            fall_through,
            even_label,
            odd_label,
        );
        return;
    }

    if (min_char >> TABLE_SIZE_BITS) != (first >> TABLE_SIZE_BITS) {
        masm.check_character_lt(first as u16, odd_label);
        generate_branches(
            masm,
            ranges,
            start_index + 1,
            end_index,
            first,
            max_char,
            fall_through,
            odd_label,
            even_label,
        );
        return;
    }

    let (new_start_index, new_end_index, border) =
        split_search_space(ranges, start_index, end_index);

    let handle_rest = masm.new_label();
    let mut above = Some(handle_rest);
    if border == last + 1 {
        // Nothing starts past the border: above it is one of the end labels.
        above = if (end_index & 1) != (start_index & 1) {
            odd_label
        } else {
            even_label
        };
        debug_assert_eq!(new_end_index, end_index - 1);
    }

    masm.check_character_gt((border - 1) as u16, above);
    let dummy = masm.new_label();
    generate_branches(
        masm,
        ranges,
        start_index,
        new_end_index,
        min_char,
        border - 1,
        dummy,
        even_label,
        odd_label,
    );
    if masm.is_linked(handle_rest) {
        masm.bind(handle_rest);
        let flip = (new_start_index & 1) != (start_index & 1);
        let (even, odd) = if flip {
            (odd_label, even_label)
        } else {
            (even_label, odd_label)
        };
        generate_branches(
            masm,
            ranges,
            new_start_index,
            end_index,
            border,
            max_char,
            dummy,
            even,
            odd,
        );
    }
}
