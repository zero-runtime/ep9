//! Resolution (lane L5 design RT-D9, rules R2, R3 and R5-R11 of 7.2): the trait [`Resolve`] and
//! its stage 2 form [`NodeResolver`] on `oxc_resolver` 11.25.1 (plan 07:20), with one option set
//! for `import` and one for `require`. The built-in ids (R1) are the loader's (`builtin.rs`);
//! the `package.json` type and the node error codes are in `package.rs`.
//!
//! ```text
//!  specifier ─► file: URL? its path (R3) ─► other URL scheme? an error
//!            ─► oxc_resolver from the referrer's directory:
//!                 import   conditions node, import, default; the exact file (no extension
//!                          search, no directory index); package main and index for a package
//!                 require  conditions node, require, default; the file, then .js .json .node;
//!                          a directory: package.json main, then index.*
//!                 both     node_modules from the directory up (R5), exports (R6), imports (R7),
//!                          the package's own name (R8), main then index (R9); symbolic links
//!                          resolved; `require` goes on with NODE_PATH and its like (`global_folders`)
//!            ─► the canonical path (no `\\?\` prefix on Windows) and its format, read at that
//!               path (a symbolic link takes the format of the file it names: the nearest
//!               package.json type there, R4)
//! ```
//!
//! `import` of a directory is `ERR_UNSUPPORTED_DIR_IMPORT` before the search (a `main` in its
//! package.json does not make it a file). A miss clears the file cache and tries once more, so
//! a file written after a miss is found (node keeps no miss either).
//!
//! The files of a program import each other by plain relative names, and the search asks the system
//! about 10 times for each one. [`NodeResolver::near`] finds such a file with 1 or 2 questions:
//!
//! ```text
//!  "./a/b.mjs", "../b.mjs" ─► the path by the text (each name in it is plain)
//!       ─► its folder is a real path of an earlier search, which found the format of this
//!          extension there ─► the path is a regular file and its own real path
//!       ─► that path and that format; at the first "no": the search
//! ```
//!
//! The search gives the same answer. For `import` and `require` it takes the exact file first, the
//! real path of the file is its path, and the format hangs on the extension and the package.json
//! files from the folder up. The search keeps those until a miss clears its cache, which clears
//! the known folders too. One exception: it keeps them for each way to write the path of the folder.
//! So after a change of a package.json in a running program it can see the new one through a second
//! way, where the short way goes on with the format of the first.

use std::borrow::Cow;
use std::collections::HashMap;
#[cfg(not(target_os = "linux"))]
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oxc_resolver::{ImportsExportsKind, ModuleType, PackageJson, ResolveOptions, Resolver};

use super::error::ResolveError;
use super::{Format, Kind, ModuleNode, package};

/// A file that a specifier names, and how the loader runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Resolved {
    /// The canonical path (`std::fs::canonicalize`): the module name.
    pub(crate) path: PathBuf,
    pub(crate) format: Format,
}

/// Turns a specifier of a module into a file.
pub(crate) trait Resolve {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        kind: Kind,
    ) -> Result<Resolved, ResolveError>;

    /// The format of the entry file `path` (an absolute path; rule R4 for `node <file>`).
    fn entry_format(&mut self, path: &Path) -> Result<Format, ResolveError>;

    /// The format of the file `path` (an absolute path) under `import`.
    fn import_format(&mut self, path: &Path) -> Result<Format, ResolveError>;

    /// The conditions of `exports` and `imports` for the next resolutions under `import` (`None`:
    /// those of node).
    fn set_conditions(&mut self, conditions: Option<Vec<String>>);
}

/// The stage 2 resolver: node's rules through `oxc_resolver`.
pub(crate) struct NodeResolver {
    /// The base of `[eval]` code and of relative referrer names (absolute).
    cwd: PathBuf,
    addons: bool,
    import: Resolver,
    require: Resolver,
    /// The resolver for the conditions that a hook gave last, and are they in use?
    custom: Option<(Vec<String>, Resolver)>,
    custom_on: bool,
    /// The folders of the files found so far, by their real paths.
    folders: HashMap<PathBuf, Folder>,
}

/// What the searches found in one folder.
struct Folder {
    seen: Seen,
    /// The format of a file with this extension (few: a list is enough).
    formats: Vec<(Option<OsString>, Format)>,
}

/// What tells a folder from another one that comes to its path later.
#[cfg(target_os = "linux")]
#[derive(PartialEq, Eq)]
struct Seen {
    device: u64,
    inode: u64,
}

/// `None` if `dir` is no folder, or a link to one.
#[cfg(target_os = "linux")]
fn seen(dir: &Path) -> Option<Seen> {
    use std::os::linux::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir).ok()?;
    meta.is_dir().then(|| Seen {
        device: meta.st_dev(),
        inode: meta.st_ino(),
    })
}

/// Whether `path` is a regular file and its own real path. Its folder `dir` gave `kept` when it was a
/// real path. On Linux a name has one form, so that is still true if the folder is the same one and
/// the file is no link.
#[cfg(target_os = "linux")]
fn is_real_file(path: &Path, dir: &Path, kept: &mut Seen, _: Kind) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
        && seen(dir).is_some_and(|now| now == *kept)
}

