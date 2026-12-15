// ep9 code, not ported from ada-url (R38 D-5, D-10 and section 5.2: the pick, the force, the report and the twin tests of the 4 SIMD body tables).

//! The SIMD bodies of the port (R38 phase U5b, D-10, section 5.2): 4 body tables, each picked
//! once per process after a run-time test of its CPU feature, each body with a scalar twin
//! that gives the same answer.
//!
//! ```text
//!  table      ada source (v4.1.1)                               bodies (+ the scalar twin)     module
//!  url-tabs   src/unicode.cpp has_tabs_or_newline               swar sse2 ssse3 neon simd128   tabs.rs
//!  url-delim  src/helpers.cpp find_next_host_delimiter          sse2 ssse3 neon simd128        delim.rs
//!             and find_next_host_delimiter_special
//!  url-scan   src/parser.cpp:421-979 scan_plain_host,           sse2 ssse3 neon simd128        scan.rs
//!             scan_path_run, scan_query_run, scan_hash_run,
//!             authority_has_at
//!  url-pct    src/unicode_percent_encode.cpp                    ssse3 neon simd128             pct.rs
//!             percent_encode_suffix (48 bytes or more left)
//!
//!  test       x86-64   is_x86_feature_detected!("sse2"), ("ssse3")    (std caches the answer)
//!             aarch64  is_aarch64_feature_detected!("neon")           (little-endian targets)
//!             wasm32   simd128 is a build fact: the simd128 bodies are compiled only in a build
//!                      with the feature on (2 builds), and need no `unsafe`
//!  pick       one AtomicU8 per table, set at the first use of the table: the forced body of
//!             EP9_SIMD if its test gives true, else the best body whose test gives true
//!             (ssse3, sse2, neon, simd128; then swar for url-tabs, scalar for the others)
//!  force      EP9_SIMD, a comma list (the grammar of the hub, ep9_platform simd.rs):
//!               <table>=<body>   that table takes that body ("url-scan=sse2")
//!               <body>           every table that has a body of that name ("scalar": all 4)
//!             for each table the first <table>=<body> item decides, else the first bare
//!             <body> item that the table has; a body that the table does not have, or whose
//!             test gives false, gives the best body. So only report() proves a force
//!  report     report(): "SIMD-REPORT-URL target=<arch> sse2=yes|no ssse3=yes|no neon=yes|no
//!             simd128=yes|no url-tabs=<body> url-delim=<body> url-scan=<body> url-pct=<body>"
//! ```
//!
//! **The one `unsafe` form (R38 D-5, section 4.4, rule U-1).** The crate is
//! `#![deny(unsafe_code)]`; this module alone allows it, for one form: the call of a
//! `#[target_feature]` body (a safe function that only code with the same feature may call
//! without `unsafe`) from its dispatcher. A body is called only through a `Picked`, and a
//! `Picked` of a body exists only after the run-time test of that body's feature gave true
//! (`Picked::new`; the slots of `pick` hold only such bodies; the private module `key` holds
//! the field and the slots, so the compiler keeps any other code from making one). Each
//! `unsafe` block names that test in its `// SAFETY:` line. There is no raw pointer: a vector
//! is made from 2 little-endian `u64` words of a 16-byte window that `get` cut from the slice
//! (the `load` helpers below), so no body reads past the end of its input; a window that
//! `get` cannot give (never, by the loop bounds) makes the body return the scalar answer.
//! `tests/guards.rs` holds these rules on the text of the crate.
//!
//! **The twin tests (R38 section 5.2).** For every body that the host can run (with
//! `EP9_SIMD` set: only the body of the pick, so a VM job can force each body by name), each
//! function of its table against the scalar twin, the index and the flags or the bytes
//! exactly: part 1 every byte value at every position 0-64 of buffers of length 0-80 (and
//! the pair "/." ending at each position, alone and with a '#' last); part 2 seeded buffers
//! of length 0-4,096 with the stop bytes of the table placed at random (20,000 per body;
//! `EP9_URL_SIMD_TWIN_N` sets the count, 1,000,000 on the VM job; 200 under Miri); part 3
//! every string of the L1 data files (`tests/support/simd_twin.rs`). The fuzz target
//! `url_simd` runs the same compare (`fuzz_twin`, a `cargo fuzz build` only).
//!
//! The tables live here and not in the hub of `ep9_platform` (R38 section 5.2: `ep9_url` has
//! no dependency); at the join they move there (route URL-SIMD-HUB).
#![allow(
    unexpected_cfgs,
    reason = "cfg(fuzzing) of the twin hook comes only from cargo fuzz build (the lib.rs hooks)"
)]
#![cfg_attr(
    not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_endian = "little"),
        all(target_arch = "wasm32", target_feature = "simd128")
    )),
    allow(
        dead_code,
        unused_imports,
        reason = "a target with no vector body (wasm32 with simd128 off, others): the scalar twins run, the shared vector code has no caller"
    )
)]

