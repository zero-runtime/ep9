//! The bodies of the functions of `node:fs` that `fs.rs` does not have: one call of the system each, or
//! one removal. `lib/fs_more.js` makes the three forms of each function (sync, callback, promise) of it.
//!
//! | Body | Is there a JS value in it? | What the call can wait for |
//! |---|---|---|
//! | [`copy_file`], [`remove_all`] | no: plain functions of paths | a large file, a large folder |
//! | the host functions of one system call | only to read the arguments and to give the result | the disk |
//! | `readv`, `writev` | the bytes of the views | a pipe, a large file |
//!
//! A thread pool can run each body with no JS value as it is, and the others after the arguments are
//! read; today all of them run on the JS thread.

use std::fs::File;
use std::io::{Error, ErrorKind as IoKind, Result};
#[cfg(unix)]
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local, Throw};

use super::super::{host_load, k_of, shared, throw_code};
use super::error::{Uv, throw_uv, throw_uv_pair, uv, uv_of};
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
    functions! { cx, m, k,
        "load" 1 host_load;
        "setTimeout" 2 crate::globals::set_timeout;
        "setInterval" 2 crate::globals::set_interval;
        "clearTimer" 1 crate::globals::clear_timer;
        "refTimer" 2 host_ref_timer;
        "fd" 1 host_fd;
        "mode" 2 host_mode;
        "access" 2 host_access;
        "chmod" 2 host_chmod;
        "chown" 4 host_chown;
        "copyFile" 3 host_copy_file;
        "fchmod" 2 host_fchmod;
        "fchown" 3 host_fchown;
        "fdatasync" 1 host_fdatasync;
        "ftruncate" 2 host_ftruncate;
        "futimes" 3 host_futimes;
        "isDirectory" 1 host_is_directory;
        "link" 2 host_link;
        "mkdtemp" 3 host_mkdtemp;
        "readlink" 2 host_readlink;
        "readv" 3 host_readv;
        "rename" 2 host_rename;
        "rimraf" 1 host_rimraf;
        "rmdir" 1 host_rmdir;
        "statfs" 2 host_statfs;
        "symlink" 3 host_symlink;
        "utimes" 4 host_utimes;
        "writev" 3 host_writev;
        "openDir" 2 super::dir::host_open_dir;
        "readDir" 3 super::dir::host_read_dir;
        "closeDir" 1 super::dir::host_close_dir;
        "cpCheckPaths" 4 super::cp::host_check_paths;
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

/// `f` with the open file whose number is the first argument; the result of `syscall`.
fn on_file<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    syscall: &str,
    f: impl FnOnce(&File) -> Result<()>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let r = shared(cx)?.files.get(fd).and_then(|file| f(&file));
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

/// `m.refTimer(id, on)`: does the timer keep the loop alive?
fn host_ref_timer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = args.get(0).as_int32().and_then(|id| u32::try_from(id).ok()) {
        let on = args.get(1).as_bool() == Some(true);
        shared(cx)?.lp.set_timer_ref(id, on);
    }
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
fn times_of(args: &Args<'_>, at: usize) -> Result<std::fs::FileTimes> {
    let mut out = std::fs::FileTimes::new();
    let of = |i: usize| time_of(args.get(i).as_number().unwrap_or(f64::NAN));
    if let Some(t) = of(at)? {
        out = out.set_accessed(t);
    }
    if let Some(t) = of(at + 1)? {
        out = out.set_modified(t);
    }
    Ok(out)
}

// ---- one call of the system ----------------------------------------------------------------------

fn host_access<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    let r = ep9_os::files::access(&path.at, int(args.get(1)));
    on_path(cx, r, &path, "access")
}

/// The permissions of a numeric mode. On Windows: may it be written?
fn set_mode(
    mode: u32,
    of: impl FnOnce() -> Result<std::fs::Metadata>,
    set: impl FnOnce(std::fs::Permissions) -> Result<()>,
) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = of;
        set(std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let mut rights = of()?.permissions();
        rights.set_readonly(mode & 0o200 == 0);
        set(rights)
    }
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

/// `chmod`.
pub(super) fn change_mode(at: &Path, mode: u32) -> Result<()> {
    set_mode(
        mode,
        || std::fs::metadata(at),
        |rights| std::fs::set_permissions(at, rights),
    )
}

