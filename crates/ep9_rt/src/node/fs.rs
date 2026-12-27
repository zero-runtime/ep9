//! `node:fs` and `node:fs/promises`: the file operations.
//!
//! ```text
//!  fs.readFileSync(path, 'utf8')  ─► fs/front.rs: a usual call ─► std::fs, no JS file
//!  any other call of a sync form  ─► lib/fs.js: node's checks and errors ─► n.readFile ─► std::fs
//!  fs.readFile(path, cb)          ─► lib/fs_async.js: the checks now; each step (open, size, a read
//!                                    of 512 KB at most, close) in the next POLL phase of the loop
//!                                    (n.later) on the JS thread; a call that would wait for another
//!                                    program (a pipe): work.rs
//!  error of the system ─► error.rs: node's code, number and text
//!  numbers of open files ─► files.rs (`Shared::files`)
//!  each other function ─► more.rs (the exports) ─► lib/fs_more.js ... ─► ops.rs, dir.rs, cp.rs,
//!                                    copy.rs, remove.rs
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
mod copy;
mod cp;
mod dir;
mod error;
mod files;
mod front;
mod more;
mod ops;
mod remove;
mod work;

use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local, Throw};

pub(crate) use self::dir::Dirs;
pub(crate) use self::error::text_of;
use self::error::{throw_uv, uv, uv_of};
use self::files::Whole;
pub(crate) use self::files::{Files, SharedNumbers};
pub(crate) use self::work::last_calls;
use self::work::{By, Call, Gave};
use super::{buffer, event_target, get, k_of, process, shared, throw_code};
use crate::keep;
use crate::web::buffer_source;

/// The code of libuv for an error of the system, and its number (`node/child.rs`).
pub(super) fn system_error(e: &std::io::Error) -> (&'static str, i32) {
    let (code, errno, _) = uv_of(e);
    (code, errno)
}

/// Throws the ENOENT of `syscall` on `path` (`node/dotenv.rs`).
pub(super) fn no_entry(cx: &mut Cx<'_>, syscall: &str, path: &str) -> Throw {
    throw_uv(cx, uv("ENOENT"), syscall, Some(path))
}

/// A second file on the open file `fd` (a stream of a child process).
pub(super) fn copy(rt: &crate::state::Shared, fd: i32) -> std::io::Result<std::fs::File> {
    rt.files.get(fd)?.try_clone()
}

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
    let n = cx.new_object();
    ops::functions! { cx, n, k,
        "errors" 0 event_target::host_errors;
        "process" 0 event_target::host_process;
        "buffer" 0 host_buffer;
        "path" 0 host_path;
        "fileURLToPath" 1 host_file_url_to_path;
        "later" 1 host_later;
        "folder" 1 host_folder;
        "open" 5 host_open;
        "close" 1 host_close;
        "fstat" 2 host_fstat;
        "fileSize" 1 host_file_size;
        "newBuffer" 1 host_new_buffer;
        "beginPieces" 1 host_begin_pieces;
        "nextPiece" 4 host_next_piece;
        "endPieces" 2 host_end_pieces;
        "dropPieces" 1 host_drop_pieces;
        "stat" 4 host_stat;
        "read" 7 host_read;
        "write" 7 host_write;
        "readFile" 2 host_read_file;
        "readFileUtf8" 2 host_read_file_utf8;
        "writeFile" 4 host_write_file;
        "sync" 3 host_sync;
        "exists" 1 host_exists;
        "readdir" 3 host_readdir;
        "readlink" 1 ops::host_readlink;
        "mkdir" 4 host_mkdir;
        "realpath" 3 host_realpath;
        "rm" 4 host_rm;
        "unlink" 1 host_unlink;
        "isWindows" 0 host_is_windows;
        "isArrayBufferView" 1 host_is_view;
        "isUint8Array" 1 host_is_uint8_array;
    }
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

