//! The sponge of FIPS 202 (SHA-3, SHAKE), of SP 800-185 (cSHAKE) and of RFC 9861 (TurboSHAKE, KangarooTwelve).

/// The round constants of Keccak-f\[1600\].
const RC: [u64; 24] = [
    0x0000000000000001,
    0x0000000000008082,
    0x800000000000808a,
    0x8000000080008000,
    0x000000000000808b,
    0x0000000080000001,
    0x8000000080008081,
    0x8000000000008009,
    0x000000000000008a,
    0x0000000000000088,
    0x0000000080008009,
    0x000000008000000a,
    0x000000008000808b,
    0x800000000000008b,
    0x8000000000008089,
    0x8000000000008003,
    0x8000000000008002,
    0x8000000000000080,
    0x000000000000800a,
    0x800000008000000a,
    0x8000000080008081,
    0x8000000000008080,
    0x0000000080000001,
    0x8000000080008008,
];

/// The last `rounds` rounds of Keccak-f\[1600\] (24, or 12 for TurboSHAKE).
fn permute(s: &mut [u64; 25], rounds: usize) {
    let [
        mut a00,
        mut a01,
        mut a02,
        mut a03,
        mut a04,
        mut a05,
        mut a06,
        mut a07,
        mut a08,
        mut a09,
        mut a10,
        mut a11,
        mut a12,
        mut a13,
        mut a14,
        mut a15,
        mut a16,
        mut a17,
        mut a18,
        mut a19,
        mut a20,
        mut a21,
        mut a22,
        mut a23,
        mut a24,
    ] = *s;
    for rc in RC.iter().skip(24 - rounds) {
        let c0 = a00 ^ a05 ^ a10 ^ a15 ^ a20;
        let c1 = a01 ^ a06 ^ a11 ^ a16 ^ a21;
        let c2 = a02 ^ a07 ^ a12 ^ a17 ^ a22;
        let c3 = a03 ^ a08 ^ a13 ^ a18 ^ a23;
        let c4 = a04 ^ a09 ^ a14 ^ a19 ^ a24;
        let d0 = c4 ^ c1.rotate_left(1);
        let d1 = c0 ^ c2.rotate_left(1);
        let d2 = c1 ^ c3.rotate_left(1);
        let d3 = c2 ^ c4.rotate_left(1);
        let d4 = c3 ^ c0.rotate_left(1);
        let b00 = a00 ^ d0;
        let b10 = (a01 ^ d1).rotate_left(1);
        let b20 = (a02 ^ d2).rotate_left(62);
        let b05 = (a03 ^ d3).rotate_left(28);
        let b15 = (a04 ^ d4).rotate_left(27);
        let b16 = (a05 ^ d0).rotate_left(36);
        let b01 = (a06 ^ d1).rotate_left(44);
        let b11 = (a07 ^ d2).rotate_left(6);
        let b21 = (a08 ^ d3).rotate_left(55);
        let b06 = (a09 ^ d4).rotate_left(20);
        let b07 = (a10 ^ d0).rotate_left(3);
        let b17 = (a11 ^ d1).rotate_left(10);
        let b02 = (a12 ^ d2).rotate_left(43);
        let b12 = (a13 ^ d3).rotate_left(25);
        let b22 = (a14 ^ d4).rotate_left(39);
        let b23 = (a15 ^ d0).rotate_left(41);
        let b08 = (a16 ^ d1).rotate_left(45);
        let b18 = (a17 ^ d2).rotate_left(15);
        let b03 = (a18 ^ d3).rotate_left(21);
        let b13 = (a19 ^ d4).rotate_left(8);
        let b14 = (a20 ^ d0).rotate_left(18);
        let b24 = (a21 ^ d1).rotate_left(2);
        let b09 = (a22 ^ d2).rotate_left(61);
        let b19 = (a23 ^ d3).rotate_left(56);
        let b04 = (a24 ^ d4).rotate_left(14);
        a00 = b00 ^ (!b01 & b02) ^ rc;
        a01 = b01 ^ (!b02 & b03);
        a02 = b02 ^ (!b03 & b04);
        a03 = b03 ^ (!b04 & b00);
        a04 = b04 ^ (!b00 & b01);
        a05 = b05 ^ (!b06 & b07);
        a06 = b06 ^ (!b07 & b08);
        a07 = b07 ^ (!b08 & b09);
        a08 = b08 ^ (!b09 & b05);
        a09 = b09 ^ (!b05 & b06);
        a10 = b10 ^ (!b11 & b12);
        a11 = b11 ^ (!b12 & b13);
        a12 = b12 ^ (!b13 & b14);
        a13 = b13 ^ (!b14 & b10);
        a14 = b14 ^ (!b10 & b11);
        a15 = b15 ^ (!b16 & b17);
        a16 = b16 ^ (!b17 & b18);
        a17 = b17 ^ (!b18 & b19);
        a18 = b18 ^ (!b19 & b15);
        a19 = b19 ^ (!b15 & b16);
        a20 = b20 ^ (!b21 & b22);
        a21 = b21 ^ (!b22 & b23);
        a22 = b22 ^ (!b23 & b24);
        a23 = b23 ^ (!b24 & b20);
        a24 = b24 ^ (!b20 & b21);
    }
    *s = [
        a00, a01, a02, a03, a04, a05, a06, a07, a08, a09, a10, a11, a12, a13, a14, a15, a16, a17,
        a18, a19, a20, a21, a22, a23, a24,
    ];
}

