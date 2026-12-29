//! SIMD dispatch (rule 116; plan v19 §5 SIMD-DISPATCH): one CPU detection per process, one
//! body table per hot loop, and the `EP9_SIMD=` force for test runs.
//!
//! ```text
//! features()  one detection per process into an AtomicU8 bitset
//!               x86-64   AVX2 | SHA_NI (SHA + SSE4.1 + SSSE3) | AVX512_POPCNT (AVX-512 F + VL + VPOPCNTDQ)
//!               aarch64  NEON | SHA2
//!               wasm32   SIMD128: a build fact (cfg(target_feature = "simd128")), not a run-time test:
//!                        a module with SIMD opcodes does not validate on an engine without them,
//!                        so "detect and dispatch" on wasm = 2 builds and the loader picks one
//! a table     one AtomicU8 per table holds the picked body (0 before the first pick);
//!             the first read of any table picks all of them, once, from the bitset and the env
//!   SEARCH    scalar, sse2, avx2, neon, simd128    the bodies: ep9_vm string/search.rs
//!   JSON      scalar, swar, sse2, avx2, neon, simd128    the bodies: ep9_vm string/json_quote.rs
//!   JSON-PARSE  scalar, sse2, avx2, neon, simd128  the bodies: ep9_vm string/json_scan.rs
//!   SHA256    scalar, sha-ni, armv8-sha2           the bodies: here; the slot: ep9_bytecode sha256.rs
//!             (sha256_slot_body: the value to set, None for scalar = leave the slot unset)
//! report()    one line: the target, each feature bit and the body of every table (never inside a
//!             timed run): "SIMD-REPORT target=<arch> avx2=yes|no ... search=<body> json=<body>
//!             sha256=<body> json-parse=<body>"
//! ```
//!
//! Each SIMD body is a leaf: it has no GC point, takes no lock and calls nothing but its own
//! helpers and the scalar body. No SIMD body is called from T1 or AOT code (`ep9_masm` and
//! `ep9_unit` do not name this module). A body that the CPU or the build does not have is
//! never picked: [`Body::available`] reads the bitset, and the pick falls back to the best
//! body that is there. That check is what makes the `unsafe` calls of the bodies sound.
//!
//! **The force.** `EP9_SIMD` is a comma list, read once at the first pick:
//!
//! | item | meaning |
//! |---|---|
//! | `<table>=<body>` | that table takes that body (`search=sse2`, `json=swar`, `sha256=sha-ni`) |
//! | `<body>` | every table that has a body of that name takes it (`scalar` forces every table) |
//!
//! For each table the first of these that is set decides: a `<table>=<body>` item of
//! `EP9_SIMD`, then the old name of the table (`EP9_SIMD_SEARCH`, `EP9_SIMD_JSON`: they keep
//! their meaning), then the first bare `<body>` item that names a body of the table. A name
//! that the table has but the CPU or the build does not, or a name that the table does not
//! have, gives the best body (as the old names did). So a force is proved only by
//! [`report`]: each run that forces a body prints that line.
//!
//! The file uses only `core` and `std` (no crate item), so a standalone build of it proves the
//! wasm32 forms: `ep9_platform` itself does not build for wasm32.
//!
//! The SHA-NI and ARMv8 SHA2 bodies follow the round and message-schedule order of the
//! RustCrypto `sha2` 0.11.1 backends (`src/sha256/x86_sha.rs`, `src/sha256/aarch64_sha2.rs`);
//! learned, not copied (M6-ORCH-858).

use core::sync::atomic::{AtomicU8, Ordering};

// ---- the features --------------------------------------------------------------------------

/// x86-64: AVX2.
pub const AVX2: u8 = 1 << 0;
/// x86-64: the SHA extensions with SSE4.1 and SSSE3 (the SHA-NI body needs all three).
pub const SHA_NI: u8 = 1 << 1;
/// x86-64: AVX-512 F, VL and VPOPCNTDQ (the sweep bitmap bodies of SWEEP-LEAN).
pub const AVX512_POPCNT: u8 = 1 << 2;
/// aarch64: Advanced SIMD (NEON).
pub const NEON: u8 = 1 << 3;
/// aarch64: the SHA-256 instructions (FEAT_SHA256).
pub const SHA2: u8 = 1 << 4;
/// wasm32: simd128, on for the whole build.
pub const SIMD128: u8 = 1 << 5;
/// Set in [`FEATURES`] once the detection ran.
const READY: u8 = 1 << 7;

/// Every feature bit with its report key.
pub const FEATURE_NAMES: [(u8, &str); 6] = [
    (AVX2, "avx2"),
    (SHA_NI, "sha_ni"),
    (AVX512_POPCNT, "avx512_popcnt"),
    (NEON, "neon"),
    (SHA2, "sha2"),
    (SIMD128, "simd128"),
];

/// The detected feature bits, with [`READY`]; 0 before the first detection.
static FEATURES: AtomicU8 = AtomicU8::new(0);

/// The feature bits of this CPU and build, detected once per process.
#[inline]
pub fn features() -> u8 {
    let f = FEATURES.load(Ordering::Relaxed);
    if f & READY != 0 {
        f & !READY
    } else {
        detect_features()
    }
}

/// Whether this CPU and build have every feature of `bits`.
#[inline]
pub fn has(bits: u8) -> bool {
    features() & bits == bits
}

#[cold]
#[inline(never)]
fn detect_features() -> u8 {
    let f = cpu_features();
    // Two threads may both detect; they store the same value.
    FEATURES.store(f | READY, Ordering::Relaxed);
    f
}

#[cfg(target_arch = "x86_64")]
fn cpu_features() -> u8 {
    let mut f = 0;
    if std::is_x86_feature_detected!("avx2") {
        f |= AVX2;
    }
    if std::is_x86_feature_detected!("sha")
        && std::is_x86_feature_detected!("sse4.1")
        && std::is_x86_feature_detected!("ssse3")
    {
        f |= SHA_NI;
    }
    if std::is_x86_feature_detected!("avx512f")
        && std::is_x86_feature_detected!("avx512vl")
        && std::is_x86_feature_detected!("avx512vpopcntdq")
    {
        f |= AVX512_POPCNT;
    }
    f
}

#[cfg(target_arch = "aarch64")]
fn cpu_features() -> u8 {
    let mut f = 0;
    if std::arch::is_aarch64_feature_detected!("neon") {
        f |= NEON;
        if std::arch::is_aarch64_feature_detected!("sha2") {
            f |= SHA2;
        }
    }
    f
}

#[cfg(target_arch = "wasm32")]
fn cpu_features() -> u8 {
    if cfg!(target_feature = "simd128") {
        SIMD128
    } else {
        0
    }
}

#[cfg(not(any(
    target_arch = "x86_64",
    target_arch = "aarch64",
    target_arch = "wasm32"
)))]
fn cpu_features() -> u8 {
    0
}

/// True where the NEON search bodies of `ep9_vm` build: `neon` on for the whole build and a
/// little-endian target (their mask puts unit `i` at bits `4i..4i+4` only there).
const NEON_SEARCH_BUILD: bool = cfg!(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
));

// ---- the tables ----------------------------------------------------------------------------

/// A body of one table.
pub trait Body: Copy + Eq + core::fmt::Debug + 'static {
    /// The table name in `EP9_SIMD` (`search`, `json`, `sha256`).
    const TABLE: &'static str;
    /// Every body of the table, scalar first.
    fn all() -> &'static [Self];
    /// The bodies the pick prefers, widest first.
    fn best_order() -> &'static [Self];
    /// The body when none of [`Body::best_order`] is there.
    fn fallback() -> Self;
    /// The `EP9_SIMD` name of the body.
    fn name(self) -> &'static str;
    /// Whether this build and the running CPU can run the body.
    fn available(self) -> bool;
}

/// The bodies of the first-unit scan of the string search (`ep9_vm` `string/search.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum SearchBody {
    Scalar = 1,
    Sse2 = 2,
    Avx2 = 3,
    Neon = 4,
    Simd128 = 5,
}

impl SearchBody {
    /// Every body, in order.
    pub const ALL: [SearchBody; 5] = [
        SearchBody::Scalar,
        SearchBody::Sse2,
        SearchBody::Avx2,
        SearchBody::Neon,
        SearchBody::Simd128,
    ];

    /// The `EP9_SIMD` and `EP9_SIMD_SEARCH` name of the body.
    pub const fn name(self) -> &'static str {
        match self {
            SearchBody::Scalar => "scalar",
            SearchBody::Sse2 => "sse2",
            SearchBody::Avx2 => "avx2",
            SearchBody::Neon => "neon",
            SearchBody::Simd128 => "simd128",
        }
    }

    /// Whether this build and the running CPU can run the body.
    pub fn available(self) -> bool {
        match self {
            SearchBody::Scalar => true,
            // SSE2 is part of the x86-64 base.
            SearchBody::Sse2 => cfg!(target_arch = "x86_64"),
            SearchBody::Avx2 => has(AVX2),
            SearchBody::Neon => NEON_SEARCH_BUILD && has(NEON),
            SearchBody::Simd128 => cfg!(target_arch = "wasm32") && has(SIMD128),
        }
    }
}

impl Body for SearchBody {
    const TABLE: &'static str = "search";
    fn all() -> &'static [Self] {
        &SearchBody::ALL
    }
    fn best_order() -> &'static [Self] {
        &[
            SearchBody::Avx2,
            SearchBody::Sse2,
            SearchBody::Neon,
            SearchBody::Simd128,
        ]
    }
    fn fallback() -> Self {
        SearchBody::Scalar
    }
    fn name(self) -> &'static str {
        SearchBody::name(self)
    }
    fn available(self) -> bool {
        SearchBody::available(self)
    }
}

/// The bodies of QuoteJSONString (`ep9_vm` `string/json_quote.rs`); `Scalar` is the reference
/// per-unit loop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum JsonBody {
    /// The reference: the per-unit loop.
    Scalar = 1,
    /// u64 lanes: 8 bytes or 4 UTF-16 units per step.
    Swar = 2,
    Sse2 = 3,
    Avx2 = 4,
    Neon = 5,
    Simd128 = 6,
}

impl JsonBody {
    /// Every body, in order.
    pub const ALL: [JsonBody; 6] = [
        JsonBody::Scalar,
        JsonBody::Swar,
        JsonBody::Sse2,
        JsonBody::Avx2,
        JsonBody::Neon,
        JsonBody::Simd128,
    ];

    /// The `EP9_SIMD` and `EP9_SIMD_JSON` name of the body.
    pub const fn name(self) -> &'static str {
        match self {
            JsonBody::Scalar => "scalar",
            JsonBody::Swar => "swar",
            JsonBody::Sse2 => "sse2",
            JsonBody::Avx2 => "avx2",
            JsonBody::Neon => "neon",
            JsonBody::Simd128 => "simd128",
        }
    }

    /// Whether this build and the running CPU can run the body.
    pub fn available(self) -> bool {
        match self {
            JsonBody::Scalar | JsonBody::Swar => true,
            // SSE2 is part of the x86-64 base.
            JsonBody::Sse2 => cfg!(target_arch = "x86_64"),
            JsonBody::Avx2 => has(AVX2),
            JsonBody::Neon => cfg!(target_arch = "aarch64") && has(NEON),
            JsonBody::Simd128 => cfg!(target_arch = "wasm32") && has(SIMD128),
        }
    }
}

impl Body for JsonBody {
    const TABLE: &'static str = "json";
    fn all() -> &'static [Self] {
        &JsonBody::ALL
    }
    fn best_order() -> &'static [Self] {
        &[
            JsonBody::Avx2,
            JsonBody::Sse2,
            JsonBody::Neon,
            JsonBody::Simd128,
        ]
    }
    fn fallback() -> Self {
        JsonBody::Swar
    }
    fn name(self) -> &'static str {
        JsonBody::name(self)
    }
    fn available(self) -> bool {
        JsonBody::available(self)
    }
}

/// The bodies that read the text of a JSON.parse (`ep9_vm` `string/json_scan.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum JsonParseBody {
    /// No vector instruction: 8 one-byte units in a u64, or one two-byte unit, per step.
    Scalar = 1,
    Sse2 = 2,
    /// As `Sse2`, and AVX2 for the rest of a long string.
    Avx2 = 3,
    Neon = 4,
    Simd128 = 5,
}

impl JsonParseBody {
    /// Every body, in order.
    pub const ALL: [JsonParseBody; 5] = [
        JsonParseBody::Scalar,
        JsonParseBody::Sse2,
        JsonParseBody::Avx2,
        JsonParseBody::Neon,
        JsonParseBody::Simd128,
    ];

