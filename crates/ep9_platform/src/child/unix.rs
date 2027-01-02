//! Linux and macOS: the start of a child as libuv does it, its status, its signals.
//!
//! ```text
//!  this process                                  the new process: Plan::enter
//!    the texts, the pipes and the names to try     every signal has its default action
//!    in PATH are ready before the start            setsid (detached), dup2 of its descriptors, chdir,
//!    Linux   clone(VFORK, VM): this thread         setgroups(0), setgid, setuid, no signal is blocked
//!            stands still until the exec           execve of each name in turn; no `#!` line (ENOEXEC):
//!    macOS   std::process: fork, and a pipe        /bin/sh runs the file on Linux, an error on macOS
//!            for the error                         an error ─► its number goes back to `start`
//! ```
//!
//! Linux does not use `std::process`: it would bring 36 functions of the C library into the program, and
//! the loader looks each of them up at every start of ep9 (12,000 instructions). The calls here go by
//! their numbers (`syscall`, which std has anyway).
//!
//! Between the start and the exec only calls of the system are right, with no memory from the allocator:
//! another thread can hold its lock.

use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::ptr::null;
use std::sync::{Mutex, PoisonError};

use libc::{c_char, c_int, c_long};

use super::{Slot, Started};

/// What a child starts with.
#[derive(Clone, Debug, Default)]
pub struct Program {
    /// The file of the program. A name with no `/` is looked for in the `PATH` of `env`.
    pub file: String,
    /// The arguments, with the name of the program first.
    pub args: Vec<String>,
    /// The environment: `NAME=value`, and the child gets it in this order.
    pub env: Vec<String>,
    /// The folder of the child; `None`: that of this process.
    pub cwd: Option<String>,
    /// It leads a session of its own: it has no terminal, and the end of the session of this process does
    /// not reach it.
    pub session: bool,
    /// The user and the group of the child. With one of them it is in no other group (if this process may
    /// change that: root).
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

/// Starts a child. No descriptor of this process goes into it but those of `slots`: the first one is its number 0.
pub fn start(program: Program, slots: Vec<Slot>) -> Result<Started> {
    super::prepare();
    let mut plan = Plan::new(program)?;
    let count = slots.len();
    let mut pipes = Vec::with_capacity(count);
    let mut theirs: Vec<OwnedFd> = Vec::with_capacity(count);
    for (i, slot) in slots.into_iter().enumerate() {
        let mut ours = None;
        let end: Option<OwnedFd> = match slot {
            Slot::Nothing if i > 2 => None,
            Slot::Inherit if i < 3 => None,
            // (EBADF: this process has none with the number)
            Slot::Inherit => Some(copy(number(i)?, count)?),
            Slot::File(f) => Some(f.into()),
            Slot::Null | Slot::Nothing => {
                let mut how = File::options();
                Some(how.read(true).write(i > 0).open("/dev/null")?.into())
            }
            Slot::Pipe => {
                let (reader, writer) = std::io::pipe()?;
                let (our, their): (OwnedFd, OwnedFd) = match i {
                    0 => (writer.into(), reader.into()),
                    _ => (reader.into(), writer.into()),
                };
                ours = Some(our);
                Some(their)
            }
        };
        pipes.push(ours);
        // (a number below `count` would be in the way of the other slots: the copy has a larger one)
        let end = match end {
            Some(end) if end.as_raw_fd() < number(count)? => Some(copy(end.as_raw_fd(), count)?),
            end => end,
        };
        plan.files.push(end.as_ref().map(|e| e.as_raw_fd()));
        theirs.extend(end);
    }
    let pid = launch(plan)?;
    let child = super::Child(Child {
        pid,
        end: None,
        lost: false,
    });
    Ok(Started { child, pipes })
}

fn number(i: usize) -> Result<c_int> {
    c_int::try_from(i).map_err(|_| Error::from_raw_os_error(libc::EMFILE))
}

/// A copy of the descriptor `fd` with a number from `from` on, closed in each program that this process starts.
fn copy(fd: c_int, from: usize) -> Result<OwnedFd> {
    // SAFETY: the call takes numbers only; one that is not open gives an error.
    match unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, number(from)?.max(3)) } {
        -1 => Err(Error::last_os_error()),
        // SAFETY: the number is new, and nobody else has it.
        new => Ok(unsafe { OwnedFd::from_raw_fd(new) }),
    }
}

