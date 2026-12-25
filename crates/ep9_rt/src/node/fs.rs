//! `node:fs` and `node:fs/promises`: the file operations.
//!
//! ```text
//!  fs.readFileSync(path, 'utf8')  ─► fs/front.rs: a usual call ─► std::fs, no JS file
//!  any other call of a sync form  ─► lib/fs.js: node's checks and errors ─► n.readFile ─► std::fs
//!  fs.readFile(path, cb)          ─► lib/fs_async.js: the checks now; each step (open, read, close)
//!                                    in the next POLL phase of the loop (n.later): no thread pool
//!  error of the system ─► error.rs: node's code, number and text
//!  numbers of open files ─► files.rs (`Shared::files`)
//!  each other function ─► more.rs (the exports) ─► lib/fs_more.js ... ─► ops.rs, dir.rs, cp.rs
//! ```
//!
//! The JS files are ports of the parts of node's files that ep9_rt has (MIT). A read with no encoding
//! gives a `Buffer`.
//!
//! A path is a string here, or a view of its bytes if they are no UTF-8 (unix): such bytes never become
//! text and then a path again, because their text (U+FFFD in place of a byte) is the name of another
//! file. A relative path is relative to `process.cwd()` (`RuntimeOptions::cwd`), not to the current
//! directory of the host.
//!
//! Not here: `fs.watch`, `fs.glob`, `fs.openAsBlob`, `fs.Utf8Stream` (a call throws an error that names
//! it), and on Windows a path of bytes that are no UTF-8 (throws).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod constants;
mod cp;
mod dir;
mod error;
mod files;
mod front;
mod more;
mod ops;

use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, Throw};

pub(crate) use self::dir::Dirs;
use self::error::{throw_uv, uv, uv_of};
pub(crate) use self::files::Files;
use super::{buffer, event_target, get, k_of, object_of, process, shared, throw_code};
use crate::keep;
use crate::web::buffer_source;

/// The `K.mods` key of the exports of `node:fs/promises`: both modules are made together.
const PROMISES: &str = "node:fs/promises";

/// The most bytes that `readFile` reads (node's `kIoMaxLength`).
const IO_MAX: u64 = 0x7FFF_FFFF;

/// Makes `node:fs` and `node:fs/promises`; gives the exports of `name`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let (exports, promises) = front::make(cx, k)?;
    // Both ids now, so each keeps its object whatever user code writes to `fs.promises`.
    keep::mods_set(cx, k, "node:fs", exports.into())?;
    keep::mods_set(cx, k, PROMISES, promises.into())?;
    Ok(if name == PROMISES { promises } else { exports }.into())
}

/// `n` of `lib/fs.js` and `lib/fs_async.js`: the functions here, and the bits of the open flags.
fn host_object<'s>(cx: &mut Cx<'s>, k: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 27] = [
        ("errors", 0, event_target::host_errors),
        ("process", 0, event_target::host_process),
        ("buffer", 0, host_buffer),
        ("path", 0, host_path),
        ("fileURLToPath", 1, host_file_url_to_path),
        ("later", 1, host_later),
        ("open", 3, host_open),
        ("close", 1, host_close),
        ("fstat", 2, host_fstat),
        ("checkSize", 1, host_check_size),
        ("stat", 4, host_stat),
        ("read", 5, host_read),
        ("write", 5, host_write),
        ("readFile", 2, host_read_file),
        ("readFileUtf8", 2, host_read_file_utf8),
        ("writeFile", 4, host_write_file),
        ("sync", 1, host_sync),
        ("exists", 1, host_exists),
        ("readdir", 3, host_readdir),
        ("readlink", 1, ops::host_readlink),
        ("mkdir", 3, host_mkdir),
        ("realpath", 3, host_realpath),
        ("rm", 4, host_rm),
        ("unlink", 1, host_unlink),
        ("isWindows", 0, host_is_windows),
        ("isArrayBufferView", 1, host_is_view),
        ("isUint8Array", 1, host_is_uint8_array),
    ];
    let n = object_of(cx, &table, k)?;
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
    Ok(n)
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

/// `n.later(f)`: calls `f` in the next POLL phase of the loop: a step of a file operation.
fn host_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let entry = cx.new_record(&[args.get(0)]);
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    keep::store(cx, k, id, entry)?;
    rt.lp.start_op(id);
    Ok(Local::undefined())
}

