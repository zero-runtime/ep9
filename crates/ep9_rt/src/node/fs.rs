//! `node:fs` and `node:fs/promises`: the file operations, for `lib/fs.js` (a port of the parts of
//! node's `lib/fs.js` that ep9_rt has, MIT: the arguments, the options, the classes `Stats` and
//! `Dirent`, the callback forms, the promises).
//!
//! ```text
//!  fs.readFileSync(path, options) ─► lib/fs.js: node's checks and errors ─► n.readFile ─► std::fs
//!  fs.readFile(path, cb)          ─► the same checks and the same call now; `cb` in a job of the
//!                                    loop (setImmediate): no thread pool
//!  error of the system ─► error.rs: node's code, number and text
//!  numbers of open files ─► files.rs (`Shared::files`)
//! ```
//!
//! A path is a string here (`lib/fs.js` checked it). A relative path is relative to
//! `process.cwd()` (`RuntimeOptions::cwd`), not to the host's current directory. A read with no
//! encoding gives a `Buffer`.
//!
//! Not here: `fs.constants`, `access`, `copyFile`, `rename`, links, `watch`, streams of files, and
//! BigInt stats (`{ bigint: true }` throws). On Windows `Stats` has `dev`, `ino` 0 and `nlink` 1
//! (std has no stable form of them), and `ctime` is the time of the last write.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod error;
mod files;

use std::fs::Metadata;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, Throw};

use self::error::{throw_uv, uv, uv_of};
pub(crate) use self::files::Files;
use super::{buffer, event_target, get, k_of, object_of, run_lib, shared, throw_code, util};
use crate::keep;
use crate::web::buffer_source;

/// The `K.mods` key of the exports of `node:fs/promises`: `lib/fs.js` makes both modules.
const PROMISES: &str = "node:fs/promises";

/// The most bytes that `readFile` reads (node's `kIoMaxLength`).
const IO_MAX: u64 = 0x7FFF_FFFF;

/// Makes `node:fs` and `node:fs/promises`; gives the exports of `name`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 24] = [
        ("errors", 0, event_target::host_errors),
        ("process", 0, event_target::host_process),
        ("buffer", 0, host_buffer),
        ("path", 0, host_path),
        ("fileURLToPath", 1, host_file_url_to_path),
        ("later", 1, host_later),
        ("open", 3, host_open),
        ("close", 1, host_close),
        ("fstat", 1, host_fstat),
        ("stat", 3, host_stat),
        ("read", 5, host_read),
        ("write", 5, host_write),
        ("readFile", 2, host_read_file),
        ("readFileUtf8", 2, host_read_file_utf8),
        ("writeFile", 4, host_write_file),
        ("sync", 1, host_sync),
        ("exists", 1, host_exists),
        ("readdir", 2, host_readdir),
        ("readlink", 1, host_readlink),
        ("mkdir", 3, host_mkdir),
        ("realpath", 1, host_realpath),
        ("rm", 2, host_rm),
        ("unlink", 1, host_unlink),
        ("isWindows", 0, host_is_windows),
    ];
    let n = object_of(cx, &table, k.into())?;
    let types = util::types_object(cx)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let f = &files::FLAGS;
    for (key, v) in [
        ("O_WRONLY", f.wronly),
        ("O_RDWR", f.rdwr),
        ("O_CREAT", f.creat),
        ("O_EXCL", f.excl),
        ("O_TRUNC", f.trunc),
        ("O_APPEND", f.append),
        ("O_SYNC", f.sync),
    ] {
        cx.create_data_property_or_throw(n, key, Local::int32(v))?;
    }
    let f = run_lib(cx, "node:fs", include_str!("lib/fs.js"))?;
    let exports = cx.call(f, Local::undefined(), &[n.into()])?;
    let promises = cx.get_v(exports, "promises")?;
    // Both ids now, so each keeps its object whatever user code writes to `fs.promises`.
    keep::mods_set(cx, k, "node:fs", exports)?;
    keep::mods_set(cx, k, PROMISES, promises)?;
    Ok(if name == PROMISES { promises } else { exports })
}

