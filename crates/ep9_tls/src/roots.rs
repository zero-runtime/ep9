//! Node's own list of root certificates: `tls.rootCertificates`, and the store of a context with no `ca`.
//!
//! `data/roots.der` is made by `scripts/sync-node-roots.sh` out of `src/node_root_certs.h` at the pin: for each
//! certificate its length in 4 bytes (big end first) and its DER. Nothing of it is read before its first use.

static DATA: &[u8] = include_bytes!("../data/roots.der");

/// The DER of each root certificate, in the order of node.
pub fn bundled() -> impl Iterator<Item = &'static [u8]> {
    let mut rest = DATA;
    std::iter::from_fn(move || {
        let (len, more) = rest.split_first_chunk::<4>()?;
        let (der, more) = more.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        rest = more;
        Some(der)
    })
}

/// A certificate as PEM with `width` digits in a line, and no end of line behind the last one. (The texts of node's own list
/// have 72, those that OpenSSL writes have 64.)
pub fn to_pem(der: &[u8], width: usize) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(der.len() * 4 / 3 + 128);
    out.push_str("-----BEGIN CERTIFICATE-----\n");
    for line in der.chunks(width / 4 * 3) {
        for part in line.chunks(3) {
            let byte = |i: usize| part.get(i).map_or(0, |b| u32::from(*b));
            let n = byte(0) << 16 | byte(1) << 8 | byte(2);
            for i in 0..4 {
                let digit = DIGITS[(n >> (18 - 6 * i) & 63) as usize];
                out.push(if i > part.len() {
                    '='
                } else {
                    char::from(digit)
                });
            }
        }
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----");
    out
}
