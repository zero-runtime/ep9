//! A child process, what `std::process` has no safe form for.
//!
//! ```text
//!  the thread of the loop                      a thread that waits
//!    Command::spawn ─► Child
//!    ExitWatch::of(&child) ──────────────────► wait(): returns at the end of the child and
//!                                              leaves its status in the system
//!    (told by a post) Child::try_wait ─► the status, and the process is gone from the system
//! ```
//!
//! So one thread alone takes the status, and until it does so the id of the child belongs to no other
//! process: a signal of that thread can hit no stranger.

use std::io::Result;
use std::process::{Child, Command};

/// Waits for the end of one child on another thread.
pub struct ExitWatch(imp::Watch);

impl ExitWatch {
    /// For `child`, whose status nobody took yet.
    pub fn of(child: &Child) -> Result<ExitWatch> {
        imp::watch(child).map(ExitWatch)
    }

    /// Returns when the child has ended. Its status stays in the system for `Child::try_wait`.
    pub fn wait(self) -> Result<()> {
        imp::wait(self.0)
    }
}

/// Sends the signal `signal` (0: only asks if the process is there) to `child`, whose status nobody
/// took yet. Unix only: Windows has no signals (`Child::kill` is all of them there).
#[cfg(unix)]
pub fn signal(child: &Child, signal: i32) -> Result<()> {
    let pid = imp::pid(child)?;
    // SAFETY: kill reads no memory. `pid` is above 0, so it names one process and no group, and the
    // child still holds its id: its status was not taken.
    match unsafe { libc::kill(pid, signal) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// The child of `command` starts a session of its own (setsid): it has no terminal, and the end of
/// the session of this process does not reach it.
#[cfg(unix)]
pub fn own_session(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    let start = || {
        // SAFETY: setsid reads no memory. (It fails only for the leader of a group, and a new child
        // is none.)
        match unsafe { libc::setsid() } {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        }
    };
    // SAFETY: the closure runs between fork and exec, where only async-signal-safe calls are right:
    // setsid is one, and reading errno takes no lock and no memory.
    unsafe { command.pre_exec(start) };
}

/// Starts the program of `command` with fork and execvp in place of posix_spawn: execvp gives a script
/// with no `#!` line to the shell.
#[cfg(unix)]
pub fn with_exec(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    // SAFETY: the closure does nothing (std has no posix_spawn for a command that has one).
    unsafe { command.pre_exec(|| Ok(())) };
}

/// The child of `command` starts with no console and in a group of its own.
#[cfg(windows)]
pub fn own_session(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
    command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
}

#[cfg(unix)]
mod imp {
    use std::io::{Error, ErrorKind, Result};
    use std::process::Child;

    pub(super) type Watch = libc::pid_t;

    pub(super) fn pid(child: &Child) -> Result<libc::pid_t> {
        match libc::pid_t::try_from(child.id()) {
            Ok(pid) if pid > 0 => Ok(pid),
            _ => Err(Error::from(ErrorKind::InvalidInput)),
        }
    }

    pub(super) fn watch(child: &Child) -> Result<Watch> {
        pid(child)
    }

    pub(super) fn wait(pid: Watch) -> Result<()> {
        let id = libc::id_t::try_from(pid).map_err(Error::other)?;
        loop {
            // SAFETY: zeros are a valid siginfo_t (a struct of numbers).
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: `info` is a live siginfo_t of this frame. WNOWAIT leaves the status, so the
            // process stays in the system until the owner of the `Child` takes it.
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    id,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if r == 0 {
                return Ok(());
            }
            let e = Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::io::{Error, Result};
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _, OwnedHandle};
    use std::process::Child;

    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

    pub(super) type Watch = OwnedHandle;

    pub(super) fn watch(child: &Child) -> Result<Watch> {
        child.as_handle().try_clone_to_owned()
    }

    pub(super) fn wait(process: Watch) -> Result<()> {
        // SAFETY: `process` is an open handle of a process for the whole call.
        match unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } {
            WAIT_OBJECT_0 => Ok(()),
            _ => Err(Error::last_os_error()),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt as _;

    /// The status is there after the wait, for the owner of the child; a signal reaches the child,
    /// also between its end and the read of the status, and not after it.
    #[test]
    fn the_wait_leaves_the_status() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        ExitWatch::of(&child).unwrap().wait().unwrap();
        signal(&child, 0).unwrap();
        ExitWatch::of(&child).unwrap().wait().unwrap();
        assert_eq!(child.try_wait().unwrap().unwrap().code(), Some(7));
        assert!(signal(&child, 0).is_err());

        let mut child = Command::new("/bin/sleep").arg("100").spawn().unwrap();
        let watch = ExitWatch::of(&child).unwrap();
        let thread = std::thread::spawn(move || watch.wait());
        signal(&child, libc::SIGTERM).unwrap();
        thread.join().unwrap().unwrap();
        assert_eq!(
            child.try_wait().unwrap().unwrap().signal(),
            Some(libc::SIGTERM)
        );
    }

    /// The child is the leader of its session.
    #[test]
    fn a_session_of_its_own() {
        let mut command = Command::new("/bin/sleep");
        command.arg("100");
        own_session(&mut command);
        let mut child = command.spawn().unwrap();
        let pid = imp::pid(&child).unwrap();
        // SAFETY: getsid reads no memory.
        let session = unsafe { libc::getsid(pid) };
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(session, pid);
    }
}
