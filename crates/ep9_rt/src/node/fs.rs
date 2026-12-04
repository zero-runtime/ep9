//! `node:fs`, the sync subset of stage 3 (lane L5 design section 8: Rust): `readFileSync`,
//! `writeFileSync`, `appendFileSync`, `existsSync`, `statSync`, `lstatSync`, `readdirSync`,
//! `mkdirSync`, `realpathSync`, `rmSync`, `unlinkSync`.
//!
//! Until `node:buffer` (stage 4) a read with no encoding gives a `Uint8Array`, not a `Buffer`.
//! A path is a string (a `file:` URL string too). Errors have node's form: the message
//! `CODE: text, syscall 'path'` and the properties `errno`, `code`, `syscall`, `path`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::io::Write as _;
use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, Throw};

use super::{object_of, string_arg};
use crate::module::file_url_path;

pub(crate) fn make<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 11] = [
        ("readFileSync", 2, read_file_sync),
        ("writeFileSync", 3, write_file_sync),
        ("appendFileSync", 3, append_file_sync),
        ("existsSync", 1, exists_sync),
        ("statSync", 2, stat_sync),
        ("lstatSync", 2, lstat_sync),
        ("readdirSync", 2, readdir_sync),
        ("mkdirSync", 2, mkdir_sync),
        ("realpathSync", 2, realpath_sync),
        ("rmSync", 2, rm_sync),
        ("unlinkSync", 1, unlink_sync),
    ];
    object_of(cx, &table, Local::undefined())
}

/// node's code, errno (negative, as libuv) and text of an I/O error.
fn code_of(e: &std::io::Error) -> (&'static str, i32, &'static str) {
    use std::io::ErrorKind as K;
    let errno = e.raw_os_error().map_or(-1, |n| -n);
    let (code, text) = match e.kind() {
        K::NotFound => ("ENOENT", "no such file or directory"),
        K::AlreadyExists => ("EEXIST", "file already exists"),
        K::PermissionDenied => ("EACCES", "permission denied"),
        K::NotADirectory => ("ENOTDIR", "not a directory"),
        K::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        K::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        K::InvalidInput => ("EINVAL", "invalid argument"),
        _ => ("EIO", "i/o error"),
    };
    (code, errno, text)
}

/// node's `Error` of a failed `syscall` on `path`.
fn io_error(cx: &mut Cx<'_>, e: &std::io::Error, syscall: &str, path: &Path) -> Throw {
    let (code, errno, text) = code_of(e);
    let shown = path.display().to_string();
    let msg = format!("{code}: {text}, {syscall} '{shown}'");
    let t = cx.throw_error(ErrorKind::Error, &msg);
    let err = match cx.catch_exception(t) {
        Ok(v) => v,
        Err(t) => return t,
    };
    if let Some(o) = err.as_object() {
        let _ = cx.set(o, "errno", Local::int32(errno), false);
        if let Ok(c) = cx.new_string(code) {
            let _ = cx.set(o, "code", c, false);
        }
        if let Ok(s) = cx.new_string(syscall) {
            let _ = cx.set(o, "syscall", s, false);
        }
        if let Ok(p) = cx.new_string(&shown) {
            let _ = cx.set(o, "path", p, false);
        }
    }
    cx.throw(err)
}

/// The path argument: a string, or a `file:` URL string.
fn path_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<PathBuf> {
    if v.as_string().is_none() {
        return Err(super::arg_type_error(
            cx,
            "path",
            "string or an instance of Buffer or URL",
            v,
        ));
    }
    let s = string_arg(cx, v, "path")?;
    if let Some(url) = s.strip_prefix("file:")
        && let Ok(p) = file_url_path(url)
    {
        return Ok(p);
    }
    Ok(PathBuf::from(s))
}

/// An option of the options argument `opts` (an object), or of a string `opts` (the encoding):
/// `key` from an object, the string itself for `encoding`.
fn option<'s>(cx: &mut Cx<'s>, opts: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    if opts.is_string() {
        return Ok(if key == "encoding" {
            opts
        } else {
            Local::undefined()
        });
    }
    match opts.as_object() {
        Some(o) => cx.get(o, key),
        None => Ok(Local::undefined()),
    }
}

/// True if the encoding option names UTF-8 text (`utf8`, `utf-8`); `None` for no encoding.
fn encoding<'s>(cx: &mut Cx<'s>, opts: Local<'s>) -> JsResult<Option<String>> {
    let e = option(cx, opts, "encoding")?;
    if e.is_undefined_or_null() {
        return Ok(None);
    }
    let s = cx.to_rust_string(e)?;
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "utf8" | "utf-8" | "latin1" | "ascii") {
        return Ok(Some(lower));
    }
    let msg = format!("The argument 'encoding' is invalid encoding. Received '{s}'");
    Err(super::throw_code(
        cx,
        ErrorKind::TypeError,
        &msg,
        "ERR_INVALID_ARG_VALUE",
    ))
}

