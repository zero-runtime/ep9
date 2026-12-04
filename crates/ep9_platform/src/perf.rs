//! Profiler records of generated code for Linux `perf` (H24-Q2; H38 item I2b): the perf map
//! and the jitdump file. The writers only write bytes; they read no VM state and pick no
//! switch. The caller (the code registry, H14) names each code object and gives its bytes.
//!
//! ```text
//!   perf map    <dir>/perf-<pid>.map    one text line per code object: "<start hex> <len hex> <name>\n"
//!                                        perf report reads it to name samples (no code bytes)
//!   jitdump     <dir>/jit-<pid>.dump    a 40-byte header, then records: CODE_LOAD (header, name,
//!                                        code bytes), DEBUG_INFO (before the CODE_LOAD of its code),
//!                                        CODE_CLOSE (last); `perf inject --jit` turns each
//!                                        CODE_LOAD into an ELF image, so samples get the code too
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
//! - **Names.** A name is one line and one C string, so `\n`, `\r` and NUL become `?`.
//! - **One writer per file.** Each file is per process (the pid is in its name), and `create_in`
//!   truncates it. So a process keeps one writer of each kind and shares it between isolates
//!   behind a lock. Each record is one `write_all` of the whole record, with no buffer, so a
//!   crash loses no record that was written before it.
//! - **Not built.** CODE_MOVE (T1 code never moves, H38 D6) and UNWINDING_INFO (ep9 code
//!   keeps frame pointers, H24); the switch that turns the writers on (H24-Q2: a runtime
//!   flag, outside this crate).

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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

/// The perf map line of one code object: start and length in lower-case hex, no `0x`.
pub fn perf_map_line(start: usize, len: usize, name: &str) -> String {
    format!("{start:x} {len:x} {}\n", clean_name(name))
}

/// A perf map writer: one line per code object.
#[derive(Debug)]
pub struct PerfMap<W: Write> {
    out: W,
}

impl<W: Write> PerfMap<W> {
    /// A writer into `out` (the file is empty; a perf map has no header).
    pub fn new(out: W) -> PerfMap<W> {
        PerfMap { out }
    }

    /// Writes the line of one code object in one `write_all`.
    pub fn code(&mut self, start: usize, len: usize, name: &str) -> io::Result<()> {
        self.out
            .write_all(perf_map_line(start, len, name).as_bytes())
    }

    /// The output.
    pub fn into_inner(self) -> W {
        self.out
    }
}

impl PerfMap<File> {
    /// Creates (or truncates) `<dir>/perf-<pid of this process>.map`. On unix the file gets
    /// mode 0600 and a symbolic link at the path is refused (`O_NOFOLLOW`).
    pub fn create_in(dir: &Path) -> io::Result<PerfMap<File>> {
        let path = perf_map_path(dir, std::process::id());
        Ok(PerfMap::new(create(&path, false)?))
    }
}

/// Opens `path` for writing (and reading, if `read`: a file `mmap` with `PROT_READ` needs a
/// readable descriptor): create or truncate; on unix mode 0600 and no link follow.
fn create(path: &Path, read: bool) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(read).write(true).create(true).truncate(true);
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

/// A jitdump writer. [`JitDump::new`] writes the header; each record is one `write_all`.
#[derive(Debug)]
pub struct JitDump<W: Write> {
    out: W,
    pid: u32,
    next_index: u64,
}

