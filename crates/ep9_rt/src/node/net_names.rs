//! The names of `node:https`, `node:http2` and `node:tls`, from the sources of node v24.22.1 (MIT). No body is built: a
//! call throws an error with the name of the function. A program that only imports them starts.
//!
//! ```text
//!  make(id) ─► a record: K, the name of the module, then the value of each name that is no function
//!           ─► a table of host functions (`ep9_vm::HostTable`), which takes its names from the list
//! ```
//!
//! Real: the constants. A name with a capital is a class that throws at `new`. Each list is one text, read at the
//! first use: a table of pointers costs time at each start of the program.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::sync::OnceLock;

use ep9_vm::{Args, Cx, ErrorKind, HostTable, HostTableFn, JsObject, JsResult, Local};

use super::coded_error;
use super::crypto::calls::{self, own_name};
use super::crypto::data::Data;
use super::crypto::lists::words;
use super::crypto::webcrypto::no_call;

/// The modules, in the order of [`LISTS`].
const MODULES: [&str; 3] = ["https", "http2", "tls"];

/// The names that a program can import from each module: made at the first use of the module.
static LISTS: [OnceLock<Box<[&str]>>; 3] = [const { OnceLock::new() }; 3];

/// [`LISTS`] as they are written.
const NAMES: [&str; 3] = [HTTPS, HTTP2, TLS];

const HTTPS: &str = "Agent Server createServer get request";
const HTTP2: &str = "connect createServer createSecureServer getDefaultSettings getPackedSettings \
     getUnpackedSettings performServerHandshake sensitiveHeaders Http2ServerRequest \
     Http2ServerResponse";
const TLS: &str = "CLIENT_RENEG_LIMIT CLIENT_RENEG_WINDOW DEFAULT_ECDH_CURVE DEFAULT_MIN_VERSION \
     DEFAULT_MAX_VERSION getCiphers getCertificateCompressionAlgorithms getCACertificates \
     setDefaultCACertificates convertALPNProtocols checkServerIdentity createSecureContext \
     SecureContext TLSSocket Server createServer connect";

/// The place of the module `id` in [`MODULES`].
fn place_of(id: &str) -> Option<usize> {
    let name = id.strip_prefix("node:")?;
    MODULES.iter().position(|m| *m == name)
}

/// The names of the module `id` that a program can import, or `None` for another module.
pub(super) fn names(id: &str) -> Option<&'static [&'static str]> {
    let i = place_of(id)?;
    let (made, list) = (LISTS.get(i)?, NAMES.get(i)?);
    Some(made.get_or_init(|| words(list).collect::<Box<[&str]>>()))
}

/// The items of a record; the values of the names come after them, by the place of the name.
const KEEP: u64 = 0;
/// The name of the module in an error text.
const MODULE: u64 = 1;
const VALUES: u64 = 2;

/// Makes the exports of the module `id` with the names `names`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: &str,
    names: &[&'static str],
) -> JsResult<Local<'s>> {
    let tables: [HostTableFn; 3] = [https, http2, tls];
    let place = place_of(id);
    let (Some(module), Some(table)) = (
        place.and_then(|i| MODULES.get(i)),
        place.and_then(|i| tables.get(i)),
    ) else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: no list of names for this module",
        ));
    };
    let exports = build(cx, k, module, module, &mut names.iter().copied(), *table)?;
    Ok(exports.into())
}

/// An object with the members of `table`, whose names are `names` of `module`. `label` is the module in an
/// error text.
fn build<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    label: &str,
    module: &str,
    names: &mut dyn Iterator<Item = &'static str>,
    table: HostTableFn,
) -> JsResult<Local<'s, JsObject>> {
    let data = Data::new::<{ VALUES as usize }>(cx);
    data.put(cx, KEEP, k)?;
    let label = calls::text(cx, label)?;
    data.put(cx, MODULE, label)?;
    for (i, name) in (VALUES..).zip(names) {
        if kind_of(name) == Kind::Item {
            let v = match class_of(module, name) {
                Some(class) => cx.new_host_class(class, data.value(), None)?.into(),
                None => value_of(cx, module, name)?,
            };
            data.put(cx, i, v)?;
        }
    }
    let o = cx.new_object();
    cx.define_host_members(o, table, data.value())?;
    Ok(o)
}

// ---- the tables ------------------------------------------------------------------------------------

/// What a name is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A function that throws.
    Function,
    /// A class that throws or a value: an item of the record.
    Item,
}

fn kind_of(name: &str) -> Kind {
    match name {
        "sensitiveHeaders" => Kind::Item,
        // (`Agent`)
        _ if name.starts_with(|c: char| c.is_ascii_uppercase()) => Kind::Item,
        _ => Kind::Function,
    }
}

/// The members with the names `names` of the module `file`.
fn members(t: &mut HostTable, file: &'static str, names: &mut dyn Iterator<Item = &'static str>) {
    t.file(file);
    for (i, name) in (VALUES as u32..).zip(names) {
        match kind_of(name) {
            Kind::Function => t.method(name, 0, no_function).constructs(),
            Kind::Item => t.item(name, i),
        }
        .enumerable();
    }
}