fn truthy<'s>(cx: &mut Cx<'s>, opts: Local<'s>, key: &str) -> JsResult<bool> {
    let v = option(cx, opts, key)?;
    Ok(cx.to_boolean(v))
}

/// A `Uint8Array` with `bytes` (node gives a `Buffer`; `node:buffer` is stage 4).
fn bytes_array<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s>> {
    let g = cx.global();
    let ctor = cx.get(g, "Uint8Array")?;
    let a = cx.construct(ctor, &[Local::number(bytes.len() as f64)], ctor)?;
    for (i, b) in (0u64..).zip(bytes.iter()) {
        cx.set_index(a, i, Local::int32(i32::from(*b)), true)?;
    }
    Ok(a.into())
}

/// The text of bytes for an encoding: UTF-8 (bad bytes as U+FFFD), or Latin-1 / ASCII.
fn decode(bytes: &[u8], enc: &str) -> String {
    match enc {
        "latin1" => bytes.iter().map(|b| char::from(*b)).collect::<String>(),
        "ascii" => bytes
            .iter()
            .map(|b| char::from(*b & 0x7f))
            .collect::<String>(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn read_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let enc = encoding(cx, args.get(1))?;
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return Err(io_error(cx, &e, "open", &path)),
    };
    match enc {
        Some(enc) => Ok(cx.new_string(&decode(&bytes, &enc))?.into()),
        None => bytes_array(cx, &bytes),
    }
}

/// The bytes of the data argument: a string as UTF-8, a typed array as its elements, any other
/// value as its string (node 24 refuses it; ep9 is not stricter than needed here).
fn data_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    if v.is_object() && cx.typed_array_element(v).is_some() {
        return super::process::chunk_bytes(cx, v);
    }
    Ok(cx.to_rust_string(v)?.into_bytes())
}

fn write_with<'s>(cx: &mut Cx<'s>, args: &Args<'s>, append: bool) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let data = data_bytes(cx, args.get(1))?;
    let flag = option(cx, args.get(2), "flag")?;
    let append = append
        || match flag.as_string() {
            Some(s) => cx.to_rust_string(s)?.starts_with('a'),
            None => false,
        };
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .append(append)
        .truncate(!append)
        .open(&path);
    let r = file.and_then(|mut f| f.write_all(&data));
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "open", &path)),
    }
}

fn write_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    write_with(cx, &args, false)
}

fn append_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    write_with(cx, &args, true)
}

fn exists_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if v.as_string().is_none() {
        return Ok(Local::boolean(false));
    }
    let path = path_arg(cx, v)?;
    Ok(Local::boolean(std::fs::metadata(path).is_ok()))
}

/// The ms of a file time (NaN if the platform has none).
fn ms(t: std::io::Result<std::time::SystemTime>) -> f64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(f64::NAN, |d| d.as_secs_f64() * 1000.0)
}

/// A `Stats` object: the sizes, times and mode as data properties, and the `is*` tests as
/// functions (node's are on `Stats.prototype`).
fn stats<'s>(cx: &mut Cx<'s>, m: &std::fs::Metadata) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    #[cfg(unix)]
    let (dev, ino, mode, nlink, uid, gid, blocks) = {
        use std::os::unix::fs::MetadataExt as _;
        (
            m.dev() as f64,
            m.ino() as f64,
            f64::from(m.mode()),
            m.nlink() as f64,
            f64::from(m.uid()),
            f64::from(m.gid()),
            m.blocks() as f64,
        )
    };
    #[cfg(not(unix))]
    let (dev, ino, mode, nlink, uid, gid, blocks) = (0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0);
    for (key, v) in [
        ("dev", dev),
        ("mode", mode),
        ("nlink", nlink),
        ("uid", uid),
        ("gid", gid),
        ("ino", ino),
        ("size", m.len() as f64),
        ("blocks", blocks),
        ("atimeMs", ms(m.accessed())),
        ("mtimeMs", ms(m.modified())),
        ("birthtimeMs", ms(m.created())),
    ] {
        cx.create_data_property_or_throw(o, key, Local::number(v))?;
    }
    let g = cx.global();
    let date = cx.get(g, "Date")?;
    for (key, v) in [
        ("atime", ms(m.accessed())),
        ("mtime", ms(m.modified())),
        ("birthtime", ms(m.created())),
    ] {
        let d = cx.construct(date, &[Local::number(v)], date)?;
        cx.create_data_property_or_throw(o, key, d)?;
    }
    let ft = m.file_type();
    for (key, v) in [
        ("isFile", ft.is_file()),
        ("isDirectory", ft.is_dir()),
        ("isSymbolicLink", ft.is_symlink()),
    ] {
        let f = cx.new_builtin_closure(answer, key, 0, Local::boolean(v));
        cx.create_data_property_or_throw(o, key, f)?;
    }
    Ok(o.into())
}

