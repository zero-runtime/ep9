//! The encoder of the T1 instruction subset (H38 D9, infra item I1), with no dependencies and
//! no `unsafe` code (H38 R6).
//!
//! ```text
//!  enc::a64::add_imm(X0, X1, 8, false) --> u32 word ----------+--> Assembler::put32 / put
//!  enc::x64::add_ri(RAX, 8)            --> Insn (bytes) ------+
//!  enc::a64::b(0)                      --> u32 word ----------+--> Assembler::a64(word, Form, Target)
//!  enc::x64::jmp_rel32(0)              --> Insn (bytes, field) --> Assembler::x64(bytes, field, Form, Target)
//! ```
//!
//! Each function gives one whole instruction and holds no [`crate::Assembler`] state. A form
//! with a relocation field (a branch, a call, a register-relative load) takes the field value;
//! an emitter passes 0 and records the [`crate::Form`] of the field, and a finalizer writes it.
//! The forms are the H34 forms as built; it adds no [`crate::RelocKind`]. The one
//! [`crate::Form`] that came with an encoder is [`crate::Form::A64Adr21`] ([`a64::adr`]; T1 form
//! T, the CALL car).
//!
//! The subset is the 64-bit integer forms that T1 and the stub runner need (H38 I1, I4): moves,
//! add, sub, the logic and shift forms, compare and test, loads and stores of 64-bit words,
//! branches, calls, return, and the trap and pad forms. A later need adds a form here, with its
//! golden line.
//!
//! Golden files (H38 R8): `tests/golden/a64-enc.s` and `tests/golden/x64-enc.s` hold one
//! instruction per line; `scripts/masm-golden.sh` assembles them with `llvm-mc` and
//! disassembles them with `llvm-objdump` into `tests/golden/a64-enc.txt` and `x64-enc.txt` (a
//! golden line is never edited by hand; `--check` makes the files again and compares). The
//! tests hold one case per line: the case text equals the `.s` line and the case encoding
//! equals the `.txt` line (`tests/enc_a64.rs`; the tests of `x64`). Each x86-64 case also
//! passes the length decoder of the unit check (`src/x64.rs`), as one instruction of its full
//! length.

pub mod a64;
pub mod x64;

/// The golden lines of an encoder test: the instruction lines of a `.s` file (not empty, not a
/// comment `//` or `#`, not a directive `.`; the rule of `scripts/masm-golden.sh`) and the
/// data lines of its `.txt` file (not empty, not `#`), each split at `" ; "` into the encoding
/// and the `llvm-objdump` text.
#[cfg(test)]
pub(crate) fn golden<'a>(s: &'a str, txt: &'a str) -> (Vec<&'a str>, Vec<(&'a str, &'a str)>) {
    let asm = s
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty() && !l.starts_with("//") && !l.starts_with('#') && !l.starts_with('.')
        })
        .collect();
    let enc = txt
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_once(" ; ").expect("<encoding> ; <text>"))
        .collect();
    (asm, enc)
}
