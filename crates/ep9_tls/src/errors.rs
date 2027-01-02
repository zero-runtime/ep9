//! An error of a connection in the form of node built with BoringSSL: a code, a reason, a library.
//!
//! The reasons are the names of BoringSSL (`SSL_R_..`), which are those of OpenSSL with `_` for a space; the code is
//! `ERR_SSL_` and the reason in both (`src/crypto/crypto_tls.cc` of node).

use std::fmt::Write as _;

use rustls::{AlertDescription, Error, InvalidMessage, PeerIncompatible, PeerMisbehaved};

/// An error of a TLS connection or of a context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TlsError {
    /// `err.code`.
    pub code: String,
    /// `err.reason`.
    pub reason: String,
    /// The alert that the peer sent, if this is one.
    pub alert: Option<u8>,
}

/// `err.library` of each error of TLS.
pub const LIBRARY: &str = "SSL routines";
/// `err.function` of each error of TLS.
pub const FUNCTION: &str = "OPENSSL_internal";

impl TlsError {
    /// The error with the reason `reason`, a name of BoringSSL.
    pub fn of(reason: &str) -> TlsError {
        TlsError {
            code: format!("ERR_SSL_{reason}"),
            reason: reason.to_owned(),
            alert: None,
        }
    }

    /// The text of `err.message`: as `ERR_error_string_n` of BoringSSL.
    pub fn message(&self) -> String {
        let mut text = String::from("error:");
        let _ = write!(text, "{:08x}", 16 << 24 | number(&self.reason, self.alert));
        let _ = write!(text, ":{LIBRARY}:{FUNCTION}:{}", self.reason);
        text
    }

    /// The error for an alert of the peer.
    pub(crate) fn alert(alert: AlertDescription) -> TlsError {
        let n = u8::from(alert);
        let reason = match n {
            10 => "SSLV3_ALERT_UNEXPECTED_MESSAGE",
            20 => "SSLV3_ALERT_BAD_RECORD_MAC",
            21 => "TLSV1_ALERT_DECRYPTION_FAILED",
            22 => "TLSV1_ALERT_RECORD_OVERFLOW",
            30 => "SSLV3_ALERT_DECOMPRESSION_FAILURE",
            40 => "SSLV3_ALERT_HANDSHAKE_FAILURE",
            41 => "SSLV3_ALERT_NO_CERTIFICATE",
            42 => "SSLV3_ALERT_BAD_CERTIFICATE",
            43 => "SSLV3_ALERT_UNSUPPORTED_CERTIFICATE",
            44 => "SSLV3_ALERT_CERTIFICATE_REVOKED",
            45 => "SSLV3_ALERT_CERTIFICATE_EXPIRED",
            46 => "SSLV3_ALERT_CERTIFICATE_UNKNOWN",
            47 => "SSLV3_ALERT_ILLEGAL_PARAMETER",
            48 => "TLSV1_ALERT_UNKNOWN_CA",
            49 => "TLSV1_ALERT_ACCESS_DENIED",
            50 => "TLSV1_ALERT_DECODE_ERROR",
            51 => "TLSV1_ALERT_DECRYPT_ERROR",
            60 => "TLSV1_ALERT_EXPORT_RESTRICTION",
            70 => "TLSV1_ALERT_PROTOCOL_VERSION",
            71 => "TLSV1_ALERT_INSUFFICIENT_SECURITY",
            80 => "TLSV1_ALERT_INTERNAL_ERROR",
            86 => "TLSV1_ALERT_INAPPROPRIATE_FALLBACK",
            90 => "TLSV1_ALERT_USER_CANCELLED",
            100 => "TLSV1_ALERT_NO_RENEGOTIATION",
            110 => "TLSV1_ALERT_UNSUPPORTED_EXTENSION",
            111 => "TLSV1_ALERT_CERTIFICATE_UNOBTAINABLE",
            112 => "TLSV1_ALERT_UNRECOGNIZED_NAME",
            113 => "TLSV1_ALERT_BAD_CERTIFICATE_STATUS_RESPONSE",
            114 => "TLSV1_ALERT_BAD_CERTIFICATE_HASH_VALUE",
            115 => "TLSV1_ALERT_UNKNOWN_PSK_IDENTITY",
            116 => "TLSV1_ALERT_CERTIFICATE_REQUIRED",
            120 => "TLSV1_ALERT_NO_APPLICATION_PROTOCOL",
            _ => "UNKNOWN_ALERT_TYPE",
        };
        TlsError {
            alert: Some(n),
            ..TlsError::of(reason)
        }
    }

