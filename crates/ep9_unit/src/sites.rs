//! The site table of one native body: one list of (pc offset, bytecode offset) pairs with no
//! absolute address (P13:842 note (11)). Offset -> pc gives each `JumpLoop` target and each
//! handler entry (note (10)); pc -> offset serves a sampler and the jitdump and perf map lines.
//!
//! **Form 1: the H24 "AOT parts" and H35 fill (H38 S3, D4).** One form for T1 code objects
//! (H38 D4: "T1 builds its table in that one form") and for unit text (H35 `rodata`: the
//! pc->bytecode map), so A3 adds no second form. The reader lives here, in the H35 crate, so
//! a loader that links no JIT crate reads the same bytes (route MC-w63-4; the jitless `ep9`
//! never links `ep9_baseline`, H38 R6). How a unit points at the table of a variant is an A3
//! writer form (the function table or an extension section), not this module.
//!
//! ```text
//!   table    = version:u8 (1) | section*
//!   section  = tag:u8 | len:uleb | payload (len bytes)       each tag at most once
//!   tag 1    = positions: count:uleb (1 or more) | (pc delta:uleb, offset delta:sleb) * count
//!                pc from the code start, strictly rising (the first delta may be 0);
//!                offset from 0, each one a u32
//!   tag 2    = stack maps: reserved. H38 R9: CodeDesc stack maps are empty in v1, so the
//!              builder has no API for it and the reader refuses it
//!   other    = refused
//!   leb      = the shortest form only (one table has one encoding: the H35 canonical rule)
//! ```
//!
//! A table with no site is the version byte alone. A new section tag or a new version is a
//! fill of H24 "AOT parts" and H35 before the A3 gate; the reader refuses each form it does
//! not know (H38 S3 test: "the reader refuses an unknown tag").

use std::fmt;

/// The tag of the positions section.
pub const TAG_POSITIONS: u8 = 1;
/// The tag of the stack-map section: reserved, refused in v1 (H38 R9).
pub const TAG_STACK_MAPS: u8 = 2;
/// The version byte of form 1.
pub const VERSION: u8 = 1;

/// Why the builder or the reader refuses a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteError {
    /// The first byte is not [`VERSION`] (the byte found).
    Version(u8),
    /// A section tag that this reader does not know (the tag).
    UnknownTag(u8),
    /// A stack-map section: CodeDesc stack maps are empty in v1 (H38 R9).
    StackMaps,
    /// The same tag twice (the tag).
    Duplicate(u8),
    /// The bytes end inside a field or a section.
    Truncated,
    /// A section's payload has bytes after its last field.
    Trailing,
    /// A pc that does not rise above the one before it.
    PcNotRising,
    /// A pc or a bytecode offset outside u32.
    Range,
    /// A leb with more bytes than its value needs, or a positions section with no pair:
    /// a second encoding of a table (the H35 canonical rule).
    NotCanonical,
    /// A pc at or after the end of the code (the code length that
    /// [`SiteTable::check_code_len`] takes).
    PcOutside,
}

impl fmt::Display for SiteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SiteError::Version(v) => write!(f, "site table version {v} (this reader reads 1)"),
            SiteError::UnknownTag(t) => write!(f, "unknown site table section tag {t}"),
            SiteError::StackMaps => {
                f.write_str("a stack-map section (CodeDesc stack maps are empty in v1, H38 R9)")
            }
            SiteError::Duplicate(t) => write!(f, "site table section tag {t} twice"),
            SiteError::Truncated => f.write_str("the site table ends inside a field"),
            SiteError::Trailing => f.write_str("a site table section has trailing bytes"),
            SiteError::PcNotRising => f.write_str("a site pc does not rise"),
            SiteError::Range => f.write_str("a site pc or bytecode offset is outside u32"),
            SiteError::NotCanonical => {
                f.write_str("a site table field is not in its shortest form")
            }
            SiteError::PcOutside => f.write_str("a site pc is at or after the end of the code"),
        }
    }
}

impl std::error::Error for SiteError {}

fn put_uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0) {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A reader over bytes.
struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Result<u8, SiteError> {
        let v = *self.b.get(self.at).ok_or(SiteError::Truncated)?;
        self.at += 1;
        Ok(v)
    }

    /// A uleb that fits a u64 (at most 10 bytes), in its shortest form.
    fn uleb(&mut self) -> Result<u64, SiteError> {
        let mut v = 0u64;
        for i in 0..10 {
            let b = self.byte()?;
            let low = u64::from(b & 0x7f);
            if i == 9 && low > 1 {
                return Err(SiteError::Range);
            }
            v |= low << (7 * i);
            if b & 0x80 == 0 {
                // A last byte of 0 after a first byte adds nothing: a longer form.
                if i > 0 && b == 0 {
                    return Err(SiteError::NotCanonical);
                }
                return Ok(v);
            }
        }
        Err(SiteError::Range)
    }

    /// A sleb that fits an i64 (at most 10 bytes), in its shortest form.
    fn sleb(&mut self) -> Result<i64, SiteError> {
        let start = self.at;
        let v = self.sleb_any()?;
        // The shortest form is the one the builder writes: compare the lengths.
        let mut short = Vec::new();
        put_sleb(&mut short, v);
        if short.len() != self.at - start {
            return Err(SiteError::NotCanonical);
        }
        Ok(v)
    }

    fn sleb_any(&mut self) -> Result<i64, SiteError> {
        let mut v = 0i64;
        let mut shift = 0;
        loop {
            let b = self.byte()?;
            if shift == 63 && !matches!(b & 0x7f, 0 | 0x7f) {
                return Err(SiteError::Range);
            }
            v |= i64::from(b & 0x7f) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && b & 0x40 != 0 {
                    v |= -1i64 << shift;
                }
                return Ok(v);
            }
            if shift > 63 {
                return Err(SiteError::Range);
            }
        }
    }

    fn done(&self) -> bool {
        self.at == self.b.len()
    }
}

