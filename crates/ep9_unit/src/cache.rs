//! The A1 code cache (docs/plan/notes/a1-design.md section 3; H35 S4, "code cache entry: steps
//! 1-3 only"): the key text (version 1), the entry file, lookup, store, sweep and the counts.
//! No binary opens a cache yet; `ep9` reads it behind a flag, OFF by default, from PR-C on.
//!
//! ```text
//!  file text t, kind k, flags f (what the caller asks the front end for)
//!    Request::new(k, f, t) --cache.key--> Key = SHA-256 of the key text          (hash time)
//!    cache.lookup(&key, t)
//!      no regular file (none, a directory, a FIFO, a device: a read could block or never end),
//!      or a file that cannot be read ---------------------------------------------> Miss
//!      1 a file longer than 64 + max_unit_len: a Length drop, never read in full;
//!        length >= 64, magic, version, header size, reserved = 0, unit_len = length - 64
//!      2 envelope key == the asked key                    (a renamed or copied file)
//!      3 unit magic and ABI (peek_header); unit build id == the cache's build id
//!      4 decode_unit: layout, content hash, structure                           (decode time)
//!      5 code kind and TS bits == the request's; asked strict => unit strict;
//!        no source inside
//!      6 unit source_len == len; unit source_hash == the text digest of the key
//!      7 attach t as the source; verify()                                       (verify time)
//!      a step fails -> Drop(reason): the file is deleted; the caller compiles t and stores
//!      every step passes ---------------------------------------------------------> Hit(unit)
//!    cache.store(&key, &unit)                  (after a Miss or a Drop, and a compile)
//!      not stored: a text under min_len, a unit over the size limit, a unit that does not
//!      fit the key
//!      <root>/cc1/<build id hex>/<key hex 0..2>/<key hex>.ep9cc: a temp file, then a rename
//!      a write error turns the cache off (no read, no store after it); never an exit status
//!      the first store of a Cache sweeps: old build directories, then the size cap
//! ```
//!
//! # Key text (version 1)
//!
//! ```text
//! ep9-code-cache-key 1
//! build <32 hex: the engine build id>
//! abi <decimal: ep9_bytecode::ABI_VERSION>
//! kind <script | completion | module | commonjs>
//! flags <8 hex: the requested unit flags (code kind, strict, the 4 TS bits)>
//! len <decimal: byte length of the text>
//! text <64 hex: SHA-256 of the text>
//! ```
//!
//! The key is SHA-256 of these 7 lines, each ended by one `\n` ([`key_text`];
//! `tests/golden/cache-key.txt` pins one sample).
//!
//! | Rule | Text |
//! |---|---|
//! | KR-1 | The key covers all of the compile input and nothing else: build id, ABI, kind, requested flags, text |
//! | KR-2 | Files only. A text of `eval`, `Function()`, `node:vm` or `-e` never reaches this cache: the string compile check runs on each such compile. [`Kind`] has no eval kind, and [`Request::new`] refuses the eval code kind |
//! | KR-3 | `text` is SHA-256 of the exact `&str` that the front end gets (for CommonJS: the wrapper text). A unit's `source_hash` is never a key: for eval text it hashes the parse text, where each lone surrogate is U+FFFD |
//! | KR-4 | No path, no time stamp, no file size, no working directory, no environment |
//! | KR-5 | `flags` is what the caller asked for, in the bit layout of the unit flags word ([`REQUEST_FLAGS`]). A hit checks the unit's own flags against it |
//! | KR-6 | No snapshot id, no CPU, no native contract version, no run-time flag |
//! | KR-7 | The cache opens only for a clean tree at the commit that the build id text names, and never under an `EP9_BUILD_ID` override ([`open`], [`Off`]) |
//!
//! # Entry file (version 1)
//!
//! ```text
//!    0 magic "\x89EP9CC\r\n"    8 version u32 (1)    12 header_size u32 (64)
//!   16 key [32]                 48 unit_len u64      56 reserved [8] = 0
//!   64 CompiledUnit bytes (H02 form; no source; its header build id = this build's id)
//! ```
//!
//! `tests/golden/cache-entry-v1.hex` pins the envelope. The entry holds no source: the source
//! is the file the entry was made from, and the caller reads it in any case.
//!
//! # The equality invariant
//!
//! For each file text `t`, kind `k` and flags `f`: after a store, `lookup(key(t, k, f), t)` gives
//! a unit equal to the unit that the same compile gives (the build id field apart), with the
//! same content hash (`tests/invalidation.rs`: `hit_equals_compile_on_the_corpus` on a sample,
//! `hit_equals_compile_on_the_full_corpus` on the BytecodeGen corpus, ignored by default).
//!
//! # Tree state (KR-7)
//!
//! The build id names no tree state (C-19), so a dirty tree would read the entries of its clean
//! commit, and two trees built with one `EP9_BUILD_ID` override would share entries. The binary
//! owns its tree state: its build step writes a freshness line (`commit <sha> clean | dirty`,
//! or `commit unknown`; `crates/ep9_cli/build.rs`), which [`Tree::from_line`] reads. This crate
//! owns the id text (the text that `build.rs` hashed into [`crate::ENGINE_BUILD_ID`]). [`open`]
//! gives a cache only when the tree is clean, the id text is the hashed form (not an override)
//! and both name one commit; else [`Off`] names the reason. Tests give the id text as an
//! argument ([`open_with_id_text`]); the build id is then the hash of that text.
//!
//! # Not decided here
//!
//! The root directory and the default (OFF) are the binary's (`--code-cache`, `EP9_CODE_CACHE`;
//! [`user_cache_root`] is the OS default). The sweep runs at most once per [`Cache`]; a binary
//! opens one cache per process.
//!
//! The store floor [`DEFAULT_MIN_LEN`] (4,096 B) and the cap [`DEFAULT_MAX_BYTES`] (512 MiB) are
//! guesses (G) until the G13 bench rows C and D measure the read and store costs.
//!
//! Trust: the cache trusts each file under its root. The checks prove the text and the
//! build, not who wrote the bytecode, so the root must be a directory that only this user can
//! write (the [`user_cache_root`] default is one). The cache makes its directories 0o700 and its
//! entries 0o600 (Unix), a lookup reads only a regular file of entry size, and the sweep
//! follows no link. Whether a root that other users can write is allowed is the binary's call.

