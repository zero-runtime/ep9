//! Win64 unwind data for x64 code (Microsoft "x64 exception handling").
//!
//! ```text
//!   RUNTIME_FUNCTION  begin:u32 | end:u32 | unwind_info:u32     RVAs from the table's range base
//!   UNWIND_INFO       ver=1|flags<<3 | prolog size | code count | frame reg | frame off<<4
//!                     codes, last prolog instruction first; padded to an even count
//!   UNWIND_CODE       prolog offset (end of the instruction) | op | info<<4 [| extra slots]
//! ```
//!
//! The epilogue needs no data: the unwinder recognizes `add rsp, n` / `lea rsp, ..`, pops and
//! `ret` by their bytes.
//!
//! The codes hold for 1 prologue, at `begin`. A text that a jump can enter at more places, each with
//! the state of the entry, needs more entries ([`function_table`]).

use std::ops::Range;

/// Register numbers in unwind codes and in the frame-register field.
pub mod reg {
    pub const RAX: u8 = 0;
    pub const RCX: u8 = 1;
    pub const RDX: u8 = 2;
    pub const RBX: u8 = 3;
    pub const RSP: u8 = 4;
    pub const RBP: u8 = 5;
    pub const RSI: u8 = 6;
    pub const RDI: u8 = 7;
    pub const R12: u8 = 12;
    pub const R13: u8 = 13;
    pub const R14: u8 = 14;
    pub const R15: u8 = 15;
}

const UWOP_PUSH_NONVOL: u8 = 0;
const UWOP_ALLOC_LARGE: u8 = 1;
const UWOP_ALLOC_SMALL: u8 = 2;
const UWOP_SET_FPREG: u8 = 3;
const UWOP_SAVE_NONVOL: u8 = 4;

const UNW_FLAG_CHAININFO: u8 = 4;
/// The length of an UNWIND_INFO that has no code and names its parent.
const CHAINED_LEN: usize = 4 + size_of::<RuntimeFunction>();

/// `IMAGE_RUNTIME_FUNCTION_ENTRY` (x64): one function. Addresses are offsets from the base of
/// the registered range.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RuntimeFunction {
    pub begin: u32,
    pub end: u32,
    /// Offset of the function's UNWIND_INFO; 4-byte aligned.
    pub unwind_info: u32,
}

/// Builds an UNWIND_INFO for a prolog. Call the methods in prolog order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnwindInfoBuilder {
    prolog_size: u8,
    frame_reg: u8,
    frame_offset: u8,
    /// One entry per prolog instruction: its slots (2 bytes each).
    ops: Vec<Vec<[u8; 2]>>,
}

impl UnwindInfoBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn op(&mut self, end: u8, op: u8, info: u8, extra: &[u16]) -> &mut Self {
        assert!(info < 16, "unwind op info is 4 bits");
        assert!(
            end >= self.prolog_size,
            "prolog instructions must be added in order"
        );
        let mut slots = vec![[end, op | (info << 4)]];
        slots.extend(extra.iter().map(|s| s.to_le_bytes()));
        self.ops.push(slots);
        self.prolog_size = end;
        self
    }

    /// `push reg`, which ends at prolog offset `end`.
    pub fn push_nonvol(&mut self, end: u8, reg: u8) -> &mut Self {
        self.op(end, UWOP_PUSH_NONVOL, reg, &[])
    }

    /// `sub rsp, size`. `size` is a non-zero multiple of 8.
    pub fn alloc(&mut self, end: u8, size: u32) -> &mut Self {
        assert!(
            size != 0 && size.is_multiple_of(8),
            "stack allocation is a non-zero multiple of 8"
        );
        if size <= 128 {
            self.op(end, UWOP_ALLOC_SMALL, (size / 8 - 1) as u8, &[])
        } else if size / 8 <= 0xffff {
            self.op(end, UWOP_ALLOC_LARGE, 0, &[(size / 8) as u16])
        } else {
            self.op(
                end,
                UWOP_ALLOC_LARGE,
                1,
                &[size as u16, (size >> 16) as u16],
            )
        }
    }

    /// `lea reg, [rsp + offset]` that makes `reg` the frame register. `offset` is a multiple of
    /// 16, at most 240.
    pub fn set_fpreg(&mut self, end: u8, reg: u8, offset: u8) -> &mut Self {
        assert!(
            offset.is_multiple_of(16) && offset <= 240,
            "frame offset is a multiple of 16, at most 240"
        );
        self.frame_reg = reg;
        self.frame_offset = offset / 16;
        self.op(end, UWOP_SET_FPREG, 0, &[])
    }

    /// `mov [rsp + offset], reg`. `offset` is a multiple of 8 below 512 KiB.
    pub fn save_nonvol(&mut self, end: u8, reg: u8, offset: u32) -> &mut Self {
        assert!(
            offset.is_multiple_of(8) && offset / 8 <= 0xffff,
            "save offset is a multiple of 8 below 512 KiB"
        );
        self.op(end, UWOP_SAVE_NONVOL, reg, &[(offset / 8) as u16])
    }

    /// The UNWIND_INFO bytes (version 1, no handler). Length is a multiple of 4.
    pub fn encode(&self) -> Vec<u8> {
        let slots: Vec<[u8; 2]> = self.ops.iter().rev().flatten().copied().collect();
        assert!(slots.len() <= 255, "too many unwind codes");
        let mut out = vec![
            1,
            self.prolog_size,
            slots.len() as u8,
            self.frame_reg | (self.frame_offset << 4),
        ];
        for s in &slots {
            out.extend_from_slice(s);
        }
        if slots.len() % 2 == 1 {
            out.extend_from_slice(&[0, 0]);
        }
        out
    }
}

