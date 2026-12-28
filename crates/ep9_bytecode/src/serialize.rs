//! Canonical serialization of a [`CompiledUnit`] and the validating reader.
//!
//! All integers are little endian. Every field has exactly one encoding (fixed-width integers,
//! minimal LEB128 in position tables, canonical strings, NaN and BigInts, zero reserved bytes,
//! sections back to back). So for any input that loads, writing the unit again gives the same
//! bytes. ADR H02 holds the byte tables.
//!
//! ```text
//! header (168 bytes)
//!   0  magic "\x89EP9BC\r\n"     8   abi_version u32       12  header_size u32 (168)
//!   16 total_size u32           20  unit flags u32        24  hash algorithm u8 (1 = SHA-256)
//!   25 reserved [7] = 0         32  content hash [32]     64  source hash [32]
//!   96 engine build id [16]    112  source_len u32       116  reserved u32 = 0
//!  120 section table: 6 x (offset u32, length u32): strings, scopes, functions, source, hints,
//!      module records
//! body: the 6 sections, back to back, in that order, from offset 168 to total_size
//! ```
//!
//! ABI 5 added the module records section (index 5; the header grew from 160 to 168 bytes)
//! and the mapped-parameter list at the end of each function record. The module records
//! section is empty for a script or eval unit and never empty for a module unit:
//!
//! ```text
//! u8 flags (bit 0 = has TLA; other bits zero)
//! u32 n, n x request:        u32 specifier, u32 m, m x (u32 key, u32 value)
//! u32 n, n x import entry:   u32 request, u32 import name (0 = namespace-object, else
//!                            string id + 1), u32 local name, i32 module cell
//! u32 n, n x local export:   u32 export name, u32 local name, i32 module cell
//! u32 n, n x indirect export: u32 export name, u32 request, u32 import name (0 = all, else
//!                            string id + 1)
//! u32 n, n x star export:    u32 request
//! ```
//!
//! Bytes 0..20 (magic, ABI version, header size, total size) are a frozen prefix: they keep
//! their place and meaning in every ABI version, so any later reader can name the version.
//!
//! Content hash = SHA-256 of the whole unit with the content-hash field (32..64) and the
//! engine-build-id field (96..112) set to zero. It excludes the build id (01-front-end §5).

use std::sync::Mutex;

use ep9_mem::{CollectKept, KVec, Kept, kvec, kvec_from};

use crate::beside::{HASH_BESIDE, MORE_THREADS, beside, share};
use crate::feedback::FeedbackSlotKind;
use crate::operand::{ConstIndex, FunctionId, Register, ScopeId, StringId};
use crate::positions::{Positions, encode_positions};
use crate::sha256::{Digest, Sha256, sha256};
use crate::string::UnitString;
use crate::unit::{
    ABI_VERSION, BigIntConst, CodeKind, CompiledUnit, Constant, ExportImportName, Function,
    FunctionFlags, FunctionKind, Handler, HandlerKind, ImportEntry, ImportName,
    IndirectExportEntry, LocalExportEntry, MappedParameters, ModuleRecords, ModuleRequest,
    NumberBits, Oddball, Scope, ScopeFlags, ScopeKind, ScopeSlot, TsFlags, UnitHeader,
    VariableMode, VerifiedUnit,
};
use crate::verify::{VerifyError, verify};

/// Magic bytes: a high byte (catches 7-bit transfers), "EP9BC", CR LF (catches line-ending
/// conversion), as in the PNG signature.
pub const MAGIC: [u8; 8] = [0x89, b'E', b'P', b'9', b'B', b'C', 0x0D, 0x0A];
/// Header size in bytes.
pub const HEADER_SIZE: usize = 168;
/// Hash algorithm id of SHA-256.
pub const HASH_SHA256: u8 = 1;
/// Number of sections.
pub const SECTION_COUNT: usize = 6;
/// Size of the frozen prefix (magic, ABI version, header size, total size).
pub const FROZEN_PREFIX_SIZE: usize = 20;

/// Byte offsets of the header fields.
pub mod offsets {
    /// Magic, 8 bytes.
    pub const MAGIC: usize = 0;
    /// Bytecode ABI version, u32.
    pub const ABI_VERSION: usize = 8;
    /// Header size, u32.
    pub const HEADER_SIZE: usize = 12;
    /// Total unit size, u32.
    pub const TOTAL_SIZE: usize = 16;
    /// Unit flags, u32.
    pub const FLAGS: usize = 20;
    /// Hash algorithm, u8.
    pub const HASH_ALGORITHM: usize = 24;
    /// Reserved, 7 bytes, zero.
    pub const RESERVED0: usize = 25;
    /// Content hash, 32 bytes.
    pub const CONTENT_HASH: usize = 32;
    /// Source hash, 32 bytes.
    pub const SOURCE_HASH: usize = 64;
    /// Engine build id, 16 bytes.
    pub const BUILD_ID: usize = 96;
    /// Source length, u32.
    pub const SOURCE_LEN: usize = 112;
    /// Reserved u32, zero.
    pub const RESERVED1: usize = 116;
    /// Section table: 6 x (offset u32, length u32).
    pub const SECTIONS: usize = 120;
}

