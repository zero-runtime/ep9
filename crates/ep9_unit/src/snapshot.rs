//! The startup snapshot blob (A1, M4; H13 part "snapshot build"; plan 03 §6, 07 §3), format
//! version 1. This module doc is the format spec. C1-a builds the container: the header, the
//! section table, the checksums, the build binding, the validator and a writer of the header
//! and the table. The section contents (the heap walk, the index forms, the pointer rewrite) are
//! C1-b: [`write_blob`] takes them as bytes.
//!
//! ```text
//!  ep9 snapshot build (C1-b)                   isolate start (C1-b)
//!  heap walk -> 6 section byte strings         map the blob
//!       |                                           |
//!  write_blob(&key, sections) -> blob bytes -> validate(bytes, &key) -> Verified  every byte
//!                                                   |    (validate_layout -> Blob: no digests;
//!                                                   |     a Blob is not a loader input)
//!                                              deserialize (a Verified or an Embedded), rewrite
//!                                              pointers, fill the root table, set
//!                                              HostInfo::root_shapes, load units
//! ```
//!
//! # Layout (format version 1)
//!
//! ```text
//! header (160 B, little-endian)
//!    0 magic "\x89EP9SN\r\n"      8 format_version u32 (1)     12 header_size u32 (160)
//!   16 total_size u64             24 section_count u32 (6)     28 section_table_offset u32 (160)
//!      -- 32-byte frozen prefix: the same place and meaning in every format version --
//!   32 hash_alg u8 (1 = SHA-256)  33 heap_page_log2 u8         34 reserved [6] = 0
//!   40 header_hash [32]: SHA-256 of bytes 0..544 (header and table), this field as 0
//!   72 engine_build_id [16] (ep9_unit::ENGINE_BUILD_ID of the writer)
//!   88 versions, u32 each, in Contract::ALL order:
//!        88 bytecode_abi  92 value_encoding  96 object_layout  100 barrier  104 frame
//!       108 ic  112 deopt_meta  116 fact_schema  120 builtin_abi  124 vm_layout
//!  128 root_shapes [8]: the first 8 bytes of SHA-256 of the root_shapes section; 0 if empty
//!  136 reserved [24] = 0
//! section table (at 160; 6 entries of 64 B; entry i holds kind i + 1)
//!    0 kind u32   4 reserved u32 = 0   8 offset u64   16 size u64   24 reserved [8] = 0
//!   32 digest [32]: SHA-256 of the section bytes
//! sections: kinds 1-6 in order, back to back from the table end (544); each size is a
//!   multiple of 8; the last ends at total_size
//! ```
//!
//! | Kind | Name | Holds (one 8-byte word per entry; the word form is C1-b's) | Empty |
//! |---|---|---|---|
//! | 1 | `roots` | one word per isolate root slot, in slot order (H13 part "root slots"; `tests/golden/root-slots.txt`): realm roots, `RealmKey`, the atoms, the 256 one-character atoms, then the roots appended after A2 start. The H13 Decision blob names the atoms apart; in the built root table they are root slots (H13-Q1 (2)) | no |
//! | 2 | `intrinsics` | one word per `IntrinsicId` of the realm, in id order (H13 part "index ids") | no |
//! | 3 | `fuses` | one word per static fuse, in `fuse::STATIC` order (H31; an H13 list). Dynamic fuses are armed per run | yes |
//! | 4 | `root_shapes` | the root-shape table: the snapshot root shapes whose ShapeId unit code may bake (H8; stable within one build only, H13 Rules) | yes |
//! | 5 | `external_refs` | the one external-reference table of the snapshot and every unit link table (03 §5; H13 Rules; H13-Q5) | yes |
//! | 6 | `heap` | the cell image. How the loader finds and rewrites each word that holds a heap reference (03 §6) is C1-b's | no |
//!
//! Every byte is checked: the header and the table by `header_hash`, a section by its digest
//! in the table. So `header_hash` names the whole blob: it is the snapshot id ([`Blob::id`]).
//!
//! # Checks
//!
//! | Step | Check (in this order) | Refusal |
//! |---|---|---|
//! | [`read_layout`] | length >= 32; magic; format version; header size; `total_size` = blob length; section count; table offset; length >= 544 | [`BadSnapshot::Truncated`], `Magic`, `FormatVersion`, `HeaderSize`, `TotalSize`, `SectionCount`, `TableOffset` |
//! | | hash algorithm; reserved header bytes | `HashAlg`, `Reserved` |
//! | | each entry: its kind; reserved bytes; offset = the end of the section before; size in words; not empty where the kind needs bytes; inside the blob | [`BadSnapshot::Section`] with a [`SectionFault`] |
//! | | the last section ends at `total_size`; `header_hash`; `root_shapes` | `TrailingBytes`, `HeaderHash`, `RootShapes` |
//! | [`check_binding`] | the host key: this build's id names one source (SB10); build id; each contract version; heap page size | `UnpinnedBuild`, `BuildId`, `Version`, `PageSize` |
//! | [`Blob::check_sections`] | each section digest | `Section` with [`SectionFault::Digest`] |
//!
//! [`validate_layout`] = [`read_layout`] + [`check_binding`] and gives a [`Blob`]; [`validate`]
//! adds [`Blob::check_sections`] and gives a [`Verified`]. No other function makes a
//! [`Verified`], so each one passed the binding check. Only a [`Verified`] and an [`Embedded`] are
//! loader inputs (SB3). [`write_blob`] refuses the sizes that [`read_layout`] refuses, so every blob it writes
//! validates against its key; it also refuses this build's key when the id names no source
//! (SB10). A refusal never panics; what the caller does next (start the isolate without the
//! blob, or a clean error) is the loader's (C1-b).
//!
//! # How the blob ties to the unit contracts
//!
//! - Build id: the same 16 bytes as a unit header ([`crate::ENGINE_BUILD_ID`]; H35-Q8, C-19).
//!   Its text names the commit, the target, the embedder string and `rustc -vV` (`build.rs`).
//!   A build without git and without `EP9_BUILD_ID` (text "commit unknown") refuses snapshots
//!   (SB10).
//! - Versions: the same [`Versions`] as a unit header, from the same constants
//!   ([`Versions::current`]: `ep9_bytecode::ABI_VERSION`, `ep9_value::encoding::VERSION`, the
//!   `ep9_vm::versions` constants, `ep9_heap::BARRIER_VERSION`, `FACT_SCHEMA_VERSION`). A bump of
//!   any of them refuses every older blob.
//! - Heap page size: `ep9_heap::layout::PAGE_SIZE`, as `HostInfo::heap_page_log2`.
//! - Root shapes: the header field is the value of `HostInfo::root_shapes` after the blob loads.
//!   A unit header whose `root_shapes` differs gives BYTECODE (H35 S3, S4 step 4).
//! - Snapshot id: a unit's reserved `snapshot_binding` section (H35 kind 11, doc 13 F19) can name
//!   [`Blob::id`] when a later container version defines it.
//! - Form: the same magic shape as a unit and a CompiledUnit (a high byte, a name, CR LF), the
//!   same 32-byte frozen prefix rule, the same hash algorithm id ([`crate::HASH_SHA256`]).
//!
//! # Decisions
//!
//! | # | Decision | Why |
//! |---|---|---|
//! | SB1 | The binding is the build id, the 10 contract versions and the heap page size. Any difference refuses the blob; there is no fallback form | H13-Q1 (2), (3): root slots and root ShapeIds hold within one engine build only, and a snapshot of another build is rejected (H35 S3). A unit can fall back to its bytecode or source; a snapshot has nothing to fall back to inside it. The versions keep each refusal named, as H35 S4 keeps them for units |
//! | SB2 | No target, CPU, RuntimeTable length or codegen-flag field | A1 ships no machine code (07 §3); these fields bind native code (H35 S3, S4 step 4). The build id text names the target |
//! | SB3 | Two depths, two types: [`read_layout`] checks the header hash and the layout, [`validate_layout`] the binding too; both give a [`Blob`]. [`validate`] also checks every section digest and is the only function that makes a [`Verified`]. [`Blob::check_sections`] checks the digests only and gives no [`Verified`]. The loader takes a [`Verified`], or an [`Embedded`]: the data of the program file itself, with the binding and a sum of all bytes in place of the digests (owner, 2026-12-27) | The header hash covers the digests, not the section bytes, so a `Blob` can hold changed bytes under the id of the original; only the type tells the loader that each byte was checked (plan 10: the snapshot loader is fuzzed, no panics). A [`Verified`] from the digests alone would skip the build id, the versions, the page size and SB10, so only [`validate`] makes one. V8 (932ddd7ca4) checks its snapshot checksum only in debug builds or with `--verify-snapshot-checksum` (`Snapshot::ShouldVerifyChecksum`). Who can change the bytes in the program file can change the code beside them, so there the check is against damage. Debug builds and `EP9_SNAPSHOT=check` check the digests of those bytes too |
//! | SB4 | `header_hash` covers every header byte, the counts too | V8's checksum leaves out the context count and the rehash flag (a TODO in `src/snapshot/snapshot.cc`); here a changed count is a refusal, not a misread |
//! | SB5 | `header_hash` is the snapshot id | It names every byte through the section digests. V8's code cache names its read-only snapshot checksum (`src/snapshot/code-serializer.h`) |
//! | SB6 | `root_shapes` = the first 8 bytes of SHA-256 of the `root_shapes` section, 0 when it is empty | One value that units compare (route MC-w31-9: a unit bakes a ShapeId only if it is in the snapshot root-shape table). 0 is the value of a build with no snapshot (`HostInfo::current`) |
//! | SB7 | One encoding per content: kinds 1-6 once, in order, back to back, sizes in 8-byte words, zero reserved bytes, the last section ends at `total_size` | H13 Rules: a deterministic layout. The same-bytes test of two snapshot builds compares bytes; the digests name the section that differs |
//! | SB8 | Every kind is in every blob (size 0 when empty); an unknown kind refuses the blob; no extension kinds | The startup snapshot is built with the engine (07 §3), so no blob of another format must load. A change of this text bumps [`FORMAT_VERSION`] (`tests/golden/snapshot-history.txt`) |
//! | SB9 | No `aot` gate | `ep9 snapshot build` runs in any build (07 §4); H27 gates the unit writer only |
//! | SB10 | A build whose id names no source refuses snapshots: for a key with this build's id, [`write_blob`] and [`check_binding`] give [`BadSnapshot::UnpinnedBuild`] when `build.rs` found no git and `EP9_BUILD_ID` is not set ([`build_id_is_pinned`]) | Without git the id text says "commit unknown" (`build.rs`), so builds of other sources with one toolchain, target and embedder string share one id, and SB1 needs one id per build. A unit falls back to its bytecode or source (H35 S4); a snapshot has nothing to fall back to. To build a snapshot from a source archive, set `EP9_BUILD_ID` |
//!
//! # Rules for the heap walk and the loader (`ep9_vm`, `src/snapshot/`; not checked here)
//!
//! - The loader takes the sections of a [`Verified`] from [`validate`] with the key of this build
//!   ([`BuildKey::current`]), or of an [`Embedded`] (SB3).
//! - `validate` does not compare the word count of `roots` and `intrinsics` with the VM's root
//!   slot count and `IntrinsicId` count: the root slot count is private to `ep9_vm`. The loader
//!   refuses a count that differs, with a typed refusal, before it fills a slot.
//! - A blob does not name the builtin table (`IsolateConfig::builtins`) of the isolate that
//!   wrote it. Who makes an `ep9_vm::Snapshot` names it, and an isolate with another table runs its
//!   normal start.
//! - No per-run state in the blob (doc 13 6.2, MC-w15-17, MC-w23-13): no hash seed, and no value
//!   or order made from it. A table keyed by the per-process SipHash key is rehashed at load;
//!   the string hash field and the BigInt hash cache word (+12) are 0 in the blob (route
//!   A1-SNAP-SLOT327).
//! - Route A1-SNAP-SLOT327: root slot 327 (`Root::ArrayValues`, a fill-on-first-use cache of the
//!   module-slot function) is written as the start leaves it.
//! - Route MC-w31-9: the ShapeIds of a lazy group's objects depend on first-use order, so only
//!   the shapes in the `root_shapes` section are stable; a unit bakes no other ShapeId.

