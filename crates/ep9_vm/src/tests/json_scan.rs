//! The bodies that read the text of a JSON.parse (route JSON-SIMD-READ; `string/json_scan.rs`). Every
//! body that this CPU has is compared with loops of one unit per step, on one-byte and two-byte texts:
//! runs of every length up to 200 from every start, every unit value as the end of a run, random
//! texts, and texts whose last unit is the last one of a mapped page (a read after it is a fault).

use ep9_platform::va::{Reservation, allocation_granularity, page_size};

use crate::string::json_scan::{self, JsonScalar, JsonScan, JsonUnit, JsonVector};

/// A fixed-seed LCG (Knuth MMIX constants): reproducible test data.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

/// A unit of the tests.
trait TestUnit: JsonUnit + core::fmt::Debug {
    fn from_u16(u: u16) -> Self;
}

impl TestUnit for u8 {
    fn from_u16(u: u16) -> u8 {
        u as u8
    }
}

impl TestUnit for u16 {
    fn from_u16(u: u16) -> u16 {
        u
    }
}

fn text<U: TestUnit>(units: impl IntoIterator<Item = u16>) -> Vec<U> {
    units.into_iter().map(U::from_u16).collect()
}

fn run_end<U: TestUnit>(t: &[U], at: usize, more: impl Fn(u16) -> bool) -> usize {
    (at..t.len())
        .find(|&i| !more(t[i].into()))
        .unwrap_or(t.len())
}

fn plain(u: u16) -> bool {
    u >= 0x20 && u != 0x22 && u != 0x5C
}

/// Every step of the body `S` at `at` against loops.
fn check<U: TestUnit, S: JsonScan>(t: &[U], at: usize) {
    let name = core::any::type_name::<S>();
    let near = || {
        format!(
            "{name} at {at} of {}: {:?}",
            t.len(),
            &t[at..t.len().min(at + 40)]
        )
    };
    let end = run_end(t, at, plain);
    assert_eq!(S::plain_end(t, at), end, "plain_end {}", near());
    if let Some(b) = t[at..].first_chunk::<8>() {
        let want = b.map(|u| u8::try_from(u.into()).unwrap_or(0xFF));
        assert_eq!(S::word8(b).to_le_bytes(), want, "word8 {}", near());
        if !U::WIDE {
            let n = run_end(b, 0, plain);
            let mut out = [0xAA; 8];
            let stop = Some(n).filter(|&n| n < 8);
            assert_eq!(S::copy8(b, &mut out), stop, "copy8 {}", near());
            assert_eq!(out[..n], want[..n], "copy8 {}", near());
        }
    }
    if let Some(b) = t[at..].first_chunk::<16>() {
        let n = Some(run_end(b, 0, plain)).filter(|&n| n < 16);
        assert_eq!(S::stop16(b), n, "stop16 {}", near());
        let n = run_end(b, 0, |u| plain(u) && u <= 0xFF);
        let mut out = [0xAA; 16];
        let want = Some(n).filter(|&n| n < 16);
        assert_eq!(S::copy16(b, &mut out), want, "copy16 {}", near());
        for i in 0..n {
            assert_eq!(u16::from(out[i]), b[i].into(), "copy16 {}", near());
        }
    }
}

/// Every body of this CPU at `at`. The table takes one body for the rest of a long string: the
/// other one is called here.
fn every<U: TestUnit>(t: &[U], at: usize) {
    check::<U, JsonScalar>(t, at);
    check::<U, JsonVector>(t, at);
    let end = run_end(t, at, plain);
    for (name, far) in json_scan::vector::far_ends::<U>() {
        assert_eq!(far(t, at), end, "{name} at {at} of {}", t.len());
    }
}

/// Runs of `fill` of each length, then one unit that ends them, from the first starts.
fn runs<U: TestUnit>(fill: &[u16], ends: &[u16]) {
    for n in (0..80).chain([127, 128, 129, 191, 192, 200]) {
        for after in [0, 1, 7, 8, 15, 16, 17, 40] {
            let run = (0..n).map(|i| fill[i % fill.len()]);
            let end = ends[(n + after) % ends.len()];
            let rest = (0..after).map(|i| if i == 0 { end } else { fill[0] });
            let t = text::<U>(run.chain(rest));
            for at in (0..t.len().min(20)).chain([t.len()]) {
                every(&t, at);
            }
        }
    }
}

