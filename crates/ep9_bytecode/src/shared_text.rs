//! The text of an eval as one object from the VM to its unit.
//!
//! The compiler hooks take a `&str`. The unit of a text keeps it as a [`SourceText`], so without this
//! module the compiler makes a copy of a text that the VM has just made for it.
//!
//! ```text
//! VM: with_shared_text(&text, || hook(&text))     this thread offers `text` during the hook
//!       compiler: shared_text(source)             Some: the offered object, `source` is all of it
//!                                                 None: another text, or no offer; make a copy
//! ```

use std::cell::Cell;

use crate::SourceText;

thread_local! {
    static OFFERED: Cell<Option<SourceText>> = const { Cell::new(None) };
}

/// Runs `job`, in which [`shared_text`] knows `text`.
pub fn with_shared_text<R>(text: &SourceText, job: impl FnOnce() -> R) -> R {
    /// Also after a panic.
    struct Restore(Option<SourceText>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OFFERED.set(self.0.take());
        }
    }
    let _before = Restore(OFFERED.replace(Some(text.clone())));
    job()
}

/// The object whose text `text` is, if a caller on this thread offers it.
pub fn shared_text(text: &str) -> Option<SourceText> {
    let offered = OFFERED.take();
    let found = offered.clone().filter(|o| std::ptr::eq(&**o, text));
    OFFERED.set(offered);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_offered_object_is_shared() {
        let (a, b): (SourceText, SourceText) = ("abc".into(), "abc".into());
        let is = |x: &str, y: &SourceText| shared_text(x).is_some_and(|x| x.is_same(y));
        assert!(shared_text(&a).is_none());
        with_shared_text(&a, || {
            assert!(is(&a, &a) && shared_text(&b).is_none() && shared_text(&a[..2]).is_none());
            with_shared_text(&b, || assert!(is(&b, &b) && shared_text(&a).is_none()));
            let stop = || with_shared_text(&b, || std::panic::resume_unwind(Box::new("a test")));
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(stop)).is_err());
            assert!(is(&a, &a));
        });
        assert!(shared_text(&a).is_none());
    }
}