/// Builds the bytes of one table (form 1). Pairs come in pc order.
#[derive(Clone, Debug, Default)]
pub struct SiteTableBuilder {
    pairs: Vec<(u32, u32)>,
}

impl SiteTableBuilder {
    /// An empty table.
    pub fn new() -> SiteTableBuilder {
        SiteTableBuilder::default()
    }

    /// Adds the site at `pc` (an offset from the code start) for bytecode offset `offset`.
    /// `pc` must rise above the pc before it ([`SiteError::PcNotRising`]).
    pub fn push(&mut self, pc: u32, offset: u32) -> Result<(), SiteError> {
        if let Some(&(last, _)) = self.pairs.last()
            && pc <= last
        {
            return Err(SiteError::PcNotRising);
        }
        self.pairs.push((pc, offset));
        Ok(())
    }

    /// The table bytes: the version and, if a pair was pushed, the positions section. Each
    /// leb is in its shortest form, so one table has one encoding.
    pub fn finish(&self) -> Vec<u8> {
        let mut out = vec![VERSION];
        if self.pairs.is_empty() {
            return out;
        }
        let mut payload = Vec::new();
        put_uleb(&mut payload, self.pairs.len() as u64);
        let (mut pc, mut off) = (0u32, 0u32);
        for &(p, o) in &self.pairs {
            put_uleb(&mut payload, u64::from(p - pc));
            put_sleb(&mut payload, i64::from(o) - i64::from(off));
            (pc, off) = (p, o);
        }
        out.push(TAG_POSITIONS);
        put_uleb(&mut out, payload.len() as u64);
        out.extend_from_slice(&payload);
        out
    }
}

/// A read table: the (pc offset, bytecode offset) pairs in pc order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteTable {
    pairs: Vec<(u32, u32)>,
}

impl SiteTable {
    /// Reads table bytes; refuses each form the module doc does not give.
    pub fn parse(bytes: &[u8]) -> Result<SiteTable, SiteError> {
        let mut c = Cursor { b: bytes, at: 0 };
        let v = c.byte()?;
        if v != VERSION {
            return Err(SiteError::Version(v));
        }
        let mut pairs = Vec::new();
        let mut seen = false;
        while !c.done() {
            let tag = c.byte()?;
            let len = usize::try_from(c.uleb()?).map_err(|_| SiteError::Truncated)?;
            let end = c.at.checked_add(len).ok_or(SiteError::Truncated)?;
            let payload = bytes.get(c.at..end).ok_or(SiteError::Truncated)?;
            c.at = end;
            match tag {
                TAG_POSITIONS if seen => return Err(SiteError::Duplicate(tag)),
                TAG_POSITIONS => {
                    seen = true;
                    pairs = positions(payload)?;
                }
                TAG_STACK_MAPS => return Err(SiteError::StackMaps),
                _ => return Err(SiteError::UnknownTag(tag)),
            }
        }
        Ok(SiteTable { pairs })
    }

    /// Checks that each pc is inside code of `code_len` bytes: a loader checks a table
    /// against the text range of its body before it uses a pc.
    pub fn check_code_len(&self, code_len: u32) -> Result<(), SiteError> {
        match self.pairs.last() {
            Some(&(pc, _)) if pc >= code_len => Err(SiteError::PcOutside),
            _ => Ok(()),
        }
    }

    /// The lowest pc with bytecode offset `offset`: the loop entry and the handler entry
    /// (P13:842 note (10)).
    pub fn pc_of(&self, offset: u32) -> Option<u32> {
        self.pairs
            .iter()
            .find(|&&(_, o)| o == offset)
            .map(|&(p, _)| p)
    }

    /// The bytecode offset of the last site at or before `pc` (a sampler or a jitdump line).
    pub fn offset_of(&self, pc: u32) -> Option<u32> {
        let i = self.pairs.partition_point(|&(p, _)| p <= pc);
        i.checked_sub(1).map(|i| self.pairs[i].1)
    }

    /// The (pc, bytecode offset) pairs in pc order.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.pairs.iter().copied()
    }

    /// The number of sites.
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// True if the table has no site.
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

/// The pairs of a positions payload.
fn positions(payload: &[u8]) -> Result<Vec<(u32, u32)>, SiteError> {
    let mut c = Cursor { b: payload, at: 0 };
    let count = c.uleb()?;
    // No site is the version byte alone, never an empty section (one encoding).
    if count == 0 {
        return Err(SiteError::NotCanonical);
    }
    // Each pair takes at least 2 bytes: a count above that is a truncated payload.
    if count > (payload.len() / 2) as u64 {
        return Err(SiteError::Truncated);
    }
    let mut pairs = Vec::with_capacity(count as usize);
    let (mut pc, mut off) = (0i64, 0i64);
    for i in 0..count {
        let dp = c.uleb()?;
        if i > 0 && dp == 0 {
            return Err(SiteError::PcNotRising);
        }
        let dp = i64::try_from(dp).map_err(|_| SiteError::Range)?;
        pc = pc.checked_add(dp).ok_or(SiteError::Range)?;
        off = off.checked_add(c.sleb()?).ok_or(SiteError::Range)?;
        let p = u32::try_from(pc).map_err(|_| SiteError::Range)?;
        let o = u32::try_from(off).map_err(|_| SiteError::Range)?;
        pairs.push((p, o));
    }
    if !c.done() {
        return Err(SiteError::Trailing);
    }
    Ok(pairs)
}