/// Unit flag bits (header offset 20).
pub mod flags {
    /// Bits 0-1: [`crate::CodeKind`].
    pub const CODE_KIND_MASK: u32 = 0x3;
    /// Bit 2: top-level strict.
    pub const STRICT: u32 = 1 << 2;
    /// Bit 8: TypeScript source (H3).
    pub const TYPESCRIPT: u32 = 1 << 8;
    /// Bit 9: `useDefineForClassFields` (H3). Only with [`TYPESCRIPT`].
    pub const TS_USE_DEFINE_FOR_CLASS_FIELDS: u32 = 1 << 9;
    /// Bit 10: `experimentalDecorators` (H3). Only with [`TYPESCRIPT`].
    pub const TS_EXPERIMENTAL_DECORATORS: u32 = 1 << 10;
    /// Bit 11: `emitDecoratorMetadata` (H3). Only with [`TYPESCRIPT`].
    pub const TS_EMIT_DECORATOR_METADATA: u32 = 1 << 11;
    /// Bits 12-15: reserved for later TS flags; zero in ABI 1-5.
    pub const TS_RESERVED: u32 = 0xf << 12;
    /// Bit 16: the source section holds the source text.
    pub const HAS_SOURCE: u32 = 1 << 16;
    /// Bit 17: the hints section is present.
    pub const HAS_HINTS: u32 = 1 << 17;
    /// Every defined bit.
    pub const DEFINED: u32 = CODE_KIND_MASK
        | STRICT
        | TYPESCRIPT
        | TS_USE_DEFINE_FOR_CLASS_FIELDS
        | TS_EXPERIMENTAL_DECORATORS
        | TS_EMIT_DECORATOR_METADATA
        | HAS_SOURCE
        | HAS_HINTS;
}

/// The sections, in body order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// The header.
    Header,
    /// String table.
    Strings,
    /// Scope descriptors.
    Scopes,
    /// Function table.
    Functions,
    /// Source text.
    Source,
    /// Hint section.
    Hints,
    /// Module records (ABI 5).
    ModuleRecords,
}

/// What the caller does with a unit that failed to load (H35 S4 outcomes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoadOutcome {
    /// No byte is trusted: clean load error (a code cache drops the entry and recompiles).
    LoadError,
    /// Another bytecode ABI: compile the source instead.
    Source,
}

/// Why a unit did not load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// The input is shorter than the header, or the magic is wrong.
    BadMagic,
    /// Another bytecode ABI version.
    AbiMismatch {
        /// The version in the input.
        found: u32,
    },
    /// A header field is invalid.
    BadHeader(&'static str),
    /// The content hash does not match.
    HashMismatch,
    /// A section is malformed.
    Malformed {
        /// The section.
        section: Section,
        /// What is wrong.
        what: &'static str,
    },
    /// The embedded source does not match the header's source hash or length.
    SourceMismatch,
    /// The unit is well formed but fails verification.
    Verify(VerifyError),
}

impl LoadError {
    /// The H35 outcome for this error.
    pub fn outcome(&self) -> LoadOutcome {
        match self {
            Self::AbiMismatch { .. } => LoadOutcome::Source,
            _ => LoadOutcome::LoadError,
        }
    }
}

