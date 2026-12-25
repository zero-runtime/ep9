//! A child process with `std::process`: its start from node's options, and the blocking form
//! (`spawnSync`). Plain Rust, no JS value.
//!
//! ```text
//!  Options ─► command(): the program (Windows: windows.rs), arguments, environment, folder, stdio
//!  run(options, limits)
//!    Command::spawn ─► a thread per pipe and one for the end of the child ─► a channel
//!    this thread: gathers the output until the child has ended and its pipes are closed
//!      the time is over      ─► ETIMEDOUT ┐ the signal goes to the child, the pipes do not count any
//!      too many bytes came   ─► ENOBUFS   ┘ more, and only the end of the child is waited for
//! ```
//!
//! A descriptor of this process never gets into a child: std opens each file with close-on-exec, and
//! gives a child only the 3 that are named here.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write as _};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use ep9_os::child::ExitWatch;

use super::windows;

/// The bytes of one read of a pipe (as node).
pub(super) const READ: usize = 1 << 16;

/// The stack of a thread that only copies bytes.
const STACK: usize = 128 << 10;

/// Where one of the 3 streams of a child goes.
pub(super) enum Slot {
    Pipe,
    Null,
    Inherit,
    File(File),
}

/// What node's `spawn` and `spawnSync` have after the checks of `lib/child_process.js`.
pub(super) struct Options {
    pub(super) file: String,
    /// With the name of the program first (`argv0`).
    pub(super) args: Vec<String>,
    /// The folder of the child (absolute). `None`: that of this process.
    pub(super) cwd: Option<String>,
    /// The folder where a relative program name starts on Windows.
    #[cfg_attr(not(windows), expect(dead_code, reason = "the search of Windows"))]
    pub(super) search_cwd: String,
    pub(super) env: Vec<(String, String)>,
    pub(super) stdio: [Slot; 3],
    pub(super) detached: bool,
    #[cfg_attr(not(windows), expect(dead_code, reason = "a flag of Windows"))]
    pub(super) hide: bool,
    #[cfg_attr(not(windows), expect(dead_code, reason = "a flag of Windows"))]
    pub(super) verbatim: bool,
    pub(super) uid: Option<u32>,
    pub(super) gid: Option<u32>,
}

/// Starts the child.
pub(super) fn spawn(options: Options) -> Result<Child> {
    if cfg!(windows) && windows::is_batch(&options.file) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    let mut command = command(options)?;
    let started = command.spawn();
    // ENOEXEC, a script with no `#!` line: std starts a program with posix_spawn, which has no way for
    // it. The execvp of libuv gives such a file to the shell.
    #[cfg(unix)]
    if started.as_ref().is_err_and(|e| e.raw_os_error() == Some(8)) {
        ep9_os::child::with_exec(&mut command);
        return command.spawn();
    }
    started
}

#[cfg(unix)]
fn command(o: Options) -> Result<Command> {
    use std::os::unix::process::CommandExt as _;
    let mut c = Command::new(&o.file);
    let mut args = o.args.iter();
    if let Some(name) = args.next() {
        c.arg0(name);
    }
    c.args(args);
    common(&mut c, o.env, o.cwd, o.stdio);
    if o.detached {
        ep9_os::child::own_session(&mut c);
    }
    if let Some(gid) = o.gid {
        c.gid(gid);
    }
    if let Some(uid) = o.uid {
        c.uid(uid);
    }
    Ok(c)
}

#[cfg(windows)]
fn command(o: Options) -> Result<Command> {
    use std::os::windows::process::CommandExt as _;
    /// `CREATE_NO_WINDOW`.
    const NO_WINDOW: u32 = 0x0800_0000;
    if o.uid.is_some() || o.gid.is_some() {
        return Err(Error::from(ErrorKind::Unsupported));
    }
    let mut env = o.env;
    for name in windows::REQUIRED_ENV {
        if !env.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
            && let Ok(value) = std::env::var(name)
        {
            env.push((name.into(), value));
        }
    }
    let path = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH"));
    let places = windows::Places {
        cwd: o.cwd.as_deref().unwrap_or(&o.search_cwd),
        path: path.map_or("", |(_, v)| v),
        cwd_first: std::env::var_os("NoDefaultCurrentDirectoryInExePath").is_none(),
    };
    let is_file = &mut |p: &str| std::fs::metadata(p).is_ok_and(|m| !m.is_dir());
    let Some(program) = windows::search(&o.file, &places, is_file) else {
        return Err(Error::from(ErrorKind::NotFound));
    };
    let mut c = Command::new(program);
    for arg in o.args.iter().skip(1) {
        if o.verbatim {
            c.raw_arg(arg);
        } else {
            c.raw_arg(windows::quote(arg));
        }
    }
    // (libuv: a child that shares a stream may need the console)
    let shares = o.stdio.iter().any(|s| matches!(s, Slot::Inherit));
    if o.detached {
        ep9_os::child::own_session(&mut c);
    } else if o.hide && !shares {
        c.creation_flags(NO_WINDOW);
    }
    common(&mut c, env, o.cwd, o.stdio);
    Ok(c)
}

