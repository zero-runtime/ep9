//! The `package.json` scope and its `type` (rule R4, the stage 2 form), and node's error codes
//! for the errors of `oxc_resolver` (rule R11).
//!
//! | `oxc_resolver` | import | require |
//! |---|---|---|
//! | not found, I/O | `ERR_MODULE_NOT_FOUND` | `MODULE_NOT_FOUND` |
//! | a subpath that `exports` does not export | `ERR_PACKAGE_PATH_NOT_EXPORTED` | the same |
//! | a `#name` that `imports` does not define | `ERR_PACKAGE_IMPORT_NOT_DEFINED` | the same |
//! | a bad `exports` or `imports` target | `ERR_INVALID_PACKAGE_TARGET` | the same |
//! | a bad subpath specifier | `ERR_INVALID_MODULE_SPECIFIER` | the same |
//! | a bad `package.json` | `ERR_INVALID_PACKAGE_CONFIG` | the same |

use std::path::{Component, Path, PathBuf};

use oxc_resolver::{ImportsExportsEntry, ImportsExportsKind, ModuleType};

use super::error::ResolveError;
use super::{Format, Kind};

/// The format of a resolved file from its module type (node's ESM_FILE_FORMAT: `.mjs`, `.cjs`,
/// `.json`, then the `type` of the nearest `package.json` for `.js`). A `.js` file with no
/// `type`, and a file with no extension, is [`Format::Detect`] (node's syntax detection, stage
/// 3); a file with another extension is [`Format::Other`]. `.mts`, `.cts` and `.ts` go as `.mjs`,
/// `.cjs` and `.js` (`typescript.rs`). A `.wasm` file or a `.node` addon is an
/// error.
pub(crate) fn format_of(
    t: Option<ModuleType>,
    path: &Path,
    kind: Kind,
) -> Result<Format, ResolveError> {
    if let Some(e) = path.extension()
        && (e == "ts" || e == "mts" || e == "cts" || e == "tsx")
    {
        typescript_file(path, e == "tsx")?;
    }
    match t {
        Some(ModuleType::Module) => Ok(Format::Esm),
        Some(ModuleType::CommonJs) => Ok(Format::Cjs),
        None if path.extension().is_none_or(|e| e == "js" || e == "ts") => Ok(Format::Detect),
        None => Ok(Format::Other),
        Some(ModuleType::Json) => Ok(Format::Json),
        Some(ModuleType::Wasm | ModuleType::Addon) => {
            let what = match kind {
                Kind::Import => "an ES module import",
                Kind::Require => "require",
            };
            Err(ResolveError::new(
                "ERR_UNKNOWN_FILE_EXTENSION",
                format!(
                    "ep9_rt does not load {} for {what} (WebAssembly modules and addons come after v1)",
                    path.display()
                ),
            ))
        }
    }
}

/// The TypeScript files that do not run, with node's codes and texts: JSX, and a package that is
/// not built. (node says no more than "Unknown file extension" for the first.)
fn typescript_file(path: &Path, jsx: bool) -> Result<(), ResolveError> {
    let shown = path.display();
    if jsx {
        return Err(ResolveError::new(
            "ERR_UNKNOWN_FILE_EXTENSION",
            format!(
                "Unknown file extension \".tsx\" for {shown} (JSX needs a build step before ep9 can \
                 run it)"
            ),
        ));
    }
    if path
        .components()
        .any(|part| part.as_os_str() == "node_modules")
    {
        return Err(ResolveError::new(
            "ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING",
            format!(
                "Stripping types is currently unsupported for files under node_modules, for \
                 \"{shown}\""
            ),
        ));
    }
    Ok(())
}

/// What a module asks for.
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub(crate) specifier: &'a str,
    /// The file that asks.
    pub(crate) from: &'a str,
    /// Its folder.
    pub(crate) base: &'a Path,
    pub(crate) kind: Kind,
}