/// `n.folder()`: the number of the current directory. `n.folder(number)`: the runtime sees that one until
/// `n.folder(-1)` (`atCall` in `lib/fs.js`).
fn host_folder<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let cwd = &rt.proc.cwd;
    let Some(at) = args.get(0).as_int32() else {
        let at = rt.files.works.folder(cwd.now());
        return Ok(Local::number(at as f64));
    };
    let at = usize::try_from(at).ok();
    cwd.fix(at.and_then(|at| rt.files.works.folder_at(at)));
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

    /// `fs.realpathSync` in one step of the system, or `None` if node's walk must find the result (see
    /// [`host_realpath`]).
    fn real(&self) -> std::io::Result<Option<PathBuf>> {
        let text = self.resolved();
        let real = match std::fs::canonicalize(&text) {
            // (a drive of a driver can have no such name; the walk needs none)
            Err(_) if cfg!(windows) => return Ok(None),
            real => real?,
        };
        let same = cfg!(target_os = "linux") || real.as_os_str() == text.as_os_str();
        Ok(same.then(|| crate::module::plain(real)))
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

/// `n.open(path, flags, mode, step, id)`: the number of the file. `step`, `id`: see `work.rs`.
fn host_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let mode = args.get(2).as_number().unwrap_or(0.0) as u32;
    let flags = int(args.get(1));
    let made = work::by(cx, &args, 3, None, |_| {
        let open = files::open_waits(&path.at, flags).then(|| Call::Open {
            path: path.at.clone(),
            flags,
            mode,
        });
        open.ok_or(By::Here)
    })?;
    let file = match made {
        By::Thread(step) => return Ok(step),
        By::Made(Ok(Gave::File(file))) => Ok(file),
        By::Made(Err(e)) => Err(e),
        _ => files::open(&path.at, flags, mode),
    };
    match file {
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

/// `n.sync(fd, step, id)`: the bytes of the file go to the disk. `step`, `id`: see `work.rs`.
fn host_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ops::on_file(cx, &args, 1, "fsync", ep9_os::files::sync_all)
}

/// `n.read(fd, view, offset, length, position, step, id)`: reads into the bytes `offset..offset + length`
/// of the view; the count of bytes. `step`, `id`: see `work.rs`.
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
    let to = start + offset.min(len);
    let count = usize::try_from(room).unwrap_or(0);
    let made = read_by(cx, &args, 5, fd, count, at)?;
    let rt = shared(cx)?;
    let read = match made {
        By::Thread(step) => return Ok(step),
        By::Made(Ok(gave)) => {
            // (the view can be shorter now than at the call)
            let bytes = bytes_read(gave);
            let got = bytes.get(..count).unwrap_or(&bytes);
            cx.write_buffer_bytes(buffer, to, got)?;
            Ok(bytes.len())
        }
        By::Made(Err(e)) => Err(e),
        By::Here if cx.is_shared_array_buffer(buffer) => {
            // (another thread may use these bytes: no slice of Rust can stand on them)
            let mut bytes: Vec<u8> = vec![0; count];
            let read = rt.files.read(fd, &mut bytes, at);
            if let Ok(n) = read {
                let got = bytes.get(..n).unwrap_or(&bytes);
                cx.write_buffer_bytes(buffer, to, got)?;
            }
            read
        }
        By::Here => cx.fill_buffer_bytes(buffer, to, room, |bytes| rt.files.read(fd, bytes, at))?,
    };
    match read {
        Ok(n) => Ok(Local::number(n as f64)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "read", None)),
    }
}

/// Who makes a read of at most `count` bytes of the file `fd` at the place `at`? `step`: the place of the
/// argument `step` (`work.rs`).
fn read_by<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    step: usize,
    fd: i32,
    count: usize,
    at: Option<u64>,
) -> JsResult<By<'s>> {
    let way = (fd, false);
    work::by(cx, args, step, Some(way), |rt| {
        let works = &rt.files.works;
        // (no such file: the read says it. On Windows a call with no bytes waits too)
        let file = rt.files.get(fd).ok();
        let Some(file) = file.filter(|file| works.is_pipe(way, file)) else {
            return Err(By::Here);
        };
        if works.can_try(way, at) {
            let mut bytes: Vec<u8> = vec![0; count.min(files::PIECE_NO_SIZE)];
            if let Some(read) = ep9_os::files::read_now(&file, &mut bytes) {
                let read = files::read_result(read).map(|n| {
                    bytes.truncate(n);
                    Gave::Bytes(bytes)
                });
                return Err(By::Made(read));
            }
        }
        Ok(Call::Read {
            file,
            fd,
            count,
            at,
        })
    })
}

