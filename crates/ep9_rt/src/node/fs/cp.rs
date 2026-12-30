//! `fs.cpSync`, `fs.cp`, and `fs.promises.cp` (ported from Node.js v24.22.1
//! `src/node_file.cc`, `lib/internal/fs/cp/cp.js`, `lib/internal/fs/cp/cp-sync.js`, and
//! `validateCpOptions` of `lib/internal/fs/utils.js`; MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  cpSync          ─► validateCpOptions ─► filter? ─► check_paths_sync ─► copy_tree (no filter) or Rust walk
//!  cp / promises.cp:
//!    no filter     ─► PendingOp::Cp (multi-POLL state machine, zero JS objects per copied entry)
//!    with filter   ─► CpFlow (crate::flow F2): awaits sync or async filter(src, dest),
//!                     each OS step runs in POLL via PendingOp::Cp; all stack frames live in JS FlowState
//! ```
//!
//! ep9 also checks every folder above `dest` to detect copying into itself through a symlink when
//! there is no `filter`.

use std::ffi::OsString;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, JsArray, JsObject, JsResult, Local, ObjectClass, Throw,
};

use super::super::errors::{self, Code};
use super::super::{path as node_path, path_win32, shared, throw_code};
use super::checks::{self, LinkType};
#[cfg(unix)]
use super::copy::FileCopy;
use super::copy::{KEEP, copy_error, copy_file, file_times, one_call};
use super::error::{Uv, throw_cp, throw_uv, throw_uv_pair, uv, uv_of};
use super::ops::{exec_chmod, exec_symlink, make_link};
use super::promises::{self, AsyncPath, Mode, PendingOp, StepCtx, StepOutcome};
use super::{
    Entry, FsPath, Numbers, below, dir, front, kind_of, mkdir_at, more, numbers_at, parts,
    remove_file, stats,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::web::slots;

const FILE: &str = "node:internal/fs/cp/cp";

// POSIX file type mode bits.
const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFSOCK: u32 = 0o140_000;
const S_IFIFO: u32 = 0o010_000;

/// The kinds of an [`Entry`] (`UV_DIRENT_*`).
const FILE_KIND: i32 = 1;
const FOLDER: i32 = 2;
const LINK: i32 = 3;

// ---- HostTables & exports ------------------------------------------------------------------------

fn fs_exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("cp", 4, fs_cp).enumerable().constructs();
    t.method("cpSync", 3, fs_cp_sync).enumerable().constructs();
}

fn promises_exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("cp", 3, promises_cp).enumerable();
}

// `cp_data` slots: caches original `Stats.prototype._checkModeProperty` and `StatsBase.prototype`
// predicates at `require('node:fs')` time so `cpSync` / `cp` run pure-Rust mode-bit checks when
// untouched and fall back to dynamic `Stats` method calls when user code mutates them.
const CP_STATS_PROTO: u64 = 0;
const CP_BASE_PROTO: u64 = 1;
const CP_CHECK_FN: u64 = 2; // +1 = key, then 7 pairs (fn, key) at 4..=17
const CP_SLOTS: usize = 18;

const BASE_PRED_NAMES: [&str; 7] = [
    "isDirectory",
    "isFile",
    "isCharacterDevice",
    "isBlockDevice",
    "isSymbolicLink",
    "isSocket",
    "isFIFO",
];

fn make_cp_data<'s>(cx: &mut Cx<'s>, front_rec: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let data = cx.new_record(&[Local::undefined(); CP_SLOTS]);
    let sr = front::stats_record(cx, front_rec)?;
    let [stats_cls] = slots(cx, sr, stats::STATS)?;
    let stats_proto = cx.get_v(stats_cls, "prototype")?;
    front::put_slot(cx, data.into(), CP_STATS_PROTO, stats_proto);
    if let Some(sp_obj) = stats_proto.as_object() {
        let base_proto = cx.get_prototype_of(sp_obj)?;
        front::put_slot(cx, data.into(), CP_BASE_PROTO, base_proto);
        let k_check = cx.key("_checkModeProperty");
        let fn_check = cx.get(sp_obj, k_check)?;
        front::put_slot(cx, data.into(), CP_CHECK_FN, fn_check);
        front::put_slot(cx, data.into(), CP_CHECK_FN + 1, k_check.value());
        if let Some(bp_obj) = base_proto.as_object() {
            for (i, name) in BASE_PRED_NAMES.iter().enumerate() {
                let k = cx.key(name);
                let f = cx.get(bp_obj, k)?;
                let base_slot = CP_CHECK_FN + 2 + (i as u64) * 2;
                front::put_slot(cx, data.into(), base_slot, f);
                front::put_slot(cx, data.into(), base_slot + 1, k.value());
            }
        }
    }
    Ok(data)
}

fn stats_methods_untouched<'s>(cx: &mut Cx<'s>, cp_data: Local<'s>) -> JsResult<bool> {
    let [stats_proto, base_proto] = slots(cx, cp_data, CP_STATS_PROTO)?;
    let (Some(sp_obj), Some(bp_obj)) = (stats_proto.as_object(), base_proto.as_object()) else {
        return Ok(false);
    };
    if !cx.get_prototype_of(sp_obj)?.is_same_bits(&base_proto) {
        return Ok(false);
    }
    let [fn_check, key_check] = slots(cx, cp_data, CP_CHECK_FN)?;
    let Some(kc) = cx.as_key(key_check) else {
        return Ok(false);
    };
    if !cx.own_is_as(sp_obj, kc, fn_check, false) {
        return Ok(false);
    }
    for i in 0..BASE_PRED_NAMES.len() {
        let base_slot = CP_CHECK_FN + 2 + (i as u64) * 2;
        let [f, kv] = slots(cx, cp_data, base_slot)?;
        let Some(k) = cx.as_key(kv) else {
            return Ok(false);
        };
        if !cx.own_is_as(bp_obj, k, f, false) {
            return Ok(false);
        }
    }
    Ok(true)
}

enum SrcKind {
    Dir,
    PlainFile,
    Symlink,
    DirNoRecursive,
    Socket,
    Fifo,
    Other,
}

fn call_stat_pred<'s>(cx: &mut Cx<'s>, stat: Local<'s>, name: &str) -> JsResult<bool> {
    let f = cx.get_v(stat, name)?;
    let r = cx.call(f, stat, &[])?;
    Ok(cx.to_boolean(r))
}

#[inline(never)]
fn classify_src_stat<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    cp_data: Local<'s>,
    nums: &Numbers,
    recursive: bool,
) -> JsResult<SrcKind> {
    if stats_methods_untouched(cx, cp_data)? {
        if is_dir_nums(nums) {
            return Ok(if recursive {
                SrcKind::Dir
            } else {
                SrcKind::DirNoRecursive
            });
        }
        if is_plain_file_nums(nums) {
            return Ok(SrcKind::PlainFile);
        }
        if is_symlink_nums(nums) {
            return Ok(SrcKind::Symlink);
        }
        return Ok(match mode_kind(nums) {
            S_IFSOCK => SrcKind::Socket,
            S_IFIFO => SrcKind::Fifo,
            _ => SrcKind::Other,
        });
    }
    let sr = front::stats_record(cx, front_rec)?;
    let st = stats::of_numbers(cx, sr, nums, false)?;
    let is_dir = call_stat_pred(cx, st, "isDirectory")?;
    if is_dir && recursive {
        return Ok(SrcKind::Dir);
    }
    if call_stat_pred(cx, st, "isFile")?
        || call_stat_pred(cx, st, "isCharacterDevice")?
        || call_stat_pred(cx, st, "isBlockDevice")?
    {
        return Ok(SrcKind::PlainFile);
    }
    if call_stat_pred(cx, st, "isSymbolicLink")? {
        return Ok(SrcKind::Symlink);
    }
    if is_dir {
        return Ok(SrcKind::DirNoRecursive);
    }
    if call_stat_pred(cx, st, "isSocket")? {
        return Ok(SrcKind::Socket);
    }
    if call_stat_pred(cx, st, "isFIFO")? {
        return Ok(SrcKind::Fifo);
    }
    Ok(SrcKind::Other)
}

#[inline(never)]
pub(super) fn add_fs<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    let front_rec = more::front_of(cx, more_rec)?;
    let cp_data = make_cp_data(cx, front_rec)?;
    front::put_slot(cx, more_rec, more::CP_DATA, cp_data);
    cx.define_host_members(exports, fs_exports_table, more_rec)
}

#[inline(never)]
pub(super) fn add_promises<'s>(
    cx: &mut Cx<'s>,
    promises: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    cx.define_host_members(promises, promises_exports_table, more_rec)
}

// ---- Options & error helpers ---------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(super) struct CpFlags {
    dereference: bool,
    error_on_exist: bool,
    force: bool,
    preserve_timestamps: bool,
    recursive: bool,
    verbatim_symlinks: bool,
    mode: i32,
}

impl CpFlags {
    const DEFAULT: CpFlags = CpFlags {
        dereference: false,
        error_on_exist: false,
        force: true,
        preserve_timestamps: false,
        recursive: false,
        verbatim_symlinks: false,
        mode: 0,
    };
}