pub(crate) mod delim;
pub(crate) mod pct;
pub(crate) mod scan;
pub(crate) mod tabs;

/// A body of a table. The values are those of the [`pick`] slots (0 is "not picked yet").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Body {
    /// The scalar twin: the byte or table loop of ada's build with no SIMD.
    Scalar = 1,
    /// 8 bytes a step in a `u64` (url-tabs only: ada's body for a target with no SIMD).
    Swar = 2,
    /// x86-64 SSE2.
    Sse2 = 3,
    /// x86-64 SSSE3 (`pshufb`).
    Ssse3 = 4,
    /// aarch64 NEON (Advanced SIMD).
    Neon = 5,
    /// wasm32 simd128 (new ep9 code: ada has no wasm body).
    Simd128 = 6,
}

impl Body {
    /// Every body, scalar first.
    pub(crate) const ALL: [Body; 6] = [
        Body::Scalar,
        Body::Swar,
        Body::Sse2,
        Body::Ssse3,
        Body::Neon,
        Body::Simd128,
    ];

    /// The `EP9_SIMD` and report name of the body.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Body::Scalar => "scalar",
            Body::Swar => "swar",
            Body::Sse2 => "sse2",
            Body::Ssse3 => "ssse3",
            Body::Neon => "neon",
            Body::Simd128 => "simd128",
        }
    }

    /// The body of a slot value.
    fn from_slot(v: u8) -> Option<Body> {
        Body::ALL.into_iter().find(|b| *b as u8 == v)
    }

    /// The run-time test of the body's feature (x86-64, aarch64) or the build fact (wasm32):
    /// whether this build and the running CPU can run the body.
    pub(crate) fn available(self) -> bool {
        match self {
            Body::Scalar | Body::Swar => true,
            Body::Sse2 => test_sse2(),
            Body::Ssse3 => test_ssse3(),
            Body::Neon => test_neon(),
            Body::Simd128 => cfg!(all(target_arch = "wasm32", target_feature = "simd128")),
        }
    }
}

/// x86-64: the run-time test of SSE2.
#[cfg(target_arch = "x86_64")]
fn test_sse2() -> bool {
    std::is_x86_feature_detected!("sse2")
}

/// x86-64: the run-time test of SSSE3.
#[cfg(target_arch = "x86_64")]
fn test_ssse3() -> bool {
    std::is_x86_feature_detected!("ssse3")
}

/// No SSE2 body off x86-64.
#[cfg(not(target_arch = "x86_64"))]
fn test_sse2() -> bool {
    false
}

/// No SSSE3 body off x86-64.
#[cfg(not(target_arch = "x86_64"))]
fn test_ssse3() -> bool {
    false
}

/// aarch64: the run-time test of NEON. The NEON bodies read a lane mask as a little-endian
/// word, so they build only on a little-endian target.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
fn test_neon() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
}

/// No NEON body off little-endian aarch64.
#[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
fn test_neon() -> bool {
    false
}

/// The 4 tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Table {
    /// `has_tabs_or_newline` (tabs.rs).
    Tabs,
    /// `find_next_host_delimiter`, `find_next_host_delimiter_special` (delim.rs).
    Delim,
    /// The 5 scanners of the fast paths (scan.rs).
    Scan,
    /// `percent_encode_suffix` (pct.rs).
    Pct,
}

impl Table {
    /// The 4 tables, in report order.
    pub(crate) const ALL: [Table; 4] = [Table::Tabs, Table::Delim, Table::Scan, Table::Pct];

