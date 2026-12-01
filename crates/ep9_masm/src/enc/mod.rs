//! The encoder of the T1 instruction subset (H38 D9, infra item I1), with no dependencies and
//! no `unsafe` code (H38 R6).
//!
//! ```text
//!  enc::a64::add_imm(X0, X1, 8, false) --> u32 word --+--> Assembler::put32
//!  enc::a64::b(0)                      --> u32 word --+--> Assembler::a64(word, Form, Target)
//! ```
//!
//! Each function gives one whole instruction and holds no [`crate::Assembler`] state. A form
//! with a relocation field (a branch, a call, a register-relative load) takes the field value;
//! an emitter passes 0 and records the [`crate::Form`] of the field, and a finalizer writes it.
//! The forms are the H34 forms as built: this module adds no [`crate::Form`] and no
//! [`crate::RelocKind`].
//!
//! The subset is the 64-bit integer forms that T1 and the stub runner need (H38 I1, I4): moves,
//! add, sub, the logic and shift forms, compare and test, loads and stores of 64-bit words,
//! branches, calls, return, and the trap and pad forms. A later need adds a form here, with its
//! golden line.
//!
//! Golden files (H38 R8): `tests/golden/a64-enc.s` holds one instruction per line;
//! `scripts/masm-golden.sh` assembles it with `llvm-mc` and disassembles it with
//! `llvm-objdump` into `tests/golden/a64-enc.txt` (a golden line is never edited by hand;
//! `--check` makes the file again and compares). The test holds one case per line: the case
//! text equals the `.s` line and the case word equals the `.txt` line.

pub mod a64;
