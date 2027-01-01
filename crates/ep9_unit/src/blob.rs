//! The unit writer (A1 half of route EP9C-WRITER-CALL; docs/plan/notes/a1-design.md section
//! 4.3). Feature `aot` only (H27; never in the `ep9` graph: `.github/scripts/dep-guards.sh`
//! check 10).
//!
//! ```text
//!  write_container(header, named sections, extension sections)
//!    the refusals of check (a header or a table that check refuses is never written)
//!    header v4 | section table | sections in kind order (the named kinds, then the extensions),
//!    each at its aligned offset, zero padding | content hash (SHA-256, the hash field and the
//!    signature section as zero)
//!  write_unit(unit, source, host)  (A1: ep9c build --bytecode)
//!    bytecode section = the CompiledUnit with no source and the host's build id
//!                       (TypeScript: with its own text in it, if that is not the source text)
//!    source section   = the source text
//!    header           = a1_header(host, the unit's goal, strict and TS flags)
//!  write_unit_with(unit, source, host, native part)  (A3: ep9c::native)
//!    the same, and text | rodata (the function table) | unwind
//! ```
//!
//! `tests/common/mod.rs` keeps its own encoder: it is the tests' oracle, and `tests/blob.rs`
//! (`writer_equals_the_test_encoder`) compares the two. Baseline unit code has
//! no RW template: its data register holds the FEEDBACK cell of the function (`ep9_vm`, `unit_hot.rs`).

use core::fmt;

use ep9_bytecode::sha256::sha256;
use ep9_bytecode::{CodeKind, CompiledUnit};

use crate::cache::{
    MAX_UNIT_LEN, entry_unit_bytes, stored_unit_bytes, unit_size_bound, unit_source_flags,
};
use crate::check::content_hash;
use crate::codes::SectionKind;
use crate::functions::Entry;
use crate::header::{
    EXTENSION_ALIGN_LOG2, EXTENSION_KIND_MIN, ExtensionEntry, MAX_SECTIONS, MIN_SECTIONS,
    SECTION_ENTRY_SIZE, SECTION_TABLE_OFFSET, SectionEntry, TableEntry, UnitHeader, header_flags,
    offsets, source_flags_valid,
};
use crate::host::HostInfo;

/// Why the writer refused its input (each one is a container that `check` refuses, or one that
/// the A1 writer does not make).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// An undefined header flag bit.
    HeaderFlags(u8),
    /// Source flags that `check` refuses.
    SourceFlags(u32),
    /// Fewer than [`MIN_SECTIONS`] or more than [`MAX_SECTIONS`] sections.
    SectionCount(usize),
    /// A named kind given twice.
    Duplicate(SectionKind),
    /// An extension kind given twice.
    DuplicateExtension(u32),
    /// A required section (bytecode, source) is missing.
    Missing(SectionKind),
    /// A reserved kind (deps, snapshot binding): named, not built.
    Reserved(SectionKind),
    /// The signed header flag and the signature section disagree.
    Signature,
    /// An extension kind below [`EXTENSION_KIND_MIN`].
    ExtensionKind(u32),
    /// An extension alignment outside [`EXTENSION_ALIGN_LOG2`].
    ExtensionAlign(u8),
    /// A unit or a source over the size limits.
    TooLarge,
    /// The unit and the source do not agree (what differs).
    Disagree(&'static str),
    /// An eval unit (row I9: eval code is never in a unit).
    EvalCode,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeaderFlags(b) => write!(f, "undefined header flags {b:#x}"),
            Self::SourceFlags(v) => write!(f, "invalid source flags {v:#x}"),
            Self::SectionCount(n) => write!(f, "{n} sections"),
            Self::Duplicate(k) => write!(f, "two {} sections", k.name()),
            Self::DuplicateExtension(k) => write!(f, "two extension sections of kind {k:#x}"),
            Self::Missing(k) => write!(f, "no {} section", k.name()),
            Self::Reserved(k) => write!(f, "the {} section is reserved", k.name()),
            Self::Signature => f.write_str("signed flag and signature section disagree"),
            Self::ExtensionKind(k) => write!(f, "extension kind {k:#x} is below 0x100"),
            Self::ExtensionAlign(a) => write!(f, "extension alignment 2^{a}"),
            Self::TooLarge => f.write_str("the unit is too large"),
            Self::Disagree(what) => write!(f, "the unit and its source do not agree: {what}"),
            Self::EvalCode => f.write_str("eval code is never in a bytecode unit"),
        }
    }
}

impl std::error::Error for WriteError {}

