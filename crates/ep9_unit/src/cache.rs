//! The A1 code cache (docs/plan/notes/a1-design.md section 3; H35 S4, "code cache entry: steps
//! 1-3 only"): the key text (version 1), the entry file, lookup, store, sweep and the counts.
//! `ep9` opens it (`crates/ep9_cli/src/code_cache.rs`); the default is OFF.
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
//!        no source inside (a TypeScript unit: its own text inside, see "Entry file")
//!      6 unit source_len == len; unit source_hash == the text digest of the key; no function
//!        is a stub
//!      7 attach t as the source; verify()                                       (verify time)
//!      a step fails -> Drop(reason): the file is deleted; the caller compiles t and stores
//!      every step passes ---------------------------------------------------------> Hit(unit)
//!    cache.store(&key, &unit)                  (after a Miss or a Drop, and a compile)
//!      not stored: a text under min_len, a unit over the size limit, a unit that does not
//!      fit the key, a unit that has no code for some function (`--lazy-files`)
//!      <root>/cc1/<build id hex>/<key hex 0..2>/<key hex>.ep9cc: a temp file, then a rename
//!      a write error ends the stores of this Cache (a lookup still reads: a folder that was
//!      filled before and is read-only now gives its hits); never an exit status
//!    prepare(), write(), settle() are the 3 parts of a store, for a caller that writes later
//! ```
//!
//! # Size and age
//!
//! Nobody walks the folder to find out how big it is. Each process that stored adds one record of
//! 16 bytes to `<root>/cc1/log`, and reads the log:
//!
//! ```text
//!  { seconds since 1970, bytes that were written } ...   u64, u64, little endian; at most 64 KiB
//!    (the bytes of an entry are its blocks on the disk: 4 KiB for a small one, `disk_size`)
//!    the sum is over the size cap              ─► sweep to 3/4 of the cap
//!    the first record is older than 1 day, the log is new or damaged, or it is full
//!                                              ─► sweep to the cap
//!    else                                      ─► nothing: 1 write of 16 bytes, 1 small read
//!  after a sweep the log is { now, bytes that are left }
//! ```
//!
//! One process sweeps at a time: the one that made the file `<root>/cc1/lock`; the others go on. If it
//! was killed, its file counts for 1 minute. A record that is lost makes the sum too small until the
//! next day. A hit writes nothing. The age of an entry is the time of its last use, where the file
//! system keeps it, else that of its store.
//!
//! An entry that was stored or used in the last minute (`FRESH`) stays, whatever the size; and a sweep takes
//! an entry out only if it is still the file that it looked at. So a sweep takes no entry that another process
//! has just stored, also if two processes sweep at once (after a lock of a killed one).
//!
//! A sweep has no limit while its program runs. When the program is at its end ([`Cache::hurry`]) it has
//! [`END_WAIT`] left, and does a part of the work:
//!
//! ```text
//!  it reads the 2-hex folders of all builds in turn, from a place that the clock gives
//!    the time to read is over ─► it stops there. A key is a hash, so what it read is a fair sample: k of n
//!    T = the sum of the log; but G = (bytes of the sample) * n / k if the log is damaged, or if the 2 are far
//!        apart (many processes stored the same entries): 2 times; 8 times if k is under n / 8
//!    T is over the limit L ─► the oldest entries of the sample go, up to the share (T - L) / T of its bytes
//!    the log is then { now, T less what went away }
//!  that is still over the cap ─► the next process that stores goes on, from another place
//! ```
//!
//! So each sweep that is cut off makes the folder smaller too.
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
//! A TypeScript unit is the exception. Its source is not the text of the file: it has white space in
//! the place of the types (`ep9_frontend`, `ts/text.rs`), with the same length. So its entry holds that
//! source. Checks 5 and 6 are then: a source of the length of the text is there; the verifier checks
//! its hash, and check 2 (the key has the digest of the file text) says that it is the entry of the file.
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
//! [`user_cache_root`] is the OS default). A binary opens one cache per process.
//!
//! # Trust
//!
//! A person who can write an entry can run code as the user who reads it: the content hash and the
//! verifier find damage, not a bad author, who makes both right. So the file system decides who can
//! write, and the cache looks at it (Unix; `Config::owner`):
//!
//! ```text
//!  <root> ──open──► a handle ──open "cc1" in it──► a handle ──open "<build id>" in it──► a handle
//!    each handle: a directory of this user or of root, and nobody else can write into it (<root> may be as
//!                 /tmp: its sticky bit keeps the files of others in place). No link is followed; <root>
//!                 itself can be one, if this user or root made it. And its volume says who owns a file (macOS
//!                 can mount one with its owners ignored: there each user counts as the owner of all files)
//!  all the rest goes by the last 2 handles, never by a path: each lookup, each store and its rename, the log,
//!  the lock, the sweep. No link is followed
//!    an entry or the log is read or written only if the open file is a regular one of this user, nobody
//!    else can write into it, and it has no second name
//!  what the cache makes has the mode 0o700 or 0o600
//! ```
//!
//! A handle names the directory itself. A program can run for days, and somebody can clean /tmp meanwhile and
//! make the folder again: the handle still leads to the old one, which gives misses, and never to the new one.
//! Before each batch of stores ([`Cache::begin`]) the cache looks if the path still leads to the directory of the
//! handle; if not, it opens the new one with all checks, or stores nothing more.
//!
//! The owner of a file is not enough: a link of another user can lead to a file of this user that holds the bytes
//! of the other one (an upload, an archive). So no link counts, also none of this user.
//!
//! Not checked: the directories above `<root>`. Who can write into them, with no sticky bit, can put another
//! directory of this user in its place.
//!
//! [`Paths`], the form for Windows, goes by paths and has no owner: the default root is in the profile of the
//! user, which the system keeps private. The sweep follows no link there either.