/// The most bytes of a write that the JS thread tries itself. (A pipe takes so many as a whole: POSIX.)
const AT_ONCE: usize = 512;

/// The bytes of a read that is made.
fn bytes_read(gave: Gave) -> Vec<u8> {
    let none: Vec<u8> = Vec::new();
    match gave {
        Gave::Bytes(bytes) => bytes,
        _ => none,
    }
}

/// Writes `bytes()` to the file of the first argument at the place `at`; the count of bytes, or `step` if a
/// thread writes. `step`: the place of that argument (`work.rs`).
fn write_by<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    step: usize,
    at: Option<u64>,
    bytes: impl FnOnce(&mut Cx<'s>) -> JsResult<Vec<u8>>,
) -> JsResult<std::io::Result<Local<'s>>> {
    // (the thread has them already)
    let written = args.get(step + 1).as_int32().is_some();
    let mut bytes: Vec<u8> = if written { Vec::new() } else { bytes(cx)? };
    let fd = fd_of(cx, args.get(0))?;
    let way = (fd, true);
    let made = work::by(cx, args, step, Some(way), |rt| {
        let works = &rt.files.works;
        let file = rt.files.get(fd).ok();
        let Some(file) = file.filter(|file| works.is_pipe(way, file)) else {
            return Err(By::Here);
        };
        // (the text of `console.log` that waits comes first; a captured output is no file)
        if matches!(fd, 1 | 2) && !matches!(rt.out.captured(), Ok(None)) {
            return Err(By::Here);
        }
        let mut from = 0;
        if works.can_try(way, at)
            && bytes.len() <= AT_ONCE
            && let Some(written) = ep9_os::files::write_now(&file, &bytes)
        {
            match written {
                Ok(n) if n < bytes.len() => from = n,
                r => return Err(By::Made(r.map(Gave::Count))),
            }
        }
        let parts = files::in_parts(&file, fd);
        Ok(Call::Write {
            file,
            fd,
            bytes: std::mem::take(&mut bytes),
            from,
            at,
            parts,
        })
    })?;
    let count = match made {
        By::Thread(step) => return Ok(Ok(step)),
        By::Made(Ok(Gave::Count(n))) => Ok(n),
        By::Made(Err(e)) => Err(e),
        _ => {
            let rt = shared(cx)?;
            rt.files.write(&rt.out, fd, &bytes, at)
        }
    };
    Ok(count.map(|n| Local::number(n as f64)))
}

/// The buffer, the offset and the length of a view.
fn view_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(Local<'s, JsObject>, u64, u64)> {
    match buffer_source(cx, v)? {
        Some(b) => Ok(b),
        None => Err(super::arg_type_error(cx, "buffer", "Buffer", v)),
    }
}

/// The error of a write whose bytes are not there any more. (node's thread has them from the call on; here a
/// program can take them away between the call and its turn.)
fn bytes_are_gone(cx: &mut Cx<'_>) -> Throw {
    let msg = "The buffer of a write was transferred or cut before its bytes were written";
    throw_code(cx, ErrorKind::TypeError, msg, "ERR_INVALID_STATE")
}

/// `n.write(fd, view, offset, length, position, step, id)`: writes these bytes of the view (one write of
/// the system); the count of bytes. `step`, `id`: see `work.rs`.
fn host_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let written = write_by(cx, &args, 5, safe_position(args.get(4)), |cx| {
        let offset = args.get(2).as_number().unwrap_or(0.0) as u64;
        let length = args.get(3).as_number().unwrap_or(0.0) as u64;
        let (buffer, start, len) = view_bytes(cx, args.get(1))?;
        let count = len.saturating_sub(offset).min(length);
        if count < length {
            return Err(bytes_are_gone(cx));
        }
        let mut bytes: Vec<u8> = Vec::new();
        cx.read_buffer_bytes(buffer, start + offset, count, &mut bytes)?;
        Ok(bytes)
    })?;
    written.map_err(|e| error::throw_uv_of_js(cx, uv_of(&e), "write"))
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

