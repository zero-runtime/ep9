//! The source text of a unit ([`CompiledUnit::source`](crate::CompiledUnit::source)): bytes of its
//! own, or the bytes of another owner, for example those of a JS string that the VM keeps alive.
//!
//! ```text
//! SourceText::from(text) --> own bytes (one object for all clones)
//! SourceText::lent(owner) -> the bytes of `owner`; it says itself how long they are there
//! into_own() --------------> own bytes: for a reader that may run after the owner is gone
//! ```

use std::borrow::Cow;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::panic::{RefUnwindSafe, UnwindSafe};
use std::sync::Arc;

/// Who has the bytes of a text that a unit only borrows.
pub trait TextOwner: Send + Sync + UnwindSafe + RefUnwindSafe {
    /// The text: the same bytes in each call. An owner whose bytes are gone panics.
    fn text(&self) -> &str;
}

/// A source text. A clone is the same text object, not a copy.
#[derive(Clone)]
pub struct SourceText(Form);

#[derive(Clone)]
enum Form {
    Own(Arc<str>),
    Lent(Arc<dyn TextOwner>),
}

impl SourceText {
    /// The text of `owner`.
    pub fn lent(owner: Arc<dyn TextOwner>) -> Self {
        Self(Form::Lent(owner))
    }

    /// Whether another object owns the bytes. A unit with such a text belongs to that object: nobody may
    /// give it to a holder that lives longer, a table of the process for example.
    pub fn is_lent(&self) -> bool {
        matches!(self.0, Form::Lent(_))
    }

    /// The text with bytes of its own: itself, or a copy of a text that another object owns.
    #[must_use]
    pub fn into_own(self) -> Self {
        match &self.0 {
            Form::Own(_) => self,
            Form::Lent(owner) => owner.text().into(),
        }
    }

    /// How many clones hold the text object, this one too.
    pub fn holders(&self) -> usize {
        match &self.0 {
            Form::Own(text) => Arc::strong_count(text),
            Form::Lent(owner) => Arc::strong_count(owner),
        }
    }

    /// Whether both are one text object. An equal text in another object is not the same.
    pub fn is_same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Form::Own(a), Form::Own(b)) => Arc::ptr_eq(a, b),
            (Form::Lent(a), Form::Lent(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Deref for SourceText {
    type Target = str;

    fn deref(&self) -> &str {
        match &self.0 {
            Form::Own(text) => text,
            Form::Lent(owner) => owner.text(),
        }
    }
}

impl From<Arc<str>> for SourceText {
    fn from(text: Arc<str>) -> Self {
        Self(Form::Own(text))
    }
}

impl From<&str> for SourceText {
    fn from(text: &str) -> Self {
        Self(Form::Own(text.into()))
    }
}

impl From<String> for SourceText {
    fn from(text: String) -> Self {
        Self(Form::Own(text.into()))
    }
}

impl From<Cow<'_, str>> for SourceText {
    fn from(text: Cow<'_, str>) -> Self {
        Self(Form::Own(text.into()))
    }
}

impl PartialEq for SourceText {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || **self == **other
    }
}

impl Eq for SourceText {}

impl Hash for SourceText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl fmt::Debug for SourceText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct Owner(AtomicBool);

    impl TextOwner for Owner {
        fn text(&self) -> &str {
            assert!(self.0.load(Ordering::Relaxed), "gone");
            "abc"
        }
    }

    #[test]
    fn a_lent_text_is_the_text_of_its_owner() {
        let owner = Arc::new(Owner(AtomicBool::new(true)));
        let lent = SourceText::lent(owner.clone());
        let own: SourceText = "abc".into();
        assert_eq!(lent, own);
        assert_eq!(format!("{lent:?}"), format!("{:?}", "abc"));
        let is = |a: &SourceText, b: &SourceText| a.is_same(b);
        assert!(is(&lent, &lent.clone()) && is(&own, &own.clone()));
        assert!(!is(&lent, &own) && !is(&own, &lent) && !is(&own, &"abc".into()));
        assert!(is(&own, &own.clone().into_own()));
        let copy = lent.clone().into_own();
        assert!(!is(&copy, &lent));
        assert!(lent.is_lent() && !own.is_lent() && !copy.is_lent());
        owner.0.store(false, Ordering::Relaxed);
        assert_eq!(&*copy, "abc");
        let gone = || lent.len();
        assert!(std::panic::catch_unwind(gone).is_err());
    }
}