/// Validates `options` in Node's exact `validateCpOptions` order (`lib/internal/fs/utils.js`).
/// Returns `Some(merged)` only when `options.filter` is provided, so the common unfiltered path
/// stays allocation-free while filtered copies preserve `opts.filter(src, dest)` receiver and
/// dynamic `this.*` flag mutations.
#[inline(never)]
fn validate_cp_options<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    options: Local<'s>,
) -> JsResult<(CpFlags, Option<Local<'s, JsObject>>)> {
    if options.is_undefined() {
        return Ok((CpFlags::DEFAULT, None));
    }
    let opts_obj = checks::object(cx, front_rec, options, "options")?;
    let merged = cx.new_object();
    cx.create_data_property_or_throw(merged, "dereference", Local::boolean(false))?;
    cx.create_data_property_or_throw(merged, "errorOnExist", Local::boolean(false))?;
    cx.create_data_property_or_throw(merged, "filter", Local::undefined())?;
    cx.create_data_property_or_throw(merged, "force", Local::boolean(true))?;
    cx.create_data_property_or_throw(merged, "preserveTimestamps", Local::boolean(false))?;
    cx.create_data_property_or_throw(merged, "recursive", Local::boolean(false))?;
    cx.create_data_property_or_throw(merged, "verbatimSymlinks", Local::boolean(false))?;
    front::spread(cx, merged, opts_obj)?;

    let deref_v = cx.get(merged, "dereference")?;
    let dereference = checks::boolean(cx, front_rec, deref_v, "options.dereference")?;
    let eoe_v = cx.get(merged, "errorOnExist")?;
    let error_on_exist = checks::boolean(cx, front_rec, eoe_v, "options.errorOnExist")?;
    let force_v = cx.get(merged, "force")?;
    let force = checks::boolean(cx, front_rec, force_v, "options.force")?;
    let pt_v = cx.get(merged, "preserveTimestamps")?;
    let preserve_timestamps = checks::boolean(cx, front_rec, pt_v, "options.preserveTimestamps")?;
    let rec_v = cx.get(merged, "recursive")?;
    let recursive = checks::boolean(cx, front_rec, rec_v, "options.recursive")?;
    let vs_v = cx.get(merged, "verbatimSymlinks")?;
    let verbatim_symlinks = checks::boolean(cx, front_rec, vs_v, "options.verbatimSymlinks")?;
    let mode_v = cx.get(merged, "mode")?;
    let mode = if mode_v.is_undefined_or_null() {
        0
    } else {
        checks::integer(cx, front_rec, mode_v, "mode", 0, 7)? as i32
    };
    cx.set(merged, "mode", Local::int32(mode), true)?;
    if dereference && verbatim_symlinks {
        return Err(errors::throw_with(
            cx,
            Code::IncompatibleOptionPair,
            &["dereference", "verbatimSymlinks"],
        ));
    }
    let filter_v = cx.get(merged, "filter")?;
    let opts_obj = if filter_v.is_undefined() {
        None
    } else {
        checks::function(cx, front_rec, filter_v, "options.filter")?;
        Some(merged)
    };
    Ok((
        CpFlags {
            dereference,
            error_on_exist,
            force,
            preserve_timestamps,
            recursive,
            verbatim_symlinks,
            mode,
        },
        opts_obj,
    ))
}

/// Re-reads effective copy flags from the merged options object after a user `filter` runs.
#[inline(never)]
fn read_cp_flags_from_opts<'s>(cx: &mut Cx<'s>, merged: Local<'s, JsObject>) -> JsResult<CpFlags> {
    let deref_v = cx.get(merged, "dereference")?;
    let dereference = cx.to_boolean(deref_v);
    let eoe_v = cx.get(merged, "errorOnExist")?;
    let error_on_exist = cx.to_boolean(eoe_v);
    let force_v = cx.get(merged, "force")?;
    let force = cx.to_boolean(force_v);
    let pt_v = cx.get(merged, "preserveTimestamps")?;
    let preserve_timestamps = cx.to_boolean(pt_v);
    let rec_v = cx.get(merged, "recursive")?;
    let recursive = cx.to_boolean(rec_v);
    let vs_v = cx.get(merged, "verbatimSymlinks")?;
    let verbatim_symlinks = cx.to_boolean(vs_v);
    let mode_v = cx.get(merged, "mode")?;
    let mode = if mode_v.is_undefined_or_null() {
        0
    } else {
        cx.to_int32(mode_v)?
    };
    Ok(CpFlags {
        dereference,
        error_on_exist,
        force,
        preserve_timestamps,
        recursive,
        verbatim_symlinks,
        mode,
    })
}

#[inline(never)]
fn cp_system_error<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    key: &str,
    prefix: &str,
    errno_code: &str,
    message: &str,
    path: &str,
) -> Throw {
    let errno = match errno_code {
        "EEXIST" => 17,
        "ENOTDIR" => 20,
        "EISDIR" => 21,
        _ => 22, // EINVAL
    };
    let made = (|| -> JsResult<Local<'s>> {
        let class = front::system_error_class(cx, front_rec)?;
        let context = cx.new_object();
        for (k, v) in [
            ("message", message),
            ("path", path),
            ("syscall", "cp"),
            ("code", errno_code),
        ] {
            let s = cx.new_string(v)?;
            cx.create_data_property_or_throw(context, k, s)?;
        }
        cx.create_data_property_or_throw(context, "errno", Local::int32(errno))?;
        let key_s = cx.new_string(key)?;
        let pref_s = cx.new_string(prefix)?;
        super::system_error::make(cx, class, [key_s.into(), pref_s.into(), context.into()])
    })();
    super::system_error::throw(cx, made)
}

fn exists_error<'s>(cx: &mut Cx<'s>, front_rec: Local<'s>, dest: &str) -> Throw {
    cp_system_error(
        cx,
        front_rec,
        "ERR_FS_CP_EEXIST",
        "Target already exists",
        "EEXIST",
        &format!("{dest} already exists"),
        dest,
    )
}

fn subdir_error<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src: &str,
    dest: &str,
    path: &str,
) -> Throw {
    cp_system_error(
        cx,
        front_rec,
        "ERR_FS_CP_EINVAL",
        "Invalid src or dest",
        "EINVAL",
        &format!("cannot copy {src} to a subdirectory of self {dest}"),
        path,
    )
}

fn overwrite_error<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    dest: &str,
    src: &str,
    path: &str,
) -> Throw {
    cp_system_error(
        cx,
        front_rec,
        "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY",
        "Cannot overwrite symlink in subdirectory of self",
        "EINVAL",
        &format!("cannot overwrite {dest} with {src}"),
        path,
    )
}

const fn mode_kind(nums: &Numbers) -> u32 {
    (nums[1] as u32) & S_IFMT
}

const fn mode_perm(nums: &Numbers) -> u32 {
    (nums[1] as u32) & 0o7777
}

const fn is_dir_nums(nums: &Numbers) -> bool {
    mode_kind(nums) == S_IFDIR
}

const fn is_plain_file_nums(nums: &Numbers) -> bool {
    matches!(mode_kind(nums), S_IFREG | S_IFCHR | S_IFBLK)
}

const fn is_symlink_nums(nums: &Numbers) -> bool {
    mode_kind(nums) == S_IFLNK
}

const fn are_identical_nums(src: &Numbers, dest: &Numbers) -> bool {
    dest[7] != 0 && dest[0] != 0 && dest[7] == src[7] && dest[0] == src[0]
}

// ---- Path string helpers matching `node:path` ----------------------------------------------------

fn path_sep() -> char {
    if cfg!(windows) { '\\' } else { '/' }
}

fn path_is_absolute(p: &str) -> bool {
    if cfg!(windows) {
        path_win32::is_absolute(p)
    } else {
        p.starts_with('/')
    }
}

fn path_dirname(p: &str) -> String {
    if cfg!(windows) {
        path_win32::dirname(p)
    } else {
        node_path::dirname_str(p)
    }
}

fn path_root(p: &str) -> String {
    let parts = if cfg!(windows) {
        path_win32::parse(p)
    } else {
        node_path::parse_str(p)
    };
    parts[0].clone()
}

fn path_resolve_one(cx: &mut Cx<'_>, p: &str) -> JsResult<String> {
    node_path::resolve_one(cx, p, cfg!(windows))
}

fn path_resolve_pair(cx: &mut Cx<'_>, a: &str, b: &str) -> JsResult<String> {
    if cfg!(windows) {
        node_path::with_cwd(cx, |cwd| {
            path_win32::resolve(&[a.to_owned(), b.to_owned()], cwd)
        })
    } else {
        let cwd = shared(cx)?.proc.cwd.now().to_string_lossy().into_owned();
        Ok(node_path::resolve_str(&[a.to_owned(), b.to_owned()], &cwd))
    }
}

fn is_src_subdir(cx: &mut Cx<'_>, src: &str, dest: &str) -> JsResult<bool> {
    let sep = path_sep();
    let s_res = path_resolve_one(cx, src)?;
    let d_res = path_resolve_one(cx, dest)?;
    let mut s_it = s_res.split(sep).filter(|p| !p.is_empty());
    let mut d_it = d_res.split(sep).filter(|p| !p.is_empty());
    loop {
        match (s_it.next(), d_it.next()) {
            (None, _) => return Ok(true),
            (Some(a), Some(b)) if a == b => continue,
            _ => return Ok(false),
        }
    }
}

/// The path as node's binding shows it.
fn text(path: &FsPath) -> String {
    if cfg!(windows) {
        return path.at.to_string_lossy().into_owned();
    }
    path.given().to_string_lossy().into_owned()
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

/// Fast identity check using already-fetched metadata when neither path is a symlink.
fn same_meta(a_path: &Path, b_path: &Path, a: &Metadata, b: &Metadata) -> bool {
    #[cfg(unix)]
    {
        if !a.is_symlink() && !b.is_symlink() {
            use std::os::unix::fs::MetadataExt as _;
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    let _ = (a, b);
    same(a_path, b_path)
}

/// True if the place of `dest` is in the folder `src`, whatever the text of the paths is: `.` and `dist`, or
/// through a link.
#[inline(never)]
fn holds(src: &Path, dest: &Path) -> bool {
    weakly_canonical(dest)
        .ancestors()
        .skip(1)
        .any(|at| same(src, at))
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

// ---- `cpSync` ------------------------------------------------------------------------------------

fn exact_path_js<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    raw_arg: Local<'s>,
    os: &std::ffi::OsStr,
) -> JsResult<Local<'s>> {
    if raw_arg.is_string() {
        return Ok(raw_arg);
    }
    parts::exact(cx, front_rec, os)
}

fn fs_cp_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let (opts, opts_obj) = validate_cp_options(cx, front_rec, args.get(2))?;
    let src_arg = args.get(0);
    let dest_arg = args.get(1);
    let src_given = checks::given_path(cx, front_rec, src_arg, "src")?;
    let dest_given = checks::given_path(cx, front_rec, dest_arg, "dest")?;
    let src_os = src_given.name(cx)?;
    let dest_os = dest_given.name(cx)?;
    let src_js = exact_path_js(cx, front_rec, src_arg, &src_os)?;
    let dest_js = exact_path_js(cx, front_rec, dest_arg, &dest_os)?;

    let [cp_data] = slots(cx, more_rec, more::CP_DATA)?;
    if !should_copy_sync(cx, src_js, dest_js, opts_obj)? {
        return Ok(Local::undefined());
    }
    let (opts, has_filter) = match opts_obj {
        Some(m) => {
            let f_v = cx.get(m, "filter")?;
            (read_cp_flags_from_opts(cx, m)?, cx.to_boolean(f_v))
        }
        None => (opts, false),
    };
    let src = FsPath::of(cx, src_os)?;
    let dest = FsPath::of(cx, dest_os)?;
    let pre = check_paths_sync(cx, &src, &dest, opts, has_filter)?;
    copy_sync(
        cx,
        front_rec,
        cp_data,
        &src,
        &dest,
        opts,
        opts_obj,
        pre.0.as_ref().map(|m| (m, pre.1)),
    )?;
    Ok(Local::undefined())
}

fn should_copy_sync<'s>(
    cx: &mut Cx<'s>,
    src_js: Local<'s>,
    dest_js: Local<'s>,
    opts_obj: Option<Local<'s, JsObject>>,
) -> JsResult<bool> {
    let Some(merged) = opts_obj else {
        return Ok(true);
    };
    let f = cx.get(merged, "filter")?;
    if !cx.to_boolean(f) {
        return Ok(true);
    }
    let res = cx.call(f, merged, &[src_js, dest_js])?;
    if cx.object_class(res) == Some(ObjectClass::Promise) {
        return Err(errors::invalid_return_value(cx, "boolean", "filter", res));
    }
    Ok(cx.to_boolean(res))
}

