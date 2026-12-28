//! The Rust cores of the file operations of `node:fs` and `node:fs/promises` (`promises.rs` puts the
//! sync, callback and promise shells on them), plus the slim `m` bridge object for the remaining JS files
//! (`fs_handle.js`, `fs_dir.js`, `fs_cp.js`, `fs_streams.js`, `fs_watch.js`).

use std::io::{Error, ErrorKind as IoKind, Result};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ep9_os::files::{self, Times};
use ep9_vm::{Args, Cx, JsObject, JsResult, Local, Throw};

use super::super::{host_load, k_of, shared, timers};
use super::error::{throw_uv, throw_uv_pair, uv, uv_of};
use super::work::By;
use super::{FsPath, IO_MAX, bytes_of, fd_of, front, path_of, safe_position, stats, view_bytes};

/// Puts host functions on an object: `"name" length function;`. (A table of them would be pointers, and the
/// loader of the system writes each pointer at each start of the program.)
macro_rules! functions {
    ($cx:expr, $to:expr, $data:expr, $($name:literal $length:literal $f:path;)*) => {
        $(let f = $cx.new_builtin_closure($f, $name, $length, $data);
        $cx.create_data_property_or_throw($to, $name, f)?;)*
    };
}
pub(super) use functions;

/// `m` of the remaining JS files (`fs_handle.js`, `fs_dir.js`, `fs_cp.js`, `fs_streams.js`, `fs_watch.js`).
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
        "isDirectory" 1 host_is_directory;
        "readlink" 2 host_readlink;
        "readv" 5 host_readv;
        "writev" 5 host_writev;
        "openDir" 2 super::dir::host_open_dir;
        "readDir" 3 super::dir::host_read_dir;
        "closeDir" 1 super::dir::host_close_dir;
        "cpCheckPaths" 5 super::cp::host_check_paths;
        "cpHolds" 2 super::cp::host_holds;
        "cpOverrideFile" 4 super::cp::host_override_file;
        "cpCopyDir" 7 super::cp::host_copy_dir;
    }
    Ok(m)
}

fn done<'s>(
    cx: &mut Cx<'s>,
    r: Result<()>,
    fail: impl FnOnce(&mut Cx<'s>, &Error) -> Throw,
) -> JsResult<()> {
    match r {
        Ok(()) => Ok(()),
        Err(e) => Err(fail(cx, &e)),
    }
}

/// The result of `syscall` on `path`.
fn on_path(cx: &mut Cx<'_>, r: Result<()>, path: &FsPath, syscall: &str) -> JsResult<()> {
    done(cx, r, |cx, e| path.fail(cx, e, syscall))
}

/// The result of `syscall` on `path` and `dest`.
fn on_pair(
    cx: &mut Cx<'_>,
    r: Result<()>,
    path: &FsPath,
    dest: &FsPath,
    syscall: &str,
) -> JsResult<()> {
    done(cx, r, |cx, e| {
        throw_uv_pair(cx, uv_of(e), syscall, &path.shown(), &dest.shown())
    })
}