/// Opens the file `path` to read it as a whole.
fn open_whole(cx: &mut Cx<'_>, path: &FsPath, flags: i32) -> JsResult<Whole> {
    match files::open(&path.at, flags, 0o666) {
        Ok(f) => Ok(Whole::new(f)),
        Err(e) => Err(path.fail(cx, &e, "open")),
    }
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

/// The Buffer of a whole file: node's `readFileSync` with no encoding.
fn whole_buffer<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, file: &Whole) -> JsResult<Local<'s>> {
    check_size(cx, file.size(), false)?;
    let made = if file.size() == 0 {
        match file.to_end() {
            Ok(bytes) => Ok(buffer::new_buffer(cx, k, &bytes)?),
            Err(e) => Err(e),
        }
    } else {
        buffer::filled_buffer(cx, k, file.size(), |bytes| file.fill(bytes))?
    };
    made.map_err(|e| throw_uv(cx, uv_of(&e), "read", None))
}

/// The text of a whole file. In utf8 it is all that is there to the end (node's `readFileUtf8`), else
/// the text of the bytes of [`whole_buffer`].
fn whole_text<'s>(cx: &mut Cx<'s>, file: &Whole, enc: buffer::Enc) -> JsResult<Local<'s>> {
    let utf8 = enc == buffer::Enc::Utf8;
    check_size(cx, file.size(), utf8)?;
    match if utf8 { file.to_end() } else { file.bytes() } {
        Ok(bytes) => buffer::bytes_text(cx, bytes, enc),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "read", None)),
    }
}

/// The file of `n.readFile` and `n.readFileUtf8`: a path (text, or bytes that are no UTF-8), or the
/// number of an open file. `first`: the system call that finds out that the number has no file.
fn whole_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>, first: &str) -> JsResult<Whole> {
    let what = args.get(0);
    if what.as_number().is_none() {
        let path = path_of(cx, what)?;
        return open_whole(cx, &path, int(args.get(1)));
    }
    // (the binding of node that reads a text takes a number below 0 as a file that is not there)
    let fd = if first == "read" {
        int(what)
    } else {
        fd_of(cx, what)?
    };
    let file = shared(cx)?.files.whole(fd);
    file.map_err(|e| throw_uv(cx, uv_of(&e), first, None))
}

/// `n.readFile(path | fd, flags)`: a Buffer.
fn host_read_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let file = whole_of(cx, &args, "fstat")?;
    let k = k_of(cx, &args)?;
    whole_buffer(cx, k, &file)
}

/// `n.readFileUtf8(path | fd, flags)`: the text.
fn host_read_file_utf8<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let file = whole_of(cx, &args, "read")?;
    whole_text(cx, &file, buffer::Enc::Utf8)
}

// ---- a whole file in pieces (`lib/fs_async.js`) --------------------------------------------------

/// `n.fileSize(fd)`: the size of the file, 0 if it has none; throws if it is too large for
/// `readFile`.
fn host_file_size<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    match shared(cx)?.files.get(fd) {
        Ok(f) => {
            let size = files::size_of_open(&f);
            check_size(cx, size, false)?;
            Ok(Local::number(size as f64))
        }
        Err(e) => Err(throw_uv(cx, uv_of(&e), "fstat", None)),
    }
}

/// `n.newBuffer(size)`: a Buffer of `size` zeros with its own ArrayBuffer.
fn host_new_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let size = args.get(0).as_number().unwrap_or(0.0) as u64;
    match buffer::filled_buffer(cx, k, size, |b| Ok::<_, Infallible>(b.len()))? {
        Ok(buffer) => Ok(buffer),
        Err(e) => match e {},
    }
}

/// `n.beginPieces(size)`: the id of a file that is gathered in Rust ([`Files::begin_pieces`]).
fn host_begin_pieces<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let size = args.get(0).as_number().unwrap_or(0.0) as u64;
    Ok(Local::int32(shared(cx)?.files.begin_pieces(size)))
}

