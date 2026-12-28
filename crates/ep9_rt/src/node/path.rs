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

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::path_win32::{self as win32, Cwd};
use super::{object_of, shared, string_arg};

/// The `path.posix` (`W` false) or `path.win32` (`W` true) object, with no `posix` and `win32`
/// properties yet.
fn flavor<'s, const W: bool>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 11] = [
        ("resolve", 0, resolve::<W>),
        ("normalize", 1, normalize::<W>),
        ("isAbsolute", 1, is_absolute::<W>),
        ("join", 0, join::<W>),
        ("relative", 2, relative::<W>),
        ("toNamespacedPath", 1, to_namespaced_path::<W>),
        ("dirname", 1, dirname::<W>),
        ("basename", 1, basename::<W>),
        ("extname", 1, extname::<W>),
        ("format", 1, format::<W>),
        ("parse", 1, parse::<W>),
    ];
    let p = object_of(cx, &table, Local::undefined())?;
    let sep = cx.new_string(if W { "\\" } else { "/" })?;
    cx.create_data_property_or_throw(p, "sep", sep)?;
    let delimiter = cx.new_string(if W { ";" } else { ":" })?;
    cx.create_data_property_or_throw(p, "delimiter", delimiter)?;
    Ok(p)
}

/// Makes `path.posix` and `path.win32` (in this order). Both objects hold both as `posix` and
/// `win32`. `node:path` is the second on Windows, else the first.
pub(crate) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    let posix = flavor::<false>(cx)?;
    let win = flavor::<true>(cx)?;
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

/// A string property of `o`, or "" if it is undefined, null or empty.
fn field<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: &str) -> JsResult<String> {
    let v = cx.get(o, key)?;
    if v.is_undefined_or_null() {
        return Ok(String::new());
    }
    cx.to_rust_string(v)
}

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
    let root = field(cx, o, "root")?;
    let dir = field(cx, o, "dir")?;
    let dir = if dir.is_empty() { root.clone() } else { dir };
    let base = field(cx, o, "base")?;
    let base = if base.is_empty() {
        let name = field(cx, o, "name")?;
        let ext = field(cx, o, "ext")?;
        let ext = if ext.is_empty() || ext.starts_with('.') {
            ext
        } else {
            format!(".{ext}")
        };
        format!("{name}{ext}")
    } else {
        base
    };
    let out = if dir.is_empty() {
        base
    } else if dir == root {
        format!("{dir}{base}")
    } else {
        format!("{dir}{}{base}", if W { '\\' } else { '/' })
    };
    text(cx, &out)
}

fn parse<'s, const W: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = string_arg(cx, args.get(0), "path")?;
    let parts = if W { win32::parse(&p) } else { parse_str(&p) };
    let o = cx.new_object();
    for (key, value) in ["root", "dir", "base", "ext", "name"]
        .into_iter()
        .zip(parts.iter())
    {
        let v = cx.new_string(value)?;
        cx.create_data_property_or_throw(o, key, v)?;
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
}