    /// The error of BoringSSL for an error of rustls.
    pub(crate) fn from_rustls(e: &Error) -> TlsError {
        use PeerIncompatible as Inc;
        use PeerMisbehaved as Mis;
        let reason =
            match e {
                Error::AlertReceived(alert) => return TlsError::alert(*alert),
                Error::NoCertificatesPresented => "PEER_DID_NOT_RETURN_A_CERTIFICATE",
                Error::NoApplicationProtocol => "NO_APPLICATION_PROTOCOL",
                Error::DecryptError => "DECRYPTION_FAILED_OR_BAD_RECORD_MAC",
                Error::PeerSentOversizedRecord => "ENCRYPTED_LENGTH_TOO_LONG",
                Error::InappropriateMessage { .. }
                | Error::InappropriateHandshakeMessage { .. } => "UNEXPECTED_MESSAGE",
                Error::InvalidMessage(m) => match m {
                    InvalidMessage::InvalidContentType | InvalidMessage::UnknownProtocolVersion => {
                        "WRONG_VERSION_NUMBER"
                    }
                    InvalidMessage::MessageTooLarge => "ENCRYPTED_LENGTH_TOO_LONG",
                    InvalidMessage::CertificatePayloadTooLarge
                    | InvalidMessage::HandshakePayloadTooLarge => "EXCESSIVE_MESSAGE_SIZE",
                    InvalidMessage::DuplicateExtension(_) => "DUPLICATE_EXTENSION",
                    InvalidMessage::NoSignatureSchemes => "NO_COMMON_SIGNATURE_ALGORITHMS",
                    InvalidMessage::UnexpectedMessage(_) => "UNEXPECTED_MESSAGE",
                    _ => "DECODE_ERROR",
                },
                Error::PeerIncompatible(why) => match why {
                    Inc::NoCipherSuitesInCommon => "NO_SHARED_CIPHER",
                    Inc::NoKxGroupsInCommon
                    | Inc::NamedGroupsExtensionRequired
                    | Inc::NoEcPointFormatsInCommon
                    | Inc::EcPointsExtensionRequired => "NO_SHARED_GROUP",
                    Inc::NoSignatureSchemesInCommon
                    | Inc::NoCertificateRequestSignatureSchemesInCommon
                    | Inc::SignatureAlgorithmsExtensionRequired => "NO_COMMON_SIGNATURE_ALGORITHMS",
                    Inc::KeyShareExtensionRequired => "MISSING_KEY_SHARE",
                    Inc::ExtendedMasterSecretExtensionRequired => {
                        "RESUMED_EMS_SESSION_WITHOUT_EMS_EXTENSION"
                    }
                    _ => "UNSUPPORTED_PROTOCOL",
                },
                Error::PeerMisbehaved(why) => match why {
                    Mis::SelectedUnofferedApplicationProtocol => "INVALID_ALPN_PROTOCOL",
                    Mis::SelectedUnofferedCipherSuite
                    | Mis::SelectedUnusableCipherSuiteForVersion
                    | Mis::SelectedDifferentCipherSuiteAfterRetry => "WRONG_CIPHER_RETURNED",
                    Mis::SignedHandshakeWithUnadvertisedSigScheme
                    | Mis::SignedKxWithWrongAlgorithm => "WRONG_SIGNATURE_TYPE",
                    Mis::AttemptedDowngradeToTls12WhenTls13IsSupported => "TLS13_DOWNGRADE",
                    Mis::TooManyEmptyFragments => "TOO_MANY_EMPTY_FRAGMENTS",
                    Mis::TooManyKeyUpdateRequests => "TOO_MANY_KEY_UPDATES",
                    Mis::TooManyWarningAlertsReceived => "TOO_MANY_WARNING_ALERTS",
                    Mis::IncorrectBinder => "DIGEST_CHECK_FAILED",
                    Mis::TooManyRenegotiationRequests => "NO_RENEGOTIATION",
                    _ => "UNEXPECTED_MESSAGE",
                },
                Error::InvalidCertificate(why) => match why {
                    rustls::CertificateError::BadSignature => "BAD_SIGNATURE",
                    _ => "CERTIFICATE_VERIFY_FAILED",
                },
                Error::InconsistentKeys(_) => "CERTIFICATE_AND_PRIVATE_KEY_MISMATCH",
                _ => "INTERNAL_ERROR",
            };
        TlsError::of(reason)
    }
}

/// The number of a reason in `ssl.h` of aws-lc, which has those of BoringSSL: 1000 and the alert for one of the peer.
fn number(reason: &str, alert: Option<u8>) -> u32 {
    if let Some(alert) = alert {
        return 1000 + u32::from(alert);
    }
    match reason {
        "BAD_SIGNATURE" => 114,
        "CERTIFICATE_AND_PRIVATE_KEY_MISMATCH" => 274,
        "CERTIFICATE_VERIFY_FAILED" => 125,
        "DECODE_ERROR" => 137,
        "DECRYPTION_FAILED_OR_BAD_RECORD_MAC" => 139,
        "DIGEST_CHECK_FAILED" => 142,
        "DUPLICATE_EXTENSION" => 257,
        "ENCRYPTED_LENGTH_TOO_LONG" => 146,
        "EXCESSIVE_MESSAGE_SIZE" => 150,
        "HTTPS_PROXY_REQUEST" => 155,
        "HTTP_REQUEST" => 156,
        "INAPPROPRIATE_FALLBACK" => 157,
        "INVALID_ALPN_PROTOCOL" => 259,
        "INVALID_ALPN_PROTOCOL_LIST" => 315,
        "INVALID_COMMAND" => 158,
        "MISSING_KEY_SHARE" => 258,
        "NO_APPLICATION_PROTOCOL" => 307,
        "NO_CERTIFICATE_SET" => 174,
        "NO_CIPHER_MATCH" => 177,
        "NO_COMMON_SIGNATURE_ALGORITHMS" => 253,
        "NO_RENEGOTIATION" => 182,
        "NO_SHARED_CIPHER" => 184,
        "NO_SHARED_GROUP" => 266,
        "PEER_DID_NOT_RETURN_A_CERTIFICATE" => 192,
        "RESUMED_EMS_SESSION_WITHOUT_EMS_EXTENSION" => 204,
        "TLS13_DOWNGRADE" => 297,
        "TOO_MANY_EMPTY_FRAGMENTS" => 219,
        "TOO_MANY_KEY_UPDATES" => 260,
        "TOO_MANY_WARNING_ALERTS" => 220,
        "UNEXPECTED_MESSAGE" => 223,
        "UNKNOWN_ALERT_TYPE" => 227,
        "UNSUPPORTED_PROTOCOL" => 240,
        "WRONG_CIPHER_RETURNED" => 242,
        "WRONG_SIGNATURE_TYPE" => 245,
        "WRONG_VERSION_NUMBER" => 247,
        // (`ERR_R_INTERNAL_ERROR`)
        _ => 68,
    }
}
