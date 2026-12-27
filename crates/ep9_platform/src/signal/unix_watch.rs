//! Linux and macOS: the handler of the watched signals, and the way back to the action that was there.

use std::io::{Error, Read as _, Result, Write as _};
use std::mem::zeroed;
use std::os::fd::AsRawFd as _;
use std::ptr::null;
use std::sync::atomic::{AtomicI32, Ordering};

use libc::{c_int, c_void, siginfo_t};

/// The signals that an instruction can cause.
const FAULTS: [c_int; 5] = [
    libc::SIGSEGV,
    libc::SIGBUS,
    libc::SIGILL,
    libc::SIGFPE,
    libc::SIGTRAP,
];

/// The signals of `before_end`.
pub(crate) const ENDS: &[i32] = &[libc::SIGINT, libc::SIGTERM];

/// The write end of the pipe of the thread "ep9-signals"; -1 before the first watcher.
static BELL: AtomicI32 = AtomicI32::new(-1);

/// The handler of every watched signal. It runs on any thread at any instruction, so it does only what a
/// handler may do: atomics with no lock, one `write` to a pipe that never blocks, and it leaves `errno` as
/// it was.
///
/// # Safety
///
/// Only the system calls it, by `sigaction` with SA_SIGINFO.
unsafe extern "C" fn on_signal(sig: c_int, info: *mut siginfo_t, context: *mut c_void) {
    // SAFETY: the system gives the facts of this signal, for the time of the call.
    if unsafe { is_fault(sig, info, context) } {
        // Not sent by a program: an instruction of this thread failed. With a listener called, it would fail again
        // and again for ever, so the default action ends the process: at the return of this handler, as the
        // signal is blocked until then.
        // SAFETY: both functions may be called in a handler; the default action is valid for each of these signals.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
        return;
    }
    let errno = errno_place();
    // SAFETY: the place of `errno` of this thread is valid for its whole life.
    let before = unsafe { *errno };
    crate::signal::watch::push(sig);
    let byte = 1u8;
    // SAFETY: one byte of a local; the number is a pipe that stays open until the process ends. An error (a
    // full pipe: the thread has not read yet) changes nothing: it will run.
    unsafe { libc::write(BELL.load(Ordering::Relaxed), (&raw const byte).cast(), 1) };
    // SAFETY: as above.
    unsafe { *errno = before };
}

/// True if an instruction caused the signal, and no program sent it.
///
/// # Safety
///
/// `info` and `context` are what the system gave to the handler that runs now.
#[cfg(not(target_os = "macos"))]
unsafe fn is_fault(sig: c_int, info: *const siginfo_t, _context: *const c_void) -> bool {
    // SAFETY: the caller says that `info` is valid.
    FAULTS.contains(&sig) && unsafe { (*info).si_code } > 0
}

/// macOS does not say it: `si_code` is the same, and the address of a SIGSEGV that was sent is the one of the last
/// page fault of the thread, which went well. But an instruction that fails does it again as soon as the handler is
/// back. So a signal counts as sent (its listener can hear of it) until it came `AGAIN` times in a row at one place.
/// (Many that are sent at once came at most 4 times in a row at one place, with 60,000 of them.) A SIGTRAP has a
/// sender.
///
/// # Safety
///
/// `info` and `context` are what the system gave to the handler that runs now.
#[cfg(target_os = "macos")]
unsafe fn is_fault(sig: c_int, info: *const siginfo_t, context: *const c_void) -> bool {
    use std::sync::atomic::{AtomicU32, AtomicU64};
    const AGAIN: u32 = 16;
    static PLACE: AtomicU64 = AtomicU64::new(0);
    static TIMES: AtomicU32 = AtomicU32::new(0);
    match sig {
        // SAFETY: the caller says that `info` is valid.
        libc::SIGTRAP => unsafe { (*info).si_pid() == 0 },
        libc::SIGSEGV | libc::SIGBUS | libc::SIGILL | libc::SIGFPE => {
            // SAFETY: the caller says that `context` is valid.
            let place = unsafe { place_of_fault(context.cast()) };
            if place == 0 || PLACE.swap(place, Ordering::Relaxed) != place {
                TIMES.store(0, Ordering::Relaxed);
                return false;
            }
            TIMES.fetch_add(1, Ordering::Relaxed) + 2 >= AGAIN
        }
        _ => false,
    }
}

