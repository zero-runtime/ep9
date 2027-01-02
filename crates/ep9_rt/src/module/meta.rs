//! `import.meta` of an ES module (RT S5, HH-2): the runtime's import.meta hook
//! (`Isolate::set_import_meta_hook`). The VM calls [`fill`] once per module, at the first read
//! of `import.meta`, with the new object (null prototype) and the module's name.
//!
//! node 24.22.1 (`lib/internal/modules/esm/initialize_import_meta.js`) sets, for a `file:`
//! module, the keys in this order, each a data property (writable, enumerable, configurable;
//! `test/es-module/test-esm-import-meta.mjs`):
//!
//! ```text
//! dirname    filename up to its last separator (`\` on Windows; src/node_modules.cc)
//! filename   the path of the module's file (fileURLToPath of the url)
//! main       true only for the entry module (loader.js `isMain`); `-e` module code is main
//! resolve    function resolve(specifier): length 1; the url that `import` would load
//! url        the file: URL of the file; for `-e` module code `<cwd url>/[eval1]`
//! ```
//!
//! `import.meta.resolve(specifier)` (node's `createImportMetaResolve` and `defaultResolve`):
//!
//! ```text
//! spec = ToString(specifier)                    (before the loader borrow: it can run JS)
//! a bare built-in id ("fs")                     "node:fs"
//! a node: URL                                   spec as written ("NODE:fs")
//! a URL whose scheme is not file:               its href ("http://x/y")
//! "./", "../", "/", ".", ".." form or file:     first node's checks of the URL of spec
//!                                               against the module's url (an encoded / or
//!                                               \, a host): a TypeError
//! else the loader's resolve (as `import`)       the file's URL (with the query and fragment
//!                                               of spec), or the built-in name; a .wasm or
//!                                               .node file too (no format step)
//!   not found, or a directory, and spec is
//!   "./", "../", "/", "." or ".." form or file:  the URL of spec against the module's url
//! else                                          an Error with node's `code` (a TypeError for
//!                                               the codes that node makes a TypeError)
//! ```
//!
//! A name with no file (the host modules, the built-in facades) gets no key; nor does a module
//! when no runtime is on the thread. No JS value is held past a call (rules R2 and R3).

use ep9_vm::{Args, Cx, ErrorKind, JsObject, JsResult, Local};

use super::class;
use crate::state;

/// The values of `import.meta` of one module (made by `Loader::meta_of`).
pub(crate) struct Meta {
    pub(crate) url: String,
    pub(crate) filename: String,
    pub(crate) dirname: String,
    pub(crate) main: bool,
}

/// The directory part of `filename`: the text before its last separator (`\` on Windows, else
/// `/`); empty if it has none (node's `PathHelpersLazyGetter`).
pub(crate) fn dirname_of(filename: &str, windows: bool) -> &str {
    let sep = if windows { '\\' } else { '/' };
    &filename[..filename.rfind(sep).unwrap_or(0)]
}

/// The import.meta hook: defines `dirname`, `filename`, `main`, `resolve` and `url` on `meta`
/// for the module `name` (node's order). One short borrow of the loader; no borrow is held
/// while JS can run (rule G-5).
pub(crate) fn fill<'s>(cx: &mut Cx<'s>, meta: Local<'s, JsObject>, name: &str) -> JsResult<()> {
    let Some(rt) = state::current() else {
        return Ok(());
    };
    let m = rt.loader.borrow().meta_of(name);
    let Some(m) = m else {
        return Ok(());
    };
    // (A module whose URL is no `file:` URL has neither.)
    if !m.filename.is_empty() {
        let v = cx.new_string(&m.dirname)?;
        cx.create_data_property_or_throw(meta, "dirname", v)?;
        let v = cx.new_string(&m.filename)?;
        cx.create_data_property_or_throw(meta, "filename", v)?;
    }
    cx.create_data_property_or_throw(meta, "main", Local::boolean(m.main))?;
    let data = cx.new_string(name)?;
    let f = cx.new_builtin_closure(resolve, "resolve", 1, data);
    cx.create_data_property_or_throw(meta, "resolve", f)?;
    let v = cx.new_string(&m.url)?;
    cx.create_data_property_or_throw(meta, "url", v)?;
    Ok(())
}

/// `import.meta.resolve(specifier)`: the URL that `import(specifier)` in the module (the
/// closure data: its name) would load, or for a file that is not there, the URL it names.
fn resolve<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(name) = cx.closure_data(args.callee()).as_string() else {
        return Err(cx.throw_type_error("ep9_rt: import.meta.resolve has no module"));
    };
    let name = cx.to_rust_string(name)?;
    let spec = cx.to_rust_string(args.get(0))?;
    resolve_in(cx, &name, &spec)
}

/// The URL that `import` of `spec` in the module `name` loads (`import.meta.resolve`, the mocks of `node:test`).
pub(crate) fn resolve_in<'s>(cx: &mut Cx<'s>, name: &str, spec: &str) -> JsResult<Local<'s>> {
    let rt = crate::node::shared(cx)?;
    if class::is_open(&rt) {
        let k = crate::keep::of_global(cx)?;
        let class = class::of(cx, k)?;
        let given = [cx.new_string(name)?.into(), cx.new_string(spec)?.into()];
        if let Some(url) = class::ask(cx, &class, class::Hook::MetaResolve, &given)? {
            return Ok(url);
        }
    }
    super::custom::check_specifier(cx, spec)?;
    let r = rt.loader.borrow_mut().resolve_url(name, spec);
    match r {
        Ok(url) => Ok(cx.new_string(&url)?.into()),
        Err(e) => Err(crate::node::throw_code(
            cx,
            error_kind(e.code),
            &e.message,
            e.code,
        )),
    }
}

/// The class of node's error for the resolver code `code` (node 24.22.1
/// `lib/internal/errors.js`): these 5 are a `TypeError`, the others an `Error`.
fn error_kind(code: &str) -> ErrorKind {
    match code {
        "ERR_INVALID_FILE_URL_HOST"
        | "ERR_INVALID_FILE_URL_PATH"
        | "ERR_INVALID_MODULE_SPECIFIER"
        | "ERR_PACKAGE_IMPORT_NOT_DEFINED"
        | "ERR_UNSUPPORTED_RESOLVE_REQUEST" => ErrorKind::TypeError,
        _ => ErrorKind::Error,
    }
}

#[cfg(test)]
mod tests {
    use super::dirname_of;

    #[test]
    fn dirname_is_the_text_before_the_last_separator() {
        assert_eq!(dirname_of("/a/b/c.mjs", false), "/a/b");
        assert_eq!(dirname_of("/c.mjs", false), "");
        assert_eq!(dirname_of("c.mjs", false), "");
        assert_eq!(dirname_of(r"C:\a\b.mjs", true), r"C:\a");
        assert_eq!(dirname_of(r"C:\a/b.mjs", true), "C:");
    }
}