use core::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ep9_bytecode::sha256::{Digest, sha256, to_hex};
use ep9_bytecode::{
    ABI_VERSION, CodeKind, CompiledUnit, Constant, LoadError, UnitString, VerifiedUnit,
    decode_unit, is_stub, peek_header, unit_flags, verify,
};

use crate::header::{SOURCE_FLAGS_DEFINED, source_flags_valid};

mod folder;

use folder::{Asked, Place, only_ours, own_file};
pub use folder::{BadFolder, Facts, Folder, Open, Paths, What};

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
/// The store floor: a text shorter than this is not stored. Measured (M, 500 modules of one size, the
/// time for one of them, linux-x64 / linux-arm64 / macos-arm64 / windows-x64): a hit saves 55 / 71 / 36
/// / 78 us at 1 KiB, and 22 / 39 / 25 / 28 at 256 B; the first store costs 37 / 22 / 121 / 131 us at
/// each size, and a block of 4 KiB on the disk.
pub const DEFAULT_MIN_LEN: usize = 1024;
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
/// The log of the stores in `<root>/cc1` (module doc, "Size and age").
const LOG_FILE: &str = "log";
/// The file of the process that sweeps.
const LOCK_FILE: &str = "lock";
/// A file of that name that is older is of a process that was killed. (Or of a sweep that takes longer: then two
/// processes sweep.)
const LOCK_MAX_AGE: Duration = Duration::from_secs(60);
/// One record of the log: the time and the bytes.
const LOG_RECORD: usize = 16;
/// A log of this size is full: 4,096 records.
const LOG_MAX: usize = 64 << 10;
/// How long the cache works with the sum of the log before it looks at the files again.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// An entry that was stored or used so short ago stays in each sweep.
const FRESH: Duration = Duration::from_secs(60);
/// How long the end of a program waits for a sweep ([`Cache::hurry`]).
pub const END_WAIT: Duration = Duration::from_millis(50);
/// With less than this left of [`END_WAIT`] a sweep reads nothing more,
const READ_UNTIL: Duration = Duration::from_millis(30);
/// and with less than this it removes nothing more: the rest is for the log, and for a slow call.
const REMOVE_UNTIL: Duration = Duration::from_millis(12);
/// But it reads until it has seen an entry that it may remove, or this many directories, and it removes this many
/// files in any case: so each sweep on a slow disk does something too.
const LEAST: usize = 8;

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
    /// Step 5: the unit holds a source, or a TypeScript unit holds none.
    SourceInside,
    /// Step 6: the unit's source length is not the text's.
    SourceLen,
    /// Step 6: the unit's source hash is not the text digest of the key.
    SourceHash,
    /// Step 6: not all functions of the text have code ([`is_whole`]).
    Stubs,
    /// Step 7: the verifier refused the unit with the text attached.
    Verify,
}

