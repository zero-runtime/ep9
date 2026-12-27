//! The bodies of the functions of `node:fs` that `fs.rs` does not have: one call of the system each, or
//! one removal. `lib/fs_more.js` makes the three forms of each function (sync, callback, promise) of it.
//!
//! They run on the JS thread, also in the async forms. What can take long there has a form in steps:
//! `rm` (`remove.rs`) and `copyFile` (`copy.rs`). What can wait for another program (a pipe) goes to a
//! thread (`work.rs`): `readv`, `writev` and on Windows `fsync` and its like here, `read`, `write` and `open` in
//! `fs.rs`.

use std::fs::File;
use std::io::{Error, ErrorKind as IoKind, Result};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ep9_os::files::{self, Times};
use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local, Throw};

use super::super::{host_load, k_of, shared, throw_code, timers};
use super::error::{throw_uv, throw_uv_pair, uv, uv_of};
use super::remove::{Failed, Removal};
use super::work::{self, By, Call, Work};
use super::{FsPath, IO_MAX, bytes_of, fd_of, int, path_of, safe_position, view_bytes};

/// Puts host functions on an object: `"name" length function;`. (A table of them would be pointers, and the
/// loader of the system writes each pointer at each start of the program.)
macro_rules! functions {
    ($cx:expr, $to:expr, $data:expr, $($name:literal $length:literal $f:path;)*) => {
        $(let f = $cx.new_builtin_closure($f, $name, $length, $data);
        $cx.create_data_property_or_throw($to, $name, f)?;)*
    };
}
pub(super) use functions;

/// `m` of the JS files: the functions here, and those of `more.rs`, `dir.rs` and `cp.rs`.
pub(super) fn host_object<'s>(cx: &mut Cx<'s>, k: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let m = cx.new_object();
    // (they read the record of the timers, not the keep table)
    let record = cx.get_v(k, "timers")?;
    functions! { cx, m, record,
        "setTimeout" 2 timers::set_timeout;
        "clearTimeout" 1 timers::clear_timeout;
    }
    functions! { cx, m, k,
        "load" 1 host_load;
        "refTimeout" 2 host_ref_timeout;
        "fd" 1 host_fd;
        "closes" 3 host_closes;
        "mode" 2 host_mode;
        "access" 2 host_access;
        "chmod" 2 host_chmod;
        "chown" 4 host_chown;
        "copyFile" 5 super::copy::host_copy_file;
        "fchmod" 4 host_fchmod;
        "fchown" 5 host_fchown;
        "fdatasync" 3 host_fdatasync;
        "ftruncate" 4 host_ftruncate;
        "futimes" 5 host_futimes;
        "isDirectory" 1 host_is_directory;
        "link" 2 host_link;
        "mkdtemp" 3 host_mkdtemp;
        "readlink" 2 host_readlink;
        "readv" 5 host_readv;
        "rename" 2 host_rename;
        "rimraf" 3 host_rimraf;
        "rmdir" 1 host_rmdir;
        "statfs" 2 host_statfs;
        "symlink" 3 host_symlink;
        "utimes" 4 host_utimes;
        "writev" 5 host_writev;
        "openDir" 2 super::dir::host_open_dir;
        "readDir" 3 super::dir::host_read_dir;
        "closeDir" 1 super::dir::host_close_dir;
        "cpCheckPaths" 5 super::cp::host_check_paths;
        "cpHolds" 2 super::cp::host_holds;
        "cpOverrideFile" 4 super::cp::host_override_file;
        "cpCopyDir" 7 super::cp::host_copy_dir;
    }
    if cfg!(target_os = "macos") {
        cx.create_data_property_or_throw(m, "O_SYMLINK", Local::int32(0x0020_0000))?;
    }
    Ok(m)
}

fn done<'s>(
    cx: &mut Cx<'s>,
    r: Result<()>,
    fail: impl FnOnce(&mut Cx<'s>, &Error) -> Throw,
) -> JsResult<Local<'s>> {
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(fail(cx, &e)),
    }
}

