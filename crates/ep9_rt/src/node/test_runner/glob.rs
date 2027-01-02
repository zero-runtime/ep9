//! The files that `ep9 run --test` and `run({ globPatterns })` find: the patterns of node's `createTestFileList`.
//!
//! The matching is the one of `fs.watch` (`fs/glob.rs`, minimatch); here is the walk over the folders. A pattern with
//! no magic names a file, whether the walk would see it or not.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use ep9_vm::{Cx, JsArray, JsResult, Local};

use crate::node::fs::glob;

/// The files that a run with no pattern takes (node's `kDefaultPattern`, with the TypeScript extensions).
pub(super) const DEFAULT: &str = "**/{test,test/**/*,test-*,*[._-]test}.{js,mjs,cjs,ts,mts,cts}";

/// The folder that is never looked into.
const SKIPPED: &str = "node_modules";

/// Whether a part of a pattern is more than a name.
fn has_magic(part: &str) -> bool {
    part.contains(['*', '?'])
        || part
            .find('[')
            .is_some_and(|at| part.get(at + 2..).is_some_and(|t| t.contains(']')))
        || ["+(", "@(", "!("]
            .iter()
            .any(|open| part.contains(open) && part.contains(')'))
}

/// What a pattern with no braces comes to.
struct Pattern {
    /// The parts before the first one with magic.
    base: PathBuf,
    /// undefined: none is left.
    rest: Option<Rest>,
}

struct Rest {
    text: String,
    /// How many folders deep it can match. `None`: any.
    depth: Option<usize>,
    /// A part of it begins with a dot: the names that begin with one count too.
    hidden: bool,
}

fn parse(text: &str) -> Pattern {
    let text = match cfg!(windows) {
        true => text.replace('\\', "/"),
        false => text.to_owned(),
    };
    let parts: Vec<&str> = text.split('/').collect();
    let plain = parts.iter().take_while(|p| !has_magic(p)).count();
    let (base, rest) = parts.split_at(plain);
    let rest = (!rest.is_empty()).then(|| Rest {
        text: rest.join("/"),
        depth: (!rest.contains(&"**")).then_some(rest.len()),
        hidden: rest.iter().any(|p| p.starts_with('.')),
    });
    let mut base = base.join("/");
    let ends = match base.is_empty() {
        true => text.starts_with('/'),
        false => rest.is_some(),
    };
    if ends {
        base.push('/');
    }
    Pattern {
        base: clean(Path::new(&base)),
        rest,
    }
}

/// `path.normalize`: no `.`, and no name before a `..`.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            _ => out.push(part),
        }
    }
    out
}

/// What the patterns of a run found.
pub(super) struct Found {
    /// The paths, in the order of their UTF-16 code units.
    pub(super) files: Vec<String>,
    /// A pattern has magic: a run with no file is no error.
    pub(super) has_magic: bool,
}

/// The files of `patterns`, seen from `cwd`.
pub(super) fn find(cx: &mut Cx<'_>, patterns: &[String], cwd: &str) -> JsResult<Found> {
    let root = Path::new(cwd);
    let mut all = BTreeSet::new();
    let mut magic = false;
    for pattern in patterns {
        for text in glob::expand_braces(pattern) {
            let Pattern { base, rest } = parse(&text);
            magic |= rest.is_some();
            let first = base.components().next();
            if first.is_some_and(|c| c.as_os_str() == SKIPPED) {
                continue;
            }
            match rest {
                None => {
                    if !base.as_os_str().is_empty() && root.join(&base).symlink_metadata().is_ok() {
                        all.insert(base.display().to_string());
                    }
                }
                Some(rest) => {
                    let compiled = glob::compile(cx, &rest.text)?;
                    walk(cx, root, &base, compiled, &rest, &mut all)?;
                }
            }
        }
    }
    let mut files: Vec<String> = all.into_iter().collect();
    files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(Found {
        files,
        has_magic: magic,
    })
}

/// Adds the paths below `root/base` that the pattern takes.
fn walk<'s>(
    cx: &mut Cx<'s>,
    root: &Path,
    base: &Path,
    compiled: Local<'s, JsArray>,
    rest: &Rest,
    all: &mut BTreeSet<String>,
) -> JsResult<()> {
    let mut open = vec![(PathBuf::new(), 1)];
    while let Some((dir, depth)) = open.pop() {
        cx.poll_interrupt()?;
        let Ok(entries) = std::fs::read_dir(root.join(base).join(&dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let is_hidden = name.to_string_lossy().starts_with('.');
            if name == SKIPPED || (is_hidden && !rest.hidden) {
                continue;
            }
            let path = dir.join(&name);
            if glob::matches(cx, compiled, &path.display().to_string())? {
                all.insert(base.join(&path).display().to_string());
            }
            // (a link to a folder is not followed)
            if rest.depth.is_none_or(|n| depth < n) && entry.file_type().is_ok_and(|t| t.is_dir()) {
                open.push((path, depth + 1));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_has_a_plain_start() {
        let of = |text: &str| {
            let p = parse(text);
            (
                p.base.display().to_string(),
                p.rest.map(|r| (r.text, r.depth)),
            )
        };
        let rest = |text: &str, depth| Some((text.to_owned(), depth));
        assert_eq!(
            of("./a/b.js"),
            (["a", "b.js"].join(std::path::MAIN_SEPARATOR_STR), None)
        );
        assert_eq!(of("a/../b.js"), ("b.js".into(), None));
        assert_eq!(of("*.js"), (String::new(), rest("*.js", Some(1))));
        assert_eq!(of("a/*/c?.js"), ("a".into(), rest("*/c?.js", Some(2))));
        assert_eq!(of("../a/**/c.js").1, rest("**/c.js", None));
        assert!(!has_magic("a+b(c).js") && !has_magic("a[].js"));
        assert!(has_magic("a[bc].js") && has_magic("@(a|b)"));
    }
}
