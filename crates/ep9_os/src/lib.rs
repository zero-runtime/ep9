//! The system calls that `ep9_rt` needs and std does not have: terminals, reads and writes of the standard
//! streams that never block the loop, the facts of `node:os` and `process`, the pipes of a child process,
//! random bytes, and the calls of `node:fs` on files and folders. (Signals, the start of a child and the time zone are in `ep9_platform`.)
//!
//! ```text
//!  ep9_rt (forbids unsafe code)
//!    └─ ep9_os: safe functions ─► unix.rs     libc         (Linux, macOS)
//!                              ─► windows.rs  windows-sys
//!         linux.rs   the files of /proc and /sys (no unsafe)
//!         pipe       the ends of the pipes of a child: reads and writes that another thread can end
//!                    (pipe::Bell), a write that never waits      poll, eventfd; overlapped, CancelIoEx
//!         random     random::fill                      getrandom, getentropy, BCryptGenRandom
//!         socket     sockets before their connect, options, a write that asks no reactor; the name service
//!                                                      libc; WinSock
//!         dns        the name servers of the system    dns_configuration_copy; GetAdaptersAddresses
//!         files      access, statfs, a clone, rename, chmod ..       libc::syscall on Linux, libc,
//!         folder     an open folder: names, files and removals   windows-sys
//!                    in it, never by a path
//!         watch      what changes in files and folders      inotify; kqueue and FSEvents (loaded at the first
//!                                                      folder); ReadDirectoryChangesW
//! ```
//!
//! The rules of this crate: unsafe blocks only in `unix.rs`, `windows.rs`, `random.rs` and the files of
//! `pipe`, `socket`, `dns`, `files`, `folder` and `watch` (rt-guards.mjs OSCRATE), each with the reason why it is sound; an error is the `std::io::Error` of the system (the caller gives it node's name); no
//! function knows about JS; what changes is in a value that the caller keeps ([`TtyModes`], [`Input`],
//! [`Output`]), and a static is only a fact of the process that is written once. The behaviour is that of
//! libuv 1.52.1, which node 24.22.1 has.
#![deny(unsafe_code)]

pub mod dns;
pub mod files;
pub mod folder;
#[cfg(target_os = "linux")]
mod linux;
#[allow(unsafe_code)]
pub mod pipe;
#[allow(unsafe_code)]
pub mod random;
pub mod socket;
#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "windows.rs"]
mod sys;
#[allow(unsafe_code)]
pub mod watch;

use std::io;
use std::net::IpAddr;
use std::path::Path;

pub use sys::Gate;

/// What an open file number is (libuv's `uv_guess_handle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdKind {
    Tty,
    /// A file, or a device that is no terminal (`/dev/null`, `NUL`).
    File,
    /// A pipe, or a local socket (the pipes of node's `child_process` are such ones).
    Pipe,
    Tcp,
    Udp,
    /// Closed, or something else.
    Unknown,
}

/// The kind of `fd`. On Windows only 0 to 2 (the standard handles) have one.
pub fn fd_kind(fd: i32) -> FdKind {
    sys::fd_kind(fd)
}

/// The columns and the rows of the terminal `fd`.
pub fn window_size(fd: i32) -> io::Result<(u32, u32)> {
    sys::window_size(fd)
}

/// The mode of a terminal that a program reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtyMode {
    /// Lines, echo, Ctrl+C is a signal: as it was before the first other mode.
    Normal,
    /// Each key at once, no echo, no signals. The output keeps its line ends.
    Raw,
    /// As `Raw`, and the output is raw too (not on Windows).
    Io,
}

/// The terminals whose mode [`TtyModes::set`] changed: their mode before.
#[derive(Default)]
pub struct TtyModes(sys::TtyModes);

impl TtyModes {
    /// Sets the mode of the terminal `fd`. The end of the process puts the first one back ([`reset_ttys`]).
    pub fn set(&mut self, fd: i32, mode: TtyMode) -> io::Result<()> {
        self.0.set(fd, mode)
    }
}

