//! The decode step between the bytecode and the interpreter (ep9 only: V8 reads its bytes at each
//! step). One pass turns the bytes of a [`Code`] into a list of [`Op`]s, once per code. It makes the lists
//! in the arena of the compile (the steps in parts); what stays is one copy of each, of its exact size.
//!
//! ```text
//! bytes   [bc][ ][cp:i16][bounds:i32][label:u32] ...   V8's layout: goldens, disassembler, verify
//!   | decode (once, when the code is made)
//! steps   Step{op, to}  Step{op, to} ...               16 bytes each, operands in place
//!         scans: [Scan]     masked: [Masked] ...       the big ones, by index
//! ```
//!
//! - A jump target is the index of a step. The pass writes each target as its byte offset, and one
//!   loop at the end maps them all. A target that is not the start of a bytecode has no index and
//!   panics there (a code generator bug), so the interpreter checks nothing but `steps[pc]`.
//! - Bytecodes that differ only in the width of an operand become one op: the tests for 1, 2 and 4
//!   units compare the same `u32`.
//! - A load whose bounds check is for the last unit it reads needs one check, not two.

use ep9_mem::{AVec, Arena};

use super::skip::{self, Skip};
use super::{BIT_TABLE_BYTES, StandardCharacterSet, reads};
use crate::bytecode::{Bytecode as B, Code, OperandType};
use crate::memory;

/// The index of a step.
pub type To = u32;

/// One step of the interpreter: an op, and the target of its jump (0 for an op with none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub op: Op,
    pub to: To,
}

const _: () = assert!(size_of::<Step>() == 16);

/// What a step does. "Jumps" means: to [`Step::to`]; with no jump the next step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    PushPosition,
    /// Pushes [`Step::to`].
    PushBacktrack,
    PushRegister(u16),
    PopPosition,
    PopRegister(u16),
    SetRegister {
        r: u16,
        v: i32,
    },
    /// Registers `from..=to` become -1.
    ClearRegisters {
        from: u16,
        to: u16,
    },
    AdvanceRegister {
        r: u16,
        by: i16,
    },
    /// Register `r` = the position + `cp`.
    PositionToRegister {
        r: u16,
        cp: i16,
    },
    RegisterToPosition(u16),
    StackToRegister(u16),
    RegisterToStack(u16),
    Backtrack,
    Fail,
    Succeed,
    Advance(i16),
    GoTo,
    AdvanceGoTo(i16),
    /// If the position is on top of the stack: pops it and jumps.
    FixedLengthLoop,
    /// Loads 1, 2 or 4 units at the position + the operand; jumps if they are not all in the subject.
    Load1(i16),
    Load2(i16),
    Load4(i16),
    /// The same with a bounds check of another place, then a read that is known to fit.
    LoadChecked {
        units: u8,
        cp: i16,
        bounds: i32,
    },
    LoadUnchecked {
        units: u8,
        cp: i16,
    },
    /// Jumps if the loaded units are these.
    Is(u32),
    IsNot(u32),
    IsAfterAnd {
        chars: u32,
        mask: u32,
    },
    IsNotAfterAnd {
        chars: u32,
        mask: u32,
    },
    IsNotAfterMinusAnd {
        c: u16,
        minus: u16,
        mask: u16,
    },
    InRange {
        from: u16,
        last: u16,
    },
    NotInRange {
        from: u16,
        last: u16,
    },
    /// Jumps if the bit of the unit modulo 128 is set in this table of [`Ops::tables`].
    InTable(u32),
    Less(u16),
    Greater(u16),
    /// Jumps if the unit is not in the standard class.
    NotInClass(StandardCharacterSet),
    RegisterLess {
        r: u16,
        v: i32,
    },
    RegisterNotLess {
        r: u16,
        v: i32,
    },
    RegisterIsPosition(u16),
    /// Back reference to the registers `r` and `r + 1`: jumps on a mismatch.
    NotBackRef {
        r: u16,
        case: Case,
        backward: bool,
    },
    AtStart(i16),
    NotAtStart(i16),
    /// Jumps if the position + the operand is not in the subject.
    Outside(i16),
    PositionFromEnd(i16),
    /// [`Ops::scans`].
    Scan(u32),
    /// The loop of any unit (`Outside` and a step back by one): goes on to where the position + the
    /// operand is the end, then jumps.
    ToEnd(i16),
    /// `Ops::skips`: a load at the head of a loop.
    SkipLoad(u32),
    /// `Ops::skips`: the step back of a loop (`AdvanceGoTo(1)`) whose head is no load.
    SkipBack(u32),
    /// [`Ops::masked`].
    Masked(u32),
    /// [`Ops::masked3`].
    Masked3(u32),
}

