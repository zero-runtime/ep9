//! The calls into aws-lc. All unsafe code of the crate is below this folder, and each file gives safe functions.
//!
//! Rules: a pointer that C gives to us to keep is in an `owned!` type at once, which frees it; a slice goes over the
//! border with its length, which was checked to fit; the error queue of the thread is empty before and after each
//! function that can fail ([`err`]); no function of C calls back into Rust but the one for a passphrase, which copies
//! bytes.
#![allow(unsafe_code)]

pub(crate) use aws_lc_sys as c;

/// A type that owns what a pointer of C points to.
macro_rules! owned {
    ($name:ident($t:ty), $free:path) => {
        pub(crate) struct $name(std::ptr::NonNull<$t>);

        #[allow(dead_code)]
        impl $name {
            /// `None` for null.
            ///
            /// # Safety
            /// `p` is null, or the caller owns it and nobody else frees it.
            pub(crate) unsafe fn of(p: *mut $t) -> Option<Self> {
                std::ptr::NonNull::new(p).map(Self)
            }

            pub(crate) fn ptr(&self) -> *mut $t {
                self.0.as_ptr()
            }

            /// The pointer, for a function of C that keeps it.
            pub(crate) fn release(self) -> *mut $t {
                let p = self.0.as_ptr();
                std::mem::forget(self);
                p
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: `of` got a pointer that this value owns, and `release` forgets the value.
                unsafe { $free(self.0.as_ptr()) };
            }
        }
    };
}

pub mod bn;
pub mod cipher;
pub(crate) mod cpu;
pub mod dh;
pub mod ec;
pub mod err;
pub mod gen_key;
pub mod kdf;
pub mod kem;
pub mod md;
pub mod pkcs12;
pub mod pkey;
pub mod rsa;
pub mod sign;
pub mod store;
pub mod x509;

use std::ffi::{CStr, c_char, c_int, c_long, c_void};

owned!(Bio(c::BIO), c::BIO_free_all);

impl Bio {
    /// An empty one that grows.
    pub(crate) fn empty() -> Option<Bio> {
        // SAFETY: plain calls; the result is ours.
        unsafe { Bio::of(c::BIO_new(c::BIO_s_mem())) }
    }

    /// One that reads `bytes`. (A copy: the lifetime of the slice does not matter.)
    pub(crate) fn of_bytes(bytes: &[u8]) -> Option<Bio> {
        let bio = Bio::empty()?;
        let len = c_int::try_from(bytes.len()).ok()?;
        // SAFETY: `bytes` has `len` bytes; the BIO copies them.
        let done = unsafe { c::BIO_write(bio.ptr(), bytes.as_ptr().cast(), len) };
        (done == len || len == 0).then_some(bio)
    }

    /// The bytes in it.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut data: *const u8 = std::ptr::null();
        let mut len = 0usize;
        // SAFETY: a memory BIO; the slice is copied before the BIO can change.
        unsafe {
            match c::BIO_mem_contents(self.ptr(), &raw mut data, &raw mut len) {
                1 => slice(data, len).to_vec(),
                _ => Vec::new(),
            }
        }
    }
}

/// A slice of C.
///
/// # Safety
/// `data` is null or points to `len` bytes that live and do not change while the result is used.
pub(crate) unsafe fn slice<'a>(data: *const u8, len: usize) -> &'a [u8] {
    match data.is_null() || len == 0 {
        true => &[],
        // SAFETY: the rule of this function.
        false => unsafe { std::slice::from_raw_parts(data, len) },
    }
}

/// A text of C that lives as long as the program: a name in a table of the library.
///
/// # Safety
/// `p` is null or points to such a text.
pub(crate) unsafe fn fixed_text(p: *const c_char) -> Option<&'static str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the rule of this function.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// The bytes that `f`, an `i2d` function, writes.
///
/// # Safety
/// `f` writes as the `i2d_*` functions do: with a null pointer it gives the length, or it makes a buffer.
pub(crate) unsafe fn der(f: impl FnOnce(*mut *mut u8) -> c_int) -> Option<Vec<u8>> {
    let mut out: *mut u8 = std::ptr::null_mut();
    let len = f(&raw mut out);
    let len = usize::try_from(len).ok()?;
    if out.is_null() {
        return None;
    }
    // SAFETY: the function gave a new buffer of `len` bytes, which we free.
    unsafe {
        let bytes = slice(out, len).to_vec();
        c::OPENSSL_cleanse(out.cast(), len);
        c::OPENSSL_free(out.cast());
        Some(bytes)
    }
}

/// The length as the `long` of a `d2i` function.
pub(crate) fn long(len: usize) -> Option<c_long> {
    c_long::try_from(len).ok()
}

/// Wipes `bytes` via `OPENSSL_cleanse` so no compiler removes the erasure.
pub(crate) fn cleanse(bytes: &mut [u8]) {
    if bytes.is_empty() {
        return;
    }
    // SAFETY: `bytes` is non-empty and valid for `bytes.len()` writable bytes.
    unsafe { c::OPENSSL_cleanse(bytes.as_mut_ptr().cast(), bytes.len()) };
}

/// Wipes `words` via `OPENSSL_cleanse`.
pub(crate) fn cleanse_u32(words: &mut [u32]) {
    if words.is_empty() {
        return;
    }
    // SAFETY: `words` is non-empty; zero bytes are a valid bit pattern for `u32`.
    unsafe { c::OPENSSL_cleanse(words.as_mut_ptr().cast(), size_of_val(words)) };
}

/// Wipes `words` via `OPENSSL_cleanse`.
pub(crate) fn cleanse_u64(words: &mut [u64]) {
    if words.is_empty() {
        return;
    }
    // SAFETY: `words` is non-empty; zero bytes are a valid bit pattern for `u64`.
    unsafe { c::OPENSSL_cleanse(words.as_mut_ptr().cast(), size_of_val(words)) };
}

/// Constant-time equality over equal-length slices via `CRYPTO_memcmp`.
pub(crate) fn memcmp_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    // SAFETY: `a` and `b` are non-empty and have the same byte length.
    unsafe { c::CRYPTO_memcmp(a.as_ptr().cast(), b.as_ptr().cast(), a.len()) == 0 }
}

/// What [`give_passphrase`] gets.
pub(crate) struct Passphrase<'a>(pub(crate) Option<&'a [u8]>);

impl Passphrase<'_> {
    pub(crate) fn ptr(&self) -> *mut c_void {
        std::ptr::from_ref(self).cast_mut().cast()
    }
}

/// The callback for a passphrase: it copies ours. With none the function of C fails (-1), and nobody is asked.
pub(crate) unsafe extern "C" fn give_passphrase(
    buf: *mut c_char,
    size: c_int,
    _is_write: c_int,
    data: *mut c_void,
) -> c_int {
    // SAFETY: `data` is the `Passphrase` that the caller gave with this function, which lives for the whole call.
    let text = unsafe { data.cast::<Passphrase<'_>>().as_ref() }.and_then(|p| p.0);
    let Some(text) = text else {
        return -1;
    };
    let room = usize::try_from(size).unwrap_or(0);
    if text.len() > room {
        return -1;
    }
    // SAFETY: `buf` has `size` bytes, and the text is not longer.
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), buf.cast(), text.len()) };
    text.len() as c_int
}
