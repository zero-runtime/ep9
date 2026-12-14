// Ported for ep9 from ada-url include/ada/serializers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/serializers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The IPv4 and IPv6 serializers of the URL Standard (`serializers.h`, `serializers.cpp`).
//!
//! ```text
//!  ipv4(0xC0A80101)                         -> "192.168.1.1"
//!  ipv6([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1])  -> "[2001:db8::1]"
//!        the first longest run of 2 or more zero pieces becomes "::"; lower-case hex
//! ```

/// The 2 digits of `v` (below 100): ada reads them from its table `digit_pairs`
/// (`serializers.cpp:13-22`); the division gives the same 2 bytes.
const fn digit_pair(v: u8) -> [u8; 2] {
    [b'0' + v / 10, b'0' + v % 10]
}

/// Appends the decimal form of `v`: ada `write_u8` (`serializers.cpp:24-36`).
fn write_u8(out: &mut String, v: u8) {
    let mut buf = [0u8; 3];
    let len = if v < 10 {
        buf[0] = b'0' + v;
        1
    } else if v < 100 {
        let [a, b] = digit_pair(v);
        buf = [a, b, 0];
        2
    } else {
        let [a, b] = digit_pair(v % 100);
        buf = [b'0' + v / 100, a, b];
        3
    };
    for &c in buf.iter().take(len) {
        out.push(char::from(c));
    }
}

/// Appends the lower-case hex form of `v` with no leading zero: ada `write_hex_u16`
/// (`serializers.cpp:38-56`).
fn write_hex_u16(out: &mut String, v: u16) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digits = match v {
        0x1000.. => 4,
        0x100.. => 3,
        0x10.. => 2,
        _ => 1,
    };
    for k in (0..digits).rev() {
        let nibble = usize::from((v >> (4 * k)) & 0xf);
        out.push(char::from(HEX.get(nibble).copied().unwrap_or(b'0')));
    }
}

/// The start and the length of the first longest run of zero pieces (0 and 0 when there is
/// none): ada `find_longest_sequence_of_ipv6_pieces` (`serializers.cpp:60-82`, declared at
/// `serializers.h:35-37`). ada returns them through 2 reference arguments.
pub(crate) fn find_longest_sequence_of_ipv6_pieces(address: &[u16; 8]) -> (usize, usize) {
    let mut compress = 0usize;
    let mut compress_length = 0usize;
    let mut i = 0usize;
    while i < 8 {
        if address.get(i) != Some(&0) {
            i += 1;
            continue;
        }
        let mut next = i + 1;
        while next < 8 && address.get(next) == Some(&0) {
            next += 1;
        }
        let count = next - i;
        if count > compress_length {
            compress_length = count;
            compress = i;
        }
        i = next;
    }
    (compress, compress_length)
}

/// The URL Standard IPv6 serializer, with the brackets: ada `ipv6` (`serializers.cpp:84-120`,
/// declared at `serializers.h:46`).
pub(crate) fn ipv6(address: &[u16; 8]) -> String {
    let (mut compress, mut compress_length) = find_longest_sequence_of_ipv6_pieces(address);
    // No compression when the longest zero run is a single piece.
    if compress_length <= 1 {
        compress = 8;
        compress_length = 8;
    }
    // At most '[' + 8 * 4 hex + 7 ':' + ']' = 41 bytes.
    let mut output = String::with_capacity(41);
    output.push('[');
    let mut piece_index = 0usize;
    loop {
        if piece_index == compress {
            output.push(':');
            // A run at the start needs "::".
            if piece_index == 0 {
                output.push(':');
            }
            piece_index += compress_length;
            if piece_index == 8 {
                break;
            }
        }
        write_hex_u16(&mut output, address.get(piece_index).copied().unwrap_or(0));
        piece_index += 1;
        if piece_index == 8 {
            break;
        }
        output.push(':');
    }
    output.push(']');
    output
}

