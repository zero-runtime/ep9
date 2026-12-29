//! The code-unit search and bulk copy (OXC-PERF wave 2 STR-SEARCH-SIMD; `string/search.rs`,
//! `abi/strings.rs`). Every first-unit scan body that this CPU has (scalar, SSE2, AVX2, NEON)
//! is compared with the scalar body, and every search with a plain per-position search, on
//! edge and random inputs: lengths 0..=64 and long ones, every alignment, every match
//! position, no match, a match at the last unit, Latin-1 bytes 0x00, 0x7F, 0x80 and 0xFF, and
//! UTF-16 surrogates. A body the CPU does not have is reported and skipped (the x86 bodies run
//! on an x86-64 machine: `cargo test -p ep9_vm --lib string_search`).

use super::{config, isolate};
use crate::string::search::{self, Cursor, Kernel, Path, Step};
use crate::string::{self, Dir};
use crate::{Dispatch, JsString, Local};

/// A string Local from raw bits (the bits are live: the test holds them). Not `S`: gc-lint
/// matches type names in all files, and `interp.rs` puts its own `S` (an operand scale) in a
/// `Vec`.
type StrLocal<'s> = Local<'s, JsString>;

/// xorshift64*: reproducible test data.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The kernels this CPU has, scalar first; prints the ones it lacks. The base body of the
/// target (SSE2 on x86-64, NEON on aarch64) must be there, and so must each path that
/// `EP9_REQUIRE_SIMD_PATHS` names (a comma list, for the x86 run: `sse2,avx2`).
fn kernels() -> Vec<Kernel> {
    let mut v = Vec::new();
    for p in Path::ALL {
        match Kernel::new(p) {
            Some(k) => v.push(k),
            None => eprintln!("string_search: path {} not on this CPU or build", p.name()),
        }
    }
    assert_eq!(v[0], Kernel::scalar());
    let need = |p: Path| {
        assert!(
            v.iter().any(|k| k.path() == p),
            "path {} is missing",
            p.name()
        )
    };
    if cfg!(target_arch = "x86_64") {
        need(Path::Sse2);
    }
    if cfg!(target_arch = "aarch64") {
        need(Path::Neon);
    }
    for name in std::env::var("EP9_REQUIRE_SIMD_PATHS")
        .unwrap_or_default()
        .split(',')
    {
        if !name.is_empty() {
            let p = Path::ALL.into_iter().find(|p| p.name() == name);
            need(p.unwrap_or_else(|| panic!("EP9_REQUIRE_SIMD_PATHS: no path {name}")));
        }
    }
    v
}

#[test]
fn detect_picks_the_best_body_or_the_named_one() {
    let best = search::pick(None);
    assert!(best.available());
    for p in [Path::Avx2, Path::Sse2, Path::Neon, Path::Simd128] {
        if p.available() {
            assert_eq!(best, p, "the widest body this CPU has");
            break;
        }
    }
    // Off a forced thread, detect gives the `EP9_SIMD` / `EP9_SIMD_SEARCH` pick; with both
    // unset, that is the best body.
    let all = std::env::var("EP9_SIMD").ok();
    let env = std::env::var("EP9_SIMD_SEARCH").ok();
    assert_eq!(
        Kernel::detect().path(),
        ep9_platform::simd::pick::<Path>(all.as_deref(), env.as_deref())
    );
    if all.is_none() && env.is_none() {
        assert_eq!(Kernel::detect().path(), best);
    }
    assert_eq!(search::pick(Some("scalar")), Path::Scalar);
    assert_eq!(search::pick(Some("no-such-path")), best);
    for p in Path::ALL {
        let want = if p.available() { p } else { best };
        assert_eq!(search::pick(Some(p.name())), want, "{}", p.name());
    }
    // The test-only override.
    assert_eq!(
        search::with_path(Path::Scalar, || Kernel::detect().path()),
        Some(Path::Scalar)
    );
}

/// Long lengths past the vector widths and the poll window.
const LONG: [usize; 8] = [100, 127, 128, 255, 256, 257, 1000, 4099];

fn lengths() -> impl Iterator<Item = usize> {
    (0..=64).chain(LONG)
}

/// Every body gives the scalar result for one Latin-1 haystack and byte.
fn check_u8(ks: &[Kernel], hay: &[u8], b: u8) {
    let want = search::scalar_find_u8(hay, b);
    assert_eq!(want, hay.iter().position(|&c| c == b));
    for &k in ks {
        assert_eq!(
            k.find_u8(hay, b),
            want,
            "{:?} len {} byte {b:#x}",
            k.path(),
            hay.len()
        );
    }
}

/// Every body gives the scalar result for one UTF-16 haystack and unit.
fn check_u16(ks: &[Kernel], hay: &[u16], u: u16) {
    let want = search::scalar_find_u16(hay, u);
    assert_eq!(want, hay.iter().position(|&c| c == u));
    for &k in ks {
        assert_eq!(
            k.find_u16(hay, u),
            want,
            "{:?} len {} unit {u:#x}",
            k.path(),
            hay.len()
        );
    }
}

#[test]
fn every_scan_body_finds_each_position_at_every_alignment() {
    let ks = kernels();
    // One buffer, read at offsets 0..32: every alignment of the first load.
    for &(fill, b) in &[
        (b'a', b'z'),
        (0x00, 0xFF),
        (0xFF, 0x00),
        (0x7F, 0x80),
        (0x80, 0x7F),
    ] {
        let mut buf8 = vec![fill; 4099 + 32];
        for off in 0..32 {
            for n in lengths() {
                let hay = &mut buf8[off..off + n];
                check_u8(&ks, hay, b); // no match
                for at in 0..n {
                    hay[at] = b;
                    check_u8(&ks, hay, b); // a match at `at` (the last unit too)
                    if at + 1 < n {
                        hay[n - 1] = b; // a second match after it: the first one wins
                        check_u8(&ks, hay, b);
                        hay[n - 1] = fill;
                    }
                    hay[at] = fill;
                }
            }
        }
    }
    for &(fill, u) in &[
        (0x0061, 0x007A),
        (0xD800, 0xDC00),
        (0xDC00, 0xD800),
        (0xDFFF, 0xFFFF),
        (0xFFFF, 0x0000),
        (0x00FF, 0xFF00),
        (0xFF00, 0x00FF),
    ] {
        let mut buf16 = vec![fill; 4099 + 16];
        for off in 0..16 {
            for n in lengths() {
                let hay = &mut buf16[off..off + n];
                check_u16(&ks, hay, u);
                for at in 0..n {
                    hay[at] = u;
                    check_u16(&ks, hay, u);
                    if at + 1 < n {
                        hay[n - 1] = u;
                        check_u16(&ks, hay, u);
                        hay[n - 1] = fill;
                    }
                    hay[at] = fill;
                }
            }
        }
    }
}