/// `n.nextPiece(id, fd, step, stepId)`: true at the end of the file. An error ends `id`. `step`, `stepId`:
/// see `work.rs`.
fn host_next_piece<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(1))?;
    let id = int(args.get(0));
    let made = read_by(cx, &args, 2, fd, files::PIECE_NO_SIZE, None)?;
    let files = &shared(cx)?.files;
    let end = match made {
        By::Thread(step) => return Ok(step),
        By::Made(Ok(gave)) => Ok(files.add_piece(id, &bytes_read(gave))),
        By::Made(Err(e)) => {
            drop(files.end_pieces(id));
            Err(e)
        }
        By::Here => files.next_piece(id, fd),
    };
    match end {
        Ok(end) => Ok(Local::boolean(end)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "read", None)),
    }
}

/// `n.endPieces(id, text)`: ends `id`; its bytes as a text in utf8, or as a Buffer.
fn host_end_pieces<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = shared(cx)?.files.end_pieces(int(args.get(0)));
    if args.get(1).as_bool() == Some(true) {
        return buffer::bytes_text(cx, bytes, buffer::Enc::Utf8);
    }
    let k = k_of(cx, &args)?;
    buffer::new_buffer(cx, k, &bytes)
}

/// `n.dropPieces(id)`: ends `id`, if it did not end.
fn host_drop_pieces<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    drop(shared(cx)?.files.end_pieces(int(args.get(0))));
    Ok(Local::undefined())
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

/// Writes `bytes` to the file `path`. `binding`: node writes with one call of its binding; else its JS
/// part writes, as `fs.writeSync`. The error of a write names no path; only the order of its
/// properties is another one.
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
        Err(e) if binding => Err(throw_uv(cx, uv_of(&e), "write", None)),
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
fn time(t: std::io::Result<std::time::SystemTime>) -> (i64, i64) {
    let parts = |d: std::time::Duration| (d.as_secs().cast_signed(), i64::from(d.subsec_nanos()));
    match t.map(|t| t.duration_since(std::time::UNIX_EPOCH)) {
        Ok(Ok(after)) => parts(after),
        // (the nanoseconds go forward from the second before)
        Ok(Err(before)) => match parts(before.duration()) {
            (seconds, 0) => (-seconds, 0),
            (seconds, nanos) => (-seconds - 1, 1_000_000_000 - nanos),
        },
        Err(_) => (0, 0),
    }
}

/// The 18 numbers of a `Stats` in the order of node's binding: dev, mode, nlink, uid, gid, rdev,
/// blksize, ino, size, blocks, then the seconds and nanoseconds of atime, mtime, ctime, birthtime.
/// The bits of 64: [`UNSIGNED`] says which have no sign.
type Numbers = [i64; 18];

/// dev, rdev and ino can use all 64 bits.
const UNSIGNED: [usize; 3] = [0, 5, 7];

#[cfg(unix)]
fn numbers(m: &Metadata) -> Numbers {
    use std::os::unix::fs::MetadataExt as _;
    let born = time(m.created());
    [
        m.dev().cast_signed(),
        m.mode().into(),
        m.nlink().cast_signed(),
        m.uid().into(),
        m.gid().into(),
        m.rdev().cast_signed(),
        m.blksize().cast_signed(),
        m.ino().cast_signed(),
        m.size().cast_signed(),
        m.blocks().cast_signed(),
        m.atime(),
        m.atime_nsec(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
        born.0,
        born.1,
    ]
}

/// (see the unix form) The mode is libuv's: the kind, and read and write for all. `id`: what std has no
/// stable form of (None: the system did not say it). `at`: the path of a link, whose size is the length of
/// its text.
#[cfg(windows)]
fn numbers(m: &Metadata, id: Option<ep9_os::files::FileId>, at: Option<&Path>) -> Numbers {
    /// The steps of 100 ns between 1601 and 1970.
    const EPOCH: i64 = 116_444_736_000_000_000;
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
        let steps = id.changed - EPOCH;
        (
            steps.div_euclid(10_000_000),
            steps.rem_euclid(10_000_000) * 100,
        )
    });
    let text = at.filter(|_| t.is_symlink()).map(std::fs::read_link);
    let size = match text {
        Some(Ok(text)) => crate::module::plain(text).as_os_str().len() as u64,
        _ if t.is_dir() => 0,
        _ => m.len(),
    };
    [
        id.map_or(0, |id| id.device.cast_signed()),
        kind | rights,
        id.map_or(1, |id| id.links.cast_signed()),
        0,
        0,
        0,
        4096,
        id.map_or(0, |id| id.index.cast_signed()),
        size.cast_signed(),
        size.div_ceil(512).cast_signed(),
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
            return Ok(numbers(&m, ep9_os::files::id(&file).ok(), Some(at)));
        }
    }
    let m = if link {
        std::fs::symlink_metadata(at)
    } else {
        std::fs::metadata(at)
    };
    #[cfg(windows)]
    return m.map(|m| numbers(&m, None, Some(at)));
    #[cfg(unix)]
    m.map(|m| numbers(&m))
}