/// The names of the regular files that [`is_real_file`] found in the folder.
#[cfg(not(target_os = "linux"))]
struct Seen(HashSet<OsString>);

#[cfg(not(target_os = "linux"))]
fn seen(_: &Path) -> Option<Seen> {
    Some(Seen(HashSet::new()))
}

/// Whether `path` is a regular file and its own real path. The file system can write a name in more
/// than one way (case), so it is asked. On Windows a question opens the file, so the next `require` of
/// it asks only for the real path: the search keeps what is a file too, until a miss.
#[cfg(not(target_os = "linux"))]
fn is_real_file(path: &Path, _: &Path, kept: &mut Seen, kind: Kind) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let known = kind == Kind::Require && kept.0.contains(name);
    let file = known || std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let real = file && std::fs::canonicalize(path).is_ok_and(|real| plain(real) == path);
    if real && !known {
        kept.0.insert(name.to_owned());
    }
    real
}

/// Whether `oxc_resolver` cannot look for the path `spec`, so that no file is found. It has no way to
/// write a `?` in a path: it reads the rest as a query and gives the file of the part before it. And its
/// time for a path grows with the square of the count of `#`; no system has a path with so many.
fn unsearchable(spec: &str) -> bool {
    const MOST_HASHES: usize = 4096;
    let verbatim = cfg!(windows) && spec.starts_with(r"\\?\");
    spec.contains('?') && !verbatim
        || spec.len() > MOST_HASHES && spec.bytes().filter(|b| *b == b'#').count() > MOST_HASHES
}

/// `spec` for `oxc_resolver` with no fragment: it reads `#` as the start of one. (The `#` of an
/// `imports` name is the first character.)
fn literal(spec: &str) -> Cow<'_, str> {
    match spec.char_indices().nth(1) {
        Some((i, _)) if spec[i..].contains('#') => {
            Cow::Owned(format!("{}{}", &spec[..i], spec[i..].replace('#', "\0#")))
        }
        _ => Cow::Borrowed(spec),
    }
}

/// The search for a path, with a second try: the file cache keeps a miss, and the file can come later.
fn search(
    resolver: &Resolver,
    base: &Path,
    spec: &str,
) -> Result<oxc_resolver::Resolution, oxc_resolver::ResolveError> {
    use oxc_resolver::ResolveError::{IOError, NotFound};
    match resolver.resolve(base, spec) {
        Err(NotFound(_) | IOError(_)) => {
            resolver.clear_cache();
            resolver.resolve(base, spec)
        }
        r => r,
    }
}

/// Is the last part of the path `spec` one of `.` and `..`? node's `require` looks for a folder then, and
/// not for a file with the name of the folder and an extension.
fn names_folder(spec: &str) -> bool {
    let last = spec
        .rsplit(['/', if cfg!(windows) { '\\' } else { '/' }])
        .next();
    is_path(spec) && matches!(last, Some("." | ".."))
}

/// `path` with no `.` and `..`, by its text as node's `path.resolve`: the folder in front of a `..` need not
/// be there.
pub(super) fn by_names(path: &Path) -> PathBuf {
    // Most paths have nothing to take out.
    let text = path.as_os_str().as_encoded_bytes();
    let is_plain = |part: &[u8]| !matches!(part, b"" | b"." | b"..");
    if !cfg!(windows)
        && let [b'/', rest @ ..] = text
        && rest.split(|b| *b == b'/').all(is_plain)
    {
        return path.to_path_buf();
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// The path that the relative specifier `spec` names from the real folder `base`, by its text; `None`
/// if a part of it is more than a plain name. `?`, `#` and `%` mean something in a specifier, and
/// Windows reads some other characters.
pub(crate) fn by_text(base: &Path, spec: &str) -> Option<PathBuf> {
    let mut dir = base;
    let mut names = spec.strip_prefix("./");
    if names.is_none() {
        let mut rest = spec;
        while let Some(r) = rest.strip_prefix("../") {
            (dir, rest, names) = (dir.parent()?, r, Some(r));
        }
    }
    let names = names?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.@+~$=,()[]/".contains(&b);
    let named = |name: &str| !matches!(name, "" | "." | "..") && !name.ends_with('.');
    if !names.bytes().all(plain) || !names.split('/').all(named) {
        return None;
    }
    let mut path = dir.to_path_buf();
    path.extend(names.split('/'));
    Some(path)
}

/// The path that an absolute specifier `spec` names by its text, if every segment is plain (same
/// character rules as [`by_text`]). On Windows, only `Kind::Require` accepts drive paths (under
/// `import`, a drive letter is an unknown URL scheme).
fn by_text_abs(spec: &str, kind: Kind) -> Option<&Path> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.@+~$=,()[]".contains(&b);
    let named = |name: &str| !matches!(name, "" | "." | "..") && !name.ends_with('.');
    if cfg!(windows) {
        if kind != Kind::Require {
            return None;
        }
        let b = spec.as_bytes();
        if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
            return None;
        }
        let rest = spec.get(3..)?;
        if !rest.bytes().all(|b| b == b'\\' || plain(b)) || !rest.split('\\').all(named) {
            return None;
        }
    } else {
        let rest = spec.strip_prefix('/')?;
        if !rest.bytes().all(|b| b == b'/' || plain(b)) || !rest.split('/').all(named) {
            return None;
        }
    }
    Some(Path::new(spec))
}