fn host_is_view<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(process::is_view(cx, args.get(0))))
}

fn host_is_uint8_array<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is = cx.typed_array_element(args.get(0)) == Some(buffer::UINT8);
    Ok(Local::boolean(is))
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
/// `given`, the path as given. On Windows `at` is node's form (`path.toNamespacedPath`): with the
/// prefix `\\?\` the system takes each name as it is; without it `a.` and `a ` are the file `a`.
struct FsPath {
    at: PathBuf,
    given: OsString,
}

impl FsPath {
    fn of(cx: &mut Cx<'_>, given: OsString) -> JsResult<FsPath> {
        if cfg!(windows)
            && let Some(text) = given.to_str()
        {
            let at = super::path::with_cwd(cx, |c| {
                super::path_win32::to_namespaced_path(text, c).into()
            })?;
            return Ok(FsPath { at, given });
        }
        let path = Path::new(&given);
        // (the empty path stays: there is no such file)
        let at = if path.is_relative() && !given.is_empty() {
            shared(cx)?.proc.cwd.join(path)
        } else {
            path.to_path_buf()
        };
        Ok(FsPath { at, given })
    }

    /// Throws the error `e` of `syscall` on this path.
    fn fail(&self, cx: &mut Cx<'_>, e: &std::io::Error, syscall: &str) -> Throw {
        self.fail_uv(cx, uv_of(e), syscall)
    }

    fn fail_uv(&self, cx: &mut Cx<'_>, uv: error::Uv, syscall: &str) -> Throw {
        let shown = self.shown();
        throw_uv(cx, uv, syscall, Some(&shown))
    }

    /// The path that node shows in an error: as given; on Windows the full path.
    fn shown(&self) -> String {
        if cfg!(windows) {
            let full = crate::module::plain(self.at.clone());
            return full.display().to_string();
        }
        self.given.to_string_lossy().into_owned()
    }

    /// `fs.realpathSync` on unix in one step of the system, or `None` if node's walk must find the
    /// result (see [`host_realpath`]).
    fn real(&self) -> std::io::Result<Option<PathBuf>> {
        let text = self.resolved();
        let real = std::fs::canonicalize(&text)?;
        let same = !cfg!(target_os = "macos") || real == text;
        Ok(same.then_some(real))
    }

    /// The full path with `.` and `..` taken out of the text (node's `path.resolve`).
    fn resolved(&self) -> PathBuf {
        use std::path::Component as C;
        let mut out = PathBuf::new();
        for part in self.at.components() {
            match part {
                C::CurDir => {}
                C::ParentDir => {
                    out.pop();
                }
                part => out.push(part),
            }
        }
        out
    }
}

/// The path argument `v`: a string, or on unix the bytes of a view.
fn path_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<FsPath> {
    #[cfg(unix)]
    if process::is_view(cx, v) {
        let bytes = process::chunk_bytes(cx, v)?;
        return FsPath::of(cx, std::os::unix::ffi::OsStringExt::from_vec(bytes));
    }
    let given = super::string_arg(cx, v, "path")?;
    FsPath::of(cx, given.into())
}

fn int(v: Local<'_>) -> i32 {
    v.as_number().unwrap_or(0.0) as i32
}