impl core::fmt::Display for LoadError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadMagic => f.write_str("not a compiled unit (bad magic)"),
            Self::AbiMismatch { found } => {
                write!(f, "bytecode ABI version {found}, expected {ABI_VERSION}")
            }
            Self::BadHeader(what) => write!(f, "bad header: {what}"),
            Self::HashMismatch => f.write_str("content hash mismatch"),
            Self::Malformed { section, what } => write!(f, "malformed {section:?}: {what}"),
            Self::SourceMismatch => f.write_str("source text does not match its hash or length"),
            Self::Verify(e) => write!(f, "verification failed: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

// ---- Writer ------------------------------------------------------------------------------

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_len(out: &mut Vec<u8>, n: usize) {
    put_u32(out, u32::try_from(n).expect("count exceeds u32"));
}

fn put_opt(out: &mut Vec<u8>, v: Option<u32>) {
    put_u32(
        out,
        v.map_or(0, |v| v.checked_add(1).expect("id exceeds u32::MAX - 1")),
    );
}

fn write_strings(unit: &CompiledUnit) -> Vec<u8> {
    let mut out = Vec::new();
    put_len(&mut out, unit.strings.len());
    for s in &unit.strings {
        let len = u32::try_from(s.len()).expect("string too long");
        assert!(len < (1 << 31), "string too long");
        match s {
            UnitString::Latin1(b) => {
                put_u32(&mut out, len << 1);
                out.extend_from_slice(b);
            }
            UnitString::Utf16(u) => {
                put_u32(&mut out, (len << 1) | 1);
                for &c in u.iter() {
                    out.extend_from_slice(&c.to_le_bytes());
                }
            }
        }
    }
    out
}

fn write_scopes(unit: &CompiledUnit) -> Vec<u8> {
    debug_assert!(unit.places.is_empty(), "a fragment unit has no file form");
    let mut out = Vec::new();
    put_len(&mut out, unit.scopes.len());
    for s in &unit.scopes {
        out.push(s.kind as u8);
        out.push(s.flags.0);
        put_opt(&mut out, s.outer.map(|o| o.0));
        put_len(&mut out, s.slots.len());
        for slot in &s.slots {
            put_u32(&mut out, slot.name.0);
            out.push(slot.mode as u8);
        }
    }
    out
}

fn write_constant(out: &mut Vec<u8>, c: &Constant) {
    out.push(c.tag());
    match c {
        Constant::Number(n) => out.extend_from_slice(&n.bits().to_le_bytes()),
        Constant::String(s) => put_u32(out, s.0),
        Constant::BigInt(b) => {
            out.push(u8::from(b.negative));
            put_len(out, b.limbs.len());
            for &l in b.limbs.iter() {
                out.extend_from_slice(&l.to_le_bytes());
            }
        }
        Constant::Function(f) => put_u32(out, f.0),
        Constant::Scope(s) => put_u32(out, s.0),
        Constant::JumpTable(t) => {
            put_len(out, t.len());
            for &o in t.iter() {
                put_u32(out, o);
            }
        }
        Constant::ArrayBoilerplate(e) => {
            put_len(out, e.len());
            for v in e.iter() {
                put_opt(out, v.map(|k| k.0));
            }
        }
        Constant::ObjectBoilerplate(p) => {
            put_len(out, p.len());
            for (k, v) in p.iter() {
                put_u32(out, k.0);
                put_opt(out, v.map(|k| k.0));
            }
        }
        Constant::TemplateObject(p) => {
            put_len(out, p.len());
            for (raw, cooked) in p.iter() {
                put_u32(out, raw.0);
                put_opt(out, cooked.map(|s| s.0));
            }
        }
        Constant::Oddball(o) => out.push(*o as u8),
    }
}

fn write_function(out: &mut Vec<u8>, f: &Function) {
    out.push(f.kind as u8);
    out.push(f.flags.0);
    put_opt(out, f.name.map(|n| n.0));
    put_opt(out, f.parent.map(|p| p.0));
    put_opt(out, f.outer_scope.map(|s| s.0));
    put_u32(out, f.source_start);
    put_u32(out, f.source_end);
    put_u32(out, f.parameter_count);
    put_u32(out, f.length);
    put_u32(out, f.register_count);
    put_len(out, f.bytecode.len());
    out.extend_from_slice(&f.bytecode);
    put_len(out, f.constants.len());
    for c in &f.constants {
        write_constant(out, c);
    }
    put_len(out, f.feedback_slots.len());
    out.extend(f.feedback_slots.iter().map(|&k| k as u8));
    put_len(out, f.handlers.len());
    for h in &f.handlers {
        put_u32(out, h.start);
        put_u32(out, h.end);
        put_u32(out, h.target);
        out.extend_from_slice(&h.context.to_operand().to_le_bytes());
        out.push(h.kind as u8);
    }
    match f.positions.bytes() {
        Some(pos) => {
            put_len(out, pos.len());
            out.extend_from_slice(pos);
        }
        None => {
            let pos = encode_positions_lossy(&f.positions);
            put_len(out, pos.len());
            out.extend_from_slice(&pos);
        }
    }
    // ABI 5: the mapped-parameter list (scope + 1, or 0 with no list; then the slots).
    match &f.mapped_parameters {
        None => {
            put_u32(out, 0);
            put_u32(out, 0);
        }
        Some(m) => {
            put_opt(out, Some(m.scope.0));
            put_len(out, m.slots.len());
            for &slot in &m.slots {
                put_opt(out, slot);
            }
        }
    }
}

/// Module flag bit 0 (section 5): `[[HasTLA]]`.
const MODULE_HAS_TLA: u8 = 1;

fn write_module_records(out: &mut Vec<u8>, m: &ModuleRecords) {
    out.push(if m.has_tla { MODULE_HAS_TLA } else { 0 });
    put_len(out, m.requested_modules.len());
    for r in &m.requested_modules {
        put_u32(out, r.specifier.0);
        put_len(out, r.attributes.len());
        for (k, v) in &r.attributes {
            put_u32(out, k.0);
            put_u32(out, v.0);
        }
    }
    put_len(out, m.import_entries.len());
    for e in &m.import_entries {
        put_u32(out, e.module_request);
        put_opt(
            out,
            match e.import_name {
                ImportName::Namespace => None,
                ImportName::Name(n) => Some(n.0),
            },
        );
        put_u32(out, e.local_name.0);
        out.extend_from_slice(&e.cell.to_le_bytes());
    }
    put_len(out, m.local_export_entries.len());
    for e in &m.local_export_entries {
        put_u32(out, e.export_name.0);
        put_u32(out, e.local_name.0);
        out.extend_from_slice(&e.cell.to_le_bytes());
    }
    put_len(out, m.indirect_export_entries.len());
    for e in &m.indirect_export_entries {
        put_u32(out, e.export_name.0);
        put_u32(out, e.module_request);
        put_opt(
            out,
            match e.import_name {
                ExportImportName::All => None,
                ExportImportName::Name(n) => Some(n.0),
            },
        );
    }
    put_len(out, m.star_export_entries.len());
    for &r in &m.star_export_entries {
        put_u32(out, r);
    }
}

/// Encodes positions even when the offsets do not increase (an unverified unit). Such bytes
/// do not load back; the reader reports them.
fn encode_positions_lossy(entries: &[crate::unit::PositionEntry]) -> Vec<u8> {
    if entries
        .windows(2)
        .all(|w| w[0].bytecode_offset < w[1].bytecode_offset)
    {
        encode_positions(entries)
    } else {
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|e| e.bytecode_offset);
        let mut out = encode_positions(&sorted);
        out.push(0x80); // a truncated LEB128: never decodes
        out
    }
}

fn unit_flags(h: &UnitHeader, has_source: bool, has_hints: bool) -> u32 {
    let mut v = h.code_kind as u32;
    if h.strict {
        v |= flags::STRICT;
    }
    if let Some(ts) = h.typescript {
        v |= flags::TYPESCRIPT;
        if ts.use_define_for_class_fields {
            v |= flags::TS_USE_DEFINE_FOR_CLASS_FIELDS;
        }
        if ts.experimental_decorators {
            v |= flags::TS_EXPERIMENTAL_DECORATORS;
        }
        if ts.emit_decorator_metadata {
            v |= flags::TS_EMIT_DECORATOR_METADATA;
        }
    }
    if has_source {
        v |= flags::HAS_SOURCE;
    }
    if has_hints {
        v |= flags::HAS_HINTS;
    }
    v
}

/// The content hash of `bytes`, a serialized unit with a full header.
pub fn compute_content_hash(bytes: &[u8]) -> Digest {
    let mut h = Sha256::new();
    h.update(&bytes[..offsets::CONTENT_HASH]);
    h.update(&[0u8; 32]);
    h.update(&bytes[offsets::CONTENT_HASH + 32..offsets::BUILD_ID]);
    h.update(&[0u8; 16]);
    h.update(&bytes[offsets::BUILD_ID + 16..]);
    h.finish()
}