/// The conditions of `exports` and `imports` next to `default`. `module-sync`: an ES module for both, as
/// `require` can run it. `node-addons` if the runtime loads addons.
fn conditions(kind: Kind, addons: bool) -> &'static [&'static str] {
    let all: &[&str; 4] = match kind {
        Kind::Import => &["node", "import", "module-sync", "node-addons"],
        Kind::Require => &["node", "require", "module-sync", "node-addons"],
    };
    if addons {
        all
    } else {
        all.split_last().map_or(all, |(_, rest)| rest)
    }
}

fn names(conditions: &[&str]) -> Vec<String> {
    conditions.iter().map(ToString::to_string).collect()
}

/// Where `require` looks for a package: each `node_modules` from the directory up, then the folders of
/// `NODE_PATH`, those of the home directory and the one beside the program (node's `Module._initPaths`).
fn global_folders(cwd: &Path) -> Vec<String> {
    let mut all = vec!["node_modules".to_owned()];
    let mut add = |folder: PathBuf| {
        if let Some(text) = cwd.join(folder).to_str() {
            all.push(text.to_owned());
        }
    };
    if let Some(list) = std::env::var_os("NODE_PATH") {
        for folder in std::env::split_paths(&list).filter(|p| !p.as_os_str().is_empty()) {
            add(folder);
        }
    }
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    if let Some(home) = std::env::var_os(home).filter(|home| !home.is_empty()) {
        add(Path::new(&home).join(".node_modules"));
        add(Path::new(&home).join(".node_libraries"));
    }
    let program = std::env::current_exe().ok();
    let folder = program.as_deref().and_then(Path::parent);
    let prefix = if cfg!(windows) {
        folder
    } else {
        folder.and_then(Path::parent)
    };
    if let Some(prefix) = prefix {
        add(prefix.join("lib").join("node"));
    }
    all
}

impl NodeResolver {
    pub(crate) fn new(cwd: PathBuf, addons: bool) -> NodeResolver {
        let common = ResolveOptions {
            // The format of each result (ESM_FILE_FORMAT: the extension, then the nearest
            // package.json `type`).
            module_type: true,
            // ([`global_folders`] has it, for `require` only)
            node_path: false,
            // The loader checks the built-in ids first (R1).
            builtin_modules: false,
            symlinks: true,
            ..ResolveOptions::default()
        };
        let import = Resolver::new(ResolveOptions {
            condition_names: names(conditions(Kind::Import, addons)),
            // `import` takes the exact file; a package main still gets node's legacy search.
            fully_specified: true,
            ..common.clone()
        });
        // The same file cache for both.
        let require = import.clone_with_options(ResolveOptions {
            condition_names: names(conditions(Kind::Require, addons)),
            modules: global_folders(&cwd),
            ..common
        });
        NodeResolver {
            cwd,
            addons,
            import,
            require,
            custom: None,
            custom_on: false,
            folders: HashMap::new(),
        }
    }

    /// `--conditions`: more names for both ways to load.
    pub(super) fn add_conditions(&mut self, more: &[String]) {
        for (resolver, kind) in [
            (&mut self.import, Kind::Import),
            (&mut self.require, Kind::Require),
        ] {
            let mut names = names(conditions(kind, self.addons));
            names.extend(more.iter().cloned());
            let options = ResolveOptions {
                condition_names: names,
                ..resolver.options().clone()
            };
            *resolver = resolver.clone_with_options(options);
        }
    }

    /// The file of the relative or absolute specifier `spec` from `base` with no search, if it is
    /// the one that the search gives (module text).
    pub(super) fn near(&mut self, base: &Path, spec: &str, kind: Kind) -> Option<Resolved> {
        let sep = if cfg!(windows) {
            ['/', '\\']
        } else {
            ['/', '/']
        };
        // `require("./a")` is `./a.js` in most programs: that needs the search.
        if !spec.rsplit(sep).next()?.contains('.') {
            return None;
        }
        let owned: PathBuf;
        let path: &Path = if let Some(abs) = by_text_abs(spec, kind) {
            abs
        } else {
            // A folder of `folders` is a real path, so its parent by the text is its parent. `base` can
            // be the same path in another text (`a//b`, `a/./b`, `a/b` on Windows): the search gives the
            // text of the real path, and so does this.
            let (base, _) = self.folders.get_key_value(base)?;
            owned = by_text(base, spec)?;
            &owned
        };
        let dir = path.parent()?;
        let folder = self.folders.get_mut(dir)?;
        let same = |(e, _): &&(Option<OsString>, Format)| e.as_deref() == path.extension();
        let format = folder.formats.iter().find(same)?.1;
        is_real_file(path, dir, &mut folder.seen, kind).then(|| Resolved {
            path: path.to_path_buf(),
            format,
        })
    }

