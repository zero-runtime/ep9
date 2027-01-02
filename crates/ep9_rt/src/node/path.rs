//! `node:path` (lane L5 design section 8, stage 3: Rust, "posix; win32 on Windows"): 2 objects,
//! `path.posix` and `path.win32`, each with a `posix` and a `win32` property (node's form).
//! `node:path` is `path.win32` on Windows and `path.posix` elsewhere; `node:path/posix` and
//! `node:path/win32` are the 2 objects on every platform.
//!
//! The posix rules here are written for ep9 from node's documented results (not a copy of
//! node's lib/path.js); they work on UTF-8 text with `/` as the only separator. On Windows
//! `path.posix.resolve` reads the cwd in node's posix form (`posix_cwd`). The win32 rules are in
//! `path_win32.rs`. Every path argument must be a string (node's `ERR_INVALID_ARG_TYPE`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr,
    JsString, Local, PropAttrs, ReadSite,
};

use super::path_win32::{self as win32, Cwd};
use super::{shared, string_arg};

/// Read sites for `path.{posix,win32}.format` zero-frame fast path (indices 26..=28).
static SITE_DIR: ReadSite = ReadSite::new(26, "dir");
static SITE_BASE: ReadSite = ReadSite::new(27, "base");
static SITE_ROOT: ReadSite = ReadSite::new(28, "root");

/// Slots of the closure-data record shared by `path.posix` and `path.win32` methods.
mod slot {
    pub(super) const KEY_ROOT: usize = 0;
    pub(super) const KEY_DIR: usize = 1;
    pub(super) const KEY_BASE: usize = 2;
    pub(super) const KEY_EXT: usize = 3;
    pub(super) const KEY_NAME: usize = 4;
    pub(super) const LIKE_PARSED: usize = 5;
    pub(super) const EMPTY: usize = 6;
    pub(super) const SLASH: usize = 7;
    pub(super) const BACKSLASH: usize = 8;
    pub(super) const DOT: usize = 9;
    pub(super) const KEEP: usize = 10;
}

/// Builds the shared closure-data record of cached keys, template object, and small strings.
fn make_data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsArray>> {
    let k_root = cx.key("root");
    let k_dir = cx.key("dir");
    let k_base = cx.key("base");
    let k_ext = cx.key("ext");
    let k_name = cx.key("name");
    let empty: Local<'s> = cx.new_string("")?.into();
    let slash: Local<'s> = cx.new_string("/")?.into();
    let backslash: Local<'s> = cx.new_string("\\")?.into();
    let dot: Local<'s> = cx.new_string(".")?.into();
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let like_parsed = cx.new_template(
        proto,
        &[
            (k_root, empty),
            (k_dir, empty),
            (k_base, empty),
            (k_ext, empty),
            (k_name, empty),
        ],
    );
    Ok(cx.new_record(&[
        k_root.value(),
        k_dir.value(),
        k_base.value(),
        k_ext.value(),
        k_name.value(),
        like_parsed.into(),
        empty,
        slash,
        backslash,
        dot,
        k.into(),
    ]))
}

fn flavor_table<const W: bool>(t: &mut HostTable) {
    let all = PropAttrs::ALL;
    t.method("resolve", 0, resolve::<W>).attrs(all);
    t.method("normalize", 1, normalize::<W>).attrs(all);
    t.method("isAbsolute", 1, is_absolute::<W>).attrs(all);
    t.method("join", 0, join::<W>).attrs(all);
    t.method("relative", 2, relative::<W>).attrs(all);
    t.method("toNamespacedPath", 1, to_namespaced_path::<W>)
        .attrs(all);
    t.method("dirname", 1, dirname::<W>).attrs(all);
    t.method("basename", 1, basename::<W>).attrs(all);
    t.method("extname", 1, extname::<W>).attrs(all);
    t.method("format", 1, format::<W>)
        .attrs(all)
        .short::<FormatShort<W>>(1);
    t.method("parse", 1, parse::<W>).attrs(all);
    t.method("matchesGlob", 2, matches_glob::<W>).attrs(all);
}

/// The `path.posix` (`W` false) or `path.win32` (`W` true) object, with no `posix` and `win32`
/// properties yet.
fn flavor<'s, const W: bool>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    let p = cx.new_object();
    cx.define_host_members(p, flavor_table::<W>, data)?;
    let sep = cx.new_string(if W { "\\" } else { "/" })?;
    cx.create_data_property_or_throw(p, "sep", sep)?;
    let delimiter = cx.new_string(if W { ";" } else { ":" })?;
    cx.create_data_property_or_throw(p, "delimiter", delimiter)?;
    Ok(p)
}

/// Makes `path.posix` and `path.win32` (in this order). Both objects hold both as `posix` and
/// `win32`. `node:path` is the second on Windows, else the first.
pub(crate) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    let data = make_data(cx, k)?;
    let posix = flavor::<false>(cx, data)?;
    let win = flavor::<true>(cx, data)?;
    for o in [posix, win] {
        cx.create_data_property_or_throw(o, "posix", posix)?;
        cx.create_data_property_or_throw(o, "win32", win)?;
    }
    Ok((posix, win))
}

/// The segments of `path` with `.` and empty segments dropped and `..` applied: a `..` drops
/// the segment before it; with no segment before it, it stays if `above_root` (a relative
/// path), else it goes.
fn normal_segments(path: &str, above_root: bool) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if above_root {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    out
}

/// `path.normalize(p)`.
pub(crate) fn normalize_str(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let absolute = p.starts_with('/');
    let trailing = p.ends_with('/');
    let mut s = normal_segments(p, !absolute).join("/");
    if s.is_empty() {
        if absolute {
            return "/".to_string();
        }
        return if trailing { "./" } else { "." }.to_string();
    }
    if trailing {
        s.push('/');
    }
    if absolute { format!("/{s}") } else { s }
}

/// `path.resolve(...parts)` from `cwd`.
pub(crate) fn resolve_str(parts: &[String], cwd: &str) -> String {
    let mut joined = String::new();
    let mut absolute = false;
    for p in parts
        .iter()
        .rev()
        .map(String::as_str)
        .chain(std::iter::once(cwd))
    {
        if p.is_empty() {
            continue;
        }
        joined = if joined.is_empty() {
            p.to_string()
        } else {
            format!("{p}/{joined}")
        };
        if p.starts_with('/') {
            absolute = true;
            break;
        }
    }
    let s = normal_segments(&joined, !absolute).join("/");
    if absolute {
        format!("/{s}")
    } else if s.is_empty() {
        ".".to_string()
    } else {
        s
    }
}

