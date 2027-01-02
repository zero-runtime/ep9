//! The verifiers that we give to rustls. They check the signatures of the handshake and say "good" to each chain: as in
//! node, whose verify callback always says 1, the host looks at the chain after the handshake (`pki::verify`).

use std::sync::{Arc, LazyLock};

use rustls::client::ResolvesClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, DigitallySignedStruct, DistinguishedName, Error, PeerMisbehaved,
    SignatureScheme,
};

use crate::{current, der};

static ALGORITHMS: LazyLock<WebPkiSupportedAlgorithms> =
    LazyLock::new(|| default_provider().signature_verification_algorithms);

/// The schemes that we take: those of `sigalgs`, or all.
fn supported() -> Vec<SignatureScheme> {
    let all = ALGORITHMS.supported_schemes();
    current::with(|n| match &n.schemes {
        Some(wanted) => wanted
            .iter()
            .copied()
            .filter(|s| all.contains(s))
            .collect::<Vec<SignatureScheme>>(),
        None => all,
    })
}

/// Checks a signature of the handshake with the key of `cert`. webpki's own way reads the whole certificate and refuses
/// one of version 1; the key is all that is needed here.
fn check(
    message: &[u8],
    cert: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
    is_13: bool,
) -> Result<HandshakeSignatureValid, Error> {
    let unwanted = || Error::from(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme);
    let is_known_13 = matches!(
        dss.scheme,
        SignatureScheme::ECDSA_NISTP256_SHA256
            | SignatureScheme::ECDSA_NISTP384_SHA384
            | SignatureScheme::ECDSA_NISTP521_SHA512
            | SignatureScheme::RSA_PSS_SHA256
            | SignatureScheme::RSA_PSS_SHA384
            | SignatureScheme::RSA_PSS_SHA512
            | SignatureScheme::ED25519
            | SignatureScheme::ED448
            | SignatureScheme::ML_DSA_44
            | SignatureScheme::ML_DSA_65
            | SignatureScheme::ML_DSA_87
    );
    if is_13 && !is_known_13 || !supported().contains(&dss.scheme) {
        return Err(unwanted());
    }
    let (_, algorithms) = ALGORITHMS
        .mapping
        .iter()
        .find(|(s, _)| *s == dss.scheme)
        .ok_or_else(unwanted)?;
    let (id, key) = der::cert_parts(cert)
        .and_then(|c| der::spki_parts(c.spki))
        .ok_or(Error::InvalidCertificate(CertificateError::BadEncoding))?;
    // (TLS 1.3 fixes the curve with the scheme: the first entry; TLS 1.2 does not)
    let count = if is_13 { 1 } else { algorithms.len() };
    for a in algorithms.iter().take(count) {
        if a.public_key_alg_id().as_ref() == id {
            return match a.verify_signature(key, message, dss.signature()) {
                Ok(()) => Ok(HandshakeSignatureValid::assertion()),
                Err(_) => Err(Error::InvalidCertificate(CertificateError::BadSignature)),
            };
        }
    }
    Err(PeerMisbehaved::SignedKxWithWrongAlgorithm.into())
}

/// The verifier of each client.
#[derive(Debug)]
struct OfServer;

/// One value for the program: a session is resumed only with the verifier that made it.
pub(crate) fn of_server() -> Arc<dyn ServerCertVerifier> {
    static ONE: LazyLock<Arc<OfServer>> = LazyLock::new(|| Arc::new(OfServer));
    ONE.clone()
}

impl ServerCertVerifier for OfServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if !ocsp_response.is_empty() {
            current::with(|n| n.ocsp = Some(ocsp_response.to_vec()));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check(message, cert, dss, false)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check(message, cert, dss, true)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        supported()
    }
}

/// The verifier of a server that asks its clients for a certificate.
#[derive(Debug)]
pub(crate) struct OfClient {
    /// `rejectUnauthorized`: a client with no certificate fails in the handshake.
    pub is_needed: bool,
    /// The names of the authorities, for the client's choice.
    pub names: Arc<[DistinguishedName]>,
}

impl ClientCertVerifier for OfClient {
    fn client_auth_mandatory(&self) -> bool {
        self.is_needed
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &self.names
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check(message, cert, dss, false)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        check(message, cert, dss, true)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        supported()
    }
}

/// The certificate of a client, out of the notes of the connection.
#[derive(Debug)]
struct Own;

/// One value for the program, as [`of_server`].
pub(crate) fn own_certs() -> Arc<dyn ResolvesClientCert> {
    static ONE: LazyLock<Arc<Own>> = LazyLock::new(|| Arc::new(Own));
    ONE.clone()
}

impl ResolvesClientCert for Own {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        // (OpenSSL sends the certificate that it has, also if its issuer is not in the list of the server)
        current::with(|n| {
            n.identities
                .iter()
                .find(|k| k.key.choose_scheme(sigschemes).is_some())
                .cloned()
        })
    }

    fn has_certs(&self) -> bool {
        true
    }
}
