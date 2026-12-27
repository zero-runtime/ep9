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
//! | N1 | The key is the source object and the range of the function. The source object: [`SourceId`], which each unit has in its header. The range: both ends must be those of a function that the recognizer saw | The unit of the eval, its fragments and its copies in the eval cache share one source object. The facts do not keep it alive, and no later object has its id |
//! | N2 | At most [`TEXTS`] texts of a thread, the newest ones, with at most [`BYTES`] in all. Facts with a function that has no list of names are not kept ([`Facts::whole`]): the text has deep functions with many names | The bound of the memory. The facts have offsets only: no text, no unit and no JS value stays alive for them |
//! | N3 | A function has the same unit with the facts and without them | Without them, `one.rs` runs the same pass on the text of the function, for the names that this compile needs, and the same walk over its notes. Debug builds compare the two |
//! | N4 | The facts of files (`file.rs`) are apart: any number of texts, with at most [`FILE_BYTES`] in all, and the oldest leave first | A program loads hundreds of files, and their functions run at any time after that. Each one would push the facts of the others out |

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use ep9_bytecode::{CompiledUnit, SourceId};

use super::Facts;

/// N2. A program can use the functions of a few texts in turn.
const TEXTS: usize = 4;
/// N2. The facts have a quarter to two fifths of the bytes of their text (minified code), so this
/// is room for some 5 MB of it.
pub(super) const BYTES: usize = 2 << 20;

/// N4. Room for the notes of some 60 MB of text with common names.
pub(super) const FILE_BYTES: usize = 16 << 20;

struct Kept {
    /// N1.
    text: SourceId,
    facts: Arc<Facts>,
}

thread_local! {
    /// The newest first.
    static KEPT: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };
    static FILES: RefCell<Files> = RefCell::default();
}

/// N1. `None`: a unit with no source, or with another one than the front end gave it.
fn id_of(unit: &CompiledUnit) -> Option<SourceId> {
    unit.header.source_hash.id(unit.source.as_ref()?)
}

/// Keeps the facts of the source of `unit`.
pub(crate) fn keep(unit: &CompiledUnit, facts: Arc<Facts>) {
    if let Some(text) = id_of(unit) {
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

/// N4: keeps the facts of the source of `unit`, the unit of a file.
pub(crate) fn keep_file(unit: &CompiledUnit, mut facts: Arc<Facts>) {
    // The buffers of the pass have room for more: a file is kept for a long time.
    if let Some(facts) = Arc::get_mut(&mut facts) {
        facts.shrink();
    }
    if !facts.whole || facts.size() > FILE_BYTES {
        return;
    }
    if let Some(text) = id_of(unit) {
        FILES.with_borrow_mut(|files| files.insert(Kept { text, facts }));
    }
}

/// N4. The oldest first. The ids are in ascending order: each one is new.
#[derive(Default)]
struct Files {
    kept: VecDeque<Kept>,
    bytes: usize,
}

impl Files {
    fn insert(&mut self, new: Kept) {
        self.kept.retain(|k| k.text != new.text);
        self.kept.push_back(new);
        self.bytes = self.kept.iter().map(|k| k.facts.size()).sum();
        while self.bytes > FILE_BYTES
            && let Some(old) = self.kept.pop_front()
        {
            self.bytes -= old.facts.size();
        }
    }

    fn find(&self, text: &SourceId) -> Option<Arc<Facts>> {
        let found = self.kept.iter().rev().find(|k| k.text == *text)?;
        Some(Arc::clone(&found.facts))
    }
}

/// The facts of the source of `unit`, if this thread has them.
pub(crate) fn find(unit: &CompiledUnit) -> Option<Arc<Facts>> {
    let text = id_of(unit)?;
    let of_eval = KEPT.with_borrow_mut(|kept| look_up(kept, &text));
    of_eval.or_else(|| FILES.with_borrow(|files| files.find(&text)))
}

fn look_up(kept: &mut [Kept], text: &SourceId) -> Option<Arc<Facts>> {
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
    FILES.take();
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::{SourceHash, SourceText};

    use super::super::Code;
    use super::*;
    use crate::regex_check::Literals;

    /// 11 source objects.
    struct Texts(Vec<(SourceText, SourceHash)>);

    impl Texts {
        fn new() -> Self {
            let new = |_| {
                let text = "x".into();
                let hash = SourceHash::of(&text);
                (text, hash)
            };
            Self((0..11).map(new).collect())
        }

        fn id(&self, n: usize) -> SourceId {
            let (text, hash) = &self.0[n];
            hash.id(text).expect("of this text")
        }

        /// Facts of `bytes` bytes or a little more, of text `n`.
        fn kept(&self, n: usize, bytes: usize) -> Kept {
            let mut facts =
                super::super::scan("function f() {}", Code::Script, Literals::Unknown, 0, false)
                    .expect("valid");
            facts.free.reserve_exact(bytes / 4);
            Kept {
                text: self.id(n),
                facts: Arc::new(facts),
            }
        }

        fn order(&self, kept: &[Kept]) -> Vec<usize> {
            let of = |k: &Kept| (0..self.0.len()).find(|&n| self.id(n) == k.text);
            kept.iter().map(|k| of(k).expect("a text")).collect()
        }
    }

    /// N2: the number of texts, the bytes in all, and a text that is too large alone.
    #[test]
    fn a_thread_keeps_the_newest_texts_within_the_bound() {
        let kept = &mut Vec::new();
        let texts = Texts::new();
        let new = |n, bytes| texts.kept(n, bytes);
        let order = |kept: &[Kept]| texts.order(kept);
        for n in 1..=6 {
            insert(kept, new(n, 0));
        }
        assert_eq!(order(kept), [6, 5, 4, 3]);
        assert!(look_up(kept, &texts.id(1)).is_none());
        assert!(look_up(kept, &texts.id(4)).is_some());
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

    /// N1: an equal text in another object has no facts, and no object gets those of an earlier one.
    #[test]
    fn another_source_object_has_no_facts() {
        let texts = Texts::new();
        let kept = &mut [texts.kept(1, 0)];
        assert!(look_up(kept, &texts.id(1)).is_some());
        assert!(look_up(kept, &texts.id(2)).is_none());
        drop(texts);
        assert!(look_up(kept, &Texts::new().id(1)).is_none());
    }
}