/// The header of an A1 unit (a1-design.md 4.3): this build's id, versions and code keys
/// (`root_shapes`, `codegen_flags`), this target, `source_flags`; no native part, so
/// `cpu_required`, `runtime_table_len` and `unit_data_slot` are 0 (a unit with no RW template
/// claims no slot). The size fields and the hash are the writer's.
pub fn a1_header(host: &HostInfo, source_flags: u32) -> UnitHeader {
    UnitHeader {
        total_size: 0,
        section_count: 0,
        header_flags: 0,
        content_hash: [0; 32],
        engine_build_id: host.engine_build_id,
        versions: host.versions,
        target_arch: host.target_arch,
        target_abi: host.target_abi,
        heap_page_log2: host.heap_page_log2,
        source_flags,
        cpu_required: 0,
        compat_flags: 0,
        incompat_flags: 0,
        runtime_table_len: 0,
        unit_data_slot: 0,
        root_shapes: host.root_shapes,
        codegen_flags: host.codegen_flags,
    }
}

/// Writes a container: `header` (its `total_size`, `section_count` and `content_hash` are
/// computed), the named `sections` and the `extensions` (their offsets and sizes are
/// computed), in canonical order and layout.
pub fn write_container(
    header: &UnitHeader,
    sections: &[(SectionKind, &[u8])],
    extensions: &[(ExtensionEntry, &[u8])],
) -> Result<Vec<u8>, WriteError> {
    if header.header_flags & !header_flags::DEFINED != 0 {
        return Err(WriteError::HeaderFlags(header.header_flags));
    }
    if !source_flags_valid(header.source_flags) {
        return Err(WriteError::SourceFlags(header.source_flags));
    }
    let count = sections.len() + extensions.len();
    if !(MIN_SECTIONS as usize..=MAX_SECTIONS as usize).contains(&count) {
        return Err(WriteError::SectionCount(count));
    }
    let mut named: Vec<(SectionKind, &[u8])> = sections.to_vec();
    named.sort_by_key(|(k, _)| *k);
    if let Some(w) = named.windows(2).find(|w| w[0].0 == w[1].0) {
        return Err(WriteError::Duplicate(w[0].0));
    }
    for k in SectionKind::ALL {
        let present = named.iter().any(|(n, _)| *n == k);
        if k.required() && !present {
            return Err(WriteError::Missing(k));
        }
        if k.reserved() && present {
            return Err(WriteError::Reserved(k));
        }
    }
    let signed = header.header_flags & header_flags::SIGNED != 0;
    if signed != named.iter().any(|(k, _)| *k == SectionKind::Signature) {
        return Err(WriteError::Signature);
    }
    let mut ext: Vec<(ExtensionEntry, &[u8])> = extensions.to_vec();
    ext.sort_by_key(|(e, _)| e.kind);
    if let Some(w) = ext.windows(2).find(|w| w[0].0.kind == w[1].0.kind) {
        return Err(WriteError::DuplicateExtension(w[0].0.kind));
    }
    if let Some((e, _)) = ext.iter().find(|(e, _)| e.kind < EXTENSION_KIND_MIN) {
        return Err(WriteError::ExtensionKind(e.kind));
    }
    if let Some((e, _)) = ext
        .iter()
        .find(|(e, _)| !EXTENSION_ALIGN_LOG2.contains(&e.align_log2))
    {
        return Err(WriteError::ExtensionAlign(e.align_log2));
    }

    // Layout: the table, then each section at the aligned end of the one before.
    let all: Vec<(TableEntry, &[u8])> = named
        .iter()
        .map(|&(kind, d)| {
            let e = SectionEntry {
                kind,
                offset: 0,
                size: 0,
            };
            (TableEntry::Named(e), d)
        })
        .chain(ext.iter().map(|&(e, d)| (TableEntry::Extension(e), d)))
        .collect();
    let mut end = SECTION_TABLE_OFFSET + all.len() * SECTION_ENTRY_SIZE;
    let mut placed = Vec::with_capacity(all.len());
    let mut signature = None;
    for (entry, data) in &all {
        let start = end.next_multiple_of(1usize << entry.align_log2());
        let (offset, size) = (start as u64, data.len() as u64);
        placed.push((
            match *entry {
                TableEntry::Named(e) => TableEntry::Named(SectionEntry { offset, size, ..e }),
                TableEntry::Extension(e) => {
                    TableEntry::Extension(ExtensionEntry { offset, size, ..e })
                }
            },
            start,
            *data,
        ));
        if entry.kind() == SectionKind::Signature as u32 {
            signature = Some(start..start + data.len());
        }
        end = start.checked_add(data.len()).ok_or(WriteError::TooLarge)?;
    }
    let mut h = *header;
    h.total_size = end as u64;
    h.section_count = all.len() as u32;
    h.content_hash = [0; 32];
    let mut out = Vec::with_capacity(end);
    out.extend_from_slice(&h.encode());
    for (e, _, _) in &placed {
        out.extend_from_slice(&e.encode());
    }
    for (_, start, data) in &placed {
        out.resize(*start, 0);
        out.extend_from_slice(data);
    }
    debug_assert_eq!(out.len(), end);
    let hash = content_hash(&out, signature);
    out[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32].copy_from_slice(&hash);
    Ok(out)
}

