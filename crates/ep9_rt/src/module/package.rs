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

use std::path::Path;

use oxc_resolver::ModuleType;

use super::{Format, Kind, resolve::ResolveError};

/// The format of a resolved file from its module type (node's ESM_FILE_FORMAT: `.mjs`, `.cjs`,
/// `.json`, then the `type` of the nearest `package.json` for `.js`). A `.js` file with no
/// `type`, and a file with no extension, is [`Format::Detect`] (node's syntax detection, stage
/// 3); a file with another extension is CommonJS. `.mts`, `.cts` and `.ts` go as `.mjs`, `.cjs` and
/// `.js` (`typescript.rs`). A `.wasm` file or a `.node` addon is an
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
        None => Ok(Format::Cjs),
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

/// A package name: not a path and not a `#` import.
fn is_bare(specifier: &str) -> bool {
    !super::resolve::is_path(specifier) && !specifier.starts_with('#')
}

/// The error of a specifier that names no file. `tried` is the path that a relative or absolute
/// specifier names.
pub(crate) fn not_found(
    specifier: &str,
    from: &str,
    kind: Kind,
    tried: Option<&Path>,
) -> ResolveError {
    match kind {
        Kind::Import => {
            let message = if is_bare(specifier) {
                let name = package_name(specifier);
                format!("Cannot find package '{name}' imported from {from}")
            } else {
                let shown =
                    tried.map_or_else(|| specifier.to_string(), |p| p.display().to_string());
                format!("Cannot find module '{shown}' imported from {from}")
            };
            ResolveError::new("ERR_MODULE_NOT_FOUND", message)
        }
        Kind::Require => ResolveError::new(
            "MODULE_NOT_FOUND",
            format!("Cannot find module '{specifier}'\nRequire stack:\n- {from}"),
        ),
    }
}

/// The package name of a bare specifier: `a` of `a/b`, `@s/a` of `@s/a/b`.
fn package_name(specifier: &str) -> &str {
    let mut ends = specifier.match_indices('/').map(|(i, _)| i);
    let end = if specifier.starts_with('@') {
        ends.nth(1)
    } else {
        ends.next()
    };
    end.map_or(specifier, |i| &specifier[..i])
}

/// The error of an URL scheme that is not `file:` (`https:`, `data:`).
pub(crate) fn scheme_error(specifier: &str, from: &str, kind: Kind) -> ResolveError {
    match kind {
        Kind::Import => ResolveError::new(
            "ERR_UNSUPPORTED_ESM_URL_SCHEME",
            format!(
                "Only file: URLs and paths are supported; cannot import '{specifier}' from {from}"
            ),
        ),
        Kind::Require => not_found(specifier, from, kind, None),
    }
}

/// node's code and text for an error of `oxc_resolver`.
pub(crate) fn node_error(
    e: &oxc_resolver::ResolveError,
    specifier: &str,
    from: &str,
    kind: Kind,
    tried: Option<&Path>,
) -> ResolveError {
    use oxc_resolver::ResolveError as E;
    let imported = match kind {
        Kind::Import => format!(" imported from {from}"),
        Kind::Require => String::new(),
    };
    match e {
        E::PackagePathNotExported {
            subpath,
            package_json_path,
            ..
        } => {
            let subpath = if subpath.is_empty() || subpath == "." {
                ".".to_string()
            } else {
                format!("'{subpath}'")
            };
            let what = if subpath == "." {
                "No \"exports\" main defined".to_string()
            } else {
                format!("Package subpath {subpath} is not defined by \"exports\"")
            };
            ResolveError::new(
                "ERR_PACKAGE_PATH_NOT_EXPORTED",
                format!("{what} in {}{imported}", package_json_path.display()),
            )
        }
        E::PackageImportNotDefined(name, package_json) => ResolveError::new(
            "ERR_PACKAGE_IMPORT_NOT_DEFINED",
            format!(
                "Package import specifier \"{name}\" is not defined in package {}{imported}",
                package_json.display()
            ),
        ),
        E::InvalidPackageTarget(..) => {
            ResolveError::new("ERR_INVALID_PACKAGE_TARGET", format!("{e}{imported}"))
        }
        E::InvalidModuleSpecifier(..) => {
            ResolveError::new("ERR_INVALID_MODULE_SPECIFIER", format!("{e}{imported}"))
        }
        E::InvalidPackageConfig(..)
        | E::InvalidPackageConfigDefault(..)
        | E::InvalidPackageConfigDirectory(..)
        | E::Json(..) => ResolveError::new("ERR_INVALID_PACKAGE_CONFIG", format!("{e}{imported}")),
        _ => not_found(specifier, from, kind, tried),
    }
}
