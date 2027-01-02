//! The function table (H35 S2: the start of the `rodata` section; doc 13 C-17): one entry per
//! function that the unit lists, each with its native variants. An entry may have no variant:
//! the function then runs its bytecode. Optimized code has more than one: the whole function, and one for each of
//! its loops ([`tag::IN_LOOP`]). `select()` (doc 13 3.2) picks among the variants that
//! the isolate accepts; the loader skips one whose lowering is not accepted, whose CPU bits the
//! host lacks or whose fuse already popped, and counts the skip by reason (doc 13 5.1).
//!
//! ```text
//!  table    := magic "EPFT", u32 version (1), u32 entries, u32 variants, entry*, variant*, loops*
//!  entry    := 32 B   0 function u32 (the CompiledUnit function index; strictly ascending)
//!                     4 first_variant u32 (the variants of the entries before it)
//!                     8 variant_count u16   10 flags u16 = 0   12 reserved u32 = 0
//!                    16 digest [16] (the function digest that REBASE keys on, C-21)
//!  variant  := 48 B   0 kind u8 (3 aot-baseline, 4 aot-opt: the dispatch slot kind)
//!                     1 lowering u8 (1 hybrid, 2 jitless; 0 jit and 3+ are skipped, doc 13 1.4)
//!                     2 tag u8 (the writer's variant tag: [`tag`])
//!                     3 flags u8 = 0
//!                     4 entry u32, 8 text_len u32 (the code in the text section)
//!                    12 meta u32, 16 meta_len u32 (its H29 format-1 table in rodata;
//!                       meta = NO_META: no deopt point)
//!                    20 fuse_refs u32 (rodata offset of fuse_count u32 fuse ids; 0 with no fuse id)
//!                    24 fuse_count u16
//!                    26 reserved u16 = 0   28 osr u32 (rodata offset of its loops; 0: none)
//!                    32 cpu_required u64 (H35-Q5 bits)   40 resume u32 = 0 (resume map: later)
//!                    44 links u32 (rodata offset of its links; 0: none)
//!  loops    := u32 length in words, loop*   (the loop headers where a frame of the interpreter can go
//!                       on in the code, strictly ascending; in the order of the variants, no gap; the links of
//!                       a variant follow its loops)
//!  loop     := u32 bytecode offset of the header, u32 offset in the code of the function,
//!              u32 needs (bit 31: the receiver is a cell; bits 0 to 15: the count of contexts),
//!              context*
//!  links    := u32 length in words, u32 word*   (what the links of optimized code are: `ep9_vm`,
//!              `unit_links.rs`, which reads the words)
//!  context  := i32 register operand of the first one (i32::MIN: the current context of the frame),
//!              u32 hops out from there, u32 slots that it has at least
//! ```
//!
//! Every field is an offset, a size, an index or a code, never an address (H12, zero text
//! relocations). The form is canonical: one table has one encoding.

use crate::header::{le_u32, le_u64};

/// The magic of a function table.
pub const FT_MAGIC: [u8; 4] = *b"EPFT";
/// The function-table form version (inside container version 4; the same since version 2).
pub const FT_VERSION: u32 = 1;
/// The table header: magic, version, entry count, variant count.
pub const FT_HEADER_SIZE: usize = 16;
/// One entry.
pub const FT_ENTRY_SIZE: usize = 32;
/// One variant.
pub const FT_VARIANT_SIZE: usize = 48;
/// `meta` of a variant with no deopt metadata.
pub const NO_META: u32 = u32::MAX;

/// The kind of a variant: the dispatch slot kind its loader installs (H14; doc 13 3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VariantKind {
    /// `DispatchKind::AotBaseline` (3).
    AotBaseline,
    /// `DispatchKind::AotOpt` (4).
    AotOpt,
}

impl VariantKind {
    /// The slot kind byte.
    pub const fn code(self) -> u8 {
        match self {
            Self::AotBaseline => 3,
            Self::AotOpt => 4,
        }
    }

    /// The kind of slot kind byte `c`.
    pub const fn from_code(c: u8) -> Option<VariantKind> {
        match c {
            3 => Some(Self::AotBaseline),
            4 => Some(Self::AotOpt),
            _ => None,
        }
    }
}

/// The lowering class byte of a code object (doc 13 1.4; the H32 list, append-only).
pub mod lowering {
    /// In-memory JIT code: never stored in a unit, so a unit variant with it is skipped.
    pub const JIT: u8 = 0;
    /// Hybrid units: DEOPT, then re-tier (the H32 hybrid column).
    pub const HYBRID: u8 = 1;
    /// Jitless units: SLOWPATH, budget, PIN (the H32 jitless column).
    pub const JITLESS: u8 = 2;
}