    /// The `EP9_SIMD` and report name of the table.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Table::Tabs => "url-tabs",
            Table::Delim => "url-delim",
            Table::Scan => "url-scan",
            Table::Pct => "url-pct",
        }
    }

    /// Every body of the table, scalar first.
    pub(crate) const fn bodies(self) -> &'static [Body] {
        match self {
            Table::Tabs => &[
                Body::Scalar,
                Body::Swar,
                Body::Sse2,
                Body::Ssse3,
                Body::Neon,
                Body::Simd128,
            ],
            Table::Delim | Table::Scan => &[
                Body::Scalar,
                Body::Sse2,
                Body::Ssse3,
                Body::Neon,
                Body::Simd128,
            ],
            Table::Pct => &[Body::Scalar, Body::Ssse3, Body::Neon, Body::Simd128],
        }
    }

    /// The bodies the pick prefers, best first; the last one always passes its test.
    const fn best_order(self) -> &'static [Body] {
        match self {
            Table::Tabs => &[
                Body::Ssse3,
                Body::Sse2,
                Body::Neon,
                Body::Simd128,
                Body::Swar,
            ],
            Table::Delim | Table::Scan => &[
                Body::Ssse3,
                Body::Sse2,
                Body::Neon,
                Body::Simd128,
                Body::Scalar,
            ],
            Table::Pct => &[Body::Ssse3, Body::Neon, Body::Simd128, Body::Scalar],
        }
    }
}

pub(crate) use key::{Picked, pick};

/// The key to the SIMD bodies (rule U-1): [`Picked`], whose field only this module can read or
/// write, and the 4 pick slots, which only this module can store to. So a `Picked` of a body
/// comes only from [`Picked::new`] (its run-time test gave true), from [`Picked::SCALAR`] or
/// from a slot that only [`pick`] fills with such a body; the sibling modules of the bodies
/// (`tabs`, `delim`, `scan`, `pct`) and the rest of `simd` cannot make one (the compiler holds
/// it, as the field is private to `key`).
mod key {
    use core::sync::atomic::{AtomicU8, Ordering};

    use super::{Body, Table, choose};

    /// A body whose run-time test gave true: the only key to a SIMD body (module docs, rule U-1).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct Picked(Body);

    impl Picked {
        /// The scalar body (it has no test).
        pub(crate) const SCALAR: Picked = Picked(Body::Scalar);

        /// `body`, if its run-time test gives true on this CPU and build.
        pub(crate) fn new(body: Body) -> Option<Picked> {
            body.available().then_some(Picked(body))
        }

        /// The body.
        pub(crate) const fn body(self) -> Body {
            self.0
        }
    }

    /// The picked body of each table (`Body as u8`), 0 before the first pick. Only
    /// [`pick_slow`] writes them, and only with the body of a [`Picked`].
    static TABS: AtomicU8 = AtomicU8::new(0);
    static DELIM: AtomicU8 = AtomicU8::new(0);
    static SCAN: AtomicU8 = AtomicU8::new(0);
    static PCT: AtomicU8 = AtomicU8::new(0);

    /// The pick slot of `table`.
    fn slot(table: Table) -> &'static AtomicU8 {
        match table {
            Table::Tabs => &TABS,
            Table::Delim => &DELIM,
            Table::Scan => &SCAN,
            Table::Pct => &PCT,
        }
    }

    /// The body of `table` for this process: picked at the first use from the tests and from
    /// `EP9_SIMD` (module docs), then read from the table's slot.
    #[inline]
    pub(crate) fn pick(table: Table) -> Picked {
        match Body::from_slot(slot(table).load(Ordering::Relaxed)) {
            // The slot holds only the body of a Picked (pick_slow).
            Some(body) => Picked(body),
            None => pick_slow(table),
        }
    }

    /// The first pick of `table` (2 threads may both pick; they store the same value).
    #[cold]
    #[inline(never)]
    fn pick_slow(table: Table) -> Picked {
        let simd = std::env::var("EP9_SIMD").ok();
        let picked = choose(table, simd.as_deref());
        slot(table).store(picked.0 as u8, Ordering::Relaxed);
        picked
    }
}

/// The body of `table` for the `EP9_SIMD` value `simd`: the forced body if its test gives
/// true, else the best body whose test gives true.
fn choose(table: Table, simd: Option<&str>) -> Picked {
    let best = table
        .best_order()
        .iter()
        .copied()
        .find_map(Picked::new)
        .unwrap_or(Picked::SCALAR);
    forced_name(table, simd)
        .and_then(|name| table.bodies().iter().copied().find(|b| b.name() == name))
        .and_then(Picked::new)
        .unwrap_or(best)
}

