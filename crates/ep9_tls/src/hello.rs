//! The reader of a ClientHello. The host asks the program about it (`SNICallback`, `ALPNCallback`, `resumeSession`,
//! `OCSPRequest`) before rustls sees a byte, because rustls takes one config and does not wait. Node does the same
//! in `src/crypto/crypto_clienthello.cc`.

use rustls::{CipherSuite, NamedGroup, SignatureScheme};

use crate::errors::TlsError;

/// What a server asks of a ClientHello.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hello {
    pub session_id: Vec<u8>,
    /// `servername`; empty if the client sent none.
    pub server_name: String,
    /// The protocols of ALPN in the order of the client.
    pub protocols: Vec<Vec<u8>>,
    /// Did the client send a session ticket that is not empty (TLS 1.2)?
    pub has_ticket: bool,
    /// Does the client ask for an OCSP answer?
    pub asks_ocsp: bool,
    /// Does it offer a session of TLS 1.3?
    pub has_psk: bool,
    pub suites: Vec<CipherSuite>,
    pub schemes: Vec<SignatureScheme>,
    /// The groups that it can use, and those of them that it sent a key for (TLS 1.3).
    pub groups: Vec<NamedGroup>,
    pub shares: Vec<NamedGroup>,
    /// The highest version that it offers: 0x0303 is TLS 1.2.
    pub version: u16,
}

/// What the first bytes of a peer are.
pub(crate) enum Look {
    /// There is more to come.
    More,
    Found(Box<Hello>),
    /// Not TLS, or a broken ClientHello. With an alert to send, if there is one for it.
    Bad(TlsError, Option<u8>),
}

/// Reads numbers and vectors from a slice. Each read gives `None` at its end.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn u8(&mut self) -> Option<usize> {
        self.take(1)?.first().map(|b| usize::from(*b))
    }

    fn u16(&mut self) -> Option<u16> {
        let b = self.take(2)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    }

    /// A vector with a length of one byte before it.
    fn vec8(&mut self) -> Option<Bytes<'a>> {
        let n = self.u8()?;
        self.take(n).map(Bytes)
    }

    /// A vector with a length of two bytes before it.
    fn vec16(&mut self) -> Option<Bytes<'a>> {
        let n = usize::from(self.u16()?);
        self.take(n).map(Bytes)
    }
}

/// The largest ClientHello that rustls takes.
const MOST: usize = 0xffff;
/// The most bytes of records that a ClientHello may come in. All of them are read again when more come, so a client that
/// makes a record of each byte would cost a lot of time: one that sends the largest message has 5 bytes of head for
/// each 20 of it.
const WIRE: usize = MOST + (1 << 14);

/// Looks at the bytes that a server has got so far.
pub(crate) fn look(wire: &[u8]) -> Look {
    let bad = |reason: &str, alert: Option<u8>| Look::Bad(TlsError::of(reason), alert);
    let Some(head) = wire.get(..5) else {
        return match wire.first() {
            None | Some(0x16) => Look::More,
            // (a client that talks another protocol may send fewer than 5 bytes and wait)
            Some(b'G' | b'P' | b'H' | b'C') => Look::More,
            Some(_) => bad("WRONG_VERSION_NUMBER", None),
        };
    };
    if [b"GET " as &[u8], b"POST", b"HEAD", b"PUT "]
        .iter()
        .any(|w| head.starts_with(w))
    {
        return bad("HTTP_REQUEST", None);
    }
    if head == b"CONNE" {
        return bad("HTTPS_PROXY_REQUEST", None);
    }
    if head.first() == Some(&0x15) && head.get(1) == Some(&3) {
        // (an alert before anything else: rustls says what it is)
        return bad("UNEXPECTED_MESSAGE", None);
    }
    if head.first() != Some(&0x16) || head.get(1) != Some(&3) {
        return bad("WRONG_VERSION_NUMBER", None);
    }
    // The message, out of its records.
    let mut rest = Bytes(wire);
    let mut message: Vec<u8> = Vec::new();
    while rest.0.len() >= 5 {
        if rest.take(3).and_then(|h| h.first()) != Some(&0x16) {
            return bad("UNEXPECTED_MESSAGE", Some(10));
        }
        let Some(body) = rest.vec16() else {
            break;
        };
        if body.0.is_empty() {
            // (without this a client could send such records for ever)
            return bad("RECORD_TOO_SMALL", Some(10));
        }
        message.extend_from_slice(body.0);
        let Some([kind, a, b, c]) = message.first_chunk::<4>() else {
            continue;
        };
        if *kind != 1 {
            return bad("UNEXPECTED_MESSAGE", Some(10));
        }
        let len = usize::from(*a) << 16 | usize::from(*b) << 8 | usize::from(*c);
        if len > MOST {
            return bad("EXCESSIVE_MESSAGE_SIZE", Some(47));
        }
        if let Some(body) = message.get(4..4 + len) {
            return match parse(body) {
                Some(h) => Look::Found(Box::new(h)),
                None => bad("DECODE_ERROR", Some(50)),
            };
        }
    }
    if wire.len() > WIRE {
        return bad("EXCESSIVE_MESSAGE_SIZE", Some(47));
    }
    Look::More
}

fn parse(body: &[u8]) -> Option<Hello> {
    let mut b = Bytes(body);
    let mut h = Hello {
        version: b.u16()?.min(0x0303),
        ..Hello::default()
    };
    b.take(32)?;
    h.session_id = b.vec8()?.0.to_vec();
    let mut suites = b.vec16()?;
    while let Some(id) = suites.u16() {
        h.suites.push(id.into());
    }
    b.vec8()?;
    if b.0.is_empty() {
        return Some(h);
    }
    let mut extensions = b.vec16()?;
    while !extensions.0.is_empty() {
        let kind = extensions.u16()?;
        let mut e = extensions.vec16()?;
        match kind {
            0 => {
                let mut names = e.vec16()?;
                while !names.0.is_empty() {
                    let kind = names.u8()?;
                    let name = names.vec16()?;
                    // (as OpenSSL: no long name, and none that ends early for a program in C)
                    if name.0.len() > 255 || name.0.contains(&0) {
                        return None;
                    }
                    if kind == 0 && h.server_name.is_empty() {
                        h.server_name = String::from_utf8_lossy(name.0).into_owned();
                    }
                }
            }
            5 => h.asks_ocsp = e.u8() == Some(1),
            10 => {
                let mut list = e.vec16()?;
                while let Some(g) = list.u16() {
                    h.groups.push(g.into());
                }
            }
            13 => {
                let mut list = e.vec16()?;
                while let Some(s) = list.u16() {
                    h.schemes.push(s.into());
                }
            }
            16 => {
                let mut list = e.vec16()?;
                while !list.0.is_empty() {
                    h.protocols.push(list.vec8()?.0.to_vec());
                }
            }
            35 => h.has_ticket = !e.0.is_empty(),
            41 => h.has_psk = true,
            43 => {
                let mut list = e.vec8()?;
                while let Some(v) = list.u16() {
                    // (not the values of GREASE)
                    if (0x0301..=0x0304).contains(&v) {
                        h.version = h.version.max(v);
                    }
                }
            }
            51 => {
                let mut list = e.vec16()?;
                while !list.0.is_empty() {
                    h.shares.push(list.u16()?.into());
                    list.vec16()?;
                }
            }
            _ => {}
        }
    }
    Some(h)
}
