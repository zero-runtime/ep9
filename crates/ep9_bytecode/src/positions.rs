//! Source positions: the serialized position table, lookup, and the lazy byte offset ->
//! (line, UTF-16 column) map.
//!
//! The table stores UTF-8 byte offsets (01-front-end §5). The UTF-16 column is computed only
//! when needed (`Error.stack`, the inspector), from the source text, by [`SourceLines`].
//!
//! Serialized form (one entry after another, all integers unsigned LEB128):
//!
//! ```text
//! entry := uleb(bytecode_offset - prev_bytecode_offset)
//!          uleb(zigzag(source_offset - prev_source_offset) << 1 | is_statement)
//! prev starts at (0, 0). After the first entry the bytecode delta is > 0.
//! ```
//!
//! LEB128 must be minimal: the reader rejects a redundant final 0x00 byte, so each table has
//! exactly one encoding.

use std::sync::OnceLock;

use ep9_mem::{CollectKept, KBox, KVec, kvec, kvec_from};

use crate::unit::PositionEntry;

/// Appends `v` as unsigned LEB128.
pub(crate) fn write_uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Reads a minimal unsigned LEB128 at `*at`.
pub(crate) fn read_uleb(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    let mut shift = 0u32;
    loop {
        let byte = *bytes.get(*at)?;
        *at += 1;
        let low = u64::from(byte & 0x7f);
        if shift == 63 && low > 1 {
            return None; // overflow
        }
        v |= low << shift;
        if byte & 0x80 == 0 {
            // Minimal form: a multi-byte number never ends in 0x00.
            if byte == 0 && shift > 0 {
                return None;
            }
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

/// Encodes a position table. Entries must have strictly increasing bytecode offsets.
pub fn encode_positions(entries: &[PositionEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * 3);
    let (mut prev_off, mut prev_src) = (0u32, 0u32);
    for e in entries {
        debug_assert!(e.bytecode_offset >= prev_off);
        write_uleb(&mut out, u64::from(e.bytecode_offset - prev_off));
        let delta = i64::from(e.source_offset) - i64::from(prev_src);
        write_uleb(&mut out, (zigzag(delta) << 1) | u64::from(e.is_statement));
        prev_off = e.bytecode_offset;
        prev_src = e.source_offset;
    }
    out
}

/// Why a serialized position table is invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionTableError {
    /// Truncated or non-minimal LEB128, or a value out of range.
    Malformed,
    /// Bytecode offsets are not strictly increasing.
    NotIncreasing,
}

/// Decodes a position table.
pub fn decode_positions(bytes: &[u8]) -> Result<Vec<PositionEntry>, PositionTableError> {
    let mut out = Vec::with_capacity(entry_count(bytes));
    for entry in Entries::new(bytes) {
        out.push(entry?);
    }
    Ok(out)
}

/// The number of entries of a good table: each has 2 numbers, and each number has 1 last byte.
/// At most half of the bytes, also for a bad table.
fn entry_count(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| b < 0x80).count() / 2
}

/// The entries of a serialized table, decoded one after another. It ends after the first error.
#[derive(Clone)]
struct Entries<'a> {
    bytes: &'a [u8],
    at: usize,
    offset: u32,
    source: u32,
}

impl<'a> Entries<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            offset: 0,
            source: 0,
        }
    }

    /// The next 2 numbers, if one of them has more than 1 byte or there are none.
    #[inline(never)]
    fn long(&mut self) -> Option<(u64, u64)> {
        let offset = read_uleb(self.bytes, &mut self.at)?;
        Some((offset, read_uleb(self.bytes, &mut self.at)?))
    }
}

impl Iterator for Entries<'_> {
    type Item = Result<PositionEntry, PositionTableError>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let first = self.at == 0;
        let rest = self.bytes.get(self.at..)?;
        let pair = match *rest {
            [] => return None,
            // The usual entry: 2 numbers of 1 byte.
            [offset, packed, ..] if (offset | packed) < 0x80 => {
                self.at += 2;
                Some((u64::from(offset), u64::from(packed)))
            }
            _ => self.long(),
        };
        let entry = pair
            .ok_or(PositionTableError::Malformed)
            .and_then(|(offset, packed)| {
                if !first && offset == 0 {
                    return Err(PositionTableError::NotIncreasing);
                }
                let next = |v: u32, by: i64| {
                    let sum = i64::from(v).checked_add(by)?;
                    u32::try_from(sum).ok()
                };
                let offset = i64::try_from(offset)
                    .ok()
                    .and_then(|d| next(self.offset, d));
                let source = next(self.source, unzigzag(packed >> 1));
                match (offset, source) {
                    (Some(offset), Some(source)) => {
                        (self.offset, self.source) = (offset, source);
                        Ok(PositionEntry {
                            bytecode_offset: offset,
                            source_offset: source,
                            is_statement: packed & 1 == 1,
                        })
                    }
                    _ => Err(PositionTableError::Malformed),
                }
            });
        if entry.is_err() {
            self.at = usize::MAX;
        }
        Some(entry)
    }
}

/// The position table of a function. It is a `[PositionEntry]` for its users.
///
/// ```text
/// made by a builder, or from a Vec     the entries
/// read from a serialized unit          the bytes of the table, checked when the unit is read
///                                      ([`decode_positions`] takes them); the entries are made at
///                                      the first use
/// ```
///
/// Only a stack text, an error report and a tool use the entries. They take 12 bytes each, about 5
/// times the bytes of the table, and most functions of a big unit never need them.
#[derive(Clone)]
pub struct Positions {
    /// The bytes of the table; empty if it was made from entries (then `entries` is set).
    bytes: KBox<[u8]>,
    entries: OnceLock<KBox<[PositionEntry]>>,
}