/// The body name that `simd` forces for `table`, if any (the grammar of the module docs).
fn forced_name(table: Table, simd: Option<&str>) -> Option<&str> {
    let items = || {
        simd.into_iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|i| !i.is_empty())
    };
    items()
        .find_map(|i| {
            let (t, b) = i.split_once('=')?;
            (t.trim() == table.name()).then_some(b.trim())
        })
        .or_else(|| {
            items()
                .filter(|i| !i.contains('='))
                .find(|i| table.bodies().iter().any(|b| b.name() == *i))
        })
}

/// One line: the target, the test of each feature and the body of each table, as
/// `key=value` words (`SIMD-REPORT-URL target=aarch64 sse2=no ssse3=no neon=yes simd128=no
/// url-tabs=neon url-delim=neon url-scan=neon url-pct=neon`). A run that forces a body
/// prints it: a force that the CPU or the table cannot take is not an error, so only this
/// line proves it (R38 section 5.2).
pub fn report() -> String {
    let mut line = format!("SIMD-REPORT-URL target={}", std::env::consts::ARCH);
    for body in [Body::Sse2, Body::Ssse3, Body::Neon, Body::Simd128] {
        let yes = if body.available() { "yes" } else { "no" };
        line.push_str(&format!(" {}={yes}", body.name()));
    }
    for table in Table::ALL {
        line.push_str(&format!(" {}={}", table.name(), pick(table).body().name()));
    }
    line
}

/// The 16 bytes of `b` at `at` as 2 little-endian words (bytes 0-7, bytes 8-15), or `None`
/// when fewer than 16 bytes are left there: the safe load of every vector body (module docs).
#[inline]
fn words(b: &[u8], at: usize) -> Option<(u64, u64)> {
    let (lo, rest) = b.get(at..)?.split_first_chunk::<8>()?;
    let hi = rest.first_chunk::<8>()?;
    Some((u64::from_le_bytes(*lo), u64::from_le_bytes(*hi)))
}

/// The 16 bytes of a table as 2 little-endian words.
#[inline]
const fn table_words(t: &[u8; 16]) -> (u64, u64) {
    let [
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        b0,
        b1,
        b2,
        b3,
        b4,
        b5,
        b6,
        b7,
    ] = *t;
    (
        u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]),
        u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]),
    )
}

/// The x86-64 vector helpers of the bodies (SSE2, the base of SSSE3).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{__m128i, _mm_set_epi64x};

    /// The 16 bytes of `b` at `at` as a vector, or `None` when fewer are left (no pointer).
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load(b: &[u8], at: usize) -> Option<__m128i> {
        let (lo, hi) = super::words(b, at)?;
        Some(_mm_set_epi64x(hi as i64, lo as i64))
    }

    /// A 16-byte table as a vector.
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn table(t: &[u8; 16]) -> __m128i {
        let (lo, hi) = super::table_words(t);
        _mm_set_epi64x(hi as i64, lo as i64)
    }

    /// A 16-byte window of `scan.rs` (an array: no length test) as a vector.
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_window(w: &[u8; 16]) -> __m128i {
        table(w)
    }

    /// 2 8-byte words as one vector, `lo` in lanes 0-7 and `hi` in lanes 8-15: the short
    /// window of an input of 8-15 bytes (its first and its last 8 bytes, which overlap).
    #[target_feature(enable = "sse2")]
    #[inline]
    pub(super) fn load_pair(lo: &[u8; 8], hi: &[u8; 8]) -> __m128i {
        _mm_set_epi64x(
            u64::from_le_bytes(*hi) as i64,
            u64::from_le_bytes(*lo) as i64,
        )
    }
}