#[test]
fn every_scan_body_matches_scalar_on_random_input() {
    let ks = kernels();
    let mut r = Rng(0x5eed_0001);
    for _ in 0..20_000 {
        let n = if r.below(8) == 0 {
            65 + r.below(600)
        } else {
            r.below(65)
        };
        // A small alphabet, so matches are common; sometimes the whole byte range.
        let wide = r.below(4) == 0;
        let hay8: Vec<u8> = (0..n)
            .map(|_| {
                if wide {
                    r.next() as u8
                } else {
                    b'a' + r.below(4) as u8
                }
            })
            .collect();
        let b = if wide {
            r.next() as u8
        } else {
            b'a' + r.below(5) as u8
        };
        let off = r.below(n + 1);
        check_u8(&ks, &hay8[off..], b);
        // Surrogates, Latin-1 range and the top of the BMP.
        let pick =
            |r: &mut Rng| [0x61, 0x62, 0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0xFFFF, 0xFF][r.below(8)];
        let hay16: Vec<u16> = (0..n).map(|_| pick(&mut r)).collect();
        let u = pick(&mut r);
        check_u16(&ks, &hay16[off..], u);
    }
}

/// The plain search: the first (or, backward, the last) position whose substring is `needle`.
fn naive(hay: &[u16], needle: &[u16], from: usize, dir: Dir) -> Option<usize> {
    let n = needle.len();
    let last = hay.len().checked_sub(n)?;
    let ok = |i: usize| hay[i..i + n] == *needle;
    match dir {
        Dir::Forward => (from..=last).find(|&i| ok(i)),
        Dir::Backward => (0..=from.min(last)).rev().find(|&i| ok(i)),
    }
}

/// Runs the step machine to its end; gives the result and the poll count.
fn run_steps<H: search::Unit, N: search::Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    start: usize,
    dir: Dir,
) -> (Option<usize>, usize) {
    let mut c = Cursor::new(start);
    let mut polls = 0;
    loop {
        let s = match dir {
            Dir::Forward => search::index_of_step(k, hay, needle, &mut c),
            Dir::Backward => search::last_index_of_step(hay, needle, &mut c),
        };
        match s {
            Step::Found(i) => return (Some(i), polls),
            Step::NotFound => return (None, polls),
            Step::Poll => polls += 1,
        }
    }
}

/// Every combination of encodings and every kernel against [`naive`].
fn check_search(ks: &[Kernel], hay: &[u16], needle: &[u16]) {
    assert!(!needle.is_empty() && needle.len() <= hay.len());
    let last = hay.len() - needle.len();
    let latin =
        |s: &[u16]| -> Option<Vec<u8>> { s.iter().map(|&u| u8::try_from(u).ok()).collect() };
    let (h8, n8) = (latin(hay), latin(needle));
    for start in 0..=last {
        for dir in [Dir::Forward, Dir::Backward] {
            let want = naive(hay, needle, start, dir);
            for &k in ks {
                let msg = || format!("{:?} {dir:?} start {start} {hay:x?} {needle:x?}", k.path());
                assert_eq!(run_steps(k, hay, needle, start, dir).0, want, "{}", msg());
                if let Some(h8) = &h8 {
                    assert_eq!(
                        run_steps(k, h8.as_slice(), needle, start, dir).0,
                        want,
                        "{}",
                        msg()
                    );
                    if let Some(n8) = &n8 {
                        assert_eq!(
                            run_steps(k, h8.as_slice(), n8.as_slice(), start, dir).0,
                            want,
                            "{}",
                            msg()
                        );
                    }
                }
                if let Some(n8) = &n8 {
                    assert_eq!(
                        run_steps(k, hay, n8.as_slice(), start, dir).0,
                        want,
                        "{}",
                        msg()
                    );
                }
            }
        }
    }
}

#[test]
fn searches_match_the_plain_search_in_every_encoding() {
    let ks = kernels();
    let mut r = Rng(0x5eed_0002);
    let alpha: [u16; 6] = [0x61, 0x62, 0x63, 0xFF, 0xD800, 0xDC00];
    for round in 0..3_000 {
        let n = if round % 10 == 0 {
            65 + r.below(300)
        } else {
            1 + r.below(64)
        };
        // Latin-1 only in half the rounds, so the u8 forms run too.
        let k = if round % 2 == 0 { 4 } else { 6 };
        let hay: Vec<u16> = (0..n).map(|_| alpha[r.below(k)]).collect();
        let m = 1 + r.below(n.min(6));
        let needle: Vec<u16> = if r.below(2) == 0 {
            let at = r.below(n - m + 1);
            hay[at..at + m].to_vec() // a needle that occurs
        } else {
            (0..m).map(|_| alpha[r.below(k)]).collect()
        };
        check_search(&ks, &hay, &needle);
    }
    // Fixed edges: a one-unit search, a match at the last unit, the whole string, a long
    // repeated prefix (many candidates), a search unit above 0xFF in a Latin-1 string.
    let a: Vec<u16> = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab"
        .encode_utf16()
        .collect();
    check_search(&ks, &a, &[0x62]);
    check_search(&ks, &a, &a);
    check_search(&ks, &a, &a[20..]);
    check_search(&ks, &a, &[0x61, 0x61, 0x62]);
    check_search(&ks, &a, &[0x161]);
    let sur: Vec<u16> = vec![0xD83D, 0xDE00, 0x61, 0xD83D, 0xDE01, 0xDE00, 0xD83D, 0xDE00];
    check_search(&ks, &sur, &[0xDE00]);
    check_search(&ks, &sur, &[0xD83D, 0xDE00]);
    check_search(&ks, &sur, &[0xDE00, 0xD83D]);
}

/// [`check_search`] from the given starts only (the ones that are valid), for long inputs.
fn check_search_from(ks: &[Kernel], hay: &[u16], needle: &[u16], starts: &[usize]) {
    let last = hay.len() - needle.len();
    let latin =
        |s: &[u16]| -> Option<Vec<u8>> { s.iter().map(|&u| u8::try_from(u).ok()).collect() };
    let (h8, n8) = (latin(hay), latin(needle));
    for &start in starts.iter().filter(|&&s| s <= last) {
        for dir in [Dir::Forward, Dir::Backward] {
            let want = naive(hay, needle, start, dir);
            for &k in ks {
                let msg = || format!("{:?} {dir:?} start {start} len {}", k.path(), hay.len());
                assert_eq!(run_steps(k, hay, needle, start, dir).0, want, "{}", msg());
                if let Some(h8) = &h8 {
                    let got = run_steps(k, h8.as_slice(), needle, start, dir).0;
                    assert_eq!(got, want, "u8 hay, u16 search: {}", msg());
                    if let Some(n8) = &n8 {
                        let got = run_steps(k, h8.as_slice(), n8.as_slice(), start, dir).0;
                        assert_eq!(got, want, "u8 hay, u8 search: {}", msg());
                    }
                }
                if let Some(n8) = &n8 {
                    let got = run_steps(k, hay, n8.as_slice(), start, dir).0;
                    assert_eq!(got, want, "u16 hay, u8 search: {}", msg());
                }
            }
        }
    }
}