/// The file number of the argument `v`. node's binding checks it: its errors have the plain head.
fn fd_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    let Some(n) = v.as_number() else {
        let mut got = super::received(cx, v);
        if cx.is_bigint(v) {
            got = got.replace("n)", ")");
        }
        // (the binding writes a symbol as it is, and its text ends at a NUL)
        if let Some(symbol) = got
            .strip_prefix("type symbol (")
            .and_then(|s| s.strip_suffix(')'))
        {
            got = symbol.to_owned();
        }
        let got = got.split('\0').next().unwrap_or_default().trim_end();
        let msg = format!("The \"fd\" argument must be of type number. Received {got}");
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            &msg,
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    let in_range = (0.0..=f64::from(i32::MAX)).contains(&n);
    if n.fract() != 0.0 || !in_range {
        let rule = if n.is_finite() && !in_range {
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

/// A place in a file: `None` for a number below 0 (the place of the file).
fn position<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<u64>> {
    if cx.is_bigint(v) {
        let text = cx.to_rust_string(v)?;
        return Ok(text.parse::<u64>().ok());
    }
    Ok(safe_position(v))
}

/// The place of a write, as node's binding reads it: a value that is no safe integer (a BigInt too)
/// is the place of the file.
fn safe_position(v: Local<'_>) -> Option<u64> {
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    let n = v.as_number()?;
    let whole = n.fract() == 0.0 && (0.0..=MAX_SAFE).contains(&n);
    whole.then_some(n as u64)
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
    match shared(cx)?.files.get(fd).and_then(|f| f.sync_all()) {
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
    let offset = args.get(2).as_number().unwrap_or(0.0) as u64;
    let length = args.get(3).as_number().unwrap_or(0.0) as u64;
    let (buffer, start, len) = view_bytes(cx, args.get(1))?;
    let count = len.saturating_sub(offset).min(length);
    let mut bytes: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(buffer, start + offset.min(len), count, &mut bytes)?;
    write_bytes(cx, args.get(0), &bytes, safe_position(args.get(4)))
}

/// One write to the file with the number `fd`; the count of bytes.
fn write_bytes<'s>(
    cx: &mut Cx<'s>,
    fd: Local<'s>,
    bytes: &[u8],
    at: Option<u64>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, fd)?;
    let rt = shared(cx)?;
    match rt.files.write(&rt.out, fd, bytes, at) {
        Ok(n) => Ok(Local::number(n as f64)),
        Err(e) => Err(error::throw_uv_of_js(cx, uv_of(&e), "write")),
    }
}

/// The bytes of the file `path`. `text`: they will be one string.
fn read_path(cx: &mut Cx<'_>, path: &FsPath, flags: i32, text: bool) -> JsResult<Vec<u8>> {
    let file = match files::open(&path.at, flags, 0o666) {
        Ok(f) => f,
        Err(e) => return Err(path.fail(cx, &e, "open")),
    };
    let size = files::size_of(&file);
    check_size(cx, size, text)?;
    files::read_rest(&file, size).map_err(|e| throw_uv(cx, uv_of(&e), "read", None))
}

/// node's limit of `readFile`. (For a `text` node reads all, and then the string is too long: 2 GiB
/// of UTF-8 are more units than a string has.)
fn check_size(cx: &mut Cx<'_>, size: u64, text: bool) -> JsResult<()> {
    if size <= IO_MAX {
        return Ok(());
    }
    if text {
        return Err(buffer::too_long(cx));
    }
    let msg = format!("File size ({size}) is greater than 2 GiB");
    Err(super::coded_error(
        cx,
        ErrorKind::RangeError,
        &msg,
        "ERR_FS_FILE_TOO_LARGE",
    ))
}

/// `n.checkSize(fd)`: throws if the file is too large for `readFile`.
fn host_check_size<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    match shared(cx)?.files.get(fd) {
        Ok(f) => check_size(cx, files::size_of(&f), false)?,
        Err(e) => return Err(throw_uv(cx, uv_of(&e), "fstat", None)),
    }
    Ok(Local::undefined())
}

/// The bytes of a whole file: of a path (text, or bytes that are no UTF-8), or of an open file by its
/// number (`first`: the system call that finds out that the number has no file).
fn read_whole<'s>(cx: &mut Cx<'s>, args: &Args<'s>, first: &str, text: bool) -> JsResult<Vec<u8>> {
    let what = args.get(0);
    if what.as_number().is_none() {
        let path = path_of(cx, what)?;
        return read_path(cx, &path, int(args.get(1)), text);
    }
    // (the binding of node that reads a text takes a number below 0 as a file that is not there)
    let fd = if text { int(what) } else { fd_of(cx, what)? };
    let rt = shared(cx)?;
    match rt.files.get(fd) {
        Ok(f) => check_size(cx, files::size_of(&f), text)?,
        Err(e) => return Err(throw_uv(cx, uv_of(&e), first, None)),
    }
    let r = rt.files.read_all(fd);
    r.map_err(|e| throw_uv(cx, uv_of(&e), "read", None))
}