impl CompiledUnit {
    /// Serializes the unit in canonical form, content hash included.
    ///
    /// Panics if a count or size does not fit in u32. A unit that fails [`crate::verify()`] may
    /// serialize to bytes that do not load.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.to_bytes_for(&self.header.engine_build_id, true)
    }

    /// [`CompiledUnit::to_bytes`] of this unit with the engine build id `build_id`, and with no source
    /// inside if `source` is false: what a cache of units writes, without a copy of the unit.
    pub fn to_bytes_for(&self, build_id: &[u8; 16], source: bool) -> Vec<u8> {
        let source = self.source.as_deref().filter(|_| source);
        let sections: [Vec<u8>; SECTION_COUNT] = [
            write_strings(self),
            write_scopes(self),
            {
                let mut out = Vec::new();
                put_len(&mut out, self.functions.len());
                for f in &self.functions {
                    write_function(&mut out, f);
                }
                out
            },
            source.map_or(Vec::new(), |s| s.as_bytes().to_vec()),
            self.hints.clone().unwrap_or_default(),
            self.module_records.as_ref().map_or(Vec::new(), |m| {
                let mut out = Vec::new();
                write_module_records(&mut out, m);
                out
            }),
        ];
        let body_len: usize = sections.iter().map(Vec::len).sum();
        let total = u32::try_from(HEADER_SIZE + body_len).expect("unit larger than 4 GiB");
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&MAGIC);
        put_u32(&mut out, ABI_VERSION);
        put_u32(&mut out, HEADER_SIZE as u32);
        put_u32(&mut out, total);
        put_u32(
            &mut out,
            unit_flags(&self.header, source.is_some(), self.hints.is_some()),
        );
        out.push(HASH_SHA256);
        out.extend_from_slice(&[0; 7]);
        out.extend_from_slice(&[0; 32]); // content hash, filled below
        out.extend_from_slice(self.header.source_hash.get());
        out.extend_from_slice(build_id);
        put_u32(&mut out, self.header.source_len);
        put_u32(&mut out, 0);
        let mut at = HEADER_SIZE as u32;
        for s in &sections {
            put_u32(&mut out, at);
            put_len(&mut out, s.len());
            at += s.len() as u32;
        }
        debug_assert_eq!(out.len(), HEADER_SIZE);
        for s in &sections {
            out.extend_from_slice(s);
        }
        let hash = compute_content_hash(&out);
        out[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32].copy_from_slice(&hash);
        out
    }

    /// The content hash: SHA-256 of the canonical bytes with the hash and build-id fields
    /// zeroed. Equal for equal units on every target.
    pub fn content_hash(&self) -> Digest {
        let bytes = self.to_bytes();
        let mut h = [0u8; 32];
        h.copy_from_slice(&bytes[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32]);
        h
    }

    /// Reads, checks and verifies a serialized unit.
    pub fn from_bytes(bytes: &[u8]) -> Result<VerifiedUnit, LoadError> {
        let unit = decode_unit(bytes)?;
        verify(unit).map_err(LoadError::Verify)
    }
}

// ---- Reader ------------------------------------------------------------------------------

/// The header fields a loader needs before it trusts the unit (H35 S4 steps 1 and 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderPeek {
    /// Bytecode ABI version.
    pub abi_version: u32,
    /// Total unit size in bytes.
    pub total_size: u32,
    /// Engine build id.
    pub engine_build_id: [u8; 16],
    /// Source hash.
    pub source_hash: Digest,
    /// Stored content hash.
    pub content_hash: Digest,
}

fn le_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads the frozen prefix and the hash fields. Does not check the hash.
pub fn peek_header(bytes: &[u8]) -> Result<HeaderPeek, LoadError> {
    if bytes.len() < FROZEN_PREFIX_SIZE || bytes[..8] != MAGIC {
        return Err(LoadError::BadMagic);
    }
    let abi_version = le_u32(bytes, offsets::ABI_VERSION);
    let total_size = le_u32(bytes, offsets::TOTAL_SIZE);
    if abi_version != ABI_VERSION {
        return Err(LoadError::AbiMismatch { found: abi_version });
    }
    if le_u32(bytes, offsets::HEADER_SIZE) as usize != HEADER_SIZE || bytes.len() < HEADER_SIZE {
        return Err(LoadError::BadHeader("header size"));
    }
    let mut peek = HeaderPeek {
        abi_version,
        total_size,
        engine_build_id: [0; 16],
        source_hash: [0; 32],
        content_hash: [0; 32],
    };
    peek.engine_build_id
        .copy_from_slice(&bytes[offsets::BUILD_ID..offsets::BUILD_ID + 16]);
    peek.source_hash
        .copy_from_slice(&bytes[offsets::SOURCE_HASH..offsets::SOURCE_HASH + 32]);
    peek.content_hash
        .copy_from_slice(&bytes[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32]);
    Ok(peek)
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    section: Section,
}

impl<'a> Reader<'a> {
    fn err<T>(&self, what: &'static str) -> Result<T, LoadError> {
        Err(LoadError::Malformed {
            section: self.section,
            what,
        })
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], LoadError> {
        match self.at.checked_add(n) {
            Some(end) if end <= self.b.len() => {
                let s = &self.b[self.at..end];
                self.at = end;
                Ok(s)
            }
            _ => self.err("truncated"),
        }
    }

    fn u8(&mut self) -> Result<u8, LoadError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, LoadError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u64(&mut self) -> Result<u64, LoadError> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(u64::from_le_bytes(a))
    }

    fn opt(&mut self) -> Result<Option<u32>, LoadError> {
        let v = self.u32()?;
        Ok(v.checked_sub(1))
    }

    /// A count whose items take at least `min_item` bytes each: checked against the bytes
    /// left, so a corrupt count cannot make a huge allocation.
    fn count(&mut self, min_item: usize) -> Result<usize, LoadError> {
        let n = self.u32()? as usize;
        let left = self.b.len() - self.at;
        if n.checked_mul(min_item.max(1))
            .is_none_or(|need| need > left)
        {
            return self.err("count larger than the section");
        }
        Ok(n)
    }

    fn done(&self) -> Result<(), LoadError> {
        if self.at == self.b.len() {
            Ok(())
        } else {
            self.err("trailing bytes")
        }
    }
}