/// `path.relative(from, to)` (both resolved from `cwd` first).
pub(crate) fn relative_str(from: &str, to: &str, cwd: &str) -> String {
    let from = resolve_str(&[from.to_string()], cwd);
    let to = resolve_str(&[to.to_string()], cwd);
    if from == to {
        return String::new();
    }
    let a: Vec<&str> = from
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<&str>>();
    let b: Vec<&str> = to
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<&str>>();
    let common = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<&str> = vec![".."; a.len().saturating_sub(common)];
    parts.extend(b.iter().skip(common));
    parts.join("/")
}

/// `path.dirname(p)`.
pub(crate) fn dirname_str(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let b = p.as_bytes();
    let root = b.first() == Some(&b'/');
    // The last `/` before the last segment (trailing slashes skipped); index 0 is the root.
    let mut end = None;
    let mut in_trailing_slashes = true;
    for i in (1..b.len()).rev() {
        if b.get(i) == Some(&b'/') {
            if !in_trailing_slashes {
                end = Some(i);
                break;
            }
        } else {
            in_trailing_slashes = false;
        }
    }
    match end {
        None if root => "/".to_string(),
        None => ".".to_string(),
        Some(1) if root => "//".to_string(),
        Some(e) => p.get(..e).unwrap_or_default().to_string(),
    }
}

/// The last segment of `p` (trailing slashes dropped): `(start, end)` byte offsets.
fn last_segment(p: &str) -> (usize, usize) {
    let b = p.as_bytes();
    let mut end = b.len();
    while end > 0 && b.get(end - 1) == Some(&b'/') {
        end -= 1;
    }
    let start = p.get(..end).and_then(|s| s.rfind('/')).map_or(0, |i| i + 1);
    (start, end)
}

/// `path.basename(p, suffix)`.
pub(crate) fn basename_str(p: &str, suffix: Option<&str>) -> String {
    let (start, end) = last_segment(p);
    let base = p.get(start..end).unwrap_or_default();
    let Some(sfx) = suffix.filter(|s| !s.is_empty()) else {
        return base.to_string();
    };
    if let Some(rest) = base.strip_suffix(sfx)
        && !rest.is_empty()
    {
        return rest.to_string();
    }
    if sfx == p {
        return String::new();
    }
    // node compares from the end up to the first difference. Where the segment ends before the
    // suffix, with no difference (also a path of slashes only), it keeps the slashes behind the
    // segment. It does not look at a suffix that is longer than the path.
    let mut pairs = base.bytes().rev().zip(sfx.bytes().rev());
    let units = |s: &str| s.encode_utf16().count();
    if base.len() < sfx.len() && pairs.all(|(a, b)| a == b) && units(sfx) <= units(p) {
        return p.get(start..).unwrap_or_default().to_string();
    }
    base.to_string()
}

/// The extension of the segment `seg` (node's rule): from the last `.` to the end, but none
/// for a segment with no `.`, a `.` only at the start (`.profile`), or the segment `..`.
fn ext_of(seg: &str) -> &str {
    let Some(dot) = seg.rfind('.') else {
        return "";
    };
    let before = seg.get(..dot).unwrap_or_default();
    if before.is_empty() || (dot + 1 == seg.len() && before == ".") {
        return "";
    }
    seg.get(dot..).unwrap_or_default()
}

/// `path.extname(p)`.
pub(crate) fn extname_str(p: &str) -> String {
    let (start, end) = last_segment(p);
    ext_of(p.get(start..end).unwrap_or_default()).to_string()
}

/// `path.parse(p)`: root, dir, base, ext, name.
pub(crate) fn parse_str(p: &str) -> [String; 5] {
    if p.is_empty() {
        return Default::default();
    }
    let root = if p.starts_with('/') { "/" } else { "" };
    let (start, end) = last_segment(p);
    let base = p.get(start..end).unwrap_or_default();
    let ext = ext_of(base);
    let name = base.get(..base.len() - ext.len()).unwrap_or_default();
    let dir = if start == 0 {
        root.to_string()
    } else {
        let d = p.get(..start - 1).unwrap_or_default();
        if d.is_empty() {
            root.to_string()
        } else {
            d.to_string()
        }
    };
    [
        root.to_string(),
        dir,
        base.to_string(),
        ext.to_string(),
        name.to_string(),
    ]
}

/// The string arguments of a call (each must be a string).
fn string_args<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str) -> JsResult<Vec<String>> {
    let mut out = Vec::<String>::with_capacity(args.len());
    for i in 0..args.len() {
        let s = string_arg(cx, args.get(i), name)?;
        out.push(s);
    }
    Ok(out)
}

fn text<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

/// `process.cwd()` as text.
fn cwd_text(cx: &mut Cx<'_>) -> JsResult<String> {
    let rt = shared(cx)?;
    Ok(rt.proc.cwd.display().to_string())
}

/// The cwd of the posix rules: node's `posixCwd()` (on Windows the drive is dropped and `\`
/// becomes `/`).
fn posix_cwd_text(cx: &mut Cx<'_>) -> JsResult<String> {
    let cwd = cwd_text(cx)?;
    Ok(if cfg!(windows) {
        win32::posix_cwd(&cwd)
    } else {
        cwd
    })
}

/// The drive cwd that Windows shells keep in the variable `=C:` (node reads
/// `process.env['=C:']`; a posix process has no such variable).
fn drive_cwd(device: &str) -> Option<String> {
    if cfg!(windows) {
        std::env::var(format!("={device}")).ok()
    } else {
        None
    }
}

/// Runs `f` with the process state of the win32 rules.
pub(super) fn with_cwd<R>(cx: &mut Cx<'_>, f: impl FnOnce(&Cwd<'_>) -> R) -> JsResult<R> {
    let cwd = cwd_text(cx)?;
    Ok(f(&Cwd {
        cwd: &cwd,
        drive_cwd: &drive_cwd,
        windows: cfg!(windows),
    }))
}

/// `path.win32.resolve(path)` (`windows`) or `path.posix.resolve(path)`, which node's `pathToFileURL`
/// calls first.
pub(crate) fn resolve_one(cx: &mut Cx<'_>, path: &str, windows: bool) -> JsResult<String> {
    let parts = [path.to_owned()];
    if windows {
        return with_cwd(cx, |c| win32::resolve(&parts, c));
    }
    let cwd = posix_cwd_text(cx)?;
    Ok(resolve_str(&parts, &cwd))
}

