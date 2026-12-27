//! The parts of `fs.cpSync` that node 24 has in its binding (`src/node_file.cc`: `CpSyncCheckPaths`,
//! `CpSyncOverrideFile`, `CpSyncCopyDir`, MIT), with its order of checks and its errors.
//!
//! ```text
//!  cpSync ─► check_paths: can src go to dest?
//!         ─► lib/fs_cp.js: a file, a link, or a folder with a `filter`
//!         ─► copy_dir: a folder with no `filter`: all of it here, with no call into JS
//! ```
//!
//! The copy of a folder is plain Rust on paths ([`copy_tree`]): a thread can do it. ep9 looks at each
//! folder above `dest` to find `src` (node only at the nearest one, and then a copy into itself through a
//! link does not end), if there is no `filter`.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, JsResult, Local, Throw};

use super::super::{shared, throw_code};
use super::copy::{KEEP, copy_error, copy_file, file_times};
use super::error::{Uv, throw_cp, throw_uv, throw_uv_pair, uv, uv_of};
use super::ops::make_link;
use super::{Entry, FsPath, int, kind_of, path_of, remove_file};

fn flag(args: &Args<'_>, i: usize) -> bool {
    args.get(i).as_bool() == Some(true)
}

/// The path as node's binding shows it.
fn text(path: &FsPath) -> String {
    if cfg!(windows) {
        return path.at.to_string_lossy().into_owned();
    }
    path.given.to_string_lossy().into_owned()
}

/// Are the two paths one file? (Links are followed. False if one of them is not there.)
pub(super) fn same(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }
    #[cfg(windows)]
    {
        use ep9_os::files::{id, open_for_attributes};
        let of = |p: &Path| id(&open_for_attributes(p, true).ok()?).ok();
        match (of(a), of(b)) {
            (Some(a), Some(b)) => (a.device, a.index) == (b.device, b.index),
            _ => false,
        }
    }
}

/// True if the place of `dest` is in the folder `src`, whatever the text of the paths is: `.` and `dist`, or
/// through a link. (node looks at the text only, and then copies until a path is too long. A `filter` can
/// keep the new folder out of the copy, so with one only the text counts here too.)
fn holds(src: &Path, dest: &Path) -> bool {
    weakly_canonical(dest)
        .ancestors()
        .skip(1)
        .any(|at| same(src, at))
}

/// `m.cpHolds(src, dest)`: [`holds`].
pub(super) fn host_holds<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (src, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    Ok(Local::boolean(holds(&src.at, &dest.at)))
}

/// `m.cpCheckPaths(src, dest, dereference, recursive, filtered)`.
pub(super) fn host_check_paths<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (src, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let (dereference, recursive) = (flag(&args, 2), flag(&args, 3));
    let refuse = |cx: &mut Cx<'s>, code: &str, msg: String| -> Throw {
        throw_code(cx, ErrorKind::Error, &msg, code)
    };
    let (mut src_text, dest_text) = (text(&src), text(&dest));

    // (node looks at the link with `dereference`, and at the file without it)
    let info = if dereference {
        std::fs::symlink_metadata(&src.at)
    } else {
        std::fs::metadata(&src.at)
    };
    let info = match info {
        Ok(m) => m,
        Err(e) => {
            let syscall = if dereference { "stat" } else { "lstat" };
            return Err(src.fail(cx, &e, syscall));
        }
    };
    let there = if dereference {
        std::fs::metadata(&dest.at)
    } else {
        std::fs::symlink_metadata(&dest.at)
    };
    let src_is_dir = info.is_dir() || (dereference && info.is_symlink());
    if let Ok(there) = &there {
        if same(&src.at, &dest.at) {
            let msg = format!("src and dest cannot be the same {dest_text}");
            return Err(refuse(cx, "ERR_FS_CP_EINVAL", msg));
        }
        if src_is_dir && !there.is_dir() {
            let msg =
                format!("Cannot overwrite non-directory {dest_text} with directory {src_text}");
            return Err(refuse(cx, "ERR_FS_CP_DIR_TO_NON_DIR", msg));
        }
        if !src_is_dir && there.is_dir() {
            let msg =
                format!("Cannot overwrite directory {dest_text} with non-directory {src_text}");
            return Err(refuse(cx, "ERR_FS_CP_NON_DIR_TO_DIR", msg));
        }
    }

    if !src_text.ends_with(std::path::MAIN_SEPARATOR) {
        src_text.push(std::path::MAIN_SEPARATOR);
    }
    let inside = dest_text.starts_with(&src_text) || (!flag(&args, 4) && holds(&src.at, &dest.at));
    if src_is_dir && inside {
        let msg = format!("Cannot copy {src_text} to a subdirectory of self {dest_text}");
        return Err(refuse(cx, "ERR_FS_CP_EINVAL", msg));
    }
    if src_is_dir && !recursive {
        let msg = format!("Recursive option not enabled, cannot copy a directory: {src_text}");
        return Err(refuse(cx, "ERR_FS_EISDIR", msg));
    }
    if let Some((code, what)) = special(&info) {
        return Err(refuse(cx, code, format!("Cannot copy {what}: {dest_text}")));
    }
    if there.is_err()
        && let Some(parent) = dest.at.parent()
    {
        // (an error comes at the copy)
        let _ = std::fs::create_dir_all(parent);
    }
    Ok(Local::undefined())
}