    /// Notes that the search found the file with the real path `real` and gave it `format`.
    fn found(&mut self, real: &Path, format: Format) {
        let Some(dir) = real.parent() else { return };
        let extension = real.extension();
        if let Some(folder) = self.folders.get_mut(dir) {
            if !folder
                .formats
                .iter()
                .any(|(e, _)| e.as_deref() == extension)
            {
                folder
                    .formats
                    .push((extension.map(OsStr::to_owned), format));
            }
        } else if let Some(seen) = seen(dir) {
            let formats = vec![(extension.map(OsStr::to_owned), format)];
            self.folders
                .insert(dir.to_path_buf(), Folder { seen, formats });
        }
    }

    /// The directory that the specifiers of `referrer` start from.
    fn base(&self, referrer: &ModuleNode) -> PathBuf {
        let dir = match referrer.path.as_deref().and_then(Path::parent) {
            Some(dir) => self.cwd.join(dir),
            None => self.cwd.clone(),
        };
        plain(dir)
    }

    /// The format of the canonical file `real` (its own module type: the extension, then the
    /// nearest package.json there). `found` is the module type of the search, used when `real`
    /// is not UTF-8.
    fn format_at(
        &self,
        real: &Path,
        kind: Kind,
        found: Option<ModuleType>,
    ) -> Result<Format, ResolveError> {
        let dir = real.parent().unwrap_or(&self.cwd);
        let t = match real
            .to_str()
            .map(|s| self.require.resolve(dir, &literal(s)))
        {
            Some(Ok(r)) => r.module_type(),
            Some(Err(_)) | None => found,
        };
        package::format_of(t, real, kind)
    }

    /// The file that `exports` or `imports` of the package in `folder` give for `request`, when the search
    /// did not find it: the shortest path that it missed in the folder. A target is a URL, so `%20` is a
    /// blank.
    fn missed(&self, request: &package::Request<'_>, folder: &Path) -> Option<PathBuf> {
        let mut asked = oxc_resolver::ResolveContext::default();
        let spec = request.specifier;
        let resolver = match request.kind {
            Kind::Import => &self.import,
            Kind::Require => &self.require,
        };
        let _ = resolver.resolve_with_context(request.base, spec, None, &mut asked);
        let inside = |p: &PathBuf| {
            let Ok(rest) = p.strip_prefix(folder) else {
                return false;
            };
            let part = |name: &str| rest.components().any(|c| c.as_os_str() == name);
            rest.parent().is_some() && !part("package.json") && !part("node_modules")
        };
        let missed = asked.missing_dependencies.into_iter().filter(inside);
        let path = missed.min_by_key(|p| p.as_os_str().len())?;
        let target = path.strip_prefix(folder).ok().and_then(Path::to_str);
        let target = target.and_then(percent_decode);
        Some(target.map_or(path, |target| folder.join(target)))
    }

    /// The error for a target of `exports` or `imports` that is not there; `None`: the package has no
    /// such field.
    fn no_target(&self, request: &package::Request<'_>) -> Option<ResolveError> {
        let own = request.specifier.starts_with('#') || self.around(request).is_some();
        let folder = if own {
            let mut up = request.base.ancestors();
            up.find(|dir| dir.join("package.json").is_file())?.into()
        } else {
            package::folder(request).filter(|folder| self.has_exports(folder))?
        };
        let target = self.missed(request, &folder)?;
        Some(package::no_target(request, &target, &folder))
    }

    /// Has the package in `folder` an `exports` field? One that is null or false is none, as in node.
    fn has_exports(&self, folder: &Path) -> bool {
        let found = self.package_json(folder);
        let exports = found.as_ref().and_then(|p| p.exports());
        exports.is_some_and(|e| e.kind() != ImportsExportsKind::Invalid)
    }

    /// The `package.json` in `folder`.
    fn package_json(&self, folder: &Path) -> Option<Arc<PackageJson>> {
        let file = folder.join("package.json");
        let found = self
            .require
            .resolve(folder, &literal(file.to_str()?))
            .ok()?;
        found.package_json().cloned()
    }

    /// The URL of the subpath of `request` in a package with no `exports`, if `%` is in it: node reads it
    /// as a URL, and `%20` is a blank.
    fn in_package(&self, request: &package::Request<'_>) -> Option<ep9_url::Url> {
        let (_, rest) = request.package().filter(|(_, rest)| rest.contains('%'))?;
        let folder = package::folder(request).filter(|folder| !self.has_exports(folder))?;
        package::subpath_url(&folder, rest)
    }

    /// The URL of the subpath of an `import` in a package whose `exports` is null: node reads it as a URL
    /// against the folder, and `oxc_resolver` finds nothing in such a package.
    fn in_open_package(&self, request: &package::Request<'_>) -> Option<ep9_url::Url> {
        let (_, rest) = request.package()?;
        if rest.is_empty() && !request.specifier.ends_with('/') {
            return None;
        }
        let folder = package::folder(request).filter(|folder| !self.has_exports(folder))?;
        package::subpath_url(&folder, rest)
    }