impl Positions {
    /// The table of the serialized form `bytes`.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, PositionTableError> {
        for entry in Entries::new(bytes) {
            entry?;
        }
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self {
            bytes: kvec_from(bytes).into(),
            entries: OnceLock::new(),
        })
    }

    fn entries(&self) -> &[PositionEntry] {
        self.entries.get_or_init(|| {
            let entries = decode_positions(&self.bytes);
            kvec_from(&entries.expect("checked by from_bytes")).into()
        })
    }

    /// Whether the table has no entry. It makes no entries.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty() && self.entries().is_empty()
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Calls `f` with each entry until it gives false. The entries of a table that nobody used yet
    /// are not kept.
    pub(crate) fn all(&self, mut f: impl FnMut(usize, PositionEntry) -> bool) -> bool {
        match self.entries.get() {
            Some(entries) => entries.iter().enumerate().all(|(i, e)| f(i, *e)),
            None => Entries::new(&self.bytes)
                .enumerate()
                .all(|(i, e)| e.is_ok_and(|e| f(i, e))),
        }
    }

    /// The serialized form, if this table was read from one and not changed.
    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        (!self.bytes.is_empty()).then_some(&self.bytes)
    }

    /// The bytes that this table has on the heap now.
    pub fn heap_bytes(&self) -> usize {
        let entries = self.entries.get().map_or(0, |e| e.len());
        self.bytes.len() + entries * size_of::<PositionEntry>()
    }
}

impl Default for Positions {
    fn default() -> Self {
        Self::from(kvec())
    }
}

impl From<KVec<PositionEntry>> for Positions {
    fn from(entries: KVec<PositionEntry>) -> Self {
        Self {
            bytes: kvec().into(),
            entries: OnceLock::from(entries.into_boxed_slice()),
        }
    }
}

impl FromIterator<PositionEntry> for Positions {
    fn from_iter<I: IntoIterator<Item = PositionEntry>>(entries: I) -> Self {
        Self::from(entries.into_iter().collect_kept())
    }
}

impl core::ops::Deref for Positions {
    type Target = [PositionEntry];

    fn deref(&self) -> &[PositionEntry] {
        self.entries()
    }
}

impl core::ops::DerefMut for Positions {
    /// For changes: from here on this is a table that was made from entries.
    fn deref_mut(&mut self) -> &mut [PositionEntry] {
        self.entries();
        self.bytes = kvec().into();
        self.entries.get_mut().expect("made above")
    }
}

impl<'a> IntoIterator for &'a Positions {
    type Item = &'a PositionEntry;
    type IntoIter = core::slice::Iter<'a, PositionEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Positions {
    type Item = &'a mut PositionEntry;
    type IntoIter = core::slice::IterMut<'a, PositionEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

// Equal tables are equal in each form: a table has one encoding (module text).
impl PartialEq for Positions {
    fn eq(&self, other: &Self) -> bool {
        match (self.bytes(), other.bytes()) {
            (Some(a), Some(b)) => a == b,
            _ => **self == **other,
        }
    }
}

impl Eq for Positions {}

impl core::hash::Hash for Positions {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl core::fmt::Debug for Positions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

/// The entry that covers the instruction at `bytecode_offset`: the last entry at or before it.
pub fn position_at(entries: &[PositionEntry], bytecode_offset: u32) -> Option<PositionEntry> {
    let i = entries.partition_point(|e| e.bytecode_offset <= bytecode_offset);
    if i == 0 { None } else { Some(entries[i - 1]) }
}

/// A source position as stack traces print it (`file:line:col`).
///
/// `line` starts at 1; LF, CR, CRLF, U+2028 and U+2029 end a line. `column` starts at 1 and
/// counts UTF-16 code units, so a character outside the BMP counts 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineColumn {
    /// 1-based line.
    pub line: u32,
    /// 1-based UTF-16 column.
    pub column: u32,
}

/// A source text with its [`LineTable`]. Build it lazily, once per source.
#[derive(Clone, Debug)]
pub struct SourceLines<'s> {
    source: &'s str,
    table: LineTable,
}

impl<'s> SourceLines<'s> {
    /// Scans `source` for line terminators.
    pub fn new(source: &'s str) -> Self {
        Self {
            source,
            table: LineTable::new(source),
        }
    }

    /// Line and UTF-16 column of byte `offset`. An offset past the end, or inside a UTF-8
    /// sequence, moves back to the previous character boundary.
    pub fn line_column(&self, offset: u32) -> LineColumn {
        self.table.line_column(self.source, offset)
    }
}

/// The size in bytes of one column step of a [`LineTable`].
const COLUMN_BLOCK: usize = 256;

/// The least distance in bytes from one kept line start of a [`LineTable`] to the next.
const LINE_MARK: usize = 256;

/// The sampled line starts and the UTF-16 column steps of one source text. It does not borrow
/// the text, so the owner of the text can keep both (`ep9_vm` keeps one per loaded unit and
/// builds it at the unit's first stack text). [`SourceLines`] is this table with its text.
///
/// ```text
/// marks   [(0, 1), (m1, l1), ...]   (byte offset, line) of a line start: the first one, then
///                                   each line start that is LINE_MARK bytes or more past the
///                                   last kept one. Line starts: after LF, CR, CRLF, U+2028
///                                   and U+2029
/// blocks  [0, u(256), u(512), ...]  u(n) = UTF-16 units of the bytes 0..n, one entry per
///                                   COLUMN_BLOCK bytes; empty when the text is all ASCII
/// line_column(offset)
///   (m, l) = the last mark <= offset                          (binary search)
///   line   = l + the line starts in m+1..=offset, found by a scan of the bytes from m to
///            min(offset, m + LINE_MARK): a dropped line start is less than LINE_MARK bytes
///            past its mark, so none is past the scan
///   column = units(line start..offset) + 1, where units(a..b) is
///            b - a                                  all ASCII (no blocks)
///            a count of the bytes a..b              b - a <= COLUMN_BLOCK
///            u(b) - u(a), each from its block step  otherwise: at most 2 * COLUMN_BLOCK
///            and a count of < COLUMN_BLOCK bytes    bytes, whatever the line length
/// ```
///
/// A byte count gives UTF-16 units without decoding: each byte that is not a continuation
/// byte (`10xxxxxx`) starts a character of 1 unit, and a 4-byte lead (`11110xxx`) adds 1 more
/// (a surrogate pair). The sum is per byte, so a block edge inside a character is fine: the
/// sum between 2 character boundaries is still exact.
///
/// Size: the struct (40 bytes on a 64-bit target), 8 bytes per mark, and 4 bytes per
/// `COLUMN_BLOCK` (256) bytes of text when the text has a byte that is not ASCII. A text of n
/// bytes keeps at most n / `LINE_MARK` + 1 marks, and never more than it has lines: at most
/// 8 x (n / 256 + 1) bytes of marks, whatever the line length. Lines that start past byte
/// `u32::MAX` are not kept: a `u32` offset never reaches them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineTable {
    /// The sampled line starts, by offset; `marks[0]` is `(0, 1)`.
    marks: Box<[LineMark]>,
    /// `blocks[k]` = UTF-16 units of the bytes `0..k * COLUMN_BLOCK`, for `k` in
    /// `0..=min(len, u32::MAX) / COLUMN_BLOCK`. Empty for an all-ASCII text.
    blocks: Box<[u32]>,
    /// Length of the text in bytes (a debug check that the caller passes the same text).
    len: usize,
}

