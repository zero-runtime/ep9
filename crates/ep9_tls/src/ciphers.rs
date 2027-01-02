//! Names: the cipher strings of OpenSSL (`openssl ciphers`), suites, groups and signature schemes.
//!
//! Nine suites exist here: what rustls has. A word of a cipher string that is good in OpenSSL but names none of them
//! chooses no suite; a string of such words only is no error, because TLS 1.3 can still be used (as in node, whose
//! `ciphers` does not touch the suites of TLS 1.3). With TLS 1.2 alone the handshake then fails.

use rustls::crypto::SupportedKxGroup;
use rustls::crypto::aws_lc_rs::{cipher_suite as cs, kx_group};
use rustls::{CipherSuite, NamedGroup, SignatureScheme, SupportedCipherSuite};

use crate::errors::TlsError;

/// A suite with its names.
#[derive(Clone, Copy, Debug)]
pub struct Suite {
    pub id: CipherSuite,
    /// OpenSSL's name.
    pub name: &'static str,
    /// The name of the RFC.
    pub standard: &'static str,
    /// `TLSv1.2` or `TLSv1.3`.
    pub version: &'static str,
}

const fn suite(id: CipherSuite, name: &'static str, standard: &'static str) -> Suite {
    let version = if name.len() == standard.len() {
        "TLSv1.3"
    } else {
        "TLSv1.2"
    };
    Suite {
        id,
        name,
        standard,
        version,
    }
}

/// All suites, in the order of OpenSSL's default list.
pub const SUITES: [Suite; 9] = [
    suite(
        CipherSuite::TLS13_AES_256_GCM_SHA384,
        "TLS_AES_256_GCM_SHA384",
        "TLS_AES_256_GCM_SHA384",
    ),
    suite(
        CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
        "TLS_CHACHA20_POLY1305_SHA256",
        "TLS_CHACHA20_POLY1305_SHA256",
    ),
    suite(
        CipherSuite::TLS13_AES_128_GCM_SHA256,
        "TLS_AES_128_GCM_SHA256",
        "TLS_AES_128_GCM_SHA256",
    ),
    suite(
        CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        "ECDHE-ECDSA-AES256-GCM-SHA384",
        "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
    ),
    suite(
        CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        "ECDHE-RSA-AES256-GCM-SHA384",
        "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
    ),
    suite(
        CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        "ECDHE-ECDSA-CHACHA20-POLY1305",
        "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
    ),
    suite(
        CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
        "ECDHE-RSA-CHACHA20-POLY1305",
        "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
    ),
    suite(
        CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        "ECDHE-ECDSA-AES128-GCM-SHA256",
        "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
    ),
    suite(
        CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        "ECDHE-RSA-AES128-GCM-SHA256",
        "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
    ),
];

/// The suite with this id.
pub fn by_id(id: CipherSuite) -> Option<&'static Suite> {
    SUITES.iter().find(|s| s.id == id)
}

/// The suites of TLS 1.3, and those of TLS 1.2 that `DEFAULT` names.
pub fn default_13() -> Vec<CipherSuite> {
    SUITES
        .iter()
        .take(3)
        .map(|s| s.id)
        .collect::<Vec<CipherSuite>>()
}

/// As [`default_13`].
pub fn default_12() -> Vec<CipherSuite> {
    SUITES
        .iter()
        .skip(3)
        .map(|s| s.id)
        .collect::<Vec<CipherSuite>>()
}

/// The code of rustls for a suite.
pub(crate) fn supported(id: CipherSuite) -> Option<SupportedCipherSuite> {
    Some(match id {
        CipherSuite::TLS13_AES_256_GCM_SHA384 => cs::TLS13_AES_256_GCM_SHA384,
        CipherSuite::TLS13_CHACHA20_POLY1305_SHA256 => cs::TLS13_CHACHA20_POLY1305_SHA256,
        CipherSuite::TLS13_AES_128_GCM_SHA256 => cs::TLS13_AES_128_GCM_SHA256,
        CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384 => {
            cs::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384
        }
        CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384 => {
            cs::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384
        }
        CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256 => {
            cs::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256
        }
        CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256 => {
            cs::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256
        }
        CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256 => {
            cs::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
        }
        CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256 => {
            cs::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
        }
        _ => return None,
    })
}

