//! Profiler records of generated code for Linux `perf` (H24-Q2; H38 item I2b): the perf map
//! and the jitdump file. The writers only write bytes; they read no VM state and pick no
//! switch. The caller (the code registry, H14) names each code object and gives its bytes.
//!
//! ```text
//!   perf map    <dir>/perf-<pid>.map    one text line per code object: "<start hex> <len hex> <name>\n"
//!                                        perf report reads it to name samples (no code bytes)
//!   jitdump     <dir>/jit-<pid>.dump    a 40-byte header, then records: CODE_LOAD (header, name,
//!                                        code bytes), DEBUG_INFO (just before the CODE_LOAD of
//!                                        its code), CODE_CLOSE (last); `perf inject --jit`
//!                                        turns each CODE_LOAD into an ELF image, so samples
//!                                        get the code too
//! ```
//!
//! - **Format.** The perf jitdump form, version 1, in host byte order: the header (`magic`
//!   0x4A695444, `version`, `total_size` 40, `elf_mach`, a pad word, `pid`, `timestamp`,
//!   `flags`), then records with a 16-byte prefix (`id`, `total_size`, `timestamp`). A
//!   CODE_LOAD record holds `pid`, `tid`, `vma`, `code_addr`, `code_size`, `code_index`, the
//!   name with a NUL, then the code bytes (they end the record). V8 writes the same structs
//!   (`src/diagnostics/perf-jit.cc`, `PerfJitHeader`, `PerfJitCodeLoad`).
//! - **Clock.** Record time stamps are `CLOCK_MONOTONIC` in ns (flags 0: no arch time stamps),
//!   so record with `perf record -k mono`.
//! - **The marker map.** On Linux `JitDumpFile::create_in` (unix) maps the first page of the dump
//!   file `PROT_READ | PROT_EXEC`, `MAP_PRIVATE`, and keeps it until drop: `perf record` sees
//!   the file only through that executable mmap record. The page is never written and never
//!   run, so it keeps W^X. macOS gets no marker (a sampler there finds the file by its open).
//! - **Names.** A name is one line and one C string, so `\n`, `\r` and NUL become `?`. A perf
//!   map name of fewer than 3 bytes gets the prefix `jit:` (`f` is written `jit:f`): perf skips
//!   a map line whose name has 2 bytes or less (`tools/perf/util/symbol.c`,
//!   `dso__load_perf_map`). Jitdump names are written as they are.
//! - **One writer per file.** Each file is per process (the pid is in its name). `create_in`
//!   makes a new file (`O_CREAT | O_EXCL`, mode 0600 on unix) and fails with `AlreadyExists`
//!   if anything is at the path: a second writer in the process, a file left by an older
//!   process with the same pid, or a link. So a process keeps one writer of each kind and
//!   shares it between isolates behind a lock; removing an old file is the caller's choice.
//! - **One write per record.** Each record is one `write_all` of the whole record, with no
//!   buffer, so a crash loses no record that was written before it. The DEBUG_INFO and the
//!   CODE_LOAD of one code object are one `write_all` too (`code_load_with_debug`): perf gives
//!   the last DEBUG_INFO to the next CODE_LOAD whatever its address, so nothing may come
//!   between them. A write that fails (for example out of disk space after part of a record)
//!   stops the writer: every later call fails and writes nothing, so the file ends with at most
//!   one short record, which perf drops.
//! - **Not built.** CODE_MOVE (T1 code never moves, H38 D6) and UNWINDING_INFO (ep9 code
//!   keeps frame pointers, H24); the switch that turns the writers on (H24-Q2: a runtime
//!   flag, outside this crate).

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The jitdump magic word (`'JiTD'`), written in host byte order.
pub const JITDUMP_MAGIC: u32 = 0x4A69_5444;
/// The jitdump format version.
pub const JITDUMP_VERSION: u32 = 1;
/// The bytes of the jitdump file header.
pub const JITDUMP_HEADER_SIZE: u32 = 40;
/// The bytes of a record prefix (`id`, `total_size`, `timestamp`).
pub const RECORD_PREFIX_SIZE: u32 = 16;
/// The bytes of a CODE_LOAD record before its name.
pub const CODE_LOAD_FIXED_SIZE: u32 = RECORD_PREFIX_SIZE + 40;
/// The bytes of a DEBUG_INFO record before its entries.
pub const DEBUG_INFO_FIXED_SIZE: u32 = RECORD_PREFIX_SIZE + 16;