#[test]
fn a_one_unit_search_is_found_at_every_position() {
    // Wave 3 SIMD-SHORT-CALL: a one-unit search returns at the scan hit, with no compare.
    // Lengths 1..=64 and 300 (a length-0 string has no candidate: the Cx search returns
    // before the step), every position, forward and backward, every encoding mix.
    let ks = kernels();
    for &(fill, u) in &[
        (0x61u16, 0x7Au16),
        (0x00, 0xFF),
        (0xFF, 0x00),
        (0x7F, 0x80),
        (0x61, 0x161), // above 0xFF: never in a Latin-1 string
        (0x61, 0xD800),
        (0xD800, 0xDC00),
        (0xDC00, 0xD800),
    ] {
        for n in (1..=64).chain([300]) {
            let mut hay = vec![fill; n];
            let none: Vec<usize> = (0..n).collect();
            check_search_from(&ks, &hay, &[u], &none); // no match
            for at in 0..n {
                hay[at] = u;
                let starts = [0, at.saturating_sub(1), at, at + 1, n - 1];
                if n <= 64 {
                    check_search(&ks, &hay, &[u]);
                } else {
                    check_search_from(&ks, &hay, &[u], &starts);
                }
                if at + 1 < n {
                    hay[n - 1] = u; // a second match at the last unit
                    check_search_from(&ks, &hay, &[u], &starts);
                    hay[n - 1] = fill;
                }
                hay[at] = fill;
            }
        }
    }
}

#[test]
fn a_short_search_finds_a_miss_at_each_unit() {
    // Wave 3 SIMD-SHORT-CALL: a search of 2..=17 units, with a candidate that differs only
    // at unit `j` (unit 0, the last unit, each one between), then the real match or none.
    // The short compare (fewer than 16 units) is an inline loop, except on x86-64 (bcmp).
    let ks = kernels();
    let alpha: [&[u16]; 2] = [
        &[
            0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0xFF, 0x80, 0x7F, 0x00, 0x6A,
        ],
        &[
            0x62, 0xD800, 0x64, 0xDC00, 0xFF, 0x161, 0x68, 0xDBFF, 0x69, 0xDFFF, 0xFFFF,
        ],
    ];
    for units in alpha {
        for m in 2..=17 {
            let needle: Vec<u16> = (0..m).map(|i| units[i % units.len()]).collect();
            for j in 0..m {
                let mut near = needle.clone();
                near[j] = if needle[j] == 0x61 { 0x7A } else { 0x61 };
                for with_match in [false, true] {
                    let mut hay = vec![0x61u16; 3];
                    hay.extend_from_slice(&near);
                    hay.extend_from_slice(&[0x61; 2]);
                    if with_match {
                        hay.extend_from_slice(&needle);
                    }
                    hay.push(0x61);
                    check_search(&ks, &hay, &needle);
                }
            }
        }
    }
}

#[test]
fn a_search_found_by_the_scan_polls_as_before() {
    // The scan hit counts unit 0 as 1 unit of work, as the old compare did: the poll count up
    // to a match at `p` stays `p / 256` forward and `(start - p) / 256` backward.
    let k = Kernel::detect();
    for p in [0, 1, 255, 256, 257, 511, 512, 600, 9_998] {
        let mut hay = vec![b'a'; 10_000];
        hay[p] = b'b';
        hay[p + 1] = b'c';
        for needle in [b"b".as_slice(), b"bc".as_slice()] {
            let r = run_steps(k, hay.as_slice(), needle, 0, Dir::Forward);
            assert_eq!(r, (Some(p), p / 256), "forward {p} {needle:?}");
            let start = 10_000 - needle.len();
            let r = run_steps(k, hay.as_slice(), needle, start, Dir::Backward);
            assert_eq!(r, (Some(p), (start - p) / 256), "backward {p} {needle:?}");
        }
    }
}

#[test]
fn a_long_search_polls_once_per_256_units_of_work() {
    let k = Kernel::detect();
    // 10,000 positions, no match: one unit of work per position.
    let hay = vec![b'a'; 10_000];
    let (r, polls) = run_steps(k, hay.as_slice(), b"b".as_slice(), 0, Dir::Forward);
    assert_eq!((r, polls), (None, 10_000 / 256));
    let (r, polls) = run_steps(k, hay.as_slice(), b"b".as_slice(), 9_999, Dir::Backward);
    assert_eq!((r, polls), (None, 10_000 / 256));
    // A 1,000-unit search that matches only at the end: every position is a candidate whose
    // compare fails at its last unit; the work is about len x search length.
    let hay = vec![0x61u16; 3_000];
    let mut needle = vec![0x61u16; 1_000];
    needle[999] = 0x62;
    let mut hay2 = hay.clone();
    hay2[2_999] = 0x62;
    let (r, polls) = run_steps(k, hay2.as_slice(), needle.as_slice(), 0, Dir::Forward);
    assert_eq!(r, Some(2_000));
    // 2,000 failed candidates of 1,000 units each, then the match.
    assert!(polls >= 2_000 * 1_000 / 256, "{polls} polls");
    let (r, _) = run_steps(k, hay2.as_slice(), needle.as_slice(), 2_000, Dir::Backward);
    assert_eq!(r, Some(2_000));
}

/// The strings of each kind with the text `t`: SEQ (Latin-1 or UTF-16 by the text), a SEQ
/// UTF-16 cell of Latin-1 text, a CONS, a flattened CONS, a SLICED string and a THIN one.
fn kinds_of(rt: &crate::runtime::Runtime, t: &[u16]) -> Vec<(&'static str, u64)> {
    let seq = string::new_string_utf16(rt, t);
    let mut v = vec![("seq", seq)];
    if t.iter().all(|&u| u <= 0xFF) {
        v.push(("seq-utf16", string::testing::new_utf16_cell(rt, t)));
    }
    if t.len() >= 2 * string::MIN_CONS_LENGTH {
        let h = t.len() / 2;
        let (a, b) = (
            string::new_string_utf16(rt, &t[..h]),
            string::new_string_utf16(rt, &t[h..]),
        );
        v.push(("cons", string::concat(rt, a, b).unwrap()));
        let c = string::concat(rt, a, b).unwrap();
        string::flatten_rt(rt, c);
        v.push(("cons-flat", c));
        let thin = string::concat(rt, a, b).unwrap();
        crate::atoms::atomize(rt, thin);
        v.push(("thin-or-atom", thin));
    }
    if t.len() >= string::MIN_SLICE_LENGTH {
        let mut wide = vec![0x78u16; 5];
        wide.extend_from_slice(t);
        wide.extend_from_slice(&[0x79; 7]);
        let p = string::new_string_utf16(rt, &wide);
        v.push(("sliced", string::substring(rt, p, 5, 5 + t.len())));
    }
    v
}