/// `path.posix.resolve` (`W` false) and `path.win32.resolve` (`W` true).
fn resolve<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = string_args(cx, &args, "paths[0]")?;
    let out = if W {
        with_cwd(cx, |c| win32::resolve(&parts, c))?
    } else {
        let cwd = posix_cwd_text(cx)?;
        resolve_str(&parts, &cwd)
    };
    text(cx, &out)
}

/// `path.matchesGlob(path, pattern)`
fn matches_glob<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let path = string_arg(cx, args.get(0), "path")?;
    let pattern = string_arg(cx, args.get(1), "pattern")?;
    let data = cx.closure_data(args.callee()).as_array();
    let k = data.and_then(|data| cx.dense_element(data, slot::KEEP as u64));
    let Some(k) = k.and_then(|k| k.as_object()) else {
        return Err(cx.throw_type_error("ep9_rt: node:path has no keep table"));
    };
    super::fs::matches_path(cx, k, &path, &pattern, W).map(Local::boolean)
}

fn normalize<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    text(
        cx,
        &if W {
            win32::normalize(&p)
        } else {
            normalize_str(&p)
        },
    )
}

fn is_absolute<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    Ok(Local::boolean(if W {
        win32::is_absolute(&p)
    } else {
        p.starts_with('/')
    }))
}

fn join<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = string_args(cx, &args, "path")?;
    if W {
        return text(cx, &win32::join(&parts));
    }
    let joined = parts
        .iter()
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .collect::<Vec<&str>>()
        .join("/");
    if joined.is_empty() {
        return text(cx, ".");
    }
    text(cx, &normalize_str(&joined))
}

fn relative<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let from = string_arg(cx, args.get(0), "from")?;
    let to = string_arg(cx, args.get(1), "to")?;
    let out = if W {
        with_cwd(cx, |c| win32::relative(&from, &to, c))?
    } else {
        let cwd = posix_cwd_text(cx)?;
        relative_str(&from, &to, &cwd)
    };
    text(cx, &out)
}

/// `path.toNamespacedPath(p)` of the system for the absolute path `p`.
pub(crate) fn namespaced<'s>(cx: &mut Cx<'s>, p: &str) -> JsResult<Local<'s>> {
    if !cfg!(windows) {
        return text(cx, p);
    }
    let out = with_cwd(cx, |c| win32::to_namespaced_path(p, c))?;
    text(cx, &out)
}

/// `toNamespacedPath(p)`: posix gives `p`; win32 gives the `\\?\` form of a drive or UNC
/// path. A value that is not a string, or the empty string, comes back as it is.
fn to_namespaced_path<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if !W {
        return Ok(v);
    }
    let Some(s) = v.as_string() else {
        return Ok(v);
    };
    let p = cx.to_rust_string(s)?;
    if p.is_empty() {
        return Ok(v);
    }
    let out = with_cwd(cx, |c| win32::to_namespaced_path(&p, c))?;
    text(cx, &out)
}

/// True if `f` is the native platform `path.resolve` host function.
pub(in crate::node) fn is_native_resolve<'s>(cx: &Cx<'s>, f: Local<'s>) -> bool {
    if cfg!(windows) {
        cx.runs_host(f, resolve::<true>)
    } else {
        cx.runs_host(f, resolve::<false>)
    }
}

/// True if `f` is the native platform `path.normalize` host function.
pub(in crate::node) fn is_native_normalize<'s>(cx: &Cx<'s>, f: Local<'s>) -> bool {
    if cfg!(windows) {
        cx.runs_host(f, normalize::<true>)
    } else {
        cx.runs_host(f, normalize::<false>)
    }
}

/// True if `f` is the native platform `path.dirname` host function.
pub(in crate::node) fn is_native_dirname<'s>(cx: &Cx<'s>, f: Local<'s>) -> bool {
    if cfg!(windows) {
        cx.runs_host(f, dirname::<true>)
    } else {
        cx.runs_host(f, dirname::<false>)
    }
}

/// True if `f` is the native platform `path.isAbsolute` host function.
pub(in crate::node) fn is_native_is_absolute<'s>(cx: &Cx<'s>, f: Local<'s>) -> bool {
    if cfg!(windows) {
        cx.runs_host(f, is_absolute::<true>)
    } else {
        cx.runs_host(f, is_absolute::<false>)
    }
}

fn dirname<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    text(
        cx,
        &if W {
            win32::dirname(&p)
        } else {
            dirname_str(&p)
        },
    )
}

fn basename<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    let suffix = if args.get(1).is_undefined() {
        None
    } else {
        Some(string_arg(cx, args.get(1), "suffix")?)
    };
    let out = if W {
        win32::basename(&p, suffix.as_deref())
    } else {
        basename_str(&p, suffix.as_deref())
    };
    text(cx, &out)
}

fn extname<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    text(
        cx,
        &if W {
            win32::extname(&p)
        } else {
            extname_str(&p)
        },
    )
}

/// Zero-frame fast path for `path.{posix,win32}.format({ dir, base })` and `{ root, base }`
/// on plain objects with non-empty string fields.
struct FormatShort<const W: bool>;

impl<const W: bool> HostForm for FormatShort<W> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        v: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        if !v.is_object() || v.is_callable() {
            return None;
        }
        let d = cx.read_site(&SITE_DIR, v)?;
        let (dir_v, dir_s, root_known) = match d.as_string() {
            Some(s) if cx.string_len(s) > 0 => (d, s, None),
            Some(_) => {
                let r = cx.read_site(&SITE_ROOT, v)?;
                let rs = r.as_string()?;
                if cx.string_len(rs) == 0 {
                    return None;
                }
                (r, rs, Some(r))
            }
            None if d.is_undefined() => {
                let r = cx.read_site(&SITE_ROOT, v)?;
                let rs = r.as_string()?;
                if cx.string_len(rs) == 0 {
                    return None;
                }
                (r, rs, Some(r))
            }
            None => return None,
        };
        let b = cx.read_site(&SITE_BASE, v)?;
        let base_s = b.as_string()?;
        if cx.string_len(base_s) == 0 {
            return None;
        }
        let root_v = match root_known {
            Some(r) => r,
            None => cx.read_site(&SITE_ROOT, v)?,
        };
        if cx.is_strictly_equal(dir_v, root_v) {
            return cx.concat_all(&[dir_s, base_s]).ok().map(Into::into);
        }
        let sep = cx.string_of_unit(u16::from(if W { b'\\' } else { b'/' }));
        cx.concat_all(&[dir_s, sep, base_s]).ok().map(Into::into)
    }
}

