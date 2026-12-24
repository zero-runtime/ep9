//! `node:fs`, the sync subset of stage 3 (lane L5 design section 8: Rust): `readFileSync`,
//! `writeFileSync`, `appendFileSync`, `existsSync`, `statSync`, `lstatSync`, `readdirSync`,
//! `mkdirSync`, `realpathSync`, `rmSync`, `unlinkSync`.
//!
//! Until `node:buffer` (stage 4) a read with no encoding gives a `Uint8Array`, not a `Buffer`.
//! A path is a string (a `file:` URL string too); a relative path is relative to
//! `process.cwd()` (`RuntimeOptions::cwd`), not to the host's current directory. Errors have
//! node's form: the message `CODE: text, syscall 'path'` and the properties `errno`, `code`,
//! `syscall`, `path` (the path as given).
//!
//! ```text
//! writeFileSync / appendFileSync (path, data, options | encoding)
//!   encoding  utf8 utf-8 (default), latin1 ascii (the low byte of each UTF-16 unit); any
//!             other name is ERR_INVALID_ARG_VALUE (hex, base64: node:buffer, stage 4)
//!   flag      node's stringToFlags strings (default w, a); an x form opens with create_new
//!             (EEXIST if the file is there); another string is ERR_INVALID_ARG_VALUE
//!   mode      a uint32 or an octal string (default 0o666), the mode of a new file (unix)
//!   data      a string, or the bytes that a TypedArray or a DataView views
//! ```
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
        // A write to a file opened read-only (flag `r`): no `ErrorKind` of its own. EBADF is 9
        // on Linux and macOS.
        _ if cfg!(unix) && e.raw_os_error() == Some(9) => ("EBADF", "bad file descriptor"),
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

/// A path argument: `at`, the path of the syscall (a relative path joined to `process.cwd()`,
/// that is `RuntimeOptions::cwd`); `given`, the path as given (node shows it in the message
/// and the `path` property of an error).
struct FsPath {
    at: PathBuf,
    given: PathBuf,
}

/// The path argument: a string, or a `file:` URL string.
fn path_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<FsPath> {
    let given = given_path(cx, v)?;
    let at = if given.is_relative() {
        super::shared(cx)?.proc.cwd.join(&given)
    } else {
        given.clone()
    };
    Ok(FsPath { at, given })
}