// ---- what lib/fs.js needs ------------------------------------------------------------------------

/// `n.buffer()`: the exports of `node:buffer`.
fn host_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, "node:buffer")
}

/// `n.path()`: the exports of `node:path`.
fn host_path<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, "node:path")
}

/// `n.fileURLToPath(url)`: the function of `node:url`.
fn host_file_url_to_path<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let url = get(cx, k, "node:url")?;
    let f = cx.get_v(url, "fileURLToPath")?;
    cx.call(f, Local::undefined(), &[args.get(0)])
}

/// `n.later(f)`: calls `f` in a job of the loop after this turn (as a file operation of node ends).
fn host_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let timers = get(cx, k, "node:timers")?;
    let f = cx.get_v(timers, "setImmediate")?;
    cx.call(f, Local::undefined(), &[args.get(0)])?;
    Ok(Local::undefined())
}

fn host_is_windows<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(cfg!(windows)))
}

// ---- arguments -----------------------------------------------------------------------------------

/// A path argument: `at`, the path of the system call (a relative path joined to `process.cwd()`);
/// `given`, the path as given.
struct FsPath {
    at: PathBuf,
    given: String,
}

impl FsPath {
    /// Throws the error `e` of `syscall` on this path.
    fn fail(&self, cx: &mut Cx<'_>, e: &std::io::Error, syscall: &str) -> Throw {
        self.fail_uv(cx, uv_of(e), syscall)
    }

    fn fail_uv(&self, cx: &mut Cx<'_>, uv: error::Uv, syscall: &str) -> Throw {
        let shown = error::shown(&self.given, &self.at);
        throw_uv(cx, uv, syscall, Some(&shown))
    }
}

fn path_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<FsPath> {
    let given = super::string_arg(cx, v, "path")?;
    let path = PathBuf::from(&given);
    // (the empty path stays: there is no such file)
    let at = if path.is_relative() && !given.is_empty() {
        shared(cx)?.proc.cwd.join(path)
    } else {
        path
    };
    Ok(FsPath { at, given })
}

fn int(v: Local<'_>) -> i32 {
    v.as_number().unwrap_or(0.0) as i32
}

/// The file number of the argument `v`. node's binding checks it: its errors have the plain head.
fn fd_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    let Some(n) = v.as_number() else {
        let got = super::received(cx, v);
        let msg = format!("The \"fd\" argument must be of type number. Received {got}");
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            &msg,
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    if n.fract() != 0.0 || !(0.0..=f64::from(i32::MAX)).contains(&n) {
        let rule = if n.fract() == 0.0 || n.is_infinite() {
            ">= 0 && <= 2147483647"
        } else {
            "an integer"
        };
        let shown = cx.to_rust_string(v)?;
        let msg =
            format!("The value of \"fd\" is out of range. It must be {rule}. Received {shown}");
        return Err(throw_code(
            cx,
            ErrorKind::RangeError,
            &msg,
            "ERR_OUT_OF_RANGE",
        ));
    }
    Ok(n as i32)
}

/// A place in a file: `None` for a number below 0 or no number (the place of the file).
fn position<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<u64>> {
    let n = if cx.is_bigint(v) {
        let text = cx.to_rust_string(v)?;
        text.parse::<i64>().unwrap_or(-1)
    } else {
        v.as_number().map_or(-1, |n| n as i64)
    };
    Ok(u64::try_from(n).ok())
}

// ---- files ---------------------------------------------------------------------------------------

/// `n.open(path, flags, mode)`: the number of the file.
fn host_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let mode = args.get(2).as_number().unwrap_or(0.0) as u32;
    match files::open(&path.at, int(args.get(1)), mode) {
        Ok(f) => {
            let fd = shared(cx)?.files.add(f);
            Ok(Local::int32(fd))
        }
        Err(e) => Err(path.fail(cx, &e, "open")),
    }
}