#[inline(never)]
fn check_paths_sync(
    cx: &mut Cx<'_>,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
    filtered: bool,
) -> JsResult<(Option<Metadata>, bool)> {
    let refuse = |cx: &mut Cx<'_>, code: &str, msg: String| -> Throw {
        throw_code(cx, ErrorKind::Error, &msg, code)
    };

    let lmeta = match std::fs::symlink_metadata(&src.at) {
        Ok(m) => m,
        Err(e) => {
            let syscall = if opts.dereference { "stat" } else { "lstat" };
            return Err(src.fail(cx, &e, syscall));
        }
    };
    // Avoid a second stat syscall for non-symlinks (the 99.9% case): `symlink_metadata` == `metadata`.
    let deref_target = if !opts.dereference && lmeta.is_symlink() {
        match std::fs::metadata(&src.at) {
            Ok(m) => Some(m),
            Err(e) => return Err(src.fail(cx, &e, "lstat")),
        }
    } else {
        None
    };
    let info = deref_target.as_ref().unwrap_or(&lmeta);
    let there = if opts.dereference {
        std::fs::metadata(&dest.at)
    } else {
        std::fs::symlink_metadata(&dest.at)
    };
    let src_is_dir = info.is_dir() || (opts.dereference && info.is_symlink());
    if let Ok(there_m) = &there {
        if same_meta(&src.at, &dest.at, info, there_m) {
            let dest_text = text(dest);
            let msg = format!("src and dest cannot be the same {dest_text}");
            return Err(refuse(cx, "ERR_FS_CP_EINVAL", msg));
        }
        if src_is_dir && !there_m.is_dir() {
            let (src_text, dest_text) = (text(src), text(dest));
            let msg =
                format!("Cannot overwrite non-directory {dest_text} with directory {src_text}");
            return Err(refuse(cx, "ERR_FS_CP_DIR_TO_NON_DIR", msg));
        }
        if !src_is_dir && there_m.is_dir() {
            let (src_text, dest_text) = (text(src), text(dest));
            let msg =
                format!("Cannot overwrite directory {dest_text} with non-directory {src_text}");
            return Err(refuse(cx, "ERR_FS_CP_NON_DIR_TO_DIR", msg));
        }
    }

    if src_is_dir {
        let (mut src_text, dest_text) = (text(src), text(dest));
        if !src_text.ends_with(std::path::MAIN_SEPARATOR) {
            src_text.push(std::path::MAIN_SEPARATOR);
        }
        if dest_text.starts_with(&src_text) || (!filtered && holds(&src.at, &dest.at)) {
            let msg = format!("Cannot copy {src_text} to a subdirectory of self {dest_text}");
            return Err(refuse(cx, "ERR_FS_CP_EINVAL", msg));
        }
        if !opts.recursive {
            let msg = format!("Recursive option not enabled, cannot copy a directory: {src_text}");
            return Err(refuse(cx, "ERR_FS_EISDIR", msg));
        }
    }
    if let Some((code, what)) = special(info) {
        let dest_text = text(dest);
        return Err(refuse(cx, code, format!("Cannot copy {what}: {dest_text}")));
    }
    let dest_exists = there.is_ok();
    let there_ok_or_enoent = match &there {
        Ok(_) => true,
        Err(e) => uv_of(e).0 == "ENOENT",
    };
    if !dest_exists && let Some(parent) = dest.at.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let reusable = if there_ok_or_enoent && (!opts.dereference || !lmeta.is_symlink()) {
        Some(lmeta)
    } else {
        None
    };
    Ok((reusable, dest_exists))
}

#[cfg(unix)]
fn classify_meta_unix(m: &Metadata, recursive: bool) -> (SrcKind, u32, bool) {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let ft = m.file_type();
    let perm = m.mode() & 0o7777;
    if ft.is_dir() {
        let k = if recursive {
            SrcKind::Dir
        } else {
            SrcKind::DirNoRecursive
        };
        return (k, perm, false);
    }
    if ft.is_file() {
        return (SrcKind::PlainFile, perm, true);
    }
    if ft.is_char_device() || ft.is_block_device() {
        return (SrcKind::PlainFile, perm, false);
    }
    if ft.is_symlink() {
        return (SrcKind::Symlink, perm, false);
    }
    if ft.is_socket() {
        return (SrcKind::Socket, perm, false);
    }
    if ft.is_fifo() {
        return (SrcKind::Fifo, perm, false);
    }
    (SrcKind::Other, perm, false)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn copy_sync<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    cp_data: Local<'s>,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
    opts_obj: Option<Local<'s, JsObject>>,
    pre_stat: Option<(&Metadata, bool)>,
) -> JsResult<()> {
    cx.poll_interrupt()?;
    let (kind, src_perm, dest_exists, src_is_file) = {
        #[cfg(unix)]
        let fast = if let Some((src_m, d_exists)) = pre_stat
            && stats_methods_untouched(cx, cp_data)?
        {
            let (k, p, is_f) = classify_meta_unix(src_m, opts.recursive);
            Some((k, p, d_exists, is_f))
        } else {
            None
        };
        #[cfg(not(unix))]
        let fast: Option<(SrcKind, u32, bool, bool)> = {
            let _ = pre_stat;
            None
        };
        if let Some(v) = fast {
            v
        } else {
            let link = !opts.dereference;
            let src_nums = super::stat_numbers(cx, src, link, false)?.ok_or_else(|| {
                src.fail_uv(cx, uv("ENOENT"), if link { "lstat" } else { "stat" })
            })?;
            let dest_nums = super::stat_numbers(cx, dest, link, true)?;
            let k = classify_src_stat(cx, front_rec, cp_data, &src_nums, opts.recursive)?;
            let is_reg = mode_kind(&src_nums) == S_IFREG;
            (k, mode_perm(&src_nums), dest_nums.is_some(), is_reg)
        }
    };

    match kind {
        SrcKind::Dir => {
            if !dest_exists {
                copy_dir_sync(
                    cx,
                    front_rec,
                    cp_data,
                    src,
                    dest,
                    opts,
                    opts_obj,
                    true,
                    Some(src_perm),
                )
            } else if opts.error_on_exist && !opts.force {
                Err(exists_error(cx, front_rec, &dest.shown()))
            } else {
                copy_dir_sync(
                    cx, front_rec, cp_data, src, dest, opts, opts_obj, false, None,
                )
            }
        }
        SrcKind::PlainFile => on_file_sync(
            cx,
            front_rec,
            src_perm,
            src_is_file,
            dest_exists,
            src,
            dest,
            opts,
        ),
        SrcKind::Symlink => on_link_sync(
            cx,
            front_rec,
            dest_exists,
            src,
            dest,
            opts.verbatim_symlinks,
        ),
        SrcKind::Socket => {
            let d = dest.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_SOCKET",
                "Cannot copy a socket file",
                "EINVAL",
                &format!("cannot copy a socket file: {d}"),
                &d,
            ))
        }
        SrcKind::Fifo => {
            let d = dest.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_FIFO_PIPE",
                "Cannot copy a FIFO pipe",
                "EINVAL",
                &format!("cannot copy a FIFO pipe: {d}"),
                &d,
            ))
        }
        SrcKind::DirNoRecursive | SrcKind::Other => {
            let s = src.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_EISDIR",
                "Path is a directory",
                "EISDIR",
                &format!("{s} is a directory (not copied)"),
                &s,
            ))
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn on_file_sync<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src_mode: u32,
    src_is_file: bool,
    dest_exists: bool,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<()> {
    if !dest_exists {
        return copy_file_sync(cx, src_mode, src, dest, opts);
    }
    if opts.force {
        return override_file_sync(
            cx,
            src,
            dest,
            src_is_file,
            opts.mode,
            opts.preserve_timestamps,
        );
    }
    if opts.error_on_exist {
        return Err(exists_error(cx, front_rec, &dest.shown()));
    }
    Ok(())
}

/// Applies timestamps and mode after `copy_file` finished copying `src` -> `dest`.
#[inline(never)]
fn finish_copied_file(
    cx: &mut Cx<'_>,
    src: &FsPath,
    dest: &FsPath,
    src_mode: u32,
    opts: CpFlags,
) -> JsResult<()> {
    if opts.preserve_timestamps {
        if (src_mode & 0o200) == 0 {
            exec_chmod(cx, dest, src_mode | 0o200)?;
        }
        copy_times(&src.at, &dest.at).map_err(|s| s.throw(cx))?;
    }
    exec_chmod(cx, dest, src_mode)
}