/// The length of the unwind data that [`function_table`] gives.
pub fn data_len(info: &[u8], pads: &[Range<u32>], leaves: &[Range<u32>]) -> usize {
    info.len()
        + if pads.is_empty() && leaves.is_empty() {
            0
        } else {
            CHAINED_LEN
        }
}

/// The function table of 1 text of `text_len` bytes at the offset `at` (a multiple of 4) of the table's range,
/// and the unwind data for the place behind it, at the next multiple of 4. `info` is the UNWIND_INFO of the
/// prologue at offset 0. A jump from outside enters each of `pads` with the state of the entry, and the codes
/// of `info` hold at the same distance from its start: it is the prologue again, or a shorter text for which
/// they say the truth. Each range in `leaves` holds leaf routines (entered by `call` and exited by `ret` with
/// no frame of their own) and gets no `RUNTIME_FUNCTION` entry, so the Win64 leaf rule pops the return address
/// back into the enclosing function before unwinding its frame. The table counts from the start of its range,
/// the picture from the text:
///
/// ```text
///  0 .. P1           info        the prologue, then text with the whole frame
///  P1 .. Q1          info        a pad: exact between its instructions too
///  Q1 .. L1          chained     text with the whole frame: all codes of the first entry
///  L1 .. L2          (none)      leaf routines: Win64 leaf rule pops [RSP] into the enclosing frame
///  L2 .. text_len    chained     cold blocks with the whole frame
/// ```
///
/// A chained entry is a part of the first one, so a jump between them is no end of a function for the
/// unwinder. A jump into a pad or a leaf range would be one: no return address may stand in front of it.
/// `None` if `pads` or `leaves` are not in text order, overlap, leave the text, are empty, a pad is longer
/// than the prologue, a leaf starts inside the prologue, or an offset has no 32 bits.
pub fn function_table(
    at: usize,
    text_len: usize,
    info: &[u8],
    pads: &[Range<u32>],
    leaves: &[Range<u32>],
) -> Option<(Vec<RuntimeFunction>, Vec<u8>)> {
    let end = u32::try_from(text_len).ok()?;
    let at = u32::try_from(at).ok()?;
    let prologue = u32::from(*info.get(1)?);
    let own = at.checked_add(end)?.checked_next_multiple_of(4)?;
    let chained = own.checked_add(u32::try_from(info.len()).ok()?)?;
    let part = |begin: u32, end: u32, unwind_info| RuntimeFunction {
        begin: at + begin,
        end: at + end,
        unwind_info,
    };
    #[derive(Clone, Copy)]
    enum Special {
        Pad,
        Leaf,
    }
    let mut specials = Vec::with_capacity(pads.len() + leaves.len());
    let (mut pi, mut li) = (0, 0);
    while pi < pads.len() || li < leaves.len() {
        let pick_pad = match (pads.get(pi), leaves.get(li)) {
            (Some(p), Some(l)) => p.start <= l.start,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => unreachable!(),
        };
        let (r, kind) = if pick_pad {
            let p = &pads[pi];
            pi += 1;
            (p, Special::Pad)
        } else {
            let l = &leaves[li];
            li += 1;
            (l, Special::Leaf)
        };
        let len = r.end.checked_sub(r.start)?;
        if r.start == 0 || len == 0 || r.end > end {
            return None;
        }
        match kind {
            Special::Pad if len > prologue => return None,
            Special::Leaf if r.start < prologue => return None,
            _ => {}
        }
        if let Some(&(_, prev_end, _)) = specials.last()
            && r.start < prev_end
        {
            return None;
        }
        specials.push((r.start, r.end, kind));
    }
    let first_end = specials.first().map_or(end, |&(s, _, _)| s);
    let first = part(0, first_end, own);
    let mut entries = vec![first];
    for (i, &(start, stop, kind)) in specials.iter().enumerate() {
        let next = specials.get(i + 1).map_or(end, |&(s, _, _)| s);
        if matches!(kind, Special::Pad) {
            entries.push(part(start, stop, own));
        }
        if stop < next {
            entries.push(part(stop, next, chained));
        }
    }
    let mut data = info.to_vec();
    if !specials.is_empty() {
        // Version 1, no prologue and no code; the frame register as in the parent.
        data.extend_from_slice(&[1 | UNW_FLAG_CHAININFO << 3, 0, 0, *info.get(3)?]);
        for word in [first.begin, first.end, first.unwind_info] {
            data.extend_from_slice(&word.to_le_bytes());
        }
    }
    Some((entries, data))
}