// ---- the calls of the new process -----------------------------------------------------------------

/// A call by its number on Linux and by its name elsewhere: `Err` has the number of the error.
macro_rules! call {
    ($number:ident, $name:ident($($arg:expr),*)) => {{
        #[cfg(target_os = "linux")]
        let r: c_long = libc::syscall(libc::$number, $($arg),*);
        #[cfg(not(target_os = "linux"))]
        let r = c_long::from(libc::$name($($arg),*));
        if r == -1 { Err(last_error()) } else { Ok(r) }
    }};
}

fn last_error() -> c_int {
    Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EINVAL)
}

/// The shell that runs a file with no `#!` line, as `execvp` of glibc does. (libuv on macOS starts a child
/// with `posix_spawn`, which has no such way.)
const SHELL: Option<&CStr> = if cfg!(target_os = "linux") {
    Some(c"/bin/sh")
} else {
    None
};

/// All that the new process needs, made before its start. The pointers point into the texts here.
struct Plan {
    /// The files that become its descriptors from 0 on; `None`: one below 3 stays, and another one is not open.
    files: Vec<Option<c_int>>,
    session: bool,
    cwd: Option<CString>,
    uid: Option<u32>,
    gid: Option<u32>,
    /// The files to try, in turn.
    paths: Vec<CString>,
    args: Vec<*const c_char>,
    env: Vec<*const c_char>,
    /// The arguments of [`SHELL`]: its name, the file, and the arguments behind the first one.
    script: Vec<Cell<*const c_char>>,
    /// (what the pointers point into)
    _texts: Vec<CString>,
}

// SAFETY: the pointers of a plan point into its own texts, which nobody changes, and one thread at a time
// has it.
unsafe impl Send for Plan {}
// SAFETY: as above; `script` is written in the new process only.
unsafe impl Sync for Plan {}

impl Plan {
    fn new(mut p: Program) -> Result<Plan> {
        if p.args.is_empty() {
            p.args.push(p.file.clone());
        }
        // (a text with a 0 in it: InvalidInput)
        let text = |s: String| CString::new(s).map_err(Error::from);
        let search = p.env.iter().find_map(|v| v.strip_prefix("PATH="));
        // (the default of glibc and of macOS)
        let search = search.unwrap_or(if cfg!(target_os = "linux") {
            "/bin:/usr/bin"
        } else {
            "/usr/bin:/bin"
        });
        let paths = if p.file.is_empty() || p.file.contains('/') {
            vec![text(p.file)?]
        } else {
            let folders = search.split(':').filter(|d| d.len() < 4096);
            let in_folder = |d: &str| match d {
                "" => text(p.file.clone()),
                d => text(format!("{d}/{}", p.file)),
            };
            folders.map(in_folder).collect::<Result<Vec<CString>>>()?
        };
        let mut texts: Vec<CString> = Vec::with_capacity(p.args.len() + p.env.len());
        let mut list = |all: Vec<String>| -> Result<Vec<*const c_char>> {
            let mut out: Vec<*const c_char> = Vec::with_capacity(all.len() + 1);
            for s in all {
                let s = text(s)?;
                // (the bytes of a CString stay where they are when it moves)
                out.push(s.as_ptr());
                texts.push(s);
            }
            out.push(null());
            Ok(out)
        };
        let (args, env) = (list(p.args)?, list(p.env)?);
        let mut script = vec![
            Cell::new(SHELL.map_or(null(), CStr::as_ptr)),
            Cell::new(null()),
        ];
        script.extend(args.iter().skip(1).copied().map(Cell::new));
        Ok(Plan {
            files: Vec::new(),
            session: p.session,
            cwd: p.cwd.map(text).transpose()?,
            uid: p.uid,
            gid: p.gid,
            paths,
            args,
            env,
            script,
            _texts: texts,
        })
    }