// ---- time & mode helpers -------------------------------------------------------------------------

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
pub(super) fn time_of(seconds: f64) -> Result<Option<SystemTime>> {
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

/// The `Times` for `atime` and `mtime` seconds.
pub(super) fn times_of_f64(atime: f64, mtime: f64) -> Result<Times> {
    Ok(Times {
        accessed: time_of(atime)?,
        modified: time_of(mtime)?,
    })
}

/// The bits of a mode that the system reads (a mode of a `Stats` has the kind of the file too).
pub(super) fn mode_bits_u32(mode: u32) -> u32 {
    mode & 0o7777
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

// ---- pure-Rust cores (shared by sync, callback and promise shells) -------------------------------

pub(super) fn exec_access(cx: &mut Cx<'_>, path: &FsPath, mode: i32) -> JsResult<()> {
    on_path(cx, files::access(&path.at, mode), path, "access")
}

#[inline(never)]
pub(super) fn exec_chmod(cx: &mut Cx<'_>, path: &FsPath, mode: u32) -> JsResult<()> {
    on_path(
        cx,
        change_mode(&path.at, mode_bits_u32(mode)),
        path,
        "chmod",
    )
}

#[inline(never)]
pub(super) fn exec_chown(
    cx: &mut Cx<'_>,
    path: &FsPath,
    uid: Option<u32>,
    gid: Option<u32>,
    link: bool,
) -> JsResult<()> {
    #[cfg(unix)]
    let r = if link {
        files::lchown(&path.at, uid, gid)
    } else {
        files::chown(&path.at, uid, gid)
    };
    #[cfg(windows)]
    let r = {
        let _ = (uid, gid);
        Ok(())
    };
    on_path(cx, r, path, if link { "lchown" } else { "chown" })
}

#[inline(never)]
pub(super) fn exec_link(cx: &mut Cx<'_>, existing: &FsPath, new_path: &FsPath) -> JsResult<()> {
    let follow = cfg!(target_os = "macos")
        && std::fs::symlink_metadata(&existing.at).is_ok_and(|m| m.is_symlink());
    // (`link` of macOS follows a link, `linkat` of std does not)
    let r = if follow {
        std::fs::canonicalize(&existing.at).and_then(|at| files::hard_link(&at, &new_path.at))
    } else {
        files::hard_link(&existing.at, &new_path.at)
    };
    on_pair(cx, r, existing, new_path, "link")
}

#[inline(never)]
pub(super) fn exec_rename(cx: &mut Cx<'_>, old: &FsPath, new_path: &FsPath) -> JsResult<()> {
    on_pair(
        cx,
        files::rename(&old.at, &new_path.at),
        old,
        new_path,
        "rename",
    )
}

#[inline(never)]
pub(super) fn exec_utimes(
    cx: &mut Cx<'_>,
    path: &FsPath,
    atime: f64,
    mtime: f64,
    link: bool,
) -> JsResult<()> {
    let r = times_of_f64(atime, mtime).and_then(|times| files::set_times(&path.at, &times, !link));
    on_path(cx, r, path, if link { "lutime" } else { "utime" })
}

#[inline(never)]
pub(super) fn exec_rmdir(cx: &mut Cx<'_>, path: &FsPath) -> JsResult<()> {
    on_path(cx, files::remove_dir(&path.at), path, "rmdir")
}

#[inline(never)]
pub(super) fn exec_symlink(
    cx: &mut Cx<'_>,
    target: &FsPath,
    link: &FsPath,
    flags: i32,
) -> JsResult<()> {
    let r = make_link(Path::new(target.given()), &link.at, flags);
    done(cx, r, |cx, e| {
        let shown = target.given().to_string_lossy();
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

/// (see [`exec_symlink`])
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

#[inline(never)]
pub(super) fn exec_statfs<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    path: &FsPath,
    bigint: bool,
) -> JsResult<Local<'s>> {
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
    let statfs_rec = front::statfs_record(cx, record)?;
    stats::statfs_of(cx, statfs_rec, numbers, bigint)
}

#[inline(never)]
fn get_fd_file(cx: &mut Cx<'_>, fd: i32, syscall: &str) -> JsResult<std::sync::Arc<std::fs::File>> {
    shared(cx)?
        .files
        .get(fd)
        .map_err(|e| throw_uv(cx, uv_of(&e), syscall, None))
}

#[inline(never)]
fn map_fd_err(cx: &mut Cx<'_>, r: Result<()>, syscall: &str) -> JsResult<()> {
    match r {
        Ok(()) => Ok(()),
        Err(e) => Err(throw_uv(cx, uv_of(&e), syscall, None)),
    }
}

/// Runs a file-handle syscall synchronously (`fchmod`, `fchown`, `fdatasync`, `fsync`, `ftruncate`, `futimes`).
pub(super) fn on_fd_sync(
    cx: &mut Cx<'_>,
    fd: i32,
    syscall: &str,
    f: impl FnOnce(&std::fs::File) -> Result<()>,
) -> JsResult<()> {
    let file = get_fd_file(cx, fd, syscall)?;
    map_fd_err(cx, f(&file), syscall)
}

pub(super) fn fchmod_file(file: &std::fs::File, mode: u32) -> Result<()> {
    let mode = mode_bits_u32(mode);
    #[cfg(unix)]
    return files::fchmod(file, mode);
    #[cfg(windows)]
    files::set_read_only(file, mode & 0o200 == 0)
}

#[cfg(unix)]
pub(super) fn fchown_file(file: &std::fs::File, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    files::fchown(file, uid, gid)
}

// ---- bridge host functions for remaining JS files ------------------------------------------------

/// `m.readlink(path, raw)` (`fs_cp.js`).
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
            if args.get(1).as_bool() == Some(true) {
                let k = k_of(cx, &args)?;
                return bytes_of(cx, k.into(), p.as_os_str());
            }
            Ok(cx.new_string(&p.to_string_lossy())?.into())
        }
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(4390) => {
            Err(path.fail_uv(cx, uv("EINVAL"), "readlink"))
        }
        Err(e) => Err(path.fail(cx, &e, "readlink")),
    }
}

/// `m.isDirectory(path)` (`fs_cp.js`).
fn host_is_directory<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_of(cx, args.get(0))?;
    Ok(Local::boolean(path.at.is_dir()))
}