/// The numbers of an open file.
fn numbers_of(file: &std::fs::File) -> std::io::Result<Numbers> {
    #[cfg(windows)]
    if ep9_os::files::is_pipe(file, false) {
        return Ok(numbers_of_a_pipe(file));
    }
    let m = file.metadata()?;
    #[cfg(windows)]
    return Ok(numbers(&m, ep9_os::files::id(file).ok(), None));
    #[cfg(unix)]
    Ok(numbers(&m))
}

/// The numbers of an open pipe or terminal are those of libuv, which asks nothing about it. A question would wait
/// while a thread or another program reads the pipe.
#[cfg(windows)]
fn numbers_of_a_pipe(file: &std::fs::File) -> Numbers {
    use std::os::windows::io::AsRawHandle as _;
    // (S_IFIFO and FILE_DEVICE_NAMED_PIPE, S_IFCHR and FILE_DEVICE_CONSOLE)
    let (kind, device) = if ep9_os::files::is_pipe(file, true) {
        (0o010_000, 0x11)
    } else {
        (0o020_000, 0x50)
    };
    let mut out: Numbers = [0; 18];
    let known = [
        (1, kind),
        (2, 1),
        (5, device << 16),
        (7, file.as_raw_handle().addr() as i64),
    ];
    for (at, n) in known {
        if let Some(place) = out.get_mut(at) {
            *place = n;
        }
    }
    out
}

/// The record of the numbers for `n.statsOf`; BigInts (64 bits with a sign, as in node) with `bigint`.
fn stat_record<'s>(cx: &mut Cx<'s>, numbers: &Numbers, bigint: bool) -> JsResult<Local<'s>> {
    let mut items = numbers.map(|n| Local::number(n as f64));
    for i in UNSIGNED {
        if let (Some(item), Some(n)) = (items.get_mut(i), numbers.get(i)) {
            *item = Local::number(n.cast_unsigned() as f64);
        }
    }
    if bigint {
        for (item, n) in items.iter_mut().zip(numbers) {
            *item = cx.bigint_from_i128((*n).into())?;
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

/// `n.mkdir(path, mode, recursive, async)`: with `recursive` the first directory made, or undefined.
fn host_mkdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let mode = args.get(1).as_number().unwrap_or(511.0) as u32;
    if args.get(2).as_bool() == Some(true) {
        return mkdir_all(cx, &path, mode, args.get(3).as_bool() == Some(true));
    }
    mkdir_at(cx, &path, mode, false)
}

/// (see [`host_mkdir`])
fn mkdir_at<'s>(cx: &mut Cx<'s>, path: &FsPath, mode: u32, recursive: bool) -> JsResult<Local<'s>> {
    if recursive {
        return mkdir_all(cx, path, mode, false);
    }
    match make_dir(&path.at, mode) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(path.fail_uv(cx, mkdir_error(&e), "mkdir")),
    }
}

