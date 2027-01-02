//! What `node:tls` takes from this module: the objects of certificates and the errors of the library.

use ep9_crypto::error::OsslError;
use ep9_crypto::x509::Cert;
use ep9_vm::{Cx, JsObject, JsResult, Local, Throw};

use super::{args, calls, data_of_realm, x509};

/// An `X509Certificate`.
#[expect(dead_code, reason = "node:tls calls it")]
pub(in crate::node) fn x509_object<'s>(
    cx: &mut Cx<'s>,
    cert: &Cert,
) -> JsResult<Local<'s, JsObject>> {
    let data = data_of_realm(cx)?;
    x509::object(cx, data, Local::undefined(), cert.clone())
}

/// The object of `tlsSocket.getPeerCertificate(detailed)` for the chain that the peer sent, its own certificate first:
/// undefined if there is none. With `detailed` each one has its issuer as `issuerCertificate`, and the last one, if it
/// signed itself, has itself.
#[expect(dead_code, reason = "node:tls calls it")]
pub(in crate::node) fn legacy_cert<'s>(
    cx: &mut Cx<'s>,
    chain: &[Cert],
    detailed: bool,
) -> JsResult<Local<'s>> {
    let data = data_of_realm(cx)?;
    let Some((first, rest)) = chain.split_first() else {
        return Ok(Local::undefined());
    };
    let leaf = x509::legacy(cx, data, first)?;
    if !detailed {
        return Ok(leaf.into());
    }
    let (mut object, mut cert) = (leaf, first);
    for next in rest {
        if !cert.is_issued_by(next) || cert.same(next) {
            break;
        }
        let issuer = x509::legacy(cx, data, next)?;
        calls::add(cx, object, "issuerCertificate", issuer.into())?;
        (object, cert) = (issuer, next);
    }
    if cert.is_self_signed() {
        calls::add(cx, object, "issuerCertificate", object.into())?;
    }
    Ok(leaf.into())
}

/// The error of node for an error of the library.
#[expect(dead_code, reason = "node:tls calls it")]
pub(in crate::node) fn ossl_error<'s>(cx: &mut Cx<'s>, e: &OsslError) -> Throw {
    args::ossl(cx, e, "")
}