fn common(c: &mut Command, env: Vec<(String, String)>, cwd: Option<String>, stdio: [Slot; 3]) {
    c.env_clear().envs(env);
    if let Some(cwd) = cwd {
        c.current_dir(cwd);
    }
    let [i, o, e] = stdio.map(|slot| match slot {
        Slot::Pipe => Stdio::piped(),
        Slot::Null => Stdio::null(),
        Slot::Inherit => Stdio::inherit(),
        Slot::File(f) => f.into(),
    });
    c.stdin(i).stdout(o).stderr(e);
}

/// Starts a thread for one pipe or for one wait.
pub(super) fn thread(f: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(f)
        .map(drop)
}

/// The signals of the 2 kinds of system that end a process there.
pub(super) const SIGKILL: i32 = 9;
#[cfg(windows)]
const ENDS: [i32; 4] = [2, 3, SIGKILL, 15];

/// Sends `signal` to a child whose status nobody took yet. Windows: SIGINT, SIGQUIT, SIGKILL and
/// SIGTERM end it, 0 asks if it runs, and another one is ENOSYS (libuv).
pub(super) fn kill(child: &mut Child, signal: i32) -> Result<()> {
    #[cfg(unix)]
    return ep9_os::child::signal(child, signal);
    #[cfg(windows)]
    {
        if ENDS.contains(&signal) {
            return child.kill();
        }
        Err(Error::from(ErrorKind::Unsupported))
    }
}

/// How a child ended: its exit code, or the signal that ended it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Code(i64),
    Signal(i32),
}

/// The end that `status` says. `sent`: the signal that this process ended it with (Windows has no
/// other trace of it).
pub(super) fn end_of(status: ExitStatus, sent: Option<i32>) -> End {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        let _ = sent;
        match status.signal() {
            Some(signal) => End::Signal(signal),
            None => End::Code(status.code().map_or(0, i64::from)),
        }
    }
    #[cfg(windows)]
    match sent {
        Some(signal) => End::Signal(signal),
        // (an exit code is a u32)
        None => End::Code(i64::from(status.code().unwrap_or(0).cast_unsigned())),
    }
}

/// The error of a blocking run beside its result.
#[derive(Debug)]
pub(super) enum Trouble {
    TimedOut,
    TooMuchOutput,
    System(Error),
}

pub(super) struct Limits {
    pub(super) timeout: Option<Duration>,
    /// The most bytes of all output pipes together.
    pub(super) max_buffer: Option<f64>,
    pub(super) kill_signal: i32,
}

/// The result of a blocking run.
pub(super) struct Ran {
    pub(super) pid: u32,
    pub(super) end: End,
    /// The bytes of stdout and stderr; `None`: that one is no pipe.
    pub(super) output: [Option<Vec<u8>>; 2],
    pub(super) trouble: Option<Trouble>,
}

enum Event {
    /// Bytes of stdout (0) or stderr (1).
    Data(usize, Vec<u8>),
    /// A pipe is closed.
    Closed(Result<()>),
    Ended,
}