impl DropReason {
    /// Every reason, in step order.
    pub const ALL: [DropReason; 17] = [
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
        Self::Stubs,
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
            Self::Stubs => "stubs",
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
    unit.to_bytes_for(build_id, false)
}

/// [`stored_unit_bytes`] for an entry of the cache: a TypeScript unit keeps its text (module doc,
/// "Entry file").
pub fn entry_unit_bytes(unit: &CompiledUnit, build_id: &[u8; 16]) -> Vec<u8> {
    unit.to_bytes_for(build_id, unit.header.typescript.is_some())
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
    let typescript = key.flags & unit_flags::TYPESCRIPT != 0;
    if u.source.is_some() != typescript {
        return Err(DropReason::SourceInside);
    }
    // 6. The unit was made from this text (the digest of the key: no second hash).
    if u64::from(u.header.source_len) != key.len {
        return Err(DropReason::SourceLen);
    }
    if !typescript && u.header.source_hash != key.text {
        return Err(DropReason::SourceHash);
    }
    if !is_whole(&u) {
        return Err(DropReason::Stubs);
    }
    // 7. Attach the text and verify. (The text of a TypeScript unit is in the entry.)
    let start = Instant::now();
    if !typescript {
        u.source = Some(text.into());
    }
    let verified = verify(u).map_err(|_| DropReason::Verify);
    times.verify += start.elapsed();
    verified
}

/// Whether `unit` has the code of every function of its text. The lazy unit of a file (`--lazy-files`,
/// `ep9_frontend` `file.rs`) and its fragments have not: they stay in the isolate that made them.
pub fn is_whole(unit: &CompiledUnit) -> bool {
    unit.places.is_empty() && !unit.functions.iter().any(is_stub)
}

/// Whether `unit` is the compile of the text that `key` names (code kind, flags, source
/// length and hash): [`Cache::store`] stores only such a unit. Three caller bugs pass it: the
/// kinds `Script`, `Completion` and `CommonJs` give one code kind, a strict compile fits a
/// sloppy key (a directive makes a strict unit too), and the text of a TypeScript unit has no digest
/// of the file. So the caller makes the key and the compile from one [`Request`].
pub fn unit_fits_key(unit: &CompiledUnit, key: &Key) -> bool {
    unit.header.code_kind == key.kind.code_kind()
        && flags_fit(unit_source_flags(&unit.header), key.flags)
        && u64::from(unit.header.source_len) == key.len
        && if key.flags & unit_flags::TYPESCRIPT == 0 {
            unit.header.source_hash == key.text
        } else {
            unit.source.is_some()
        }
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
    /// The user id of this process (Unix): the directories and the entries must belong to this user
    /// or to root (module doc, "Trust"). `None`: nobody looks.
    pub owner: Option<u32>,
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
            owner: None,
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
    let build = to_hex(&build_id);
    Ok(Cache {
        dir: config.root.join(STORE_DIR).join(&build),
        root: config.root,
        build,
        build_id,
        min_len: config.min_len,
        max_bytes: config.max_bytes,
        max_age: config.max_age,
        max_unit_len: config
            .max_unit_len
            .min(MAX_UNIT_LEN)
            .min(config.max_bytes.saturating_sub(ENTRY_HEADER_SIZE as u64)),
        owner: config.owner,
        place: Mutex::new(None),
        off: AtomicBool::new(false),
        unlogged: AtomicU64::new(0),
        end: OnceLock::new(),
        lock: AtomicU8::new(NO_LOCK),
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
    /// A write failed before.
    Off,
    /// The text is under the floor ([`Config::min_len`]).
    Floor,
    /// [`unit_size_bound`] is above [`Config::max_unit_len`].
    Size,
    /// The unit is not the compile of the key's text ([`unit_fits_key`]): a caller bug.
    Mismatch,
    /// The unit has functions with no code ([`is_whole`]): a caller bug.
    Stubs,
}

impl Skip {
    /// Every reason.
    pub const ALL: [Skip; 5] = [
        Self::Off,
        Self::Floor,
        Self::Size,
        Self::Mismatch,
        Self::Stubs,
    ];

    /// The name in the counts.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Floor => "floor",
            Self::Size => "size",
            Self::Mismatch => "mismatch",
            Self::Stubs => "stubs",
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
    /// A write error: this cache stores nothing from now on.
    Failed,
}

/// An entry that is ready for its write ([`Cache::prepare`], [`Cache::write`]).
pub struct Entry {
    key: Key,
    bytes: Vec<u8>,
}

impl Entry {
    /// The key.
    pub fn key(&self) -> &Key {
        &self.key
    }

    /// The bytes of the file.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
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
    /// The sweep read the whole folder; else `bytes` is an estimate.
    pub whole: bool,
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
    /// Stores that failed (no store comes after the first).
    pub failed: u64,
    /// A store failed: no more stores.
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

/// An open code cache ([`open`]). Lookups and stores may run on many threads at once. `F`: how it reaches its
/// files ([`Cache::through`]).
pub struct Cache<F: Folder = Paths> {
    /// The root that the caller gave.
    root: PathBuf,
    /// The name of the directory of this build, and its path.
    build: String,
    dir: PathBuf,
    build_id: [u8; 16],
    min_len: usize,
    max_bytes: u64,
    max_age: Duration,
    max_unit_len: u64,
    owner: Option<u32>,
    /// The directories, open and checked (module doc, "Trust"). `None`: not there yet, or not to be used.
    place: Mutex<Option<Arc<Place<F>>>>,
    /// A write failed: no more stores.
    off: AtomicBool,
    /// The bytes written since the last record of the log.
    unlogged: AtomicU64,
    /// When the program stops to wait ([`Cache::hurry`]).
    end: OnceLock<Instant>,
    /// [`NO_LOCK`], [`HAS_LOCK`] or [`LEFT`].
    lock: AtomicU8,
    counts: Counts,
}

/// No sweep of this process runs.
const NO_LOCK: u8 = 0;
/// One runs, or is about to: the file `lock` is its own.
const HAS_LOCK: u8 = 1;
/// The program went on without its end ([`Cache::leave`]): the file is no longer its own.
const LEFT: u8 = 2;

/// A process-wide counter for unique temp file names.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

impl Cache {
    /// The same cache, which reaches its files through `F` from now on. Before its first use.
    pub fn through<F: Folder>(self) -> Cache<F> {
        Cache {
            root: self.root,
            build: self.build,
            dir: self.dir,
            build_id: self.build_id,
            min_len: self.min_len,
            max_bytes: self.max_bytes,
            max_age: self.max_age,
            max_unit_len: self.max_unit_len,
            owner: self.owner,
            place: Mutex::new(None),
            off: self.off,
            unlogged: self.unlogged,
            end: self.end,
            lock: self.lock,
            counts: self.counts,
        }
    }
}

impl<F: Folder> Cache<F> {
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
        let (folder, name) = entry_names(key);
        self.dir.join(folder).join(name)
    }

    /// The store floor: a shorter text is not stored, so nobody needs to look for it.
    pub fn min_len(&self) -> usize {
        self.min_len
    }

    /// Whether the stores ended (a write error).
    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::Relaxed)
    }

    /// Opens the directories that are there and checks them (module doc, "Trust"); the error says why they are not
    /// used. The caller asks before the first lookup. A directory that is not there is right: a store makes it.
    pub fn check_folder(&self) -> Result<(), BadFolder> {
        self.open_place(&mut lock(&self.place), false)
    }

    /// [`Cache::check_folder`], and makes the directories that are not there.
    pub fn make_folder(&self) -> Result<(), BadFolder> {
        self.open_place(&mut lock(&self.place), true)
    }

    fn open_place(&self, place: &mut Option<Arc<Place<F>>>, make: bool) -> Result<(), BadFolder> {
        let asked = Asked {
            root: &self.root,
            build: &self.build,
            owner: self.owner,
            make,
        };
        // (Nothing stays open after an error.)
        *place = None;
        *place = asked.open()?.map(Arc::new);
        Ok(())
    }

    /// The directories. Another process can have made them since the last question.
    fn place(&self) -> Option<Arc<Place<F>>> {
        let mut place = lock(&self.place);
        if place.is_none() {
            let _ = self.open_place(&mut place, false);
        }
        place.clone()
    }

    /// The start of a batch of [`Cache::write`]: looks if the directory of this build at its path is still the one
    /// that is open, and opens or makes it if not (module doc, "Trust"). False: there is none that can be used.
    pub fn begin(&self) -> bool {
        let mut place = lock(&self.place);
        let is_right = place.as_ref().is_some_and(|p| {
            let ours = |f: Facts| only_ours(&f, self.owner, false).is_ok();
            p.build.is_at(&self.dir) && p.build.facts().is_ok_and(ours)
        });
        is_right || (self.open_place(&mut place, true).is_ok() && place.is_some())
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
        let (folder, name) = entry_names(key);
        // No regular file, or one that cannot be read: a miss. If the directory cannot be
        // written either, the store after it ends the stores.
        let max = ENTRY_HEADER_SIZE as u64 + self.max_unit_len;
        let place = self.place();
        let file = place.as_ref().map(|p| p.build.file_in(&folder, &name));
        let read = file.and_then(|file| read_entry_file(file.ok()?, max, self.owner));
        let Some(bytes) = read else {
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
                // A read-only directory keeps the file; the store after it ends the stores.
                // The remove is by name: when another process renamed a good entry in place
                // after the read, that entry goes too (one more compile later, never a wrong
                // unit; std has no remove-if-same-file).
                if let Some(folder) = place.and_then(|p| p.build.folder(&folder).ok()) {
                    let _ = folder.remove_file(&name);
                }
                bump(&self.counts.drops[reason as usize]);
                Lookup::Drop(reason)
            }
        }
    }