impl Request<'_> {
    /// ` imported from <file>`, for the errors that say it under `import` only.
    fn imported(&self) -> String {
        match self.kind {
            Kind::Import => format!(" imported from {}", self.from),
            Kind::Require => String::new(),
        }
    }

    /// The package name and the rest (`a` and `b/c` of `a/b/c`, `@s/a` and nothing of `@s/a`);
    /// `None` for a path and a `#` import.
    pub(crate) fn package(&self) -> Option<(&str, &str)> {
        let s = self.specifier;
        if super::resolve::is_path(s) || s.starts_with('#') || s.starts_with("file:") {
            return None;
        }
        let mut ends = s.match_indices('/').map(|(i, _)| i);
        let end = ends.nth(usize::from(s.starts_with('@')));
        Some(end.map_or((s, ""), |i| (&s[..i], &s[i + 1..])))
    }
}

/// The nearest folder of the package that `request` names.
pub(crate) fn folder(request: &Request<'_>) -> Option<PathBuf> {
    let (name, _) = request.package()?;
    let up = request.base.ancestors();
    up.filter(|dir| !dir.ends_with("node_modules"))
        .map(|dir| dir.join("node_modules").join(name))
        .find(|dir| dir.is_dir())
}

/// The file that `main` in the `package.json` of `folder` names, there or not.
pub(crate) fn main_file(folder: &Path) -> Option<PathBuf> {
    let json = std::fs::read_to_string(folder.join("package.json")).ok()?;
    let main = main_of(&json).filter(|main| !main.is_empty())?;
    // As a path: `./lib/../a` is `a`.
    let mut file = PathBuf::new();
    for part in folder.join(main).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                file.pop();
            }
            part => file.push(part),
        }
    }
    Some(file)
}

/// The value of `main` in `json`, the text of a `package.json` that the search read before (so it is
/// JSON); `None` if it is no string. The search does not give it.
fn main_of(json: &str) -> Option<String> {
    let mut depth = 0;
    let mut key = None;
    let mut rest = json;
    loop {
        let at = rest.find(['"', '{', '}', '[', ']', ':', ','])?;
        let (from, c) = (rest.get(at..)?, rest.as_bytes().get(at)?);
        rest = from.get(1..)?;
        match c {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let mut escaped = false;
                let end = rest.find(|c| {
                    let end = c == '"' && !escaped;
                    escaped = c == '\\' && !escaped;
                    end
                })?;
                let text = super::names::text_of(from.get(..end + 2)?)?;
                rest = rest.get(end + 1..)?;
                let is_key = depth == 1 && rest.trim_start().starts_with(':');
                match key.as_deref() {
                    _ if is_key => key = Some(text),
                    Some("main") if depth == 1 => return Some(text),
                    _ => {}
                }
            }
            b',' if depth == 1 => key = None,
            _ => {}
        }
    }
}

/// The subpath of `rest` in `exports`: `.` for the package itself.
pub(crate) fn subpath(rest: &str) -> String {
    match rest {
        "" => ".".to_string(),
        rest => format!("./{rest}"),
    }
}

/// Is `null` what node finds in `exports` for the subpath `rest` (nothing: the package itself)?
/// PACKAGE_EXPORTS_RESOLVE of node's "Resolution Algorithm Specification".
pub(crate) fn null_export(
    exports: &ImportsExportsEntry<'_>,
    rest: &str,
    conditions: [&str; 3],
) -> bool {
    if exports.kind() == ImportsExportsKind::Invalid {
        // The field is null or false: node takes it for no field.
        return false;
    }
    let map = exports.as_map();
    let subpaths = map
        .as_ref()
        .is_some_and(|m| m.keys().any(|k| k.starts_with('.')));
    let Some(map) = map.filter(|_| subpaths) else {
        return rest.is_empty() && target(exports, conditions) == Target::Null;
    };
    let key = subpath(rest);
    let found = map.get(&key).filter(|_| !key.contains('*')).or_else(|| {
        // The pattern with the longest text in front of its `*`, then the longest one.
        let fits = map.iter().filter(|(pattern, _)| {
            pattern.split_once('*').is_some_and(|(front, back)| {
                !back.contains('*')
                    && key != front
                    && key.starts_with(front)
                    && (back.is_empty() || key.len() >= pattern.len() && key.ends_with(back))
            })
        });
        let best = fits.max_by_key(|(pattern, _)| (pattern.find('*'), pattern.len()));
        best.map(|(_, target)| target)
    });
    found.is_some_and(|found| target(&found, conditions) == Target::Null)
}