fn host_fchmod<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mode = mode_bits(args.get(1));
    on_file(cx, &args, "fchmod", |file| {
        #[cfg(windows)]
        return ep9_os::files::set_read_only(file, mode & 0o200 == 0);
        #[cfg(unix)]
        set_mode(
            mode,
            || file.metadata(),
            |rights| file.set_permissions(rights),
        )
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
            std::os::unix::fs::lchown(&path.at, uid, gid)
        } else {
            std::os::unix::fs::chown(&path.at, uid, gid)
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
        on_file(cx, &args, "fchown", |file| {
            std::os::unix::fs::fchown(file, uid, gid)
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
    on_file(cx, &args, "fdatasync", File::sync_data)
}

fn host_ftruncate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let size = args.get(1).as_number().unwrap_or(0.0) as u64;
    on_file(cx, &args, "ftruncate", |file| file.set_len(size))
}

fn host_futimes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    on_file(cx, &args, "futime", |file| {
        file.set_times(times_of(&args, 1)?)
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
    let r = times_of(&args, 1).and_then(|times| {
        if link {
            std::fs::set_times_nofollow(&path.at, times)
        } else {
            std::fs::set_times(&path.at, times)
        }
    });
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
        std::fs::canonicalize(&path.at).and_then(|at| std::fs::hard_link(at, &dest.at))
    } else {
        std::fs::hard_link(&path.at, &dest.at)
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
    let r = std::fs::rename(&path.at, &dest.at);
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
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    match flags {
        2 => ep9_os::files::make_junction(target, link),
        1 => std::os::windows::fs::symlink_dir(target, link),
        _ => std::os::windows::fs::symlink_file(target, link),
    }
}

/// `m.readlink(path, raw)`: the text of the link, or a Buffer of its bytes.
pub(super) fn host_readlink<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match std::fs::read_link(&path.at) {
        Ok(p) => name(cx, &args, &crate::module::plain(p), 1),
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
    let r = std::fs::remove_dir(&path.at);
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
    let s = match ep9_os::files::system_stats(&path.at) {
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

/// The lengths of the views in the Array `v`; the views go to `list`.
fn views<'s>(cx: &mut Cx<'s>, v: Local<'s>, list: &Views<'s>) -> JsResult<Vec<(u64, u64)>> {
    let mut out: Vec<(u64, u64)> = Vec::new();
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

/// `m.readv(fd, views, position)`: one read of the system for all views; the count of bytes.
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
    let mut bytes: Vec<u8> = vec![0; usize::try_from(room).unwrap_or(0)];
    let at = safe_position(args.get(2));
    let count = match shared(cx)?.files.read(fd, &mut bytes, at) {
        Ok(n) => n,
        Err(e) => return Err(throw_uv(cx, uv_of(&e), "read", None)),
    };
    let mut rest = bytes.get(..count).unwrap_or(&bytes);
    for (i, (start, len)) in places.iter().enumerate() {
        let n = usize::try_from(*len).unwrap_or(usize::MAX).min(rest.len());
        let (part, after) = rest.split_at(n);
        if let Some(buffer) = list.get(i).as_object() {
            cx.write_buffer_bytes(buffer, *start, part)?;
        }
        rest = after;
    }
    Ok(Local::number(count as f64))
}

/// `m.writev(fd, views, position)`: one write of the system for all views; the count of bytes.
fn host_writev<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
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
    let fd = fd_of(cx, args.get(0))?;
    let rt = shared(cx)?;
    match rt
        .files
        .write(&rt.out, fd, &bytes, safe_position(args.get(2)))
    {
        Ok(n) => Ok(Local::number(n as f64)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "write", None)),
    }
}

// ---- copyFile ------------------------------------------------------------------------------------

const COPY_EXCL: i32 = 1;
#[cfg(unix)]
const COPY_CLONE: i32 = 2;
const COPY_CLONE_ONLY: i32 = 4;

/// `m.copyFile(src, dest, mode)`.
fn host_copy_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (path, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let r = copy_file(&path.at, &dest.at, int(args.get(2)));
    done(cx, r, |cx, e| {
        let uv = copy_error(e);
        throw_uv_pair(cx, uv, "copyfile", &path.shown(), &dest.shown())
    })
}

/// The libuv error of [`copy_file`]: ENOSYS for a clone that libuv does not make on this system.
pub(super) fn copy_error(e: &Error) -> Uv {
    if e.raw_os_error().is_none() && e.kind() == IoKind::Unsupported {
        return uv("ENOSYS");
    }
    uv_of(e)
}

/// libuv's `uv_fs_copyfile` with the bits of `fs.constants.COPYFILE_*`.
///
/// ```text
///  open src, open dest (not emptied yet)
///    ─► one file: nothing to do
///    ─► empty dest, give it the owner and the mode of src
///    ─► a clone, if it is asked for ─► else the bytes
///  an error after dest was opened: dest goes away
/// ```
#[cfg(unix)]
pub(super) fn copy_file(src: &Path, dest: &Path, mode: i32) -> Result<()> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, fchown};

    // (libuv empties `dest` and takes it away before it gives this error; here the file stays)
    if cfg!(target_os = "macos") && mode & COPY_CLONE_ONLY != 0 {
        return Err(Error::from(IoKind::Unsupported));
    }
    let from = File::open(src)?;
    let info = from.metadata()?;
    if info.is_dir() {
        // (node opens `dest` first, and takes it away after the error: a file that was there is gone)
        let code = if cfg!(target_os = "macos") { 45 } else { 21 };
        std::fs::symlink_metadata(dest.parent().unwrap_or(dest))?;
        return Err(Error::from_raw_os_error(code));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).mode(info.mode() & 0o7777);
    let to = if mode & COPY_EXCL != 0 {
        options.create_new(true).open(dest)?
    } else {
        options.create(true).truncate(false).open(dest)?
    };
    let old = to.metadata()?;
    if (old.dev(), old.ino()) == (info.dev(), info.ino()) {
        return Ok(());
    }
    let copy = || {
        // (not for a new file: ext4 writes a file that was cut to 0 bytes to the disk at its close)
        if old.len() > 0 {
            to.set_len(0)?;
        }
        // (before the bytes, as libuv: the time of the last access stays, a write makes the other new)
        if let (Ok(accessed), Ok(modified)) = (info.accessed(), info.modified()) {
            let times = std::fs::FileTimes::new()
                .set_accessed(accessed)
                .set_modified(modified);
            let _ = to.set_times(times);
        }
        let _ = fchown(&to, Some(info.uid()), Some(info.gid()));
        to.set_permissions(info.permissions())?;
        if mode & (COPY_CLONE | COPY_CLONE_ONLY) != 0 {
            match ep9_os::files::clone_file(&from, &to) {
                Ok(()) => return Ok(()),
                Err(e) if mode & COPY_CLONE_ONLY != 0 => return Err(e),
                Err(_) => {}
            }
        }
        copy_bytes(&from, &to)
    };
    let r = copy();
    if r.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    r
}

