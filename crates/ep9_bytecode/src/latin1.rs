//! The Latin-1 bytes of a unit string ([`crate::UnitString`]).
//!
//! Most strings of a unit are names of a few bytes, and a unit of real code has hundreds of them.
//! [`Latin1`] has up to [`Latin1::SHORT`] bytes in itself: such a name takes no allocation, and a
//! read of it no second cache line. It is a `[u8]` for its users, and which form it has is
//! nowhere visible: equality, order and hash are those of the bytes.
//!
//! ```text
//! Short { len, bytes }   24 bytes, the size that a UnitString has with a box
//! Long(KBox<[u8]>)       a longer text
//! ```

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;

use ep9_mem::{KBox, kvec_from};

/// Latin-1 bytes. See the module text.
#[derive(Clone)]
pub struct Latin1(Form);

#[derive(Clone)]
enum Form {
    Short { len: u8, bytes: [u8; Latin1::SHORT] },
    Long(KBox<[u8]>),
}

impl Latin1 {
    /// The most bytes with no allocation.
    pub const SHORT: usize = 22;

    fn short(b: &[u8]) -> Option<Self> {
        let mut bytes = [0; Self::SHORT];
        bytes.get_mut(..b.len())?.copy_from_slice(b);
        let len = b.len() as u8;
        Some(Self(Form::Short { len, bytes }))
    }
}

impl Deref for Latin1 {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Form::Short { len, bytes } => &bytes[..usize::from(*len)],
            Form::Long(b) => b,
        }
    }
}

impl From<&[u8]> for Latin1 {
    #[inline]
    fn from(b: &[u8]) -> Self {
        Self::short(b).unwrap_or_else(|| Self(Form::Long(kvec_from(b).into())))
    }
}

impl From<Vec<u8>> for Latin1 {
    fn from(b: Vec<u8>) -> Self {
        Self::from(b.as_slice())
    }
}

impl FromIterator<u8> for Latin1 {
    fn from_iter<I: IntoIterator<Item = u8>>(bytes: I) -> Self {
        bytes.into_iter().collect::<Vec<u8>>().into()
    }
}

impl Default for Latin1 {
    fn default() -> Self {
        Self::from(&[][..])
    }
}

impl PartialEq for Latin1 {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Latin1 {}

impl PartialOrd for Latin1 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Latin1 {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl Hash for Latin1 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl fmt::Debug for Latin1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UnitString;
    use std::hash::{BuildHasher, RandomState};

    /// Both forms, on both sides of the limit, are the bytes that a box has.
    #[test]
    fn a_latin1_text_is_its_bytes() {
        let state = RandomState::new();
        let texts: Vec<Vec<u8>> = (0..2 * Latin1::SHORT)
            .flat_map(|n| {
                let up = (0..n).map(|i| i as u8 * 5).collect::<Vec<u8>>();
                let mut last = up.clone();
                last.iter_mut().last().into_iter().for_each(|b| *b ^= 0x80);
                [up, last, vec![0; n], vec![0xFF; n]]
            })
            .collect();
        for a in &texts {
            let boxed: Box<[u8]> = a.as_slice().into();
            let x = Latin1::from(a.as_slice());
            assert_eq!(*x, *boxed);
            assert_eq!(matches!(x.0, Form::Short { .. }), a.len() <= Latin1::SHORT);
            assert_eq!(x, Latin1::from(a.clone()));
            assert_eq!(x, a.iter().copied().collect());
            assert_eq!(x, x.clone());
            assert_eq!(state.hash_one(&x), state.hash_one(&boxed));
            assert_eq!(format!("{x:?}"), format!("{boxed:?}"));
            for b in &texts {
                let y = Latin1::from(b.as_slice());
                assert_eq!(x == y, a == b, "{a:?} {b:?}");
                assert_eq!(x.cmp(&y), a.cmp(b), "{a:?} {b:?}");
                assert_eq!(x.partial_cmp(&y), a.partial_cmp(b));
            }
        }
        assert!(Latin1::default().is_empty());
    }

    /// The string table of a unit does not grow.
    #[test]
    fn a_unit_string_has_three_words() {
        assert_eq!(size_of::<UnitString>(), 24);
        assert_eq!(size_of::<Option<UnitString>>(), 24);
    }
}
