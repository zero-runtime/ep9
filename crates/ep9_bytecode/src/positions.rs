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
    let mut out = Vec::new();
    let mut at = 0usize;
    let (mut off, mut src) = (0u32, 0u32);
    while at < bytes.len() {
        let d_off = read_uleb(bytes, &mut at).ok_or(PositionTableError::Malformed)?;
        let packed = read_uleb(bytes, &mut at).ok_or(PositionTableError::Malformed)?;
        if !out.is_empty() && d_off == 0 {
            return Err(PositionTableError::NotIncreasing);
        }
        let d_off = u32::try_from(d_off).map_err(|_| PositionTableError::Malformed)?;
        off = off
            .checked_add(d_off)
            .ok_or(PositionTableError::Malformed)?;
        let d_src = unzigzag(packed >> 1);
        let s = i64::from(src)
            .checked_add(d_src)
            .ok_or(PositionTableError::Malformed)?;
        src = u32::try_from(s).map_err(|_| PositionTableError::Malformed)?;
        out.push(PositionEntry {
            bytecode_offset: off,
            source_offset: src,
            is_statement: packed & 1 == 1,
        });
    }
    Ok(out)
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

/// The line starts and UTF-16 column steps of one source text. It does not borrow the text, so
/// the owner of the text can keep both (`ep9_vm` keeps one per loaded unit and builds it at the
/// unit's first stack text). [`SourceLines`] is this table with its text.
///
/// ```text
/// starts  [0, s1, s2, ...]          byte offset of each line start: after LF, CR, CRLF,
///                                   U+2028 and U+2029
/// blocks  [0, u(256), u(512), ...]  u(n) = UTF-16 units of the bytes 0..n, one entry per
///                                   COLUMN_BLOCK bytes; empty when the text is all ASCII
/// line_column(offset)
///   line   = the number of line starts <= offset              (binary search)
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
/// Size: the struct (40 bytes on a 64-bit target), 4 bytes per line, and 4 bytes per
/// `COLUMN_BLOCK` (256) bytes of text when the text has a byte that is not ASCII. Lines that
/// start past byte `u32::MAX` are not kept: a `u32` offset never reaches them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineTable {
    /// Byte offset of each line start; `starts[0] == 0`.
    starts: Box<[u32]>,
    /// `blocks[k]` = UTF-16 units of the bytes `0..k * COLUMN_BLOCK`, for `k` in
    /// `0..=min(len, u32::MAX) / COLUMN_BLOCK`. Empty for an all-ASCII text.
    blocks: Box<[u32]>,
    /// Length of the text in bytes (a debug check that the caller passes the same text).
    len: usize,
}

impl LineTable {
    /// Scans `source` once: its line terminators, then (for a text that is not all ASCII) the
    /// UTF-16 units of each `COLUMN_BLOCK` bytes.
    pub fn new(source: &str) -> Self {
        let bytes = source.as_bytes();
        let mut starts = vec![0u32];
        // A line start past u32::MAX is dropped: no u32 offset reaches it.
        let mut push = |start: usize| {
            if let Ok(s) = u32::try_from(start) {
                starts.push(s);
            }
        };
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => push(i + 1),
                // CRLF is one terminator: the LF arm records the line start.
                b'\r' if bytes.get(i + 1) != Some(&b'\n') => push(i + 1),
                // U+2028 and U+2029 are E2 80 A8 and E2 80 A9 in UTF-8.
                0xE2 if bytes.get(i + 1) == Some(&0x80)
                    && matches!(bytes.get(i + 2), Some(0xA8 | 0xA9)) =>
                {
                    i += 2;
                    push(i + 1);
                }
                _ => {}
            }
            i += 1;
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
            starts: starts.into_boxed_slice(),
            blocks,
            len: bytes.len(),
        }
    }

    /// Line and UTF-16 column of byte `offset` of `source`, the text this table was built
    /// from. An offset past the end, or inside a UTF-8 sequence, moves back to the previous
    /// character boundary.
    pub fn line_column(&self, source: &str, offset: u32) -> LineColumn {
        debug_assert_eq!(source.len(), self.len, "not the text of this line table");
        let mut offset = (offset as usize).min(source.len());
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        // starts[0] == 0, so the partition point is at least 1.
        let line = self.starts.partition_point(|&s| s as usize <= offset);
        let line_start = self.starts[line - 1] as usize;
        let units = self.units(source.as_bytes(), line_start, offset);
        LineColumn {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            column: u32::try_from(units + 1).unwrap_or(u32::MAX),
        }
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
    bytes
        .iter()
        .map(|&b| usize::from(b & 0xC0 != 0x80) + usize::from(b >= 0xF0))
        .sum()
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

    fn lc(t: &LineTable, src: &str, offset: u32) -> (u32, u32) {
        let p = t.line_column(src, offset);
        (p.line, p.column)
    }

    /// Every offset of `src` (and a few past its end): the table, `SourceLines` and the
    /// reference agree.
    fn check_every_offset(src: &str) {
        let t = LineTable::new(src);
        let lines = SourceLines::new(src);
        for o in 0..=u32::try_from(src.len()).unwrap() + 3 {
            let want = reference(src, o);
            assert_eq!(lc(&t, src, o), want, "offset {o} of {src:?}");
            let p = lines.line_column(o);
            assert_eq!((p.line, p.column), want, "SourceLines, offset {o}");
        }
        assert_eq!(lc(&t, src, u32::MAX), reference(src, u32::MAX));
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
        assert_eq!(t.starts.len(), 5, "CRLF is one terminator");
        // U+2028 and U+2029 are 3 bytes and 1 unit each; neither is in an ASCII text.
        assert!(!t.blocks.is_empty());
        check_every_offset(src);
        check_every_offset("\r\n\r\n\n\r\r\u{2028}\u{2029}\r");
        // E2 80 xx that is not LS or PS ends no line (U+2027, U+202A).
        let src = "a\u{2027}b\u{202A}c";
        assert_eq!(LineTable::new(src).starts.len(), 1);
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
        assert_eq!(t.starts.len(), 91);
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
        // 4 bytes per line start; 4 bytes per COLUMN_BLOCK bytes of a text that is not all
        // ASCII, none for an ASCII one.
        let ascii = "line\n".repeat(1_000);
        let t = LineTable::new(&ascii);
        assert_eq!((t.starts.len(), t.blocks.len()), (1_001, 0));
        let wide = format!("{ascii}\u{e9}");
        let t = LineTable::new(&wide);
        assert_eq!(t.starts.len(), 1_001);
        assert_eq!(t.blocks.len(), wide.len() / COLUMN_BLOCK + 1);
        // 2 boxed slices and a length: 40 bytes on a 64-bit target.
        let word = core::mem::size_of::<usize>();
        assert_eq!(core::mem::size_of::<LineTable>(), 5 * word);
    }
}