/// What a value in `exports` says.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Path,
    Null,
    /// No condition fits: node looks at the next one of the object around it.
    Undefined,
}

fn target(value: &ImportsExportsEntry<'_>, conditions: [&str; 3]) -> Target {
    if let Some(map) = value.as_map() {
        for (key, value) in map.iter() {
            if key == "default" || conditions.contains(&key) {
                match target(&value, conditions) {
                    Target::Undefined => {}
                    found => return found,
                }
            }
        }
        return Target::Undefined;
    }
    if let Some(list) = value.as_array() {
        let mut last = Target::Undefined;
        for value in list.iter() {
            match target(&value, conditions) {
                Target::Path => return Target::Path,
                Target::Null => last = Target::Null,
                Target::Undefined => {}
            }
        }
        return last;
    }
    match value.as_string() {
        Some(_) => Target::Path,
        None => Target::Null,
    }
}

/// The URL text of a path, or the path.
fn url_of(path: &Path) -> String {
    let path = path.display().to_string();
    super::file_url(&path, cfg!(windows)).unwrap_or(path)
}

/// `import` of a directory, by its URL.
pub(crate) fn directory(request: &Request<'_>, url: &ep9_url::Url) -> ResolveError {
    let path = super::resolve::url_path(url).unwrap_or_else(|_| url.pathname().into());
    is_directory(request, &path, url.href())
}

fn is_directory(request: &Request<'_>, path: &Path, url: &str) -> ResolveError {
    let message = format!(
        "Directory import '{}' is not supported resolving ES modules imported from {}",
        path.display(),
        request.from
    );
    ResolveError::new("ERR_UNSUPPORTED_DIR_IMPORT", message).with("url", url.to_string())
}

/// `import` of a path that names no file, by its URL.
pub(crate) fn no_file(request: &Request<'_>, url: &ep9_url::Url) -> ResolveError {
    let path = super::resolve::url_path(url).unwrap_or_else(|_| url.pathname().into());
    no_module(request, &path, url.href())
}

fn no_module(request: &Request<'_>, path: &Path, url: &str) -> ResolveError {
    let message = format!(
        "Cannot find module '{}' imported from {}",
        path.display(),
        request.from
    );
    ResolveError::new("ERR_MODULE_NOT_FOUND", message).with("url", url.to_string())
}

/// `exports` or `imports` of the package in `folder` give `target`, and no file is there.
pub(crate) fn no_target(request: &Request<'_>, target: &Path, folder: &Path) -> ResolveError {
    if request.kind == Kind::Import {
        return if target.is_dir() {
            is_directory(request, target, &url_of(target))
        } else {
            no_module(request, target, &url_of(target))
        };
    }
    let message = format!("Cannot find module '{}'", target.display());
    // node gives the folder of a package, and the file for `#` imports.
    let path = if request.specifier.starts_with('#') {
        folder.join("package.json")
    } else {
        folder.to_path_buf()
    };
    ResolveError::new("MODULE_NOT_FOUND", message)
        .plain()
        .with("path", path.display().to_string())
}

