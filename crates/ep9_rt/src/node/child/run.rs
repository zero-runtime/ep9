//! The start of a child process from node's options, and the blocking form (`spawnSync`). Plain Rust, no
//! JS value.
//!
//! ```text
//!  Options ─► spawn(): the program (Windows: windows.rs), arguments, environment, folder, descriptors
//!                      ─► ep9_platform::child, which says what the child gets
//!  run(options, limits)
//!    what stdin takes at once is written here; then a thread for its rest, one for each output pipe
//!    and one for the end of the child ─► a channel
//!    this thread: gathers the output until the child has ended and its pipes are closed
//!      the time is over      ─► ETIMEDOUT ┐ the signal goes to the child, the pipes close, and only the
//!      too many bytes came   ─► ENOBUFS   ┘ end of the child is waited for
//!      (the thread that read them sends the signal: a child that is almost done ends before this one wakes)
//! ```
//!
//! No child writes on after the signal, as node closes the pipes with it ([`Pipes`]). A child that
//! ignores the signal would keep the caller until its own end, and one that is almost done would end
//! by itself with too many bytes read. A process that the child has left behind can hold the pipes for
//! ever; no thread and no descriptor stays for it.

use std::io::{Error, ErrorKind, Result};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ep9_os::pipe::{Bell, PipeReader, PipeWriter};
use ep9_platform::child::{self, Child, End as PipeEnd, Slot, Started, Watch};

use crate::cli::CHILD_ENV;

#[cfg(windows)]
use super::windows;

/// The bytes of one read of a pipe (as node).
pub(super) const READ: usize = 1 << 16;

/// The stack of a thread that only copies bytes.
const STACK: usize = 128 << 10;

/// What node's `spawn` and `spawnSync` have after the checks of `child/api.rs`.
pub(super) struct Options {
    pub(super) file: String,
    /// With the name of the program first (`argv0`).
    pub(super) args: Vec<String>,
    /// The folder of the child (absolute). `None`: that of this process.
    pub(super) cwd: Option<String>,
    /// The folder where a relative program name starts on Windows.
    #[cfg_attr(not(windows), expect(dead_code, reason = "the search of Windows"))]
    pub(super) search_cwd: String,
    /// `NAME=value`, in the order of the object.
    pub(super) env: Vec<String>,
    /// The descriptors of the child from 0 on.
    pub(super) stdio: Vec<Slot>,
    pub(super) detached: bool,
    #[cfg_attr(not(windows), expect(dead_code, reason = "a flag of Windows"))]
    pub(super) hide: bool,
    #[cfg_attr(not(windows), expect(dead_code, reason = "a flag of Windows"))]
    pub(super) verbatim: bool,
    pub(super) uid: Option<u32>,
    pub(super) gid: Option<u32>,
}

/// Each child gets [`CHILD_ENV`]: with it a program of ep9 takes node's command line, as the callers of
/// `process.execPath` write it, also if a shell stands between the two.
fn mark(env: &mut Vec<String>) {
    let mark = format!("{CHILD_ENV}=1");
    if !env.contains(&mark) {
        env.push(mark);
    }
}

/// Starts the child.
#[cfg(unix)]
pub(super) fn spawn(mut o: Options) -> Result<Started> {
    mark(&mut o.env);
    let program = child::Program {
        file: o.file,
        args: o.args,
        env: o.env,
        cwd: o.cwd,
        session: o.detached,
        uid: o.uid,
        gid: o.gid,
    };
    child::start(program, o.stdio)
}

/// Starts the child.
#[cfg(windows)]
pub(super) fn spawn(mut options: Options) -> Result<Started> {
    mark(&mut options.env);
    if windows::is_batch(&options.file) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    let program = program(&options)?;
    child::start(program, options.stdio)
}