#[inline(always)]
fn data_key<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    i: usize,
    fallback: &str,
) -> Local<'s, JsKey> {
    cx.record_item(data, i)
        .and_then(|v| cx.as_key(v))
        .unwrap_or_else(|| cx.key(fallback))
}

#[inline(always)]
fn data_str<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    i: usize,
    fallback: &str,
) -> JsResult<Local<'s, JsString>> {
    match cx.record_item(data, i).and_then(|v| v.as_string()) {
        Some(s) => Ok(s),
        None => cx.new_string(fallback),
    }
}

#[inline(always)]
fn as_js_string<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    match v.as_string() {
        Some(s) => Ok(s),
        None => cx.to_string(v),
    }
}

/// Exact Node `lib/path.js` `_format(sep, pathObject)` using cached keys and JS string concat.
fn format<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let Some(o) = v.as_object().filter(|_| !v.is_callable()) else {
        return Err(super::arg_type_error(cx, "pathObject", "object", v));
    };
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: node:path lost its closure data"));
    };
    let k_dir = data_key(cx, data, slot::KEY_DIR, "dir");
    let k_root = data_key(cx, data, slot::KEY_ROOT, "root");
    let k_base = data_key(cx, data, slot::KEY_BASE, "base");

    let d = cx.read_prop_here(o.into(), k_dir)?;
    let dir = if cx.to_boolean(d) {
        d
    } else {
        cx.read_prop_here(o.into(), k_root)?
    };
    let b = cx.read_prop_here(o.into(), k_base)?;
    let base: Local<'s> = if cx.to_boolean(b) {
        b
    } else {
        let k_name = data_key(cx, data, slot::KEY_NAME, "name");
        let k_ext = data_key(cx, data, slot::KEY_EXT, "ext");
        let n = cx.read_prop_here(o.into(), k_name)?;
        let empty = data_str(cx, data, slot::EMPTY, "")?;
        let name_s = if cx.to_boolean(n) {
            as_js_string(cx, n)?
        } else {
            empty
        };
        let e = cx.read_prop_here(o.into(), k_ext)?;
        if !cx.to_boolean(e) {
            name_s.into()
        } else {
            let dot = data_str(cx, data, slot::DOT, ".")?;
            let starts_dot = if let Some(es) = e.as_string() {
                let flat = cx.flatten(es)?;
                cx.code_unit_at(flat, 0) == Some(u16::from(b'.'))
            } else {
                let first = cx.get_v(e, "0")?;
                cx.is_strictly_equal(first, dot)
            };
            let ext_s = as_js_string(cx, e)?;
            if starts_dot {
                cx.concat_all(&[name_s, ext_s])?.into()
            } else {
                cx.concat_all(&[name_s, dot, ext_s])?.into()
            }
        }
    };
    if !cx.to_boolean(dir) {
        return Ok(base);
    }
    let root = cx.read_prop_here(o.into(), k_root)?;
    let dir_s = as_js_string(cx, dir)?;
    let base_s = as_js_string(cx, base)?;
    if cx.is_strictly_equal(dir, root) {
        Ok(cx.concat_all(&[dir_s, base_s])?.into())
    } else {
        let sep = if W {
            data_str(cx, data, slot::BACKSLASH, "\\")?
        } else {
            data_str(cx, data, slot::SLASH, "/")?
        };
        Ok(cx.concat_all(&[dir_s, sep, base_s])?.into())
    }
}

/// Zero-copy POSIX `path.parse` span scan over UTF-16 or Latin-1 code units:
/// returns `[(from, to); 5]` for `[root, dir, base, ext, name]`.
fn posix_parse_spans<T: Copy + Into<u16>>(units: &[T]) -> [(usize, usize); 5] {
    let len = units.len();
    if len == 0 {
        return [(0, 0); 5];
    }
    let u = |i: usize| units.get(i).copied().map_or(0, Into::into);
    let root_end = usize::from(u(0) == u16::from(b'/'));
    let mut end = len;
    while end > 0 && u(end - 1) == u16::from(b'/') {
        end -= 1;
    }
    let mut start = 0;
    let mut i = end;
    while i > 0 {
        i -= 1;
        if u(i) == u16::from(b'/') {
            start = i + 1;
            break;
        }
    }
    let base = (start, end);
    let mut dot = None;
    let mut j = end;
    while j > start {
        j -= 1;
        if u(j) == u16::from(b'.') {
            dot = Some(j);
            break;
        }
    }
    let (ext, name) = match dot {
        Some(d) => {
            let before = d - start;
            if before == 0 || (d + 1 == end && before == 1 && u(start) == u16::from(b'.')) {
                ((0, 0), base)
            } else {
                ((d, end), (start, d))
            }
        }
        None => ((0, 0), base),
    };
    let dir = if start == 0 || start == 1 {
        (0, root_end)
    } else {
        (0, start - 1)
    };
    [(0, root_end), dir, base, ext, name]
}

#[inline(always)]
fn is_win_sep(c: u16) -> bool {
    c == u16::from(b'/') || c == u16::from(b'\\')
}

#[inline(always)]
fn is_win_drive(c: u16) -> bool {
    c < 128 && (c as u8).is_ascii_alphabetic()
}