/// `import "a/b"` in a package with no `exports` takes the exact file `b`, as for a path; the search
/// goes on to `b.js` and `b/index.js`. The error if it did.
pub(crate) fn not_exact(
    r: &oxc_resolver::Resolution,
    request: &Request<'_>,
    has_exports: impl Fn(&Path) -> bool,
) -> Option<ResolveError> {
    if request.kind == Kind::Require {
        return None;
    }
    let (name, rest) = request.package()?;
    // `a//b.js` is the file `b.js` too; a path that starts with `/` would leave the folder.
    let path = rest.split(['?', '#']).next().unwrap_or(rest);
    let path = path.trim_start_matches('/');
    let mapped = r.package_json().is_some_and(|p| p.exports().is_some());
    let whole = request.specifier == name;
    if whole || mapped || (!path.is_empty() && r.path().ends_with(path)) {
        return None;
    }
    // The package.json next to the file can be another one than that of the package.
    let folder = folder(request)?;
    let target = folder.join(path);
    if has_exports(&folder) || target.is_file() {
        return None;
    }
    Some(match subpath_url(&folder, rest) {
        Some(url) if target.is_dir() => directory(request, &url),
        Some(url) => no_file(request, &url),
        None => no_module(request, &target, &url_of(&target)),
    })
}

/// The URL that `rest` names in the package in `folder` (node reads it as a URL against the folder).
pub(crate) fn subpath_url(folder: &Path, rest: &str) -> Option<ep9_url::Url> {
    let folder = ep9_url::parse(format!("{}/", url_of(folder)).as_bytes(), None).ok()?;
    ep9_url::parse(format!("./{rest}").as_bytes(), Some(&folder)).ok()
}

/// How node writes the file `found` in its hint for `request` (`resolveAsCommonJS`).
pub(crate) fn suggestion(request: &Request<'_>, found: &Path) -> Option<String> {
    let s = request.specifier;
    if s == "." || s == ".." || s.starts_with("./") || s.starts_with("../") {
        // The path from the folder of the importer, in the form of a URL.
        let (from, to) = (url_of(request.base), url_of(found));
        let from = from.strip_prefix("file://")?.trim_end_matches('/');
        let to = to.strip_prefix("file://")?;
        let mut from = from.split('/').peekable();
        let mut to = to.split('/').peekable();
        while from.peek().is_some() && from.peek() == to.peek() {
            from.next();
            to.next();
        }
        let up = "../".repeat(from.count());
        let down = to.collect::<Vec<_>>().join("/");
        return Some(if up.is_empty() {
            format!("./{down}")
        } else {
            up + &down
        });
    }
    if request.package().is_none() {
        return Some(found.display().to_string());
    }
    let name = s.split('/').next()?;
    let needle: PathBuf = ["node_modules", name].iter().collect();
    let shown = found.to_str()?;
    let needle = format!(
        "{sep}{}{sep}",
        needle.to_str()?,
        sep = std::path::MAIN_SEPARATOR
    );
    let Some(at) = shown.rfind(&needle) else {
        return Some(url_of(found));
    };
    let mut text = name.to_string();
    for part in shown[at + needle.len()..].split(std::path::MAIN_SEPARATOR) {
        text.push('/');
        for b in part.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                text.push(char::from(b));
            } else {
                text.push_str(&format!("%{b:02X}"));
            }
        }
    }
    Some(text)
}

/// The error of a specifier that is no path and no package name.
pub(crate) fn bad_name(request: &Request<'_>) -> ResolveError {
    let message = format!(
        "Invalid module \"{}\" is not a valid package name imported from {}",
        request.specifier, request.from
    );
    ResolveError::new("ERR_INVALID_MODULE_SPECIFIER", message)
}