#[inline(never)]
fn copy_file_sync(
    cx: &mut Cx<'_>,
    src_mode: u32,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<()> {
    if let Err(e) = copy_file(&src.at, &dest.at, opts.mode) {
        return Err(throw_uv_pair(
            cx,
            copy_error(&e),
            "copyfile",
            &src.shown(),
            &dest.shown(),
        ));
    }
    finish_copied_file(cx, src, dest, src_mode, opts)
}

#[inline(never)]
fn override_file_sync(
    cx: &mut Cx<'_>,
    src: &FsPath,
    dest: &FsPath,
    src_is_file: bool,
    mode: i32,
    preserve_timestamps: bool,
) -> JsResult<()> {
    if let Err(e) = remove_file(&dest.at) {
        return Err(throw_cp(cx, uv_of(&e), "unlink", &text(dest)));
    }
    if mode == 0 && !src_is_file && std::fs::metadata(&src.at).is_ok_and(|m| !m.is_file()) {
        let code = if cfg!(target_os = "macos") {
            "ENOTSUP"
        } else {
            "EINVAL"
        };
        return Err(throw_cp(cx, uv(code), "cp", &text(dest)));
    }
    if let Err(e) = copy_file(&src.at, &dest.at, mode) {
        let uv = copy_error(&e);
        if mode == 0 {
            return Err(throw_cp(cx, uv, "cp", &text(dest)));
        }
        return Err(throw_uv_pair(cx, uv, "cp", &text(src), &text(dest)));
    }
    if preserve_timestamps && let Err(e) = copy_times(&src.at, &dest.at) {
        return Err(e.throw(cx));
    }
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn copy_dir_sync<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    cp_data: Local<'s>,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
    opts_obj: Option<Local<'s, JsObject>>,
    mk_dir: bool,
    src_mode: Option<u32>,
) -> JsResult<()> {
    let Some(merged) = opts_obj else {
        let rt = shared(cx)?;
        let options = Options {
            force: opts.force,
            dereference: opts.dereference,
            error_on_exist: opts.error_on_exist,
            verbatim: opts.verbatim_symlinks,
            times: opts.preserve_timestamps,
            cwd: &rt.proc.cwd,
        };
        let names = (PathBuf::from(src.given()), PathBuf::from(dest.given()));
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
        return r.map_err(|stop| stop.throw(cx));
    };

    if mk_dir {
        mkdir_at(cx, dest, 0o777, false)?;
    }

    // Read directory names up front so no OS dir handle stays open across filter calls or deep trees.
    let names = read_dir_names_os(cx, src, false)?;
    let body_r = (|| -> JsResult<()> {
        for name in names {
            cx.poll_interrupt()?;
            let src_item_os = below(src.given(), &name);
            let dest_item_os = below(dest.given(), &name);
            let src_item_js = parts::exact(cx, front_rec, &src_item_os)?;
            let dest_item_js = parts::exact(cx, front_rec, &dest_item_os)?;
            if should_copy_sync(cx, src_item_js, dest_item_js, Some(merged))? {
                let cur_opts = read_cp_flags_from_opts(cx, merged)?;
                let src_item = FsPath::of(cx, src_item_os)?;
                let dest_item = FsPath::of(cx, dest_item_os)?;
                copy_sync(
                    cx,
                    front_rec,
                    cp_data,
                    &src_item,
                    &dest_item,
                    cur_opts,
                    Some(merged),
                    None,
                )?;
            }
        }
        Ok(())
    })();

    let finish = |cx: &mut Cx<'s>| -> JsResult<()> {
        let pt_v = cx.get(merged, "preserveTimestamps")?;
        if cx.to_boolean(pt_v) {
            copy_times(&src.at, &dest.at).map_err(|s| s.throw(cx))?;
        }
        if let Some(m) = src_mode {
            exec_chmod(cx, dest, m)?;
        }
        Ok(())
    };
    match body_r {
        Ok(()) => finish(cx),
        Err(t) => {
            let err = cx.catch_exception(t)?;
            finish(cx)?;
            Err(cx.throw(err))
        }
    }
}

fn open_read_dir_os(cx: &mut Cx<'_>, path: &FsPath, named: bool) -> JsResult<std::fs::ReadDir> {
    let here = cfg!(windows) && path.given().is_empty();
    let rt = shared(cx)?;
    let at = if here { &rt.proc.cwd } else { &path.at };
    match std::fs::read_dir(at) {
        Ok(d) => Ok(d),
        Err(e) => {
            let file = cfg!(windows) && path.at.is_file();
            let uv = if file { uv("ENOTDIR") } else { uv_of(&e) };
            if named {
                Err(path.fail_uv(cx, uv, "opendir"))
            } else {
                Err(throw_uv(cx, uv, "opendir", None))
            }
        }
    }
}

fn read_dir_names_os(cx: &mut Cx<'_>, path: &FsPath, named: bool) -> JsResult<Vec<OsString>> {
    let iter = open_read_dir_os(cx, path, named)?;
    let mut out: Vec<OsString> = Vec::new();
    for entry in iter {
        let entry = entry.map_err(|e| throw_uv(cx, uv_of(&e), "readdir", None))?;
        out.push(entry.file_name());
    }
    Ok(out)
}

fn read_link_string(cx: &mut Cx<'_>, path: &FsPath) -> JsResult<String> {
    match std::fs::read_link(&path.at) {
        Ok(p) => Ok(crate::module::plain(p).to_string_lossy().into_owned()),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(4390) => {
            Err(path.fail_uv(cx, uv("EINVAL"), "readlink"))
        }
        Err(e) => Err(path.fail(cx, &e, "readlink")),
    }
}

#[inline(never)]
fn on_link_sync<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    dest_exists: bool,
    src: &FsPath,
    dest: &FsPath,
    verbatim_symlinks: bool,
) -> JsResult<()> {
    let mut resolved_src = read_link_string(cx, src)?;
    if !verbatim_symlinks && !path_is_absolute(&resolved_src) {
        let dir = path_dirname(&src.given().to_string_lossy());
        resolved_src = path_resolve_pair(cx, &dir, &resolved_src)?;
    }
    let src_is_dir = src.at.is_dir();
    let link_flags = if src_is_dir {
        LinkType::Dir.flags()
    } else {
        LinkType::File.flags()
    };
    let target_fs = FsPath::of(cx, OsString::from(&resolved_src))?;
    if !dest_exists {
        return exec_symlink(cx, &target_fs, dest, link_flags);
    }
    let mut resolved_dest = match std::fs::read_link(&dest.at) {
        Ok(p) => crate::module::plain(p).to_string_lossy().into_owned(),
        Err(e) => {
            let code = if cfg!(windows) && e.raw_os_error() == Some(4390) {
                "EINVAL"
            } else {
                uv_of(&e).0
            };
            if code == "EINVAL" || code == "UNKNOWN" {
                return exec_symlink(cx, &target_fs, dest, link_flags);
            }
            return Err(dest.fail(cx, &e, "readlink"));
        }
    };
    if !path_is_absolute(&resolved_dest) {
        let dir = path_dirname(&dest.given().to_string_lossy());
        resolved_dest = path_resolve_pair(cx, &dir, &resolved_dest)?;
    }
    if src_is_dir && is_src_subdir(cx, &resolved_src, &resolved_dest)? {
        return Err(subdir_error(
            cx,
            front_rec,
            &resolved_src,
            &resolved_dest,
            &dest.shown(),
        ));
    }
    let dest_follow = super::stat_numbers(cx, dest, false, false)?
        .ok_or_else(|| dest.fail_uv(cx, uv("ENOENT"), "stat"))?;
    if is_dir_nums(&dest_follow) && is_src_subdir(cx, &resolved_dest, &resolved_src)? {
        return Err(overwrite_error(
            cx,
            front_rec,
            &resolved_dest,
            &resolved_src,
            &dest.shown(),
        ));
    }
    super::unlink_at(cx, dest)?;
    exec_symlink(cx, &target_fs, dest, link_flags)
}

// ---- Async `fs.cp` and `fs.promises.cp` ----------------------------------------------------------

fn fs_cp<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let opt_arg = args.get(2);
    let (opts_v, cb) = if opt_arg.is_callable() {
        (Local::undefined(), opt_arg)
    } else {
        (opt_arg, args.get(3))
    };
    checks::function(cx, front_rec, cb, "cb")?;
    let (opts, filter) = validate_cp_options(cx, front_rec, opts_v)?;
    let src_arg = args.get(0);
    let dest_arg = args.get(1);
    let src_given = checks::given_path(cx, front_rec, src_arg, "src")?;
    let dest_given = checks::given_path(cx, front_rec, dest_arg, "dest")?;
    let src_os = src_given.name(cx)?;
    let dest_os = dest_given.name(cx)?;
    let src_js = exact_path_js(cx, front_rec, src_arg, &src_os)?;
    let dest_js = exact_path_js(cx, front_rec, dest_arg, &dest_os)?;

    let promise = start_async_cp(
        cx,
        front_rec,
        (args.callee().into(), this),
        src_os,
        src_js,
        dest_os,
        dest_js,
        opts,
        filter,
    )?;
    let state = cx.new_record(&[front_rec, cb]);
    cx.await_host(promise, cp_cb_done, state)?;
    Ok(Local::undefined())
}

fn cp_cb_done<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    value: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    let [front_rec, cb] = slots(cx, state, 0)?;
    if rejected {
        promises::push_next_tick(cx, front_rec, cb, &[value])
    } else {
        // Matches Node `util.callbackify`: passes `(null, result)` (2 arguments).
        promises::push_next_tick(cx, front_rec, cb, &[Local::null(), value])
    }
}

fn promises_cp<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let promise = promises::new_promise(cx);
    let started = (|| -> JsResult<Local<'s, JsObject>> {
        let (opts, filter) = validate_cp_options(cx, front_rec, args.get(2))?;
        let src_arg = args.get(0);
        let dest_arg = args.get(1);
        let src_given = checks::given_path(cx, front_rec, src_arg, "src")?;
        let dest_given = checks::given_path(cx, front_rec, dest_arg, "dest")?;
        let src_os = src_given.name(cx)?;
        let dest_os = dest_given.name(cx)?;
        let src_js = exact_path_js(cx, front_rec, src_arg, &src_os)?;
        let dest_js = exact_path_js(cx, front_rec, dest_arg, &dest_os)?;
        start_async_cp(
            cx,
            front_rec,
            (args.callee().into(), this),
            src_os,
            src_js,
            dest_os,
            dest_js,
            opts,
            filter,
        )
    })();
    match started {
        Ok(p) => Ok(p.into()),
        Err(t) => promises::reject_thrown(cx, promise, t),
    }
}