/// How a back reference compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Exact,
    Ignore,
    IgnoreUnicode,
}

/// The test of a unit in a [`Scan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Char(u32),
    CharAnd(u32, u32),
    Chars(u32, u32),
    InTable([u8; BIT_TABLE_BYTES]),
    GreaterOrNotInTable(u32, [u8; BIT_TABLE_BYTES]),
}

/// A forward scan (the leaf `SkipUntil*` bytecodes): while the position + `bounds` is in the
/// subject, read the unit at the position + `cp`; stop at the first one that passes the test
/// (`hit`), else advance by `by`; past the end: `miss`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scan {
    pub until: Until,
    pub cp: i32,
    pub by: i32,
    pub bounds: i32,
    pub hit: To,
    pub miss: To,
}

/// V8 `SkipUntilOneOfMasked`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Masked {
    pub cp: i32,
    pub by: i32,
    pub bounds: i32,
    /// The bits that both alternatives have, and their mask.
    pub both: (u32, u32),
    /// Each alternative: characters, mask, target.
    pub hits: [(u32, u32, To); 2],
    pub miss: To,
}

/// V8 `SkipUntilOneOfMasked3` (the names bc0 ... bc7 are V8's: the bytecodes it stands for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Masked3 {
    /// bc0, the `SkipUntilBitInTable`.
    pub table: [u8; BIT_TABLE_BYTES],
    pub table_cp: i32,
    pub table_by: i32,
    /// bc1, bc2: a load of 4 and its test.
    pub first_bounds: i32,
    pub first_cp: i32,
    pub first: (u32, u32),
    /// bc3: the step to the next turn.
    pub by: i32,
    /// bc4: a load of 4; bc5, bc6, bc7: characters, mask, target.
    pub then_bounds: i32,
    pub then_cp: i32,
    pub hits: [(u32, u32, To); 3],
    pub miss: To,
}

/// The decoded form of a [`Code`].
#[derive(Clone, Debug, Default)]
pub struct Ops {
    pub steps: Vec<Step>,
    /// The bit tables of [`Op::InTable`], as (bits 0-63, bits 64-127).
    pub tables: Vec<(u64, u64)>,
    pub scans: Vec<Scan>,
    pub(crate) skips: Vec<Skip>,
    pub masked: Vec<Masked>,
    pub masked3: Vec<Masked3>,
    pub registers: u32,
    pub one_byte: bool,
    /// An exec tries each start up to the end of the subject: the pattern is not sticky, not
    /// anchored at the start, and has no known place near the end. (`Regex::build` sets it.)
    pub searches: bool,
}

// ---- operand reads (little-endian, as the generator writes them) -----------------------

#[inline(always)]
fn rd_u8(b: &[u8], at: usize) -> u8 {
    b[at]
}

#[inline(always)]
fn rd_i16(b: &[u8], at: usize) -> i16 {
    i16::from_le_bytes(rd(b, at))
}

#[inline(always)]
fn rd_u16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(rd(b, at))
}

#[inline(always)]
fn rd_i32(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(rd(b, at))
}

#[inline(always)]
fn rd_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(rd(b, at))
}

#[inline(always)]
fn rd_table(b: &[u8], at: usize) -> [u8; BIT_TABLE_BYTES] {
    rd(b, at)
}