use core::fmt;
use std::fmt::Write as _;

use ep9_bytecode::sha256::{Digest, Sha256, sha256, to_hex};
use ep9_vm::BuiltinTable;

use crate::codes::{Contract, Versions};
use crate::header::{HASH_SHA256, le_u32, le_u64};
use crate::host::HostInfo;

/// Magic bytes: a high byte, "EP9SN", CR LF (the form of the unit and CompiledUnit magic).
pub const MAGIC: [u8; 8] = [0x89, b'E', b'P', b'9', b'S', b'N', 0x0D, 0x0A];
/// The format version. Any change to [`layout_text`] bumps it (`tests/snapshot.rs` checks the
/// history file).
pub const FORMAT_VERSION: u32 = 1;
/// Header size in bytes.
pub const HEADER_SIZE: usize = 160;
/// Size of the frozen prefix: magic, format version, header size, total size, section count
/// and table offset.
pub const FROZEN_PREFIX_SIZE: usize = 32;
/// Size of one section table entry.
pub const ENTRY_SIZE: usize = 64;
/// Where the section table starts: right after the header.
pub const TABLE_OFFSET: usize = HEADER_SIZE;
/// The number of sections: one per kind.
pub const SECTION_COUNT: usize = Kind::ALL.len();
/// Where the section table ends and the first section starts.
pub const TABLE_END: usize = TABLE_OFFSET + SECTION_COUNT * ENTRY_SIZE;
/// The unit of every section size: one 8-byte word.
pub const WORD: u64 = 8;