/// An `is*` test of a `Stats` or `Dirent` object: its closure data.
fn answer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}

fn stat_with<'s>(cx: &mut Cx<'s>, args: &Args<'s>, link: bool) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let opts = args.get(1);
    let r = if link {
        std::fs::symlink_metadata(&path)
    } else {
        std::fs::metadata(&path)
    };
    match r {
        Ok(m) => stats(cx, &m),
        Err(e) => {
            let no_throw = option(cx, opts, "throwIfNoEntry")?;
            if no_throw.as_bool() == Some(false) && e.kind() == std::io::ErrorKind::NotFound {
                return Ok(Local::undefined());
            }
            let syscall = if link { "lstat" } else { "stat" };
            Err(io_error(cx, &e, syscall, &path))
        }
    }
}

fn stat_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    stat_with(cx, &args, false)
}

fn lstat_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    stat_with(cx, &args, true)
}

/// `readdirSync(path, { withFileTypes })`: the names in the order of the directory (as node:
/// not sorted), or `Dirent`-like objects `{ name, parentPath, path, isFile(), ... }`.
fn readdir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let typed = truthy(cx, args.get(1), "withFileTypes")?;
    let entries = match std::fs::read_dir(&path) {
        Ok(d) => d,
        Err(e) => return Err(io_error(cx, &e, "scandir", &path)),
    };
    let list = cx.new_array();
    let parent = path.display().to_string();
    let mut i = 0u64;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => return Err(io_error(cx, &e, "scandir", &path)),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let name_v = cx.new_string(&name)?;
        let item: Local<'s> = if typed {
            let d = cx.new_object();
            cx.create_data_property_or_throw(d, "name", name_v)?;
            let p = cx.new_string(&parent)?;
            cx.create_data_property_or_throw(d, "parentPath", p)?;
            cx.create_data_property_or_throw(d, "path", p)?;
            let ft = entry.file_type().ok();
            for (key, v) in [
                ("isFile", ft.is_some_and(|t| t.is_file())),
                ("isDirectory", ft.is_some_and(|t| t.is_dir())),
                ("isSymbolicLink", ft.is_some_and(|t| t.is_symlink())),
            ] {
                let f = cx.new_builtin_closure(answer, key, 0, Local::boolean(v));
                cx.create_data_property_or_throw(d, key, f)?;
            }
            d.into()
        } else {
            name_v.into()
        };
        cx.create_data_property_index_or_throw(list, i, item)?;
        i += 1;
    }
    Ok(list.into())
}

/// `mkdirSync(path, { recursive })`: with `recursive`, the first directory made (undefined if
/// none was made).
fn mkdir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let recursive = truthy(cx, args.get(1), "recursive")?;
    if !recursive {
        return match std::fs::create_dir(&path) {
            Ok(()) => Ok(Local::undefined()),
            Err(e) => Err(io_error(cx, &e, "mkdir", &path)),
        };
    }
    let abs = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
    let first = abs
        .ancestors()
        .take_while(|a| !a.exists())
        .last()
        .map(Path::to_path_buf);
    match std::fs::create_dir_all(&path) {
        Ok(()) => match first {
            Some(f) => Ok(cx.new_string(&f.display().to_string())?.into()),
            None => Ok(Local::undefined()),
        },
        Err(e) => Err(io_error(cx, &e, "mkdir", &path)),
    }
}

fn realpath_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    match std::fs::canonicalize(&path) {
        Ok(p) => Ok(cx.new_string(&p.display().to_string())?.into()),
        Err(e) => Err(io_error(cx, &e, "realpath", &path)),
    }
}

/// `rmSync(path, { recursive, force })`.
fn rm_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let recursive = truthy(cx, args.get(1), "recursive")?;
    let force = truthy(cx, args.get(1), "force")?;
    let r = match std::fs::symlink_metadata(&path) {
        Ok(m) if m.is_dir() => {
            if recursive {
                std::fs::remove_dir_all(&path)
            } else {
                let msg = format!(
                    "Path is a directory: rm returned EISDIR (is a directory) {}",
                    path.display()
                );
                let t = super::throw_code(cx, ErrorKind::Error, &msg, "ERR_FS_EISDIR");
                let e = cx.catch_exception(t)?;
                if let Some(o) = e.as_object() {
                    let s = cx.new_string("rm")?;
                    cx.set(o, "syscall", s, false)?;
                }
                return Err(cx.throw(e));
            }
        }
        Ok(_) => std::fs::remove_file(&path),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) if force && e.kind() == std::io::ErrorKind::NotFound => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "rm", &path)),
    }
}

fn unlink_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "unlink", &path)),
    }
}
