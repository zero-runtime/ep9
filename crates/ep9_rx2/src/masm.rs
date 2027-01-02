//! The operations that [`crate::lower`] asks of a CPU. Each backend (`a64.rs`,
//! `x64.rs`) keeps the state of the matcher in fixed registers:
//!
//! | Role | aarch64 | x86-64 |
//! |---|---|---|
//! | the [`crate::frame::Call`] record | x0 | rbx |
//! | the first unit of the subject | x1 | r8 |
//! | the position, in units | w2 | r9d |
//! | the length, in units | w3 | esi |
//! | the loaded unit or units | w4 | edx |
//! | the next free entry of the backtrack stack | x5 | r10 |
//! | the end of the room for pushes | x6 | `[rbx + ROOM]` |
//! | the registers of the pattern | x7 | r11 |
//! | the ticks to the next poll | w8 | edi |
//! | the upper half of the code addresses | x14 | `[rbx + HIGH]` |
//! | the word class map | x15 | `[rbx + WORDS]` |
//! | scratch | x9 to x13, x16, x17 | rax, rcx |
//!
//! No register here but rbx (and rsi and rdi on Windows) is one that a function has to keep, so the
//! entry and the exit are short: most execs are. The host call ([`Masm::call_host`]) is the one
//! place that saves the state, in the record; it is on no hot path.

use ep9_masm::{CodeDesc, Label};
use ep9_rx1::interpreter::native::Case;

/// A condition after a compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cond {
    Eq,
    Ne,
    /// Unsigned below.
    Lo,
    /// Unsigned above or equal.
    Hs,
    /// Unsigned below or equal.
    Ls,
    /// Unsigned above.
    Hi,
    /// Signed below.
    Lt,
    /// Signed below or equal.
    Le,
    /// Signed above or equal.
    Ge,
}

/// What the machine code asks of the host ([`crate::enter`]): a kind in the top bits, and an index
/// or the parts of a back reference in the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The ticks are used up.
    Poll,
    /// More room for pushes.
    Grow,
    /// The rest of the scan with this index.
    Scan(u32),
    /// The rest of the table scan of the masked scan with this index.
    ScanMasked(u32),
    /// The turns of the loop with this index that change nothing.
    Skip(u32),
    /// The same, after a step back.
    SkipBack(u32),
    /// A back reference.
    BackRef { r: u16, case: Case, backward: bool },
}

/// The two kinds of an [`Ask`] that come the most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Near {
    Scan(u32),
    Skip(u32),
}

/// The bits of an [`Ask`] under its kind.
const ARGUMENT_BITS: u32 = 28;

impl Ask {
    /// The word that the code passes; `None` for an index that does not fit.
    pub(crate) fn to_word(self) -> Option<u32> {
        let (kind, argument) = match self {
            Ask::Poll => (0, 0),
            Ask::Grow => (1, 0),
            Ask::Scan(i) => (2, i),
            Ask::ScanMasked(i) => (3, i),
            Ask::Skip(i) => (4, i),
            Ask::SkipBack(i) => (5, i),
            Ask::BackRef { r, case, backward } => {
                let case = match case {
                    Case::Exact => 0,
                    Case::Ignore => 1,
                    Case::IgnoreUnicode => 2,
                };
                (6, u32::from(r) | case << 16 | u32::from(backward) << 18)
            }
        };
        (argument >> ARGUMENT_BITS == 0).then_some(kind << ARGUMENT_BITS | argument)
    }

    /// The word of an [`Ask::Scan`] or an [`Ask::Skip`].
    #[inline(always)]
    pub(crate) fn from_word_near(word: u32) -> Option<Near> {
        let i = word & ((1 << ARGUMENT_BITS) - 1);
        match word >> ARGUMENT_BITS {
            2 => Some(Near::Scan(i)),
            4 => Some(Near::Skip(i)),
            _ => None,
        }
    }

    /// The inverse of [`Ask::to_word`].
    pub(crate) fn from_word(word: u32) -> Ask {
        let i = word & ((1 << ARGUMENT_BITS) - 1);
        match word >> ARGUMENT_BITS {
            0 => Ask::Poll,
            1 => Ask::Grow,
            2 => Ask::Scan(i),
            3 => Ask::ScanMasked(i),
            4 => Ask::Skip(i),
            5 => Ask::SkipBack(i),
            6 => Ask::BackRef {
                r: i as u16,
                case: match i >> 16 & 3 {
                    0 => Case::Exact,
                    1 => Case::Ignore,
                    _ => Case::IgnoreUnicode,
                },
                backward: i >> 18 & 1 != 0,
            },
            kind => unreachable!("the kind {kind} of an ask"),
        }
    }
}