/// Byte offsets of the header fields.
pub mod offsets {
    /// Magic, 8 bytes.
    pub const MAGIC: usize = 0;
    /// Format version, u32.
    pub const FORMAT_VERSION: usize = 8;
    /// Header size, u32.
    pub const HEADER_SIZE: usize = 12;
    /// Total blob size, u64.
    pub const TOTAL_SIZE: usize = 16;
    /// Number of section table entries, u32.
    pub const SECTION_COUNT: usize = 24;
    /// Section table offset, u32.
    pub const TABLE_OFFSET: usize = 28;
    /// Hash algorithm, u8.
    pub const HASH_ALG: usize = 32;
    /// log2 of the heap page size, u8.
    pub const HEAP_PAGE_LOG2: usize = 33;
    /// Reserved, 6 bytes, zero.
    pub const RESERVED0: usize = 34;
    /// Header hash, 32 bytes.
    pub const HEADER_HASH: usize = 40;
    /// Engine build id, 16 bytes.
    pub const ENGINE_BUILD_ID: usize = 72;
    /// The first contract version, u32 ([`super::version_offset`]).
    pub const VERSIONS: usize = 88;
    /// Root-shape hash, 8 bytes.
    pub const ROOT_SHAPES: usize = 128;
    /// Reserved up to the end of the header, zero.
    pub const RESERVED1: usize = 136;
}

/// Byte offsets inside one section table entry.
pub mod entry_offsets {
    /// Section kind, u32.
    pub const KIND: usize = 0;
    /// Reserved, u32, zero.
    pub const RESERVED0: usize = 4;
    /// Offset from the start of the blob, u64.
    pub const OFFSET: usize = 8;
    /// Size in bytes, u64.
    pub const SIZE: usize = 16;
    /// Reserved, 8 bytes, zero.
    pub const RESERVED1: usize = 24;
    /// SHA-256 of the section bytes, 32 bytes.
    pub const DIGEST: usize = 32;
}

/// The header offset of the version of `c`: [`offsets::VERSIONS`] + 4 x its place in
/// [`Contract::ALL`].
pub const fn version_offset(c: Contract) -> usize {
    offsets::VERSIONS
        + 4 * match c {
            Contract::BytecodeAbi => 0,
            Contract::ValueEncoding => 1,
            Contract::ObjectLayout => 2,
            Contract::Barrier => 3,
            Contract::Frame => 4,
            Contract::Ic => 5,
            Contract::DeoptMeta => 6,
            Contract::FactSchema => 7,
            Contract::BuiltinAbi => 8,
            Contract::VmLayout => 9,
        }
}

/// A section kind. Entry `i` of the table holds kind `i + 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The isolate root table, one word per root slot.
    Roots = 1,
    /// The realm intrinsics, one word per `IntrinsicId`.
    Intrinsics = 2,
    /// The static fuses, one word each.
    Fuses = 3,
    /// The root-shape table.
    RootShapes = 4,
    /// The external-reference table.
    ExternalRefs = 5,
    /// The cell image.
    Heap = 6,
}

impl Kind {
    /// Every kind, in table order.
    pub const ALL: [Kind; 6] = [
        Self::Roots,
        Self::Intrinsics,
        Self::Fuses,
        Self::RootShapes,
        Self::ExternalRefs,
        Self::Heap,
    ];

    /// The kind with id `v`.
    pub const fn from_u32(v: u32) -> Option<Kind> {
        match v {
            1 => Some(Self::Roots),
            2 => Some(Self::Intrinsics),
            3 => Some(Self::Fuses),
            4 => Some(Self::RootShapes),
            5 => Some(Self::ExternalRefs),
            6 => Some(Self::Heap),
            _ => None,
        }
    }

    /// The name in the layout text.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Roots => "roots",
            Self::Intrinsics => "intrinsics",
            Self::Fuses => "fuses",
            Self::RootShapes => "root_shapes",
            Self::ExternalRefs => "external_refs",
            Self::Heap => "heap",
        }
    }

    /// The place of the kind's entry in the table.
    pub const fn index(self) -> usize {
        self as usize - 1
    }

    /// Whether a blob may hold this section with size 0. A snapshot always has root slots,
    /// intrinsics and cells.
    pub const fn may_be_empty(self) -> bool {
        matches!(self, Self::Fuses | Self::RootShapes | Self::ExternalRefs)
    }
}

/// What a blob is bound to (decision SB1): the engine build, its contract versions and its
/// heap page size. A blob loads only into the build whose key it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BuildKey {
    /// The engine build id ([`crate::ENGINE_BUILD_ID`]).
    pub engine_build_id: [u8; 16],
    /// The contract versions ([`Versions::current`]).
    pub versions: Versions,
    /// log2 of the heap page size.
    pub heap_page_log2: u8,
}

impl BuildKey {
    /// The key of `host`: the same build id, versions and page size that a unit is checked
    /// against.
    pub const fn of(host: &HostInfo) -> BuildKey {
        BuildKey {
            engine_build_id: host.engine_build_id,
            versions: host.versions,
            heap_page_log2: host.heap_page_log2,
        }
    }

    /// The key of this build.
    pub fn current() -> BuildKey {
        BuildKey::of(&HostInfo::current())
    }
}

/// The text that `build.rs` hashed into [`crate::ENGINE_BUILD_ID`], or its override line.
const BUILD_ID_TEXT: &str = include_str!(concat!(env!("OUT_DIR"), "/engine_build_id.txt"));

/// Whether a `build.rs` id text names one source: an `EP9_BUILD_ID` override, or a text of
/// version 2 whose commit line holds 40 hex digits. Any other text, "commit unknown" too, does
/// not (decision SB10).
fn names_one_source(text: &str) -> bool {
    let mut lines = text.lines();
    match lines.next() {
        Some(l) if l.starts_with("override ") => true,
        Some("ep9 engine build id v2") => lines
            .next()
            .and_then(|l| l.strip_prefix("commit "))
            .is_some_and(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit())),
        _ => false,
    }
}

/// Whether the id of this build ([`crate::ENGINE_BUILD_ID`]) names one source: a git commit or
/// an `EP9_BUILD_ID` override. False when `build.rs` found no git (for example a source
/// archive): then this build refuses snapshots (decision SB10).
pub fn build_id_is_pinned() -> bool {
    names_one_source(BUILD_ID_TEXT)
}

/// [`BadSnapshot::UnpinnedBuild`] when `key` holds this build's id and `id_text` (the id text
/// of this build, [`BUILD_ID_TEXT`] but in tests) names no source (decision SB10). A key with
/// another id passes: it names another build.
fn check_pinned(key: &BuildKey, id_text: &str) -> Result<(), BadSnapshot> {
    if key.engine_build_id == crate::ENGINE_BUILD_ID && !names_one_source(id_text) {
        return Err(BadSnapshot::UnpinnedBuild);
    }
    Ok(())
}

/// The header fields of a blob that passed [`read_layout`]. The fixed fields (magic, version,
/// sizes, count, table offset, hash algorithm) have one value in format version 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Size of the whole blob in bytes.
    pub total_size: u64,
    /// SHA-256 of the header and the table with this field as zero: the snapshot id.
    pub header_hash: Digest,
    /// What the blob is bound to.
    pub key: BuildKey,
    /// The first 8 bytes of SHA-256 of the `root_shapes` section; 0 when it is empty.
    pub root_shapes: [u8; 8],
}

/// One section table entry of a blob that passed [`read_layout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The kind.
    pub kind: Kind,
    /// Offset from the start of the blob.
    pub offset: u64,
    /// Size in bytes, a multiple of [`WORD`].
    pub size: u64,
    /// SHA-256 of the section bytes.
    pub digest: Digest,
}