#[test]
fn runs_of_every_length() {
    for (fill, ends) in [
        (&b"abc ,:{}[]0"[..], &b"\"\\\n\x1F\0"[..]),
        (b" ", b"\"a}\x0B\x0C"),
        (b"\t", b"x"),
        (b" \n\r\t", b"{\x08\x1F\x21"),
        (b"0123456789", b".,eE-+/:"),
        (b"\xFF\x80\x7F", b"\"\\\x1F"),
    ] {
        let wide = |b: &[u8]| b.iter().map(|&b| b.into()).collect::<Vec<u16>>();
        let (fill, ends) = (wide(fill), wide(ends));
        runs::<u8>(&fill, &ends);
        runs::<u16>(&fill, &ends);
        // Units above 0xFF whose low bytes are the units that end a run, and the other way round.
        let high: Vec<u16> = fill
            .iter()
            .chain(&ends)
            .flat_map(|&u| [u | 0x100, u | 0x8000, u | 0xFF00])
            .collect();
        runs::<u16>(&high, &ends);
        runs::<u16>(&fill, &high);
    }
}

/// Every unit value at every place of a step ends a run or not, as the loops say.
#[test]
fn every_unit_value() {
    for u in (0..0x300).chain([
        0x2022, 0x205C, 0x2000, 0x7FFF, 0x8000, 0x8022, 0xD800, 0xFFFF,
    ]) {
        for fill in [0x61, 0x20, 0x35] {
            for place in [0, 1, 7, 8, 14, 15, 16, 20, 31, 33] {
                let units = (0..40).map(|i| if i == place { u } else { fill });
                every(&text::<u16>(units.clone()), 0);
                if u < 0x100 {
                    every(&text::<u8>(units), 0);
                }
            }
        }
    }
}

#[test]
fn random_texts() {
    let mut r = Lcg(0x5EED);
    let pieces = [
        "\"",
        "\\",
        "\n    ",
        "\n",
        " ",
        "  ",
        "\t",
        "12345678901234567890",
        "0.25",
        "-7",
        "e",
        "name",
        "a longer piece of plain text, with no end in it",
        "\u{ff}",
        "\u{1}",
        ",",
        ":",
        "{",
    ];
    for round in 0..400 {
        let mut units = Vec::new();
        while units.len() < r.below(300) {
            units.extend(pieces[r.below(pieces.len())].encode_utf16());
            if round % 2 == 1 && r.below(6) == 0 {
                units.push(r.below(0x10000) as u16);
            }
        }
        for at in 0..units.len() {
            every(&text::<u16>(units.iter().copied()), at);
            every(&text::<u8>(units.iter().copied()), at);
        }
    }
}

/// A text at the end of the last committed page: no body reads a unit after it.
#[test]
fn a_text_at_the_end_of_a_page() {
    fn at_the_end<U: TestUnit>(room: &Reservation, page: usize, units: &[u16]) {
        let bytes = size_of_val(units) / 2 * size_of::<U>();
        let start = room.base() + page - bytes;
        assert_eq!(start % align_of::<U>(), 0);
        let t = text::<U>(units.iter().copied());
        // SAFETY: the bytes are inside the first page, which is committed and which nobody else has.
        let t = unsafe {
            let p = start as *mut U;
            p.copy_from_nonoverlapping(t.as_ptr(), t.len());
            core::slice::from_raw_parts(p, t.len())
        };
        for at in 0..=t.len() {
            every(t, at);
        }
    }
    let page = page_size().max(allocation_granularity());
    let room = Reservation::reserve(2 * page).expect("a reservation");
    room.commit(0, page).expect("the first page");
    for fill in [0x61u16, 0x20, 0x37] {
        for n in (0..70).chain([127, 128, 130, 200]) {
            let units = vec![fill; n];
            at_the_end::<u8>(&room, page, &units);
            at_the_end::<u16>(&room, page, &units);
        }
    }
}

#[test]
fn narrow_texts() {
    for n in (0..100).chain([127, 128, 129, 1000]) {
        let units: Vec<u16> = (0..n).map(|i| (i * 37 % 256) as u16).collect();
        let mut out = vec![0; n + 1];
        assert!(json_scan::narrow(&units, &mut out), "{n}");
        assert!(json_scan::is_narrow(&units), "{n}");
        assert!(units.iter().zip(&out).all(|(&u, &b)| u == b.into()), "{n}");
        assert_eq!(out[n], 0, "{n}");
        for i in 0..n {
            let mut units = units.clone();
            units[i] |= 0x100 << (i % 8);
            assert!(!json_scan::narrow(&units, &mut out), "{n} at {i}");
            assert!(!json_scan::is_narrow(&units), "{n} at {i}");
        }
    }
}