/// Zero-copy Win32 `path.parse` span scan matching `path_win32::parse` over Latin-1 / UTF-16 units.
fn win32_parse_spans<T: Copy + Into<u16>>(units: &[T]) -> [(usize, usize); 5] {
    let len = units.len();
    if len == 0 {
        return [(0, 0); 5];
    }
    let u = |i: usize| units.get(i).copied().map_or(0, Into::into);
    let code = u(0);
    if len == 1 {
        if is_win_sep(code) {
            return [(0, 1), (0, 1), (0, 0), (0, 0), (0, 0)];
        }
        return [(0, 0), (0, 0), (0, 1), (0, 0), (0, 1)];
    }
    let mut root_end = 0;
    if is_win_sep(code) {
        root_end = 1;
        if is_win_sep(u(1)) {
            let mut j = 2;
            while j < len && !is_win_sep(u(j)) {
                j += 1;
            }
            if j < len && j != 2 {
                let first = j;
                while j < len && is_win_sep(u(j)) {
                    j += 1;
                }
                if j < len && j != first {
                    while j < len && !is_win_sep(u(j)) {
                        j += 1;
                    }
                    root_end = if j == len { j } else { j + 1 };
                }
            }
        }
    } else if is_win_drive(code) && u(1) == u16::from(b':') {
        if len <= 2 || (len == 3 && is_win_sep(u(2))) {
            return [(0, len), (0, len), (0, 0), (0, 0), (0, 0)];
        }
        root_end = if is_win_sep(u(2)) { 3 } else { 2 };
    }
    let root = (0, root_end);
    let mut start_dot = None;
    let mut start_part = root_end;
    let mut end = None;
    let mut matched_slash = true;
    let mut pre_dot: i8 = 0;
    for i in (root_end..len).rev() {
        let c = u(i);
        if is_win_sep(c) {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if c == u16::from(b'.') {
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot != 1 {
                pre_dot = 1;
            }
        } else if start_dot.is_some() {
            pre_dot = -1;
        }
    }
    let (mut base, mut ext, mut name) = ((0, 0), (0, 0), (0, 0));
    if let Some(e) = end {
        base = (start_part, e);
        let dot = start_dot
            .filter(|&d| !(pre_dot == 0 || (pre_dot == 1 && d + 1 == e && d == start_part + 1)));
        match dot {
            None => name = base,
            Some(d) => {
                name = (start_part, d);
                ext = (d, e);
            }
        }
    }
    let dir = if start_part > 0 && start_part != root_end {
        (0, start_part - 1)
    } else {
        root
    };
    [root, dir, base, ext, name]
}

/// Materializes a slice of `flat` as an independent flat VM string (stack-buffered for common
/// paths, heap-copied for long spans) so parsed fields never pin a larger backing string—even
/// when the input itself is already a VM `SlicedString`.
#[inline(always)]
fn slice_span<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, ep9_vm::FlatStr>,
    empty: Local<'s>,
    (from, to): (usize, usize),
) -> JsResult<Local<'s>> {
    if from == to {
        return Ok(empty);
    }
    let len = to.saturating_sub(from);
    if len <= 256 {
        let mut ascii = [0u8; 256];
        let mut utf16 = [0u16; 128];
        enum SmallSpan {
            Ascii(usize),
            Utf16(usize),
            Large,
        }
        let small = match cx.json_units(flat) {
            JsStr::Latin1(bytes) => {
                let slice = bytes.get(from..to).unwrap_or_default();
                if slice.is_ascii() {
                    if let Some(dst) = ascii.get_mut(..slice.len()) {
                        dst.copy_from_slice(slice);
                        SmallSpan::Ascii(slice.len())
                    } else {
                        SmallSpan::Large
                    }
                } else if let Some(dst) = utf16.get_mut(..slice.len()) {
                    for (d, &b) in dst.iter_mut().zip(slice) {
                        *d = u16::from(b);
                    }
                    SmallSpan::Utf16(slice.len())
                } else {
                    SmallSpan::Large
                }
            }
            JsStr::Utf16(units) => {
                let slice = units.get(from..to).unwrap_or_default();
                if let Some(dst) = utf16.get_mut(..slice.len()) {
                    dst.copy_from_slice(slice);
                    SmallSpan::Utf16(slice.len())
                } else {
                    SmallSpan::Large
                }
            }
        };
        match small {
            SmallSpan::Ascii(n) => {
                let text = ascii
                    .get(..n)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or_default();
                return Ok(cx.new_string(text)?.into());
            }
            SmallSpan::Utf16(n) => {
                return Ok(cx
                    .new_string_utf16(utf16.get(..n).unwrap_or_default())?
                    .into());
            }
            SmallSpan::Large => {}
        }
    }
    copy_span(cx, flat, from, to)
}

#[inline(never)]
fn copy_span<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, ep9_vm::FlatStr>,
    from: usize,
    to: usize,
) -> JsResult<Local<'s>> {
    enum OwnedSpan {
        Ascii(String),
        Utf16(Vec<u16>),
    }
    let owned = match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            let slice = bytes.get(from..to).unwrap_or_default();
            if slice.is_ascii() {
                OwnedSpan::Ascii(
                    std::str::from_utf8(slice)
                        .map(str::to_owned)
                        .unwrap_or_default(),
                )
            } else {
                OwnedSpan::Utf16(slice.iter().map(|&b| u16::from(b)).collect::<Vec<u16>>())
            }
        }
        JsStr::Utf16(units) => {
            let slice = units.get(from..to).unwrap_or_default();
            OwnedSpan::Utf16(slice.to_vec())
        }
    };
    match owned {
        OwnedSpan::Ascii(text) => Ok(cx.new_string(&text)?.into()),
        OwnedSpan::Utf16(units) => Ok(cx.new_string_utf16(&units)?.into()),
    }
}