    /// The new process: becomes the program, or comes back with the number of the error.
    ///
    /// # Safety
    ///
    /// Only for a new process that ends when this comes back.
    unsafe fn enter(&self) -> c_int {
        // SAFETY: the caller says that this process is new and that nobody else uses it, so its signals,
        // descriptors, folder and ids are its own. Each pointer is a text or a list of this plan, with a 0
        // at the end. No call here takes memory from the allocator or a lock.
        let r = unsafe {
            // (libuv: not the real-time signals; the 2 that have no other action are an error)
            for signal in 1..32 {
                libc::signal(signal, libc::SIG_DFL);
            }
            if self.session {
                // (it fails only for the leader of a group, and a new process is none)
                let _ = call!(SYS_setsid, setsid());
            }
            self.become_the_child()
        };
        match r {
            // SAFETY: as above.
            Ok(()) => unsafe { self.exec() },
            Err(e) => e,
        }
    }

    /// # Safety
    ///
    /// As [`Plan::enter`].
    unsafe fn become_the_child(&self) -> std::result::Result<(), c_int> {
        // SAFETY: `enter` has the reasons.
        unsafe {
            for (to, from) in (0..).zip(&self.files) {
                let Some(from) = *from else { continue };
                #[cfg(target_os = "linux")]
                call!(SYS_dup3, dup3(from, to, 0))?;
                #[cfg(not(target_os = "linux"))]
                call!(SYS_dup2, dup2(from, to))?;
                // (libuv: a program does not look for EAGAIN at its first 3 descriptors)
                if to < 3
                    && let flags = libc::fcntl(to, libc::F_GETFL)
                    && flags != -1
                    && flags & libc::O_NONBLOCK != 0
                {
                    libc::fcntl(to, libc::F_SETFL, flags & !libc::O_NONBLOCK);
                }
            }
            #[cfg(not(target_os = "linux"))]
            keep_only(&self.files);
            if let Some(cwd) = &self.cwd {
                call!(SYS_chdir, chdir(cwd.as_ptr()))?;
            }
            if self.uid.is_some() || self.gid.is_some() {
                // (libuv: a process that is not root may not do this, and starts the child all the same)
                let _ = call!(SYS_setgroups, setgroups(0, null::<libc::gid_t>()));
            }
            if let Some(gid) = self.gid {
                call!(SYS_setgid, setgid(gid))?;
            }
            if let Some(uid) = self.uid {
                call!(SYS_setuid, setuid(uid))?;
            }
            unblock_signals();
        }
        Ok(())
    }

    /// As `execvp`: the number of the error.
    ///
    /// # Safety
    ///
    /// As [`Plan::enter`].
    unsafe fn exec(&self) -> c_int {
        let (mut last, mut denied) = (libc::ENOENT, false);
        for path in &self.paths {
            let path = path.as_ptr();
            // SAFETY: `enter` has the reasons.
            let r = unsafe {
                call!(
                    SYS_execve,
                    execve(path, self.args.as_ptr(), self.env.as_ptr())
                )
            };
            last = r.err().unwrap_or(0);
            if let (libc::ENOEXEC, Some(shell), Some(file)) = (last, SHELL, self.script.get(1)) {
                file.set(path);
                let args = self.script.as_ptr().cast::<*const c_char>();
                // SAFETY: as above. A `Cell` has the layout of its content.
                let r =
                    unsafe { call!(SYS_execve, execve(shell.as_ptr(), args, self.env.as_ptr())) };
                last = r.err().unwrap_or(0);
            }
            match last {
                libc::EACCES => denied = true,
                libc::ENOENT | libc::ENOTDIR | libc::ESTALE | libc::ENODEV | libc::ETIMEDOUT => {}
                _ => return last,
            }
        }
        if denied { libc::EACCES } else { last }
    }
}

