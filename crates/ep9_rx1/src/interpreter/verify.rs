//! The check of a [`Code`] before the interpreter runs it (ep9 only: V8 trusts its
//! generator).
//!
//! ```text
//! walk from byte 0: each opcode is a bytecode (not Break), each bytecode fits in the array
//!   -> the bytecodes tile the array; the last one does not fall through
//! each operand:  register < register_count (a back reference reads two)
//!                jump target = the start of a bytecode
//!                standard set: one the interpreter knows for this subject form
//! the 4-character loads only in one-byte code
//! ```
//!
//! With these facts the interpreter decodes only whole bytecodes and reads only registers
//! that exist. What the check cannot see (the stack balance, the positions an unchecked load
//! reads) stays a code generator fact; the interpreter's slice reads keep it memory safe.

use std::fmt;

use crate::bytecode::{
    Bytecode, Code, FLAG_NO_FALLTHROUGH, OperandType, StandardCharacterSet, operand,
};
use crate::compiler::MAX_REGISTER;

/// Why a [`Code`] is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bad {
    /// The byte offset of the bytecode at fault (the array length for a fault of the whole
    /// array).
    pub pc: usize,
    /// What is wrong.
    pub what: &'static str,
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bad RX1 code at {:#x}: {}", self.pc, self.what)
    }
}

/// True for the bytecodes that load four characters (one-byte code only: V8 has no
/// two-byte form of `Load4Characters`).
const fn loads_four(bc: Bytecode) -> bool {
    matches!(
        bc,
        Bytecode::Load4CurrentChars
            | Bytecode::Load4CurrentCharsUnchecked
            | Bytecode::SkipUntilOneOfMasked
            | Bytecode::SkipUntilOneOfMasked3
    )
}

/// True for the back reference bytecodes (they read `start_reg` and `start_reg + 1`).
const fn is_back_reference(bc: Bytecode) -> bool {
    matches!(
        bc,
        Bytecode::CheckNotBackRef
            | Bytecode::CheckNotBackRefNoCase
            | Bytecode::CheckNotBackRefNoCaseUnicode
            | Bytecode::CheckNotBackRefBackward
            | Bytecode::CheckNotBackRefNoCaseBackward
            | Bytecode::CheckNotBackRefNoCaseUnicodeBackward
    )
}

/// Checks `code` (see the module doc).
///
/// # Errors
///
/// The first fault found, in byte order.
pub fn verify(code: &Code<'_>) -> Result<(), Bad> {
    let bytes = code.bytes();
    let len = bytes.len();
    let whole = |what| Bad { pc: len, what };
    if len == 0 {
        return Err(whole("no bytecode"));
    }
    let register_count = code.register_count();
    // V8 InterpreterRegisters: at least the capture registers, at most kMaxRegisterCount.
    if register_count > MAX_REGISTER + 1 {
        return Err(whole("too many registers"));
    }
    let capture_registers = (u64::from(code.capture_count()) + 1) * 2;
    if u64::from(register_count) < capture_registers {
        return Err(whole("fewer registers than capture registers"));
    }
    let mut starts = vec![false; len];
    let mut targets: Vec<(usize, usize)> = Vec::new();
    let mut pc = 0;
    let mut last = Bytecode::Break;
    while pc < len {
        let at = |what| Bad { pc, what };
        let bc = match Bytecode::from_byte(bytes[pc]) {
            Some(Bytecode::Break) | None => return Err(at("not a bytecode")),
            Some(bc) => bc,
        };
        if pc + bc.size() > len {
            return Err(at("the bytecode does not fit in the array"));
        }
        if loads_four(bc) && !code.one_byte() {
            return Err(at("a 4-character load in two-byte code"));
        }
        starts[pc] = true;
        for (i, &(_, ty)) in bc.operands().iter().enumerate() {
            let v = operand(bytes, pc, bc, i);
            match ty {
                OperandType::Register => {
                    let reach = if is_back_reference(bc) { v + 1 } else { v };
                    if reach >= i64::from(register_count) {
                        return Err(at("a register out of range"));
                    }
                }
                OperandType::JumpTarget => {
                    let t = usize::try_from(v).unwrap_or(usize::MAX);
                    if t >= len {
                        return Err(at("a jump out of the array"));
                    }
                    targets.push((pc, t));
                }
                OperandType::StandardCharacterSet => {
                    let set = StandardCharacterSet::from_byte(v as u8);
                    let known = match set {
                        None | Some(StandardCharacterSet::NotWhitespace) => false,
                        // V8 tests `\s` this way only in one-byte code.
                        Some(StandardCharacterSet::Whitespace) => code.one_byte(),
                        Some(_) => true,
                    };
                    if !known {
                        return Err(at("a standard set the interpreter does not test"));
                    }
                }
                _ => {}
            }
        }
        if bc == Bytecode::ClearRegisters && operand(bytes, pc, bc, 0) > operand(bytes, pc, bc, 1) {
            return Err(at("a clear of an empty register range"));
        }
        last = bc;
        pc += bc.size();
    }
    if last.flags() & FLAG_NO_FALLTHROUGH == 0 {
        return Err(whole("the last bytecode falls through the end"));
    }
    for (from, t) in targets {
        if !starts[t] {
            return Err(Bad {
                pc: from,
                what: "a jump into the middle of a bytecode",
            });
        }
    }
    Ok(())
}