    /// Two answers of the search that node does not give for a package: `"exports": null` closes it, and
    /// `%20` in the target that `exports` gives is no blank. `e`: the answer.
    fn again(
        &self,
        request: &package::Request<'_>,
        e: oxc_resolver::ResolveError,
    ) -> Result<oxc_resolver::Resolution, oxc_resolver::ResolveError> {
        use oxc_resolver::ResolveError::{IOError, NotFound, PackagePathNotExported};
        let other = || {
            let (_, rest) = request.package()?;
            let folder = package::folder(request)?;
            let mapped = self.has_exports(&folder);
            match &e {
                PackagePathNotExported { .. } if !mapped && rest.is_empty() => Some(folder),
                PackagePathNotExported { .. } if !mapped => {
                    // As text: `join` leaves the folder for `C:/a.js` (and for `/a.js`).
                    let rest = rest.trim_start_matches(|c| c == '/' || cfg!(windows) && c == '\\');
                    let mut path = folder.into_os_string();
                    path.push(std::path::MAIN_SEPARATOR_STR);
                    path.push(rest);
                    Some(path.into())
                }
                NotFound(_) | IOError(_) if mapped => {
                    let target = self.missed(request, &folder)?;
                    target.is_file().then_some(target)
                }
                _ => None,
            }
        };
        let Some(path) = other() else { return Err(e) };
        // The `main` of a package gets the search of `require` under `import` too.
        let resolver = match request.kind {
            Kind::Import if !path.is_dir() => &self.import,
            _ => &self.require,
        };
        match path.to_str().filter(|path| !unsearchable(path)) {
            Some(path) => search(resolver, request.base, &literal(path)),
            None => Err(e),
        }
    }

    /// The `package.json` around the file that asks, if `request` names that package and it has `exports`.
    fn around(&self, request: &package::Request<'_>) -> Option<Arc<PackageJson>> {
        let (name, _) = request.package()?;
        let mut up = request.base.ancestors();
        let found = self.package_json(up.find(|dir| dir.join("package.json").is_file())?);
        found.filter(|p| p.name() == Some(name) && p.exports().is_some())
    }

    /// Does the `package.json` answer for `request`: a name of `imports`, or a package with `exports`?
    fn is_mapped(&self, request: &package::Request<'_>) -> bool {
        request.specifier.starts_with('#')
            || self.around(request).is_some()
            || package::folder(request).is_some_and(|folder| self.has_exports(&folder))
    }

    /// node's error for `request` where the search found `r`: a `null` in `exports` under the first
    /// condition that fits ends node's search, and `oxc_resolver` goes on to the next condition.
    fn refused(
        &self,
        r: &oxc_resolver::Resolution,
        request: &package::Request<'_>,
    ) -> Option<ResolveError> {
        let (_, rest) = request.package()?;
        let near = r.package_json().filter(|p| p.exports().is_some()).cloned();
        // A file under node_modules has the package.json of its package. A self import names the package
        // around the file that asks, and the file can lie in a folder with another package.json.
        let own = r
            .path()
            .components()
            .any(|c| c.as_os_str() == "node_modules");
        let found = near.filter(|_| own).or_else(|| {
            // Only for a file outside node_modules: this asks the file system for each folder.
            let around = if own { None } else { self.around(request) };
            around.or_else(|| self.package_json(&package::folder(request)?))
        })?;
        let null = match (request.kind, &self.custom) {
            (Kind::Import, Some((given, _))) if self.custom_on => {
                let given: Vec<&str> = given.iter().map(String::as_str).collect();
                package::null_export(&found.exports()?, rest, &given)
            }
            (kind, _) => {
                package::null_export(&found.exports()?, rest, conditions(kind, self.addons))
            }
        };
        null.then(|| package::not_exported(request, &package::subpath(rest), found.path()))
    }

    /// Adds the hint of node to the error of an `import` whose specifier `require` finds: `Did you
    /// mean to import "./a.js"?`.
    fn hint(&self, mut e: ResolveError, request: &package::Request<'_>) -> ResolveError {
        if request.kind == Kind::Require
            || !matches!(
                e.code,
                "ERR_MODULE_NOT_FOUND" | "ERR_UNSUPPORTED_DIR_IMPORT"
            )
        {
            return e;
        }
        let found = self.require.resolve(request.base, request.specifier);
        let found = found
            .ok()
            .and_then(|r| std::fs::canonicalize(r.path()).ok());
        let Some(found) = found.map(plain) else {
            return e;
        };
        if let Some(text) = package::suggestion(request, &found)
            && text != request.specifier
        {
            let text = text.replace('\\', "\\\\").replace('"', "\\\"");
            e.message
                .push_str(&format!("\nDid you mean to import \"{text}\"?"));
        }
        e
    }
}

