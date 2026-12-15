//! RX0's engine as `ep9_regexp` calls it, for the RX0 diff tests (tests/parse_equality.rs,
//! tests/set_equality.rs). Apart from `mod.rs` (the extractor and the walk), so that a crate
//! without `regress`, the ep9_vm RX1 tests, can read the corpus too.
#![allow(dead_code)]

use ep9_rx1::Flags;

use crate::corpus::Pair;

/// RX0's engine as `ep9_regexp` calls it (the flags mapping of `Rx0::compile`), without the
/// pre-pass: in Unicode mode surrogate pairs are joined, else one character per code unit.
pub(crate) fn rx0_accepts(p: &Pair, flags: Flags) -> bool {
    let unicode = flags.either_unicode();
    let rf = regress::Flags {
        icase: flags.ignore_case(),
        multiline: flags.multiline(),
        dot_all: flags.dot_all(),
        no_opt: false,
        unicode,
        unicode_sets: flags.unicode_sets(),
    };
    let chars: Vec<u32> = if unicode {
        char::decode_utf16(p.pattern.iter().copied())
            .map(|r| match r {
                Ok(c) => u32::from(c),
                Err(e) => u32::from(e.unpaired_surrogate()),
            })
            .collect()
    } else {
        p.pattern.iter().map(|&u| u32::from(u)).collect()
    };
    regress::Regex::from_unicode(chars.into_iter(), rf).is_ok()
}
