//! `fs.realpathSync`: one step of the system, or node's walk.
//!
//! ```text
//!  the system gives the same path in one step ([`FsPath::real`])
//!    it cannot, or it wrote a name in another way (macOS, Windows) ─► [`walk`]: from the root on, each part that
//!    is a link takes its place, and an error names the first part that is not there
//! ```
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/fs.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
use std::collections::{HashMap, HashSet};

use ep9_vm::{Cx, JsResult, Throw};

use super::super::{path, path_win32};
use super::{FsPath, Numbers, numbers_at, uv_of};

const S_IFMT: i64 = 0o170_000;
const S_IFLNK: i64 = 0o120_000;
const S_IFIFO: i64 = 0o010_000;
const S_IFSOCK: i64 = 0o140_000;

/// `path.resolve(...parts)`.
#[inline(never)]
pub(super) fn resolve(cx: &mut Cx<'_>, parts: &[String]) -> JsResult<String> {
    path::with_cwd(cx, |c| {
        if cfg!(windows) {
            path_win32::resolve(parts, c)
        } else {
            path::resolve_str(parts, c.cwd)
        }
    })
}

/// The length of the root of `p` with its separators: on Windows `c:\` or `\\server\share\`.
#[inline(never)]
fn root_len(p: &str) -> usize {
    let bytes = p.as_bytes();
    if !cfg!(windows) {
        return bytes.iter().take_while(|b| **b == b'/').count();
    }
    let is_separator = |b: &u8| matches!(b, b'\\' | b'/');
    let run = |from: usize, separators: bool| {
        let rest = bytes.get(from..).unwrap_or_default();
        rest.iter()
            .take_while(|b| is_separator(b) == separators)
            .count()
    };
    let mut at = 0;
    if bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':') {
        at = 2;
    } else if run(0, true) >= 2 {
        // (two separators, the server, one separator, the share)
        let server = run(2, false);
        let share = run(3 + server, false);
        if server > 0 && share > 0 {
            at = 3 + server + share;
        }
    }
    at + run(at, true)
}

/// The numbers of the file `base`, of a link itself with `link`.
fn stat(cx: &mut Cx<'_>, base: &str, link: bool) -> JsResult<Numbers> {
    let path = FsPath::of(cx, base.into())?;
    numbers_at(&path.at, link).map_err(|e| {
        let syscall = if link { "lstat" } else { "stat" };
        path.fail_uv(cx, uv_of(&e), syscall)
    })
}

fn is_kind(numbers: &Numbers, kind: i64) -> bool {
    let [_, mode, ..] = numbers;
    mode & S_IFMT == kind
}

/// On Windows the root must be there. (`\\?\C:\` would lose its last separator.)
fn look_at_root(cx: &mut Cx<'_>, base: &str) -> JsResult<()> {
    let plain = base
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.len() == 3 && rest.ends_with(r":\"));
    stat(cx, plain.unwrap_or(base), true).map(drop)
}

/// The text of the link `base`.
fn read_link(cx: &mut Cx<'_>, base: &str) -> Result<String, Throw> {
    let path = FsPath::of(cx, base.into())?;
    match std::fs::read_link(&path.at) {
        Ok(target) => Ok(crate::module::plain(target).to_string_lossy().into_owned()),
        Err(e) => Err(path.fail(cx, &e, "readlink")),
    }
}

/// node's walk from the root to `p`, a full path.
pub(super) fn walk(cx: &mut Cx<'_>, p: String) -> JsResult<String> {
    let mut p = p;
    // (the place in `targets` by the numbers of the device and the file)
    let mut links: HashMap<String, usize> = HashMap::new();
    let mut targets: Vec<String> = Vec::new();
    let mut hard: HashSet<String> = HashSet::new();
    // True once the last link that was resolved leads to a pipe or a socket, which is where the walk stops:
    // `/proc/1/fd/pipe:[2]` is no path that the system knows.
    let mut reached_pipe = false;
    // `current`: the part of the path so far, with its last separator; `pos`: how much of `p` that is.
    let mut pos = root_len(&p);
    let mut current = p.get(..pos).unwrap_or_default().to_owned();
    if cfg!(windows) {
        look_at_root(cx, &current)?;
        hard.insert(current.clone());
    }
    while let Some(rest) = p.get(pos..).filter(|rest| !rest.is_empty()) {
        let is_separator = |c: char| c == '/' || cfg!(windows) && c == '\\';
        let previous = current.clone();
        let end = rest.find(is_separator);
        let name = end.map_or(Some(rest), |at| rest.get(..at));
        let base = [&previous, name.unwrap_or_default()].concat();
        let taken = end.map_or(rest.len(), |at| at + 1);
        current.push_str(rest.get(..taken).unwrap_or_default());
        pos += taken;
        if hard.contains(&base) {
            if reached_pipe {
                break;
            }
            continue;
        }
        let numbers = stat(cx, &base, true)?;
        if !is_kind(&numbers, S_IFLNK) {
            hard.insert(base);
            continue;
        }
        // (the numbers of a file are 0 on some disks of Windows)
        let [dev, _, _, _, _, _, _, ino, ..] = numbers;
        let id = format!("{dev}:{ino}");
        let known = links.get(&id).filter(|_| !cfg!(windows));
        let target = match known.and_then(|at| targets.get(*at)) {
            Some(target) => target.clone(),
            None => {
                let there = stat(cx, &base, false)?;
                reached_pipe = is_kind(&there, S_IFIFO) || is_kind(&there, S_IFSOCK);
                let target = read_link(cx, &base)?;
                links.insert(id, targets.len());
                targets.push(target.clone());
                target
            }
        };
        // Resolve the link, then start over.
        let link = resolve(cx, &[previous, target])?;
        let rest = p.get(pos..).unwrap_or_default().to_owned();
        p = resolve(cx, &[link, rest])?;
        pos = root_len(&p);
        current = p.get(..pos).unwrap_or_default().to_owned();
        if cfg!(windows) && !hard.contains(&current) {
            look_at_root(cx, &current)?;
            hard.insert(current.clone());
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_of_a_path() {
        let rows: &[(&str, usize)] = if cfg!(windows) {
            &[
                (r"C:\a", 3),
                (r"C:a", 2),
                (r"\\server\share\a", 15),
                (r"\\server\share", 14),
                (r"\\?\C:\a", 7),
                (r"\a", 1),
                ("a", 0),
                (r"\\server", 2),
            ]
        } else {
            &[("/a", 1), ("//a", 2), ("a", 0), ("", 0), ("/", 1)]
        };
        for (path, len) in rows {
            assert_eq!(root_len(path), *len, "{path}");
        }
    }
}