/// `EM_X86_64`: the ELF machine of x86-64.
pub const EM_X86_64: u32 = 62;
/// `EM_AARCH64`: the ELF machine of aarch64.
pub const EM_AARCH64: u32 = 183;

/// The record ids of the jitdump format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RecordId {
    /// A code object: name and bytes.
    CodeLoad = 0,
    /// Code that moved (not written by ep9).
    CodeMove = 1,
    /// Source lines of the code object of the next CODE_LOAD.
    DebugInfo = 2,
    /// The end of the file.
    CodeClose = 3,
    /// Unwind tables of a code object (not written by ep9).
    UnwindingInfo = 4,
}

/// The ELF machine of this target, or `None` where ep9 makes no code.
pub const fn host_elf_mach() -> Option<u32> {
    if cfg!(target_arch = "x86_64") {
        Some(EM_X86_64)
    } else if cfg!(target_arch = "aarch64") {
        Some(EM_AARCH64)
    } else {
        None
    }
}

/// `name` with `\n`, `\r` and NUL as `?`: one perf map line, one C string.
pub fn clean_name(name: &str) -> Cow<'_, str> {
    if name.contains(['\n', '\r', '\0']) {
        Cow::Owned(name.replace(['\n', '\r', '\0'], "?"))
    } else {
        Cow::Borrowed(name)
    }
}

fn too_big(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{what} is too large"))
}

// ---------------------------------------------------------------------------------------------
// perf map

/// The path of the perf map of process `pid` in `dir` (`perf` reads `/tmp/perf-<pid>.map`).
pub fn perf_map_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("perf-{pid}.map"))
}

/// The prefix of a perf map name of fewer than 3 bytes (perf skips such a line).
pub const SHORT_NAME_PREFIX: &str = "jit:";

/// The perf map line of one code object: start and length in lower-case hex, no `0x`. A name
/// of fewer than 3 bytes (after [`clean_name`]) gets the prefix [`SHORT_NAME_PREFIX`].
pub fn perf_map_line(start: usize, len: usize, name: &str) -> String {
    let name = clean_name(name);
    let short = if name.len() < 3 {
        SHORT_NAME_PREFIX
    } else {
        ""
    };
    format!("{start:x} {len:x} {short}{name}\n")
}

/// The error of a call on a writer that an earlier write failure stopped.
fn stopped() -> io::Error {
    io::Error::other("an earlier write failed: the writer is stopped")
}

/// `out.write_all(b)`, or nothing if `failed`; a failure sets `failed`.
fn write_record<W: Write>(out: &mut W, failed: &mut bool, b: &[u8]) -> io::Result<()> {
    if *failed {
        return Err(stopped());
    }
    out.write_all(b).inspect_err(|_| *failed = true)
}

/// A perf map writer: one line per code object. A failed write stops it (module doc).
#[derive(Debug)]
pub struct PerfMap<W: Write> {
    out: W,
    failed: bool,
}

impl<W: Write> PerfMap<W> {
    /// A writer into `out` (the file is empty; a perf map has no header).
    pub fn new(out: W) -> PerfMap<W> {
        PerfMap { out, failed: false }
    }

    /// Writes the line of one code object in one `write_all`. After a failed write, every
    /// call fails and writes nothing.
    pub fn code(&mut self, start: usize, len: usize, name: &str) -> io::Result<()> {
        let line = perf_map_line(start, len, name);
        write_record(&mut self.out, &mut self.failed, line.as_bytes())
    }

    /// The output.
    pub fn into_inner(self) -> W {
        self.out
    }
}

