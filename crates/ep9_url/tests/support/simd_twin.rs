// ep9 code, not ported from ada-url (R38 section 5.2: part 3 of the SIMD twin test).

//! Part 3 of the SIMD twin test (R38 section 5.2, phase U5b): every string of the L1 data
//! files (the 10 files of `fast_paths.rs`, each string once) through every body under test of
//! every SIMD table, against the scalar twin (`simd::tests::check_all`; parts 1 and 2 are in
//! `src/simd/mod.rs`). Each string is scanned from 0, from 7, and from the byte after its
//! first `//` (where the authority scanners start in a parse).

use super::fast_paths::l1_strings;
use super::wpt_dir;
use crate::simd;

#[test]
#[cfg_attr(miri, ignore = "reads the data files: Miri runs parts 1 and 2")]
fn twin_part3_l1_corpus() {
    let Some(dir) = wpt_dir("twin_part3_l1_corpus") else {
        return;
    };
    println!("twin_part3_l1_corpus: {}", simd::report());
    let strings = l1_strings(&dir);
    let mut runs = 0usize;
    for (case, s) in strings.iter().enumerate() {
        let after_slashes = s.windows(2).position(|w| w == b"//").map(|p| p + 2);
        let mut starts = vec![0, s.len().min(7)];
        starts.extend(after_slashes);
        starts.dedup();
        for start in starts {
            simd::tests::check_all("twin part 3", case, s, start);
            runs += 1;
        }
    }
    assert!(strings.len() > 5_000, "{} L1 strings", strings.len());
    println!(
        "twin_part3_l1_corpus: {} strings, {runs} runs",
        strings.len()
    );
}