/// A kept line start of a [`LineTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LineMark {
    /// Byte offset of the line start.
    start: u32,
    /// Its 1-based line, at most `u32::MAX`.
    line: u32,
}

/// The line start after a line terminator that begins at byte `i`, or `None` when no
/// terminator begins there. The CR of a CRLF is not one: the LF ends that line.
fn line_start_after(bytes: &[u8], i: usize) -> Option<usize> {
    match bytes[i] {
        b'\n' => Some(i + 1),
        b'\r' if bytes.get(i + 1) != Some(&b'\n') => Some(i + 1),
        // U+2028 and U+2029 are E2 80 A8 and E2 80 A9 in UTF-8.
        0xE2 if bytes.get(i + 1) == Some(&0x80)
            && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) =>
        {
            Some(i + 3)
        }
        _ => None,
    }
}

/// The first place from `i` on with a byte that can begin a line terminator (LF, CR or E2), or
/// the end.
fn next_mark(bytes: &[u8], mut i: usize) -> usize {
    // A minified text has few lines: blocks with no such byte first. A sum of bytes, not of
    // `bool`s: only that becomes SIMD code.
    while let Some(block) = bytes.get(i..).and_then(|b| b.first_chunk::<64>()) {
        let mut hit = 0;
        for &b in block {
            hit |= u8::from(b == b'\n') | u8::from(b == b'\r') | u8::from(b == 0xE2);
        }
        if hit != 0 {
            break;
        }
        i += 64;
    }
    const ONES: u64 = u64::MAX / 0xFF;
    const HIGH: u64 = ONES << 7;
    // The high bit of each zero byte. Above the first zero byte it can also be set for a 1.
    let zero = |x: u64| x.wrapping_sub(ONES) & !x & HIGH;
    while let Some(eight) = bytes.get(i..).and_then(|b| b.first_chunk()) {
        let x = u64::from_le_bytes(*eight);
        let hits = zero(x ^ (ONES * u64::from(b'\n')))
            | zero(x ^ (ONES * u64::from(b'\r')))
            | zero(x ^ (ONES * 0xE2));
        if hits != 0 {
            return i + hits.trailing_zeros() as usize / 8;
        }
        i += 8;
    }
    while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r' | 0xE2) {
        i += 1;
    }
    i
}

impl LineTable {
    /// Scans `source` once: its line terminators, then (for a text that is not all ASCII) the
    /// UTF-16 units of each `COLUMN_BLOCK` bytes.
    pub fn new(source: &str) -> Self {
        let bytes = source.as_bytes();
        let mut marks = vec![LineMark { start: 0, line: 1 }];
        let (mut line, mut last) = (1u32, 0usize);
        let mut i = 0;
        loop {
            i = next_mark(bytes, i);
            if i == bytes.len() {
                break;
            }
            let Some(start) = line_start_after(bytes, i) else {
                i += 1;
                continue;
            };
            i = start;
            line = line.saturating_add(1);
            // A line start past u32::MAX is dropped: no u32 offset reaches it.
            if start - last >= LINE_MARK
                && let Ok(s) = u32::try_from(start)
            {
                marks.push(LineMark { start: s, line });
                last = start;
            }
        }
        let blocks = if bytes.is_ascii() {
            Box::default()
        } else {
            let end = bytes.len().min(u32::MAX as usize);
            let mut blocks = Vec::with_capacity(end / COLUMN_BLOCK + 1);
            let mut units = 0u32;
            blocks.push(units);
            for block in bytes[..end].as_chunks::<COLUMN_BLOCK>().0 {
                // At most u32::MAX: a text has no more UTF-16 units than UTF-8 bytes.
                units += utf16_units(block) as u32;
                blocks.push(units);
            }
            blocks.into_boxed_slice()
        };
        Self {
            marks: marks.into_boxed_slice(),
            blocks,
            len: bytes.len(),
        }
    }

    /// Line and UTF-16 column of byte `offset` of `source`, the text this table was built
    /// from. An offset past the end, or inside a UTF-8 sequence, moves back to the previous
    /// character boundary.
    pub fn line_column(&self, source: &str, offset: u32) -> LineColumn {
        debug_assert_eq!(source.len(), self.len, "not the text of this line table");
        let bytes = source.as_bytes();
        let mut offset = (offset as usize).min(source.len());
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        // marks[0] starts at 0, so the partition point is at least 1.
        let k = self.marks.partition_point(|m| m.start as usize <= offset);
        let LineMark { start, mut line } = self.marks[k - 1];
        let mut line_start = start as usize;
        // The line starts that `new` dropped after this mark are less than LINE_MARK bytes
        // past it (the next one would be a mark), so a scan of LINE_MARK bytes finds them all.
        // A line start found here is at most `offset`: a terminator that begins before
        // `offset` ends before it, since `offset` is a character boundary.
        let end = offset.min(line_start.saturating_add(LINE_MARK));
        let mut i = line_start;
        while i < end {
            match line_start_after(bytes, i) {
                Some(next) => {
                    line = line.saturating_add(1);
                    line_start = next;
                    i = next;
                }
                None => i += 1,
            }
        }
        let units = self.units(bytes, line_start, offset);
        LineColumn {
            line,
            column: u32::try_from(units + 1).unwrap_or(u32::MAX),
        }
    }