/// The bytecode unit of `unit`, compiled from `source` (a1-design.md 4.3): a `bytecode`
/// section (the unit with no source inside and `host`'s build id) and a `source` section,
/// under [`a1_header`]. Refuses an eval unit, a unit whose source length, source hash or
/// embedded source is not `source`, and a unit over the size limit.
///
/// A TypeScript unit has two texts of one length: `source`, the file, which the source section holds
/// (a loader compares it with the file; another engine build compiles it), and the text without the
/// types (`compile_typescript`), whose hash the unit has. The second one is in the unit when the two
/// differ, as in an entry of the code cache.
pub fn write_unit(
    unit: &CompiledUnit,
    source: &str,
    host: &HostInfo,
) -> Result<Vec<u8>, WriteError> {
    write_unit_with(unit, source, host, None)
}

/// The native part of a unit: what `ep9c::native::native_part` makes (A3).
#[derive(Clone, Copy, Debug)]
pub struct NativeSections<'a> {
    /// The text of every function ([`crate::functions::TEXT_PIECE`]).
    pub text: &'a [u8],
    /// The function table, by function index. A function with no native code has no entry.
    pub functions: &'a [Entry],
    /// What stands behind the function table in rodata: the deopt tables that `Variant::meta` names. That
    /// offset counts from the start of rodata ([`crate::functions::encode`] gives the length of the table).
    pub deopt: &'a [u8],
    /// The unwind data in the form of the target (`ep9_vm`, `unit_loader.rs`), by place in the text.
    pub unwind: &'a [u8],
}

/// [`write_unit`], with the native part `native`: `text`, `rodata` (the function table) and `unwind`
/// sections, and the RuntimeTable length and the CPU bits that the code needs in the header. An empty
/// text gives a bytecode unit.
pub fn write_unit_with(
    unit: &CompiledUnit,
    source: &str,
    host: &HostInfo,
    native: Option<NativeSections<'_>>,
) -> Result<Vec<u8>, WriteError> {
    if unit.header.code_kind == CodeKind::Eval {
        return Err(WriteError::EvalCode);
    }
    if unit.header.source_len as usize != source.len() {
        return Err(WriteError::Disagree("source length"));
    }
    let own = unit.source.as_deref().filter(|s| *s != source);
    if own.is_some() && unit.header.typescript.is_none() {
        return Err(WriteError::Disagree("a second source copy"));
    }
    let text = own.unwrap_or(source);
    if unit.header.source_hash != sha256(text.as_bytes()) {
        return Err(WriteError::Disagree("source hash"));
    }
    let native = native.filter(|n| !n.text.is_empty());
    let more = native.map_or(0, |n| n.text.len() + n.unwind.len()) + own.map_or(0, str::len);
    if unit_size_bound(unit).saturating_add(more as u64) > MAX_UNIT_LEN {
        return Err(WriteError::TooLarge);
    }
    let code = match own {
        Some(_) => entry_unit_bytes(unit, &host.engine_build_id),
        None => stored_unit_bytes(unit, &host.engine_build_id),
    };
    let mut header = a1_header(host, unit_source_flags(&unit.header));
    let mut sections = vec![
        (SectionKind::Bytecode, &code[..]),
        (SectionKind::Source, source.as_bytes()),
    ];
    let table;
    if let Some(n) = native {
        header.runtime_table_len = host.runtime_table_len;
        let variants = n.functions.iter().flat_map(|e| &e.variants);
        header.cpu_required = variants.fold(0, |bits, v| bits | v.cpu_required);
        table = [&crate::functions::encode(n.functions)[..], n.deopt].concat();
        sections.push((SectionKind::Text, n.text));
        sections.push((SectionKind::Rodata, &table));
        sections.push((SectionKind::Unwind, n.unwind));
    }
    write_container(&header, &sections, &[])
}