/// The result of `syscall` on `path`.
fn on_path<'s>(
    cx: &mut Cx<'s>,
    r: Result<()>,
    path: &FsPath,
    syscall: &str,
) -> JsResult<Local<'s>> {
    done(cx, r, |cx, e| path.fail(cx, e, syscall))
}

/// The result of `syscall` on `path` and `dest`.
fn on_pair<'s>(
    cx: &mut Cx<'s>,
    r: Result<()>,
    path: &FsPath,
    dest: &FsPath,
    syscall: &str,
) -> JsResult<Local<'s>> {
    done(cx, r, |cx, e| {
        throw_uv_pair(cx, uv_of(e), syscall, &path.shown(), &dest.shown())
    })
}

/// `f` with the open file whose number is the first argument; the result of `syscall`. `step`: the place of the
/// argument `step`; the id is behind it (`work.rs`). A thread makes the call on a pipe or a terminal of Windows: it
/// waits while another call on the file does, and `fsync` waits until the reader has all bytes.
pub(super) fn on_file<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    step: usize,
    syscall: &str,
    f: impl FnOnce(&File) -> Result<()> + Send + 'static,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let mut f = Some(f);
    let made = work::by(cx, args, step, Some((fd, true)), |rt| {
        let file = rt.files.get(fd).ok();
        let Some(file) = file.filter(|file| cfg!(windows) && files::is_pipe(file, false)) else {
            return Err(By::Here);
        };
        let call = Box::new(f.take().ok_or(By::Here)?);
        Ok(Call::On { file, call })
    })?;
    let r = match (made, f) {
        (By::Thread(step), _) => return Ok(step),
        (By::Here, Some(f)) => shared(cx)?.files.get(fd).and_then(|file| f(&file)),
        (By::Made(r), _) => r.map(drop),
        // (`f` is taken only for a thread)
        (By::Here, None) => Ok(()),
    };
    done(cx, r, |cx, e| throw_uv(cx, uv_of(e), syscall, None))
}

// ---- arguments -----------------------------------------------------------------------------------

/// `m.fd(fd)`: node's check of a file number in its binding.
fn host_fd<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(fd_of(cx, args.get(0))?))
}

/// `m.mode(mode)`: the mode of `access` or `copyFile` as node's `GetValidFileMode` reads it: 0 to 7.
fn host_mode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if v.is_undefined_or_null() {
        return Ok(Local::int32(0));
    }
    let Some(n) = v.as_number() else {
        let msg = "mode must be int32 or null/undefined";
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            msg,
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    if (0.0..8.0).contains(&n) {
        return Ok(Local::int32(n as i32));
    }
    let msg = if n.is_finite() {
        "mode is out of range: >= 0 && <= 7"
    } else {
        "mode is out of range"
    };
    Err(throw_code(
        cx,
        ErrorKind::RangeError,
        msg,
        "ERR_OUT_OF_RANGE",
    ))
}

/// `m.refTimeout(timeout, on)`: does the timer keep the loop alive?
fn host_ref_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    timers::set_ref_from(cx, k, args.get(0), args.get(1).as_bool() == Some(true))?;
    Ok(Local::undefined())
}

/// A time in seconds since 1970 as libuv reads it: infinity is now, NaN is no change.
fn time_of(seconds: f64) -> Result<Option<SystemTime>> {
    if seconds.is_nan() {
        return Ok(None);
    }
    if seconds.is_infinite() {
        return Ok(Some(SystemTime::now()));
    }
    let whole = seconds.trunc();
    let rest = Duration::from_nanos(((seconds - whole).abs() * 1e9) as u64);
    let far = Duration::from_secs(whole.abs() as u64);
    let time = if seconds < 0.0 {
        UNIX_EPOCH
            .checked_sub(far)
            .and_then(|t| t.checked_sub(rest))
    } else {
        UNIX_EPOCH
            .checked_add(far)
            .and_then(|t| t.checked_add(rest))
    };
    time.map(Some)
        .ok_or_else(|| Error::from(IoKind::InvalidInput))
}