/// A blob whose layout passed [`read_layout`]: the bytes, the header and the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blob<'a> {
    bytes: &'a [u8],
    header: Header,
    entries: [Entry; SECTION_COUNT],
}

impl<'a> Blob<'a> {
    /// The blob bytes.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The table, in kind order.
    pub fn entries(&self) -> &[Entry; SECTION_COUNT] {
        &self.entries
    }

    /// The bytes of section `kind`.
    pub fn section(&self, kind: Kind) -> &'a [u8] {
        let e = &self.entries[kind.index()];
        // read_layout checked offset + size <= the blob length.
        &self.bytes[e.offset as usize..(e.offset + e.size) as usize]
    }

    /// The snapshot id: the header hash (decision SB5). It names the section digests; it names
    /// the section bytes only after [`Blob::check_sections`] ([`Verified::id`]).
    pub fn id(&self) -> Digest {
        self.header.header_hash
    }

    /// Checks each section digest. It does not check the binding, so it gives no [`Verified`]:
    /// only [`validate`] makes one (decision SB3).
    ///
    /// # Errors
    ///
    /// [`BadSnapshot::Section`] with [`SectionFault::Digest`] for the first section whose bytes
    /// do not match its digest.
    pub fn check_sections(&self) -> Result<(), BadSnapshot> {
        for e in &self.entries {
            if sha256(self.section(e.kind)) != e.digest {
                return Err(BadSnapshot::Section {
                    kind: e.kind,
                    fault: SectionFault::Digest,
                });
            }
        }
        Ok(())
    }
}

/// A blob that passed every check of [`validate`] (decision SB3): the layout, the binding to
/// the key given to [`validate`] (SB10 first; so `header().key` is that key) and every section
/// digest. [`validate`] is the only function that makes one: [`Blob::check_sections`] gives
/// `()`, and the field is private. For bytes from outside of the program file the loader takes this type
/// only, from [`validate`] with the key of this build ([`BuildKey::current`]).
///
/// Code outside this module cannot make one from a [`Blob`]:
///
/// ```compile_fail
/// use ep9_unit::snapshot::{Blob, Verified};
/// fn verified(blob: Blob<'_>) -> Verified<'_> {
///     Verified(blob)
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verified<'a>(Blob<'a>);

impl<'a> Verified<'a> {
    /// The checked blob: its bytes, header and table.
    pub fn blob(&self) -> &Blob<'a> {
        &self.0
    }

    /// The header.
    pub fn header(&self) -> &Header {
        self.0.header()
    }

    /// The bytes of section `kind`; they match its digest.
    pub fn section(&self, kind: Kind) -> &'a [u8] {
        self.0.section(kind)
    }

    /// The snapshot id ([`Blob::id`]).
    pub fn id(&self) -> Digest {
        self.0.id()
    }
}

/// What is wrong with one section table entry or its section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionFault {
    /// A kind id that format version 1 does not define.
    UnknownKind(u32),
    /// A defined kind at another place of the table (an order change, a duplicate or a gap).
    WrongKind(Kind),
    /// A reserved entry byte is not zero.
    Reserved,
    /// The section does not start where the section before it ends (the table end for the
    /// first).
    Offset,
    /// The size is not a multiple of [`WORD`].
    Size,
    /// The section is empty, and its kind needs bytes ([`Kind::may_be_empty`]).
    Empty,
    /// The section runs past the end of the blob.
    OutOfBounds,
    /// The section bytes do not match the digest in the table.
    Digest,
}

/// Why a blob is refused. Every check of the format has its own variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadSnapshot {
    /// Shorter than the frozen prefix, or than the header and the table.
    Truncated,
    /// Wrong magic.
    Magic,
    /// Another format version.
    FormatVersion(u32),
    /// The header size is not [`HEADER_SIZE`].
    HeaderSize(u32),
    /// `total_size` is not the blob length.
    TotalSize {
        /// The header's value.
        header: u64,
        /// The blob length.
        blob: u64,
    },
    /// The section count is not [`SECTION_COUNT`].
    SectionCount(u32),
    /// The table offset is not [`TABLE_OFFSET`].
    TableOffset(u32),
    /// An unknown hash algorithm.
    HashAlg(u8),
    /// A reserved header byte is not zero.
    Reserved {
        /// The offset of the first one.
        at: usize,
    },
    /// A bad entry or section.
    Section {
        /// The kind that the entry's place holds.
        kind: Kind,
        /// What is wrong.
        fault: SectionFault,
    },
    /// Bytes after the last section.
    TrailingBytes,
    /// The header hash does not match the header and the table.
    HeaderHash,
    /// `root_shapes` is not the hash of the `root_shapes` section.
    RootShapes,
    /// The sum of an [`Embedded`] blob is not that of its bytes.
    Sum,
    /// The key is this build's, and its id names no source: `build.rs` found no git and
    /// `EP9_BUILD_ID` is not set (decision SB10).
    UnpinnedBuild,
    /// Another engine build.
    BuildId,
    /// Another contract version.
    Version {
        /// The contract.
        contract: Contract,
        /// The blob's version.
        blob: u32,
        /// The host's version.
        host: u32,
    },
    /// Another heap page size.
    PageSize {
        /// The blob's log2 page size.
        blob: u8,
        /// The host's log2 page size.
        host: u8,
    },
}

impl fmt::Display for SectionFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(k) => write!(f, "unknown kind {k}"),
            Self::WrongKind(k) => write!(f, "holds kind {} ({})", *k as u32, k.name()),
            Self::Reserved => f.write_str("reserved entry bytes are not zero"),
            Self::Offset => f.write_str("does not start where the section before ends"),
            Self::Size => f.write_str("size is not a multiple of 8"),
            Self::Empty => f.write_str("is empty"),
            Self::OutOfBounds => f.write_str("runs past the end of the blob"),
            Self::Digest => f.write_str("digest mismatch"),
        }
    }
}

impl fmt::Display for BadSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("snapshot: truncated header or table"),
            Self::Magic => f.write_str("not an ep9 snapshot (bad magic)"),
            Self::FormatVersion(v) => {
                write!(f, "snapshot: format version {v}, expected {FORMAT_VERSION}")
            }
            Self::HeaderSize(v) => write!(f, "snapshot: header size {v}, expected {HEADER_SIZE}"),
            Self::TotalSize { header, blob } => {
                write!(
                    f,
                    "snapshot: total size {header}, the blob has {blob} bytes"
                )
            }
            Self::SectionCount(v) => {
                write!(f, "snapshot: {v} sections, expected {SECTION_COUNT}")
            }
            Self::TableOffset(v) => {
                write!(f, "snapshot: table offset {v}, expected {TABLE_OFFSET}")
            }
            Self::HashAlg(a) => write!(f, "snapshot: unknown hash algorithm {a}"),
            Self::Reserved { at } => write!(f, "snapshot: reserved header byte {at} is not zero"),
            Self::Section { kind, fault } => {
                write!(f, "snapshot: section {} {fault}", kind.name())
            }
            Self::TrailingBytes => f.write_str("snapshot: bytes after the last section"),
            Self::HeaderHash => f.write_str("snapshot: header hash mismatch"),
            Self::RootShapes => f.write_str("snapshot: root_shapes is not the root-shape hash"),
            Self::Sum => f.write_str("snapshot: the sum of its bytes is wrong"),
            Self::UnpinnedBuild => f.write_str(
                "snapshot: this engine build id names no commit (no git at build time); \
                 set EP9_BUILD_ID to use snapshots",
            ),
            Self::BuildId => f.write_str("snapshot: built by another engine build"),
            Self::Version {
                contract,
                blob,
                host,
            } => write!(
                f,
                "snapshot: {} version {blob}, this engine has {host}",
                contract.name()
            ),
            Self::PageSize { blob, host } => {
                write!(f, "snapshot: heap page 2^{blob}, this engine has 2^{host}")
            }
        }
    }
}