fn prefix(b: &mut Vec<u8>, id: RecordId, size: u32, timestamp: u64) {
    b.extend_from_slice(&(id as u32).to_ne_bytes());
    b.extend_from_slice(&size.to_ne_bytes());
    b.extend_from_slice(&timestamp.to_ne_bytes());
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
        })
    }

    /// Writes the CODE_LOAD record of one code object and gives its `code_index` (0, 1, 2, ...
    /// in write order). `InvalidInput` if the record would not fit in a `u32` size.
    pub fn code_load(&mut self, c: &CodeLoad<'_>) -> io::Result<u64> {
        let name = clean_name(c.name);
        let size = (CODE_LOAD_FIXED_SIZE as usize)
            .checked_add(name.len() + 1)
            .and_then(|n| n.checked_add(c.code.len()))
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| too_big("the CODE_LOAD record"))?;
        let index = self.next_index;
        let mut b = Vec::with_capacity(size as usize);
        prefix(&mut b, RecordId::CodeLoad, size, c.timestamp);
        b.extend_from_slice(&self.pid.to_ne_bytes());
        b.extend_from_slice(&c.tid.to_ne_bytes());
        b.extend_from_slice(&c.addr.to_ne_bytes());
        b.extend_from_slice(&c.addr.to_ne_bytes());
        b.extend_from_slice(&(c.code.len() as u64).to_ne_bytes());
        b.extend_from_slice(&index.to_ne_bytes());
        b.extend_from_slice(name.as_bytes());
        b.push(0);
        b.extend_from_slice(c.code);
        debug_assert_eq!(b.len(), size as usize);
        self.out.write_all(&b)?;
        self.next_index += 1;
        Ok(index)
    }

    /// Writes a DEBUG_INFO record for the code object at `code_addr`. Write it before the
    /// CODE_LOAD record of that code (perf joins them in that order). The record is padded
    /// to a multiple of 8 bytes; each entry carries its full file name.
    pub fn debug_info(
        &mut self,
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
        let mut b = Vec::with_capacity(size as usize);
        prefix(&mut b, RecordId::DebugInfo, size, timestamp);
        b.extend_from_slice(&code_addr.to_ne_bytes());
        b.extend_from_slice(&(entries.len() as u64).to_ne_bytes());
        b.extend_from_slice(&body);
        b.resize(size as usize, 0);
        self.out.write_all(&b)
    }

    /// Writes the CODE_CLOSE record and gives the output back.
    pub fn close(mut self, timestamp: u64) -> io::Result<W> {
        let mut b = Vec::with_capacity(RECORD_PREFIX_SIZE as usize);
        prefix(&mut b, RecordId::CodeClose, RECORD_PREFIX_SIZE, timestamp);
        self.out.write_all(&b)?;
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

#[cfg(unix)]
impl JitDumpFile {
    /// Creates (or truncates) `<dir>/jit-<pid>.dump` (mode 0600, no link follow), writes the
    /// header and, on Linux, maps the marker page. `Unsupported` on a target with no
    /// [`host_elf_mach`]. The marker map fails (and so this call) in a directory on a
    /// `noexec` mount: `perf record` could not see the file there.
    pub fn create_in(dir: &Path) -> io::Result<JitDumpFile> {
        let elf_mach = host_elf_mach().ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "no jitdump ELF machine here")
        })?;
        let pid = std::process::id();
        let path = jitdump_path(dir, pid);
        let file = create(&path, true)?;
        #[cfg(target_os = "linux")]
        let marker = Marker::map(&file)?;
        let dump = JitDump::new(
            file,
            &DumpHeader {
                elf_mach,
                pid,
                timestamp: monotonic_ns(),
            },
        )?;
        Ok(JitDumpFile {
            dump,
            path,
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
        self.dump.code_load(&CodeLoad {
            timestamp: monotonic_ns(),
            tid: thread_id(),
            addr: addr as u64,
            code,
            name,
        })
    }

    /// Writes a DEBUG_INFO record for the code at `code_addr` (before its CODE_LOAD).
    pub fn debug_info(&mut self, code_addr: usize, entries: &[DebugEntry<'_>]) -> io::Result<()> {
        self.dump
            .debug_info(monotonic_ns(), code_addr as u64, entries)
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
        /// The entries: address, line, discriminator, file name.
        entries: Vec<(u64, u32, u32, String)>,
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
    fn cstr(&mut self) -> io::Result<String> {
        let rest = &self.b[self.at..];
        let n = rest
            .iter()
            .position(|&c| c == 0)
            .ok_or_else(|| bad("a name with no NUL in its record"))?;
        let s = std::str::from_utf8(&rest[..n]).map_err(|_| bad("a name that is not UTF-8"))?;
        self.at += n + 1;
        Ok(s.to_owned())
    }
}

/// Reads a whole jitdump file in host byte order and checks its form: the magic, version 1,
/// a header of 40 or more bytes, each record inside the file with a size of at least 16, a
/// CODE_LOAD whose name, NUL and `code_size` bytes end exactly at its end, a DEBUG_INFO whose
/// `entry_count` entries fit in it, an empty CODE_CLOSE, and nothing after CODE_CLOSE.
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
                let name = r.cstr()?;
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
                let mut entries = Vec::new();
                for _ in 0..count {
                    let a = r.u64()?;
                    let line = r.u32()?;
                    let discrim = r.u32()?;
                    entries.push((a, line, discrim, r.cstr()?));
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
