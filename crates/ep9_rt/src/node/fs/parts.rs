//! Shared `exact` and `is_no_room` helpers used by Rust `node/fs/`.

use ep9_vm::{Cx, JsResult, Local};

use super::checks;

/// A name or a path as text, or as a Buffer if it is no UTF-8.
pub(super) fn exact<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &std::ffi::OsStr,
) -> JsResult<Local<'s>> {
    match name.to_str() {
        Some(text) => Ok(cx.new_string(text)?.into()),
        None => checks::new_buffer(cx, record, name.as_encoded_bytes()),
    }
}

/// True if `e` is a stack-overflow error (`last_calls` defers stack overflow to an empty stack).
pub(super) fn is_no_room<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<bool> {
    if e.is_undefined_or_null() {
        return Ok(false);
    }
    let message = cx.get_v(e, "message")?;
    checks::is_text(cx, message, "Maximum call stack size exceeded")
}