use core::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use ep9_bytecode::sha256::{Digest, sha256, to_hex};
use ep9_bytecode::{
    ABI_VERSION, CodeKind, CompiledUnit, Constant, LoadError, UnitString, VerifiedUnit,
    decode_unit, peek_header, unit_flags, verify,
};

use crate::header::{SOURCE_FLAGS_DEFINED, source_flags_valid};

/// The version of the key text (its first line).
pub const KEY_TEXT_VERSION: u32 = 1;
/// The magic of an entry file: a high byte, "EP9CC", CR LF (the unit and blob magic form).
pub const ENTRY_MAGIC: [u8; 8] = [0x89, b'E', b'P', b'9', b'C', b'C', 0x0D, 0x0A];
/// The version of the entry envelope.
pub const ENTRY_VERSION: u32 = 1;
/// The size of the entry envelope; the CompiledUnit starts here.
pub const ENTRY_HEADER_SIZE: usize = 64;
/// The file name extension of an entry.
pub const ENTRY_EXTENSION: &str = "ep9cc";
/// The directory below the root that holds the build directories (version 1 of the layout).
pub const STORE_DIR: &str = "cc1";
/// The store floor: a text shorter than this is not stored (G: the read costs more than the
/// compile).
pub const DEFAULT_MIN_LEN: usize = 4096;
/// The size cap of the whole cache directory (G).
pub const DEFAULT_MAX_BYTES: u64 = 512 << 20;
/// A build directory that no store wrote to for this long is removed by the sweep.
pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The largest unit an entry holds: `CompiledUnit::to_bytes` panics above `u32::MAX` bytes.
pub const MAX_UNIT_LEN: u64 = u32::MAX as u64;
/// A temp file of a writer that stopped: the sweep removes it after this long. A younger temp
/// file is never removed: its writer may still rename it.
const TEMP_MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// The temp names a store tries when a name exists (another writer's file: never removed).
const TEMP_TRIES: u32 = 64;

/// The requested flag bits a key may hold: the unit flag bits of the goal, strict and the TS
/// bits ([`crate::SOURCE_FLAGS_DEFINED`]).
pub const REQUEST_FLAGS: u32 = SOURCE_FLAGS_DEFINED;

/// The TS bits of the unit flags word: `TYPESCRIPT` and its 3 option bits.
const TS_BITS: u32 = unit_flags::TYPESCRIPT
    | unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS
    | unit_flags::TS_EXPERIMENTAL_DECORATORS
    | unit_flags::TS_EMIT_DECORATOR_METADATA;

/// Byte offsets of the entry envelope.
pub mod entry_offsets {
    /// Magic, 8 bytes.
    pub const MAGIC: usize = 0;
    /// Envelope version, u32.
    pub const VERSION: usize = 8;
    /// Envelope size, u32.
    pub const HEADER_SIZE: usize = 12;
    /// The key, 32 bytes.
    pub const KEY: usize = 16;
    /// Length of the unit bytes, u64.
    pub const UNIT_LEN: usize = 48;
    /// Reserved, 8 bytes, zero.
    pub const RESERVED: usize = 56;
}

// ---- Request and key -------------------------------------------------------------------------

/// How the caller compiles the text: one text gives another unit in each kind (KR-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A script (`ep9_frontend::compile` with a script goal).
    Script,
    /// A script with its completion value (`compile_script_with_completion`).
    Completion,
    /// An ES module (`ep9_frontend::compile` with `SourceOpts::module()`).
    Module,
    /// A CommonJS module: the wrapper text, compiled as a completion script.
    CommonJs,
}

impl Kind {
    /// Every kind.
    pub const ALL: [Kind; 4] = [Self::Script, Self::Completion, Self::Module, Self::CommonJs];

    /// The word in the key text.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Completion => "completion",
            Self::Module => "module",
            Self::CommonJs => "commonjs",
        }
    }

    /// The code kind of the unit that this kind compiles to.
    pub const fn code_kind(self) -> CodeKind {
        match self {
            Self::Module => CodeKind::Module,
            Self::Script | Self::Completion | Self::CommonJs => CodeKind::Script,
        }
    }
}

/// Why [`Request::new`] refused its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadRequest {
    /// A bit outside [`REQUEST_FLAGS`], an unknown code kind, or a TS option bit without the
    /// TS bit.
    Flags(u32),
    /// The code kind of the flags is not the kind's, or a module request is not strict.
    KindFlags {
        /// The kind.
        kind: Kind,
        /// The flags.
        flags: u32,
    },
    /// The text is longer than a unit can name (`source_len` is a u32).
    TooLong(usize),
}

impl fmt::Display for BadRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flags(v) => write!(f, "invalid requested flags {v:#x}"),
            Self::KindFlags { kind, flags } => {
                write!(f, "flags {flags:#x} do not fit the kind {}", kind.name())
            }
            Self::TooLong(n) => write!(f, "a text of {n} bytes is too long for a unit"),
        }
    }
}

impl std::error::Error for BadRequest {}

/// One compile request of a file text: the input of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    kind: Kind,
    flags: u32,
    text: &'a str,
}