#[cfg(windows)]
fn program(o: &Options) -> Result<child::Program> {
    if o.uid.is_some() || o.gid.is_some() {
        return Err(Error::from(ErrorKind::Unsupported));
    }
    let mut env: Vec<(&str, String)> = Vec::with_capacity(o.env.len());
    for pair in &o.env {
        env.push(windows::split_pair(pair).ok_or(ErrorKind::InvalidInput)?);
    }
    for name in windows::REQUIRED_ENV {
        if !env.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
            && let Ok(value) = std::env::var(name)
        {
            env.push((name, value));
        }
    }
    let path = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH"));
    let places = windows::Places {
        cwd: o.cwd.as_deref().unwrap_or(&o.search_cwd),
        path: path.map_or("", |(_, v)| v),
        cwd_first: std::env::var_os("NoDefaultCurrentDirectoryInExePath").is_none(),
    };
    let is_file = &mut |p: &str| std::fs::metadata(p).is_ok_and(|m| !m.is_dir());
    let Some(file) = windows::search(&o.file, &places, is_file) else {
        return Err(Error::from(ErrorKind::NotFound));
    };
    // (the system takes `x.bat\y\..` for x.bat, so the name of the file that starts counts too)
    if std::path::absolute(&file).is_ok_and(|p| windows::is_batch(&p.to_string_lossy())) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    let quote = |arg: &String| match o.verbatim {
        true => arg.clone(),
        false => windows::quote(arg),
    };
    Ok(child::Program {
        file,
        line: o.args.iter().map(quote).collect::<Vec<String>>().join(" "),
        env: env.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        cwd: o.cwd.clone(),
        flags: flags(o),
        hide: o.hide,
    })
}

