//! `node:module` (lane L5 design section 8, stage 3: Rust): `builtinModules`, `isBuiltin` and
//! `createRequire` (a `require` function for a file, on the CommonJS loader of stage 2).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::{Path, PathBuf};

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local};

use super::{coded_error, k_of, object_of, shared};
use crate::module::{builtin, cjs, file_url_path};

pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 2] = [
        ("isBuiltin", 1, is_builtin),
        ("createRequire", 1, create_require),
    ];
    let o = object_of(cx, &table, k.into())?;
    let list = cx.new_array();
    let names = builtin::BARE
        .iter()
        .map(|s| (*s).to_string())
        .chain(builtin::PREFIXED.iter().map(|s| format!("node:{s}")));
    for (i, name) in (0u64..).zip(names) {
        let s = cx.new_string(&name)?;
        cx.create_data_property_index_or_throw(list, i, s)?;
    }
    cx.create_data_property_or_throw(o, "builtinModules", list)?;
    Ok(o)
}

/// `module.isBuiltin(id)`: rule R1 (a `node:` id of the table, or a bare id of the table).
fn is_builtin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Ok(Local::boolean(false));
    };
    let s = cx.to_rust_string(s)?;
    Ok(Local::boolean(matches!(
        builtin::lookup(&s),
        builtin::Builtin::Known(_)
    )))
}

/// `module.createRequire(filename)`: `filename` is an absolute path or a `file:` URL (a string,
/// or an object with a string `href`). A name that ends in `/` is a directory: the `require`
/// resolves from inside it, as node's.
fn create_require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let v = args.get(0);
    let text = match (v.as_string(), v.as_object()) {
        (Some(s), _) => Some(cx.to_rust_string(s)?),
        (None, Some(o)) => {
            let href = cx.get(o, "href")?;
            match href.as_string() {
                Some(s) => Some(cx.to_rust_string(s)?),
                None => None,
            }
        }
        _ => None,
    };
    let path = text.and_then(|t| match t.strip_prefix("file:") {
        Some(url) => file_url_path(url).ok(),
        None => Some(PathBuf::from(t)).filter(|p| p.is_absolute()),
    });
    let Some(path) = path else {
        let got = super::received(cx, v);
        let msg = format!(
            "The argument 'filename' must be a file URL object, file URL string, or absolute path string. Received {got}"
        );
        return Err(coded_error(
            cx,
            ErrorKind::TypeError,
            &msg,
            "ERR_INVALID_ARG_VALUE",
        ));
    };
    let folder = |c| c == '/' || cfg!(windows) && c == '\\';
    let path = if path.to_string_lossy().ends_with(folder) {
        path.join("noop.js")
    } else {
        path
    };
    let rt = shared(cx)?;
    let id = rt.loader.borrow_mut().file_node(Path::new(&path));
    Ok(cjs::make_require(cx, k, id)?.into())
}