/// `n.readFile(path | fd, flags)`: a Buffer.
fn host_read_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = read_whole(cx, &args, "fstat", false)?;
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
    let bytes = read_whole(cx, &args, "read", true)?;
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
    if what.as_number().is_some() {
        // (as in `read_whole`: a number below 0 is EBADF)
        let fd = int(what);
        let rt = shared(cx)?;
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            match rt.files.write(&rt.out, fd, rest, None) {
                Ok(n) => rest = rest.get(n..).unwrap_or_default(),
                Err(e) => return Err(throw_uv(cx, uv_of(&e), "write", None)),
            }
        }
        return Ok(Local::undefined());
    }
    let path = path_of(cx, what)?;
    let mode = args.get(3).as_number().unwrap_or(0.0) as u32;
    write_path(cx, &path, &bytes, int(args.get(2)), mode, true)?;
    Ok(Local::undefined())
}

/// Writes `bytes` to the file `path`. `binding`: node writes with one call of its binding, whose error
/// names the path; else its JS part writes, as `fs.writeSync`.
fn write_path(
    cx: &mut Cx<'_>,
    path: &FsPath,
    bytes: &[u8],
    flags: i32,
    mode: u32,
    binding: bool,
) -> JsResult<()> {
    let mut file = match files::open(&path.at, flags, mode) {
        Ok(f) => f,
        Err(e) => return Err(path.fail(cx, &e, "open")),
    };
    match file.write_all(bytes).map_err(files::write_error) {
        Ok(()) => Ok(()),
        Err(e) if binding => Err(path.fail(cx, &e, "write")),
        Err(e) => Err(error::throw_uv_of_js(cx, uv_of(&e), "write")),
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
fn time(t: std::io::Result<std::time::SystemTime>) -> (i128, i128) {
    const SECOND: i128 = 1_000_000_000;
    let nanos = match t.map(|t| t.duration_since(std::time::UNIX_EPOCH)) {
        Ok(Ok(after)) => after.as_nanos().cast_signed(),
        Ok(Err(before)) => -before.duration().as_nanos().cast_signed(),
        Err(_) => 0,
    };
    (nanos.div_euclid(SECOND), nanos.rem_euclid(SECOND))
}

/// The 18 numbers of a `Stats` in the order of node's binding: dev, mode, nlink, uid, gid, rdev,
/// blksize, ino, size, blocks, then the seconds and nanoseconds of atime, mtime, ctime, birthtime.
type Numbers = [i128; 18];

#[cfg(unix)]
fn numbers(m: &Metadata) -> Numbers {
    use std::os::unix::fs::MetadataExt as _;
    let born = time(m.created());
    [
        m.dev().into(),
        m.mode().into(),
        m.nlink().into(),
        m.uid().into(),
        m.gid().into(),
        m.rdev().into(),
        m.blksize().into(),
        m.ino().into(),
        m.size().into(),
        m.blocks().into(),
        m.atime().into(),
        m.atime_nsec().into(),
        m.mtime().into(),
        m.mtime_nsec().into(),
        m.ctime().into(),
        m.ctime_nsec().into(),
        born.0,
        born.1,
    ]
}

/// (see the unix form) The mode is libuv's: the kind, and read and write for all. `id`: what std has no
/// stable form of (None: the system did not say it).
#[cfg(windows)]
fn numbers(m: &Metadata, id: Option<ep9_os::files::FileId>) -> Numbers {
    /// The steps of 100 ns between 1601 and 1970.
    const EPOCH: i128 = 116_444_736_000_000_000;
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
    let changed = id.map_or(w, |id| {
        let steps = i128::from(id.changed) - EPOCH;
        (
            steps.div_euclid(10_000_000),
            steps.rem_euclid(10_000_000) * 100,
        )
    });
    let size = if t.is_dir() { 0 } else { m.len() };
    [
        id.map_or(0, |id| id.device.into()),
        kind | rights,
        id.map_or(1, |id| id.links.into()),
        0,
        0,
        0,
        4096,
        id.map_or(0, |id| id.index.into()),
        size.into(),
        size.div_ceil(512).into(),
        a.0,
        a.1,
        w.0,
        w.1,
        changed.0,
        changed.1,
        c.0,
        c.1,
    ]
}

/// The numbers of the file `at`; of a link itself with `link`.
fn numbers_at(at: &Path, link: bool) -> std::io::Result<Numbers> {
    #[cfg(windows)]
    {
        // One open file for all: std's `metadata` of a path opens it too.
        if let Ok(file) = ep9_os::files::open_for_attributes(at, !link)
            && let Ok(m) = file.metadata()
        {
            return Ok(numbers(&m, ep9_os::files::id(&file).ok()));
        }
    }
    let m = if link {
        std::fs::symlink_metadata(at)
    } else {
        std::fs::metadata(at)
    };
    #[cfg(windows)]
    return m.map(|m| numbers(&m, None));
    #[cfg(unix)]
    m.map(|m| numbers(&m))
}

/// The numbers of an open file.
fn numbers_of(file: &std::fs::File) -> std::io::Result<Numbers> {
    let m = file.metadata()?;
    #[cfg(windows)]
    return Ok(numbers(&m, ep9_os::files::id(file).ok()));
    #[cfg(unix)]
    Ok(numbers(&m))
}

/// The record of the numbers for `n.statsOf`; BigInts (64 bits with a sign, as in node) with `bigint`.
fn stat_record<'s>(cx: &mut Cx<'s>, numbers: &Numbers, bigint: bool) -> JsResult<Local<'s>> {
    let mut items = numbers.map(|n| Local::number(n as f64));
    if bigint {
        for (item, n) in items.iter_mut().zip(numbers) {
            *item = cx.bigint_from_i128(i128::from(*n as i64))?;
        }
    }
    Ok(cx.new_record(&items).into())
}