impl std::error::Error for BadSnapshot {}

/// The reserved header ranges.
const RESERVED: [core::ops::Range<usize>; 2] = [
    offsets::RESERVED0..offsets::HEADER_HASH,
    offsets::RESERVED1..HEADER_SIZE,
];

/// The reserved ranges of an entry.
const ENTRY_RESERVED: [core::ops::Range<usize>; 2] = [
    entry_offsets::RESERVED0..entry_offsets::OFFSET,
    entry_offsets::RESERVED1..entry_offsets::DIGEST,
];

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// SHA-256 of `bytes[..TABLE_END]` with the header hash field as zero. `bytes` holds at least
/// [`TABLE_END`] bytes.
fn header_hash(bytes: &[u8]) -> Digest {
    let mut s = Sha256::new();
    s.update(&bytes[..offsets::HEADER_HASH]);
    s.update(&[0; 32]);
    s.update(&bytes[offsets::HEADER_HASH + 32..TABLE_END]);
    s.finish()
}

/// The `root_shapes` value of a `root_shapes` section (decision SB6).
fn root_shapes_hash(section: &[u8]) -> [u8; 8] {
    if section.is_empty() {
        return [0; 8];
    }
    let d = sha256(section);
    let mut h = [0u8; 8];
    h.copy_from_slice(&d[..8]);
    h
}

/// Reads and checks the layout of `bytes`: the header, the table, the section bounds, the
/// header hash and `root_shapes` (the [`read_layout`] rows of the module doc). It does not
/// compare the build key ([`check_binding`]) and does not hash the sections
/// ([`Blob::check_sections`]).
///
/// # Errors
///
/// The first failed check, in the order of the module doc.
pub fn read_layout(bytes: &[u8]) -> Result<Blob<'_>, BadSnapshot> {
    let blob = read_fields(bytes)?;
    if header_hash(bytes) != blob.header.header_hash {
        return Err(BadSnapshot::HeaderHash);
    }
    if root_shapes_hash(blob.section(Kind::RootShapes)) != blob.header.root_shapes {
        return Err(BadSnapshot::RootShapes);
    }
    Ok(blob)
}

/// [`read_layout`] without its two hashes.
fn read_fields(bytes: &[u8]) -> Result<Blob<'_>, BadSnapshot> {
    if bytes.len() < FROZEN_PREFIX_SIZE {
        return Err(BadSnapshot::Truncated);
    }
    if bytes[offsets::MAGIC..offsets::MAGIC + 8] != MAGIC {
        return Err(BadSnapshot::Magic);
    }
    let version = le_u32(bytes, offsets::FORMAT_VERSION);
    if version != FORMAT_VERSION {
        return Err(BadSnapshot::FormatVersion(version));
    }
    let header_size = le_u32(bytes, offsets::HEADER_SIZE);
    if header_size as usize != HEADER_SIZE {
        return Err(BadSnapshot::HeaderSize(header_size));
    }
    let total_size = le_u64(bytes, offsets::TOTAL_SIZE);
    if total_size != bytes.len() as u64 {
        return Err(BadSnapshot::TotalSize {
            header: total_size,
            blob: bytes.len() as u64,
        });
    }
    let count = le_u32(bytes, offsets::SECTION_COUNT);
    if count as usize != SECTION_COUNT {
        return Err(BadSnapshot::SectionCount(count));
    }
    let table_offset = le_u32(bytes, offsets::TABLE_OFFSET);
    if table_offset as usize != TABLE_OFFSET {
        return Err(BadSnapshot::TableOffset(table_offset));
    }
    if bytes.len() < TABLE_END {
        return Err(BadSnapshot::Truncated);
    }
    if bytes[offsets::HASH_ALG] != HASH_SHA256 {
        return Err(BadSnapshot::HashAlg(bytes[offsets::HASH_ALG]));
    }
    if let Some(at) = RESERVED.into_iter().flatten().find(|&at| bytes[at] != 0) {
        return Err(BadSnapshot::Reserved { at });
    }
    let entries = read_table(bytes)?;
    let eight = |at: usize| -> [u8; 8] { bytes[at..at + 8].try_into().expect("8 bytes") };
    let mut key = BuildKey {
        engine_build_id: [0; 16],
        versions: Versions::default(),
        heap_page_log2: bytes[offsets::HEAP_PAGE_LOG2],
    };
    key.engine_build_id
        .copy_from_slice(&bytes[offsets::ENGINE_BUILD_ID..offsets::ENGINE_BUILD_ID + 16]);
    for c in Contract::ALL {
        key.versions.set(c, le_u32(bytes, version_offset(c)));
    }
    let mut header_hash_field = [0u8; 32];
    header_hash_field.copy_from_slice(&bytes[offsets::HEADER_HASH..offsets::HEADER_HASH + 32]);
    Ok(Blob {
        bytes,
        header: Header {
            total_size,
            header_hash: header_hash_field,
            key,
            root_shapes: eight(offsets::ROOT_SHAPES),
        },
        entries,
    })
}

/// Reads the table of `bytes` (at least [`TABLE_END`] long, `total_size` = its length) and
/// checks each entry and the end of the last section.
fn read_table(bytes: &[u8]) -> Result<[Entry; SECTION_COUNT], BadSnapshot> {
    let total = bytes.len() as u64;
    let mut end = TABLE_END as u64;
    let mut entries = [Entry {
        kind: Kind::Roots,
        offset: 0,
        size: 0,
        digest: [0; 32],
    }; SECTION_COUNT];
    for (slot, kind) in entries.iter_mut().zip(Kind::ALL) {
        let bad = |fault| Err(BadSnapshot::Section { kind, fault });
        let at = TABLE_OFFSET + kind.index() * ENTRY_SIZE;
        let e = &bytes[at..at + ENTRY_SIZE];
        let raw = le_u32(e, entry_offsets::KIND);
        if raw != kind as u32 {
            return bad(match Kind::from_u32(raw) {
                Some(k) => SectionFault::WrongKind(k),
                None => SectionFault::UnknownKind(raw),
            });
        }
        if ENTRY_RESERVED.into_iter().flatten().any(|i| e[i] != 0) {
            return bad(SectionFault::Reserved);
        }
        let offset = le_u64(e, entry_offsets::OFFSET);
        if offset != end {
            return bad(SectionFault::Offset);
        }
        let size = le_u64(e, entry_offsets::SIZE);
        if !size.is_multiple_of(WORD) {
            return bad(SectionFault::Size);
        }
        if size == 0 && !kind.may_be_empty() {
            return bad(SectionFault::Empty);
        }
        // end <= total: it starts at TABLE_END <= total and grows only by checked sizes.
        if size > total - end {
            return bad(SectionFault::OutOfBounds);
        }
        end += size;
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&e[entry_offsets::DIGEST..entry_offsets::DIGEST + 32]);
        *slot = Entry {
            kind,
            offset,
            size,
            digest,
        };
    }
    if end != total {
        return Err(BadSnapshot::TrailingBytes);
    }
    Ok(entries)
}