/// What the entry and the host stub of a lowered program need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EntryInfo {
    /// Direct leaf calling convention: `(subject, pos_len, registers, stack) -> u32`.
    pub(crate) leaf: bool,
    /// Uses the backtrack stack.
    pub(crate) stack: bool,
    /// Uses `pop_code` (`Backtrack`).
    pub(crate) pop_code: bool,
    /// Uses the word class map (`\w` / `\W`).
    pub(crate) words: bool,
    /// Reads the loaded unit before any load on entry.
    pub(crate) entry_unit: bool,
}

/// The test of an inline SIMD scan loop.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SimdUntil {
    /// Matches unit `c`.
    Char(u32),
    /// Matches `(unit & mask) == c`.
    CharAnd(u32, u32),
    /// Matches `unit == a || unit == b`.
    Chars(u32, u32),
    /// Matches a unit whose mod-128 bit is set in the 16-byte table (`table`, `bit_mask_lut`).
    #[cfg(target_arch = "aarch64")]
    InTable(Label, Label),
}

/// The text of one object, and where its code ends (the tables come after it).
#[derive(Debug)]
pub(crate) struct Text {
    pub(crate) desc: CodeDesc,
    /// The bytes of code.
    pub(crate) code: usize,
    /// The offset of the epilogue, the last code of the text. The unwind data of Windows does not
    /// name it: the system finds an epilogue by its instructions.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) epilogue: usize,
    /// Uses the direct leaf ABI (no `Call` record).
    pub(crate) leaf: bool,
    /// First register that may need `-1` initialization before a run.
    pub(crate) clear_from: usize,
    /// Exclusive end of registers that may need `-1` initialization before a run.
    pub(crate) clear_to: usize,
    /// Needs `call.unit` populated at entry.
    pub(crate) entry_unit: bool,
    /// Uses the backtrack stack.
    pub(crate) uses_stack: bool,
}

/// A CPU backend. A `compare_*` function sets the flags for the next [`Masm::jump_if`]; nothing
/// may come between the two.
pub(crate) trait Masm: Sized {
    /// The bytes written so far.
    fn offset(&self) -> usize;
    fn new_label(&mut self) -> Label;
    fn bind(&mut self, label: Label);
    fn jump(&mut self, to: Label);
    fn jump_if(&mut self, cond: Cond, to: Label);

    /// The entry of the text.
    fn prologue(&mut self, info: EntryInfo);
    /// Ends the run with this code.
    fn exit(&mut self, code: u32);
    /// The shared parts at the end of the code: the host call and the epilogue.
    fn finish(self) -> Option<(Self, usize)>;
    /// The object: data tables and PC-relative jump tables after the code, each one at its label.
    #[allow(clippy::too_many_arguments)]
    fn into_text(
        self,
        epilogue: usize,
        tables: &[(Label, [u8; 128])],
        raw_tables: &[(Label, [u8; 16])],
        byte_tables: &[(Label, [u8; 256])],
        jump_tables: &[(Label, Vec<Label>)],
        clear: (usize, usize),
    ) -> Option<Text>;

    /// Multi-way dispatch on `UNIT` using a 256-byte `class_table` (0..k) and a PC-relative
    /// 32-bit `jump_table` of length `k`. In two-byte mode, `UNIT > 0xff` jumps to `above`.
    fn switch_unit(&mut self, class_table: Label, jump_table: Label, above: Label);

    /// Whether a 256-byte class + indirect jump table dispatch outperforms conditional branches
    /// on this backend (indirect jumps incur heavier BTB misprediction on x86-64 tokenizers).
    fn prefers_switch(&self) -> bool {
        true
    }

    /// Tight character-class loop starting at `POSITION`: loads 1 unit at offset 0 (jumping to
    /// `eof` when `POSITION >= LENGTH`), loops while `table[UNIT] == 0`, and jumps to `leave`
    /// with `UNIT` loaded when `table[UNIT] != 0`. In two-byte mode, `UNIT > 0xff` stays when
    /// `above_stays` else jumps to `leave`. If `skip_ask` is `Some`, invokes host skip every
    /// `skip_mask + 1` ticks; otherwise polls every `TICKS` iterations via `poll_ask`.
    #[allow(clippy::too_many_arguments)]
    fn class_loop(
        &mut self,
        table: Label,
        eof: Label,
        leave: Label,
        above_stays: bool,
        skip_ask: Option<u32>,
        skip_mask: u32,
        poll_ask: u32,
    );