/// Does `word` of a cipher string name the suite of TLS 1.2 with the OpenSSL name `name`?
fn names(word: &str, name: &str) -> bool {
    match word {
        "ALL" | "DEFAULT" | "HIGH" | "TLSv1.2" | "ECDH" | "ECDHE" | "EECDH" | "kECDHE"
        | "kEECDH" => true,
        "AESGCM" | "AES" | "FIPS" => name.contains("GCM"),
        "AES128" => name.contains("AES128"),
        "AES256" => name.contains("AES256"),
        "CHACHA20" => name.contains("CHACHA20"),
        "aRSA" => name.contains("-RSA-"),
        "aECDSA" | "ECDSA" => name.contains("-ECDSA-"),
        _ => word == name,
    }
}

/// The suites of OpenSSL 3.5 that rustls does not have: static RSA, CBC, finite fields, PSK and SRP.
const ABSENT: &str = "AES128-GCM-SHA256 AES128-SHA AES128-SHA256 AES256-GCM-SHA384 AES256-SHA AES256-SHA256 \
    DHE-PSK-AES128-CBC-SHA DHE-PSK-AES128-CBC-SHA256 DHE-PSK-AES128-GCM-SHA256 DHE-PSK-AES256-CBC-SHA \
    DHE-PSK-AES256-CBC-SHA384 DHE-PSK-AES256-GCM-SHA384 DHE-PSK-CHACHA20-POLY1305 DHE-RSA-AES128-GCM-SHA256 \
    DHE-RSA-AES128-SHA DHE-RSA-AES128-SHA256 DHE-RSA-AES256-GCM-SHA384 DHE-RSA-AES256-SHA DHE-RSA-AES256-SHA256 \
    DHE-RSA-CHACHA20-POLY1305 ECDHE-ECDSA-AES128-SHA ECDHE-ECDSA-AES128-SHA256 ECDHE-ECDSA-AES256-SHA \
    ECDHE-ECDSA-AES256-SHA384 ECDHE-PSK-AES128-CBC-SHA ECDHE-PSK-AES128-CBC-SHA256 ECDHE-PSK-AES256-CBC-SHA \
    ECDHE-PSK-AES256-CBC-SHA384 ECDHE-PSK-CHACHA20-POLY1305 ECDHE-RSA-AES128-SHA ECDHE-RSA-AES128-SHA256 \
    ECDHE-RSA-AES256-SHA ECDHE-RSA-AES256-SHA384 PSK-AES128-CBC-SHA PSK-AES128-CBC-SHA256 PSK-AES128-GCM-SHA256 \
    PSK-AES256-CBC-SHA PSK-AES256-CBC-SHA384 PSK-AES256-GCM-SHA384 PSK-CHACHA20-POLY1305 RSA-PSK-AES128-CBC-SHA \
    RSA-PSK-AES128-CBC-SHA256 RSA-PSK-AES128-GCM-SHA256 RSA-PSK-AES256-CBC-SHA RSA-PSK-AES256-CBC-SHA384 \
    RSA-PSK-AES256-GCM-SHA384 RSA-PSK-CHACHA20-POLY1305 SRP-AES-128-CBC-SHA SRP-AES-256-CBC-SHA \
    SRP-RSA-AES-128-CBC-SHA SRP-RSA-AES-256-CBC-SHA";

/// The words of OpenSSL 3.5 for groups of such suites.
const ABSENT_GROUPS: &str = "ADH AECDH AESCCM AESCCM8 ARIA ARIA128 ARIA256 ARIAGCM CAMELLIA CAMELLIA128 CAMELLIA256 \
    CBC COMPLEMENTOFALL COMPLEMENTOFDEFAULT DH DHE DSS EDH MD5 MEDIUM NULL PSK RSA SHA SHA1 SHA256 SHA384 SRP SSLv3 TLSv1 \
    TLSv1.0 aDSS aNULL aPSK aSRP eNULL kDHE kDHEPSK kECDHEPSK kEDH kPSK kRSA kRSAPSK kSRP";

/// Is `word` a good one that names none of our suites?
fn is_absent(word: &str) -> bool {
    [ABSENT, ABSENT_GROUPS]
        .iter()
        .any(|all| all.split_ascii_whitespace().any(|n| n == word))
}