/// Runs the program `file` in this process, which is gone then (`execve`): no look at PATH, and the descriptors 0 to 2
/// stay open. It returns only when that failed.
pub fn replace(file: &str, args: &[String], env: &[String]) -> Error {
    let texts = |list: &[String]| {
        let text = |s: &String| CString::new(s.as_str());
        list.iter()
            .map(text)
            .collect::<std::result::Result<Vec<_>, _>>()
    };
    let (Ok(file), Ok(args), Ok(env)) = (CString::new(file), texts(args), texts(env)) else {
        return Error::from_raw_os_error(libc::EINVAL);
    };
    let list = |all: &[CString]| {
        let pointers = all.iter().map(|s| s.as_ptr()).chain([null()]);
        pointers.collect::<Vec<*const c_char>>()
    };
    let (arg_list, env_list) = (list(&args), list(&env));
    for fd in 0..3 {
        // SAFETY: two numbers of a descriptor; a closed one is an error.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Error::last_os_error();
            }
        }
    }
    // SAFETY: the texts end with a 0, the lists with a null, and all live for the call.
    unsafe { libc::execve(file.as_ptr(), arg_list.as_ptr(), env_list.as_ptr()) };
    Error::last_os_error()
}

/// The calling thread blocks the signals of `mask` and no other one; gives the mask before.
#[cfg(target_os = "linux")]
fn set_blocked(mask: u64) -> u64 {
    let mut before = 0u64;
    // SAFETY: a mask of the system has 64 bits; both live for the call.
    unsafe {
        libc::syscall(
            libc::SYS_rt_sigprocmask,
            libc::SIG_SETMASK,
            &raw const mask,
            &raw mut before,
            size_of::<u64>(),
        )
    };
    before
}

/// The new process gives its program no descriptor but 0 to 2 and those of `files`. macOS has no call that makes a pipe or a socket
/// with close-on-exec at once, so this process can have one of another thread that is not marked yet: the
/// program would hold that connection or pipe open until its own end. (libuv: `POSIX_SPAWN_CLOEXEC_DEFAULT`.)
#[cfg(not(target_os = "linux"))]
fn keep_only(files: &[Option<c_int>]) {
    // The system gives the lowest free number, so after many free ones there is none in use.
    let (mut fd, mut free) = (3, 0);
    while free < 256 {
        if let Some(Some(_)) = files.get(fd as usize) {
            (fd, free) = (fd + 1, 0);
            continue;
        }
        // SAFETY: F_SETFD reads no memory, and a number that is not open is an error.
        free = match unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } {
            -1 => free + 1,
            _ => 0,
        };
        fd += 1;
    }
}

/// The new process blocks no signal.
fn unblock_signals() {
    #[cfg(target_os = "linux")]
    set_blocked(0);
    // SAFETY: zeros are a valid set; it lives for the calls.
    #[cfg(not(target_os = "linux"))]
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &raw const none, std::ptr::null_mut());
    }
}

// ---- the start ------------------------------------------------------------------------------------

#[cfg(not(target_os = "linux"))]
fn launch(plan: Plan) -> Result<libc::pid_t> {
    use std::os::unix::process::CommandExt as _;
    let mut command = std::process::Command::new("/");
    // SAFETY: this runs between fork and exec in the new process, which ends when it comes back; it calls
    // only what is right there.
    unsafe { command.pre_exec(move || Err(Error::from_raw_os_error(plan.enter()))) };
    // A handler of this process must not run in the new one: a signal that comes there before the exec would be
    // lost. (`Plan::enter` sets the default actions, then it blocks no signal.)
    // SAFETY: zeros are a valid set; both live for the calls, which change the mask of this thread only.
    let child = unsafe {
        let (mut all, mut before): (libc::sigset_t, libc::sigset_t) = std::mem::zeroed();
        libc::sigfillset(&raw mut all);
        libc::pthread_sigmask(libc::SIG_SETMASK, &raw const all, &raw mut before);
        let child = command.spawn();
        libc::pthread_sigmask(libc::SIG_SETMASK, &raw const before, std::ptr::null_mut());
        child?
    };
    libc::pid_t::try_from(child.id()).map_err(Error::other)
}