    /// The `EP9_SIMD` name of the body.
    pub const fn name(self) -> &'static str {
        match self {
            JsonParseBody::Scalar => "scalar",
            JsonParseBody::Sse2 => "sse2",
            JsonParseBody::Avx2 => "avx2",
            JsonParseBody::Neon => "neon",
            JsonParseBody::Simd128 => "simd128",
        }
    }

    /// Whether this build and the running CPU can run the body.
    pub fn available(self) -> bool {
        match self {
            JsonParseBody::Scalar => true,
            // SSE2 is part of the x86-64 base.
            JsonParseBody::Sse2 => cfg!(target_arch = "x86_64"),
            JsonParseBody::Avx2 => has(AVX2),
            JsonParseBody::Neon => NEON_SEARCH_BUILD && has(NEON),
            JsonParseBody::Simd128 => cfg!(target_arch = "wasm32") && has(SIMD128),
        }
    }
}

impl Body for JsonParseBody {
    const TABLE: &'static str = "json-parse";
    fn all() -> &'static [Self] {
        &JsonParseBody::ALL
    }
    fn best_order() -> &'static [Self] {
        &[
            JsonParseBody::Avx2,
            JsonParseBody::Sse2,
            JsonParseBody::Neon,
            JsonParseBody::Simd128,
        ]
    }
    fn fallback() -> Self {
        JsonParseBody::Scalar
    }
    fn name(self) -> &'static str {
        JsonParseBody::name(self)
    }
    fn available(self) -> bool {
        JsonParseBody::available(self)
    }
}

/// The SHA-256 block bodies (FIPS 180-4 compression over whole 64-byte blocks).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Sha256Body {
    /// Portable Rust, the loop of `ep9_bytecode` `sha256.rs` `compress`.
    Scalar = 1,
    /// x86-64 SHA extensions (`sha256rnds2`, `sha256msg1`, `sha256msg2`).
    ShaNi = 2,
    /// aarch64 FEAT_SHA256 (`sha256h`, `sha256h2`, `sha256su0`, `sha256su1`).
    ArmSha2 = 3,
}

impl Sha256Body {
    /// Every body, in order.
    pub const ALL: [Sha256Body; 3] = [Sha256Body::Scalar, Sha256Body::ShaNi, Sha256Body::ArmSha2];

    /// The `EP9_SIMD` name of the body.
    pub const fn name(self) -> &'static str {
        match self {
            Sha256Body::Scalar => "scalar",
            Sha256Body::ShaNi => "sha-ni",
            Sha256Body::ArmSha2 => "armv8-sha2",
        }
    }

    /// Whether this build and the running CPU can run the body.
    pub fn available(self) -> bool {
        match self {
            Sha256Body::Scalar => true,
            Sha256Body::ShaNi => cfg!(target_arch = "x86_64") && has(SHA_NI),
            Sha256Body::ArmSha2 => cfg!(target_arch = "aarch64") && has(SHA2),
        }
    }

    /// The block function of the body, if this CPU and build have it. This is the only way to
    /// get a SIMD body as a safe function: it is handed out only after the check.
    pub fn blocks(self) -> Option<Sha256Blocks> {
        if !self.available() {
            return None;
        }
        Some(match self {
            #[cfg(target_arch = "x86_64")]
            Sha256Body::ShaNi => sha256_sha_ni,
            #[cfg(target_arch = "aarch64")]
            Sha256Body::ArmSha2 => sha256_armv8,
            _ => sha256_scalar,
        })
    }
}

impl Body for Sha256Body {
    const TABLE: &'static str = "sha256";
    fn all() -> &'static [Self] {
        &Sha256Body::ALL
    }
    fn best_order() -> &'static [Self] {
        &[Sha256Body::ShaNi, Sha256Body::ArmSha2]
    }
    fn fallback() -> Self {
        Sha256Body::Scalar
    }
    fn name(self) -> &'static str {
        Sha256Body::name(self)
    }
    fn available(self) -> bool {
        Sha256Body::available(self)
    }
}

/// The body of table `B` for the values of `EP9_SIMD` (`simd`) and of the table's old name
/// (`old`): the forced body if this CPU and build have it, else the best one that they have
/// (the module doc gives the order).
pub fn pick<B: Body>(simd: Option<&str>, old: Option<&str>) -> B {
    let best = B::best_order()
        .iter()
        .copied()
        .find(|b| b.available())
        .unwrap_or_else(B::fallback);
    forced_name::<B>(simd, old)
        .and_then(|v| B::all().iter().copied().find(|b| b.name() == v))
        .filter(|b| b.available())
        .unwrap_or(best)
}

/// The body name that `EP9_SIMD` or the old name forces for table `B`, if any.
fn forced_name<'a, B: Body>(simd: Option<&'a str>, old: Option<&'a str>) -> Option<&'a str> {
    let items = || {
        simd.into_iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|i| !i.is_empty())
    };
    let pair = items().find_map(|i| {
        let (t, b) = i.split_once('=')?;
        (t.trim() == B::TABLE).then_some(b.trim())
    });
    pair.or(old.map(str::trim)).or_else(|| {
        items()
            .filter(|i| !i.contains('='))
            .find(|i| B::all().iter().any(|b| b.name() == *i))
    })
}

/// The picked body of each table (`Body as u8`), 0 before the first pick.
static SEARCH: AtomicU8 = AtomicU8::new(0);
static JSON: AtomicU8 = AtomicU8::new(0);
static SHA256: AtomicU8 = AtomicU8::new(0);
static JSON_PARSE: AtomicU8 = AtomicU8::new(0);

/// The body of each table, picked at once.
#[derive(Clone, Copy, Debug)]
struct Picks {
    search: SearchBody,
    json: JsonBody,
    sha256: Sha256Body,
    json_parse: JsonParseBody,
}

/// Picks the body of every table from the bitset and the env, once per process (two threads
/// may both pick; they store the same values).
#[cold]
#[inline(never)]
fn pick_tables() -> Picks {
    let simd = std::env::var("EP9_SIMD").ok();
    let search_old = std::env::var("EP9_SIMD_SEARCH").ok();
    let json_old = std::env::var("EP9_SIMD_JSON").ok();
    let p = Picks {
        search: pick(simd.as_deref(), search_old.as_deref()),
        json: pick(simd.as_deref(), json_old.as_deref()),
        sha256: pick(simd.as_deref(), None),
        json_parse: pick(simd.as_deref(), None),
    };
    SEARCH.store(p.search as u8, Ordering::Relaxed);
    JSON.store(p.json as u8, Ordering::Relaxed);
    SHA256.store(p.sha256 as u8, Ordering::Relaxed);
    JSON_PARSE.store(p.json_parse as u8, Ordering::Relaxed);
    p
}

/// The body of the SEARCH table for this process.
#[inline]
pub fn search() -> SearchBody {
    match SEARCH.load(Ordering::Relaxed) {
        2 => SearchBody::Sse2,
        3 => SearchBody::Avx2,
        4 => SearchBody::Neon,
        5 => SearchBody::Simd128,
        1 => SearchBody::Scalar,
        _ => pick_tables().search,
    }
}

/// The body of the JSON table for this process.
#[inline]
pub fn json() -> JsonBody {
    match JSON.load(Ordering::Relaxed) {
        1 => JsonBody::Scalar,
        2 => JsonBody::Swar,
        3 => JsonBody::Sse2,
        4 => JsonBody::Avx2,
        5 => JsonBody::Neon,
        6 => JsonBody::Simd128,
        _ => pick_tables().json,
    }
}

/// The body of the SHA256 table for this process.
#[inline]
pub fn sha256() -> Sha256Body {
    match SHA256.load(Ordering::Relaxed) {
        1 => Sha256Body::Scalar,
        2 => Sha256Body::ShaNi,
        3 => Sha256Body::ArmSha2,
        _ => pick_tables().sha256,
    }
}

/// The body of the JSON-PARSE table for this process.
#[inline]
pub fn json_parse() -> JsonParseBody {
    match JSON_PARSE.load(Ordering::Relaxed) {
        1 => JsonParseBody::Scalar,
        2 => JsonParseBody::Sse2,
        3 => JsonParseBody::Avx2,
        4 => JsonParseBody::Neon,
        5 => JsonParseBody::Simd128,
        _ => pick_tables().json_parse,
    }
}

/// The value for the SHA-256 body slot of `ep9_bytecode` (ALLOC-SET design 6.2; `ep9_vm` sets
/// the slot to it at the first isolate of a process, the corpus test too): the block function
/// of the SHA256 pick, or `None` when the pick is the scalar body (the slot stays unset).
pub fn sha256_slot_body() -> Option<Sha256Blocks> {
    match sha256() {
        Sha256Body::Scalar => None,
        b => b.blocks(),
    }
}

/// One line: the target, each feature bit and the body of every table, as `key=value` words
/// (`SIMD-REPORT target=aarch64 avx2=no sha_ni=no avx512_popcnt=no neon=yes sha2=yes simd128=no
/// search=neon json=neon sha256=armv8-sha2 json-parse=neon`). A run that forces a body prints it (never inside
/// a timed run): a force that the CPU cannot take is not an error, so only this line proves it.
pub fn report() -> String {
    let f = features();
    let mut line = format!("SIMD-REPORT target={}", std::env::consts::ARCH);
    for (bit, key) in FEATURE_NAMES {
        line.push_str(&format!(
            " {key}={}",
            if f & bit != 0 { "yes" } else { "no" }
        ));
    }
    line.push_str(&format!(
        " search={} json={} sha256={} json-parse={}",
        search().name(),
        json().name(),
        sha256().name(),
        json_parse().name()
    ));
    line
}

// ---- SHA-256 -------------------------------------------------------------------------------

/// A SHA-256 block function: the compression function over each 64-byte block, in order.
pub type Sha256Blocks = fn(&mut [u32; 8], &[[u8; 64]]);

