//! What `node:tls` takes from this module: the objects of certificates and the errors of the library.

use ep9_crypto::error::OsslError;
use ep9_crypto::x509::Cert;
use ep9_vm::{Cx, JsResult, Local, Throw};

use super::{args, calls, data_of_realm, x509};

/// The `X509Certificate` of the first one of `chain`: undefined if there is none. Each one has the next as its
/// `issuerCertificate` (node: `X509Certificate::NewWithIssuers`).
pub(in crate::node) fn x509_object<'s>(cx: &mut Cx<'s>, chain: &[Cert]) -> JsResult<Local<'s>> {
    let data = data_of_realm(cx)?;
    let mut last = Local::undefined();
    for cert in chain.iter().rev() {
        last = x509::with_issuer(cx, data, cert.clone(), last)?.into();
    }
    Ok(last)
}

pub(in crate::node) use super::x509::info_object;

/// The object of `tlsSocket.getPeerCertificate(detailed)` for the chain that the peer sent, its own certificate first:
/// undefined if there is none. With `detailed` each one has its issuer as `issuerCertificate`, and the last one, if it
/// signed itself, has itself.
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
pub(in crate::node) fn ossl_error<'s>(cx: &mut Cx<'s>, e: &OsslError) -> Throw {
    args::ossl(cx, e, "")
}
