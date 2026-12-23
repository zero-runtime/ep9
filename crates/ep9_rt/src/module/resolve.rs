//! Resolution (lane L5 design RT-D9, rules R2, R3 and R5-R11 of 7.2): the trait [`Resolve`] and
//! its stage 2 form [`NodeResolver`] on `oxc_resolver` 11.25.0 (plan 07:20), with one option set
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
//!                          resolved; no NODE_PATH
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

use std::collections::HashMap;
#[cfg(not(target_os = "linux"))]
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use oxc_resolver::{ModuleType, ResolveOptions, Resolver};

use super::{Format, Kind, ModuleNode, package};

/// Why a specifier names no file. The VM throws an `Error` with [`ResolveError::text`];
/// `require` throws one with [`ResolveError::message`] and a `code` property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolveError {
    /// node's error code (rule R11; HH-9 makes it a `code` property under `import`).
    pub(crate) code: &'static str,
    pub(crate) message: String,
    /// The canonical file that the search found, when the error is about its format (a `.wasm`
    /// file, a `.node` addon). `import.meta.resolve` gives its URL: node's resolve has no
    /// format step.
    pub(crate) found: Option<PathBuf>,
}

impl ResolveError {
    pub(crate) fn new(code: &'static str, message: String) -> ResolveError {
        ResolveError {
            code,
            message,
            found: None,
        }
    }

    /// The text of the thrown `Error`: the message, then the code in brackets.
    pub(crate) fn text(&self) -> String {
        format!("{} [{}]", self.message, self.code)
    }
}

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
}

/// The stage 2 resolver: node's rules through `oxc_resolver`.
pub(crate) struct NodeResolver {
    /// The base of `[eval]` code and of relative referrer names (absolute).
    cwd: PathBuf,
    import: Resolver,
    require: Resolver,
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

impl NodeResolver {
    pub(crate) fn new(cwd: PathBuf) -> NodeResolver {
        let common = ResolveOptions {
            // The format of each result (ESM_FILE_FORMAT: the extension, then the nearest
            // package.json `type`).
            module_type: true,
            // NODE_PATH is not first (design 7.2, "Not first").
            node_path: false,
            // The loader checks the built-in ids first (R1).
            builtin_modules: false,
            symlinks: true,
            ..ResolveOptions::default()
        };
        let import = Resolver::new(ResolveOptions {
            condition_names: vec!["node".into(), "import".into()],
            // `import` takes the exact file; a package main still gets node's legacy search.
            fully_specified: true,
            ..common.clone()
        });
        // The same file cache for both.
        let require = import.clone_with_options(ResolveOptions {
            condition_names: vec!["node".into(), "require".into()],
            ..common
        });
        NodeResolver {
            cwd,
            import,
            require,
            folders: HashMap::new(),
        }
    }

    /// The file of the relative specifier `spec` from `base` with no search, if it is the one that
    /// the search gives (module text).
    pub(super) fn near(&mut self, base: &Path, spec: &str, kind: Kind) -> Option<Resolved> {
        // `require("./a")` is `./a.js` in most programs: that needs the search.
        if !spec.rsplit('/').next()?.contains('.') {
            return None;
        }
        // A folder of `folders` is a real path, so its parent by the text is its parent. `base` can
        // be the same path in another text (`a//b`, `a/./b`, `a/b` on Windows): the search gives the
        // text of the real path, and so does this.
        let (base, _) = self.folders.get_key_value(base)?;
        let path = by_text(base, spec)?;
        let dir = path.parent()?;
        let folder = self.folders.get_mut(dir)?;
        let same = |(e, _): &&(Option<OsString>, Format)| e.as_deref() == path.extension();
        let format = folder.formats.iter().find(same)?.1;
        is_real_file(&path, dir, &mut folder.seen, kind).then_some(Resolved { path, format })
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
        let t = match real.to_str().map(|s| self.require.resolve(dir, s)) {
            Some(Ok(r)) => r.module_type(),
            Some(Err(_)) | None => found,
        };
        package::format_of(t, real, kind)
    }
}

impl Resolve for NodeResolver {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        kind: Kind,
    ) -> Result<Resolved, ResolveError> {
        let from = referrer.name.as_str();
        let owned;
        let spec = if let Some(url) = specifier.strip_prefix("file:") {
            owned = file_url_path(url)?;
            match owned.to_str() {
                Some(s) => s,
                None => {
                    return Err(ResolveError::new(
                        "ERR_INVALID_FILE_URL_PATH",
                        format!("File URL path is not UTF-8: {specifier}"),
                    ));
                }
            }
        } else if let Some(p) = plain_text(specifier, cfg!(windows)) {
            // A Windows verbatim path (`require.resolve` of a path that was not plain before):
            // `oxc_resolver` reads `?` as the start of a query.
            owned = PathBuf::from(p);
            owned.to_str().unwrap_or(specifier)
        } else if has_scheme(specifier) {
            return Err(package::scheme_error(specifier, from, kind));
        } else {
            specifier
        };
        let base = self.base(referrer);
        if let Some(found) = self.near(&base, spec, kind) {
            return Ok(found);
        }
        let tried = is_path(spec).then(|| base.join(spec));
        // `import` of a directory, before the search: a directory with a package.json `main`
        // is not a file either (node's ESM resolver).
        if kind == Kind::Import
            && let Some(dir) = tried.as_deref().filter(|p| p.is_dir())
        {
            let dir = std::fs::canonicalize(dir).map_or_else(|_| dir.to_path_buf(), plain);
            return Err(ResolveError::new(
                "ERR_UNSUPPORTED_DIR_IMPORT",
                format!(
                    "Directory import '{}' is not supported resolving ES modules imported from {from}",
                    dir.display()
                ),
            ));
        }
        let resolver = match kind {
            Kind::Import => &self.import,
            Kind::Require => &self.require,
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
        match r {
            Ok(r) => {
                let real = std::fs::canonicalize(r.path()).map_err(|_| {
                    package::not_found(specifier, from, kind, Some(&base.join(spec)))
                })?;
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
            Err(e) => Err(package::node_error(
                &e,
                specifier,
                from,
                kind,
                tried.as_deref(),
            )),
        }
    }

    fn entry_format(&mut self, path: &Path) -> Result<Format, ResolveError> {
        // The real file (node's entry is its real path): a link takes the format of its target.
        let real = std::fs::canonicalize(path).map(plain);
        let path = real.as_deref().unwrap_or(path);
        let dir = path.parent().unwrap_or(&self.cwd);
        let shown = path.display().to_string();
        match path.to_str().map(|s| self.require.resolve(dir, s)) {
            Some(Ok(r)) => {
                let format = package::format_of(r.module_type(), path, Kind::Require)?;
                if real.is_ok() {
                    self.found(path, format);
                }
                Ok(format)
            }
            Some(Err(e)) => Err(package::node_error(
                &e,
                &shown,
                &shown,
                Kind::Require,
                Some(path),
            )),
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
/// `//localhost/abs/path`, percent-decoded. On Windows `///C:/dir/f.mjs` is `C:/dir/f.mjs`.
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
    // Windows: `/C:/x` is the drive path `C:/x`.
    let b = decoded.as_bytes();
    let decoded = if cfg!(windows) && b.len() >= 3 && b[2] == b':' && b[1].is_ascii_alphabetic() {
        decoded[1..].to_string()
    } else {
        decoded
    };
    Ok(PathBuf::from(decoded))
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
