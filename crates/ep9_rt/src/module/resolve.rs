//! Resolution (lane L5 design RT-D9, rules R2 and R3 of 7.2): the trait [`Resolve`] and the
//! stage 1 resolver [`PathResolver`], the rule of the ep9 CLI (`./`, `../`, `/`) plus `file:`
//! URLs. Stage 2 puts `oxc_resolver` behind the same trait for packages.

use std::path::{Path, PathBuf};

use super::{Kind, ModuleNode};

/// Why a specifier names no file. The VM throws an `Error` with [`ResolveError::text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolveError {
    /// node's error code (rule R11; HH-9 makes it a `code` property).
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl ResolveError {
    fn new(code: &'static str, message: String) -> ResolveError {
        ResolveError { code, message }
    }

    /// The text of the thrown `Error`: the message, then the code in brackets.
    pub(crate) fn text(&self) -> String {
        format!("{} [{}]", self.message, self.code)
    }
}

/// Turns a specifier of a module into the canonical path of a file.
pub(crate) trait Resolve {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        kind: Kind,
    ) -> Result<PathBuf, ResolveError>;
}

/// The stage 1 resolver. `import` takes the exact file: no extension search, no directory
/// index, no package lookup. The result is the real path (symbolic links resolved).
pub(crate) struct PathResolver {
    /// The base of `[eval]` code and of relative referrer names.
    cwd: PathBuf,
}

impl PathResolver {
    pub(crate) fn new(cwd: PathBuf) -> PathResolver {
        PathResolver { cwd }
    }

    /// The directory that relative specifiers of `referrer` start from.
    fn base(&self, referrer: &ModuleNode) -> PathBuf {
        match referrer.path.as_deref().and_then(Path::parent) {
            Some(dir) => self.cwd.join(dir),
            None => self.cwd.clone(),
        }
    }
}

impl Resolve for PathResolver {
    fn resolve(
        &mut self,
        referrer: &ModuleNode,
        specifier: &str,
        _kind: Kind,
    ) -> Result<PathBuf, ResolveError> {
        let from = &referrer.name;
        let path = if let Some(url) = specifier.strip_prefix("file:") {
            file_url_path(url)?
        } else if specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
        {
            self.base(referrer).join(specifier)
        } else if has_scheme(specifier) {
            return Err(ResolveError::new(
                "ERR_UNSUPPORTED_ESM_URL_SCHEME",
                format!(
                    "Only file: URLs and paths are supported; cannot import '{specifier}' from {from}"
                ),
            ));
        } else {
            return Err(ResolveError::new(
                "ERR_MODULE_NOT_FOUND",
                format!(
                    "Cannot find package '{specifier}' imported from {from} (ep9_rt stage 1 has no package lookup; use ./, ../, / or file:)"
                ),
            ));
        };
        let real = std::fs::canonicalize(&path).map_err(|e| {
            ResolveError::new(
                "ERR_MODULE_NOT_FOUND",
                format!(
                    "Cannot find module '{}' imported from {from}: {e}",
                    path.display()
                ),
            )
        })?;
        if real.is_dir() {
            return Err(ResolveError::new(
                "ERR_UNSUPPORTED_DIR_IMPORT",
                format!(
                    "Directory import '{}' is not supported resolving ES modules imported from {from}",
                    real.display()
                ),
            ));
        }
        Ok(real)
    }
}

/// A URL scheme at the start (`https:`, `data:`): letters, digits, `+`, `-`, `.`, then `:`.
fn has_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Rule R3: the path of a `file:` URL (the text after `file:`): `///abs/path` or
/// `//localhost/abs/path`, percent-decoded. On Windows `///C:/dir/f.mjs` is `C:/dir/f.mjs`.
fn file_url_path(url: &str) -> Result<PathBuf, ResolveError> {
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
