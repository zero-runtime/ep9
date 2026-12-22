//! The notes of the recognizer from the eval of a text to the first calls of its functions
//! (`one.rs`), so that a first call does not read its text a second time.
//!
//! ```text
//! eval of the text      skeleton_unit --> U, Facts --keep--> [newest | .. | oldest]   per thread
//! first call of g       find(the source of the unit with the stub of g) --> Facts
//!                         --Facts::one(the range of g)--> the bodies in g, its free names
//!                         no text, or no function with this range: scan of the text of g
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | N1 | The key is the source object and the range of the function. The source object: its address, its length and its SHA-256, which each unit has in its header (H02 F12). The range: both ends must be those of a function that the recognizer saw | The unit of the eval, its fragments and its copies in the eval cache share one source. The facts do not keep it alive, so another text can get its address later: that one has another hash |
//! | N2 | At most [`TEXTS`] texts of a thread, the newest ones, with at most [`BYTES`] in all. Facts with a function that has no list of names are not kept ([`Facts::whole`]): the text has deep functions with many names | The bound of the memory. The facts have offsets only: no text, no unit and no JS value stays alive for them |
//! | N3 | A function has the same unit with the facts and without them | Without them, `one.rs` runs the same pass on the text of the function, for the names that this compile needs, and the same walk over its notes. Debug builds compare the two |

use std::cell::RefCell;
use std::sync::Arc;

use ep9_bytecode::CompiledUnit;

use super::Facts;

/// N2. A program can use the functions of a few texts in turn.
const TEXTS: usize = 4;
/// N2. The facts have a quarter to two fifths of the bytes of their text (minified code), so this
/// is room for some 5 MB of it.
pub(super) const BYTES: usize = 2 << 20;

struct Kept {
    text: Key,
    facts: Arc<Facts>,
}

/// N1: the source object of a unit.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    at: usize,
    len: usize,
    hash: [u8; 32],
}

impl Key {
    /// `None`: a unit with no source.
    fn of(unit: &CompiledUnit) -> Option<Self> {
        let source = unit.source.as_ref()?;
        Some(Self {
            at: source.as_ptr().addr(),
            len: source.len(),
            hash: unit.header.source_hash,
        })
    }
}

thread_local! {
    /// The newest first.
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
}

/// Keeps the facts of the source of `unit`.
pub(crate) fn keep(unit: &CompiledUnit, facts: Arc<Facts>) {
    if let Some(text) = Key::of(unit) {
        KEPT.with_borrow_mut(|kept| insert(kept, Kept { text, facts }));
    }
}

fn insert(kept: &mut Vec<Kept>, new: Kept) {
    kept.retain(|k| k.text != new.text);
    if !new.facts.whole {
        return;
    }
    let Some(mut room) = BYTES.checked_sub(new.facts.size()) else {
        return;
    };
    kept.truncate(TEXTS - 1);
    let fit = kept.iter().take_while(|k| {
        let left = room.checked_sub(k.facts.size());
        room = left.unwrap_or(0);
        left.is_some()
    });
    let fit = fit.count();
    kept.truncate(fit);
    kept.insert(0, new);
}

/// The facts of the source of `unit`, if this thread has them.
pub(crate) fn find(unit: &CompiledUnit) -> Option<Arc<Facts>> {
    let text = Key::of(unit)?;
    KEPT.with_borrow_mut(|kept| look_up(kept, &text))
}

fn look_up(kept: &mut [Kept], text: &Key) -> Option<Arc<Facts>> {
    let i = kept.iter().position(|k| k.text == *text)?;
    // The text that is in use is the newest one.
    kept[..=i].rotate_right(1);
    Some(Arc::clone(&kept[0].facts))
}

/// Test only: the bytes of the facts of the newest text.
#[cfg(test)]
pub(crate) fn newest_bytes() -> usize {
    KEPT.with_borrow(|kept| kept.first().map_or(0, |k| k.facts.size()))
}

/// Test only: no kept facts, as on a thread that did not run the eval.
#[cfg(test)]
pub(crate) fn forget() {
    KEPT.with_borrow_mut(Vec::clear);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regex_check::Literals;

    fn text(n: u8) -> Key {
        Key {
            at: 64,
            len: 1,
            hash: [n; 32],
        }
    }

    /// Facts of `bytes` bytes or a little more.
    fn new(n: u8, bytes: usize) -> Kept {
        let mut facts =
            super::super::scan("function f() {}", Literals::Unknown, 0, false).expect("valid");
        facts.free.reserve_exact(bytes / 4);
        Kept {
            text: text(n),
            facts: Arc::new(facts),
        }
    }

    fn order(kept: &[Kept]) -> Vec<u8> {
        kept.iter().map(|k| k.text.hash[0]).collect()
    }

    /// N2: the number of texts, the bytes in all, and a text that is too large alone.
    #[test]
    fn a_thread_keeps_the_newest_texts_within_the_bound() {
        let kept = &mut Vec::new();
        for n in 1..=6 {
            insert(kept, new(n, 0));
        }
        assert_eq!(order(kept), [6, 5, 4, 3]);
        assert!(look_up(kept, &text(1)).is_none());
        assert!(look_up(kept, &text(4)).is_some());
        assert_eq!(order(kept), [4, 6, 5, 3]);
        // The same text again: one entry.
        insert(kept, new(6, 0));
        assert_eq!(order(kept), [6, 4, 5, 3]);
        insert(kept, new(7, BYTES / 2));
        assert_eq!(order(kept), [7, 6, 4, 5]);
        insert(kept, new(8, BYTES / 2));
        assert_eq!(order(kept), [8], "both are more than the bound");
        insert(kept, new(9, BYTES));
        assert_eq!(order(kept), [8]);
        // A function has no list.
        let mut part = new(10, 0);
        Arc::get_mut(&mut part.facts).expect("the only one").whole = false;
        insert(kept, part);
        assert_eq!(order(kept), [8]);
    }

    /// N1: each part of the key counts.
    #[test]
    fn another_source_object_has_no_facts() {
        let kept = &mut [new(1, 0)];
        let own = text(1);
        assert!(look_up(kept, &own).is_some());
        assert!(look_up(kept, &Key { at: 128, ..own }).is_none());
        assert!(look_up(kept, &Key { len: 2, ..own }).is_none());
        assert!(look_up(kept, &text(2)).is_none());
    }
}