/// `n.stat(path, link, noThrow, bigint)`: the numbers of the file (of the link itself with `link`);
/// undefined with `noThrow` if there is no such file.
fn host_stat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let link = args.get(1).as_bool() == Some(true);
    let no_throw = args.get(2).as_bool() == Some(true);
    let bigint = args.get(3).as_bool() == Some(true);
    let numbers = stat_numbers(cx, &path, link, no_throw, bigint)?;
    Ok(numbers.unwrap_or(Local::undefined()))
}

/// The record of the numbers of the file `path`, or `None` (see [`host_stat`]).
fn stat_numbers<'s>(
    cx: &mut Cx<'s>,
    path: &FsPath,
    link: bool,
    no_throw: bool,
    bigint: bool,
) -> JsResult<Option<Local<'s>>> {
    match numbers_at(&path.at, link) {
        Ok(numbers) => stat_record(cx, &numbers, bigint).map(Some),
        Err(e) => {
            let uv = uv_of(&e);
            let none = uv.0 == "ENOENT" || (!link && uv.0 == "ENOTDIR");
            if none && no_throw {
                return Ok(None);
            }
            Err(path.fail_uv(cx, uv, if link { "lstat" } else { "stat" }))
        }
    }
}

/// `n.fstat(fd, bigint)`.
fn host_fstat<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    match shared(cx)?.files.get(fd).and_then(|f| numbers_of(&f)) {
        Ok(numbers) => stat_record(cx, &numbers, args.get(1).as_bool() == Some(true)),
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
type Entry = (OsString, i32);

/// The form of a name in the result of [`host_readdir`].
#[derive(Clone, Copy, PartialEq)]
enum NameForm {
    /// Its text; a byte that is no UTF-8 is U+FFFD.
    Text,
    /// A Buffer of its bytes.
    Bytes,
    /// Its text, or a Buffer if it is no UTF-8.
    Exact,
}

/// `n.readdir(path, kinds, form)`: an Array of the names; with `kinds`, the names and the kinds in
/// turn; `form` is the number of a [`NameForm`]. The names are in the order of their bytes on unix
/// (libuv sorts them), else in the order of the system.
fn host_readdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let form = match int(args.get(2)) {
        1 => NameForm::Bytes,
        2 => NameForm::Exact,
        _ => NameForm::Text,
    };
    let k = cx.closure_data(args.callee());
    readdir_list(cx, k, &path, args.get(1).as_bool() == Some(true), form)
}

/// (see [`host_readdir`]) `k`: the keep table.
fn readdir_list<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s>,
    path: &FsPath,
    kinds: bool,
    form: NameForm,
) -> JsResult<Local<'s>> {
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
    names_and_kinds(cx, k, &entries, kinds, form)
}