impl PerfMap<File> {
    /// Creates the new file `<dir>/perf-<pid of this process>.map`, mode 0600 on unix.
    /// `AlreadyExists` if anything is at the path (a file, a link): no file is opened through
    /// it or changed. (`perf report` reads `/tmp/perf-<pid>.map`.)
    pub fn create_in(dir: &Path) -> io::Result<PerfMap<File>> {
        let path = perf_map_path(dir, std::process::id());
        Ok(PerfMap::new(create(&path, false)?))
    }
}

/// Opens `path` for writing (and reading, if `read`: a file `mmap` with `PROT_READ` needs a
/// readable descriptor): a new file only (`O_CREAT | O_EXCL`: `AlreadyExists` if anything,
/// a link too, is at the path); on unix mode 0600 and no link follow.
fn create(path: &Path, read: bool) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(read).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    o.open(path)
}

// ---------------------------------------------------------------------------------------------
// jitdump

/// The path of the jitdump file of process `pid` in `dir` (`perf inject --jit` looks for
/// `jit-<pid>.dump`).
pub fn jitdump_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("jit-{pid}.dump"))
}

/// The fields of the jitdump file header that the writer does not fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DumpHeader {
    /// The ELF machine of the code ([`EM_X86_64`], [`EM_AARCH64`]).
    pub elf_mach: u32,
    /// The process id.
    pub pid: u32,
    /// The time the file was made (the record clock, ns).
    pub timestamp: u64,
}

/// One code object for a CODE_LOAD record.
#[derive(Clone, Copy, Debug)]
pub struct CodeLoad<'a> {
    /// The record time (ns).
    pub timestamp: u64,
    /// The thread that made the code.
    pub tid: u32,
    /// The address of code byte 0 (the record's `vma` and `code_addr`).
    pub addr: u64,
    /// The code bytes.
    pub code: &'a [u8],
    /// The symbol name.
    pub name: &'a str,
}

/// One line entry of a DEBUG_INFO record.
#[derive(Clone, Copy, Debug)]
pub struct DebugEntry<'a> {
    /// The code address of the entry.
    pub addr: u64,
    /// The source line (1-based).
    pub line: u32,
    /// The discriminator (perf: the column).
    pub discrim: u32,
    /// The source file name.
    pub file: &'a str,
}

/// A jitdump writer. [`JitDump::new`] writes the header; each record is one `write_all`. A
/// failed write stops it (module doc).
#[derive(Debug)]
pub struct JitDump<W: Write> {
    out: W,
    pid: u32,
    next_index: u64,
    failed: bool,
}

fn prefix(b: &mut Vec<u8>, id: RecordId, size: u32, timestamp: u64) {
    b.extend_from_slice(&(id as u32).to_ne_bytes());
    b.extend_from_slice(&size.to_ne_bytes());
    b.extend_from_slice(&timestamp.to_ne_bytes());
}

/// Appends the CODE_LOAD record of `c` (process `pid`, index `index`) to `b`.
fn code_load_bytes(b: &mut Vec<u8>, pid: u32, index: u64, c: &CodeLoad<'_>) -> io::Result<()> {
    let name = clean_name(c.name);
    let size = (CODE_LOAD_FIXED_SIZE as usize)
        .checked_add(name.len() + 1)
        .and_then(|n| n.checked_add(c.code.len()))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| too_big("the CODE_LOAD record"))?;
    let at = b.len();
    b.reserve(size as usize);
    prefix(b, RecordId::CodeLoad, size, c.timestamp);
    b.extend_from_slice(&pid.to_ne_bytes());
    b.extend_from_slice(&c.tid.to_ne_bytes());
    b.extend_from_slice(&c.addr.to_ne_bytes());
    b.extend_from_slice(&c.addr.to_ne_bytes());
    b.extend_from_slice(&(c.code.len() as u64).to_ne_bytes());
    b.extend_from_slice(&index.to_ne_bytes());
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    b.extend_from_slice(c.code);
    debug_assert_eq!(b.len() - at, size as usize);
    Ok(())
}