/// A sponge: first it takes bytes, then it gives them.
#[derive(Clone)]
pub struct Sponge {
    pub(crate) lanes: [u64; 25],
    /// The bytes of the current block that are used.
    pub(crate) at: usize,
    /// The bytes of a block, a multiple of 8 below 200.
    rate: usize,
    rounds: usize,
}

impl Drop for Sponge {
    fn drop(&mut self) {
        crate::wiped::wipe_u64(&mut self.lanes);
    }
}

impl Sponge {
    /// `rate` in bytes. `rounds`: 24, or 12.
    pub fn new(rate: usize, rounds: usize) -> Sponge {
        Sponge {
            lanes: [0; 25],
            at: 0,
            rate,
            rounds,
        }
    }

    fn xor_byte(&mut self, at: usize, byte: u8) {
        if let Some(lane) = self.lanes.get_mut(at / 8) {
            *lane ^= u64::from(byte) << (8 * (at % 8));
        }
    }

    pub fn absorb(&mut self, mut data: &[u8]) {
        while self.at != 0 || data.len() < self.rate {
            let Some((first, rest)) = data.split_first() else {
                return;
            };
            self.xor_byte(self.at, *first);
            data = rest;
            self.at += 1;
            if self.at == self.rate {
                permute(&mut self.lanes, self.rounds);
                self.at = 0;
            }
        }
        while let Some((block, rest)) = data.split_at_checked(self.rate) {
            for (lane, bytes) in self.lanes.iter_mut().zip(block.as_chunks::<8>().0) {
                *lane ^= u64::from_le_bytes(*bytes);
            }
            permute(&mut self.lanes, self.rounds);
            data = rest;
        }
        if !data.is_empty() {
            self.absorb(data);
        }
    }

    /// The end of the input, with the bits of `domain` behind it.
    pub fn close(&mut self, domain: u8) {
        self.xor_byte(self.at, domain);
        self.xor_byte(self.rate - 1, 0x80);
        permute(&mut self.lanes, self.rounds);
        self.at = 0;
    }

    /// The next bytes of the output.
    pub fn squeeze(&mut self, out: &mut [u8]) {
        for to in out {
            if self.at == self.rate {
                permute(&mut self.lanes, self.rounds);
                self.at = 0;
            }
            let lane = self.lanes.get(self.at / 8).copied().unwrap_or(0);
            *to = (lane >> (8 * (self.at % 8))) as u8;
            self.at += 1;
        }
    }
}

// ---- cSHAKE (SP 800-185, 3) ------------------------------------------------------------------------