/// `n.close(fd)`.
fn host_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    match shared(cx)?.files.close(fd) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "close", None)),
    }
}

/// `n.sync(fd)`: the bytes of the file go to the disk.
fn host_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let r = match shared(cx)?.files.get(fd) {
        Ok(Some(f)) => f.sync_all(),
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "fsync", None)),
    }
}

/// `n.read(fd, view, offset, length, position)`: reads into the bytes `offset..offset + length` of
/// the view; the count of bytes.
fn host_read<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let at = position(cx, args.get(4))?;
    let offset = args.get(2).as_number().unwrap_or(0.0) as u64;
    let length = args.get(3).as_number().unwrap_or(0.0) as u64;
    // (the length of the view now: a check of the script may be old)
    let (buffer, start, len) = view_bytes(cx, args.get(1))?;
    let room = len.saturating_sub(offset).min(length).min(IO_MAX);
    let mut bytes: Vec<u8> = vec![0; usize::try_from(room).unwrap_or(0)];
    match shared(cx)?.files.read(fd, &mut bytes, at) {
        Ok(n) => {
            let got = bytes.get(..n).unwrap_or(&bytes);
            cx.write_buffer_bytes(buffer, start + offset.min(len), got)?;
            Ok(Local::number(n as f64))
        }
        Err(e) => Err(throw_uv(cx, uv_of(&e), "read", None)),
    }
}

/// The buffer, the offset and the length of a view.
fn view_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(Local<'s, JsObject>, u64, u64)> {
    match buffer_source(cx, v)? {
        Some(b) => Ok(b),
        None => Err(super::arg_type_error(cx, "buffer", "Buffer", v)),
    }
}

/// `n.write(fd, view, offset, length, position)`: writes these bytes of the view (one write of
/// the system); the count of bytes.
fn host_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let at = position(cx, args.get(4))?;
    let offset = args.get(2).as_number().unwrap_or(0.0) as u64;
    let length = args.get(3).as_number().unwrap_or(0.0) as u64;
    let (buffer, start, len) = view_bytes(cx, args.get(1))?;
    let count = len.saturating_sub(offset).min(length);
    let mut bytes: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(buffer, start + offset.min(len), count, &mut bytes)?;
    let r = write_fd(cx, fd, &bytes, at)?;
    match r {
        Ok(n) => Ok(Local::number(n as f64)),
        Err(e) => Err(error::throw_uv_of_js(cx, uv_of(&e), "write")),
    }
}

/// One write to the file `fd`; 1 and 2 are the output of the runtime.
fn write_fd(
    cx: &mut Cx<'_>,
    fd: i32,
    bytes: &[u8],
    at: Option<u64>,
) -> JsResult<std::io::Result<usize>> {
    let rt = shared(cx)?;
    match fd {
        1 => {
            rt.out.print(bytes);
            rt.out.flush();
        }
        2 => rt.out.print_err(bytes),
        _ => return Ok(rt.files.write(fd, bytes, at)),
    }
    Ok(Ok(bytes.len()))
}