/// The error of a specifier that names no file: a package, a `#` name, and each `require`. (The loader
/// adds the require stack.) `main`: the file that the package.json names.
pub(crate) fn not_found(
    request: &Request<'_>,
    main: impl FnOnce() -> Option<PathBuf>,
) -> ResolveError {
    let (specifier, from) = (request.specifier, request.from);
    let package = request.package();
    let whole = package.is_some_and(|(_, rest)| rest.is_empty());
    let dir = package.and_then(|_| folder(request));
    if request.kind == Kind::Require {
        if whole
            && let Some(dir) = dir
            && let Some(main) = main()
        {
            let message = format!(
                "Cannot find module '{}'. Please verify that the package.json has a valid \"main\" \
                 entry",
                main.display()
            );
            let file = dir.join("package.json").display().to_string();
            return ResolveError::new("MODULE_NOT_FOUND", message)
                .plain()
                .with("path", file)
                .with("requestPath", specifier.to_string());
        }
        let message = format!("Cannot find module '{specifier}'");
        return ResolveError::new("MODULE_NOT_FOUND", message).plain();
    }
    if let Some((name, _)) = package {
        let scope_only = name.starts_with('@') && !name.contains('/');
        if scope_only || name.starts_with('.') || name.contains(['%', '\\']) {
            return bad_name(request);
        }
    }
    match (package, dir) {
        (Some((name, _)), None) => {
            let message = format!("Cannot find package '{name}' imported from {from}");
            ResolveError::new("ERR_MODULE_NOT_FOUND", message)
        }
        (Some(_), Some(dir)) if whole => {
            let file = main().unwrap_or_else(|| dir.join("index.js"));
            let message = format!(
                "Cannot find package '{}' imported from {from}",
                file.display()
            );
            ResolveError::new("ERR_MODULE_NOT_FOUND", message).plain()
        }
        (Some((_, rest)), Some(dir)) => match subpath_url(&dir, rest) {
            Some(url) => no_file(request, &url),
            None => no_module(request, &dir.join(rest), &url_of(&dir.join(rest))),
        },
        (None, _) => {
            let target = request.base.join(specifier);
            no_module(request, &target, &url_of(&target))
        }
    }
}

/// The error of an URL scheme that is not `file:` (`https:`, `data:`). On Windows the path `C:\x` has one
/// too, under `import`.
pub(crate) fn scheme_error(request: &Request<'_>) -> ResolveError {
    let specifier = request.specifier;
    if request.kind == Kind::Require {
        return not_found(request, || None);
    }
    let scheme = specifier
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    // node loads a `data:` URL; ep9 does not yet.
    let message = match scheme.as_str() {
        "data" => "ep9_rt does not load data: URLs yet. Received protocol 'data:'".to_string(),
        _ => {
            let known = match scheme.as_str() {
                "http" | "https" => "file and data",
                _ => "file, data, and node",
            };
            // On Windows `c:x` is a URL too.
            let drive = if cfg!(windows) && scheme.len() == 1 {
                ". On Windows, absolute paths must be valid file:// URLs"
            } else {
                ""
            };
            format!(
                "Only URLs with a scheme in: {known} are supported by the default ESM loader{drive}. \
                 Received protocol '{scheme}:'"
            )
        }
    };
    ResolveError::new("ERR_UNSUPPORTED_ESM_URL_SCHEME", message)
}

/// The error of a `subpath` that `exports` in the file `json` does not give.
pub(crate) fn not_exported(request: &Request<'_>, subpath: &str, json: &Path) -> ResolveError {
    let what = if subpath.is_empty() || subpath == "." {
        "No \"exports\" main defined".to_string()
    } else {
        format!("Package subpath '{subpath}' is not defined by \"exports\"")
    };
    let imported = request.imported();
    let message = format!("{what} in {}{imported}", json.display());
    ResolveError::new("ERR_PACKAGE_PATH_NOT_EXPORTED", message)
}