/// The FIPS 180-4 round constants.
static K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The scalar body: the loop of `ep9_bytecode` `sha256.rs` `compress`, once per block.
pub fn sha256_scalar(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    for block in blocks {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
}

/// The SHA-NI body as a safe function. Private: only [`Sha256Body::blocks`] hands it out, after
/// the [`SHA_NI`] check.
#[cfg(target_arch = "x86_64")]
fn sha256_sha_ni(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    // SAFETY: this function is reachable only through `Sha256Body::blocks`, which returns it
    // only when the CPU has SHA, SSE4.1 and SSSE3 (`SHA_NI`).
    unsafe { x86::sha256_blocks(state, blocks) }
}

/// The ARMv8 SHA2 body as a safe function. Private: only [`Sha256Body::blocks`] hands it out,
/// after the [`SHA2`] check.
#[cfg(target_arch = "aarch64")]
fn sha256_armv8(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    // SAFETY: this function is reachable only through `Sha256Body::blocks`, which returns it
    // only when the CPU has NEON and FEAT_SHA256 (`SHA2`).
    unsafe { arm::sha256_blocks(state, blocks) }
}

/// x86-64 SHA-NI. The state is kept as 2 vectors in the order that `sha256rnds2` wants: ABEF
/// and CDGH (high lane first). Each `sha256rnds2` runs 2 rounds with the 2 low lanes of its
/// W + K vector, so 4 rounds are 2 calls (the second on the high half, `pshufd 0x0E`).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_add_epi32, _mm_alignr_epi8, _mm_blend_epi16, _mm_loadu_si128, _mm_set_epi64x,
        _mm_sha256msg1_epu32, _mm_sha256msg2_epu32, _mm_sha256rnds2_epu32, _mm_shuffle_epi8,
        _mm_shuffle_epi32, _mm_storeu_si128,
    };

    /// 4 rounds: `w` holds W[4r..4r+4] (lane 0 first).
    macro_rules! rounds4 {
        ($abef:ident, $cdgh:ident, $w:expr, $r:expr) => {{
            // SAFETY: $r < 16, so K[4r..4r + 4] is inside the table of 64 words.
            let k = unsafe { _mm_loadu_si128(super::K.as_ptr().add(4 * $r).cast::<__m128i>()) };
            let wk = _mm_add_epi32($w, k);
            $cdgh = _mm_sha256rnds2_epu32($cdgh, $abef, wk);
            $abef = _mm_sha256rnds2_epu32($abef, $cdgh, _mm_shuffle_epi32::<0x0E>(wk));
        }};
    }

    /// The next 4 schedule words from the 4 before (`w0` oldest), then 4 rounds with them.
    /// `w0` becomes W[4r..4r+4].
    macro_rules! schedule4 {
        ($abef:ident, $cdgh:ident, $w0:ident, $w1:ident, $w2:ident, $w3:ident, $r:expr) => {{
            let t = _mm_add_epi32(
                _mm_sha256msg1_epu32($w0, $w1),
                _mm_alignr_epi8::<4>($w3, $w2),
            );
            $w0 = _mm_sha256msg2_epu32(t, $w3);
            rounds4!($abef, $cdgh, $w0, $r);
        }};
    }

    /// SHA-256 over whole blocks with the SHA extensions.
    ///
    /// # Safety
    /// The CPU has SHA, SSE4.1 and SSSE3 (`has(SHA_NI)`).
    #[target_feature(enable = "sha,sse2,ssse3,sse4.1")]
    pub(super) unsafe fn sha256_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        // Big-endian words: reverse the bytes of each 32-bit lane.
        let bswap = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
        let sp = state.as_mut_ptr().cast::<__m128i>();
        // SAFETY: the state is 8 words = 2 vectors; `loadu` needs no alignment.
        let (dcba, hgfe) = unsafe { (_mm_loadu_si128(sp), _mm_loadu_si128(sp.add(1))) };
        let cdab = _mm_shuffle_epi32::<0xB1>(dcba);
        let efgh = _mm_shuffle_epi32::<0x1B>(hgfe);
        let mut abef = _mm_alignr_epi8::<8>(cdab, efgh);
        let mut cdgh = _mm_blend_epi16::<0xF0>(efgh, cdab);
        for block in blocks {
            let (abef0, cdgh0) = (abef, cdgh);
            let bp = block.as_ptr().cast::<__m128i>();
            // SAFETY: a block is 64 bytes = 4 vectors; `loadu` needs no alignment.
            let (mut w0, mut w1, mut w2, mut w3) = unsafe {
                (
                    _mm_shuffle_epi8(_mm_loadu_si128(bp), bswap),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(1)), bswap),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(2)), bswap),
                    _mm_shuffle_epi8(_mm_loadu_si128(bp.add(3)), bswap),
                )
            };
            rounds4!(abef, cdgh, w0, 0);
            rounds4!(abef, cdgh, w1, 1);
            rounds4!(abef, cdgh, w2, 2);
            rounds4!(abef, cdgh, w3, 3);
            schedule4!(abef, cdgh, w0, w1, w2, w3, 4);
            schedule4!(abef, cdgh, w1, w2, w3, w0, 5);
            schedule4!(abef, cdgh, w2, w3, w0, w1, 6);
            schedule4!(abef, cdgh, w3, w0, w1, w2, 7);
            schedule4!(abef, cdgh, w0, w1, w2, w3, 8);
            schedule4!(abef, cdgh, w1, w2, w3, w0, 9);
            schedule4!(abef, cdgh, w2, w3, w0, w1, 10);
            schedule4!(abef, cdgh, w3, w0, w1, w2, 11);
            schedule4!(abef, cdgh, w0, w1, w2, w3, 12);
            schedule4!(abef, cdgh, w1, w2, w3, w0, 13);
            schedule4!(abef, cdgh, w2, w3, w0, w1, 14);
            schedule4!(abef, cdgh, w3, w0, w1, w2, 15);
            abef = _mm_add_epi32(abef, abef0);
            cdgh = _mm_add_epi32(cdgh, cdgh0);
        }
        let feba = _mm_shuffle_epi32::<0x1B>(abef);
        let dchg = _mm_shuffle_epi32::<0xB1>(cdgh);
        let dcba = _mm_blend_epi16::<0xF0>(feba, dchg);
        let hgef = _mm_alignr_epi8::<8>(dchg, feba);
        // SAFETY: as for the loads.
        unsafe {
            _mm_storeu_si128(sp, dcba);
            _mm_storeu_si128(sp.add(1), hgef);
        }
    }
}

/// aarch64 FEAT_SHA256. The state is ABCD and EFGH (lane 0 first); `sha256h` and `sha256h2`
/// run 4 rounds with one W + K vector. On little-endian aarch64 the entire block loop runs in
/// inline assembly with all 16 round-constant vectors hoisted into `v16..v31` (zero stack spills,
/// zero K loads in the loop), `sha256su0`/`sha256su1` and `W + K` pipelined 1-2 groups ahead,
/// `mov` placed off the `sha256h` critical path, and next-block loads overlapped with the last 8
/// rounds.
#[cfg(target_arch = "aarch64")]
mod arm {
    use core::arch::aarch64::{vld1q_u32, vst1q_u32};

    /// SHA-256 over whole blocks with the ARMv8 SHA2 instructions.
    ///
    /// # Safety
    /// The CPU has NEON and FEAT_SHA256 (`has(SHA2)`).
    #[cfg(target_endian = "little")]
    #[target_feature(enable = "neon,sha2")]
    pub(super) unsafe fn sha256_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        if blocks.is_empty() {
            return;
        }
        let sp = state.as_mut_ptr();
        let kp = super::K.as_ptr();
        let bp = blocks.as_ptr().cast::<u8>();
        let rem = blocks.len();
        // SAFETY: `state` has 8 `u32` words = 2 vectors of 4.
        let (mut abcd, mut efgh) = unsafe { (vld1q_u32(sp), vld1q_u32(sp.add(4))) };

        // SAFETY: `neon,sha2` are enabled; `kp` points to 64 `u32` words (256 bytes); `bp` points
        // to `rem >= 1` contiguous 64-byte blocks; all clobbered registers are declared.
        unsafe {
            core::arch::asm!(
                // Hoist all 16 round-constant vectors into caller-saved v16..v31 once.
                "ldp q16, q17, [{kp}]",
                "ldp q18, q19, [{kp}, #32]",
                "ldp q20, q21, [{kp}, #64]",
                "ldp q22, q23, [{kp}, #96]",
                "ldp q24, q25, [{kp}, #128]",
                "ldp q26, q27, [{kp}, #160]",
                "ldp q28, q29, [{kp}, #192]",
                "ldp q30, q31, [{kp}, #224]",
                // Load first block into v4..v7 (big-endian 32-bit words).
                "ldp q4, q5, [{bp}], #32",
                "ldp q6, q7, [{bp}], #32",
                "rev32 v4.16b, v4.16b",
                "rev32 v5.16b, v5.16b",
                "rev32 v6.16b, v6.16b",
                "rev32 v7.16b, v7.16b",
                "2:",
                "mov v2.16b, v0.16b",
                "mov v3.16b, v1.16b",
                "add v8.4s, v4.4s, v16.4s",
                "sha256su0 v4.4s, v5.4s",
                "add v9.4s, v5.4s, v17.4s",
                // Group 0
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v4.4s, v6.4s, v7.4s",
                "sha256su0 v5.4s, v6.4s",
                "add v8.4s, v6.4s, v18.4s",
                // Group 1
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v5.4s, v7.4s, v4.4s",
                "sha256su0 v6.4s, v7.4s",
                "add v9.4s, v7.4s, v19.4s",
                // Group 2
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v6.4s, v4.4s, v5.4s",
                "sha256su0 v7.4s, v4.4s",
                "add v8.4s, v4.4s, v20.4s",
                // Group 3
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v7.4s, v5.4s, v6.4s",
                "sha256su0 v4.4s, v5.4s",
                "add v9.4s, v5.4s, v21.4s",
                // Group 4
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v4.4s, v6.4s, v7.4s",
                "sha256su0 v5.4s, v6.4s",
                "add v8.4s, v6.4s, v22.4s",
                // Group 5
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v5.4s, v7.4s, v4.4s",
                "sha256su0 v6.4s, v7.4s",
                "add v9.4s, v7.4s, v23.4s",
                // Group 6
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v6.4s, v4.4s, v5.4s",
                "sha256su0 v7.4s, v4.4s",
                "add v8.4s, v4.4s, v24.4s",
                // Group 7
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v7.4s, v5.4s, v6.4s",
                "sha256su0 v4.4s, v5.4s",
                "add v9.4s, v5.4s, v25.4s",
                // Group 8
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v4.4s, v6.4s, v7.4s",
                "sha256su0 v5.4s, v6.4s",
                "add v8.4s, v6.4s, v26.4s",
                // Group 9
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v5.4s, v7.4s, v4.4s",
                "sha256su0 v6.4s, v7.4s",
                "add v9.4s, v7.4s, v27.4s",
                // Group 10
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "sha256su1 v6.4s, v4.4s, v5.4s",
                "sha256su0 v7.4s, v4.4s",
                "add v8.4s, v4.4s, v28.4s",
                // Group 11
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "sha256su1 v7.4s, v5.4s, v6.4s",
                "add v9.4s, v5.4s, v29.4s",
                // Group 12
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "add v8.4s, v6.4s, v30.4s",
                // Group 13
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "add v9.4s, v7.4s, v31.4s",
                // Overlap loading next block with groups 14 and 15.
                "subs {rem}, {rem}, #1",
                "b.eq 3f",
                "ldp q4, q5, [{bp}], #32",
                "ldp q6, q7, [{bp}], #32",
                // Group 14 (non-last)
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "rev32 v4.16b, v4.16b",
                "rev32 v5.16b, v5.16b",
                "rev32 v6.16b, v6.16b",
                "rev32 v7.16b, v7.16b",
                // Group 15 (non-last) + fold
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "add v0.4s, v0.4s, v2.4s",
                "add v1.4s, v1.4s, v3.4s",
                "b 2b",
                // Final block: groups 14 & 15 + fold
                "3:",
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v8.4s",
                "sha256h2 q1, q10, v8.4s",
                "mov v10.16b, v0.16b",
                "sha256h q0, q1, v9.4s",
                "sha256h2 q1, q10, v9.4s",
                "add v0.4s, v0.4s, v2.4s",
                "add v1.4s, v1.4s, v3.4s",
                kp = in(reg) kp,
                bp = inout(reg) bp => _,
                rem = inout(reg) rem => _,
                inout("v0") abcd,
                inout("v1") efgh,
                out("v2") _,
                out("v3") _,
                out("v4") _,
                out("v5") _,
                out("v6") _,
                out("v7") _,
                out("v8") _,
                out("v9") _,
                out("v10") _,
                out("v16") _,
                out("v17") _,
                out("v18") _,
                out("v19") _,
                out("v20") _,
                out("v21") _,
                out("v22") _,
                out("v23") _,
                out("v24") _,
                out("v25") _,
                out("v26") _,
                out("v27") _,
                out("v28") _,
                out("v29") _,
                out("v30") _,
                out("v31") _,
                options(nostack, readonly),
            );
        }
        // SAFETY: as for the loads.
        unsafe {
            vst1q_u32(sp, abcd);
            vst1q_u32(sp.add(4), efgh);
        }
    }

    #[cfg(not(target_endian = "little"))]
    #[target_feature(enable = "neon,sha2")]
    pub(super) unsafe fn sha256_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        super::sha256_scalar(state, blocks);
    }
}

// ---- ChaCha20 (RFC 8439 §2.3) --------------------------------------------------------------

/// The RFC 8439 §2.3 ChaCha20 constants (`"expand 32-byte k"` as little-endian words).
const CHACHA_CONST: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// ChaCha20 keystream generation over consecutive 64-byte blocks starting at `counter`, using
/// 256-bit `key` and 96-bit `nonce` (little-endian 32-bit words, RFC 8439 §2.3).
///
/// Each block `i` uses counter `counter.wrapping_add(i as u32)`. Dispatches to the widest
/// available SIMD body (AVX2 4-way or SSE2 2-way on x86-64, NEON+Scalar 6-way hybrid on
/// little-endian aarch64) unless `EP9_SIMD=scalar` forces the scalar body.
pub fn chacha20_blocks(key: &[u32; 8], nonce: &[u32; 3], counter: u32, blocks: &mut [[u8; 64]]) {
    if blocks.is_empty() {
        return;
    }
    match search() {
        #[cfg(target_arch = "x86_64")]
        SearchBody::Avx2 => {
            // SAFETY: `search()` returns `Avx2` only when `has(AVX2)` holds.
            unsafe { chacha_x86::blocks_avx2(key, nonce, counter, blocks) }
        }
        #[cfg(target_arch = "x86_64")]
        SearchBody::Sse2 => {
            // SAFETY: SSE2 is part of the x86-64 baseline.
            unsafe { chacha_x86::blocks_sse2(key, nonce, counter, blocks) }
        }
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        SearchBody::Neon => {
            // SAFETY: `search()` returns `Neon` only when `has(NEON)` holds.
            unsafe { chacha_arm::blocks_neon(key, nonce, counter, blocks) }
        }
        _ => chacha20_blocks_scalar(key, nonce, counter, blocks),
    }
}

