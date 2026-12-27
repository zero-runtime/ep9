//! The source hash of a unit header (H02 F12): the SHA-256 of the decoded source text. A unit that
//! the front end makes takes it at the first use. Most units are never written out, compared or
//! printed, and then nobody pays for a hash of their text.
//!
//! ```text
//! UnitBuilder::new(text) --> SourceHash { text, digest: not taken } --clone--> its fragments, copies
//!                                              |
//!                         get(): to_bytes, ==, Debug, ep9_unit --> digest, taken once
//! from_bytes(bytes)      --> SourceHash { digest } (checked against the text there)
//! ```

use std::sync::{Arc, OnceLock, Weak};

use crate::SourceText;
use crate::sha256::{Digest, sha256};

/// The SHA-256 of a source text: a digest, or a text that is hashed at the first use.
#[derive(Clone)]
pub struct SourceHash(Form);

#[derive(Clone)]
enum Form {
    Taken(Digest),
    Of(Arc<Text>),
}

struct Text {
    text: SourceText,
    digest: OnceLock<Digest>,
}

/// Which source text object a [`SourceHash::of`] is of: equal for the clones of one hash and for no
/// others, also after all of them are gone. It keeps no text alive.
#[derive(Clone, Debug)]
pub struct SourceId(Weak<Text>);

impl PartialEq for SourceId {
    fn eq(&self, other: &Self) -> bool {
        // The weak pointer keeps the place of the object, so no later one gets its address.
        Weak::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SourceId {}

impl SourceHash {
    /// The hash of `text`, taken at the first use.
    pub fn of(text: &SourceText) -> Self {
        Self(Form::Of(Arc::new(Text {
            text: text.clone(),
            digest: OnceLock::new(),
        })))
    }

    /// The digest.
    pub fn get(&self) -> &Digest {
        match &self.0 {
            Form::Taken(digest) => digest,
            Form::Of(t) => t.digest.get_or_init(|| sha256(t.text.as_bytes())),
        }
    }

    /// Whether this is the hash of `text`. No hash is taken for the text object that it was made of.
    pub fn is_of(&self, text: &SourceText) -> bool {
        self.is_made_of(text) || *self.get() == sha256(text.as_bytes())
    }

    /// Whether it was made of the text object `text`, so [`SourceHash::is_of`] takes no hash.
    pub(crate) fn is_made_of(&self, text: &SourceText) -> bool {
        matches!(&self.0, Form::Of(t) if t.text.is_same(text))
    }

    /// The id of the text object `text`, if this hash was made of it.
    pub fn id(&self, text: &SourceText) -> Option<SourceId> {
        match &self.0 {
            Form::Of(t) if t.text.is_same(text) => Some(SourceId(Arc::downgrade(t))),
            _ => None,
        }
    }
}

impl From<Digest> for SourceHash {
    fn from(digest: Digest) -> Self {
        Self(Form::Taken(digest))
    }
}

impl PartialEq for SourceHash {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Form::Of(a), Form::Of(b)) if Arc::ptr_eq(a, b) => true,
            _ => self.get() == other.get(),
        }
    }
}

impl Eq for SourceHash {}

impl PartialEq<Digest> for SourceHash {
    fn eq(&self, other: &Digest) -> bool {
        self.get() == other
    }
}

impl PartialEq<SourceHash> for Digest {
    fn eq(&self, other: &SourceHash) -> bool {
        self == other.get()
    }
}

impl core::hash::Hash for SourceHash {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.get().hash(state);
    }
}

impl core::fmt::Debug for SourceHash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.get().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(h: &SourceHash) -> bool {
        match &h.0 {
            Form::Taken(_) => true,
            Form::Of(t) => t.digest.get().is_some(),
        }
    }

    #[test]
    fn the_hash_is_taken_once_at_the_first_use() {
        let text: SourceText = "let x = 1;".into();
        let h = SourceHash::of(&text);
        let copy = h.clone();
        assert!(h == copy && h.is_of(&text), "one text object");
        assert!(!taken(&h));
        assert_eq!(*h.get(), sha256(text.as_bytes()));
        assert!(taken(&copy), "the copies share it");
    }

    #[test]
    fn it_equals_the_digest_and_the_hash_of_an_equal_text() {
        let (a, b): (SourceText, SourceText) = ("same".into(), "same".into());
        let digest = sha256(b"same");
        let h = SourceHash::of(&a);
        assert_eq!(h, SourceHash::of(&b));
        assert_eq!(h, SourceHash::from(digest));
        assert_eq!(h, digest);
        assert_eq!(digest, h);
        assert!(h.is_of(&b) && SourceHash::from(digest).is_of(&a));
        assert_eq!(format!("{h:?}"), format!("{digest:?}"));
        let other: SourceText = "other".into();
        assert_ne!(h, SourceHash::of(&other));
        assert_ne!(h, sha256(b"other"));
        assert!(!h.is_of(&other) && !SourceHash::from(digest).is_of(&other));
    }

    #[test]
    fn an_id_is_of_one_text_object() {
        let text: SourceText = "x".into();
        let h = SourceHash::of(&text);
        let id = h.id(&text).expect("of this text");
        assert_eq!(Some(id.clone()), h.clone().id(&text));
        assert_ne!(Some(id.clone()), SourceHash::of(&text).id(&text));
        assert_eq!(SourceHash::from(*h.get()).id(&text), None);
        assert_eq!(h.id(&"x".into()), None, "a copy of the text");
        drop((h, text));
        // No object that comes later is the same one.
        for _ in 0..64 {
            let text: SourceText = "x".into();
            assert_ne!(Some(id.clone()), SourceHash::of(&text).id(&text));
        }
    }
}