/// Puts back the mode that the terminal had before the first change of a mode. The end of the runtime calls
/// it; the normal end of the process does it too (`atexit`), and [`exit_now`].
pub fn reset_ttys() {
    sys::reset_ttys();
}

/// A terminal gets the escape sequences of colors and of the cursor (Windows: the console has to be asked).
pub fn prepare_terminal(fd: i32) {
    sys::prepare_terminal(fd);
}

/// One reader of a file: what its last read left (a part of a character of the Windows console).
#[derive(Default)]
pub struct Input(sys::Input);

impl Input {
    /// Reads what is there into `buf`; waits if nothing is there (after [`Gate::wait`] something is). 0: the
    /// end.
    pub fn read(&mut self, fd: i32, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(fd, buf)
    }
}

/// The writes to one file: what is known about it from one write to the next (macOS: how much a pipe takes;
/// Windows: the first bytes of a character for the console).
#[derive(Default)]
pub struct Output(sys::Output);

impl Output {
    /// Writes all of `bytes` and waits for the reader if it has to.
    pub fn write_all(&mut self, fd: i32, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(fd, bytes)
    }

    /// Writes what the pipe or the socket `fd` takes now and gives the count of bytes (0: it is full, or it
    /// can never take so many at once): as libuv's `uv_try_write`, which never waits for the reader. On
    /// Windows it writes all and waits (as node's pipes do there).
    pub fn write_now(&mut self, fd: i32, bytes: &[u8]) -> io::Result<usize> {
        self.0.write_now(fd, bytes)
    }

    /// Writes a part of `bytes` to the pipe or the socket `fd` and gives its count of bytes. Waits until the
    /// reader has taken something, not until it has taken all of a large chunk. `bytes` is not empty.
    pub fn write_some(&mut self, fd: i32, bytes: &[u8]) -> io::Result<usize> {
        self.0.write_some(fd, bytes)
    }
}

/// The count of bytes at the end of `bytes` that are the start of a character of UTF-8 whose rest can still
/// come: 0 to 3.
#[cfg(any(windows, test))]
fn unfinished(bytes: &[u8]) -> usize {
    (1..=3.min(bytes.len()))
        .find(|n| {
            let end = bytes.get(bytes.len() - n..).unwrap_or_default();
            std::str::from_utf8(end).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        })
        .unwrap_or(0)
}

/// Ends the write side of the local socket `fd`: its reader gets the end of the data. A pipe has no such
/// call: its reader gets the end when the process ends (and libuv reports no error for it).
pub fn shutdown_write(fd: i32) {
    sys::shutdown_write(fd);
}

/// How a [`Gate::wait`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Something to read (also: the end, or an error that the read gives).
    Ready,
    /// [`Gate::cancel`] was called.
    Cancelled,
}

/// The names of the system (`uname`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uname {
    pub sysname: String,
    pub release: String,
    pub version: String,
    pub machine: String,
}

pub fn uname() -> io::Result<Uname> {
    sys::uname()
}

pub fn hostname() -> io::Result<String> {
    sys::hostname()
}

/// The seconds since the start of the system.
pub fn uptime() -> io::Result<f64> {
    sys::uptime()
}

/// The load of the last 1, 5 and 15 minutes (Windows has none: zeros).
pub fn load_average() -> [f64; 3] {
    sys::load_average()
}

/// The bytes of memory of the system. 0: not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total: u64,
    pub free: u64,
    /// What this process can still get.
    pub available: u64,
    /// The limit of this process (a container, `ulimit -v`); `u64::MAX`: a container with no limit.
    pub constrained: u64,
}

pub fn memory() -> Memory {
    sys::memory()
}

/// The bytes of this process that are in memory.
pub fn resident_memory() -> io::Result<u64> {
    sys::resident_memory()
}

/// One logical CPU. The times are ms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    pub model: String,
    pub speed_mhz: f64,
    pub user: f64,
    pub nice: f64,
    pub sys: f64,
    pub idle: f64,
    pub irq: f64,
}