/// The bits of [`Variant::tag`]. The loader (`ep9_vm`, `unit_hot.rs`) reads them; an unknown bit changes nothing.
pub mod tag {
    /// The code is form T of H38 (the T0 handler ABI); else form N (the `NativeEntry` ABI).
    pub const THREADED: u8 = 1;
    /// The function has a loop: its first call already gets the native code.
    pub const LOOP: u8 = 2;
    /// The code is for a frame that is in a loop already: it starts at the loop of its one
    /// [`LoopEntry`](super::LoopEntry), and no call enters it.
    pub const IN_LOOP: u8 = 4;
}

/// The size of a piece of the text of a unit: the loader maps a piece at the first use of a function
/// in it. The writer lets no function cross the end of a piece, but one that is larger than a piece,
/// which has its piece alone; the next function then starts at a piece after it. What the functions of a
/// piece share is at its start.
pub const TEXT_PIECE: usize = 1 << 16;

/// A loop header where a frame of the interpreter can go on in the code of a function. The registers of the
/// frame are where the code has them, so nothing moves; the code takes only what is here for true.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct LoopEntry {
    /// The bytecode offset of the header.
    pub off: u32,
    /// The offset of the entry in the code of the function (a resume marker, `ep9_baseline`).
    pub at: u32,
    /// The receiver of the frame is a cell.
    pub receiver: bool,
    /// These contexts are there.
    pub contexts: Vec<LoopContext>,
}

/// A context that a [`LoopEntry`] needs, and each context on the way to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LoopContext {
    /// The register operand of the first context; `None`: the current one of the frame.
    pub from: Option<i32>,
    /// The hops out from there.
    pub depth: u32,
    /// The slots that it has at least.
    pub slots: u32,
}

/// The bit of the needs word of a loop: the receiver is a cell.
const LOOP_RECEIVER: u32 = 1 << 31;
/// The bits of the needs word that count the contexts.
const LOOP_CONTEXTS: u32 = 0xFFFF;

/// The words of `loops` (module doc `loop*`): the form in which the loader keeps them too.
pub fn loop_words(loops: &[LoopEntry]) -> Vec<u32> {
    let mut w = Vec::new();
    for l in loops {
        let receiver = if l.receiver { LOOP_RECEIVER } else { 0 };
        debug_assert!(l.contexts.len() <= LOOP_CONTEXTS as usize);
        w.extend([l.off, l.at, receiver | l.contexts.len() as u32]);
        for c in &l.contexts {
            w.extend([c.from.unwrap_or(i32::MIN) as u32, c.depth, c.slots]);
        }
    }
    w
}

/// The loops of the words `w`, for a code of `text_len` bytes; `None` for words that [`loop_words`] does not
/// make.
fn loops_of(w: &[u32], text_len: u32) -> Option<Vec<LoopEntry>> {
    let mut out: Vec<LoopEntry> = Vec::new();
    let mut words = w.iter().copied();
    while let Some(off) = words.next() {
        let (at, needs) = (words.next()?, words.next()?);
        let ascends = out.last().is_none_or(|p| p.off < off);
        if !ascends || at >= text_len || needs & !(LOOP_RECEIVER | LOOP_CONTEXTS) != 0 {
            return None;
        }
        let mut contexts = Vec::new();
        for _ in 0..needs & LOOP_CONTEXTS {
            let from = words.next()? as i32;
            contexts.push(LoopContext {
                from: (from != i32::MIN).then_some(from),
                depth: words.next()?,
                slots: words.next()?,
            });
        }
        out.push(LoopEntry {
            off,
            at,
            receiver: needs & LOOP_RECEIVER != 0,
            contexts,
        });
    }
    Some(out)
}

/// One native variant of a function.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Variant {
    /// The slot kind.
    pub kind: VariantKind,
    /// The lowering class ([`lowering`]); a value the loader does not accept is a skip, not
    /// an error.
    pub lowering: u8,
    /// The writer's variant tag.
    pub tag: u8,
    /// Offset of the code in the text section.
    pub entry: u32,
    /// Length of the code.
    pub text_len: u32,
    /// Offset of the H29 format-1 deopt table in rodata, or [`NO_META`].
    pub meta: u32,
    /// Length of that table (0 with [`NO_META`]).
    pub meta_len: u32,
    /// Offset in rodata of the fuse-id list (u32 each).
    pub fuse_refs: u32,
    /// Number of fuse ids.
    pub fuse_count: u16,
    /// The CPU bits the code needs (H35-Q5).
    pub cpu_required: u64,
    /// Where a loop of the interpreter comes in, by [`LoopEntry::off`].
    pub loops: Vec<LoopEntry>,
    /// The words of the links of optimized code; empty for a code with none. The codes of the loops of a function
    /// read the links of the code of the whole function, and have none of their own here.
    pub links: Vec<u32>,
}

