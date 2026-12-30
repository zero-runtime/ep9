//! BLAKE2b and Argon2's `blake2b_long` variable-length extension with x86 SIMD dispatch.

use super::error::Error;
use super::memory::{clear_internal_memory, clear_internal_memory_u64};
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use core::sync::atomic::{AtomicU8, Ordering};

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx2;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx512;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod sse41;

/// `BLAKE2B_BLOCKBYTES`.
pub const BLOCKBYTES: usize = 128;
/// `BLAKE2B_OUTBYTES`.
pub const OUTBYTES: usize = 64;
/// `BLAKE2B_KEYBYTES`.
pub const KEYBYTES: usize = 64;

/// Half a digest: how many bytes `blake2b_long` emits per extension step.
const HALFBYTES: usize = OUTBYTES / 2;

/// Size of `blake2b_param` (64 bytes).
const PARAMBYTES: usize = 64;

/// The BLAKE2b IV.
pub const IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

/// The message schedule (`blake2b_sigma`).
const SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn g(
    v: &mut [u64; 16],
    m: &[u64; 16],
    s: &[usize; 16],
    i: usize,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) {
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[s[2 * i]]);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = v[a].wrapping_add(v[b]).wrapping_add(m[s[2 * i + 1]]);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = v[c].wrapping_add(v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}

fn compress_scalar(h: &mut [u64; 8], t: &[u64; 2], f: &[u64; 2], m: &[u64; 16]) {
    let mut v = [0u64; 16];
    v[..8].copy_from_slice(h);
    v[8] = IV[0];
    v[9] = IV[1];
    v[10] = IV[2];
    v[11] = IV[3];
    v[12] = IV[4] ^ t[0];
    v[13] = IV[5] ^ t[1];
    v[14] = IV[6] ^ f[0];
    v[15] = IV[7] ^ f[1];

    for s in &SIGMA {
        g(&mut v, m, s, 0, 0, 4, 8, 12);
        g(&mut v, m, s, 1, 1, 5, 9, 13);
        g(&mut v, m, s, 2, 2, 6, 10, 14);
        g(&mut v, m, s, 3, 3, 7, 11, 15);
        g(&mut v, m, s, 4, 0, 5, 10, 15);
        g(&mut v, m, s, 5, 1, 6, 11, 12);
        g(&mut v, m, s, 6, 2, 7, 8, 13);
        g(&mut v, m, s, 7, 3, 4, 9, 14);
    }

    for (i, word) in h.iter_mut().enumerate() {
        *word ^= v[i] ^ v[i + 8];
    }
}

/// The compression implementations available to BLAKE2b on this target.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Blake2bBackend {
    /// Portable scalar code. Always available.
    Scalar = 0,
    /// x86/x86-64 SSE4.1, two 64-bit lanes per register.
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    Sse41 = 1,
    /// x86/x86-64 AVX2, four 64-bit lanes.
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    Avx2 = 2,
    /// x86/x86-64 AVX2 + AVX-512F + AVX-512VL, with native rotates.
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    Avx512 = 3,
}

