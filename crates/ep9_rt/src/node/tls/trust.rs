// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/tls.js and src/crypto/crypto_context.cc (v24.22.1).

//! The certificates that a context with no `ca` trusts, and the functions of `node:tls` that show them.
//!
//! | List | What |
//! |---|---|
//! | bundled | node's own list (`ep9_tls::bundled`) |
//! | system | what the system trusts; in the default list with `NODE_USE_SYSTEM_CA=1` |
//! | extra | the file of `NODE_EXTRA_CA_CERTS` |
//! | default | bundled, system and extra, or what `setDefaultCACertificates` set |
//!
//! The store of the default list takes some milliseconds: it is made at the first check of a certificate, one for
//! all threads.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ep9_tls::pki::{self, Cert, Store};
use ep9_vm::{Args, Cx, JsResult, Local};

use super::super::crypto::seam;
use super::super::errors::{self, Code, validate};
use super::{It, Rec, bytes_of, length, list_of, methods, nth, rt, warn};
use crate::state::Shared;

methods! {
    root_certificates => root_certificates_steps;
    get_certificates => get_certificates_steps;
    set_default => set_default_steps;
}

/// What the file of `NODE_EXTRA_CA_CERTS` gave.
#[derive(Default)]
struct Extra {
    certs: Vec<Cert>,
    /// The name of the file and why it gave nothing, or not all.
    failed: Option<(String, String)>,
}

fn extra() -> &'static Extra {
    static MADE: OnceLock<Extra> = OnceLock::new();
    MADE.get_or_init(|| {
        let Some(file) = std::env::var_os("NODE_EXTRA_CA_CERTS").filter(|f| !f.is_empty()) else {
            return Extra::default();
        };
        let (certs, why) = match std::fs::read(&file) {
            Ok(text) => {
                let (certs, e) = pki::roots_from_pem(&text);
                (certs, e.map(|e| e.message))
            }
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        let failed = why.map(|why| (file.to_string_lossy().into_owned(), why));
        Extra { certs, failed }
    })
}

/// The certificates of the system.
fn system() -> &'static [Cert] {
    static MADE: OnceLock<Vec<Cert>> = OnceLock::new();
    MADE.get_or_init(|| {
        let (all, _) = ep9_tls::system_certs();
        let all = all.iter().filter_map(|der| Cert::from_der(der).ok());
        all.collect::<Vec<Cert>>()
    })
}

/// Which root certificates a runtime trusts when no `ca` option or `setDefaultCACertificates` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaMode {
    /// Bundled Mozilla CAs + `NODE_EXTRA_CA_CERTS`.
    Bundled,
    /// Bundled Mozilla CAs + system CAs + `NODE_EXTRA_CA_CERTS` (`--use-system-ca` / `NODE_USE_SYSTEM_CA=1`).
    System,
    /// OpenSSL CA store (`SSL_CERT_FILE`/`SSL_CERT_DIR`, or system store) + `NODE_EXTRA_CA_CERTS` (`--use-openssl-ca`).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "wired from CLI flags in node-child")
    )]
    OpenSsl,
}

/// The trust mode of `rt`.
pub(crate) fn ca_mode(_rt: &Shared) -> CaMode {
    if std::env::var_os("NODE_USE_SYSTEM_CA").is_some_and(|v| v == "1") {
        CaMode::System
    } else {
        CaMode::Bundled
    }
}

fn store_for(mode: CaMode) -> Arc<Store> {
    match mode {
        CaMode::Bundled => {
            static BUNDLED_EXTRA: OnceLock<Arc<Store>> = OnceLock::new();
            Arc::clone(BUNDLED_EXTRA.get_or_init(|| {
                let mut store = Store::new();
                for der in ep9_tls::bundled() {
                    if let Ok(c) = Cert::from_der(der) {
                        store.add(&c);
                    }
                }
                for c in &extra().certs {
                    store.add(c);
                }
                Arc::new(store)
            }))
        }
        CaMode::System => {
            static BUNDLED_SYSTEM_EXTRA: OnceLock<Arc<Store>> = OnceLock::new();
            Arc::clone(BUNDLED_SYSTEM_EXTRA.get_or_init(|| {
                let mut store = Store::new();
                for der in ep9_tls::bundled() {
                    if let Ok(c) = Cert::from_der(der) {
                        store.add(&c);
                    }
                }
                for c in system().iter().chain(&extra().certs) {
                    store.add(c);
                }
                Arc::new(store)
            }))
        }
        CaMode::OpenSsl => {
            // As in Node, `--use-openssl-ca` skips bundled certs and loads OpenSSL paths (+ extra) fresh.
            let mut store = Store::new();
            for der in ep9_tls::openssl_certs() {
                if let Ok(c) = Cert::from_der(&der) {
                    store.add(&c);
                }
            }
            for c in &extra().certs {
                store.add(c);
            }
            Arc::new(store)
        }
    }
}

/// The store of the certificates that count with no `ca`.
pub(super) fn default_store(rt: &Shared) -> Arc<Store> {
    if let Some((_, store)) = &*rt.tls.own_roots.borrow() {
        return Arc::clone(store);
    }
    store_for(ca_mode(rt))
}

