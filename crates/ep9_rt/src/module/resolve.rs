//! Resolution (lane L5 design RT-D9, rules R2, R3 and R5-R11 of 7.2): the trait [`Resolve`] and
//! its stage 2 form [`NodeResolver`] on `oxc_resolver` 11.24.3 (plan 07:20), with one option set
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
//!            ─► the canonical path and its format (the nearest package.json type, R4)
//! ```

use std::path::{Path, PathBuf};

use oxc_resolver::{ResolveOptions, Resolver};

use super::{Format, Kind, ModuleNode, package};

/// Why a specifier names no file. The VM throws an `Error` with [`ResolveError::text`];
/// `require` throws one with [`ResolveError::message`] and a `code` property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolveError {
    /// node's error code (rule R11; HH-9 makes it a `code` property under `import`).
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl ResolveError {
    pub(crate) fn new(code: &'static str, message: String) -> ResolveError {
        ResolveError { code, message }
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
}

impl Resolve for NodeResolver {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        kind: Kind,
    ) -> Result<Resolved, ResolveError> {
        let from = referrer.name.as_str();
        let url_path;
        let spec = if let Some(url) = specifier.strip_prefix("file:") {
            url_path = file_url_path(url)?;
            match url_path.to_str() {
                Some(s) => s,
                None => {
                    return Err(ResolveError::new(
                        "ERR_INVALID_FILE_URL_PATH",
                        format!("File URL path is not UTF-8: {specifier}"),
                    ));
                }
            }
        } else if has_scheme(specifier) {
            return Err(package::scheme_error(specifier, from, kind));
        } else {
            specifier
        };
        let base = self.base(referrer);
        let resolver = match kind {
            Kind::Import => &self.import,
            Kind::Require => &self.require,
        };
        match resolver.resolve(&base, spec) {
            Ok(r) => {
                let real = std::fs::canonicalize(r.path()).map_err(|_| {
                    package::not_found(specifier, from, kind, Some(&base.join(spec)))
                })?;
                let format = package::format_of(r.module_type(), &real, kind)?;
                Ok(Resolved { path: real, format })
            }
            Err(e) => {
                let tried = is_path(spec).then(|| base.join(spec));
                if kind == Kind::Import
                    && let Some(dir) = tried.as_deref().filter(|p| p.is_dir())
                {
                    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                    return Err(ResolveError::new(
                        "ERR_UNSUPPORTED_DIR_IMPORT",
                        format!(
                            "Directory import '{}' is not supported resolving ES modules imported from {from}",
                            dir.display()
                        ),
                    ));
                }
                Err(package::node_error(
                    &e,
                    specifier,
                    from,
                    kind,
                    tried.as_deref(),
                ))
            }
        }
    }

    fn entry_format(&mut self, path: &Path) -> Result<Format, ResolveError> {
        let path = &plain(path.to_path_buf());
        let dir = path.parent().unwrap_or(&self.cwd);
        let shown = path.display().to_string();
        match path.to_str().map(|s| self.require.resolve(dir, s)) {
            Some(Ok(r)) => package::format_of(r.module_type(), path, Kind::Require),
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
/// `C:\x`, the form that `oxc_resolver` takes. Other paths stay as they are.
fn plain(path: PathBuf) -> PathBuf {
    if cfg!(windows)
        && let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    path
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