#[test]
fn cx_searches_and_copies_read_every_string_kind_on_every_path() {
    // No GC stress here: the strings are in Rust Vecs, which the conservative scan does not
    // read (the next test runs a search under stress with its strings in Rust locals).
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let texts: Vec<Vec<u16>> = [
        "the quick brown fox jumps over the lazy dog; the end",
        "abcabcabcabcabcabcabcabcabcabcabd",
        "caf\u{e9} na\u{ef}ve r\u{e9}sum\u{e9} caf\u{e9} na\u{ef}ve",
        "\u{1F600}smile\u{1F601}grin\u{1F600}smile again \u{1F600}",
    ]
    .iter()
    .map(|t| t.encode_utf16().collect())
    .collect();
    let mut searches: Vec<Vec<u16>> = [
        "the",
        "abd",
        "caf\u{e9}",
        "\u{1F600}",
        "e",
        "",
        "zz",
        "\u{e9} ",
        "abcabcabd",
    ]
    .iter()
    .map(|t| t.encode_utf16().collect())
    .collect();
    searches.push(vec![0xDE00]); // a lone trail surrogate: matches inside a pair
    searches.push(vec![0xD83D]); // a lone lead surrogate
    let froms = |len: usize| [0, 1, 5, len / 2, len, len + 3];
    for t in &texts {
        let rt: &crate::runtime::Runtime = &iso.rt;
        let hays = kinds_of(rt, t);
        let needles: Vec<(Vec<u16>, u64)> = searches
            .iter()
            .map(|n| (n.clone(), string::new_string_utf16(rt, n)))
            .collect();
        for p in Path::ALL {
            for &(kind, h) in &hays {
                for (n, nb) in &needles {
                    let r = search::with_path(p, || {
                        iso.with_cx(|cx| {
                            let (hl, nl) = (StrLocal::from_bits(h), StrLocal::from_bits(*nb));
                            let mut got = Vec::new();
                            for from in froms(t.len()) {
                                got.push(cx.string_index_of(hl, nl, from)?);
                                got.push(cx.string_last_index_of(hl, nl, from)?);
                            }
                            let flat = cx.flatten(hl)?;
                            let mut out = vec![7];
                            cx.push_code_units(flat, 0, t.len(), &mut out);
                            cx.push_code_units(flat, 3, 3, &mut out);
                            cx.push_code_units(flat, 2, 9, &mut out);
                            Ok((got, out))
                        })
                        .unwrap()
                    });
                    let Some((got, out)) = r else { continue };
                    let mut want = Vec::new();
                    for from in froms(t.len()) {
                        want.push(if n.is_empty() {
                            (from <= t.len()).then_some(from)
                        } else {
                            naive(t, n, from, Dir::Forward)
                        });
                        want.push(if n.is_empty() {
                            Some(from.min(t.len()))
                        } else {
                            naive(t, n, from, Dir::Backward)
                        });
                    }
                    assert_eq!(got, want, "{} {kind} {t:x?} {n:x?}", p.name());
                    let mut want_out = vec![7];
                    want_out.extend_from_slice(t);
                    want_out.extend_from_slice(&t[2..9]);
                    assert_eq!(out, want_out, "{} {kind}", p.name());
                }
            }
        }
    }
}

#[test]
fn a_cx_search_of_a_rope_flattens_it_under_gc_stress() {
    // GC stress: a collection before every allocation, then the verifier. The strings are in
    // Rust locals (conservative scan); the flatten inside the search is the GC point.
    let mut iso = isolate(config(Dispatch::DEFAULT, true));
    let rt: &crate::runtime::Runtime = &iso.rt;
    let a = string::new_string(rt, "0123456789abcdef");
    let b = string::new_string_utf16(
        rt,
        &"ghij\u{263A}klmnopqrstu".encode_utf16().collect::<Vec<_>>(),
    );
    let h = string::concat(rt, a, b).unwrap();
    let c = string::new_string(rt, "rst");
    let d = string::new_string(rt, "uvw");
    let n = string::concat(rt, c, d).unwrap(); // "rstuvw": 6 units, a flat string
    let n2 = string::concat(rt, a, c).unwrap(); // a CONS search string, not in `h`
    let r = iso
        .with_cx(|cx| {
            let (hl, nl, n2l) = (
                StrLocal::from_bits(h),
                StrLocal::from_bits(n),
                StrLocal::from_bits(n2),
            );
            let k = cx.new_string("j\u{263A}k")?;
            let frs = cx.new_string("frs")?;
            Ok((
                cx.string_index_of(hl, k, 0)?,
                cx.string_last_index_of(hl, k, 99)?,
                cx.string_index_of(hl, nl, 0)?,
                cx.string_index_of(hl, n2l, 0)?,
                cx.string_index_of(n2l, frs, 0)?,
            ))
        })
        .unwrap();
    assert_eq!(r, (Some(19), Some(19), None, None, Some(15)));
    std::hint::black_box((a, b, h, c, d, n, n2));
}

/// The process body follows the force of this run (rule 116; the x86 box runs these tests once
/// per `EP9_SIMD` value, and the Mac with each body forced): [`Kernel::detect`] is the SEARCH
/// pick of `ep9_platform::simd` for `EP9_SIMD` and `EP9_SIMD_SEARCH`, a forced body that this
/// CPU has is that body, and the process body gives the scalar result on random input.
#[test]
fn the_process_body_is_the_forced_one_and_matches_the_scalar_body() {
    let var = |n: &str| std::env::var(n).ok();
    let (all, old) = (var("EP9_SIMD"), var("EP9_SIMD_SEARCH"));
    let want: Path = ep9_platform::simd::pick(all.as_deref(), old.as_deref());
    let k = Kernel::detect();
    assert_eq!(k.path(), want);
    assert_eq!(ep9_platform::simd::search(), want);
    let forced = all
        .iter()
        .flat_map(|v| v.split(','))
        .filter_map(|i| i.trim().strip_prefix("search="))
        .chain(old.as_deref())
        .next();
    if let Some(name) = forced
        && let Some(p) = Path::ALL.into_iter().find(|p| p.name() == name.trim())
        && p.available()
    {
        assert_eq!(k.path(), p, "the forced body {name}");
    }
    println!(
        "string_search: the process body is {} (EP9_SIMD={all:?}, EP9_SIMD_SEARCH={old:?})",
        k.path().name()
    );
    let ks = [Kernel::scalar(), k];
    let mut r = Rng(0x5eed_5ea2_c400_0001);
    for len in lengths() {
        for _ in 0..4 {
            let hay8: Vec<u8> = (0..len).map(|_| b"ab\x00\xff"[r.below(4)]).collect();
            check_u8(&ks, &hay8, b'b');
            check_u8(&ks, &hay8, 0xff);
            let hay16: Vec<u16> = (0..len)
                .map(|_| [0x61, 0x62, 0x100, 0xD800][r.below(4)])
                .collect();
            check_u16(&ks, &hay16, 0x100);
            check_u16(&ks, &hay16, 0x62);
        }
    }
    let hay: Vec<u16> = (0..300).map(|_| [0x61, 0x62, 0x63][r.below(3)]).collect();
    check_search(&ks, &hay, &[0x62, 0x63]);
}

/// Every body gives the scalar pair result for one Latin-1 haystack.
fn check_pair_u8(ks: &[Kernel], hay: &[u8], cand_len: usize, first: u8, last: u8, offset: usize) {
    let want = (0..cand_len).find(|&i| hay[i] == first && hay[i + offset] == last);
    assert_eq!(
        search::scalar_find_pair_u8(hay, cand_len, first, last, offset),
        want
    );
    for &k in ks {
        assert_eq!(
            k.find_pair_u8(hay, cand_len, first, last, offset),
            want,
            "{:?} cand_len {cand_len} hay_len {} offset {offset} pair ({first:#x}, {last:#x})",
            k.path(),
            hay.len()
        );
    }
}