/// The instruction, the stack and the address of the last instruction that failed, as one number. 0: the thread came into
/// the kernel for another reason since then (a call of the system, as the return of a handler is one), so no
/// instruction failed now.
///
/// # Safety
///
/// `context` is what the system gave to the handler that runs now.
#[cfg(target_os = "macos")]
unsafe fn place_of_fault(context: *const libc::ucontext_t) -> u64 {
    // SAFETY: the caller says that `context` is valid; the state of the thread is a part of it.
    let state = unsafe { &*(*context).uc_mcontext };
    #[cfg(target_arch = "aarch64")]
    let (failed, at) = (
        // (the class of a call of the system. The others: 0x00 an instruction that does not exist, 0x18 a register of
        // the kernel, 0x20 to 0x26 memory, 0x2c a float, and more)
        state.__es.__esr >> 26 != 0x15,
        [state.__ss.__pc, state.__ss.__sp, state.__es.__far],
    );
    #[cfg(target_arch = "x86_64")]
    let (failed, at) = (
        // (the numbers of the processor: #DE is 0, #UD 6, #GP 13, #PF 14. Calls and interrupts have larger ones)
        state.__es.__trapno < 32,
        [state.__ss.__rip, state.__ss.__rsp, state.__es.__faultvaddr],
    );
    match failed {
        true => at.iter().fold(1, |n: u64, x| n.rotate_left(21) ^ *x).max(1),
        false => 0,
    }
}

fn errno_place() -> *mut c_int {
    #[cfg(target_os = "macos")]
    // SAFETY: no arguments, no state: the address of a value of this thread.
    return unsafe { libc::__error() };
    #[cfg(not(target_os = "macos"))]
    // SAFETY: as above.
    return unsafe { libc::__errno_location() };
}

fn default_action() -> libc::sigaction {
    // SAFETY: a sigaction of zeros is a valid value: SIG_DFL, no flags, no other signal blocked.
    unsafe { zeroed() }
}

/// Sets the action of `sig`, or only asks for it; gives the one that was there.
fn action(sig: i32, new: Option<&libc::sigaction>) -> Result<libc::sigaction> {
    let mut old = default_action();
    let new = new.map_or(null(), std::ptr::from_ref);
    // SAFETY: `new` is null or a whole action (one that the system gave, the default one, or `on_signal` with
    // the flags of its form), and `old` lives for the call.
    if unsafe { libc::sigaction(sig, new, &raw mut old) } == -1 {
        return Err(Error::last_os_error());
    }
    Ok(old)
}

/// Makes the pipe and its thread, once: they stay until the process ends. (The caller has the lock of the
/// watchers.)
fn thread() -> Result<()> {
    if BELL.load(Ordering::Relaxed) != -1 {
        return Ok(());
    }
    let (mut from, mut to) = std::io::pipe()?;
    // (the pipe works before a handler needs it)
    to.write_all(&[0])?;
    let fd = to.as_raw_fd();
    // SAFETY: fcntl with these commands reads no memory; the number is open.
    let r = unsafe {
        match libc::fcntl(fd, libc::F_GETFL) {
            -1 => -1,
            flags => libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK),
        }
    };
    if r == -1 {
        return Err(Error::last_os_error());
    }
    let thread = std::thread::Builder::new()
        .name("ep9-signals".into())
        .stack_size(256 << 10);
    let work = move || {
        let mut bytes = [0; 64];
        loop {
            match from.read(&mut bytes) {
                Ok(0) => return,
                Err(e) if e.kind() != std::io::ErrorKind::Interrupted => return,
                _ => crate::signal::watch::dispatch(),
            }
        }
    };
    quiet(|| thread.spawn(work))?;
    BELL.store(fd, Ordering::Release);
    // The write end stays open: handlers write to it until the process ends.
    std::mem::forget(to);
    Ok(())
}