/// The aarch64 vector helpers of the NEON bodies.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, vcombine_u64, vcreate_u64, vget_lane_u64, vreinterpret_u64_u8,
        vreinterpretq_u8_u64, vreinterpretq_u16_u8, vshrn_n_u16,
    };

    /// The 16 bytes of `b` at `at` as a vector, or `None` when fewer are left (no pointer).
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load(b: &[u8], at: usize) -> Option<uint8x16_t> {
        let (lo, hi) = super::words(b, at)?;
        Some(vreinterpretq_u8_u64(vcombine_u64(
            vcreate_u64(lo),
            vcreate_u64(hi),
        )))
    }

    /// A 16-byte table as a vector.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn table(t: &[u8; 16]) -> uint8x16_t {
        let (lo, hi) = super::table_words(t);
        vreinterpretq_u8_u64(vcombine_u64(vcreate_u64(lo), vcreate_u64(hi)))
    }

    /// A 16-byte window of `scan.rs` (an array: no length test) as a vector.
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_window(w: &[u8; 16]) -> uint8x16_t {
        table(w)
    }

    /// 2 8-byte words as one vector, `lo` in lanes 0-7 and `hi` in lanes 8-15: the short
    /// window of an input of 8-15 bytes (its first and its last 8 bytes, which overlap).
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn load_pair(lo: &[u8; 8], hi: &[u8; 8]) -> uint8x16_t {
        vreinterpretq_u8_u64(vcombine_u64(
            vcreate_u64(u64::from_le_bytes(*lo)),
            vcreate_u64(u64::from_le_bytes(*hi)),
        ))
    }

    /// A compare result (each lane 0x00 or 0xFF) as 4 bits per lane in a word, lane `i` at
    /// bits `4i..4i+4`: ada `neon_nibble_bits` (`parser.cpp:337-340`) and `to_nibble_mask`
    /// with the integer "any" test (`helpers.cpp:217-228`; the double compare of
    /// `ADA_NEON_SAFE_ZERO_CHECK = 0` is wrong under flush-to-zero, R38 section 5.2).
    #[target_feature(enable = "neon")]
    #[inline]
    pub(super) fn nibble_bits(matches: uint8x16_t) -> u64 {
        vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
            matches,
        ))))
    }
}

/// The wasm32 simd128 vector helpers (a build with the feature on only, R38 section 5.2).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{u64x2, v128};

    /// The 16 bytes of `b` at `at` as a vector, or `None` when fewer are left (no pointer).
    #[inline]
    pub(super) fn load(b: &[u8], at: usize) -> Option<v128> {
        let (lo, hi) = super::words(b, at)?;
        Some(u64x2(lo, hi))
    }

    /// A 16-byte table as a vector.
    #[inline]
    pub(super) fn table(t: &[u8; 16]) -> v128 {
        let (lo, hi) = super::table_words(t);
        u64x2(lo, hi)
    }

    /// A 16-byte window of `scan.rs` (an array: no length test) as a vector.
    #[inline]
    pub(super) fn load_window(w: &[u8; 16]) -> v128 {
        table(w)
    }

    /// 2 8-byte words as one vector, `lo` in lanes 0-7 and `hi` in lanes 8-15: the short
    /// window of an input of 8-15 bytes (its first and its last 8 bytes, which overlap).
    #[inline]
    pub(super) fn load_pair(lo: &[u8; 8], hi: &[u8; 8]) -> v128 {
        u64x2(u64::from_le_bytes(*lo), u64::from_le_bytes(*hi))
    }
}

/// Compares body `p` of `table` with the scalar twin on `input` from `start` (each function
/// of the table): `Ok`, or the name of the first function whose answer differs. Never a
/// byte of the input (the "no case bytes" rule of the tests).
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(
    p: Picked,
    table: Table,
    input: &[u8],
    start: usize,
) -> Result<(), &'static str> {
    match table {
        Table::Tabs => tabs::twin(p, input, start),
        Table::Delim => delim::twin(p, input, start),
        Table::Scan => scan::twin(p, input, start),
        Table::Pct => pct::twin(p, input, start),
    }
}

