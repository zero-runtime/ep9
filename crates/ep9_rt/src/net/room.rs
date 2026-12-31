//! Buffers that the system copies from and to.
//!
//! ```text
//!  a page of memory      0 ............ 2048 ............ 4096
//!  the system's bytes    ^ here mostly
//!  what malloc gives      ^ + 16, for each large block (glibc)
//!  a large [`Room`]                     ^ here
//! ```
//!
//! AMD Zen 3 and Zen 4 copy at half the speed when the two sides of a copy start at almost the same place in their
//! pages. Writes of 1 MiB on loopback, 13 places of the source on 7 machines: 9 to 12 Gbit/s from the first 31 bytes
//! of a page, 15 to 24 from all other places. A read has the same fault 8 to 24 bytes behind the start of a page.
//! Zen 5, Intel and arm64 do not have it. So the bytes of a large buffer start in the middle of a page.

/// The size of a page, for this purpose on each system.
const PAGE: usize = 4096;
/// A buffer from this size on has its bytes in the middle of a page.
pub(super) const LARGE: usize = 1 << 14;
/// The largest buffer that the sockets keep for the next bytes.
pub(super) const SPARE_MAX: usize = (2 << 20) + PAGE;

/// A buffer: `from` bytes without a meaning, then its own ones.
#[derive(Default)]
pub(crate) struct Room {
    bytes: Vec<u8>,
    from: usize,
}

/// The bytes before the middle of a page in the buffer `bytes`: 0 for a small one.
fn place(bytes: &Vec<u8>) -> usize {
    match bytes.capacity() < LARGE {
        true => 0,
        false => (PAGE / 2).wrapping_sub(bytes.as_ptr().addr()) % PAGE,
    }
}

/// The size of a buffer with room for `need` bytes.
fn size(need: usize) -> usize {
    match need < LARGE {
        true => need,
        false => need + PAGE,
    }
}

impl Room {
    /// An empty one for `need` bytes. It takes the buffer `kept` if that is large enough.
    pub(super) fn new(kept: Vec<u8>, need: usize) -> Room {
        let mut bytes = kept;
        let mut from = place(&bytes);
        if bytes.capacity() < from + need {
            bytes = Vec::with_capacity(size(need));
            from = place(&bytes);
        }
        // (a kept buffer has these bytes: [`keep`])
        bytes.resize(from, 0);
        Room { bytes, from }
    }

    /// One with `len` zeros.
    pub(super) fn zeroed(len: usize) -> Room {
        let mut bytes = vec![0; size(len)];
        let from = place(&bytes);
        bytes.truncate(from + len);
        Room { bytes, from }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len().saturating_sub(self.from)
    }

    pub(super) fn get(&self) -> &[u8] {
        self.bytes.get(self.from..).unwrap_or_default()
    }

    pub(super) fn get_mut(&mut self) -> &mut [u8] {
        self.bytes.get_mut(self.from..).unwrap_or_default()
    }

    /// For more bytes at the end.
    pub(crate) fn end(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }

    /// The buffer, and where its bytes start.
    pub(super) fn into_parts(self) -> (Vec<u8>, usize) {
        (self.bytes, self.from)
    }
}

impl From<Vec<u8>> for Room {
    fn from(bytes: Vec<u8>) -> Room {
        Room { bytes, from: 0 }
    }
}

/// The bytes in `bytes` are out: the buffer is for the next ones, if it is larger than the one in `spare`.
pub(super) fn keep(spare: &mut Vec<u8>, mut bytes: Vec<u8>) {
    if bytes.capacity() > spare.capacity() && bytes.capacity() <= SPARE_MAX {
        bytes.truncate(place(&bytes));
        *spare = bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kept_buffer_has_a_limit() {
        let mut spare = Vec::new();
        keep(&mut spare, Vec::with_capacity(100));
        assert!(spare.capacity() >= 100 && spare.is_empty());
        let mut small = Vec::with_capacity(10);
        small.push(1);
        keep(&mut spare, small);
        assert!(spare.capacity() >= 100, "the larger one stays");
        let had = spare.capacity();
        keep(&mut spare, Vec::with_capacity(SPARE_MAX + 1));
        assert_eq!(spare.capacity(), had, "one above the limit goes");
        keep(&mut spare, vec![7; 200]);
        assert!(spare.capacity() >= 200 && spare.is_empty());
    }

    #[test]
    fn a_large_buffer_starts_in_the_middle_of_a_page() {
        let middle = |r: &Room| r.get().as_ptr().addr() % PAGE == PAGE / 2;
        for need in [LARGE - 1, LARGE, LARGE + 1, 1 << 16, 1 << 20, 2 << 20] {
            let mut room = Room::new(Vec::new(), need);
            assert!(room.is_empty());
            room.end().extend_from_slice(&vec![5; need]);
            assert_eq!((room.len(), room.get()), (need, &vec![5; need][..]));
            // (a small one starts where the allocator says, by chance also there)
            assert!(middle(&room) || need < LARGE, "{need}");
            assert!(need >= LARGE || room.from == 0, "{need}");
            let at = room.get().as_ptr();
            // The next bytes go to the same place, few or many.
            let mut spare = Vec::new();
            keep(&mut spare, room.into_parts().0);
            for next in [1, need] {
                let mut again = Room::new(std::mem::take(&mut spare), next);
                assert!(again.is_empty());
                again.end().extend_from_slice(b"next");
                assert_eq!((again.get(), again.get().as_ptr()), (&b"next"[..], at));
                keep(&mut spare, again.into_parts().0);
            }
        }
    }

    #[test]
    fn a_buffer_of_zeros_and_one_of_somebody_else() {
        for len in [1, LARGE, 1 << 16] {
            let mut room = Room::zeroed(len);
            assert_eq!(room.get(), &vec![0; len][..]);
            assert_eq!(room.get_mut().len(), len);
            assert!(len < LARGE || room.get().as_ptr().addr() % PAGE == PAGE / 2);
        }
        let room = Room::from(b"text".to_vec());
        assert_eq!((room.len(), room.get()), (4, &b"text"[..]));
        // A kept buffer that is too small goes.
        let room = Room::new(vec![1; 100], LARGE);
        assert!(room.is_empty() && room.bytes.capacity() >= LARGE);
    }
}