impl<'a> Request<'a> {
    /// A request of `kind` with the requested unit `flags` (KR-5) for the file text `text`.
    /// The code kind bits must be the kind's, a module must be strict, and only
    /// [`REQUEST_FLAGS`] may be set.
    pub fn new(kind: Kind, flags: u32, text: &'a str) -> Result<Request<'a>, BadRequest> {
        if flags & !REQUEST_FLAGS != 0 || !source_flags_valid(flags) {
            return Err(BadRequest::Flags(flags));
        }
        let strict = flags & unit_flags::STRICT != 0;
        if flags & unit_flags::CODE_KIND_MASK != kind.code_kind() as u32
            || (kind == Kind::Module && !strict)
        {
            return Err(BadRequest::KindFlags { kind, flags });
        }
        if u32::try_from(text.len()).is_err() {
            return Err(BadRequest::TooLong(text.len()));
        }
        Ok(Request { kind, flags, text })
    }

    /// A JavaScript request of `kind`: strict when `strict` is set (a module is always strict).
    pub fn js(kind: Kind, strict: bool, text: &'a str) -> Result<Request<'a>, BadRequest> {
        let mut flags = kind.code_kind() as u32;
        if strict || kind == Kind::Module {
            flags |= unit_flags::STRICT;
        }
        Request::new(kind, flags, text)
    }

    /// The kind.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The requested flags.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The text.
    pub fn text(&self) -> &'a str {
        self.text
    }
}

/// The key text of version 1 (module doc): `text` is the SHA-256 of a text of `len` bytes.
pub fn key_text(
    build_id: &[u8; 16],
    abi: u32,
    kind: Kind,
    flags: u32,
    len: u64,
    text: &Digest,
) -> String {
    format!(
        "ep9-code-cache-key {KEY_TEXT_VERSION}\nbuild {}\nabi {abi}\nkind {}\nflags {flags:08x}\n\
         len {len}\ntext {}\n",
        to_hex(build_id),
        kind.name(),
        to_hex(text)
    )
}

/// A cache key: SHA-256 of the key text, and the fields a hit checks again (checks 5 and 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    id: Digest,
    kind: Kind,
    flags: u32,
    len: u64,
    text: Digest,
}

impl Key {
    /// The key of `request` for the engine build `build_id` and the bytecode ABI `abi`. It
    /// hashes the text once.
    pub fn new(build_id: &[u8; 16], abi: u32, request: &Request<'_>) -> Key {
        let text = sha256(request.text.as_bytes());
        Key::from_digest(
            build_id,
            abi,
            request.kind,
            request.flags,
            request.text.len() as u64,
            text,
        )
    }

    /// The key of a text of `len` bytes whose SHA-256 is `text`.
    pub fn from_digest(
        build_id: &[u8; 16],
        abi: u32,
        kind: Kind,
        flags: u32,
        len: u64,
        text: Digest,
    ) -> Key {
        let id = sha256(key_text(build_id, abi, kind, flags, len, &text).as_bytes());
        Key {
            id,
            kind,
            flags,
            len,
            text,
        }
    }

    /// SHA-256 of the key text: the entry's name and its envelope key.
    pub fn id(&self) -> &Digest {
        &self.id
    }

    /// [`Key::id`] in lower-case hex.
    pub fn hex(&self) -> String {
        to_hex(&self.id)
    }

    /// The kind.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The requested flags.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// The text length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the text is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// SHA-256 of the text.
    pub fn text_digest(&self) -> &Digest {
        &self.text
    }
}

// ---- Unit flags ------------------------------------------------------------------------------

/// The goal, strict and TS bits of a CompiledUnit header, in the unit flags layout (the
/// container's `source_flags` form).
pub fn unit_source_flags(h: &ep9_bytecode::UnitHeader) -> u32 {
    let mut v = h.code_kind as u32;
    if h.strict {
        v |= unit_flags::STRICT;
    }
    if let Some(ts) = h.typescript {
        v |= unit_flags::TYPESCRIPT;
        if ts.use_define_for_class_fields {
            v |= unit_flags::TS_USE_DEFINE_FOR_CLASS_FIELDS;
        }
        if ts.experimental_decorators {
            v |= unit_flags::TS_EXPERIMENTAL_DECORATORS;
        }
        if ts.emit_decorator_metadata {
            v |= unit_flags::TS_EMIT_DECORATOR_METADATA;
        }
    }
    v
}

/// Whether a unit with the flags `unit` serves a request with the flags `requested`: the same
/// code kind and TS bits, and a strict unit when strict was asked for (a sloppy request may
/// give a strict unit: a `"use strict"` directive).
pub fn flags_fit(unit: u32, requested: u32) -> bool {
    unit & unit_flags::CODE_KIND_MASK == requested & unit_flags::CODE_KIND_MASK
        && unit & TS_BITS == requested & TS_BITS
        && (requested & unit_flags::STRICT == 0 || unit & unit_flags::STRICT != 0)
}

// ---- Size guard ------------------------------------------------------------------------------

/// An upper bound of `CompiledUnit::to_bytes(unit).len()` for the unit without its source (a
/// cache entry and a bytecode section hold none), from the counts alone: nothing is
/// serialized. `to_bytes` panics above `u32::MAX` bytes, so a writer compares this bound with
/// [`MAX_UNIT_LEN`] first (`tests/invalidation.rs`, `inv_x9_size_guard`, checks the bound on
/// the corpus).
pub fn unit_size_bound(unit: &CompiledUnit) -> u64 {
    // Every item at its widest form (H02 tables); a count is a u32 and an id a u32.
    let mut b = Bound(ep9_bytecode::HEADER_SIZE as u64);
    b.add(4);
    for s in &unit.strings {
        b.add(4);
        b.add_n(2, string_units(s));
    }
    b.add(4);
    for s in &unit.scopes {
        b.add(10);
        b.add_n(5, s.slots.len());
    }
    b.add(4);
    for f in &unit.functions {
        b.add(34);
        b.add(4);
        b.add_n(1, f.bytecode.len());
        b.add(4);
        for c in &f.constants {
            b.add(constant_bound(c));
        }
        b.add(4);
        b.add_n(1, f.feedback_slots.len());
        b.add(4);
        b.add_n(21, f.handlers.len());
        // Two LEB128 values per entry (at most 10 bytes each) and a trailing byte.
        b.add(5);
        b.add_n(20, f.positions.len());
        b.add(8);
        if let Some(m) = &f.mapped_parameters {
            b.add_n(4, m.slots.len());
        }
    }
    if let Some(h) = &unit.hints {
        b.add_n(1, h.len());
    }
    if let Some(m) = &unit.module_records {
        b.add(21);
        for r in &m.requested_modules {
            b.add(8);
            b.add_n(8, r.attributes.len());
        }
        b.add_n(16, m.import_entries.len());
        b.add_n(12, m.local_export_entries.len());
        b.add_n(12, m.indirect_export_entries.len());
        b.add_n(4, m.star_export_entries.len());
    }
    b.0
}