    /// Inline exact forward backreference for register pair `(r, r + 1)`. Jumps to `to` on
    /// mismatch, to `slow` when the host must handle a long span, and falls through on match.
    /// Must preserve `UNIT`.
    fn not_back_ref_exact(&mut self, r: u16, to: Label, slow: Label);

    /// Inline SIMD scan before `scalar` for `can_scan(cp, 1, bounds)`. Returns `true` if emitted.
    #[allow(clippy::too_many_arguments)]
    fn scan_simd(
        &mut self,
        until: SimdUntil,
        cp: i32,
        bounds: i32,
        hit: Label,
        scalar: Label,
        poll_ask: u32,
    ) -> bool;

    /// Tight hoisted strided table scan for `by >= 2 && bounds >= 0`. Returns `true` if emitted.
    #[allow(clippy::too_many_arguments)]
    fn scan_strided_table(
        &mut self,
        table: Label,
        cp: i32,
        by: i32,
        bounds: i32,
        hit: Label,
        miss: Label,
        poll_ask: u32,
    ) -> bool;

    /// Asks the host; after it the flags are those of a compare of the answer with 0.
    fn call_host(&mut self, ask: u32);
    /// One tick; [`Cond::Eq`]: it was the last one.
    fn tick(&mut self);
    /// One tick; [`Cond::Eq`]: `mask` and the ticks left have no bit in common (so also at the last
    /// one).
    fn tick_masked(&mut self, mask: u32);

    fn advance(&mut self, by: i32);
    /// The position + `cp` with the length: [`Cond::Hs`] is outside the subject.
    fn compare_place(&mut self, cp: i32);
    /// Jumps if the position + `cp` is the start of the subject (or if not).
    fn jump_at_start(&mut self, cp: i32, at_start: bool, to: Label);
    /// The position with the length.
    fn compare_position_length(&mut self);
    /// The position = the length - `cp`.
    fn position_from_end(&mut self, cp: i32);
    /// The units left, with `n` (signed).
    fn compare_left(&mut self, n: i32);

    /// Loads 1, 2 or 4 units at the position + `cp`, which are in the subject.
    fn load(&mut self, units: u8, cp: i32);
    fn compare_unit(&mut self, with: u32);
    /// `unit & mask` with `with`.
    fn compare_unit_and(&mut self, mask: u32, with: u32);
    /// `(unit - minus) & mask` with `with`.
    fn compare_unit_minus_and(&mut self, minus: u32, mask: u32, with: u32);
    /// [`Cond::Ls`]: `from <= unit <= last`.
    fn compare_unit_range(&mut self, from: u32, last: u32);
    /// Jumps if the entry of the unit modulo 128 in the table is set (or if not).
    fn jump_table(&mut self, table: Label, set: bool, to: Label);
    /// Jumps if the unit, which is below 256, is in the word class (or if not).
    fn jump_word(&mut self, word: bool, to: Label);

    fn set_register(&mut self, r: u16, v: i32);
    /// Registers `from..=to` = -1.
    fn clear_registers(&mut self, from: u16, to: u16);
    fn advance_register(&mut self, r: u16, by: i32);
    fn position_to_register(&mut self, r: u16, cp: i32);
    fn register_to_position(&mut self, r: u16);
    fn compare_register(&mut self, r: u16, v: i32);
    fn compare_register_position(&mut self, r: u16);

    /// [`Cond::Hs`]: no room for [`crate::frame::ROOM_ENTRIES`] pushes.
    fn compare_room(&mut self);
    fn push_position(&mut self);
    fn push_register(&mut self, r: u16);
    /// Pushes the place `to` in the code.
    fn push_code(&mut self, to: Label);
    fn pop_position(&mut self);
    fn pop_register(&mut self, r: u16);
    /// Pops a place in the code and goes there.
    fn pop_code(&mut self);
    /// Register `r` = the entries on the stack.
    fn stack_to_register(&mut self, r: u16);
    /// The stack has as many entries as register `r` says, not more than now (debug builds stop the
    /// process else).
    fn register_to_stack(&mut self, r: u16);
    /// The top entry with the position.
    fn compare_top_position(&mut self);
    fn drop_top(&mut self);
    /// Stops the process if the stack is empty (debug builds: a fault of the code generator).
    fn assert_not_empty(&mut self);
}