/// The Array of the names of `entries`; with `kinds`, of the names and the kinds in turn.
fn names_and_kinds<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s>,
    entries: &[Entry],
    kinds: bool,
    form: NameForm,
) -> JsResult<Local<'s>> {
    let mut list = cx.late_array(entries.len() as u64 * if kinds { 2 } else { 1 });
    let mut i = 0;
    for (name, kind) in entries {
        let name = match (form, name.to_str()) {
            (NameForm::Text | NameForm::Exact, Some(name)) => cx.new_string(name)?.into(),
            (NameForm::Text, None) => cx.new_string(&name.to_string_lossy())?.into(),
            _ => bytes_of(cx, k, name)?,
        };
        cx.put_late(&mut list, i, name)?;
        i += 1;
        if kinds {
            cx.put_late(&mut list, i, Local::int32(*kind))?;
            i += 1;
        }
    }
    Ok(cx.end_late_array(list, i).into())
}

/// A Buffer of the bytes of a name or a path.
fn bytes_of<'s>(cx: &mut Cx<'s>, k: Local<'s>, name: &OsStr) -> JsResult<Local<'s>> {
    match k.as_object() {
        Some(k) => buffer::new_buffer(cx, k, name.as_encoded_bytes()),
        None => Err(cx.throw_type_error("ep9_rt: node:fs has no keep table")),
    }
}

/// `n.mkdir(path, mode, recursive)`: with `recursive` the first directory made, or undefined.
fn host_mkdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let mode = args.get(1).as_number().unwrap_or(511.0) as u32;
    mkdir_at(cx, &path, mode, args.get(2).as_bool() == Some(true))
}

/// (see [`host_mkdir`])
fn mkdir_at<'s>(cx: &mut Cx<'s>, path: &FsPath, mode: u32, recursive: bool) -> JsResult<Local<'s>> {
    if recursive {
        return match make_dirs(path, mode, &shared(cx)?.proc.cwd) {
            Ok(Some(first)) => Ok(cx.new_string(&first.to_string_lossy())?.into()),
            Ok(None) => Ok(Local::undefined()),
            Err(uv) => Err(path.fail_uv(cx, uv, "mkdir")),
        };
    }
    match make_dir(&path.at, mode) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(path.fail_uv(cx, mkdir_error(&e), "mkdir")),
    }
}

fn make_dir(at: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(mode).create(at)
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::create_dir(at)
    }
}

/// libuv on Windows: a name that no directory can have is EINVAL.
fn mkdir_error(e: &std::io::Error) -> error::Uv {
    if cfg!(windows) && matches!(e.raw_os_error(), Some(123 | 267)) {
        return uv("EINVAL");
    }
    uv_of(e)
}

/// node's `MKDirpSync`: makes `path` and the directories above it that are not there; the first one
/// made, in the text of the path as given (Windows: of the path that the system gets).
///
/// ```text
///  mkdir(p) ─► made ─► the next one of the list
///           ─► ENOENT ─► p and the text before its last separator go to the list
///           ─► EACCES, ENOSPC, ENOTDIR, EPERM ─► the error
///           ─► any other ─► a directory is there: the next one; else EEXIST (ENOTDIR for a parent)
/// ```
fn make_dirs(path: &FsPath, mode: u32, cwd: &Path) -> Result<Option<OsString>, error::Uv> {
    let whole = if cfg!(windows) {
        path.at.clone().into_os_string()
    } else {
        path.given.clone()
    };
    /// A directory to make. True: its parent was made, or was there.
    type Step = (OsString, bool);
    let mut first = None;
    let mut list: Vec<Step> = vec![(whole, false)];
    while let Some((next, again)) = list.pop() {
        // (the text "" stays: there is no such directory)
        let at = if next.is_empty() {
            PathBuf::new()
        } else {
            cwd.join(&next)
        };
        let uv = match make_dir(&at, mode) {
            Ok(()) => {
                first.get_or_insert(next);
                continue;
            }
            Err(e) => mkdir_error(&e),
        };
        match uv.0 {
            "EACCES" | "ENOSPC" | "ENOTDIR" | "EPERM" => return Err(uv),
            "ENOENT" => match parent_of(&next) {
                Some(parent) if !again => list.extend([(next, true), (parent, false)]),
                // (as `/proc/self/x`: the parent is there, and still there is no such file)
                _ => return Err(uv),
            },
            code => match std::fs::metadata(&at) {
                Ok(m) if m.is_dir() => {}
                Ok(_) if code == "EEXIST" && !list.is_empty() => return Err(error::uv("ENOTDIR")),
                Ok(_) => return Err(error::uv("EEXIST")),
                Err(e) => return Err(uv_of(&e)),
            },
        }
    }
    Ok(first)
}