/// The times of access and of change in the arguments `at` and `at + 1`.
fn times_of(args: &Args<'_>, at: usize) -> Result<Times> {
    let of = |i: usize| time_of(args.get(i).as_number().unwrap_or(f64::NAN));
    Ok(Times {
        accessed: of(at)?,
        modified: of(at + 1)?,
    })
}

// ---- one call of the system ----------------------------------------------------------------------

fn host_access<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let r = files::access(&path.at, int(args.get(1)));
    on_path(cx, r, &path, "access")
}

fn host_chmod<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let r = change_mode(&path.at, mode_bits(args.get(1)));
    on_path(cx, r, &path, "chmod")
}

/// The bits of a mode that the system reads (a mode of a `Stats` has the kind of the file too).
fn mode_bits(v: Local<'_>) -> u32 {
    v.as_number().unwrap_or(0.0) as u32 & 0o7777
}

/// `chmod`. On Windows a mode only says if the file may be written, and it is the mode of a link itself (libuv).
pub(super) fn change_mode(at: &Path, mode: u32) -> Result<()> {
    #[cfg(unix)]
    return files::chmod(at, mode);
    #[cfg(windows)]
    {
        let mut rights = std::fs::symlink_metadata(at)?.permissions();
        rights.set_readonly(mode & 0o200 == 0);
        std::fs::set_permissions(at, rights)
    }
}

fn host_fchmod<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mode = mode_bits(args.get(1));
    on_file(cx, &args, 2, "fchmod", move |file| {
        #[cfg(unix)]
        return files::fchmod(file, mode);
        #[cfg(windows)]
        files::set_read_only(file, mode & 0o200 == 0)
    })
}

/// A user or group id; `None`: -1, no change.
#[cfg(unix)]
fn owner(v: Local<'_>) -> Option<u32> {
    let id = v.as_number().unwrap_or(-1.0);
    (id >= 0.0).then_some(id as u32)
}

/// `m.chown(path, uid, gid, link)`. On Windows libuv does nothing.
fn host_chown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let link = args.get(3).as_bool() == Some(true);
    #[cfg(unix)]
    let r = {
        let (uid, gid) = (owner(args.get(1)), owner(args.get(2)));
        if link {
            files::lchown(&path.at, uid, gid)
        } else {
            files::chown(&path.at, uid, gid)
        }
    };
    #[cfg(windows)]
    let r = Ok(());
    on_path(cx, r, &path, if link { "lchown" } else { "chown" })
}

fn host_fchown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    {
        let (uid, gid) = (owner(args.get(1)), owner(args.get(2)));
        on_file(cx, &args, 3, "fchown", move |file| {
            files::fchown(file, uid, gid)
        })
    }
    #[cfg(windows)]
    {
        fd_of(cx, args.get(0))?;
        Ok(Local::undefined())
    }
}

fn host_fdatasync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    on_file(cx, &args, 1, "fdatasync", files::sync_data)
}

/// `m.closes(fd, before, cut)`: how many times the program closed a file `fd`. Another count than `before` is
/// EBADF of `ftruncate` with `cut`, else of `write`: the file of an async call is closed, and `fd` can be
/// another file by now.
fn host_closes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let closes = shared(cx)?.files.closes(int(args.get(0))).cast_signed();
    if args.get(1).as_int32().is_some_and(|old| old != closes) {
        let syscall = if args.get(2).as_bool() == Some(true) {
            "ftruncate"
        } else {
            "write"
        };
        return Err(throw_uv(cx, uv("EBADF"), syscall, None));
    }
    Ok(Local::int32(closes))
}

