//! The few DER values that we read and write ourselves: RSA-PSS keys, DH private keys, and signatures in 2 parts. All
//! other formats go through aws-lc.

pub(crate) const INTEGER: u8 = 0x02;
pub(crate) const BITS: u8 = 0x03;
pub(crate) const OCTETS: u8 = 0x04;
pub(crate) const NULL: u8 = 0x05;
pub(crate) const OID: u8 = 0x06;
pub(crate) const SEQUENCE: u8 = 0x30;

/// 1.2.840.113549.1.1.10, id-RSASSA-PSS.
pub(crate) const RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 10];
/// 1.2.840.113549.1.1.1, rsaEncryption.
pub(crate) const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
/// 1.2.840.113549.1.1.8, id-mgf1.
pub(crate) const MGF1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 8];
/// 1.2.840.113549.1.3.1, dhKeyAgreement.
pub(crate) const DH: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 3, 1];
/// 1.2.840.113549.1.5.13, PBES2.
pub(crate) const PBES2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 5, 13];
/// 1.2.840.113549.1.5.12, PBKDF2.
pub(crate) const PBKDF2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 5, 12];
/// 1.2.840.113549.2: the functions of HMAC follow, 7 to 11 for sha1, sha224, sha256, sha384, sha512.
pub(crate) const HMAC: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 2];
/// 1.2.840.113549.2.9, hmacWithSHA256.
pub(crate) const HMAC_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 2, 9];

/// The value with the tag `tag` at the start of `input`, and what comes after it.
fn split(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&found, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first().filter(|_| found == tag)?;
    let (len, rest) = match first {
        0..=0x7f => (usize::from(first), rest),
        0x81..=0x84 => {
            let (bytes, rest) = rest.split_at_checked(usize::from(first & 0x7f))?;
            let len = bytes.iter().fold(0usize, |n, b| n << 8 | usize::from(*b));
            // (DER has one way to write a length)
            let is_shortest = len > 0x7f && bytes.first() != Some(&0);
            is_shortest.then_some((len, rest))?
        }
        _ => return None,
    };
    rest.split_at_checked(len)
}

/// Reads values one after the other.
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    /// The next value, which has the tag `tag`.
    pub(crate) fn take(&mut self, tag: u8) -> Option<&'a [u8]> {
        let (value, rest) = split(self.0, tag)?;
        self.0 = rest;
        Some(value)
    }

    /// The values in the next one.
    pub(crate) fn enter(&mut self, tag: u8) -> Option<Reader<'a>> {
        self.take(tag).map(Reader)
    }

    /// The next number, which is not negative, without zeros in front.
    pub(crate) fn number(&mut self) -> Option<&'a [u8]> {
        let bytes = self.take(INTEGER)?;
        match bytes.split_first()? {
            (0, [0..=0x7f, ..]) => None,
            (0, rest) => Some(rest),
            (1..=0x7f, _) => Some(bytes),
            _ => None,
        }
    }

    /// The next number, when it is small.
    pub(crate) fn small(&mut self) -> Option<u32> {
        let bytes = self.number()?;
        (bytes.len() <= 4).then(|| bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    }
}

/// A value: the tag, the length, the parts.
pub(crate) fn value(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = Vec::with_capacity(len + 6);
    out.push(tag);
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = (len as u32).to_be_bytes();
        let zeros = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (4 - zeros) as u8);
        out.extend(bytes.iter().skip(zeros));
    }
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

/// A number of big-endian bytes.
pub(crate) fn number(bytes: &[u8]) -> Vec<u8> {
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    let bytes = bytes.get(zeros..).unwrap_or_default();
    match bytes.first() {
        Some(0..=0x7f) => value(INTEGER, &[bytes]),
        _ => value(INTEGER, &[&[0], bytes]),
    }
}

/// A signature `r || s` of 2 equal parts as the DER value that the functions of C take.
pub(crate) fn from_p1363(signature: &[u8], part: usize) -> Option<Vec<u8>> {
    if part == 0 || signature.len() != 2 * part {
        return None;
    }
    let (r, s) = signature.split_at(part);
    Some(value(SEQUENCE, &[&number(r), &number(s)]))
}

/// The other way.
pub(crate) fn to_p1363(signature: &[u8], part: usize) -> Option<Vec<u8>> {
    let mut parts = Reader(signature).enter(SEQUENCE)?;
    let mut out = vec![0u8; 2 * part];
    let (to_r, to_s) = out.split_at_mut(part);
    for to in [to_r, to_s] {
        let n = parts.number()?;
        let from = part.checked_sub(n.len())?;
        to.get_mut(from..)?.copy_from_slice(n);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_signs() {
        assert_eq!(number(&[0, 0, 0x80]), [2, 2, 0, 0x80]);
        assert_eq!(number(&[]), [2, 1, 0]);
        let long = value(OCTETS, &[&[7; 300]]);
        assert_eq!(long.get(..4), Some(&[4, 0x82, 1, 44][..]));
        assert_eq!(Reader(&long).take(OCTETS).map(<[u8]>::len), Some(300));
        assert!(
            Reader(long.get(..200).unwrap_or_default())
                .take(OCTETS)
                .is_none()
        );
        let pair = [&[0u8; 31][..], &[1], &[0xff; 32]].concat();
        let der = from_p1363(&pair, 32).unwrap_or_default();
        assert_eq!(to_p1363(&der, 32), Some(pair));
    }
}