/// Splits a cipher list into rules, separating both standard delimiters (`:`, `,`, ` `, `;`) and
/// attached `@...` commands (such as `DEFAULT@SECLEVEL=0` or `HIGH@STRENGTH`).
fn rules(list: &str) -> impl Iterator<Item = &str> {
    list.split([':', ',', ' ', ';'])
        .filter(|r| !r.is_empty())
        .flat_map(|mut chunk| {
            std::iter::from_fn(move || {
                if chunk.is_empty() {
                    return None;
                }
                let start = usize::from(chunk.starts_with('@'));
                match chunk.get(start..).and_then(|rest| rest.find('@')) {
                    Some(pos) => {
                        let (head, tail) = chunk.split_at(start + pos);
                        chunk = tail;
                        Some(head)
                    }
                    None => {
                        let head = chunk;
                        chunk = "";
                        Some(head)
                    }
                }
            })
        })
}

/// Does removing/banning `target` cancel an absent-suite rule `added`?
fn absent_matches(added: &str, target: &str) -> bool {
    added == target || target == "ALL" || (target == "HIGH" && added == "DEFAULT")
}

/// The suites of TLS 1.2 that an OpenSSL cipher string chooses, in its order. Empty: it names only suites that we do
/// not have.
pub fn parse(list: &str) -> Result<Vec<CipherSuite>, TlsError> {
    let all = || SUITES.iter().skip(3);
    let mut on: Vec<&Suite> = Vec::new();
    let mut killed: Vec<&str> = Vec::new();
    let mut absent_on: Vec<&str> = Vec::new();
    let mut absent_killed: Vec<&str> = Vec::new();
    for rule in rules(list) {
        if let Some(command) = rule.strip_prefix('@') {
            if command == "STRENGTH" {
                let bits = |s: &Suite| !s.name.contains("AES128");
                on.sort_by_key(|s| std::cmp::Reverse(bits(s)));
                continue;
            }
            // (see [`level`]. A higher level would be a promise that nobody keeps)
            if matches!(command, "SECLEVEL=0" | "SECLEVEL=1" | "SECLEVEL=2") {
                continue;
            }
            return Err(TlsError::of("INVALID_COMMAND"));
        }
        let (op, words) = match rule.as_bytes().first() {
            Some(b'!' | b'-' | b'+') => rule.split_at(1),
            _ => ("", rule),
        };
        let hit = |s: &Suite| words.split('+').all(|w| names(w, s.name));
        match op {
            "!" => {
                killed.extend(all().filter(|s| hit(s)).map(|s| s.name));
                on.retain(|s| !hit(s));
                if !absent_killed.contains(&words) {
                    absent_killed.push(words);
                }
                absent_on.retain(|a| !absent_matches(a, words));
            }
            "-" => {
                on.retain(|s| !hit(s));
                absent_on.retain(|a| !absent_matches(a, words));
            }
            "+" => {
                let (moved, stay): (Vec<&Suite>, Vec<&Suite>) = on.iter().partition(|s| hit(s));
                on = stay;
                on.extend(moved);
            }
            _ => {
                let any = |w: &str| is_absent(w) || all().any(|s| names(w, s.name));
                let is_ours = all().any(|s| s.name == words);
                if !is_ours
                    && words.split('+').all(any)
                    && !absent_killed.iter().any(|k| absent_matches(words, k))
                    && !absent_on.contains(&words)
                {
                    absent_on.push(words);
                }
                for s in all().filter(|s| hit(s)) {
                    if !killed.contains(&s.name) && !on.iter().any(|o| o.id == s.id) {
                        on.push(s);
                    }
                }
            }
        }
    }
    if on.is_empty() && absent_on.is_empty() {
        return Err(TlsError::of("NO_CIPHER_MATCH"));
    }
    Ok(on.iter().map(|s| s.id).collect::<Vec<CipherSuite>>())
}

/// The security level that a cipher string asks for: `@SECLEVEL=1`. Programs write `DEFAULT:@SECLEVEL=0` or
/// `DEFAULT@SECLEVEL=0` to reach old servers.
pub fn level(list: &str) -> Option<u8> {
    let last = rules(list)
        .filter_map(|r| r.strip_prefix("@SECLEVEL="))
        .last()?;
    last.parse::<u8>().ok()
}

/// The suites of TLS 1.3 with these names. One that is not known is an error.
pub fn parse_13(list: &str) -> Result<Vec<CipherSuite>, TlsError> {
    let mut on: Vec<CipherSuite> = Vec::new();
    for name in list.split(':').filter(|n| !n.is_empty()) {
        match SUITES.iter().take(3).find(|s| s.name == name) {
            Some(s) if on.contains(&s.id) => {}
            Some(s) => on.push(s.id),
            // (good names of suites that rustls does not have)
            None if matches!(name, "TLS_AES_128_CCM_SHA256" | "TLS_AES_128_CCM_8_SHA256") => {}
            None => return Err(TlsError::of("NO_CIPHER_MATCH")),
        }
    }
    if on.is_empty() {
        return Err(TlsError::of("NO_CIPHER_MATCH"));
    }
    Ok(on)
}