/// Every body gives the scalar pair result for one UTF-16 haystack.
fn check_pair_u16(
    ks: &[Kernel],
    hay: &[u16],
    cand_len: usize,
    first: u16,
    last: u16,
    offset: usize,
) {
    let want = (0..cand_len).find(|&i| hay[i] == first && hay[i + offset] == last);
    assert_eq!(
        search::scalar_find_pair_u16(hay, cand_len, first, last, offset),
        want
    );
    for &k in ks {
        assert_eq!(
            k.find_pair_u16(hay, cand_len, first, last, offset),
            want,
            "{:?} cand_len {cand_len} hay_len {} offset {offset} pair ({first:#x}, {last:#x})",
            k.path(),
            hay.len()
        );
    }
}

#[test]
fn every_pair_body_finds_each_position_at_every_alignment() {
    let ks = kernels();
    let offsets = [1, 2, 7, 12, 31, 63];
    // Every alignment 0..32 (u8) and 0..16 (u16), every length 0..=64 + LONG, every offset,
    // including false first-unit matches, false last-unit matches, true pair matches, and a
    // match just past `cand_len` (which must not be reported).
    let mut buf8 = vec![b'a'; 4099 + 64 + 40];
    for &(fill, first, last) in &[
        (b'a', b'b', b'c'),
        (b'a', b'z', b'z'),
        (0x00, 0xFF, 0x80),
        (0xFF, 0x00, 0x7F),
    ] {
        buf8.fill(fill);
        for &offset in &offsets {
            for off in 0..32 {
                for cand_len in (0..=64).chain([100, 127, 128, 255, 256, 257]) {
                    // Leave 4 extra bytes past `cand_len + offset` to verify the scan stops at
                    // `cand_len` even when a pair sits right at `cand_len`.
                    let hay = &mut buf8[off..off + cand_len + offset + 4];
                    hay[cand_len] = first;
                    hay[cand_len + offset] = last;
                    check_pair_u8(&ks, hay, cand_len, first, last, offset);
                    hay[cand_len] = fill;
                    hay[cand_len + offset] = fill;

                    let spots = [
                        0,
                        1,
                        15,
                        16,
                        31,
                        32,
                        63,
                        64,
                        cand_len / 2,
                        cand_len.saturating_sub(1),
                    ];
                    for at in spots {
                        if at >= cand_len {
                            continue;
                        }
                        // False first-unit match only.
                        hay[at] = first;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        hay[at] = fill;
                        // False last-unit match only.
                        hay[at + offset] = last;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        // True pair match, plus a second match at the last candidate.
                        hay[at] = first;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        if at + 1 < cand_len {
                            hay[cand_len - 1] = first;
                            hay[cand_len - 1 + offset] = last;
                            check_pair_u8(&ks, hay, cand_len, first, last, offset);
                            hay[cand_len - 1] = fill;
                            hay[cand_len - 1 + offset] = fill;
                        }
                        hay[at] = fill;
                        hay[at + offset] = fill;
                    }
                }
            }
        }
        // Full every-position sweep at representative alignments, including LONG lengths.
        for &offset in &[1, 2, 7, 31, 63] {
            for off in [0, 1, 7, 15, 31] {
                for cand_len in (0..=64).chain([127, 128, 256, 257]) {
                    let hay = &mut buf8[off..off + cand_len + offset];
                    for at in 0..cand_len {
                        hay[at] = first;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        hay[at + offset] = last;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        hay[at] = fill;
                        check_pair_u8(&ks, hay, cand_len, first, last, offset);
                        hay[at + offset] = fill;
                    }
                }
            }
        }
    }

    let mut buf16 = vec![0x0061u16; 4099 + 64 + 24];
    for &(fill, first, last) in &[
        (0x0061u16, 0x0062, 0x0063),
        (0x0061, 0xD800, 0xD800),
        (0xD800, 0xDC00, 0xFFFF),
        (0xFFFF, 0x0000, 0x00FF),
    ] {
        buf16.fill(fill);
        for &offset in &offsets {
            for off in 0..16 {
                for cand_len in (0..=64).chain([100, 127, 128, 255, 256, 257]) {
                    let hay = &mut buf16[off..off + cand_len + offset + 2];
                    hay[cand_len] = first;
                    hay[cand_len + offset] = last;
                    check_pair_u16(&ks, hay, cand_len, first, last, offset);
                    hay[cand_len] = fill;
                    hay[cand_len + offset] = fill;

                    let spots = [
                        0,
                        1,
                        7,
                        8,
                        15,
                        16,
                        31,
                        32,
                        cand_len / 2,
                        cand_len.saturating_sub(1),
                    ];
                    for at in spots {
                        if at >= cand_len {
                            continue;
                        }
                        hay[at] = first;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        hay[at] = fill;
                        hay[at + offset] = last;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        hay[at] = first;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        if at + 1 < cand_len {
                            hay[cand_len - 1] = first;
                            hay[cand_len - 1 + offset] = last;
                            check_pair_u16(&ks, hay, cand_len, first, last, offset);
                            hay[cand_len - 1] = fill;
                            hay[cand_len - 1 + offset] = fill;
                        }
                        hay[at] = fill;
                        hay[at + offset] = fill;
                    }
                }
            }
        }
        for &offset in &[1, 2, 7, 31, 63] {
            for off in [0, 1, 7, 15] {
                for cand_len in (0..=64).chain([127, 128, 256, 257]) {
                    let hay = &mut buf16[off..off + cand_len + offset];
                    for at in 0..cand_len {
                        hay[at] = first;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        hay[at + offset] = last;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        hay[at] = fill;
                        check_pair_u16(&ks, hay, cand_len, first, last, offset);
                        hay[at + offset] = fill;
                    }
                }
            }
        }
    }
}

#[test]
fn every_pair_body_matches_scalar_on_random_input() {
    let ks = kernels();
    let mut r = Rng(0x5eed_0003);
    let offsets = [1, 2, 3, 7, 12, 16, 31, 32, 63];
    for _ in 0..10_000 {
        let cand_len = if r.below(8) == 0 {
            65 + r.below(400)
        } else {
            r.below(65)
        };
        let offset = offsets[r.below(offsets.len())];
        let extra = r.below(8);
        let len = cand_len + offset + extra;
        let hay8: Vec<u8> = (0..len).map(|_| b'a' + r.below(4) as u8).collect();
        let f8 = b'a' + r.below(5) as u8;
        let l8 = b'a' + r.below(5) as u8;
        check_pair_u8(&ks, &hay8, cand_len, f8, l8, offset);

        let pick = |r: &mut Rng| [0x61u16, 0x62, 0x63, 0xFF, 0xD800, 0xDC00, 0xFFFF][r.below(7)];
        let hay16: Vec<u16> = (0..len).map(|_| pick(&mut r)).collect();
        let (f16, l16) = (pick(&mut r), pick(&mut r));
        check_pair_u16(&ks, &hay16, cand_len, f16, l16, offset);
    }
}