/// Runs `start`, which starts a thread that outlives all watches, while this thread blocks every signal but those of
/// [`FAULTS`]; then this thread has its own mask again. The new thread takes over the full mask: the host does
/// not know it, so a signal that the host blocks on its own threads and takes with `sigwait` must not go to it. (The
/// handler does not need it: a thread that watches a signal does not block it.)
fn quiet<R>(start: impl FnOnce() -> R) -> R {
    // SAFETY: a set of zeros is a valid value; the calls change and read these locals and the mask of this thread.
    unsafe {
        let (mut all, mut before): (libc::sigset_t, libc::sigset_t) = (zeroed(), zeroed());
        libc::sigemptyset(&raw mut all);
        // (not those that come from an instruction of the thread itself: std has a text for a full stack. A number that
        // the system does not have, or keeps for itself, is an error here, and is left out.)
        for sig in (1..=64).filter(|s| !FAULTS.contains(s)) {
            libc::sigaddset(&raw mut all, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &raw const all, &raw mut before);
        let r = start();
        libc::pthread_sigmask(libc::SIG_SETMASK, &raw const before, std::ptr::null_mut());
        r
    }
}

/// What was there before the handler of ep9.
pub(crate) struct Old {
    action: libc::sigaction,
}

impl Old {
    /// The signal did what it does by default.
    pub(crate) fn is_default(&self) -> bool {
        self.action.sa_sigaction == libc::SIG_DFL
    }

    /// See [`crate::signal::never_ignore`].
    pub(crate) fn never_ignore(&mut self) {
        if !calls(&self.action) {
            self.action = default_action();
        }
    }
}

/// See [`crate::signal::never_ignore`]. (The default action is set again too: a host can have given it the flag that
/// throws the status of a child away.)
pub(crate) fn never_ignore(sig: i32) {
    if !action(sig, None).is_ok_and(|now| calls(&now)) {
        let _ = action(sig, Some(&default_action()));
    }
}

/// The action is a function.
fn calls(action: &libc::sigaction) -> bool {
    ![libc::SIG_DFL, libc::SIG_IGN].contains(&action.sa_sigaction)
}

/// The handler of ep9 for `sig`; gives what was there.
pub(crate) fn start(sig: i32) -> Result<Old> {
    // The system refuses these too, but only after a thread is made.
    if sig <= 0 || sig == libc::SIGKILL || sig == libc::SIGSTOP {
        return Err(Error::from_raw_os_error(libc::EINVAL));
    }
    thread()?;
    let handler: unsafe extern "C" fn(c_int, *mut siginfo_t, *mut c_void) = on_signal;
    let mut new = default_action();
    new.sa_sigaction = handler as libc::sighandler_t;
    // SA_ONSTACK: std gives each thread a second stack, so a signal near the end of the stack of a deep
    // recursion is no crash.
    new.sa_flags = libc::SA_RESTART | libc::SA_ONSTACK | libc::SA_SIGINFO;
    // No other signal comes while the handler runs (libuv): the second stack is small, and some signals that
    // come at once stay in the order in which the system gives them.
    // SAFETY: the set lives for the call.
    unsafe { libc::sigfillset(&raw mut new.sa_mask) };
    let action = action(sig, Some(&new))?;
    Ok(Old { action })
}

/// This thread takes `sig` from now on, also if the parent or the host has blocked it (node starts with no signal
/// blocked). True: it was blocked.
pub(crate) fn unblock(sig: i32) -> bool {
    mask(libc::SIG_UNBLOCK, sig)
}

/// This thread blocks `sig` again.
pub(crate) fn block(sig: i32) {
    mask(libc::SIG_BLOCK, sig);
}

/// This thread blocks SIGTTOU; true if it did so before.
pub(crate) fn block_terminal_stop() -> bool {
    mask(libc::SIG_BLOCK, libc::SIGTTOU)
}

pub(crate) fn unblock_terminal_stop() {
    mask(libc::SIG_UNBLOCK, libc::SIGTTOU);
}

/// Puts `old` back. `own`: no host has switched the signal off, so an action "ignore" becomes the default one
/// (libuv). A handler that the host has set in the meantime stays.
pub(crate) fn stop(sig: i32, old: &Old, own: bool) {
    let handler: unsafe extern "C" fn(c_int, *mut siginfo_t, *mut c_void) = on_signal;
    let other = |now: &libc::sigaction| now.sa_sigaction != handler as libc::sighandler_t;
    if action(sig, None).is_ok_and(|now| other(&now)) {
        return;
    }
    let ignored = old.action.sa_sigaction == libc::SIG_IGN;
    let before = match own && ignored {
        true => action(sig, Some(&default_action())),
        false => action(sig, Some(&old.action)),
    };
    // (set by the host between the question and the change)
    if let Ok(now) = before
        && other(&now)
    {
        let _ = action(sig, Some(&now));
    }
}

/// Blocks or unblocks `sig` on this thread; true if it was blocked.
fn mask(how: c_int, sig: i32) -> bool {
    // SAFETY: a set of zeros is a valid value; the calls change and read these locals and the mask of this
    // thread.
    unsafe {
        let (mut one, mut before): (libc::sigset_t, libc::sigset_t) = (zeroed(), zeroed());
        libc::sigemptyset(&raw mut one);
        libc::sigaddset(&raw mut one, sig);
        libc::pthread_sigmask(how, &raw const one, &raw mut before);
        libc::sigismember(&raw const before, sig) == 1
    }
}

/// True if `sig` does what it does by default: nobody has a handler, and the parent did not switch it off.
pub(crate) fn is_default(sig: i32) -> bool {
    action(sig, None).is_ok_and(|now| now.sa_sigaction == libc::SIG_DFL)
}
