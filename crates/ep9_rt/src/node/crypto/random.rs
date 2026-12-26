//! Random bytes for `node:crypto`, from the random source of the system (`ep9_os::random`).
//!
//! ```text
//!  randomBytes, randomFill, getRandomValues ─► straight from the system, 64 KiB at a time
//!  randomUUID (16 bytes), randomInt (6)     ─► a store of 4 KiB per thread, filled by the system;
//!                                              a byte is given once, then its place is 0
//! ```
//!
//! No seed and no generator of our own: a value never depends on one before. (The seed of
//! `Math.random` is another thing: it is fast and can be guessed, so nothing here uses it.)

use std::cell::RefCell;
use std::io::Result;

const STORE: usize = 4096;

struct Store {
    bytes: [u8; STORE],
    /// The first byte that nobody got yet.
    at: usize,
}

thread_local! {
    static THREAD: RefCell<Store> = const {
        RefCell::new(Store {
            bytes: [0; STORE],
            at: STORE,
        })
    };
}

/// `N` random bytes (`N` is much less than the store).
pub(super) fn take<const N: usize>() -> Result<[u8; N]> {
    THREAD.with(|s| {
        let s = &mut *s.borrow_mut();
        if s.at + N > STORE {
            // (after an error the store is empty: no old byte comes twice)
            s.at = STORE;
            ep9_os::random::fill(&mut s.bytes)?;
            s.at = 0;
        }
        let mut out = [0u8; N];
        if let Some(from) = s.bytes.get_mut(s.at..s.at + N) {
            out.copy_from_slice(from);
            from.fill(0);
        }
        s.at += N;
        Ok(out)
    })
}

/// The text of a UUID (RFC 9562) of the version 4, or 7 with the time `ms`.
pub(super) fn uuid(ms: Option<u64>) -> Result<[u8; 36]> {
    let mut b = take::<16>()?;
    let version = match ms {
        None => 0x40,
        Some(ms) => {
            // (the low 48 bits, big-endian)
            for (to, from) in b.iter_mut().zip(ms.to_be_bytes().into_iter().skip(2)) {
                *to = from;
            }
            0x70
        }
    };
    let mut out = [b'-'; 36];
    let mut places = out.iter_mut();
    for (i, mut byte) in b.into_iter().enumerate() {
        match i {
            6 => byte = byte & 0x0f | version,
            8 => byte = byte & 0x3f | 0x80,
            _ => {}
        }
        if matches!(i, 4 | 6 | 8 | 10) {
            places.next();
        }
        for (digit, to) in [byte >> 4, byte & 15].into_iter().zip(&mut places) {
            *to = match digit {
                0..10 => b'0' + digit,
                _ => b'a' + digit - 10,
            };
        }
    }
    Ok(out)
}

/// Is not 0 if a byte of `a` is another one in `b`, which has the same length. The time does not say
/// which one: each word is read, and the compiler does not see what the words before it gave.
pub(super) fn difference(a: &[u8], b: &[u8]) -> u64 {
    let ((a, a_end), (b, b_end)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut all = 0;
    for (x, y) in a.iter().zip(b) {
        all = std::hint::black_box(all | (u64::from_ne_bytes(*x) ^ u64::from_ne_bytes(*y)));
    }
    for (x, y) in a_end.iter().zip(b_end) {
        all = std::hint::black_box(all | u64::from(x ^ y));
    }
    all
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    /// The store gives no value twice, also over its end and on 2 threads.
    #[test]
    fn no_value_comes_twice() {
        let draw = || (0..2000).map(|_| take::<16>().unwrap()).collect::<Vec<_>>();
        let mut all = draw();
        all.extend(std::thread::spawn(draw).join().unwrap());
        all.sort_unstable();
        assert!(all.windows(2).all(|w| w[0] != w[1]));
    }

    /// One other bit at any place of any length is seen.
    #[test]
    fn each_difference_counts() {
        for len in 0..40 {
            let a = vec![0x5a; len];
            assert_eq!(difference(&a, &a), 0);
            for at in 0..8 * len {
                let mut b = a.clone();
                b[at / 8] ^= 1 << (at % 8);
                assert_ne!(difference(&a, &b), 0, "{len} {at}");
            }
        }
    }

    #[test]
    fn the_form_of_a_uuid() {
        for _ in 0..300 {
            let v4 = uuid(None).unwrap();
            let v7 = uuid(Some(0x0123_4567_89ab)).unwrap();
            assert!(v7.starts_with(b"01234567-89ab-7"));
            assert_eq!(v4[14], b'4');
            for id in [v4, v7] {
                assert!(matches!(id[19], b'8' | b'9' | b'a' | b'b'));
                for (i, c) in id.into_iter().enumerate() {
                    let dash = matches!(i, 8 | 13 | 18 | 23);
                    assert_eq!(c == b'-', dash);
                    assert!(dash || matches!(c, b'0'..=b'9' | b'a'..=b'f'));
                }
            }
        }
    }
}