fn string_units(s: &UnitString) -> usize {
    s.len()
}

fn constant_bound(c: &Constant) -> u64 {
    let mut b = Bound(1);
    match c {
        Constant::Number(_) => b.add(8),
        Constant::String(_) | Constant::Function(_) | Constant::Scope(_) => b.add(4),
        Constant::BigInt(x) => {
            b.add(5);
            b.add_n(8, x.limbs.len());
        }
        Constant::JumpTable(t) => {
            b.add(4);
            b.add_n(4, t.len());
        }
        Constant::ArrayBoilerplate(e) => {
            b.add(4);
            b.add_n(4, e.len());
        }
        Constant::ObjectBoilerplate(p) => {
            b.add(4);
            b.add_n(8, p.len());
        }
        Constant::TemplateObject(p) => {
            b.add(4);
            b.add_n(8, p.len());
        }
        Constant::Oddball(_) => b.add(1),
    }
    b.0
}

/// A saturating byte count.
struct Bound(u64);

impl Bound {
    fn add(&mut self, n: u64) {
        self.0 = self.0.saturating_add(n);
    }

    fn add_n(&mut self, each: u64, count: usize) {
        self.add(each.saturating_mul(count as u64));
    }
}

// ---- Entry bytes -----------------------------------------------------------------------------

/// Why a lookup dropped an entry (the module doc's steps 1-7). The caller compiles the file
/// and stores again; no reason is an error exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DropReason {
    /// Step 1: longer than the envelope plus the cache's largest unit
    /// ([`Config::max_unit_len`], never read in full), shorter than the envelope, or `unit_len`
    /// is not the rest of the file.
    Length,
    /// Step 1: the magic.
    Magic,
    /// Step 1: another envelope version.
    Version,
    /// Step 1: another envelope size.
    HeaderSize,
    /// Step 1: a reserved envelope byte is not zero.
    Reserved,
    /// Step 2: the envelope key is another key's (a renamed or copied file).
    Key,
    /// Step 3: the unit magic or header size.
    UnitHeader,
    /// Step 3: another bytecode ABI.
    Abi,
    /// Step 3: the unit names another engine build.
    BuildId,
    /// Step 4: the unit layout, content hash or structure.
    Decode,
    /// Step 5: another code kind.
    Kind,
    /// Step 5: other TS bits, or a sloppy unit for a strict request.
    Flags,
    /// Step 5: the unit holds a source.
    SourceInside,
    /// Step 6: the unit's source length is not the text's.
    SourceLen,
    /// Step 6: the unit's source hash is not the text digest of the key.
    SourceHash,
    /// Step 7: the verifier refused the unit with the text attached.
    Verify,
}

impl DropReason {
    /// Every reason, in step order.
    pub const ALL: [DropReason; 16] = [
        Self::Length,
        Self::Magic,
        Self::Version,
        Self::HeaderSize,
        Self::Reserved,
        Self::Key,
        Self::UnitHeader,
        Self::Abi,
        Self::BuildId,
        Self::Decode,
        Self::Kind,
        Self::Flags,
        Self::SourceInside,
        Self::SourceLen,
        Self::SourceHash,
        Self::Verify,
    ];

    /// The name in the counts.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Length => "length",
            Self::Magic => "magic",
            Self::Version => "version",
            Self::HeaderSize => "header-size",
            Self::Reserved => "reserved",
            Self::Key => "key",
            Self::UnitHeader => "unit-header",
            Self::Abi => "abi",
            Self::BuildId => "build-id",
            Self::Decode => "decode",
            Self::Kind => "kind",
            Self::Flags => "flags",
            Self::SourceInside => "source-inside",
            Self::SourceLen => "source-len",
            Self::SourceHash => "source-hash",
            Self::Verify => "verify",
        }
    }
}

impl fmt::Display for DropReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The entry file of `key` around the CompiledUnit bytes `unit` (no check of `unit`).
pub fn encode_entry(key: &Key, unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ENTRY_HEADER_SIZE + unit.len());
    out.extend_from_slice(&ENTRY_MAGIC);
    out.extend_from_slice(&ENTRY_VERSION.to_le_bytes());
    out.extend_from_slice(&(ENTRY_HEADER_SIZE as u32).to_le_bytes());
    out.extend_from_slice(&key.id);
    out.extend_from_slice(&(unit.len() as u64).to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    debug_assert_eq!(out.len(), ENTRY_HEADER_SIZE);
    out.extend_from_slice(unit);
    out
}

/// The CompiledUnit bytes an entry holds for `unit`: no source, `build_id` in its header. The
/// caller checks [`unit_size_bound`] first (`to_bytes` panics above 4 GiB).
pub fn stored_unit_bytes(unit: &CompiledUnit, build_id: &[u8; 16]) -> Vec<u8> {
    // Every field but the source: a 9 MB text is not copied for nothing.
    let inner = CompiledUnit {
        header: ep9_bytecode::UnitHeader {
            engine_build_id: *build_id,
            ..unit.header.clone()
        },
        strings: unit.strings.clone(),
        scopes: unit.scopes.clone(),
        functions: unit.functions.clone(),
        source: None,
        hints: unit.hints.clone(),
        module_records: unit.module_records.clone(),
        places: Vec::new(),
    };
    inner.to_bytes()
}

/// Times of one entry read.
#[derive(Clone, Copy, Debug, Default)]
struct Times {
    decode: Duration,
    verify: Duration,
}

/// Steps 1-7 of the module doc on the entry `bytes`, read for `key` by the engine build
/// `build_id`, with the file text `text`. A pure function: [`Cache::lookup`] reads the file and
/// deletes it on an `Err`.
pub fn read_entry(
    bytes: &[u8],
    key: &Key,
    build_id: &[u8; 16],
    text: &str,
) -> Result<VerifiedUnit, DropReason> {
    read_entry_timed(bytes, key, build_id, text, &mut Times::default())
}