fn read_strings(r: &mut Reader<'_>) -> Result<KVec<UnitString>, LoadError> {
    let n = r.count(4)?;
    let mut out = Vec::with_capacity_in(n, Kept);
    for _ in 0..n {
        let head = r.u32()?;
        let len = (head >> 1) as usize;
        if head & 1 == 0 {
            out.push(UnitString::Latin1(r.take(len)?.into()));
        } else {
            let bytes = r.take(len.checked_mul(2).ok_or(LoadError::Malformed {
                section: Section::Strings,
                what: "length",
            })?)?;
            let units = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_le_bytes(c))
                .collect_kept();
            let s = UnitString::Utf16(units.into());
            if !s.is_canonical() {
                return r.err("UTF-16 string that fits Latin-1");
            }
            out.push(s);
        }
    }
    r.done()?;
    Ok(out)
}

fn read_scopes(r: &mut Reader<'_>) -> Result<KVec<Scope>, LoadError> {
    let n = r.count(10)?;
    let mut out = Vec::with_capacity_in(n, Kept);
    for _ in 0..n {
        let Some(kind) = ScopeKind::from_u8(r.u8()?) else {
            return r.err("scope kind");
        };
        let flags = ScopeFlags(r.u8()?);
        if !flags.is_defined() {
            return r.err("scope flags");
        }
        let outer = r.opt()?.map(ScopeId);
        let slots_n = r.count(5)?;
        let mut slots = Vec::with_capacity_in(slots_n, Kept);
        for _ in 0..slots_n {
            let name = StringId(r.u32()?);
            let Some(mode) = VariableMode::from_u8(r.u8()?) else {
                return r.err("variable mode");
            };
            slots.push(ScopeSlot { name, mode });
        }
        out.push(Scope {
            kind,
            flags,
            outer,
            slots,
        });
    }
    r.done()?;
    Ok(out)
}

fn read_constant(r: &mut Reader<'_>) -> Result<Constant, LoadError> {
    Ok(match r.u8()? {
        0 => match NumberBits::from_bits(r.u64()?) {
            Some(n) => Constant::Number(n),
            None => return r.err("non-canonical NaN"),
        },
        1 => Constant::String(StringId(r.u32()?)),
        2 => {
            let negative = match r.u8()? {
                0 => false,
                1 => true,
                _ => return r.err("BigInt sign"),
            };
            let n = r.count(8)?;
            let mut limbs = Vec::with_capacity(n);
            for _ in 0..n {
                limbs.push(r.u64()?);
            }
            let b = BigIntConst {
                negative,
                limbs: limbs.into(),
            };
            if !b.is_canonical() {
                return r.err("non-canonical BigInt");
            }
            Constant::BigInt(b)
        }
        3 => Constant::Function(FunctionId(r.u32()?)),
        4 => Constant::Scope(ScopeId(r.u32()?)),
        5 => {
            let n = r.count(4)?;
            let mut t = Vec::with_capacity_in(n, Kept);
            for _ in 0..n {
                t.push(r.u32()?);
            }
            Constant::JumpTable(t.into())
        }
        6 => {
            let n = r.count(4)?;
            let mut e = Vec::with_capacity_in(n, Kept);
            for _ in 0..n {
                e.push(r.opt()?.map(ConstIndex));
            }
            Constant::ArrayBoilerplate(e.into())
        }
        7 => {
            let n = r.count(8)?;
            let mut p = Vec::with_capacity_in(n, Kept);
            for _ in 0..n {
                let k = ConstIndex(r.u32()?);
                p.push((k, r.opt()?.map(ConstIndex)));
            }
            Constant::ObjectBoilerplate(p.into())
        }
        8 => {
            let n = r.count(8)?;
            let mut p = Vec::with_capacity_in(n, Kept);
            for _ in 0..n {
                let raw = StringId(r.u32()?);
                p.push((raw, r.opt()?.map(StringId)));
            }
            Constant::TemplateObject(p.into())
        }
        9 => match Oddball::from_u8(r.u8()?) {
            Some(o) => Constant::Oddball(o),
            None => return r.err("oddball value"),
        },
        _ => return r.err("constant tag"),
    })
}

/// Bytes of a function record without its variable parts.
const FUNCTION_FIXED_SIZE: usize = 2 + 8 * 4 + 5 * 4 + 2 * 4;

fn read_function(r: &mut Reader<'_>) -> Result<Function, LoadError> {
    let Some(kind) = FunctionKind::from_u8(r.u8()?) else {
        return r.err("function kind");
    };
    let flags = FunctionFlags(r.u8()?);
    if !flags.is_defined() {
        return r.err("function flags");
    }
    let name = r.opt()?.map(StringId);
    let parent = r.opt()?.map(FunctionId);
    let outer_scope = r.opt()?.map(ScopeId);
    let source_start = r.u32()?;
    let source_end = r.u32()?;
    let parameter_count = r.u32()?;
    let length = r.u32()?;
    let register_count = r.u32()?;
    let n = r.count(1)?;
    let bytecode = kvec_from(r.take(n)?);
    let n = r.count(2)?;
    let mut constants = Vec::with_capacity_in(n, Kept);
    for _ in 0..n {
        constants.push(read_constant(r)?);
    }
    let n = r.count(1)?;
    let slots = r.take(n)?;
    // The kinds are 0, 1, 2, ..: a good highest one makes each of them good.
    let last = slots.iter().fold(0, |last, &k| last.max(k));
    let Some(last) = FeedbackSlotKind::from_u8(last) else {
        return r.err("feedback slot kind");
    };
    let feedback_slots = slots
        .iter()
        .map(|&k| FeedbackSlotKind::from_u8(k).unwrap_or(last))
        .collect_kept();
    let n = r.count(17)?;
    let mut handlers = Vec::with_capacity_in(n, Kept);
    for _ in 0..n {
        let start = r.u32()?;
        let end = r.u32()?;
        let target = r.u32()?;
        let context = Register::from_operand(r.u32()? as i32);
        let Some(hk) = HandlerKind::from_u8(r.u8()?) else {
            return r.err("handler kind");
        };
        handlers.push(Handler {
            start,
            end,
            target,
            context,
            kind: hk,
        });
    }
    let n = r.count(1)?;
    let positions = match Positions::from_bytes(r.take(n)?) {
        Ok(p) => p,
        Err(_) => return r.err("position table"),
    };
    let mapped_scope = r.opt()?.map(ScopeId);
    let n = r.count(4)?;
    let mapped_parameters = match mapped_scope {
        None if n == 0 => None,
        None => return r.err("mapped parameters without a scope"),
        Some(_) if n == 0 => return r.err("empty mapped-parameter list"),
        Some(scope) => {
            let mut slots = Vec::with_capacity_in(n, Kept);
            for _ in 0..n {
                slots.push(r.opt()?);
            }
            Some(Box::new_in(MappedParameters { scope, slots }, Kept))
        }
    };
    Ok(Function {
        kind,
        flags,
        name,
        parent,
        outer_scope,
        source_start,
        source_end,
        parameter_count,
        length,
        register_count,
        bytecode,
        constants,
        feedback_slots,
        handlers,
        positions,
        mapped_parameters,
    })
}

