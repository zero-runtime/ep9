//! A map from the ids of the loop to its state for each. The ids of JS timers and immediates name a
//! place ([`SLOT`]): their host functions (`node/timers.rs`) give a place out again once it is free, so
//! the places stay few and the state is in a list. Every other id ([`Loop::next_id`]) is in a map.
//!
//! [`Loop::next_id`]: super::Loop::next_id

use std::collections::HashMap;

/// The bit of an id that names a place: the other bits are its number. `Loop::next_id` never gives
/// such an id (its last one is `i32::MAX`).
pub(crate) const SLOT: u32 = 1 << 31;

pub(super) struct Slots<T> {
    places: Vec<Option<T>>,
    /// The places that hold a state.
    held: usize,
    others: HashMap<u32, T>,
}

impl<T> Default for Slots<T> {
    fn default() -> Slots<T> {
        Slots {
            places: Vec::new(),
            held: 0,
            others: HashMap::new(),
        }
    }
}

/// The place of `id`, or `None` for an id of the map.
fn place(id: u32) -> Option<usize> {
    (id & SLOT != 0).then_some((id & !SLOT) as usize)
}

impl<T> Slots<T> {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.held + self.others.len()
    }

    pub(super) fn contains(&self, id: u32) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn get(&self, id: u32) -> Option<&T> {
        match place(id) {
            Some(at) => self.places.get(at)?.as_ref(),
            None => self.others.get(&id),
        }
    }

    pub(super) fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        match place(id) {
            Some(at) => self.places.get_mut(at)?.as_mut(),
            None => self.others.get_mut(&id),
        }
    }

    /// Sets the state of `id` (the old one goes).
    pub(super) fn insert(&mut self, id: u32, state: T) {
        let Some(at) = place(id) else {
            self.others.insert(id, state);
            return;
        };
        if at >= self.places.len() {
            self.places.resize_with(at + 1, || None);
        }
        if self.places[at].replace(state).is_none() {
            self.held += 1;
        }
    }

    pub(super) fn remove(&mut self, id: u32) -> Option<T> {
        let Some(at) = place(id) else {
            return self.others.remove(&id);
        };
        let state = self.places.get_mut(at)?.take()?;
        self.held -= 1;
        Some(state)
    }

    /// Gives the memory of the list back, if it is empty. Only when no place is given out any more: a
    /// list that goes while a high place is in use is filled again at each insert.
    pub(super) fn drop_list(&mut self) {
        if self.held == 0 {
            self.places = Vec::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SLOT, Slots};

    #[test]
    fn a_place_and_a_map_id_with_the_same_number_are_two() {
        let mut s = Slots::default();
        s.insert(3, 'm');
        s.insert(SLOT | 3, 'p');
        assert_eq!((s.get(3), s.get(SLOT | 3)), (Some(&'m'), Some(&'p')));
        assert_eq!((s.len(), s.get(SLOT | 9), s.get(SLOT)), (2, None, None));
        s.insert(SLOT | 3, 'q');
        assert_eq!(s.len(), 2, "the old state goes");
        *s.get_mut(SLOT | 3).unwrap() = 'r';
        assert_eq!((s.remove(SLOT | 3), s.remove(SLOT | 3)), (Some('r'), None));
        assert!(!s.contains(SLOT | 3) && s.contains(3));
        assert_eq!((s.remove(3), s.remove(3), s.len()), (Some('m'), None, 0));
    }

    /// The list stays while a place can be in use, and goes when the caller says that none is.
    #[test]
    fn a_long_list_goes_when_no_place_is_in_use() {
        let mut s = Slots::default();
        let many = 4096;
        for i in 0..many {
            s.insert(SLOT | i, i);
        }
        s.drop_list();
        for i in 0..many {
            assert_eq!(s.remove(SLOT | i), Some(i));
        }
        let at = s.places.as_ptr();
        for _ in 0..3 {
            s.insert(SLOT | (many - 1), 1);
            assert_eq!(s.remove(SLOT | (many - 1)), Some(1));
        }
        assert!(s.places.capacity() >= many as usize && s.places.as_ptr() == at);
        s.drop_list();
        assert_eq!((s.places.capacity(), s.len()), (0, 0));
        s.insert(SLOT | 5, 5);
        assert_eq!(s.get(SLOT | 5), Some(&5));
    }
}
