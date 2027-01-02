//! The bytes of `histogram.export()`: a port of the form of node's `src/histogram.cc` (v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  CBOR (RFC 8949): a map with numbers as keys
//!    0 version = 1    1 lowest   2 highest   3 figures     4 total    5 min   6 max
//!    7 offset = 0     8 ratio    9 places    10 [place - the place before, count, ..]
//!    11 { 0 alpha, 1 mean, 2 variance, 3 errors, 4 threshold }        only with `halfLife`
//! ```

use ep9_math::log2;

use super::hdr::{Ewma, Hist, HistScale};

const UINT: u8 = 0;
const ARRAY: u8 = 4 << 5;
const MAP: u8 = 5 << 5;
const DOUBLE: u8 = 0xfb;

fn write_uint(out: &mut Vec<u8>, major: u8, v: u64) {
    let bytes = v.to_be_bytes();
    let (info, len) = match v {
        0..=23 => {
            out.push(major | v as u8);
            return;
        }
        24..=0xff => (24, 1),
        0x100..=0xffff => (25, 2),
        0x1_0000..=0xffff_ffff => (26, 4),
        _ => (27, 8),
    };
    out.push(major | info);
    out.extend_from_slice(bytes.get(8 - len..).unwrap_or_default());
}

fn write_double(out: &mut Vec<u8>, v: f64) {
    out.push(DOUBLE);
    out.extend_from_slice(&v.to_bits().to_be_bytes());
}

pub(super) fn export(h: &Hist) -> Vec<u8> {
    let hdr = &h.hdr;
    let counts = || hdr.counts.iter().enumerate().filter(|(_, n)| **n != 0);
    let used = counts().count();
    let has_ewma = h.ewma.alpha > 0.0;
    let mut out = Vec::with_capacity(64 + used * 10);
    write_uint(&mut out, MAP, if has_ewma { 12 } else { 11 });
    let numbers = [
        1,
        hdr.lowest as u64,
        hdr.highest as u64,
        u64::from(hdr.figures),
        hdr.total as u64,
        hdr.min as u64,
        hdr.max as u64,
        0,
    ];
    for (key, v) in (0..).zip(numbers) {
        write_uint(&mut out, UINT, key);
        write_uint(&mut out, UINT, v);
    }
    write_uint(&mut out, UINT, 8);
    write_double(&mut out, hdr.ratio);
    write_uint(&mut out, UINT, 9);
    write_uint(&mut out, UINT, hdr.places as u64);
    write_uint(&mut out, UINT, 10);
    write_uint(&mut out, ARRAY, used as u64 * 2);
    let mut last = 0;
    for (i, &n) in counts() {
        write_uint(&mut out, UINT, (i - last) as u64);
        write_uint(&mut out, UINT, n as u64);
        last = i;
    }
    if has_ewma {
        write_uint(&mut out, UINT, 11);
        write_uint(&mut out, MAP, 5);
        let e = &h.ewma;
        for (key, v) in (0..).zip([e.alpha, e.mean, e.variance, e.errors]) {
            write_uint(&mut out, UINT, key);
            write_double(&mut out, v);
        }
        write_uint(&mut out, UINT, 4);
        write_uint(&mut out, UINT, e.threshold as u64);
    }
    out
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    /// The number behind the next byte, whatever its kind is.
    fn uint(&mut self) -> Option<u64> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        let len = match first & 0x1f {
            info @ 0..=23 => return Some(u64::from(info)),
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return None,
        };
        let (bytes, rest) = rest.split_at_checked(len)?;
        self.0 = rest;
        Some(bytes.iter().fold(0, |v, &b| v << 8 | u64::from(b)))
    }

    /// The length of a list or a map.
    fn len(&mut self, major: u8) -> Option<u64> {
        (self.0.first()? & 0xe0 == major).then(|| self.uint())?
    }

    fn number(&mut self) -> Option<f64> {
        let (&first, rest) = self.0.split_first()?;
        if first != DOUBLE {
            return self.uint().map(|v| v as f64);
        }
        let (bytes, rest) = rest.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(f64::from_bits(u64::from_be_bytes(*bytes)))
    }

    fn ewma(&mut self) -> Option<Ewma> {
        let mut e = Ewma::default();
        for _ in 0..self.len(MAP)? {
            match self.uint()? {
                0 => e.alpha = self.number()?,
                1 => e.mean = self.number()?,
                2 => e.variance = self.number()?,
                3 => e.errors = self.number()?,
                4 => e.threshold = self.uint()? as i64,
                _ => return None,
            }
        }
        Some(e)
    }

    /// The places with a count, and the counts.
    fn counts(&mut self) -> Option<Vec<(usize, i64)>> {
        let len = self.len(ARRAY)?;
        // (each item has one byte at least: no list is longer than the bytes)
        if !len.is_multiple_of(2) || len > self.0.len() as u64 {
            return None;
        }
        let mut out = Vec::with_capacity(len as usize / 2);
        let mut at = 0usize;
        for _ in 0..len / 2 {
            at = at.checked_add(usize::try_from(self.uint()?).ok()?)?;
            out.push((at, self.uint()? as i64));
        }
        Some(out)
    }
}

/// None: these are no bytes of `export()`.
pub(super) fn import(bytes: &[u8]) -> Option<Hist> {
    let mut r = Reader(bytes);
    let mut numbers = [1, 1, i64::MAX as u64, 3, 0, i64::MAX as u64, 0, 0, 0, 0];
    let mut ratio = 1.0;
    let mut counts = Vec::new();
    let mut ewma = Ewma::default();
    for _ in 0..r.len(MAP)? {
        match r.uint()? {
            8 => ratio = r.number()?,
            10 => counts = r.counts()?,
            11 => ewma = r.ewma()?,
            key => *numbers.get_mut(usize::try_from(key).ok()?)? = r.uint()?,
        }
    }
    let [
        version,
        lowest,
        highest,
        figures,
        total,
        min,
        max,
        offset,
        _,
        places,
    ] = numbers;
    if version != 1 {
        return None;
    }
    let half_life = if ewma.alpha > 0.0 && ewma.alpha < 1.0 {
        -1.0 / log2(1.0 - ewma.alpha)
    } else {
        0.0
    };
    let mut h = Hist::new(HistScale {
        lowest: lowest as i64,
        highest: highest as i64,
        figures: u32::try_from(figures).ok()?,
        half_life,
        threshold: ewma.threshold,
    })?;
    let len = h.hdr.places;
    let offset = usize::try_from(offset).ok()?;
    if places != len as u64 || offset >= len {
        return None;
    }
    for (at, n) in counts {
        if at >= len {
            return None;
        }
        // (the offset turns the list; here it is turned back)
        *h.hdr.count_mut((at + offset) % len)? = n;
    }
    h.hdr.find_used();
    h.hdr.total = total as i64;
    h.hdr.min = min as i64;
    h.hdr.max = max as i64;
    h.hdr.ratio = ratio;
    if ewma.alpha > 0.0 {
        h.ewma = Ewma {
            alpha: h.ewma.alpha,
            started: true,
            ..ewma
        };
    }
    Some(h)
}
