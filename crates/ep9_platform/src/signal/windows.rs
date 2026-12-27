//! Windows: the few signals that libuv has there, by the end of a process.

#[path = "windows_watch.rs"]
pub(super) mod watch;

use std::io::{Error, ErrorKind, Result};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

/// A handle that this module opened.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and open, and nobody has it after this.
        unsafe { CloseHandle(self.0) };
    }
}

fn code(e: u32) -> Error {
    Error::from_raw_os_error(e.cast_signed())
}

/// As libuv: SIGINT, SIGTERM, SIGQUIT and SIGKILL end the process with the status 1; 0 asks if it is there;
/// the others do not exist here. (libuv also writes a memory dump for SIGQUIT if the registry asks for one;
/// this does not.)
pub(super) fn kill(pid: i32, sig: i32) -> Result<()> {
    let access = PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: the handle of this process needs no close.
    let own = unsafe { GetCurrentProcess() };
    let (h, _close) = if pid == 0 {
        (own, None)
    } else {
        // SAFETY: the call takes numbers.
        let h = unsafe { OpenProcess(access, 0, pid.cast_unsigned()) };
        if h.is_null() {
            let e = Error::last_os_error();
            return Err(no_process(e));
        }
        (h, Some(Owned(h)))
    };
    if !(0..NSIG).contains(&sig) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    let mut status = 0;
    match sig {
        SIGQUIT | SIGTERM | SIGKILL | SIGINT => {
            // SAFETY: the handle has the right to end the process.
            if unsafe { TerminateProcess(h, 1) } != 0 {
                return Ok(());
            }
            // An end that already began gives "access denied".
            let e = Error::last_os_error();
            // SAFETY: `status` lives for the call.
            let known = unsafe { GetExitCodeProcess(h, &raw mut status) } != 0;
            // SAFETY: the handle has the right PROCESS_SYNCHRONIZE; no wait.
            let gone = unsafe { WaitForSingleObject(h, 0) } == WAIT_OBJECT_0;
            if e.raw_os_error() == Some(ERROR_ACCESS_DENIED.cast_signed()) && known && gone {
                return Err(no_process(code(ERROR_INVALID_PARAMETER)));
            }
            Err(e)
        }
        0 => {
            // SAFETY: as above; no wait.
            if unsafe { WaitForSingleObject(h, 0) } == WAIT_OBJECT_0 {
                return Err(no_process(code(ERROR_INVALID_PARAMETER)));
            }
            Ok(())
        }
        _ => Err(Error::from(ErrorKind::Unsupported)),
    }
}

pub(super) fn kill_process(sig: i32) {
    let _ = kill(0, sig);
}

/// "Invalid parameter" of OpenProcess means that there is no such process.
fn no_process(e: Error) -> Error {
    if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER.cast_signed()) {
        Error::from(ErrorKind::NotFound)
    } else {
        e
    }
}

/// The numbers of signal.h of Windows, and those that libuv adds.
const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGQUIT: i32 = 3;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const SIGBREAK: i32 = 21;
const SIGWINCH: i32 = 28;
/// (libuv: `SIGWINCH + 1`)
const NSIG: i32 = SIGWINCH + 1;

/// The names and numbers of node's `os.constants.signals`, in its order.
pub const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", SIGHUP),
    ("SIGINT", SIGINT),
    ("SIGQUIT", SIGQUIT),
    ("SIGILL", 4),
    ("SIGABRT", 22),
    ("SIGFPE", 8),
    ("SIGKILL", SIGKILL),
    ("SIGSEGV", 11),
    ("SIGTERM", SIGTERM),
    ("SIGBREAK", SIGBREAK),
    ("SIGWINCH", SIGWINCH),
];

pub(super) fn abort() -> ! {
    std::process::exit(134)
}