/// Appends the DEBUG_INFO record of `entries` for the code at `code_addr` to `b`, padded with
/// zero bytes to a multiple of 8.
fn debug_info_bytes(
    b: &mut Vec<u8>,
    timestamp: u64,
    code_addr: u64,
    entries: &[DebugEntry<'_>],
) -> io::Result<()> {
    let mut body = Vec::new();
    for e in entries {
        body.extend_from_slice(&e.addr.to_ne_bytes());
        body.extend_from_slice(&e.line.to_ne_bytes());
        body.extend_from_slice(&e.discrim.to_ne_bytes());
        body.extend_from_slice(clean_name(e.file).as_bytes());
        body.push(0);
    }
    let unpadded = (DEBUG_INFO_FIXED_SIZE as usize)
        .checked_add(body.len())
        .ok_or_else(|| too_big("the DEBUG_INFO record"))?;
    let size = u32::try_from(unpadded.next_multiple_of(8))
        .map_err(|_| too_big("the DEBUG_INFO record"))?;
    let at = b.len();
    prefix(b, RecordId::DebugInfo, size, timestamp);
    b.extend_from_slice(&code_addr.to_ne_bytes());
    b.extend_from_slice(&(entries.len() as u64).to_ne_bytes());
    b.extend_from_slice(&body);
    b.resize(at + size as usize, 0);
    Ok(())
}

impl<W: Write> JitDump<W> {
    /// Writes the 40-byte file header into `out`.
    pub fn new(mut out: W, h: &DumpHeader) -> io::Result<JitDump<W>> {
        let mut b = Vec::with_capacity(JITDUMP_HEADER_SIZE as usize);
        b.extend_from_slice(&JITDUMP_MAGIC.to_ne_bytes());
        b.extend_from_slice(&JITDUMP_VERSION.to_ne_bytes());
        b.extend_from_slice(&JITDUMP_HEADER_SIZE.to_ne_bytes());
        b.extend_from_slice(&h.elf_mach.to_ne_bytes());
        b.extend_from_slice(&0u32.to_ne_bytes());
        b.extend_from_slice(&h.pid.to_ne_bytes());
        b.extend_from_slice(&h.timestamp.to_ne_bytes());
        b.extend_from_slice(&0u64.to_ne_bytes());
        debug_assert_eq!(b.len(), JITDUMP_HEADER_SIZE as usize);
        out.write_all(&b)?;
        Ok(JitDump {
            out,
            pid: h.pid,
            next_index: 0,
            failed: false,
        })
    }

    /// Writes the CODE_LOAD record of one code object and gives its `code_index` (0, 1, 2, ...
    /// in write order). `InvalidInput` (nothing written) if the record would not fit in a
    /// `u32` size. After a failed write, every call fails and writes nothing.
    pub fn code_load(&mut self, c: &CodeLoad<'_>) -> io::Result<u64> {
        self.code_load_with_debug(c, &[])
    }

    /// Writes the DEBUG_INFO record of `entries` for the code at `c.addr` (none if `entries`
    /// is empty), then the CODE_LOAD record of `c`, in one `write_all`, and gives the
    /// `code_index`. perf gives a DEBUG_INFO to the next CODE_LOAD whatever its address, so
    /// the 2 records go out as one write. Both records get `c.timestamp`. The DEBUG_INFO
    /// record is padded to a multiple of 8 bytes; each entry carries its full file name.
    /// `InvalidInput` (nothing written) if a record would not fit in a `u32` size.
    pub fn code_load_with_debug(
        &mut self,
        c: &CodeLoad<'_>,
        entries: &[DebugEntry<'_>],
    ) -> io::Result<u64> {
        if self.failed {
            return Err(stopped());
        }
        let mut b = Vec::new();
        if !entries.is_empty() {
            debug_info_bytes(&mut b, c.timestamp, c.addr, entries)?;
        }
        let index = self.next_index;
        code_load_bytes(&mut b, self.pid, index, c)?;
        write_record(&mut self.out, &mut self.failed, &b)?;
        self.next_index += 1;
        Ok(index)
    }

    /// Writes the CODE_CLOSE record, flushes, and gives the output back. After a failed
    /// write it writes nothing and fails.
    pub fn close(mut self, timestamp: u64) -> io::Result<W> {
        let mut b = Vec::with_capacity(RECORD_PREFIX_SIZE as usize);
        prefix(&mut b, RecordId::CodeClose, RECORD_PREFIX_SIZE, timestamp);
        write_record(&mut self.out, &mut self.failed, &b)?;
        self.out.flush()?;
        Ok(self.out)
    }

    /// The `code_index` that the next CODE_LOAD record gets.
    pub fn next_index(&self) -> u64 {
        self.next_index
    }
}

/// The record clock: `CLOCK_MONOTONIC` in ns (the `perf record -k mono` clock).
#[cfg(unix)]
pub fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid, writable timespec; CLOCK_MONOTONIC exists on every unix target
    // ep9 builds for. The result is checked.
    let r = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(r, 0, "clock_gettime(CLOCK_MONOTONIC) failed");
    (ts.tv_sec as u64)
        .wrapping_mul(1_000_000_000)
        .wrapping_add(ts.tv_nsec as u64)
}

/// The id of the calling thread, as perf reads it: `gettid` on Linux, the pthread thread id
/// on macOS (cut to 32 bits), else the process id.
#[cfg(unix)]
pub fn thread_id() -> u32 {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: gettid has no preconditions and cannot fail.
        unsafe { libc::gettid() as u32 }
    }
    #[cfg(target_vendor = "apple")]
    {
        let mut id = 0u64;
        // SAFETY: thread 0 asks for the calling thread; `id` is a valid u64 to write.
        let r = unsafe { libc::pthread_threadid_np(0, &mut id) };
        if r == 0 {
            id as u32
        } else {
            std::process::id()
        }
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        std::process::id()
    }
}