    /// The bytes this table holds on the heap: its marks and column steps, not the struct
    /// itself. For memory accounting and tests.
    pub fn heap_bytes(&self) -> usize {
        core::mem::size_of_val(&*self.marks) + core::mem::size_of_val(&*self.blocks)
    }

    /// UTF-16 units of the bytes `a..b` (`a <= b`, both character boundaries).
    fn units(&self, bytes: &[u8], a: usize, b: usize) -> usize {
        if self.blocks.is_empty() {
            // All ASCII: one unit per byte.
            b - a
        } else if b - a <= COLUMN_BLOCK {
            utf16_units(&bytes[a..b])
        } else {
            self.units_before(bytes, b) - self.units_before(bytes, a)
        }
    }

    /// UTF-16 units of the bytes `0..x`, from the block step at or below `x`.
    fn units_before(&self, bytes: &[u8], x: usize) -> usize {
        let k = x / COLUMN_BLOCK;
        self.blocks[k] as usize + utf16_units(&bytes[k * COLUMN_BLOCK..x])
    }
}

/// The per-byte UTF-16 count of [`LineTable`]: 1 for each byte that is not a continuation
/// byte, 1 more for each 4-byte lead.
fn utf16_units(bytes: &[u8]) -> usize {
    // At most 2 for a byte, so the sum of 64 of them fits a u8 (SIMD code with wide lanes).
    let units = |&b: &u8| u8::from(b & 0xC0 != 0x80) + u8::from(b >= 0xF0);
    let blocks = bytes.chunks(64);
    let sums = blocks.map(|block| usize::from(block.iter().map(units).sum::<u8>()));
    sums.sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(off: u32, src: u32, stmt: bool) -> PositionEntry {
        PositionEntry {
            bytecode_offset: off,
            source_offset: src,
            is_statement: stmt,
        }
    }

    #[test]
    fn leb128_round_trip_and_minimal() {
        for v in [
            0u64,
            1,
            127,
            128,
            300,
            16383,
            16384,
            u32::MAX as u64,
            u64::MAX,
        ] {
            let mut b = Vec::new();
            write_uleb(&mut b, v);
            let mut at = 0;
            assert_eq!(read_uleb(&b, &mut at), Some(v));
            assert_eq!(at, b.len());
        }
        // Non-minimal forms of 0 and 1 are rejected.
        assert_eq!(read_uleb(&[0x80, 0x00], &mut 0), None);
        assert_eq!(read_uleb(&[0x81, 0x80, 0x00], &mut 0), None);
        // Truncated.
        assert_eq!(read_uleb(&[0x80], &mut 0), None);
        // 2^64 overflows.
        let mut b = vec![0xff; 9];
        b.push(0x02);
        assert_eq!(read_uleb(&b, &mut 0), None);
    }

    #[test]
    fn table_round_trip() {
        let t = vec![
            e(0, 10, true),
            e(2, 12, false),
            e(5, 3, true),
            e(9, u32::MAX, false),
            e(10, 0, true),
        ];
        let b = encode_positions(&t);
        assert_eq!(decode_positions(&b).unwrap(), t);
        assert_eq!(encode_positions(&decode_positions(&b).unwrap()), b);
        assert_eq!(decode_positions(&[]).unwrap(), vec![]);
    }

    #[test]
    fn table_rejects_bad_input() {
        // Two entries at the same offset.
        let b = encode_positions(&[e(4, 1, true), e(4, 2, true)]);
        assert_eq!(decode_positions(&b), Err(PositionTableError::NotIncreasing));
        // Source offset below 0.
        let mut b = Vec::new();
        write_uleb(&mut b, 0);
        write_uleb(&mut b, zigzag(-1) << 1);
        assert_eq!(decode_positions(&b), Err(PositionTableError::Malformed));
        // Odd number of numbers.
        assert_eq!(
            decode_positions(&[0x00]),
            Err(PositionTableError::Malformed)
        );
    }

    /// [`decode_positions`], one number after another with no short way.
    fn slow(bytes: &[u8]) -> Result<Vec<PositionEntry>, PositionTableError> {
        let bad = PositionTableError::Malformed;
        let (mut out, mut at, mut offset, mut source) = (Vec::new(), 0, 0_u32, 0_u32);
        while at < bytes.len() {
            let by = read_uleb(bytes, &mut at).ok_or(bad)?;
            let packed = read_uleb(bytes, &mut at).ok_or(bad)?;
            if !out.is_empty() && by == 0 {
                return Err(PositionTableError::NotIncreasing);
            }
            let by = u32::try_from(by).map_err(|_| bad)?;
            offset = offset.checked_add(by).ok_or(bad)?;
            let sum = i64::from(source).checked_add(unzigzag(packed >> 1));
            source = u32::try_from(sum.ok_or(bad)?).map_err(|_| bad)?;
            out.push(e(offset, source, packed & 1 == 1));
        }
        Ok(out)
    }

    /// Good and bad tables: a table that keeps its bytes takes the same ones, and has the same
    /// entries in each use.
    #[test]
    fn a_table_of_bytes_is_its_entries() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let (mut good, mut bad) = (0, 0);
        for round in 0..60_000 {
            let bytes: Vec<u8> = if round % 2 == 0 {
                // Any bytes, most of them small.
                let keep = if round % 4 == 0 { 0x7f } else { 0xff };
                (0..random() % 12).map(|_| random() as u8 & keep).collect()
            } else {
                let mut offset = 0;
                let entries: Vec<PositionEntry> = (0..random() % 9)
                    .map(|_| {
                        offset += 1 + (random() >> (random() % 32 + 32)) as u32 / 16;
                        let source = (random() >> (random() % 32 + 32)) as u32;
                        e(offset, source, random() % 2 == 0)
                    })
                    .collect();
                encode_positions(&entries)
            };
            let want = slow(&bytes);
            assert_eq!(decode_positions(&bytes), want, "{bytes:?}");
            let got = Positions::from_bytes(&bytes);
            let (Ok(want), Ok(got)) = (&want, &got) else {
                assert_eq!(got.err(), want.err(), "{bytes:?}");
                bad += 1;
                continue;
            };
            good += 1;
            // Before and after the entries are made.
            for made in [false, true] {
                assert_eq!(got.entries.get().is_some(), made || want.is_empty());
                assert_eq!(got.is_empty(), want.is_empty());
                assert_eq!(got.bytes().unwrap_or_default(), bytes);
                let mut seen = Vec::new();
                assert!(got.all(|i, entry| {
                    assert_eq!(i, seen.len());
                    seen.push(entry);
                    true
                }));
                assert_eq!(seen, *want);
                let mut calls = 0;
                assert_eq!(
                    got.all(|i, _| {
                        calls += 1;
                        i < 1
                    }),
                    want.len() < 2
                );
                assert_eq!(calls, want.len().min(2));
                assert_eq!(got.clone(), Positions::from(kvec_from(want)));
                if !made {
                    assert_eq!(got[..], want[..]);
                }
            }
            // A changed table does not write the bytes of before.
            let mut changed = Positions::from_bytes(&bytes).unwrap();
            for entry in &mut changed {
                entry.is_statement ^= true;
            }
            assert_eq!(changed.bytes(), None);
            assert_eq!(changed == got.clone(), want.is_empty());
            changed.clear();
            assert!(changed.is_empty() && changed == Positions::default());
        }
        assert!(good > 20_000 && bad > 5_000, "{good} {bad}");
    }

    #[test]
    fn lookup() {
        let t = [e(0, 1, true), e(4, 7, false), e(9, 2, true)];
        assert_eq!(position_at(&t, 0), Some(t[0]));
        assert_eq!(position_at(&t, 3), Some(t[0]));
        assert_eq!(position_at(&t, 4), Some(t[1]));
        assert_eq!(position_at(&t, 100), Some(t[2]));
        assert_eq!(position_at(&t[1..], 0), None);
    }

    #[test]
    fn line_columns() {
        let src = "a\nb\r\nc\rd\u{2028}e\u{2029}f";
        let lines = SourceLines::new(src);
        let at = |c: char| src.find(c).unwrap() as u32;
        let lc = |o| {
            let p = lines.line_column(o);
            (p.line, p.column)
        };
        assert_eq!(lc(at('a')), (1, 1));
        assert_eq!(lc(at('b')), (2, 1));
        assert_eq!(lc(at('c')), (3, 1));
        assert_eq!(lc(at('d')), (4, 1));
        assert_eq!(lc(at('e')), (5, 1));
        assert_eq!(lc(at('f')), (6, 1));
        // U+00E9 is 2 bytes, 1 unit; U+1F600 is 4 bytes, 2 units.
        let src = "x\n\u{e9}\u{1F600}z";
        let lines = SourceLines::new(src);
        let p = lines.line_column(src.find('z').unwrap() as u32);
        assert_eq!((p.line, p.column), (2, 4));
        // Inside a UTF-8 sequence: back to the character start. Past the end: clamped.
        let lines = SourceLines::new("\u{1F600}a");
        assert_eq!(lines.line_column(2).column, 1);
        assert_eq!(lines.line_column(99).column, 4);
    }

    // ERR-STACK-LINES: the line table against the scan-per-call form it replaces.

    /// The `SourceLines` of b4224644, as it was: a scan of the whole text per call, then a
    /// `chars()` walk from the line start. Every table answer must equal it.
    fn reference(src: &str, offset: u32) -> (u32, u32) {
        reference_at(src, &reference_starts(src), offset)
    }

    /// The scan of the b4224644 `SourceLines::new`: every line start.
    fn reference_starts(src: &str) -> Vec<usize> {
        let mut starts = vec![0];
        let bytes = src.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => starts.push(i + 1),
                b'\r' if bytes.get(i + 1) != Some(&b'\n') => starts.push(i + 1),
                0xE2 if bytes.get(i + 1) == Some(&0x80)
                    && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) =>
                {
                    i += 2;
                    starts.push(i + 1);
                }
                _ => {}
            }
            i += 1;
        }
        starts
    }

    /// The b4224644 `SourceLines::line_column` on the starts of [`reference_starts`].
    fn reference_at(src: &str, starts: &[usize], offset: u32) -> (u32, u32) {
        let mut offset = (offset as usize).min(src.len());
        while !src.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = starts.partition_point(|&s| s <= offset);
        let line_start = starts[line - 1];
        let units: usize = src[line_start..offset].chars().map(char::len_utf16).sum();
        (
            u32::try_from(line).unwrap_or(u32::MAX),
            u32::try_from(units + 1).unwrap_or(u32::MAX),
        )
    }

    /// The marks the table must keep, from every line start: the first, then each one that is
    /// `LINE_MARK` bytes or more past the last kept one.
    fn sampled(starts: &[usize]) -> Vec<LineMark> {
        let mut marks: Vec<LineMark> = Vec::new();
        for (k, &s) in starts.iter().enumerate() {
            if marks
                .last()
                .is_none_or(|m| s - m.start as usize >= LINE_MARK)
            {
                marks.push(LineMark {
                    start: s as u32,
                    line: k as u32 + 1,
                });
            }
        }
        marks
    }

    fn lc(t: &LineTable, src: &str, offset: u32) -> (u32, u32) {
        let p = t.line_column(src, offset);
        (p.line, p.column)
    }

    fn mark_starts(t: &LineTable) -> Vec<u32> {
        t.marks.iter().map(|m| m.start).collect()
    }

    /// Every offset of `src` (and a few past its end): the table, `SourceLines` and the
    /// reference agree, and the table keeps the sampled line starts.
    fn check_every_offset(src: &str) {
        let t = LineTable::new(src);
        let lines = SourceLines::new(src);
        let starts = reference_starts(src);
        assert_eq!(*t.marks, *sampled(&starts), "marks of {src:?}");
        assert!(t.marks.len() <= starts.len().min(src.len() / LINE_MARK + 1));
        for o in 0..=u32::try_from(src.len()).unwrap() + 3 {
            let want = reference_at(src, &starts, o);
            assert_eq!(lc(&t, src, o), want, "offset {o} of {src:?}");
            let p = lines.line_column(o);
            assert_eq!((p.line, p.column), want, "SourceLines, offset {o}");
        }
        assert_eq!(lc(&t, src, u32::MAX), reference_at(src, &starts, u32::MAX));
    }

    /// A text of `n` characters from `pool`, by a xorshift seed.
    fn mix(pool: &[char], n: usize, mut seed: u64) -> String {
        let mut s = String::new();
        for _ in 0..n {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push(pool[(seed % pool.len() as u64) as usize]);
        }
        s
    }

    #[test]
    fn line_table_first_and_last_line() {
        let src = "first\nmiddle\nlast";
        let t = LineTable::new(src);
        assert_eq!(lc(&t, src, 0), (1, 1));
        assert_eq!(lc(&t, src, 4), (1, 5));
        let last = src.find("last").unwrap() as u32;
        assert_eq!(lc(&t, src, last), (3, 1));
        assert_eq!(lc(&t, src, last + 3), (3, 4));
        // The end of the text and past it: the last line, after its last character.
        assert_eq!(lc(&t, src, src.len() as u32), (3, 5));
        assert_eq!(lc(&t, src, u32::MAX), (3, 5));
        // A text that ends with a terminator has an empty last line.
        let src = "a\nb\n";
        let t = LineTable::new(src);
        assert_eq!(lc(&t, src, 4), (3, 1));
        // The empty text has one line.
        let t = LineTable::new("");
        assert_eq!(lc(&t, "", 0), (1, 1));
        assert_eq!(lc(&t, "", 7), (1, 1));
        check_every_offset("first\nmiddle\nlast");
        check_every_offset("a\nb\n");
        check_every_offset("");
    }

    #[test]
    fn line_table_crlf_cr_ls_ps() {
        let src = "a\r\nb\rc\u{2028}d\u{2029}e";
        let t = LineTable::new(src);
        let at = |c: char| src.find(c).unwrap() as u32;
        assert_eq!(lc(&t, src, at('b')), (2, 1));
        assert_eq!(lc(&t, src, at('c')), (3, 1));
        assert_eq!(lc(&t, src, at('d')), (4, 1));
        assert_eq!(lc(&t, src, at('e')), (5, 1));
        assert_eq!(lc(&t, src, u32::MAX).0, 5, "CRLF is one terminator");
        // U+2028 and U+2029 are 3 bytes and 1 unit each; neither is in an ASCII text.
        assert!(!t.blocks.is_empty());
        check_every_offset(src);
        check_every_offset("\r\n\r\n\n\r\r\u{2028}\u{2029}\r");
        // E2 80 xx that is not LS or PS ends no line (U+2027, U+202A).
        let src = "a\u{2027}b\u{202A}c";
        assert_eq!(lc(&LineTable::new(src), src, u32::MAX).0, 1);
        check_every_offset(src);
    }

    #[test]
    fn line_table_offset_at_a_line_break() {
        // The terminator belongs to the line it ends; the next line starts after it.
        let src = "ab\r\ncd\ref\u{2028}gh\nij";
        let t = LineTable::new(src);
        let cr = src.find('\r').unwrap() as u32;
        assert_eq!(lc(&t, src, cr), (1, 3));
        assert_eq!(lc(&t, src, cr + 1), (1, 4), "the LF of CRLF");
        assert_eq!(lc(&t, src, cr + 2), (2, 1));
        let ls = src.find('\u{2028}').unwrap() as u32;
        assert_eq!(lc(&t, src, ls), (3, 3));
        // Inside U+2028: back to its first byte, still line 3.
        assert_eq!(lc(&t, src, ls + 1), (3, 3));
        assert_eq!(lc(&t, src, ls + 2), (3, 3));
        assert_eq!(lc(&t, src, ls + 3), (4, 1));
        let lf = src.rfind('\n').unwrap() as u32;
        assert_eq!(lc(&t, src, lf), (4, 3));
        assert_eq!(lc(&t, src, lf + 1), (5, 1));
        check_every_offset(src);
    }

    #[test]
    fn line_table_non_bmp() {
        // U+00E9: 2 bytes, 1 unit; U+4E2D: 3 bytes, 1 unit; U+1F600: 4 bytes, 2 units.
        let src = "x\n\u{e9}\u{4E2D}\u{1F600}z\u{1F600}";
        let t = LineTable::new(src);
        let z = src.find('z').unwrap() as u32;
        assert_eq!(lc(&t, src, z), (2, 5));
        // Inside U+1F600: back to its start, after 2 units.
        let smile = src.find('\u{1F600}').unwrap() as u32;
        for o in smile..smile + 4 {
            assert_eq!(lc(&t, src, o), (2, 3), "offset {o}");
        }
        assert_eq!(lc(&t, src, src.len() as u32), (2, 8));
        check_every_offset(src);
    }

    /// The shape of the validatorjs realm (route ERR-STACK-LINES): 88 short lines, then line
    /// 89 of 344,395 characters with a throw site at character 73,377, then more lines.
    #[test]
    fn line_table_line_of_344_395_chars() {
        const LONG: usize = 344_395;
        const SITE: usize = 73_377;
        let head: String = (0..88).map(|i| format!("// line {i}\n")).collect();
        let mut long = "x".repeat(LONG);
        long.replace_range(SITE..SITE + 10, "JSON.parse");
        let src = format!("{head}{long}\nvar tail;\n");
        let t = LineTable::new(&src);
        assert!(t.blocks.is_empty(), "an ASCII text keeps no column steps");
        assert_eq!(lc(&t, &src, u32::MAX).0, 91);
        let line89 = head.len();
        assert_eq!(lc(&t, &src, line89 as u32), (89, 1));
        assert_eq!(lc(&t, &src, (line89 + SITE) as u32), (89, SITE as u32 + 1));
        assert_eq!(lc(&t, &src, (line89 + LONG) as u32), (89, LONG as u32 + 1));
        assert_eq!(lc(&t, &src, (line89 + LONG + 1) as u32), (90, 1));
        for o in [0, 5, line89 - 1, line89 + 1, line89 + LONG - 1, src.len()] {
            let o = o as u32;
            assert_eq!(lc(&t, &src, o), reference(&src, o), "offset {o}");
        }
        // The same line with characters of 2, 3 and 4 bytes all along it: the column steps
        // count them; every 97th offset and the ends against a running count.
        let pool = ['a', 'b', '\u{e9}', '\u{4E2D}', '\u{1F600}', ' '];
        let long = mix(&pool, LONG, 0x2545_F491_4F6C_DD1D);
        let src = format!("{head}{long}\nvar tail;\n");
        let t = LineTable::new(&src);
        assert_eq!(t.blocks.len(), src.len() / COLUMN_BLOCK + 1);
        let mut units = 0u32;
        for (k, (i, c)) in long.char_indices().enumerate() {
            if k % 97 == 0 || !(600..=LONG - 600).contains(&k) {
                let o = (line89 + i) as u32;
                assert_eq!(lc(&t, &src, o), (89, units + 1), "char {k}");
                // A byte inside the character moves back to its start.
                if c.len_utf8() > 1 {
                    assert_eq!(lc(&t, &src, o + 1), (89, units + 1), "char {k} + 1");
                }
            }
            units += c.len_utf16() as u32;
        }
        assert_eq!(lc(&t, &src, (line89 + long.len()) as u32), (89, units + 1));
        assert_eq!(lc(&t, &src, (line89 + long.len() + 1) as u32), (90, 1));
    }

    /// One test per way `units` can take: all ASCII (byte delta), not all ASCII and near the
    /// line start (a count of the bytes), not all ASCII and far from it (2 block steps).
    #[test]
    fn line_table_column_paths() {
        // All ASCII: no column steps.
        let src = "abc\ndef";
        assert!(LineTable::new(src).blocks.is_empty());
        check_every_offset(src);
        // One byte that is not ASCII makes column steps for the whole text; its other lines
        // still count right.
        let src = format!("{}\n\u{e9}", "a".repeat(3 * COLUMN_BLOCK));
        let t = LineTable::new(&src);
        assert!(!t.blocks.is_empty());
        let far = (2 * COLUMN_BLOCK + 5) as u32;
        assert_eq!(lc(&t, &src, far), (1, far + 1));
        check_every_offset(&src);
        // Near and far from the line start, at the edge: COLUMN_BLOCK bytes from it counts
        // the bytes, one more takes the block steps.
        let line = format!("\u{e9}{}", "b".repeat(2 * COLUMN_BLOCK));
        let src = format!("ab\n{line}");
        let t = LineTable::new(&src);
        let start = 3;
        for d in [
            COLUMN_BLOCK - 1,
            COLUMN_BLOCK,
            COLUMN_BLOCK + 1,
            2 * COLUMN_BLOCK,
        ] {
            let o = (start + d) as u32;
            // The first character is 2 bytes and 1 unit.
            assert_eq!(lc(&t, &src, o), (2, d as u32), "distance {d}");
        }
        check_every_offset(&src);
        // Block edges inside characters: a 4-byte character over byte 256, a 3-byte one over
        // byte 512, a 2-byte one over byte 768.
        let mut src = "c".repeat(COLUMN_BLOCK - 2);
        src.push('\u{1F600}');
        src.push_str(&"d".repeat(COLUMN_BLOCK - 3));
        src.push('\u{4E2D}');
        src.push_str(&"e".repeat(COLUMN_BLOCK - 3));
        src.push('\u{e9}');
        src.push_str(&"f".repeat(COLUMN_BLOCK));
        assert!(!src.is_char_boundary(COLUMN_BLOCK));
        assert!(!src.is_char_boundary(2 * COLUMN_BLOCK));
        assert!(!src.is_char_boundary(3 * COLUMN_BLOCK));
        check_every_offset(&src);
        // A line that starts past a block edge, inside a block, far from its end.
        let src = format!(
            "{}\n{}\u{1F600}{}",
            "g".repeat(300),
            "h".repeat(700),
            "i".repeat(600)
        );
        check_every_offset(&src);
    }

    #[test]
    fn line_table_agrees_with_the_reference_on_mixed_texts() {
        // Every terminator and 1-4 byte characters: many short lines.
        let pool = [
            'a',
            '\n',
            '\r',
            '\u{e9}',
            '\u{2028}',
            '\u{2029}',
            '\u{4E2D}',
            '\u{1F600}',
            ' ',
        ];
        for seed in 1..=8u64 {
            check_every_offset(&mix(&pool, 700, seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        }
        // Few terminators: lines of many blocks.
        let pool = [
            'a',
            'b',
            'c',
            'd',
            '\u{e9}',
            '\u{4E2D}',
            '\u{1F600}',
            '\u{FEFF}',
            'e',
            'f',
            'g',
        ];
        for seed in 1..=4u64 {
            let mut s = mix(&pool, 1_500, seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
            // Byte indexes moved down to a character start.
            let at = |s: &str, mut i: usize| {
                while !s.is_char_boundary(i) {
                    i -= 1;
                }
                i
            };
            s.insert(at(&s, 2_900), '\n');
            s.insert_str(at(&s, 700), "\r\n");
            check_every_offset(&s);
        }
    }

    #[test]
    fn line_table_size() {
        // 8 bytes per mark: at most one per LINE_MARK bytes, and at most one per line. 4 bytes
        // per COLUMN_BLOCK bytes of a text that is not all ASCII, none for an ASCII one.
        assert_eq!(core::mem::size_of::<LineMark>(), 8);
        let ascii = "line\n".repeat(1_000);
        let t = LineTable::new(&ascii);
        // A line start each 5 bytes: a mark at each 52nd one (260 bytes), 0 to 4,940.
        assert_eq!((t.marks.len(), t.blocks.len()), (20, 0));
        assert_eq!(t.heap_bytes(), 20 * 8);
        assert_eq!(lc(&t, &ascii, u32::MAX), (1_001, 1));
        let wide = format!("{ascii}\u{e9}");
        let t = LineTable::new(&wide);
        assert_eq!(t.marks.len(), 20);
        assert_eq!(t.blocks.len(), wide.len() / COLUMN_BLOCK + 1);
        assert_eq!(t.heap_bytes(), 20 * 8 + t.blocks.len() * 4);
        // 1 MiB of LF, the case of the Codex review: 2^20 / 256 + 1 = 4,097 marks, 32,776
        // bytes (a table of every line start: 4 MiB).
        let lf = "\n".repeat(1 << 20);
        let t = LineTable::new(&lf);
        assert_eq!(t.marks.len(), (1 << 20) / LINE_MARK + 1);
        assert_eq!(t.heap_bytes(), 32_776);
        assert_eq!(lc(&t, &lf, u32::MAX), ((1 << 20) + 1, 1));
        assert_eq!(lc(&t, &lf, 1_000), (1_001, 1));
        // The validatorjs realm shape: 158 lines (line 89 of 344,395 characters) and a last
        // empty line, so 159 line starts: at most 159 marks, here 7 (3 in the 958 bytes of the
        // first 88 lines, 3 in the 680 bytes of the last 69 lines, and 0).
        let head: String = (0..88).map(|i| format!("// line {i}\n")).collect();
        let tail: String = (0..69).map(|i| format!("var t{i};\n")).collect();
        let src = format!("{head}{}\n{tail}", "x".repeat(344_395));
        let starts = reference_starts(&src);
        assert_eq!(starts.len(), 159);
        let t = LineTable::new(&src);
        assert_eq!(*t.marks, *sampled(&starts));
        assert_eq!(t.marks.len(), 7);
        assert_eq!(t.heap_bytes(), 56);
        assert_eq!(lc(&t, &src, u32::MAX), (159, 1));
        // 2 boxed slices and a length: 40 bytes on a 64-bit target.
        let word = core::mem::size_of::<usize>();
        assert_eq!(core::mem::size_of::<LineTable>(), 5 * word);
    }

    /// Texts that are almost all line breaks (the case of the Codex review): the table keeps
    /// one line start per LINE_MARK bytes or more, and every offset still gets the line and
    /// column of the reference.
    #[test]
    fn line_table_dense_lines() {
        for src in [
            "\n".repeat(1_000),
            "\r".repeat(1_000),
            "\r\n".repeat(600),
            "\u{2028}".repeat(400),
            "\u{2029}\n".repeat(300),
        ] {
            check_every_offset(&src);
        }
        // 1,000 LF: line starts 1 to 1,000, marks at 0, 256, 512 and 768.
        let lf = "\n".repeat(1_000);
        let t = LineTable::new(&lf);
        assert_eq!(mark_starts(&t), [0, 256, 512, 768]);
        assert_eq!(t.marks[3].line, 769);
        // The mixed pool of every terminator and 1-4 byte characters, longer texts.
        let pool = [
            'a',
            '\n',
            '\r',
            '\u{e9}',
            '\u{2028}',
            '\u{2029}',
            '\u{4E2D}',
            '\u{1F600}',
            ' ',
        ];
        for seed in 1..=8u64 {
            check_every_offset(&mix(&pool, 3_000, seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        }
        // Line starts at mark + 255 (dropped), + 256 and + 257 (kept): lines of d bytes, after
        // the first mark (0) and after a later one (300).
        for (d, kept) in [
            (LINE_MARK - 1, [0, 510, 1_020]),
            (LINE_MARK, [0, 256, 512]),
            (LINE_MARK + 1, [0, 257, 514]),
        ] {
            let lines = format!("{}\n", "x".repeat(d - 1)).repeat(6);
            assert_eq!(mark_starts(&LineTable::new(&lines))[..3], kept, "d = {d}");
            check_every_offset(&lines);
            let src = format!("{}\n{lines}", "y".repeat(299));
            let t = LineTable::new(&src);
            assert_eq!(mark_starts(&t)[..2], [0, 300], "d = {d}");
            assert_eq!(t.marks[2].start, 300 + kept[1], "d = {d}");
            check_every_offset(&src);
            // Not all ASCII: the same marks, the column steps too.
            check_every_offset(&format!("\u{e9}{}\n{lines}", "y".repeat(297)));
        }
        // A terminator whose bytes cross mark + 256: CR, LF, CRLF, LS and PS that begin 252 to
        // 256 bytes past the mark, so the next line starts 253 to 259 bytes past it.
        for brk in ["\r", "\n", "\r\n", "\u{2028}", "\u{2029}"] {
            for pad in 252..=256 {
                // The mark at 0, then a mark at 300.
                for head in [String::new(), format!("{}\n", "y".repeat(299))] {
                    let src = format!("{head}{}{brk}z\nz{brk}", "a".repeat(pad));
                    check_every_offset(&src);
                    let t = LineTable::new(&src);
                    let next = head.len() + pad + brk.len();
                    let kept = t.marks.iter().any(|m| m.start as usize == next);
                    assert_eq!(kept, pad + brk.len() >= LINE_MARK, "{brk:?} at {pad}");
                }
            }
        }
    }
}