impl Resolve for NodeResolver {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        kind: Kind,
    ) -> Result<Resolved, ResolveError> {
        let base = self.base(referrer);
        if let Some(found) = self.near(&base, specifier, kind) {
            return Ok(found);
        }
        // node names `-e` code by a file in the current directory.
        let shown;
        // (The name of a module with a query is its URL.)
        let file = super::custom::file_of(&referrer.name);
        let from = match &referrer.path {
            Some(_) => &*file,
            None => {
                shown = super::shown_name(&self.cwd, &referrer.name);
                &shown
            }
        };
        let request = package::Request {
            specifier,
            from,
            base: &base,
            kind,
        };
        // In a specifier of `require` the characters `?` and `#` are part of the name.
        // But node makes a URL of the target that `exports` or `imports` gives.
        let marked = specifier
            .char_indices()
            .any(|(i, c)| i > 0 && matches!(c, '?' | '#'));
        let as_name = kind == Kind::Require && !(marked && self.is_mapped(&request));
        if as_name && specifier.contains('?') && !specifier.starts_with(r"\\?\") {
            return Err(package::not_found(&request, || None));
        }
        let owned;
        let mut url = None;
        let mut spec = specifier;
        if kind == Kind::Import && cfg!(windows) && specifier.starts_with(['\\', '.']) {
            // `\` starts no path in a URL: `.\a.mjs` and `\\server\a.mjs` are bad package names.
            let rest = specifier.trim_start_matches('.');
            if specifier.len() - rest.len() <= 2 && rest.starts_with('\\') {
                return Err(package::bad_name(&request));
            }
        }
        if let Some(p) = plain_text(specifier, cfg!(windows)) {
            // A Windows verbatim path (`require.resolve` of a path that was not plain before):
            // `oxc_resolver` reads `?` as the start of a query.
            owned = PathBuf::from(p);
            spec = owned.to_str().unwrap_or(specifier);
        } else if kind == Kind::Import && cfg!(windows) && is_drive(specifier) {
            return Err(package::scheme_error(&request));
        } else if kind == Kind::Import && (is_path(specifier) || specifier.starts_with("file:")) {
            // `import` reads a path as a URL against the URL of the referrer (rule R3).
            let base = file_url(from, cfg!(windows))
                .filter(|_| !specifier.starts_with("file:"))
                .and_then(|base| ep9_url::parse(base.as_bytes(), None).ok());
            if let Ok(target) = ep9_url::parse(specifier.as_bytes(), base.as_ref()) {
                super::check_file_url(&target, from)?;
                // A plain text is its own path: the search starts from the folder. On Windows `/a.mjs` is on
                // the drive of the referrer, and the search takes the drive of the current directory.
                let odd = |b: u8| b <= b' ' || b >= 0x7f || b"%\\?#".contains(&b);
                let whole =
                    specifier.starts_with("file:") || cfg!(windows) && specifier.starts_with('/');
                if whole || specifier.bytes().any(odd) {
                    owned = url_path(&target)?;
                    spec = owned.to_str().unwrap_or(specifier);
                }
                url = Some(target);
            }
        } else if has_scheme(specifier) {
            return Err(package::scheme_error(&request));
        } else if kind == Kind::Import
            && let Some(target) = self.in_package(&request)
        {
            super::check_file_url(&target, from)?;
            owned = url_path(&target)?;
            spec = owned.to_str().unwrap_or(specifier);
            url = Some(target);
        } else if kind == Kind::Require && names_folder(spec) {
            owned = PathBuf::from(format!("{}/", by_names(&base.join(spec)).display()));
            spec = owned.to_str().unwrap_or(specifier);
        }
        // `import` of a directory, before the search: a directory with a package.json `main`
        // is not a file either (node's ESM resolver).
        if let Some(url) = &url
            && base.join(spec).is_dir()
        {
            return Err(self.hint(package::directory(&request, url), &request));
        }
        let resolver = match (kind, &self.custom) {
            (Kind::Import, Some((_, custom))) if self.custom_on => custom,
            (Kind::Import, _) => &self.import,
            (Kind::Require, _) => &self.require,
        };
        // A bare name under `import` keeps its query and fragment, as before.
        let spec = &*if as_name || url.is_some() {
            if unsearchable(spec) {
                return Err(match &url {
                    Some(url) => self.hint(package::no_file(&request, url), &request),
                    None => package::not_found(&request, || None),
                });
            }
            literal(spec)
        } else {
            Cow::Borrowed(spec)
        };
        let r = match resolver.resolve(&base, spec) {
            // The file cache keeps a miss: clear it (both resolvers share it) and try once
            // more, so a file written after the miss is found.
            Err(
                oxc_resolver::ResolveError::NotFound(_) | oxc_resolver::ResolveError::IOError(_),
            ) => {
                resolver.clear_cache();
                self.folders.clear();
                resolver.resolve(&base, spec)
            }
            r => r,
        };
        let open = match &r {
            Err(oxc_resolver::ResolveError::PackagePathNotExported { .. })
                if kind == Kind::Import && url.is_none() =>
            {
                self.in_open_package(&request)
            }
            _ => None,
        };
        let r = match open {
            Some(target) => {
                super::check_file_url(&target, from)?;
                let path = url_path(&target)?;
                if path.is_dir() {
                    return Err(self.hint(package::directory(&request, &target), &request));
                }
                let r = match path.to_str().filter(|path| !unsearchable(path)) {
                    Some(path) => search(resolver, &base, &literal(path)),
                    None => return Err(self.hint(package::no_file(&request, &target), &request)),
                };
                url = Some(target);
                r
            }
            None => r,
        };
        let r = match r {
            Err(e) if url.is_none() && request.package().is_some() => self.again(&request, e),
            r => r,
        };
        let r = match r {
            Ok(r) => match self.refused(&r, &request) {
                Some(e) => return Err(e),
                None => r,
            },
            Err(e) => {
                let missing = matches!(
                    e,
                    oxc_resolver::ResolveError::NotFound(_)
                        | oxc_resolver::ResolveError::IOError(_)
                );
                if missing && let Some(url) = &url {
                    return Err(self.hint(package::no_file(&request, url), &request));
                }
                if missing && let Some(e) = self.no_target(&request) {
                    return Err(e);
                }
                let e = package::node_error(&e, &request, || {
                    package::main_file(&package::folder(&request)?)
                });
                return Err(self.hint(e, &request));
            }
        };
        if url.is_none()
            && let Some(e) = package::not_exact(&r, &request, |folder| self.has_exports(folder))
        {
            return Err(self.hint(e, &request));
        }
        // The file cache can name a file that is gone.
        let Ok(real) = std::fs::canonicalize(r.path()) else {
            return Err(match &url {
                Some(url) => self.hint(package::no_file(&request, url), &request),
                None => package::not_found(&request, || None),
            });
        };
        let real = plain(real);
        // The module type of `r` comes from the path before the links; node takes the
        // format of the real file.
        let format = match self.format_at(&real, kind, r.module_type()) {
            Ok(f) => f,
            Err(e) => {
                return Err(ResolveError {
                    found: Some(real),
                    ..e
                });
            }
        };
        self.found(&real, format);
        Ok(Resolved { path: real, format })
    }

    fn import_format(&mut self, path: &Path) -> Result<Format, ResolveError> {
        self.format_at(path, Kind::Import, None)
    }

    fn set_conditions(&mut self, conditions: Option<Vec<String>>) {
        self.custom_on = conditions.is_some();
        if let Some(conditions) = conditions
            && self
                .custom
                .as_ref()
                .is_none_or(|(have, _)| *have != conditions)
        {
            let options = ResolveOptions {
                condition_names: conditions.clone(),
                ..self.import.options().clone()
            };
            self.custom = Some((conditions, self.import.clone_with_options(options)));
        }
    }

    fn entry_format(&mut self, path: &Path) -> Result<Format, ResolveError> {
        // The real file (node's entry is its real path): a link takes the format of its target.
        let real = std::fs::canonicalize(path).map(plain);
        let path = real.as_deref().unwrap_or(path);
        let dir = path.parent().unwrap_or(&self.cwd);
        let shown = path.display().to_string();
        match path
            .to_str()
            .map(|s| self.require.resolve(dir, &literal(s)))
        {
            Some(Ok(r)) => {
                let format = package::format_of(r.module_type(), path, Kind::Require)?;
                if real.is_ok() {
                    self.found(path, format);
                }
                // node runs an entry with any other extension as CommonJS.
                Ok(match format {
                    Format::Other => Format::Cjs,
                    format => format,
                })
            }
            Some(Err(e)) => {
                let request = package::Request {
                    specifier: &shown,
                    from: &shown,
                    base: dir,
                    kind: Kind::Require,
                };
                Err(package::node_error(&e, &request, || None))
            }
            None => Err(ResolveError::new(
                "MODULE_NOT_FOUND",
                format!("Cannot find module '{shown}' (the path is not UTF-8)"),
            )),
        }
    }
}