fn read_module_records(r: &mut Reader<'_>) -> Result<Option<ModuleRecords>, LoadError> {
    if r.b.is_empty() {
        return Ok(None);
    }
    let flags = r.u8()?;
    if flags & !MODULE_HAS_TLA != 0 {
        return r.err("module flags");
    }
    let n = r.count(8)?;
    let mut requested_modules = Vec::with_capacity(n);
    for _ in 0..n {
        let specifier = StringId(r.u32()?);
        let m = r.count(8)?;
        let mut attributes = Vec::with_capacity(m);
        for _ in 0..m {
            let k = StringId(r.u32()?);
            attributes.push((k, StringId(r.u32()?)));
        }
        requested_modules.push(ModuleRequest {
            specifier,
            attributes,
        });
    }
    let n = r.count(16)?;
    let mut import_entries = Vec::with_capacity(n);
    for _ in 0..n {
        let module_request = r.u32()?;
        let import_name = match r.opt()? {
            None => ImportName::Namespace,
            Some(s) => ImportName::Name(StringId(s)),
        };
        let local_name = StringId(r.u32()?);
        let cell = r.u32()? as i32;
        import_entries.push(ImportEntry {
            module_request,
            import_name,
            local_name,
            cell,
        });
    }
    let n = r.count(12)?;
    let mut local_export_entries = Vec::with_capacity(n);
    for _ in 0..n {
        let export_name = StringId(r.u32()?);
        let local_name = StringId(r.u32()?);
        let cell = r.u32()? as i32;
        local_export_entries.push(LocalExportEntry {
            export_name,
            local_name,
            cell,
        });
    }
    let n = r.count(12)?;
    let mut indirect_export_entries = Vec::with_capacity(n);
    for _ in 0..n {
        let export_name = StringId(r.u32()?);
        let module_request = r.u32()?;
        let import_name = match r.opt()? {
            None => ExportImportName::All,
            Some(s) => ExportImportName::Name(StringId(s)),
        };
        indirect_export_entries.push(IndirectExportEntry {
            export_name,
            module_request,
            import_name,
        });
    }
    let n = r.count(4)?;
    let mut star_export_entries = Vec::with_capacity(n);
    for _ in 0..n {
        star_export_entries.push(r.u32()?);
    }
    r.done()?;
    Ok(Some(ModuleRecords {
        requested_modules,
        import_entries,
        local_export_entries,
        indirect_export_entries,
        star_export_entries,
        has_tla: flags & MODULE_HAS_TLA != 0,
    }))
}

/// Goes past one function, with no look at the values in it: `None` where the bytes end too early or
/// have an unknown constant. [`read_function`] ends at the same place, or finds an error.
fn skip_function(r: &mut Reader<'_>) -> Option<()> {
    fn fixed(r: &mut Reader<'_>, size: usize) -> Option<()> {
        r.take(size).ok().map(drop)
    }
    fn list(r: &mut Reader<'_>, item: usize) -> Option<()> {
        let n = r.count(item).ok()?;
        fixed(r, n * item)
    }
    fixed(r, 2 + 8 * 4)?;
    list(r, 1)?; // the bytecode
    for _ in 0..r.count(2).ok()? {
        match r.u8().ok()? {
            0 => fixed(r, 8)?,
            1 | 3 | 4 => fixed(r, 4)?,
            2 => {
                fixed(r, 1)?;
                list(r, 8)?;
            }
            5 | 6 => list(r, 4)?,
            7 | 8 => list(r, 8)?,
            9 => fixed(r, 1)?,
            _ => return None,
        }
    }
    list(r, 1)?; // the feedback slots
    list(r, 17)?; // the handlers
    list(r, 1)?; // the positions
    fixed(r, 4)?;
    list(r, 4) // the mapped parameters
}

/// A place for a function that is not read yet.
fn no_function() -> Function {
    Function {
        kind: FunctionKind::Normal,
        flags: FunctionFlags::default(),
        name: None,
        parent: None,
        outer_scope: None,
        source_start: 0,
        source_end: 0,
        parameter_count: 0,
        length: 0,
        register_count: 0,
        bytecode: kvec(),
        constants: kvec(),
        feedback_slots: kvec(),
        handlers: kvec(),
        positions: Positions::default(),
        mapped_parameters: None,
    }
}

/// The bytes of a functions section that are worth one more thread: about 0.3 ms of
/// [`read_function`].
const FUNCTION_BYTES_PER_THREAD: usize = 128 << 10;
/// The functions that a thread takes at a time.
const FUNCTIONS_AT_A_TIME: usize = 64;