fn le_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn read_entry_timed(
    bytes: &[u8],
    key: &Key,
    build_id: &[u8; 16],
    text: &str,
    times: &mut Times,
) -> Result<VerifiedUnit, DropReason> {
    use entry_offsets as o;
    // 1. The envelope.
    if bytes.len() < ENTRY_HEADER_SIZE {
        return Err(DropReason::Length);
    }
    if bytes[o::MAGIC..o::MAGIC + 8] != ENTRY_MAGIC {
        return Err(DropReason::Magic);
    }
    if le_u32(bytes, o::VERSION) != ENTRY_VERSION {
        return Err(DropReason::Version);
    }
    if le_u32(bytes, o::HEADER_SIZE) as usize != ENTRY_HEADER_SIZE {
        return Err(DropReason::HeaderSize);
    }
    if bytes[o::RESERVED..ENTRY_HEADER_SIZE]
        .iter()
        .any(|&b| b != 0)
    {
        return Err(DropReason::Reserved);
    }
    let mut unit_len = [0u8; 8];
    unit_len.copy_from_slice(&bytes[o::UNIT_LEN..o::UNIT_LEN + 8]);
    if u64::from_le_bytes(unit_len) != (bytes.len() - ENTRY_HEADER_SIZE) as u64 {
        return Err(DropReason::Length);
    }
    // 2. The key.
    if bytes[o::KEY..o::KEY + 32] != key.id {
        return Err(DropReason::Key);
    }
    let unit = &bytes[ENTRY_HEADER_SIZE..];
    // 3. Unit magic, ABI and build id.
    let start = Instant::now();
    let peek = match peek_header(unit) {
        Ok(p) => p,
        Err(LoadError::AbiMismatch { .. }) => return Err(DropReason::Abi),
        Err(_) => return Err(DropReason::UnitHeader),
    };
    if peek.engine_build_id != *build_id {
        return Err(DropReason::BuildId);
    }
    // 4. Layout, content hash, structure.
    let decoded = decode_unit(unit);
    times.decode += start.elapsed();
    let mut u = decoded.map_err(|_| DropReason::Decode)?;
    // 5. The unit fits the request.
    if u.header.code_kind != key.kind.code_kind() {
        return Err(DropReason::Kind);
    }
    if !flags_fit(unit_source_flags(&u.header), key.flags) {
        return Err(DropReason::Flags);
    }
    if u.source.is_some() {
        return Err(DropReason::SourceInside);
    }
    // 6. The unit was made from this text (the digest of the key: no second hash).
    if u64::from(u.header.source_len) != key.len {
        return Err(DropReason::SourceLen);
    }
    if u.header.source_hash != key.text {
        return Err(DropReason::SourceHash);
    }
    // 7. Attach the text and verify.
    let start = Instant::now();
    u.source = Some(text.into());
    let verified = verify(u).map_err(|_| DropReason::Verify);
    times.verify += start.elapsed();
    verified
}

/// Whether `unit` is the compile of the text that `key` names (code kind, flags, source
/// length and hash): [`Cache::store`] stores only such a unit. Two caller bugs pass it: the
/// kinds `Script`, `Completion` and `CommonJs` give one code kind, and a strict compile fits a
/// sloppy key (a directive makes a strict unit too). So the caller makes the key and the
/// compile from one [`Request`].
pub fn unit_fits_key(unit: &CompiledUnit, key: &Key) -> bool {
    unit.header.code_kind == key.kind.code_kind()
        && flags_fit(unit_source_flags(&unit.header), key.flags)
        && u64::from(unit.header.source_len) == key.len
        && unit.header.source_hash == key.text
}

// ---- Tree state and open ---------------------------------------------------------------------

/// The tree state of the binary that opens the cache, from its build step (KR-7).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tree {
    /// No uncommitted engine change at the commit.
    Clean {
        /// The commit (40 lower-case hex digits).
        commit: String,
    },
    /// An uncommitted engine change.
    Dirty,
    /// No git, not a checkout, or a line this reader does not know.
    Unknown,
}

impl Tree {
    /// Reads a freshness line: `commit <40 hex> clean`, `commit <40 hex> dirty` or
    /// `commit unknown` (`crates/ep9_cli/build.rs`), with or without the `ep9 build: ` prefix
    /// of `ep9 --version`. Any other line is [`Tree::Unknown`] (fail closed).
    pub fn from_line(line: &str) -> Tree {
        let line = line.trim();
        let line = line.strip_prefix("ep9 build: ").unwrap_or(line);
        let words: Vec<&str> = line.split(' ').collect();
        match words.as_slice() {
            ["commit", c, "clean"] if is_hex(c, 40) => Tree::Clean {
                commit: c.to_ascii_lowercase(),
            },
            ["commit", c, "dirty"] if is_hex(c, 40) => Tree::Dirty,
            _ => Tree::Unknown,
        }
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Why [`open`] gives no cache. Counted by the caller; never an exit status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Off {
    /// The tree had an uncommitted engine change.
    Dirty,
    /// The tree state or the commit of the build id text is unknown.
    Unknown,
    /// The build id is an `EP9_BUILD_ID` override: two trees can share it.
    Override,
    /// The build id text names another commit than the tree state.
    CommitDiffers,
}

impl Off {
    /// The reason in the counts.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dirty => "dirty",
            Self::Unknown => "unknown",
            Self::Override => "override",
            Self::CommitDiffers => "commit differs",
        }
    }
}

impl fmt::Display for Off {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Where and how the cache stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The cache root; the entries are below `<root>/cc1`.
    pub root: PathBuf,
    /// The tree state of the binary (its freshness line).
    pub tree: Tree,
    /// The store floor: a text shorter than this is not stored. It changes what is stored,
    /// never a key.
    pub min_len: usize,
    /// The size cap of `<root>/cc1`.
    pub max_bytes: u64,
    /// A build directory that no store wrote to for this long is removed.
    pub max_age: Duration,
    /// The largest unit an entry holds (at most [`MAX_UNIT_LEN`], and at most `max_bytes`
    /// less the envelope: an entry over the cap would go in the sweep of its own store).
    pub max_unit_len: u64,
}

impl Config {
    /// The defaults for `root` and `tree`.
    pub fn new(root: impl Into<PathBuf>, tree: Tree) -> Config {
        Config {
            root: root.into(),
            tree,
            min_len: DEFAULT_MIN_LEN,
            max_bytes: DEFAULT_MAX_BYTES,
            max_age: DEFAULT_MAX_AGE,
            max_unit_len: MAX_UNIT_LEN,
        }
    }
}

