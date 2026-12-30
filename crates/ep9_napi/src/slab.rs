//! Tables whose places have ids that an addon holds in the form of a pointer.
//!
//! ```text
//!  id    63 ........ 52 51 ............ 32 31 ................ 0
//!        kind           generation         index
//! ```
//!
//! An addon can give any number back: an id of the right kind, index and generation finds its value; any
//! other finds nothing. The generation of a place changes at each removal, so an id that the addon used
//! after its end finds nothing until the place was given out 2^20 times.
//!
//! The low 52 bits ([`number_of`]) are exact in a JS number: what stands in the slot of an external or in
//! the private field of a wrapped object. Never an address (H25).

/// What an id names. 0 is no kind, so NULL and small numbers are no id.
#[repr(u16)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Ref = 1,
    Function = 2,
    Deferred = 3,
    Scope = 4,
    AsyncContext = 5,
    CallbackScope = 6,
    AsyncHook = 7,
    Work = 8,
    ThreadFn = 9,
}

/// The id of a place: never 0.
pub(crate) type SlabId = u64;

const GENERATIONS: u32 = 1 << 20;
pub(crate) const NUMBER_BITS: u32 = 52;

impl Kind {
    /// The high-bit kind prefix of a [`SlabId`].
    #[inline(always)]
    pub(crate) const fn prefix(self) -> SlabId {
        (self as u64) << NUMBER_BITS
    }
}

/// The part of `id` that fits a JS number exactly.
pub(crate) fn number_of(id: SlabId) -> f64 {
    (id & ((1 << NUMBER_BITS) - 1)) as f64
}

/// The id of `kind` whose [`number_of`] is `n`; for a number that is none, an id that finds nothing.
pub(crate) fn id_of(kind: Kind, n: f64) -> SlabId {
    (kind as u64) << NUMBER_BITS | (n as u64 & ((1 << NUMBER_BITS) - 1))
}

pub(crate) struct Slab<T> {
    kind: Kind,
    places: Vec<Entry<T>>,
    free: Vec<u32>,
}

struct Entry<T> {
    generation: u32,
    value: Option<T>,
}

impl<T> Slab<T> {
    pub(crate) const fn new(kind: Kind) -> Slab<T> {
        Slab {
            kind,
            places: Vec::new(),
            free: Vec::new(),
        }
    }

    fn id(&self, index: usize, generation: u32) -> SlabId {
        (self.kind as u64) << NUMBER_BITS | u64::from(generation) << 32 | index as u64
    }

    /// The index of `id` if it names a value of this table.
    #[inline]
    fn index(&self, id: SlabId) -> Option<usize> {
        let i = (id & 0xffff_ffff) as usize;
        let e = self.places.get(i)?;
        (id >> 32 == (self.kind as u64) << (NUMBER_BITS - 32) | u64::from(e.generation)
            && e.value.is_some())
        .then_some(i)
    }

    /// Puts `v` in a free place. `None`: 2^32 places are in use.
    pub(crate) fn insert(&mut self, v: T) -> Option<SlabId> {
        if let Some(i) = self.free.pop() {
            let e = self.places.get_mut(i as usize)?;
            e.value = Some(v);
            let g = e.generation;
            return Some(self.id(i as usize, g));
        }
        let i = u32::try_from(self.places.len()).ok()?;
        self.places.push(Entry {
            generation: 1,
            value: Some(v),
        });
        Some(self.id(i as usize, 1))
    }

    #[inline]
    pub(crate) fn get(&self, id: SlabId) -> Option<&T> {
        let i = self.index(id)?;
        self.places.get(i)?.value.as_ref()
    }

    pub(crate) fn get_mut(&mut self, id: SlabId) -> Option<&mut T> {
        let i = self.index(id)?;
        self.places.get_mut(i)?.value.as_mut()
    }

    pub(crate) fn remove(&mut self, id: SlabId) -> Option<T> {
        let i = self.index(id)?;
        let e = self.places.get_mut(i)?;
        let v = e.value.take();
        // 1 ..= GENERATIONS - 1, then 1 again.
        e.generation = e.generation % (GENERATIONS - 1) + 1;
        self.free.push(i as u32);
        v
    }

    /// The ids of all values, by index.
    pub(crate) fn ids(&self) -> impl Iterator<Item = SlabId> + '_ {
        self.places
            .iter()
            .enumerate()
            .filter(|(_, e)| e.value.is_some())
            .map(|(i, e)| self.id(i, e.generation))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.places.len() - self.free.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_finds_its_value_until_its_end() {
        let mut s = Slab::new(Kind::Ref);
        let a = s.insert("a").unwrap();
        let b = s.insert("b").unwrap();
        assert_ne!(a, b);
        assert_eq!((s.get(a), s.get(b), s.len()), (Some(&"a"), Some(&"b"), 2));
        assert_eq!(s.remove(a), Some("a"));
        assert_eq!((s.get(a).is_none(), s.get_mut(a).is_none()), (true, true));
        assert_eq!(s.remove(a), None);
        // The place serves again under another id.
        let c = s.insert("c").unwrap();
        assert_eq!(c & 0xffff_ffff, a & 0xffff_ffff);
        assert_ne!(c, a);
        assert_eq!((s.get(a), s.get(c)), (None, Some(&"c")));
        assert_eq!(s.ids().collect::<Vec<_>>(), [c, b]);
    }

    #[test]
    fn numbers_that_are_no_id_find_nothing() {
        let mut s = Slab::new(Kind::Ref);
        let a = s.insert(1).unwrap();
        for id in [0, 1, a + 1, a ^ 1 << 32, a ^ 1 << 52, a | 1 << 63, u64::MAX] {
            assert_eq!(s.get(id), None, "{id:#x}");
        }
        let other = Slab::<i32>::new(Kind::Deferred);
        assert_eq!(other.get(a), None);
        // The same id through a JS number.
        assert_eq!(id_of(Kind::Ref, number_of(a)), a);
        for n in [f64::NAN, -1.0, f64::INFINITY, 1e300] {
            assert_eq!(s.get(id_of(Kind::Ref, n)), None);
        }
    }

    #[test]
    fn a_generation_never_becomes_0_and_comes_around() {
        let mut s = Slab::new(Kind::Work);
        let first = s.insert(0).unwrap();
        s.remove(first);
        let rounds = if cfg!(miri) {
            100
        } else {
            GENERATIONS as usize - 2
        };
        for _ in 0..rounds {
            let id = s.insert(0).unwrap();
            assert_ne!(id, first);
            assert_ne!(id >> 32 & u64::from(GENERATIONS - 1), 0);
            assert_eq!(id_of(Kind::Work, number_of(id)), id);
            s.remove(id);
        }
        if !cfg!(miri) {
            assert_eq!(s.insert(0), Some(first));
        }
    }
}