/// [`read_functions`] on more than one thread; `None`: one thread reads them, since the section is
/// small or has an error, which that thread then finds as before.
///
/// ```text
///  the section   | n | function 0 .. 63 | 64 .. 127 | 128 .. 191 | ..
///  this thread   goes past them ─► the start of each part ─► a place for each function
///  each thread   the next part ─► its functions into their places ─► the next part ..
/// ```
fn read_functions_together(r: &Reader<'_>) -> Option<KVec<Function>> {
    let more = (r.b.len() / FUNCTION_BYTES_PER_THREAD).min(MORE_THREADS);
    let mut at = Reader { ..*r };
    let n = at.count(FUNCTION_FIXED_SIZE).ok()?;
    if more == 0 || n <= FUNCTIONS_AT_A_TIME {
        return None;
    }
    let mut starts = Vec::with_capacity(n / FUNCTIONS_AT_A_TIME + 2);
    for i in 0..n {
        if i % FUNCTIONS_AT_A_TIME == 0 {
            starts.push(at.at);
        }
        skip_function(&mut at)?;
    }
    starts.push(at.at);
    at.done().ok()?;
    let mut out = Vec::with_capacity_in(n, Kept);
    out.resize_with(n, no_function);
    let parts = out.chunks_mut(FUNCTIONS_AT_A_TIME).zip(starts.windows(2));
    let parts = Mutex::new(parts);
    let good = share(more, || {
        loop {
            // The lock is held for the next part only, and that does not panic.
            let part = parts.lock().ok()?.next();
            let Some((places, ends)) = part else {
                return Some(());
            };
            let mut r = Reader { at: ends[0], ..*r };
            for place in places {
                *place = read_function(&mut r).ok()?;
            }
            (r.at == ends[1]).then_some(())?;
        }
    });
    good.into_iter().collect::<Option<Vec<()>>>()?;
    Some(out)
}

fn read_functions(r: &mut Reader<'_>) -> Result<KVec<Function>, LoadError> {
    match read_functions_together(r) {
        Some(functions) => Ok(functions),
        None => read_functions_alone(r),
    }
}

/// [`read_functions`] on this thread.
fn read_functions_alone(r: &mut Reader<'_>) -> Result<KVec<Function>, LoadError> {
    let n = r.count(FUNCTION_FIXED_SIZE)?;
    let mut out = Vec::with_capacity_in(n, Kept);
    for _ in 0..n {
        out.push(read_function(r)?);
    }
    r.done()?;
    Ok(out)
}

/// Reads a serialized unit and checks its header, hash and structure. Does not run the
/// verifier: use [`CompiledUnit::from_bytes`] for that.
///
/// A big unit is hashed on a second thread while this one reads it; the answer is that of the steps in
/// their order: a wrong hash comes before every error behind it.
pub fn decode_unit(bytes: &[u8]) -> Result<CompiledUnit, LoadError> {
    // Step 1: the frozen prefix and the header layout.
    let peek = peek_header(bytes)?;
    if peek.total_size as usize != bytes.len() {
        return Err(LoadError::BadHeader("total size"));
    }
    if bytes[offsets::HASH_ALGORITHM] != HASH_SHA256 {
        return Err(LoadError::BadHeader("hash algorithm"));
    }
    if bytes[offsets::RESERVED0..offsets::CONTENT_HASH]
        .iter()
        .any(|&b| b != 0)
        || le_u32(bytes, offsets::RESERVED1) != 0
    {
        return Err(LoadError::BadHeader("reserved bytes"));
    }
    let mut ranges = [(0usize, 0usize); SECTION_COUNT];
    let mut at = HEADER_SIZE;
    for (i, range) in ranges.iter_mut().enumerate() {
        let off = le_u32(bytes, offsets::SECTIONS + 8 * i) as usize;
        let len = le_u32(bytes, offsets::SECTIONS + 8 * i + 4) as usize;
        if off != at || off.checked_add(len).is_none_or(|end| end > bytes.len()) {
            return Err(LoadError::BadHeader("section table"));
        }
        *range = (off, off + len);
        at = off + len;
    }
    if at != bytes.len() {
        return Err(LoadError::BadHeader("section table"));
    }
    // Step 2: the content hash.
    let good = || compute_content_hash(bytes) == peek.content_hash;
    beside(bytes.len() >= HASH_BESIDE, good, || {
        read_sections(bytes, &peek, &ranges)
    })
    .unwrap_or(Err(LoadError::HashMismatch))
}