/// `clone` as `posix_spawn` of glibc uses it: the new process has the memory of this one until its exec, so
/// the price does not grow with the heap, and it has a stack of its own. The calling thread stands still.
#[cfg(target_os = "linux")]
fn launch(plan: Plan) -> Result<libc::pid_t> {
    use std::sync::atomic::{AtomicI32, Ordering};
    /// Much more than the few frames of [`Plan::enter`].
    const STACK: usize = 64 << 10;
    struct Start<'a> {
        plan: &'a Plan,
        error: &'a AtomicI32,
    }
    extern "C" fn enter(start: *mut libc::c_void) -> c_int {
        // SAFETY: `launch` gives a live `Start`, and its thread waits until this process has other memory.
        let start = unsafe { &*start.cast_const().cast::<Start<'_>>() };
        // SAFETY: this process is new, and it ends with this function.
        let e = unsafe { start.plan.enter() };
        start.error.store(e, Ordering::Relaxed);
        127
    }
    // SAFETY: new memory at a place that the system picks. The 2 processes share it in both forms below.
    let area = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            STACK,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if area == libc::MAP_FAILED {
        return Err(Error::last_os_error());
    }
    // SAFETY: the area starts with zeros and at a page, and it goes away after the last use of `error`. The
    // stack grows down to it from the other end.
    let error = unsafe { &*area.cast_const().cast::<AtomicI32>() };
    let start = Start { plan: &plan, error };
    let mut flags = libc::CLONE_VFORK | libc::SIGCHLD;
    if plan.uid.is_none() && plan.gid.is_none() {
        // (a process with another user must not have the memory of this one, not even until its exec)
        flags |= libc::CLONE_VM;
    }
    // A handler of this process must not run in the new one.
    let before = set_blocked(!0);
    // SAFETY: the stack is `STACK` bytes that nobody else uses, and its end is at a page. `start` lives until
    // the call comes back, which is after the exec or the end of the new process.
    let pid = unsafe {
        libc::clone(
            enter,
            area.cast::<u8>().add(STACK).cast(),
            flags,
            (&raw const start).cast_mut().cast(),
        )
    };
    let failed = (pid == -1).then(Error::last_os_error);
    set_blocked(before);
    let e = error.load(Ordering::Relaxed);
    // SAFETY: the new process has other memory now or none, and nobody uses `error` any more.
    unsafe { libc::munmap(area, STACK) };
    if let Some(failed) = failed {
        return Err(failed);
    }
    if e != 0 {
        let _ = take(pid, 0);
        return Err(Error::from_raw_os_error(e));
    }
    Ok(pid)
}

// ---- the end --------------------------------------------------------------------------------------

#[derive(Debug)]
pub(super) struct Child {
    pid: libc::pid_t,
    /// Its status was taken: another process can have its id.
    end: Option<ExitStatus>,
    /// The system does not know it any more, and nobody told its status.
    lost: bool,
}