/// Fast-key-erasure ChaCha20 generation (RFC 8439 §2.3 with zero nonce `[0, 0, 0]`).
///
/// Generates block 0 (counter `0`) and writes its first 32 bytes as 8 little-endian `u32` words
/// directly into `next_key`, then writes blocks `1..=blocks.len()` (block `i` at counter
/// `1u32.wrapping_add(i as u32)`) into `blocks`, in a single SIMD pass with no intermediate copy.
pub fn chacha20_fke_blocks(key: &[u32; 8], next_key: &mut [u32; 8], blocks: &mut [[u8; 64]]) {
    match search() {
        #[cfg(target_arch = "x86_64")]
        SearchBody::Avx2 => {
            // SAFETY: `search()` returns `Avx2` only when `has(AVX2)` holds.
            unsafe { chacha_x86::fke_avx2(key, next_key, blocks) }
        }
        #[cfg(target_arch = "x86_64")]
        SearchBody::Sse2 => {
            // SAFETY: SSE2 is part of the x86-64 baseline.
            unsafe { chacha_x86::fke_sse2(key, next_key, blocks) }
        }
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        SearchBody::Neon => {
            // SAFETY: `search()` returns `Neon` only when `has(NEON)` holds.
            unsafe { chacha_arm::fke_neon(key, next_key, blocks) }
        }
        _ => chacha20_fke_blocks_scalar(key, next_key, blocks),
    }
}

/// Scalar fast-key-erasure ChaCha20 (block 0 first 32 bytes -> `next_key`, blocks `1..` ->
/// `blocks`, zero nonce), portable across all targets.
pub fn chacha20_fke_blocks_scalar(
    key: &[u32; 8],
    next_key: &mut [u32; 8],
    blocks: &mut [[u8; 64]],
) {
    let mut blk0 = [[0u8; 64]; 1];
    chacha20_blocks_scalar(key, &[0, 0, 0], 0, &mut blk0);
    for (dst, chunk) in next_key.iter_mut().zip(blk0[0].as_chunks::<4>().0) {
        *dst = u32::from_le_bytes(*chunk);
    }
    blk0[0].fill(0);
    core::hint::black_box(&mut blk0);
    if !blocks.is_empty() {
        chacha20_blocks_scalar(key, &[0, 0, 0], 1, blocks);
    }
}

/// Scalar ChaCha20 block function (RFC 8439 §2.3), portable across all targets.
pub fn chacha20_blocks_scalar(
    key: &[u32; 8],
    nonce: &[u32; 3],
    mut counter: u32,
    blocks: &mut [[u8; 64]],
) {
    macro_rules! qr {
        ($x:ident, $a:literal, $b:literal, $c:literal, $d:literal) => {
            $x[$a] = $x[$a].wrapping_add($x[$b]);
            $x[$d] = ($x[$d] ^ $x[$a]).rotate_left(16);
            $x[$c] = $x[$c].wrapping_add($x[$d]);
            $x[$b] = ($x[$b] ^ $x[$c]).rotate_left(12);
            $x[$a] = $x[$a].wrapping_add($x[$b]);
            $x[$d] = ($x[$d] ^ $x[$a]).rotate_left(8);
            $x[$c] = $x[$c].wrapping_add($x[$d]);
            $x[$b] = ($x[$b] ^ $x[$c]).rotate_left(7);
        };
    }
    for block in blocks {
        let init = [
            CHACHA_CONST[0],
            CHACHA_CONST[1],
            CHACHA_CONST[2],
            CHACHA_CONST[3],
            key[0],
            key[1],
            key[2],
            key[3],
            key[4],
            key[5],
            key[6],
            key[7],
            counter,
            nonce[0],
            nonce[1],
            nonce[2],
        ];
        let mut x = init;
        for _ in 0..10 {
            qr!(x, 0, 4, 8, 12);
            qr!(x, 1, 5, 9, 13);
            qr!(x, 2, 6, 10, 14);
            qr!(x, 3, 7, 11, 15);
            qr!(x, 0, 5, 10, 15);
            qr!(x, 1, 6, 11, 12);
            qr!(x, 2, 7, 8, 13);
            qr!(x, 3, 4, 9, 14);
        }
        for (dst, (w, s)) in block
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(x.into_iter().zip(init))
        {
            *dst = w.wrapping_add(s).to_le_bytes();
        }
        counter = counter.wrapping_add(1);
    }
}

/// x86-64 ChaCha20: 4-block row-wise AVX2 (2 pairs of 2 blocks in 8 YMM registers, zero spills)
/// and 2-block row-wise SSE2 (8 XMM registers, plus 1-block SSE2 tail).
#[cfg(target_arch = "x86_64")]
mod chacha_x86 {
    use core::arch::x86_64::{
        __m128i, _mm_add_epi32, _mm_loadu_si128, _mm_or_si128, _mm_setr_epi32, _mm_shuffle_epi32,
        _mm_slli_epi32, _mm_srli_epi32, _mm_storeu_si128, _mm_xor_si128, _mm256_add_epi32,
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_or_si256, _mm256_setr_epi8,
        _mm256_setr_epi32, _mm256_shuffle_epi8, _mm256_shuffle_epi32, _mm256_slli_epi32,
        _mm256_srli_epi32, _mm256_xor_si256,
    };

    /// One 256-bit row-wise half-round (2 blocks packed in low/high 128-bit lanes).
    macro_rules! avx2_half {
        ($r0:ident, $r1:ident, $r2:ident, $r3:ident, $rot16:ident, $rot8:ident) => {
            $r0 = _mm256_add_epi32($r0, $r1);
            $r3 = _mm256_shuffle_epi8(_mm256_xor_si256($r3, $r0), $rot16);
            $r2 = _mm256_add_epi32($r2, $r3);
            $r1 = _mm256_xor_si256($r1, $r2);
            $r1 = _mm256_or_si256(_mm256_slli_epi32::<12>($r1), _mm256_srli_epi32::<20>($r1));
            $r0 = _mm256_add_epi32($r0, $r1);
            $r3 = _mm256_shuffle_epi8(_mm256_xor_si256($r3, $r0), $rot8);
            $r2 = _mm256_add_epi32($r2, $r3);
            $r1 = _mm256_xor_si256($r1, $r2);
            $r1 = _mm256_or_si256(_mm256_slli_epi32::<7>($r1), _mm256_srli_epi32::<25>($r1));
        };
    }

    /// Runs 10 double-rounds on 2 pairs of 2 blocks (4 blocks total) and folds the initial state.
    macro_rules! avx2_four_blocks {
        ($i0:ident, $i1:ident, $i2:ident, $i3a:ident, $i3b:ident, $rot16:ident, $rot8:ident =>
         $a0:ident, $a1:ident, $a2:ident, $a3:ident, $b0:ident, $b1:ident, $b2:ident, $b3:ident) => {
            let (mut $a0, mut $a1, mut $a2, mut $a3) = ($i0, $i1, $i2, $i3a);
            let (mut $b0, mut $b1, mut $b2, mut $b3) = ($i0, $i1, $i2, $i3b);
            for _ in 0..10 {
                avx2_half!($a0, $a1, $a2, $a3, $rot16, $rot8);
                avx2_half!($b0, $b1, $b2, $b3, $rot16, $rot8);
                $a1 = _mm256_shuffle_epi32::<0x39>($a1);
                $a2 = _mm256_shuffle_epi32::<0x4E>($a2);
                $a3 = _mm256_shuffle_epi32::<0x93>($a3);
                $b1 = _mm256_shuffle_epi32::<0x39>($b1);
                $b2 = _mm256_shuffle_epi32::<0x4E>($b2);
                $b3 = _mm256_shuffle_epi32::<0x93>($b3);
                avx2_half!($a0, $a1, $a2, $a3, $rot16, $rot8);
                avx2_half!($b0, $b1, $b2, $b3, $rot16, $rot8);
                $a1 = _mm256_shuffle_epi32::<0x93>($a1);
                $a2 = _mm256_shuffle_epi32::<0x4E>($a2);
                $a3 = _mm256_shuffle_epi32::<0x39>($a3);
                $b1 = _mm256_shuffle_epi32::<0x93>($b1);
                $b2 = _mm256_shuffle_epi32::<0x4E>($b2);
                $b3 = _mm256_shuffle_epi32::<0x39>($b3);
            }
            $a0 = _mm256_add_epi32($a0, $i0);
            $a1 = _mm256_add_epi32($a1, $i1);
            $a2 = _mm256_add_epi32($a2, $i2);
            $a3 = _mm256_add_epi32($a3, $i3a);
            $b0 = _mm256_add_epi32($b0, $i0);
            $b1 = _mm256_add_epi32($b1, $i1);
            $b2 = _mm256_add_epi32($b2, $i2);
            $b3 = _mm256_add_epi32($b3, $i3b);
        };
    }

