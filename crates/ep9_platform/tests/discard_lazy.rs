//! `Reservation::discard_lazy` and `Reservation::reuse`. In a process of its own, because it reads the footprint
//! of the process.

use ep9_platform::Reservation;

/// macOS: the pages of a lazy discard leave the footprint of the process at once, the range stays open, and
/// after `reuse` they count again. Other systems have no such call and change nothing.
#[test]
fn discard_lazy() {
    const LEN: usize = 64 << 20;
    let r = Reservation::reserve(LEN).unwrap();
    r.commit(0, LEN).unwrap();
    let fill = |byte: u8| {
        // SAFETY: the range is committed, and nothing else uses it.
        unsafe { (r.base() as *mut u8).write_bytes(byte, LEN) };
    };
    // SAFETY: as above.
    let read = |at: usize| unsafe { ((r.base() + at) as *const u8).read_volatile() };
    fill(1);
    // SAFETY: nothing needs the old bytes.
    let gone = unsafe { r.discard_lazy(0, LEN) };
    if !cfg!(target_vendor = "apple") {
        assert_eq!(gone.unwrap_err().kind(), std::io::ErrorKind::Unsupported);
        r.reuse(0, LEN);
        assert_eq!(read(LEN - 1), 1);
        return;
    }
    gone.unwrap();
    #[cfg(target_vendor = "apple")]
    let footprint = || {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the call fills the struct of this version; all its fields are numbers.
        unsafe {
            let to = info.as_mut_ptr().cast();
            assert_eq!(
                libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, to),
                0
            );
            info.assume_init().ri_phys_footprint as usize
        }
    };
    #[cfg(target_vendor = "apple")]
    let without = footprint();
    // The bytes are the old ones or 0.
    assert!((0..LEN).step_by(1 << 14).all(|at| read(at) <= 1));
    r.reuse(0, LEN);
    fill(2);
    assert!((0..LEN).step_by(1 << 14).all(|at| read(at) == 2));
    #[cfg(target_vendor = "apple")]
    {
        let with = footprint();
        println!("footprint: {without}, then {with}");
        assert!(with > without + LEN / 2);
    }
}