#[allow(clippy::too_many_arguments)]
fn start_async_cp<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    src_os: OsString,
    src_js: Local<'s>,
    dest_os: OsString,
    dest_js: Local<'s>,
    opts: CpFlags,
    opts_obj: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s, JsObject>> {
    match opts_obj {
        None => {
            // Pure-Rust multi-POLL state machine (F1): zero JS objects per copied file/dir.
            let promise = promises::new_promise(cx);
            let src_ap = AsyncPath::capture(cx, src_os)?;
            let dest_ap = AsyncPath::capture(cx, dest_os)?;
            let stack: Vec<CpWalkFrame> = Vec::new();
            let op = PendingOp::Cp(Box::new(CpPendingOp::Walk(CpWalkState {
                opts,
                stage: CpWalkStage::TopCheck {
                    src: src_ap,
                    dest: dest_ap,
                },
                stack,
            })));
            promises::schedule_op_extra(
                cx,
                front_rec,
                promise.into(),
                origin.0,
                origin.1,
                &[],
                op,
            )?;
            Ok(promise)
        }
        Some(merged) => {
            // F2 flow (`crate::flow`) for sync or async `filter(src, dest)`.
            let stack = cx.new_array();
            let items = [
                front_rec,
                merged.into(),
                src_js,
                dest_js,
                stack.into(),
                Local::boolean(true), // is_top
            ];
            flow::start::<CpFilterFlow>(cx, origin, &items)
        }
    }
}

// ---- Shared async OS validation & copy helpers ---------------------------------------------------

/// Async `checkPaths` (after filter): returns `(src_nums, dest_nums)`.
#[inline(never)]
fn async_check_paths<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<(Numbers, Option<Numbers>)> {
    let link = !opts.dereference;
    let src_nums = super::stat_numbers(cx, src, link, false)?
        .ok_or_else(|| src.fail_uv(cx, uv("ENOENT"), if link { "lstat" } else { "stat" }))?;
    let dest_nums = match numbers_at(&dest.at, link) {
        Ok(nums) => Some(nums),
        Err(e) if uv_of(&e).0 == "ENOENT" => None,
        Err(e) => return Err(dest.fail(cx, &e, if link { "lstat" } else { "stat" })),
    };
    let src_s = src.shown();
    let dest_s = dest.shown();
    if let Some(d_nums) = &dest_nums {
        if are_identical_nums(&src_nums, d_nums) {
            return Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_EINVAL",
                "Invalid src or dest",
                "EINVAL",
                "src and dest cannot be the same",
                &dest_s,
            ));
        }
        if is_dir_nums(&src_nums) && !is_dir_nums(d_nums) {
            return Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_DIR_TO_NON_DIR",
                "Cannot overwrite non-directory with directory",
                "EISDIR",
                &format!("cannot overwrite non-directory {dest_s} with directory {src_s}"),
                &dest_s,
            ));
        }
        if !is_dir_nums(&src_nums) && is_dir_nums(d_nums) {
            return Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_NON_DIR_TO_DIR",
                "Cannot overwrite directory with non-directory",
                "ENOTDIR",
                &format!("cannot overwrite directory {dest_s} with non-directory {src_s}"),
                &dest_s,
            ));
        }
    }
    if is_dir_nums(&src_nums) && is_src_subdir(cx, &src_s, &dest_s)? {
        return Err(subdir_error(cx, front_rec, &src_s, &dest_s, &dest_s));
    }
    Ok((src_nums, dest_nums))
}

/// Async `checkParentPaths` + `cpHolds`.
#[inline(never)]
fn async_check_parent_paths<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src: &FsPath,
    src_nums: &Numbers,
    dest: &FsPath,
    has_filter: bool,
) -> JsResult<()> {
    let src_s = src.shown().into_owned();
    let dest_s = dest.shown().into_owned();
    let src_parent = path_resolve_one(cx, &path_dirname(&src_s))?;
    let mut cur = dest_s.clone();
    loop {
        cx.poll_interrupt()?;
        let dest_parent = path_resolve_one(cx, &path_dirname(&cur))?;
        if dest_parent == src_parent || dest_parent == path_root(&dest_parent) {
            break;
        }
        let parent_fs = FsPath::of(cx, OsString::from(&dest_parent))?;
        match numbers_at(&parent_fs.at, false) {
            Ok(d_nums) => {
                if are_identical_nums(src_nums, &d_nums) {
                    return Err(subdir_error(cx, front_rec, &src_s, &dest_s, &dest_s));
                }
            }
            Err(e) if uv_of(&e).0 == "ENOENT" => break,
            Err(e) => return Err(parent_fs.fail(cx, &e, "stat")),
        }
        cur = dest_parent;
    }
    if is_dir_nums(src_nums) && !has_filter && holds(&src.at, &dest.at) {
        return Err(subdir_error(cx, front_rec, &src_s, &dest_s, &dest_s));
    }
    Ok(())
}

/// Ensures `dirname(dest)` exists (`checkParentDir`) using the already-resolved `dest.at`
/// so a `process.chdir()` after call time cannot redirect directory creation.
fn async_ensure_parent_dir(cx: &mut Cx<'_>, dest: &FsPath) -> JsResult<()> {
    let Some(parent_at) = dest.at.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(());
    };
    let parent_fs = FsPath {
        at: parent_at.to_path_buf(),
        given: parent_at.as_os_str().to_os_string(),
        same: false,
    };
    match numbers_at(&parent_fs.at, false) {
        Ok(_) => Ok(()),
        Err(e) if uv_of(&e).0 == "ENOENT" => {
            super::mkdir_all(cx, &parent_fs, 0o777, true)?;
            Ok(())
        }
        Err(e) => Err(parent_fs.fail(cx, &e, "stat")),
    }
}

/// Async `onFile`: checks `force`/`errorOnExist`, unlinks existing dest, and returns an async
/// file-copy descriptor so large transfers yield between chunks or offload to a worker thread.
fn async_on_file<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src_nums: &Numbers,
    dest_exists: bool,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<EntryCopy> {
    if dest_exists {
        if !opts.force {
            if opts.error_on_exist {
                return Err(exists_error(cx, front_rec, &dest.shown()));
            }
            return Ok(EntryCopy::Done);
        }
        super::unlink_at(cx, dest)?;
    }
    Ok(EntryCopy::File(AsyncFileCopy {
        src: src.clone(),
        dest: dest.clone(),
        src_mode: mode_perm(src_nums),
        opts,
        stage: AsyncFileCopyStage::Start,
    }))
}

/// Async `onLink`.
#[inline(never)]
fn async_on_link<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    dest_exists: bool,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<()> {
    let mut resolved_src = read_link_string(cx, src)?;
    if !opts.verbatim_symlinks && !path_is_absolute(&resolved_src) {
        let src_plain = crate::module::plain(src.at.clone());
        let dir = path_dirname(&src_plain.to_string_lossy());
        resolved_src = path_resolve_pair(cx, &dir, &resolved_src)?;
    }
    let src_is_dir = src.at.is_dir();
    let link_flags = if src_is_dir {
        LinkType::Dir.flags()
    } else {
        LinkType::File.flags()
    };
    let target_fs = FsPath::of(cx, OsString::from(&resolved_src))?;
    if !dest_exists {
        return exec_symlink(cx, &target_fs, dest, link_flags);
    }
    let mut resolved_dest = match std::fs::read_link(&dest.at) {
        Ok(p) => crate::module::plain(p).to_string_lossy().into_owned(),
        Err(e) => {
            let code = if cfg!(windows) && e.raw_os_error() == Some(4390) {
                "EINVAL"
            } else {
                uv_of(&e).0
            };
            if code == "EINVAL" || code == "UNKNOWN" {
                return exec_symlink(cx, &target_fs, dest, link_flags);
            }
            return Err(dest.fail(cx, &e, "readlink"));
        }
    };
    if !path_is_absolute(&resolved_dest) {
        let dest_plain = crate::module::plain(dest.at.clone());
        let dir = path_dirname(&dest_plain.to_string_lossy());
        resolved_dest = path_resolve_pair(cx, &dir, &resolved_dest)?;
    }
    if src_is_dir && is_src_subdir(cx, &resolved_src, &resolved_dest)? {
        return Err(subdir_error(
            cx,
            front_rec,
            &resolved_src,
            &resolved_dest,
            &dest.shown(),
        ));
    }
    let src_follow = super::stat_numbers(cx, src, false, false)?
        .ok_or_else(|| src.fail_uv(cx, uv("ENOENT"), "stat"))?;
    if is_dir_nums(&src_follow) && is_src_subdir(cx, &resolved_dest, &resolved_src)? {
        return Err(overwrite_error(
            cx,
            front_rec,
            &resolved_dest,
            &resolved_src,
            &dest.shown(),
        ));
    }
    super::unlink_at(cx, dest)?;
    exec_symlink(cx, &target_fs, dest, link_flags)
}

/// Outcome of `async_copy_entry`: finished (skip/link), directory to traverse, or regular file
/// to copy non-blockingly via `AsyncFileCopy`.
enum EntryCopy {
    Done,
    Dir {
        entries: Box<std::fs::ReadDir>,
        had_dest: bool,
        src_mode: u32,
    },
    File(AsyncFileCopy),
}

pub(super) struct AsyncFileCopy {
    src: FsPath,
    dest: FsPath,
    src_mode: u32,
    opts: CpFlags,
    stage: AsyncFileCopyStage,
}

enum AsyncFileCopyStage {
    Start,
    Thread,
    #[cfg(unix)]
    Steps(FileCopy),
}

enum FileCopyStep {
    Done(Option<Vec<CpWalkFrame>>),
    Pending,
}

fn fail_copy_file(cx: &mut Cx<'_>, src: &FsPath, dest: &FsPath, e: &std::io::Error) -> Throw {
    throw_uv_pair(cx, copy_error(e), "copyfile", &src.shown(), &dest.shown())
}

enum CopyWrap {
    Walk {
        opts: CpFlags,
        stack: Vec<CpWalkFrame>,
    },
    Entry,
}

impl CopyWrap {
    fn into_op(self, fc: AsyncFileCopy) -> PendingOp {
        match self {
            CopyWrap::Walk { opts, stack } => {
                PendingOp::Cp(Box::new(CpPendingOp::Walk(CpWalkState {
                    opts,
                    stage: CpWalkStage::CopyingFile(fc),
                    stack,
                })))
            }
            CopyWrap::Entry => PendingOp::Cp(Box::new(CpPendingOp::CopyEntryFile(fc))),
        }
    }

    fn recover_stack(self) -> Option<Vec<CpWalkFrame>> {
        match self {
            CopyWrap::Walk { stack, .. } => Some(stack),
            CopyWrap::Entry => None,
        }
    }
}