fn host_ftruncate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let size = args.get(1).as_number().unwrap_or(0.0) as u64;
    on_file(cx, &args, 2, "ftruncate", move |file| {
        files::set_len(file, size)
    })
}

fn host_futimes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let times = times_of(&args, 1);
    on_file(cx, &args, 3, "futime", move |file| {
        files::set_file_times(file, &times?)
    })
}

/// `m.utimes(path, atime, mtime, link)`.
fn host_utimes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let link = args.get(3).as_bool() == Some(true);
    let r = times_of(&args, 1).and_then(|times| files::set_times(&path.at, &times, !link));
    on_path(cx, r, &path, if link { "lutime" } else { "utime" })
}

/// `m.link(path, link)`: another name of a file.
fn host_link<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (path, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let follow = cfg!(target_os = "macos")
        && std::fs::symlink_metadata(&path.at).is_ok_and(|m| m.is_symlink());
    // (`link` of macOS follows a link, `linkat` of std does not)
    let r = if follow {
        std::fs::canonicalize(&path.at).and_then(|at| files::hard_link(&at, &dest.at))
    } else {
        files::hard_link(&path.at, &dest.at)
    };
    on_pair(cx, r, &path, &dest, "link")
}

fn host_rename<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (path, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let r = files::rename(&path.at, &dest.at);
    on_pair(cx, r, &path, &dest, "rename")
}

/// `m.symlink(target, link, flags)`: the text `target` goes into the link as it is; `flags` are those
/// of libuv for Windows: 1 a link to a folder, 2 a junction.
fn host_symlink<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (target, link) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let r = make_link(Path::new(&target.given), &link.at, int(args.get(2)));
    done(cx, r, |cx, e| {
        let shown = target.given.to_string_lossy();
        // (libuv: a relative target of a junction)
        let uv = if cfg!(windows) && e.raw_os_error() == Some(87) {
            uv("EINVAL")
        } else {
            uv_of(e)
        };
        throw_uv_pair(
            cx,
            uv,
            "symlink",
            shown.trim_start_matches(r"\\?\"),
            &link.shown(),
        )
    })
}

/// (see [`host_symlink`])
pub(super) fn make_link(target: &Path, link: &Path, flags: i32) -> Result<()> {
    #[cfg(unix)]
    {
        let _ = flags;
        files::symlink(target, link)
    }
    #[cfg(windows)]
    match flags {
        2 => files::make_junction(target, link),
        1 => std::os::windows::fs::symlink_dir(target, link),
        _ => std::os::windows::fs::symlink_file(target, link),
    }
}

/// `m.readlink(path, raw)`: the text of the link, or a Buffer of its bytes. No link: EINVAL, also on
/// Windows (libuv: a rule of this call only; elsewhere the code 4390 has no name).
pub(super) fn host_readlink<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match std::fs::read_link(&path.at) {
        Ok(p) => name(cx, &args, &crate::module::plain(p), 1),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(4390) => {
            Err(path.fail_uv(cx, uv("EINVAL"), "readlink"))
        }
        Err(e) => Err(path.fail(cx, &e, "readlink")),
    }
}

/// The path `p` as a text; as a Buffer if the argument `raw` is true.
fn name<'s>(cx: &mut Cx<'s>, args: &Args<'s>, p: &Path, raw: usize) -> JsResult<Local<'s>> {
    if args.get(raw).as_bool() == Some(true) {
        let k = k_of(cx, args)?;
        return bytes_of(cx, k.into(), p.as_os_str());
    }
    Ok(cx.new_string(&p.to_string_lossy())?.into())
}

fn host_rmdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let r = files::remove_dir(&path.at);
    on_path(cx, r, &path, "rmdir")
}

/// `m.isDirectory(path)`: does the path lead to a folder? (No error.)
fn host_is_directory<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    Ok(Local::boolean(path.at.is_dir()))
}