pub fn cpus() -> io::Result<Vec<Cpu>> {
    sys::cpus()
}

/// One address of a network interface that is up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub address: IpAddr,
    pub netmask: IpAddr,
    pub mac: [u8; 6],
    pub internal: bool,
    /// The scope id of an IPv6 address.
    pub scope: Option<u32>,
}

pub fn interfaces() -> io::Result<Vec<Interface>> {
    sys::interfaces()
}

/// The entry of a user in the user database. On Windows the ids are -1 and there is no shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct User {
    pub uid: i64,
    pub gid: i64,
    pub name: Vec<u8>,
    pub home: Vec<u8>,
    pub shell: Option<Vec<u8>>,
}

/// The user of this process.
pub fn user() -> io::Result<User> {
    sys::user()
}

/// The nice value of the process `pid` (0: this one).
pub fn priority(pid: i32) -> io::Result<i32> {
    sys::priority(pid)
}

pub fn set_priority(pid: i32, priority: i32) -> io::Result<()> {
    sys::set_priority(pid, priority)
}

/// The time and the counts that this process used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub user_us: u64,
    pub system_us: u64,
    pub max_rss_kib: u64,
    pub shared_memory: u64,
    pub unshared_data: u64,
    pub unshared_stack: u64,
    pub minor_faults: u64,
    pub major_faults: u64,
    pub swaps: u64,
    pub fs_reads: u64,
    pub fs_writes: u64,
    pub ipc_sent: u64,
    pub ipc_received: u64,
    pub signals: u64,
    pub voluntary_switches: u64,
    pub involuntary_switches: u64,
}

pub fn usage() -> io::Result<Usage> {
    sys::usage()
}

/// The user and system time (us) of the calling thread.
pub fn thread_time() -> io::Result<(u64, u64)> {
    sys::thread_time()
}

/// Sets the file mode mask of the process and gives the old one; `None` only reads it.
pub fn umask(mask: Option<u32>) -> u32 {
    sys::umask(mask)
}

/// The process that started this one.
pub fn parent_pid() -> i64 {
    sys::parent_pid()
}

/// The files of the libraries that are loaded now.
pub fn shared_objects() -> Vec<String> {
    sys::shared_objects()
}

/// The version of glibc at run time. `None`: another C library.
pub fn glibc_version() -> Option<String> {
    sys::glibc_version()
}

/// A limit of this process: its name in node's report, the soft and the hard value (`None`: no limit).
pub type Limit = (&'static str, Option<u64>, Option<u64>);

/// The limits that `ulimit` shows (Windows has none).
pub fn limits() -> Vec<Limit> {
    sys::limits()
}

/// Shows `title` as the name of the process, where the system has a call for it: Linux (`ps -o comm`) and
/// the title of a Windows console.
pub fn set_title(title: &str) {
    sys::set_title(title);
}

/// Sets the current directory of the process.
pub fn set_current_dir(dir: &Path) -> io::Result<()> {
    sys::set_current_dir(dir)
}

/// Big blocks that `free` gets go back to the system also when the program has many threads. glibc keeps
/// them in the arena of each thread otherwise (about 9 MiB per worker of ep9_rt).
pub fn return_big_blocks() {
    sys::return_big_blocks();
}

/// Ends the process now with `status`: no destructor and no exit handler runs, and no other thread can
/// hold it up (Windows waits for the locks of a normal exit). A terminal gets its first mode back. The caller
/// has flushed its own output.
pub fn exit_now(status: i32) -> ! {
    sys::exit_now(status)
}

/// Calls of the user and group ids (Linux and macOS).
#[cfg(unix)]
pub mod ids {
    pub use super::sys::{
        Id, effective_gid, effective_uid, gid, groups, init_groups, set_effective_gid,
        set_effective_uid, set_gid, set_groups, set_uid, uid,
    };
}

#[cfg(test)]
mod tests;
