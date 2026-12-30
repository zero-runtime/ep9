//! WebSocket (RFC 6455), the server's side, with no IO: bytes in, messages out.
//!
//! | Input | Answer |
//! |---|---|
//! | reserved bits, an unknown opcode, a frame with no mask, a control frame of more than 125 bytes or in parts, a length that is not in its shortest form, a wrong order of parts | close 1002 |
//! | a binary message | close 1003 |
//! | a text that is not UTF-8 | close 1007 |
//! | a message of more than [`MAX_MESSAGE`] bytes, by the length in its header | close 1009 |
//!
//! Nothing is reserved for a length before its bytes are there.

/// The largest message that a client may send.
pub const MAX_MESSAGE: usize = 16 << 20;

/// What a client sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// A text message.
    Text(String),
    /// A ping: the server answers with [`pong`].
    Ping(Vec<u8>),
    /// The client closes; the server answers with [`close`] of the same code (1000 for `None`).
    Close(Option<u16>),
}

/// A fault of the client: the server sends [`close`] with this code and ends the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault(pub u16);

const PROTOCOL: Fault = Fault(1002);
const UNSUPPORTED: Fault = Fault(1003);
const BAD_TEXT: Fault = Fault(1007);
const TOO_BIG: Fault = Fault(1009);

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// The frames of a client, put together to messages.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
    /// The bytes of `buffer` that are read.
    read: usize,
    /// The parts of a text message that is not complete.
    parts: Option<Vec<u8>>,
}