/// The bytes of a whole file: of a path, or of an open file by its number (`first`: the system call
/// that finds out that the number has no file).
fn read_whole<'s>(cx: &mut Cx<'s>, args: &Args<'s>, first: &str) -> JsResult<Vec<u8>> {
    let what = args.get(0);
    if !what.is_string() {
        let fd = int(what);
        let files = &shared(cx)?.files;
        if let Err(e) = files.get(fd) {
            return Err(throw_uv(cx, uv_of(&e), first, None));
        }
        let r = files.read_all(fd);
        return r.map_err(|e| throw_uv(cx, uv_of(&e), "read", None));
    }
    let path = path_of(cx, what)?;
    let mut file = match files::open(&path.at, int(args.get(1)), 0o666) {
        Ok(f) => f,
        Err(e) => return Err(path.fail(cx, &e, "open")),
    };
    let size = file
        .metadata()
        .map_or(0, |m| if m.is_file() { m.len() } else { 0 });
    if size > IO_MAX {
        let msg = format!("File size ({size}) is greater than 2 GiB");
        return Err(super::coded_error(
            cx,
            ErrorKind::RangeError,
            &msg,
            "ERR_FS_FILE_TOO_LARGE",
        ));
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    let r = std::io::Read::read_to_end(&mut file, &mut bytes);
    match files::read_result(r) {
        Ok(_) => Ok(bytes),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "read", None)),
    }
}

/// `n.readFile(path | fd, flags)`: a Buffer.
fn host_read_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.get(0).is_number() {
        fd_of(cx, args.get(0))?;
    }
    let bytes = read_whole(cx, &args, "fstat")?;
    let k = k_of(cx, &args)?;
    buffer::new_buffer(cx, k, &bytes)
}

/// `n.readFileUtf8(path | fd, flags)`: the text.
fn host_read_file_utf8<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = read_whole(cx, &args, "read")?;
    buffer::utf8_text(cx, bytes)
}

/// `n.writeFile(path | fd, text, flags, mode)`: node's `writeFileUtf8`.
fn host_write_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = match args.get(1).as_string() {
        Some(s) => buffer::utf8_bytes(cx, s)?,
        None => return Err(super::arg_type_error(cx, "data", "string", args.get(1))),
    };
    let what = args.get(0);
    if !what.is_string() {
        let fd = fd_of(cx, what)?;
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            match write_fd(cx, fd, rest, None)? {
                Ok(n) => rest = rest.get(n..).unwrap_or_default(),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(throw_uv(cx, uv_of(&e), "write", None)),
            }
        }
        return Ok(Local::undefined());
    }
    let path = path_of(cx, what)?;
    let mode = args.get(3).as_number().unwrap_or(0.0) as u32;
    let mut file = match files::open(&path.at, int(args.get(2)), mode) {
        Ok(f) => f,
        Err(e) => return Err(path.fail(cx, &e, "open")),
    };
    match file.write_all(&bytes).map_err(files::write_error) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(path.fail(cx, &e, "write")),
    }
}

/// `n.exists(path)`.
fn host_exists<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    Ok(Local::boolean(std::fs::metadata(path.at).is_ok()))
}

// ---- stats ---------------------------------------------------------------------------------------

/// The seconds and nanoseconds of a file time (0 if the system has none).
#[cfg(windows)]
fn time(t: std::io::Result<std::time::SystemTime>) -> (f64, f64) {
    let since = t
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    since.map_or((0.0, 0.0), |d| {
        (d.as_secs() as f64, f64::from(d.subsec_nanos()))
    })
}

/// The 18 numbers of a `Stats` in the order of node's binding: dev, mode, nlink, uid, gid, rdev,
/// blksize, ino, size, blocks, then the seconds and nanoseconds of atime, mtime, ctime, birthtime.
#[cfg(unix)]
fn numbers(m: &Metadata) -> [f64; 18] {
    use std::os::unix::fs::MetadataExt as _;
    let born = m
        .created()
        .ok()
        .map(|t| match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => (d.as_secs() as f64, f64::from(d.subsec_nanos())),
            Err(e) => (-(e.duration().as_secs_f64()), 0.0),
        })
        .unwrap_or((0.0, 0.0));
    [
        m.dev() as f64,
        f64::from(m.mode()),
        m.nlink() as f64,
        f64::from(m.uid()),
        f64::from(m.gid()),
        m.rdev() as f64,
        m.blksize() as f64,
        m.ino() as f64,
        m.size() as f64,
        m.blocks() as f64,
        m.atime() as f64,
        m.atime_nsec() as f64,
        m.mtime() as f64,
        m.mtime_nsec() as f64,
        m.ctime() as f64,
        m.ctime_nsec() as f64,
        born.0,
        born.1,
    ]
}