/// One function of the table.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    /// The CompiledUnit function index.
    pub function: u32,
    /// The function digest (C-21: its own bytecode and text, positions relative to its start).
    pub digest: [u8; 16],
    /// Its native variants; none: the function runs its bytecode.
    pub variants: Vec<Variant>,
}

/// Why a function table is refused (the unit then gives BYTECODE: its native code cannot be
/// found; the loader's outcome, not the header check's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadTable {
    /// Shorter than its counts say, or longer.
    Size,
    /// Wrong magic or version.
    Magic,
    /// Entries not in strictly ascending function order.
    Order,
    /// An entry's variant range does not follow the one before it.
    VariantRange,
    /// An unknown variant kind.
    Kind,
    /// A nonzero reserved, flags or resume field.
    Reserved,
    /// A code range outside the text section.
    Text,
    /// A metadata or fuse-list range outside rodata.
    Rodata,
    /// The loops or the links of a variant are not behind the ones before them, or the loops are not in the form
    /// of [`loop_words`].
    Loops,
}

/// The byte size of a table with `entries` entries and `variants` variants, without the loops and the links.
pub const fn table_size(entries: usize, variants: usize) -> usize {
    FT_HEADER_SIZE + entries * FT_ENTRY_SIZE + variants * FT_VARIANT_SIZE
}

fn put_u32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

/// The bytes of a table of `entries` (sorted by function by the caller).
pub fn encode(entries: &[Entry]) -> Vec<u8> {
    let nv: usize = entries.iter().map(|e| e.variants.len()).sum();
    let mut b = Vec::with_capacity(table_size(entries.len(), nv));
    b.extend_from_slice(&FT_MAGIC);
    put_u32(&mut b, FT_VERSION);
    put_u32(&mut b, entries.len() as u32);
    put_u32(&mut b, nv as u32);
    let mut first = 0u32;
    for e in entries {
        put_u32(&mut b, e.function);
        put_u32(&mut b, first);
        b.extend_from_slice(&(e.variants.len() as u16).to_le_bytes());
        b.extend_from_slice(&[0; 6]);
        b.extend_from_slice(&e.digest);
        first += e.variants.len() as u32;
    }
    let mut lists: Vec<u32> = Vec::new();
    let first_list = table_size(entries.len(), nv);
    let mut list = |words: &[u32]| {
        if words.is_empty() {
            return 0;
        }
        let at = first_list + 4 * lists.len();
        lists.push(words.len() as u32);
        lists.extend(words);
        at as u32
    };
    for v in entries.iter().flat_map(|e| &e.variants) {
        let osr = list(&loop_words(&v.loops));
        let links = list(&v.links);
        b.extend_from_slice(&[v.kind.code(), v.lowering, v.tag, 0]);
        for x in [v.entry, v.text_len, v.meta, v.meta_len, v.fuse_refs] {
            put_u32(&mut b, x);
        }
        b.extend_from_slice(&v.fuse_count.to_le_bytes());
        b.extend_from_slice(&[0; 2]);
        put_u32(&mut b, osr);
        b.extend_from_slice(&v.cpu_required.to_le_bytes());
        put_u32(&mut b, 0);
        put_u32(&mut b, links);
    }
    for w in lists {
        put_u32(&mut b, w);
    }
    b
}