#[test]
fn units_eq_checks_every_length_and_differing_index() {
    for off in 0..8 {
        for n in 0..=32 {
            let mut a8 = vec![0u8; off + n];
            let mut b8 = vec![0u8; off + n];
            for i in 0..n {
                let v = (i as u8).wrapping_mul(37).wrapping_add(0x11);
                a8[off + i] = v;
                b8[off + i] = v;
            }
            let a16: Vec<u16> = a8[off..].iter().map(|&c| u16::from(c)).collect();
            let mut b16 = a16.clone();

            assert!(search::units_eq(&a8[off..], &b8[off..]));
            assert!(search::units_eq(a16.as_slice(), b16.as_slice()));
            assert!(search::units_eq(&a8[off..], b16.as_slice()));
            assert!(search::units_eq(a16.as_slice(), &b8[off..]));

            for j in 0..n {
                for mask in [0x01u8, 0x80] {
                    b8[off + j] ^= mask;
                    assert!(
                        !search::units_eq(&a8[off..], &b8[off..]),
                        "u8/u8 n={n} j={j}"
                    );
                    assert!(
                        !search::units_eq(a16.as_slice(), &b8[off..]),
                        "u16/u8 n={n} j={j}"
                    );
                    b8[off + j] ^= mask;
                }
                for mask in [0x0001u16, 0x0100, 0x8000] {
                    b16[j] ^= mask;
                    assert!(
                        !search::units_eq(a16.as_slice(), b16.as_slice()),
                        "u16/u16 n={n} j={j} mask={mask:#x}"
                    );
                    assert!(
                        !search::units_eq(&a8[off..], b16.as_slice()),
                        "u8/u16 n={n} j={j} mask={mask:#x}"
                    );
                    b16[j] ^= mask;
                }
            }
        }
    }
}

/// Runs [`search::index_of_budgeted`] with `avail_polls` per round, returning `(result,
/// total_polls_consumed, poll_yields)`.
fn run_budgeted<H: search::Unit, N: search::Unit>(
    k: Kernel,
    hay: &[H],
    needle: &[N],
    start: usize,
    avail_polls: usize,
) -> (Option<usize>, usize, usize) {
    let mut c = Cursor::new(start);
    let mut total_polls = 0;
    let mut yields = 0;
    loop {
        let (step, used) = search::index_of_budgeted(k, hay, needle, &mut c, avail_polls);
        assert!(
            used <= avail_polls,
            "used {used} exceeded avail_polls {avail_polls}"
        );
        total_polls += used;
        match step {
            Step::Found(i) => return (Some(i), total_polls, yields),
            Step::NotFound => return (None, total_polls, yields),
            Step::Poll => {
                // Caller's poll consumes one additional poll unit.
                total_polls += 1;
                yields += 1;
            }
        }
    }
}

#[test]
fn index_of_budgeted_matches_step_result_and_poll_count() {
    let ks = kernels();
    // 1. char_miss_1b: 264-byte miss completes in ONE budgeted pass with 1 poll unit and 0 yields.
    let miss_264 = vec![b'a'; 264];
    for &k in &ks {
        assert_eq!(
            run_budgeted(k, miss_264.as_slice(), b"z".as_slice(), 0, 9_999),
            (None, 1, 0)
        );
        assert_eq!(
            run_steps(k, miss_264.as_slice(), b"z".as_slice(), 0, Dir::Forward),
            (None, 1)
        );
    }

    // 2. 10,000-byte miss: exact 39 polls in ONE pass with large budget, and exact match at
    // every budget size including avail_polls == 0.
    let miss_10k = vec![b'a'; 10_000];
    for &k in &ks {
        let want = run_steps(k, miss_10k.as_slice(), b"z".as_slice(), 0, Dir::Forward);
        assert_eq!(want, (None, 10_000 / 256));
        for avail in [0, 1, 2, 7, 38, 39, 10_000] {
            let (res, polls, yields) =
                run_budgeted(k, miss_10k.as_slice(), b"z".as_slice(), 0, avail);
            assert_eq!((res, polls), want, "{:?} avail={avail}", k.path());
            if avail >= 39 {
                assert_eq!(yields, 0);
            }
        }
    }

    // 3. Exact boundary lengths around POLL_UNITS (255, 256, 257, 511, 512, 513), hits & misses.
    for len in [1, 255, 256, 257, 511, 512, 513] {
        let mut hay = vec![b'a'; len];
        for &k in &ks {
            let want = run_steps(k, hay.as_slice(), b"z".as_slice(), 0, Dir::Forward);
            for avail in [0, 1, 2, 10] {
                let (res, polls, _) = run_budgeted(k, hay.as_slice(), b"z".as_slice(), 0, avail);
                assert_eq!((res, polls), want, "miss len={len} avail={avail}");
            }
            for hit in [0, len / 2, len - 1] {
                hay[hit] = b'z';
                let want = run_steps(k, hay.as_slice(), b"z".as_slice(), 0, Dir::Forward);
                for avail in [0, 1, 2, 10] {
                    let (res, polls, _) =
                        run_budgeted(k, hay.as_slice(), b"z".as_slice(), 0, avail);
                    assert_eq!((res, polls), want, "hit len={len} hit={hit} avail={avail}");
                }
                hay[hit] = b'a';
            }
        }
    }

    // 4. Pair-prefilter needles (2..=PAIR_MAX) with dense false pair matches across all encodings.
    for m in [2, 3, 16, search::PAIR_MAX] {
        let mut hay8 = vec![b'a'; 800];
        let mut needle8 = vec![b'a'; m];
        if m >= 3 {
            needle8[m / 2] = b'b';
        } else {
            needle8[1] = b'b';
        }
        // Place a real match near the end on one run and none on another.
        for with_hit in [false, true] {
            if with_hit {
                let pos = 700;
                hay8[pos..pos + m].copy_from_slice(&needle8);
            }
            let hay16: Vec<u16> = hay8.iter().map(|&b| u16::from(b)).collect();
            let needle16: Vec<u16> = needle8.iter().map(|&b| u16::from(b)).collect();
            for &k in &ks {
                let w88 = run_steps(k, hay8.as_slice(), needle8.as_slice(), 0, Dir::Forward);
                let w1616 = run_steps(k, hay16.as_slice(), needle16.as_slice(), 0, Dir::Forward);
                let w816 = run_steps(k, hay8.as_slice(), needle16.as_slice(), 0, Dir::Forward);
                let w168 = run_steps(k, hay16.as_slice(), needle8.as_slice(), 0, Dir::Forward);
                for avail in [0, 1, 2, 5, 50, 10_000] {
                    let (r, p, _) = run_budgeted(k, hay8.as_slice(), needle8.as_slice(), 0, avail);
                    assert_eq!((r, p), w88, "8/8 m={m} hit={with_hit} avail={avail}");
                    let (r, p, _) =
                        run_budgeted(k, hay16.as_slice(), needle16.as_slice(), 0, avail);
                    assert_eq!((r, p), w1616, "16/16 m={m} hit={with_hit} avail={avail}");
                    let (r, p, _) = run_budgeted(k, hay8.as_slice(), needle16.as_slice(), 0, avail);
                    assert_eq!((r, p), w816, "8/16 m={m} hit={with_hit} avail={avail}");
                    let (r, p, _) = run_budgeted(k, hay16.as_slice(), needle8.as_slice(), 0, avail);
                    assert_eq!((r, p), w168, "16/8 m={m} hit={with_hit} avail={avail}");
                }
            }
            hay8.fill(b'a');
        }
    }

    // 5. Long needle (> PAIR_MAX, 1000 units) takes chunked path with exact poll count.
    let mut hay_long = vec![0x61u16; 3_000];
    hay_long[2_999] = 0x62;
    let mut needle_long = vec![0x61u16; 1_000];
    needle_long[999] = 0x62;
    let k = Kernel::detect();
    let want_long = run_steps(
        k,
        hay_long.as_slice(),
        needle_long.as_slice(),
        0,
        Dir::Forward,
    );
    assert_eq!(want_long.0, Some(2_000));
    for avail in [0, 1, 5, 100, 100_000] {
        let (r, p, _) = run_budgeted(k, hay_long.as_slice(), needle_long.as_slice(), 0, avail);
        assert_eq!((r, p), want_long, "long avail={avail}");
    }

    // 6. Cx::string_index_of consumes exact interrupt budget and handles termination when budget=1.
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    iso.cx.budget = 10_000;
    let r = iso
        .with_cx(|cx| {
            let h264 = cx.new_string(&"a".repeat(264))?;
            let z = cx.new_string("z")?;
            cx.string_index_of(h264, z, 0)
        })
        .unwrap();
    assert_eq!(r, None);
    assert_eq!(iso.cx.budget, 10_000 - 1);

    iso.cx.budget = 10_000;
    let r = iso
        .with_cx(|cx| {
            let h10k = cx.new_string(&"a".repeat(10_000))?;
            let z = cx.new_string("z")?;
            cx.string_index_of(h10k, z, 0)
        })
        .unwrap();
    assert_eq!(r, None);
    assert_eq!(iso.cx.budget, 10_000 - 39);

    // With budget == 1 and termination requested, forward search stops at the first poll.
    iso.terminate_handle().terminate();
    iso.cx.budget = 1;
    let term = iso.with_cx(|cx| {
        let h300 = cx.new_string(&"a".repeat(300))?;
        let z = cx.new_string("z")?;
        cx.string_index_of(h300, z, 0)
    });
    assert!(matches!(term, Err(e) if e.terminated));
}