/// The text of the path argument as a path.
fn given_path<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<PathBuf> {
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
    Err(super::coded_error(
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

/// A boolean option (node's `validateBoolean`): undefined gives false, a boolean its value,
/// any other value `ERR_INVALID_ARG_TYPE` (so `{ recursive: 'false' }` is an error, not true).
fn bool_option<'s>(cx: &mut Cx<'s>, opts: Local<'s>, key: &str) -> JsResult<bool> {
    let v = option(cx, opts, key)?;
    if v.is_undefined() {
        return Ok(false);
    }
    if let Some(b) = v.as_bool() {
        return Ok(b);
    }
    let got = super::received(cx, v);
    let msg = format!("The \"options.{key}\" property must be of type boolean. Received {got}");
    Err(super::coded_error(
        cx,
        ErrorKind::TypeError,
        &msg,
        "ERR_INVALID_ARG_TYPE",
    ))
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
    let bytes = match std::fs::read(&path.at) {
        Ok(b) => b,
        Err(e) => return Err(io_error(cx, &e, "open", &path.given)),
    };
    match enc {
        Some(enc) => Ok(cx.new_string(&decode(&bytes, &enc))?.into()),
        None => bytes_array(cx, &bytes),
    }
}

/// The bytes of the data argument: a string in the encoding `enc` (UTF-8, or the low byte of
/// each UTF-16 unit for `latin1` and `ascii`, as node), a TypedArray or a DataView as the bytes
/// it views, any other value as its string in UTF-8 (node 24 refuses it; ep9 is not stricter
/// than needed here).
fn data_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>, enc: Option<&str>) -> JsResult<Vec<u8>> {
    if super::process::is_view(cx, v) {
        return super::process::chunk_bytes(cx, v);
    }
    if let Some(s) = v.as_string()
        && matches!(enc, Some("latin1" | "ascii"))
    {
        let s = cx.to_rust_string(s)?;
        return Ok(s.encode_utf16().map(|u| u as u8).collect::<Vec<u8>>());
    }
    Ok(cx.to_rust_string(v)?.into_bytes())
}

/// The open options of a node flag string (node's `stringToFlags`), or `None` for a string
/// that node refuses. The `s` forms (O_SYNC) open as the forms without `s`: the bytes are the
/// same, only the sync to the disk is not asked for.
fn open_options(flag: &str) -> Option<std::fs::OpenOptions> {
    let mut o = std::fs::OpenOptions::new();
    match flag {
        "r" | "rs" | "sr" => o.read(true),
        "r+" | "rs+" | "sr+" => o.read(true).write(true),
        "w" => o.write(true).create(true).truncate(true),
        "wx" | "xw" => o.write(true).create_new(true),
        "w+" => o.read(true).write(true).create(true).truncate(true),
        "wx+" | "xw+" => o.read(true).write(true).create_new(true),
        "a" | "as" | "sa" => o.append(true).create(true),
        "ax" | "xa" => o.append(true).create_new(true),
        "a+" | "as+" | "sa+" => o.read(true).append(true).create(true),
        "ax+" | "xa+" => o.read(true).append(true).create_new(true),
        _ => return None,
    };
    Some(o)
}

/// The `flag` option of a write: its open options (`default` when it is undefined or null).
fn flag_option<'s>(
    cx: &mut Cx<'s>,
    opts: Local<'s>,
    default: &str,
) -> JsResult<std::fs::OpenOptions> {
    let v = option(cx, opts, "flag")?;
    let flag = if v.is_undefined_or_null() {
        default.to_string()
    } else {
        cx.to_rust_string(v)?
    };
    if let Some(o) = open_options(&flag) {
        return Ok(o);
    }
    let shown = if v.is_string() {
        format!("'{flag}'")
    } else {
        flag
    };
    let msg = format!("The argument 'flags' is invalid. Received {shown}");
    Err(super::coded_error(
        cx,
        ErrorKind::TypeError,
        &msg,
        "ERR_INVALID_ARG_VALUE",
    ))
}

/// The `mode` option of a write (node's `parseFileMode`): a uint32, or an octal string; 0o666
/// when it is undefined or null.
fn mode_option<'s>(cx: &mut Cx<'s>, opts: Local<'s>) -> JsResult<u32> {
    let v = option(cx, opts, "mode")?;
    if v.is_undefined_or_null() {
        return Ok(0o666);
    }
    if let Some(s) = v.as_string() {
        let s = cx.to_rust_string(s)?;
        if !s.is_empty() && s.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return match u32::from_str_radix(&s, 8) {
                Ok(m) => Ok(m),
                Err(_) => Err(mode_range_error(cx, v)),
            };
        }
        let msg = format!(
            "The argument 'mode' must be a 32-bit unsigned integer or an octal string. Received '{s}'"
        );
        return Err(super::coded_error(
            cx,
            ErrorKind::TypeError,
            &msg,
            "ERR_INVALID_ARG_VALUE",
        ));
    }
    let Some(n) = v.as_number() else {
        return Err(super::arg_type_error(cx, "mode", "number", v));
    };
    if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n) {
        return Ok(n as u32);
    }
    Err(mode_range_error(cx, v))
}

/// node's `ERR_OUT_OF_RANGE` of a `mode` that is not a uint32.
fn mode_range_error<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Throw {
    let shown = cx.to_rust_string(v).unwrap_or_default();
    let rule = match v.as_number() {
        Some(n) if n.fract() != 0.0 || !n.is_finite() => "an integer",
        _ => ">= 0 && <= 4294967295",
    };
    let msg = format!("The value of \"mode\" is out of range. It must be {rule}. Received {shown}");
    super::coded_error(cx, ErrorKind::RangeError, &msg, "ERR_OUT_OF_RANGE")
}