// ---- groups ------------------------------------------------------------------------------------------------------------

pub(crate) type Group = &'static dyn SupportedKxGroup;

/// The groups of a context with no `ecdhCurve`, in the order of OpenSSL 3.5: the hybrid one first.
pub(crate) const GROUPS: [Group; 4] = [
    kx_group::X25519MLKEM768,
    kx_group::X25519,
    kx_group::SECP256R1,
    kx_group::SECP384R1,
];

/// The groups of `ecdhCurve`: names with `:` between them. `None`: one of them is not known, or there is none.
pub(crate) fn groups(list: &str) -> Option<Vec<Group>> {
    let mut all: Vec<Group> = Vec::new();
    for name in list.split(':').filter(|n| !n.is_empty()) {
        let name = name.trim_start_matches(['?', '*']);
        let g: Group = match name.to_ascii_lowercase().as_str() {
            "x25519" => kx_group::X25519,
            "p-256" | "prime256v1" | "secp256r1" => kx_group::SECP256R1,
            "p-384" | "secp384r1" => kx_group::SECP384R1,
            "x25519mlkem768" => kx_group::X25519MLKEM768,
            "secp256r1mlkem768" => kx_group::SECP256R1MLKEM768,
            "secp384r1mlkem1024" => kx_group::SECP384R1MLKEM1024,
            "mlkem768" => kx_group::MLKEM768,
            "mlkem1024" => kx_group::MLKEM1024,
            // (good in OpenSSL; rustls has none of them, and another one of the list can still be used)
            "p-521" | "secp521r1" | "x448" | "secp256k1" | "brainpoolp256r1"
            | "brainpoolp384r1" | "brainpoolp512r1" | "ffdhe2048" | "ffdhe3072" | "ffdhe4096"
            | "mlkem512" => continue,
            _ => return None,
        };
        if !all.iter().any(|o| o.name() == g.name()) {
            all.push(g);
        }
    }
    (!all.is_empty()).then_some(all)
}

/// The name of a group in `getEphemeralKeyInfo()`.
pub fn group_name(g: NamedGroup) -> &'static str {
    match g {
        NamedGroup::X25519 => "X25519",
        NamedGroup::secp256r1 => "prime256v1",
        NamedGroup::secp384r1 => "secp384r1",
        NamedGroup::secp521r1 => "secp521r1",
        NamedGroup::X25519MLKEM768 => "X25519MLKEM768",
        NamedGroup::secp256r1MLKEM768 => "SecP256r1MLKEM768",
        NamedGroup::MLKEM768 => "MLKEM768",
        NamedGroup::MLKEM1024 => "MLKEM1024",
        _ => "",
    }
}

// ---- signature schemes -------------------------------------------------------------------------------------------------

const SCHEMES: [(SignatureScheme, &str, &str); 14] = [
    (
        SignatureScheme::ECDSA_NISTP256_SHA256,
        "ECDSA+SHA256",
        "ecdsa_secp256r1_sha256",
    ),
    (
        SignatureScheme::ECDSA_NISTP384_SHA384,
        "ECDSA+SHA384",
        "ecdsa_secp384r1_sha384",
    ),
    (
        SignatureScheme::ECDSA_NISTP521_SHA512,
        "ECDSA+SHA512",
        "ecdsa_secp521r1_sha512",
    ),
    (SignatureScheme::ED25519, "Ed25519", "ed25519"),
    (SignatureScheme::ED448, "Ed448", "ed448"),
    (
        SignatureScheme::RSA_PSS_SHA256,
        "RSA-PSS+SHA256",
        "rsa_pss_rsae_sha256",
    ),
    (
        SignatureScheme::RSA_PSS_SHA384,
        "RSA-PSS+SHA384",
        "rsa_pss_rsae_sha384",
    ),
    (
        SignatureScheme::RSA_PSS_SHA512,
        "RSA-PSS+SHA512",
        "rsa_pss_rsae_sha512",
    ),
    (
        SignatureScheme::RSA_PKCS1_SHA256,
        "RSA+SHA256",
        "rsa_pkcs1_sha256",
    ),
    (
        SignatureScheme::RSA_PKCS1_SHA384,
        "RSA+SHA384",
        "rsa_pkcs1_sha384",
    ),
    (
        SignatureScheme::RSA_PKCS1_SHA512,
        "RSA+SHA512",
        "rsa_pkcs1_sha512",
    ),
    (
        SignatureScheme::RSA_PKCS1_SHA1,
        "RSA+SHA1",
        "rsa_pkcs1_sha1",
    ),
    (
        SignatureScheme::ECDSA_SHA1_Legacy,
        "ECDSA+SHA1",
        "ecdsa_sha1",
    ),
    (
        SignatureScheme::Unknown(0x0301),
        "RSA+SHA224",
        "rsa_pkcs1_sha224",
    ),
];