fn check_splice<'s>(
    cx: &mut crate::Cx<'s>,
    s: Local<'s, JsString>,
    spans: &[(u32, u32)],
    with: &[Local<'s, JsString>],
    want: (&str, bool),
    ctx: &str,
) -> ep9_value::JsResult<()> {
    let (want_text, want_latin1) = want;
    let r = cx.string_splice(s, spans, with)?;
    assert_eq!(cx.to_rust_string(r)?, want_text, "{ctx}");
    let flat = cx.flatten(r)?;
    if !want_text.is_empty() {
        assert_eq!(
            matches!(cx.string_units(flat), crate::JsStr::Latin1(_)),
            want_latin1,
            "encoding mismatch for {want_text:?} ({ctx})"
        );
    }
    Ok(())
}

#[test]
fn cx_string_splice_covers_latin1_utf16_narrowing_empty_and_boundaries() {
    let _one = super::calls::RUN_HOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for stress in [false, true] {
        let mut iso = isolate(config(Dispatch::DEFAULT, stress));
        for fast in [true, false] {
            let ctx = format!("fast={fast} stress={stress}");
            iso.with_cx(|cx| {
                cx.set_human_fast_paths(fast);

                // 1. 1-span Latin-1 -> Latin-1 (start, middle, end, full, shorter/longer).
                let s = cx.new_string("hello world")?;
                let w = cx.new_string("rust")?;
                let empty = cx.new_string("")?;
                check_splice(cx, s, &[(0, 5)], &[w], ("rust world", true), &ctx)?;
                check_splice(cx, s, &[(6, 11)], &[w], ("hello rust", true), &ctx)?;
                check_splice(cx, s, &[(5, 6)], &[w], ("hellorustworld", true), &ctx)?;
                check_splice(cx, s, &[(0, 11)], &[w], ("rust", true), &ctx)?;
                check_splice(cx, s, &[(0, 11)], &[empty], ("", true), &ctx)?;

                // 2. Multi-span Latin-1 -> Latin-1 (one=true and one=false).
                let ms = cx.new_string("a1b2c3d")?;
                let dash = cx.new_string("--")?;
                let x = cx.new_string("X")?;
                let yy = cx.new_string("YY")?;
                let zzz = cx.new_string("ZZZ")?;
                check_splice(
                    cx,
                    ms,
                    &[(1, 2), (3, 4), (5, 6)],
                    &[dash],
                    ("a--b--c--d", true),
                    &ctx,
                )?;
                check_splice(
                    cx,
                    ms,
                    &[(1, 2), (3, 4), (5, 6)],
                    &[x, yy, zzz],
                    ("aXbYYcZZZd", true),
                    &ctx,
                )?;
                check_splice(cx, ms, &[(0, 4), (4, 7)], &[empty], ("", true), &ctx)?;

                // 3. Latin-1 + wide replacement -> UTF-16 (1-span and multi-span).
                let tokyo = cx.new_string("\u{6771}\u{4EAC}!")?;
                let suffix_wide = cx.new_string("ab\u{2603}")?;
                check_splice(
                    cx,
                    s,
                    &[(6, 11)],
                    &[tokyo],
                    ("hello \u{6771}\u{4EAC}!", false),
                    &ctx,
                )?;
                check_splice(
                    cx,
                    ms,
                    &[(1, 2), (3, 4)],
                    &[tokyo],
                    ("a\u{6771}\u{4EAC}!b\u{6771}\u{4EAC}!c3d", false),
                    &ctx,
                )?;
                check_splice(
                    cx,
                    ms,
                    &[(1, 2), (5, 6)],
                    &[x, suffix_wide],
                    ("aXb2cab\u{2603}d", false),
                    &ctx,
                )?;

                // 4. UTF-16 staying UTF-16 (wide char in preserved prefix, middle, or suffix).
                let u_pre = cx.new_string("\u{4e2d}hello")?;
                let u_mid = cx.new_string("a1\u{4e2d}2b")?;
                let u_end = cx.new_string("hello\u{4e2d}")?;
                check_splice(cx, u_pre, &[(1, 6)], &[w], ("\u{4e2d}rust", false), &ctx)?;
                check_splice(
                    cx,
                    u_mid,
                    &[(1, 2), (3, 4)],
                    &[x],
                    ("aX\u{4e2d}Xb", false),
                    &ctx,
                )?;
                check_splice(cx, u_end, &[(0, 5)], &[w], ("rust\u{4e2d}", false), &ctx)?;

                // 5. UTF-16 narrowing to Latin-1 when all wide chars are replaced.
                let only_wide = cx.new_string("a\u{4e2d}b")?;
                check_splice(cx, only_wide, &[(1, 2)], &[x], ("aXb", true), &ctx)?;
                let two_wide = cx.new_string("a\u{4e2d}b\u{6771}c")?;
                check_splice(
                    cx,
                    two_wide,
                    &[(1, 2), (3, 4)],
                    &[dash],
                    ("a--b--c", true),
                    &ctx,
                )?;
                check_splice(
                    cx,
                    two_wide,
                    &[(1, 2), (3, 4)],
                    &[x, yy],
                    ("aXbYYc", true),
                    &ctx,
                )?;
                check_splice(cx, two_wide, &[(0, 5)], &[w], ("rust", true), &ctx)?;
                check_splice(cx, only_wide, &[(0, 3)], &[empty], ("", true), &ctx)?;

                // 6. Boundary lengths around the old FEW_UNITS (64): 1, 63, 64, 65, 100.
                for target_len in [1usize, 63, 64, 65, 100] {
                    // Latin-1 + wide replacement at index 0.
                    let base = cx.new_string(&"a".repeat(target_len))?;
                    let wide1 = cx.new_string("\u{4e2d}")?;
                    let want_w = format!("\u{4e2d}{}", "a".repeat(target_len - 1));
                    check_splice(cx, base, &[(0, 1)], &[wide1], (&want_w, false), &ctx)?;
                    // UTF-16 narrowing to Latin-1 of length `target_len`.
                    let base_w = cx.new_string(&want_w)?;
                    let ascii1 = cx.new_string("b")?;
                    let want_l1 = format!("b{}", "a".repeat(target_len - 1));
                    check_splice(cx, base_w, &[(0, 1)], &[ascii1], (&want_l1, true), &ctx)?;
                }

                // 7. Rope (CONS) inputs for both `s` and `with`.
                let p1 = cx.new_string("0123456789abc")?;
                let p2 = cx.new_string("def0123456789")?;
                let rope_s = cx.string_concat(p1, p2)?;
                let w1 = cx.new_string("東京_______")?;
                let w2 = cx.new_string("________!")?;
                let rope_w = cx.string_concat(w1, w2)?;
                check_splice(
                    cx,
                    rope_s,
                    &[(10, 21)],
                    &[rope_w],
                    ("0123456789東京_______________!56789", false),
                    &ctx,
                )?;

                cx.set_human_fast_paths(true);
                Ok(())
            })
            .unwrap();
        }
    }
}