/// The text that `build.rs` hashed into [`crate::ENGINE_BUILD_ID`], or its override line.
const BUILD_ID_TEXT: &str = include_str!(concat!(env!("OUT_DIR"), "/engine_build_id.txt"));

/// Opens the cache of this build (KR-7): see [`open_with_id_text`].
pub fn open(config: Config) -> Result<Cache, Off> {
    let cache = open_with_id_text(config, BUILD_ID_TEXT)?;
    debug_assert_eq!(cache.build_id, crate::ENGINE_BUILD_ID);
    Ok(cache)
}

/// Opens the cache for a build whose id text is `id_text`: its build id is the first 16 bytes
/// of SHA-256 of the text (`build.rs`). [`Off`] when the tree is not clean, when the text is an
/// override or names no commit, or when it names another commit than the tree. No file is
/// read or written here.
pub fn open_with_id_text(config: Config, id_text: &str) -> Result<Cache, Off> {
    let tree_commit = match &config.tree {
        Tree::Clean { commit } => commit.as_str(),
        Tree::Dirty => return Err(Off::Dirty),
        Tree::Unknown => return Err(Off::Unknown),
    };
    let mut lines = id_text.lines();
    let commit = match lines.next() {
        Some(l) if l.starts_with("override ") => return Err(Off::Override),
        Some("ep9 engine build id v2") => lines
            .next()
            .and_then(|l| l.strip_prefix("commit "))
            .filter(|c| is_hex(c, 40))
            .ok_or(Off::Unknown)?,
        _ => return Err(Off::Unknown),
    };
    if !commit.eq_ignore_ascii_case(tree_commit) {
        return Err(Off::CommitDiffers);
    }
    let digest = sha256(id_text.as_bytes());
    let mut build_id = [0u8; 16];
    build_id.copy_from_slice(&digest[..16]);
    let root = config.root.join(STORE_DIR);
    Ok(Cache {
        dir: root.join(to_hex(&build_id)),
        root,
        build_id,
        min_len: config.min_len,
        max_bytes: config.max_bytes,
        max_age: config.max_age,
        max_unit_len: config
            .max_unit_len
            .min(MAX_UNIT_LEN)
            .min(config.max_bytes.saturating_sub(ENTRY_HEADER_SIZE as u64)),
        off: AtomicBool::new(false),
        swept: AtomicBool::new(false),
        counts: Counts::default(),
    })
}

/// The cache root of the OS user, std only: `%LOCALAPPDATA%\ep9` on Windows,
/// `$HOME/Library/Caches/ep9` on macOS, else `$XDG_CACHE_HOME/ep9` or `$HOME/.cache/ep9`.
/// `None` when the variable is unset, empty or not an absolute path.
pub fn user_cache_root() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(target_os = "windows") {
        var("LOCALAPPDATA")
    } else if cfg!(target_vendor = "apple") {
        var("HOME").map(|h| h.join("Library").join("Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    base.map(|b| b.join("ep9"))
}

// ---- The cache -------------------------------------------------------------------------------

/// The result of [`Cache::lookup`]. The unit is boxed (it is 300 times the size of the other
/// variants: clippy large_enum_variant).
#[derive(Debug)]
pub enum Lookup {
    /// Every check passed: the unit with the text attached, verified.
    Hit(Box<VerifiedUnit>),
    /// No entry (or the cache is off): compile and store.
    Miss,
    /// The entry failed a check and was deleted: compile and store.
    Drop(DropReason),
}

/// Why [`Cache::store`] wrote nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Skip {
    /// The cache is off (a write error before).
    Off,
    /// The text is under the floor ([`Config::min_len`]).
    Floor,
    /// [`unit_size_bound`] is above [`Config::max_unit_len`].
    Size,
    /// The unit is not the compile of the key's text ([`unit_fits_key`]): a caller bug.
    Mismatch,
}

impl Skip {
    /// Every reason.
    pub const ALL: [Skip; 4] = [Self::Off, Self::Floor, Self::Size, Self::Mismatch];

    /// The name in the counts.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Floor => "floor",
            Self::Size => "size",
            Self::Mismatch => "mismatch",
        }
    }
}

/// The result of [`Cache::store`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// The entry is on disk.
    Written,
    /// Not stored, by rule.
    Skipped(Skip),
    /// A write error: the cache is off from now on.
    Failed,
}

/// What a sweep removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Build directories removed for their age.
    pub builds: u64,
    /// Files removed for the size cap or as old temp files.
    pub files: u64,
    /// The bytes of the entry files left (a temp file younger than an hour is not counted).
    pub bytes: u64,
}

#[derive(Default)]
struct Counts {
    hit: AtomicU64,
    miss: AtomicU64,
    drops: [AtomicU64; DropReason::ALL.len()],
    store: AtomicU64,
    skips: [AtomicU64; Skip::ALL.len()],
    failed: AtomicU64,
    hash_ns: AtomicU64,
    decode_ns: AtomicU64,
    verify_ns: AtomicU64,
}

fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