/// `m.statfs(path, bigint)`: the 8 numbers of the file system.
fn host_statfs<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let s = match files::system_stats(&path.at) {
        Ok(s) => s,
        Err(e) => return Err(path.fail(cx, &e, "statfs")),
    };
    let numbers = [
        s.kind,
        s.block_size,
        s.fragment_size,
        s.blocks,
        s.free,
        s.available,
        s.files,
        s.free_files,
    ];
    let mut items = numbers.map(|n| Local::number(n as f64));
    if args.get(1).as_bool() == Some(true) {
        for (item, n) in items.iter_mut().zip(numbers) {
            *item = cx.bigint_from_i128(i128::from(n))?;
        }
    }
    Ok(cx.new_record(&items).into())
}

// ---- many buffers --------------------------------------------------------------------------------

/// The views of an Array: the object with the bytes, the place and the length of each.
type Views<'s> = ep9_vm::ScratchList<'s>;

/// The place and the length of a view in its buffer.
type Place = (u64, u64);

/// The places of the views in the Array `v`; the views go to `list`.
fn views<'s>(cx: &mut Cx<'s>, v: Local<'s>, list: &Views<'s>) -> JsResult<Vec<Place>> {
    let mut out: Vec<Place> = Vec::new();
    let Some(array) = v.as_object() else {
        return Ok(out);
    };
    let count = cx.get(array, "length")?.as_number().unwrap_or(0.0) as u64;
    for i in 0..count {
        let view = cx.get_index(array, i)?;
        let (buffer, start, len) = view_bytes(cx, view)?;
        list.push(buffer);
        out.push((start, len));
    }
    Ok(out)
}

/// `m.readv(fd, views, position, step, id)`: one read of the system for all views; the count of bytes.
/// `step`, `id`: see `work.rs`.
fn host_readv<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let list = cx.scratch_list();
    let places = views(cx, args.get(1), &list)?;
    // (libuv takes no empty list)
    if places.is_empty() {
        return Err(throw_uv(cx, uv("EINVAL"), "read", None));
    }
    let room = places.iter().map(|(_, len)| len).sum::<u64>().min(IO_MAX);
    let room = usize::try_from(room).unwrap_or(0);
    let at = safe_position(args.get(2));
    let read = match super::read_by(cx, &args, 3, fd, room, at)? {
        By::Thread(step) => return Ok(step),
        By::Made(r) => r.map(super::bytes_read),
        By::Here => {
            let mut bytes: Vec<u8> = vec![0; room];
            let r = shared(cx)?.files.read(fd, &mut bytes, at);
            r.map(|n| {
                bytes.truncate(n);
                bytes
            })
        }
    };
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(e) => return Err(throw_uv(cx, uv_of(&e), "read", None)),
    };
    let mut rest = bytes.as_slice();
    for (i, (start, len)) in places.iter().enumerate() {
        let n = usize::try_from(*len).unwrap_or(usize::MAX).min(rest.len());
        let (part, after) = rest.split_at(n);
        if let Some(buffer) = list.get(i).as_object() {
            cx.write_buffer_bytes(buffer, *start, part)?;
        }
        rest = after;
    }
    Ok(Local::number(bytes.len() as f64))
}

/// `m.writev(fd, views, position, step, id, size)`: one write of the system for all views; the count of bytes.
/// `step`, `id`: see `work.rs`. `size`: the bytes that the views had at the call.
fn host_writev<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let written = super::write_by(cx, &args, 3, safe_position(args.get(2)), |cx| {
        let list = cx.scratch_list();
        let places = views(cx, args.get(1), &list)?;
        let mut bytes: Vec<u8> = Vec::new();
        for (i, (start, len)) in places.iter().enumerate() {
            if let Some(buffer) = list.get(i).as_object() {
                let mut part: Vec<u8> = Vec::new();
                cx.read_buffer_bytes(buffer, *start, *len, &mut part)?;
                bytes.append(&mut part);
            }
        }
        if (bytes.len() as f64) < args.get(5).as_number().unwrap_or(0.0) {
            return Err(super::bytes_are_gone(cx));
        }
        Ok(bytes)
    })?;
    written.map_err(|e| throw_uv(cx, uv_of(&e), "write", None))
}