/// Compares the build key of a blob with the key of the engine that loads it (decision SB1).
///
/// # Errors
///
/// [`BadSnapshot::UnpinnedBuild`] when `key` is this build's and its id names no source
/// (SB10), then [`BadSnapshot::BuildId`], then [`BadSnapshot::Version`] for the first contract
/// in [`Contract::ALL`] order, then [`BadSnapshot::PageSize`].
pub fn check_binding(header: &Header, key: &BuildKey) -> Result<(), BadSnapshot> {
    check_binding_with(header, key, BUILD_ID_TEXT)
}

/// [`check_binding`] with the id text of this build as an input, so a test can give the text
/// of a build without git.
fn check_binding_with(header: &Header, key: &BuildKey, id_text: &str) -> Result<(), BadSnapshot> {
    check_pinned(key, id_text)?;
    let blob = &header.key;
    if blob.engine_build_id != key.engine_build_id {
        return Err(BadSnapshot::BuildId);
    }
    for c in Contract::ALL {
        let (b, h) = (blob.versions.get(c), key.versions.get(c));
        if b != h {
            return Err(BadSnapshot::Version {
                contract: c,
                blob: b,
                host: h,
            });
        }
    }
    if blob.heap_page_log2 != key.heap_page_log2 {
        return Err(BadSnapshot::PageSize {
            blob: blob.heap_page_log2,
            host: key.heap_page_log2,
        });
    }
    Ok(())
}

/// [`read_layout`] and [`check_binding`]: every check but the section digests (decision SB3).
/// The [`Blob`] is for tools that read the header and the table; it is not a loader input
/// (that is a [`Verified`] from [`validate`], or an [`Embedded`]).
///
/// # Errors
///
/// The first failed check.
pub fn validate_layout<'a>(bytes: &'a [u8], key: &BuildKey) -> Result<Blob<'a>, BadSnapshot> {
    let blob = read_layout(bytes)?;
    check_binding(blob.header(), key)?;
    Ok(blob)
}

/// Every check: [`validate_layout`] (the layout and the binding to `key`), then
/// [`Blob::check_sections`]. The only function that makes a [`Verified`], the loader's input for
/// bytes from outside of the program file (decision SB3).
///
/// # Errors
///
/// The first failed check.
pub fn validate<'a>(bytes: &'a [u8], key: &BuildKey) -> Result<Verified<'a>, BadSnapshot> {
    let blob = validate_layout(bytes, key)?;
    blob.check_sections()?;
    Ok(Verified(blob))
}

/// Writes a blob: the header for `key`, the table and `sections` (indexed by
/// [`Kind::index`]) back to back. The section bytes are the caller's (C1-b); this writes no
/// heap. The same inputs give the same bytes.
///
/// # Errors
///
/// [`BadSnapshot::UnpinnedBuild`] when `key` is this build's and its id names no source
/// (SB10). [`BadSnapshot::Section`] with [`SectionFault::Size`] when a section is not whole
/// words, or [`SectionFault::Empty`] when a section that needs bytes is empty: the blobs that
/// [`read_layout`] refuses.
pub fn write_blob(
    key: &BuildKey,
    sections: [&[u8]; SECTION_COUNT],
) -> Result<Vec<u8>, BadSnapshot> {
    write_blob_with(key, sections, BUILD_ID_TEXT)
}

/// [`write_blob`] with the id text of this build as an input, so a test can give the text of
/// a build without git.
fn write_blob_with(
    key: &BuildKey,
    sections: [&[u8]; SECTION_COUNT],
    id_text: &str,
) -> Result<Vec<u8>, BadSnapshot> {
    check_pinned(key, id_text)?;
    for (kind, s) in Kind::ALL.into_iter().zip(sections) {
        let fault = if !(s.len() as u64).is_multiple_of(WORD) {
            SectionFault::Size
        } else if s.is_empty() && !kind.may_be_empty() {
            SectionFault::Empty
        } else {
            continue;
        };
        return Err(BadSnapshot::Section { kind, fault });
    }
    let total = TABLE_END + sections.iter().map(|s| s.len()).sum::<usize>();
    let mut b = vec![0u8; TABLE_END];
    b.reserve_exact(total - TABLE_END);
    b[offsets::MAGIC..offsets::MAGIC + 8].copy_from_slice(&MAGIC);
    put_u32(&mut b, offsets::FORMAT_VERSION, FORMAT_VERSION);
    put_u32(&mut b, offsets::HEADER_SIZE, HEADER_SIZE as u32);
    put_u64(&mut b, offsets::TOTAL_SIZE, total as u64);
    put_u32(&mut b, offsets::SECTION_COUNT, SECTION_COUNT as u32);
    put_u32(&mut b, offsets::TABLE_OFFSET, TABLE_OFFSET as u32);
    b[offsets::HASH_ALG] = HASH_SHA256;
    b[offsets::HEAP_PAGE_LOG2] = key.heap_page_log2;
    b[offsets::ENGINE_BUILD_ID..offsets::ENGINE_BUILD_ID + 16]
        .copy_from_slice(&key.engine_build_id);
    for c in Contract::ALL {
        put_u32(&mut b, version_offset(c), key.versions.get(c));
    }
    let root_shapes = root_shapes_hash(sections[Kind::RootShapes.index()]);
    b[offsets::ROOT_SHAPES..offsets::ROOT_SHAPES + 8].copy_from_slice(&root_shapes);
    let mut offset = TABLE_END as u64;
    for (kind, s) in Kind::ALL.into_iter().zip(sections) {
        let at = TABLE_OFFSET + kind.index() * ENTRY_SIZE;
        put_u32(&mut b, at + entry_offsets::KIND, kind as u32);
        put_u64(&mut b, at + entry_offsets::OFFSET, offset);
        put_u64(&mut b, at + entry_offsets::SIZE, s.len() as u64);
        b[at + entry_offsets::DIGEST..at + entry_offsets::DIGEST + 32].copy_from_slice(&sha256(s));
        offset += s.len() as u64;
    }
    let h = header_hash(&b);
    b[offsets::HEADER_HASH..offsets::HEADER_HASH + 32].copy_from_slice(&h);
    for s in sections {
        b.extend_from_slice(s);
    }
    Ok(b)
}

/// One field of the header or of a table entry, for [`layout_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    /// Name.
    pub name: &'static str,
    /// Byte offset.
    pub offset: usize,
    /// Size in bytes.
    pub size: usize,
    /// The check and the refusal.
    pub check: &'static str,
}

const fn field(name: &'static str, offset: usize, size: usize, check: &'static str) -> Field {
    Field {
        name,
        offset,
        size,
        check,
    }
}

const fn version_field(c: Contract) -> Field {
    field(
        c.name(),
        version_offset(c),
        4,
        "binding: the host's version, else Version",
    )
}