/// The fuzz target `url_simd`: every body of every table that this CPU and build can run
/// against its scalar twin on `input` from `start` ([`twin`]); `Err` names the table, the
/// body and the function.
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_twin(input: &[u8], start: usize) -> Result<(), String> {
    for table in Table::ALL {
        for p in table.bodies().iter().copied().filter_map(Picked::new) {
            twin(p, table, input, start)
                .map_err(|f| format!("{} {} {f}", table.name(), p.body().name()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
pub(crate) mod tests {
    use super::*;

    /// The bodies of `table` that the twin tests run: every body but the scalar twin itself
    /// that this CPU and build can run, or with `EP9_SIMD` set only the body of the pick (the
    /// VM job forces each by name, the scalar twin too). Under Miri, not the bodies that Miri
    /// cannot run ([`miri_cannot_run`]). Under Miri the run-time test sees only the features
    /// of the build (std_detect), so the CI miri job runs 3 times: plain x86-64 (the sse2 arms
    /// without ssse3), x86-64 built with +ssse3 (the sse2 and ssse3 bodies: 15 unsafe arms, the
    /// 2 of the fast entry of url-scan with them) and the aarch64 target (the neon bodies but
    /// url-pct's: 6 arms), 21 of the 22.
    pub(crate) fn bodies_under_test(table: Table) -> Vec<Picked> {
        if std::env::var_os("EP9_SIMD").is_some() {
            return vec![pick(table)];
        }
        table
            .bodies()
            .iter()
            .copied()
            .filter(|b| *b != Body::Scalar)
            .filter(|b| !(cfg!(miri) && miri_cannot_run(table, *b)))
            .filter_map(Picked::new)
            .collect()
    }

    /// The bodies whose intrinsics Miri (nightly-2026-10-04) does not have (R38 section 9.5:
    /// a body Miri cannot run is left out there, as `cfg_attr(miri, ignore)` leaves out a
    /// test): the NEON body of url-pct (`vshlq_u8`, LLVM `aarch64.neon.ushl`). The twin tests
    /// outside Miri run it.
    fn miri_cannot_run(table: Table, body: Body) -> bool {
        table == Table::Pct && body == Body::Neon
    }

    /// A small fixed-seed generator (splitmix64), the form of the other seeded tests.
    pub(crate) struct Rng(pub(crate) u64);

    impl Rng {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        pub(crate) fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// Runs [`twin`] for every body under test of every table on one input, and panics with
    /// the part, the case number, the table, the body and the function on a difference.
    pub(crate) fn check_all(part: &str, case: usize, input: &[u8], start: usize) {
        check_tables(&Table::ALL, part, case, input, start);
    }

    /// [`check_all`] for some tables.
    pub(crate) fn check_tables(
        tables: &[Table],
        part: &str,
        case: usize,
        input: &[u8],
        start: usize,
    ) {
        for &table in tables {
            for p in bodies_under_test(table) {
                if let Err(f) = twin(p, table, input, start) {
                    panic!(
                        "{part}: case {case} (length {}, start {start}): {} body {} differs from \
                         the scalar twin in {f}",
                        input.len(),
                        table.name(),
                        p.body().name()
                    );
                }
            }
        }
    }

    /// The report line, printed once by each twin test (the VM job keeps it).
    fn print_report(part: &str) {
        println!("{part}: {}", report());
    }

    /// The clean bytes of the part 1 buffers: no table stops at them (letters, digits, `.`,
    /// `-`; an upper-case letter and `x` for the host flags).
    const CLEAN: &[u8] = b"ab.Xx-9z";

    /// Twin part 1 (R38 section 5.2): every byte value at every position 0-64 of buffers of
    /// length 0-80 of clean bytes, and at each position the pair "/." ending there, alone and
    /// with a '#' last; from start 0, and from start 7 for url-delim and url-scan (the
    /// scanners start after "http://"; url-tabs and url-pct read `input[start..]`, a shorter
    /// buffer of this part). Under Miri (an interpreter: minutes, not seconds): the lengths
    /// 15-17, 32, 33 and 48, the positions at the window and word edges, the stop bytes and 6
    /// others, 2 of each 3 of them at a position (the third left out turns with the position
    /// and the length, so a position that 2 lengths share meets every value).
    #[test]
    fn twin_part1_exhaustive_small() {
        print_report("twin_part1_exhaustive_small");
        let lens: Vec<usize> = if cfg!(miri) {
            vec![15, 16, 17, 32, 33, 48]
        } else {
            (0..=80).collect()
        };
        let values: Vec<u8> = if cfg!(miri) {
            (0..=255u8)
                .filter(|v| b"\t\n\r\x00\x7f\x80\xff #%/:?@[\\]^`{}\"<>'|Ax".contains(v))
                .collect()
        } else {
            (0..=255).collect()
        };
        let mut case = 0;
        for (li, &len) in lens.iter().enumerate() {
            let base: Vec<u8> = (0..len).map(|k| CLEAN[k % CLEAN.len()]).collect();
            let positions: Vec<usize> = if cfg!(miri) {
                let edges = [0, 7, 8, 15, 16, 31, 32, len.saturating_sub(1)];
                (0..len).filter(|p| edges.contains(p)).collect()
            } else {
                (0..len.min(65)).collect()
            };
            let mut check = |buf: &[u8]| {
                check_all("twin part 1", case, buf, 0);
                if len > 7 {
                    check_tables(&[Table::Delim, Table::Scan], "twin part 1", case, buf, 7);
                }
                case += 1;
            };
            for pos in positions {
                for (i, &v) in values.iter().enumerate() {
                    if cfg!(miri) && i % 3 == (pos + li) % 3 {
                        continue;
                    }
                    let mut buf = base.clone();
                    buf[pos] = v;
                    check(&buf);
                }
                // 2 bytes and a stop that one changed byte never puts together: "/." ending at
                // pos (a dot segment across a window edge, or from the last lane into the
                // tail), alone and with a '#' at the end (the stop of a tail window past it).
                if pos >= 1 {
                    let mut buf = base.clone();
                    buf[pos - 1] = b'/';
                    buf[pos] = b'.';
                    check(&buf);
                    if len - 1 > pos {
                        buf[len - 1] = b'#';
                        check(&buf);
                    }
                }
            }
        }
        println!(
            "twin_part1_exhaustive_small: {case} buffers, start 0 (and 7 for url-delim, url-scan)"
        );
    }

    /// The stop bytes of the 4 tables (and the host flag bytes), for part 2.
    const STOPS: &[u8] = b"\t\n\r\x00\x1f\x20\x7f\x80\xff#%/:?@[\\]^`{}\"<>'|;=&+,$!";

    /// The number of part 2 buffers per body: `EP9_URL_SIMD_TWIN_N`, else 20,000 (200 under
    /// Miri).
    fn part2_count() -> usize {
        let default = if cfg!(miri) { 200 } else { 20_000 };
        std::env::var("EP9_URL_SIMD_TWIN_N")
            .ok()
            .and_then(|v| v.trim().replace('_', "").parse().ok())
            .unwrap_or(default)
    }

    /// One part 2 buffer: length 0-`max`, clean bytes of one of 3 alphabets, then 0-4 stop
    /// bytes at random places (a stop byte from the list above, or any byte), and a start.
    pub(crate) fn part2_buffer(rng: &mut Rng, max: usize) -> (Vec<u8>, usize) {
        const ALPHABETS: [&[u8]; 3] = [
            b"abcdefghijklmnopqrstuvwyz0123456789.-",
            b"aAbBxXzZ09.-_~!$&()*+,;=",
            b"a.b/c.d/./e",
        ];
        let len = rng.below(max + 1);
        let alphabet = ALPHABETS[rng.below(ALPHABETS.len())];
        let mut buf: Vec<u8> = (0..len)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect();
        if len > 0 {
            for _ in 0..rng.below(5) {
                let at = rng.below(len);
                buf[at] = if rng.below(4) == 0 {
                    rng.next() as u8
                } else {
                    STOPS[rng.below(STOPS.len())]
                };
            }
        }
        let start = match rng.below(4) {
            0 => 0,
            1 => len.min(7),
            _ => rng.below(len + 1),
        };
        (buf, start)
    }

    /// Twin part 2 (R38 section 5.2): seeded buffers of length 0-4,096 (0-160 under Miri),
    /// [`part2_count`] of them, each through every body under test of every table.
    #[test]
    fn twin_part2_random() {
        print_report("twin_part2_random");
        let n = part2_count();
        let max = if cfg!(miri) { 160 } else { 4096 };
        let mut rng = Rng(0x5EED_0038_005B_0002);
        for case in 0..n {
            let (buf, start) = part2_buffer(&mut rng, max);
            check_all("twin part 2", case, &buf, start);
        }
        println!("twin_part2_random: {n} buffers of length 0-{max}");
    }

    #[test]
    fn force_grammar() {
        // A pair beats a bare name; a bare name that the table has; the first of each.
        assert_eq!(
            forced_name(Table::Scan, Some("url-scan=sse2,neon")),
            Some("sse2")
        );
        assert_eq!(
            forced_name(Table::Scan, Some("neon, url-scan = ssse3")),
            Some("ssse3")
        );
        assert_eq!(
            forced_name(Table::Tabs, Some("url-scan=sse2,swar")),
            Some("swar")
        );
        assert_eq!(
            forced_name(Table::Scan, Some("swar,scalar")),
            Some("scalar")
        );
        assert_eq!(forced_name(Table::Pct, Some("sse2")), None);
        assert_eq!(forced_name(Table::Pct, Some("")), None);
        assert_eq!(forced_name(Table::Pct, None), None);
        // A force that the table or the CPU cannot take gives the best body.
        let best = |t: Table| choose(t, None);
        assert_eq!(choose(Table::Pct, Some("sse2")), best(Table::Pct));
        assert_eq!(
            choose(Table::Scan, Some("url-scan=nope")),
            best(Table::Scan)
        );
        for table in Table::ALL {
            assert_eq!(choose(table, Some("scalar")), Picked::SCALAR);
            for &body in table.bodies() {
                let want = Picked::new(body).unwrap_or(best(table));
                let pair = format!("{}={}", table.name(), body.name());
                assert_eq!(choose(table, Some(&pair)), want, "{pair}");
                assert_eq!(choose(table, Some(body.name())), want, "{}", body.name());
            }
        }
        assert_eq!(
            choose(Table::Tabs, Some("swar")).body(),
            Body::Swar,
            "swar has no test"
        );
    }

    #[test]
    fn the_best_body_passes_its_test() {
        for table in Table::ALL {
            let order = table.best_order();
            assert!(
                order.last().is_some_and(|b| b.available()),
                "{}",
                table.name()
            );
            for b in order {
                assert!(table.bodies().contains(b), "{} {}", table.name(), b.name());
            }
            assert_eq!(table.bodies().first(), Some(&Body::Scalar));
        }
        // Each available body of a target is the pick of a host with nothing forced.
        if cfg!(all(target_arch = "aarch64", target_endian = "little")) && Body::Neon.available() {
            for table in Table::ALL {
                assert_eq!(choose(table, None).body(), Body::Neon, "{}", table.name());
            }
        }
        if cfg!(all(target_arch = "wasm32", target_feature = "simd128")) {
            for table in Table::ALL {
                assert_eq!(
                    choose(table, None).body(),
                    Body::Simd128,
                    "{}",
                    table.name()
                );
            }
        }
    }

    #[test]
    fn report_line() {
        let line = report();
        let words: Vec<&str> = line.split(' ').collect();
        assert_eq!(words.first(), Some(&"SIMD-REPORT-URL"));
        assert_eq!(
            words.get(1),
            Some(&format!("target={}", std::env::consts::ARCH).as_str())
        );
        let keys: Vec<&str> = words
            .iter()
            .skip(2)
            .map(|w| w.split('=').next().unwrap())
            .collect();
        assert_eq!(
            keys,
            [
                "sse2",
                "ssse3",
                "neon",
                "simd128",
                "url-tabs",
                "url-delim",
                "url-scan",
                "url-pct"
            ]
        );
        for table in Table::ALL {
            let want = format!("{}={}", table.name(), pick(table).body().name());
            assert!(words.contains(&want.as_str()), "{want}");
        }
    }

    /// R38 section 5.2 (critic REPO-14): a simd128 intrinsic compiles also with the feature
    /// off, so the "off" build must show that it runs no simd128 body.
    #[cfg(not(target_feature = "simd128"))]
    #[test]
    fn a_build_without_simd128_runs_no_simd128_body() {
        let line = report();
        assert!(line.contains(" simd128=no "), "{line}");
        assert!(!line.contains("=simd128"), "{line}");
        assert!(!Body::Simd128.available());
    }

    #[test]
    fn words_cut_from_the_slice() {
        let b: Vec<u8> = (0..40u8).collect();
        assert_eq!(
            words(&b, 0),
            Some((0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908))
        );
        assert_eq!(words(&b, 24).map(|w| w.1), Some(0x2726_2524_2322_2120));
        assert_eq!(words(&b, 25), None);
        assert_eq!(words(&b, 99), None);
        assert_eq!(
            table_words(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 9, 10, 0, 0, 13, 0, 0]),
            (1, 0x0000_0d00_000a_0900)
        );
    }
}
