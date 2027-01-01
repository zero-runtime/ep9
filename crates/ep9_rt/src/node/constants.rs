//! `node:constants` (DEP0008, deprecated in the documentation only): node v24.22.1's `lib/constants.js`
//! (MIT, THIRD-PARTY-LICENSE "Node.js"): one frozen object with the numbers of `os.constants` (`dlopen`,
//! `errno`, `priority`, `signals`), of `fs.constants` and of `crypto.constants`, in this order. In node it
//! also has `defaultCipherList` if the program loaded `node:crypto` before it; here it never has.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::sync::LazyLock;

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use super::crypto::calls;
use super::{crypto, fs, signals, sys};

/// The parts of `os.constants`, in the order of `lib/constants.js`.
const OS_PARTS: [&str; 4] = ["dlopen", "errno", "priority", "signals"];

/// The names of the module, for `import`: made at its first load.
pub(super) static NAMES: LazyLock<Box<[&str]>> = LazyLock::new(|| parts().concat().into());

fn parts() -> [Vec<&'static str>; 6] {
    let [dlopen, errno, priority] = sys::number_names().map(|names| names.collect());
    let (fs, crypto) = (fs::constants::names(), crypto::constants::names().collect());
    [dlopen, errno, priority, signals::names(), fs, crypto]
}

/// Makes the module.
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let os: Local<'s> = sys::constants(cx)?.into();
    let exports: Local<'s, JsObject> = cx.new_object();
    for (i, names) in parts().into_iter().enumerate() {
        let from = match (OS_PARTS.get(i), i) {
            (Some(part), _) => calls::read(cx, os, part)?,
            (None, 4) => fs::constants::make(cx)?,
            (None, _) => crypto::constants::object(cx)?.into(),
        };
        for name in names {
            let v = calls::read(cx, from, name)?;
            let fixed = PropertyDescriptor::data(v, false, true, false);
            calls::define(cx, exports, name, fixed)?;
        }
    }
    cx.prevent_extensions(exports)?;
    Ok(exports.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_is_there_once() {
        let mut names = NAMES.to_vec();
        assert!(names.contains(&"O_RDONLY") && names.contains(&"defaultCoreCipherList"));
        let n = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!((names.len(), n > 200), (n, true));
    }
}