/// Every header byte, in order.
pub const HEADER_FIELDS: [Field; 23] = {
    use offsets as o;
    [
        field("magic", o::MAGIC, 8, "89 45 50 39 53 4e 0d 0a, else Magic"),
        field(
            "format_version",
            o::FORMAT_VERSION,
            4,
            "1, else FormatVersion",
        ),
        field("header_size", o::HEADER_SIZE, 4, "160, else HeaderSize"),
        field(
            "total_size",
            o::TOTAL_SIZE,
            8,
            "the blob length, else TotalSize",
        ),
        field("section_count", o::SECTION_COUNT, 4, "6, else SectionCount"),
        field(
            "section_table_offset",
            o::TABLE_OFFSET,
            4,
            "160, else TableOffset",
        ),
        field("hash_alg", o::HASH_ALG, 1, "1 (SHA-256), else HashAlg"),
        field(
            "heap_page_log2",
            o::HEAP_PAGE_LOG2,
            1,
            "binding: the host's value, else PageSize",
        ),
        field("reserved0", o::RESERVED0, 6, "0, else Reserved"),
        field(
            "header_hash",
            o::HEADER_HASH,
            32,
            "SHA-256 of bytes 0..544 with this field as 0, else HeaderHash",
        ),
        field(
            "engine_build_id",
            o::ENGINE_BUILD_ID,
            16,
            "binding: the host's build id, else BuildId",
        ),
        version_field(Contract::BytecodeAbi),
        version_field(Contract::ValueEncoding),
        version_field(Contract::ObjectLayout),
        version_field(Contract::Barrier),
        version_field(Contract::Frame),
        version_field(Contract::Ic),
        version_field(Contract::DeoptMeta),
        version_field(Contract::FactSchema),
        version_field(Contract::BuiltinAbi),
        version_field(Contract::VmLayout),
        field(
            "root_shapes",
            o::ROOT_SHAPES,
            8,
            "SHA-256 of the root_shapes section, first 8 bytes; 0 if it is empty; else RootShapes",
        ),
        field(
            "reserved1",
            o::RESERVED1,
            HEADER_SIZE - o::RESERVED1,
            "0, else Reserved",
        ),
    ]
};

/// Every byte of a section table entry, in order.
pub const ENTRY_FIELDS: [Field; 6] = {
    use entry_offsets as o;
    [
        field(
            "kind",
            o::KIND,
            4,
            "entry i holds kind i + 1, else UnknownKind or WrongKind",
        ),
        field("reserved0", o::RESERVED0, 4, "0, else Reserved"),
        field(
            "offset",
            o::OFFSET,
            8,
            "the end of the section before (544 for the first), else Offset",
        ),
        field(
            "size",
            o::SIZE,
            8,
            "a multiple of 8, else Size; not 0 for a kind that needs bytes, else Empty; \
             inside the blob, else OutOfBounds",
        ),
        field("reserved1", o::RESERVED1, 8, "0, else Reserved"),
        field(
            "digest",
            o::DIGEST,
            32,
            "SHA-256 of the section bytes (validate only), else Digest",
        ),
    ]
};

/// The whole format as text: every field, every kind and every rule. `tests/golden/
/// snapshot-layout.txt` holds it and `tests/golden/snapshot-history.txt` pins its SHA-256 per
/// format version, so a change of the format without a [`FORMAT_VERSION`] bump fails a test.
pub fn layout_text() -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "ep9 startup snapshot blob, format version {FORMAT_VERSION}"
    );
    let _ = writeln!(s, "byte order: little-endian");
    let _ = writeln!(
        s,
        "header: {HEADER_SIZE} bytes; frozen prefix: bytes 0..{FROZEN_PREFIX_SIZE}"
    );
    for f in HEADER_FIELDS {
        let _ = writeln!(
            s,
            "header {:3} {:2} {}: {}",
            f.offset, f.size, f.name, f.check
        );
    }
    let _ = writeln!(
        s,
        "table: at {TABLE_OFFSET}, {SECTION_COUNT} entries of {ENTRY_SIZE} bytes, ends at {TABLE_END}"
    );
    for f in ENTRY_FIELDS {
        let _ = writeln!(
            s,
            "entry {:2} {:2} {}: {}",
            f.offset, f.size, f.name, f.check
        );
    }
    for k in Kind::ALL {
        let _ = writeln!(
            s,
            "kind {} {}: words of {WORD} bytes; {}",
            k as u32,
            k.name(),
            if k.may_be_empty() {
                "may be empty"
            } else {
                "not empty"
            }
        );
    }
    for rule in [
        "sections: kinds 1-6 once each, in kind order, back to back from the table end; \
         the last ends at total_size, else TrailingBytes",
        "hash: SHA-256; header_hash covers bytes 0..544, the table holds each section digest, \
         so header_hash names every byte: the snapshot id",
        "check order: prefix, total size, count, table offset, length, hash_alg, reserved, \
         entries, trailing bytes, header_hash, root_shapes; then the binding; then the digests",
        "binding: engine_build_id, then the 10 contract versions in Contract::ALL order, then \
         heap_page_log2; any difference refuses the blob",
        "no fallback: a refused blob is not used at all",
    ] {
        let _ = writeln!(s, "{rule}");
    }
    let _ = writeln!(s, "magic hex: {}", to_hex(&MAGIC));
    s
}

// ---- a snapshot of this engine, and one inside the program file ----------------------------------

/// The snapshot of this build for isolates with the builtin table `table`: the sections of
/// [`ep9_vm::build_snapshot`] in a blob for the key of this build.
///
/// # Errors
///
/// What the writer has no form for, or [`write_blob`]'s refusal, as text.
pub fn build(table: Option<&'static BuiltinTable>) -> Result<Vec<u8>, String> {
    let sections = ep9_vm::build_snapshot(table)?;
    let sections = sections.each_ref().map(Vec::as_slice);
    write_blob(&BuildKey::current(), sections).map_err(|e| e.to_string())
}

const _: () = assert!(SECTION_COUNT == ep9_vm::SNAPSHOT_SECTIONS);

/// The form of a blob for the constant data of a program: 8 bytes with a sum of it, then the blob.
pub fn embed(blob: &[u8]) -> Vec<u8> {
    let mut b = sum(blob).to_le_bytes().to_vec();
    b.extend_from_slice(blob);
    b
}