// ---- mkdtemp -------------------------------------------------------------------------------------

/// `m.mkdtemp(prefix, raw, async)`: makes a folder with the name `prefix` and 6 characters; its path.
fn host_mkdtemp<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let prefix = path_of(cx, args.get(0))?.given;
    let mut last = Error::from(IoKind::AlreadyExists);
    for _ in 0..1000 {
        // (the path is made with its end: a separator at the end of `prefix` counts)
        let mut given = prefix.clone();
        given.push(six_letters());
        let path = super::FsPath::of(cx, given)?;
        match super::make_dir(&path.at, 0o700) {
            Ok(()) => return name(cx, &args, Path::new(&path.given), 1),
            Err(e) if e.kind() == IoKind::AlreadyExists => last = e,
            Err(e) => {
                last = e;
                break;
            }
        }
    }
    let shown = format!("{}XXXXXX", prefix.to_string_lossy());
    Err(throw_uv(cx, uv_of(&last), "mkdtemp", Some(&shown)))
}

/// The end of the name of a new folder.
fn six_letters() -> String {
    const LETTERS: &[u8; 62] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut n = random();
    let mut end = String::new();
    for _ in 0..6 {
        let at = (n % 62) as usize;
        end.push(LETTERS.get(at).map_or('x', |b| char::from(*b)));
        n /= 62;
    }
    end
}

/// A number that a program cannot guess: std's keys of a hash table are from the random numbers of the
/// system, and differ for each thread and each call.
fn random() -> u64 {
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut hasher = std::hash::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.finish()
}

// ---- the removal of a folder ---------------------------------------------------------------------

/// `m.rimraf(path, step, id)`: one turn of a [`Removal`] (see `work.rs`).
fn host_rimraf<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if shared(cx)?.files.works.ending() {
        // (not made: see `last_calls`)
        return Ok(args.get(1));
    }
    let path = path_of(cx, args.get(0))?;
    let r = match work::take(cx, &args, 2)? {
        Some(Work::Removal(removal)) => Ok(Some(removal)),
        _ => Removal::begin(&path.at),
    };
    let r = match r {
        Ok(Some(mut removal)) => {
            if !removal.turn() {
                return work::again(cx, &args, 1, Work::Removal(removal));
            }
            removal.result()
        }
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(Failed { at, syscall, error }) => {
            // The path in the error: as given, with the names below it.
            let below = at.strip_prefix(&path.at).unwrap_or(&at).to_path_buf();
            let mut shown = path;
            if !below.as_os_str().is_empty() {
                shown.given = Path::new(&shown.given).join(below).into();
                shown.at = at;
            }
            Err(shown.fail(cx, &error, syscall))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn times_of_numbers() {
        let at = |s: f64| time_of(s).expect("a time");
        assert_eq!(at(f64::NAN), None);
        assert_eq!(at(0.0), Some(UNIX_EPOCH));
        assert_eq!(at(1.5), Some(UNIX_EPOCH + Duration::from_millis(1500)));
        assert_eq!(at(-1.5), Some(UNIX_EPOCH - Duration::from_millis(1500)));
        assert!(at(f64::INFINITY).is_some());
        assert!(time_of(1e300).is_err());
        assert!(time_of(-1e300).is_err());
    }

    #[test]
    fn the_ends_of_temporary_folders_differ() {
        let made = [0; 3].map(|_| six_letters());
        let [a, b, c] = &made;
        assert!(a != b && b != c, "{made:?}");
        assert!(
            made.iter()
                .all(|end| end.len() == 6 && end.bytes().all(|b| b.is_ascii_alphanumeric()))
        );
    }
}