/// The mode of a file that `o` makes (unix only: ep9 does not use the mode on other hosts).
fn set_mode(o: &mut std::fs::OpenOptions, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = (o, mode);
}

/// `writeFileSync` (`default_flag` `w`) and `appendFileSync` (`a`).
fn write_with<'s>(cx: &mut Cx<'s>, args: &Args<'s>, default_flag: &str) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    let opts = args.get(2);
    let enc = encoding(cx, opts)?;
    let mut open = flag_option(cx, opts, default_flag)?;
    let mode = mode_option(cx, opts)?;
    set_mode(&mut open, mode);
    let data = data_bytes(cx, args.get(1), enc.as_deref())?;
    let mut file = match open.open(&path.at) {
        Ok(f) => f,
        Err(e) => return Err(io_error(cx, &e, "open", &path.given)),
    };
    match file.write_all(&data) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "write", &path.given)),
    }
}

fn write_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    write_with(cx, &args, "w")
}

fn append_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    write_with(cx, &args, "a")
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
    Ok(Local::boolean(std::fs::metadata(path.at).is_ok()))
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
        std::fs::symlink_metadata(&path.at)
    } else {
        std::fs::metadata(&path.at)
    };
    match r {
        Ok(m) => stats(cx, &m),
        Err(e) => {
            let no_throw = option(cx, opts, "throwIfNoEntry")?;
            if no_throw.as_bool() == Some(false) && e.kind() == std::io::ErrorKind::NotFound {
                return Ok(Local::undefined());
            }
            let syscall = if link { "lstat" } else { "stat" };
            Err(io_error(cx, &e, syscall, &path.given))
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
    let entries = match std::fs::read_dir(&path.at) {
        Ok(d) => d,
        Err(e) => return Err(io_error(cx, &e, "scandir", &path.given)),
    };
    let list = cx.new_array();
    let parent = path.given.display().to_string();
    for (i, entry) in (0u64..).zip(entries) {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => return Err(io_error(cx, &e, "scandir", &path.given)),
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
    let recursive = bool_option(cx, args.get(1), "recursive")?;
    if !recursive {
        return match std::fs::create_dir(&path.at) {
            Ok(()) => Ok(Local::undefined()),
            Err(e) => Err(io_error(cx, &e, "mkdir", &path.given)),
        };
    }
    let abs = std::path::absolute(&path.at).unwrap_or_else(|_| path.at.clone());
    let first = abs
        .ancestors()
        .take_while(|a| !a.exists())
        .last()
        .map(Path::to_path_buf);
    match std::fs::create_dir_all(&path.at) {
        Ok(()) => match first {
            Some(f) => Ok(cx.new_string(&f.display().to_string())?.into()),
            None => Ok(Local::undefined()),
        },
        Err(e) => Err(io_error(cx, &e, "mkdir", &path.given)),
    }
}

fn realpath_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    match std::fs::canonicalize(&path.at) {
        Ok(p) => Ok(cx.new_string(&p.display().to_string())?.into()),
        Err(e) => Err(io_error(cx, &e, "realpath", &path.given)),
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
    // node checks both options before it looks at the path.
    let recursive = bool_option(cx, args.get(1), "recursive")?;
    let force = bool_option(cx, args.get(1), "force")?;
    let r = match std::fs::symlink_metadata(&path.at) {
        Ok(m) if m.is_dir() => {
            if recursive {
                std::fs::remove_dir_all(&path.at)
            } else {
                let msg = format!(
                    "Path is a directory: rm returned EISDIR (is a directory) {}",
                    path.given.display()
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
        Ok(_) => std::fs::remove_file(&path.at),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) if force && e.kind() == std::io::ErrorKind::NotFound => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "rm", &path.given)),
    }
}

fn unlink_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = path_arg(cx, args.get(0))?;
    match std::fs::remove_file(&path.at) {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => Err(io_error(cx, &e, "unlink", &path.given)),
    }
}