/// Reads a table at the start of `rodata` (it may go on with other rodata) and checks each
/// range against the text section (`text_len` bytes) and rodata. Returns the entries and the
/// table's size.
pub fn decode(rodata: &[u8], text_len: usize) -> Result<(Vec<Entry>, usize), BadTable> {
    if rodata.len() < FT_HEADER_SIZE {
        return Err(BadTable::Size);
    }
    if rodata[..4] != FT_MAGIC || le_u32(rodata, 4) != FT_VERSION {
        return Err(BadTable::Magic);
    }
    let (ne, nv) = (le_u32(rodata, 8) as usize, le_u32(rodata, 12) as usize);
    let size = ne
        .checked_mul(FT_ENTRY_SIZE)
        .and_then(|a| {
            nv.checked_mul(FT_VARIANT_SIZE)
                .and_then(|b| a.checked_add(b))
        })
        .and_then(|x| x.checked_add(FT_HEADER_SIZE))
        .ok_or(BadTable::Size)?;
    if rodata.len() < size {
        return Err(BadTable::Size);
    }
    let in_rodata = |at: u32, len: u64| u64::from(at) + len <= rodata.len() as u64;
    let mut entries: Vec<Entry> = Vec::with_capacity(ne);
    let mut first = 0usize;
    // The end of the lists so far.
    let mut end = size;
    for i in 0..ne {
        let e = &rodata[FT_HEADER_SIZE + i * FT_ENTRY_SIZE..][..FT_ENTRY_SIZE];
        let function = le_u32(e, 0);
        if entries.last().is_some_and(|p| p.function >= function) {
            return Err(BadTable::Order);
        }
        let count = usize::from(u16::from_le_bytes([e[8], e[9]]));
        if le_u32(e, 4) as usize != first || first + count > nv {
            return Err(BadTable::VariantRange);
        }
        if e[10..16].iter().any(|&x| x != 0) {
            return Err(BadTable::Reserved);
        }
        let mut variants = Vec::with_capacity(count);
        for k in first..first + count {
            let at = FT_HEADER_SIZE + ne * FT_ENTRY_SIZE + k * FT_VARIANT_SIZE;
            let v = &rodata[at..at + FT_VARIANT_SIZE];
            let kind = VariantKind::from_code(v[0]).ok_or(BadTable::Kind)?;
            let reserved =
                v[3] != 0 || v[26..28].iter().any(|&x| x != 0) || v[40..44].iter().any(|&x| x != 0);
            if reserved {
                return Err(BadTable::Reserved);
            }
            let mut var = Variant {
                kind,
                lowering: v[1],
                tag: v[2],
                entry: le_u32(v, 4),
                text_len: le_u32(v, 8),
                meta: le_u32(v, 12),
                meta_len: le_u32(v, 16),
                fuse_refs: le_u32(v, 20),
                fuse_count: u16::from_le_bytes([v[24], v[25]]),
                cpu_required: le_u64(v, 32),
                loops: Vec::new(),
                links: Vec::new(),
            };
            if var.text_len == 0 || u64::from(var.entry) + u64::from(var.text_len) > text_len as u64
            {
                return Err(BadTable::Text);
            }
            let meta_ok = if var.meta == NO_META {
                var.meta_len == 0
            } else {
                in_rodata(var.meta, var.meta_len.into())
            };
            if !meta_ok || !in_rodata(var.fuse_refs, u64::from(var.fuse_count) * 4) {
                return Err(BadTable::Rodata);
            }
            // No fuse id: `fuse_refs` is 0, so one table has one encoding (M7-P1 JIT
            // reviewer F6: any offset in rodata decoded the same).
            if var.fuse_count == 0 && var.fuse_refs != 0 {
                return Err(BadTable::Reserved);
            }
            // The words of the list at `at`, which is the next one.
            let mut list = |at: u32| {
                if at == 0 {
                    return Ok(Vec::new());
                }
                if at as usize != end || !in_rodata(at, 4) {
                    return Err(BadTable::Loops);
                }
                let len = u64::from(le_u32(rodata, end)) * 4;
                if len == 0 || !in_rodata(at, 4 + len) {
                    return Err(BadTable::Loops);
                }
                let (words, _) = rodata[end + 4..][..len as usize].as_chunks::<4>();
                end += 4 + len as usize;
                Ok(words.iter().map(|w| u32::from_le_bytes(*w)).collect())
            };
            let loops: Vec<u32> = list(le_u32(v, 28))?;
            var.loops = loops_of(&loops, var.text_len).ok_or(BadTable::Loops)?;
            var.links = list(le_u32(v, 44))?;
            variants.push(var);
        }
        let mut digest = [0; 16];
        digest.copy_from_slice(&e[16..32]);
        entries.push(Entry {
            function,
            digest,
            variants,
        });
        first += count;
    }
    if first != nv {
        return Err(BadTable::VariantRange);
    }
    Ok((entries, end))
}

/// The variants of `entry` that an isolate whose preset accepts the lowering classes `accept`
/// (in rank order) and whose CPU has `cpu` may run, in table order (doc 13 1.4 loader rule).
pub fn accepted<'a>(
    entry: &'a Entry,
    accept: &'a [u8],
    cpu: u64,
) -> impl Iterator<Item = &'a Variant> {
    entry.variants.iter().filter(move |v| {
        v.lowering != lowering::JIT
            && accept.contains(&v.lowering)
            && v.cpu_required & !(cpu & crate::cpu::DEFINED) == 0
    })
}
