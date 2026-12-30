//! Signals of the process, as node's `process.kill`, `process.abort` and `os.constants.signals` give them
//! (libuv 1.52.1).
//!
//! ```text
//!  kill(pid, sig)   unix     kill(2); to this process: to the calling thread, so what the signal does is
//!                            done before the call returns
//!                   Windows  SIGINT, SIGTERM, SIGQUIT, SIGKILL end the process with the status 1; 0 asks
//!                            if it is there; the others are an error
//!  abort()          unix     SIGABRT        Windows  the status 134
//!  SIGNALS          the names and numbers of this system, in node's order
//! ```
//!
//! The handlers for `process.on("SIGINT", f)` are in `watch.rs` ([`watch()`]): ep9 sets one only while somebody
//! watches a signal, or while a terminal has to get its mode back before the end ([`before_end`]: SIGINT and SIGTERM),
//! and puts back what was there. Another signal does what it did before.

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

mod watch;

use std::io;

pub use sys::SIGNALS;
#[cfg(unix)]
pub(crate) use watch::never_ignore;
pub use watch::{Action, BeforeEnd, Watch, before_end, dispatch, own_process, watch, watched};

/// Sends the signal `sig` to the process `pid`; 0 only asks if the process is there.
pub fn kill(pid: i32, sig: i32) -> io::Result<()> {
    if u32::try_from(pid) == Ok(std::process::id()) {
        // (the process ends before this returns, with no step of another thread)
        watch::prepare_end(sig);
    }
    sys::kill(pid, sig)
}

/// Ends this process as a C program that calls `abort`.
pub fn abort() -> ! {
    sys::abort()
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn a_process_that_is_not_there() {
        let e = kill(0x7FFF_FFF0, 0).unwrap_err();
        if cfg!(windows) {
            assert_eq!(e.kind(), io::ErrorKind::NotFound);
        } else {
            assert_eq!(e.raw_os_error(), Some(3));
        }
        let own = i32::try_from(std::process::id()).unwrap();
        kill(own, 0).unwrap();
        assert!(kill(own, 4000).is_err());
    }

    #[test]
    fn each_name_is_there_once() {
        for (i, (name, n)) in SIGNALS.iter().enumerate() {
            assert!(name.starts_with("SIG") && *n > 0, "{name} {n}");
            assert!(SIGNALS.iter().skip(i + 1).all(|(other, _)| other != name));
        }
    }

    /// libuv: a signal that has a name and does nothing on Windows is ENOSYS; a number behind the last one is
    /// EINVAL.
    #[cfg(windows)]
    #[test]
    fn a_name_is_no_bad_number() {
        let own = i32::try_from(std::process::id()).unwrap();
        for (name, n) in SIGNALS {
            if !["SIGINT", "SIGQUIT", "SIGTERM", "SIGKILL"].contains(name) {
                let e = kill(own, *n).unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::Unsupported, "{name}");
            }
        }
        let e = kill(own, 29).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }

    /// A child process sends itself each signal that ends a process, and ends by it.
    #[test]
    fn a_signal_to_this_process_ends_it() {
        const CHILD: &str = "EP9_PLATFORM_SIGNAL_CHILD";
        let own = i32::try_from(std::process::id()).unwrap();
        if let Some(sig) = std::env::var_os(CHILD) {
            match sig.to_string_lossy().parse() {
                Ok(0) => abort(),
                Ok(sig) => kill(own, sig).unwrap(),
                Err(_) => {}
            }
            std::process::exit(77);
        }
        let names: &[&str] = if cfg!(windows) {
            &["SIGINT", "SIGTERM", "SIGKILL"]
        } else {
            &[
                "SIGINT", "SIGTERM", "SIGKILL", "SIGSEGV", "SIGBUS", "SIGABRT",
            ]
        };
        let number = |name: &str| SIGNALS.iter().find(|s| s.0 == name).unwrap().1;
        for sig in names.iter().map(|n| number(n)).chain([0]) {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "signal::tests::a_signal_to_this_process_ends_it",
                    "--exact",
                    "--nocapture",
                ])
                .env(CHILD, sig.to_string())
                .output()
                .unwrap()
                .status;
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt as _;
                let want = if sig == 0 { libc::SIGABRT } else { sig };
                assert_eq!(status.signal(), Some(want), "{status}");
            }
            #[cfg(windows)]
            assert_eq!(status.code(), Some(if sig == 0 { 134 } else { 1 }), "{sig}");
        }
    }
}
