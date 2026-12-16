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
//!
//! ada returns a `std::string`, a heap block for an IPv6 text (above its 15-byte inline room).
//! Here the text is an [`IpText`] on the stack (lever UP-23, DL URL-SPEED-F): the room is
//! bounded, 15 bytes for IPv4 (`255.255.255.255`) and 41 for IPv6 (`[`, 8 x 4 hex, 7 `:`, `]`).
//! The bytes are the same, in the same order.

/// The text of an IP address on the stack: room for `N` bytes (lever UP-23). A push past `N`
/// cannot happen (the bounds of the module docs); it would be dropped, with no panic.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IpText<const N: usize> {
    /// The bytes; those from `len` on are 0.
    bytes: [u8; N],
    /// The number of bytes written.
    len: u8,
}

impl<const N: usize> IpText<N> {
    /// An empty text.
    const fn new() -> Self {
        IpText {
            bytes: [0; N],
            len: 0,
        }
    }

    /// Appends `c` (dropped when the room is full).
    #[inline]
    fn push(&mut self, c: u8) {
        if let Some(slot) = self.bytes.get_mut(usize::from(self.len)) {
            *slot = c;
            self.len += 1;
        }
    }

    /// The bytes written.
    #[inline]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..usize::from(self.len)).unwrap_or_default()
    }
}

/// The 2 digits of `v` (below 100): ada reads them from its table `digit_pairs`
/// (`serializers.cpp:13-22`); the division gives the same 2 bytes.
const fn digit_pair(v: u8) -> [u8; 2] {
    [b'0' + v / 10, b'0' + v % 10]
}

/// Appends the decimal form of `v`: ada `write_u8` (`serializers.cpp:24-36`).
fn write_u8<const N: usize>(out: &mut IpText<N>, v: u8) {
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
        out.push(c);
    }
}