// ---- many buffers --------------------------------------------------------------------------------

/// The views of an Array: the object with the bytes, the place and the length of each.
pub(super) type Views<'s> = ep9_vm::ScratchList<'s>;

/// The place and the length of a view in its buffer.
pub(super) type Place = (u64, u64);

/// The places of the views in the Array `v`; the views go to `list`.
pub(super) fn views_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    list: &Views<'s>,
) -> JsResult<Vec<Place>> {
    let mut out: Vec<Place> = Vec::new();
    let Some(array) = v.as_object() else {
        return Ok(out);
    };
    let count = super::checks::array_loop_len(cx, array)?;
    for i in 0..count {
        cx.poll_interrupt()?;
        let view = cx.get_index(array, i)?;
        let (buffer, start, len) = view_bytes(cx, view)?;
        list.push(buffer);
        out.push((start, len));
    }
    Ok(out)
}

/// Writes `bytes` across `places` / `list` and returns the byte count as a JS Number.
pub(super) fn scatter_readv<'s>(
    cx: &mut Cx<'s>,
    list: &Views<'s>,
    places: &[Place],
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let mut rest = bytes;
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

/// Gathers bytes from `views` for `writev`; checks against `min_size` if `Some`.
pub(super) fn gather_writev<'s>(
    cx: &mut Cx<'s>,
    views_arg: Local<'s>,
    min_size: Option<f64>,
) -> JsResult<Vec<u8>> {
    let list = cx.scratch_list();
    let places = views_of(cx, views_arg, &list)?;
    let mut bytes: Vec<u8> = Vec::new();
    for (i, (start, len)) in places.iter().enumerate() {
        if let Some(buffer) = list.get(i).as_object() {
            let mut part: Vec<u8> = Vec::new();
            cx.read_buffer_bytes(buffer, *start, *len, &mut part)?;
            bytes.append(&mut part);
        }
    }
    if let Some(expected) = min_size
        && (bytes.len() as f64) < expected
    {
        return Err(super::bytes_are_gone(cx));
    }
    Ok(bytes)
}

/// Sync `readv` core.
pub(super) fn readv_sync_core<'s>(
    cx: &mut Cx<'s>,
    fd: i32,
    buffers: Local<'s>,
    at: Option<u64>,
) -> JsResult<Local<'s>> {
    let list = cx.scratch_list();
    let places = views_of(cx, buffers, &list)?;
    if places.is_empty() {
        return Err(throw_uv(cx, uv("EINVAL"), "read", None));
    }
    let room = places
        .iter()
        .map(|(_, len)| *len)
        .fold(0u64, u64::saturating_add)
        .min(IO_MAX);
    let room = usize::try_from(room).unwrap_or(0);
    let mut bytes: Vec<u8> = vec![0; room];
    let n = shared(cx)?
        .files
        .read(fd, &mut bytes, at)
        .map_err(|e| throw_uv(cx, uv_of(&e), "read", None))?;
    bytes.truncate(n);
    scatter_readv(cx, &list, &places, &bytes)
}

/// Sync `writev` core.
pub(super) fn writev_sync_core<'s>(
    cx: &mut Cx<'s>,
    fd: i32,
    buffers: Local<'s>,
    at: Option<u64>,
) -> JsResult<Local<'s>> {
    let bytes = gather_writev(cx, buffers, None)?;
    let rt = shared(cx)?;
    match rt.files.write(&rt.out, fd, &bytes, at) {
        Ok(n) => Ok(Local::number(n as f64)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "write", None)),
    }
}

/// `m.readv(fd, views, position, step, id)` (`fs_handle.js`).
fn host_readv<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = fd_of(cx, args.get(0))?;
    let list = cx.scratch_list();
    let places = views_of(cx, args.get(1), &list)?;
    if places.is_empty() {
        return Err(throw_uv(cx, uv("EINVAL"), "read", None));
    }
    let room = places
        .iter()
        .map(|(_, len)| *len)
        .fold(0u64, u64::saturating_add)
        .min(IO_MAX);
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
    scatter_readv(cx, &list, &places, &bytes)
}

/// `m.writev(fd, views, position, step, id, size)` (`fs_handle.js`).
fn host_writev<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let written = super::write_by(cx, &args, 3, safe_position(args.get(2)), |cx| {
        gather_writev(
            cx,
            args.get(1),
            Some(args.get(5).as_number().unwrap_or(0.0)),
        )
    })?;
    written.map_err(|e| throw_uv(cx, uv_of(&e), "write", None))
}

// ---- mkdtemp helpers -----------------------------------------------------------------------------

/// The end of the name of a new folder.
pub(super) fn six_letters() -> String {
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