/// Whether `embedded` ([`embed`]) is as long as a header and names the build id of this engine. For the
/// build of a program: [`Embedded::open`] refuses the bytes of another build at each start.
pub const fn names_this_build(embedded: &[u8]) -> bool {
    let first = 8 + offsets::ENGINE_BUILD_ID;
    if embedded.len() < 8 + TABLE_END {
        return false;
    }
    let mut i = 0;
    while i < crate::ENGINE_BUILD_ID.len() {
        if embedded[first + i] != crate::ENGINE_BUILD_ID[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// A blob of this build inside the program file ([`embed`]). Its layout, its build key and the sum of
/// its bytes are checked, not its SHA-256 digests: who can change these bytes can change the code
/// beside them, so the check is against damage, and it costs a start some microseconds. Bytes from
/// any other place need [`validate`].
#[derive(Clone, Copy, Debug)]
pub struct Embedded(Blob<'static>);

impl Embedded {
    /// The snapshot in `bytes`.
    ///
    /// # Errors
    ///
    /// [`BadSnapshot::Sum`], or the first failed check of [`validate_layout`] without its hashes.
    pub fn open(bytes: &'static [u8]) -> Result<Embedded, BadSnapshot> {
        let (want, blob) = bytes.split_first_chunk().ok_or(BadSnapshot::Truncated)?;
        if sum(blob) != u64::from_le_bytes(*want) {
            return Err(BadSnapshot::Sum);
        }
        let blob = read_fields(blob)?;
        check_binding(blob.header(), &BuildKey::current())?;
        Ok(Embedded(blob))
    }

    /// The blob.
    pub fn blob(&self) -> &Blob<'static> {
        &self.0
    }

    /// The sections in the order of [`Kind`], for `ep9_vm::Snapshot::new`.
    pub fn sections(&self) -> [&'static [u8]; SECTION_COUNT] {
        Kind::ALL.map(|k| self.0.section(k))
    }
}

impl<'a> Verified<'a> {
    /// The sections in the order of [`Kind`], for `ep9_vm::Snapshot::new`. (The digests show that no byte
    /// changed since the blob was written, not who wrote it: the caller of that function vouches for it.)
    pub fn sections(&self) -> [&'a [u8]; SECTION_COUNT] {
        Kind::ALL.map(|k| self.0.section(k))
    }
}

/// A sum of `bytes` that a changed, moved or lost word changes: two running sums (the second one adds
/// up the first) in 4 lanes of 64 bits, so it runs at the speed of the memory. No protection against a
/// person.
fn sum(bytes: &[u8]) -> u64 {
    let (mut a, mut b) = ([1u64; 4], [0u64; 4]);
    let mut add = |block: &[u8; 32]| {
        let words = block.as_chunks::<8>().0;
        for i in 0..4 {
            a[i] = a[i].wrapping_add(u64::from_le_bytes(words[i]));
            b[i] = b[i].wrapping_add(a[i]);
        }
    };
    let (blocks, rest) = bytes.as_chunks::<32>();
    blocks.iter().for_each(&mut add);
    let mut last = [0; 32];
    last[..rest.len()].copy_from_slice(rest);
    add(&last);
    let lanes = a.into_iter().chain(b);
    lanes.fold(bytes.len() as u64, |h, w| {
        (h.rotate_left(29) ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The field tables cover every header and entry byte once, in order, and name the
    /// offsets that the codec uses.
    #[test]
    fn the_field_tables_cover_every_byte_once() {
        for (fields, size) in [
            (&HEADER_FIELDS[..], HEADER_SIZE),
            (&ENTRY_FIELDS[..], ENTRY_SIZE),
        ] {
            let mut at = 0;
            for f in fields {
                assert_eq!(f.offset, at, "{}", f.name);
                at += f.size;
            }
            assert_eq!(at, size);
        }
        assert_eq!(TABLE_END, 544);
        assert_eq!(HEADER_SIZE % 8, 0);
        assert_eq!(offsets::ROOT_SHAPES, version_offset(Contract::VmLayout) + 4);
        for (i, c) in Contract::ALL.into_iter().enumerate() {
            assert_eq!(version_offset(c), offsets::VERSIONS + 4 * i, "{c:?}");
            assert_eq!(HEADER_FIELDS[11 + i].name, c.name());
        }
    }

    #[test]
    fn kinds_are_one_to_six_in_table_order() {
        for (i, k) in Kind::ALL.into_iter().enumerate() {
            assert_eq!(k.index(), i);
            assert_eq!(k as u32, i as u32 + 1);
            assert_eq!(Kind::from_u32(k as u32), Some(k));
        }
        assert_eq!(Kind::from_u32(0), None);
        assert_eq!(Kind::from_u32(7), None);
    }

    /// SB10: an override or a 40-hex commit names one source; "commit unknown" and any other
    /// text do not (fail closed).
    #[test]
    fn which_build_id_texts_name_one_source() {
        let commit = "0123456789abcdef0123456789ABCDEF01234567";
        let v2 = |c: &str| format!("ep9 engine build id v2\ncommit {c}\ntarget t\nembedder \n");
        assert!(names_one_source(&v2(commit)));
        assert!(names_one_source(
            "override 00112233445566778899aabbccddeeff\n"
        ));
        assert!(!names_one_source(&v2("unknown")));
        assert!(!names_one_source(&v2(&commit[..39])));
        assert!(!names_one_source(&v2(&format!("{}g", &commit[..39]))));
        assert!(!names_one_source(&v2(commit).replace("v2", "v3")));
        assert!(!names_one_source(""));
        // This build: the text that build.rs wrote has one of the two pinned forms, or its
        // commit line is "commit unknown". A new text form fails here, not in a loader.
        let unknown = BUILD_ID_TEXT.lines().nth(1) == Some("commit unknown");
        assert_eq!(build_id_is_pinned(), !unknown, "{BUILD_ID_TEXT}");
    }

    /// SB10 in every build, also one with git (the vmq lanes and CI are git checkouts): with
    /// the id text of a build without git, the writer and the binding check refuse this build's
    /// key, before any other check, and pass a key with another id.
    #[test]
    fn a_build_without_git_refuses_its_own_key() {
        let unknown = "ep9 engine build id v2\ncommit unknown\ntarget t\nembedder \nrustc\n";
        let pinned = "override 00112233445566778899aabbccddeeff\n";
        let this = BuildKey::current();
        let mut other = this;
        other.engine_build_id[0] ^= 1;
        let sections: [&[u8]; SECTION_COUNT] = [&[1; 8], &[2; 8], &[], &[], &[], &[3; 16]];
        let bad: [&[u8]; SECTION_COUNT] = [&[1; 4], &[], &[], &[], &[], &[]];
        assert_eq!(
            write_blob_with(&this, sections, unknown),
            Err(BadSnapshot::UnpinnedBuild)
        );
        assert_eq!(
            write_blob_with(&this, bad, unknown),
            Err(BadSnapshot::UnpinnedBuild),
            "the refusal comes before the size checks"
        );
        let mine = write_blob_with(&this, sections, pinned).expect("pinned");
        let theirs = write_blob_with(&other, sections, unknown).expect("another id");
        for (bytes, key) in [(&mine, this), (&theirs, other)] {
            let header = *read_layout(bytes).expect("layout").header();
            assert_eq!(check_binding_with(&header, &key, pinned), Ok(()));
        }
        let header = *read_layout(&mine).unwrap().header();
        assert_eq!(
            check_binding_with(&header, &this, unknown),
            Err(BadSnapshot::UnpinnedBuild)
        );
        // The refusal comes before the build id compare: a blob of another build too.
        let header = *read_layout(&theirs).unwrap().header();
        assert_eq!(
            check_binding_with(&header, &this, unknown),
            Err(BadSnapshot::UnpinnedBuild)
        );
        assert_eq!(
            check_binding_with(&header, &other, unknown),
            Ok(()),
            "another id: not this build's key"
        );
        assert_eq!(
            check_binding_with(&header, &this, pinned),
            Err(BadSnapshot::BuildId)
        );
    }
}