fn add_time(c: &AtomicU64, d: Duration) {
    c.fetch_add(
        u64::try_from(d.as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// The counts of a cache (for `--load-stats`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Lookups that gave a unit.
    pub hit: u64,
    /// Lookups that found no entry.
    pub miss: u64,
    /// Lookups that dropped an entry, by reason (the reasons with a count only).
    pub drops: Vec<(DropReason, u64)>,
    /// Entries written.
    pub store: u64,
    /// Stores skipped, by reason (the reasons with a count only).
    pub skips: Vec<(Skip, u64)>,
    /// Stores that failed (the cache is off after the first).
    pub failed: u64,
    /// The cache is off.
    pub off: bool,
    /// Time in key hashing.
    pub hash: Duration,
    /// Time in the unit decode (with the content hash).
    pub decode: Duration,
    /// Time in the verifier (with the source hash).
    pub verify: Duration,
}

impl Stats {
    /// Lookups that dropped an entry.
    pub fn drop(&self) -> u64 {
        self.drops.iter().map(|(_, n)| n).sum()
    }
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cache hit {} miss {} drop {} store {}",
            self.hit,
            self.miss,
            self.drop(),
            self.store
        )?;
        for (r, n) in &self.drops {
            write!(f, " drop:{} {n}", r.name())?;
        }
        for (s, n) in &self.skips {
            write!(f, " not-stored:{} {n}", s.name())?;
        }
        if self.failed > 0 {
            write!(f, " store-failed {}", self.failed)?;
        }
        if self.off {
            f.write_str(" off")?;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        write!(
            f,
            " hash {:.3}ms decode {:.3}ms verify {:.3}ms",
            ms(self.hash),
            ms(self.decode),
            ms(self.verify)
        )
    }
}

/// An open code cache ([`open`]). Lookups and stores may run on many threads at once.
pub struct Cache {
    root: PathBuf,
    dir: PathBuf,
    build_id: [u8; 16],
    min_len: usize,
    max_bytes: u64,
    max_age: Duration,
    max_unit_len: u64,
    off: AtomicBool,
    swept: AtomicBool,
    counts: Counts,
}

/// A process-wide counter for unique temp file names.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

impl Cache {
    /// The engine build id of the entries this cache reads and writes.
    pub fn build_id(&self) -> &[u8; 16] {
        &self.build_id
    }

    /// The directory of this build: `<root>/cc1/<build id hex>`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The path of the entry of `key`.
    pub fn entry_path(&self, key: &Key) -> PathBuf {
        let hex = key.hex();
        self.dir
            .join(&hex[..2])
            .join(format!("{hex}.{ENTRY_EXTENSION}"))
    }

    /// Whether the cache is off (a write error turned it off).
    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::Relaxed)
    }

    /// The key of `request` for this build (hashes the text once; counted as hash time).
    pub fn key(&self, request: &Request<'_>) -> Key {
        let start = Instant::now();
        let key = Key::new(&self.build_id, ABI_VERSION, request);
        add_time(&self.counts.hash_ns, start.elapsed());
        key
    }

    /// Looks `key` up for the file text `text` (the text the key was made from). A hit writes
    /// nothing; a dropped entry is deleted.
    pub fn lookup(&self, key: &Key, text: &str) -> Lookup {
        debug_assert_eq!(text.len() as u64, key.len, "the text of the key");
        if self.is_off() {
            return Lookup::Miss;
        }
        let path = self.entry_path(key);
        // No regular file, or one that cannot be read: a miss. If the directory cannot be
        // written either, the store after it turns the cache off.
        let max = ENTRY_HEADER_SIZE as u64 + self.max_unit_len;
        let Some(bytes) = read_entry_file(&path, max) else {
            bump(&self.counts.miss);
            return Lookup::Miss;
        };
        let mut times = Times::default();
        let read = bytes.and_then(|b| read_entry_timed(&b, key, &self.build_id, text, &mut times));
        add_time(&self.counts.decode_ns, times.decode);
        add_time(&self.counts.verify_ns, times.verify);
        match read {
            Ok(unit) => {
                bump(&self.counts.hit);
                Lookup::Hit(Box::new(unit))
            }
            Err(reason) => {
                // A read-only directory keeps the file; the store after it turns the cache off.
                // The remove is by name: when another process renamed a good entry in place
                // after the read, that entry goes too (one more compile later, never a wrong
                // unit; std has no remove-if-same-file).
                let _ = fs::remove_file(&path);
                bump(&self.counts.drops[reason as usize]);
                Lookup::Drop(reason)
            }
        }
    }

    /// Stores `unit`, the compile of the text that `key` names. The first store of this cache
    /// sweeps the cache directory.
    pub fn store(&self, key: &Key, unit: &VerifiedUnit) -> Stored {
        let skip = if self.is_off() {
            Some(Skip::Off)
        } else if key.len < self.min_len as u64 {
            Some(Skip::Floor)
        } else if !unit_fits_key(unit, key) {
            Some(Skip::Mismatch)
        } else if unit_size_bound(unit) > self.max_unit_len {
            Some(Skip::Size)
        } else {
            None
        };
        if let Some(s) = skip {
            bump(&self.counts.skips[s as usize]);
            return Stored::Skipped(s);
        }
        let bytes = encode_entry(key, &stored_unit_bytes(unit, &self.build_id));
        if self.write(key, &bytes).is_err() {
            self.off.store(true, Ordering::Relaxed);
            bump(&self.counts.failed);
            return Stored::Failed;
        }
        bump(&self.counts.store);
        if !self.swept.swap(true, Ordering::Relaxed) {
            self.sweep(SystemTime::now());
        }
        Stored::Written
    }

    /// Writes `bytes` as the entry of `key`: a temp file in the same directory, then a rename,
    /// so a reader sees a whole file or none. Two writers of one key write equal bytes.
    fn write(&self, key: &Key, bytes: &[u8]) -> io::Result<()> {
        let path = self.entry_path(key);
        let dir = path.parent().expect("an entry path has a directory");
        create_private_dir_all(dir)?;
        let mut tries = 0;
        let (temp, mut file) = loop {
            let temp = dir.join(format!(
                "{}.{}.{}.tmp",
                key.hex(),
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            match create_private_file(&temp) {
                Ok(f) => break (temp, f),
                // Another writer's file (a writer in another pid space, or one that stopped
                // and whose pid came back): never removed; the next name.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < TEMP_TRIES => {
                    tries += 1;
                }
                Err(e) => return Err(e),
            }
        };
        // The file is closed before the rename.
        let written = file.write_all(bytes);
        drop(file);
        if let Err(e) = written {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            // A rename over an open file can fail on Windows: when another writer renamed the
            // same bytes into place first, the entry is there. Any other file is an error.
            if fs::read(&path).is_ok_and(|b| b == bytes) {
                return Ok(());
            }
            return Err(e);
        }
        Ok(())
    }

    /// Removes the build directories (other than this build's) that no store wrote to for
    /// [`Config::max_age`] before `now` (the newest entry or temp file; with none, the
    /// directory times), temp files older than an hour, and then the oldest entries until the
    /// entries are at most [`Config::max_bytes`]. Only build directories of 32 hex digits are
    /// looked at, and in them only the 2-hex subdirectories. An old build directory is removed
    /// whole; in the other build directories only `*.ep9cc` and `*.tmp` files are removed. No
    /// link is followed: a linked `cc1` stops the sweep, and a linked directory or file is
    /// passed over. Best effort: a file that cannot be read or removed is passed over.
    /// [`Cache::store`] calls it once.
    pub fn sweep(&self, now: SystemTime) -> Swept {
        let mut out = Swept::default();
        if !fs::symlink_metadata(&self.root).is_ok_and(|m| m.is_dir()) {
            return out;
        }
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        let age = |t: SystemTime| now.duration_since(t).unwrap_or_default();
        for (name, path, kind) in read_dir_names(&self.root) {
            if !is_hex(&name, 32) || !kind.is_dir() {
                continue;
            }
            // The newest file is the last store; a directory with no file (all dropped, or
            // one that a writer just made) counts by its own times.
            let mut dir_time = mtime(&path);
            let mut newest = None;
            let mut mine = Vec::new();
            for (sub_name, sub, kind) in read_dir_names(&path) {
                if !is_hex(&sub_name, 2) || !kind.is_dir() {
                    continue;
                }
                dir_time = dir_time.max(mtime(&sub));
                for (file_name, file, kind) in read_dir_names(&sub) {
                    let entry = file_name.ends_with(&format!(".{ENTRY_EXTENSION}"));
                    let temp = file_name.ends_with(".tmp");
                    if !kind.is_file() || !(entry || temp) {
                        continue;
                    }
                    let Ok(md) = fs::symlink_metadata(&file) else {
                        continue;
                    };
                    let m = md.modified().unwrap_or(now);
                    if temp && age(m) > TEMP_MAX_AGE {
                        if fs::remove_file(&file).is_ok() {
                            out.files += 1;
                        }
                        continue;
                    }
                    newest = newest.max(Some(m));
                    // A young temp file keeps its build directory; the size pass leaves it.
                    if entry {
                        mine.push((m, md.len(), file));
                    }
                }
            }
            if path != self.dir && age(newest.unwrap_or(dir_time)) > self.max_age {
                if fs::remove_dir_all(&path).is_ok() {
                    out.builds += 1;
                }
                continue;
            }
            files.extend(mine);
        }
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        if total > self.max_bytes {
            files.sort();
            for (_, len, path) in files {
                if total <= self.max_bytes {
                    break;
                }
                if fs::remove_file(&path).is_ok() {
                    total -= len;
                    out.files += 1;
                }
            }
        }
        out.bytes = total;
        out
    }

    /// The counts so far.
    pub fn stats(&self) -> Stats {
        let c = &self.counts;
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let ns = |a: &AtomicU64| Duration::from_nanos(get(a));
        Stats {
            hit: get(&c.hit),
            miss: get(&c.miss),
            drops: DropReason::ALL
                .into_iter()
                .map(|r| (r, get(&c.drops[r as usize])))
                .filter(|&(_, n)| n > 0)
                .collect(),
            store: get(&c.store),
            skips: Skip::ALL
                .into_iter()
                .map(|s| (s, get(&c.skips[s as usize])))
                .filter(|&(_, n)| n > 0)
                .collect(),
            failed: get(&c.failed),
            off: self.is_off(),
            hash: ns(&c.hash_ns),
            decode: ns(&c.decode_ns),
            verify: ns(&c.verify_ns),
        }
    }
}