/// libuv on Windows: `CopyFileW`, which keeps the time and the attributes.
#[cfg(windows)]
pub(super) fn copy_file(src: &Path, dest: &Path, mode: i32) -> Result<()> {
    if mode & COPY_CLONE_ONLY != 0 {
        return Err(Error::from(IoKind::Unsupported));
    }
    let excl = mode & COPY_EXCL != 0;
    if excl {
        // The new file takes the place, so no other program can come between; the copy writes over it.
        drop(File::open(src)?);
        drop(File::create_new(dest)?);
    }
    match std::fs::copy(src, dest) {
        Ok(_) => Ok(()),
        // (a file that is in use: is it a copy of a file to itself?)
        Err(e) if !excl && e.raw_os_error() == Some(32) && super::cp::same(src, dest) => Ok(()),
        Err(e) => {
            if excl {
                let _ = std::fs::remove_file(dest);
            }
            Err(e)
        }
    }
}

/// All bytes of `from`, from its place on, to `to`. On Linux std gives the copy to the system.
#[cfg(unix)]
fn copy_bytes(mut from: &File, mut to: &File) -> Result<()> {
    if cfg!(target_os = "linux") {
        return std::io::copy(&mut from, &mut to).map(|_| ());
    }
    let mut buf: Vec<u8> = vec![0; 1 << 18];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == IoKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(buf.get(..n).unwrap_or(&buf))?;
    }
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