/// The executable mmap of the first page of the dump file that `perf record` needs to see
/// the file (Linux only). Never written, never run; unmapped at drop.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct Marker {
    addr: usize,
    len: usize,
}

#[cfg(target_os = "linux")]
impl Marker {
    fn map(file: &File) -> io::Result<Marker> {
        use std::os::fd::AsRawFd;
        let len = crate::va::page_size();
        // SAFETY: a new private, read-only mapping of the file at an address the kernel
        // picks (no MAP_FIXED), so no existing mapping changes. Nothing reads or runs it;
        // a page past the end of the file is never touched. The result is checked.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if p == libc::MAP_FAILED {
            Err(io::Error::last_os_error())
        } else {
            Ok(Marker {
                addr: p as usize,
                len,
            })
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Marker {
    fn drop(&mut self) {
        // SAFETY: `addr..addr + len` is the mapping that `Marker::map` made; nothing holds a
        // pointer into it.
        unsafe { libc::munmap(self.addr as *mut libc::c_void, self.len) };
    }
}

/// The jitdump file of this process: `<dir>/jit-<pid>.dump`, with the record clock
/// ([`monotonic_ns`]), the calling thread ([`thread_id`]) and, on Linux, the marker map.
#[cfg(unix)]
#[derive(Debug)]
pub struct JitDumpFile {
    dump: JitDump<File>,
    path: PathBuf,
    #[cfg(target_os = "linux")]
    _marker: Marker,
}

/// Test only: a planted failure of `JitDumpFile::start` (see `START_FAILS`).
#[cfg(all(unix, test))]
type StartFail = Box<dyn FnOnce(&Path) -> io::Error>;

#[cfg(all(unix, test))]
thread_local! {
    /// Test only: when set, the next `JitDumpFile::start` on this thread fails with the error
    /// that the closure gives, before its own steps (no file system here makes the marker
    /// map or the header write fail on demand). The closure gets the path, so a test can put
    /// another file there before the cleanup of `create_in` runs.
    static START_FAILS: std::cell::RefCell<Option<StartFail>> = const { std::cell::RefCell::new(None) };
}

/// The device and inode of `m`: they name one file on unix.
#[cfg(unix)]
fn file_id(m: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

/// The cleanup of a failed [`JitDumpFile::create_in`]: removes `path` only if it is still the
/// file that the call made (`made`: the device and inode from the new descriptor, which is
/// still open). Gives what its lookups of the path found, for the error text; in the window
/// that the `create_in` doc names, the removal can find another entry than the check.
#[cfg(unix)]
fn remove_if_made(path: &Path, made: io::Result<(u64, u64)>) -> String {
    let made = match made {
        Ok(id) => id,
        Err(e) => {
            return format!(
                "the new file is not removed: its device and inode could not be read ({e})"
            );
        }
    };
    match std::fs::symlink_metadata(path) {
        Ok(m) if file_id(&m) == made => match std::fs::remove_file(path) {
            Ok(()) => "the new file is removed".to_owned(),
            Err(e) => format!("the new file is left: its removal failed ({e})"),
        },
        Ok(_) => "not removed: another file is at the path now".to_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => "the new file is gone already".to_owned(),
        Err(e) => format!("not removed: the check of the path failed ({e})"),
    }
}

#[cfg(unix)]
impl JitDumpFile {
    /// Creates the new file `<dir>/jit-<pid>.dump` (mode 0600), writes the header and, on
    /// Linux, maps the marker page. `AlreadyExists` if anything is at the path (a file, a
    /// link): nothing there is opened or changed. `Unsupported` on a target with no
    /// [`host_elf_mach`]. The marker map fails (and so this call) in a directory on a
    /// `noexec` mount: `perf record` could not see the file there.
    ///
    /// If the marker map or the header write fails, the error has the kind of that failure
    /// and its text says what the cleanup found at the path. The cleanup removes the path
    /// only if it is still the file that this call made: the device and inode of the new
    /// descriptor, read again at the path (no link follow) while the descriptor is open, so
    /// no other file can have them. Else nothing is removed, and the text says why (the file
    /// is gone already, another file is at the path, a check failed, or the removal failed).
    /// After a failed check, the cleanup does not know if a file is at the path. While an
    /// entry is at the path, the next `create_in` fails with `AlreadyExists`; if a lookup of
    /// the path fails, it can fail with the error of that lookup (for example
    /// `PermissionDenied`). Removing a file that is left is the caller's choice.
    ///
    /// The check and the removal each look up the whole path again (POSIX has no removal by
    /// descriptor). In the window between them, another entry can take the place of the new
    /// file; then the cleanup removes that entry, not the new file, and the text still says the
    /// new file is removed. Through a writer of `dir`, the new file stays if moved and is gone
    /// if removed or replaced. Through an actor that can move or replace a directory of the
    /// path (`dir` or one above it), or a change of the working directory (any thread) for a
    /// relative `dir`, the new file stays in its directory. So use an absolute path in which no
    /// other user can write `dir` or move or replace a directory of the path, and one writer
    /// per process (module doc). Steps on one descriptor of `dir` (`openat`, `fstatat`,
    /// `unlinkat`) would leave only the window of a writer of `dir`; they are not built.
    pub fn create_in(dir: &Path) -> io::Result<JitDumpFile> {
        let elf_mach = host_elf_mach().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "no jitdump ELF machine here")
        })?;
        let pid = std::process::id();
        let path = jitdump_path(dir, pid);
        let file = create(&path, true)?;
        // The device and inode of the new file, from its descriptor (not from the path).
        let made = file.metadata().map(|m| file_id(&m));
        Self::start(file, &path, elf_mach, pid).map_err(|(e, file)| {
            // `file` is still open, so its inode cannot go to another file before the check.
            let cleanup = remove_if_made(&path, made);
            drop(file);
            io::Error::new(
                e.kind(),
                format!("{e}; cleanup of {}: {cleanup}", path.display()),
            )
        })
    }