/// The error of a file that has no bytes to copy.
fn special(info: &Metadata) -> Option<(&'static str, &'static str)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        let kind = info.file_type();
        if kind.is_socket() {
            return Some(("ERR_FS_CP_SOCKET", "a socket file"));
        }
        if kind.is_fifo() {
            return Some(("ERR_FS_CP_FIFO_PIPE", "a FIFO pipe"));
        }
    }
    let _ = info;
    None
}

/// `m.cpOverrideFile(src, dest, mode, preserveTimestamps)`: takes `dest` away and copies `src` there.
pub(super) fn host_override_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (src, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let mode = int(args.get(2));
    if let Err(e) = remove_file(&dest.at) {
        return Err(throw_cp(cx, uv_of(&e), "unlink", &text(&dest)));
    }
    // (the C++ library copies only files; node does not use it for a mode)
    if mode == 0 && std::fs::metadata(&src.at).is_ok_and(|m| !m.is_file()) {
        let code = if cfg!(target_os = "macos") {
            "ENOTSUP"
        } else {
            "EINVAL"
        };
        return Err(throw_cp(cx, uv(code), "cp", &text(&dest)));
    }
    if let Err(e) = copy_file(&src.at, &dest.at, mode) {
        let uv = copy_error(&e);
        if mode == 0 {
            return Err(throw_cp(cx, uv, "cp", &text(&dest)));
        }
        return Err(throw_uv_pair(cx, uv, "cp", &text(&src), &text(&dest)));
    }
    if flag(&args, 3)
        && let Err(e) = copy_times(&src.at, &dest.at)
    {
        return Err(e.throw(cx));
    }
    Ok(Local::undefined())
}

/// Gives `dest` the times of `src`.
fn copy_times(src: &Path, dest: &Path) -> Result<(), Stop> {
    let shown = |p: &Path| p.to_string_lossy().into_owned();
    let info = std::fs::metadata(src).map_err(|e| Stop::Uv(uv_of(&e), "stat", shown(src)))?;
    ep9_os::files::set_times(dest, &file_times(&info), true)
        .map_err(|e| Stop::Uv(uv_of(&e), "utime", shown(dest)))
}