impl Blake2bBackend {
    /// Every BLAKE2b backend compiled for this target.
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    pub const ALL: &'static [Blake2bBackend] = &[
        Blake2bBackend::Scalar,
        Blake2bBackend::Sse41,
        Blake2bBackend::Avx2,
        Blake2bBackend::Avx512,
    ];
    /// Every BLAKE2b backend compiled for this target.
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    pub const ALL: &'static [Blake2bBackend] = &[Blake2bBackend::Scalar];

    /// A short diagnostic/benchmark name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Blake2bBackend::Scalar => "scalar",
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Sse41 => "sse4.1",
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Avx2 => "avx2",
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Avx512 => "avx512",
        }
    }

    /// Whether this CPU can execute the backend right now.
    #[must_use]
    pub fn is_available(self) -> bool {
        match self {
            Blake2bBackend::Scalar => true,
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Sse41 => have_sse41(),
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Avx2 => have_avx2(),
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Blake2bBackend::Avx512 => have_avx512vl(),
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    const fn from_u8(value: u8) -> Blake2bBackend {
        match value {
            1 => Blake2bBackend::Sse41,
            2 => Blake2bBackend::Avx2,
            3 => Blake2bBackend::Avx512,
            _ => Blake2bBackend::Scalar,
        }
    }
}

impl core::fmt::Display for Blake2bBackend {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn have_sse41() -> bool {
    std::arch::is_x86_feature_detected!("sse4.1")
}

/// Rosetta implements SSE4.1 correctly but runs this compression path slower than
/// scalar; skip auto-selecting SSE4.1 when translated on macOS x86-64.
#[cfg(all(not(miri), target_arch = "x86_64", target_os = "macos"))]
fn prefer_sse41() -> bool {
    use core::ffi::{c_char, c_int, c_void};

    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
    }

    let mut translated: c_int = 0;
    let mut translated_len = core::mem::size_of::<c_int>();
    // SAFETY: the NUL-terminated key is static; both output pointers refer to a
    // live integer and its size.
    let result = unsafe {
        sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&raw mut translated).cast(),
            &raw mut translated_len,
            core::ptr::null_mut(),
            0,
        )
    };
    have_sse41()
        && !(result == 0 && translated_len == core::mem::size_of::<c_int>() && translated == 1)
}