/// node's error for an error of `oxc_resolver`. `main`: as for [`not_found`].
pub(crate) fn node_error(
    e: &oxc_resolver::ResolveError,
    request: &Request<'_>,
    main: impl FnOnce() -> Option<PathBuf>,
) -> ResolveError {
    use oxc_resolver::ResolveError as E;
    let (specifier, from) = (request.specifier, request.from);
    let imported = request.imported();
    let own = specifier.starts_with('#');
    if own && (specifier == "#" || specifier.ends_with('/')) {
        let message = format!(
            "Invalid module \"{specifier}\" is not a valid internal imports specifier name imported \
             from {from}"
        );
        return ResolveError::new("ERR_INVALID_MODULE_SPECIFIER", message);
    }
    match e {
        E::PackagePathNotExported {
            subpath,
            package_json_path,
            ..
        } => not_exported(request, subpath, package_json_path),
        E::PackageImportNotDefined(name, package_json) => ResolveError::new(
            "ERR_PACKAGE_IMPORT_NOT_DEFINED",
            format!(
                "Package import specifier \"{name}\" is not defined in package {} imported from {from}",
                package_json.display()
            ),
        ),
        // The part for the `*` has a `..`: node blames the specifier.
        E::InvalidPackageTarget(_, key, package_json)
            if key.contains('*')
                && specifier
                    .split('/')
                    .any(|part| matches!(part, "." | ".." | "node_modules")) =>
        {
            let field = if own { "imports" } else { "exports" };
            let subpath = match request.package() {
                Some((_, rest)) => format!("./{rest}"),
                None => specifier.to_string(),
            };
            let message = format!(
                "Invalid module \"{subpath}\" request is not a valid match in pattern \"{key}\" for the \
                 \"{field}\" resolution of {}{imported}",
                package_json.display()
            );
            ResolveError::new("ERR_INVALID_MODULE_SPECIFIER", message)
        }
        E::InvalidPackageTarget(target, key, package_json) => {
            let field = if own { "imports" } else { "exports" };
            let place = if key == "." {
                format!("Invalid \"{field}\" main target \"{target}\" defined in")
            } else {
                format!("Invalid \"{field}\" target \"{target}\" defined for '{key}' in")
            };
            let imported = if own {
                format!(" imported from {from}")
            } else {
                imported
            };
            let must = if own || target.is_empty() || target.starts_with("./") {
                ""
            } else {
                "; targets must start with \"./\""
            };
            ResolveError::new(
                "ERR_INVALID_PACKAGE_TARGET",
                format!(
                    "{place} the package config {}{imported}{must}",
                    package_json.display()
                ),
            )
        }
        E::InvalidModuleSpecifier(..) => {
            ResolveError::new("ERR_INVALID_MODULE_SPECIFIER", format!("{e}{imported}"))
        }
        E::InvalidPackageConfig(file) => {
            let while_importing = match request.kind {
                Kind::Import => format!(" while importing {}", url_of(Path::new(from))),
                Kind::Require => String::new(),
            };
            ResolveError::new(
                "ERR_INVALID_PACKAGE_CONFIG",
                format!(
                    "Invalid package config {}{while_importing}. \"exports\" cannot contain some keys \
                     starting with '.' and some not. The exports object must either be an object of \
                     package subpath keys or an object of main entry condition name keys only.",
                    file.display()
                ),
            )
        }
        E::Json(json) => {
            let file = json.path.display();
            let while_importing = match request.kind {
                Kind::Import => format!(" while importing \"{specifier}\" from {from}"),
                Kind::Require => String::new(),
            };
            ResolveError::new(
                "ERR_INVALID_PACKAGE_CONFIG",
                format!("Invalid package config {file}{while_importing}."),
            )
            .plain()
        }
        E::InvalidPackageConfigDefault(..) | E::InvalidPackageConfigDirectory(..) => {
            ResolveError::new("ERR_INVALID_PACKAGE_CONFIG", format!("{e}{imported}"))
        }
        _ => not_found(request, main),
    }
}

#[cfg(test)]
mod tests {
    use super::main_of;

    #[test]
    fn the_main_field_of_a_package_json() {
        for (json, main) in [
            (r#"{"main":"a.js"}"#, Some("a.js")),
            (
                r#"{ "x": {"main": "b"}, "y": ["main", "c"], "z": "main", "main" : "d" }"#,
                Some("d"),
            ),
            (r#"{ "a\"b": "\\", "main": "e\/\u0066\"" }"#, Some("e/f\"")),
            (r#"{ "main": 1, "x": "y" }"#, None),
            (r#"{ "main": {"a": "b"}, "x": "y" }"#, None),
            (r#"{ "main": ["a"] }"#, None),
            (r#"["main", "a"]"#, None),
            (r#"{ "main": "a"#, None),
            ("", None),
        ] {
            assert_eq!(main_of(json).as_deref(), main, "{json}");
        }
    }
}