/// Says once for a process that the file of `NODE_EXTRA_CA_CERTS` could not be read, when the first program loads the module.
pub(super) fn tell_failed<'s>(cx: &mut Cx<'s>, t: Rec<'s>) -> JsResult<()> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if let Some((file, why)) = &extra().failed
        && !TOLD.swap(true, Ordering::Relaxed)
    {
        let line = format!("Ignoring extra certs from `{file}`, load failed: {why}");
        warn(cx, t, &line, &[])?;
    }
    Ok(())
}

// ---- the lists --------------------------------------------------------------------------------------------------

fn pem(c: &Cert) -> String {
    let mut text = ep9_tls::to_pem(c.der(), 64);
    text.push('\n');
    text
}

/// The list at `i`, made by `make` at its first use and frozen.
fn cached<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    i: It,
    make: impl FnOnce() -> Vec<String>,
) -> JsResult<Local<'s>> {
    let v = t.item(cx, i);
    if v.is_object() {
        return Ok(v);
    }
    let made = list_of(cx, make())?;
    if let Some(list) = made.as_array() {
        super::super::module::freeze_array(cx, list)?;
    }
    t.put(cx, i, made)?;
    Ok(made)
}

fn bundled() -> Vec<String> {
    ep9_tls::bundled()
        .map(|der| ep9_tls::to_pem(der, 72))
        .collect::<Vec<String>>()
}

fn pems(certs: &[Cert]) -> Vec<String> {
    certs.iter().map(pem).collect::<Vec<String>>()
}

fn root_certificates_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    cached(cx, t, It::Bundled, bundled)
}

/// `getCACertificates(type)`.
fn get_certificates_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let kind = args.get(0);
    let name = if kind.is_undefined() {
        "default".to_owned()
    } else {
        validate::string(cx, kind, "type".into())?;
        cx.to_rust_string(kind)?
    };
    match name.as_str() {
        "bundled" => cached(cx, t, It::Bundled, bundled),
        "system" => cached(cx, t, It::System, || pems(system())),
        "extra" => cached(cx, t, It::Extra, || pems(&extra().certs)),
        "default" => {
            let rt = rt(cx)?;
            let own = rt
                .tls
                .own_roots
                .borrow()
                .as_ref()
                .map(|(certs, _)| pems(certs));
            let mode = ca_mode(&rt);
            cached(cx, t, It::Default, || {
                own.unwrap_or_else(|| match mode {
                    CaMode::Bundled => [bundled(), pems(&extra().certs)].concat(),
                    CaMode::System => [bundled(), pems(system()), pems(&extra().certs)].concat(),
                    CaMode::OpenSsl => pems(&extra().certs),
                })
            })
        }
        _ => Err(errors::invalid_arg_value(
            cx,
            &"type".into(),
            kind,
            &"is invalid".into(),
        )),
    }
}

/// `setDefaultCACertificates(certs)`.
fn set_default_steps<'s>(
    cx: &mut Cx<'s>,
    t: Rec<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let list = args.get(0);
    validate::array(cx, list, "certs".into())?;
    let mut texts: Vec<Vec<u8>> = Vec::new();
    for i in 0..length(cx, list)? {
        let one = nth(cx, list, i)?;
        let Some(bytes) = bytes_of(cx, one)? else {
            let name = format!("certs[{i}]");
            let expected = ["string", "ArrayBufferView"].map(Into::into);
            return Err(errors::invalid_arg_type(
                cx,
                &name.as_str().into(),
                &expected,
                one,
            ));
        };
        texts.push(bytes);
    }
    let mut certs: Vec<Cert> = Vec::new();
    for text in &texts {
        let (found, broken) = pki::roots_from_pem(text);
        if let Some(e) = broken {
            return Err(seam::ossl_error(cx, &e));
        }
        for c in found {
            if !certs.contains(&c) {
                certs.push(c);
            }
        }
    }
    if certs.is_empty() && !texts.is_empty() {
        let why = "No valid certificates found in the provided array";
        return Err(errors::throw_with(cx, Code::CryptoOperationFailed, &[why]));
    }
    let mut store = Store::new();
    for c in &certs {
        store.add(c);
    }
    let rt = rt(cx)?;
    rt.tls.own_roots.replace(Some((certs, Arc::new(store))));
    t.put(cx, It::Default, Local::undefined())?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_stores_are_distinct_per_ca_mode() {
        let bundled = store_for(CaMode::Bundled);
        let system = store_for(CaMode::System);
        let openssl = store_for(CaMode::OpenSsl);
        assert!(bundled.certs().len() > 100);
        assert!(system.certs().len() >= bundled.certs().len());
        // Bundled and System use separate cached stores so per-Worker mode switches never cross-contaminate.
        assert!(!Arc::ptr_eq(&bundled, &system));
        assert!(Arc::ptr_eq(&bundled, &store_for(CaMode::Bundled)));
        assert!(Arc::ptr_eq(&system, &store_for(CaMode::System)));
        // OpenSsl builds a distinct store without bundled certs (unless present in system/OpenSSL paths).
        assert!(!Arc::ptr_eq(&openssl, &bundled));
    }
}