fn parse<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let Some(s) = v.as_string() else {
        return Err(super::arg_type_error(cx, "path", "string", v));
    };
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: node:path lost its closure data"));
    };
    let flat = cx.flatten(s)?;
    if cx.prototype_changes().is_none() {
        let has_surrogate = match cx.json_units(flat) {
            JsStr::Latin1(_) => false,
            JsStr::Utf16(units) => units.iter().any(|&u| (0xD800..=0xDFFF).contains(&u)),
        };
        if !has_surrogate {
            let p = cx.to_rust_string(s)?;
            let parts = if W { win32::parse(&p) } else { parse_str(&p) };
            let o = cx.new_object();
            for (key, part) in ["root", "dir", "base", "ext", "name"]
                .into_iter()
                .zip(parts)
            {
                let val = text(cx, &part)?;
                cx.create_data_property_or_throw(o, key, val)?;
            }
            return Ok(o.into());
        }
    }
    let [s_root, s_dir, s_base, s_ext, s_name] = match cx.json_units(flat) {
        JsStr::Latin1(units) => {
            if W {
                win32_parse_spans(units)
            } else {
                posix_parse_spans(units)
            }
        }
        JsStr::Utf16(units) => {
            if W {
                win32_parse_spans(units)
            } else {
                posix_parse_spans(units)
            }
        }
    };
    let empty: Local<'s> = data_str(cx, data, slot::EMPTY, "")?.into();
    let root = if !W && s_root == (0, 1) {
        data_str(cx, data, slot::SLASH, "/")?.into()
    } else {
        slice_span(cx, flat, empty, s_root)?
    };
    let dir = if s_dir == s_root {
        root
    } else {
        slice_span(cx, flat, empty, s_dir)?
    };
    let base = slice_span(cx, flat, empty, s_base)?;
    let ext = slice_span(cx, flat, empty, s_ext)?;
    let name = if s_name == s_base {
        base
    } else {
        slice_span(cx, flat, empty, s_name)?
    };
    let values = [root, dir, base, ext, name];
    if cx.prototype_changes().is_some()
        && let Some(like) = cx
            .record_item(data, slot::LIKE_PARSED)
            .and_then(|v| v.as_object())
        && let Some(o) = cx.new_object_from(like, &values)
    {
        return Ok(o.into());
    }
    let o = cx.new_object();
    for (key, val) in ["root", "dir", "base", "ext", "name"]
        .into_iter()
        .zip(values)
    {
        cx.create_data_property_or_throw(o, key, val)?;
    }
    Ok(o.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The results of node v26.14.0 on the Mac (M: one `node -e` run; the e2e group `node/`
    /// checks the common forms against node 24.22.1 on the VM).
    #[test]
    fn posix_rules_give_node_results() {
        for (p, ext, base, dir) in [
            ("", "", "", "."),
            (".", "", ".", "."),
            ("..", "", "..", "."),
            ("...", ".", "...", "."),
            ("a.", ".", "a.", "."),
            ("..a", ".a", "..a", "."),
            (".index", "", ".index", "."),
            (".index.md", ".md", ".index.md", "."),
            ("a/b.c/", ".c", "b.c", "a"),
            ("/a/.b", "", ".b", "/a"),
            ("a.b.c", ".c", "a.b.c", "."),
            ("/", "", "", "/"),
            ("//", "", "", "/"),
            ("a//", "", "a", "."),
            ("x/...", ".", "...", "x"),
        ] {
            assert_eq!(extname_str(p), ext, "extname {p:?}");
            assert_eq!(basename_str(p, None), base, "basename {p:?}");
            assert_eq!(dirname_str(p), dir, "dirname {p:?}");
        }
        assert_eq!(
            parse_str("x/..."),
            ["", "x", "...", ".", ".."].map(String::from)
        );
        assert_eq!(parse_str("//"), ["/", "/", "", "", ""].map(String::from));
        assert_eq!(
            parse_str("/a/.b"),
            ["/", "/a", ".b", "", ".b"].map(String::from)
        );
        assert_eq!(
            parse_str("//x//y//"),
            ["/", "//x/", "y", "", "y"].map(String::from)
        );
        assert_eq!(dirname_str("//x//y//"), "//x/");
        assert_eq!(basename_str("/a/b.js", Some(".js")), "b");
        assert_eq!(basename_str("b.js/", Some(".js")), "b");
        assert_eq!(basename_str("x.js", Some("s")), "x.j");
        // (node 24.22.1)
        for (p, sfx, base) in [
            (".js", ".js", ""),
            ("/", "/", ""),
            ("a/.js", ".js", ".js"),
            ("a/.js", "a/.js", ""),
            ("///", "/", "///"),
            ("//", "///", ""),
            ("a/bc/", "xbc", "bc/"),
            ("a/bc", "xbc", "bc"),
            ("a/bc//", "/bc", "bc//"),
            ("a/bc/", "bc", "bc"),
            ("a/bc/", "c/", "bc"),
            ("a/bc", "c", "b"),
            ("\u{e9}", "\u{a9}", "\u{e9}"),
        ] {
            assert_eq!(basename_str(p, Some(sfx)), base, "basename {p:?} {sfx:?}");
        }
        assert_eq!(normalize_str("a//b/../c/./"), "a/c/");
        assert_eq!(normalize_str("/../a"), "/a");
        assert_eq!(normalize_str("../../a/"), "../../a/");
        assert_eq!(normalize_str("//a"), "/a");
        assert_eq!(normalize_str("foo/.."), ".");
        assert_eq!(normalize_str("foo/../"), "./");
        assert_eq!(relative_str("/a/b", "/a/b", "/"), "");
        assert_eq!(relative_str("/a/bc", "/a/b", "/"), "../b");
        assert_eq!(relative_str("/", "/x/y", "/"), "x/y");
        assert_eq!(relative_str("/x/y", "/", "/"), "../..");
        assert_eq!(
            resolve_str(&["a".into(), "/b".into(), "c".into()], "/w"),
            "/b/c"
        );
        assert_eq!(resolve_str(&["a/../..".into()], "/w/x"), "/w");
        assert_eq!(resolve_str(&[], "/w/x"), "/w/x");
        assert_eq!(resolve_str(&["/".into()], "/w"), "/");
    }

    #[test]
    fn zero_copy_parse_spans_match_reference() {
        let cases = [
            "",
            "/",
            "//",
            "///",
            "\\",
            "\\\\",
            ".",
            "..",
            "...",
            "a",
            "a.",
            "..a",
            ".bashrc",
            ".index.md",
            "/a",
            "/a/.b",
            "/a/b/c/d.txt",
            "//x//y//",
            "x/...",
            "C:",
            "C:\\",
            "C:/",
            "C:a.txt",
            "C:\\a\\b\\c.txt",
            "c:/a/b/",
            "\\\\srv\\share",
            "\\\\srv\\share\\d\\f.md",
            "//srv/share/x",
            "\\\\?\\C:\\long\\p.txt",
            "a/b\\c.tar.gz",
            "/中文/文件.txt",
            "C:\\中文\\文件.txt",
        ];
        for p in cases {
            let units: Vec<u16> = p.encode_utf16().collect::<Vec<u16>>();
            let slice16 = |spans: [(usize, usize); 5]| {
                spans.map(|(a, b)| String::from_utf16_lossy(units.get(a..b).unwrap_or_default()))
            };
            assert_eq!(
                slice16(posix_parse_spans(&units)),
                parse_str(p),
                "posix {p:?}"
            );
            assert_eq!(
                slice16(win32_parse_spans(&units)),
                win32::parse(p),
                "win32 {p:?}"
            );
            if p.is_ascii() {
                let bytes = p.as_bytes();
                let slice8 = |spans: [(usize, usize); 5]| {
                    spans.map(|(a, b)| {
                        std::str::from_utf8(bytes.get(a..b).unwrap_or_default())
                            .unwrap_or_default()
                            .to_string()
                    })
                };
                assert_eq!(
                    slice8(posix_parse_spans(bytes)),
                    parse_str(p),
                    "posix8 {p:?}"
                );
                assert_eq!(
                    slice8(win32_parse_spans(bytes)),
                    win32::parse(p),
                    "win328 {p:?}"
                );
            }
        }
    }

    /// FASTDIFF parity for `events.getEventListeners`, `new EventTarget`, `path.{parse,format}`,
    /// `performance.now`, and `fs.mkdirSync`: identical results with `human_fast_paths` on vs off,
    /// including dynamic prototype mutations, getters, Proxies, and `Array.prototype.push` hooks.
    #[test]
    fn fast_paths_off_gives_the_same_results() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        let code = r#"
const events = require('node:events');
const { EventEmitter, getEventListeners, setMaxListeners } = events;
const path = require('node:path');
const fs = require('node:fs');
const os = require('node:os');
const eeWarm = new EventEmitter();
eeWarm.on('warm', () => 0);
__setFast();

const out = [];

// 1. new EventTarget(): cached quiet epoch, defaultMaxListeners live updates, subclass, proto hook
{
  const kMax = EventEmitter.kMaxEventTargetListeners;
  const kEvents = Object.getOwnPropertySymbols(new EventTarget()).find((s) => s.description === 'kEvents');
  const t1 = new EventTarget();
  const t2 = new EventTarget();
  out.push('et1:' + t1[kMax] + ':' + t2[kMax]);
  // Toggle fast paths on around EventEmitter.defaultMaxListeners/setMaxListeners writes
  // (node/events/data.rs Data::put asserts set_dense_item), then restore before new EventTarget().
  __setFast(true);
  EventEmitter.defaultMaxListeners = 25;
  __setFast();
  const t3 = new EventTarget();
  __setFast(true);
  setMaxListeners(30);
  __setFast();
  const t4 = new EventTarget();
  __setFast(true);
  EventEmitter.defaultMaxListeners = 10;
  __setFast();
  out.push('et2:' + t3[kMax] + ':' + t4[kMax]);
  class SubET extends EventTarget {}
  const sub = new SubET();
  out.push('et3:' + (sub instanceof EventTarget) + ':' + sub[kMax]);
  let protoSet = 0;
  Object.defineProperty(EventTarget.prototype, kEvents, {
    configurable: true,
    set() { protoSet++; },
  });
  new EventTarget();
  delete EventTarget.prototype[kEvents];
  const t5 = new EventTarget();
  out.push('et4:' + protoSet + ':' + t5[kMax]);
}

// 2. events.getEventListeners(target): 0/1/2 listeners, deref, Array.prototype.push, index setter, Proxy
{
  const et = new EventTarget();
  const f1 = () => 1;
  const f2 = () => 2;
  out.push('gel0:' + getEventListeners(et, 'a').length);
  et.addEventListener('a', f1);
  et.addEventListener('a', f2);
  const ls = getEventListeners(et, 'a');
  out.push('gel1:' + ls.length + ':' + (ls[0] === f1) + ':' + (ls[1] === f2));
  const fDeref = () => 3;
  let derefHits = 0;
  fDeref.deref = () => { derefHits++; return f1; };
  et.addEventListener('b', fDeref);
  const lb = getEventListeners(et, 'b');
  out.push('gel2:' + lb.length + ':' + (lb[0] === f1) + ':' + derefHits);
  let pushHits = 0;
  const origPush = Array.prototype.push;
  Array.prototype.push = function(...a) { pushHits++; return origPush.apply(this, a); };
  const lp = getEventListeners(et, 'a');
  Array.prototype.push = origPush;
  out.push('gel3:' + lp.length + ':' + pushHits);
  let idxSet = 0;
  let ownPushHits = 0;
  Object.defineProperty(Array.prototype, 0, {
    configurable: true,
    set() {
      idxSet++;
      this.push = function() { ownPushHits++; return 99; };
    },
  });
  const li = getEventListeners(et, 'a');
  delete Array.prototype[0];
  out.push('gel4:' + li.length + ':' + idxSet + ':' + ownPushHits);
  let roErr = '';
  Object.defineProperty(Array.prototype, 0, {
    configurable: true,
    set() {
      Object.defineProperty(this, 'length', { value: 1, writable: false });
    },
  });
  try { getEventListeners(et, 'a'); } catch (e) { roErr = e.name; }
  delete Array.prototype[0];
  out.push('gel4b:' + roErr);
  const kIs = Symbol.for('nodejs.event_target');
  const origIs = EventTarget[kIs];
  EventTarget[kIs] = false;
  let threw = '';
  try { getEventListeners(et, 'a'); } catch (e) { threw = e.code; }
  EventTarget[kIs] = origIs;
  out.push('gel5:' + threw);
  const ee = new EventEmitter();
  ee.on('x', f1);
  out.push('gel6:' + getEventListeners(ee, 'x').length);
  // Replacing K.mods['ep9:event_target'] must be respected on live targets.
  const K0 = globalThis[Symbol.for('ep9.rt')];
  const origEtMod = K0.mods['ep9:event_target'];
  K0.mods['ep9:event_target'] = { isEventTarget: () => false, kEvents: Symbol('other') };
  let replacedErr = '';
  try { getEventListeners(et, 'a'); } catch (e) { replacedErr = e.code; }
  K0.mods['ep9:event_target'] = { isEventTarget: () => true, kEvents: Symbol('other') };
  const replacedLen = getEventListeners(et, 'a').length;
  K0.mods['ep9:event_target'] = origEtMod;
  out.push('gel7:' + replacedErr + ':' + replacedLen + ':' + getEventListeners(et, 'a').length);
}

// 3. path.{posix,win32}.{parse,format}: fast & slow paths, Proxy read order, non-strings, Object.prototype setter
{
  for (const mod of [path.posix, path.win32]) {
    const o1 = { dir: '/a/b', base: 'c.txt' };
    const o2 = { root: '/', base: 'c.txt' };
    const o3 = { root: '/', name: 'c', ext: 'txt' };
    const o4 = { dir: '/a', base: 0, name: 'n', ext: '.e' };
    const o5 = { dir: 123, root: '123', base: 'b' };
    const o6 = { base: 42 };
    out.push('pf:' + [
      mod.format(o1), mod.format(o1), mod.format(o2), mod.format(o3),
      mod.format(o4), mod.format(o5), typeof mod.format(o6), mod.format(o6),
    ].join(','));
  }
  const gets = [];
  const px = new Proxy({ dir: '/a/b', base: 'c.txt' }, {
    get(t, k, r) { gets.push(String(k)); return Reflect.get(t, k, r); }
  });
  out.push('pfpx:' + path.posix.format(px) + ':' + gets.join(','));
  let parseSet = 0;
  Object.defineProperty(Object.prototype, 'root', { configurable: true, set() { parseSet++; } });
  const pp = path.posix.parse('/a/b/c/d.txt');
  const pw = path.win32.parse('C:\\a\\b\\c.txt');
  const ps = path.posix.parse('x\uD800.txt');
  const pws = path.win32.parse('C:\\x\uD800.txt');
  delete Object.prototype.root;
  out.push('pp:' + parseSet + ':' + JSON.stringify(pp) + ':' + JSON.stringify(pw)
    + ':' + ps.name.charCodeAt(1) + ':' + pws.name.charCodeAt(1));
}

// 4. performance.now() & globalThis.performance accessor
{
  const p = performance;
  const t1 = performance.now();
  const t2 = p.now();
  const fn = p.now;
  const t3 = fn.call(p);
  let bad = '';
  try { fn.call({}); } catch (e) { bad += e.code; }
  try { fn.call(Object.create(p)); } catch (e) { bad += ',' + e.code; }
  out.push('perf1:' + (typeof t1 === 'number' && t1 >= 0 && t2 >= t1 && t3 >= t2) + ':' + bad);
  performance = 123;
  const v1 = performance;
  performance = undefined;
  const v2 = performance;
  const K = globalThis[Symbol.for('ep9.rt')];
  performance = p;
  out.push('perf2:' + v1 + ':' + v2 + ':' + typeof K.mods['ep9:performance'] + ':' + (performance === p));
  // One-shot K.mods getter: set must read K.mods only once, and subsequent get reads it 0 times.
  const origMods = K.mods;
  let modsReads = 0;
  Object.defineProperty(K, 'mods', {
    configurable: true,
    get() {
      modsReads++;
      if (modsReads > 1) throw new Error('second K.mods read');
      return origMods;
    },
  });
  performance = 789;
  const setReads = modsReads;
  modsReads = 0;
  const getVal = performance;
  const getReads = modsReads;
  Object.defineProperty(K, 'mods', {
    configurable: true,
    writable: true,
    enumerable: true,
    value: origMods,
  });
  performance = p;
  out.push('perf3:' + setReads + ':' + getReads + ':' + getVal);
  // Deleting K.mods['ep9:perf_hooks'] + reloading node:perf_hooks creates a second
  // Performance object; bound/call across instances must throw ERR_INVALID_THIS.
  delete K.mods['ep9:perf_hooks'];
  delete K.mods['node:perf_hooks'];
  const p2 = require('node:perf_hooks').performance;
  const boundCross = p.now.bind(p2);
  let crossErr = '';
  try { boundCross(); } catch (e) { crossErr += e.code; }
  try { p.now.call(p2); } catch (e) { crossErr += ',' + e.code; }
  out.push('perf4:' + (p2 !== p) + ':' + crossErr + ':' + (typeof p2.now() === 'number'));
}

// 5. fs.mkdirSync(d, { recursive: true }): existing dir, created dir, nested, existing file, Proxy double-read
{
  const base = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fastdiff-mk-'));
  const d1 = path.join(base, 'd1');
  const r1 = fs.mkdirSync(d1, { recursive: true });
  const r2 = fs.mkdirSync(d1, { recursive: true });
  const r3 = fs.mkdirSync(d1, { recursive: true });
  const d2 = path.join(base, 'n1', 'n2');
  const r4 = fs.mkdirSync(d2, { recursive: true });
  const f = path.join(base, 'file');
  fs.writeFileSync(f, 'x');
  let fileErr = '';
  try { fs.mkdirSync(f, { recursive: true }); } catch (e) { fileErr = e.code; }
  const optLog = [];
  const optPx = new Proxy({ recursive: true, mode: '755' }, {
    get(t, k, r) { optLog.push(String(k)); return Reflect.get(t, k, r); }
  });
  const r5 = fs.mkdirSync(d1, optPx);
  let nonRecErr = '';
  try { fs.mkdirSync(d1, { recursive: false }); } catch (e) { nonRecErr = e.code; }
  let badModeErr = '';
  try { fs.mkdirSync(d1, { recursive: true, mode: 'bad' }); } catch (e) { badModeErr = e.code; }
  out.push('mk:' + (r1 === d1) + ':' + (r2 === undefined) + ':' + (r3 === undefined) + ':'
    + (r4 === path.join(base, 'n1')) + ':' + fileErr + ':' + (r5 === undefined) + ':' + optLog.join(',')
    + ':' + nonRecErr + ':' + badModeErr);
  fs.rmSync(base, { recursive: true, force: true });
}

print(out.join('\n'));
"#;
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    let toggle: ep9_vm::HostFn = if on {
                        |cx, _, args, _| {
                            let flag = args.get(0).as_bool().unwrap_or(true);
                            cx.set_human_fast_paths(flag);
                            Ok(ep9_vm::Local::undefined())
                        }
                    } else {
                        |cx, _, args, _| {
                            let flag = args.get(0).as_bool().unwrap_or(false);
                            cx.set_human_fast_paths(flag);
                            Ok(ep9_vm::Local::undefined())
                        }
                    };
                    rt.isolate().register_host_function("__setFast", 1, toggle);
                    Some(rt.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        let (s_on, out_on) = run(true);
        let (s_off, out_off) = run(false);
        assert_eq!(s_on, 0, "fast=true failed:\n{out_on}");
        assert_eq!(s_off, 0, "fast=false failed:\n{out_off}");
        assert_eq!(out_on, out_off, "fast=true vs fast=false mismatch");
    }

    /// Retaining short `base` fields from distinct large `path.parse` inputs must not pin the
    /// full backing strings in memory.
    #[test]
    fn parse_does_not_pin_large_inputs_under_heap_limit() {
        use std::sync::{Arc, Mutex, PoisonError};

        use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

        // 120 * 256 KiB = 30 MiB of distinct input strings (both full inputs and pre-sliced
        // 24-char substrings that would pin the 256 KiB parent if returned verbatim); retaining
        // only `base` must stay well under a 16 MiB heap limit.
        let code = r#"
const path = require('node:path');
const kept = [];
const keptSliced = [];
const filler = 'a/'.repeat(131072);
for (let i = 0; i < 120; i++) {
  const big = '/' + i + '/' + filler + 'file-' + String(i).padStart(12, '0') + '.txt';
  kept.push(path.posix.parse(big).base);
  const sliced = big.slice(big.length - 21);
  keptSliced.push(path.posix.parse(sliced).base);
}
print(kept.length + ':' + kept[0] + ':' + kept[119] + ':' + keptSliced[0] + ':' + keptSliced[119]);
"#;
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let mut opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        opts.heap.max_heap_bytes = 16 << 20;
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                Some(rt.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten()
            .unwrap_or(u8::MAX);
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, 0, "large path.parse pinned inputs:\n{out}");
        assert_eq!(
            out.trim(),
            "120:file-000000000000.txt:file-000000000119.txt:file-000000000000.txt:file-000000000119.txt"
        );
    }
}