/// Why a copy stopped: the error, with no JS value.
enum Stop {
    /// An error of the C++ library in `cp`, and the path that node shows.
    Library(Uv, String),
    /// An error of libuv: the call and its path.
    Uv(Uv, &'static str, String),
    /// An error of node: its code and its text.
    Node(&'static str, String),
}

impl Stop {
    fn throw(self, cx: &mut Cx<'_>) -> Throw {
        match self {
            Stop::Library(uv, path) => throw_cp(cx, uv, "cp", &path),
            Stop::Uv(uv, syscall, path) => throw_uv(cx, uv, syscall, Some(&path)),
            Stop::Node(code, msg) => throw_code(cx, ErrorKind::Error, &msg, code),
        }
    }
}

/// The options of [`copy_tree`].
#[derive(Clone, Copy)]
struct Options<'a> {
    force: bool,
    dereference: bool,
    error_on_exist: bool,
    verbatim: bool,
    times: bool,
    /// `process.cwd()`: what a relative path is relative to.
    cwd: &'a Path,
}

/// `m.cpCopyDir(src, dest, force, dereference, errorOnExist, verbatimSymlinks, preserveTimestamps)`.
pub(super) fn host_copy_dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (src, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let rt = shared(cx)?;
    let options = Options {
        force: flag(&args, 2),
        dereference: flag(&args, 3),
        error_on_exist: flag(&args, 4),
        verbatim: flag(&args, 5),
        times: flag(&args, 6),
        cwd: &rt.proc.cwd,
    };
    // The names in the errors are those of the paths as given.
    let names = (PathBuf::from(&src.given), PathBuf::from(&dest.given));
    let r = if cfg!(windows) {
        copy_tree(
            &src.at,
            &dest.at,
            (src.at.clone(), dest.at.clone()),
            options,
        )
    } else {
        copy_tree(&src.at, &dest.at, names, options)
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(stop) => Err(stop.throw(cx)),
    }
}

/// The kinds of an [`Entry`] (`UV_DIRENT_*`).
const FOLDER: i32 = 2;
const LINK: i32 = 3;

/// A folder that is copied now.
struct Level {
    src: PathBuf,
    dest: PathBuf,
    /// The paths of both for a message.
    shown: (PathBuf, PathBuf),
    entries: std::vec::IntoIter<Entry>,
    /// The copy made `dest`: it gets this mode when all is in it (the source may be read-only).
    mode: Option<std::fs::Permissions>,
}

/// The names and the kinds of all that is in the folder `at`. (Read at once: an open folder for each level
/// would be a file number for each level.)
fn read_all(at: &Path) -> std::io::Result<std::vec::IntoIter<Entry>> {
    let mut out: Vec<Entry> = Vec::new();
    for entry in std::fs::read_dir(at)? {
        let entry = entry?;
        out.push((entry.file_name(), kind_of(entry.file_type()?)));
    }
    Ok(out.into_iter())
}

/// Copies what is in the folder `src` to the folder `dest`, which is made if it is not there. The depth of
/// the folders is not a depth of calls.
fn copy_tree(
    src: &Path,
    dest: &Path,
    shown: (PathBuf, PathBuf),
    options: Options<'_>,
) -> Result<(), Stop> {
    let library =
        |e: &std::io::Error, at: &Path| Stop::Library(uv_of(e), at.to_string_lossy().into_owned());
    let existed = dest.exists();
    std::fs::create_dir_all(dest).map_err(|e| library(&e, &shown.1))?;
    let mode = std::fs::metadata(src).ok().map(|m| m.permissions());
    let entries = read_all(src).map_err(|e| library(&e, &shown.0))?;
    let mut levels: Vec<Level> = vec![Level {
        src: src.to_path_buf(),
        dest: dest.to_path_buf(),
        shown,
        entries,
        mode: mode.filter(|_| !existed),
    }];
    while let Some(level) = levels.last_mut() {
        let Some((name, kind)) = level.entries.next() else {
            if let Some(rights) = level.mode.take() {
                set_rights(&level.dest, rights).map_err(|e| library(&e, &level.shown.1))?;
            }
            levels.pop();
            continue;
        };
        let (from, to) = (level.src.join(&name), level.dest.join(&name));
        if kind == LINK {
            copy_link(level, &from, &to, options)?;
        } else if kind == FOLDER {
            let shown = (level.shown.0.join(&name), level.shown.1.join(&name));
            let mode = match std::fs::create_dir(&to) {
                Ok(()) => {
                    let info = std::fs::metadata(&from).map_err(|e| library(&e, &shown.1))?;
                    Some(info.permissions())
                }
                Err(_) if to.is_dir() => None,
                Err(e) => return Err(library(&e, &shown.1)),
            };
            let entries = read_all(&from).map_err(|e| library(&e, &shown.0))?;
            levels.push(Level {
                src: from,
                dest: to,
                shown,
                entries,
                mode,
            });
        } else if from.is_file() {
            copy_one(level, &from, &to, options)?;
        }
    }
    Ok(())
}

/// Gives `at` the rights of another file.
fn set_rights(at: &Path, rights: std::fs::Permissions) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        ep9_os::files::chmod(at, rights.mode() & 0o7777)
    }
    #[cfg(windows)]
    std::fs::set_permissions(at, rights)
}

/// A file of the folder `level`.
fn copy_one(level: &Level, from: &Path, to: &Path, options: Options<'_>) -> Result<(), Stop> {
    if to.exists() {
        if !options.force && !options.error_on_exist {
            return Ok(());
        }
        // (the C++ library takes no file for a copy of itself)
        if !options.force || same(from, to) {
            let shown = level.shown.1.join(to.file_name().unwrap_or_default());
            let msg = format!(
                "[ERR_FS_CP_EEXIST]: Target already exists: cp returned EEXIST ({} already exists)",
                shown.display()
            );
            return Err(Stop::Node("ERR_FS_CP_EEXIST", msg));
        }
    }
    copy_file(from, to, KEEP)
        .map_err(|e| Stop::Library(uv_of(&e), level.shown.1.to_string_lossy().into_owned()))?;
    if options.times {
        copy_times(from, to)?;
    }
    Ok(())
}