#[test]
fn scalar_find_u8_swar_edges() {
    for len in 0..=40 {
        for target in [0x00u8, 0x01, 0x20, 0x7F, 0x80, 0x81, 0xFE, 0xFF] {
            let fill = target.wrapping_add(1);
            let mut buf = vec![fill; len];
            assert_eq!(
                search::scalar_find_u8(&buf, target),
                None,
                "miss len={len} target={target:#x}"
            );
            // Near-match bytes that differ only in bit 0 or bit 7 must not trigger false hits.
            if len >= 8 {
                buf[0] = target ^ 1;
                buf[len - 1] = target ^ 0x80;
                assert_eq!(
                    search::scalar_find_u8(&buf, target),
                    None,
                    "near len={len} target={target:#x}"
                );
                buf.fill(fill);
            }
            for pos in 0..len {
                buf[pos] = target;
                assert_eq!(
                    search::scalar_find_u8(&buf, target),
                    Some(pos),
                    "single len={len} pos={pos} target={target:#x}"
                );
                // Second match later in the buffer must still return the earliest index.
                if pos + 1 < len {
                    buf[len - 1] = target;
                    assert_eq!(
                        search::scalar_find_u8(&buf, target),
                        Some(pos),
                        "multi len={len} pos={pos} target={target:#x}"
                    );
                    buf[len - 1] = fill;
                }
                buf[pos] = fill;
            }
        }
    }
}

#[test]
fn adaptive_utf16_search_and_poll_parity() {
    let ks = kernels();
    // 1. Natural Japanese text (0 false hits on first unit), hit and miss.
    let jp_unit: Vec<u16> = "東京大阪京都名古屋札幌福岡仙台広島神戸横浜"
        .encode_utf16()
        .collect();
    let mut jp_hit = Vec::new();
    for _ in 0..8 {
        jp_hit.extend_from_slice(&jp_unit);
    }
    let target_hit: Vec<u16> = "日本語".encode_utf16().collect();
    let tail: Vec<u16> = "日本語検索対象テスト".encode_utf16().collect();
    let jp_hit_at = jp_hit.len();
    jp_hit.extend_from_slice(&tail);
    let target_miss: Vec<u16> = "漢字".encode_utf16().collect();

    // 2. 1 false hit then match, 2 false hits then switch to pair filter, and adversarial
    // repeated prefix crossing multiple POLL_UNITS boundaries.
    let mut one_false: Vec<u16> = vec![0x3042; 300];
    one_false[50] = 0x65E5; // '日' false hit
    one_false[51] = 0x3044;
    one_false[200] = 0x65E5;
    one_false[201] = 0x672C;
    one_false[202] = 0x8A9E;

    let mut adv: Vec<u16> = vec![0x3042; 900];
    adv[899] = 0x3044;
    let adv_needle: [u16; 2] = [0x3042, 0x3044];

    type U16Case<'a> = (&'a str, &'a [u16], &'a [u16], Option<usize>);
    let cases: &[U16Case<'_>] = &[
        ("jp_hit", &jp_hit, &target_hit, Some(jp_hit_at)),
        ("jp_miss", &jp_hit, &target_miss, None),
        ("one_false", &one_false, &target_hit, Some(200)),
        ("adversarial", &adv, &adv_needle, Some(898)),
    ];
    for &(label, hay, needle, expected) in cases {
        let want = run_steps(Kernel::scalar(), hay, needle, 0, Dir::Forward);
        assert_eq!(want.0, expected, "{label}");
        for &k in &ks {
            assert_eq!(
                run_steps(k, hay, needle, 0, Dir::Forward),
                want,
                "{label} {:?}",
                k.path()
            );
            for avail in [0usize, 1, 2, 5, 100] {
                let (res, polls, _) = run_budgeted(k, hay, needle, 0, avail);
                assert_eq!((res, polls), want, "{label} {:?} avail={avail}", k.path());
            }
        }
    }
}

#[test]
fn single_byte_fast_path_budget_parity() {
    let _one = super::calls::RUN_HOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    for len in [1usize, 15, 16, 63, 64, 255, 256, 257, 511, 512, 513, 800] {
        let text = "a".repeat(len);
        for from in [0usize, 1, 7] {
            if from >= len {
                continue;
            }
            let want_miss = ((len - from - 1) / search::POLL_UNITS) as i64;
            for fast in [true, false] {
                iso.cx.budget = 10_000;
                let got = iso
                    .with_cx(|cx| {
                        cx.set_human_fast_paths(fast);
                        let hay = cx.new_string(&text)?;
                        let needle = cx.new_string("Z")?;
                        cx.string_index_of(hay, needle, from)
                    })
                    .unwrap();
                assert_eq!(got, None);
                assert_eq!(
                    10_000 - iso.cx.budget,
                    want_miss,
                    "miss fast={fast} len={len} from={from}"
                );
            }
        }
        // Hit at boundary offsets 0, 255, 256, 257.
        for hit in [0usize, 255, 256, 257] {
            if hit >= len {
                continue;
            }
            let mut bytes = vec![b'a'; len];
            bytes[hit] = b'Z';
            let text_hit = core::str::from_utf8(&bytes).unwrap();
            let want_hit = (hit / search::POLL_UNITS) as i64;
            for fast in [true, false] {
                iso.cx.budget = 10_000;
                let got = iso
                    .with_cx(|cx| {
                        cx.set_human_fast_paths(fast);
                        let hay = cx.new_string(text_hit)?;
                        let needle = cx.new_string("Z")?;
                        cx.string_index_of(hay, needle, 0)
                    })
                    .unwrap();
                assert_eq!(got, Some(hit));
                assert_eq!(
                    10_000 - iso.cx.budget,
                    want_hit,
                    "hit fast={fast} len={len} hit={hit}"
                );
            }
        }
    }
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .unwrap();
}