/// The header fields and the sections at `ranges`.
fn read_sections(
    bytes: &[u8],
    peek: &HeaderPeek,
    ranges: &[(usize, usize); SECTION_COUNT],
) -> Result<CompiledUnit, LoadError> {
    let fl = le_u32(bytes, offsets::FLAGS);
    if fl & !flags::DEFINED != 0 {
        return Err(LoadError::BadHeader("unit flags"));
    }
    let code_kind = CodeKind::from_u8((fl & flags::CODE_KIND_MASK) as u8)
        .ok_or(LoadError::BadHeader("code kind"))?;
    let strict = fl & flags::STRICT != 0;
    let typescript = if fl & flags::TYPESCRIPT != 0 {
        Some(TsFlags {
            use_define_for_class_fields: fl & flags::TS_USE_DEFINE_FOR_CLASS_FIELDS != 0,
            experimental_decorators: fl & flags::TS_EXPERIMENTAL_DECORATORS != 0,
            emit_decorator_metadata: fl & flags::TS_EMIT_DECORATOR_METADATA != 0,
        })
    } else {
        if fl
            & (flags::TS_USE_DEFINE_FOR_CLASS_FIELDS
                | flags::TS_EXPERIMENTAL_DECORATORS
                | flags::TS_EMIT_DECORATOR_METADATA)
            != 0
        {
            return Err(LoadError::BadHeader("TS flags on a JavaScript unit"));
        }
        None
    };
    let header = UnitHeader {
        code_kind,
        strict,
        typescript,
        engine_build_id: peek.engine_build_id,
        source_hash: peek.source_hash.into(),
        source_len: le_u32(bytes, offsets::SOURCE_LEN),
    };
    let section = |i: usize, s: Section| Reader {
        b: &bytes[ranges[i].0..ranges[i].1],
        at: 0,
        section: s,
    };
    let strings = read_strings(&mut section(0, Section::Strings))?;
    let scopes = read_scopes(&mut section(1, Section::Scopes))?;
    let functions = read_functions(&mut section(2, Section::Functions))?;
    let source_bytes = &bytes[ranges[3].0..ranges[3].1];
    let source = if fl & flags::HAS_SOURCE != 0 {
        let text = core::str::from_utf8(source_bytes).map_err(|_| LoadError::Malformed {
            section: Section::Source,
            what: "invalid UTF-8",
        })?;
        if text.len() != header.source_len as usize || sha256(text.as_bytes()) != header.source_hash
        {
            return Err(LoadError::SourceMismatch);
        }
        Some(text.into())
    } else {
        if !source_bytes.is_empty() {
            return Err(LoadError::Malformed {
                section: Section::Source,
                what: "bytes without the HAS_SOURCE flag",
            });
        }
        None
    };
    let hint_bytes = &bytes[ranges[4].0..ranges[4].1];
    let hints = if fl & flags::HAS_HINTS != 0 {
        Some(hint_bytes.to_vec())
    } else {
        if !hint_bytes.is_empty() {
            return Err(LoadError::Malformed {
                section: Section::Hints,
                what: "bytes without the HAS_HINTS flag",
            });
        }
        None
    };
    let module_records = read_module_records(&mut section(5, Section::ModuleRecords))?;
    Ok(CompiledUnit {
        header,
        strings,
        scopes,
        functions,
        source,
        hints,
        module_records,
        places: kvec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unit::PositionEntry;

    /// A functions section with `count` functions that have each kind of part, and the functions.
    fn section(count: usize) -> (Vec<u8>, KVec<Function>) {
        let function = |i: usize| {
            let id = i as u32;
            let some = |n: usize| (!i.is_multiple_of(n)).then_some(id);
            let constants = [
                Constant::Number(NumberBits::from_f64(i as f64 / 3.0)),
                Constant::String(StringId(id)),
                Constant::BigInt(BigIntConst {
                    negative: i.is_multiple_of(2),
                    limbs: vec![1; i % 3 + 1].into(),
                }),
                Constant::Function(FunctionId(id)),
                Constant::Scope(ScopeId(id)),
                Constant::JumpTable(kvec_from(&vec![id; i % 5]).into()),
                Constant::ArrayBoilerplate(kvec_from(&vec![some(2).map(ConstIndex); i % 4]).into()),
                Constant::ObjectBoilerplate(
                    kvec_from(&[(ConstIndex(3), some(3).map(ConstIndex)); 2]).into(),
                ),
                Constant::TemplateObject(
                    kvec_from(&vec![(StringId(1), some(2).map(StringId)); i % 3]).into(),
                ),
                Constant::Oddball(Oddball::Null),
            ];
            let entry = |k: usize| PositionEntry {
                bytecode_offset: (k * (i + 1)) as u32,
                source_offset: id * 7 % 1_000 + k as u32,
                is_statement: k.is_multiple_of(2),
            };
            Function {
                name: some(4).map(StringId),
                parent: some(5).map(FunctionId),
                source_start: id,
                source_end: id + 9,
                register_count: 3,
                bytecode: kvec_from(&vec![id as u8; i % 300]),
                constants: constants
                    .into_iter()
                    .cycle()
                    .skip(i % 10)
                    .take(i % 25)
                    .collect_kept(),
                feedback_slots: kvec_from(&vec![FeedbackSlotKind::LoadNamed; i % 11]),
                handlers: kvec_from(&vec![
                    Handler {
                        start: 1,
                        end: 2,
                        target: id,
                        context: Register::from_operand(1),
                        kind: HandlerKind::Caught,
                    };
                    i % 3
                ]),
                positions: (0..i % 40).map(entry).collect(),
                mapped_parameters: i.is_multiple_of(7).then(|| {
                    let slots = kvec_from(&vec![some(2); i % 4 + 1]);
                    let scope = ScopeId(id);
                    Box::new_in(MappedParameters { scope, slots }, Kept)
                }),
                ..no_function()
            }
        };
        let functions = (0..count).map(function).collect_kept();
        let mut bytes = Vec::new();
        put_len(&mut bytes, count);
        functions.iter().for_each(|f| write_function(&mut bytes, f));
        (bytes, functions)
    }

    fn reader(b: &[u8]) -> Reader<'_> {
        let section = Section::Functions;
        Reader { b, at: 0, section }
    }

    #[test]
    fn a_big_section_is_read_as_by_one_thread() {
        let (bytes, functions) = section(3_000);
        assert!(bytes.len() > MORE_THREADS * FUNCTION_BYTES_PER_THREAD);
        assert_eq!(read_functions_together(&reader(&bytes)), Some(functions));
        // A small one, and one with few functions, have one thread.
        for (count, more) in [(FUNCTIONS_AT_A_TIME, 200_000), (300, 0), (0, 0)] {
            let (mut bytes, functions) = section(count);
            assert_eq!(read_functions(&mut reader(&bytes)), Ok(functions));
            assert_eq!(read_functions_together(&reader(&bytes)), None);
            bytes.resize(bytes.len() + more, 0);
            assert_eq!(read_functions_together(&reader(&bytes)), None);
        }
    }

    /// Bytes with an error: the functions or the error of one thread.
    #[test]
    fn a_damaged_big_section_is_read_as_by_one_thread() {
        let (good, _) = section(1_600);
        assert!(good.len() > FUNCTION_BYTES_PER_THREAD);
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize % below
        };
        let (mut read, mut refused) = (0, 0);
        for round in 0..300 {
            let mut bad = good.clone();
            match round % 3 {
                0 => bad.truncate(random(good.len()).max(4)),
                1 => bad.push(0),
                _ => {}
            }
            for _ in 0..round % 4 {
                let at = random(bad.len());
                bad[at] = random(256) as u8;
            }
            let alone = read_functions_alone(&mut reader(&bad));
            if let Some(functions) = read_functions_together(&reader(&bad)) {
                assert_eq!(alone.as_ref(), Ok(&functions));
            }
            assert_eq!(read_functions(&mut reader(&bad)), alone);
            *if alone.is_ok() {
                &mut read
            } else {
                &mut refused
            } += 1;
        }
        assert!(read > 40 && refused > 100, "{read} {refused}");
    }
}