/// Advances an `AsyncFileCopy` by one non-blocking step (or thread offload for `copy::one_call`).
/// Non-generic (`CopyWrap`) so LLVM emits a single copy instead of 3 monomorphizations.
#[inline(never)]
fn advance_file_copy<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut fc: AsyncFileCopy,
    answer: Option<std::io::Result<super::work::Gave>>,
    wrap: CopyWrap,
) -> JsResult<FileCopyStep> {
    let stage = std::mem::replace(&mut fc.stage, AsyncFileCopyStage::Start);
    match stage {
        AsyncFileCopyStage::Thread => {
            if let Some(Err(e)) = answer {
                return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e));
            }
        }
        #[cfg(unix)]
        AsyncFileCopyStage::Steps(mut step) => {
            if sc.early {
                loop {
                    match step.step() {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(e) => return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e)),
                    }
                }
            } else {
                match step.step() {
                    Ok(true) => {}
                    Ok(false) => {
                        fc.stage = AsyncFileCopyStage::Steps(step);
                        sc.next_poll(cx, wrap.into_op(fc))?;
                        return Ok(FileCopyStep::Pending);
                    }
                    Err(e) => return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e)),
                }
            }
        }
        AsyncFileCopyStage::Start => {
            if one_call(&fc.src.at, &fc.dest.at) {
                let src_at = fc.src.at.clone();
                let dest_at = fc.dest.at.clone();
                let mode = fc.opts.mode;
                fc.stage = if sc.early || shared(cx)?.files.works.ending() {
                    AsyncFileCopyStage::Start
                } else {
                    AsyncFileCopyStage::Thread
                };
                let op = wrap.into_op(fc);
                match promises::copy_via_thread(cx, sc, src_at, dest_at, mode, op)? {
                    None => return Ok(FileCopyStep::Pending),
                    Some((boxed, res)) => {
                        let (fc_back, stack_back) = match *boxed {
                            PendingOp::Cp(cp_op) => match *cp_op {
                                CpPendingOp::CopyEntryFile(f) => (Some(f), None),
                                CpPendingOp::Walk(w) => match w.stage {
                                    CpWalkStage::CopyingFile(f) => (Some(f), Some(w.stack)),
                                    _ => (None, Some(w.stack)),
                                },
                                _ => (None, None),
                            },
                            _ => (None, None),
                        };
                        let Some(fc_back) = fc_back else {
                            return Ok(FileCopyStep::Done(stack_back));
                        };
                        if let Err(e) = res {
                            return Err(fail_copy_file(cx, &fc_back.src, &fc_back.dest, &e));
                        }
                        finish_copied_file(
                            cx,
                            &fc_back.src,
                            &fc_back.dest,
                            fc_back.src_mode,
                            fc_back.opts,
                        )?;
                        return Ok(FileCopyStep::Done(stack_back));
                    }
                }
            }
            #[cfg(unix)]
            match FileCopy::begin(&fc.src.at, &fc.dest.at, fc.opts.mode, true) {
                Ok(None) => {}
                Ok(Some(mut step)) => {
                    if sc.early {
                        loop {
                            match step.step() {
                                Ok(true) => break,
                                Ok(false) => {}
                                Err(e) => return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e)),
                            }
                        }
                    } else {
                        match step.step() {
                            Ok(true) => {}
                            Ok(false) => {
                                fc.stage = AsyncFileCopyStage::Steps(step);
                                sc.next_poll(cx, wrap.into_op(fc))?;
                                return Ok(FileCopyStep::Pending);
                            }
                            Err(e) => return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e)),
                        }
                    }
                }
                Err(e) => return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e)),
            }
            #[cfg(windows)]
            if let Err(e) = copy_file(&fc.src.at, &fc.dest.at, fc.opts.mode) {
                return Err(fail_copy_file(cx, &fc.src, &fc.dest, &e));
            }
        }
    }
    finish_copied_file(cx, &fc.src, &fc.dest, fc.src_mode, fc.opts)?;
    Ok(FileCopyStep::Done(wrap.recover_stack()))
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn async_copy_entry<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src_nums: &Numbers,
    dest_exists: bool,
    src: &FsPath,
    dest: &FsPath,
    opts: CpFlags,
) -> JsResult<EntryCopy> {
    let more_rec = more::more_of(cx, front_rec)?;
    let [cp_data] = slots(cx, more_rec, more::CP_DATA)?;
    match classify_src_stat(cx, front_rec, cp_data, src_nums, opts.recursive)? {
        SrcKind::Dir => {
            if dest_exists && opts.error_on_exist && !opts.force {
                return Err(exists_error(cx, front_rec, &dest.shown()));
            }
            if !dest_exists {
                mkdir_at(cx, dest, 0o777, false)?;
            }
            let entries = open_read_dir_os(cx, src, true)?;
            Ok(EntryCopy::Dir {
                entries: Box::new(entries),
                had_dest: dest_exists,
                src_mode: mode_perm(src_nums),
            })
        }
        SrcKind::DirNoRecursive => {
            let s = src.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_EISDIR",
                "Path is a directory",
                "EISDIR",
                &format!("{s} is a directory (not copied)"),
                &s,
            ))
        }
        SrcKind::PlainFile => async_on_file(cx, front_rec, src_nums, dest_exists, src, dest, opts),
        SrcKind::Symlink => {
            async_on_link(cx, front_rec, dest_exists, src, dest, opts)?;
            Ok(EntryCopy::Done)
        }
        SrcKind::Socket => {
            let d = dest.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_SOCKET",
                "Cannot copy a socket file",
                "EINVAL",
                &format!("cannot copy a socket file: {d}"),
                &d,
            ))
        }
        SrcKind::Fifo => {
            let d = dest.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_FIFO_PIPE",
                "Cannot copy a FIFO pipe",
                "EINVAL",
                &format!("cannot copy a FIFO pipe: {d}"),
                &d,
            ))
        }
        SrcKind::Other => {
            let d = dest.shown();
            Err(cp_system_error(
                cx,
                front_rec,
                "ERR_FS_CP_UNKNOWN",
                "Cannot copy an unknown file type",
                "EINVAL",
                &format!("cannot copy an unknown file type: {d}"),
                &d,
            ))
        }
    }
}

#[inline(never)]
fn async_finish_dir(
    cx: &mut Cx<'_>,
    src: &FsPath,
    dest: &FsPath,
    had_dest: bool,
    src_mode: u32,
    preserve_timestamps: bool,
) -> JsResult<()> {
    if preserve_timestamps {
        copy_times(&src.at, &dest.at).map_err(|s| s.throw(cx))?;
    }
    if !had_dest {
        exec_chmod(cx, dest, src_mode)?;
    }
    Ok(())
}

// ---- `PendingOp::Cp` (unfiltered multi-POLL walk + single-step ops for `CpFilterFlow`) -----------

pub(super) enum CpPendingOp {
    Walk(CpWalkState),
    FilterEntry {
        src: AsyncPath,
        dest: AsyncPath,
        opts: CpFlags,
        is_top: bool,
        has_filter: bool,
    },
    ReadDirBatch {
        id: i32,
        src: AsyncPath,
        dest: AsyncPath,
    },
    CopyEntryFile(AsyncFileCopy),
    FinishDir {
        src: AsyncPath,
        dest: AsyncPath,
        had_dest: bool,
        src_mode: u32,
        preserve_timestamps: bool,
    },
}

impl CpPendingOp {
    /// True if this step would start a new filesystem mutation rather than finish an already
    /// started transfer; skipped during `work::last_calls` shutdown flush.
    pub(super) fn is_new_mutation(&self) -> bool {
        matches!(
            self,
            CpPendingOp::FilterEntry { .. }
                | CpPendingOp::ReadDirBatch { .. }
                | CpPendingOp::Walk(CpWalkState {
                    stage: CpWalkStage::TopCheck { .. } | CpWalkStage::Stepping,
                    ..
                })
        )
    }

    /// Finishes any in-flight chunked `FileCopy` when a worker terminates between POLL turns.
    #[cfg(unix)]
    pub(super) fn finish_on_drop(self) {
        let fc = match self {
            CpPendingOp::CopyEntryFile(fc) => Some(fc),
            CpPendingOp::Walk(walk) => match walk.stage {
                CpWalkStage::CopyingFile(fc) => Some(fc),
                _ => None,
            },
            _ => None,
        };
        if let Some(fc) = fc
            && let AsyncFileCopyStage::Steps(mut copy) = fc.stage
        {
            while let Ok(false) = copy.step() {}
        }
    }
}

pub(super) struct CpWalkState {
    opts: CpFlags,
    stage: CpWalkStage,
    stack: Vec<CpWalkFrame>,
}

enum CpWalkStage {
    TopCheck { src: AsyncPath, dest: AsyncPath },
    Stepping,
    CopyingFile(AsyncFileCopy),
}

struct CpWalkFrame {
    src: FsPath,
    dest: FsPath,
    entries: std::fs::ReadDir,
    had_dest: bool,
    src_mode: u32,
}

fn finish_or_next_walk<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut walk: CpWalkState,
) -> JsResult<StepOutcome<'s>> {
    if walk.stack.is_empty() {
        return sc.finish(Mode::Promise, false, Local::undefined());
    }
    walk.stage = CpWalkStage::Stepping;
    sc.next_poll(cx, PendingOp::Cp(Box::new(CpPendingOp::Walk(walk))))
}

