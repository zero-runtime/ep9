//! Linux and macOS: signals by the calls of the system.

#[path = "unix_watch.rs"]
pub(super) mod watch;

use std::io;

#[cfg(not(miri))]
pub(super) fn kill(pid: i32, sig: i32) -> io::Result<()> {
    let own = sig > 0 && u32::try_from(pid) == Ok(std::process::id());
    // The handler of Rust's std for these two (the text of a stack overflow) takes the first one, sets the
    // default action and returns: a second one ends the process.
    // (Not the handler of `watch`: for it each signal is an event.)
    let std = || matches!(sig, libc::SIGSEGV | libc::SIGBUS) && !super::watched(sig);
    let times = match own && std() {
        true => 2,
        false => 1,
    };
    for _ in 0..times {
        send(pid, sig, own)?;
    }
    Ok(())
}

/// One signal. To this process itself it goes to the calling thread, so its handler, or the end of the
/// process, comes before this returns (with `kill` another thread could get it, later).
///
/// (On Linux by the number of the call: `syscall` is a name that std needs anyway, and the loader looks each
/// other name up at every start of ep9.)
#[cfg(all(target_os = "linux", not(miri)))]
fn send(pid: i32, sig: i32, own: bool) -> io::Result<()> {
    // SAFETY: the calls take numbers and read no memory of ours.
    let r = unsafe {
        if own {
            let thread = libc::syscall(libc::SYS_gettid);
            libc::syscall(libc::SYS_tgkill, pid, thread, sig)
        } else {
            libc::syscall(libc::SYS_kill, pid, sig)
        }
    };
    if r == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(not(target_os = "linux"), not(miri)))]
fn send(pid: i32, sig: i32, own: bool) -> io::Result<()> {
    if own {
        // SAFETY: the handle of the calling thread is valid.
        return match unsafe { libc::pthread_kill(libc::pthread_self(), sig) } {
            0 => Ok(()),
            e => Err(io::Error::from_raw_os_error(e)),
        };
    }
    // SAFETY: kill reads no memory of ours and takes any numbers.
    if unsafe { libc::kill(pid, sig) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sends `sig` to this process: a thread that does not block it takes it.
#[cfg(not(miri))]
pub(super) fn kill_process(sig: i32) {
    // (it fails only for a number that is no signal)
    let _ = send(std::process::id().cast_signed(), sig, false);
}

#[cfg(miri)]
pub(super) fn kill_process(_sig: i32) {}

#[cfg(miri)]
pub(super) fn kill(_pid: i32, _sig: i32) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn abort() -> ! {
    std::process::abort()
}

/// The names and numbers of node's `os.constants.signals`, in its order.
#[cfg(target_os = "linux")]
pub const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", libc::SIGHUP),
    ("SIGINT", libc::SIGINT),
    ("SIGQUIT", libc::SIGQUIT),
    ("SIGILL", libc::SIGILL),
    ("SIGTRAP", libc::SIGTRAP),
    ("SIGABRT", libc::SIGABRT),
    ("SIGIOT", libc::SIGIOT),
    ("SIGBUS", libc::SIGBUS),
    ("SIGFPE", libc::SIGFPE),
    ("SIGKILL", libc::SIGKILL),
    ("SIGUSR1", libc::SIGUSR1),
    ("SIGSEGV", libc::SIGSEGV),
    ("SIGUSR2", libc::SIGUSR2),
    ("SIGPIPE", libc::SIGPIPE),
    ("SIGALRM", libc::SIGALRM),
    ("SIGTERM", libc::SIGTERM),
    ("SIGCHLD", libc::SIGCHLD),
    ("SIGSTKFLT", libc::SIGSTKFLT),
    ("SIGCONT", libc::SIGCONT),
    ("SIGSTOP", libc::SIGSTOP),
    ("SIGTSTP", libc::SIGTSTP),
    ("SIGTTIN", libc::SIGTTIN),
    ("SIGTTOU", libc::SIGTTOU),
    ("SIGURG", libc::SIGURG),
    ("SIGXCPU", libc::SIGXCPU),
    ("SIGXFSZ", libc::SIGXFSZ),
    ("SIGVTALRM", libc::SIGVTALRM),
    ("SIGPROF", libc::SIGPROF),
    ("SIGWINCH", libc::SIGWINCH),
    ("SIGIO", libc::SIGIO),
    ("SIGPOLL", libc::SIGPOLL),
    ("SIGPWR", libc::SIGPWR),
    ("SIGSYS", libc::SIGSYS),
];
#[cfg(not(target_os = "linux"))]
pub const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", libc::SIGHUP),
    ("SIGINT", libc::SIGINT),
    ("SIGQUIT", libc::SIGQUIT),
    ("SIGILL", libc::SIGILL),
    ("SIGTRAP", libc::SIGTRAP),
    ("SIGABRT", libc::SIGABRT),
    ("SIGIOT", libc::SIGIOT),
    ("SIGBUS", libc::SIGBUS),
    ("SIGFPE", libc::SIGFPE),
    ("SIGKILL", libc::SIGKILL),
    ("SIGUSR1", libc::SIGUSR1),
    ("SIGSEGV", libc::SIGSEGV),
    ("SIGUSR2", libc::SIGUSR2),
    ("SIGPIPE", libc::SIGPIPE),
    ("SIGALRM", libc::SIGALRM),
    ("SIGTERM", libc::SIGTERM),
    ("SIGCHLD", libc::SIGCHLD),
    ("SIGCONT", libc::SIGCONT),
    ("SIGSTOP", libc::SIGSTOP),
    ("SIGTSTP", libc::SIGTSTP),
    ("SIGTTIN", libc::SIGTTIN),
    ("SIGTTOU", libc::SIGTTOU),
    ("SIGURG", libc::SIGURG),
    ("SIGXCPU", libc::SIGXCPU),
    ("SIGXFSZ", libc::SIGXFSZ),
    ("SIGVTALRM", libc::SIGVTALRM),
    ("SIGPROF", libc::SIGPROF),
    ("SIGWINCH", libc::SIGWINCH),
    ("SIGIO", libc::SIGIO),
    ("SIGINFO", libc::SIGINFO),
    ("SIGSYS", libc::SIGSYS),
];