#[inline(always)]
fn rd<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    *b[at..].first_chunk::<N>().expect("a whole bytecode")
}

/// The lists that few programs have, while they are made.
struct Lists<'a> {
    tables: AVec<'a, (u64, u64)>,
    scans: AVec<'a, Scan>,
    masked: AVec<'a, Masked>,
    masked3: AVec<'a, Masked3>,
}

/// So many steps are decoded into the arena at a time: 64 KiB, more than nearly every program has.
const PART: usize = 4096;

/// Decodes `code`.
///
/// # Panics
///
/// If the bytes are not a whole number of bytecodes, or a jump goes to no bytecode
/// ([`super::verify()`] names the fault).
#[cold]
#[inline(never)]
pub(crate) fn decode(code: &Code<'_>, arena: &Arena) -> Ops {
    let bytes = code.bytes();
    // The step index of each 4-byte block that starts a bytecode (V8 kBytecodeAlignment).
    let mut index = memory::filled(To::MAX, bytes.len() / 4, arena);
    let mut lists = Lists {
        tables: Vec::new_in(arena),
        scans: Vec::new_in(arena),
        masked: Vec::new_in(arena),
        masked3: Vec::new_in(arena),
    };
    // The steps go to their place in parts, so that a long program has them only once.
    let mut steps = Vec::with_capacity_in(index.len().min(PART), arena);
    let mut done: Vec<Step> = Vec::new();
    // The steps that move on by one unit and go back: the ends of the loops of `skip`.
    let mut backs = Vec::new_in(arena);
    let mut pc = 0;
    while pc < bytes.len() {
        let bc = B::from_byte(bytes[pc]).unwrap_or_else(|| panic!("not a bytecode at {pc:#x}"));
        if steps.len() == PART {
            if done.is_empty() {
                // Most bytecodes have 8 bytes, few 4.
                done.reserve_exact(bytes.len() / 8 + 4);
            }
            done.extend_from_slice(&steps);
            steps.clear();
        }
        let at = (done.len() + steps.len()) as To;
        index[pc / 4] = at;
        let step = decode_one(bytes, pc, bc, &mut lists);
        if step.op == Op::AdvanceGoTo(1) && (step.to as usize) < pc {
            backs.push(at);
        }
        steps.push(step);
        pc += bc.size();
    }
    if done.is_empty() {
        done = steps.to_vec();
    } else {
        done.extend_from_slice(&steps);
        done.shrink_to_fit();
    }
    let mut out = Ops {
        steps: done,
        tables: lists.tables.to_vec(),
        scans: lists.scans.to_vec(),
        skips: Vec::new(),
        masked: lists.masked.to_vec(),
        masked3: lists.masked3.to_vec(),
        registers: code.register_count(),
        one_byte: code.one_byte(),
        searches: false,
    };
    // The targets are byte offsets until here. (An op with no jump has offset 0: step 0.)
    let map = |to: &mut To| {
        let i = index[*to as usize / 4];
        assert!(
            to.is_multiple_of(4) && i != To::MAX,
            "a jump into a bytecode"
        );
        *to = i;
    };
    out.steps.iter_mut().for_each(|s| map(&mut s.to));
    for s in &mut out.scans {
        map(&mut s.hit);
        map(&mut s.miss);
    }
    for m in &mut out.masked {
        m.hits.iter_mut().for_each(|h| map(&mut h.2));
        map(&mut m.miss);
    }
    for m in &mut out.masked3 {
        m.hits.iter_mut().for_each(|h| map(&mut h.2));
        map(&mut m.miss);
    }
    skip::mark(&mut out, &backs);
    out
}