/// The URL Standard IPv4 serializer of the low 32 bits of `address`: ada `ipv4`
/// (`serializers.cpp:122-134`, declared at `serializers.h:55`).
pub(crate) fn ipv4(address: u64) -> String {
    let mut output = String::with_capacity(15);
    // ada: static_cast<uint8_t> of each shift keeps the low 8 bits.
    write_u8(&mut output, (address >> 24) as u8);
    output.push('.');
    write_u8(&mut output, (address >> 16) as u8);
    output.push('.');
    write_u8(&mut output, (address >> 8) as u8);
    output.push('.');
    write_u8(&mut output, address as u8);
    output
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A deterministic generator (xorshift64*), so every run tests the same inputs.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
    }

    #[test]
    fn ipv4_every_octet() {
        for v in 0..=255u64 {
            let a = (v << 24) | ((255 - v) << 16) | (v << 8) | (v / 2);
            assert_eq!(ipv4(a), format!("{}.{}.{}.{}", v, 255 - v, v, v / 2));
        }
        assert_eq!(ipv4(0), "0.0.0.0");
        assert_eq!(ipv4(0xFFFF_FFFF), "255.255.255.255");
        assert_eq!(ipv4(0xC0A8_0101), "192.168.1.1");
        // Bits above 32 are dropped, as ada's uint8_t casts do.
        assert_eq!(ipv4(0x1_0102_0304), "1.2.3.4");
    }

    #[test]
    fn hex_pieces_have_no_leading_zero() {
        for v in [
            0u16, 1, 0xf, 0x10, 0xff, 0x100, 0xfff, 0x1000, 0xabcd, 0xffff,
        ] {
            let mut s = String::new();
            write_hex_u16(&mut s, v);
            assert_eq!(s, format!("{v:x}"));
        }
    }

    /// The URL Standard IPv6 serializer, written plainly.
    fn ipv6_reference(a: &[u16; 8]) -> String {
        // The first longest run of 2 or more zeros.
        let mut best: Option<(usize, usize)> = None;
        let mut i = 0;
        while i < 8 {
            if a[i] == 0 {
                let mut j = i;
                while j < 8 && a[j] == 0 {
                    j += 1;
                }
                if j - i >= 2 && best.is_none_or(|(_, len)| j - i > len) {
                    best = Some((i, j - i));
                }
                i = j;
            } else {
                i += 1;
            }
        }
        let mut out = String::from("[");
        let mut ignore0 = false;
        for (k, piece) in a.iter().enumerate() {
            if ignore0 && *piece == 0 {
                continue;
            }
            ignore0 = false;
            if let Some((start, _)) = best
                && start == k
            {
                out.push_str(if k == 0 { "::" } else { ":" });
                ignore0 = true;
                continue;
            }
            out.push_str(&format!("{piece:x}"));
            if k != 7 {
                out.push(':');
            }
        }
        out.push(']');
        out
    }

    #[test]
    fn ipv6_cases() {
        for (a, want) in [
            ([0u16; 8], "[::]"),
            ([0, 0, 0, 0, 0, 0, 0, 1], "[::1]"),
            ([1, 0, 0, 0, 0, 0, 0, 0], "[1::]"),
            ([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1], "[2001:db8::1]"),
            ([1, 0, 0, 2, 0, 0, 0, 3], "[1:0:0:2::3]"),
            ([1, 0, 0, 2, 0, 0, 3, 4], "[1::2:0:0:3:4]"),
            ([1, 0, 1, 0, 1, 0, 1, 0], "[1:0:1:0:1:0:1:0]"),
            ([0xffff; 8], "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]"),
            ([0, 1, 0, 1, 0, 1, 0, 1], "[0:1:0:1:0:1:0:1]"),
        ] {
            assert_eq!(ipv6(&a), want, "{a:?}");
            assert_eq!(ipv6_reference(&a), want, "{a:?}");
        }
        assert_eq!(find_longest_sequence_of_ipv6_pieces(&[1; 8]), (0, 0));
        assert_eq!(
            find_longest_sequence_of_ipv6_pieces(&[1, 0, 1, 1, 1, 1, 1, 1]),
            (1, 1)
        );
    }

    #[test]
    fn ipv6_equals_the_url_standard_on_every_zero_pattern() {
        // Every pattern of zero and non-zero pieces (256), with seeded non-zero values.
        let mut rng = Rng(0x1F06_0000_0000_0007);
        for mask in 0..=255u32 {
            for _ in 0..8 {
                let mut a = [0u16; 8];
                for (k, piece) in a.iter_mut().enumerate() {
                    if mask & (1 << k) != 0 {
                        *piece = (rng.next() as u16).max(1);
                    }
                }
                assert_eq!(ipv6(&a), ipv6_reference(&a), "{a:?}");
            }
        }
    }
}