/// Makes `path` and the directories above it; the first one made. `later`: the async forms, whose error
/// names the directory that failed, and that take a link to nothing for no directory.
fn mkdir_all<'s>(cx: &mut Cx<'s>, path: &FsPath, mode: u32, later: bool) -> JsResult<Local<'s>> {
    match make_dirs(path, mode, &shared(cx)?.proc.cwd, later) {
        Ok(Some(first)) => Ok(cx.new_string(&first.to_string_lossy())?.into()),
        Ok(None) => Ok(Local::undefined()),
        Err((uv, at)) if later => {
            let at = crate::module::plain(at.into());
            Err(throw_uv(cx, uv, "mkdir", Some(&at.to_string_lossy())))
        }
        Err((uv, _)) => Err(path.fail_uv(cx, uv, "mkdir")),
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
fn make_dirs(
    path: &FsPath,
    mode: u32,
    cwd: &Path,
    later: bool,
) -> Result<Option<OsString>, (error::Uv, OsString)> {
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
            "EACCES" | "ENOSPC" | "ENOTDIR" | "EPERM" => return Err((uv, next)),
            "ENOENT" => match parent_of(&next) {
                Some(parent) if !again => list.extend([(next, true), (parent, false)]),
                // (as `/proc/self/x`: the parent is there, and still there is no such file)
                _ => return Err((uv, next)),
            },
            code => {
                let below = code == "EEXIST" && !list.is_empty();
                match std::fs::metadata(&at) {
                    Ok(m) if m.is_dir() => {}
                    Ok(_) if below => return Err((error::uv("ENOTDIR"), next)),
                    Ok(_) => return Err((error::uv("EEXIST"), next)),
                    Err(_) if below && later => return Err((error::uv("ENOTDIR"), next)),
                    Err(e) => return Err((uv_of(&e), next)),
                }
            }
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
/// `resolve` it is `fs.realpathSync`: `..` goes away in the text, before a link is looked at.
/// Undefined: node's walk in `lib/fs.js` must find the result. (macOS and Windows give each name as it
/// is on the disk, node as the caller wrote it: `/USERS` stays `/USERS`. They agree if nothing changed.)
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
        std::fs::canonicalize(&path.at).map(|p| Some(crate::module::plain(p)))
    };
    match r {
        Ok(None) => Ok(Local::undefined()),
        Ok(Some(p)) => {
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
            // (the C++ library of macOS tries to take away the folder after an error in it too, so its
            // error is that of the last step: the folder is not empty)
            Ok(true) if cfg!(target_os = "macos") => {
                std::fs::remove_dir_all(&path.at).or_else(|_| std::fs::remove_dir(&path.at))
            }
            // (Windows, the C++ library: first the folder itself. One that is in use, as the current folder,
            // refuses, and keeps its files.)
            Ok(true) if cfg!(windows) => match ep9_os::files::remove_dir(&path.at) {
                Err(e) if uv_of(&e).0 == "ENOTEMPTY" => std::fs::remove_dir_all(&path.at),
                r => r,
            },
            Ok(true) => std::fs::remove_dir_all(&path.at),
            Ok(false) => remove_file(&path.at),
            Err(e) if uv_of(e).0 == "ENOTDIR" => Ok(()),
            Err(_) => break kind.map(|_| ()),
        };
        match r {
            Err(e) if left > 0 && can_try_again(&e) => {
                let wait = delay * turn;
                let wait = if cfg!(unix) { wait / 1000 * 1000 } else { wait };
                sleep(std::time::Duration::from_millis(wait));
                (left, turn) = (left - 1, turn + 1);
            }
            r => break r,
        }
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        // (the code, not `ErrorKind::NotFound`: on Windows `a*` is no name of a file, another error)
        Err(e) if uv_of(&e).0 == "ENOENT" => Ok(Local::undefined()),
        Err(e) => Err(error::throw_rm(cx, uv_of(&e), &path.shown())),
    }
}

/// Waits. (Not `std::thread::sleep`: its function of the C library would be one more name that the loader
/// looks up at each start.)
fn sleep(time: std::time::Duration) {
    let start = std::time::Instant::now();
    while let Some(rest) = time.checked_sub(start.elapsed()).filter(|t| !t.is_zero()) {
        std::thread::park_timeout(rest);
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