#[inline(never)]
fn step_cp_walk<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    mut walk: CpWalkState,
    answer: Option<std::io::Result<super::work::Gave>>,
) -> JsResult<StepOutcome<'s>> {
    match walk.stage {
        CpWalkStage::TopCheck { src, dest } => {
            let src_fs = src.into_fs_path(cx)?;
            let dest_fs = dest.into_fs_path(cx)?;
            let (src_nums, dest_nums) =
                async_check_paths(cx, sc.record, &src_fs, &dest_fs, walk.opts)?;
            async_check_parent_paths(cx, sc.record, &src_fs, &src_nums, &dest_fs, false)?;
            async_ensure_parent_dir(cx, &dest_fs)?;
            match async_copy_entry(
                cx,
                sc.record,
                &src_nums,
                dest_nums.is_some(),
                &src_fs,
                &dest_fs,
                walk.opts,
            )? {
                EntryCopy::Done => sc.finish(Mode::Promise, false, Local::undefined()),
                EntryCopy::File(fc) => {
                    let wrap = CopyWrap::Walk {
                        opts: walk.opts,
                        stack: walk.stack,
                    };
                    match advance_file_copy(cx, sc, fc, None, wrap)? {
                        FileCopyStep::Pending => Ok(StepOutcome::Pending),
                        FileCopyStep::Done(_) => {
                            sc.finish(Mode::Promise, false, Local::undefined())
                        }
                    }
                }
                EntryCopy::Dir {
                    entries,
                    had_dest,
                    src_mode,
                } => {
                    walk.stack.push(CpWalkFrame {
                        src: src_fs,
                        dest: dest_fs,
                        entries: *entries,
                        had_dest,
                        src_mode,
                    });
                    walk.stage = CpWalkStage::Stepping;
                    sc.next_poll(cx, PendingOp::Cp(Box::new(CpPendingOp::Walk(walk))))
                }
            }
        }
        CpWalkStage::CopyingFile(fc) => {
            let opts = walk.opts;
            let stack_empty = walk.stack.is_empty();
            let wrap = CopyWrap::Walk {
                opts,
                stack: walk.stack,
            };
            match advance_file_copy(cx, sc, fc, answer, wrap)? {
                FileCopyStep::Pending => Ok(StepOutcome::Pending),
                FileCopyStep::Done(recovered) => {
                    if stack_empty {
                        return sc.finish(Mode::Promise, false, Local::undefined());
                    }
                    finish_or_next_walk(
                        cx,
                        sc,
                        CpWalkState {
                            opts,
                            stage: CpWalkStage::Stepping,
                            stack: recovered.unwrap_or_default(),
                        },
                    )
                }
            }
        }
        CpWalkStage::Stepping => {
            let Some(frame) = walk.stack.last_mut() else {
                return sc.finish(Mode::Promise, false, Local::undefined());
            };
            if let Some(entry_res) = frame.entries.next() {
                let name = entry_res
                    .map_err(|e| throw_uv(cx, uv_of(&e), "readdir", None))?
                    .file_name();
                let src_item = frame.src.join_child(&name);
                let dest_item = frame.dest.join_child(&name);
                let (src_nums, dest_nums) =
                    async_check_paths(cx, sc.record, &src_item, &dest_item, walk.opts)?;
                match async_copy_entry(
                    cx,
                    sc.record,
                    &src_nums,
                    dest_nums.is_some(),
                    &src_item,
                    &dest_item,
                    walk.opts,
                )? {
                    EntryCopy::Done => {}
                    EntryCopy::Dir {
                        entries,
                        had_dest,
                        src_mode,
                    } => {
                        walk.stack.push(CpWalkFrame {
                            src: src_item,
                            dest: dest_item,
                            entries: *entries,
                            had_dest,
                            src_mode,
                        });
                    }
                    EntryCopy::File(fc) => {
                        let opts = walk.opts;
                        let wrap = CopyWrap::Walk {
                            opts,
                            stack: walk.stack,
                        };
                        match advance_file_copy(cx, sc, fc, None, wrap)? {
                            FileCopyStep::Pending => return Ok(StepOutcome::Pending),
                            FileCopyStep::Done(recovered) => {
                                return finish_or_next_walk(
                                    cx,
                                    sc,
                                    CpWalkState {
                                        opts,
                                        stage: CpWalkStage::Stepping,
                                        stack: recovered.unwrap_or_default(),
                                    },
                                );
                            }
                        }
                    }
                }
            } else if let Some(done_frame) = walk.stack.pop() {
                async_finish_dir(
                    cx,
                    &done_frame.src,
                    &done_frame.dest,
                    done_frame.had_dest,
                    done_frame.src_mode,
                    walk.opts.preserve_timestamps,
                )?;
            }
            finish_or_next_walk(cx, sc, walk)
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn step_cp_filter_entry<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    src: AsyncPath,
    dest: AsyncPath,
    opts: CpFlags,
    is_top: bool,
    has_filter: bool,
) -> JsResult<StepOutcome<'s>> {
    let src_fs = src.into_fs_path(cx)?;
    let dest_fs = dest.into_fs_path(cx)?;
    let (src_nums, dest_nums) = async_check_paths(cx, sc.record, &src_fs, &dest_fs, opts)?;
    if is_top {
        async_check_parent_paths(cx, sc.record, &src_fs, &src_nums, &dest_fs, has_filter)?;
        if !has_filter && is_dir_nums(&src_nums) && holds(&src_fs.at, &dest_fs.at) {
            let s = src_fs.shown();
            let d = dest_fs.shown();
            return Err(subdir_error(cx, sc.record, &s, &d, &d));
        }
        async_ensure_parent_dir(cx, &dest_fs)?;
    }
    match async_copy_entry(
        cx,
        sc.record,
        &src_nums,
        dest_nums.is_some(),
        &src_fs,
        &dest_fs,
        opts,
    )? {
        EntryCopy::Done => sc.finish(Mode::Promise, false, Local::null()),
        EntryCopy::File(fc) => match advance_file_copy(cx, sc, fc, None, CopyWrap::Entry)? {
            FileCopyStep::Pending => Ok(StepOutcome::Pending),
            FileCopyStep::Done(_) => sc.finish(Mode::Promise, false, Local::null()),
        },
        EntryCopy::Dir {
            entries,
            had_dest,
            src_mode,
        } => {
            let id = dir::register_read_dir(cx, *entries)?;
            let info = cx.new_record(&[
                Local::int32(id),
                Local::boolean(had_dest),
                Local::int32(src_mode as i32),
            ]);
            sc.finish(Mode::Promise, false, info.into())
        }
    }
}

#[inline(never)]
fn step_cp_read_batch<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    id: i32,
    src: AsyncPath,
    dest: AsyncPath,
) -> JsResult<StepOutcome<'s>> {
    let src_fs = src.into_fs_path(cx)?;
    let dest_fs = dest.into_fs_path(cx)?;
    match dir::read_dir_names_batch(cx, id, 32)? {
        None => {
            dir::close_dir_id(cx, id)?;
            sc.finish(Mode::Promise, false, Local::null())
        }
        Some(names) => {
            let arr = cx.new_array();
            for (i, name) in (0_u64..).zip(names) {
                let s_os = below(src_fs.given(), &name);
                let d_os = below(dest_fs.given(), &name);
                let s_js = parts::exact(cx, sc.record, &s_os)?;
                let d_js = parts::exact(cx, sc.record, &d_os)?;
                let pair = cx.new_record(&[s_js, d_js]);
                cx.create_data_property_index_or_throw(arr, i, pair)?;
            }
            sc.finish(Mode::Promise, false, arr.into())
        }
    }
}

#[inline(never)]
pub(super) fn step_cp_op<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: CpPendingOp,
    answer: Option<std::io::Result<super::work::Gave>>,
) -> JsResult<StepOutcome<'s>> {
    match op {
        CpPendingOp::Walk(walk) => step_cp_walk(cx, sc, walk, answer),
        CpPendingOp::CopyEntryFile(fc) => {
            match advance_file_copy(cx, sc, fc, answer, CopyWrap::Entry)? {
                FileCopyStep::Pending => Ok(StepOutcome::Pending),
                FileCopyStep::Done(_) => sc.finish(Mode::Promise, false, Local::null()),
            }
        }
        CpPendingOp::FilterEntry {
            src,
            dest,
            opts,
            is_top,
            has_filter,
        } => step_cp_filter_entry(cx, sc, src, dest, opts, is_top, has_filter),
        CpPendingOp::ReadDirBatch { id, src, dest } => step_cp_read_batch(cx, sc, id, src, dest),
        CpPendingOp::FinishDir {
            src,
            dest,
            had_dest,
            src_mode,
            preserve_timestamps,
        } => {
            let src_fs = src.into_fs_path(cx)?;
            let dest_fs = dest.into_fs_path(cx)?;
            async_finish_dir(
                cx,
                &src_fs,
                &dest_fs,
                had_dest,
                src_mode,
                preserve_timestamps,
            )?;
            sc.finish(Mode::Promise, false, Local::undefined())
        }
    }
}

// ---- `CpFilterFlow` (F2 `crate::flow` for sync/async `options.filter`) ---------------------------

const CF_FRONT: u32 = 0;
const CF_OPTS_OBJ: u32 = 1;
const CF_CUR_SRC: u32 = 2;
const CF_CUR_DEST: u32 = 3;
const CF_STACK: u32 = 4;
const CF_IS_TOP: u32 = 5;

const CF_STEP_AFTER_FILTER: u32 = 1;
const CF_STEP_AFTER_ENTRY: u32 = 2;
const CF_STEP_AFTER_FINISH_DIR: u32 = 3;
const CF_STEP_AFTER_BATCH: u32 = 4;

// Filter stack frame slots: `[f_src, f_dest, dir_id, batch_arr, idx, had_dest, mode]`
const FF_SRC: u64 = 0;
const FF_DIR_ID: u64 = 2;
const FF_BATCH: u64 = 3;
const FF_IDX: u64 = 4;

struct CpFilterFlow;

fn schedule_cp_read_batch<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    id: i32,
    src_js: Local<'s>,
    dest_js: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let promise = promises::new_promise(cx);
    let src_os = checks::given_path(cx, front_rec, src_js, "src")?.name(cx)?;
    let dest_os = checks::given_path(cx, front_rec, dest_js, "dest")?.name(cx)?;
    let op = PendingOp::Cp(Box::new(CpPendingOp::ReadDirBatch {
        id,
        src: AsyncPath::capture(cx, src_os)?,
        dest: AsyncPath::capture(cx, dest_os)?,
    }));
    promises::schedule_op_extra(
        cx,
        front_rec,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        op,
    )?;
    Ok(promise)
}

fn close_filter_stack_dirs<'s>(cx: &mut Cx<'s>, s: FlowState<'s>) {
    let Some(stack) = s.get(cx, CF_STACK).as_array() else {
        return;
    };
    let slen = cx.array_length(stack).unwrap_or(0);
    for i in 0..slen {
        if let Some(frame_v) = cx.dense_element(stack, i)
            && let Ok([dir_id_v]) = slots::<1>(cx, frame_v, FF_DIR_ID)
            && let Some(id) = dir_id_v.as_int32()
            && id > 0
        {
            let _ = dir::close_dir_id(cx, id);
            front::put_slot(cx, frame_v, FF_DIR_ID, Local::int32(0));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn schedule_cp_filter_entry<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src_js: Local<'s>,
    dest_js: Local<'s>,
    opts: CpFlags,
    is_top: bool,
    has_filter: bool,
) -> JsResult<Local<'s, JsObject>> {
    let promise = promises::new_promise(cx);
    let src_os = checks::given_path(cx, front_rec, src_js, "src")?.name(cx)?;
    let dest_os = checks::given_path(cx, front_rec, dest_js, "dest")?.name(cx)?;
    let op = PendingOp::Cp(Box::new(CpPendingOp::FilterEntry {
        src: AsyncPath::capture(cx, src_os)?,
        dest: AsyncPath::capture(cx, dest_os)?,
        opts,
        is_top,
        has_filter,
    }));
    promises::schedule_op_extra(
        cx,
        front_rec,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        op,
    )?;
    Ok(promise)
}