/// The schemes of a context with no `sigalgs`, in the order of OpenSSL.
pub(crate) const DEFAULT_SCHEMES: [SignatureScheme; 10] = [
    SignatureScheme::ECDSA_NISTP256_SHA256,
    SignatureScheme::ECDSA_NISTP384_SHA384,
    SignatureScheme::ECDSA_NISTP521_SHA512,
    SignatureScheme::ED25519,
    SignatureScheme::RSA_PSS_SHA256,
    SignatureScheme::RSA_PSS_SHA384,
    SignatureScheme::RSA_PSS_SHA512,
    SignatureScheme::RSA_PKCS1_SHA256,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA512,
];

/// The schemes of `sigalgs`. `None`: a name that is not known.
pub(crate) fn schemes(list: &str) -> Option<Vec<SignatureScheme>> {
    let mut all: Vec<SignatureScheme> = Vec::new();
    for name in list.split(':').filter(|n| !n.is_empty()) {
        let name = name.trim_start_matches('?');
        let is = |known: &str| known.eq_ignore_ascii_case(name);
        let wanted = name.replacen("PSS+", "RSA-PSS+", usize::from(name.starts_with("PSS+")));
        let found = SCHEMES
            .iter()
            .find(|(_, short, long)| is(short) || is(long) || *short == wanted)?;
        if !all.contains(&found.0) {
            all.push(found.0);
        }
    }
    (!all.is_empty()).then_some(all)
}

/// The name of a scheme in `getSharedSigalgs()`.
pub fn scheme_name(s: SignatureScheme) -> Option<&'static str> {
    let found = SCHEMES.iter().find(|(id, ..)| *id == s)?;
    Some(match found.1 {
        "Ed25519" => "Ed25519+UNDEF",
        "Ed448" => "Ed448+UNDEF",
        name => name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_not_high_and_negations_fail_with_no_cipher_match() {
        for bad in [
            "HIGH:!HIGH",
            "HIGH:-HIGH",
            "!HIGH:HIGH",
            "ALL:!ALL",
            "HIGH:!ALL",
            "DEFAULT:!HIGH",
            "DEFAULT@SECLEVEL=0:!HIGH",
            "HIGH@SECLEVEL=0:!HIGH",
            "AES128-SHA:!AES128-SHA",
            "RSA:!RSA",
        ] {
            assert_eq!(parse(bad), Err(TlsError::of("NO_CIPHER_MATCH")), "{bad}");
        }
        assert!(parse("ALL:!HIGH").is_ok());
        assert!(parse("HIGH:!ECDHE").is_ok());
        assert!(parse("AES128-SHA").is_ok());
    }

    #[test]
    fn attached_at_commands_parse_and_extract_seclevel() {
        assert_eq!(parse("DEFAULT@SECLEVEL=0").unwrap(), default_12());
        assert_eq!(parse("ALL@SECLEVEL=0").unwrap(), default_12());
        assert_eq!(parse("DEFAULT:@SECLEVEL=0").unwrap(), default_12());
        assert_eq!(parse("HIGH@STRENGTH").unwrap().len(), 6);
        assert_eq!(
            parse("DEFAULT@BADCMD"),
            Err(TlsError::of("INVALID_COMMAND"))
        );
        assert_eq!(level("DEFAULT@SECLEVEL=0"), Some(0));
        assert_eq!(level("ALL@SECLEVEL=1"), Some(1));
        assert_eq!(level("DEFAULT:@SECLEVEL=2"), Some(2));
        assert_eq!(level("DEFAULT@SECLEVEL=0:HIGH@SECLEVEL=1"), Some(1));
    }
}