/// The (file name, path, file type) of each entry of `dir` with a UTF-8 name; nothing when it
/// cannot be read. The file type is the entry's own: a link is a link, not its target.
fn read_dir_names(dir: &Path) -> Vec<(String, PathBuf, fs::FileType)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            Some((
                e.file_name().into_string().ok()?,
                e.path(),
                e.file_type().ok()?,
            ))
        })
        .collect()
}

/// The bytes of the entry file at `path`, read only when it is a regular file of at most `max`
/// bytes. `None` (a miss) when there is no regular file (none, a directory, a FIFO, a device:
/// a read could block or never end) or it cannot be read; `Some(Err(Length))` (a drop) for a
/// longer file, unread.
fn read_entry_file(path: &Path, max: u64) -> Option<Result<Vec<u8>, DropReason>> {
    // Before the open: the open of a FIFO blocks until a writer opens it.
    let md = fs::metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    if md.len() > max {
        return Some(Err(DropReason::Length));
    }
    let file = fs::File::open(path).ok()?;
    // The file that is open: another writer may have renamed a file in place since.
    let md = file.metadata().ok()?;
    if !md.is_file() {
        return None;
    }
    if md.len() > max {
        return Some(Err(DropReason::Length));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(md.len()).unwrap_or(0));
    file.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > max {
        return Some(Err(DropReason::Length));
    }
    Some(Ok(bytes))
}

/// `fs::create_dir_all` with mode 0o700 for each directory it makes (Unix): an entry holds the
/// string literals of the user's source.
fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// A new file at `path` (never an existing one, never through a link at `path`), with mode
/// 0o600 (Unix).
fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// The modification time of `path`, or the epoch when it cannot be read.
fn mtime(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `open` derives the build id from the id text: for this build's text (the hashed form)
    /// that is `ENGINE_BUILD_ID`.
    #[test]
    fn the_id_of_the_id_text_is_the_engine_build_id() {
        if BUILD_ID_TEXT.starts_with("override ") {
            return;
        }
        let d = sha256(BUILD_ID_TEXT.as_bytes());
        assert_eq!(d[..16], crate::ENGINE_BUILD_ID[..]);
        let commit = BUILD_ID_TEXT
            .lines()
            .nth(1)
            .and_then(|l| l.strip_prefix("commit "))
            .expect("commit line");
        let tree = Tree::from_line(&format!("commit {commit} clean"));
        let opened = open(Config::new("unused-root", tree));
        if commit == "unknown" {
            assert_eq!(opened.err(), Some(Off::Unknown));
        } else {
            assert_eq!(opened.expect("clean tree").build_id, crate::ENGINE_BUILD_ID);
        }
    }
}
