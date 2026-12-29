//! The names of a scope analysis, and the index that finds them while it is made.

use ep9_bytecode::intern::{HashKeys, IdMap};

use super::NameId;
use crate::buffers::{PVec, pvec, pvec_reserve, release_pool};

/// The texts of the names, one after the other in one string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Names {
    text: String,
    /// Per name: the end of its text.
    ends: PVec<u32>,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            text: String::new(),
            ends: pvec(),
        }
    }
}

impl Names {
    /// A new name. The text is `prefix`, then `text`.
    pub(crate) fn add(&mut self, prefix: &str, text: &str) -> NameId {
        let id = NameId::of(self.ends.len());
        self.text.push_str(prefix);
        self.text.push_str(text);
        let end = u32::try_from(self.text.len()).expect("less than 4 GiB of names");
        self.ends.push(end);
        id
    }

    pub(crate) fn get(&self, id: NameId) -> &str {
        let i = id.index();
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.text[start as usize..self.ends[i] as usize]
    }

    pub(crate) fn len(&self) -> usize {
        self.ends.len()
    }

    pub(super) fn reserve(&mut self, count: usize) {
        let capped = count.min(65_536);
        pvec_reserve(&mut self.ends, capped);
        let text_bytes = capped.saturating_mul(12);
        if self.text.is_empty() && self.text.capacity() < text_bytes {
            let mut s = String::new();
            if s.try_reserve(text_bytes).is_ok() {
                self.text = s;
            }
        } else {
            let _ = self.text.try_reserve(text_bytes);
        }
    }

    /// Drops every name and keeps the buffers.
    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.ends.clear();
    }

    pub(crate) fn release_pool(&mut self) {
        self.text.clear();
        release_pool(&mut self.ends);
    }

    pub(crate) fn buffer_bytes(&self) -> usize {
        self.text.capacity() + self.ends.capacity() * size_of::<u32>()
    }
}

/// Finds the id of a text among some of the names of a [`Names`]. It has no text of its own, so its
/// buffer serves one analysis after the other. Never walked (H2).
#[derive(Debug, Default)]
pub(crate) struct NameIndex {
    /// The texts come from the source, so the hash is keyed.
    keys: HashKeys,
    /// The hash of a text --> its id. If another text has that hash, the text is at the next number
    /// that is free.
    ids: IdMap,
}

impl NameIndex {
    /// Room for `n` names, if there is none yet.
    #[cfg(test)]
    pub(super) fn reserve(&mut self, n: usize) {
        self.ids.reserve(n);
    }

    /// Best-effort room for `n` names, if there is none yet.
    pub(super) fn try_reserve(&mut self, n: usize) {
        self.ids.try_reserve(n);
    }

    /// The id of `text`, if [`NameIndex::find_or_add`] had it.
    pub(crate) fn find(&self, names: &Names, text: &[u8]) -> Option<NameId> {
        self.look(names, text, self.keys.bytes(text)).ok()
    }

    /// The id of `text`, which is a new name if it was not there.
    pub(crate) fn find_or_add(&mut self, names: &mut Names, text: &str) -> NameId {
        let hash = self.keys.bytes(text.as_bytes());
        self.look(names, text.as_bytes(), hash)
            .unwrap_or_else(|free| self.add(names, text, free))
    }

    /// The id of `text`, or the free number for it. `hash`: always the same one for a text.
    #[inline]
    fn look(&self, names: &Names, text: &[u8], mut hash: u64) -> Result<NameId, u64> {
        while let Some(id) = self.ids.get(hash) {
            if names.get(NameId(id)).as_bytes() == text {
                return Ok(NameId(id));
            }
            hash = hash.wrapping_add(1);
        }
        Err(hash)
    }

    fn add(&mut self, names: &mut Names, text: &str, free: u64) -> NameId {
        let id = names.add("", text);
        self.ids.insert(free, id.0);
        id
    }

    /// Drops every name and keeps the buffer. The time does not depend on its size.
    pub(crate) fn clear(&mut self) {
        self.ids.clear();
    }

    pub(crate) fn release_pool(&mut self) {
        self.ids.release_pool();
    }

    pub(crate) fn buffer_bytes(&self) -> usize {
        self.ids.buffer_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_added_once() {
        let (mut names, mut index) = (Names::default(), NameIndex::default());
        for round in 0..3 {
            index.reserve([0, 700, 5][round]);
            let room = index.buffer_bytes();
            let texts: Vec<String> = (round..round + 500).map(|i| format!("n{i}")).collect();
            for (i, t) in texts.iter().enumerate() {
                assert_eq!(index.find(&names, t.as_bytes()), None);
                assert_eq!(index.find_or_add(&mut names, t), NameId::of(i));
            }
            for (i, t) in texts.iter().enumerate() {
                assert_eq!(index.find_or_add(&mut names, t), NameId::of(i));
                assert_eq!(names.get(NameId::of(i)), t);
            }
            assert_eq!(index.find(&names, b"x"), None);
            // The room of round 1 is enough for all names, and it stays.
            assert_eq!(index.buffer_bytes() == room, round > 0);
            names.clear();
            index.clear();
        }
    }

    /// Two texts with one hash get two ids, and each one is found again.
    #[test]
    fn texts_with_one_hash_are_two_names() {
        let (mut names, mut index) = (Names::default(), NameIndex::default());
        for hash in [7, u64::MAX] {
            let mut ids = Vec::new();
            for text in ["a", "b", "c"] {
                let free = index.look(&names, text.as_bytes(), hash).unwrap_err();
                ids.push(index.add(&mut names, text, free));
            }
            for (text, id) in ["a", "b", "c"].into_iter().zip(ids) {
                assert_eq!(index.look(&names, text.as_bytes(), hash), Ok(id));
            }
            assert!(index.look(&names, b"d", hash).is_err());
        }
    }
}
