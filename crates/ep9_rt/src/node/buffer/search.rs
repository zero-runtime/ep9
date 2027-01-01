//! The search of `Buffer.prototype.indexOf`, `lastIndexOf` and `includes`: plain safe Rust.
//!
//! ```text
//!  Contiguous non-shared ArrayBuffer (zero-copy via Cx::fill_buffer_bytes):
//!    find_bytes_fwd / find_bytes_rev
//!      len == 1        ─► 64-byte SIMD-friendly byte scan
//!      all same byte   ─► linear run scan over find_byte
//!      len >= 2        ─► Tier 1: first-byte scan (<= 4 misses)
//!                      ─► Tier 2: first + distinct-byte pair scan (budget <= 2*n + 256)
//!                      ─► Tier 3: KMP Finder (strict O(n + m) worst case)
//!
//!  Streaming (SharedArrayBuffer / chunked parts):
//!    Finder::new(needle) ─► feed(part) for each part of the haystack, in order
//! ```
//!
//! No needle makes the time longer than O(haystack + needle). Short needles (`<= 64` items) keep
//! their KMP border table on the stack with zero heap allocation.

const INLINE_BORDER: usize = 64;

/// KMP border table: inline on the stack for needles up to 64 items, heap only for longer ones.
struct Border {
    inline: [u32; INLINE_BORDER],
    heap: Vec<u32>,
    is_heap: bool,
}

impl Border {
    #[inline]
    fn as_slice(&self) -> &[u32] {
        if self.is_heap {
            &self.heap
        } else {
            &self.inline
        }
    }
}

/// A search for `needle` (not empty) in a haystack that comes in parts.
pub(super) struct Finder<'n, T> {
    needle: &'n [T],
    /// For each head of the needle: the length of its longest own head that is also its end.
    border: Border,
    /// The length of the head that matches now.
    at: usize,
}

