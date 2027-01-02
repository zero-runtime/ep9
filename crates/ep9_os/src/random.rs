//! Bytes of the random source of the system, fit for keys (`node:crypto`), and whether this process is a copy.

use std::io::{Error, Result};

/// A number that is another one in a process that `fork` made, so that a generator of random bytes does not give the same
/// ones in both; never 0. The C library calls `in_child` in such a child. (`getpid` would do too, but it is a system call:
/// 60 ns for each small random number.) A child that the system call `clone` makes with no help of the C library is not
/// seen; no such child may run a program.
#[cfg(unix)]
pub fn process_mark() -> u32 {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static MARK: AtomicU32 = AtomicU32::new(1);
    static IS_TOLD: OnceLock<bool> = OnceLock::new();
    extern "C" fn in_child() {
        MARK.fetch_add(1, Relaxed);
    }
    // SAFETY: the function only adds to an atomic number, which a child of `fork` may do at any time.
    let is_told =
        IS_TOLD.get_or_init(|| unsafe { libc::pthread_atfork(None, None, Some(in_child)) == 0 });
    if *is_told {
        MARK.load(Relaxed)
    } else {
        std::process::id()
    }
}

/// No process is a copy here.
#[cfg(not(unix))]
pub fn process_mark() -> u32 {
    1
}

/// Fills `buf`. Each call asks the system; an error leaves no fixed content in `buf`.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn fill(mut buf: &mut [u8]) -> Result<()> {
    while !buf.is_empty() {
        // SAFETY: the pointer and the length are those of `buf`, which this call may write.
        let n = unsafe { libc::getrandom(buf.as_mut_ptr().cast(), buf.len(), 0) };
        match usize::try_from(n) {
            // (a signal can end a long read early)
            Ok(n) => buf = buf.split_at_mut(n).1,
            Err(_) => {
                let e = Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// Fills `buf`. Each call asks the system; an error leaves no fixed content in `buf`.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
pub fn fill(buf: &mut [u8]) -> Result<()> {
    // (getentropy gives at most 256 bytes)
    for part in buf.chunks_mut(256) {
        // SAFETY: the pointer and the length are those of `part`, which this call may write.
        if unsafe { libc::getentropy(part.as_mut_ptr().cast(), part.len()) } != 0 {
            return Err(Error::last_os_error());
        }
    }
    Ok(())
}

/// Fills `buf`. Each call asks the system; an error leaves no fixed content in `buf`.
#[cfg(windows)]
pub fn fill(buf: &mut [u8]) -> Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    for part in buf.chunks_mut(1 << 20) {
        let len = u32::try_from(part.len()).map_err(Error::other)?;
        // SAFETY: the pointer and the length are those of `part`, which this call may write; with
        // this flag the handle of the algorithm is null.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                part.as_mut_ptr(),
                len,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(Error::other(format!("BCryptGenRandom: {status:#x}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_child_has_another_mark() {
        let mark = super::process_mark();
        assert_eq!(mark, super::process_mark());
        // SAFETY: the child calls `_exit`, and nothing before it that takes a lock.
        unsafe {
            let child = libc::fork();
            if child == 0 {
                libc::_exit(i32::from(super::process_mark() != mark));
            }
            let mut status = 0;
            assert_eq!(libc::waitpid(child, &raw mut status, 0), child);
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 1);
        }
    }

    /// Each length is filled to its end, and 2 calls differ. (A block of 32 zero bytes has the chance
    /// 2^-256.)
    #[test]
    #[cfg_attr(miri, ignore)]
    fn all_bytes_are_filled() {
        for len in [0usize, 1, 32, 255, 256, 257, 1000, 70_000, (1 << 20) + 5] {
            let (mut a, mut b) = (vec![0u8; len], vec![0u8; len]);
            super::fill(&mut a).unwrap();
            super::fill(&mut b).unwrap();
            assert!(a.as_chunks::<32>().0.iter().all(|c| c != &[0; 32]), "{len}");
            assert!(a.rchunks_exact(32).all(|c| c != [0; 32]), "{len}");
            assert!(len < 32 || a != b, "{len}");
        }
    }
}