/// `m.rimraf(path)`: node's `rimraf` (`fs.rm`, `fs.rmdir` with `recursive`) in one step.
fn host_rimraf<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    match remove_all(&path.at) {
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

/// The file and the call that stopped a removal.
struct Failed {
    at: PathBuf,
    syscall: &'static str,
    error: Error,
}

/// Takes away what is at `at` and all that is below it (no link is followed). What is not there is no
/// error. After an error the other files of the folder are still taken away, as node's callbacks do;
/// the first error is the result.
fn remove_all(at: &Path) -> std::result::Result<(), Failed> {
    let gone = |e: &Error| e.kind() == IoKind::NotFound;
    let failed = |syscall, error| Failed {
        at: at.to_path_buf(),
        syscall,
        error,
    };
    let is_dir = match std::fs::symlink_metadata(at) {
        Ok(m) => m.is_dir(),
        Err(e) if gone(&e) => return Ok(()),
        Err(_) => false,
    };
    if !is_dir {
        return match super::remove_file(at) {
            Err(e) if gone(&e) => Ok(()),
            // (Windows: a read-only file)
            Err(e) if cfg!(windows) && change_mode(at, 0o666).is_err() => Err(failed("unlink", e)),
            Err(e) if cfg!(windows) => match super::remove_file(at) {
                Err(e2) if !gone(&e2) => Err(failed("unlink", e)),
                _ => Ok(()),
            },
            Err(e) => Err(failed("unlink", e)),
            Ok(()) => Ok(()),
        };
    }
    // The depth of the folders is not a depth of calls: a list of open folders.
    remove_tree(at)
}

/// [`remove_all`] of the folder `top`.
fn remove_tree(top: &Path) -> std::result::Result<(), Failed> {
    /// A folder, and the names in it that are still to do. `None`: they were not read yet.
    type Open = (PathBuf, Option<std::vec::IntoIter<std::ffi::OsString>>);
    let mut first: Option<Failed> = None;
    let mut open: Vec<Open> = vec![(top.to_path_buf(), None)];
    while let Some((at, names)) = open.last_mut() {
        let Some(names) = names else {
            match read_names(at) {
                Ok(list) => *names = Some(list.into_iter()),
                Err(error) => {
                    let (at, _) = open.pop().unwrap_or_default();
                    if error.kind() != IoKind::NotFound {
                        first.get_or_insert(Failed {
                            at,
                            syscall: "scandir",
                            error,
                        });
                    }
                }
            }
            continue;
        };
        if let Some(name) = names.next() {
            let child = at.join(name);
            let dir = std::fs::symlink_metadata(&child).is_ok_and(|m| m.is_dir());
            if dir {
                open.push((child, None));
            } else if let Err(e) = remove_all(&child) {
                first.get_or_insert(e);
            }
            continue;
        }
        let (at, _) = open.pop().unwrap_or_default();
        match std::fs::remove_dir(&at) {
            Err(error) if error.kind() != IoKind::NotFound => {
                first.get_or_insert(Failed {
                    at,
                    syscall: "rmdir",
                    error,
                });
            }
            _ => {}
        }
    }
    first.map_or(Ok(()), Err)
}

fn read_names(at: &Path) -> Result<Vec<std::ffi::OsString>> {
    let mut out: Vec<std::ffi::OsString> = Vec::new();
    for entry in std::fs::read_dir(at)? {
        out.push(entry?.file_name());
    }
    Ok(out)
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

    /// A folder with more levels than a stack has room for calls goes away, and a link in it is not
    /// followed.
    #[test]
    fn a_deep_folder_goes_away() {
        let top = std::env::temp_dir().join(format!("ep9-remove-{}", std::process::id()));
        let kept = top.join("kept");
        let tree = top.join("tree");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("x"), "x").unwrap();
        let mut at = tree.clone();
        for i in 0..60 {
            at.push("d");
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join(format!("f{i}")), "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&kept, tree.join("link")).unwrap();
        assert!(remove_all(&tree).is_ok());
        assert!(!tree.exists() && kept.join("x").exists());
        assert!(remove_all(&tree).is_ok(), "nothing is there");
        assert!(remove_all(&top).is_ok() && !top.exists());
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
