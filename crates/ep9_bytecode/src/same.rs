//! Equality of two texts that are often both empty.

/// `a == b`, with no call of the C library when both are empty.
///
/// `a == b` calls it also for the length 0, and the compare of glibc for processors with AVX-512
/// then loads from both addresses under an empty mask. An empty `String`, `Vec` or `Box` has no
/// memory: its address is 1, 2 or 8. A masked load there is right, but it takes the processor 70 to
/// 120 ns. So a compare goes through this function if ordinary programs reach it often with two empty
/// texts and one of them is not in the JS heap.
///
/// ```
/// use ep9_bytecode::same_slice;
/// assert!(same_slice(b"", b"") && same_slice(b"ab", b"ab"));
/// assert!(!same_slice(b"", b"a") && !same_slice(b"ab", b"ac"));
/// ```
#[inline(always)]
pub fn same_slice<T: Eq>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len() && (a.is_empty() || a == b)
}

/// [`same_slice`] of two texts.
#[inline(always)]
pub fn same_text(a: &str, b: &str) -> bool {
    same_slice(a.as_bytes(), b.as_bytes())
}