/// A link of the folder `level`: a link to the same file; with `verbatim`, a link with the same text.
fn copy_link(level: &Level, from: &Path, to: &Path, options: Options<'_>) -> Result<(), Stop> {
    let fail = |uv: Uv, at: &Path| Stop::Library(uv, at.to_string_lossy().into_owned());
    let dest = &level.shown.1;
    let target = std::fs::read_link(from).map_err(|e| fail(uv_of(&e), dest))?;
    let folder = i32::from(from.is_dir());
    if options.verbatim {
        return make_link(&target, to, folder).map_err(|e| fail(uv_of(&e), dest));
    }
    if to.exists() {
        let is_link = std::fs::symlink_metadata(to).is_ok_and(|m| m.is_symlink());
        if is_link {
            let old = std::fs::read_link(to).map_err(|e| fail(uv_of(&e), dest))?;
            // (node takes the texts of the links as paths from the current folder)
            let (new_at, old_at) = (options.cwd.join(&target), options.cwd.join(&old));
            if !options.dereference && new_at.is_dir() && inside(&new_at, &old_at) {
                let msg = format!(
                    "Cannot copy {} to a subdirectory of self {}",
                    target.display(),
                    old.display()
                );
                return Err(Stop::Node("ERR_FS_CP_EINVAL", msg));
            }
            if to.is_dir() && inside(&old_at, &new_at) {
                let msg = format!(
                    "cannot overwrite {} with {}",
                    old.display(),
                    target.display()
                );
                return Err(Stop::Node("ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", msg));
            }
            remove_file(to).map_err(|e| fail(uv_of(&e), dest))?;
        } else if to.is_file()
            && (!options.dereference || (!options.force && options.error_on_exist))
        {
            let shown = dest.join(to.file_name().unwrap_or_default());
            return Err(fail(uv("EEXIST"), &shown));
        }
    }
    let target = crate::module::plain(weakly_canonical(&level.src.join(&target)));
    make_link(&target, to, folder).map_err(|e| fail(uv_of(&e), dest))
}

/// True if `dest` is `src` or below it, by the parts of the paths (node's `isInsideDir`).
fn inside(src: &Path, dest: &Path) -> bool {
    let (src, dest) = (
        crate::module::plain(src.to_path_buf()),
        crate::module::plain(dest.to_path_buf()),
    );
    dest.starts_with(src)
}

/// The path with the links of its front part followed, as far as it is there; the rest is only text
/// (`std::filesystem::weakly_canonical`).
fn weakly_canonical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut rest: Vec<Component<'_>> = Vec::new();
    let mut front = path;
    let mut out = loop {
        if let Ok(real) = std::fs::canonicalize(front) {
            break real;
        }
        // (`parent` leaves out a `.`, and keeps a `..` as a part)
        match (front.components().next_back(), front.parent()) {
            (Some(part), Some(parent)) => {
                rest.push(part);
                front = parent;
            }
            _ => break front.to_path_buf(),
        }
    };
    for part in rest.iter().rev() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_path_that_is_there_in_part() {
        let top = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let of = |s: &str| weakly_canonical(&top.join(s));
        assert_eq!(of("ep9-none"), top.join("ep9-none"));
        assert_eq!(of("ep9-none/a/../b"), top.join("ep9-none").join("b"));
        assert_eq!(of("./ep9-none/."), top.join("ep9-none"));
        assert_eq!(weakly_canonical(&top), top);
    }

    /// More levels than a process may have open files on macOS (256): no level keeps its folder open.
    #[cfg(unix)]
    #[test]
    fn a_tree_of_300_levels() {
        let top = std::env::temp_dir().join(format!("ep9-cp-{}", std::process::id()));
        let (src, dest) = (top.join("a"), top.join("b"));
        let mut deep = PathBuf::new();
        deep.extend(std::iter::repeat_n("d", 300));
        std::fs::create_dir_all(src.join(&deep)).unwrap();
        std::fs::write(src.join(&deep).join("x"), "x").unwrap();
        let options = Options {
            force: true,
            dereference: false,
            error_on_exist: false,
            verbatim: false,
            times: false,
            cwd: &top,
        };
        assert!(copy_tree(&src, &dest, (src.clone(), dest.clone()), options).is_ok());
        assert_eq!(std::fs::read(dest.join(&deep).join("x")).unwrap(), b"x");
        assert!(super::super::remove::remove_all(&top).is_ok() && !top.exists());
    }

    #[test]
    fn a_folder_inside() {
        let (a, b) = (Path::new("/a/b"), Path::new("/a/b/c"));
        assert!(inside(a, b) && inside(a, a) && !inside(b, a));
        assert!(!inside(a, Path::new("/a/bc")));
    }
}