/// Appends the lower-case hex form of `v` with no leading zero: ada `write_hex_u16`
/// (`serializers.cpp:38-56`).
fn write_hex_u16<const N: usize>(out: &mut IpText<N>, v: u16) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digits = match v {
        0x1000.. => 4,
        0x100.. => 3,
        0x10.. => 2,
        _ => 1,
    };
    for k in (0..digits).rev() {
        let nibble = usize::from((v >> (4 * k)) & 0xf);
        out.push(HEX.get(nibble).copied().unwrap_or(b'0'));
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
/// declared at `serializers.h:46`), into an [`IpText`] of 41 bytes.
pub(crate) fn ipv6(address: &[u16; 8]) -> IpText<41> {
    let (mut compress, mut compress_length) = find_longest_sequence_of_ipv6_pieces(address);
    // No compression when the longest zero run is a single piece.
    if compress_length <= 1 {
        compress = 8;
        compress_length = 8;
    }
    // At most '[' + 8 * 4 hex + 7 ':' + ']' = 41 bytes.
    let mut output = IpText::new();
    output.push(b'[');
    let mut piece_index = 0usize;
    loop {
        if piece_index == compress {
            output.push(b':');
            // A run at the start needs "::".
            if piece_index == 0 {
                output.push(b':');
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
        output.push(b':');
    }
    output.push(b']');
    output
}

/// The URL Standard IPv4 serializer of the low 32 bits of `address`: ada `ipv4`
/// (`serializers.cpp:122-134`, declared at `serializers.h:55`), into an [`IpText`] of 15 bytes.
pub(crate) fn ipv4(address: u64) -> IpText<15> {
    let mut output = IpText::new();
    // ada: static_cast<uint8_t> of each shift keeps the low 8 bits.
    write_u8(&mut output, (address >> 24) as u8);
    output.push(b'.');
    write_u8(&mut output, (address >> 16) as u8);
    output.push(b'.');
    write_u8(&mut output, (address >> 8) as u8);
    output.push(b'.');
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

    /// The text of an [`IpText`], for the compares.
    fn text<const N: usize>(t: &IpText<N>) -> &str {
        std::str::from_utf8(t.as_bytes()).unwrap()
    }

    #[test]
    fn ipv4_every_octet() {
        for v in 0..=255u64 {
            let a = (v << 24) | ((255 - v) << 16) | (v << 8) | (v / 2);
            assert_eq!(text(&ipv4(a)), format!("{}.{}.{}.{}", v, 255 - v, v, v / 2));
        }
        assert_eq!(text(&ipv4(0)), "0.0.0.0");
        assert_eq!(text(&ipv4(0xFFFF_FFFF)), "255.255.255.255");
        assert_eq!(text(&ipv4(0xC0A8_0101)), "192.168.1.1");
        // Bits above 32 are dropped, as ada's uint8_t casts do.
        assert_eq!(text(&ipv4(0x1_0102_0304)), "1.2.3.4");
    }

    #[test]
    fn hex_pieces_have_no_leading_zero() {
        for v in [
            0u16, 1, 0xf, 0x10, 0xff, 0x100, 0xfff, 0x1000, 0xabcd, 0xffff,
        ] {
            let mut s = IpText::<4>::new();
            write_hex_u16(&mut s, v);
            assert_eq!(text(&s), format!("{v:x}"));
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
            assert_eq!(text(&ipv6(&a)), want, "{a:?}");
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
                assert_eq!(text(&ipv6(&a)), ipv6_reference(&a), "{a:?}");
            }
        }
    }

    /// The serializers before lever UP-23, into a `String` (ada's form): the twins of the
    /// stack forms.
    mod string_forms {
        use super::super::{digit_pair, find_longest_sequence_of_ipv6_pieces};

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
                out.push(char::from(HEX[nibble]));
            }
        }

        pub(super) fn ipv6(address: &[u16; 8]) -> String {
            let (mut compress, mut compress_length) = find_longest_sequence_of_ipv6_pieces(address);
            if compress_length <= 1 {
                compress = 8;
                compress_length = 8;
            }
            let mut output = String::with_capacity(41);
            output.push('[');
            let mut piece_index = 0usize;
            loop {
                if piece_index == compress {
                    output.push(':');
                    if piece_index == 0 {
                        output.push(':');
                    }
                    piece_index += compress_length;
                    if piece_index == 8 {
                        break;
                    }
                }
                write_hex_u16(&mut output, address[piece_index]);
                piece_index += 1;
                if piece_index == 8 {
                    break;
                }
                output.push(':');
            }
            output.push(']');
            output
        }

        pub(super) fn ipv4(address: u64) -> String {
            let mut output = String::with_capacity(15);
            write_u8(&mut output, (address >> 24) as u8);
            output.push('.');
            write_u8(&mut output, (address >> 16) as u8);
            output.push('.');
            write_u8(&mut output, (address >> 8) as u8);
            output.push('.');
            write_u8(&mut output, address as u8);
            output
        }
    }

    /// Lever UP-23: the stack forms write the bytes of the `String` forms. IPv4: 0, 1.2.3.4,
    /// 255.255.255.255, bits above 32, and 10,000 seeded values. IPv6: all zero, no zero, each
    /// run of zeros at each place (every start and length), the longest text, and 10,000
    /// seeded addresses with zero pieces at random.
    #[test]
    fn stack_forms_equal_the_string_forms() {
        let mut rng = Rng(0x5EED_0F23_0000_0023);
        let mut v4: Vec<u64> = vec![0, 0x0102_0304, 0xFFFF_FFFF, 0x1_0102_0304, u64::MAX];
        v4.extend((0..10_000).map(|_| rng.next()));
        for a in v4 {
            let have = ipv4(a);
            assert_eq!(have.as_bytes(), string_forms::ipv4(a).as_bytes(), "{a:#x}");
            assert!(have.as_bytes().len() <= 15);
        }
        let mut v6: Vec<[u16; 8]> = vec![[0; 8], [0xffff; 8], [1; 8], [0x1234; 8]];
        for start in 0..8 {
            for len in 1..=8 - start {
                let mut a = [0xabcd_u16; 8];
                for piece in a.iter_mut().skip(start).take(len) {
                    *piece = 0;
                }
                v6.push(a);
            }
        }
        for _ in 0..10_000 {
            let mut a = [0u16; 8];
            for piece in &mut a {
                *piece = if rng.next().is_multiple_of(3) {
                    0
                } else {
                    rng.next() as u16
                };
            }
            v6.push(a);
        }
        for a in v6 {
            let have = ipv6(&a);
            assert_eq!(have.as_bytes(), string_forms::ipv6(&a).as_bytes(), "{a:?}");
            assert!(have.as_bytes().len() <= 41);
        }
        // The longest text fills the room exactly.
        assert_eq!(ipv6(&[0xffff; 8]).as_bytes().len(), 41);
        assert_eq!(ipv4(0xFFFF_FFFF).as_bytes().len(), 15);
        // A push past the room is dropped, with no panic.
        let mut full = IpText::<2>::new();
        for c in *b"abc" {
            full.push(c);
        }
        assert_eq!(full.as_bytes(), b"ab");
    }
}