    /// 4-block AVX2 ChaCha20 with SSE2 fallback for the `< 4` tail.
    ///
    /// # Safety
    /// The CPU has AVX2 (`has(AVX2)`).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn blocks_avx2(
        key: &[u32; 8],
        nonce: &[u32; 3],
        mut counter: u32,
        blocks: &mut [[u8; 64]],
    ) {
        let rot16 = _mm256_setr_epi8(
            2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13, 2, 3, 0, 1, 6, 7, 4, 5, 10, 11,
            8, 9, 14, 15, 12, 13,
        );
        let rot8 = _mm256_setr_epi8(
            3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9, 10, 15, 12, 13, 14, 3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9,
            10, 15, 12, 13, 14,
        );
        let c = super::CHACHA_CONST;
        let i0 = _mm256_setr_epi32(
            c[0].cast_signed(),
            c[1].cast_signed(),
            c[2].cast_signed(),
            c[3].cast_signed(),
            c[0].cast_signed(),
            c[1].cast_signed(),
            c[2].cast_signed(),
            c[3].cast_signed(),
        );
        let i1 = _mm256_setr_epi32(
            key[0].cast_signed(),
            key[1].cast_signed(),
            key[2].cast_signed(),
            key[3].cast_signed(),
            key[0].cast_signed(),
            key[1].cast_signed(),
            key[2].cast_signed(),
            key[3].cast_signed(),
        );
        let i2 = _mm256_setr_epi32(
            key[4].cast_signed(),
            key[5].cast_signed(),
            key[6].cast_signed(),
            key[7].cast_signed(),
            key[4].cast_signed(),
            key[5].cast_signed(),
            key[6].cast_signed(),
            key[7].cast_signed(),
        );
        let step4 = _mm256_setr_epi32(4, 0, 0, 0, 4, 0, 0, 0);
        let mut i3a = _mm256_setr_epi32(
            counter.cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
            counter.wrapping_add(1).cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
        );
        let mut i3b = _mm256_setr_epi32(
            counter.wrapping_add(2).cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
            counter.wrapping_add(3).cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
        );

        let (chunks, rest) = blocks.as_chunks_mut::<4>();
        for chunk in chunks {
            avx2_four_blocks!(i0, i1, i2, i3a, i3b, rot16, rot8 => a0, a1, a2, a3, b0, b1, b2, b3);
            let p0 = chunk[0].as_mut_ptr().cast::<__m128i>();
            let p1 = chunk[1].as_mut_ptr().cast::<__m128i>();
            let p2 = chunk[2].as_mut_ptr().cast::<__m128i>();
            let p3 = chunk[3].as_mut_ptr().cast::<__m128i>();
            // SAFETY: each element of `chunk` is 64 bytes = 4 unaligned 128-bit stores.
            unsafe {
                _mm_storeu_si128(p0, _mm256_castsi256_si128(a0));
                _mm_storeu_si128(p0.add(1), _mm256_castsi256_si128(a1));
                _mm_storeu_si128(p0.add(2), _mm256_castsi256_si128(a2));
                _mm_storeu_si128(p0.add(3), _mm256_castsi256_si128(a3));
                _mm_storeu_si128(p1, _mm256_extracti128_si256::<1>(a0));
                _mm_storeu_si128(p1.add(1), _mm256_extracti128_si256::<1>(a1));
                _mm_storeu_si128(p1.add(2), _mm256_extracti128_si256::<1>(a2));
                _mm_storeu_si128(p1.add(3), _mm256_extracti128_si256::<1>(a3));
                _mm_storeu_si128(p2, _mm256_castsi256_si128(b0));
                _mm_storeu_si128(p2.add(1), _mm256_castsi256_si128(b1));
                _mm_storeu_si128(p2.add(2), _mm256_castsi256_si128(b2));
                _mm_storeu_si128(p2.add(3), _mm256_castsi256_si128(b3));
                _mm_storeu_si128(p3, _mm256_extracti128_si256::<1>(b0));
                _mm_storeu_si128(p3.add(1), _mm256_extracti128_si256::<1>(b1));
                _mm_storeu_si128(p3.add(2), _mm256_extracti128_si256::<1>(b2));
                _mm_storeu_si128(p3.add(3), _mm256_extracti128_si256::<1>(b3));
            }
            i3a = _mm256_add_epi32(i3a, step4);
            i3b = _mm256_add_epi32(i3b, step4);
            counter = counter.wrapping_add(4);
        }
        if !rest.is_empty() {
            // SAFETY: AVX2 implies SSE2.
            unsafe { blocks_sse2(key, nonce, counter, rest) };
        }
    }

    /// Single-pass AVX2 fast-key-erasure ChaCha20 (block 0 low 32 B -> `next_key`, blocks `1..` ->
    /// `blocks`, zero nonce).
    ///
    /// # Safety
    /// The CPU has AVX2 (`has(AVX2)`).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn fke_avx2(
        key: &[u32; 8],
        next_key: &mut [u32; 8],
        blocks: &mut [[u8; 64]],
    ) {
        let Some((first3, more)) = blocks.split_at_mut_checked(3) else {
            // SAFETY: AVX2 implies SSE2.
            unsafe { fke_sse2(key, next_key, blocks) };
            return;
        };
        let rot16 = _mm256_setr_epi8(
            2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13, 2, 3, 0, 1, 6, 7, 4, 5, 10, 11,
            8, 9, 14, 15, 12, 13,
        );
        let rot8 = _mm256_setr_epi8(
            3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9, 10, 15, 12, 13, 14, 3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9,
            10, 15, 12, 13, 14,
        );
        let c = super::CHACHA_CONST;
        let i0 = _mm256_setr_epi32(
            c[0].cast_signed(),
            c[1].cast_signed(),
            c[2].cast_signed(),
            c[3].cast_signed(),
            c[0].cast_signed(),
            c[1].cast_signed(),
            c[2].cast_signed(),
            c[3].cast_signed(),
        );
        let i1 = _mm256_setr_epi32(
            key[0].cast_signed(),
            key[1].cast_signed(),
            key[2].cast_signed(),
            key[3].cast_signed(),
            key[0].cast_signed(),
            key[1].cast_signed(),
            key[2].cast_signed(),
            key[3].cast_signed(),
        );
        let i2 = _mm256_setr_epi32(
            key[4].cast_signed(),
            key[5].cast_signed(),
            key[6].cast_signed(),
            key[7].cast_signed(),
            key[4].cast_signed(),
            key[5].cast_signed(),
            key[6].cast_signed(),
            key[7].cast_signed(),
        );
        let step4 = _mm256_setr_epi32(4, 0, 0, 0, 4, 0, 0, 0);
        let mut i3a = _mm256_setr_epi32(0, 0, 0, 0, 1, 0, 0, 0);
        let mut i3b = _mm256_setr_epi32(2, 0, 0, 0, 3, 0, 0, 0);

        avx2_four_blocks!(i0, i1, i2, i3a, i3b, rot16, rot8 => a0, a1, a2, a3, b0, b1, b2, b3);
        let kp = next_key.as_mut_ptr().cast::<__m128i>();
        let p1 = first3[0].as_mut_ptr().cast::<__m128i>();
        let p2 = first3[1].as_mut_ptr().cast::<__m128i>();
        let p3 = first3[2].as_mut_ptr().cast::<__m128i>();
        // SAFETY: `next_key` is 32 bytes (2 unaligned 128-bit stores); `first3` has 3 blocks of 64 B.
        unsafe {
            _mm_storeu_si128(kp, _mm256_castsi256_si128(a0));
            _mm_storeu_si128(kp.add(1), _mm256_castsi256_si128(a1));
            _mm_storeu_si128(p1, _mm256_extracti128_si256::<1>(a0));
            _mm_storeu_si128(p1.add(1), _mm256_extracti128_si256::<1>(a1));
            _mm_storeu_si128(p1.add(2), _mm256_extracti128_si256::<1>(a2));
            _mm_storeu_si128(p1.add(3), _mm256_extracti128_si256::<1>(a3));
            _mm_storeu_si128(p2, _mm256_castsi256_si128(b0));
            _mm_storeu_si128(p2.add(1), _mm256_castsi256_si128(b1));
            _mm_storeu_si128(p2.add(2), _mm256_castsi256_si128(b2));
            _mm_storeu_si128(p2.add(3), _mm256_castsi256_si128(b3));
            _mm_storeu_si128(p3, _mm256_extracti128_si256::<1>(b0));
            _mm_storeu_si128(p3.add(1), _mm256_extracti128_si256::<1>(b1));
            _mm_storeu_si128(p3.add(2), _mm256_extracti128_si256::<1>(b2));
            _mm_storeu_si128(p3.add(3), _mm256_extracti128_si256::<1>(b3));
        }
        i3a = _mm256_add_epi32(i3a, step4);
        i3b = _mm256_add_epi32(i3b, step4);
        let mut counter = 4u32;

        let (chunks, rest) = more.as_chunks_mut::<4>();
        for chunk in chunks {
            avx2_four_blocks!(i0, i1, i2, i3a, i3b, rot16, rot8 => a0, a1, a2, a3, b0, b1, b2, b3);
            let q0 = chunk[0].as_mut_ptr().cast::<__m128i>();
            let q1 = chunk[1].as_mut_ptr().cast::<__m128i>();
            let q2 = chunk[2].as_mut_ptr().cast::<__m128i>();
            let q3 = chunk[3].as_mut_ptr().cast::<__m128i>();
            // SAFETY: each element of `chunk` is 64 bytes = 4 unaligned 128-bit stores.
            unsafe {
                _mm_storeu_si128(q0, _mm256_castsi256_si128(a0));
                _mm_storeu_si128(q0.add(1), _mm256_castsi256_si128(a1));
                _mm_storeu_si128(q0.add(2), _mm256_castsi256_si128(a2));
                _mm_storeu_si128(q0.add(3), _mm256_castsi256_si128(a3));
                _mm_storeu_si128(q1, _mm256_extracti128_si256::<1>(a0));
                _mm_storeu_si128(q1.add(1), _mm256_extracti128_si256::<1>(a1));
                _mm_storeu_si128(q1.add(2), _mm256_extracti128_si256::<1>(a2));
                _mm_storeu_si128(q1.add(3), _mm256_extracti128_si256::<1>(a3));
                _mm_storeu_si128(q2, _mm256_castsi256_si128(b0));
                _mm_storeu_si128(q2.add(1), _mm256_castsi256_si128(b1));
                _mm_storeu_si128(q2.add(2), _mm256_castsi256_si128(b2));
                _mm_storeu_si128(q2.add(3), _mm256_castsi256_si128(b3));
                _mm_storeu_si128(q3, _mm256_extracti128_si256::<1>(b0));
                _mm_storeu_si128(q3.add(1), _mm256_extracti128_si256::<1>(b1));
                _mm_storeu_si128(q3.add(2), _mm256_extracti128_si256::<1>(b2));
                _mm_storeu_si128(q3.add(3), _mm256_extracti128_si256::<1>(b3));
            }
            i3a = _mm256_add_epi32(i3a, step4);
            i3b = _mm256_add_epi32(i3b, step4);
            counter = counter.wrapping_add(4);
        }
        if !rest.is_empty() {
            // SAFETY: AVX2 implies SSE2.
            unsafe { blocks_sse2(key, &[0, 0, 0], counter, rest) };
        }
    }

    /// One 128-bit row-wise half-round (pure SSE2).
    macro_rules! sse2_half {
        ($r0:ident, $r1:ident, $r2:ident, $r3:ident) => {
            $r0 = _mm_add_epi32($r0, $r1);
            $r3 = _mm_xor_si128($r3, $r0);
            $r3 = _mm_or_si128(_mm_slli_epi32::<16>($r3), _mm_srli_epi32::<16>($r3));
            $r2 = _mm_add_epi32($r2, $r3);
            $r1 = _mm_xor_si128($r1, $r2);
            $r1 = _mm_or_si128(_mm_slli_epi32::<12>($r1), _mm_srli_epi32::<20>($r1));
            $r0 = _mm_add_epi32($r0, $r1);
            $r3 = _mm_xor_si128($r3, $r0);
            $r3 = _mm_or_si128(_mm_slli_epi32::<8>($r3), _mm_srli_epi32::<24>($r3));
            $r2 = _mm_add_epi32($r2, $r3);
            $r1 = _mm_xor_si128($r1, $r2);
            $r1 = _mm_or_si128(_mm_slli_epi32::<7>($r1), _mm_srli_epi32::<25>($r1));
        };
    }

    /// 2-block SSE2 ChaCha20 with 1-block SSE2 tail.
    ///
    /// # Safety
    /// The CPU has SSE2 (x86-64 baseline).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn blocks_sse2(
        key: &[u32; 8],
        nonce: &[u32; 3],
        mut counter: u32,
        blocks: &mut [[u8; 64]],
    ) {
        // SAFETY: `CHACHA_CONST` is 4 words and `key` is 8 words.
        let (i0, i1, i2) = unsafe {
            (
                _mm_loadu_si128(super::CHACHA_CONST.as_ptr().cast::<__m128i>()),
                _mm_loadu_si128(key.as_ptr().cast::<__m128i>()),
                _mm_loadu_si128(key.as_ptr().add(4).cast::<__m128i>()),
            )
        };
        let step2 = _mm_setr_epi32(2, 0, 0, 0);
        let mut i3a = _mm_setr_epi32(
            counter.cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
        );
        let mut i3b = _mm_setr_epi32(
            counter.wrapping_add(1).cast_signed(),
            nonce[0].cast_signed(),
            nonce[1].cast_signed(),
            nonce[2].cast_signed(),
        );

        let (chunks, rest) = blocks.as_chunks_mut::<2>();
        for chunk in chunks {
            let (mut a0, mut a1, mut a2, mut a3) = (i0, i1, i2, i3a);
            let (mut b0, mut b1, mut b2, mut b3) = (i0, i1, i2, i3b);
            for _ in 0..10 {
                sse2_half!(a0, a1, a2, a3);
                sse2_half!(b0, b1, b2, b3);
                a1 = _mm_shuffle_epi32::<0x39>(a1);
                a2 = _mm_shuffle_epi32::<0x4E>(a2);
                a3 = _mm_shuffle_epi32::<0x93>(a3);
                b1 = _mm_shuffle_epi32::<0x39>(b1);
                b2 = _mm_shuffle_epi32::<0x4E>(b2);
                b3 = _mm_shuffle_epi32::<0x93>(b3);
                sse2_half!(a0, a1, a2, a3);
                sse2_half!(b0, b1, b2, b3);
                a1 = _mm_shuffle_epi32::<0x93>(a1);
                a2 = _mm_shuffle_epi32::<0x4E>(a2);
                a3 = _mm_shuffle_epi32::<0x39>(a3);
                b1 = _mm_shuffle_epi32::<0x93>(b1);
                b2 = _mm_shuffle_epi32::<0x4E>(b2);
                b3 = _mm_shuffle_epi32::<0x39>(b3);
            }
            let p0 = chunk[0].as_mut_ptr().cast::<__m128i>();
            let p1 = chunk[1].as_mut_ptr().cast::<__m128i>();
            // SAFETY: each element of `chunk` is 64 bytes = 4 unaligned 128-bit stores.
            unsafe {
                _mm_storeu_si128(p0, _mm_add_epi32(a0, i0));
                _mm_storeu_si128(p0.add(1), _mm_add_epi32(a1, i1));
                _mm_storeu_si128(p0.add(2), _mm_add_epi32(a2, i2));
                _mm_storeu_si128(p0.add(3), _mm_add_epi32(a3, i3a));
                _mm_storeu_si128(p1, _mm_add_epi32(b0, i0));
                _mm_storeu_si128(p1.add(1), _mm_add_epi32(b1, i1));
                _mm_storeu_si128(p1.add(2), _mm_add_epi32(b2, i2));
                _mm_storeu_si128(p1.add(3), _mm_add_epi32(b3, i3b));
            }
            i3a = _mm_add_epi32(i3a, step2);
            i3b = _mm_add_epi32(i3b, step2);
            counter = counter.wrapping_add(2);
        }
        if let Some(last) = rest.first_mut() {
            let i3 = _mm_setr_epi32(
                counter.cast_signed(),
                nonce[0].cast_signed(),
                nonce[1].cast_signed(),
                nonce[2].cast_signed(),
            );
            let (mut r0, mut r1, mut r2, mut r3) = (i0, i1, i2, i3);
            for _ in 0..10 {
                sse2_half!(r0, r1, r2, r3);
                r1 = _mm_shuffle_epi32::<0x39>(r1);
                r2 = _mm_shuffle_epi32::<0x4E>(r2);
                r3 = _mm_shuffle_epi32::<0x93>(r3);
                sse2_half!(r0, r1, r2, r3);
                r1 = _mm_shuffle_epi32::<0x93>(r1);
                r2 = _mm_shuffle_epi32::<0x4E>(r2);
                r3 = _mm_shuffle_epi32::<0x39>(r3);
            }
            let p = last.as_mut_ptr().cast::<__m128i>();
            // SAFETY: `last` is 64 bytes = 4 unaligned 128-bit stores.
            unsafe {
                _mm_storeu_si128(p, _mm_add_epi32(r0, i0));
                _mm_storeu_si128(p.add(1), _mm_add_epi32(r1, i1));
                _mm_storeu_si128(p.add(2), _mm_add_epi32(r2, i2));
                _mm_storeu_si128(p.add(3), _mm_add_epi32(r3, i3));
            }
        }
    }

    /// Single-pass SSE2 fast-key-erasure ChaCha20 (block 0 low 32 B -> `next_key`, blocks `1..` ->
    /// `blocks`, zero nonce).
    ///
    /// # Safety
    /// The CPU has SSE2 (x86-64 baseline).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn fke_sse2(
        key: &[u32; 8],
        next_key: &mut [u32; 8],
        blocks: &mut [[u8; 64]],
    ) {
        // SAFETY: `CHACHA_CONST` is 4 words and `key` is 8 words.
        let (i0, i1, i2) = unsafe {
            (
                _mm_loadu_si128(super::CHACHA_CONST.as_ptr().cast::<__m128i>()),
                _mm_loadu_si128(key.as_ptr().cast::<__m128i>()),
                _mm_loadu_si128(key.as_ptr().add(4).cast::<__m128i>()),
            )
        };
        let kp = next_key.as_mut_ptr().cast::<__m128i>();
        if let Some((first, rest)) = blocks.split_first_mut() {
            let i3a = _mm_setr_epi32(0, 0, 0, 0);
            let i3b = _mm_setr_epi32(1, 0, 0, 0);
            let (mut a0, mut a1, mut a2, mut a3) = (i0, i1, i2, i3a);
            let (mut b0, mut b1, mut b2, mut b3) = (i0, i1, i2, i3b);
            for _ in 0..10 {
                sse2_half!(a0, a1, a2, a3);
                sse2_half!(b0, b1, b2, b3);
                a1 = _mm_shuffle_epi32::<0x39>(a1);
                a2 = _mm_shuffle_epi32::<0x4E>(a2);
                a3 = _mm_shuffle_epi32::<0x93>(a3);
                b1 = _mm_shuffle_epi32::<0x39>(b1);
                b2 = _mm_shuffle_epi32::<0x4E>(b2);
                b3 = _mm_shuffle_epi32::<0x93>(b3);
                sse2_half!(a0, a1, a2, a3);
                sse2_half!(b0, b1, b2, b3);
                a1 = _mm_shuffle_epi32::<0x93>(a1);
                a2 = _mm_shuffle_epi32::<0x4E>(a2);
                a3 = _mm_shuffle_epi32::<0x39>(a3);
                b1 = _mm_shuffle_epi32::<0x93>(b1);
                b2 = _mm_shuffle_epi32::<0x4E>(b2);
                b3 = _mm_shuffle_epi32::<0x39>(b3);
            }
            let p1 = first.as_mut_ptr().cast::<__m128i>();
            // SAFETY: `next_key` is 32 bytes (2 stores); `first` is 64 bytes (4 stores).
            unsafe {
                _mm_storeu_si128(kp, _mm_add_epi32(a0, i0));
                _mm_storeu_si128(kp.add(1), _mm_add_epi32(a1, i1));
                _mm_storeu_si128(p1, _mm_add_epi32(b0, i0));
                _mm_storeu_si128(p1.add(1), _mm_add_epi32(b1, i1));
                _mm_storeu_si128(p1.add(2), _mm_add_epi32(b2, i2));
                _mm_storeu_si128(p1.add(3), _mm_add_epi32(b3, i3b));
            }
            if !rest.is_empty() {
                // SAFETY: SSE2 is enabled.
                unsafe { blocks_sse2(key, &[0, 0, 0], 2, rest) };
            }
        } else {
            let i3 = _mm_setr_epi32(0, 0, 0, 0);
            let (mut r0, mut r1, mut r2, mut r3) = (i0, i1, i2, i3);
            for _ in 0..10 {
                sse2_half!(r0, r1, r2, r3);
                r1 = _mm_shuffle_epi32::<0x39>(r1);
                r2 = _mm_shuffle_epi32::<0x4E>(r2);
                r3 = _mm_shuffle_epi32::<0x93>(r3);
                sse2_half!(r0, r1, r2, r3);
                r1 = _mm_shuffle_epi32::<0x93>(r1);
                r2 = _mm_shuffle_epi32::<0x4E>(r2);
                r3 = _mm_shuffle_epi32::<0x39>(r3);
            }
            // SAFETY: `next_key` is 32 bytes = 2 unaligned 128-bit stores.
            unsafe {
                _mm_storeu_si128(kp, _mm_add_epi32(r0, i0));
                _mm_storeu_si128(kp.add(1), _mm_add_epi32(r1, i1));
            }
        }
    }
}