    /// Stores `unit`, the compile of the text that `key` names: [`Cache::prepare`], [`Cache::begin`],
    /// [`Cache::write`] and [`Cache::settle`].
    pub fn store(&self, key: &Key, unit: &VerifiedUnit) -> Stored {
        match self.prepare(key, unit) {
            Ok(entry) => {
                self.begin();
                let stored = self.write(&entry);
                self.settle();
                stored
            }
            Err(skip) => Stored::Skipped(skip),
        }
    }

    /// The entry of `unit`, the compile of the text that `key` names, for [`Cache::write`] on any
    /// thread. An error is counted: why it is not stored.
    pub fn prepare(&self, key: &Key, unit: &CompiledUnit) -> Result<Entry, Skip> {
        let own_text = unit.header.typescript.map_or(0, |_| key.len);
        let skip = if self.is_off() {
            Some(Skip::Off)
        } else if key.len < self.min_len as u64 {
            Some(Skip::Floor)
        } else if !unit_fits_key(unit, key) {
            Some(Skip::Mismatch)
        } else if !is_whole(unit) {
            Some(Skip::Stubs)
        } else if unit_size_bound(unit).saturating_add(own_text) > self.max_unit_len {
            Some(Skip::Size)
        } else {
            None
        };
        if let Some(s) = skip {
            bump(&self.counts.skips[s as usize]);
            return Err(s);
        }
        Ok(Entry {
            key: *key,
            bytes: encode_entry(key, &entry_unit_bytes(unit, &self.build_id)),
        })
    }

    /// Writes an entry. The caller calls [`Cache::begin`] before the first one of a batch, and
    /// [`Cache::settle`] after the last one.
    pub fn write(&self, entry: &Entry) -> Stored {
        if self.is_off() {
            bump(&self.counts.skips[Skip::Off as usize]);
            return Stored::Skipped(Skip::Off);
        }
        let write = || {
            let place = self.place();
            place.is_some_and(|p| write_file(&p.build, &entry.key, &entry.bytes).is_ok())
        };
        // (The directory can go away in the middle of a batch too.)
        if !(write() || (self.begin() && write())) {
            self.off.store(true, Ordering::Relaxed);
            bump(&self.counts.failed);
            return Stored::Failed;
        }
        bump(&self.counts.store);
        self.unlogged
            .fetch_add(disk_size(entry.bytes.len() as u64), Ordering::Relaxed);
        Stored::Written
    }

    /// Whether the log of the folder has the bytes of each entry that was written ([`Cache::settle`]).
    pub fn is_settled(&self) -> bool {
        self.unlogged.load(Ordering::Relaxed) == 0
    }