/// `left_encode(n)`.
fn left_encode(n: u64) -> Vec<u8> {
    let bytes = n.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count().min(7);
    let mut out = vec![(8 - skip) as u8];
    out.extend(bytes.iter().skip(skip));
    out
}

/// `encode_string(s)`.
fn encode_string(s: &[u8]) -> Vec<u8> {
    let mut out = left_encode(8 * s.len() as u64);
    out.extend_from_slice(s);
    out
}

/// cSHAKE128 (`is_256`: cSHAKE256) with a function name and a customization: SHAKE if both are empty.
pub fn cshake(is_256: bool, name: &[u8], custom: &[u8], data: &[u8], out: &mut [u8]) {
    let rate = if is_256 { 136 } else { 168 };
    let mut s = Sponge::new(rate, 24);
    let is_plain = name.is_empty() && custom.is_empty();
    if !is_plain {
        let mut head = left_encode(rate as u64);
        head.extend(encode_string(name));
        head.extend(encode_string(custom));
        head.resize(head.len().next_multiple_of(rate), 0);
        s.absorb(&head);
    }
    s.absorb(data);
    s.close(if is_plain { 0x1f } else { 0x04 });
    s.squeeze(out);
}

// ---- TurboSHAKE and KangarooTwelve (RFC 9861) ------------------------------------------------------

/// TurboSHAKE128 (`is_256`: TurboSHAKE256) with the domain byte `domain`.
pub fn turboshake(is_256: bool, domain: u8, data: &[u8], out: &mut [u8]) {
    let mut s = Sponge::new(if is_256 { 136 } else { 168 }, 12);
    s.absorb(data);
    s.close(domain);
    s.squeeze(out);
}

/// `length_encode(n)` of RFC 9861: the bytes of n with no zero in front, then their count.
fn length_encode(n: u64) -> Vec<u8> {
    let bytes = n.to_be_bytes();
    let skip = bytes.iter().take_while(|b| **b == 0).count();
    let mut out: Vec<u8> = bytes.iter().skip(skip).copied().collect();
    out.push((8 - skip) as u8);
    out
}

/// KT128 (`is_256`: KT256) of `data` with a customization.
pub fn kangaroo(is_256: bool, data: &[u8], custom: &[u8], out: &mut [u8]) {
    const CHUNK: usize = 8192;
    let tail = length_encode(custom.len() as u64);
    let total = data.len() + custom.len() + tail.len();
    let rate = if is_256 { 136 } else { 168 };
    let chaining = if is_256 { 64 } else { 32 };
    let mut last = Sponge::new(rate, 12);
    if total <= CHUNK {
        for part in [data, custom, &tail] {
            last.absorb(part);
        }
        last.close(0x07);
        last.squeeze(out);
        return;
    }
    // The first chunk goes into the last node; of each later one its chaining value.
    let mut leaf = Sponge::new(rate, 12);
    let (mut at, mut leaves) = (0usize, 0u64);
    let mut value = [0u8; 64];
    let mut end_leaf = |leaf: &mut Sponge, last: &mut Sponge| {
        leaf.close(0x0b);
        let value = value.get_mut(..chaining).unwrap_or_default();
        leaf.squeeze(value);
        last.absorb(value);
        *leaf = Sponge::new(rate, 12);
    };
    for mut part in [data, custom, tail.as_slice()] {
        while !part.is_empty() {
            let used = at % CHUNK;
            if used == 0 && at != 0 {
                match at / CHUNK {
                    1 => last.absorb(&[3, 0, 0, 0, 0, 0, 0, 0]),
                    _ => {
                        end_leaf(&mut leaf, &mut last);
                        leaves += 1;
                    }
                }
            }
            let n = part.len().min(CHUNK - used);
            let (now, rest) = part.split_at_checked(n).unwrap_or((part, &[]));
            match at < CHUNK {
                true => last.absorb(now),
                false => leaf.absorb(now),
            }
            at += n;
            part = rest;
        }
    }
    end_leaf(&mut leaf, &mut last);
    leaves += 1;
    last.absorb(&length_encode(leaves));
    last.absorb(&[0xff, 0xff]);
    last.close(0x06);
    last.squeeze(out);
}