    /// The marker map and the header of the new file `file` at `path`. On a failure it gives
    /// `file` back, still open, for the cleanup in `create_in`.
    fn start(
        file: File,
        path: &Path,
        elf_mach: u32,
        pid: u32,
    ) -> Result<JitDumpFile, (io::Error, File)> {
        #[cfg(test)]
        if let Some(fail) = START_FAILS.with_borrow_mut(Option::take) {
            return Err((fail(path), file));
        }
        #[cfg(target_os = "linux")]
        let marker = match Marker::map(&file) {
            Ok(m) => m,
            Err(e) => return Err((e, file)),
        };
        let h = DumpHeader {
            elf_mach,
            pid,
            timestamp: monotonic_ns(),
        };
        // The header goes out through `&File`, so `file` is still here if the write fails.
        if let Err(e) = JitDump::new(&file, &h).map(drop) {
            return Err((e, file));
        }
        Ok(JitDumpFile {
            // The state that `JitDump::new` gives after the header.
            dump: JitDump {
                out: file,
                pid,
                next_index: 0,
                failed: false,
            },
            path: path.to_path_buf(),
            #[cfg(target_os = "linux")]
            _marker: marker,
        })
    }

    /// The file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the CODE_LOAD record of `code` (its bytes, at address `addr`) and gives its
    /// `code_index`.
    pub fn code_load(&mut self, addr: usize, code: &[u8], name: &str) -> io::Result<u64> {
        self.code_load_with_debug(addr, code, name, &[])
    }