/// The text of `path` before its last separator, as `MKDirpSync` cuts it.
fn parent_of(path: &OsStr) -> Option<OsString> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let bytes = path.as_bytes();
        let end = bytes.iter().rposition(|b| *b == b'/')?;
        Some(OsStr::from_bytes(bytes.get(..end)?).to_os_string())
    }
    #[cfg(not(unix))]
    {
        let (parent, _) = path.to_str()?.rsplit_once(std::path::MAIN_SEPARATOR)?;
        Some(parent.into())
    }
}

/// `n.realpath(path, raw, resolve)`: libuv's `uv_fs_realpath`; with `raw` a Buffer of the bytes. With
/// `resolve` it is `fs.realpathSync` on unix: `..` goes away in the text, before a link is looked at.
/// Undefined: node's walk in `lib/fs.js` must find the result. (macOS gives each name as it is on the
/// disk, node as the caller wrote it: `/USERS` stays `/USERS`. They agree if nothing changed.)
fn host_realpath<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let r = if args.get(2).as_bool() == Some(true) {
        path.real()
    } else {
        std::fs::canonicalize(&path.at).map(Some)
    };
    match r {
        Ok(None) => Ok(Local::undefined()),
        Ok(Some(p)) => {
            let p = crate::module::plain(p);
            if args.get(1).as_bool() == Some(true) {
                let k = cx.closure_data(args.callee());
                return bytes_of(cx, k, p.as_os_str());
            }
            Ok(cx.new_string(&p.to_string_lossy())?.into())
        }
        Err(e) => Err(path.fail(cx, &e, "realpath")),
    }
}

/// `n.rm(path, isDirectory, maxRetries, retryDelay)`: takes away a file, a link or a directory with all
/// that is in it (`lib/fs.js` checked the options; if the path must be there, it looked for it and gives
/// its kind). After an error of a busy file it tries again, `maxRetries` times; before the try i it waits
/// for i * `retryDelay` ms, on unix for whole seconds of them (node calls `sleep` there).
fn host_rm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let kind = match args.get(1).as_bool() {
        Some(dir) => Ok(dir),
        None => std::fs::symlink_metadata(&path.at).map(|m| m.is_dir()),
    };
    let mut left = int(args.get(2));
    let delay = u64::try_from(int(args.get(3))).unwrap_or(0);
    let mut turn = 1;
    let r = loop {
        let r = match &kind {
            Ok(true) => std::fs::remove_dir_all(&path.at),
            Ok(false) => remove_file(&path.at),
            Err(e) if uv_of(e).0 == "ENOTDIR" => Ok(()),
            Err(_) => break kind.map(|_| ()),
        };
        match r {
            Err(e) if left > 0 && can_try_again(&e) => {
                let wait = delay * turn;
                let wait = if cfg!(unix) { wait / 1000 * 1000 } else { wait };
                std::thread::sleep(std::time::Duration::from_millis(wait));
                (left, turn) = (left - 1, turn + 1);
            }
            r => break r,
        }
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Local::undefined()),
        Err(e) => Err(error::throw_rm(cx, uv_of(&e), &path.shown())),
    }
}

/// The errors after which `rmSync` tries again.
fn can_try_again(e: &std::io::Error) -> bool {
    let code = uv_of(e).0;
    matches!(code, "EBUSY" | "EMFILE" | "ENFILE" | "ENOTEMPTY" | "EPERM")
        || (cfg!(windows) && code == "EACCES")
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
    unlink_at(cx, &path)
}

/// (see [`host_unlink`])
fn unlink_at<'s>(cx: &mut Cx<'s>, path: &FsPath) -> JsResult<Local<'s>> {
    match remove_file(&path.at) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(path.fail(cx, &e, "unlink")),
    }
}