#[cfg(all(
    not(miri),
    any(target_arch = "x86", target_arch = "x86_64"),
    not(all(target_arch = "x86_64", target_os = "macos"))
))]
fn prefer_sse41() -> bool {
    have_sse41()
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn have_avx2() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn have_avx512vl() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("avx512f")
        && std::arch::is_x86_feature_detected!("avx512vl")
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const BACKEND_UNINIT: u8 = u8::MAX;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
static DETECTED_BACKEND: AtomicU8 = AtomicU8::new(BACKEND_UNINIT);

/// Detect the fastest supported BLAKE2b compression backend without touching the cache.
#[must_use]
pub fn detect_blake2b_backend() -> Blake2bBackend {
    #[cfg(miri)]
    return Blake2bBackend::Scalar;

    #[cfg(not(miri))]
    {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if have_avx512vl() {
            return Blake2bBackend::Avx512;
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if have_avx2() {
            return Blake2bBackend::Avx2;
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if prefer_sse41() {
            return Blake2bBackend::Sse41;
        }
        Blake2bBackend::Scalar
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[cold]
#[inline(never)]
fn detect_and_cache_blake2b_backend() -> Blake2bBackend {
    let detected = detect_blake2b_backend();
    DETECTED_BACKEND.store(detected as u8, Ordering::Relaxed);
    detected
}

/// The cached BLAKE2b backend used by newly-created states.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
#[must_use]
pub fn blake2b_backend() -> Blake2bBackend {
    let cached = DETECTED_BACKEND.load(Ordering::Relaxed);
    if cached == BACKEND_UNINIT {
        detect_and_cache_blake2b_backend()
    } else {
        Blake2bBackend::from_u8(cached)
    }
}

/// The portable backend used on targets with no accelerated BLAKE2b implementation.
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
#[inline]
#[must_use]
pub const fn blake2b_backend() -> Blake2bBackend {
    Blake2bBackend::Scalar
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
type CompressFn = unsafe fn(&mut [u64; 8], &[u64; 2], &[u64; 2], &[u64; 16]);

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
#[derive(Copy, Clone)]
struct ScalarCompress;
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
type CompressFn = ScalarCompress;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
unsafe fn compress_scalar_backend(h: &mut [u64; 8], t: &[u64; 2], f: &[u64; 2], m: &[u64; 16]) {
    compress_scalar(h, t, f, m);
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn compress_fn(backend: Blake2bBackend) -> CompressFn {
    match backend {
        Blake2bBackend::Scalar => compress_scalar_backend,
        Blake2bBackend::Sse41 => sse41::compress,
        Blake2bBackend::Avx2 => avx2::compress,
        Blake2bBackend::Avx512 => avx512::compress,
    }
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn compress_fn(_backend: Blake2bBackend) -> CompressFn {
    ScalarCompress
}

unsafe fn compress_parsed_with(
    compress: CompressFn,
    h: &mut [u64; 8],
    t: &[u64; 2],
    f: &[u64; 2],
    m: &[u64; 16],
) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        // SAFETY: transferred from caller.
        unsafe { compress(h, t, f, m) };
    }

    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        let ScalarCompress = compress;
        compress_scalar(h, t, f, m);
    }
}

fn compress_with(compress: CompressFn, h: &mut [u64; 8], t: &[u64; 2], f: &[u64; 2], block: &[u8]) {
    let mut m = [0u64; 16];
    for (word, chunk) in m.iter_mut().zip(block.as_chunks::<8>().0) {
        *word = u64::from_le_bytes(*chunk);
    }
    // SAFETY: the compress fn was selected via `blake2b_backend()` or an `unsafe`
    // explicit backend entry point whose caller established CPU support.
    unsafe { compress_parsed_with(compress, h, t, f, &m) };
}

/// A streaming BLAKE2b state, wiped on drop.
pub struct Blake2b {
    h: [u64; 8],
    t: [u64; 2],
    f: [u64; 2],
    buf: [u8; BLOCKBYTES],
    buflen: usize,
    outlen: usize,
    last_node: bool,
    compress: CompressFn,
}

impl Blake2b {
    /// Unkeyed BLAKE2b with `digest_length = outlen` (`1..=64`).
    pub fn new(outlen: usize) -> Result<Blake2b, Error> {
        Blake2b::init_param(outlen, 0, blake2b_backend())
    }

    /// Construct a state with an explicitly selected compression backend.
    ///
    /// # Safety
    ///
    /// `backend` must be executable on the current CPU (`backend.is_available()`).
    pub unsafe fn new_with_backend(
        outlen: usize,
        backend: Blake2bBackend,
    ) -> Result<Blake2b, Error> {
        Blake2b::init_param(outlen, 0, backend)
    }

    /// Keyed BLAKE2b (`1 <= outlen <= 64`, `1 <= key.len() <= 64`).
    pub fn with_key(outlen: usize, key: &[u8]) -> Result<Blake2b, Error> {
        if outlen == 0 || outlen > OUTBYTES {
            return Err(Error::IncorrectParameter);
        }
        if key.is_empty() || key.len() > KEYBYTES {
            return Err(Error::IncorrectParameter);
        }
        let mut state = Blake2b::init_param(outlen, key.len(), blake2b_backend())?;
        let mut block = [0u8; BLOCKBYTES];
        block[..key.len()].copy_from_slice(key);
        state.update(&block);
        clear_internal_memory(&mut block);
        Ok(state)
    }

    fn init_param(outlen: usize, keylen: usize, backend: Blake2bBackend) -> Result<Blake2b, Error> {
        if outlen == 0 || outlen > OUTBYTES {
            return Err(Error::IncorrectParameter);
        }
        if keylen > KEYBYTES {
            return Err(Error::IncorrectParameter);
        }

        let mut param = [0u8; PARAMBYTES];
        param[0] = outlen as u8;
        param[1] = keylen as u8;
        param[2] = 1; // fanout
        param[3] = 1; // depth

        let mut h = IV;
        for (word, chunk) in h.iter_mut().zip(param.as_chunks::<8>().0) {
            *word ^= u64::from_le_bytes(*chunk);
        }

        Ok(Blake2b {
            h,
            t: [0; 2],
            f: [0; 2],
            buf: [0; BLOCKBYTES],
            buflen: 0,
            outlen,
            last_node: false,
            compress: compress_fn(backend),
        })
    }

    #[inline]
    fn increment_counter(&mut self, inc: u64) {
        self.t[0] = self.t[0].wrapping_add(inc);
        self.t[1] = self.t[1].wrapping_add(u64::from(self.t[0] < inc));
    }

    #[inline]
    fn set_lastblock(&mut self) {
        if self.last_node {
            self.f[1] = !0;
        }
        self.f[0] = !0;
    }

    /// Absorb `input` into the running digest.
    pub fn update(&mut self, input: &[u8]) {
        if input.is_empty() || self.f[0] != 0 {
            return;
        }

        let mut pin = input;
        if self.buflen + pin.len() > BLOCKBYTES {
            let left = self.buflen;
            let fill = BLOCKBYTES - left;
            self.buf[left..].copy_from_slice(&pin[..fill]);
            self.increment_counter(BLOCKBYTES as u64);
            compress_with(self.compress, &mut self.h, &self.t, &self.f, &self.buf);
            self.buflen = 0;
            pin = &pin[fill..];

            while pin.len() > BLOCKBYTES {
                let (block, rest) = pin.split_at(BLOCKBYTES);
                self.increment_counter(BLOCKBYTES as u64);
                compress_with(self.compress, &mut self.h, &self.t, &self.f, block);
                pin = rest;
            }
        }

        self.buf[self.buflen..self.buflen + pin.len()].copy_from_slice(pin);
        self.buflen += pin.len();
    }

    /// Finalize and write `self.outlen` digest bytes into `out`.
    pub fn finalize(mut self, out: &mut [u8]) -> Result<(), Error> {
        if out.len() < self.outlen || self.f[0] != 0 {
            return Err(Error::IncorrectParameter);
        }

        self.increment_counter(self.buflen as u64);
        self.set_lastblock();
        for byte in &mut self.buf[self.buflen..] {
            *byte = 0;
        }
        compress_with(self.compress, &mut self.h, &self.t, &self.f, &self.buf);

        let mut buffer = [0u8; OUTBYTES];
        for (chunk, word) in buffer.as_chunks_mut::<8>().0.iter_mut().zip(self.h.iter()) {
            *chunk = word.to_le_bytes();
        }
        out[..self.outlen].copy_from_slice(&buffer[..self.outlen]);

        clear_internal_memory(&mut buffer);
        Ok(())
    }
}

impl Drop for Blake2b {
    fn drop(&mut self) {
        clear_internal_memory(&mut self.buf);
        clear_internal_memory_u64(&mut self.h);
        clear_internal_memory_u64(&mut self.t);
        clear_internal_memory_u64(&mut self.f);
    }
}

/// One-shot unkeyed BLAKE2b digest (`1..=64` bytes).
pub fn blake2b(out: &mut [u8], input: &[u8]) -> Result<(), Error> {
    let backend = blake2b_backend();
    // SAFETY: `blake2b_backend()` only returns an executable backend.
    unsafe { blake2b_with_backend(out, input, backend) }
}

/// One-shot BLAKE2b with an explicitly selected backend.
///
/// # Safety
///
/// `backend` must be executable on the current CPU (`backend.is_available()`).
pub unsafe fn blake2b_with_backend(
    out: &mut [u8],
    input: &[u8],
    backend: Blake2bBackend,
) -> Result<(), Error> {
    // SAFETY: transferred from caller.
    let mut state = unsafe { Blake2b::new_with_backend(out.len(), backend)? };
    state.update(input);
    state.finalize(out)
}

/// Argon2's variable-length BLAKE2b extension (`H'`).
pub fn blake2b_long(out: &mut [u8], input: &[u8]) -> Result<(), Error> {
    let backend = blake2b_backend();
    // SAFETY: `blake2b_backend()` only returns an executable backend.
    unsafe { blake2b_long_with_backend(out, input, backend) }
}

/// Argon2's variable-length BLAKE2b extension with an explicitly selected backend.
///
/// # Safety
///
/// `backend` must be executable on the current CPU (`backend.is_available()`).
pub unsafe fn blake2b_long_with_backend(
    out: &mut [u8],
    input: &[u8],
    backend: Blake2bBackend,
) -> Result<(), Error> {
    let Ok(outlen) = u32::try_from(out.len()) else {
        return Err(Error::IncorrectParameter);
    };
    let outlen_bytes = outlen.to_le_bytes();

    if out.len() <= OUTBYTES {
        // SAFETY: transferred from caller.
        let mut state = unsafe { Blake2b::new_with_backend(out.len(), backend)? };
        state.update(&outlen_bytes);
        state.update(input);
        return state.finalize(out);
    }

    let mut out_buffer = [0u8; OUTBYTES];
    let mut in_buffer;

    // SAFETY: transferred from caller.
    let mut state = unsafe { Blake2b::new_with_backend(OUTBYTES, backend)? };
    state.update(&outlen_bytes);
    state.update(input);
    state.finalize(&mut out_buffer)?;

    let (head, mut tail) = out.split_at_mut(HALFBYTES);
    head.copy_from_slice(&out_buffer[..HALFBYTES]);

    while tail.len() > OUTBYTES {
        in_buffer = out_buffer;
        // SAFETY: transferred from caller.
        unsafe { blake2b_with_backend(&mut out_buffer, &in_buffer, backend)? };
        let (head, rest) = tail.split_at_mut(HALFBYTES);
        head.copy_from_slice(&out_buffer[..HALFBYTES]);
        tail = rest;
    }

    let toproduce = tail.len();
    in_buffer = out_buffer;
    // SAFETY: transferred from caller.
    unsafe { blake2b_with_backend(&mut out_buffer[..toproduce], &in_buffer, backend)? };
    tail.copy_from_slice(&out_buffer[..toproduce]);

    clear_internal_memory(&mut out_buffer);
    clear_internal_memory(&mut in_buffer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_backends_match_scalar() {
        fn next(x: &mut u64) -> u64 {
            *x ^= *x << 13;
            *x ^= *x >> 7;
            *x ^= *x << 17;
            *x
        }

        for &backend in Blake2bBackend::ALL {
            if !backend.is_available() {
                continue;
            }
            let implementation = compress_fn(backend);
            let mut seed = 0x243f_6a88_85a3_08d3;
            for case in 0..64 {
                let mut expected = [0u64; 8];
                for word in &mut expected {
                    *word = next(&mut seed);
                }
                let mut actual = expected;
                let t = [next(&mut seed), next(&mut seed)];
                let f = [
                    if case & 1 == 0 { 0 } else { u64::MAX },
                    if case & 2 == 0 { 0 } else { u64::MAX },
                ];
                let mut m = [0u64; 16];
                for word in &mut m {
                    *word = next(&mut seed);
                }
                compress_scalar(&mut expected, &t, &f, &m);
                // SAFETY: unavailable backends were skipped above.
                unsafe { compress_parsed_with(implementation, &mut actual, &t, &f, &m) };
                assert_eq!(expected, actual, "backend={}", backend.name());
            }
        }
    }

    #[test]
    fn blake2b_long_matches_across_backends() {
        let input: Vec<u8> = (0..=255).chain(0..=31).collect();
        for &backend in Blake2bBackend::ALL {
            if !backend.is_available() {
                continue;
            }
            for &out_len in &[1, 32, 64, 65, 128, 1024] {
                let mut expected = vec![0u8; out_len];
                let mut actual = vec![0u8; out_len];
                // SAFETY: Scalar and `backend` (checked above) are available.
                unsafe {
                    blake2b_long_with_backend(&mut expected, &input, Blake2bBackend::Scalar)
                        .expect("scalar");
                    blake2b_long_with_backend(&mut actual, &input, backend).expect("backend");
                }
                assert_eq!(expected, actual, "backend={backend} out_len={out_len}");
            }
        }
    }
}