/// The step of the bytecode `bc` at `pc`, its target still a byte offset.
#[inline(always)]
fn decode_one(bytes: &[u8], pc: usize, bc: B, out: &mut Lists<'_>) -> Step {
    let mut to = 0;
    // Operand `$i` of the bytecode `$bc` at pc, read with `$rd`. The index and the reader
    // are checked against the bytecode list at compile time.
    macro_rules! op {
        ($bc:ident, $i:literal, $rd:ident) => {{
            const AT: usize = {
                let ops = B::$bc.operands();
                assert!($i < ops.len(), "an operand of the bytecode");
                assert!(reads!($rd, ops[$i].1), "the reader of the operand type");
                B::$bc.operand_offset($i)
            };
            $rd(bytes, pc + AT)
        }};
    }
    // Jump target `$i` of the bytecode `$bc`, a byte offset.
    macro_rules! to {
        ($bc:ident, $i:literal) => {
            op!($bc, $i, rd_u32)
        };
    }
    // A load of `$units` with its bounds check: one check when it is for the last unit.
    macro_rules! load {
        ($bc:ident, $units:literal, $op:ident) => {{
            to = to!($bc, 2);
            let (cp, bounds) = (op!($bc, 0, rd_i16), op!($bc, 1, rd_i32));
            if bounds == i32::from(cp) + $units - 1 {
                Op::$op(cp)
            } else {
                let units = $units;
                Op::LoadChecked { units, cp, bounds }
            }
        }};
    }
    macro_rules! back_ref {
        ($bc:ident, $case:ident, $backward:literal) => {{
            to = to!($bc, 1);
            Op::NotBackRef {
                r: op!($bc, 0, rd_u16),
                case: Case::$case,
                backward: $backward,
            }
        }};
    }
    macro_rules! scan {
        ($bc:ident, $until:expr, $bounds:literal, $hit:literal, $miss:literal) => {{
            let scan = Scan {
                until: $until,
                cp: i32::from(op!($bc, 0, rd_i16)),
                by: i32::from(op!($bc, 1, rd_i16)),
                bounds: op!($bc, $bounds, rd_i32),
                hit: to!($bc, $hit),
                miss: to!($bc, $miss),
            };
            out.scans.push(scan);
            Op::Scan(out.scans.len() as u32 - 1)
        }};
    }
    let op = match bc {
        B::Break => panic!("Break at {pc:#x}"),
        B::PushCurrentPosition => Op::PushPosition,
        B::PushBacktrack => {
            to = to!(PushBacktrack, 0);
            Op::PushBacktrack
        }
        // The stack check flag (operand 1) is not used by the interpreter.
        B::PushRegister => Op::PushRegister(op!(PushRegister, 0, rd_u16)),
        B::SetRegister => Op::SetRegister {
            r: op!(SetRegister, 0, rd_u16),
            v: op!(SetRegister, 1, rd_i32),
        },
        B::ClearRegisters => Op::ClearRegisters {
            from: op!(ClearRegisters, 0, rd_u16),
            to: op!(ClearRegisters, 1, rd_u16),
        },
        B::AdvanceRegister => Op::AdvanceRegister {
            r: op!(AdvanceRegister, 0, rd_u16),
            by: op!(AdvanceRegister, 1, rd_i16),
        },
        B::WriteCurrentPositionToRegister => Op::PositionToRegister {
            r: op!(WriteCurrentPositionToRegister, 0, rd_u16),
            cp: op!(WriteCurrentPositionToRegister, 1, rd_i16),
        },
        B::ReadCurrentPositionFromRegister => {
            Op::RegisterToPosition(op!(ReadCurrentPositionFromRegister, 0, rd_u16))
        }
        B::WriteStackPointerToRegister => {
            Op::StackToRegister(op!(WriteStackPointerToRegister, 0, rd_u16))
        }
        B::ReadStackPointerFromRegister => {
            Op::RegisterToStack(op!(ReadStackPointerFromRegister, 0, rd_u16))
        }
        B::PopCurrentPosition => Op::PopPosition,
        B::Backtrack => Op::Backtrack,
        B::PopRegister => Op::PopRegister(op!(PopRegister, 0, rd_u16)),
        B::Fail => Op::Fail,
        B::Succeed => Op::Succeed,
        B::AdvanceCurrentPosition => Op::Advance(op!(AdvanceCurrentPosition, 0, rd_i16)),
        B::GoTo => {
            to = to!(GoTo, 0);
            Op::GoTo
        }
        B::AdvanceCpAndGoto => {
            to = to!(AdvanceCpAndGoto, 1);
            Op::AdvanceGoTo(op!(AdvanceCpAndGoto, 0, rd_i16))
        }
        B::CheckFixedLengthLoop => {
            to = to!(CheckFixedLengthLoop, 0);
            Op::FixedLengthLoop
        }
        B::LoadCurrentCharacter => load!(LoadCurrentCharacter, 1, Load1),
        B::Load2CurrentChars => load!(Load2CurrentChars, 2, Load2),
        B::Load4CurrentChars => load!(Load4CurrentChars, 4, Load4),
        B::LoadCurrentCharacterUnchecked => Op::LoadUnchecked {
            units: 1,
            cp: op!(LoadCurrentCharacterUnchecked, 0, rd_i16),
        },
        B::Load2CurrentCharsUnchecked => Op::LoadUnchecked {
            units: 2,
            cp: op!(Load2CurrentCharsUnchecked, 0, rd_i16),
        },
        B::Load4CurrentCharsUnchecked => Op::LoadUnchecked {
            units: 4,
            cp: op!(Load4CurrentCharsUnchecked, 0, rd_i16),
        },
        B::Check4Chars => {
            to = to!(Check4Chars, 1);
            Op::Is(op!(Check4Chars, 0, rd_u32))
        }
        B::CheckCharacter => {
            to = to!(CheckCharacter, 1);
            Op::Is(u32::from(op!(CheckCharacter, 0, rd_u16)))
        }
        B::CheckNot4Chars => {
            to = to!(CheckNot4Chars, 1);
            Op::IsNot(op!(CheckNot4Chars, 0, rd_u32))
        }
        B::CheckNotCharacter => {
            to = to!(CheckNotCharacter, 1);
            Op::IsNot(u32::from(op!(CheckNotCharacter, 0, rd_u16)))
        }
        B::AndCheck4Chars => {
            to = to!(AndCheck4Chars, 2);
            Op::IsAfterAnd {
                chars: op!(AndCheck4Chars, 0, rd_u32),
                mask: op!(AndCheck4Chars, 1, rd_u32),
            }
        }
        B::CheckCharacterAfterAnd => {
            to = to!(CheckCharacterAfterAnd, 2);
            Op::IsAfterAnd {
                chars: u32::from(op!(CheckCharacterAfterAnd, 0, rd_u16)),
                mask: op!(CheckCharacterAfterAnd, 1, rd_u32),
            }
        }
        B::AndCheckNot4Chars => {
            to = to!(AndCheckNot4Chars, 2);
            Op::IsNotAfterAnd {
                chars: op!(AndCheckNot4Chars, 0, rd_u32),
                mask: op!(AndCheckNot4Chars, 1, rd_u32),
            }
        }
        B::CheckNotCharacterAfterAnd => {
            to = to!(CheckNotCharacterAfterAnd, 2);
            Op::IsNotAfterAnd {
                chars: u32::from(op!(CheckNotCharacterAfterAnd, 0, rd_u16)),
                mask: op!(CheckNotCharacterAfterAnd, 1, rd_u32),
            }
        }
        B::CheckNotCharacterAfterMinusAnd => {
            to = to!(CheckNotCharacterAfterMinusAnd, 3);
            Op::IsNotAfterMinusAnd {
                c: op!(CheckNotCharacterAfterMinusAnd, 0, rd_u16),
                minus: op!(CheckNotCharacterAfterMinusAnd, 1, rd_u16),
                mask: op!(CheckNotCharacterAfterMinusAnd, 2, rd_u16),
            }
        }
        B::CheckCharacterInRange => {
            to = to!(CheckCharacterInRange, 2);
            Op::InRange {
                from: op!(CheckCharacterInRange, 0, rd_u16),
                last: op!(CheckCharacterInRange, 1, rd_u16),
            }
        }
        B::CheckCharacterNotInRange => {
            to = to!(CheckCharacterNotInRange, 2);
            Op::NotInRange {
                from: op!(CheckCharacterNotInRange, 0, rd_u16),
                last: op!(CheckCharacterNotInRange, 1, rd_u16),
            }
        }
        B::CheckBitInTable => {
            let table = op!(CheckBitInTable, 1, rd_table);
            out.tables.push(crate::simd::u8x16_words(&table));
            to = to!(CheckBitInTable, 0);
            Op::InTable(out.tables.len() as u32 - 1)
        }
        B::CheckCharacterLT => {
            to = to!(CheckCharacterLT, 1);
            Op::Less(op!(CheckCharacterLT, 0, rd_u16))
        }
        B::CheckCharacterGT => {
            to = to!(CheckCharacterGT, 1);
            Op::Greater(op!(CheckCharacterGT, 0, rd_u16))
        }
        B::CheckSpecialClassRanges => {
            to = to!(CheckSpecialClassRanges, 1);
            Op::NotInClass(
                StandardCharacterSet::from_byte(op!(CheckSpecialClassRanges, 0, rd_u8))
                    .expect("a standard set"),
            )
        }
        B::IfRegisterLT => {
            to = to!(IfRegisterLT, 2);
            Op::RegisterLess {
                r: op!(IfRegisterLT, 0, rd_u16),
                v: op!(IfRegisterLT, 1, rd_i32),
            }
        }
        B::IfRegisterGE => {
            to = to!(IfRegisterGE, 2);
            Op::RegisterNotLess {
                r: op!(IfRegisterGE, 0, rd_u16),
                v: op!(IfRegisterGE, 1, rd_i32),
            }
        }
        B::IfRegisterEqPos => {
            to = to!(IfRegisterEqPos, 1);
            Op::RegisterIsPosition(op!(IfRegisterEqPos, 0, rd_u16))
        }
        B::CheckNotBackRef => back_ref!(CheckNotBackRef, Exact, false),
        B::CheckNotBackRefBackward => back_ref!(CheckNotBackRefBackward, Exact, true),
        B::CheckNotBackRefNoCase => back_ref!(CheckNotBackRefNoCase, Ignore, false),
        B::CheckNotBackRefNoCaseBackward => back_ref!(CheckNotBackRefNoCaseBackward, Ignore, true),
        B::CheckNotBackRefNoCaseUnicode => {
            back_ref!(CheckNotBackRefNoCaseUnicode, IgnoreUnicode, false)
        }
        B::CheckNotBackRefNoCaseUnicodeBackward => {
            back_ref!(CheckNotBackRefNoCaseUnicodeBackward, IgnoreUnicode, true)
        }
        B::CheckAtStart => {
            to = to!(CheckAtStart, 1);
            Op::AtStart(op!(CheckAtStart, 0, rd_i16))
        }
        B::CheckNotAtStart => {
            to = to!(CheckNotAtStart, 1);
            Op::NotAtStart(op!(CheckNotAtStart, 0, rd_i16))
        }
        B::SetCurrentPositionFromEnd => {
            Op::PositionFromEnd(op!(SetCurrentPositionFromEnd, 0, rd_i16))
        }
        B::CheckPosition => {
            to = to!(CheckPosition, 1);
            Op::Outside(op!(CheckPosition, 0, rd_i16))
        }
        B::SkipUntilChar => {
            let until = Until::Char(u32::from(op!(SkipUntilChar, 2, rd_u16)));
            scan!(SkipUntilChar, until, 3, 4, 5)
        }
        B::SkipUntilCharAnd => {
            let c = u32::from(op!(SkipUntilCharAnd, 2, rd_u16));
            let until = Until::CharAnd(c, op!(SkipUntilCharAnd, 3, rd_u32));
            scan!(SkipUntilCharAnd, until, 4, 5, 6)
        }
        B::SkipUntilCharOrChar => {
            let a = u32::from(op!(SkipUntilCharOrChar, 2, rd_u16));
            let until = Until::Chars(a, u32::from(op!(SkipUntilCharOrChar, 3, rd_u16)));
            scan!(SkipUntilCharOrChar, until, 4, 5, 6)
        }
        B::SkipUntilBitInTable => {
            let until = Until::InTable(op!(SkipUntilBitInTable, 2, rd_table));
            scan!(SkipUntilBitInTable, until, 3, 4, 5)
        }
        B::SkipUntilGtOrNotBitInTable => {
            let limit = u32::from(op!(SkipUntilGtOrNotBitInTable, 2, rd_u16));
            let table = op!(SkipUntilGtOrNotBitInTable, 3, rd_table);
            let until = Until::GreaterOrNotInTable(limit, table);
            scan!(SkipUntilGtOrNotBitInTable, until, 4, 5, 6)
        }
        B::SkipUntilOneOfMasked => {
            let masked = Masked {
                cp: i32::from(op!(SkipUntilOneOfMasked, 0, rd_i16)),
                by: i32::from(op!(SkipUntilOneOfMasked, 1, rd_i16)),
                both: (
                    op!(SkipUntilOneOfMasked, 2, rd_u32),
                    op!(SkipUntilOneOfMasked, 3, rd_u32),
                ),
                bounds: op!(SkipUntilOneOfMasked, 4, rd_i32),
                hits: [
                    (
                        op!(SkipUntilOneOfMasked, 5, rd_u32),
                        op!(SkipUntilOneOfMasked, 6, rd_u32),
                        to!(SkipUntilOneOfMasked, 9),
                    ),
                    (
                        op!(SkipUntilOneOfMasked, 7, rd_u32),
                        op!(SkipUntilOneOfMasked, 8, rd_u32),
                        to!(SkipUntilOneOfMasked, 10),
                    ),
                ],
                miss: to!(SkipUntilOneOfMasked, 11),
            };
            out.masked.push(masked);
            Op::Masked(out.masked.len() as u32 - 1)
        }
        B::SkipUntilOneOfMasked3 => {
            let masked = Masked3 {
                table_cp: i32::from(op!(SkipUntilOneOfMasked3, 0, rd_i16)),
                table_by: i32::from(op!(SkipUntilOneOfMasked3, 1, rd_i16)),
                table: op!(SkipUntilOneOfMasked3, 2, rd_table),
                first_bounds: op!(SkipUntilOneOfMasked3, 3, rd_i32),
                miss: to!(SkipUntilOneOfMasked3, 4),
                first_cp: i32::from(op!(SkipUntilOneOfMasked3, 5, rd_i16)),
                first: (
                    op!(SkipUntilOneOfMasked3, 6, rd_u32),
                    op!(SkipUntilOneOfMasked3, 7, rd_u32),
                ),
                by: i32::from(op!(SkipUntilOneOfMasked3, 8, rd_i16)),
                then_bounds: op!(SkipUntilOneOfMasked3, 9, rd_i32),
                then_cp: i32::from(op!(SkipUntilOneOfMasked3, 10, rd_i16)),
                hits: [
                    (
                        op!(SkipUntilOneOfMasked3, 11, rd_u32),
                        op!(SkipUntilOneOfMasked3, 12, rd_u32),
                        to!(SkipUntilOneOfMasked3, 13),
                    ),
                    (
                        op!(SkipUntilOneOfMasked3, 14, rd_u32),
                        op!(SkipUntilOneOfMasked3, 15, rd_u32),
                        to!(SkipUntilOneOfMasked3, 16),
                    ),
                    (
                        op!(SkipUntilOneOfMasked3, 17, rd_u32),
                        op!(SkipUntilOneOfMasked3, 18, rd_u32),
                        to!(SkipUntilOneOfMasked3, 19),
                    ),
                ],
            };
            out.masked3.push(masked);
            Op::Masked3(out.masked3.len() as u32 - 1)
        }
    };
    Step { op, to }
}