    /// Writes the DEBUG_INFO record of `entries` (none if empty) and the CODE_LOAD record of
    /// `code` (at address `addr`) in one write ([`JitDump::code_load_with_debug`]) and gives
    /// the `code_index`.
    pub fn code_load_with_debug(
        &mut self,
        addr: usize,
        code: &[u8],
        name: &str,
        entries: &[DebugEntry<'_>],
    ) -> io::Result<u64> {
        self.dump.code_load_with_debug(
            &CodeLoad {
                timestamp: monotonic_ns(),
                tid: thread_id(),
                addr: addr as u64,
                code,
                name,
            },
            entries,
        )
    }

    /// Writes CODE_CLOSE, flushes, and drops the marker map.
    pub fn close(self) -> io::Result<()> {
        self.dump.close(monotonic_ns()).map(drop)
    }
}

// ---------------------------------------------------------------------------------------------
// reader

/// The header of a jitdump file, as read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadHeader {
    /// `version`.
    pub version: u32,
    /// `total_size` (40 or more).
    pub size: u32,
    /// `elf_mach`.
    pub elf_mach: u32,
    /// `pid`.
    pub pid: u32,
    /// `timestamp`.
    pub timestamp: u64,
    /// `flags`.
    pub flags: u64,
}

/// One record of a jitdump file, as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadRecord {
    /// A CODE_LOAD record.
    CodeLoad {
        /// The record time.
        timestamp: u64,
        /// `pid`.
        pid: u32,
        /// `tid`.
        tid: u32,
        /// `vma`.
        vma: u64,
        /// `code_addr`.
        addr: u64,
        /// `code_index`.
        index: u64,
        /// The name (without the NUL).
        name: String,
        /// The code bytes (`code_size` of them).
        code: Vec<u8>,
    },
    /// A DEBUG_INFO record.
    DebugInfo {
        /// The record time.
        timestamp: u64,
        /// `code_addr`.
        addr: u64,
        /// The entries: address, line, discriminator, file name. An `FF 00` entry shares the
        /// file name of the entry before (one allocation, not a copy).
        entries: Vec<(u64, u32, u32, Arc<str>)>,
    },
    /// The CODE_CLOSE record.
    CodeClose {
        /// The record time.
        timestamp: u64,
    },
    /// A record of another id (read by its size only).
    Other {
        /// The record id.
        id: u32,
        /// `total_size`.
        size: u32,
    },
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("jitdump: {what}"))
}

struct Cur<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len());
        let end = end.ok_or_else(|| bad("a field runs past its record"))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_ne_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_ne_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn cstr(&mut self) -> io::Result<&'a str> {
        let rest = &self.b[self.at..];
        let n = rest
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| bad("a name with no NUL in its record"))?;
        let s = std::str::from_utf8(&rest[..n]).map_err(|_| bad("a name that is not UTF-8"))?;
        self.at += n + 1;
        Ok(s)
    }
}

