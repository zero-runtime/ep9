//! This process gives its place to another program ([`hand_over()`]).
//!
//! ```text
//!  unix     exec: the program gets this process, with its number, its group, its terminal and its parent.
//!           There is no second process, so none can stay behind; signals and the status are the program's.
//!  Windows  has no such call: the program is a child, and this process waits for its end.
//!             Ctrl-C, Ctrl-Break       the system tells both; the child decides, this process waits on
//!             this process is killed   its job closes, and the system ends the child
//!             the child ends           this process ends with the same status (32 bits)
//! ```

use std::ffi::OsString;
use std::io;
use std::path::Path;

/// Runs `program` with the arguments `args` in place of this process, with its environment, its folder and
/// its standard files. It comes back only if the program does not start, with the reason. Nothing of this
/// process runs after the start (no destructor, no other thread), so the caller writes out its buffers
/// first. For the command line of `ep9`; a library does not end its host.
///
/// `program` is a path and not a bare name: no folder is searched for it.
pub fn hand_over(program: &Path, args: &[OsString]) -> io::Error {
    #[cfg(unix)]
    {
        exec(program, args)
    }
    #[cfg(windows)]
    match windows::run_child(program, args) {
        Ok(status) => std::process::exit(status),
        Err(error) => error,
    }
}

/// `execv` itself, and not `std::process::Command`: that one brings 10 more functions of the C library into
/// the program, and the system looks each up at every start of `ep9` (8,000 instructions). It also gives a
/// file that is no program to `/bin/sh`; here that is an error.
#[cfg(unix)]
fn exec(program: &Path, args: &[OsString]) -> io::Error {
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt as _;

    let all = std::iter::once(program.as_os_str()).chain(args.iter().map(OsString::as_os_str));
    let texts = match all
        .map(|text: &OsStr| CString::new(text.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(texts) => texts,
        Err(error) => return error.into(),
    };
    let mut argv: Vec<_> = texts.iter().map(|text| text.as_ptr()).collect();
    argv.push(std::ptr::null());
    // A Rust program ignores SIGPIPE from its start on, and `execv` keeps what is ignored. The new program
    // begins with the default, as a child of `std::process::Command` does.
    // SAFETY: SIGPIPE and its two standard actions are valid arguments.
    let before = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // SAFETY: the path and each argument end with a zero byte, the list ends with a null pointer, and all
    // live to the end of this function.
    unsafe { libc::execv(argv[0], argv.as_ptr()) };
    let error = io::Error::last_os_error();
    // SAFETY: the action that the first call gave back.
    unsafe { libc::signal(libc::SIGPIPE, before) };
    error
}

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;
    use std::process::Command;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::core::BOOL;

    /// Runs `program` to its end; its status.
    pub(super) fn run_child(program: &Path, args: &[OsString]) -> io::Result<i32> {
        // A system that refuses the job runs the child without it: only the end of this process does not
        // reach the child then.
        let job = enter_job();
        let child = Command::new(program).args(args).spawn();
        if let Some(job) = job {
            // From now on what the child itself starts is not in the job, as when the child runs alone. With
            // no child this process goes on, so the job must not end it.
            let flags = match child {
                Ok(_) => JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
                Err(_) => 0,
            };
            limit(job, flags);
        }
        let mut child = child?;
        // After the start: a Ctrl-C before this line ends this process as usual, and the job the child.
        // SAFETY: the handler is a function of the program that touches no data.
        unsafe { SetConsoleCtrlHandler(Some(leave_it_to_the_child), 1) };
        let status = child.wait()?;
        // On Windows each status has a code.
        Ok(status.code().unwrap_or(1))
    }

    /// Puts this process into a job that ends its processes when its last handle closes, so with this
    /// process, however that ends. A child is in it from its first moment: with a job that takes the child
    /// after the start, a kill of this process at that moment leaves the child behind. The handle stays
    /// open, because to close it ends this process.
    fn enter_job() -> Option<HANDLE> {
        // SAFETY: no attributes and no name are allowed; the result is a new handle or null.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        // SAFETY: an open job; the pseudo handle of this process needs no close.
        let enter = || unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) != 0 };
        (!job.is_null() && limit(job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) && enter()).then_some(job)
    }

    /// Sets the limits of `job`, an open job.
    fn limit(job: HANDLE, flags: JOB_OBJECT_LIMIT) -> bool {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        // SAFETY: an open job, and the struct of this information class with its size.
        let set = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        set != 0
    }

    /// The system calls it on a thread of its own. True = no further handler, so this process stays.
    unsafe extern "system" fn leave_it_to_the_child(event: u32) -> BOOL {
        BOOL::from(matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT))
    }
}
