//! Cached data: `script.createCachedData()`, `cachedData` and `produceCachedData`.
//!
//! ```text
//!   the unit of a script ─► its bytes with no text inside (`CompiledUnit::to_bytes_for`) ─► a Buffer
//!   a Buffer ─► the header: the version of the bytecode, the build of this engine
//!            ─► the length and the SHA-256 of the text are those of the script
//!            ─► the content hash, the structure, the text put back, the verifier of the bytecode ─► the unit
//!   a step fails: `cachedDataRejected` is true, and the text is compiled
//! ```
//!
//! As in node, who gives cached data to a script gives it code to run: the checks find old or damaged data, not an
//! attack.

use std::sync::OnceLock;

use ep9_bytecode::sha256::Sha256;
use ep9_bytecode::{VerifiedUnit, decode_unit, peek_header, verify};
use ep9_vm::{Cx, JsResult, Local};

use crate::node::buffer::{ViewBytes, new_buffer};

/// The id of this build in the cached data: a build with other features or another version makes other units.
fn build_id() -> &'static [u8; 16] {
    static ID: OnceLock<[u8; 16]> = OnceLock::new();
    ID.get_or_init(|| {
        let mut h = Sha256::new();
        h.update(env!("CARGO_PKG_VERSION").as_bytes());
        h.update(format!("{:?}", ep9_vm::build_info()).as_bytes());
        let mut id = [0; 16];
        id.iter_mut().zip(h.finish()).for_each(|(a, b)| *a = b);
        id
    })
}

/// The cached data of a unit.
pub(super) fn bytes(unit: &VerifiedUnit) -> Vec<u8> {
    unit.to_bytes_for(build_id(), false)
}

pub(super) fn buffer<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s>> {
    let k = crate::keep::of_global(cx)?;
    new_buffer(cx, k, bytes)
}

/// The unit in the cached data `given` for the text `source`; `None`: undefined, or data of no use.
pub(super) fn unit<'s>(
    cx: &mut Cx<'s>,
    given: Local<'s>,
    source: &str,
) -> JsResult<Option<VerifiedUnit>> {
    if given.is_undefined() {
        return Ok(None);
    }
    let bytes = ViewBytes::of(cx, given)?.read(cx)?;
    Ok(unit_of(&bytes, source))
}

fn unit_of(bytes: &[u8], source: &str) -> Option<VerifiedUnit> {
    let peek = peek_header(bytes).ok()?;
    if peek.engine_build_id != *build_id() {
        return None;
    }
    let mut unit = decode_unit(bytes).ok()?;
    let mut h = Sha256::new();
    h.update(source.as_bytes());
    if unit.header.source_len as usize != source.len() || h.finish() != peek.source_hash {
        return None;
    }
    unit.source = Some(source.into());
    verify(unit).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_goes_back_to_its_text_only() {
        let text = "function f(a) { return a * 2 } f(21)";
        let sloppy = ep9_frontend::Strictness::Sloppy;
        let unit = ep9_frontend::compile_script_with_completion(text, sloppy);
        assert!(unit.is_ok(), "{:?}", unit.as_ref().err());
        let Ok(unit) = unit else { return };
        let data = bytes(&unit);
        let again = unit_of(&data, text);
        assert_eq!(again.as_ref().map(bytes), Some(data.clone()));
        let other = text.replace("21", "22");
        assert!(unit_of(&data, &other).is_none());
        assert!(unit_of(&data, &format!("{text} ")).is_none());
        // (damaged data of any kind: no use, and no panic)
        assert!(unit_of(data.get(4..).unwrap_or_default(), text).is_none());
        for cut in (0..data.len()).step_by(7) {
            assert!(
                unit_of(data.get(..cut).unwrap_or_default(), text).is_none(),
                "{cut}"
            );
            let mut bad = data.clone();
            if let Some(b) = bad.get_mut(cut) {
                *b ^= 0x40;
            }
            assert!(unit_of(&bad, text).is_none(), "{cut}");
        }
    }
}