/// Reads a whole jitdump file in host byte order and checks its form: the magic, version 1,
/// a header of 40 or more bytes, each record inside the file with a size of at least 16, a
/// CODE_LOAD whose name, NUL and `code_size` bytes end exactly at its end, a DEBUG_INFO whose
/// `entry_count` entries fit in it, an empty CODE_CLOSE, and nothing after CODE_CLOSE. A
/// DEBUG_INFO file name `FF 00` (perf: the same file as the entry before; ep9 never writes
/// it) is read as the file name of the entry before in the same record: the entries share
/// that one name (an `Arc<str>`), so memory stays linear in the input.
/// `InvalidData` names the first fault.
pub fn read_jitdump(bytes: &[u8]) -> io::Result<(ReadHeader, Vec<ReadRecord>)> {
    let mut c = Cur { b: bytes, at: 0 };
    if c.u32()? != JITDUMP_MAGIC {
        return Err(bad("not the magic word (or not host byte order)"));
    }
    let version = c.u32()?;
    if version != JITDUMP_VERSION {
        return Err(bad("not version 1"));
    }
    let size = c.u32()?;
    if size < JITDUMP_HEADER_SIZE || size as usize > bytes.len() {
        return Err(bad("a header size below 40 or past the end"));
    }
    let elf_mach = c.u32()?;
    let _pad = c.u32()?;
    let pid = c.u32()?;
    let timestamp = c.u64()?;
    let flags = c.u64()?;
    let header = ReadHeader {
        version,
        size,
        elf_mach,
        pid,
        timestamp,
        flags,
    };
    let mut at = size as usize;
    let mut recs = Vec::new();
    while at < bytes.len() {
        if matches!(recs.last(), Some(ReadRecord::CodeClose { .. })) {
            return Err(bad("a record after CODE_CLOSE"));
        }
        let mut p = Cur { b: bytes, at };
        let id = p.u32()?;
        let rsize = p.u32()? as usize;
        let ts = p.u64()?;
        let end = at
            .checked_add(rsize)
            .filter(|&e| rsize >= RECORD_PREFIX_SIZE as usize && e <= bytes.len())
            .ok_or_else(|| bad("a record size below 16 or past the end"))?;
        let mut r = Cur {
            b: &bytes[..end],
            at: p.at,
        };
        let rec = match id {
            0 => {
                let pid = r.u32()?;
                let tid = r.u32()?;
                let vma = r.u64()?;
                let addr = r.u64()?;
                let code_size = r.u64()?;
                let index = r.u64()?;
                let name = r.cstr()?.to_owned();
                let n = usize::try_from(code_size).map_err(|_| bad("a code size too large"))?;
                if end - r.at != n {
                    return Err(bad("CODE_LOAD code bytes do not end the record"));
                }
                let code = r.take(n)?.to_vec();
                ReadRecord::CodeLoad {
                    timestamp: ts,
                    pid,
                    tid,
                    vma,
                    addr,
                    index,
                    name,
                    code,
                }
            }
            2 => {
                let addr = r.u64()?;
                let count = r.u64()?;
                let mut entries: Vec<(u64, u32, u32, Arc<str>)> = Vec::new();
                for _ in 0..count {
                    let a = r.u64()?;
                    let line = r.u32()?;
                    let discrim = r.u32()?;
                    // `FF 00`: the file name of the entry before (perf jitdump.h). The entry
                    // shares that name (an `Arc` clone): a copy per repeat would make memory
                    // grow with the square of the record size.
                    let file = if r.b[r.at..].starts_with(&[0xFF, 0]) {
                        r.at += 2;
                        entries
                            .last()
                            .map(|e| Arc::clone(&e.3))
                            .ok_or_else(|| bad("a repeated file name (FF 00) in the first entry"))?
                    } else {
                        Arc::from(r.cstr()?)
                    };
                    entries.push((a, line, discrim, file));
                }
                if r.b[r.at..].iter().any(|&x| x != 0) {
                    return Err(bad("DEBUG_INFO padding that is not zero"));
                }
                ReadRecord::DebugInfo {
                    timestamp: ts,
                    addr,
                    entries,
                }
            }
            3 => {
                if rsize != RECORD_PREFIX_SIZE as usize {
                    return Err(bad("a CODE_CLOSE record that is not empty"));
                }
                ReadRecord::CodeClose { timestamp: ts }
            }
            _ => ReadRecord::Other {
                id,
                size: rsize as u32,
            },
        };
        recs.push(rec);
        at = end;
    }
    Ok((header, recs))
}

#[cfg(test)]
mod tests;
