//! What each system must give; the numbers of another program (node, `ps`) are in the tests of `ep9_rt`.

use std::sync::{Mutex, PoisonError};

use super::*;

/// The open files are for the whole process, so the tests that start a child run one at a time: between its
/// fork and its exec the child has every pipe of this process too, and a pipe whose reader is closed here
/// still has one there.
static ONE: Mutex<()> = Mutex::new(());

#[test]
#[cfg_attr(miri, ignore)]
fn the_facts_of_the_system() {
    let u = uname().unwrap();
    assert!(!u.sysname.is_empty() && !u.release.is_empty() && !u.machine.is_empty());
    assert!(!hostname().unwrap().is_empty());
    assert!(uptime().unwrap() > 0.0);
    let m = memory();
    assert!(m.total > m.free && m.free > 0, "{m:?}");
    assert!(resident_memory().unwrap() > 1 << 16);
    let c = cpus().unwrap();
    assert!(!c.is_empty() && c.iter().all(|c| c.idle >= 0.0 && !c.model.is_empty()));
    let i = interfaces().unwrap();
    assert!(i.iter().all(|i| !i.name.is_empty()));
    assert!(
        i.iter()
            .filter(|i| i.internal)
            .all(|i| i.address.is_loopback() || i.address.is_ipv6())
    );
    let me = user().unwrap();
    assert!(!me.name.is_empty() && !me.home.is_empty());
    assert!((-20..=20).contains(&priority(0).unwrap()));
    assert!(usage().unwrap().max_rss_kib > 0);
    thread_time().unwrap();
    assert!(parent_pid() > 0);
    assert!(!shared_objects().is_empty());
    assert_eq!(
        glibc_version().is_some(),
        cfg!(all(target_os = "linux", target_env = "gnu"))
    );
    let old = umask(Some(0o77));
    let new = umask(None);
    assert_eq!(umask(Some(old)), new);
    assert_eq!(new, if cfg!(windows) { 0 } else { 0o77 });
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_closed_number_has_no_kind() {
    assert_eq!(fd_kind(-1), FdKind::Unknown);
    assert_eq!(fd_kind(987_654), FdKind::Unknown);
    assert!(window_size(987_654).is_err());
    assert!(Input::default().read(987_654, &mut [0; 4]).is_err());
    assert!(Output::default().write_all(987_654, b"x").is_err());
}

#[test]
fn the_start_of_a_character() {
    let text = "a\u{e9}\u{4e00}\u{1f600}";
    for (at, n) in [
        (1, 0),
        (2, 1),
        (3, 0),
        (4, 1),
        (5, 2),
        (6, 0),
        (7, 1),
        (8, 2),
        (9, 3),
        (10, 0),
    ] {
        assert_eq!(unfinished(&text.as_bytes()[..at]), n, "{at}");
    }
    // (no character starts like this, so nothing can finish it)
    for bytes in [
        &b""[..],
        b"\xff",
        b"\x80\x80",
        b"\xc3a",
        b"\xe4\xb8a",
        b"\xc0",
    ] {
        assert_eq!(unfinished(bytes), 0, "{bytes:?}");
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{self, Read as _, Write as _};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[test]
    #[cfg_attr(miri, ignore)]
    fn kinds() {
        let (r, w) = io::pipe().unwrap();
        assert_eq!(
            (fd_kind(r.as_raw_fd()), fd_kind(w.as_raw_fd())),
            (FdKind::Pipe, FdKind::Pipe)
        );
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(fd_kind(a.as_raw_fd()), FdKind::Pipe);
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(fd_kind(tcp.as_raw_fd()), FdKind::Tcp);
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        assert_eq!(fd_kind(udp.as_raw_fd()), FdKind::Udp);
        let null = std::fs::File::open("/dev/null").unwrap();
        assert_eq!(fd_kind(null.as_raw_fd()), FdKind::File);
        let dir = std::fs::File::open("/").unwrap();
        assert_eq!(fd_kind(dir.as_raw_fd()), FdKind::Unknown);
        // (no terminal: ENOTTY; some versions of macOS say ENODEV for this device)
        let e = TtyModes::default().set(null.as_raw_fd(), TtyMode::Raw);
        let e = e.unwrap_err();
        assert!(matches!(e.raw_os_error(), Some(25 | 19)), "{e:?}");
    }

    /// A full pipe takes a part and never waits; with a reader the rest goes too.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_full_pipe_never_waits() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (r, w) = io::pipe().unwrap();
        full(r, &w);
        let (a, b) = UnixStream::pair().unwrap();
        full(a, &b);
    }

    /// Two programs can write lines to one pipe: a short text that has no room goes as a whole, later.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_short_text_is_never_cut() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut r, w) = io::pipe().unwrap();
        let fd = w.as_raw_fd();
        let mut out = Output::default();
        while out.write_now(fd, &[b'a'; 512]).unwrap() == 512 {}
        // (the pages of a pipe of Linux are free when all of them is read)
        r.read_exact(&mut vec![0; 4096 + 40]).unwrap();
        let mut n = 500;
        while n == 500 {
            n = out.write_now(fd, &[b'b'; 500]).unwrap();
        }
        assert_eq!(n, 0);
    }

    /// A write that waits (a terminal) waits also if another program has made the file non-blocking.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_write_that_waits_on_a_file_that_does_not() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut a, b) = UnixStream::pair().unwrap();
        b.set_nonblocking(true).unwrap();
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let mut got = Vec::new();
            a.read_to_end(&mut got).unwrap();
            got.len()
        });
        let r = Output::default().write_all(b.as_raw_fd(), &vec![b'x'; 3_000_000]);
        drop(b);
        assert_eq!((r.unwrap(), reader.join().unwrap()), ((), 3_000_000));
    }

    fn full(mut r: impl io::Read + Send + 'static, w: &impl std::os::fd::AsRawFd) {
        let all: Vec<u8> = (0..400_000u32).map(|i| i as u8).collect();
        let fd = w.as_raw_fd();
        let mut out = Output::default();
        let mut done = 0;
        loop {
            // (small parts: a chunk larger than the buffer of a socket goes to the thread at once on macOS)
            let n = out.write_now(fd, &all[done..done + 3_000]).unwrap();
            if n == 0 {
                break;
            }
            done += n;
        }
        assert!(done > 0 && done < all.len(), "{done}");
        let want = all.clone();
        let t = std::thread::spawn(move || {
            let mut got = vec![0; want.len()];
            r.read_exact(&mut got).unwrap();
            assert!(got == want);
        });
        // half of it in steps, each as soon as the reader has taken something
        let half = done + (all.len() - done) / 2;
        while done < half {
            let n = out.write_some(fd, &all[done..half]).unwrap();
            assert!(n > 0);
            done += n;
        }
        out.write_all(fd, &all[done..]).unwrap();
        t.join().unwrap();
        for r in [out.write_now(fd, b"x"), out.write_some(fd, b"x")] {
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_wait_ends_with_input_the_end_or_a_cancel() {
        let (r, mut w) = io::pipe().unwrap();
        let fd = r.as_raw_fd();
        let gate = Arc::new(Gate::new().unwrap());
        w.write_all(b"ab").unwrap();
        assert_eq!(gate.wait(fd).unwrap(), Wait::Ready);
        let mut buf = [0; 8];
        let mut input = Input::default();
        assert_eq!(input.read(fd, &mut buf).unwrap(), 2);
        gate.cancel();
        gate.cancel();
        assert_eq!(gate.wait(fd).unwrap(), Wait::Cancelled);
        let g = Arc::clone(&gate);
        let t = std::thread::spawn(move || g.wait(fd).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        gate.cancel();
        assert_eq!(t.join().unwrap(), Wait::Cancelled);
        drop(w);
        assert_eq!(gate.wait(fd).unwrap(), Wait::Ready);
        assert_eq!(input.read(fd, &mut buf).unwrap(), 0);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn groups_and_ids() {
        assert!(ids::groups().unwrap().contains(&ids::effective_gid()));
        let e = ids::set_uid(&ids::Id::Name("no-such-user-here".into()));
        assert!(!e.unwrap());
        assert!(!ids::set_gid(&ids::Id::Name("no-such-group-here".into())).unwrap());
        assert!(ids::set_uid(&ids::Id::Number(ids::uid())).unwrap());
        assert_eq!(user().unwrap().uid, i64::from(ids::effective_uid()));
        let none = ids::Id::Name("no-such-group-here".into());
        assert_eq!(ids::set_groups(&[none]).unwrap_err().unwrap(), 0);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn the_flood_of_a_reader() {
        // Reads of a pipe that another process made non-blocking wait instead of giving an error.
        let (mut a, b) = UnixStream::pair().unwrap();
        b.set_nonblocking(true).unwrap();
        let t = std::thread::spawn(move || {
            let mut buf = [0; 4];
            Input::default().read(b.as_raw_fd(), &mut buf).unwrap()
        });
        std::thread::sleep(Duration::from_millis(20));
        a.write_all(b"xyz").unwrap();
        assert_eq!(t.join().unwrap(), 3);
        let mut buf = Vec::new();
        assert_eq!(a.read_to_end(&mut buf).unwrap(), 0);
    }
}

/// A child process that ends with [`exit_now`]: the status arrives, and the text in std's buffer does not
/// (nothing of a normal exit runs), also with a thread that never ends.
#[test]
#[cfg_attr(miri, ignore)]
fn an_exit_that_waits_for_nothing() {
    const CHILD: &str = "EP9_OS_EXIT_NOW";
    if std::env::var_os(CHILD).is_some() {
        std::thread::spawn(|| {
            loop {
                std::thread::park();
            }
        });
        print!("text that nobody flushes");
        exit_now(7);
    }
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::an_exit_that_waits_for_nothing",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("nobody flushes"), "{text}");
}