fn read_pipe(mut pipe: impl Read, i: usize, to: &Sender<Event>) {
    loop {
        let mut bytes = vec![0; READ];
        let end = match pipe.read(&mut bytes) {
            Ok(0) => Ok(()),
            Ok(n) => {
                bytes.truncate(n);
                match to.send(Event::Data(i, bytes)) {
                    Ok(()) => continue,
                    // (nobody waits any more)
                    Err(_) => return,
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => Err(e),
        };
        // (first the pipe, so the child sees it closed before the caller goes on)
        drop(pipe);
        let _ = to.send(Event::Closed(end));
        return;
    }
}

fn write_pipe(mut pipe: ChildStdin, input: &[u8], to: &Sender<Event>) {
    let end = pipe.write_all(input);
    drop(pipe);
    let _ = to.send(Event::Closed(end));
}

/// Runs a child to its end. `input` goes to its stdin if that is a pipe. An `Err`: it did not start.
pub(super) fn run(options: Options, input: Vec<u8>, limits: &Limits) -> Result<Ran> {
    let mut child = spawn(options)?;
    let (to, events) = channel::<Event>();
    let mut output = [
        child.stdout.is_some().then(Vec::new),
        child.stderr.is_some().then(Vec::new),
    ];
    let mut pipes = 0;
    let started = start_threads(&mut child, input, &to, &mut pipes);
    drop(to);
    let mut run = Run {
        child,
        kill_signal: limits.kill_signal,
        killed: false,
        sent: None,
        trouble: None,
    };
    // The first error of a pipe counts only if nothing else went wrong.
    let mut pipe_error = None;
    let mut ended = false;
    if let Err(e) = started {
        run.stop(Trouble::System(e));
        ended = true;
    }
    let mut total = 0.0;
    // (a time that is too large for the clock is no limit)
    let mut deadline = limits.timeout.and_then(|t| Instant::now().checked_add(t));
    while !(ended && (pipes == 0 || run.killed)) {
        let event = match deadline {
            _ if run.killed => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match event {
            Ok(Event::Data(i, bytes)) => {
                // (after a stop the pipes do not count, as node closes them)
                if run.killed {
                    continue;
                }
                total += bytes.len() as f64;
                if let Some(Some(out)) = output.get_mut(i) {
                    out.extend_from_slice(&bytes);
                }
                if limits
                    .max_buffer
                    .is_some_and(|max| max > 0.0 && total > max)
                {
                    run.stop(Trouble::TooMuchOutput);
                }
            }
            Ok(Event::Closed(end)) => {
                pipes -= 1;
                if let Err(e) = end
                    && !run.killed
                {
                    pipe_error.get_or_insert(e);
                }
            }
            Ok(Event::Ended) => ended = true,
            Err(RecvTimeoutError::Timeout) => {
                deadline = None;
                run.stop(Trouble::TimedOut);
            }
            // Each thread sends its last event, so this is the end of all of them.
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = run.child.wait()?;
    Ok(Ran {
        pid: run.child.id(),
        end: end_of(status, run.sent),
        output,
        trouble: run.trouble.or(pipe_error.map(Trouble::System)),
    })
}

/// The threads of a blocking run; `pipes` counts those that will send [`Event::Closed`].
fn start_threads(
    child: &mut Child,
    input: Vec<u8>,
    to: &Sender<Event>,
    pipes: &mut usize,
) -> Result<()> {
    let watch = ExitWatch::of(child)?;
    let end = to.clone();
    thread(move || {
        // (an error: the wait below gives it)
        let _ = watch.wait();
        let _ = end.send(Event::Ended);
    })?;
    if let Some(stdin) = child.stdin.take()
        && !input.is_empty()
    {
        let to = to.clone();
        thread(move || write_pipe(stdin, &input, &to))?;
        *pipes += 1;
    }
    if let Some(pipe) = child.stdout.take() {
        let to = to.clone();
        thread(move || read_pipe(pipe, 0, &to))?;
        *pipes += 1;
    }
    if let Some(pipe) = child.stderr.take() {
        let to = to.clone();
        thread(move || read_pipe(pipe, 1, &to))?;
        *pipes += 1;
    }
    Ok(())
}

/// The child of a blocking run.
struct Run {
    child: Child,
    kill_signal: i32,
    killed: bool,
    /// The signal that ended it on Windows.
    sent: Option<i32>,
    trouble: Option<Trouble>,
}

impl Run {
    /// Ends the child, once. Its status is not taken before the end of [`run`], so its id is still its
    /// own.
    fn stop(&mut self, why: Trouble) {
        if self.killed {
            return;
        }
        self.killed = true;
        self.trouble = Some(why);
        // (it ended by itself just now: nothing to send, and its own status counts)
        if cfg!(windows) && matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        match kill(&mut self.child, self.kill_signal) {
            Ok(()) => self.sent = Some(self.kill_signal),
            // node: a signal that the system does not have must not leave the child running.
            Err(e) if e.kind() != ErrorKind::NotFound => {
                if kill(&mut self.child, SIGKILL).is_ok() {
                    self.sent = Some(SIGKILL);
                }
            }
            Err(_) => {}
        }
    }
}
