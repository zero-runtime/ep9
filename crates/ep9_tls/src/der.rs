//! The few fields of a certificate that TLS itself needs: its public key and its names, as they stand in the DER.
//! No check of a chain is here.

/// One value: its tag, its content, and the whole of it with its head.
#[derive(Clone, Copy)]
pub(crate) struct Tlv<'a> {
    pub tag: u8,
    pub body: &'a [u8],
    pub whole: &'a [u8],
}

/// Takes the next value from `from`. `None`: the bytes are no DER.
pub(crate) fn next<'a>(from: &mut &'a [u8]) -> Option<Tlv<'a>> {
    let all = *from;
    let (&tag, rest) = all.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let (digits, rest) = rest.split_at_checked(count)?;
        let len = digits.iter().fold(0usize, |n, d| n << 8 | usize::from(*d));
        (len, rest)
    };
    let (body, rest) = rest.split_at_checked(len)?;
    *from = rest;
    let whole = all.get(..all.len() - rest.len())?;
    Some(Tlv { tag, body, whole })
}

const SEQUENCE: u8 = 0x30;

/// The fields of a certificate that stand before its extensions.
pub(crate) struct CertParts<'a> {
    /// The whole `Name` of the subject.
    pub subject: &'a [u8],
    /// The whole `SubjectPublicKeyInfo`.
    pub spki: &'a [u8],
}

pub(crate) fn cert_parts(mut der: &[u8]) -> Option<CertParts<'_>> {
    let cert = next(&mut der).filter(|t| t.tag == SEQUENCE)?;
    let mut inner = cert.body;
    let tbs = next(&mut inner).filter(|t| t.tag == SEQUENCE)?;
    let mut f = tbs.body;
    let mut first = next(&mut f)?;
    if first.tag == 0xa0 {
        // (the version; none in a certificate of version 1)
        first = next(&mut f)?;
    }
    let _serial = first;
    let _algorithm = next(&mut f)?;
    let _issuer = next(&mut f)?;
    let _validity = next(&mut f)?;
    let subject = next(&mut f)?.whole;
    let spki = next(&mut f)?.whole;
    Some(CertParts { subject, spki })
}

/// The algorithm (without its head) and the key bits of a `SubjectPublicKeyInfo`.
pub(crate) fn spki_parts(mut spki: &[u8]) -> Option<(&[u8], &[u8])> {
    let outer = next(&mut spki).filter(|t| t.tag == SEQUENCE)?;
    let mut f = outer.body;
    let algorithm = next(&mut f).filter(|t| t.tag == SEQUENCE)?;
    let bits = next(&mut f).filter(|t| t.tag == 0x03)?;
    // (the count of the unused bits comes first; a key has none)
    Some((algorithm.body, bits.body.strip_prefix(&[0])?))
}
