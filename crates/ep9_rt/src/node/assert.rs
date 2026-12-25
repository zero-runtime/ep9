//! `node:assert` and `node:assert/strict`: `lib/assert.js` (a port of node's, MIT) on
//! `lib/comparisons.js`, `lib/errors.js` and `util.inspect`.
//!
//! ```text
//!  assert.ok(x === 1) fails ─► the caller's place (the stack shim) ─► n.sourceLine(file, line)
//!                             ─► the expression in the message, as node shows it
//! ```
//!
//! node takes the source line from V8, which holds the text. ep9 reads it from the file again: a
//! file that changed since its load can give another text; code with no file gives none.

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{event_target, object_of, run_lib, util};
use crate::keep;
use crate::module::{cjs, file_url_path};

/// The id of the strict form, which `lib/assert.js` makes with the other one.
const STRICT: &str = "node:assert/strict";

/// The most bytes of a source file that a failed `assert.ok` reads.
const MAX_SOURCE: u64 = 16 << 20;

/// Makes both modules; gives the exports of `name`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 5] = [
        ("errors", 0, event_target::host_errors),
        ("process", 0, event_target::host_process),
        ("comparisons", 0, util::comparisons),
        ("sourceLine", 2, host_source_line),
        ("sourceColumn", 3, host_source_column),
    ];
    let n = object_of(cx, &table, k.into())?;
    let types = util::types_object(cx)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let inspect = cx.new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", inspect)?;
    let f = run_lib(cx, "node:assert", include_str!("lib/assert.js"))?;
    let exports = cx.call(f, Local::undefined(), &[n.into()])?;
    let strict = cx.get_v(exports, "strict")?;
    keep::mods_set(cx, k, "node:assert", exports)?;
    keep::mods_set(cx, k, STRICT, strict)?;
    Ok(if name == STRICT { strict } else { exports })
}

/// `n.sourceColumn(file, line, column)`: the column in the file. Line 1 of a CommonJS module stands
/// behind the head of the wrapper function (`module/cjs.rs`), and its columns count from there.
fn host_source_column<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let file = super::string_arg(cx, args.get(0), "file")?;
    let k = cx.closure_data(args.callee());
    let number = |i| args.get(i).as_number().unwrap_or(0.0) as u32;
    let (line, column) = (number(1), number(2));
    let common = match k.as_object() {
        Some(k) => keep::cjs_get(cx, k, &file)?.is_some(),
        None => false,
    };
    let column = if common {
        cjs::source_column(line, column)
    } else {
        column
    };
    Ok(Local::number(f64::from(column)))
}

/// `n.sourceLine(file, line)`: the text of the line (from 1 on) of a file (a path or a `file:`
/// URL), or undefined.
fn host_source_line<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let file = super::string_arg(cx, args.get(0), "file")?;
    let line = args.get(1).as_number().unwrap_or(0.0) as usize;
    let path = match file.strip_prefix("file:") {
        Some(url) => file_url_path(url).ok(),
        None => Some(std::path::PathBuf::from(&file)),
    };
    let text = path
        .filter(|p| {
            p.is_absolute()
                && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= MAX_SOURCE)
        })
        .and_then(|p| std::fs::read(p).ok());
    let Some(text) = text else {
        return Ok(Local::undefined());
    };
    let text = String::from_utf8_lossy(&text);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let line = line
        .checked_sub(1)
        .and_then(|i| text.split(['\n', '\u{2028}', '\u{2029}']).nth(i));
    match line {
        Some(line) => {
            let line = line.strip_suffix('\r').unwrap_or(line);
            Ok(cx.new_string(line)?.into())
        }
        None => Ok(Local::undefined()),
    }
}