#[cfg(windows)]
fn flags(o: &Options) -> u32 {
    let shares = |s: &Slot| matches!(s, Slot::Inherit | Slot::File(_));
    windows::creation_flags(o.detached, o.hide, o.stdio.iter().any(shares))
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
const ENDS: [i32; 5] = [0, 2, 3, SIGKILL, 15];

/// Sends `signal` to a child whose status nobody took yet. Windows: SIGINT, SIGQUIT, SIGKILL and
/// SIGTERM end it, 0 only asks, and another one is ENOSYS (libuv).
pub(super) fn kill(child: &mut Child, signal: i32) -> Result<()> {
    if cfg!(windows) && !ENDS.contains(&signal) {
        return Err(Error::from(ErrorKind::Unsupported));
    }
    child.kill(signal)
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
    /// The bytes of the descriptors from 1 on; `None`: that one is no pipe.
    pub(super) output: Vec<Option<Vec<u8>>>,
    pub(super) trouble: Option<Trouble>,
}

enum Event {
    /// Bytes of a descriptor: 0 is stdout.
    Data(usize, Vec<u8>),
    /// The bytes before it were too many: the child has its signal, and this pipe is closed.
    Full,
    /// A pipe is closed.
    Closed(Result<()>),
    Ended,
}

/// What the threads of the pipes have in common.
struct Pipes {
    /// The most bytes of all output pipes together.
    max: Option<f64>,
    total: AtomicU64,
    /// The child has its signal: each thread closes its pipe. The bell tells them.
    shut: AtomicBool,
    bell: Bell,
    run: Mutex<Run>,
}

impl Pipes {
    fn run(&self) -> MutexGuard<'_, Run> {
        self.run.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the child and the threads of its pipes; true: nobody did it before.
    fn stop(&self, why: Trouble) -> bool {
        let first = self.run().stop(why);
        self.shut();
        first
    }

    /// Whether these `n` bytes pass the limit.
    fn full(&self, n: usize) -> bool {
        let total = self.total.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        self.max.is_some_and(|max| max > 0.0 && total as f64 > max)
    }

    fn is_shut(&self) -> bool {
        self.shut.load(Ordering::Acquire)
    }

    fn shut(&self) {
        self.shut.store(true, Ordering::Release);
        self.bell.ring();
    }
}

fn read_pipe(mut pipe: PipeReader, i: usize, all: &Pipes, to: &Sender<Event>) {
    let end = loop {
        let mut bytes = vec![0; READ];
        let n = match pipe.read(&mut bytes, &all.bell) {
            Ok(Some(0)) => break Ok(()),
            _ if all.is_shut() => break Ok(()),
            Ok(Some(n)) => n,
            Ok(None) => continue,
            Err(e) => break Err(e),
        };
        bytes.truncate(n);
        // (the signal goes out while the pipe is open: a closed one would end the child in another way)
        let full = all.full(n);
        if full {
            all.stop(Trouble::TooMuchOutput);
        }
        // (an error: nobody waits any more)
        if to.send(Event::Data(i, bytes)).is_err() {
            return;
        }
        if full {
            drop(pipe);
            let _ = to.send(Event::Full);
            return;
        }
    };
    // (first the pipe, so the child sees it closed before the caller goes on)
    drop(pipe);
    let _ = to.send(Event::Closed(end));
}

/// Writes the rest of a [`PipeWriter::start`].
fn write_pipe(mut pipe: PipeWriter, all: &Pipes, to: &Sender<Event>) {
    let end = loop {
        match pipe.finish(&all.bell) {
            Ok(Some(())) => break Ok(()),
            Ok(None) if all.is_shut() => break Ok(()),
            Ok(None) => {}
            Err(e) => break Err(e),
        }
    };
    drop(pipe);
    let _ = to.send(Event::Closed(end));
}

/// How often a blocking run asks if the isolate must stop.
const LOOK: Duration = Duration::from_millis(20);

/// Runs a child to its end. `input` goes to its stdin if that is a pipe. An `Err`: it did not start.
/// `stop` true: the isolate must stop. Then the child is killed, and nobody reads the result.
pub(super) fn run(
    options: Options,
    input: Vec<u8>,
    limits: &Limits,
    mut stop: impl FnMut() -> bool,
) -> Result<Ran> {
    let bell = Bell::new()?;
    let Started { child, pipes: ends } = spawn(options)?;
    let all = Arc::new(Pipes {
        max: limits.max_buffer,
        total: AtomicU64::new(0),
        shut: AtomicBool::new(false),
        bell,
        run: Mutex::new(Run {
            child,
            kill_signal: limits.kill_signal,
            killed: false,
            sent: None,
            trouble: None,
        }),
    });
    let (to, events) = channel::<Event>();
    let pipes = ends.iter().skip(1);
    let mut output: Vec<Option<Vec<u8>>> = pipes.map(|p| p.is_some().then(Vec::new)).collect();
    let mut pipes = 0;
    let started = start_threads(ends, input, &all, &to, &mut pipes);
    drop(to);
    // The first error of a pipe counts only if nothing else went wrong.
    let mut pipe_error = None;
    let mut ended = false;
    // The child has its signal, and this thread has all bytes that count.
    let mut cut = false;
    if let Err(e) = started {
        cut |= all.stop(Trouble::System(e));
        ended = true;
    }
    // (a time that is too large for the clock is no limit)
    let mut now = Instant::now();
    let mut deadline = limits.timeout.and_then(|t| now.checked_add(t));
    let mut look = now + LOOK;
    let mut stopped = false;
    while !(ended && (pipes == 0 || cut)) {
        // (the clock counts also while bytes come without an end)
        if deadline.is_some_and(|at| now >= at) {
            deadline = None;
            cut |= all.stop(Trouble::TimedOut);
        }
        if now >= look {
            look = now + LOOK;
            if !stopped && stop() {
                (stopped, cut) = (true, true);
                // (an error: it has ended)
                let _ = all.run().child.kill(SIGKILL);
                all.shut();
            }
        }
        let until = deadline.map_or(look, |at| at.min(look));
        let event = events.recv_timeout(until.saturating_duration_since(now));
        now = Instant::now();
        match event {
            Ok(Event::Data(i, bytes)) => {
                // (after a stop the pipes do not count, as node closes them)
                if cut {
                    continue;
                }
                if let Some(Some(out)) = output.get_mut(i) {
                    out.extend_from_slice(&bytes);
                }
            }
            Ok(Event::Full) => {
                pipes -= 1;
                cut = true;
            }
            Ok(Event::Closed(end)) => {
                pipes -= 1;
                if let Err(e) = end
                    && !cut
                {
                    pipe_error.get_or_insert(e);
                }
            }
            Ok(Event::Ended) => ended = true,
            Err(RecvTimeoutError::Timeout) => {}
            // Each thread sends its last event, so this is the end of all of them.
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // (the wait comes without the lock, which a reader needs for its signal)
    let watch = all.run().child.watch();
    let _ = watch.and_then(Watch::wait);
    let mut run = all.run();
    let status = run.child.wait()?;
    let trouble = run.trouble.take();
    Ok(Ran {
        pid: run.child.id(),
        end: end_of(status, run.sent),
        output,
        trouble: trouble.or(pipe_error.map(Trouble::System)),
    })
}

/// The threads of a blocking run; `pipes` counts those that will send [`Event::Closed`] or
/// [`Event::Full`].
fn start_threads(
    ends: Vec<Option<PipeEnd>>,
    input: Vec<u8>,
    all: &Arc<Pipes>,
    to: &Sender<Event>,
    pipes: &mut usize,
) -> Result<()> {
    let watch = all.run().child.watch()?;
    let end = to.clone();
    thread(move || {
        // (an error: the wait below gives it)
        let _ = watch.wait();
        let _ = end.send(Event::Ended);
    })?;
    let mut ends = ends.into_iter();
    let stdin = ends.next().flatten();
    if let Some(stdin) = stdin.filter(|_| !input.is_empty()) {
        let mut pipe = PipeWriter::new(stdin)?;
        match pipe.start(input) {
            Ok(true) => {}
            Ok(false) => {
                let (all, to) = (Arc::clone(all), to.clone());
                thread(move || write_pipe(pipe, &all, &to))?;
                *pipes += 1;
            }
            Err(e) => {
                let _ = to.send(Event::Closed(Err(e)));
                *pipes += 1;
            }
        }
    }
    for (i, pipe) in ends.enumerate() {
        let Some(pipe) = pipe else { continue };
        let pipe = PipeReader::new(pipe)?;
        let (all, to) = (Arc::clone(all), to.clone());
        thread(move || read_pipe(pipe, i, &all, &to))?;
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
    /// Ends the child, once; true: this call did it. Its status is not taken before the end of [`run`], so
    /// its id is still its own.
    fn stop(&mut self, why: Trouble) -> bool {
        if self.killed {
            return false;
        }
        self.killed = true;
        self.trouble = Some(why);
        // (it ended by itself just now: nothing to send, and its own status counts)
        if cfg!(windows) && matches!(self.child.try_end(), Ok(Some(_))) {
            return true;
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
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn options(file: &str, args: &[&str], stdout: Slot) -> Options {
        Options {
            file: file.into(),
            args: args.iter().map(|a| String::from(*a)).collect(),
            cwd: None,
            search_cwd: String::new(),
            env: vec!["PATH=/bin:/usr/bin".into()],
            stdio: vec![Slot::Null, stdout, Slot::Pipe],
            detached: false,
            hide: false,
            verbatim: false,
            uid: None,
            gid: None,
        }
    }

    /// Any stream that this process gives away keeps the child in our console; and libuv's names of the 2
    /// errors of a pipe with no reader.
    #[cfg(windows)]
    #[test]
    fn streams_and_errors_of_windows() {
        let hidden = |slot| {
            flags(&Options {
                hide: true,
                ..options("x", &[], slot)
            })
        };
        assert_eq!(hidden(Slot::Pipe), 0x0800_0000);
        assert_eq!(hidden(Slot::Inherit), 0);
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(hidden(Slot::File(file)), 0);
        for (number, name) in [(109, "EOF"), (232, "EPIPE")] {
            let e = Error::from_raw_os_error(number);
            assert_eq!(super::super::uv_of(&e).0, name);
        }
    }

    /// A child that ends soon after the byte that is too much ends by the signal, also if the calling
    /// thread is busy: here it sleeps in its first look until the child would have ended by itself.
    #[cfg(unix)]
    #[test]
    fn too_much_output_ends_the_child_at_once() {
        let script = "sleep 0.2; echo 12345; exec sleep 0.3";
        let options = options("/bin/sh", &["sh", "-c", script], Slot::Pipe);
        let limits = Limits {
            timeout: None,
            max_buffer: Some(3.0),
            kill_signal: 15,
        };
        let mut looks = 0;
        let ran = run(options, Vec::new(), &limits, || {
            looks += 1;
            if looks == 1 {
                std::thread::sleep(Duration::from_millis(1500));
            }
            false
        });
        let ran = ran.unwrap();
        assert_eq!(ran.end, End::Signal(15));
        assert!(matches!(ran.trouble, Some(Trouble::TooMuchOutput)));
        assert_eq!(ran.output, [Some(b"12345\n".to_vec()), Some(Vec::new())]);
    }
}