fn schedule_cp_finish_dir<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    src_js: Local<'s>,
    dest_js: Local<'s>,
    had_dest: bool,
    src_mode: u32,
    preserve_timestamps: bool,
) -> JsResult<Local<'s, JsObject>> {
    let promise = promises::new_promise(cx);
    let src_os = checks::given_path(cx, front_rec, src_js, "src")?.name(cx)?;
    let dest_os = checks::given_path(cx, front_rec, dest_js, "dest")?.name(cx)?;
    let op = PendingOp::Cp(Box::new(CpPendingOp::FinishDir {
        src: AsyncPath::capture(cx, src_os)?,
        dest: AsyncPath::capture(cx, dest_os)?,
        had_dest,
        src_mode,
        preserve_timestamps,
    }));
    promises::schedule_op_extra(
        cx,
        front_rec,
        promise.into(),
        Local::undefined(),
        Local::undefined(),
        &[],
        op,
    )?;
    Ok(promise)
}

fn call_async_filter<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    merged: Local<'s, JsObject>,
    src_js: Local<'s>,
    dest_js: Local<'s>,
    is_top: bool,
) -> JsResult<Next<'s>> {
    let f = cx.get(merged, "filter")?;
    if !cx.to_boolean(f) {
        let opts = read_cp_flags_from_opts(cx, merged)?;
        let p = schedule_cp_filter_entry(cx, front_rec, src_js, dest_js, opts, is_top, false)?;
        return Ok(flow::wait(p, CF_STEP_AFTER_ENTRY));
    }
    let r = cx.call(f, merged, &[src_js, dest_js])?;
    Ok(flow::wait(r, CF_STEP_AFTER_FILTER))
}

fn advance_filter_stack<'s>(cx: &mut Cx<'s>, s: FlowState<'s>) -> JsResult<Next<'s>> {
    let front_rec = s.get(cx, CF_FRONT);
    let Some(merged) = s.get(cx, CF_OPTS_OBJ).as_object() else {
        return Ok(flow::done(Local::undefined()));
    };
    let Some(stack) = s.get(cx, CF_STACK).as_array() else {
        return Ok(flow::done(Local::undefined()));
    };
    loop {
        cx.poll_interrupt()?;
        let slen = cx.array_length(stack).unwrap_or(0);
        if slen == 0 {
            return Ok(flow::done(Local::undefined()));
        }
        let frame_v = cx
            .dense_element(stack, slen - 1)
            .unwrap_or(Local::undefined());
        let [f_src, f_dest, dir_id_v, batch_v, idx_v, had_dest_v, mode_v] =
            slots(cx, frame_v, FF_SRC)?;
        let idx = idx_v.as_int32().unwrap_or(0).max(0) as u64;
        let elen = cx.array_length(batch_v).unwrap_or(0);
        if idx < elen {
            front::put_slot(cx, frame_v, FF_IDX, Local::int32((idx + 1) as i32));
            let pair = batch_v
                .as_array()
                .and_then(|a| cx.dense_element(a, idx))
                .unwrap_or(Local::undefined());
            // Release consumed entry slot so wide directories stay bounded in memory.
            front::put_slot(cx, batch_v, idx, Local::undefined());
            let [item_src, item_dest] = slots(cx, pair, 0)?;
            s.set(cx, CF_CUR_SRC, item_src);
            s.set(cx, CF_CUR_DEST, item_dest);
            s.set(cx, CF_IS_TOP, Local::boolean(false));
            return call_async_filter(cx, front_rec, merged, item_src, item_dest, false);
        }
        // Current batch exhausted: drop batch reference and fetch next 32-entry batch if dir is open.
        front::put_slot(cx, frame_v, FF_BATCH, Local::null());
        let dir_id = dir_id_v.as_int32().unwrap_or(0);
        if dir_id > 0 {
            let p = schedule_cp_read_batch(cx, front_rec, dir_id, f_src, f_dest)?;
            return Ok(flow::wait(p, CF_STEP_AFTER_BATCH));
        }
        // Directory finished: pop frame and run preserveTimestamps / chmod in POLL.
        if cx.dense_pop(stack).is_none() {
            cx.set(stack, "length", Local::number((slen - 1) as f64), true)?;
        }
        let had_dest = had_dest_v.as_bool() == Some(true);
        let src_mode = mode_v.as_int32().unwrap_or(0) as u32;
        let pt_v = cx.get(merged, "preserveTimestamps")?;
        let preserve_timestamps = cx.to_boolean(pt_v);
        if preserve_timestamps || !had_dest {
            let p = schedule_cp_finish_dir(
                cx,
                front_rec,
                f_src,
                f_dest,
                had_dest,
                src_mode,
                preserve_timestamps,
            )?;
            return Ok(flow::wait(p, CF_STEP_AFTER_FINISH_DIR));
        }
    }
}

fn step_filter_inner<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    at: u32,
    got: Got<'s>,
) -> JsResult<Next<'s>> {
    let front_rec = s.get(cx, CF_FRONT);
    let Some(merged) = s.get(cx, CF_OPTS_OBJ).as_object() else {
        return Ok(flow::done(Local::undefined()));
    };
    match at {
        0 => {
            let src_js = s.get(cx, CF_CUR_SRC);
            let dest_js = s.get(cx, CF_CUR_DEST);
            call_async_filter(cx, front_rec, merged, src_js, dest_js, true)
        }
        CF_STEP_AFTER_FILTER => {
            let allow = got.value(cx)?;
            if !cx.to_boolean(allow) {
                return advance_filter_stack(cx, s);
            }
            let opts = read_cp_flags_from_opts(cx, merged)?;
            let src_js = s.get(cx, CF_CUR_SRC);
            let dest_js = s.get(cx, CF_CUR_DEST);
            let is_top = s.get(cx, CF_IS_TOP).as_bool() == Some(true);
            let has_filter = if is_top {
                let f_v = cx.get(merged, "filter")?;
                cx.to_boolean(f_v)
            } else {
                true
            };
            let p =
                schedule_cp_filter_entry(cx, front_rec, src_js, dest_js, opts, is_top, has_filter)?;
            Ok(flow::wait(p, CF_STEP_AFTER_ENTRY))
        }
        CF_STEP_AFTER_ENTRY => {
            let info = got.value(cx)?;
            if !info.is_null() {
                let [dir_id_v, had_dest_v, mode_v] = slots(cx, info, 0)?;
                let src_js = s.get(cx, CF_CUR_SRC);
                let dest_js = s.get(cx, CF_CUR_DEST);
                let frame = cx.new_record(&[
                    src_js,
                    dest_js,
                    dir_id_v,
                    Local::null(),
                    Local::int32(0),
                    had_dest_v,
                    mode_v,
                ]);
                if let Some(stack) = s.get(cx, CF_STACK).as_array() {
                    let slen = cx.array_length(stack).unwrap_or(0);
                    front::put_slot(cx, stack.into(), slen, frame);
                }
            }
            advance_filter_stack(cx, s)
        }
        CF_STEP_AFTER_BATCH => {
            let batch = got.value(cx)?;
            if let Some(stack) = s.get(cx, CF_STACK).as_array() {
                let slen = cx.array_length(stack).unwrap_or(0);
                if slen > 0
                    && let Some(frame_v) = cx.dense_element(stack, slen - 1)
                {
                    if batch.is_null() {
                        front::put_slot(cx, frame_v, FF_DIR_ID, Local::int32(0));
                        front::put_slot(cx, frame_v, FF_BATCH, Local::null());
                        front::put_slot(cx, frame_v, FF_IDX, Local::int32(0));
                    } else {
                        front::put_slot(cx, frame_v, FF_BATCH, batch);
                        front::put_slot(cx, frame_v, FF_IDX, Local::int32(0));
                    }
                }
            }
            advance_filter_stack(cx, s)
        }
        CF_STEP_AFTER_FINISH_DIR => {
            got.value(cx)?;
            advance_filter_stack(cx, s)
        }
        _ => Ok(flow::done(Local::undefined())),
    }
}

impl Flow for CpFilterFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        match step_filter_inner(cx, s, at, got) {
            Ok(next) => Ok(next),
            Err(t) => {
                close_filter_stack_dirs(cx, s);
                Err(t)
            }
        }
    }
}

// ---- `copy_tree` (pure Rust recursive copy for unfiltered `cpSync`) ------------------------------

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

/// The names and the kinds of all that is in the folder `at`.
fn read_all(at: &Path) -> std::io::Result<std::vec::IntoIter<Entry>> {
    let mut out: Vec<Entry> = Vec::new();
    for entry in std::fs::read_dir(at)? {
        let entry = entry?;
        out.push((entry.file_name(), kind_of(entry.file_type()?)));
    }
    Ok(out.into_iter())
}

/// Copies what is in the folder `src` to the folder `dest`, which is made if it is not there.
#[inline(never)]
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
        } else if kind == FILE_KIND || (kind != FOLDER && from.is_file()) {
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
#[inline(never)]
fn copy_one(level: &Level, from: &Path, to: &Path, options: Options<'_>) -> Result<(), Stop> {
    if let Ok(to_m) = std::fs::metadata(to) {
        if !options.force && !options.error_on_exist {
            return Ok(());
        }
        if !options.force
            || std::fs::metadata(from).is_ok_and(|from_m| same_meta(from, to, &from_m, &to_m))
        {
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
#[inline(never)]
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

/// The path with the links of its front part followed, as far as it is there; the rest is only text.
fn weakly_canonical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut rest: Vec<Component<'_>> = Vec::new();
    let mut front = path;
    let mut out = loop {
        if let Ok(real) = std::fs::canonicalize(front) {
            break real;
        }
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