/// (see the unix form) The mode is libuv's: the kind, and read and write for all.
#[cfg(windows)]
fn numbers(m: &Metadata) -> [f64; 18] {
    let t = m.file_type();
    let kind = if t.is_symlink() {
        0o120_000
    } else if t.is_dir() {
        0o040_000
    } else {
        0o100_000
    };
    let rights = if m.permissions().readonly() {
        0o444
    } else {
        0o666
    };
    let (a, w, c) = (time(m.accessed()), time(m.modified()), time(m.created()));
    let size = if t.is_dir() { 0 } else { m.len() };
    [
        0.0,
        f64::from(kind | rights),
        1.0,
        0.0,
        0.0,
        0.0,
        4096.0,
        0.0,
        size as f64,
        size.div_ceil(512) as f64,
        a.0,
        a.1,
        w.0,
        w.1,
        w.0,
        w.1,
        c.0,
        c.1,
    ]
}

fn stat_record<'s>(cx: &mut Cx<'s>, m: &Metadata) -> Local<'s> {
    cx.new_record(&numbers(m).map(Local::number)).into()
}

/// `n.stat(path, link, noThrow)`: the numbers of the file (of the link itself with `link`);
/// undefined with `noThrow` if there is no such file.
fn host_stat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let link = args.get(1).as_bool() == Some(true);
    let r = if link {
        std::fs::symlink_metadata(&path.at)
    } else {
        std::fs::metadata(&path.at)
    };
    match r {
        Ok(m) => Ok(stat_record(cx, &m)),
        Err(e) => {
            let uv = uv_of(&e);
            let none = uv.0 == "ENOENT" || (!link && uv.0 == "ENOTDIR");
            if none && args.get(2).as_bool() == Some(true) {
                return Ok(Local::undefined());
            }
            Err(path.fail_uv(cx, uv, if link { "lstat" } else { "stat" }))
        }
    }
}

/// `n.fstat(fd)`.
fn host_fstat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    match shared(cx)?.files.stat(fd) {
        Ok(m) => Ok(stat_record(cx, &m)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "fstat", None)),
    }
}

// ---- directories ---------------------------------------------------------------------------------

/// libuv's kind of a directory entry (`UV_DIRENT_*`).
fn kind_of(t: std::fs::FileType) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        if t.is_fifo() {
            return 4;
        }
        if t.is_socket() {
            return 5;
        }
        if t.is_char_device() {
            return 6;
        }
        if t.is_block_device() {
            return 7;
        }
    }
    if t.is_symlink() {
        3
    } else if t.is_dir() {
        2
    } else {
        1
    }
}

/// A row of a folder: its name and its kind ([`kind_of`]; 0 = not asked).
type Entry = (std::ffi::OsString, i32);

/// `n.readdir(path, kinds)`: an Array of the names; with `kinds`, the names and the kinds in turn.
/// The names are in the order of their bytes on unix (libuv sorts them), else in the order of the
/// system.
fn host_readdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let kinds = args.get(1).as_bool() == Some(true);
    let entries = std::fs::read_dir(&path.at).and_then(|dir| {
        dir.map(|entry| {
            let entry = entry?;
            let kind = if kinds {
                kind_of(entry.file_type()?)
            } else {
                0
            };
            Ok((entry.file_name(), kind))
        })
        .collect::<std::io::Result<Vec<Entry>>>()
    });
    let mut entries = match entries {
        Ok(e) => e,
        Err(e) => {
            // (libuv on Windows looks at the kind of the path)
            let file = cfg!(windows) && path.at.is_file();
            let uv = if file { uv("ENOTDIR") } else { uv_of(&e) };
            return Err(path.fail_uv(cx, uv, "scandir"));
        }
    };
    if cfg!(unix) {
        entries.sort_unstable();
    }
    let list = cx.new_array();
    let mut i = 0;
    for (name, kind) in &entries {
        let name = cx.new_string(&name.to_string_lossy())?;
        cx.create_data_property_index_or_throw(list, i, name)?;
        i += 1;
        if kinds {
            cx.create_data_property_index_or_throw(list, i, Local::int32(*kind))?;
            i += 1;
        }
    }
    Ok(list.into())
}