/// Takes the status of the child `pid`; `None`: it has not ended.
fn take(pid: libc::pid_t, options: c_int) -> std::result::Result<Option<ExitStatus>, c_int> {
    loop {
        let mut status: c_int = 0;
        // SAFETY: `status` lives for the call; the resources of the child are not asked for.
        let r = unsafe {
            call!(
                SYS_wait4,
                wait4(
                    pid,
                    &raw mut status,
                    options,
                    std::ptr::null_mut::<libc::rusage>()
                )
            )
        };
        match r {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(ExitStatus::from_raw(status))),
            Err(libc::EINTR) => {}
            Err(e) => return Err(e),
        }
    }
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid.cast_unsigned()
    }

    pub(super) fn kill(&mut self, signal: i32) -> Result<()> {
        if self.lost || self.end.is_some() {
            return Err(Error::from_raw_os_error(libc::ESRCH));
        }
        crate::signal::kill(self.pid, signal)
    }

    fn end(&mut self, options: c_int) -> Result<Option<ExitStatus>> {
        if self.lost {
            return Err(Error::from_raw_os_error(libc::ECHILD));
        }
        if self.end.is_none() {
            self.end = take(self.pid, options).map_err(|e| {
                self.lost = e == libc::ECHILD;
                Error::from_raw_os_error(e)
            })?;
        }
        Ok(self.end)
    }

    pub(super) fn try_end(&mut self) -> Result<Option<ExitStatus>> {
        self.end(libc::WNOHANG)
    }

    pub(super) fn wait(&mut self) -> Result<ExitStatus> {
        self.end(0)?.ok_or_else(|| ErrorKind::Other.into())
    }

    pub(super) fn watch(&self) -> Result<Watch> {
        libc::id_t::try_from(self.pid).map_err(Error::other)
    }
}

pub(super) type Watch = libc::id_t;

pub(super) fn wait(pid: Watch) -> Result<()> {
    loop {
        // SAFETY: zeros are a valid siginfo_t (a struct of numbers).
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `info` lives for the call. WNOWAIT leaves the status, so the process stays in the system
        // until the owner of the `Child` takes it.
        let r = unsafe {
            #[cfg(target_os = "linux")]
            let r = call!(
                SYS_waitid,
                waitid(
                    libc::P_PID,
                    pid,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                    std::ptr::null_mut::<libc::rusage>()
                )
            );
            #[cfg(not(target_os = "linux"))]
            let r = call!(
                SYS_waitid,
                waitid(
                    libc::P_PID,
                    pid,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT
                )
            );
            r
        };
        match r {
            Ok(_) => match info.si_code {
                libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED => return Ok(()),
                // macOS: the call also comes back for a child that a signal has stopped, and at once as long
                // as it stands still.
                _ => std::thread::sleep(std::time::Duration::from_millis(20)),
            },
            Err(libc::EINTR) => {}
            Err(e) => return Err(Error::from_raw_os_error(e)),
        }
    }
}

/// The numbers that the parent gave and that [`prepare`] marked.
static MARKED: Mutex<Vec<c_int>> = Mutex::new(Vec::new());

/// The descriptor `i` that the parent of this process gave. `None`: it gave none with this number, or somebody has it
/// already. All that this process opens has the mark that an `execve` closes it, and what came through the start of
/// the process does not: so this is never a descriptor of a part of this process.
pub fn given(i: usize) -> Option<OwnedFd> {
    let fd = c_int::try_from(i).ok().filter(|fd| *fd > 2)?;
    let mut marked = MARKED.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the calls take numbers only, and a number that is not open is an error.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        return None;
    }
    if flags & libc::FD_CLOEXEC == 0 {
        // SAFETY: as above.
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    } else {
        let at = marked.iter().position(|m| *m == fd)?;
        marked.swap_remove(at);
    }
    // SAFETY: it is open, and no part of this process has it: see above. The next call does not find it again.
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn prepare() {
    let mut marked = MARKED.lock().unwrap_or_else(PoisonError::into_inner);
    // (A function that the host of this library or `signal::watch` has there stays, with its flags and its mask.)
    crate::signal::never_ignore(libc::SIGCHLD);
    // As libuv: all numbers up to 15, and then up to the first one that is not open.
    for fd in 3.. {
        // SAFETY: F_GETFD and F_SETFD read no memory, and a number that is not open is an error. The
        // flag FD_CLOEXEC changes nothing in this process.
        let done = unsafe {
            match libc::fcntl(fd, libc::F_GETFD) {
                -1 => false,
                flags => {
                    if flags & libc::FD_CLOEXEC == 0 {
                        marked.push(fd);
                    }
                    libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) != -1
                }
            }
        };
        if !done && fd > 15 {
            return;
        }
    }
}

#[cfg(all(test, not(miri)))]
#[path = "tests.rs"]
mod tests;