impl Decoder {
    /// Adds bytes of the connection.
    pub fn feed(&mut self, bytes: &[u8]) {
        // Each byte moves at most once for each time that it is half of the buffer.
        if self.read > self.buffer.len() / 2 {
            self.buffer.drain(..self.read);
            self.read = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// The next message, or `None` if more bytes are needed.
    ///
    /// # Errors
    ///
    /// A [`Fault`]: the connection is over.
    pub fn next_message(&mut self) -> Result<Option<Message>, Fault> {
        while let Some((last, opcode, payload)) = self.frame()? {
            match opcode {
                CLOSE => return close_code(&payload).map(|c| Some(Message::Close(c))),
                PING => return Ok(Some(Message::Ping(payload))),
                PONG => continue,
                _ => {}
            }
            let whole = match self.parts.take() {
                None => payload,
                Some(mut parts) => {
                    parts.extend_from_slice(&payload);
                    parts
                }
            };
            if !last {
                self.parts = Some(whole);
                continue;
            }
            return match String::from_utf8(whole) {
                Ok(text) => Ok(Some(Message::Text(text))),
                Err(_) => Err(BAD_TEXT),
            };
        }
        Ok(None)
    }

    /// The next frame: whether it is the last of its message, its opcode and its payload.
    fn frame(&mut self) -> Result<Option<(bool, u8, Vec<u8>)>, Fault> {
        let bytes = &self.buffer[self.read..];
        let &[first, second, ref rest @ ..] = bytes else {
            return Ok(None);
        };
        let (last, opcode) = (first & 0x80 != 0, first & 0x0f);
        let short = second & 0x7f;
        if first & 0x70 != 0 || second & 0x80 == 0 {
            return Err(PROTOCOL);
        }
        match opcode {
            CONTINUATION if self.parts.is_some() => {}
            TEXT if self.parts.is_none() => {}
            BINARY if self.parts.is_none() => return Err(UNSUPPORTED),
            CLOSE | PING | PONG if last && short < 126 => {}
            _ => return Err(PROTOCOL),
        }
        let (len, header) = match short {
            126 => {
                let Some(&n) = rest.first_chunk::<2>() else {
                    return Ok(None);
                };
                let n = u64::from(u16::from_be_bytes(n));
                if n < 126 {
                    return Err(PROTOCOL);
                }
                (n, 4)
            }
            127 => {
                let Some(&n) = rest.first_chunk::<8>() else {
                    return Ok(None);
                };
                let n = u64::from_be_bytes(n);
                if n < 1 << 16 || n >> 63 != 0 {
                    return Err(PROTOCOL);
                }
                (n, 10)
            }
            n => (u64::from(n), 2),
        };
        let before = self.parts.as_ref().map_or(0, Vec::len);
        let len = match usize::try_from(len) {
            Ok(len) if opcode >= CLOSE || len <= MAX_MESSAGE - before => len,
            _ => return Err(TOO_BIG),
        };
        let Some(body) = bytes.get(header..header + 4 + len) else {
            return Ok(None);
        };
        let (mask, body) = body.split_at(4);
        let payload = body
            .iter()
            .zip(mask.iter().cycle())
            .map(|(b, m)| b ^ m)
            .collect();
        self.read += header + 4 + len;
        Ok(Some((last, opcode, payload)))
    }
}

/// The code of the payload of a close frame.
fn close_code(payload: &[u8]) -> Result<Option<u16>, Fault> {
    let Some((&code, reason)) = payload.split_first_chunk::<2>() else {
        return if payload.is_empty() {
            Ok(None)
        } else {
            Err(PROTOCOL)
        };
    };
    let code = u16::from_be_bytes(code);
    if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
        return Err(PROTOCOL);
    }
    if std::str::from_utf8(reason).is_err() {
        return Err(BAD_TEXT);
    }
    Ok(Some(code))
}

fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        out.push(len as u8);
    } else if let Ok(len) = u16::try_from(len) {
        out.push(126);
        out.extend_from_slice(&len.to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

/// The bytes of a text message.
pub fn text(message: &str) -> Vec<u8> {
    frame(TEXT, message.as_bytes())
}

/// The answer to [`Message::Ping`].
pub fn pong(payload: &[u8]) -> Vec<u8> {
    frame(PONG, payload)
}

/// The bytes that close the connection.
pub fn close(code: u16) -> Vec<u8> {
    frame(CLOSE, &code.to_be_bytes())
}

/// Whether a frame of this module closes the connection.
pub fn is_close(frame: &[u8]) -> bool {
    frame.first().is_some_and(|b| b & 0x0f == CLOSE)
}

/// The `Sec-WebSocket-Accept` of a `Sec-WebSocket-Key`; `None`: it is not the base64 of 16 bytes.
pub fn accept(key: &str) -> Option<String> {
    let plain = key.strip_suffix("==")?;
    let is_digit = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/';
    if plain.len() != 22 || !plain.bytes().all(is_digit) {
        return None;
    }
    let digest = sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    Some(base64(&digest))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let n = part.iter().fold(0, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - part.len()));
        for i in 0..4 {
            out.push(if i <= part.len() {
                char::from(DIGITS[(n >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

/// SHA-1 (FIPS 180-4), which RFC 6455 asks for: no secret depends on it.
fn sha1(bytes: &[u8]) -> [u8; 20] {
    let mut data = bytes.to_vec();
    data.push(0x80);
    data.resize(data.len().next_multiple_of(64), 0);
    if data.len() - bytes.len() < 9 {
        data.resize(data.len() + 64, 0);
    }
    let end = data.len() - 8;
    data[end..].copy_from_slice(&(bytes.len() as u64 * 8).to_be_bytes());

    let mut h: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    for block in data.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (w, b) in w.iter_mut().zip(block.as_chunks().0) {
            *w = u32::from_be_bytes(*b);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, w) in w.iter().enumerate() {
            let (f, k) = match i / 20 {
                0 => ((b & c) | (!b & d), 0x5a82_7999),
                1 => (b ^ c ^ d, 0x6ed9_eba1),
                2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*w);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (h, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0; 20];
    for (o, h) in out.as_chunks_mut().0.iter_mut().zip(h) {
        *o = h.to_be_bytes();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{base64, sha1};

    /// FIPS 180-4 and RFC 4648 examples, and every length around a block.
    #[test]
    fn digests() {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        let all: Vec<u8> = (0..200u8).flat_map(|n| sha1(&vec![n; n.into()])).collect();
        assert_eq!(hex(&sha1(&all)), "3945425e01de26456751bc7df82ff27809984d08");
        for (bytes, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(bytes.as_bytes()), text);
        }
    }
}