    /// The program is at its end and waits only so long (`wait`, [`END_WAIT`]) from now on: a sweep that runs, or the
    /// one of the next [`Cache::settle`], does what it can in this time (module doc, "Size and age").
    pub fn hurry(&self, wait: Duration) {
        let _ = self.end.set(Instant::now() + wait);
    }

    /// The program does not wait longer, and its end cuts the sweep off that may still run: one call of the system
    /// can take longer than all of [`END_WAIT`]. Its lock goes back now, or no other process would sweep for a
    /// minute. The log still has the old sum, so the next process that stores goes on.
    pub fn leave(&self) {
        // (Also while the sweep takes the file away itself: that can be the call that takes so long.)
        if self.lock.swap(LEFT, Ordering::AcqRel) == HAS_LOCK
            && let Some(place) = self.place()
        {
            let _ = place.store.remove_file(LOCK_FILE);
        }
    }

    /// Whether the end of the program comes, with less than `left` for a sweep.
    fn is_late(&self, left: Duration) -> bool {
        let end = self.end.get();
        end.is_some_and(|end| end.saturating_duration_since(Instant::now()) < left)
    }

    /// Writes the bytes since the last call into the log of the folder, and sweeps if it is time to
    /// (module doc, "Size and age"). Best effort.
    pub fn settle(&self) -> Option<Swept> {
        match self.unlogged.swap(0, Ordering::Relaxed) {
            0 => None,
            bytes => self.log(&*self.place()?, bytes, SystemTime::now()).ok()?,
        }
    }

    fn log(&self, place: &Place<F>, bytes: u64, now: SystemTime) -> io::Result<Option<Swept>> {
        let store = &place.store;
        self.log_file(store)?.write_all(&log_record(now, bytes))?;
        if self.sweep_is_due(store, now)?.is_none() {
            return Ok(None);
        }
        let Some(_lock) = SweepLock::take(store, now, &self.lock)? else {
            return Ok(None);
        };
        // Another process can have swept before this one had the lock.
        let Some(due) = self.sweep_is_due(store, now)? else {
            return Ok(None);
        };
        let (swept, left) = self.sweep_to(place, now, due);
        let left = log_record(now, left);
        let (temp, mut file) = temp_file(store, LOG_FILE)?;
        let written = file.write_all(&left);
        drop(file);
        if let Err(e) = written.and_then(|()| store.rename(&temp, LOG_FILE)) {
            let _ = store.remove_file(&temp);
            return Err(e);
        }
        Ok(Some(swept))
    }

    /// The log, to write at its end. What has its name and is not a file of this user goes away (a link itself, and
    /// not what it names).
    fn log_file(&self, store: &F) -> io::Result<fs::File> {
        match store.file(LOG_FILE, Open::Append) {
            Ok(file) if own_file(&file, self.owner).is_some() => Ok(file),
            _ => {
                store.remove_file(LOG_FILE)?;
                store.file(LOG_FILE, Open::New)
            }
        }
    }

    /// Whether the log says that it is time for a sweep.
    fn sweep_is_due(&self, store: &F, now: SystemTime) -> io::Result<Option<Due>> {
        let mut records = Vec::new();
        let most = LOG_MAX as u64 + 1;
        let log = store.file(LOG_FILE, Open::Read)?;
        log.take(most).read_to_end(&mut records)?;
        let (records, rest) = records.as_chunks::<LOG_RECORD>();
        let word = |r: &[u8; LOG_RECORD], at: usize| {
            let mut w = [0; 8];
            w.copy_from_slice(&r[at..at + 8]);
            u64::from_le_bytes(w)
        };
        let sum = records
            .iter()
            .fold(0u64, |sum, r| sum.saturating_add(word(r, 8)));
        if sum > self.max_bytes {
            return Ok(Some(Due {
                limit: self.max_bytes / 4 * 3,
                sum: Some(sum),
            }));
        }
        let first = records.first().map_or(0, |r| word(r, 0));
        let day = SWEEP_EVERY.as_secs();
        let fresh = seconds(now).abs_diff(first) < day;
        let full = records.len() >= LOG_MAX / LOG_RECORD;
        let is_right = records.len() >= 2 && rest.is_empty();
        Ok((!fresh || full || !is_right).then_some(Due {
            limit: self.max_bytes,
            sum: is_right.then_some(sum),
        }))
    }

    /// Removes the build directories (other than this build's) that no store wrote to for
    /// [`Config::max_age`] before `now` (the newest entry or temp file; with none, the
    /// directory times), temp files older than an hour, and then the oldest entries until the
    /// entries are at most [`Config::max_bytes`]. Only build directories of 32 hex digits are
    /// looked at, and in them only the 2-hex subdirectories. An old build directory is removed
    /// whole; in the other build directories only `*.ep9cc` and `*.tmp` files are removed. No
    /// link is followed: a linked `cc1` stops the sweep, and a linked directory or file is
    /// passed over. Best effort: a file that cannot be read or removed is passed over.
    /// [`Cache::settle`] calls it when it is time to. After [`Cache::hurry`] it does a part of this.
    pub fn sweep(&self, now: SystemTime) -> Swept {
        let due = Due {
            limit: self.max_bytes,
            sum: None,
        };
        self.place()
            .map_or_else(Swept::default, |place| self.sweep_to(&place, now, due).0)
    }