/// `n.mkdir(path, mode, recursive)`: with `recursive` the first directory made, or undefined.
fn host_mkdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let recursive = args.get(2).as_bool() == Some(true);
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(args.get(1).as_number().unwrap_or(511.0) as u32);
    }
    let mut first: Option<PathBuf> = None;
    if recursive && !path.given.is_empty() {
        let abs = std::path::absolute(&path.at).unwrap_or_else(|_| path.at.clone());
        first = abs
            .ancestors()
            .take_while(|a| !a.exists())
            .last()
            .map(Path::to_path_buf);
        builder.recursive(true);
    }
    match builder.create(&path.at) {
        Ok(()) => match first {
            Some(f) => {
                let text = f.display().to_string();
                // (node gives the path that it passed to the system: with the prefix on Windows)
                let text = if !cfg!(windows) || text.starts_with(r"\\?\") {
                    text
                } else if let Some(share) = text.strip_prefix(r"\\") {
                    format!(r"\\?\UNC\{share}")
                } else {
                    format!(r"\\?\{text}")
                };
                Ok(cx.new_string(&text)?.into())
            }
            None => Ok(Local::undefined()),
        },
        Err(e) => {
            // libuv on Windows: a name that no file can have; node: a file in place of a parent.
            let bad_name = cfg!(windows) && matches!(e.raw_os_error(), Some(123 | 267));
            let below_file =
                cfg!(windows) && recursive && path.at.ancestors().skip(1).any(|a| a.is_file());
            let uv = if bad_name {
                uv("EINVAL")
            } else if below_file {
                uv("ENOTDIR")
            } else {
                uv_of(&e)
            };
            Err(path.fail_uv(cx, uv, "mkdir"))
        }
    }
}

/// `n.readlink(path)`: the text of the link.
fn host_readlink<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match std::fs::read_link(&path.at) {
        Ok(p) => {
            let p = crate::module::plain(p);
            Ok(cx.new_string(&p.display().to_string())?.into())
        }
        Err(e) => Err(path.fail(cx, &e, "readlink")),
    }
}

/// `n.realpath(path)`: libuv's `uv_fs_realpath`.
fn host_realpath<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match std::fs::canonicalize(&path.at) {
        Ok(p) => {
            let p = crate::module::plain(p);
            Ok(cx.new_string(&p.display().to_string())?.into())
        }
        Err(e) => Err(path.fail(cx, &e, "realpath")),
    }
}

/// `n.rm(path, force)`: takes away a file, a link or a directory with all that is in it (`lib/fs.js`
/// checked the options). With `force` a path that is not there is no error.
fn host_rm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let force = args.get(1).as_bool() == Some(true);
    let r = match std::fs::symlink_metadata(&path.at) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(&path.at),
        Ok(_) => remove_file(&path.at),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) if force && e.kind() == std::io::ErrorKind::NotFound => Ok(Local::undefined()),
        Err(e) => Err(path.fail(cx, &e, "rm")),
    }
}

/// Takes away a file or a link. On Windows a link to a directory is a directory for the system.
fn remove_file(at: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        let dir_link = std::fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink_dir());
        if dir_link {
            return std::fs::remove_dir(at);
        }
    }
    std::fs::remove_file(at)
}

/// `n.unlink(path)`.
fn host_unlink<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match remove_file(&path.at) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(path.fail(cx, &e, "unlink")),
    }
}
