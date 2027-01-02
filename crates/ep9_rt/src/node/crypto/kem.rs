// Ported for ep9 from Node.js lib/internal/crypto/kem.js (v24.22.1).

//! `encapsulate` and `decapsulate`.

use std::sync::Arc;

use ep9_crypto::kem;
use ep9_crypto::key::KeyData;
use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::Item;
use super::args::{Fail, bytes};
use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork};
use super::keys::{self, Use};
use crate::node::buffer;

/// `text`: the message for a failure.
pub(super) fn encapsulate_work(key: Arc<KeyData>, text: &'static str) -> JobWork {
    Box::new(move || match kem::encapsulate(&key) {
        Some((secret, text)) => Ok(JobValue::Two(secret, text)),
        None => Err(Fail::failed(text)),
    })
}

pub(super) fn decapsulate_work(key: Arc<KeyData>, sealed: Vec<u8>, text: &'static str) -> JobWork {
    Box::new(move || match kem::decapsulate(&key, &sealed) {
        Some(secret) => Ok(JobValue::Hidden(secret)),
        None => Err(Fail::failed(text)),
    })
}

fn give<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    match out {
        JobValue::Two(secret, text) => {
            let o = cx.new_object();
            for (name, bytes) in [("sharedKey", &secret[..]), ("ciphertext", &text)] {
                let v = buffer::new_buffer(cx, k, bytes)?;
                calls::add(cx, o, name, v)?;
            }
            Ok(o.into())
        }
        JobValue::Hidden(bytes) => buffer::new_buffer(cx, k, &bytes),
        _ => Ok(Local::undefined()),
    }
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, |cx, out| give(cx, data, out))
}

fn run<'s, const OPENS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let callback = args.get(if OPENS { 2 } else { 1 });
    if !callback.is_undefined() {
        checks::function(cx, callback, "callback")?;
    }
    let has_callback = cx.to_boolean(callback);
    let usage = match OPENS {
        true => Use::ConsumePrivate,
        false => Use::ConsumePublic,
    };
    let input = keys::input(cx, data, args.get(0), usage, "key")?;
    let text = match (has_callback, OPENS) {
        (true, _) => "Deriving bits failed",
        (_, true) => "Failed to perform decapsulation",
        _ => "Failed to perform encapsulation",
    };
    let work = if OPENS {
        let sealed = bytes(cx, args.get(1), "ciphertext", Local::undefined())?;
        decapsulate_work(input.load(cx, true)?, sealed, text)
    } else {
        encapsulate_work(input.load(cx, false)?, text)
    };
    let v = if has_callback {
        let name = "DERIVEBITSREQUEST";
        jobs::begin(cx, data, name, Cost::Short, work, finish, &[callback])?;
        Local::undefined()
    } else {
        let out = jobs::now(cx, work())?;
        give(cx, data, out)?
    };
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 2] = [
    ("encapsulate", 2, run::<false>),
    ("decapsulate", 3, run::<true>),
];