    /// The second value: the size of the folder for the log.
    fn sweep_to(&self, place: &Place<F>, now: SystemTime, due: Due) -> (Swept, u64) {
        let mut out = Swept::default();
        let store = &place.store;
        let age = |t: SystemTime| now.duration_since(t).unwrap_or_default();
        let is_old = |t: SystemTime| age(t) > self.max_age;
        let is_fresh = |f: &Found| {
            let since = now.duration_since(f.used);
            since.unwrap_or_else(|e| e.duration()) < FRESH
        };

        // The directories.
        let mut builds: Vec<Build> = Vec::new();
        let mut parts: Vec<Part> = Vec::new();
        for (name, is_folder) in store.names().unwrap_or_default() {
            // The next log of a sweep that was cut off in front of the rename.
            if !is_folder && name.starts_with(LOG_FILE) && name.ends_with(".tmp") {
                let old = |f: Facts| age(f.written) > TEMP_MAX_AGE;
                if store.facts_of(&name).is_ok_and(old) && store.remove_file(&name).is_ok() {
                    out.files += 1;
                }
                continue;
            }
            if !is_hex(&name, 32) || !is_folder {
                continue;
            }
            let Ok(build) = store.folder(&name) else {
                continue;
            };
            let first = parts.len();
            for (part, is_folder) in build.names().unwrap_or_default() {
                if is_hex(&part, 2) && is_folder {
                    let build = builds.len();
                    parts.push(Part { build, name: part });
                }
            }
            let written = build.facts().map_or(now, |f| f.written);
            // (An empty one: only that goes away here.)
            let is_mine = name == self.build;
            if !is_mine
                && parts.len() == first
                && is_old(written)
                && store.remove_folder(&name).is_ok()
            {
                out.builds += 1;
                continue;
            }
            builds.push(Build {
                name,
                is_mine,
                written,
                newest: None,
            });
        }

        // The files, from a place that the clock gives.
        let order = sample_order(parts.len(), clock());
        let mut found: Vec<Found> = Vec::new();
        let mut opened = Opened::new(store);
        let mut read = 0;
        for at in order {
            let some = found.iter().any(|f| !is_fresh(f)) || read >= LEAST;
            if some && self.is_late(READ_UNTIL) {
                break;
            }
            read += 1;
            let (part, build) = (&parts[at], &mut builds[parts[at].build]);
            let Some(folder) = opened.part(&build.name, at, &part.name) else {
                continue;
            };
            let written = folder.facts().map_or(now, |f| f.written);
            let mut is_empty = true;
            for (name, facts) in folder.files().unwrap_or_default() {
                let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
                let (entry, temp) = (extension == ENTRY_EXTENSION, extension == "tmp");
                if !entry && !temp {
                    continue;
                }
                if temp && age(facts.written) > TEMP_MAX_AGE {
                    if folder.remove_file(&name).is_ok() {
                        out.files += 1;
                    }
                    continue;
                }
                is_empty = false;
                // The last use of an entry, if the file system keeps it.
                let used = if entry {
                    facts.used.max(facts.written)
                } else {
                    facts.written
                };
                build.newest = build.newest.max(Some(used));
                // A young temp file keeps its build directory; the size pass leaves it.
                if entry {
                    found.push(Found {
                        used,
                        name,
                        part: at,
                        size: disk_size(facts.len),
                        len: facts.len,
                        written: facts.written,
                    });
                }
            }
            build.written = build.written.max(written);
            if is_empty && !build.is_mine && is_old(written) {
                opened.remove_part(&part.name);
            }
        }
        out.whole = read == parts.len();

        // The old builds, whole.
        if out.whole {
            let mut gone = vec![false; builds.len()];
            for (build, gone) in builds.iter().zip(&mut gone) {
                if build.is_mine || !is_old(build.newest.unwrap_or(build.written)) {
                    continue;
                }
                if out.builds > 0 && self.is_late(REMOVE_UNTIL) {
                    break;
                }
                let late = || self.is_late(REMOVE_UNTIL);
                *gone = store.folder(&build.name).is_ok_and(|f| empty(&f, &late))
                    && store.remove_folder(&build.name).is_ok();
                out.builds += u64::from(*gone);
            }
            found.retain(|f| !gone[parts[f.part].build]);
        }

        // The oldest entries, or the share of them that belongs to this part of the folder.
        let bytes: u64 = found.iter().map(|f| f.size).sum();
        let total = if out.whole {
            bytes
        } else {
            let guess = u128::from(bytes) * parts.len() as u128 / read as u128;
            let guess = u64::try_from(guess).unwrap_or(u64::MAX);
            let far = if read < parts.len() / 8 { 8 } else { 2 };
            let is_near = |sum: u64| guess >= sum / far && guess / far <= sum;
            match due.sum {
                Some(sum) if is_near(sum) => sum,
                // (Not one entry says nothing: the next sweep looks again.)
                None if bytes == 0 => due.limit,
                _ => guess,
            }
        };
        let over = total.saturating_sub(due.limit);
        let quota = if out.whole {
            over
        } else {
            let share = u128::from(over) * u128::from(bytes) / u128::from(total.max(1));
            u64::try_from(share).unwrap_or(over)
        };
        found.sort_by(|a, b| (a.used, &a.name).cmp(&(b.used, &b.name)));
        let (mut gone, mut tries, mut stuck) = (0u64, 0, false);
        for f in &found {
            if gone >= quota || (tries >= LEAST && self.is_late(REMOVE_UNTIL)) {
                break;
            }
            if is_fresh(f) {
                continue;
            }
            tries += 1;
            let build = &builds[parts[f.part].build];
            let part = &parts[f.part].name;
            let Some(folder) = opened.part(&build.name, f.part, part) else {
                continue;
            };
            // Another process can have stored it again since.
            let same = |now: Facts| (now.written, now.len) == (f.written, f.len);
            if !folder.facts_of(&f.name).is_ok_and(same) {
                continue;
            }
            if folder.remove_file(&f.name).is_ok() {
                gone += f.size;
                out.files += 1;
            } else {
                stuck = true;
            }
        }
        out.bytes = total.saturating_sub(gone);
        // (Files that cannot be removed do not make each process sweep.)
        let left = if stuck {
            out.bytes.min(due.limit)
        } else {
            out.bytes
        };
        (out, left)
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

/// What the log says about a sweep.
#[derive(Clone, Copy)]
struct Due {
    /// The bytes that may stay.
    limit: u64,
    /// The bytes in the folder. `None`: the log does not say.
    sum: Option<u64>,
}

/// A build directory, for a sweep.
struct Build {
    name: String,
    is_mine: bool,
    /// The time of the directory and of those in it.
    written: SystemTime,
    /// The time of the newest file.
    newest: Option<SystemTime>,
}

/// A 2-hex directory.
struct Part {
    build: usize,
    name: String,
}

/// An entry.
struct Found {
    used: SystemTime,
    name: String,
    part: usize,
    size: u64,
    len: u64,
    written: SystemTime,
}

/// The build directory and the 2-hex directory that the sweep looked at last.
struct Opened<'a, F> {
    store: &'a F,
    build: Option<(String, F)>,
    part: Option<(usize, F)>,
}

impl<'a, F: Folder> Opened<'a, F> {
    fn new(store: &'a F) -> Opened<'a, F> {
        Opened {
            store,
            build: None,
            part: None,
        }
    }

    /// The directory `name` with the number `at`, in the build directory `build`.
    fn part(&mut self, build: &str, at: usize, name: &str) -> Option<&F> {
        if self.part.as_ref().is_none_or(|(open, _)| *open != at) {
            self.part = None;
            if self.build.as_ref().is_none_or(|(open, _)| open != build) {
                self.build = None;
                self.build = Some((build.to_string(), self.store.folder(build).ok()?));
            }
            let folder = self.build.as_ref()?.1.folder(name).ok()?;
            self.part = Some((at, folder));
        }
        self.part.as_ref().map(|(_, folder)| folder)
    }

    /// Takes the directory `name` that [`Opened::part`] opened last away, if nothing is in it.
    fn remove_part(&mut self, name: &str) {
        self.part = None;
        if let Some((_, build)) = &self.build {
            let _ = build.remove_folder(name);
        }
    }
}

/// Takes everything out of `folder`, until it is `late`; whether nothing is left.
fn empty<F: Folder>(folder: &F, late: &dyn Fn() -> bool) -> bool {
    let mut done = true;
    for (name, is_folder) in folder.names().unwrap_or_default() {
        done &= if is_folder {
            let inner = folder.folder(&name);
            inner.is_ok_and(|f| empty(&f, late)) && folder.remove_folder(&name).is_ok()
        } else {
            folder.remove_file(&name).is_ok()
        };
        if late() {
            return false;
        }
    }
    done
}

/// The numbers below `n`, each once: they begin at a place that `seed` gives, and the first ones are spread over
/// all of them.
fn sample_order(n: usize, seed: usize) -> impl Iterator<Item = usize> {
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    // (A step with no common divisor reaches each number.)
    let steps = (n * 5 / 8).max(1)..;
    let step = steps.into_iter().find(|step| gcd(*step, n) == 1);
    let step = step.unwrap_or(1);
    (0..n).map(move |i| (seed % n + i * step) % n)
}

/// A number that is another one for each process and at each time.
fn clock() -> usize {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let nanos = now.map_or(0, |d| d.as_nanos() as u64 / 100);
    // (The low bits of a clock can stand still: the product mixes them. Fibonacci hashing.)
    let mixed = (nanos ^ (u64::from(std::process::id()) << 32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> 33) as usize
}

/// The right to sweep: a file that only its maker removes. (Two processes can both take the place of
/// one that was killed. Then both sweep, which does no harm.)
struct SweepLock<'a, F: Folder>(&'a F, &'a AtomicU8);

impl<'a, F: Folder> SweepLock<'a, F> {
    /// `None`: another process sweeps.
    fn take(
        store: &'a F,
        now: SystemTime,
        state: &'a AtomicU8,
    ) -> io::Result<Option<SweepLock<'a, F>>> {
        // (Before the file is there: the end of the program can come between the two. If the file is that of another
        // process then, both sweep.)
        let old = state.compare_exchange(NO_LOCK, HAS_LOCK, Ordering::AcqRel, Ordering::Acquire);
        if old.is_err() {
            return Ok(None);
        }
        let make = || store.file(LOCK_FILE, Open::New);
        let mut made = make();
        let there =
            |r: &io::Result<_>| matches!(r, Err(e) if e.kind() == io::ErrorKind::AlreadyExists);
        if there(&made) {
            let made_at = store.facts_of(LOCK_FILE).map_or(now, |f| f.written);
            if seconds(now).abs_diff(seconds(made_at)) > LOCK_MAX_AGE.as_secs() {
                let _ = store.remove_file(LOCK_FILE);
                made = make();
            }
        }
        if made.is_err() {
            let _ = state.compare_exchange(HAS_LOCK, NO_LOCK, Ordering::AcqRel, Ordering::Acquire);
        } else if state.load(Ordering::Acquire) == LEFT {
            let _ = store.remove_file(LOCK_FILE);
            return Ok(None);
        }
        if there(&made) {
            return Ok(None);
        }
        made.map(|_| Some(SweepLock(store, state)))
    }
}

impl<F: Folder> Drop for SweepLock<'_, F> {
    fn drop(&mut self) {
        if self.1.load(Ordering::Acquire) == HAS_LOCK {
            let _ = self.0.remove_file(LOCK_FILE);
            let _ =
                (self.1).compare_exchange(HAS_LOCK, NO_LOCK, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The 2-hex directory of the entry of `key`, and its name there.
fn entry_names(key: &Key) -> (String, String) {
    let hex = key.hex();
    (hex[..2].to_string(), format!("{hex}.{ENTRY_EXTENSION}"))
}

/// The bytes of an entry file, read only when it is a regular file of at most `max` bytes. `None` (a miss)
/// when it is no regular file (a directory, a FIFO, a device: a read could block or never end) or it cannot
/// be read; `Some(Err(Length))` (a drop) for a longer file, unread. A file that is not only of this user is a
/// miss too (`owner`, module doc, "Trust").
fn read_entry_file(
    file: fs::File,
    max: u64,
    owner: Option<u32>,
) -> Option<Result<Vec<u8>, DropReason>> {
    let facts = own_file(&file, owner)?;
    if facts.len > max {
        return Some(Err(DropReason::Length));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(facts.len).unwrap_or(0));
    file.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > max {
        return Some(Err(DropReason::Length));
    }
    Some(Ok(bytes))
}

/// Writes `bytes` as the entry of `key` in the directory of a build: a temp file in the same directory, then a
/// rename, so a reader sees a whole file or none. Two writers of one key write equal bytes.
fn write_file<F: Folder>(build: &F, key: &Key, bytes: &[u8]) -> io::Result<()> {
    let (part, name) = entry_names(key);
    let new_file = || {
        let folder = build.folder(&part)?;
        let (temp, file) = temp_file(&folder, &key.hex())?;
        Ok((folder, temp, file))
    };
    let (folder, temp, mut file) = match new_file() {
        Err(e) if io::Error::kind(&e) == io::ErrorKind::NotFound => {
            match build.make_folder(&part) {
                // (Another process was faster.)
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => new_file()?,
            }
        }
        made => made?,
    };
    // The file is closed before the rename.
    let written = file.write_all(bytes);
    drop(file);
    if let Err(e) = written.and_then(|()| folder.rename(&temp, &name)) {
        let _ = folder.remove_file(&temp);
        // A rename over an open file can fail on Windows: when another writer renamed the
        // same bytes into place first, the entry is there. Any other file is an error.
        let mut there = Vec::new();
        let read = folder.file(&name, Open::Read);
        if read.is_ok_and(|mut f| f.read_to_end(&mut there).is_ok()) && there == bytes {
            return Ok(());
        }
        return Err(e);
    }
    Ok(())
}

/// A new file in `folder` for a write that ends with a rename: its name, which starts with `name`, and the open
/// file.
fn temp_file<F: Folder>(folder: &F, name: &str) -> io::Result<(String, fs::File)> {
    let mut tries = 0;
    loop {
        let temp = format!(
            "{name}.{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        );
        // Never an existing file, never through a link.
        match folder.file(&temp, Open::New) {
            Ok(file) => return Ok((temp, file)),
            // Another writer's file (a writer in another pid space, or one that stopped
            // and whose pid came back): never removed; the next name.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < TEMP_TRIES => {
                tries += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// A record of the log.
fn log_record(now: SystemTime, bytes: u64) -> [u8; LOG_RECORD] {
    let mut r = [0; LOG_RECORD];
    r[..8].copy_from_slice(&seconds(now).to_le_bytes());
    r[8..].copy_from_slice(&bytes.to_le_bytes());
    r
}

/// What a file of `len` bytes takes on the disk: the file systems of all 4 systems have blocks of
/// 4 KiB.
pub fn disk_size(len: u64) -> u64 {
    len.next_multiple_of(4096)
}

/// The seconds from 1970 to `t`.
fn seconds(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_order_has_each_number_once() {
        for n in 0..300 {
            for seed in [0, 1, 77, usize::MAX] {
                let order: Vec<usize> = sample_order(n, seed).collect();
                let mut sorted = order.clone();
                sorted.sort_unstable();
                assert!(sorted.into_iter().eq(0..n), "{n} {seed}: {order:?}");
            }
        }
        // The first 8 of 256 are far apart.
        let mut first: Vec<usize> = sample_order(256, 0).take(8).collect();
        first.sort_unstable();
        assert!(first.windows(2).all(|w| w[1] - w[0] >= 16), "{first:?}");
    }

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