/// `path` with no Windows verbatim prefix: `\\?\C:\x` (the form of `std::fs::canonicalize`) is
/// `C:\x` and `\\?\UNC\srv\share\x` is `\\srv\share\x`, the forms that `oxc_resolver` and
/// node take. Other paths stay as they are.
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|s| plain_text(s, cfg!(windows))) {
        Some(p) => PathBuf::from(p),
        None => path,
    }
}

/// The text of [`plain`] (`windows`: the rule applies; a parameter so that every target tests
/// it). `None` when `s` has no verbatim prefix that has a plain form.
pub(crate) fn plain_text(s: &str, windows: bool) -> Option<String> {
    if !windows {
        return None;
    }
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{rest}"));
    }
    let rest = s.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| rest.to_string())
}

/// A relative or absolute path specifier (not a package name or a `#` import).
pub(crate) fn is_path(s: &str) -> bool {
    s == "."
        || s == ".."
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with('/')
        || Path::new(s).is_absolute()
        || (cfg!(windows) && (s.starts_with(".\\") || s.starts_with("..\\")))
}

/// A Windows path that starts with a drive (`C:\x`). `import` reads it as a URL with the scheme `c:`.
fn is_drive(s: &str) -> bool {
    matches!(s.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}

/// A URL scheme at the start (`https:`, `data:`): letters, digits, `+`, `-`, `.`, then `:`. A
/// Windows drive path (`C:\x`, `C:/x`) is a path.
fn has_scheme(s: &str) -> bool {
    if Path::new(s).is_absolute() {
        return false;
    }
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Rule R3: the path of a `file:` URL (the text after `file:`): `///abs/path` or
/// `//localhost/abs/path`, percent-decoded. On Windows `///C:/dir/f.mjs` is `C:\dir\f.mjs`.
pub(crate) fn file_url_path(url: &str) -> Result<PathBuf, ResolveError> {
    let bad = |why: &str| {
        ResolveError::new(
            "ERR_INVALID_FILE_URL_PATH",
            format!("File URL path {why}: file:{url}"),
        )
    };
    let rest = match url.strip_prefix("//") {
        Some(r) => {
            let (host, path) = r.split_at(r.find('/').unwrap_or(r.len()));
            if !host.is_empty() && host != "localhost" {
                return Err(bad("must have no host other than localhost"));
            }
            path
        }
        None => url,
    };
    if !rest.starts_with('/') {
        return Err(bad("must be absolute"));
    }
    // A query or a fragment is not part of the file.
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let decoded = percent_decode(rest).ok_or_else(|| bad("has a bad escape"))?;
    if !cfg!(windows) {
        return Ok(PathBuf::from(decoded));
    }
    let path = if has_drive(&decoded) {
        &decoded[1..]
    } else {
        &decoded
    };
    Ok(PathBuf::from(path.replace('/', "\\")))
}

/// Does the pathname of a `file:` URL start with a drive of Windows (`/C:`)?
pub(super) fn has_drive(pathname: &str) -> bool {
    let b = pathname.as_bytes();
    b.len() >= 3 && b[2] == b':' && b[1].is_ascii_alphabetic()
}

/// The path of a `file:` URL that passed [`super::check_file_url`]. On Windows `/C:/a/b` is
/// `C:\a\b`, and with a host it is `\\host\a\b`.
pub(crate) fn url_path(url: &ep9_url::Url) -> Result<PathBuf, ResolveError> {
    let Some(path) = percent_decode(url.pathname()) else {
        return Err(ResolveError::new(
            "ERR_INVALID_FILE_URL_PATH",
            format!("File URL path has a bad escape: {}", url.href()),
        ));
    };
    if !cfg!(windows) {
        return Ok(PathBuf::from(path));
    }
    let path = path.replace('/', "\\");
    let host = url.hostname();
    Ok(PathBuf::from(if host.is_empty() || host == "localhost" {
        path.trim_start_matches('\\').to_string()
    } else {
        format!("\\\\{host}{path}")
    }))
}

/// The `file:` URL of an absolute path, as node's `url.pathToFileURL` writes it (`windows`: the
/// Windows rules; a parameter so that every target tests it): `/a b` is `file:///a%20b`,
/// `C:\a\b` is `file:///C:/a/b`, `\\SRV\share\a` is `file://srv/share/a`. A byte other than
/// a letter, a digit or one of `-._/!$&'()*+,;=@:` is `%XX` (on Windows `\` is `/`). `None`
/// for a name that is not an absolute path of the platform (`[eval1]`).
pub(crate) fn file_url(path: &str, windows: bool) -> Option<String> {
    let (host, rest) = if windows {
        let p = plain_text(path, true).unwrap_or_else(|| path.to_string());
        let b = p.as_bytes();
        if b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/')
        {
            (String::new(), format!("/{}", p.replace('\\', "/")))
        } else {
            // A UNC path. A device path (`\\?\Volume{..}`, `\\.\pipe`) has no URL form.
            let unc = p.strip_prefix(r"\\")?;
            if unc.starts_with(['?', '.']) {
                return None;
            }
            let unc = unc.replace('\\', "/");
            let (host, rest) = unc.split_at(unc.find('/')?);
            if host.is_empty() {
                return None;
            }
            // The URL parser writes a host in lower case.
            (host.to_ascii_lowercase(), rest.to_string())
        }
    } else if path.starts_with('/') {
        (String::new(), path.to_string())
    } else {
        return None;
    };
    let mut url = format!("file://{host}");
    for b in rest.bytes() {
        if b.is_ascii_alphanumeric() || b"-._/!$&'()*+,;=@:".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    Some(url)
}

/// `%XX` escapes to bytes, then UTF-8. `None` for a bad escape, an escaped `/` (node:
/// "must not include encoded / characters") or bytes that are not UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::with_capacity(s.len());
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hi = char::from(bytes.next()?).to_digit(16)?;
        let lo = char::from(bytes.next()?).to_digit(16)?;
        let v = u8::try_from(hi * 16 + lo).ok()?;
        if v == b'/' || v == b'\\' {
            return None;
        }
        out.push(v);
    }
    String::from_utf8(out).ok()
}