impl<'n, T: Copy + PartialEq> Finder<'n, T> {
    pub(super) fn new(needle: &'n [T]) -> Finder<'n, T> {
        let border = if needle.len() <= INLINE_BORDER {
            let mut inline = [0u32; INLINE_BORDER];
            let mut at = 0usize;
            for (i, c) in needle.iter().enumerate() {
                if i > 0 {
                    at = step(needle, &inline, at, *c);
                }
                if let Some(slot) = inline.get_mut(i) {
                    *slot = at as u32;
                }
            }
            Border {
                inline,
                heap: Vec::new(),
                is_heap: false,
            }
        } else {
            let mut heap: Vec<u32> = Vec::with_capacity(needle.len());
            let mut at = 0usize;
            for (i, c) in needle.iter().enumerate() {
                if i > 0 {
                    at = step(needle, &heap, at, *c);
                }
                heap.push(at as u32);
            }
            Border {
                inline: [0u32; INLINE_BORDER],
                heap,
                is_heap: true,
            }
        };
        Finder {
            needle,
            border,
            at: 0,
        }
    }

    /// Reads `part`; the count of its items up to the end of the first match.
    pub(super) fn feed(&mut self, part: &[T]) -> Option<usize> {
        let first = *self.needle.first()?;
        let border = self.border.as_slice();
        let mut i = 0;
        loop {
            if self.at == 0 {
                i += first_at(part.get(i..)?, first)?;
            }
            self.at = step(self.needle, border, self.at, *part.get(i)?);
            i += 1;
            if self.at == self.needle.len() {
                return Some(i);
            }
        }
    }
}

/// The length of the head that matches after one more item `c`.
#[inline]
fn step<T: PartialEq>(needle: &[T], border: &[u32], mut at: usize, c: T) -> usize {
    loop {
        if needle.get(at) == Some(&c) {
            return at + 1;
        }
        if at == 0 {
            return 0;
        }
        at = border.get(at - 1).map_or(0, |&n| n as usize);
    }
}

/// The index of the first `c` in `part`: 64-item auto-vectorizable blocks without early exit.
#[inline]
fn first_at<T: Copy + PartialEq>(part: &[T], c: T) -> Option<usize> {
    const N: usize = 64;
    let (blocks, rest) = part.as_chunks::<N>();
    let mut at = 0;
    for block in blocks {
        if block.iter().fold(false, |any, &x| any | (x == c)) {
            return block.iter().position(|&x| x == c).map(|i| at + i);
        }
        at += N;
    }
    rest.iter().position(|&x| x == c).map(|i| at + i)
}

/// The index of the first byte equal to `b` in `hay`.
#[inline]
pub(in crate::node) fn find_byte_fwd(hay: &[u8], b: u8) -> Option<usize> {
    const N: usize = 64;
    let (blocks, rest) = hay.as_chunks::<N>();
    let mut at = 0;
    for block in blocks {
        if block.iter().fold(false, |any, &x| any | (x == b)) {
            return block.iter().position(|&x| x == b).map(|i| at + i);
        }
        at += N;
    }
    rest.iter().position(|&x| x == b).map(|i| at + i)
}

/// The index of the last byte equal to `b` in `hay`.
#[inline]
pub(super) fn find_byte_rev(hay: &[u8], b: u8) -> Option<usize> {
    const N: usize = 64;
    let mut end = hay.len();
    while end >= N {
        let start = end - N;
        if let Some(block) = hay.get(start..end)
            && block.iter().fold(false, |any, &x| any | (x == b))
        {
            return block.iter().rposition(|&x| x == b).map(|i| start + i);
        }
        end = start;
    }
    hay.get(..end)?.iter().rposition(|&x| x == b)
}

/// First index `i` in `0..a.len()` where `a[i] == b0 && b[i] == b1` (`b.len() >= a.len()`).
#[inline]
fn find_byte_pair_fwd(a: &[u8], b: &[u8], b0: u8, b1: u8) -> Option<usize> {
    const N: usize = 32;
    let len = a.len().min(b.len());
    let (a_blocks, a_rest) = a.get(..len)?.as_chunks::<N>();
    let (b_blocks, b_rest) = b.get(..len)?.as_chunks::<N>();
    let mut at = 0;
    for (ab, bb) in a_blocks.iter().zip(b_blocks.iter()) {
        let hit = ab
            .iter()
            .zip(bb.iter())
            .fold(false, |any, (&x, &y)| any | ((x == b0) & (y == b1)));
        if hit {
            for (i, (&x, &y)) in ab.iter().zip(bb.iter()).enumerate() {
                if x == b0 && y == b1 {
                    return Some(at + i);
                }
            }
        }
        at += N;
    }
    for (i, (&x, &y)) in a_rest.iter().zip(b_rest.iter()).enumerate() {
        if x == b0 && y == b1 {
            return Some(at + i);
        }
    }
    None
}

/// Last index `i` in `0..a.len()` where `a[i] == b0 && b[i] == b1` (`b.len() >= a.len()`).
#[inline]
fn find_byte_pair_rev(a: &[u8], b: &[u8], b0: u8, b1: u8) -> Option<usize> {
    const N: usize = 32;
    let mut end = a.len().min(b.len());
    while end >= N {
        let start = end - N;
        if let (Some(ab), Some(bb)) = (a.get(start..end), b.get(start..end)) {
            let hit = ab
                .iter()
                .zip(bb.iter())
                .fold(false, |any, (&x, &y)| any | ((x == b0) & (y == b1)));
            if hit {
                for (i, (&x, &y)) in ab.iter().zip(bb.iter()).enumerate().rev() {
                    if x == b0 && y == b1 {
                        return Some(start + i);
                    }
                }
            }
        }
        end = start;
    }
    let (ar, br) = (a.get(..end)?, b.get(..end)?);
    for (i, (&x, &y)) in ar.iter().zip(br.iter()).enumerate().rev() {
        if x == b0 && y == b1 {
            return Some(i);
        }
    }
    None
}

/// First run of `count` consecutive `b` bytes in `hay` (strict O(n), zero backtracking).
fn find_repeated_byte_fwd(hay: &[u8], b: u8, count: usize) -> Option<usize> {
    let mut pos = 0;
    while let Some(end_limit) = hay.len().checked_sub(count) {
        if pos > end_limit {
            return None;
        }
        let rel = find_byte_fwd(hay.get(pos..=end_limit)?, b)?;
        let start = pos + rel;
        let mut matched = 1;
        while matched < count && hay.get(start + matched) == Some(&b) {
            matched += 1;
        }
        if matched == count {
            return Some(start);
        }
        pos = start + matched + 1;
    }
    None
}

/// Last run of `count` consecutive `b` bytes in `hay` (strict O(n), returns immediately once
/// `count` matching bytes are found at the rightmost valid run).
fn find_repeated_byte_rev(hay: &[u8], b: u8, count: usize) -> Option<usize> {
    let mut end = hay.len();
    while end >= count {
        let hit = find_byte_rev(hay.get(..end)?, b)?;
        if hit + 1 < count {
            return None;
        }
        let mut matched = 1;
        while matched < count && hay.get(hit - matched) == Some(&b) {
            matched += 1;
        }
        if matched == count {
            return Some(hit + 1 - count);
        }
        // `hay[hit - matched]` is known != `b`, so skip past it.
        end = hit - matched;
    }
    None
}

/// First match of `needle` in `hay`, pure safe Rust with guaranteed O(n + m) worst case.
#[inline]
pub(super) fn find_bytes_fwd(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let m = needle.len();
    if m == 0 {
        return Some(0);
    }
    if m > hay.len() {
        return None;
    }
    let b0 = *needle.first()?;
    if m == 1 {
        return find_byte_fwd(hay, b0);
    }
    let limit = hay.len() - m + 1;
    // Pick the last byte of `needle` that differs from `b0` (for best shift & low false positives).
    let Some(off1) = needle.iter().rposition(|&x| x != b0) else {
        return find_repeated_byte_fwd(hay, b0, m);
    };
    let b1 = *needle.get(off1)?;

    // Tier 1: single-byte SIMD scan (1 load per 16 bytes) while `b0` is not spamming misses.
    let mut pos = 0usize;
    let mut misses = 0u32;
    while pos < limit && misses < 4 {
        let rel = find_byte_fwd(hay.get(pos..limit)?, b0)?;
        let at = pos + rel;
        if hay.get(at + off1) == Some(&b1) && hay.get(at..at + m) == Some(needle) {
            return Some(at);
        }
        misses += 1;
        pos = at + 1;
    }

    // Tier 2: 2-byte SIMD pair scan `(hay[i] == b0) & (hay[i + off1] == b1)` with work budget.
    let budget = hay.len().saturating_mul(2).saturating_add(256);
    let mut work = 0usize;
    while pos < limit {
        let a = hay.get(pos..limit)?;
        let b = hay.get(pos + off1..limit + off1)?;
        let rel = find_byte_pair_fwd(a, b, b0, b1)?;
        let at = pos + rel;
        if hay.get(at..at + m) == Some(needle) {
            return Some(at);
        }
        work = work.saturating_add(m);
        pos = at + 1;
        if work > budget {
            // Tier 3: strict O(n + m) KMP fallback on the remaining suffix.
            let mut finder = Finder::new(needle);
            let end = finder.feed(hay.get(pos..)?)?;
            return Some(pos + end - m);
        }
    }
    None
}

/// Last match of `needle` in `hay`, pure safe Rust with guaranteed O(n + m) worst case.
#[inline]
pub(in crate::node) fn find_bytes_rev(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let m = needle.len();
    if m == 0 {
        return Some(hay.len());
    }
    if m > hay.len() {
        return None;
    }
    let b0 = *needle.first()?;
    if m == 1 {
        return find_byte_rev(hay, b0);
    }
    let Some(off1) = needle.iter().rposition(|&x| x != b0) else {
        return find_repeated_byte_rev(hay, b0, m);
    };
    let b1 = *needle.get(off1)?;

    // Tier 1: reverse single-byte scan while `b0` is not spamming misses.
    let mut limit = hay.len() - m + 1;
    let mut misses = 0u32;
    while limit > 0 && misses < 4 {
        let at = find_byte_rev(hay.get(..limit)?, b0)?;
        if hay.get(at + off1) == Some(&b1) && hay.get(at..at + m) == Some(needle) {
            return Some(at);
        }
        misses += 1;
        limit = at;
    }

    // Tier 2: reverse 2-byte SIMD pair scan with work budget.
    let budget = hay.len().saturating_mul(2).saturating_add(256);
    let mut work = 0usize;
    while limit > 0 {
        let a = hay.get(..limit)?;
        let b = hay.get(off1..limit + off1)?;
        let at = find_byte_pair_rev(a, b, b0, b1)?;
        if hay.get(at..at + m) == Some(needle) {
            return Some(at);
        }
        work = work.saturating_add(m);
        limit = at;
        if work > budget {
            // Tier 3: strict O(n + m) KMP fallback on reversed needle & remaining prefix.
            let mut rev_needle: Vec<u8> = needle.to_vec();
            rev_needle.reverse();
            let mut finder = Finder::new(&rev_needle);
            let search_end = (limit + m - 1).min(hay.len());
            let mut chunk: Vec<u8> = Vec::new();
            let mut end = search_end;
            let mut run = 4096usize;
            while end > 0 {
                let from = end.saturating_sub(run);
                chunk.clear();
                chunk.extend_from_slice(hay.get(from..end)?);
                chunk.reverse();
                if let Some(read) = finder.feed(&chunk) {
                    return Some(end - read);
                }
                end = from;
                run = (run * 2).min(1 << 14);
            }
            return None;
        }
    }
    None
}

/// First match of `needle` (2-byte UTF-16LE units) in `hay` (unit index, zero-copy).
pub(super) fn find_u16_fwd(hay: &[[u8; 2]], needle: &[[u8; 2]]) -> Option<usize> {
    let m = needle.len();
    if m == 0 {
        return Some(0);
    }
    if m > hay.len() {
        return None;
    }
    let first = *needle.first()?;
    if m == 1 {
        return first_at(hay, first);
    }
    let mut finder = Finder::new(needle);
    let end = finder.feed(hay)?;
    Some(end - m)
}

/// Last match of `needle` (2-byte UTF-16LE units) in `hay` (unit index).
pub(super) fn find_u16_rev(hay: &[[u8; 2]], needle: &[[u8; 2]]) -> Option<usize> {
    let m = needle.len();
    if m == 0 {
        return Some(hay.len());
    }
    if m > hay.len() {
        return None;
    }
    let first = *needle.first()?;
    if m == 1 {
        return hay.iter().rposition(|&x| x == first);
    }
    let mut rev_needle: Vec<[u8; 2]> = needle.to_vec();
    rev_needle.reverse();
    let mut finder = Finder::new(&rev_needle);
    let mut end = hay.len();
    let mut chunk: Vec<[u8; 2]> = Vec::new();
    let mut run = 2048usize;
    while end > 0 {
        let from = end.saturating_sub(run);
        chunk.clear();
        chunk.extend_from_slice(hay.get(from..end)?);
        chunk.reverse();
        if let Some(read) = finder.feed(&chunk) {
            return Some(end - read);
        }
        end = from;
        run = (run * 2).min(1 << 13);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Finder, find_bytes_fwd, find_bytes_rev, find_u16_fwd, find_u16_rev};

    /// The first match of `needle` in `text`, in parts of `size` items.
    fn find(text: &[u8], needle: &[u8], size: usize) -> Option<usize> {
        let mut f = Finder::new(needle);
        let mut before = 0;
        for part in text.chunks(size) {
            if let Some(end) = f.feed(part) {
                return Some(before + end - needle.len());
            }
            before += part.len();
        }
        None
    }

    /// Every text of 8 items and every needle of 1 to 4 items over 2 letters, in parts of each
    /// size, against `windows`, for both streaming KMP and contiguous forward/reverse search.
    #[test]
    fn each_short_text_and_needle() {
        let word = |bits: usize, len: usize| -> Vec<u8> {
            (0..len)
                .map(|i| b'a' + (bits >> i & 1) as u8)
                .collect::<Vec<u8>>()
        };
        for text in 0..256 {
            let text = word(text, 8);
            for len in 1..=4 {
                for needle in 0..1 << len {
                    let needle = word(needle, len);
                    let want = text.windows(len).position(|w| w == needle);
                    let want_rev = text.windows(len).rposition(|w| w == needle);
                    assert_eq!(
                        find_bytes_fwd(&text, &needle),
                        want,
                        "fwd {text:?} {needle:?}"
                    );
                    assert_eq!(
                        find_bytes_rev(&text, &needle),
                        want_rev,
                        "rev {text:?} {needle:?}"
                    );
                    for size in 1..=8 {
                        assert_eq!(
                            find(&text, &needle, size),
                            want,
                            "{text:?} {needle:?} {size}"
                        );
                    }
                }
            }
        }
    }

    /// A needle that almost matches at each place takes linear time in forward, reverse, and
    /// streaming modes (including periodic needles that trigger Tier 3 KMP fallback).
    #[test]
    fn a_bad_needle_is_not_slow() {
        let text = vec![b'a'; 1 << 20];
        let mut needle = vec![b'a'; 1 << 19];
        needle.push(b'b');
        assert_eq!(find(&text, &needle, 1 << 14), None);
        assert_eq!(find_bytes_fwd(&text, &needle), None);
        assert_eq!(find_bytes_rev(&text, &needle), None);
        assert_eq!(find(b"xxab", b"ab", 64), Some(2));
        assert_eq!(find_bytes_fwd(b"xxab", b"ab"), Some(2));
        assert_eq!(find_bytes_rev(b"xxab", b"ab"), Some(2));

        // Periodic needle forcing Tier 2 -> Tier 3 KMP fallback on both forward and reverse.
        let mut periodic: Vec<u8> = b"ab".repeat(50_000);
        let mut p_needle: Vec<u8> = b"ab".repeat(400);
        p_needle.extend_from_slice(b"cd");
        p_needle.extend_from_slice(&b"ab".repeat(400));
        assert_eq!(find_bytes_fwd(&periodic, &p_needle), None);
        assert_eq!(find_bytes_rev(&periodic, &p_needle), None);
        let insert_at = 30_000;
        if let Some(dst) = periodic.get_mut(insert_at..insert_at + p_needle.len()) {
            dst.copy_from_slice(&p_needle);
        }
        assert_eq!(find_bytes_fwd(&periodic, &p_needle), Some(insert_at));
        assert_eq!(find_bytes_rev(&periodic, &p_needle), Some(insert_at));
    }

    /// Chunk boundaries (16, 32, 64, 4096) and repeated-byte needles.
    #[test]
    fn chunk_boundaries_and_repeated_needles() {
        for len in [0usize, 1, 15, 16, 17, 31, 32, 33, 63, 64, 65, 128, 4096] {
            let mut hay = vec![b'a'; len];
            for needle in [
                b"n".as_slice(),
                b"ne",
                b"needle",
                b"aaaa",
                b"aaaab",
                b"baaaa",
            ] {
                assert_eq!(
                    find_bytes_fwd(&hay, needle),
                    hay.windows(needle.len()).position(|w| w == needle)
                );
                assert_eq!(
                    find_bytes_rev(&hay, needle),
                    hay.windows(needle.len()).rposition(|w| w == needle)
                );
                if len >= needle.len() {
                    let tail_pos = len - needle.len();
                    if let Some(dst) = hay.get_mut(tail_pos..) {
                        dst.copy_from_slice(needle);
                    }
                    assert_eq!(
                        find_bytes_fwd(&hay, needle),
                        hay.windows(needle.len()).position(|w| w == needle),
                        "fwd tail len={len} needle={needle:?}"
                    );
                    assert_eq!(
                        find_bytes_rev(&hay, needle),
                        hay.windows(needle.len()).rposition(|w| w == needle),
                        "rev tail len={len} needle={needle:?}"
                    );
                    hay.fill(b'a');
                }
            }
        }
        // Short repeated needle at the end of a large uniform buffer must return in O(needle)
        // steps instead of walking backwards across the entire buffer.
        let large_zero = vec![0u8; 4 * 1024 * 1024];
        assert_eq!(
            find_bytes_rev(&large_zero, &[0, 0]),
            Some(large_zero.len() - 2)
        );
        assert_eq!(
            find_bytes_rev(&large_zero, &[0, 0, 0, 0]),
            Some(large_zero.len() - 4)
        );
        let mut tail_break = vec![0u8; 1024];
        if let Some(slot) = tail_break.get_mut(1022) {
            *slot = 1;
        }
        assert_eq!(find_bytes_rev(&tail_break, &[0, 0]), Some(1020));
    }

    #[test]
    fn u16_search_matches_windows() {
        let hay: Vec<[u8; 2]> = (0..100u16).map(u16::to_le_bytes).collect();
        let needle: Vec<[u8; 2]> = [42u16, 43, 44].map(u16::to_le_bytes).to_vec();
        assert_eq!(find_u16_fwd(&hay, &needle), Some(42));
        assert_eq!(find_u16_rev(&hay, &needle), Some(42));
        assert_eq!(find_u16_fwd(&hay, &[99u16.to_le_bytes()]), Some(99));
        assert_eq!(find_u16_rev(&hay, &[0u16.to_le_bytes()]), Some(0));
        assert_eq!(find_u16_fwd(&hay, &[200u16.to_le_bytes()]), None);
        assert_eq!(find_u16_rev(&hay, &[200u16.to_le_bytes()]), None);
    }
}