fn https(t: &mut HostTable) {
    members(t, "node:https", &mut words(HTTPS));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn http2(t: &mut HostTable) {
    members(t, "node:http2", &mut words(HTTP2));
    t.getter("constants", no_constants).named("get");
}

fn tls(t: &mut HostTable) {
    members(t, "node:tls", &mut words(TLS));
    t.getter("rootCertificates", no_certificates).named("get");
    t.getter("DEFAULT_CIPHERS", no_ciphers).named("get");
}

/// The table of each class: a table has its own function, whose address names it.
macro_rules! classes {
    ($($module:literal $file:literal: $($class:literal)*;)*) => {
        fn class_of(module: &str, name: &str) -> Option<HostTableFn> {
            Some(match (module, name) {
                $($(($module, $class) => |t| {
                    t.file($file);
                    t.class($class, 0, no_class);
                },)*)*
                _ => return None,
            })
        }

        /// Each class with its module.
        #[cfg(test)]
        const CLASSES: &[(&str, &str)] = &[$($(($module, $class),)*)*];
    };
}

classes! {
    "https" "node:https": "Agent" "Server";
    "http2" "node:http2": "Http2ServerRequest" "Http2ServerResponse";
    "tls" "node:tls": "SecureContext" "TLSSocket" "Server";
}

// ---- the values -------------------------------------------------------------------------------------

/// The value of the name `name` of `module`, which is no function and no class.
fn value_of<'s>(cx: &mut Cx<'s>, module: &str, name: &str) -> JsResult<Local<'s>> {
    let text = match (module, name) {
        ("http2", "sensitiveHeaders") => {
            let text = calls::text(cx, name)?;
            return Ok(cx.new_symbol(text)?.into());
        }
        ("tls", "CLIENT_RENEG_LIMIT") => return Ok(Local::int32(3)),
        ("tls", "CLIENT_RENEG_WINDOW") => return Ok(Local::int32(600)),
        ("tls", "DEFAULT_ECDH_CURVE") => "auto",
        ("tls", "DEFAULT_MIN_VERSION") => "TLSv1.2",
        ("tls", "DEFAULT_MAX_VERSION") => "TLSv1.3",
        _ => {
            return Err(calls::type_error(
                cx,
                "ep9_rt: a name of a module with no value",
            ));
        }
    };
    calls::text(cx, text)
}

// ---- what is not built ------------------------------------------------------------------------------

/// `throw new ERR_METHOD_NOT_IMPLEMENTED(..)` for the name `name` of the module of `data`.
fn missing<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    before: &str,
    name: &str,
    after: &str,
) -> JsResult<Local<'s>> {
    let module = data.item(cx, MODULE);
    let module = cx.to_rust_string(module)?;
    let text = format!("ep9 has no {before}{module}.{name}{after} yet");
    let code = "ERR_METHOD_NOT_IMPLEMENTED";
    Err(coded_error(cx, ErrorKind::Error, &text, code))
}

fn no_function<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, name) = (Data::of(cx, &args)?, own_name(cx, &args)?);
    missing(cx, data, "", &name, "()")
}

fn no_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(no_call(cx, &args));
    }
    let (data, name) = (Data::of(cx, &args)?, own_name(cx, &args)?);
    missing(cx, data, "class ", &name, "")
}

/// A getter for a value with work behind it: no named export, and not enumerable (node: it is), so a copy of
/// the module does not read it.
macro_rules! no_value {
    ($($f:ident $name:literal;)*) => {$(
        fn $f<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let data = Data::of(cx, &args)?;
            missing(cx, data, "", $name, "")
        }
    )*};
}

no_value! {
    no_global_agent "globalAgent";
    no_constants "constants";
    no_certificates "rootCertificates";
    no_ciphers "DEFAULT_CIPHERS";
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Each class of the macro is a name of its module, and each name with a capital that has no class has a
    /// value ([`value_of`] knows it).
    #[test]
    fn each_name_has_a_kind() {
        for (module, class) in CLASSES {
            let names = names(&format!("node:{module}")).unwrap();
            assert!(names.contains(class) && kind_of(class) == Kind::Item);
        }
        let mut values: Vec<String> = Vec::new();
        for module in MODULES {
            for name in names(&format!("node:{module}")).unwrap() {
                let is_item = kind_of(name) == Kind::Item;
                if is_item && class_of(module, name).is_none() {
                    values.push(format!("{module}.{name}"));
                }
            }
        }
        assert_eq!(
            values.join(" "),
            "http2.sensitiveHeaders tls.CLIENT_RENEG_LIMIT tls.CLIENT_RENEG_WINDOW tls.DEFAULT_ECDH_CURVE \
             tls.DEFAULT_MIN_VERSION tls.DEFAULT_MAX_VERSION"
        );
        assert!(names("node:dgram").is_none() && names("https").is_none());
    }
}