/// aarch64 NEON + Scalar hybrid ChaCha20: processes 6 blocks (384 bytes) per iteration by running
/// 4-way transposed SOA in NEON (`V0`/`V1`) simultaneously with 2 sequential scalar blocks in GPRs
/// (`I0..I3`, 10 double-rounds during NEON rounds 0..4 and 10 during NEON rounds 5..9), plus
/// 5-way hybrid, 4-way NEON, and 1-block row-wise NEON for `< 6` tails.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod chacha_arm {
    use core::arch::aarch64::{
        uint8x16_t, uint32x4_t, vaddq_u32, vdupq_laneq_u32, vdupq_n_u32, veorq_u32, vextq_u32,
        vld1q_u8, vld1q_u32, vqtbl1q_u8, vreinterpretq_u8_u32, vreinterpretq_u16_u32,
        vreinterpretq_u32_u8, vreinterpretq_u32_u16, vreinterpretq_u32_u64, vreinterpretq_u64_u32,
        vrev32q_u16, vshlq_n_u32, vsriq_n_u32, vst1q_u8, vst1q_u32, vtrn1q_u32, vtrn1q_u64,
        vtrn2q_u32, vtrn2q_u64,
    };

    const ROT8_BYTES: [u8; 16] = [3, 0, 1, 2, 7, 4, 5, 6, 11, 8, 9, 10, 15, 12, 13, 14];

    /// Register-only barrier that stops LLVM LICM from hoisting 12 lane broadcasts out of the
    /// block loop (which otherwise exhausts the 32 NEON registers and spills 7 Q-regs to stack).
    #[inline]
    unsafe fn pin_v(mut v: uint32x4_t) -> uint32x4_t {
        // SAFETY: empty assembly touching only `v` in a vector register.
        unsafe {
            core::arch::asm!("/* {0:q} */", inout(vreg) v, options(nomem, nostack, preserves_flags));
        }
        v
    }

    /// Preloaded NEON constant/key/nonce vectors passed into [`run_neon_blocks`].
    #[derive(Clone, Copy)]
    struct NeonVecs {
        rot8: uint8x16_t,
        c_v: uint32x4_t,
        k_lo: uint32x4_t,
        k_hi: uint32x4_t,
        n_v: uint32x4_t,
    }

    /// Stops LLVM from holding all 8 scalar key words live in GPRs across the 10-round loop
    /// (where 16 state words already occupy `w` registers), keeping L1 loads at block boundaries.
    /// The empty assembly never dereferences `p`; it only acts as a register barrier.
    #[inline]
    #[allow(clippy::pointers_in_nomem_asm_block)]
    unsafe fn pin_key_ref(key: &[u32; 8]) -> &[u32; 8] {
        let mut p = key.as_ptr();
        // SAFETY: empty assembly leaves `p` unchanged and performs no memory access; lifetime
        // stays tied to `key`.
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) p, options(nomem, nostack, preserves_flags));
            &*p.cast::<[u32; 8]>()
        }
    }

    /// One NEON quarter-round on 4 vectors (`rotl 16` via `rev32.8h`, `rotl 8` via `tbl`).
    macro_rules! neon_qr {
        ($a:ident, $b:ident, $c:ident, $d:ident, $rot8:ident) => {
            $a = vaddq_u32($a, $b);
            $d = veorq_u32($d, $a);
            $d = vreinterpretq_u32_u16(vrev32q_u16(vreinterpretq_u16_u32($d)));
            $c = vaddq_u32($c, $d);
            $b = veorq_u32($b, $c);
            $b = vsriq_n_u32::<20>(vshlq_n_u32::<12>($b), $b);
            $a = vaddq_u32($a, $b);
            $d = veorq_u32($d, $a);
            $d = vreinterpretq_u32_u8(vqtbl1q_u8(vreinterpretq_u8_u32($d), $rot8));
            $c = vaddq_u32($c, $d);
            $b = veorq_u32($b, $c);
            $b = vsriq_n_u32::<25>(vshlq_n_u32::<7>($b), $b);
        };
    }

    /// One scalar quarter-round on 4 GPRs (executes on integer pipes in parallel with NEON).
    macro_rules! scalar_qr {
        ($a:ident, $b:ident, $c:ident, $d:ident) => {
            $a = $a.wrapping_add($b);
            $d = ($d ^ $a).rotate_left(16);
            $c = $c.wrapping_add($d);
            $b = ($b ^ $c).rotate_left(12);
            $a = $a.wrapping_add($b);
            $d = ($d ^ $a).rotate_left(8);
            $c = $c.wrapping_add($d);
            $b = ($b ^ $c).rotate_left(7);
        };
    }

    /// Runs 5 NEON double-rounds (half of 4 NEON blocks) overlapped with all 10 double-rounds
    /// (a complete 20-round block) of 1 scalar ChaCha20 block on the integer pipes.
    macro_rules! half_neon_full_scalar {
        (
            $x0:ident, $x1:ident, $x2:ident, $x3:ident,
            $x4:ident, $x5:ident, $x6:ident, $x7:ident,
            $x8:ident, $x9:ident, $x10:ident, $x11:ident,
            $x12:ident, $x13:ident, $x14:ident, $x15:ident,
            $rot8:ident,
            $s0:ident, $s1:ident, $s2:ident, $s3:ident,
            $s4:ident, $s5:ident, $s6:ident, $s7:ident,
            $s8:ident, $s9:ident, $s10:ident, $s11:ident,
            $s12:ident, $s13:ident, $s14:ident, $s15:ident
        ) => {
            for _ in 0..5 {
                // NEON column rounds + Scalar double-round #1 (columns + diagonals)
                neon_qr!($x0, $x4, $x8, $x12, $rot8);
                scalar_qr!($s0, $s4, $s8, $s12);
                scalar_qr!($s1, $s5, $s9, $s13);
                neon_qr!($x1, $x5, $x9, $x13, $rot8);
                scalar_qr!($s2, $s6, $s10, $s14);
                scalar_qr!($s3, $s7, $s11, $s15);
                neon_qr!($x2, $x6, $x10, $x14, $rot8);
                scalar_qr!($s0, $s5, $s10, $s15);
                scalar_qr!($s1, $s6, $s11, $s12);
                neon_qr!($x3, $x7, $x11, $x15, $rot8);
                scalar_qr!($s2, $s7, $s8, $s13);
                scalar_qr!($s3, $s4, $s9, $s14);
                // NEON diagonal rounds + Scalar double-round #2 (columns + diagonals)
                neon_qr!($x0, $x5, $x10, $x15, $rot8);
                scalar_qr!($s0, $s4, $s8, $s12);
                scalar_qr!($s1, $s5, $s9, $s13);
                neon_qr!($x1, $x6, $x11, $x12, $rot8);
                scalar_qr!($s2, $s6, $s10, $s14);
                scalar_qr!($s3, $s7, $s11, $s15);
                neon_qr!($x2, $x7, $x8, $x13, $rot8);
                scalar_qr!($s0, $s5, $s10, $s15);
                scalar_qr!($s1, $s6, $s11, $s12);
                neon_qr!($x3, $x4, $x9, $x14, $rot8);
                scalar_qr!($s2, $s7, $s8, $s13);
                scalar_qr!($s3, $s4, $s9, $s14);
            }
        };
    }

    /// Initializes the 16 NEON SOA state registers from pinned `(c_v, k_lo, k_hi)` + `ctr_v` +
    /// `nonce`.
    macro_rules! init_neon_state {
        ($c_v:ident, $k_lo:ident, $k_hi:ident, $ctr_v:ident, $n_v:ident =>
         $x0:ident, $x1:ident, $x2:ident, $x3:ident,
         $x4:ident, $x5:ident, $x6:ident, $x7:ident,
         $x8:ident, $x9:ident, $x10:ident, $x11:ident,
         $x12:ident, $x13:ident, $x14:ident, $x15:ident) => {
            // SAFETY: `pin_v` is register-only.
            let (pc, pkl, pkh) = unsafe { (pin_v($c_v), pin_v($k_lo), pin_v($k_hi)) };
            let mut $x0 = vdupq_laneq_u32::<0>(pc);
            let mut $x1 = vdupq_laneq_u32::<1>(pc);
            let mut $x2 = vdupq_laneq_u32::<2>(pc);
            let mut $x3 = vdupq_laneq_u32::<3>(pc);
            let mut $x4 = vdupq_laneq_u32::<0>(pkl);
            let mut $x5 = vdupq_laneq_u32::<1>(pkl);
            let mut $x6 = vdupq_laneq_u32::<2>(pkl);
            let mut $x7 = vdupq_laneq_u32::<3>(pkl);
            let mut $x8 = vdupq_laneq_u32::<0>(pkh);
            let mut $x9 = vdupq_laneq_u32::<1>(pkh);
            let mut $x10 = vdupq_laneq_u32::<2>(pkh);
            let mut $x11 = vdupq_laneq_u32::<3>(pkh);
            let mut $x12 = $ctr_v;
            let mut $x13 = vdupq_laneq_u32::<1>($n_v);
            let mut $x14 = vdupq_laneq_u32::<2>($n_v);
            let mut $x15 = vdupq_laneq_u32::<3>($n_v);
        };
    }

    /// Folds the initial state back into the 16 NEON SOA state registers and stores 4 blocks.
    macro_rules! finish_neon_4 {
        ($dst:expr, $c_v:ident, $k_lo:ident, $k_hi:ident, $ctr_v:ident, $n_v:ident,
         $x0:ident, $x1:ident, $x2:ident, $x3:ident,
         $x4:ident, $x5:ident, $x6:ident, $x7:ident,
         $x8:ident, $x9:ident, $x10:ident, $x11:ident,
         $x12:ident, $x13:ident, $x14:ident, $x15:ident) => {
            // SAFETY: `pin_v` is register-only; caller guarantees `$dst` has at least 4 blocks.
            unsafe {
                let (pc, pkl, pkh) = (pin_v($c_v), pin_v($k_lo), pin_v($k_hi));
                $x0 = vaddq_u32($x0, vdupq_laneq_u32::<0>(pc));
                $x1 = vaddq_u32($x1, vdupq_laneq_u32::<1>(pc));
                $x2 = vaddq_u32($x2, vdupq_laneq_u32::<2>(pc));
                $x3 = vaddq_u32($x3, vdupq_laneq_u32::<3>(pc));
                store_row4($dst, 0, $x0, $x1, $x2, $x3);
                $x4 = vaddq_u32($x4, vdupq_laneq_u32::<0>(pkl));
                $x5 = vaddq_u32($x5, vdupq_laneq_u32::<1>(pkl));
                $x6 = vaddq_u32($x6, vdupq_laneq_u32::<2>(pkl));
                $x7 = vaddq_u32($x7, vdupq_laneq_u32::<3>(pkl));
                store_row4($dst, 16, $x4, $x5, $x6, $x7);
                $x8 = vaddq_u32($x8, vdupq_laneq_u32::<0>(pkh));
                $x9 = vaddq_u32($x9, vdupq_laneq_u32::<1>(pkh));
                $x10 = vaddq_u32($x10, vdupq_laneq_u32::<2>(pkh));
                $x11 = vaddq_u32($x11, vdupq_laneq_u32::<3>(pkh));
                store_row4($dst, 32, $x8, $x9, $x10, $x11);
                $x12 = vaddq_u32($x12, $ctr_v);
                $x13 = vaddq_u32($x13, vdupq_laneq_u32::<1>($n_v));
                $x14 = vaddq_u32($x14, vdupq_laneq_u32::<2>($n_v));
                $x15 = vaddq_u32($x15, vdupq_laneq_u32::<3>($n_v));
                store_row4($dst, 48, $x12, $x13, $x14, $x15);
            }
        };
    }

    /// Writes a completed scalar block (after folding initial state) to `dst`.
    #[inline]
    fn store_scalar_block(
        dst: &mut [u8; 64],
        s: [u32; 16],
        key: &[u32; 8],
        ctr: u32,
        nonce: &[u32; 3],
    ) {
        let c = super::CHACHA_CONST;
        // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
        let k = unsafe { pin_key_ref(key) };
        let out = [
            s[0].wrapping_add(c[0]),
            s[1].wrapping_add(c[1]),
            s[2].wrapping_add(c[2]),
            s[3].wrapping_add(c[3]),
            s[4].wrapping_add(k[0]),
            s[5].wrapping_add(k[1]),
            s[6].wrapping_add(k[2]),
            s[7].wrapping_add(k[3]),
            s[8].wrapping_add(k[4]),
            s[9].wrapping_add(k[5]),
            s[10].wrapping_add(k[6]),
            s[11].wrapping_add(k[7]),
            s[12].wrapping_add(ctr),
            s[13].wrapping_add(nonce[0]),
            s[14].wrapping_add(nonce[1]),
            s[15].wrapping_add(nonce[2]),
        ];
        for (o, w) in dst.as_chunks_mut::<4>().0.iter_mut().zip(out) {
            *o = w.to_le_bytes();
        }
    }

    /// Transposes 4 SOA vectors `(v0..v3)` (4 words across 4 blocks) and stores each block's 16
    /// bytes at `dst[b] + off`.
    ///
    /// # Safety
    /// `dst` has at least 4 blocks and `off <= 48`.
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn store_row4(
        dst: &mut [[u8; 64]],
        off: usize,
        v0: uint32x4_t,
        v1: uint32x4_t,
        v2: uint32x4_t,
        v3: uint32x4_t,
    ) {
        let t0 = vreinterpretq_u64_u32(vtrn1q_u32(v0, v1));
        let t1 = vreinterpretq_u64_u32(vtrn2q_u32(v0, v1));
        let t2 = vreinterpretq_u64_u32(vtrn1q_u32(v2, v3));
        let t3 = vreinterpretq_u64_u32(vtrn2q_u32(v2, v3));
        let b0 = vreinterpretq_u8_u32(vreinterpretq_u32_u64(vtrn1q_u64(t0, t2)));
        let b1 = vreinterpretq_u8_u32(vreinterpretq_u32_u64(vtrn1q_u64(t1, t3)));
        let b2 = vreinterpretq_u8_u32(vreinterpretq_u32_u64(vtrn2q_u64(t0, t2)));
        let b3 = vreinterpretq_u8_u32(vreinterpretq_u32_u64(vtrn2q_u64(t1, t3)));
        // SAFETY: caller guarantees `dst.len() >= 4` and `off <= 48`.
        unsafe {
            vst1q_u8(dst[0].as_mut_ptr().add(off), b0);
            vst1q_u8(dst[1].as_mut_ptr().add(off), b1);
            vst1q_u8(dst[2].as_mut_ptr().add(off), b2);
            vst1q_u8(dst[3].as_mut_ptr().add(off), b3);
        }
    }

    /// Core 6-way NEON+2xScalar loop + 5-way / 4-way / 1-way tails, shared by `blocks_neon` and
    /// `fke_neon` (when inlined with `nonce == &[0, 0, 0]`, LLVM constant-folds the zero nonce).
    ///
    /// # Safety
    /// The CPU has NEON (`has(NEON)`).
    #[inline]
    #[target_feature(enable = "neon")]
    unsafe fn run_neon_blocks(
        key: &[u32; 8],
        nonce: &[u32; 3],
        mut counter: u32,
        blocks: &mut [[u8; 64]],
        vecs: NeonVecs,
    ) {
        let NeonVecs {
            rot8,
            c_v,
            k_lo,
            k_hi,
            n_v,
        } = vecs;
        let c = super::CHACHA_CONST;
        let (chunks6, rest6) = blocks.as_chunks_mut::<6>();
        if !chunks6.is_empty() {
            let ctr_init = [
                counter,
                counter.wrapping_add(1),
                counter.wrapping_add(2),
                counter.wrapping_add(3),
            ];
            // SAFETY: `ctr_init` has 4 `u32`s.
            let mut ctr_v = unsafe { vld1q_u32(ctr_init.as_ptr()) };
            let step6 = vdupq_n_u32(6);

            for chunk in chunks6 {
                init_neon_state!(
                    c_v, k_lo, k_hi, ctr_v, n_v =>
                    x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15
                );
                // First half of NEON (5 double-rounds) + full Scalar block A (`counter + 4`).
                let sa_ctr = counter.wrapping_add(4);
                // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
                let ka = unsafe { pin_key_ref(key) };
                let (mut s0, mut s1, mut s2, mut s3) = (c[0], c[1], c[2], c[3]);
                let (mut s4, mut s5, mut s6, mut s7) = (ka[0], ka[1], ka[2], ka[3]);
                let (mut s8, mut s9, mut s10, mut s11) = (ka[4], ka[5], ka[6], ka[7]);
                let (mut s12, mut s13, mut s14, mut s15) = (sa_ctr, nonce[0], nonce[1], nonce[2]);
                half_neon_full_scalar!(
                    x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15, rot8, s0,
                    s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15
                );
                store_scalar_block(
                    &mut chunk[4],
                    [
                        s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15,
                    ],
                    key,
                    sa_ctr,
                    nonce,
                );

                // Second half of NEON (5 double-rounds) + full Scalar block B (`counter + 5`).
                let sb_ctr = counter.wrapping_add(5);
                // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
                let kb = unsafe { pin_key_ref(key) };
                let (mut t0, mut t1, mut t2, mut t3) = (c[0], c[1], c[2], c[3]);
                let (mut t4, mut t5, mut t6, mut t7) = (kb[0], kb[1], kb[2], kb[3]);
                let (mut t8, mut t9, mut t10, mut t11) = (kb[4], kb[5], kb[6], kb[7]);
                let (mut t12, mut t13, mut t14, mut t15) = (sb_ctr, nonce[0], nonce[1], nonce[2]);
                half_neon_full_scalar!(
                    x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15, rot8, t0,
                    t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12, t13, t14, t15
                );
                finish_neon_4!(
                    &mut chunk[..4],
                    c_v,
                    k_lo,
                    k_hi,
                    ctr_v,
                    n_v,
                    x0,
                    x1,
                    x2,
                    x3,
                    x4,
                    x5,
                    x6,
                    x7,
                    x8,
                    x9,
                    x10,
                    x11,
                    x12,
                    x13,
                    x14,
                    x15
                );
                store_scalar_block(
                    &mut chunk[5],
                    [
                        t0, t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12, t13, t14, t15,
                    ],
                    key,
                    sb_ctr,
                    nonce,
                );

                ctr_v = vaddq_u32(ctr_v, step6);
                counter = counter.wrapping_add(6);
            }
        }

        if rest6.len() == 5 {
            // 5-way tail (4 NEON + 1 Scalar): exact finish for 64-block (4 KiB) FKE requests!
            let ctr_init = [
                counter,
                counter.wrapping_add(1),
                counter.wrapping_add(2),
                counter.wrapping_add(3),
            ];
            // SAFETY: `ctr_init` has 4 `u32`s.
            let ctr_v = unsafe { vld1q_u32(ctr_init.as_ptr()) };
            init_neon_state!(
                c_v, k_lo, k_hi, ctr_v, n_v =>
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15
            );
            let s_ctr = counter.wrapping_add(4);
            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let ks = unsafe { pin_key_ref(key) };
            let (mut s0, mut s1, mut s2, mut s3) = (c[0], c[1], c[2], c[3]);
            let (mut s4, mut s5, mut s6, mut s7) = (ks[0], ks[1], ks[2], ks[3]);
            let (mut s8, mut s9, mut s10, mut s11) = (ks[4], ks[5], ks[6], ks[7]);
            let (mut s12, mut s13, mut s14, mut s15) = (s_ctr, nonce[0], nonce[1], nonce[2]);
            for _ in 0..10 {
                neon_qr!(x0, x4, x8, x12, rot8);
                scalar_qr!(s0, s4, s8, s12);
                neon_qr!(x1, x5, x9, x13, rot8);
                scalar_qr!(s1, s5, s9, s13);
                neon_qr!(x2, x6, x10, x14, rot8);
                scalar_qr!(s2, s6, s10, s14);
                neon_qr!(x3, x7, x11, x15, rot8);
                scalar_qr!(s3, s7, s11, s15);
                neon_qr!(x0, x5, x10, x15, rot8);
                scalar_qr!(s0, s5, s10, s15);
                neon_qr!(x1, x6, x11, x12, rot8);
                scalar_qr!(s1, s6, s11, s12);
                neon_qr!(x2, x7, x8, x13, rot8);
                scalar_qr!(s2, s7, s8, s13);
                neon_qr!(x3, x4, x9, x14, rot8);
                scalar_qr!(s3, s4, s9, s14);
            }
            finish_neon_4!(
                &mut rest6[..4],
                c_v,
                k_lo,
                k_hi,
                ctr_v,
                n_v,
                x0,
                x1,
                x2,
                x3,
                x4,
                x5,
                x6,
                x7,
                x8,
                x9,
                x10,
                x11,
                x12,
                x13,
                x14,
                x15
            );
            store_scalar_block(
                &mut rest6[4],
                [
                    s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15,
                ],
                key,
                s_ctr,
                nonce,
            );
            return;
        }

        if rest6.len() == 4 {
            let ctr_init = [
                counter,
                counter.wrapping_add(1),
                counter.wrapping_add(2),
                counter.wrapping_add(3),
            ];
            // SAFETY: `ctr_init` has 4 `u32`s.
            let ctr_v = unsafe { vld1q_u32(ctr_init.as_ptr()) };
            init_neon_state!(
                c_v, k_lo, k_hi, ctr_v, n_v =>
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15
            );
            for _ in 0..10 {
                neon_qr!(x0, x4, x8, x12, rot8);
                neon_qr!(x1, x5, x9, x13, rot8);
                neon_qr!(x2, x6, x10, x14, rot8);
                neon_qr!(x3, x7, x11, x15, rot8);
                neon_qr!(x0, x5, x10, x15, rot8);
                neon_qr!(x1, x6, x11, x12, rot8);
                neon_qr!(x2, x7, x8, x13, rot8);
                neon_qr!(x3, x4, x9, x14, rot8);
            }
            finish_neon_4!(
                rest6, c_v, k_lo, k_hi, ctr_v, n_v, x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10,
                x11, x12, x13, x14, x15
            );
            return;
        }

        for block in rest6 {
            let row3 = [counter, nonce[0], nonce[1], nonce[2]];
            // SAFETY: `row3` has 4 words.
            let i3 = unsafe { vld1q_u32(row3.as_ptr()) };
            let (mut r0, mut r1, mut r2, mut r3) = (c_v, k_lo, k_hi, i3);
            for _ in 0..10 {
                neon_qr!(r0, r1, r2, r3, rot8);
                r1 = vextq_u32::<1>(r1, r1);
                r2 = vextq_u32::<2>(r2, r2);
                r3 = vextq_u32::<3>(r3, r3);
                neon_qr!(r0, r1, r2, r3, rot8);
                r1 = vextq_u32::<3>(r1, r1);
                r2 = vextq_u32::<2>(r2, r2);
                r3 = vextq_u32::<1>(r3, r3);
            }
            let bp = block.as_mut_ptr();
            // SAFETY: `block` is 64 bytes = 4 16-byte stores.
            unsafe {
                vst1q_u8(bp, vreinterpretq_u8_u32(vaddq_u32(r0, c_v)));
                vst1q_u8(bp.add(16), vreinterpretq_u8_u32(vaddq_u32(r1, k_lo)));
                vst1q_u8(bp.add(32), vreinterpretq_u8_u32(vaddq_u32(r2, k_hi)));
                vst1q_u8(bp.add(48), vreinterpretq_u8_u32(vaddq_u32(r3, i3)));
            }
            counter = counter.wrapping_add(1);
        }
    }

    /// 6-way NEON+2xScalar hybrid ChaCha20 with 5/4/1-block tails.
    ///
    /// # Safety
    /// The CPU has NEON (`has(NEON)`).
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn blocks_neon(
        key: &[u32; 8],
        nonce: &[u32; 3],
        counter: u32,
        blocks: &mut [[u8; 64]],
    ) {
        // SAFETY: `ROT8_BYTES` has 16 bytes; `CHACHA_CONST` is 4 words; `key` is 8 words.
        let (rot8, c_v, k_lo, k_hi) = unsafe {
            (
                vld1q_u8(ROT8_BYTES.as_ptr()),
                vld1q_u32(super::CHACHA_CONST.as_ptr()),
                vld1q_u32(key.as_ptr()),
                vld1q_u32(key.as_ptr().add(4)),
            )
        };
        let n_arr = [0u32, nonce[0], nonce[1], nonce[2]];
        // SAFETY: `n_arr` has 4 words.
        let n_v = unsafe { vld1q_u32(n_arr.as_ptr()) };
        // SAFETY: NEON is enabled.
        unsafe {
            run_neon_blocks(
                key,
                nonce,
                counter,
                blocks,
                NeonVecs {
                    rot8,
                    c_v,
                    k_lo,
                    k_hi,
                    n_v,
                },
            );
        }
    }

    /// Single-pass 6-way NEON+2xScalar fast-key-erasure ChaCha20 (block 0 low 32 B -> `next_key`,
    /// blocks `1..=blocks.len()` -> `blocks`, zero nonce).
    ///
    /// # Safety
    /// The CPU has NEON (`has(NEON)`).
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn fke_neon(
        key: &[u32; 8],
        next_key: &mut [u32; 8],
        blocks: &mut [[u8; 64]],
    ) {
        // SAFETY: `ROT8_BYTES` has 16 bytes; `CHACHA_CONST` is 4 words; `key` is 8 words.
        let (rot8, c_v, k_lo, k_hi) = unsafe {
            (
                vld1q_u8(ROT8_BYTES.as_ptr()),
                vld1q_u32(super::CHACHA_CONST.as_ptr()),
                vld1q_u32(key.as_ptr()),
                vld1q_u32(key.as_ptr().add(4)),
            )
        };
        let n_v = vdupq_n_u32(0);
        let c = super::CHACHA_CONST;

        if let Some((first5, more)) = blocks.split_at_mut_checked(5) {
            // Batch 0 (6 blocks): Scalar A = block 0 -> `next_key`, NEON 4-way = blocks 1..=4 ->
            // `first5[0..4]`, Scalar B = block 5 -> `first5[4]`.
            let ctr_init = [1u32, 2, 3, 4];
            // SAFETY: `ctr_init` has 4 `u32`s.
            let ctr_v = unsafe { vld1q_u32(ctr_init.as_ptr()) };
            init_neon_state!(
                c_v, k_lo, k_hi, ctr_v, n_v =>
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15
            );
            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let ka = unsafe { pin_key_ref(key) };
            let (mut s0, mut s1, mut s2, mut s3) = (c[0], c[1], c[2], c[3]);
            let (mut s4, mut s5, mut s6, mut s7) = (ka[0], ka[1], ka[2], ka[3]);
            let (mut s8, mut s9, mut s10, mut s11) = (ka[4], ka[5], ka[6], ka[7]);
            let (mut s12, mut s13, mut s14, mut s15) = (0u32, 0u32, 0u32, 0u32);
            half_neon_full_scalar!(
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15, rot8, s0, s1,
                s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15
            );
            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let kf = unsafe { pin_key_ref(key) };
            next_key[0] = s0.wrapping_add(c[0]);
            next_key[1] = s1.wrapping_add(c[1]);
            next_key[2] = s2.wrapping_add(c[2]);
            next_key[3] = s3.wrapping_add(c[3]);
            next_key[4] = s4.wrapping_add(kf[0]);
            next_key[5] = s5.wrapping_add(kf[1]);
            next_key[6] = s6.wrapping_add(kf[2]);
            next_key[7] = s7.wrapping_add(kf[3]);

            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let kb = unsafe { pin_key_ref(key) };
            let (mut t0, mut t1, mut t2, mut t3) = (c[0], c[1], c[2], c[3]);
            let (mut t4, mut t5, mut t6, mut t7) = (kb[0], kb[1], kb[2], kb[3]);
            let (mut t8, mut t9, mut t10, mut t11) = (kb[4], kb[5], kb[6], kb[7]);
            let (mut t12, mut t13, mut t14, mut t15) = (5u32, 0u32, 0u32, 0u32);
            half_neon_full_scalar!(
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15, rot8, t0, t1,
                t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12, t13, t14, t15
            );
            finish_neon_4!(
                &mut first5[..4],
                c_v,
                k_lo,
                k_hi,
                ctr_v,
                n_v,
                x0,
                x1,
                x2,
                x3,
                x4,
                x5,
                x6,
                x7,
                x8,
                x9,
                x10,
                x11,
                x12,
                x13,
                x14,
                x15
            );
            store_scalar_block(
                &mut first5[4],
                [
                    t0, t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12, t13, t14, t15,
                ],
                key,
                5,
                &[0, 0, 0],
            );

            if !more.is_empty() {
                // SAFETY: NEON is enabled.
                unsafe {
                    run_neon_blocks(
                        key,
                        &[0, 0, 0],
                        6,
                        more,
                        NeonVecs {
                            rot8,
                            c_v,
                            k_lo,
                            k_hi,
                            n_v,
                        },
                    );
                }
            }
            return;
        }

        if blocks.len() == 4 {
            // 5-way hybrid: Scalar = block 0 -> `next_key`, NEON 4-way = blocks 1..=4 -> `blocks`.
            let ctr_init = [1u32, 2, 3, 4];
            // SAFETY: `ctr_init` has 4 `u32`s.
            let ctr_v = unsafe { vld1q_u32(ctr_init.as_ptr()) };
            init_neon_state!(
                c_v, k_lo, k_hi, ctr_v, n_v =>
                x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10, x11, x12, x13, x14, x15
            );
            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let ks = unsafe { pin_key_ref(key) };
            let (mut s0, mut s1, mut s2, mut s3) = (c[0], c[1], c[2], c[3]);
            let (mut s4, mut s5, mut s6, mut s7) = (ks[0], ks[1], ks[2], ks[3]);
            let (mut s8, mut s9, mut s10, mut s11) = (ks[4], ks[5], ks[6], ks[7]);
            let (mut s12, mut s13, mut s14, mut s15) = (0u32, 0u32, 0u32, 0u32);
            for _ in 0..10 {
                neon_qr!(x0, x4, x8, x12, rot8);
                scalar_qr!(s0, s4, s8, s12);
                neon_qr!(x1, x5, x9, x13, rot8);
                scalar_qr!(s1, s5, s9, s13);
                neon_qr!(x2, x6, x10, x14, rot8);
                scalar_qr!(s2, s6, s10, s14);
                neon_qr!(x3, x7, x11, x15, rot8);
                scalar_qr!(s3, s7, s11, s15);
                neon_qr!(x0, x5, x10, x15, rot8);
                scalar_qr!(s0, s5, s10, s15);
                neon_qr!(x1, x6, x11, x12, rot8);
                scalar_qr!(s1, s6, s11, s12);
                neon_qr!(x2, x7, x8, x13, rot8);
                scalar_qr!(s2, s7, s8, s13);
                neon_qr!(x3, x4, x9, x14, rot8);
                scalar_qr!(s3, s4, s9, s14);
            }
            finish_neon_4!(
                blocks, c_v, k_lo, k_hi, ctr_v, n_v, x0, x1, x2, x3, x4, x5, x6, x7, x8, x9, x10,
                x11, x12, x13, x14, x15
            );
            // SAFETY: `pin_key_ref` returns `&[u32; 8]` referencing `key`.
            let kf = unsafe { pin_key_ref(key) };
            next_key[0] = s0.wrapping_add(c[0]);
            next_key[1] = s1.wrapping_add(c[1]);
            next_key[2] = s2.wrapping_add(c[2]);
            next_key[3] = s3.wrapping_add(c[3]);
            next_key[4] = s4.wrapping_add(kf[0]);
            next_key[5] = s5.wrapping_add(kf[1]);
            next_key[6] = s6.wrapping_add(kf[2]);
            next_key[7] = s7.wrapping_add(kf[3]);
            return;
        }

        // `< 4` output blocks: 1-block row-wise NEON for block 0 -> `next_key`, then `blocks`.
        let (mut r0, mut r1, mut r2, mut r3) = (c_v, k_lo, k_hi, n_v);
        for _ in 0..10 {
            neon_qr!(r0, r1, r2, r3, rot8);
            r1 = vextq_u32::<1>(r1, r1);
            r2 = vextq_u32::<2>(r2, r2);
            r3 = vextq_u32::<3>(r3, r3);
            neon_qr!(r0, r1, r2, r3, rot8);
            r1 = vextq_u32::<3>(r1, r1);
            r2 = vextq_u32::<2>(r2, r2);
            r3 = vextq_u32::<1>(r3, r3);
        }
        let kp = next_key.as_mut_ptr();
        // SAFETY: `next_key` is 8 `u32` words = 2 128-bit stores.
        unsafe {
            vst1q_u32(kp, vaddq_u32(r0, c_v));
            vst1q_u32(kp.add(4), vaddq_u32(r1, k_lo));
        }
        if !blocks.is_empty() {
            // SAFETY: NEON is enabled.
            unsafe {
                run_neon_blocks(
                    key,
                    &[0, 0, 0],
                    1,
                    blocks,
                    NeonVecs {
                        rot8,
                        c_v,
                        k_lo,
                        k_hi,
                        n_v,
                    },
                );
            }
        }
    }
}
